//! Which program macOS looks at when Knode Service reads what needs Full Disk Access.
//!
//! It is not always Knode Service: a program started by an app counts as that app, however many
//! programs are between them. So it depends on who started the service first: Knode, a terminal,
//! an app with agents, or launchd, and then it is the `knode` program itself.

use std::path::{Path, PathBuf};

use knode_ingest::sources::{Permission, SourceError};

/// What a person reads about `error`: its own words, and for Full Disk Access also the program
/// that has to be allowed.
pub(crate) fn explain(error: &SourceError) -> String {
    explain_for(error, program().as_deref())
}

/// The app or program that needs Full Disk Access, when `error` is for want of it.
pub(crate) fn needs_access(error: &SourceError) -> Option<String> {
    matches!(
        error,
        SourceError::Permission(Permission::FullDiskAccess, _)
    )
    .then(program)
    .flatten()
    .map(|program| shown(&program).display().to_string())
}

fn explain_for(error: &SourceError, program: Option<&Path>) -> String {
    let said = error.to_string();
    match (error, program) {
        (SourceError::Permission(Permission::FullDiskAccess, _), Some(program)) => format!(
            "{}. Knode Service was started in a way that makes macOS look at the access of {}: \
             allow that one, or stop Knode Service and start it from the menu of Knode, which then \
             counts",
            said.trim_end_matches('.'),
            shown(program).display()
        ),
        _ => said,
    }
}

/// The app `program` is the main program of, as System Settings lists it, or `program` itself. A
/// program inside an app that is not its main one, such as the `knode` of Knode.app, counts on
/// its own.
fn shown(program: &Path) -> &Path {
    program
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(|dir| dir.parent()?.parent())
        .filter(|app| app.extension().is_some_and(|e| e == "app"))
        .unwrap_or(program)
}

/// The program whose access counts for this process, or `None` when macOS does not say.
#[cfg(target_os = "macos")]
pub(crate) fn program() -> Option<PathBuf> {
    use std::ffi::{OsStr, c_int};
    use std::os::unix::ffi::OsStrExt;

    // Not in Apple's headers, so it is looked up: without it the message only says less.
    // SAFETY: the name is a C string, and the function takes and returns a process id.
    let responsible: unsafe extern "C" fn(c_int) -> c_int = unsafe {
        let found = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        );
        if found.is_null() {
            return None;
        }
        std::mem::transmute(found)
    };
    // SAFETY: any process id is valid, and an unknown one gives no path below.
    let pid = unsafe { responsible(c_int::try_from(std::process::id()).ok()?) };
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is as long as said.
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let len = usize::try_from(len).ok().filter(|len| *len > 0)?;
    Some(PathBuf::from(OsStr::from_bytes(&path[..len])))
}

/// Only macOS has Full Disk Access.
#[cfg(not(target_os = "macos"))]
pub(crate) fn program() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_access() -> SourceError {
        SourceError::Permission(Permission::FullDiskAccess, "Knode cannot read Mail.".into())
    }

    #[test]
    fn names_the_program_that_needs_full_disk_access() {
        let said = explain_for(
            &no_access(),
            Some(Path::new(
                "/Applications/Some Agent.app/Contents/MacOS/agent",
            )),
        );
        assert!(said.contains("Knode cannot read Mail. "), "{said}");
        assert!(
            said.contains("the access of /Applications/Some Agent.app:"),
            "{said}"
        );
    }

    #[test]
    fn the_command_inside_the_app_counts_on_its_own() {
        let knode = Path::new("/Applications/Knode.app/Contents/Helpers/knode");
        assert_eq!(shown(knode), knode);
        assert_eq!(
            shown(Path::new("/Applications/Knode.app/Contents/MacOS/Knode")),
            Path::new("/Applications/Knode.app")
        );
        assert_eq!(
            shown(Path::new("/opt/homebrew/bin/knode")),
            Path::new("/opt/homebrew/bin/knode")
        );
    }

    #[test]
    fn other_errors_keep_their_words() {
        let program = Some(Path::new("/Applications/Knode.app/Contents/MacOS/Knode"));
        assert_eq!(explain_for(&no_access(), None), no_access().to_string());
        let signed_out = SourceError::SignIn("Sign in again".into());
        assert_eq!(explain_for(&signed_out, program), signed_out.to_string());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_says_which_program_counts() {
        assert!(program().is_some_and(|p| p.is_absolute()));
    }
}

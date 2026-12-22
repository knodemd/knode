//! Full Disk Access: which program macOS asks about, and how to allow it.

use std::path::{Path, PathBuf};

/// How to give Full Disk Access to `program` (Knode Service, which macOS asks about by its own
/// path), or, without one, to the app the person started.
pub(crate) fn how_to_allow(program: Option<&Path>) -> String {
    match program {
        Some(program) => format!(
            "Knode Service read it: open System Settings > Privacy & Security > Full Disk \
             Access, click +, add {} (press Command-Shift-G to type the path) and turn it on, \
             then restart Knode Service (knode service stop, then knode service start)",
            to_allow(program).display()
        ),
        None => "Open System Settings > Privacy & Security > Full Disk Access, turn it on for the \
                 app that runs Knode (Knode, or your terminal), then quit and reopen that app"
            .to_string(),
    }
}

/// What to add to the list for `program`: the app it is inside, links followed, since a `knode`
/// from Homebrew or the app's installer is a link into Knode.app; else the program as given.
fn to_allow(program: &Path) -> PathBuf {
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    real.ancestors()
        .find(|dir| dir.extension().is_some_and(|e| e == "app"))
        .map_or_else(|| program.to_path_buf(), Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_app_a_program_is_inside() {
        assert_eq!(
            to_allow(Path::new("/Applications/Knode.app/Contents/Helpers/knode")),
            Path::new("/Applications/Knode.app")
        );
        assert_eq!(
            to_allow(Path::new("/nowhere/bin/knode")),
            Path::new("/nowhere/bin/knode")
        );
        assert!(how_to_allow(None).contains("your terminal"));
    }

    #[cfg(unix)]
    #[test]
    fn follows_the_link_homebrew_makes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let inside = root.join("Knode.app/Contents/Helpers");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("knode"), "").unwrap();
        let link = root.join("knode");
        std::os::unix::fs::symlink(inside.join("knode"), &link).unwrap();
        assert_eq!(to_allow(&link), root.join("Knode.app"));
    }
}

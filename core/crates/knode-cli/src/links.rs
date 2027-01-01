//! `knode:` addresses on a computer without the Knode app: a browser opens one to come back from a
//! sign-in, and the system has to know what opens it. The app does where it is installed. Where it is
//! not, [`register`] makes this command do it, with what each system has for that.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use knode_ingest::slack::oauth;

/// The Knode app for the Mac, which opens the addresses where it is installed.
const APP: &str = "md.knode.Knode";

/// Opens an address the system gave: the page of the sign-in that waits on this computer, which says in
/// the browser how it went. Any other `knode:` address is for the app, and nothing else is opened.
pub fn open(url: &str) -> Result<()> {
    let mac = cfg!(target_os = "macos");
    let Some(page) = oauth::local_callback(url) else {
        if mac && url.starts_with("knode:") {
            return run("/usr/bin/open", &["-b", APP, url])
                .map(|_| ())
                .context("this address needs the Knode app");
        }
        bail!("this address is not one the knode command opens");
    };
    let program = if mac { "/usr/bin/open" } else { "xdg-open" };
    if run(program, &[&page]).is_err() {
        // No browser to show the page in: the sign-in only needs the address.
        oauth::hand_over(url)?;
    }
    Ok(())
}

/// Makes sure something on this computer opens the addresses a browser comes back with.
pub fn register() -> Result<()> {
    let knode = crate::connect::knode_path()?;
    if cfg!(target_os = "macos") {
        register_mac(&mac_app()?, &knode)
    } else {
        register_desktop(&knode)
    }
}

/// Takes away what [`register`] made. Returns whether there was something.
pub fn unregister() -> Result<bool> {
    let file = if cfg!(target_os = "macos") {
        mac_app()?
    } else {
        desktop_file()?
    };
    if !file.exists() {
        return Ok(false);
    }
    if cfg!(target_os = "macos") {
        let _ = run(LSREGISTER, &[OsStr::new("-u"), file.as_os_str()]);
        fs::remove_dir_all(&file)?;
    } else {
        fs::remove_file(&file)?;
    }
    Ok(true)
}

fn home() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("there is no home folder")?;
    Ok(PathBuf::from(home))
}

/// What a program prints, or an error with what it complained about.
fn run<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("{program} could not start"))?;
    if !out.status.success() {
        bail!(
            "{program}: {}",
            String::from_utf8_lossy(&out.stderr).trim().to_owned()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The name of the small app that opens the addresses on a Mac with only the command.
const MAC_APP: &str = "Knode Links.app";
/// Where it says which command it was made for.
const MADE_FOR: &str = "Contents/Resources/knode-path";

const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/\
                          LaunchServices.framework/Support/lsregister";

/// Where it is: one for each person, whatever Knode home the command uses, since the system keeps only
/// one. The app takes it away from here when it starts.
fn mac_app() -> Result<PathBuf> {
    Ok(home()?
        .join("Library/Application Support/Knode")
        .join(MAC_APP))
}

/// The key that an app that knows what to do with a browser that comes back has in its `Info.plist`.
const KNOWS: &str = "KnodeOpensSignIns";

/// A Mac only gives addresses to apps, so this makes one, with the tools every Mac has, that passes
/// them to the command.
fn register_mac(app: &Path, knode: &Path) -> Result<()> {
    let who = format!(
        "ObjC.import('AppKit'); const app = $.NSWorkspace.sharedWorkspace\
         .URLForApplicationToOpenURL($.NSURL.URLWithString('{}')); \
         app.isNil() ? '' : ObjC.unwrap(app.path)",
        oauth::REDIRECT_URI
    );
    let opener = run("/usr/bin/osascript", &["-l", "JavaScript", "-e", &who]).unwrap_or_default();
    let opener = Path::new(&opener);
    let ours = opener.file_name() == Some(OsStr::new(MAC_APP));
    if !opener.as_os_str().is_empty() && !ours {
        return check_app(opener);
    }
    let made_for = app.join(MADE_FOR);
    if opener == app && fs::read(&made_for).is_ok_and(|p| p == knode.as_os_str().as_encoded_bytes())
    {
        return Ok(());
    }
    if let Some(folder) = app.parent() {
        fs::create_dir_all(folder)?;
    }
    if app.exists() {
        fs::remove_dir_all(app)?;
    }
    make_mac_app(app, knode)?;
    run(LSREGISTER, &[OsStr::new("-f"), app.as_os_str()])?;
    Ok(())
}

/// An app of before this takes the address and does nothing with it, so the person would wait for
/// nothing.
fn check_app(app: &Path) -> Result<()> {
    let plist = app.join("Contents/Info.plist");
    let knows = [
        OsStr::new("-extract"),
        OsStr::new(KNOWS),
        OsStr::new("raw"),
        plist.as_os_str(),
    ];
    if run("/usr/bin/plutil", &knows).is_ok_and(|v| v == "true") {
        return Ok(());
    }
    Err(OldApp(app.to_owned()).into())
}

/// The app that would get the address does not know what to do with it.
#[derive(Debug)]
pub struct OldApp(PathBuf);

impl std::fmt::Display for OldApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is older than this command and would not come back from the browser: update it first",
            self.0.display()
        )
    }
}

impl std::error::Error for OldApp {}

fn make_mac_app(app: &Path, knode: &Path) -> Result<()> {
    run(
        "/usr/bin/osacompile",
        &[
            OsStr::new("-o"),
            app.as_os_str(),
            OsStr::new("-e"),
            OsStr::new(&mac_script(knode)?),
        ],
    )?;
    let made_for = app.join(MADE_FOR);
    fs::write(&made_for, knode.as_os_str().as_encoded_bytes())?;
    let plist = app.join("Contents/Info.plist");
    for (key, kind, value) in [
        ("CFBundleIdentifier", "-string", "md.knode.links"),
        ("LSUIElement", "-bool", "YES"),
        (
            "CFBundleURLTypes",
            "-json",
            r#"[{"CFBundleURLName":"md.knode.links","CFBundleURLSchemes":["knode"]}]"#,
        ),
    ] {
        run(
            "/usr/bin/plutil",
            &[
                OsStr::new("-replace"),
                OsStr::new(key),
                OsStr::new(kind),
                OsStr::new(value),
                plist.as_os_str(),
            ],
        )?;
    }
    // Changing it undid its signature, and a Mac does not open an app whose signature is broken.
    let sign = ["--force", "--sign", "-"].map(OsStr::new);
    run(
        "/usr/bin/codesign",
        &[&sign[..], &[app.as_os_str()]].concat(),
    )?;
    Ok(())
}

/// The script of the Mac app. The address comes from outside: it goes to the shell quoted.
fn mac_script(knode: &Path) -> Result<String> {
    let path = knode
        .to_str()
        .context("the path of the knode command is not text")?;
    let path = path.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!(
        "on open location address\n\
         \tdo shell script quoted form of \"{path}\" & \" open-url \" & quoted form of address\n\
         end open location"
    ))
}

const DESKTOP_FILE: &str = "md.knode.links.desktop";
const DESKTOP_TYPE: &str = "x-scheme-handler/knode";

fn desktop_file() -> Result<PathBuf> {
    let data = match std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        Some(data) if data.is_absolute() => data,
        _ => home()?.join(".local/share"),
    };
    Ok(data.join("applications").join(DESKTOP_FILE))
}

/// The same with the files and the tools of the desktops of Linux.
fn register_desktop(knode: &Path) -> Result<()> {
    let opener = run("xdg-mime", &["query", "default", DESKTOP_TYPE]).unwrap_or_default();
    if !opener.is_empty() && opener != DESKTOP_FILE {
        return Ok(());
    }
    let file = desktop_file()?;
    let entry = desktop_entry(knode)?;
    if opener == DESKTOP_FILE && fs::read_to_string(&file).is_ok_and(|old| old == entry) {
        return Ok(());
    }
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&file, entry)?;
    run("xdg-mime", &["default", DESKTOP_FILE, DESKTOP_TYPE])?;
    Ok(())
}

fn desktop_entry(knode: &Path) -> Result<String> {
    let path = knode
        .to_str()
        .filter(|p| !p.contains(['\n', '\r']))
        .context("the path of the knode command is not text")?;
    // The rules of `Exec`: first those of a quoted argument, and then those of any value.
    let mut quoted = String::new();
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    let quoted = quoted.replace('\\', "\\\\");
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Knode\nComment=Comes back to Knode from a browser\n\
         Exec=\"{quoted}\" open-url %u\nMimeType={DESKTOP_TYPE};\nNoDisplay=true\nTerminal=false\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_callback_is_opened() {
        for url in ["https://example.com", "file:///etc/passwd", "-h"] {
            assert!(open(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_path_with_signs_stays_one_argument() {
        let entry = desktop_entry(Path::new("/opt/my $apps/100%/kn\"ode")).unwrap();
        assert!(
            entry.contains("Exec=\"/opt/my \\\\$apps/100%%/kn\\\\\"ode\" open-url %u\n"),
            "{entry}"
        );
        assert!(desktop_entry(Path::new("/a\nExec=evil")).is_err());
        let script = mac_script(Path::new("/Apps/a \"b\"/knode")).unwrap();
        assert!(
            script.contains("quoted form of \"/Apps/a \\\"b\\\"/knode\""),
            "{script}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_that_does_not_know_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Contents")).unwrap();
        let write = |inside: &str| {
            let plist = format!("<plist version=\"1.0\"><dict>{inside}</dict></plist>");
            fs::write(dir.path().join("Contents/Info.plist"), plist).unwrap();
        };
        write("");
        assert!(check_app(dir.path()).unwrap_err().is::<OldApp>());
        write(&format!("<key>{KNOWS}</key><true/>"));
        check_app(dir.path()).unwrap();
    }

    /// Makes the real app and asks it nothing: that it is whole, signed and knows the scheme.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_app_is_made_from_what_every_mac_has() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join(MAC_APP);
        make_mac_app(&app, Path::new("/usr/local/bin/knode")).unwrap();
        run(
            "/usr/bin/codesign",
            &[OsStr::new("--verify"), app.as_os_str()],
        )
        .unwrap();
        let plist = app.join("Contents/Info.plist");
        let schemes = run(
            "/usr/bin/plutil",
            &[
                OsStr::new("-extract"),
                OsStr::new("CFBundleURLTypes.0.CFBundleURLSchemes.0"),
                OsStr::new("raw"),
                plist.as_os_str(),
            ],
        )
        .unwrap();
        assert_eq!(schemes, "knode");
    }
}

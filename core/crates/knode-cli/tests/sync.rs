//! `knode sync`: two devices, each with its own Knode home, that share a folder.

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use common::Sandbox;

/// `knode sync join`, with the phrase typed in and never in the arguments.
fn join(sb: &Sandbox, folder: &Path, phrase: &str) -> Output {
    let mut child = sb
        .cmd()
        .args(["sync", "join", "--folder", folder.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{phrase}").unwrap();
    child.wait_with_output().unwrap()
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(40),
            "waited too long for {what}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn a_space_goes_to_another_device_with_the_recovery_phrase() {
    let (one, two) = (Sandbox::new(), Sandbox::new());
    let folder = one.path("shared");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.as_path();
    one.ok(&["init", "work"]);
    let note = one.path("Harvest plan.md");
    std::fs::write(&note, "Plums first").unwrap();
    one.ok(&["import", note.to_str().unwrap()]);
    assert!(one.ok(&["sync", "status"]).contains("Sync is off"));
    one.fails(&["sync", "setup"]);

    let out = one.ok(&["sync", "setup", "--folder", folder.to_str().unwrap()]);
    let service = knode_service::Client::connect(one.knode_home().join("service.sock")).unwrap();
    let phrase = service.sync_phrase().unwrap();
    assert!(out.contains("knode sync phrase") && !out.contains(&phrase));
    one.ok(&["sync", "add", "work"]);
    until("the first round", || {
        one.ok(&["sync", "status"]).contains("up to date")
    });
    // Only in a terminal: not to a program that reads what this one prints.
    let refused = one.fails(&["sync", "phrase"]);
    assert!(refused.contains("terminal") && !refused.contains(&phrase));

    assert!(!join(&two, folder, "not a phrase").status.success());
    let out = join(&two, folder, &phrase);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success() && said.contains("not on this device"),
        "{said}"
    );
    let got = two.ok(&["sync", "get", "Work"]);
    // What comes from elsewhere is never the default space until the person says so.
    assert!(got.contains("knode spaces default"), "{got}");
    assert!(two.fails(&["search", "plums"]).contains("no space to use"));
    two.ok(&["spaces", "default", "Work"]);
    until("the note", || {
        two.ok(&["search", "plums"]).contains("Harvest plan")
    });

    two.ok(&["sync", "remove", "work"]);
    two.ok(&["sync", "stop"]);
    assert!(two.ok(&["sync", "status"]).contains("Sync is off"));
    assert!(two.ok(&["search", "plums"]).contains("Harvest plan"));
}

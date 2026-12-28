//! `knode devices`: a computer that comes in with the code of another. With the real server:
//! `KNODE_CLOUD_BIN=.../knode-cloud`.
#![cfg(unix)]

mod common;

use std::io::Write;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use common::Sandbox;
use knode_service::{Client, ConnectingState};

fn join(sb: &Sandbox, code: &str) -> std::thread::JoinHandle<Output> {
    let mut child = sb
        .cmd()
        .args(["devices", "join", "--name", "Laptop"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The code, and yes: these are my notes.
    writeln!(child.stdin.take().unwrap(), "{code}\ny").unwrap();
    std::thread::spawn(move || child.wait_with_output().unwrap())
}

#[test]
fn without_a_terminal_no_code_is_shown() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    assert!(sb.ok(&["devices"]).contains("No other device"));
    let refused = sb.fails(&["devices", "connect", "--space", "work"]);
    assert!(refused.contains("terminal"), "{refused}");
    let refused = sb.fails(&["devices", "remove", "Phone"]);
    assert!(refused.contains("no device is called"), "{refused}");
    let wrong = join(&sb, "not a code of a secret").join().unwrap();
    let said = String::from_utf8(wrong.stderr).unwrap();
    assert!(
        !wrong.status.success() && !said.contains("of a secret"),
        "{said}"
    );
}

#[test]
fn another_computer_comes_in_with_the_code() {
    let Some(program) = std::env::var_os("KNODE_CLOUD_BIN") else {
        eprintln!("SKIPPED: set KNODE_CLOUD_BIN to the knode-cloud program to run this");
        return;
    };
    let (one, two) = (Sandbox::new(), Sandbox::new());
    let start = one
        .cmd()
        .args(["init", "work"])
        .env("KNODE_CLOUD_BIN", program)
        // An address of this computer, and the real Tailscale left alone.
        .env("KNODE_CLOUD_LOCAL", "1")
        .output()
        .unwrap();
    assert!(start.status.success());
    let service = one
        .cmd()
        .args(["service", "start"])
        .env(
            "KNODE_CLOUD_BIN",
            std::env::var_os("KNODE_CLOUD_BIN").unwrap(),
        )
        .env("KNODE_CLOUD_LOCAL", "1")
        .output()
        .unwrap();
    assert!(service.status.success());
    let mac = Client::connect(one.knode_home().join("service.sock")).unwrap();
    let phrase = mac.devices_host_start(Some("Ada")).unwrap().phrase.unwrap();
    let offer = mac.devices_connect(&[one.space("work")], None).unwrap();
    let link = offer.link.unwrap();
    let joining = join(&two, &link);
    let started = Instant::now();
    let asking = loop {
        let now = mac.devices_connecting(&offer.id).unwrap();
        if now.state == ConnectingState::Asking {
            break now;
        }
        assert!(started.elapsed() < Duration::from_secs(40), "{now:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let number = asking.number.unwrap();
    mac.devices_approve(&offer.id, Some(&number)).unwrap();
    let joined = joining.join().unwrap();
    let said = String::from_utf8(joined.stdout).unwrap();
    assert!(
        joined.status.success(),
        "{joined:?}",
        joined = String::from_utf8_lossy(&joined.stderr)
    );
    assert!(
        said.contains(&number) && said.contains("work.knode is coming"),
        "{said}"
    );
    assert!(!said.contains(&phrase) && !said.contains(&link));
    assert!(said.contains(r#"the notes of "Ada", account "#), "{said}");

    let list = two.ok(&["devices"]);
    assert!(
        list.contains("Laptop (this one)") && list.contains("Mac (seen"),
        "{list}"
    );
    let list = one.ok(&["devices", "rename", "laptop", "Old laptop"]);
    assert!(list.contains("Old laptop"), "{list}");
    let left = one.ok(&["devices", "remove", "Old laptop"]);
    assert!(
        left.contains("signed out") && left.lines().count() == 2,
        "{left}"
    );
    assert!(one.ok(&["devices", "stop"]).contains("does not run"));
    assert!(!mac.devices_host().unwrap().running);
}

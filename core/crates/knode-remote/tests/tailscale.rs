//! Setting up, with a stand-in for `tailscale`: what Knode asks of it, and what it undoes.
#![cfg(unix)]

mod common;

use std::net::TcpStream;

use common::*;
use serde_json::json;

impl Fixture {
    fn listening(&self) -> bool {
        TcpStream::connect(("127.0.0.1", self.port)).is_ok()
    }

    fn file(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }
}

#[test]
fn it_is_off_until_it_is_set_up() {
    let f = Fixture::off();
    let status = f.call("remote.status", json!({})).unwrap();
    assert_eq!(status["enabled"], false);
    assert_eq!(status["address"], serde_json::Value::Null);
    assert!(!f.listening());
    let error = f.call("remote.turn_on", json!({})).unwrap_err();
    assert!(error.contains("knode remote setup"), "{error}");
}

#[test]
fn setup_publishes_one_port_and_off_takes_it_away() {
    let mut f = Fixture::off();
    let plan = f.call("remote.plan", json!({ "port": f.port })).unwrap();
    assert_eq!(plan["readiness"], "ready");
    assert_eq!(plan["public_url"], ISSUER);
    // Looking changes nothing.
    assert_eq!(f.calls(), Vec::<String>::new());
    assert!(!f.listening());

    let on = json!({ "port": f.port, "tailscale": ISSUER });
    let status = f.call("remote.turn_on", on.clone()).unwrap();
    assert_eq!(status["address"], RESOURCE);
    assert_eq!(status["tailscale"], true);
    assert!(f.listening());
    let publish = format!("funnel --bg --https=443 http://127.0.0.1:{}", f.port);
    assert_eq!(f.calls().join("\n"), publish);
    assert_eq!(plan["command"], format!("tailscale {publish}"));
    // Again, and after a restart: it is there already.
    f.call("remote.turn_on", on).unwrap();
    f.restart();
    assert!(f.listening());
    assert_eq!(f.calls().len(), 1);

    f.call("remote.turn_off", json!({})).unwrap();
    assert!(!f.listening());
    assert_eq!(f.calls()[1..], ["funnel --https=443 off".to_string()]);
    f.restart();
    assert!(!f.listening());
    // On again, as it was.
    let status = f.call("remote.turn_on", json!({})).unwrap();
    assert_eq!(status["address"], RESOURCE);
    assert_eq!(f.calls()[2..], [publish]);
}

#[test]
fn what_others_published_is_left_alone() {
    let f = Fixture::off();
    let theirs = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"mac.example.ts.net:443":
        {"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}}}"#;
    f.file("serve.json", theirs);
    let plan = f.call("remote.plan", json!({ "port": f.port })).unwrap();
    assert_eq!(plan["public_url"], "https://mac.example.ts.net:8443");
    // Agreed to one address, and it would be another now: not done.
    let error = f
        .call(
            "remote.turn_on",
            json!({ "port": f.port, "tailscale": ISSUER }),
        )
        .unwrap_err();
    assert!(error.contains("another address"), "{error}");
    assert!(!f.listening());
    assert_eq!(f.calls(), Vec::<String>::new());

    // Somebody takes the port over after Knode set it up: `off` does not touch it.
    std::fs::remove_file(f.dir.path().join("serve.json")).unwrap();
    f.call(
        "remote.turn_on",
        json!({ "port": f.port, "tailscale": ISSUER }),
    )
    .unwrap();
    f.file("serve.json", theirs);
    f.call("remote.turn_off", json!({})).unwrap();
    assert_eq!(f.calls().len(), 1);
    assert!(!f.listening());
}

#[test]
fn it_says_what_is_missing() {
    let f = Fixture::off();
    let readiness = || f.call("remote.plan", json!({})).unwrap()["readiness"].clone();
    f.file("state", "NeedsLogin");
    assert_eq!(readiness(), "not_running");
    f.file("state", "Running");
    f.file("version", "1.98.8-tabc");
    assert_eq!(readiness(), "too_old");
    f.file("version", "1.104.4");
    f.file("not-allowed", "");
    let error = f
        .call(
            "remote.turn_on",
            json!({ "port": f.port, "tailscale": ISSUER }),
        )
        .unwrap_err();
    assert!(
        error.contains("https://login.tailscale.com/f/funnel"),
        "{error}"
    );
    let status = f.call("remote.status", json!({})).unwrap();
    assert_eq!(status["enabled"], false);
    assert!(!f.listening());
    std::fs::remove_file(f.dir.path().join("tailscale")).unwrap();
    assert_eq!(readiness(), "not_installed");
}

#[test]
fn a_port_in_use_is_said_and_nothing_is_published() {
    let f = Fixture::off();
    let _other = std::net::TcpListener::bind(("127.0.0.1", f.port)).unwrap();
    let error = f
        .call(
            "remote.turn_on",
            json!({ "port": f.port, "tailscale": ISSUER }),
        )
        .unwrap_err();
    assert!(error.contains("Another program uses port"), "{error}");
    assert_eq!(f.calls(), Vec::<String>::new());
}

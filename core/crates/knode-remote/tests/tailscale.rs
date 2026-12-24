//! Setting up, with a stand-in for `tailscale`: what Knode asks of it, and what it undoes.
#![cfg(unix)]

mod common;

use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use common::*;
use serde_json::json;

impl Fixture {
    fn listening(&self) -> bool {
        TcpStream::connect(("127.0.0.1", self.port)).is_ok()
    }

    fn file(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(name)).ok()
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.dir.path().join(name)).unwrap();
    }

    fn published(&self) -> bool {
        self.read("serve.json").is_some()
    }

    fn set_up(&self) {
        let on = json!({ "port": self.port, "tailscale": ISSUER });
        self.call("remote.turn_on", on).unwrap();
    }

    /// Waits for what the service does by itself, trying again every few seconds.
    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < end, "{what}: it never happened");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The port is let go. Not at once: a program another test starts at that moment holds a copy
    /// of it until it runs.
    fn until_closed(&self) {
        self.until("closed", |f| !f.listening());
    }

    /// Stops the service and puts everything back as a crash leaves it: public, and nobody
    /// listening.
    fn crash(&mut self) {
        let (serve, settings) = (self.read("serve.json"), self.read("home/remote.json"));
        self.stop();
        assert!(!self.published());
        self.file("serve.json", &serve.unwrap());
        self.file("home/remote.json", &settings.unwrap());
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
    // It was written down before.
    let recorded = f.read("recorded.json").unwrap();
    assert!(recorded.contains("\"active\": true"), "{recorded}");
    // Again: it is there already.
    f.call("remote.turn_on", on).unwrap();
    assert_eq!(f.calls().len(), 1);
    // A restart takes it away and publishes it again.
    f.restart();
    f.until("published again", Fixture::published);
    assert!(f.listening());
    let off = "funnel --https=443 off".to_string();
    assert_eq!(f.calls()[1..], [off.clone(), publish.clone()]);

    f.call("remote.turn_off", json!({})).unwrap();
    f.until_closed();
    assert_eq!(f.calls()[3..], [off]);
    f.restart();
    f.until_closed();
    // On again, as it was.
    let status = f.call("remote.turn_on", json!({})).unwrap();
    assert_eq!(status["address"], RESOURCE);
    assert_eq!(f.calls()[4..], [publish]);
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
    f.until_closed();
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
    f.until_closed();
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

#[test]
fn after_a_crash_the_next_start_takes_away_what_nobody_answers() {
    let mut f = Fixture::off();
    f.set_up();
    // Another program took the port in the meantime: nothing may lead to it.
    f.crash();
    let other = TcpListener::bind(("127.0.0.1", f.port)).unwrap();
    f.restart();
    f.until("taken away", |f| !f.published());
    let status = f.call("remote.status", json!({})).unwrap();
    assert_eq!(status["listening"], false);
    let problem = status["problem"].as_str().unwrap();
    assert!(problem.contains("Another program uses port"), "{problem}");
    // It is gone: Knode is there again.
    drop(other);
    f.restart();
    f.until("published", Fixture::published);
    // Turned off while the crash left it public.
    f.crash();
    let settings = f.read("home/remote.json").unwrap();
    let off = settings.replace("\"enabled\": true", "\"enabled\": false");
    assert_ne!(settings, off);
    f.file("home/remote.json", &off);
    f.restart();
    f.until("taken away", |f| !f.published());
    f.until_closed();
}

#[test]
fn off_is_only_said_after_tailscale_confirms_it() {
    let f = Fixture::off();
    f.set_up();
    f.file("down", "");
    let error = f.call("remote.turn_off", json!({})).unwrap_err();
    assert!(error.contains("may still be there"), "{error}");
    assert!(error.contains("Tailscale is not running"), "{error}");
    // Knode holds the port, so nobody else gets what comes in, and answers nothing.
    assert!(f.published() && f.listening());
    assert_eq!(
        f.get("/.well-known/oauth-protected-resource", &[]).status,
        404
    );
    let status = f.call("remote.status", json!({})).unwrap();
    assert_eq!(status["enabled"], false);
    assert_eq!(status["listening"], false);
    assert!(status["problem"].is_string(), "{status}");
    // It goes on by itself when Tailscale is back.
    f.remove("down");
    f.until("taken away", |f| !f.published() && !f.listening());
    f.call("remote.turn_off", json!({})).unwrap();
}

#[test]
fn off_says_when_something_else_still_leads_to_knode() {
    let f = Fixture::off();
    f.set_up();
    let served = f.read("serve.json").unwrap();
    let more = served.replace(
        "\"Handlers\":{",
        "\"Handlers\":{\"/blog\":{\"Path\":\"/srv\"},",
    );
    assert_ne!(served, more);
    f.file("serve.json", &more);
    let error = f.call("remote.turn_off", json!({})).unwrap_err();
    assert!(error.contains("443 still leads to Knode"), "{error}");
    assert_eq!(f.calls().len(), 1, "what others serve is not touched");
}

#[test]
fn a_start_before_tailscale_publishes_when_it_comes() {
    let mut f = Fixture::off();
    f.set_up();
    f.stop();
    f.file("down", "");
    f.restart();
    let problem = |f: &Fixture| f.call("remote.status", json!({})).unwrap()["problem"].clone();
    f.until("said", |f| problem(f).is_string());
    let said = problem(&f).to_string();
    assert!(said.contains("cannot reach this address yet"), "{said}");
    f.remove("down");
    f.until("published", Fixture::published);
    f.until("no problem", |f| problem(f).is_null());
}

#[test]
fn unreadable_settings_never_count_as_off() {
    let mut f = Fixture::off();
    f.set_up();
    f.stop();
    f.file("home/remote.json", "{");
    f.restart();
    let error = f.call("remote.turn_off", json!({})).unwrap_err();
    assert!(error.contains("remote.json is not valid"), "{error}");
    assert!(error.contains("tailscale funnel status"), "{error}");
    assert_eq!(f.read("home/remote.json").unwrap(), "{");
}

#[test]
fn another_port_keeps_the_address() {
    let f = Fixture::off();
    f.set_up();
    let next = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = next.local_addr().unwrap().port();
    let on = json!({ "port": port, "tailscale": ISSUER });
    // Taken: everything stays as it was.
    f.call("remote.turn_on", on.clone()).unwrap_err();
    f.until("published again", Fixture::published);
    assert!(f.listening());
    drop(next);
    f.call("remote.turn_on", on).unwrap();
    f.until_closed();
    let served = f.read("serve.json").unwrap();
    assert!(served.contains(&format!("127.0.0.1:{port}")), "{served}");
}

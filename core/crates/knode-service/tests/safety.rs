//! What the second review of sync found around the engine: what a person does on their computer
//! reaches nobody by itself, and stopping never waits for a server. They run a real server, and are
//! skipped without `KNODE_CLOUD_BIN`.

#[allow(dead_code)]
#[path = "../../knode-sync/tests/common/cloud.rs"]
mod cloud;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cloud::{Server, program};
use knode_format::{NewNode, Provenance, Space, setting_keys};
use knode_service::keys::MemoryKeyStore;
use knode_service::{
    Agent, CaptureOptions, Carrier, Client, Config, Error, FolderInput, InviteCapture,
    ServiceHandle, SyncOptions, SyncState, WatchOptions, start,
};
use serde_json::json;

struct Device {
    service: Option<ServiceHandle>,
    client: Client,
    home: PathBuf,
}

impl Device {
    fn new(dir: &Path, name: &str) -> Device {
        Device::with(dir, name, None)
    }

    /// One that captures the sessions in the folder `sessions`, into its own space.
    fn with(dir: &Path, name: &str, sessions: Option<&Path>) -> Device {
        let home = dir.join(name);
        let options = SyncOptions {
            every: Duration::from_millis(50),
            backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
            listen: Duration::from_secs(2),
            secrets: Some(Arc::new(MemoryKeyStore::new())),
        };
        let mut config = Config::new(&home).with_sync(options);
        if let Some(sessions) = sessions {
            fs::create_dir_all(sessions).unwrap();
            fs::create_dir_all(&home).unwrap();
            let own = home.join("Own.knode");
            let mut space = Space::create(&own, "Own").unwrap();
            let on = setting_keys::CAPTURE_ENABLED;
            space.set_setting(on, Some("on"), &person()).unwrap();
            let text = format!("default_space = {:?}\n", fs::canonicalize(&own).unwrap());
            fs::write(home.join("config.toml"), text).unwrap();
            config = config.with_capture(CaptureOptions {
                roots: Some(vec![(Agent::ClaudeCode, sessions.to_owned())]),
                watch: WatchOptions {
                    quiet: Duration::from_millis(100),
                    max_delay: Duration::from_millis(500),
                    rescan: None,
                },
                settings_poll: Duration::from_millis(50),
            });
        }
        let service = start(config).unwrap();
        let client = Client::connect(service.socket_path()).unwrap();
        Device {
            service: Some(service),
            client,
            home: fs::canonicalize(home).unwrap(),
        }
    }

    fn space(&self) -> PathBuf {
        self.home.join("Garden.knode")
    }

    /// Whether a note of a space says something.
    fn says(&self, space: &Path, text: &str) -> bool {
        let found = self.client.recent(space, 100).unwrap();
        found.iter().any(|n| {
            let node = self.client.get_node(space, &n.id).unwrap();
            node.is_some_and(|n| n.body.contains(text))
        })
    }

    fn own(&self) -> PathBuf {
        self.home.join("Own.knode")
    }

    fn write(&self, title: &str) -> Result<knode_format::Node, Error> {
        self.client
            .create_node(self.space(), NewNode::note(title, "Text"), &person())
    }

    fn bring(&self) {
        until("the space to be given", || {
            let there = self.client.sync_spaces(None).unwrap();
            there.iter().any(|s| !s.waiting && s.name == "Garden")
        });
        let id = self.client.sync_spaces(None).unwrap()[0].id.clone();
        self.client.sync_bring(&id, self.space(), None).unwrap();
        until("the first round", || self.state() == SyncState::UpToDate);
    }

    fn state(&self) -> SyncState {
        self.client.sync_status().unwrap().spaces[0].state
    }

    fn role(&self) -> Option<String> {
        self.client.sync_status().unwrap().spaces[0].role.clone()
    }

    fn account(&self) -> String {
        self.client.sync_status().unwrap().account.unwrap()
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            let _ = service.stop();
        }
    }
}

fn person() -> Provenance {
    Provenance::person("user")
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(30), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One Claude Code record of a user or assistant message.
fn record(project: &str, session: &str, role: &str, minute: u32, text: &str) -> String {
    record_at(
        project,
        session,
        role,
        minute,
        &format!("2026-01-02T10:{minute:02}:00.000Z"),
        text,
    )
}

/// A record of a session held now, after anything a test turned on.
fn record_now(project: &str, session: &str, role: &str, minute: u32, text: &str) -> String {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    record_at(project, session, role, minute, &now, text)
}

fn record_at(
    project: &str,
    session: &str,
    role: &str,
    minute: u32,
    timestamp: &str,
    text: &str,
) -> String {
    let message = if role == "assistant" {
        json!({"role": "assistant", "model": "claude-example-2",
               "content": [{"type": "text", "text": text}]})
    } else {
        json!({"role": "user", "content": text})
    };
    let line = json!({
        "type": role, "sessionId": session, "cwd": project, "gitBranch": "main",
        "isSidechain": false, "uuid": format!("{role}-{minute}"),
        "timestamp": timestamp, "message": message,
    });
    format!("{line}\n")
}

fn append(path: &Path, text: &str) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

/// A session file of one question and its answer.
fn talk(sessions: &Path, project: &str, session: &str, old: bool, text: &str) {
    let folder = sessions.join(project.replace('/', "-"));
    fs::create_dir_all(&folder).unwrap();
    let made = if old { record } else { record_now };
    let lines =
        made(project, session, "user", 1, text) + &made(project, session, "assistant", 2, "ok");
    append(&folder.join(format!("{session}.jsonl")), &lines);
}

/// Time for anything that should not happen to happen.
fn a_while() {
    std::thread::sleep(Duration::from_secs(2));
}

fn folder(path: &str) -> FolderInput {
    FolderInput {
        id: None,
        kind: "project".into(),
        path: path.into(),
        capture: true,
        rules: json!({}),
    }
}

#[test]
fn joining_a_space_sends_nobody_a_conversation() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let url = server.url();
    let ada = Device::new(dir, "ada");
    let sessions = dir.join("sessions");
    let grace = Device::with(dir, "grace", Some(&sessions));
    let app = format!("{}/knode-safety-app", std::env::var("HOME").unwrap());

    ada.client.create_space(ada.space(), "Garden").unwrap();
    ada.client
        .set_folder(ada.space(), &folder(&app), &person())
        .unwrap();
    let carrier = Carrier::Cloud { url };
    ada.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    ada.client.sync_add(ada.space(), None).unwrap();
    until("the first round", || ada.state() == SyncState::UpToDate);

    talk(&sessions, &app, "s1", true, "AN OLD TALK");
    until("her own space", || grace.says(&grace.own(), "AN OLD TALK"));
    let made = ada.client.team_invite(ada.space(), "editor", None).unwrap();
    grace.client.team_accept(&made.link, Some("Grace")).unwrap();
    grace.bring();
    until("the folder", || {
        !grace.client.folders(grace.space()).unwrap().is_empty()
    });
    talk(&sessions, &app, "s2", false, "A NEW TALK");
    until("her own space", || grace.says(&grace.own(), "A NEW TALK"));
    a_while();
    assert!(!grace.says(&grace.space(), "TALK"));
    assert!(!ada.says(&ada.space(), "TALK"));

    // She turns it on: the space first, and then the folder, which is Ada's.
    let key = setting_keys::CAPTURE_ENABLED;
    grace
        .client
        .set_setting(grace.space(), key, Some("on"), &person())
        .unwrap();
    talk(&sessions, &app, "s3", false, "BEFORE THE FOLDER");
    until("her own space", || {
        grace.says(&grace.own(), "BEFORE THE FOLDER")
    });
    grace
        .client
        .set_folder(grace.space(), &folder(&app), &person())
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    talk(&sessions, &app, "s4", false, "SHARED ON PURPOSE");
    until("the shared space", || {
        ada.says(&ada.space(), "SHARED ON PURPOSE")
    });
    a_while();
    assert!(!ada.says(&ada.space(), "TALK"));
    assert!(!ada.says(&ada.space(), "BEFORE THE FOLDER"));

    // As a reader, everything goes to her own space again.
    let account = grace.account();
    ada.client
        .team_set_role(ada.space(), &account, "reader")
        .unwrap();
    until("the role", || grace.role().as_deref() == Some("reader"));
    talk(&sessions, &app, "s5", false, "AS A READER");
    talk(
        &sessions,
        "/Users/example/other",
        "s6",
        false,
        "ANOTHER PROJECT",
    );
    until("her own space", || {
        grace.says(&grace.own(), "AS A READER") && grace.says(&grace.own(), "ANOTHER PROJECT")
    });
}

#[test]
fn inviting_someone_stops_capture_until_it_is_confirmed() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let sessions = dir.join("sessions");
    let ada = Device::with(dir, "ada", Some(&sessions));
    talk(&sessions, "/Users/example/app", "s1", false, "BY MYSELF");
    until("the capture", || ada.says(&ada.own(), "BY MYSELF"));
    let carrier = Carrier::Cloud { url: server.url() };
    ada.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    ada.client.sync_add(ada.own(), None).unwrap();
    until("the first round", || ada.state() == SyncState::UpToDate);

    let made = ada.client.team_invite(ada.own(), "editor", None).unwrap();
    assert_eq!(made.capture, InviteCapture::Stopped);
    assert!(ada.client.open_space(ada.own()).unwrap().capture_asks);
    talk(
        &sessions,
        "/Users/example/app",
        "s2",
        false,
        "AFTER THE INVITE",
    );
    a_while();
    assert!(!ada.says(&ada.own(), "AFTER THE INVITE"));
    let made = ada.client.team_invite(ada.own(), "editor", None).unwrap();
    assert_eq!(made.capture, InviteCapture::Off);

    let key = setting_keys::CAPTURE_ENABLED;
    ada.client
        .set_setting(ada.own(), key, Some("on"), &person())
        .unwrap();
    std::thread::sleep(Duration::from_millis(5));
    talk(&sessions, "/Users/example/app", "s3", false, "CONFIRMED");
    until("the capture", || ada.says(&ada.own(), "CONFIRMED"));
    assert!(!ada.says(&ada.own(), "AFTER THE INVITE"));
    let made = ada.client.team_invite(ada.own(), "editor", None).unwrap();
    assert_eq!(made.capture, InviteCapture::On);
}

#[test]
fn stopping_does_not_wait_for_a_server_that_never_answers() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let mac = Device::new(dir, "mac");
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let carrier = Carrier::Cloud { url: server.url() };
    mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);
    server.kill();
    let port = server.port;
    std::thread::spawn(move || {
        let listener = loop {
            if let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", port)) {
                break listener;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let _held: Vec<_> = listener.incoming().collect();
    });
    until("a round that waits", || {
        mac.write("Local").unwrap();
        mac.state() == SyncState::Syncing
    });
    a_while();
    let started = Instant::now();
    let status = mac.client.sync_remove(mac.space()).unwrap();
    assert!(status.spaces.is_empty());
    assert!(started.elapsed() < Duration::from_secs(3));
    mac.client.sync_stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(mac.client.sync_status().unwrap().carriers, []);
    let space = Space::open(mac.space()).unwrap();
    assert_eq!(space.sync_device().unwrap(), None);
    mac.write("Still mine").unwrap();
}

#[test]
fn a_space_that_was_being_brought_can_be_brought_again() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (mac, laptop) = (Device::new(dir, "mac"), Device::new(dir, "laptop"));
    mac.client.create_space(mac.space(), "Garden").unwrap();
    let carrier = Carrier::Cloud { url: server.url() };
    let made = mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
    mac.client.sync_add(mac.space(), None).unwrap();
    until("the first round", || mac.state() == SyncState::UpToDate);
    laptop
        .client
        .sync_join(&carrier, made.phrase.as_deref())
        .unwrap();
    // As the service leaves it when it stops in the middle.
    let id = mac.client.sync_spaces(None).unwrap()[0].id.clone();
    drop(Space::create_with_id(laptop.space(), "Garden", &id).unwrap());
    laptop.bring();
}

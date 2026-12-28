//! Two services, each with its own Knode home, that share spaces through a folder.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use knode_format::{GrantLevel, NewNode, Provenance, setting_keys};
use knode_service::keys::{KeyStore, MemoryKeyStore, fingerprint, generate_key};
use knode_service::protocol::codes;
use knode_service::{
    Carrier, Client, Config, Error, Event, SYNC_FILE, ServiceHandle, SyncOptions, SyncState,
    SyncStatus, start,
};
use serde_json::json;
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(20);

fn ada() -> Provenance {
    Provenance::person("Ada")
}

struct Device {
    home: PathBuf,
    secrets: Arc<MemoryKeyStore>,
    service: Option<ServiceHandle>,
    client: Client,
}

fn serve(home: &Path, secrets: &Arc<MemoryKeyStore>) -> (ServiceHandle, Client) {
    serve_with(home, secrets, Duration::from_millis(400))
}

fn serve_with(
    home: &Path,
    secrets: &Arc<MemoryKeyStore>,
    max_backoff: Duration,
) -> (ServiceHandle, Client) {
    let options = SyncOptions {
        every: Duration::from_millis(50),
        backoff: Duration::from_millis(100).max(max_backoff / 4),
        max_backoff,
        listen: Duration::from_millis(300),
        secrets: Some(secrets.clone()),
    };
    let service = start(Config::new(home).with_sync(options)).unwrap();
    let client = Client::connect(service.socket_path()).unwrap();
    (service, client)
}

impl Device {
    fn new(dir: &Path, name: &str) -> Device {
        let home = dir.join(name);
        let secrets = Arc::new(MemoryKeyStore::new());
        let (service, client) = serve(&home, &secrets);
        Device {
            home,
            secrets,
            service: Some(service),
            client,
        }
    }

    fn restart(&mut self) {
        self.service.take().unwrap().stop().unwrap();
        let (service, client) = serve(&self.home, &self.secrets);
        self.service = Some(service);
        self.client = client;
    }

    fn space(&self) -> PathBuf {
        fs::canonicalize(&self.home).unwrap().join("Work.knode")
    }

    fn titles(&self) -> Vec<String> {
        let mut titles: Vec<String> = self
            .client
            .recent(self.space(), 100)
            .unwrap()
            .into_iter()
            .map(|n| n.title)
            .collect();
        titles.sort();
        titles
    }

    fn write(&self, title: &str, body: &str) -> knode_format::Node {
        self.client
            .create_node(self.space(), NewNode::note(title, body), &ada())
            .unwrap()
    }

    fn state(&self) -> SyncState {
        self.client.sync_status().unwrap().spaces[0].state
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn error(result: Result<impl std::fmt::Debug, Error>) -> knode_service::RpcError {
    match result {
        Err(Error::Rpc(e)) => e,
        other => panic!("expected an error from the service, got {other:?}"),
    }
}

/// Two devices with the space "Work" on both.
fn two() -> (TempDir, Carrier, Device, Device, String) {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    fs::create_dir(&shared).unwrap();
    let carrier = Carrier::Folder { path: shared };
    let one = Device::new(dir.path(), "one");
    let two = Device::new(dir.path(), "two");
    one.client.create_space(one.space(), "Work").unwrap();
    one.write("Harvest plan", "Plums first, then [[Pears]].");
    let set_up = one.client.sync_set_up(&carrier, None, None).unwrap();
    let phrase = set_up.phrase.unwrap();
    assert_eq!(phrase.split(' ').count(), 24);
    one.client.sync_add(one.space(), None).unwrap();
    until("the first round", || one.state() == SyncState::UpToDate);

    two.client.sync_join(&carrier, Some(&phrase)).unwrap();
    let carried = two.client.sync_spaces(None).unwrap();
    assert_eq!(carried.len(), 1);
    assert_eq!(
        (carried[0].name.as_str(), &carried[0].space),
        ("Work", &None)
    );
    two.client
        .sync_bring(&carried[0].id, two.space(), None)
        .unwrap();
    until("the space on the second device", || {
        two.titles() == ["Harvest plan"]
    });
    (dir, carrier, one, two, phrase)
}

#[test]
fn two_services_share_a_space_through_a_folder() {
    let (dir, _, mut one, two, phrase) = two();
    let events = two.client.subscribe(Some(&two.space())).unwrap();

    let pears = one.write("Pears", "They keep until January.");
    until("a new note", || two.titles() == ["Harvest plan", "Pears"]);
    until(
        "the event of the new note",
        || matches!(events.recv_timeout(WAIT), Some(Event::Changed(c)) if c.node_id == pears.id),
    );
    let there = two
        .client
        .get_node(two.space(), &pears.id)
        .unwrap()
        .unwrap();
    assert_eq!(there.body, "They keep until January.");
    let history = two.client.history(two.space(), &pears.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].changed_by.actor, "Ada");
    let backlinks = two.client.backlinks(two.space(), &pears.id).unwrap();
    assert_eq!(backlinks.len(), 1);
    let found = two
        .client
        .call("search", json!({"space": two.space(), "query": "January"}))
        .unwrap();
    assert!(found.to_string().contains("Pears"));

    // Back, with a new name and an icon.
    two.client
        .rename_space(two.space(), "Orchard", &ada())
        .unwrap();
    two.client
        .set_setting(two.space(), setting_keys::SPACE_ICON, Some("🌱"), &ada())
        .unwrap();
    until("the name", || {
        one.client.open_space(one.space()).unwrap().name == "Orchard"
    });
    until("the icon", || {
        let settings = one.client.settings(one.space()).unwrap();
        settings.get(setting_keys::SPACE_ICON).map(String::as_str) == Some("🌱")
    });

    // What is written while a service is stopped, and after it starts again, arrives.
    one.restart();
    one.write("After a restart", "Still here.");
    until("a note after a restart", || {
        two.titles().contains(&"After a restart".to_owned())
    });

    // Nothing to read in the folder, and no secret in the home. A shorter word may come up by chance.
    let words = ["Harvest", "Plums", "January", "Pears", "Orchard"];
    let mut files = vec![dir.path().join("shared")];
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        for word in words {
            assert!(
                !bytes.windows(word.len()).any(|w| w == word.as_bytes()),
                "{word} can be read in {}",
                path.display()
            );
        }
    }
    let kept = fs::read_to_string(one.home.join(SYNC_FILE)).unwrap();
    assert!(
        !phrase
            .split(' ')
            .any(|word| kept.contains(&format!("{word} ")))
    );
    assert_eq!(one.client.sync_phrase().unwrap(), phrase);
}

#[test]
fn a_carrier_that_goes_away_is_tried_again() {
    let (dir, _, one, two, _) = two();
    let (shared, away) = (dir.path().join("shared"), dir.path().join("away"));
    fs::rename(&shared, &away).unwrap();
    one.write("On the train", "No network.");
    two.write("On the plane", "No network either.");
    until("offline", || {
        one.state() == SyncState::Offline && two.state() == SyncState::Offline
    });
    assert!(one.client.sync_status().unwrap().spaces[0].error.is_some());
    assert!(!shared.exists(), "an unplugged disk is not made again");
    fs::rename(&away, &shared).unwrap();
    let all = ["Harvest plan", "On the plane", "On the train"];
    until("both notes on both", || {
        one.titles() == all && two.titles() == all
    });
    until("no error left", || {
        let status = one.client.sync_status().unwrap();
        status.spaces[0].state == SyncState::UpToDate && status.spaces[0].error.is_none()
    });
}

#[test]
fn an_attached_file_comes_when_it_is_asked_for() {
    let (dir, _, one, two, _) = two();
    let file = dir.path().join("basket.txt");
    fs::write(&file, "twelve baskets").unwrap();
    let node = one.write("Baskets", "");
    let mut space = knode_format::Space::open(one.space()).unwrap();
    let hash = space.attach_file(&node.id, &file, &ada()).unwrap().hash;
    until("the row of the file", || {
        two.client.sync_status().unwrap().spaces[0].missing_files == 1
    });
    until("the file", || {
        two.client.sync_fetch(two.space(), &hash).unwrap()
    });
    let there = knode_format::Space::open(two.space()).unwrap();
    let path = there.blob_path(&hash).unwrap().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"twelve baskets");
    assert_eq!(two.client.sync_status().unwrap().spaces[0].missing_files, 0);
}

#[test]
fn a_space_stops_syncing_and_keeps_its_content() {
    let (_dir, carrier, one, two, phrase) = two();
    assert!(
        two.client
            .sync_remove(two.space())
            .unwrap()
            .spaces
            .is_empty()
    );
    one.write("Only here", "");
    until("sent", || {
        one.state() == SyncState::UpToDate
            && one.client.sync_status().unwrap().spaces[0].to_send == 0
    });
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(two.titles(), ["Harvest plan"]);
    two.write("Also here", "");

    // Added again, both are merged.
    two.client.sync_add(two.space(), None).unwrap();
    let all = ["Also here", "Harvest plan", "Only here"];
    until("both merged", || one.titles() == all && two.titles() == all);

    assert_eq!(two.client.sync_stop().unwrap(), SyncStatus::default());
    assert!(!two.home.join(SYNC_FILE).exists());
    assert_eq!(two.secrets.get("_sync").unwrap(), None);
    assert_eq!(two.titles(), all);
    let e = error(two.client.sync_add(two.space(), None));
    assert_eq!((e.code, e.kind()), (codes::SYNC, Some("sync")));
    two.client.sync_join(&carrier, Some(&phrase)).unwrap();
    two.client.sync_add(two.space(), None).unwrap();
    until("up to date again", || two.state() == SyncState::UpToDate);
    assert_eq!(two.titles(), all);
}

#[test]
fn a_wrong_phrase_or_folder_sets_nothing_up() {
    let (dir, carrier, _one, _two, _) = two();
    let other = Device::new(dir.path(), "other");
    let wrong = "abandon ".repeat(23) + "about";
    assert_eq!(
        error(other.client.sync_join(&carrier, Some(&wrong))).kind(),
        Some("sync_key")
    );
    let stranger = knode_sync::keys::Person::generate().phrase().to_string();
    let e = error(other.client.sync_join(&carrier, Some(&stranger)));
    assert!(e.message.contains("nothing for this recovery phrase"));
    assert!(!e.message.contains(&stranger));
    let nowhere = Carrier::Folder {
        path: dir.path().join("nowhere"),
    };
    error(other.client.sync_set_up(&nowhere, None, None));
    assert_eq!(other.client.sync_status().unwrap(), SyncStatus::default());
    assert_eq!(other.secrets.get("_sync").unwrap(), None);
    assert!(!other.home.join(SYNC_FILE).exists());
}

#[test]
fn agents_cannot_touch_sync() {
    let (_dir, _, one, _two, _) = two();
    let key = generate_key().unwrap();
    one.client
        .add_agent("writer", "claude-code", &fingerprint(&key), &ada())
        .unwrap();
    one.client
        .set_grant("writer", one.space(), GrantLevel::Write, &ada())
        .unwrap();
    let agent =
        Client::connect_as_agent(one.service.as_ref().unwrap().socket_path(), &key).unwrap();
    for method in [
        "sync.status",
        "sync.set_up",
        "sync.join",
        "sync.phrase",
        "sync.spaces",
        "sync.add",
        "sync.bring",
        "sync.remove",
        "sync.now",
        "sync.fetch",
        "sync.kept_seen",
        "sync.stop",
        "sync.devices",
        "sync.sign_out",
        "sync.name",
        "devices.host",
        "devices.host_start",
        "devices.host_stop",
        "devices.host_clear",
        "devices.connect",
        "devices.connecting",
        "devices.approve",
        "devices.refuse",
        "devices.join",
        "devices.accept",
        "devices.list",
        "devices.remove",
        "devices.rename",
        "team.people",
        "team.invite",
        "team.invites",
        "team.cancel_invite",
        "team.look",
        "team.accept",
        "team.let_in",
        "team.set_role",
        "team.remove",
        "team.change_key",
        "team.leave",
        "team.pass_ownership",
        "team.authors",
        "share.create",
        "share.showing",
        "share.list",
        "share.revoke",
    ] {
        let params = json!({ "space": one.space() });
        let e = error(agent.call(method, params));
        assert_eq!(e.code, codes::FORBIDDEN, "{method}: {}", e.message);
    }
}

#[test]
fn a_home_without_sync_stays_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let one = Device::new(dir.path(), "one");
    one.client.create_space(one.space(), "Work").unwrap();
    one.write("Harvest plan", "");
    assert_eq!(one.client.sync_status().unwrap(), SyncStatus::default());
    assert!(!one.home.join(SYNC_FILE).exists());
    let space = knode_format::Space::open(one.space()).unwrap();
    assert_eq!(space.sync_device().unwrap(), None);
    assert!(!space.has_local_changes().unwrap());
}

#[test]
fn an_open_editor_and_a_live_folder_get_what_the_other_device_writes() {
    let (dir, _, one, two, _) = two();
    let folder = dir.path().join("notes");
    two.client
        .set_markdown_folder(two.space(), Some(&folder), &ada())
        .unwrap();
    let note = one.write("Letter", "Dear Grace");
    let file = folder.join("Letter.md");
    until("the file in the live folder", || {
        fs::read_to_string(&file).is_ok_and(|text| text.contains("Dear Grace"))
    });
    let open = two.client.open_doc(two.space(), &note.id).unwrap();
    assert_eq!(open.text, "Dear Grace");

    one.client
        .write_doc(one.space(), &note.id, None, "Dear Grace, hello", &ada())
        .unwrap();
    until("the edit in the editor", || {
        two.client.open_doc(two.space(), &note.id).unwrap().text == "Dear Grace, hello"
    });
    until("the edit in the file", || {
        fs::read_to_string(&file).is_ok_and(|text| text.contains("hello"))
    });
    fs::write(
        &file,
        fs::read_to_string(&file)
            .unwrap()
            .replace("hello", "hello and goodbye"),
    )
    .unwrap();
    until("the edit of the file", || {
        let node = one.client.get_node(one.space(), &note.id).unwrap().unwrap();
        node.body.contains("goodbye")
    });
}

#[test]
fn after_an_error_it_waits_and_a_person_need_not() {
    let (dir, _, mut one, _two, _) = two();
    one.service.take().unwrap().stop().unwrap();
    let (service, client) = serve_with(&one.home, &one.secrets, Duration::from_secs(240));
    (one.service, one.client) = (Some(service), client);
    until("a good round", || one.state() == SyncState::UpToDate);
    let (shared, away) = (dir.path().join("shared"), dir.path().join("away"));
    fs::rename(&shared, &away).unwrap();
    one.write("On the train", "No network.");
    until("offline", || one.state() == SyncState::Offline);
    fs::rename(&away, &shared).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        one.state(),
        SyncState::Offline,
        "it is not tried all the time"
    );
    one.client.sync_now().unwrap();
    until("the round someone asked for", || {
        one.state() == SyncState::UpToDate
    });
}

#[test]
fn what_has_not_arrived_is_not_up_to_date() {
    let (dir, _, mut one, two, _) = two();
    two.client.sync_remove(two.space()).unwrap();
    let updates = || {
        let mut files = vec![dir.path().join("shared")];
        let mut updates = Vec::new();
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            } else if path.extension().is_some_and(|e| e == "tmp") {
                // Still being written.
            } else if path.components().any(|c| c.as_os_str() == "updates") {
                updates.push(path);
            }
        }
        updates.sort();
        updates
    };
    // What the service says is not enough: right after a change it has not seen it yet.
    for title in ["Second", "Third"] {
        let before = updates().len();
        one.write(title, "");
        until("sent", || {
            updates().len() > before && one.state() == SyncState::UpToDate
        });
    }
    // Whoever sent them is off, or it would see the broken one and send it again.
    one.service.take().unwrap().stop().unwrap();
    // Another program is still downloading one of the updates.
    let updates = updates();
    let late = updates.first().unwrap();
    let whole = fs::read(late).unwrap();
    fs::write(late, &whole[..whole.len() / 2]).unwrap();
    two.client.sync_add(two.space(), None).unwrap();
    until("incomplete", || two.state() == SyncState::Incomplete);
    let status = two.client.sync_status().unwrap();
    assert!(status.spaces[0].missing + status.spaces[0].waiting > 0);
    fs::write(late, &whole).unwrap();
    until("whole", || two.state() == SyncState::UpToDate);
    assert_eq!(two.titles(), ["Harvest plan", "Second", "Third"]);
}

#[test]
fn sync_stops_and_starts_in_the_middle_of_a_long_round() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    fs::create_dir(&shared).unwrap();
    let carrier = Carrier::Folder { path: shared };
    let mut one = Device::new(dir.path(), "one");
    one.client.create_space(one.space(), "Work").unwrap();
    let count = 1000;
    let mut space = knode_format::Space::open(one.space()).unwrap();
    for n in 0..count {
        let note = NewNode::note(format!("Note {n}"), "word ".repeat(50));
        space.create_node(note, &ada()).unwrap();
    }
    drop(space);
    let phrase = one.client.sync_set_up(&carrier, None, None).unwrap().phrase;
    let phrase = phrase.unwrap();
    one.client.sync_add(one.space(), None).unwrap();
    until("the first round", || one.state() == SyncState::Syncing);

    // The service stops and starts, and then the person takes the space out and puts it back.
    let start = Instant::now();
    one.restart();
    assert!(start.elapsed() < Duration::from_secs(8));
    one.client.sync_remove(one.space()).unwrap();
    one.client.sync_add(one.space(), None).unwrap();
    one.write("In the middle", "");
    until("up to date", || one.state() == SyncState::UpToDate);

    let two = Device::new(dir.path(), "two");
    two.client.sync_join(&carrier, Some(&phrase)).unwrap();
    let id = two.client.sync_spaces(None).unwrap()[0].id.clone();
    two.client.sync_bring(&id, two.space(), None).unwrap();
    let nodes = |device: &Device| {
        let space = knode_format::Space::open(device.space()).unwrap();
        space.node_count().unwrap()
    };
    until("everything on both", || {
        nodes(&two) == count + 1 && two.state() == SyncState::UpToDate
    });
    assert_eq!(nodes(&one), count + 1);
}

/// The service of `one`, in a process that is killed: it writes until then.
fn run_until_killed(home: &Path, phrase: &str) {
    let secrets = Arc::new(MemoryKeyStore::new());
    secrets.set("_sync", phrase).unwrap();
    let (_service, client) = serve(home, &secrets);
    let space = fs::canonicalize(home).unwrap().join("Work.knode");
    for n in 0..u32::MAX {
        let title = format!("{} {n}", std::process::id());
        client
            .create_node(&space, NewNode::note(&title, "word ".repeat(200)), &ada())
            .unwrap();
        println!("wrote {title}");
    }
}

#[test]
fn a_service_that_is_killed_goes_on_when_it_starts_again() {
    if let Ok(home) = std::env::var("KNODE_SERVICE_KILLED") {
        let phrase = std::env::var("KNODE_SERVICE_KILLED_PHRASE").unwrap();
        return run_until_killed(Path::new(&home), &phrase);
    }
    let (_dir, _, mut one, two, phrase) = two();
    one.service.take().unwrap().stop().unwrap();
    let device = || {
        let space = knode_format::Space::open(one.space()).unwrap();
        space.sync_device().unwrap()
    };
    let before = device();
    let mut written = Vec::new();
    for n in 0..5 {
        let mut program = Command::new(std::env::current_exe().unwrap())
            .args([
                "a_service_that_is_killed_goes_on_when_it_starts_again",
                "--exact",
                "--nocapture",
            ])
            .env("KNODE_SERVICE_KILLED", &one.home)
            .env("KNODE_SERVICE_KILLED_PHRASE", &phrase)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(program.stdout.take().unwrap()).lines();
        let mut note = |line: &str| match line.split_once("wrote ") {
            Some((_, title)) => {
                written.push(title.to_owned());
                true
            }
            None => false,
        };
        while !note(&said.next().expect("the service works").unwrap()) {}
        std::thread::sleep(Duration::from_millis(100 + n * 90));
        program.kill().unwrap();
        program.wait().unwrap();
        for line in said.map_while(Result::ok) {
            note(&line);
        }
    }
    let (service, client) = serve(&one.home, &one.secrets);
    (one.service, one.client) = (Some(service), client);
    let there = |device: &Device| {
        let space = knode_format::Space::open(device.space()).unwrap();
        let has = |title: &String| !space.find_by_title(title).unwrap().is_empty();
        written.iter().all(has)
    };
    assert!(there(&one));
    until("everything on the other device", || there(&two));
    until("up to date", || {
        one.state() == SyncState::UpToDate && two.state() == SyncState::UpToDate
    });
    let space = knode_format::Space::open(one.space()).unwrap();
    assert_eq!(space.sync_device().unwrap(), before, "it is no copy");
}

#[test]
fn a_damaged_setup_keeps_the_account() {
    let (_dir, carrier, mut one, _two, phrase) = two();
    one.service.take().unwrap().stop().unwrap();
    fs::write(one.home.join(SYNC_FILE), "{ damaged").unwrap();
    let (service, client) = serve(&one.home, &one.secrets);
    (one.service, one.client) = (Some(service), client);

    let status = one.client.sync_status().unwrap();
    assert!(status.error.unwrap().contains("cannot be read"));
    let refused = error(one.client.sync_set_up(&carrier, None, None));
    assert!(refused.message.contains("cannot be read"), "{refused:?}");
    error(one.client.sync_join(&carrier, Some(&phrase)));
    assert_eq!(one.client.sync_phrase().unwrap(), phrase);

    one.client.sync_stop().unwrap();
    assert_eq!(one.client.sync_status().unwrap(), SyncStatus::default());
    one.client.sync_join(&carrier, Some(&phrase)).unwrap();
    one.client.sync_add(one.space(), None).unwrap();
    until("the round after", || one.state() == SyncState::UpToDate);
    assert_eq!(one.titles(), ["Harvest plan"]);
}

#[test]
fn a_space_left_half_way_syncs_again() {
    let (_dir, _, mut one, two, _) = two();
    one.service.take().unwrap().stop().unwrap();
    // It was starting again from the log of another device when the program was killed.
    let mut space = knode_format::Space::open(one.space()).unwrap();
    space.set_starts_sync_again(true).unwrap();
    space.disable_sync().unwrap();
    drop(space);
    let (service, client) = serve(&one.home, &one.secrets);
    (one.service, one.client) = (Some(service), client);
    one.write("After that", "");
    until("the note on the second device", || {
        two.titles() == ["After that", "Harvest plan"]
    });
    until("up to date", || one.state() == SyncState::UpToDate);
}

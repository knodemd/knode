//! Several carriers on one device: folders, which need nothing else, and servers with a real
//! `knode-cloud`. What needs one is skipped, with a message, when `KNODE_CLOUD_BIN` does not say
//! where it is.

#[allow(dead_code)]
#[path = "../../knode-sync/tests/common/cloud.rs"]
mod cloud;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cloud::{Server, program};
use knode_format::{NewNode, NodeUpdate, Provenance};
use knode_service::keys::MemoryKeyStore;
use knode_service::protocol::codes;
use knode_service::{
    Carrier, Client, Config, Error, RpcError, ServiceHandle, SyncOptions, SyncState, SyncStatus,
    SyncedSpace, start,
};

struct Device {
    service: Option<ServiceHandle>,
    client: Client,
    home: PathBuf,
    secrets: Arc<MemoryKeyStore>,
}

fn serve(home: &Path, secrets: &Arc<MemoryKeyStore>) -> (ServiceHandle, Client) {
    let options = SyncOptions {
        every: Duration::from_millis(50),
        backoff: Duration::from_millis(100),
        max_backoff: Duration::from_millis(400),
        listen: Duration::from_secs(2),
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
            service: Some(service),
            client,
            home: fs::canonicalize(home).unwrap(),
            secrets,
        }
    }

    fn restart(&mut self) {
        self.service.take().unwrap().stop().unwrap();
        let (service, client) = serve(&self.home, &self.secrets);
        (self.service, self.client) = (Some(service), client);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.join(format!("{name}.knode"))
    }

    fn make(&self, name: &str) -> PathBuf {
        self.client.create_space(self.path(name), name).unwrap();
        self.path(name)
    }

    fn write(&self, space: &str, title: &str) {
        self.client
            .create_node(
                self.path(space),
                NewNode::note(title, "Text"),
                &Provenance::person("user"),
            )
            .unwrap();
    }

    fn has(&self, space: &str, title: &str) -> bool {
        let found = self.client.recent(self.path(space), 100).unwrap();
        found.iter().any(|n| n.title == title)
    }

    fn status(&self) -> SyncStatus {
        self.client.sync_status().unwrap()
    }

    fn synced(&self, space: &str) -> SyncedSpace {
        let path = self.path(space);
        let mut spaces = self.status().spaces.into_iter();
        spaces.find(|s| s.space == path).unwrap()
    }

    fn settled(&self, space: &str) {
        until(space, || self.synced(space).state == SyncState::UpToDate);
    }

    /// The id of a carrier, by its place in the list.
    fn carrier(&self, at: usize) -> String {
        self.status().carriers[at].id.clone()
    }

    fn account(&self) -> String {
        self.status().account.unwrap()
    }

    /// Brings a space of a carrier once it is there with its name.
    fn bring(&self, name: &str, carrier: &str) {
        let find = || {
            let there = self.client.sync_spaces(Some(carrier)).unwrap();
            there.into_iter().find(|s| s.name == name)
        };
        until("the space to be given", || find().is_some());
        let id = find().unwrap().id;
        self.client
            .sync_bring(&id, self.path(name), Some(carrier))
            .unwrap();
        self.settled(name);
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(service) = self.service.take() {
            let _ = service.stop();
        }
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(30), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, Error>) -> RpcError {
    match result {
        Err(Error::Rpc(e)) => e,
        other => panic!("expected an error from the service, got {other:?}"),
    }
}

fn kind<T: std::fmt::Debug>(result: Result<T, Error>) -> String {
    refused(result).kind().unwrap_or_default().to_owned()
}

/// Sync is off, and the phrase is still on the device.
fn only_the_phrase() -> SyncStatus {
    SyncStatus {
        phrase_kept: true,
        ..SyncStatus::default()
    }
}

fn folder(dir: &Path, name: &str) -> Carrier {
    let path = dir.join(name);
    fs::create_dir(&path).unwrap();
    Carrier::Folder { path }
}

#[test]
fn a_space_goes_through_one_of_several_carriers() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (home, team) = (folder(dir, "home"), folder(dir, "team"));
    let mut mac = Device::new(dir, "mac");
    let (notes, plans) = (mac.make("Notes"), mac.make("Plans"));

    let without = refused(mac.client.sync_join(&home, None));
    assert_eq!(without.code, codes::INVALID_PARAMS);
    let first = mac.client.sync_set_up(&home, None, None).unwrap();
    let phrase = first.phrase.unwrap();
    let again = mac.client.sync_set_up(&home, None, None);
    assert_eq!(kind(again), "sync_carrier_exists");
    // With one carrier nobody has to say which.
    mac.client.sync_add(&notes, None).unwrap();
    let second = mac.client.sync_set_up(&team, None, None).unwrap();
    assert_eq!(second.phrase, None, "there is one phrase");
    assert_eq!(mac.client.sync_phrase().unwrap(), phrase);
    let status = mac.status();
    assert_eq!(status.carriers.len(), 2);
    assert_eq!(status.carriers[1].carrier, team);
    assert_eq!(status.carriers[0].account, status.carriers[1].account);
    assert_ne!(status.carriers[0].device, status.carriers[1].device);

    let (at_home, at_team) = (mac.carrier(0), mac.carrier(1));
    assert_eq!(
        kind(mac.client.sync_add(&plans, None)),
        "sync_which_carrier"
    );
    assert_eq!(kind(mac.client.sync_spaces(None)), "sync_which_carrier");
    assert_eq!(
        kind(mac.client.sync_add(&plans, Some("nothing"))),
        "sync_no_carrier"
    );
    mac.client.sync_add(&plans, Some(&at_team)).unwrap();
    mac.settled("Notes");
    mac.settled("Plans");
    assert_eq!(mac.synced("Notes").carrier, at_home);
    assert_eq!(mac.synced("Plans").carrier, at_team);
    // A space does not go through two, and stays where it is.
    let moved = refused(mac.client.sync_add(&notes, Some(&at_team)));
    assert_eq!(moved.kind(), Some("sync_other_carrier"));
    assert!(moved.message.contains("every device"), "{}", moved.message);
    mac.client.sync_add(&notes, None).unwrap();
    assert_eq!(mac.synced("Notes").carrier, at_home);

    // Another device has the same two, with the phrase once.
    let phone = Device::new(dir, "phone");
    phone.client.sync_join(&team, Some(&phrase)).unwrap();
    let wrong = "abandon ".repeat(23) + "art";
    let other = phone.client.sync_join(&home, Some(&wrong));
    assert_eq!(kind(other), "sync_other_phrase");
    assert_eq!(phone.status().carriers.len(), 1);
    assert_eq!(phone.client.sync_phrase().unwrap(), phrase);
    phone.client.sync_join(&home, None).unwrap();
    phone.bring("Plans", &phone.carrier(0));
    phone.bring("Notes", &phone.carrier(1));
    mac.write("Notes", "Plums");
    phone.write("Plans", "Orchard");
    until("both", || {
        phone.has("Notes", "Plums") && mac.has("Plans", "Orchard")
    });

    // All of it is there after a restart, and each goes on.
    mac.restart();
    assert_eq!(mac.carrier(1), at_team);
    phone.write("Notes", "Pears");
    phone.write("Plans", "Fence");
    until("both again", || {
        mac.has("Notes", "Pears") && mac.has("Plans", "Fence")
    });

    // One stops and the other does not notice. After the last one the phrase is still here.
    let left = mac.client.sync_remove_carrier(&at_team).unwrap();
    assert_eq!((left.carriers.len(), left.spaces.len()), (1, 1));
    assert_eq!(mac.client.sync_phrase().unwrap(), phrase);
    mac.write("Plans", "Only here");
    mac.write("Notes", "Figs");
    until("the one that is left", || phone.has("Notes", "Figs"));
    assert!(!phone.has("Plans", "Only here"));
    // A space that does not sync any more goes to whichever.
    mac.client.sync_add(&plans, None).unwrap();
    mac.settled("Plans");
    assert_eq!(mac.synced("Plans").carrier, at_home);
    let off = mac.client.sync_remove_carrier(&at_home).unwrap();
    assert_eq!(off, only_the_phrase());
    assert_eq!(mac.client.sync_phrase().unwrap(), phrase);
    assert_eq!(mac.client.sync_stop().unwrap(), SyncStatus::default());
    assert!(mac.client.sync_phrase().is_err());
    assert!(mac.has("Notes", "Pears") && mac.has("Plans", "Fence"));
    phone.client.sync_stop().unwrap();
    assert_eq!(phone.status(), SyncStatus::default());
}

/// What this device had of a note erased on another one is told once, also after a restart.
#[test]
fn a_note_erased_elsewhere_is_told_until_it_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let home = folder(dir, "home");
    let (mac, mut phone) = (Device::new(dir, "mac"), Device::new(dir, "phone"));
    let notes = mac.make("Notes");
    mac.write("Notes", "Plan");
    let phrase = mac.client.sync_set_up(&home, None, None).unwrap().phrase;
    mac.client.sync_add(&notes, None).unwrap();
    phone.client.sync_join(&home, phrase.as_deref()).unwrap();
    phone.bring("Notes", &phone.carrier(0));
    until("the note", || phone.has("Notes", "Plan"));

    let (ada, here) = (Provenance::person("user"), phone.path("Notes"));
    let id = phone.client.recent(&here, 1).unwrap()[0].id;
    let update = NodeUpdate {
        title: Some("Plan B".into()),
        body: Some("Plums".into()),
        ..NodeUpdate::default()
    };
    phone.client.update_node(&here, &id, update, &ada).unwrap();
    until("the edit", || mac.has("Notes", "Plan B"));
    mac.client.delete_node(&notes, &id, &ada).unwrap();
    mac.client.purge(&notes, &id, &ada).unwrap();
    until("the news", || !phone.synced("Notes").kept_notes.is_empty());
    assert!(!phone.has("Notes", "Plan B"));
    assert!(mac.synced("Notes").kept_notes.is_empty());
    phone.restart();
    phone.settled("Notes");
    let kept = phone.synced("Notes").kept_notes;
    assert_eq!((kept.len(), kept[0].title.as_str()), (1, "Plan B"));
    assert_ne!(kept[0].id, id);

    let seen = phone.client.sync_kept_seen(&here, &[kept[0].id]).unwrap();
    assert!(seen.spaces[0].kept_notes.is_empty());
    phone.restart();
    phone.settled("Notes");
    assert!(phone.synced("Notes").kept_notes.is_empty());

    let gone = phone.client.deleted_nodes(&here, 10).unwrap().remove(0);
    let days = gone.until.unwrap().as_millis() - gone.deleted_at.as_millis();
    assert_eq!((gone.id, days / 86_400_000), (kept[0].id, 30));
    assert!(gone.may_erase);

    // It is still there, and is a new note for everyone when someone puts it back.
    let history = phone.client.history(&here, &kept[0].id).unwrap();
    let last = history.last().unwrap().seq;
    phone
        .client
        .restore(&here, &kept[0].id, last, &ada)
        .unwrap();
    until("the new note", || mac.has("Notes", "Plan B"));
    assert_eq!(mac.client.recent(&notes, 1).unwrap()[0].id, kept[0].id);
}

#[test]
fn a_carrier_that_hangs_delays_nobody_else() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (_server, proxy) = Server::behind(&program, &dir.join("server"), &[]);
    let home = folder(dir, "home");
    let mac = Device::new(dir, "mac");
    let phone = Device::new(dir, "phone");
    let (notes, team) = (mac.make("Notes"), mac.make("Team"));
    let cloud = Carrier::Cloud { url: proxy.url() };
    let made = mac.client.sync_set_up(&cloud, Some("Ada"), None).unwrap();
    mac.client.sync_add(&team, None).unwrap();
    mac.settled("Team");
    let slow = mac.carrier(0);

    // It takes every request and does not answer.
    let (asked, asks) = std::sync::mpsc::channel();
    proxy.lies(move |_, _, _| {
        let _ = asked.send(());
        std::thread::sleep(Duration::from_secs(120));
    });
    mac.write("Team", "Late");
    asks.recv_timeout(Duration::from_secs(20)).unwrap();

    let start = Instant::now();
    mac.client.sync_set_up(&home, None, None).unwrap();
    let quick = mac.carrier(1);
    mac.client.sync_add(&notes, Some(&quick)).unwrap();
    mac.settled("Notes");
    phone
        .client
        .sync_join(&home, made.phrase.as_deref())
        .unwrap();
    phone.bring("Notes", &phone.carrier(0));
    mac.write("Notes", "Plums");
    until("the folder to go on", || phone.has("Notes", "Plums"));
    phone.write("Notes", "Pears");
    until("both ways", || mac.has("Notes", "Pears"));
    let waited = start.elapsed();
    assert!(waited < Duration::from_secs(15), "{waited:?}");
    assert_ne!(mac.synced("Team").state, SyncState::UpToDate);
    assert!(mac.has("Team", "Late"));

    // It is stopped without its leave, and its space does not go elsewhere while it is held.
    let start = Instant::now();
    let left = mac.client.sync_remove_carrier(&slow).unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!((left.carriers.len(), left.spaces.len()), (1, 1));
    let held = refused(mac.client.sync_add(&team, None));
    assert!(held.message.contains("slow"), "{}", held.message);
    assert!(mac.has("Team", "Late"));
    mac.write("Notes", "Figs");
    until("the folder to go on", || phone.has("Notes", "Figs"));
}

#[test]
fn an_invitation_to_a_new_server_adds_it() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    // The second server only takes who has an invitation.
    let one = Server::start(&program, &dir.join("one"));
    let two = Server::start(&program, &dir.join("two"));
    let ada = Device::new(dir, "ada");
    let grace = Device::new(dir, "grace");
    let garden = ada.make("Garden");
    let url = Carrier::Cloud { url: two.url() };
    ada.client.sync_set_up(&url, Some("Ada"), None).unwrap();
    ada.client.sync_add(&garden, None).unwrap();
    ada.settled("Garden");

    // Grace has her notes in a folder and the plans of a team on another server.
    let home = folder(dir, "home");
    let made = grace.client.sync_set_up(&home, None, None).unwrap();
    let other = Carrier::Cloud { url: one.url() };
    grace
        .client
        .sync_set_up(&other, Some("Grace"), None)
        .unwrap();
    let (notes, plans) = (grace.make("Notes"), grace.make("Plans"));
    grace
        .client
        .sync_add(&notes, Some(&grace.carrier(0)))
        .unwrap();
    grace
        .client
        .sync_add(&plans, Some(&grace.carrier(1)))
        .unwrap();

    let link = ada.client.team_invite(&garden, "editor", None).unwrap();
    let look = grace.client.team_look(&link.link).unwrap();
    assert_eq!((look.server, look.invited), (two.url(), None));
    let nameless = refused(grace.client.team_accept(&link.link, None));
    assert_eq!(nameless.code, codes::INVALID_PARAMS);
    assert_eq!(grace.status().carriers.len(), 2);
    let done = grace.client.team_accept(&link.link, Some("Grace")).unwrap();
    assert_eq!(done.phrase, None, "she has one already");
    assert_eq!(grace.client.sync_phrase().ok(), made.phrase);
    assert_eq!(grace.status().carriers[2].carrier, url);
    grace.bring("Garden", &grace.carrier(2));
    grace.write("Garden", "Plums");
    until("her note", || ada.has("Garden", "Plums"));
    grace.settled("Notes");
    grace.settled("Plans");

    // The next one to the same server adds nothing.
    let attic = ada.make("Attic");
    ada.client.sync_add(&attic, None).unwrap();
    ada.settled("Attic");
    let link = ada.client.team_invite(&attic, "reader", None).unwrap();
    let look = grace.client.team_look(&link.link).unwrap();
    assert_eq!(look.invited.unwrap().name, "Ada");
    grace.client.team_accept(&link.link, None).unwrap();
    assert_eq!(grace.status().carriers.len(), 3);
    grace.bring("Attic", &grace.carrier(2));

    // What only servers do asks which of the two, and never means the folder.
    assert_eq!(kind(grace.client.sync_devices(None)), "sync_which_carrier");
    let at_home = grace.client.sync_devices(Some(&grace.carrier(0)));
    assert_eq!(kind(at_home), "team_no_teams");
    let name = grace.client.sync_name(None, Some(&grace.carrier(2)));
    assert_eq!(name.unwrap(), "Grace");
    let note = grace.client.recent(grace.path("Garden"), 1).unwrap()[0].id;
    let shared = grace
        .client
        .share_note(grace.path("Garden"), &note, None, None)
        .unwrap();
    assert!(shared.link.starts_with(&two.url()));
    let left = grace.client.unshare_note(&shared.id, None).unwrap();
    assert!(left.is_empty(), "it knows which server has it");
}

#[test]
fn ways_out_of_a_space_and_of_a_server() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let cloud = Carrier::Cloud { url: server.url() };
    let ada = Device::new(dir, "ada");
    let grace = Device::new(dir, "grace");
    let hal = Device::new(dir, "hal");
    let garden = ada.make("Garden");
    let phrase = ada.client.sync_set_up(&cloud, Some("Ada"), None);
    let phrase = phrase.unwrap().phrase.unwrap();
    ada.client.sync_add(&garden, None).unwrap();
    ada.settled("Garden");
    let link = ada.client.team_invite(&garden, "editor", None).unwrap();
    grace.client.team_accept(&link.link, Some("Grace")).unwrap();
    grace.bring("Garden", &grace.carrier(0));

    // Hal's link lost its last part, so a person has to decide.
    let link = ada.client.team_invite(&garden, "reader", None).unwrap();
    let (open, _) = link.link.rsplit_once('.').unwrap();
    let bare = format!("{open}.{}", "A".repeat(43));
    hal.client.team_accept(&bare, Some("Hal")).unwrap();
    let him = hal.account();
    let waits = |device: &Device| {
        let team = device.client.team(device.path("Garden")).unwrap();
        team.people.iter().any(|p| p.account == him && p.waiting)
    };
    until("him to wait", || waits(&ada) && waits(&grace));
    assert!(hal.client.sync_spaces(None).unwrap()[0].waiting);
    let by_editor = grace.client.team_refuse(grace.path("Garden"), &him);
    assert_eq!(kind(by_editor), "team_not_allowed");
    let team = ada.client.team_refuse(&garden, &him).unwrap();
    assert!(team.people.iter().all(|p| p.account != him));
    let told = &hal.client.sync_spaces(None).unwrap()[0];
    assert!(told.refused && !told.waiting);
    assert_eq!(
        kind(ada.client.team_refuse(&garden, &him)),
        "team_not_waiting"
    );
    until("everyone to know", || !waits(&grace));

    // An account does not go while it owns a space with other people.
    let owns = refused(ada.client.sync_delete_account(&ada.carrier(0)));
    assert_eq!(owns.kind(), Some("team_owns_shared"));
    assert!(owns.message.contains("Garden"), "{}", owns.message);
    assert_eq!(ada.status().carriers.len(), 1);
    // Grace's goes: she leaves, and what she has stays with her.
    let shed = grace.make("Shed");
    grace.client.sync_add(&shed, None).unwrap();
    grace.settled("Shed");
    grace.write("Garden", "Hers");
    until("her note", || ada.has("Garden", "Hers"));
    let hers = grace.account();
    let off = grace.client.sync_delete_account(&grace.carrier(0));
    assert_eq!(off.unwrap(), only_the_phrase());
    assert!(grace.has("Garden", "Hers"));
    grace.write("Garden", "Mine now");
    until("her to be out", || {
        let team = ada.client.team(&garden).unwrap();
        team.people.iter().all(|p| p.account != hers)
    });
    assert!(ada.has("Garden", "Hers"));

    // An owner deletes the space with its name, and the others are told once and for all.
    let link = ada.client.team_invite(&garden, "admin", None).unwrap();
    hal.client.team_accept(&link.link, None).unwrap();
    hal.bring("Garden", &hal.carrier(0));
    let by_admin = hal.client.sync_delete_space(hal.path("Garden"), "Garden");
    assert_eq!(kind(by_admin), "team_owners_only");
    let wrong = ada.client.sync_delete_space(&garden, "Shed");
    assert_eq!(kind(wrong), "team_wrong_name");
    let left = ada.client.sync_delete_space(&garden, "Garden").unwrap();
    assert!(left.spaces.is_empty() && left.carriers.len() == 1);
    assert!(ada.has("Garden", "Hers"));
    until("him to know", || {
        hal.synced("Garden").state == SyncState::Gone
    });
    let told = hal.synced("Garden");
    assert_eq!(told.error_kind.as_deref(), Some("sync_space_deleted"));
    hal.write("Garden", "Still his copy");
    for _ in 0..30 {
        assert_eq!(hal.synced("Garden").state, SyncState::Gone, "it is quiet");
        std::thread::sleep(Duration::from_millis(30));
    }
    hal.client.sync_remove(hal.path("Garden")).unwrap();
    assert!(hal.has("Garden", "Hers"));
    let again = ada.client.sync_add(&garden, None);
    assert_eq!(kind(again), "sync_space_deleted");

    // Alone, her account goes too, with what only she had there.
    let attic = ada.make("Attic");
    ada.client.sync_add(&attic, None).unwrap();
    ada.settled("Attic");
    let off = ada.client.sync_delete_account(&ada.carrier(0)).unwrap();
    assert_eq!(off, only_the_phrase());
    assert!(attic.exists());
    let back = ada.client.sync_join(&cloud, Some(&phrase));
    assert_eq!(kind(back), "sync_unknown_account");
    assert_eq!(ada.status(), only_the_phrase());

    // A folder has no accounts.
    let home = folder(dir, "home");
    ada.client.sync_set_up(&home, None, None).unwrap();
    let nothing = ada.client.sync_delete_account(&ada.carrier(0));
    assert_eq!(kind(nothing), "team_no_teams");
}

/// The only device left deletes the space while a file is only on the server.
#[test]
fn deleting_a_space_or_an_account_with_files_only_there() {
    for account in [false, true] {
        let Some(program) = program() else { return };
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let server = Server::start(&program, &dir.join("server"));
        let cloud = Carrier::Cloud { url: server.url() };
        let old = Device::new(dir, "old");
        let garden = old.make("Garden");
        old.write("Garden", "Plan");
        let phrase = old
            .client
            .sync_set_up(&cloud, Some("Ada"), None)
            .unwrap()
            .phrase
            .unwrap();
        old.client.sync_add(&garden, None).unwrap();
        old.settled("Garden");
        let id = old.client.recent(&garden, 10).unwrap()[0].id;
        let hash = {
            let mut s = knode_format::Space::open(&garden).unwrap();
            s.attach(
                &id,
                "map.txt",
                &b"North is up"[..],
                &Provenance::person("Ada"),
            )
            .unwrap()
            .hash
        };
        old.client.sync_now().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        old.settled("Garden");
        let new = Device::new(dir, "new");
        new.client.sync_join(&cloud, Some(&phrase)).unwrap();
        new.bring("Garden", &new.carrier(0));
        until("the file to be known", || {
            new.synced("Garden").missing_files == 1
        });
        drop(old); // sold, and wiped
        let done = match account {
            true => new.client.sync_delete_account(&new.carrier(0)),
            false => new.client.sync_delete_space(new.path("Garden"), "Garden"),
        };
        let here = knode_format::Space::open(new.path("Garden"))
            .unwrap()
            .read_blob(&hash)
            .unwrap();
        assert!(
            done.is_err() || here.is_some(),
            "deleted the only copy of a file, without a word"
        );
    }
}

/// `sync.json` is gone, the phrase is not.
#[test]
fn a_missing_file_does_not_cost_the_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let mut ada = Device::new(dir.path(), "ada");
    let one = folder(dir.path(), "one");
    let phrase = ada
        .client
        .sync_set_up(&one, None, None)
        .unwrap()
        .phrase
        .unwrap();
    let file = ada.home.join("sync.json");
    ada.service.take().unwrap().stop().unwrap();
    fs::remove_file(file).unwrap();
    let (service, client) = serve(&ada.home, &ada.secrets);
    (ada.service, ada.client) = (Some(service), client);
    let two = folder(dir.path(), "two");
    assert!(ada.status().phrase_kept);
    // Another one does not take its place by itself.
    let other = knode_sync::keys::Person::generate().phrase().to_string();
    let joined = ada.client.sync_join(&two, Some(&other));
    assert_eq!(kind(joined), "sync_phrase_kept");
    let again = ada.client.sync_set_up(&two, None, None).unwrap();
    assert_eq!(again.phrase.as_ref(), Some(&phrase));
    let now = ada.client.sync_phrase().unwrap();
    assert_eq!(
        now, phrase,
        "the only copy of the old phrase was written over"
    );
}

#[test]
fn the_last_carrier_leaves_the_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let ada = Device::new(dir.path(), "ada");
    ada.client
        .sync_set_up(&folder(dir.path(), "one"), None, None)
        .unwrap();
    ada.client.sync_remove_carrier(&ada.carrier(0)).unwrap();
    assert!(
        ada.client.sync_phrase().is_ok(),
        "the phrase is gone, and nothing said so"
    );
}

/// Adding and stopping at once, many times: `sync.json` and the lanes agree at the end.
#[test]
fn races_of_carriers_and_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let mut ada = Device::new(dir.path(), "ada");
    let folders: Vec<Carrier> = (0..3)
        .map(|n| folder(dir.path(), &format!("f{n}")))
        .collect();
    ada.client.sync_set_up(&folders[0], None, None).unwrap();
    let spaces: Vec<PathBuf> = (0..3).map(|n| ada.make(&format!("S{n}"))).collect();
    let socket = ada.service.as_ref().unwrap().socket_path().to_owned();
    for _ in 0..12 {
        std::thread::scope(|scope| {
            for (n, carrier) in folders.iter().enumerate().skip(1) {
                let (socket, spaces) = (&socket, &spaces);
                scope.spawn(move || {
                    let c = Client::connect(socket).unwrap();
                    let _ = c.sync_set_up(carrier, None, None);
                    let ids: Vec<String> = c
                        .sync_status()
                        .unwrap()
                        .carriers
                        .iter()
                        .map(|c| c.id.clone())
                        .collect();
                    for (at, space) in spaces.iter().enumerate() {
                        let _ = c.sync_add(
                            space,
                            ids.get((at + n) % ids.len().max(1)).map(String::as_str),
                        );
                    }
                    let _ = c.sync_remove(&spaces[n]);
                    if let Some(id) = ids.get(n) {
                        let _ = c.sync_remove_carrier(id);
                    }
                });
            }
        });
        let status = ada.status();
        let mut seen = std::collections::BTreeSet::new();
        for s in &status.spaces {
            assert!(seen.insert(s.id.clone()), "one space in two carriers");
        }
        assert!(!status.carriers.is_empty());
        ada.client.sync_phrase().unwrap();
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(ada.home.join("sync.json")).unwrap()).unwrap();
        assert_eq!(
            file["carriers"].as_array().unwrap().len(),
            status.carriers.len()
        );
    }
    let before = ada.status().carriers.len();
    ada.restart();
    assert_eq!(ada.status().carriers.len(), before);
}

/// A file nobody can bring any more, because it was damaged or never sent.
#[test]
fn a_file_that_cannot_come_stops_the_deletion_until_someone_insists() {
    let Some(program) = program() else { return };
    for account in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let server = Server::start(&program, &dir.join("server"));
        let cloud = Carrier::Cloud { url: server.url() };
        let ada = Device::new(dir, "ada");
        let garden = ada.make("Garden");
        ada.write("Garden", "Plan");
        ada.client.sync_set_up(&cloud, Some("Ada"), None).unwrap();
        ada.client.sync_add(&garden, None).unwrap();
        ada.settled("Garden");
        let id = ada.client.recent(&garden, 10).unwrap()[0].id;
        let mut space = knode_format::Space::open(&garden).unwrap();
        let grace = Provenance::person("Ada");
        let hash = space
            .attach(&id, "map.txt", &b"North is up"[..], &grace)
            .unwrap()
            .hash;
        // Gone before it was sent.
        fs::remove_file(space.blob_path(&hash).unwrap().unwrap()).unwrap();
        let carrier = ada.carrier(0);
        let refusal = match account {
            true => refused(ada.client.sync_delete_account(&carrier)),
            false => refused(ada.client.sync_delete_space(&garden, "Garden")),
        };
        assert_eq!(refusal.kind(), Some("team_files_missing"));
        assert!(refusal.message.contains("1 file"), "{}", refusal.message);
        assert_eq!(ada.client.sync_spaces(None).unwrap().len(), 1);
        let left = match account {
            true => ada.client.sync_delete_account_anyway(&carrier),
            false => ada.client.sync_delete_space_anyway(&garden, "Garden"),
        };
        assert!(left.unwrap().spaces.is_empty());
    }
}

#[test]
fn an_account_with_a_space_that_is_not_here_is_not_deleted() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let cloud = Carrier::Cloud { url: server.url() };
    let old = Device::new(dir, "old");
    let garden = old.make("Garden");
    old.write("Garden", "Plan");
    let made = old.client.sync_set_up(&cloud, Some("Ada"), None).unwrap();
    old.client.sync_add(&garden, None).unwrap();
    old.settled("Garden");
    let new = Device::new(dir, "new");
    new.client
        .sync_join(&cloud, made.phrase.as_deref())
        .unwrap();
    let carrier = new.carrier(0);
    let refusal = refused(new.client.sync_delete_account(&carrier));
    assert_eq!(refusal.kind(), Some("team_spaces_missing"));
    assert!(refusal.message.contains("Garden"), "{}", refusal.message);
    new.bring("Garden", &carrier);
    let off = new.client.sync_delete_account(&carrier).unwrap();
    assert_eq!(off, only_the_phrase());
    assert!(new.has("Garden", "Plan"));
}

/// The phrase was made for a carrier that was never added: nobody has seen it yet.
#[test]
fn a_first_try_that_fails_leaves_a_phrase_the_next_one_shows() {
    let dir = tempfile::tempdir().unwrap();
    let ada = Device::new(dir.path(), "ada");
    let nobody = Carrier::Cloud {
        url: "http://127.0.0.1:1".into(),
    };
    ada.client
        .sync_set_up(&nobody, Some("Ada"), None)
        .unwrap_err();
    let kept = ada.client.sync_phrase().unwrap();
    let home = folder(dir.path(), "home");
    let made = ada.client.sync_set_up(&home, None, None).unwrap();
    assert_eq!(made.phrase, Some(kept));
    // Stopping forgets it, also with no carrier left.
    ada.client.sync_remove_carrier(&ada.carrier(0)).unwrap();
    assert_eq!(ada.client.sync_stop().unwrap(), SyncStatus::default());
    assert!(ada.client.sync_phrase().is_err());
}

/// A phrase that opens nothing is not kept.
#[test]
fn a_phrase_that_was_mistaken_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let ada = Device::new(dir.path(), "ada");
    let home = folder(dir.path(), "home");
    let other = knode_sync::keys::Person::generate().phrase().to_string();
    ada.client.sync_join(&home, Some(&other)).unwrap_err();
    assert_eq!(ada.status(), SyncStatus::default());
}

/// A server that takes the connection and never answers, while it is being added.
#[test]
fn a_dead_server_being_added_delays_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let ada = Device::new(dir.path(), "ada");
    let homes = [folder(dir.path(), "one"), folder(dir.path(), "two")];
    ada.client.sync_set_up(&homes[0], None, None).unwrap();
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", dead.local_addr().unwrap());
    let socket = ada.service.as_ref().unwrap().socket_path().to_owned();
    std::thread::spawn(move || {
        let client = Client::connect(socket).unwrap();
        let _ = client.sync_set_up(&Carrier::Cloud { url }, Some("Ada"), None);
    });
    // It is being asked by now.
    let _asked = dead.accept().unwrap();
    let start = Instant::now();
    ada.client.sync_set_up(&homes[1], None, None).unwrap();
    ada.client.sync_remove_carrier(&ada.carrier(0)).unwrap();
    assert_eq!(ada.status().carriers.len(), 1);
    assert!(start.elapsed() < Duration::from_secs(4), "it waited");
}

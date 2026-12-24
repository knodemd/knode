//! Folders another program mirrors, each device with its own: what happens when two devices made
//! the same entry of the log and the program keeps one of them, and when it takes files away.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{
    Engine, FolderTransport, Page, RemoteSpace, Report, SealedKey, SealedSnapshot, SealedUpdate,
    SyncError, Transport, TransportResult,
};

struct Device {
    space: Space,
    engine: Engine,
    folder: PathBuf,
    person: Person,
}

impl Device {
    fn new(dir: &Path, phrase: &str, name: &str, space: Space) -> Device {
        let person = Person::from_phrase(phrase).unwrap();
        let folder = dir.join(format!("{name}-carrier"));
        fs::create_dir_all(&folder).unwrap();
        let mut device = Device {
            space,
            engine: Engine::new(Person::from_phrase(phrase).unwrap()),
            folder,
            person,
        };
        let carrier = device.carrier();
        device.engine.set_up(&mut device.space, &carrier).unwrap();
        device
    }

    fn carrier(&self) -> FolderTransport {
        FolderTransport::new(&self.folder, &self.person)
    }

    fn sync(&mut self) -> Report {
        self.try_sync().unwrap()
    }

    fn try_sync(&mut self) -> Result<Report, SyncError> {
        let carrier = self.carrier();
        self.engine.sync(&mut self.space, &carrier)
    }

    fn change_key(&mut self) {
        let carrier = self.carrier();
        self.engine.change_key(&mut self.space, &carrier).unwrap();
    }

    fn here(&self) -> PathBuf {
        self.folder.join("spaces").join(&self.space.manifest().id)
    }

    fn note(&mut self, title: &str, body: &str) -> NodeId {
        let note = NewNode::note(title, body);
        self.space
            .create_node(note, &Provenance::person("Ada"))
            .unwrap()
            .id
    }

    fn write(&mut self, id: &NodeId, body: &str) {
        let update = NodeUpdate {
            body: Some(body.into()),
            ..NodeUpdate::default()
        };
        self.space
            .update_node(id, update, &Provenance::person("Ada"))
            .unwrap();
    }

    fn body(&self, id: &NodeId) -> String {
        self.space.get_node(id).unwrap().unwrap().body
    }
}

/// Copies the files `to` lacks.
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let there = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &there);
        } else if !there.exists() {
            fs::copy(entry.path(), there).unwrap();
        }
    }
}

fn mirror(one: &Device, other: &Device) {
    copy(&one.folder, &other.folder);
    copy(&other.folder, &one.folder);
}

/// The folder of `loser` ends as the mirror leaves it: what `winner` sent, and nothing else.
fn replace(winner: &Device, loser: &Device) {
    fs::remove_dir_all(loser.here()).unwrap();
    copy(&winner.here(), &loser.here());
}

fn settle(one: &mut Device, other: &mut Device) {
    for _ in 0..3 {
        one.sync();
        other.sync();
        mirror(one, other);
    }
    let last = [one.sync(), other.sync()];
    for report in last {
        assert_eq!((report.refused, report.missing), (Vec::new(), 0));
        assert_eq!(report.waiting, 0);
    }
}

fn phrase() -> String {
    Person::generate().phrase().to_string()
}

#[test]
fn a_space_two_devices_added_at_once_ends_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let phrase = phrase();
    let path = dir.path().join("Mac.knode");
    let ada = Provenance::person("Ada");
    let mut space = Space::create(&path, "Garden").unwrap();
    let same = space
        .create_node(NewNode::note("Same", "Text."), &ada)
        .unwrap()
        .id;
    drop(space);
    copy(&path, &dir.path().join("Phone.knode"));
    let open = |name: &str| Space::open(dir.path().join(name)).unwrap();
    let mut mac = Device::new(dir.path(), &phrase, "Mac", open("Mac.knode"));
    let mut phone = Device::new(dir.path(), &phrase, "Phone", open("Phone.knode"));
    let on_mac = mac.note("Mac", "from the Mac");
    let on_phone = phone.note("Phone", "from the phone");
    let file = phone
        .space
        .attach(&on_phone, "map.txt", &b"North is up"[..], &ada)
        .unwrap();
    phone.write(&same, "Text, changed.");
    mac.sync();
    phone.sync();

    replace(&mac, &phone);
    phone.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(device.space.node_count().unwrap(), 3);
        assert_eq!(device.body(&same), "Text, changed.");
        assert_eq!(device.body(&on_mac), "from the Mac");
        assert_eq!(device.body(&on_phone), "from the phone");
    }
    // The file went again, under the name the good key gives it.
    let carrier = mac.carrier();
    assert!(
        mac.engine
            .fetch_blob(&mut mac.space, &carrier, &file.hash)
            .unwrap()
    );
}

fn two(dir: &Path) -> (Device, Device, NodeId) {
    let phrase = phrase();
    let space = Space::create(dir.join("Mac.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let mut mac = Device::new(dir, &phrase, "Mac", space);
    let plan = mac.note("Plan", "One. Two.");
    mac.sync();
    copy(&mac.folder, &dir.join("Phone-carrier"));
    let space = Space::create_with_id(dir.join("Phone.knode"), "Garden", &id).unwrap();
    let mut phone = Device::new(dir, &phrase, "Phone", space);
    settle(&mut mac, &mut phone);
    (mac, phone, plan)
}

#[test]
fn a_key_two_devices_changed_at_once_ends_as_one() {
    // Whether all of the folder is as the other device left it, or only the entry.
    for whole in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        mac.change_key();
        phone.change_key();
        mac.write(&plan, "One, on the Mac. Two.");
        std::thread::sleep(Duration::from_millis(5));
        phone.write(&plan, "One. Two, on the phone.");
        let on_mac = mac.note("Mac", "from the Mac");
        let on_phone = phone.note("Phone", "from the phone");
        mac.sync();
        phone.sync();
        if whole {
            replace(&mac, &phone);
        } else {
            let entry = format!("log/{:020}", 2);
            fs::copy(mac.here().join(&entry), phone.here().join(&entry)).unwrap();
        }
        mirror(&mac, &phone);
        if whole {
            settle(&mut mac, &mut phone);
        } else {
            for _ in 0..3 {
                mac.sync();
                phone.sync();
                mirror(&mac, &phone);
            }
        }
        assert_eq!(mac.body(&plan), phone.body(&plan));
        for device in [&mac, &phone] {
            assert_eq!(device.space.node_count().unwrap(), 3);
            assert_eq!(device.body(&on_mac), "from the Mac");
            assert_eq!(device.body(&on_phone), "from the phone");
        }
        // One text stays, as when a space both had is added. The device that gave way still has
        // its own in the history of the note.
        let kept = phone.space.history(&plan).unwrap();
        for text in ["on the Mac", "on the phone"] {
            assert!(kept.iter().any(|h| h.body.contains(text)), "{text}");
        }
        // Both go on under the same key.
        let after = phone.note("After", "x");
        phone.sync();
        mirror(&mac, &phone);
        mac.sync();
        assert_eq!(mac.body(&after), "x");
    }
}

/// A folder the mirror changes once, right after the updates in it were read.
struct Moving<'a> {
    folder: FolderTransport,
    then: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
}

impl Transport for Moving<'_> {
    fn describe(&self) -> String {
        self.folder.describe()
    }
    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        self.folder.spaces()
    }
    fn create_space(&self, id: &str, name: &[u8], key: &[u8], entry: &[u8]) -> TransportResult<()> {
        self.folder.create_space(id, name, key, entry)
    }
    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        self.folder.log(space, after)
    }
    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        self.folder.append_log(space, after, entries, keys)
    }
    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        self.folder.push(space, updates)
    }
    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        let page = self.folder.pull(space, cursor, limit);
        if let Some(then) = self.then.lock().unwrap().take() {
            then();
        }
        page
    }
    fn cursor_of(&self, applied: &[(String, u64)]) -> Option<String> {
        self.folder.cursor_of(applied)
    }
    fn join_cursors(&self, one: &str, other: &str) -> String {
        self.folder.join_cursors(one, other)
    }
    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        self.folder.has_blob(space, id)
    }
    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        self.folder.put_blob(space, id, bytes)
    }
    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        self.folder.get_blob(space, id)
    }
    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        self.folder.put_snapshot(space, device, epoch, snapshot)
    }
    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        self.folder.snapshots(space)
    }
    fn listen(&self, at_most: Duration) -> TransportResult<bool> {
        self.folder.listen(at_most)
    }
}

#[test]
fn a_log_replaced_in_the_middle_of_a_round_sends_nothing_under_the_lost_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    mac.change_key();
    phone.change_key();
    phone.note("Phone", "from the phone");
    let (from, to) = (mac.here(), phone.here());
    let carrier = Moving {
        folder: phone.carrier(),
        then: Mutex::new(Some(Box::new(|| {
            fs::remove_dir_all(&to).unwrap();
            copy(&from, &to);
        }))),
    };
    let report = phone.engine.sync(&mut phone.space, &carrier).unwrap();
    assert!(report.sent > 0);
    mirror(&mac, &phone);
    let report = mac.sync();
    assert_eq!((report.refused, report.missing), (Vec::new(), 0));
    assert_eq!(mac.space.node_count().unwrap(), 2);
}

#[test]
fn a_file_that_is_away_is_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let ada = Provenance::person("Ada");
    let bytes = &b"North is up"[..];
    let hash = mac
        .space
        .attach(&plan, "map.txt", bytes, &ada)
        .unwrap()
        .hash;
    assert_eq!(mac.sync().blobs_sent, 1);
    let blobs = mac.here().join("blobs");
    let folder = fs::read_dir(&blobs).unwrap().next().unwrap().unwrap();
    let file = fs::read_dir(folder.path()).unwrap().next().unwrap();
    let file = file.unwrap().path();
    let id = file.file_name().unwrap().to_str().unwrap().to_owned();
    let (away, want) = (file.with_extension("away"), file.with_extension("want"));
    let kept = dir.path().join("kept");
    fs::write(&away, b"").unwrap();
    fs::rename(&file, &kept).unwrap();
    let space = mac.space.manifest().id.clone();
    assert!(mac.carrier().has_blob(&space, &id).unwrap());

    mirror(&mac, &phone);
    phone.sync();
    let there = phone.here().join(file.strip_prefix(mac.here()).unwrap());
    let carrier = phone.carrier();
    let mut ask = || {
        phone
            .engine
            .fetch_blob(&mut phone.space, &carrier, &hash)
            .unwrap()
    };
    assert!(!ask());
    assert!(!ask());
    assert!(there.with_extension("want").is_file());
    assert!(!want.exists());
    fs::copy(&kept, &there).unwrap();
    assert!(ask());
    assert!(!there.with_extension("want").exists());
    assert_eq!(phone.space.read_blob(&hash).unwrap().unwrap(), bytes);
}

#[test]
fn a_mirror_that_starts_again_gets_the_files_that_were_away() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, _, plan) = two(dir.path());
    let ada = Provenance::person("Ada");
    mac.space
        .attach(&plan, "map.txt", &b"North is up"[..], &ada)
        .unwrap();
    let mark = mac.here().ancestors().nth(2).unwrap().join(".mirror");
    fs::write(&mark, "one").unwrap();
    assert_eq!(mac.sync().blobs_sent, 1);
    let blobs = mac.here().join("blobs");
    let folder = fs::read_dir(&blobs).unwrap().next().unwrap().unwrap();
    let file = fs::read_dir(folder.path()).unwrap().next().unwrap();
    let file = file.unwrap().path();
    fs::write(file.with_extension("away"), b"").unwrap();
    fs::remove_file(&file).unwrap();
    assert_eq!(mac.sync().blobs_sent, 0);

    // What it mirrored to was erased.
    fs::remove_file(file.with_extension("away")).unwrap();
    fs::write(&mark, "two").unwrap();
    assert_eq!(mac.sync().blobs_sent, 1);
    assert!(file.is_file());
    assert_eq!(mac.sync().blobs_sent, 0);
}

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

fn texts(d: &Device) -> Vec<(String, String)> {
    d.space
        .recent(100)
        .unwrap()
        .into_iter()
        .map(|n| {
            let n = d.space.get_node(&n.id).unwrap().unwrap();
            (n.title, n.body)
        })
        .collect()
}

/// Baseline: no fork. The unseen edit stays as a new note.
#[test]
fn purge_meets_unsent_edit_without_a_fork() {
    purge(false);
}
/// The same with take_theirs in between.
#[test]
fn purge_meets_unsent_edit_after_take_theirs() {
    purge(true);
}
fn purge(fork: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    if fork {
        mac.change_key();
        phone.change_key();
    }
    let ada = Provenance::person("Ada");
    mac.space.delete_node(&plan, &ada).unwrap();
    mac.space.purge(&plan, &ada).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    phone.write(&plan, "One. Two. A WEEK OF WORK");
    mac.sync();
    phone.sync();
    if fork {
        replace(&mac, &phone);
    }
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    assert!(
        texts(&phone)
            .iter()
            .any(|(_, b)| b.contains("A WEEK OF WORK")),
        "the text is gone"
    );
}

/// Files the phone attached before it gave way.
#[test]
fn files_of_who_gives_way_arrive() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    mac.change_key();
    phone.change_key();
    let hash = phone
        .space
        .attach(
            &plan,
            "map.txt",
            &b"North is up"[..],
            &Provenance::person("Ada"),
        )
        .unwrap()
        .hash;
    mac.sync();
    phone.sync();
    replace(&mac, &phone);
    settle(&mut mac, &mut phone);
    let c = mac.carrier();
    assert!(mac.engine.fetch_blob(&mut mac.space, &c, &hash).unwrap());
}

/// Trash and restore, tags, move: what the phone did last on things both had, with the fork.
#[test]
fn deletes_of_who_gives_way() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let secret = phone.note("Secret", "to erase");
    settle(&mut mac, &mut phone);
    mac.change_key();
    phone.change_key();
    let ada = Provenance::person("Ada");
    phone.space.delete_node(&plan, &ada).unwrap();
    phone.space.delete_node(&secret, &ada).unwrap();
    phone.space.purge(&secret, &ada).unwrap();
    mac.sync();
    phone.sync();
    replace(&mac, &phone);
    settle(&mut mac, &mut phone);
    assert!(
        !texts(&mac).iter().any(|(t, _)| t == "Secret"),
        "purged came back"
    );
    assert!(
        !texts(&mac).iter().any(|(t, _)| t == "Plan"),
        "deleted came back"
    );
}

/// The same loss with no fork: stop syncing, write, add again, while the other erases.
#[test]
fn purge_meets_an_edit_made_while_sync_was_off() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let ada = Provenance::person("Ada");
    phone.space.disable_sync().unwrap();
    phone.write(&plan, "One. Two. A WEEK OF WORK");
    mac.space.delete_node(&plan, &ada).unwrap();
    mac.space.purge(&plan, &ada).unwrap();
    mac.sync();
    mirror(&mac, &phone);
    let c = phone.carrier();
    phone.engine.set_up(&mut phone.space, &c).unwrap();
    settle(&mut mac, &mut phone);
    assert!(
        texts(&phone)
            .iter()
            .any(|(_, b)| b.contains("A WEEK OF WORK")),
        "the text is gone"
    );
}

/// Deleted, not erased, by the winner while the other wrote.
#[test]
fn delete_meets_unsent_edit_after_take_theirs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    mac.change_key();
    phone.change_key();
    let ada = Provenance::person("Ada");
    phone.write(&plan, "One. Two. A WEEK OF WORK");
    std::thread::sleep(Duration::from_millis(5));
    mac.space.delete_node(&plan, &ada).unwrap();
    mac.sync();
    phone.sync();
    replace(&mac, &phone);
    settle(&mut mac, &mut phone);
    let in_history = phone
        .space
        .history(&plan)
        .unwrap()
        .iter()
        .any(|h| h.body.contains("A WEEK"));
    assert!(in_history || texts(&phone).iter().any(|(_, b)| b.contains("A WEEK")));
}

/// The other branch has a stranger waiting in it: it is not taken.
#[test]
fn a_branch_with_someone_else_is_not_taken() {
    use knode_sync::log::{Entry, Log};
    let dir = tempfile::tempdir().unwrap();
    let (mac, mut phone, _) = two(dir.path());
    phone.change_key();
    let id = phone.space.manifest().id.clone();
    let mut log = Log::read(&id, mac.carrier().log(&id, 0).unwrap()).unwrap();
    let eve = Person::generate();
    let entry = log
        .add(
            &eve,
            &Entry::Join {
                sign_key: eve.sign_key(),
                box_key: eve.box_key(),
                root: log.root(),
                invite: [1; 32],
                proof: [2; 32],
            },
        )
        .unwrap();
    fs::write(phone.here().join(format!("log/{:020}", 2)), entry).unwrap();
    assert_eq!(phone.space.node_count().unwrap(), 1);
}

fn erase(device: &mut Device, id: &NodeId) {
    let ada = Provenance::person("Ada");
    device.space.delete_node(id, &ada).unwrap();
    device.space.purge(id, &ada).unwrap();
}

fn stop(device: &mut Device) {
    device.space.disable_sync().unwrap();
}

fn start(device: &mut Device) {
    let carrier = device.carrier();
    device.engine.set_up(&mut device.space, &carrier).unwrap();
}

/// How many notes have this in their text.
fn with(device: &Device, text: &str) -> usize {
    let all = texts(device);
    all.iter().filter(|(_, body)| body.contains(text)).count()
}

#[test]
fn what_nobody_touched_since_stays_erased() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    // Written here, and seen there before it was erased.
    phone.write(&plan, "One. Two. Three.");
    settle(&mut mac, &mut phone);
    stop(&mut phone);
    // Twice, with nothing taken in between.
    start(&mut phone);
    stop(&mut phone);
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
    assert_eq!(phone.space.history(&plan).unwrap().len(), 0);
}

#[test]
fn a_note_that_changed_elsewhere_and_was_erased_stays_erased_here() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    mac.write(&plan, "One. Two. Three.");
    mac.sync();
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
}

/// The purge arrives long after sync started again, from someone who was away all the time.
#[test]
fn a_late_purge_meets_what_was_written_before_sync_started_again() {
    for off in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        if !off {
            phone.write(&plan, "One. Two. A WEEK OF WORK");
            phone.sync();
        }
        stop(&mut phone);
        if off {
            phone.write(&plan, "One. Two. A WEEK OF WORK");
        }
        start(&mut phone);
        phone.sync();
        erase(&mut mac, &plan);
        mac.sync();
        mirror(&mac, &phone);
        settle(&mut mac, &mut phone);
        assert_eq!(
            with(&phone, "A WEEK OF WORK"),
            1,
            "written while off: {off}"
        );
        assert_eq!(with(&mac, "A WEEK OF WORK"), 0);
    }
}

#[test]
fn a_purge_meets_an_edit_in_a_note_deleted_here() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. A WEEK OF WORK");
    let ada = Provenance::person("Ada");
    phone.space.delete_node(&plan, &ada).unwrap();
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert_eq!(with(&phone, "A WEEK OF WORK"), 1);
}

#[test]
fn what_this_device_erases_itself_is_erased() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. Three.");
    start(&mut phone);
    phone.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    erase(&mut phone, &plan);
    phone.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
}

#[test]
fn a_note_deleted_by_who_gives_way_comes_back_if_it_changed_after() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    mac.change_key();
    phone.change_key();
    let ada = Provenance::person("Ada");
    phone.space.delete_node(&plan, &ada).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    mac.write(&plan, "One. Two. Three.");
    mac.sync();
    phone.sync();
    replace(&mac, &phone);
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "Three"), with(&phone, "Three")), (1, 1));
}

/// What this device sent vanished from the folder before anything mirrored it.
#[test]
fn own_updates_lost_from_the_folder_are_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    // The mirror puts back what the store had; the last updates never got there.
    let store = dir.path().join("store");
    copy(&phone.folder, &store);
    let id = phone.note("Lost", "only on the phone");
    assert!(phone.sync().sent > 0);
    fs::remove_dir_all(&phone.folder).unwrap();
    copy(&store, &phone.folder);
    fs::write(phone.folder.join(".mirror"), "another").unwrap();
    for _ in 0..4 {
        phone.sync();
        mirror(&mac, &phone);
        mac.sync();
    }
    assert!(
        mac.space.get_node(&id).unwrap().is_some(),
        "it never reaches the Mac"
    );
}

/// An entry of the lost branch after one of the other: a mirror that swaps while the core appends.
#[test]
fn an_entry_of_the_lost_branch_after_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    mac.change_key();
    phone.change_key();
    phone.change_key();
    let e3 = format!("log/{:020}", 3);
    let kept = dir.path().join("e3");
    fs::copy(phone.here().join(&e3), &kept).unwrap();
    replace(&mac, &phone);
    fs::copy(&kept, phone.here().join(&e3)).unwrap();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    let id = phone.note("After", "it goes on");
    settle(&mut mac, &mut phone);
    assert_eq!(mac.body(&id), "it goes on");
}

/// A carrier that, while a file is brought from it, sees the space go to another carrier.
struct Slow<'a>(
    FolderTransport,
    Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
);
impl Transport for Slow<'_> {
    fn describe(&self) -> String {
        self.0.describe()
    }
    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        self.0.spaces()
    }
    fn create_space(&self, a: &str, b: &[u8], c: &[u8], d: &[u8]) -> TransportResult<()> {
        self.0.create_space(a, b, c, d)
    }
    fn log(&self, s: &str, a: u64) -> TransportResult<Vec<Vec<u8>>> {
        self.0.log(s, a)
    }
    fn append_log(&self, s: &str, a: u64, e: &[Vec<u8>], k: &[SealedKey]) -> TransportResult<()> {
        self.0.append_log(s, a, e, k)
    }
    fn push(&self, s: &str, u: &[SealedUpdate]) -> TransportResult<()> {
        self.0.push(s, u)
    }
    fn pull(&self, s: &str, c: &str, l: usize) -> TransportResult<Page> {
        self.0.pull(s, c, l)
    }
    fn cursor_of(&self, a: &[(String, u64)]) -> Option<String> {
        self.0.cursor_of(a)
    }
    fn join_cursors(&self, a: &str, b: &str) -> String {
        self.0.join_cursors(a, b)
    }
    fn has_blob(&self, s: &str, i: &str) -> TransportResult<bool> {
        self.0.has_blob(s, i)
    }
    fn put_blob(&self, s: &str, i: &str, b: &[u8]) -> TransportResult<()> {
        self.0.put_blob(s, i, b)
    }
    fn get_blob(&self, s: &str, i: &str) -> TransportResult<Option<Vec<u8>>> {
        let out = self.0.get_blob(s, i);
        if let Some(then) = self.1.lock().unwrap().take() {
            then();
        }
        out
    }
    fn put_snapshot(&self, s: &str, d: &str, e: u32, n: &SealedSnapshot) -> TransportResult<()> {
        self.0.put_snapshot(s, d, e, n)
    }
    fn snapshots(&self, s: &str) -> TransportResult<Vec<SealedSnapshot>> {
        self.0.snapshots(s)
    }
    fn listen(&self, a: Duration) -> TransportResult<bool> {
        self.0.listen(a)
    }
}

#[test]
fn a_file_brought_while_the_space_moves_reaches_the_new_carrier() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let hash = mac
        .space
        .attach(
            &plan,
            "map.txt",
            &b"North is up"[..],
            &Provenance::person("Ada"),
        )
        .unwrap()
        .hash;
    settle(&mut mac, &mut phone);
    let other = dir.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let path = phone.space.path().to_owned();
    let words = phone.person.phrase().to_string();
    // Lane::fetch opens the space for itself and says nothing in `at`, so nobody waits for it.
    let old = Slow(
        phone.carrier(),
        Mutex::new(Some(Box::new(|| {
            let me = Person::from_phrase(&words).unwrap();
            let mut space = Space::open(&path).unwrap();
            space.disable_sync().unwrap();
            let to = FolderTransport::new(&other, &me);
            let mut engine = Engine::new(me);
            engine.set_up(&mut space, &to).unwrap();
            engine.sync(&mut space, &to).unwrap();
        }))),
    );
    assert!(
        phone
            .engine
            .fetch_blob(&mut phone.space, &old, &hash)
            .unwrap()
    );
    drop(old);
    let to = FolderTransport::new(&other, &phone.person);
    let mut space = Space::open(&path).unwrap();
    let mut engine = Engine::new(Person::from_phrase(&words).unwrap());
    for _ in 0..3 {
        engine.sync(&mut space, &to).unwrap();
    }
    let blobs = other
        .join("spaces")
        .join(&space.manifest().id)
        .join("blobs");
    assert!(
        blobs.exists(),
        "the new carrier never gets the file, and nothing says so"
    );
}

/// While it cannot be sent again, it is not up to date.
#[test]
fn what_the_folder_lost_twice_in_a_row_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut phone, _) = two(dir.path());
    let updates = phone.here().join("updates");
    phone.note("One", "Text.");
    phone.sync();
    assert_eq!(phone.sync().lost, 0);
    fs::remove_dir_all(&updates).unwrap();
    let report = phone.sync();
    assert_eq!(report.lost, 0);
    assert!(report.sent > 0);
    fs::remove_dir_all(&updates).unwrap();
    assert!(phone.sync().lost > 0);
}

#[test]
fn what_a_snapshot_covers_is_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut phone, _) = two(dir.path());
    for n in 0..4 {
        phone.note(&format!("Note {n}"), "Text.");
        phone.sync();
    }
    let carrier = phone.carrier().keeping(Duration::ZERO);
    phone.engine.compact(&mut phone.space, &carrier).unwrap();
    let report = phone.sync();
    assert_eq!((report.lost, report.sent), (0, 0));
    // Nor does losing the updates it covers matter.
    fs::remove_dir_all(phone.here().join("updates")).unwrap();
    let report = phone.sync();
    assert_eq!((report.lost, report.sent), (0, 0));
    fs::remove_dir_all(phone.here().join("snapshots")).unwrap();
    assert!(phone.sync().sent > 0);
}

/// The program that fills the folder notes the account in the same mark: the files are the same.
#[test]
fn only_the_first_line_of_the_mark_names_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let (_, phone, _) = two(dir.path());
    let mark = phone.folder.join(".mirror");
    let carrier = phone.carrier();
    assert_eq!(carrier.files_in().unwrap(), None);
    for text in ["one", "one\nan account"] {
        fs::write(&mark, text).unwrap();
        assert_eq!(carrier.files_in().unwrap().as_deref(), Some("one"));
    }
}

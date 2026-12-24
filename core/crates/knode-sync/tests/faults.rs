//! What went wrong once, or could: copies of a package, folders that arrive in pieces, updates that
//! are gone. Each test states what must hold.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use knode_format::{NewNode, NodeId, NodeUpdate, Properties, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport, Report, Transport};
use ulid::Ulid;

struct World {
    dir: tempfile::TempDir,
    phrase: String,
}

struct Device {
    space: Space,
    engine: Engine,
    by: Provenance,
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

impl World {
    fn new() -> World {
        World {
            dir: tempfile::tempdir().unwrap(),
            phrase: Person::generate().phrase().to_string(),
        }
    }
    fn person(&self) -> Person {
        Person::from_phrase(&self.phrase).unwrap()
    }
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
    fn carrier(&self, name: &str) -> FolderTransport {
        FolderTransport::new(self.folder(name), &self.person()).keeping(Duration::ZERO)
    }
    fn path(&self) -> PathBuf {
        self.dir.path().join(format!("{}.knode", Ulid::generate()))
    }
    fn set_up(&self, mut space: Space, name: &str, carrier: &dyn Transport) -> Device {
        let mut engine = Engine::new(self.person());
        engine.set_up(&mut space, carrier).unwrap();
        Device {
            space,
            engine,
            by: Provenance::person(name),
        }
    }
    fn first(&self, carrier: &dyn Transport) -> Device {
        self.set_up(
            Space::create(self.path(), "Garden").unwrap(),
            "Ada",
            carrier,
        )
    }
    fn join(&self, name: &str, carrier: &dyn Transport) -> Device {
        let id = carrier.spaces().unwrap().remove(0).id;
        self.set_up(
            Space::create_with_id(self.path(), "Garden", &id).unwrap(),
            name,
            carrier,
        )
    }
    /// The package as it is on disk now, opened by another run of the program.
    fn reopen(&self, device: &Device, path: &Path) -> Device {
        let space = Space::open(path).unwrap();
        Device {
            space,
            engine: Engine::new(self.person()),
            by: device.by.clone(),
        }
    }
}

impl Device {
    fn sync(&mut self, carrier: &dyn Transport) -> Report {
        self.engine.sync(&mut self.space, carrier).unwrap()
    }
    fn note(&mut self, title: &str, body: &str) -> NodeId {
        self.space
            .create_node(NewNode::note(title, body), &self.by)
            .unwrap()
            .id
    }
    fn write(&mut self, id: &NodeId, body: &str) {
        let update = NodeUpdate {
            body: Some(body.into()),
            ..NodeUpdate::default()
        };
        self.space.update_node(id, update, &self.by).unwrap();
    }
    fn body(&self, id: &NodeId) -> Option<String> {
        self.space.get_node(id).unwrap().map(|n| n.body)
    }
}

/// B is put back from an old copy after a snapshot let the carrier drop B's newer updates.
#[test]
fn restored_device_after_compaction_keeps_its_new_edits() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    let old = b.note("Old", "one");
    b.sync(&c);
    let backup = w.path();
    copy(b.space.path(), &backup);
    for i in 0..5 {
        b.write(&old, &format!("one {i}"));
        b.sync(&c);
    }
    a.sync(&c);
    a.engine.compact(&mut a.space, &c).unwrap();

    let mut b = w.reopen(&b, &backup);
    let new = b.note("After the restore", "years of work");
    for _ in 0..3 {
        b.sync(&c);
        a.sync(&c);
    }
    let mut fresh = w.join("Third", &c);
    fresh.sync(&c);
    assert_eq!(b.body(&new).as_deref(), Some("years of work"));
    assert_eq!(
        a.body(&new).as_deref(),
        Some("years of work"),
        "A never got it"
    );
    assert_eq!(
        fresh.body(&new).as_deref(),
        Some("years of work"),
        "a new device never got it"
    );
}

/// Two devices already have a copy; the second adds it while the updates of the first are
/// still downloading (Dropbox, iCloud Drive): the older text must not win.
#[test]
fn a_lagging_folder_does_not_bring_old_text_back() {
    let w = World::new();
    let (ca, cb) = (w.carrier("ca"), w.carrier("cb"));
    let mut plain = Space::create(w.path(), "Garden").unwrap();
    let by = Provenance::person("Ada");
    let id = plain
        .create_node(NewNode::note("Plan", "old text"), &by)
        .unwrap()
        .id;
    let copied = w.path();
    copy(plain.path(), &copied);
    std::thread::sleep(Duration::from_millis(20));
    let update = NodeUpdate {
        body: Some("NEW TEXT, a year later".into()),
        ..NodeUpdate::default()
    };
    plain.update_node(&id, update, &by).unwrap();
    let mut a = w.set_up(plain, "Ada", &ca);
    a.sync(&ca);
    a.space.rename("Renamed").unwrap();
    a.sync(&ca);

    // Only space.json has arrived on the other computer.
    let space = format!("spaces/{}", a.space.manifest().id);
    fs::create_dir_all(w.folder("cb").join(&space)).unwrap();
    fs::copy(
        w.folder("ca").join(&space).join("space.json"),
        w.folder("cb").join(&space).join("space.json"),
    )
    .unwrap();
    let mut b = w.set_up(Space::open(&copied).unwrap(), "Grace", &cb);
    b.sync(&cb);
    for _ in 0..2 {
        copy(&w.folder("ca"), &w.folder("cb"));
        copy(&w.folder("cb"), &w.folder("ca"));
        b.sync(&cb);
        a.sync(&ca);
    }
    assert_eq!(a.body(&id).as_deref(), Some("NEW TEXT, a year later"));
    assert_eq!(b.body(&id).as_deref(), Some("NEW TEXT, a year later"));
}

/// The same lag with an empty new device takes the name of the space back.
#[test]
fn a_lagging_folder_does_not_take_a_rename_back() {
    let w = World::new();
    let (ca, cb) = (w.carrier("ca"), w.carrier("cb"));
    let mut a = w.first(&ca);
    a.sync(&ca);
    a.space.rename("Renamed").unwrap();
    a.sync(&ca);
    let space = format!("spaces/{}", a.space.manifest().id);
    fs::create_dir_all(w.folder("cb").join(&space)).unwrap();
    fs::copy(
        w.folder("ca").join(&space).join("space.json"),
        w.folder("cb").join(&space).join("space.json"),
    )
    .unwrap();
    let mut b = w.join("Grace", &cb);
    b.sync(&cb);
    for _ in 0..2 {
        copy(&w.folder("ca"), &w.folder("cb"));
        copy(&w.folder("cb"), &w.folder("ca"));
        b.sync(&cb);
        a.sync(&ca);
    }
    assert_eq!(a.space.manifest().name, "Renamed");
}

/// The package is copied to a second computer and both write the same number before the
/// folder syncs; Dropbox keeps one file and renames the other.
#[test]
fn a_conflicted_copy_of_an_update_is_not_lost() {
    let w = World::new();
    let (c1, c2) = (w.carrier("c1"), w.carrier("c2"));
    let mut one = w.first(&c1);
    one.note("Shared", "x");
    one.sync(&c1);
    one.sync(&c1);
    let copied = w.path();
    copy(one.space.path(), &copied);
    copy(&w.folder("c1"), &w.folder("c2"));
    let mut two = w.reopen(&one, &copied);
    let n1 = one.note("From one", "1");
    let n2 = two.note("From two", "2");
    one.sync(&c1);
    two.sync(&c2);
    // The program that syncs the folder: the file of `one` wins, the other gets a new name.
    let updates = format!("spaces/{}/updates", one.space.manifest().id);
    for device in fs::read_dir(w.folder("c2").join(&updates)).unwrap() {
        for file in fs::read_dir(device.unwrap().path()).unwrap() {
            let file = file.unwrap().path();
            let there = w
                .folder("c1")
                .join(file.strip_prefix(w.folder("c2")).unwrap());
            if there.exists() && fs::read(&there).unwrap() != fs::read(&file).unwrap() {
                let name = format!(
                    "{} (conflicted copy)",
                    file.file_name().unwrap().to_str().unwrap()
                );
                fs::rename(&file, file.with_file_name(name)).unwrap();
            }
        }
    }
    copy(&w.folder("c1"), &w.folder("c2"));
    copy(&w.folder("c2"), &w.folder("c1"));
    for _ in 0..3 {
        one.sync(&c1);
        two.sync(&c1);
    }
    assert_eq!(
        two.body(&n1).as_deref(),
        Some("1"),
        "two never gets the note of one"
    );
    assert_eq!(
        one.body(&n2).as_deref(),
        Some("2"),
        "one never gets the note of two"
    );
}

/// After a restore, two different changes have the same name when what others wrote fills the
/// first page: the other device files the new note under the old change, with its author.
#[test]
fn changes_after_a_restore_have_their_own_name() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    b.sync(&c);
    let backup = w.path();
    copy(b.space.path(), &backup);
    let first = b.note("Before the restore", "1");
    b.sync(&c);
    for i in 0..201 {
        a.note(&format!("Note {i}"), "");
        a.sync(&c);
    }
    let mut b = w.reopen(&b, &backup);
    let second = b.note("After the restore", "2");
    for _ in 0..3 {
        b.sync(&c);
        a.sync(&c);
    }
    assert!(a.body(&first).is_some() && a.body(&second).is_some());
    let one = a.space.history(&first).unwrap()[0].change_id;
    let two = a.space.history(&second).unwrap()[0].change_id;
    assert_ne!(
        one, two,
        "two notes made by different changes share one change"
    );
}

/// Two devices attach different files under one name while apart: both must survive.
#[test]
fn two_files_of_one_name_are_both_kept() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    let id = a.note("Trip", "");
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    a.space
        .attach(&id, "image.png", &b"photo of Ada"[..], &a.by.clone())
        .unwrap();
    b.space
        .attach(&id, "image.png", &b"photo of Grace"[..], &b.by.clone())
        .unwrap();
    for _ in 0..2 {
        a.sync(&c);
        b.sync(&c);
    }
    let hashes: Vec<_> = a.space.attachments(&id).unwrap();
    assert_eq!(
        hashes.len(),
        2,
        "one of the two files is gone from the note"
    );
}

/// A note purged and then imported again (same id, from an export) is there but never syncs.
#[test]
fn a_purged_note_that_is_imported_again_syncs() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    let id = a.note("Diary", "text");
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    a.space.purge(&id, &a.by.clone()).unwrap();
    a.sync(&c);
    b.sync(&c);
    let node = knode_format::ImportedNode {
        id,
        node: NewNode::note("Diary", "text"),
        created_at: id.created_at(),
        updated_at: id.created_at(),
        created_by: a.by.clone(),
        updated_by: a.by.clone(),
    };
    let again = a
        .space
        .import_node(node, &Properties::new(), &a.by.clone())
        .unwrap()
        .id;
    for _ in 0..2 {
        a.sync(&c);
        b.sync(&c);
    }
    // Under another id: what was purged stays purged, whatever arrives late.
    assert_ne!(again, id);
    assert_eq!(a.body(&again).as_deref(), Some("text"));
    assert_eq!(
        b.body(&again).as_deref(),
        Some("text"),
        "it silently stays on one device"
    );
    assert_eq!(b.body(&id), None);
}

/// A device that was away while a snapshot let the carrier drop every update of another one
/// must still get them. Nothing later of that device is in the folder, so `pull` sees no gap.
#[test]
fn a_device_that_was_away_during_a_compaction_catches_up() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    let id = a.note("Written while Grace was away", "text");
    a.sync(&c);
    a.engine.compact(&mut a.space, &c).unwrap();
    let mut said = Vec::new();
    for _ in 0..3 {
        let report = b.sync(&c);
        said.push((report.received, report.waiting, report.refused.len()));
        a.sync(&c);
    }
    assert_eq!(
        b.body(&id).as_deref(),
        Some("text"),
        "never arrives, reports {said:?}"
    );
}

/// One device of the person has a clock that is a day ahead, so every clock of the space
/// counts up by one from there. A device put back from an old copy then gives new values the
/// same (clock, device) as the ones it forgot: the devices keep different values for ever.
#[test]
fn a_restore_with_a_clock_ahead_converges() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    let id = a.note("Plan", "");
    a.sync(&c);
    // What an update of a device a day ahead leaves here.
    let ahead = (Ulid::generate().timestamp_ms() + 86_400_000) << 16;
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    rusqlite::Connection::open(b.space.path().join("knode.db"))
        .unwrap()
        .execute(
            "UPDATE sync_state SET value = ?1 WHERE key = 'clock'",
            [ahead.to_string()],
        )
        .unwrap();
    let backup = w.path();
    copy(b.space.path(), &backup);
    let set = |d: &mut Device, value: &str| {
        let mut p = Properties::new();
        p.insert("status".into(), value.into());
        d.space.set_properties(&id, &p, &d.by.clone()).unwrap();
    };
    set(&mut b, "forgotten");
    b.sync(&c);
    a.sync(&c);
    let mut b = w.reopen(&b, &backup);
    set(&mut b, "new");
    // Captured before the carrier is asked, as when a first page brings nothing of its own.
    b.engine.capture(&mut b.space).unwrap();
    for _ in 0..3 {
        b.sync(&c);
        a.sync(&c);
    }
    let get = |d: &Device| d.space.property(&id, "status").unwrap();
    assert_eq!(get(&a), get(&b));
}

/// Two computers cloned with their notes write as one device, and one of them is gone before it can
/// know. What it sent is taken in by everyone, whichever of the two each one saw first.
#[test]
fn what_a_clone_sent_before_it_was_gone_reaches_everyone() {
    let w = World::new();
    let (c1, c2) = (w.carrier("c1"), w.carrier("c2"));
    let mut one = w.first(&c1);
    one.engine = Engine::new(w.person()).believing_packages();
    one.sync(&c1);
    let mut other = w.join("Grace", &c1);
    other.sync(&c1);
    let copied = w.path();
    copy(one.space.path(), &copied);
    copy(&w.folder("c1"), &w.folder("c2"));
    let mut two = w.reopen(&one, &copied);
    two.engine = Engine::new(w.person()).believing_packages();
    let n1 = one.note("From one", "1");
    let n2 = two.note("From two", "2");
    one.sync(&c1);
    other.sync(&c1);
    two.sync(&c2);
    let gone = two.space.sync_device().unwrap();
    assert_eq!(gone, one.space.sync_device().unwrap());
    drop(two);
    copy(&w.folder("c2"), &w.folder("c1"));
    for _ in 0..2 {
        other.sync(&c1);
        one.sync(&c1);
    }
    assert_ne!(one.space.sync_device().unwrap(), gone);
    let mut fresh = w.join("Third", &c1);
    fresh.sync(&c1);
    for device in [&one, &other, &fresh] {
        assert_eq!(device.body(&n1).as_deref(), Some("1"));
        assert_eq!(device.body(&n2).as_deref(), Some("2"));
    }
}

/// A note is erased for good, and the space leaves sync before the others know. It is erased
/// there too once the space is back.
#[test]
fn a_purge_is_said_again_when_a_space_comes_back() {
    let w = World::new();
    let c = w.carrier("c");
    let mut a = w.first(&c);
    let id = a.note("Diary", "text");
    a.sync(&c);
    let mut b = w.join("Grace", &c);
    b.sync(&c);
    a.space.purge(&id, &a.by.clone()).unwrap();
    a.engine.capture(&mut a.space).unwrap();
    a.space.disable_sync().unwrap();
    a.engine.set_up(&mut a.space, &c).unwrap();
    for _ in 0..2 {
        a.sync(&c);
        b.sync(&c);
    }
    assert_eq!(a.body(&id), None);
    assert_eq!(b.body(&id), None);
    assert!(b.space.history(&id).unwrap().is_empty());
}

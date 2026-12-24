//! A note erased for good is over for everyone, and on the other devices what each one had is in
//! Recently Deleted, on that device only, for 30 days. Also what a stop, a fork or a backup must
//! not undo.

mod folders;

use std::fs;
use std::path::Path;
use std::time::Duration;

use knode_format::{NewNode, NodeId, Provenance, Space, Timestamp};
use knode_sync::FolderTransport;
use knode_sync::keys::Person;

use folders::*;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn ada() -> Provenance {
    Provenance::person("Ada")
}

fn nap() {
    std::thread::sleep(Duration::from_millis(5));
}

/// What a device has of a note that was erased elsewhere: its only copy.
fn copy_of(device: &Device) -> NodeId {
    let gone = device.space.deleted_nodes(9).unwrap();
    assert_eq!(gone.len(), 1);
    gone[0].id
}

/// Two devices with a note both had from before sync.
fn from_before(dir: &Path) -> (Device, Device, NodeId) {
    let phrase = phrase();
    let mut space = Space::create(dir.join("Mac.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let note = NewNode::note("Plan", "LONG OLD TEXT");
    let plan = space.create_node(note, &ada()).unwrap().id;
    let mut mac = Device::new(dir, &phrase, "Mac", space);
    mac.sync();
    copy(&mac.folder, &dir.join("Phone-carrier"));
    let space = Space::create_with_id(dir.join("Phone.knode"), "Garden", &id).unwrap();
    let mut phone = Device::new(dir, &phrase, "Phone", space);
    settle(&mut mac, &mut phone);
    (mac, phone, plan)
}

/// A text put back as it was wins as any other edit.
#[test]
fn a_text_put_back_while_off_or_in_a_fork_stays() {
    for fork in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = from_before(dir.path());
        phone.write(&plan, "oops");
        settle(&mut mac, &mut phone);
        nap();
        if fork {
            mac.change_key();
            phone.change_key();
            phone.write(&plan, "LONG OLD TEXT");
            mac.sync();
            phone.sync();
            replace(&mac, &phone);
        } else {
            stop(&mut phone);
            phone.write(&plan, "LONG OLD TEXT");
            start(&mut phone);
        }
        settle(&mut mac, &mut phone);
        assert_eq!(texts(&mac), [("Plan".into(), "LONG OLD TEXT".into())]);
        assert_eq!(texts(&mac), texts(&phone));
    }
}

/// The same with two packages that never synced, one of which went back to the text both had.
#[test]
fn a_text_put_back_before_the_first_sync_stays() {
    let dir = tempfile::tempdir().unwrap();
    let phrase = phrase();
    let mut space = Space::create(dir.path().join("Mac.knode"), "Garden").unwrap();
    let plan = space
        .create_node(NewNode::note("Plan", "OLD TEXT"), &ada())
        .unwrap()
        .id;
    copy(
        &dir.path().join("Mac.knode"),
        &dir.path().join("Phone.knode"),
    );
    let mut mac = Device::new(dir.path(), &phrase, "Mac", space);
    mac.sync();
    nap();
    mac.write(&plan, "oops");
    mac.sync();
    nap();
    copy(&mac.folder, &dir.path().join("Phone-carrier"));
    let mut space = Space::open(dir.path().join("Phone.knode")).unwrap();
    for text in ["something else", "OLD TEXT"] {
        let body = knode_format::NodeUpdate {
            body: Some(text.into()),
            ..Default::default()
        };
        space.update_node(&plan, body, &ada()).unwrap();
        nap();
    }
    let mut phone = Device::new(dir.path(), &phrase, "Phone", space);
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "OLD TEXT"), with(&phone, "OLD TEXT")), (1, 1));
}

/// A text everybody had read does not come back after it is erased.
#[test]
fn a_note_from_the_trash_of_before_sync_is_erased_too() {
    for edit in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let phrase = phrase();
        let mut space = Space::create(dir.path().join("Phone.knode"), "Garden").unwrap();
        let id = space.manifest().id.clone();
        let plan = space
            .create_node(NewNode::note("Plan", "MY SECRET"), &ada())
            .unwrap()
            .id;
        space.delete_node(&plan, &ada()).unwrap();
        let mut phone = Device::new(dir.path(), &phrase, "Phone", space);
        phone.sync();
        copy(&phone.folder, &dir.path().join("Mac-carrier"));
        let space = Space::create_with_id(dir.path().join("Mac.knode"), "Garden", &id).unwrap();
        let mut mac = Device::new(dir.path(), &phrase, "Mac", space);
        settle(&mut mac, &mut phone);
        restore(&mut phone, &plan);
        settle(&mut mac, &mut phone);
        if edit {
            phone.write(&plan, "another thing");
            settle(&mut mac, &mut phone);
        }
        erase(&mut mac, &plan);
        settle(&mut mac, &mut phone);
        assert_eq!((texts(&phone).len(), texts(&mac).len()), (0, 0));
        assert_eq!((trash(&phone).len(), trash(&mac).len()), (1, 0));
    }
}

/// Erased, and before anything takes note of it the space stops, or finds that its branch lost.
#[test]
fn a_purge_right_before_sync_stops_is_said_when_it_starts() {
    for fork in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        phone.write(&plan, "MY SECRET");
        settle(&mut mac, &mut phone);
        if fork {
            mac.change_key();
            phone.change_key();
            mac.sync();
            phone.sync();
        }
        erase(&mut phone, &plan);
        if fork {
            replace(&mac, &phone);
        } else {
            stop(&mut phone);
            start(&mut phone);
        }
        settle(&mut mac, &mut phone);
        assert_eq!((texts(&mac), texts(&phone)), (vec![], vec![]));
        assert!(mac.space.history(&plan).unwrap().is_empty());
        assert_eq!((trash(&mac).len(), trash(&phone).len()), (1, 0));
    }
}

/// Erased while sync is off only to start again: the carrier could not be reached.
#[test]
fn a_purge_while_sync_starts_again_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone.space.set_starts_sync_again(true).unwrap();
    stop(&mut phone);
    erase(&mut phone, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac), texts(&phone)), (vec![], vec![]));
}

/// Whatever sync does, the copy stays on its device and nobody else hears of it.
#[test]
fn a_copy_never_travels() {
    for way in 0..4 {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        phone.write(&plan, "One. Two. UNSEEN");
        phone
            .space
            .attach(&plan, "a.txt", &b"ONLY COPY"[..], &ada())
            .unwrap();
        erase(&mut mac, &plan);
        settle(&mut mac, &mut phone);
        match way {
            1 => {
                stop(&mut phone);
                start(&mut phone);
            }
            2 => {
                mac.change_key();
                phone.change_key();
                mac.sync();
                phone.sync();
                replace(&mac, &phone);
            }
            3 => {
                let c = phone.carrier();
                phone.engine.compact(&mut phone.space, &c).unwrap();
            }
            _ => {}
        }
        settle(&mut mac, &mut phone);
        assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
        assert_eq!(trash_with(&phone, "UNSEEN"), 1);
        assert_eq!(phone.space.sync_kept().unwrap().len(), 1);
        assert!(trash(&mac).is_empty());
        assert!(mac.space.missing_blobs().unwrap().is_empty());
        assert!(phone.space.blobs_to_send().unwrap().is_empty());
    }
}

/// Text, title, history, tags, properties, files and canvas: all of it, not yet sent or not.
#[test]
fn the_copy_is_whole_and_comes_back_as_a_new_note() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let other = phone.note("Other", "Stays.");
    settle(&mut mac, &mut phone);
    phone
        .space
        .attach(&plan, "only.txt", &b"ONLY COPY"[..], &ada())
        .unwrap();
    phone
        .space
        .set_property(&plan, "status", "draft", &ada())
        .unwrap();
    phone.space.link(&plan, &other, "related", &ada()).unwrap();
    phone.sync();
    phone.write(&plan, "One. Two. NOT SENT");
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    let copy = copy_of(&phone);
    assert_ne!(copy, plan);
    let bodies: Vec<_> = phone.space.history(&copy).unwrap();
    assert_eq!(bodies[0].body, "One. Two.");
    restore(&mut phone, &copy);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(device.body(&copy), "One. Two. NOT SENT");
        assert_eq!(device.space.attachments(&copy).unwrap().len(), 1);
        let properties = device.space.properties(&copy).unwrap();
        assert_eq!(properties.get("status").map(String::as_str), Some("draft"));
        let links = device.space.links_from(&copy).unwrap();
        assert!(links.iter().any(|l| l.to == other));
    }
    assert!(phone.space.sync_kept().unwrap().is_empty());
    assert!(mac.space.missing_blobs().unwrap().len() <= 1);
    let c = mac.carrier();
    mac.engine.bring_all(&mut mac.space, &c).unwrap();
    assert!(mac.space.missing_blobs().unwrap().is_empty());
}

/// It goes 30 days after the news came. A clock put back only makes it last longer.
#[test]
fn the_copy_goes_after_30_days_or_when_the_person_empties_it() {
    for by_hand in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        phone.write(&plan, "xylophonesecret");
        phone
            .space
            .attach(&plan, "a.txt", &b"xylophonesecret"[..], &ada())
            .unwrap();
        settle(&mut mac, &mut phone);
        erase(&mut mac, &plan);
        settle(&mut mac, &mut phone);
        let now = Timestamp::now().0;
        let knode = Provenance::system();
        for at in [now + 29 * DAY, now - 400 * DAY, now] {
            phone.space.free_expired(Timestamp(at), &knode).unwrap();
            assert_eq!(trash(&phone).len(), 1);
        }
        if by_hand {
            let copy = copy_of(&phone);
            assert!(phone.space.purge(&copy, &knode).is_err());
            phone.space.purge(&copy, &ada()).unwrap();
        } else {
            // Counted a day at most each time.
            for day in 1..=30 {
                let later = Timestamp(now + day * DAY);
                phone.space.free_expired(later, &knode).unwrap();
            }
        }
        assert!(trash(&phone).is_empty());
        assert_eq!(left_of(&phone), Vec::<String>::new());
        // Nobody hears of it.
        let sent = phone.sync().sent;
        assert_eq!(sent, 0);
        settle(&mut mac, &mut phone);
    }
}

/// Where the word is left in a package.
fn left_of(device: &Device) -> Vec<String> {
    let mut left = Vec::new();
    let db = rusqlite::Connection::open(device.space.path().join("knode.db")).unwrap();
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    for table in tables {
        let Ok(mut found) = db.prepare(&format!("SELECT * FROM \"{table}\"")) else {
            continue;
        };
        let columns = found.column_count();
        let mut rows = found.query([]).unwrap();
        while let Ok(Some(row)) = rows.next() {
            for i in 0..columns {
                use rusqlite::types::ValueRef::{Blob, Text};
                let (Text(bytes) | Blob(bytes)) = row.get_ref(i).unwrap() else {
                    continue;
                };
                if String::from_utf8_lossy(bytes)
                    .to_lowercase()
                    .contains("xylophone")
                {
                    left.push(format!("{table}.{i}"));
                }
            }
        }
    }
    let mut blobs = vec![device.space.path().join("blobs")];
    while let Some(at) = blobs.pop() {
        for entry in fs::read_dir(at).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                blobs.push(path);
            } else {
                left.push(path.display().to_string());
            }
        }
    }
    left
}

/// Where it is erased nothing is left, also in the index of words.
#[test]
fn nothing_is_left_where_it_is_erased() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone.write(&plan, "xylophonesecret in the text");
    phone
        .space
        .attach(&plan, "s.txt", &b"xylophonesecret"[..], &ada())
        .unwrap();
    settle(&mut mac, &mut phone);
    stop(&mut mac);
    start(&mut mac);
    settle(&mut mac, &mut phone);
    phone.write(&plan, "xylophonesecret in the text, more");
    settle(&mut mac, &mut phone);
    assert!(!left_of(&mac).is_empty());
    erase(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!(left_of(&mac), Vec::<String>::new());
}

/// The package of the author is put back from a backup: what it had sent comes back from the others,
/// and someone who never saw it erases the note.
#[test]
fn what_came_back_after_a_backup_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let backup = dir.path().join("backup");
    copy(phone.space.path(), &backup);
    phone.write(&plan, "One. Two. A WEEK OF WORK");
    phone.sync();
    put_back(&mut phone, &backup, dir.path());
    phone.sync();
    assert_eq!(with(&phone, "A WEEK"), 1);
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    assert_eq!(texts(&phone).len(), 0);
    assert_eq!(trash_with(&phone, "A WEEK"), 1);
}

/// The snapshot that stands for the updates is damaged.
#[test]
fn a_damaged_snapshot_of_its_own_is_made_up_for() {
    let dir = tempfile::tempdir().unwrap();
    let phrase = phrase();
    let space = Space::create(dir.path().join("Mac.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let mut mac = Device::new(dir.path(), &phrase, "Mac", space);
    for i in 0..5 {
        mac.note(&format!("N{i}"), &format!("TEXT {i}"));
        mac.sync();
    }
    let person = Person::from_phrase(&phrase).unwrap();
    let carrier = FolderTransport::new(&mac.folder, &person).keeping(Duration::ZERO);
    mac.engine.compact(&mut mac.space, &carrier).unwrap();
    let snapshots = fs::read_dir(mac.here().join("snapshots"));
    let snapshot = snapshots.unwrap().next().unwrap().unwrap().path();
    let bytes = fs::read(&snapshot).unwrap();
    fs::write(&snapshot, &bytes[..bytes.len() - 40]).unwrap();
    // A day later.
    mac.space.set_sync_value("files_checked", None).unwrap();
    mac.sync();
    copy(&mac.folder, &dir.path().join("Phone-carrier"));
    let space = Space::create_with_id(dir.path().join("Phone.knode"), "Garden", &id).unwrap();
    let mut phone = Device::new(dir.path(), &phrase, "Phone", space);
    let report = phone.sync();
    assert_eq!((texts(&phone).len(), report.missing), (5, 0));
}

/// An entry of the lost branch that arrives after the person stopped and started.
#[test]
fn the_lost_branch_is_known_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    mac.change_key();
    phone.change_key();
    phone.change_key();
    let third = format!("log/{:020}", 3);
    let orphan = fs::read(phone.here().join(&third)).unwrap();
    replace(&mac, &phone);
    phone.sync();
    stop(&mut phone);
    start(&mut phone);
    phone.sync();
    fs::write(phone.here().join(&third), &orphan).unwrap();
    assert!(!phone.sync().log_waiting);
    phone.change_key();
}

/// A purge that waits for its turn behind what a space had before sync.
#[test]
fn a_note_of_before_sync_that_was_erased_elsewhere_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. WRITTEN WHILE OFF");
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    start(&mut phone);
    phone.write(&plan, "One. Two. WRITTEN WHILE OFF AND ON");
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
    assert_eq!(trash_with(&phone, "OFF AND ON"), 1);
}

/// A canvas is a note too: what is on it goes with the copy, and comes back.
#[test]
fn a_canvas_is_set_aside_with_its_note() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let made = phone
        .space
        .create_canvas(NewNode::note("Board", ""), &ada())
        .unwrap();
    let board = made.node_id.unwrap();
    let group = knode_format::GroupSpec {
        id: None,
        label: "MY GROUP".into(),
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        display: knode_format::ViewDisplay::Open,
    };
    phone.space.set_group(&made.id, &group, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    erase(&mut mac, &board);
    settle(&mut mac, &mut phone);
    let copy = copy_of(&phone);
    for restart in [false, true] {
        if restart {
            stop(&mut phone);
            start(&mut phone);
        }
        settle(&mut mac, &mut phone);
        assert!(mac.space.canvas(&copy).unwrap().is_none());
    }
    restore(&mut phone, &copy);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        let view = device.space.canvas(&copy).unwrap().unwrap();
        assert_ne!(view.id, made.id);
        assert_eq!(device.space.groups(&view.id).unwrap()[0].label, "MY GROUP");
    }
    assert_eq!(texts(&mac).len(), 2, "{plan}");
}

/// A note deleted while the space did not sync comes back from the others with what was written in
/// it here.
#[test]
fn what_was_written_before_a_deletion_while_off_comes_back_too() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. PLUMS");
    phone.space.delete_node(&plan, &ada()).unwrap();
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "PLUMS"), with(&phone, "PLUMS")), (1, 1));
}

/// Restored as it was before and deleted again: the text another device wrote meanwhile stays.
#[test]
fn an_old_version_put_back_and_deleted_hides_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone.write(&plan, "Plums");
    phone.space.delete_node(&plan, &ada()).unwrap();
    phone.sync();
    mac.write(&plan, "One. Two. PEARS");
    let first = phone.space.history(&plan).unwrap()[0].seq;
    phone.space.restore(&plan, first, &ada()).unwrap();
    phone.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "PEARS"), with(&phone, "PEARS")), (1, 1));
}

/// Recently Deleted has the text the note had when it was deleted, also where it was not seen.
#[test]
fn a_deleted_note_has_the_last_text() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. PEARS");
    phone.space.delete_node(&plan, &ada()).unwrap();
    mac.space.delete_node(&plan, &ada()).unwrap();
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert!(texts(&mac).is_empty());
    assert_eq!(trash_with(&mac, "PEARS"), 1);
    restore(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "PEARS"), with(&phone, "PEARS")), (1, 1));
}

/// A file attached and its note deleted before anything was sent, while another device writes in it.
#[test]
fn a_file_of_a_note_deleted_at_once_comes_back_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    mac.write(&plan, "One. Two. PEARS");
    phone
        .space
        .attach(&plan, "a.txt", &b"ONLY COPY"[..], &ada())
        .unwrap();
    phone.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(with(device, "PEARS"), 1);
        assert_eq!(device.space.attachments(&plan).unwrap().len(), 1);
    }
}

/// A file that arrives for a note deleted here is not taken out by restoring the note.
#[test]
fn a_file_that_arrives_for_a_deleted_note_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let attach = |device: &mut Device| {
        let bytes = &b"ONLY COPY"[..];
        device.space.attach(&plan, "a.txt", bytes, &ada()).unwrap();
    };
    attach(&mut phone);
    phone.space.delete_node(&plan, &ada()).unwrap();
    phone.sync();
    mac.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    restore(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(device.space.attachments(&plan).unwrap().len(), 1);
    }
}

/// A file attached while the space did not sync, in a note others deleted after.
#[test]
fn a_file_attached_while_off_brings_its_note_back() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    let bytes = &b"ONLY COPY"[..];
    phone.space.attach(&plan, "a.txt", bytes, &ada()).unwrap();
    nap();
    mac.write(&plan, "One. Two. PEARS");
    mac.space.delete_node(&plan, &ada()).unwrap();
    mac.sync();
    mirror(&mac, &phone);
    start(&mut phone);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(texts(device).len(), 1);
        assert_eq!(device.space.attachments(&plan).unwrap().len(), 1);
    }
}

//! What a device had of a note erased elsewhere is in its Recently Deleted, whole, whatever became of
//! sync before, and a deletion takes only what it had seen: the cases the reviews found.

mod folders;

use std::fs;
use std::time::Duration;

use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};

use folders::*;

/// The note is over for everyone, the one who erased it has nothing of it, and the other has its copy:
/// how many of those have the edit.
fn over(mac: &Device, phone: &Device, erased: &NodeId) -> usize {
    assert_eq!((texts(mac), texts(phone)), (vec![], vec![]));
    assert!(mac.space.history(erased).unwrap().is_empty());
    trash_with(phone, "A WEEK")
}

/// Deleted before sync (re)starts, restored, edited; another erases it without having seen the edit.
fn restored(write: bool, restart: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone
        .space
        .delete_node(&plan, &Provenance::person("Ada"))
        .unwrap();
    settle(&mut mac, &mut phone);
    if restart {
        stop(&mut phone);
        start(&mut phone);
        settle(&mut mac, &mut phone);
    }
    restore(&mut phone, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!((with(&mac, "One."), with(&phone, "One.")), (1, 1));
    if write {
        phone.write(&plan, "One. Two. A WEEK OF WORK");
    }
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    over(&mac, &phone, &plan)
}
#[test]
fn control_restored_no_restart() {
    assert_eq!(restored(true, false), 1);
    assert_eq!(restored(false, false), 0);
}
#[test]
fn unseen_edit_of_a_restored_note_after_a_restart() {
    assert_eq!(restored(true, true), 1);
}
#[test]
fn untouched_restored_note_stays_erased_after_a_restart() {
    assert_eq!(restored(false, true), 0);
}

/// The Mac edits, then the phone deletes without having seen it.
fn swallowed(fork: bool) -> (usize, usize) {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    if fork {
        mac.change_key();
        phone.change_key();
    }
    mac.write(&plan, "One. Two. A WEEK OF WORK");
    std::thread::sleep(Duration::from_millis(5));
    phone
        .space
        .delete_node(&plan, &Provenance::person("Ada"))
        .unwrap();
    mac.sync();
    phone.sync();
    if fork {
        replace(&mac, &phone);
    }
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    (with(&mac, "A WEEK"), with(&phone, "A WEEK"))
}
#[test]
fn control_delete_that_had_not_seen_an_edit() {
    assert_eq!(swallowed(false), (1, 1));
}
#[test]
fn delete_of_who_gives_way_that_had_not_seen_an_edit() {
    assert_eq!(swallowed(true), (1, 1));
}

/// The entries of the winner arrive out of order: 4 and 5 before 3.
#[test]
fn later_entries_of_the_winner_that_arrive_first_are_not_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    phone.change_key();
    mac.change_key();
    mac.change_key();
    let n = |n: u64| format!("log/{n:020}");
    let all = fs::read_dir(mac.here().join("log")).unwrap().count() as u64 + 1;
    let last = mac.here().join(n(all));
    fs::copy(&last, phone.here().join(n(all))).unwrap();
    let report = phone.try_sync().unwrap();
    assert!(report.log_waiting && report.refused.is_empty());
    assert!(
        phone.here().join(n(all)).exists(),
        "the phone removed an entry of the winner"
    );
}
/// As above, but the note was edited and deleted while sync was off.
fn restored_off(write: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone
        .space
        .delete_node(&plan, &Provenance::person("Ada"))
        .unwrap();
    settle(&mut mac, &mut phone);
    let other = phone.note("Second", "First text.");
    settle(&mut mac, &mut phone);
    stop(&mut phone);
    phone.write(&other, "First text. Second text.");
    phone
        .space
        .delete_node(&other, &Provenance::person("Ada"))
        .unwrap();
    start(&mut phone);
    settle(&mut mac, &mut phone);
    if phone.space.get_node(&other).unwrap().is_none() {
        restore(&mut phone, &other);
    } else {
        phone.write(&other, "First text. Second text.");
    }
    settle(&mut mac, &mut phone);
    if write {
        phone.write(&other, "First text. Second text. A WEEK OF WORK");
    }
    erase(&mut mac, &other);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    over(&mac, &phone, &other)
}
#[test]
fn off_unseen_edit() {
    assert_eq!(restored_off(true), 1);
}
#[test]
fn off_untouched() {
    assert_eq!(restored_off(false), 0);
}

/// A note deleted before the space ever synced, restored once it does.
fn first_time(write: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let phrase = phrase();
    let ada = Provenance::person("Ada");
    let mut space = Space::create(dir.path().join("Phone.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let plan = space
        .create_node(NewNode::note("Plan", "One. Two."), &ada)
        .unwrap()
        .id;
    space.delete_node(&plan, &ada).unwrap();
    let mut phone = Device::new(dir.path(), &phrase, "Phone", space);
    phone.sync();
    copy(&phone.folder, &dir.path().join("Mac-carrier"));
    let space = Space::create_with_id(dir.path().join("Mac.knode"), "Garden", &id).unwrap();
    let mut mac = Device::new(dir.path(), &phrase, "Mac", space);
    settle(&mut mac, &mut phone);
    restore(&mut phone, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!(with(&mac, "One."), 1);
    if write {
        phone.write(&plan, "One. Two. A WEEK OF WORK");
    }
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    over(&mac, &phone, &plan)
}
#[test]
fn first_unseen_edit() {
    assert_eq!(first_time(true), 1);
}
#[test]
fn first_untouched() {
    assert_eq!(first_time(false), 0);
}

/// The same, to its end: the winner is gone, so nobody gives the entry back.
fn cut(arrives_in_order: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    phone.change_key();
    mac.change_key();
    mac.change_key();
    mac.note("Mac", "WRITTEN UNDER THE LAST KEY");
    mac.sync();
    let n = |n: u64| format!("log/{n:020}");
    if !arrives_in_order {
        // One folder: what is taken out here is taken out of the store and of the Mac, which is off.
        fs::copy(mac.here().join(n(3)), phone.here().join(n(3))).unwrap();
        phone.try_sync().ok();
        if !phone.here().join(n(3)).exists() {
            fs::remove_file(mac.here().join(n(3))).unwrap();
        }
    }
    replace(&mac, &phone);
    for _ in 0..4 {
        phone.try_sync().ok();
    }
    with(&phone, "LAST KEY")
}
#[test]
fn control_in_order() {
    assert_eq!(cut(true), 1);
}
#[test]
fn notes_under_an_entry_that_was_cut() {
    assert_eq!(cut(false), 1);
}

/// The file of an update of its own is there and damaged: is it said or sent again?
#[test]
fn a_damaged_update_of_its_own_is_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    phone.note("New", "ONLY ON THE PHONE");
    phone.sync();
    let updates = phone.here().join("updates");
    let newest = fs::read_dir(updates)
        .unwrap()
        .flat_map(|d| fs::read_dir(d.unwrap().path()).unwrap())
        .map(|f| f.unwrap().path())
        .max_by_key(|p| fs::metadata(p).unwrap().modified().unwrap())
        .unwrap();
    fs::write(&newest, b"").unwrap();
    let mut missing = 1;
    for _ in 0..3 {
        phone.sync();
        mirror(&mac, &phone);
        missing = mac.sync().missing;
    }
    assert_eq!((with(&mac, "ONLY ON"), missing), (1, 0));
}

/// Written while off, written again after starting and before the first round, and again after it.
fn off_on(before: bool, after: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "One. Two. A WEEK");
    start(&mut phone);
    if before {
        phone.write(&plan, "One. Two. A WEEK OF");
    }
    phone.sync();
    if after {
        phone.write(&plan, "One. Two. A WEEK OF WORK");
    }
    erase(&mut mac, &plan);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    over(&mac, &phone, &plan)
}
#[test]
fn offon_none() {
    assert_eq!(off_on(false, false), 1);
}
#[test]
fn offon_before() {
    assert_eq!(off_on(true, false), 1);
}
#[test]
fn offon_after() {
    assert_eq!(off_on(false, true), 1);
}
#[test]
fn offon_both() {
    assert_eq!(off_on(true, true), 1);
}

/// A note this device made, edited while off, and again (shorter) in the same program run.
fn same_run(long: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    let id = phone.note("List", "A text that is long enough to count.");
    settle(&mut mac, &mut phone);
    stop(&mut phone);
    phone.write(&id, "A text that is long enough to count. A WEEK OF WORK.");
    start(&mut phone);
    phone.sync();
    let end = if long {
        " And one more line that is longer than the whole text it was made with."
    } else {
        " More."
    };
    phone.write(
        &id,
        &format!("A text that is long enough to count. A WEEK OF WORK.{end}"),
    );
    erase(&mut mac, &id);
    mac.sync();
    mirror(&mac, &phone);
    settle(&mut mac, &mut phone);
    trash_with(&phone, "A WEEK OF WORK")
}
#[test]
fn control_a_long_edit_in_the_same_run() {
    assert_eq!(same_run(true), 1);
}
#[test]
fn a_short_edit_in_the_same_run() {
    assert_eq!(same_run(false), 1);
}

/// A file of a note in the trash, or one taken out of a note, that is only on the carrier.
#[test]
fn files_of_the_trash_are_brought_before_the_carrier_goes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let ada = Provenance::person("Ada");
    phone
        .space
        .attach(&plan, "map.txt", &b"North is up"[..], &ada)
        .unwrap();
    settle(&mut mac, &mut phone);
    mac.space.delete_node(&plan, &ada).unwrap();
    mac.sync();
    let c = mac.carrier();
    mac.engine.bring_all(&mut mac.space, &c).unwrap();
    restore(&mut mac, &plan);
    let files = mac.space.missing_blobs().unwrap().len();
    assert_eq!(files, 0, "said that all was here, and it is not");
}

/// Two texts of one note, written apart while sync was off, are edits of one text.
#[test]
fn what_two_devices_wrote_while_off_is_all_in_the_note() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    phone.write(&plan, "One. Two. FROM THE PHONE");
    stop(&mut phone);
    start(&mut phone);
    std::thread::sleep(Duration::from_millis(5));
    stop(&mut mac);
    mac.write(&plan, "FROM THE MAC One. Two.");
    start(&mut mac);
    settle(&mut mac, &mut phone);
    for text in ["FROM THE PHONE", "FROM THE MAC"] {
        assert_eq!((with(&mac, text), with(&phone, text)), (1, 1), "{text}");
    }
}

/// Two texts of one note from before sync: when it is erased elsewhere, the one that was not on
/// screen is in Recently Deleted too.
#[test]
fn every_text_of_a_note_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let phrase = phrase();
    let ada = Provenance::person("Ada");
    let mut space = Space::create(dir.path().join("Mac.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let plan = space
        .create_node(NewNode::note("Plan", "Same."), &ada)
        .unwrap()
        .id;
    copy(
        &dir.path().join("Mac.knode"),
        &dir.path().join("Phone.knode"),
    );
    let mut mac = Device::new(dir.path(), &phrase, "Mac", space);
    mac.write(&plan, "FROM THE MAC");
    mac.sync();
    copy(&mac.folder, &dir.path().join("Phone-carrier"));
    let mut space = Space::open(dir.path().join("Phone.knode")).unwrap();
    assert_eq!(space.manifest().id, id);
    let phones = NodeUpdate {
        body: Some("ON THE PHONE".into()),
        ..NodeUpdate::default()
    };
    space.update_node(&plan, phones, &ada).unwrap();
    let mut phone = Device::new(dir.path(), &phrase, "Phone", space);
    settle(&mut mac, &mut phone);
    assert_eq!(texts(&mac), texts(&phone));
    erase(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
    for text in ["FROM THE MAC", "ON THE PHONE"] {
        assert_eq!(
            (trash_with(&mac, text), trash_with(&phone, text)),
            (0, 1),
            "{text}"
        );
    }
    // The person is told once.
    assert_eq!(phone.space.sync_kept().unwrap().len(), 1);
}

/// What was known when sync stopped is still known after it stops again before its turn or after.
#[test]
fn a_second_stop_forgets_nothing() {
    for (round, write) in [(false, true), (true, true), (false, false), (true, false)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        if write {
            phone.write(&plan, "One. Two. A WEEK OF WORK");
            phone.engine.capture(&mut phone.space).unwrap();
        }
        for _ in 0..3 {
            stop(&mut phone);
            start(&mut phone);
            if round {
                phone.sync();
            }
        }
        erase(&mut mac, &plan);
        mac.sync();
        mirror(&mac, &phone);
        settle(&mut mac, &mut phone);
        assert_eq!(
            over(&mac, &phone, &plan),
            usize::from(write),
            "{round} {write}"
        );
    }
}

/// Nothing made from a note stays in the package after it is erased, while sync is off too.
#[test]
fn an_erased_note_leaves_nothing_in_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let other = phone.note("Other", "Four. Five.");
    settle(&mut mac, &mut phone);
    let ada = Provenance::person("Ada");
    phone.space.delete_node(&other, &ada).unwrap();
    stop(&mut phone);
    for id in [&plan, &other] {
        if phone.space.get_node(id).unwrap().is_some() {
            phone.space.delete_node(id, &ada).unwrap();
        }
        phone.space.purge(id, &ada).unwrap();
        let db = rusqlite::Connection::open(phone.space.path().join("knode.db")).unwrap();
        let left: i64 = db
            .query_row(
                "SELECT (SELECT count(*) FROM sync_state WHERE instr(key, ?1) > 0)
                      + (SELECT count(*) FROM sync_aside WHERE node_id = ?1)
                      + (SELECT count(*) FROM sync_left WHERE node_id = ?1)
                      + (SELECT count(*) FROM sync_docs WHERE node_id = ?1)",
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
}

/// What is taken out of the log is kept aside, and an entry of a kind this version does not know
/// is never taken out.
#[test]
fn only_what_follows_the_lost_branch_is_put_aside() {
    for newer in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, _) = two(dir.path());
        mac.change_key();
        phone.change_key();
        phone.change_key();
        let third = format!("log/{:020}", 3);
        let mut entry = fs::read(phone.here().join(&third)).unwrap();
        if newer {
            let kind = "knode-log-v1".len() + 4 + 26 + 8 + 32 + 4 + 26;
            assert_eq!(entry[kind], 5);
            entry[kind] = 99;
        }
        replace(&mac, &phone);
        fs::write(phone.here().join(&third), &entry).unwrap();
        // The changed one has no good signature: it stops the space, and stays where it is.
        assert_eq!(phone.try_sync().is_err(), newer);
        assert_eq!(phone.here().join(&third).exists(), newer);
        let aside: Vec<_> = fs::read_dir(phone.here().join("cut"))
            .into_iter()
            .flatten()
            .map(|file| fs::read(file.unwrap().path()).unwrap())
            .collect();
        assert_eq!(aside, if newer { vec![] } else { vec![entry] });
    }
}

//! What reaches the other devices when a note is erased for good: the news always, the text never
//! to who joins later, and nobody ends with something different.

mod common;
mod folders;

use std::path::Path;

use common::raw;
use folders::*;
use knode_format::{
    NewNode, NodeId, PositionSpec, Provenance, Space, Timestamp, kinds, link_kinds,
};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn ada() -> Provenance {
    Provenance::person("Ada")
}

fn count(space: &Space, sql: &str) -> i64 {
    raw(space).query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Another device of the same person, with nothing yet.
fn joins(dir: &Path, one: &Device, name: &str) -> Device {
    let id = one.space.manifest().id.clone();
    let space = Space::create_with_id(dir.join(format!("{name}.knode")), "Garden", &id).unwrap();
    copy(&one.folder, &dir.join(format!("{name}-carrier")));
    Device::new(dir, one.person.phrase().as_ref(), name, space)
}

fn holds(space: &Space, text: &str) -> bool {
    let conn = raw(space);
    ["nodes", "history"].iter().any(|table| {
        let sql = format!("SELECT count(*) FROM {table} WHERE instr(body, ?1) > 0");
        conn.query_row(&sql, [text], |r| r.get::<_, i64>(0))
            .unwrap()
            > 0
    })
}

/// Nothing but the purge changes when the note was in Recently Deleted, and it is sent.
#[test]
fn a_note_erased_from_recently_deleted_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    mac.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    mac.space.purge(&plan, &ada()).unwrap();
    assert!(mac.space.has_changes_since_capture().unwrap());
    assert_eq!(mac.sync().sent, 1);
    settle(&mut mac, &mut phone);
    let known =
        format!("SELECT count(*) FROM sync_fields WHERE field = 'purged' AND id = '{plan}'");
    assert_eq!(count(&phone.space, &known), 1);
    // What the phone had is a copy of its own, for 30 days.
    assert_eq!(count(&phone.space, "SELECT count(*) FROM sync_aside"), 1);
    assert_eq!(trash(&phone).len(), 1);
}

/// The text is still in the updates, or in a snapshot, of before.
#[test]
fn a_device_that_joins_never_gets_what_was_erased() {
    for snapshot in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, _) = two(dir.path());
        let id = mac.note("Bank", "password hunter2");
        settle(&mut mac, &mut phone);
        if snapshot {
            let carrier = mac.carrier();
            mac.engine.compact(&mut mac.space, &carrier).unwrap();
        }
        erase(&mut mac, &id);
        settle(&mut mac, &mut phone);
        let mut pad = joins(dir.path(), &mac, "Pad");
        pad.sync();
        assert_eq!(trash(&pad), []);
        assert!(!holds(&pad.space, "hunter2"), "snapshot {snapshot}");
        assert!(pad.space.sync_kept().unwrap().is_empty());
        settle(&mut mac, &mut pad);
        assert_eq!(texts(&mac), texts(&pad));
    }
}

/// A device that has the note already is no newcomer: what it has, and what others wrote in it
/// meanwhile, goes to Recently Deleted.
#[test]
fn a_copy_of_before_joining_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    stop(&mut phone);
    phone.write(&plan, "Written while off");
    erase(&mut mac, &plan);
    mac.sync();
    start(&mut phone);
    settle(&mut mac, &mut phone);
    assert_eq!(trash_with(&phone, "Written while off"), 1);
}

/// The author of the last words is gone, and the news that the note is over comes with them.
#[test]
fn what_only_the_carrier_has_comes_before_the_purge() {
    // The order depends on the ids of the devices.
    for _ in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        let mut pad = joins(dir.path(), &mac, "Pad");
        pad.sync();
        settle(&mut mac, &mut pad);
        settle(&mut mac, &mut phone);
        phone.write(&plan, "One. Two. A WEEK");
        phone.sync();
        erase(&mut mac, &plan);
        mac.sync();
        copy(&phone.folder, &pad.folder);
        copy(&mac.folder, &pad.folder);
        pad.sync();
        assert_eq!(trash_with(&pad, "A WEEK"), 1);
    }
}

fn space_of(dir: &Path, phrase: &str, name: &str, title: &str) -> Device {
    let space = Space::create(dir.join(format!("{name}.knode")), title).unwrap();
    let mut device = Device::new(dir, phrase, name, space);
    device.sync();
    device
}

/// A project moved away, its remains erased, and moved back: it comes back on every device, under
/// new ids, and the move can be undone.
#[test]
fn a_project_comes_back_where_it_was_erased() {
    for undo in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let phrase = phrase();
        let mut home = space_of(dir.path(), &phrase, "home", "Home");
        let mut work = space_of(dir.path(), &phrase, "work", "Work");
        let mut home2 = joins(dir.path(), &home, "home2");
        let project = NewNode {
            kind: "project".into(),
            ..NewNode::note("Project", "P")
        };
        let project = home.space.create_node(project, &ada()).unwrap().id;
        let note = home.note("Note", "IMPORTANT");
        let index = home.note("Index", &format!("See [[{note}]]"));
        for part in [note, index] {
            home.space.link(&part, &project, "part-of", &ada()).unwrap();
        }
        home.space
            .attach(&note, "a.txt", &b"FILE"[..], &ada())
            .unwrap();
        settle(&mut home, &mut home2);
        home.space
            .move_project(&project, &mut work.space, &ada())
            .unwrap();
        for id in [project, note, index] {
            home.space.purge(&id, &ada()).unwrap();
        }
        settle(&mut home, &mut home2);

        let back = work
            .space
            .move_project(&project, &mut home.space, &ada())
            .unwrap();
        assert_eq!(back.renamed.len(), 3);
        settle(&mut home, &mut home2);
        assert_eq!((texts(&home).len(), texts(&work).len()), (3, 0));
        assert_eq!(texts(&home), texts(&home2));
        for device in [&home, &home2] {
            let conn = raw(&device.space);
            let new: String = conn
                .query_row("SELECT id FROM nodes WHERE title = 'Note'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_ne!(new, note.to_string());
            let new = NodeId::parse(&new).unwrap();
            assert_eq!(device.space.attachments(&new).unwrap().len(), 1);
            // The index names it by its id, and still does.
            let kinds: Vec<_> = device.space.backlinks(&new).unwrap();
            assert!(kinds.iter().any(|l| l.kind == "mentions"), "{kinds:?}");
            let parts = "SELECT count(*) FROM links WHERE kind = 'part-of'";
            assert_eq!(count(&device.space, parts), 2);
        }
        if undo {
            work.space
                .undo_move(back.from_change, &mut home.space, &ada())
                .unwrap();
            settle(&mut home, &mut home2);
            assert_eq!((texts(&home).len(), texts(&home2).len()), (0, 0));
            assert_eq!(
                work.space.get_node(&note).unwrap().unwrap().body,
                "IMPORTANT"
            );
            assert_eq!(work.space.attachments(&note).unwrap().len(), 1);
        } else {
            // Away again, and back again, as if nothing had ever been erased.
            let id = "SELECT id FROM nodes WHERE kind = 'project'";
            let id: String = raw(&home.space).query_row(id, [], |r| r.get(0)).unwrap();
            let id = NodeId::parse(&id).unwrap();
            home.space
                .move_project(&id, &mut work.space, &ada())
                .unwrap();
            work.space
                .move_project(&id, &mut home.space, &ada())
                .unwrap();
            settle(&mut home, &mut home2);
            assert_eq!((texts(&home).len(), texts(&home2).len()), (3, 3));
        }
    }
}

/// Deleted, sync stopped before that was sent, and brought back while it is off. The next deletion
/// is about everything the first one had seen too.
#[test]
fn a_note_deleted_and_brought_back_while_off_can_be_deleted_again() {
    for captured in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut mac, mut phone, plan) = two(dir.path());
        phone.space.delete_node(&plan, &ada()).unwrap();
        if captured {
            phone.engine.capture(&mut phone.space).unwrap();
        }
        stop(&mut phone);
        restore(&mut phone, &plan);
        start(&mut phone);
        settle(&mut mac, &mut phone);
        assert_eq!((texts(&mac).len(), texts(&phone).len()), (1, 1));
        phone.space.delete_node(&plan, &ada()).unwrap();
        settle(&mut mac, &mut phone);
        assert_eq!((texts(&mac).len(), texts(&phone).len()), (0, 0));
    }
}

/// The days are counted while Knode runs: neither a clock that jumps nor an old backup ends them.
#[test]
fn the_days_of_a_copy_are_counted_and_not_read_from_the_clock() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    erase(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    let knode = Provenance::system();
    // The news came with the clock 40 days behind, or the package comes from a backup of then.
    raw(&phone.space)
        .execute(
            "UPDATE sync_aside SET at = at - ?1, counted = counted - ?1",
            [40 * DAY],
        )
        .unwrap();
    let now = Timestamp::now().0;
    for at in [now, now + 4000 * DAY, now] {
        phone.space.free_expired(Timestamp(at), &knode).unwrap();
        assert_eq!(trash(&phone).len(), 1);
    }
    for day in 1..=30 {
        let at = Timestamp(now + day * DAY);
        phone.space.free_expired(at, &knode).unwrap();
    }
    assert_eq!(trash(&phone).len(), 0);
}

/// Something on the canvas of a copy is erased here too: the canvas stays on this device.
#[test]
fn the_canvas_of_a_copy_never_travels() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let board = NewNode::note("Board", "x");
    let view = phone.space.create_canvas(board, &ada()).unwrap();
    let at = [PositionSpec::at(plan, 1.0, 2.0)];
    phone.space.set_positions(&view.id, &at, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    erase(&mut mac, &view.node_id.unwrap());
    settle(&mut mac, &mut phone);
    erase(&mut phone, &plan);
    settle(&mut mac, &mut phone);
    assert_eq!(count(&mac.space, "SELECT count(*) FROM views"), 0);
    // Restored, it is a new canvas for everyone.
    let copy = phone.space.deleted_nodes(9).unwrap()[0].id;
    restore(&mut phone, &copy);
    settle(&mut mac, &mut phone);
    let of = format!("SELECT count(*) FROM views WHERE node_id = '{copy}'");
    assert_eq!((count(&mac.space, &of), count(&phone.space, &of)), (1, 1));
}

/// A device that starts from a snapshot gets the canvas of a board that was deleted before, and
/// nothing of the board. The canvas goes when the board is erased.
#[test]
fn the_canvas_of_a_board_never_seen_goes_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, _, _) = two(dir.path());
    let board = NewNode::note("Board", "x");
    let view = mac.space.create_canvas(board, &ada()).unwrap();
    let board = view.node_id.unwrap();
    mac.sync();
    mac.space.delete_node(&board, &ada()).unwrap();
    let carrier = mac.carrier();
    mac.engine.compact(&mut mac.space, &carrier).unwrap();
    let mut pad = joins(dir.path(), &mac, "Pad");
    settle(&mut mac, &mut pad);
    assert!(pad.space.history(&board).unwrap().is_empty());
    mac.space.purge(&board, &ada()).unwrap();
    settle(&mut mac, &mut pad);
    for device in [&mac, &pad] {
        assert_eq!(count(&device.space, "SELECT count(*) FROM views"), 0);
    }
}

/// Who syncs a space may not have the one its project went to: the notes were deleted for them.
#[test]
fn a_project_that_moves_away_can_be_brought_back_by_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let mut project = NewNode::note("Shed", "x");
    project.kind = kinds::PROJECT.into();
    let project = mac.space.create_node(project, &ada()).unwrap().id;
    mac.space
        .link(&plan, &project, link_kinds::PART_OF, &ada())
        .unwrap();
    settle(&mut mac, &mut phone);
    let mut private = Space::create(dir.path().join("P.knode"), "Very private").unwrap();
    mac.space
        .move_project(&project, &mut private, &ada())
        .unwrap();
    settle(&mut mac, &mut phone);
    assert!(texts(&phone).is_empty());
    assert_eq!(trash(&phone).len(), 2);
    // Here it lives on in the other space, and there nobody hears of it.
    assert!(trash(&mac).is_empty());
    let change = phone.space.changes(1, None).unwrap().remove(0);
    assert_eq!(change.action, "node.delete");
    let said = format!("{:?}", phone.space.change(change.id).unwrap().unwrap());
    assert!(!said.contains("Very private"), "{said}");
    assert!(!said.contains(&private.manifest().id), "{said}");

    phone.space.undo(change.id, &ada(), false).unwrap();
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(texts(device).len(), 2);
        assert_eq!(device.space.links_from(&plan).unwrap().len(), 1);
    }
}

#[test]
fn where_a_project_came_from_stays_on_the_device_that_moved_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, _) = two(dir.path());
    let mut private = Space::create(dir.path().join("P.knode"), "Very private").unwrap();
    let mut project = NewNode::note("Shed", "x");
    project.kind = kinds::PROJECT.into();
    let project = private.create_node(project, &ada()).unwrap().id;
    let moved = private
        .move_project(&project, &mut mac.space, &ada())
        .unwrap();
    settle(&mut mac, &mut phone);
    assert_eq!(phone.space.node_count().unwrap(), 2);
    let change = phone.space.changes(1, None).unwrap().remove(0);
    let said = format!("{:?}", phone.space.change(change.id).unwrap().unwrap());
    assert!(!said.contains("Very private"), "{said}");
    // The one that moved it still can take it back in both.
    private
        .undo_move(moved.from_change, &mut mac.space, &ada())
        .unwrap();
    settle(&mut mac, &mut phone);
    assert_eq!(phone.space.node_count().unwrap(), 1);
    assert_eq!(private.node_count().unwrap(), 1);
}

#[test]
fn a_link_removed_before_its_note_was_deleted_stays_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    let note = mac.note("N", "n");
    let part_of = link_kinds::PART_OF;
    mac.space.link(&note, &plan, part_of, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    phone.space.unlink(&note, &plan, part_of).unwrap();
    phone.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    restore(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert!(device.space.links_from(&note).unwrap().is_empty());
    }
    // One that went only with its note comes back with it.
    mac.space.link(&note, &plan, part_of, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    phone.space.delete_node(&plan, &ada()).unwrap();
    settle(&mut mac, &mut phone);
    restore(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    for device in [&mac, &phone] {
        assert_eq!(device.space.links_from(&note).unwrap().len(), 1);
    }
}

/// The move back may be made on a device that did not make the first one.
#[test]
fn a_project_comes_back_from_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let (one, other) = (dir.path().join("one"), dir.path().join("other"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let (mut mac, mut imac, plan) = two(&one);
    let (mut mac_work, mut imac_work, _) = two(&other);
    let mut project = NewNode::note("Shed", "x");
    project.kind = kinds::PROJECT.into();
    let project = mac.space.create_node(project, &ada()).unwrap().id;
    let part_of = link_kinds::PART_OF;
    mac.space.link(&plan, &project, part_of, &ada()).unwrap();
    settle(&mut mac, &mut imac);
    mac.space
        .move_project(&project, &mut mac_work.space, &ada())
        .unwrap();
    settle(&mut mac, &mut imac);
    settle(&mut mac_work, &mut imac_work);
    imac_work.write(&plan, "Changed at work");
    imac_work
        .space
        .move_project(&project, &mut imac.space, &ada())
        .unwrap();
    settle(&mut mac, &mut imac);
    settle(&mut mac_work, &mut imac_work);
    for (home, work) in [(&mac, &mac_work), (&imac, &imac_work)] {
        assert_eq!(with(home, "Changed at work"), 1);
        assert_eq!(texts(home).len(), 2);
        assert_eq!(texts(work).len(), 1);
    }
}

/// The package of a device is copied to another with what is in its Recently Deleted, and the copy
/// restores a note there: it is alive on both, and its days are not counted any more.
#[test]
fn a_copy_restored_by_a_twin_of_the_package_is_not_erased_later() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mac, mut phone, plan) = two(dir.path());
    erase(&mut mac, &plan);
    settle(&mut mac, &mut phone);
    let copied = phone.space.deleted_nodes(9).unwrap().remove(0).id;
    let twin = dir.path().join("twin.knode");
    copy(phone.space.path(), &twin);
    copy(&phone.folder, &dir.path().join("twin-carrier"));
    let phrase = phone.person.phrase();
    let mut space = Space::open(&twin).unwrap();
    space.disable_sync().unwrap();
    let mut twin = Device::new(dir.path(), phrase.as_ref(), "twin", space);
    restore(&mut twin, &copied);
    settle(&mut phone, &mut twin);
    assert_eq!(texts(&phone), texts(&twin));
    assert_eq!(count(&phone.space, "SELECT count(*) FROM sync_aside"), 0);
    let now = Timestamp::now().0;
    for day in 1..40 {
        let at = Timestamp(now + day * DAY);
        phone.space.free_expired(at, &Provenance::system()).unwrap();
    }
    assert!(!phone.space.history(&copied).unwrap().is_empty());
    assert_eq!(phone.space.node_count().unwrap(), 1);
}

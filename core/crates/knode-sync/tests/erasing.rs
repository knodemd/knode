//! What reaches the other devices when a note is erased for good: the news always, the text never
//! to who joins later, and nobody ends with something different.

mod common;
mod folders;

use std::path::Path;

use common::raw;
use folders::*;
use knode_format::{NewNode, NodeId, PositionSpec, Provenance, Space, Timestamp};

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
    Device::new(dir, &one.person.phrase().to_string(), name, space)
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

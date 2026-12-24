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


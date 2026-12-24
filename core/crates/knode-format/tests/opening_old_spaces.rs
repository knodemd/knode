//! After an update, Knode Service, the app and the MCP servers of several agents open the same old
//! space at the same moment: one of them brings it to the new version and the rest wait.

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use knode_format::{NewNode, NodeUpdate, Provenance, Space};
use rusqlite::Connection;

fn ada() -> Provenance {
    Provenance::person("Ada")
}

/// A space as the version before sync left it: that version only added what is called `sync_…`.
fn old_space(path: &Path, notes: usize) {
    let mut space = Space::create(path, "Garden").unwrap();
    for n in 0..notes {
        let body = format!("One. [[Note {}]]", n / 2);
        let note = NewNode::note(format!("Note {n}"), body);
        space.create_node(note, &ada()).unwrap();
    }
    drop(space);
    let conn = database(path);
    let sql = "SELECT type, name FROM sqlite_schema WHERE name LIKE 'sync\\_%' ESCAPE '\\'";
    let mut stmt = conn.prepare(sql).unwrap();
    let new: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(stmt);
    assert!(!new.is_empty());
    for (kind, name) in new {
        let sql = format!("DROP {kind} IF EXISTS {name}");
        conn.execute_batch(&sql).unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 5").unwrap();
}

fn database(path: &Path) -> Connection {
    let conn = Connection::open(path.join("knode.db")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn
}

fn version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn many_programs_open_an_old_space_at_once() {
    for round in 0..15 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Garden.knode");
        old_space(&path, 20);
        let gate = Arc::new(Barrier::new(8));
        let programs: Vec<_> = (0..8)
            .map(|n| {
                let (path, gate) = (path.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    let mut space = Space::open(&path).map_err(|e| e.to_string())?;
                    let note = NewNode::note(format!("From {n}"), "");
                    space.create_node(note, &ada()).map_err(|e| e.to_string())?;
                    Ok::<(), String>(())
                })
            })
            .collect();
        for program in programs {
            assert_eq!(program.join().unwrap(), Ok(()), "round {round}");
        }
        assert_eq!(Space::open(&path).unwrap().node_count().unwrap(), 28);
        let conn = database(&path);
        assert_eq!(version(&conn), 6);
        let check: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
    }
}

#[test]
fn opening_waits_for_a_program_that_is_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    old_space(&path, 1);
    let conn = database(&path);
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let opened = {
        let path = path.clone();
        std::thread::spawn(move || Space::open(path).map(|_| ()).map_err(|e| e.to_string()))
    };
    // Longer than a program waits for an ordinary write.
    std::thread::sleep(Duration::from_secs(6));
    conn.execute_batch("COMMIT").unwrap();
    assert_eq!(opened.join().unwrap(), Ok(()));
    assert_eq!(version(&conn), 6);
}

#[test]
fn a_program_of_the_old_version_goes_on_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    old_space(&path, 1);
    let conn = database(&path);
    let write = || {
        let sql = "UPDATE nodes SET updated_at = updated_at + 1 WHERE title = 'Note 0'";
        assert_eq!(conn.execute(sql, []).unwrap(), 1);
    };
    write();
    let mut space = Space::open(&path).unwrap();
    write();
    let device = space.manifest().id.clone();
    space.enable_sync(&device, true).unwrap();
    write();
    let noted: i64 = conn
        .query_row("SELECT count(*) FROM sync_dirty", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        noted, 1,
        "sync sees what a program of the old version wrote"
    );
}

/// A space that never syncs pays nothing for it.
#[test]
fn a_space_that_does_not_sync_has_no_triggers_of_sync() {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create(dir.path().join("Garden.knode"), "Garden").unwrap();
    let conn = database(space.path());
    let triggers = || -> i64 {
        let sql = "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger' AND name LIKE 'sync%'";
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert_eq!(triggers(), 0);
    let node = space
        .create_node(NewNode::note("Plan", "One."), &ada())
        .unwrap();
    let update = NodeUpdate {
        body: Some("Two.".into()),
        ..NodeUpdate::default()
    };
    space.update_node(&node.id, update, &ada()).unwrap();
    assert!(!space.has_local_changes().unwrap());

    let device = space.manifest().id.clone();
    space.enable_sync(&device, true).unwrap();
    assert!(triggers() > 0);
    space.disable_sync().unwrap();
    assert_eq!(triggers(), 0);
}

fn file_has(path: &Path, text: &str) -> bool {
    ["knode.db", "knode.db-wal"].iter().any(|name| {
        let bytes = std::fs::read(path.join(name)).unwrap_or_default();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    })
}

/// The versions before did not write over what they deleted.
#[test]
fn a_note_erased_from_an_old_space_leaves_nothing_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    old_space(&path, 40);
    let conn = database(&path);
    conn.execute_batch("PRAGMA secure_delete = OFF").unwrap();
    let id = "(SELECT id FROM nodes WHERE title = 'Note 7')";
    let secret = "zqxjSECRETzqxj ".repeat(700);
    for body in [secret.as_str(), "short"] {
        let sql = format!("UPDATE nodes SET body = ?1, plain = ?1 WHERE id = {id}");
        conn.execute(&sql, [body]).unwrap();
    }
    drop(conn);

    let mut space = Space::open(&path).unwrap();
    assert!(file_has(&path, "zqxjSECRETzqxj"));
    let note = space.find_by_title("Note 7").unwrap()[0].id;
    // Another program that is reading keeps the file as it is, and nothing fails.
    let reader = database(&path);
    reader.execute_batch("BEGIN").unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
        .unwrap();
    space.purge(&note, &ada()).unwrap();
    drop(reader);
    space
        .free_expired(knode_format::Timestamp::now(), &Provenance::system())
        .unwrap();
    assert!(!file_has(&path, "zqxjSECRETzqxj"));
    assert_eq!(space.node_count().unwrap(), 39);
    assert_eq!(space.search("Note 9", 5).unwrap()[0].node.title, "Note 9");
    let left = "SELECT count(*) FROM sync_state WHERE key = 'residue'";
    let left: i64 = database(&path).query_row(left, [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

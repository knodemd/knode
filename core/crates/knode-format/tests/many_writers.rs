//! Several programs with the same space open: each `Space` here has its own connection, as each
//! program does. The long version, with real programs that are killed, is `tests/stress.rs` of
//! `knode-cli`.

use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::{fs, thread};

use knode_format::{NewNode, NodeUpdate, Provenance, SCHEMA_VERSION, Space};

const WRITERS: usize = 6;

#[test]
fn writes_at_the_same_time_wait_for_each_other() {
    const NOTES: usize = 60;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Shared.knode");
    drop(Space::create(&path, "Shared").unwrap());
    thread::scope(|scope| {
        for writer in 0..WRITERS {
            let path = &path;
            scope.spawn(move || {
                let mut space = Space::open(path).unwrap();
                let by = Provenance::agent(format!("agent-{writer}"));
                for n in 0..NOTES {
                    let note = NewNode::note(format!("Note {writer} {n}"), "");
                    let node = space.create_node(note, &by).unwrap();
                    let update = NodeUpdate {
                        body: Some(format!("written{writer}x{n}x")),
                        ..Default::default()
                    };
                    space.update_node(&node.id, update, &by).unwrap();
                }
            });
        }
    });
    let space = Space::open(&path).unwrap();
    assert_eq!(space.node_count().unwrap() as usize, WRITERS * NOTES);
    for writer in 0..WRITERS {
        for n in 0..NOTES {
            let hits = space.search(&format!("written{writer}x{n}x"), 2).unwrap();
            assert_eq!(hits.len(), 1, "note {n} of writer {writer}");
        }
    }
}

#[test]
fn a_note_written_over_by_several_programs_keeps_what_each_wrote() {
    const LINES: usize = 40;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Shared.knode");
    let mut space = Space::create(&path, "Shared").unwrap();
    let by = Provenance::agent("agent");
    let note = NewNode::note("List", "start");
    let id = space.create_node(note, &by).unwrap().id;
    let ready = Barrier::new(WRITERS);
    thread::scope(|scope| {
        for writer in 0..WRITERS {
            let (path, by, ready) = (&path, &by, &ready);
            scope.spawn(move || {
                let mut space = Space::open(path).unwrap();
                ready.wait();
                for n in 0..LINES {
                    let base = space.get_node(&id).unwrap().unwrap().body;
                    let update = NodeUpdate {
                        body: Some(format!("{base}\nline {writer} {n}.")),
                        ..Default::default()
                    };
                    space.update_node_from(&id, &base, update, by).unwrap();
                }
            });
        }
    });
    let body = space.get_node(&id).unwrap().unwrap().body;
    let missing: Vec<String> = (0..WRITERS)
        .flat_map(|writer| (0..LINES).map(move |n| format!("line {writer} {n}.")))
        .filter(|line| !body.lines().any(|l| l == line))
        .collect();
    assert!(missing.is_empty(), "lost {}: {missing:?}", missing.len());
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

#[test]
fn an_older_space_opened_twice_at_once_is_brought_up_to_date_once() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/example-v2.knode");
    let dir = tempfile::tempdir().unwrap();
    for round in 0..10 {
        let path: PathBuf = dir.path().join(format!("Old {round}.knode"));
        copy_dir(&fixture, &path);
        let ready = Barrier::new(WRITERS);
        thread::scope(|scope| {
            for _ in 0..WRITERS {
                scope.spawn(|| {
                    ready.wait();
                    Space::open(&path).unwrap();
                });
            }
        });
        let db = rusqlite::Connection::open(path.join("knode.db")).unwrap();
        let version: u32 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }
}

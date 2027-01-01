//! After an update, Knode Service, the app and the MCP servers of several agents open the same old
//! space at the same moment: one of them brings it to the new version and the rest wait.

use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use knode_format::{
    Error, NewNode, NodeUpdate, Properties, Provenance, SCHEMA_VERSION, Space, link_kinds,
    property_keys,
};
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
        assert_eq!(version(&conn), i64::from(SCHEMA_VERSION));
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
    assert_eq!(version(&conn), i64::from(SCHEMA_VERSION));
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

/// Puts back what the version before 7 wrote: keys without NFC, and the links they gave.
fn without_nfc(path: &Path, keys: &[(&str, &str)], waiting: &[(&str, &str)]) {
    let conn = database(path);
    for (title, key) in keys {
        let sql = "UPDATE nodes SET title_key = ?2 WHERE title = ?1";
        assert_eq!(conn.execute(sql, [title, key]).unwrap(), 1);
    }
    for (source, target) in waiting {
        conn.execute(
            "DELETE FROM links WHERE source_id = (SELECT id FROM nodes WHERE title = ?1)",
            [source],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO unresolved_links (source_id, target_key, target)
             SELECT id, ?2, ?2 FROM nodes WHERE title = ?1",
            [source, target],
        )
        .unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 6").unwrap();
}

fn mentions(space: &Space, title: &str) -> Vec<String> {
    let id = space.find_by_title(title).unwrap()[0].id;
    let links = space.links_from(&id).unwrap();
    let out = links.iter().filter(|l| l.kind == link_kinds::MENTIONS);
    out.map(|l| l.to_title.clone()).collect()
}

/// A link typed on one system did not find a note named on another, which writes `é` as two
/// characters.
#[test]
fn links_find_titles_written_with_the_accent_apart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    let mut space = Space::create(&path, "Garden").unwrap();
    for (title, body) in [
        ("Cafe\u{301}", "One."),
        ("Typed", "See [[Caf\u{e9}]]."),
        ("By path", "See [[Jardi\u{301}n/Plan]]."),
        ("Plain", "See [[Typed]]."),
    ] {
        space
            .create_node(NewNode::note(title, body), &ada())
            .unwrap();
    }
    let plan = NewNode::note("The plan", "Two.");
    let at = Properties::from([(
        property_keys::MARKDOWN_PATH.to_string(),
        "Jard\u{ed}n/Plan.md".to_string(),
    )]);
    space
        .create_node_with_properties(plan, &at, &ada())
        .unwrap();
    drop(space);
    without_nfc(
        &path,
        &[("Cafe\u{301}", "cafe\u{301}")],
        &[("Typed", "caf\u{e9}"), ("By path", "jardi\u{301}n/plan")],
    );
    let conn = database(&path);
    let untouched = "SELECT group_concat(id || title || body || updated_at || updated_by, '|'),
                            (SELECT count(*) FROM history), (SELECT count(*) FROM changes)
                     FROM nodes";
    let read = || -> (String, i64, i64) {
        conn.query_row(untouched, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
    };
    let before = read();

    let space = Space::open(&path).unwrap();
    assert_eq!(version(&conn), i64::from(SCHEMA_VERSION));
    assert_eq!(mentions(&space, "Typed"), ["Cafe\u{301}"]);
    assert_eq!(mentions(&space, "By path"), ["The plan"]);
    assert_eq!(mentions(&space, "Plain"), ["Typed"]);
    assert_eq!(space.find_by_title("CAF\u{c9}").unwrap().len(), 1);
    let waiting: i64 = conn
        .query_row("SELECT count(*) FROM unresolved_links", [], |r| r.get(0))
        .unwrap();
    assert_eq!(waiting, 0);
    assert_eq!(read(), before, "no note, version or change is different");
}

/// The database of another space is refused before it is changed in any way.
#[test]
fn a_database_of_another_space_is_not_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let (mine, other) = (
        dir.path().join("Mine.knode"),
        dir.path().join("Other.knode"),
    );
    drop(Space::create(&mine, "Mine").unwrap());
    old_space(&other, 3);
    database(&other)
        .execute_batch("PRAGMA journal_mode = DELETE")
        .unwrap();
    std::fs::copy(mine.join("manifest.json"), other.join("manifest.json")).unwrap();
    let before = std::fs::read(other.join("knode.db")).unwrap();
    assert!(matches!(
        Space::open(&other),
        Err(Error::MismatchedSpace { .. })
    ));
    assert_eq!(std::fs::read(other.join("knode.db")).unwrap(), before);
}

/// A link by path finds its file however the two are written.
#[test]
fn links_by_path_find_names_with_accents_signs_and_spaces() {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create(dir.path().join("Garden.knode"), "Garden").unwrap();
    let names = [
        ("Nu\u{301}mero 5", "N\u{fa}mero 5"),
        ("100%_\u{e9}", "100%_e\u{301}"),
        ("a\\b  c", "A\\B c"),
        ("\u{c9}", "e\u{301}"),
        ("\u{130}zmir", "I\u{307}zmir"),
        ("\u{65e5}\u{672c}", "\u{65e5}\u{672c}"),
    ];
    for (n, (file, _)) in names.iter().enumerate() {
        let path = Properties::from([(
            property_keys::MARKDOWN_PATH.to_string(),
            format!("In/{file}.md"),
        )]);
        let note = NewNode::note(format!("File {n}"), "");
        space
            .create_node_with_properties(note, &path, &ada())
            .unwrap();
    }
    for (n, (_, link)) in names.iter().enumerate() {
        let title = format!("Link {n}");
        let note = NewNode::note(title.as_str(), format!("[[In/{link}]]"));
        space.create_node(note, &ada()).unwrap();
        assert_eq!(mentions(&space, &title), [format!("File {n}")], "{link}");
    }
}

/// Knode Service of the version before may still have the space open when the new app moves it.
#[test]
fn a_key_that_an_old_program_wrote_after_the_migration_is_mended() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    let mut space = Space::create(&path, "Garden").unwrap();
    space
        .create_node(NewNode::note("Typed", "[[Caf\u{e9}]]"), &ada())
        .unwrap();
    space
        .create_node(NewNode::note("Cafe\u{301}", ""), &ada())
        .unwrap();
    drop(space);
    without_nfc(
        &path,
        &[("Cafe\u{301}", "cafe\u{301}")],
        &[("Typed", "caf\u{e9}")],
    );
    database(&path)
        .execute_batch("PRAGMA user_version = 7")
        .unwrap();
    let space = Space::open(&path).unwrap();
    assert_eq!(space.find_by_title("Caf\u{e9}").unwrap().len(), 1);
    assert_eq!(mentions(&space, "Typed"), ["Cafe\u{301}"]);
}

/// What two mistakes in reading links left waiting is taken out.
#[test]
fn what_was_never_a_link_stops_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    let mut space = Space::create(&path, "Garden").unwrap();
    let note = space
        .create_node(NewNode::note("Beds", "[[Later]]"), &ada())
        .unwrap();
    space
        .attach(&note.id, "beds.png", &b"x"[..], &ada())
        .unwrap();
    drop(space);
    let conn = database(&path);
    for target in ["", "beds.png"] {
        conn.execute(
            "INSERT INTO unresolved_links (source_id, target_key, target) VALUES (?1, ?2, ?2)",
            [note.id.to_string().as_str(), target],
        )
        .unwrap();
    }
    conn.execute_batch("PRAGMA user_version = 6").unwrap();
    let space = Space::open(&path).unwrap();
    assert_eq!(space.unresolved_links(&note.id).unwrap(), ["Later"]);
}

/// Letters that stop being in NFC in lower case, and some whose NFC is ASCII.
#[test]
fn links_by_path_find_unusual_letters_after_the_migration() {
    for (file, link) in [
        ("H\u{331}nmw", "\u{1e96}nmw"),
        (
            "\u{393}\u{3b9}\u{3b1}\u{3c4}\u{3af}\u{37e}",
            "\u{393}\u{3b9}\u{3b1}\u{3c4}\u{3af};",
        ),
        ("5\u{212a}", "5k"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Garden.knode");
        let mut space = Space::create(&path, "Garden").unwrap();
        let at = Properties::from([(
            property_keys::MARKDOWN_PATH.to_string(),
            format!("In/{file}.md"),
        )]);
        space
            .create_node_with_properties(NewNode::note("File", ""), &at, &ada())
            .unwrap();
        space
            .create_node(NewNode::note("Link", format!("[[In/{link}]]")), &ada())
            .unwrap();
        assert_eq!(mentions(&space, "Link"), ["File"], "{link}");
        drop(space);
        without_nfc(
            &path,
            &[],
            &[("Link", &format!("in/{}", link.to_lowercase()))],
        );
        let space = Space::open(&path).unwrap();
        assert_eq!(
            mentions(&space, "Link"),
            ["File"],
            "{link} after the migration"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_old_space_that_cannot_be_written_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Garden.knode");
    drop(Space::create(&path, "Garden").unwrap());
    let conn = database(&path);
    conn.execute_batch("PRAGMA user_version = 6").unwrap();
    drop(conn);
    let file = path.join("knode.db");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    let error = Space::open(&path).err().unwrap().to_string();
    assert!(error.contains("cannot be written"), "{error}");
}

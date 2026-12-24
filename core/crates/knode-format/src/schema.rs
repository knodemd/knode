//! The `knode.db` schema and its migrations.

use std::time::Duration;

use rusqlite::{Connection, ErrorCode, TransactionBehavior};

use crate::{Error, Result};

/// How long a write waits for the one of another program.
const BUSY: Duration = Duration::from_secs(5);
/// How long opening an old space waits for another program that is bringing it up to date.
const MIGRATION_BUSY: Duration = Duration::from_secs(120);

/// Every migration, in order. Migration `n` (from 1) takes the database from schema version
/// `n - 1` to `n`; the schema version is SQLite's `user_version`.
const MIGRATIONS: &[&str] = &[
    include_str!("sql/0001-initial.sql"),
    include_str!("sql/0002-properties.sql"),
    include_str!("sql/0003-v02.sql"),
    include_str!("sql/0004-v03.sql"),
    include_str!("sql/0005-search-path.sql"),
    include_str!("sql/0006-sync.sql"),
];

/// The schema version this library writes: the `user_version` of an up to date `knode.db`.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// Sets the connection options every `knode.db` connection uses. What is deleted is written over
/// with zeros: a note erased for good is not in the file any more.
pub(crate) fn configure(conn: &mut Connection) -> Result<()> {
    conn.busy_timeout(BUSY)?;
    // WebAssembly has no memory to share with other programs, which WAL uses to know who reads. A
    // connection that keeps the database for itself does without it.
    #[cfg(target_family = "wasm")]
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE")?;
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::Invalid(format!(
            "knode.db could not be put in WAL mode (got {mode})"
        )));
    }
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA secure_delete = ON;
         PRAGMA synchronous = NORMAL;",
    )?;
    // A transaction that read before it writes fails at once when another program wrote in
    // between, without waiting. Taking the write lock from the start, it waits for its turn.
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    // Search by meaning is optional: a space opens whether or not sqlite-vec loads.
    crate::vector::load(conn);
    Ok(())
}

/// The schema version that brings the tables of sync.
const SYNC: u32 = 6;

/// The schema version of a database: its `user_version`.
pub(crate) fn version(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

/// Brings a database up to [`SCHEMA_VERSION`], one migration per transaction. Programs that open
/// an old space at the same moment take turns, and the ones after the first find it done.
///
/// Fails with [`Error::NewerSchema`] when the database was written by a newer version.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let check = |found: u32| {
        if found > SCHEMA_VERSION {
            return Err(Error::NewerSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        Ok(found as usize)
    };
    let found = check(version(conn)?)?;
    if found == SYNC as usize {
        mend_early_sync(conn)?;
    }
    if found == MIGRATIONS.len() {
        return Ok(());
    }
    conn.busy_timeout(MIGRATION_BUSY)?;
    let done = loop {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Read again: another program may have done it while this one waited.
        let Some(sql) = MIGRATIONS.get(check(version(&tx)?)?) else {
            break Ok(());
        };
        let next = version(&tx)? + 1;
        let step = tx
            .execute_batch(sql)
            .and_then(|()| tx.pragma_update(None, "user_version", next))
            .and_then(|()| tx.commit());
        if let Err(e) = step {
            break Err(e.into());
        }
    };
    conn.busy_timeout(BUSY)?;
    done
}

/// Programs built from the source before version 6 was final made other tables for sync, and some
/// set a search index that many edits break. While nothing was ever written in the tables they are
/// made again as they are now; those with something are left alone. The index is always mended.
///
/// A space that cannot be written now opens as it is, and this is done another time.
fn mend_early_sync(conn: &mut Connection) -> Result<()> {
    if !Early::of(conn)?.any() {
        return Ok(());
    }
    let mended = (|| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Read again: another program may have done it while this one waited.
        let early = Early::of(&tx)?;
        if early.index {
            tx.execute_batch(
                "INSERT INTO nodes_fts (nodes_fts, rank) VALUES ('secure-delete', 0);
                 INSERT INTO nodes_fts (nodes_fts) VALUES ('rebuild');",
            )?;
        }
        if !early.unused.is_empty() {
            for table in &early.unused {
                tx.execute_batch(&format!("DROP TABLE \"{table}\""))?;
            }
            tx.execute_batch(MIGRATIONS[SYNC as usize - 1])?;
        }
        tx.commit()
    })();
    match mended {
        Err(rusqlite::Error::SqliteFailure(e, _))
            if matches!(
                e.code,
                ErrorCode::ReadOnly | ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
            ) =>
        {
            Ok(())
        }
        done => Ok(done?),
    }
}

/// What a space has from before version 6 was final.
#[derive(Default)]
struct Early {
    /// The tables of sync, when nothing was ever written in them.
    unused: Vec<String>,
    /// Whether the search index has the `secure-delete` of FTS5, which breaks one with prefixes.
    index: bool,
}

impl Early {
    fn any(&self) -> bool {
        self.index || !self.unused.is_empty()
    }

    fn of(conn: &Connection) -> rusqlite::Result<Self> {
        let sql = "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'sync_unnamed')";
        let mut early = Self::default();
        let index = "SELECT EXISTS (SELECT 1 FROM nodes_fts_config
                                    WHERE k = 'secure-delete' AND v <> 0)";
        early.index = conn.query_row(index, [], |row| row.get(0))?;
        if conn.query_row(sql, [], |row| row.get(0))? {
            return Ok(early);
        }
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND substr(name, 1, 5) = 'sync_'",
        )?;
        let tables = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for table in &tables {
            // Whether the space was changed before it had them is noted again when they are made.
            let but = match table.as_str() {
                "sync_state" => "WHERE key <> 'residue'",
                _ => "",
            };
            let sql = format!("SELECT EXISTS (SELECT 1 FROM \"{table}\" {but})");
            if conn.query_row(&sql, [], |row| row.get(0))? {
                return Ok(early);
            }
        }
        early.unused = tables;
        Ok(early)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A space of version 6 as a program built before it was final left it.
    fn early() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        make_early(&conn);
        conn
    }

    fn make_early(conn: &Connection) {
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        for sql in &MIGRATIONS[..5] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE sync_state (key TEXT PRIMARY KEY NOT NULL, value TEXT) STRICT;
             CREATE TABLE sync_devices (id INTEGER PRIMARY KEY, device TEXT NOT NULL) STRICT;
             CREATE TABLE sync_docs (node_id TEXT NOT NULL,
                 device INTEGER NOT NULL REFERENCES sync_devices (id)) STRICT;
             CREATE TABLE sync_shown (node_id TEXT NOT NULL) STRICT;
             CREATE INDEX sync_shown_node ON sync_shown (node_id);
             INSERT INTO sync_state VALUES ('residue', '1');
             INSERT INTO nodes_fts (nodes_fts, rank) VALUES ('secure-delete', 1);",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", SYNC).unwrap();
    }

    fn tables(conn: &Connection) -> Vec<(String, String)> {
        let sql = "SELECT name, coalesce(sql, '') FROM sqlite_schema
                   WHERE substr(tbl_name, 1, 5) = 'sync_' ORDER BY name";
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn early_tables_of_sync_that_nothing_used_are_made_again() {
        let mut fresh = Connection::open_in_memory().unwrap();
        migrate(&mut fresh).unwrap();
        let mut conn = early();
        migrate(&mut conn).unwrap();
        assert_eq!(tables(&conn), tables(&fresh));
        assert!(!Early::of(&conn).unwrap().any());
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        migrate(&mut conn).unwrap();
        assert_eq!(tables(&conn), tables(&fresh));
    }

    #[test]
    fn early_tables_of_sync_with_something_are_left_alone() {
        let mut conn = early();
        conn.execute_batch("INSERT INTO sync_devices VALUES (1, 'ada/mac')")
            .unwrap();
        let before = tables(&conn);
        migrate(&mut conn).unwrap();
        assert_eq!(tables(&conn), before);
        let device: String = conn
            .query_row("SELECT device FROM sync_devices", [], |row| row.get(0))
            .unwrap();
        assert_eq!(device, "ada/mac");
        assert!(!Early::of(&conn).unwrap().any());
    }

    #[test]
    fn an_early_space_that_cannot_be_written_now_opens_and_is_mended_later() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("knode.db");
        let mut conn = Connection::open(&path).unwrap();
        make_early(&conn);
        let before = tables(&conn);
        conn.busy_timeout(Duration::ZERO).unwrap();

        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch("PRAGMA journal_mode = WAL; BEGIN IMMEDIATE")
            .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(tables(&conn), before);
        writer.execute_batch("ROLLBACK").unwrap();

        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        let mut reader = Connection::open_with_flags(&path, flags).unwrap();
        migrate(&mut reader).unwrap();
        assert_eq!(tables(&reader), before);

        migrate(&mut conn).unwrap();
        assert_ne!(tables(&conn), before);
        assert!(!Early::of(&conn).unwrap().any());
    }

    #[test]
    fn migrates_an_empty_database_to_the_latest_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        // Running it again changes nothing.
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn refuses_a_newer_database() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(matches!(migrate(&mut conn), Err(Error::NewerSchema { .. })));
    }

    #[test]
    fn migrates_a_version_1_database_to_the_latest_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = 'properties'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 1);
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    #[test]
    fn a_fresh_database_has_every_table_of_the_latest_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(SCHEMA_VERSION, 6);
        for table in [
            "settings",
            "provenance",
            "nodes",
            "tags",
            "links",
            "unresolved_links",
            "history",
            "nodes_fts",
            "properties",
            "folders",
            "agents",
            "agent_keys",
            "grants",
            "changes",
            "link_history",
            "link_kinds",
            "views",
            "positions",
            "view_groups",
            "embedding_models",
            "embedding_chunks",
            "blobs",
            "attachments",
            "loro_docs",
            "loro_peers",
        ] {
            assert!(table_exists(&conn, table), "{table} is missing");
        }
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('history') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(columns[columns.len() - 2..], ["change_id", "restored_from"]);
    }

    #[test]
    fn migrates_a_version_2_database_making_every_version_a_change() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute_batch(MIGRATIONS[1]).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.execute_batch(
            "INSERT INTO provenance (id, actor_kind, actor) VALUES (1, 'person', 'Ada');
             INSERT INTO provenance (id, actor_kind, actor, session) VALUES (2, 'agent', 'codex', 's');
             INSERT INTO history (seq, node_id, op, changed_at, changed_by, kind, title, body)
             VALUES (1, '01JABCDEFGHJKMNPQRSTVWXYZ0', 'create', 100, 1, 'note', 'A', 'one'),
                    (2, '01JABCDEFGHJKMNPQRSTVWXYZ0', 'update', 200, 2, 'note', 'A', 'two'),
                    (5, '01JABCDEFGHJKMNPQRSTVWXYZ0', 'delete', 300, 1, 'note', 'A', 'two');",
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);

        let changes: Vec<(i64, i64, i64, String, String)> = conn
            .prepare("SELECT id, changed_at, changed_by, action, subject FROM changes ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let node = "01JABCDEFGHJKMNPQRSTVWXYZ0".to_string();
        assert_eq!(
            changes,
            [
                (1, 100, 1, "node.create".to_string(), node.clone()),
                (2, 200, 2, "node.update".to_string(), node.clone()),
                (5, 300, 1, "node.delete".to_string(), node),
            ]
        );
        let unlinked: i64 = conn
            .query_row(
                "SELECT count(*) FROM history WHERE change_id IS NOT seq OR restored_from IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unlinked, 0);
        // New changes are numbered after the migrated ones.
        conn.execute(
            "INSERT INTO changes (changed_at, changed_by, action) VALUES (400, 1, 'import')",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 6);
    }

    #[test]
    fn a_failed_migration_leaves_the_previous_version() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.execute_batch(MIGRATIONS[1]).unwrap();
        // A table that migration 3 creates makes it fail halfway.
        conn.execute_batch("CREATE TABLE link_history (x TEXT)")
            .unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        assert!(migrate(&mut conn).is_err());
        assert_eq!(version(&conn).unwrap(), 2);
        assert!(!table_exists(&conn, "changes"));
    }

    fn trigger_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
            [name],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    /// A version 3 database with one node, its history and a change.
    fn version_3_database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        for sql in &MIGRATIONS[..3] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute_batch(
            "INSERT INTO provenance (id, actor_kind, actor) VALUES (1, 'person', 'Ada');
             INSERT INTO nodes (id, kind, title, title_key, body, plain, created_at, updated_at,
                                created_by, updated_by)
             VALUES ('01JABCDEFGHJKMNPQRSTVWXYZ0', 'note', 'A', 'a', 'one', 'one', 1, 1, 1, 1);
             INSERT INTO changes (id, changed_at, changed_by, action, subject)
             VALUES (1, 1, 1, 'node.create', '01JABCDEFGHJKMNPQRSTVWXYZ0');
             INSERT INTO history (seq, node_id, op, changed_at, changed_by, kind, title, body,
                                  change_id)
             VALUES (1, '01JABCDEFGHJKMNPQRSTVWXYZ0', 'create', 1, 1, 'note', 'A', 'one', 1);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn migrates_a_version_3_database_adding_tables_and_changing_no_row() {
        let mut conn = version_3_database();
        let count = |conn: &Connection, table: &str| -> i64 {
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let before: Vec<i64> = ["nodes", "history", "changes", "provenance"]
            .iter()
            .map(|t| count(&conn, t))
            .collect();
        migrate(&mut conn).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        let after: Vec<i64> = ["nodes", "history", "changes", "provenance"]
            .iter()
            .map(|t| count(&conn, t))
            .collect();
        assert_eq!(before, after);
        for table in [
            "link_kinds",
            "views",
            "positions",
            "view_groups",
            "embedding_models",
            "embedding_chunks",
            "blobs",
            "attachments",
            "loro_docs",
            "loro_peers",
        ] {
            assert!(table_exists(&conn, table), "{table} is missing");
            assert_eq!(count(&conn, table), 0, "{table} is not empty");
        }
        assert!(trigger_exists(&conn, "embedding_chunks_stale"));
        assert!(trigger_exists(&conn, "loro_docs_body"));
    }

    #[test]
    fn embedding_chunks_go_stale_and_loro_documents_fall_behind() {
        let mut conn = version_3_database();
        migrate(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT INTO embedding_models (id, name, dimensions, chunking, created_at)
             VALUES (1, 'BAAI/bge-small-en-v1.5', 384, 'knode-1', 1);
             INSERT INTO embedding_chunks (node_id, model_id, ord, text_start, text_end, embedded_at)
             VALUES ('01JABCDEFGHJKMNPQRSTVWXYZ0', 1, 0, 0, 3, 1);
             INSERT INTO loro_docs (node_id, version, updated_at)
             VALUES ('01JABCDEFGHJKMNPQRSTVWXYZ0', '{}', 1);",
        )
        .unwrap();
        let count = |conn: &Connection, table: &str| -> i64 {
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        // Changing neither the title nor the text keeps both.
        conn.execute("UPDATE nodes SET kind = 'idea'", []).unwrap();
        assert_eq!(count(&conn, "embedding_chunks"), 1);
        assert_eq!(count(&conn, "loro_docs"), 1);
        // A new body drops the chunks and marks the document as behind.
        conn.execute("UPDATE nodes SET body = 'two', plain = 'two'", [])
            .unwrap();
        assert_eq!(count(&conn, "embedding_chunks"), 0);
        assert_eq!(count(&conn, "loro_docs"), 0);
    }

    #[test]
    fn a_failed_migration_4_leaves_version_3() {
        let mut conn = version_3_database();
        conn.execute_batch("CREATE TABLE loro_peers (x TEXT)")
            .unwrap();
        assert!(migrate(&mut conn).is_err());
        assert_eq!(version(&conn).unwrap(), 3);
        assert!(!table_exists(&conn, "link_kinds"));
    }

    #[test]
    fn a_failed_search_path_migration_preserves_the_old_index() {
        let mut conn = version_3_database();
        conn.execute_batch(MIGRATIONS[3]).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
        // The conflict occurs after migration 5 drops the old index.
        conn.execute_batch("CREATE VIEW nodes_fts_content AS SELECT 1 AS seq")
            .unwrap();
        assert!(migrate(&mut conn).is_err());
        assert_eq!(version(&conn).unwrap(), 4);
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM nodes_fts WHERE nodes_fts MATCH 'one'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        assert!(trigger_exists(&conn, "nodes_fts_update"));
        assert!(!trigger_exists(&conn, "properties_fts_insert"));
    }

    /// The `secure-delete` of FTS5 breaks an index that has prefixes, as this one has.
    #[test]
    fn the_search_index_stays_whole_after_many_edits() {
        let mut conn = version_3_database();
        migrate(&mut conn).unwrap();
        let mut dice: u64 = 7;
        let mut roll = |sides: u64| {
            dice = dice.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (dice >> 33) % sides
        };
        for step in 0..1_500 {
            let id = format!("01JABCDEFGHJKMNPQRSTVW{:04}", roll(25));
            let long = if roll(8) == 0 { 1_000 } else { 25 };
            let words: Vec<_> = (0..roll(long)).map(|_| format!("w{}", roll(900))).collect();
            let text = words.join(" ");
            let written = match roll(5) {
                0 => conn.execute("DELETE FROM nodes WHERE id = ?1", [&id]),
                _ => conn.execute(
                    "INSERT INTO nodes (id, title, title_key, plain, created_at, updated_at,
                                        created_by, updated_by)
                     VALUES (?1, 'Plan', 'plan', ?2, 1, 1, 1, 1)
                     ON CONFLICT (id) DO UPDATE SET plain = excluded.plain",
                    [&id, &text],
                ),
            };
            written.unwrap();
            let check = "INSERT INTO nodes_fts (nodes_fts, rank) VALUES ('integrity-check', 1)";
            conn.execute(check, [])
                .unwrap_or_else(|e| panic!("step {step}: {e}"));
        }
    }
}

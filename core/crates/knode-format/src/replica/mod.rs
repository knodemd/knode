//! The replicated state of a space: what sync sends to other devices and how their changes come
//! back in (schema version 6).
//!
//! The tables of a space stay what every reader reads. Beside them, `sync_fields`,
//! `sync_members` and `sync_docs` hold the same content as mergeable state: values where the last
//! writer wins by a hybrid clock, sets where an add survives a removal that had not seen it, and
//! a Loro document for each body. Triggers note every row that changes, whoever writes it.
//!
//! - [`Replica::capture`] compares what changed with the replicated state and returns the
//!   difference as an [`Update`] for the other devices.
//! - [`Replica::apply`] merges an update of another device and writes the result to the tables,
//!   with history rows of the original author.
//!
//! Everything happens in one transaction, opened by [`Space::replicate`]. Encryption, carriers
//! and the order of updates belong to the `knode-sync` crate; merging text does too, through
//! [`Bodies`].

pub(crate) use left::forget_erased;

mod capture;
mod left;
mod materialise;
mod state;
mod store;
mod wire;

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior};

pub use store::{Outgoing, Waiting};
pub use wire::MAX_CLOCK;
pub use wire::{Entity, Group, Op, Update, Who, is_device};

use crate::attachments::remove_blob_files;
use crate::error::READ_ONLY;
use crate::{Error, Manifest, NodeId, Result, Space, Timestamp, setting_keys};

/// How texts merge. Implemented with Loro by `knode-sync`.
pub trait Bodies {
    /// Changes a document, or starts one, so its text is `text`. Returns the document and the
    /// changes to send, or `None` when the text is already that.
    fn edit(&mut self, doc: Option<&[u8]>, text: &str) -> Result<Option<(Vec<u8>, Vec<u8>)>>;
    /// Starts a document whose text is `text`, always the same one for the same `seed` and text:
    /// two devices that had a copy of a note make one document, not two.
    fn start(&mut self, seed: &str, text: &str) -> Result<Vec<u8>>;
    /// Merges changes made elsewhere into a document. `None` when they build on changes that are
    /// not in it: they must wait for those.
    fn merge(&mut self, doc: Option<&[u8]>, changes: &[u8]) -> Result<Option<Vec<u8>>>;
    /// The text of a document.
    fn text(&mut self, doc: &[u8]) -> Result<String>;
    /// Which changes are in a document.
    fn version(&mut self, doc: &[u8]) -> Result<String>;
    /// Whether a version of a document has every change of another version of it.
    fn has_seen(&self, seen: &str, version: &str) -> bool;
}

/// The settings of a space that travel. The rest are about one machine.
const SHARED_SETTINGS: &[&str] = &[setting_keys::SPACE_ICON, setting_keys::CAPTURE_ENABLED];

/// Names in `sync_state`.
mod keys {
    pub const DEVICE: &str = "device";
    pub const CLOCK: &str = "clock";
    pub const SEQ: &str = "seq";
    /// Present on the device that added the space to the carrier.
    pub const FOUNDER: &str = "founder";
    /// A name that came from another device and is not in the manifest yet.
    pub const RENAME: &str = "rename";
    /// Present while the person may only read the space.
    pub const READ_ONLY: &str = "read_only";
    /// Present inside the transactions of sync, which bring what others wrote.
    pub const APPLYING: &str = "applying";
    /// Present while the person may not erase notes for good.
    pub const NO_PURGE: &str = "no_purge";
    /// Before the id of a note made of what a purge had not seen, which is only here.
    pub const KEPT: &str = "kept:";
    /// Before the kind and the id of something here that cannot travel as it is.
    pub const LEFT_OUT: &str = "left_out:";
    /// Before the id of a note: how its text was when sync stopped.
    pub const LEFT: &str = "left:";
    /// Before the id of a note that was deleted here, when sync starts again at once: which edits
    /// the deletion had seen.
    pub const GONE: &str = "gone:";
    pub const CHANGE: &str = "last_change";
    pub const HISTORY: &str = "last_history";
}

/// The replicated state of a space, in one transaction.
pub struct Replica<'a> {
    tx: Transaction<'a>,
    name: String,
    renamed: Option<String>,
    device: String,
    clock: u64,
    /// Whether content from before sync is still to be captured.
    base: bool,
    captured: bool,
    /// An operation built on changes that are not here.
    pending: bool,
    /// Whether an update of this device took a number.
    numbered: bool,
    /// Nodes whose files may go by other names now.
    renamed_files: BTreeSet<String>,
    /// Whose links may point elsewhere now.
    stale: Stale,
    /// Deleted nodes put back here since the last capture.
    revived: BTreeSet<String>,
    purged_blobs: Vec<String>,
    purged_nodes: Vec<NodeId>,
    /// What purges had not seen of what was written here.
    kept: Vec<Kept>,
    /// The notes made of it.
    written: Vec<NodeId>,
    devices: BTreeMap<String, i64>,
}

/// The text of a note that was erased by someone who had not seen all of it.
struct Kept {
    title: String,
    body: String,
    by: i64,
}

#[derive(Default)]
struct Stale {
    nodes: BTreeSet<String>,
    names: BTreeSet<String>,
    keys: BTreeSet<String>,
    paths: BTreeSet<String>,
}

/// The tables with what travels, and which of their rows: what a reader cannot change.
const CONTENT: &[(&str, &str)] = &[
    ("nodes", "1"),
    ("properties", "1"),
    ("tags", "1"),
    ("attachments", "1"),
    ("folders", "1"),
    ("link_kinds", "1"),
    ("links", "ROW.kind <> 'mentions'"),
    ("views", "1"),
    ("view_groups", "1"),
    ("positions", "1"),
    ("settings", "ROW.key IN (SHARED)"),
];

impl Space {
    /// Whether the person may only read the space (see [`set_read_only`](Self::set_read_only)).
    pub fn is_read_only(&self) -> Result<bool> {
        Ok(store::get(&self.conn, keys::READ_ONLY)?.is_some())
    }

    /// Makes the content of a space that syncs refuse every change but those sync brings, with
    /// [`Error::ReadOnly`], or takes that back. The database itself refuses them, whatever
    /// program writes: a change of a reader would reach nobody else. What does not travel, such
    /// as which agents may read the space, can still change.
    pub fn set_read_only(&mut self, on: bool) -> Result<()> {
        if self.is_read_only()? == on {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if store::get(&tx, keys::DEVICE)?.is_none() {
            return Err(Error::Invalid("sync is not set up for this space".into()));
        }
        let shared: Vec<String> = SHARED_SETTINGS.iter().map(|k| format!("'{k}'")).collect();
        let shared = shared.join(", ");
        for (table, rows) in CONTENT {
            for (event, row) in [("INSERT", "new"), ("UPDATE", "old"), ("DELETE", "old")] {
                let name = format!("sync_read_only_{table}_{event}");
                tx.execute_batch(&format!("DROP TRIGGER IF EXISTS {name}"))?;
                if on {
                    let rows = rows.replace("ROW", row).replace("SHARED", &shared);
                    tx.execute_batch(&format!(
                        "CREATE TRIGGER {name} BEFORE {event} ON {table} WHEN {rows}
                             AND NOT EXISTS (SELECT 1 FROM sync_state WHERE key = '{}')
                         BEGIN SELECT RAISE(ABORT, '{READ_ONLY}'); END",
                        keys::APPLYING
                    ))?;
                }
            }
        }
        store::set(&tx, keys::READ_ONLY, on.then_some("1"))?;
        tx.commit()?;
        Ok(())
    }

    /// Whether the person may erase notes for good ([`purge`](Self::purge)).
    pub fn may_purge(&self) -> Result<bool> {
        Ok(store::get(&self.conn, keys::NO_PURGE)?.is_none())
    }

    /// Lets the person of a space that syncs erase notes for good, or not.
    pub fn set_may_purge(&mut self, may: bool) -> Result<()> {
        // Sync may have stopped here a moment ago: then it is the person's own again.
        if self.may_purge()? != may && (may || self.sync_device()?.is_some()) {
            store::set(&self.conn, keys::NO_PURGE, (!may).then_some("1"))?;
        }
        Ok(())
    }

    /// The notes made here of what someone had not seen when they erased a note for good, with
    /// their titles. They are only on this device until the person changes them.
    pub fn sync_kept(&self) -> Result<Vec<(NodeId, String)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT n.id, n.title FROM nodes n JOIN sync_state s ON s.key = ?1 || n.id
             WHERE NOT EXISTS (SELECT 1 FROM sync_fields f
                               WHERE f.entity = 'node' AND f.id = n.id) ORDER BY n.id",
        )?;
        let rows = stmt.query_map([keys::KEPT], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, title) = row?;
            out.push((NodeId::parse(&id)?, title));
        }
        Ok(out)
    }

    /// How many things of this space do not travel, because another program wrote in them
    /// something Knode never would, such as a tag with a space.
    pub fn sync_left_out(&self) -> Result<u64> {
        let sql = "SELECT count(*) FROM sync_state WHERE substr(key, 1, length(?1)) = ?1";
        let count: i64 = self.conn.query_row(sql, [keys::LEFT_OUT], |r| r.get(0))?;
        Ok(count as u64)
    }

    /// The device that made some changes, as `<account>.<device>`, for those that came from
    /// others or were sent. The signature of the update that brought a change vouches for the
    /// account, not for the name of the person in the change.
    pub fn sync_authors(
        &self,
        changes: &[crate::ChangeId],
    ) -> Result<Vec<(crate::ChangeId, String)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT uid FROM sync_changes WHERE change_id = ?1")?;
        let mut out = Vec::new();
        for change in changes {
            let uid: Option<String> = stmt.query_row([change], |row| row.get(0)).optional()?;
            if let Some((device, _)) = uid.as_deref().and_then(|uid| uid.rsplit_once(':')) {
                out.push((*change, device.to_owned()));
            }
        }
        Ok(out)
    }

    /// The id of this device in the space, or `None` when sync is not set up for it.
    pub fn sync_device(&self) -> Result<Option<String>> {
        store::get(&self.conn, keys::DEVICE)
    }

    /// Starts noting what changes, as `device`, an id nothing else ever used. The content the
    /// space has now goes in with [`Replica::capture_base`]. `founder` is whether the carrier did
    /// not have the space: of two values nobody dated, that of the founder stays.
    pub fn enable_sync(&mut self, device: &str, founder: bool) -> Result<()> {
        if !is_device(device) {
            return Err(Error::Invalid(format!(
                "{device} is not the id of a device"
            )));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if store::get(&tx, keys::DEVICE)?.is_some() {
            return Err(Error::Invalid(
                "sync is already set up for this space".into(),
            ));
        }
        store::set(&tx, keys::DEVICE, Some(device))?;
        store::set(&tx, keys::FOUNDER, founder.then_some("1"))?;
        left::note_deleted(&tx)?;
        tx.execute_batch(include_str!("../sql/sync-triggers.sql"))?;
        tx.execute_batch(
            "INSERT INTO sync_base (entity, id) VALUES ('space', '');
             INSERT INTO sync_base (entity, id) SELECT 'setting', key FROM settings;
             INSERT INTO sync_base (entity, id) SELECT 'link_kind', kind FROM link_kinds;
             INSERT INTO sync_base (entity, id) SELECT 'folder', id FROM folders;
             INSERT INTO sync_base (entity, id) SELECT 'node', id FROM nodes ORDER BY seq;
             INSERT OR IGNORE INTO sync_base (entity, id)
                 SELECT 'node', id FROM sync_fields WHERE field = 'purged';
             INSERT INTO sync_base (entity, id)
                 SELECT DISTINCT 'link', source_id FROM links WHERE kind <> 'mentions';
             INSERT INTO sync_base (entity, id) SELECT 'view', id FROM views;",
        )?;
        // What this device deleted right before sync started again has its turn too.
        tx.execute(
            "INSERT OR IGNORE INTO sync_base (entity, id)
             SELECT 'node', substr(key, length(?1) + 1) FROM sync_state
             WHERE substr(key, 1, length(?1)) = ?1",
            [keys::GONE],
        )?;
        store::mark_seen(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets everything about sync but the nodes that were erased for good and what this device
    /// had written in each note. The content of the space stays as it is.
    pub fn disable_sync(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let triggers: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'trigger' AND substr(name, 1, 5) = 'sync_'",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for name in triggers {
            tx.execute_batch(&format!("DROP TRIGGER \"{name}\""))?;
        }
        let again = crate::others::get(&tx, crate::others::AGAIN)?.is_some();
        left::note_all(&tx, again)?;
        tx.execute(
            "DELETE FROM sync_state WHERE substr(key, 1, length(?1)) <> ?1
                 AND (NOT ?3 OR substr(key, 1, length(?2)) <> ?2)",
            rusqlite::params![keys::LEFT, keys::GONE, again],
        )?;
        tx.execute_batch(
            "DELETE FROM sync_dirty;
             DELETE FROM sync_base;
             DELETE FROM sync_fields WHERE NOT (entity = 'node' AND field = 'purged');
             DELETE FROM sync_members;
             DELETE FROM sync_docs;
             DELETE FROM sync_changes;
             DELETE FROM sync_outbox;
             DELETE FROM sync_inbox;
             DELETE FROM sync_blobs;
             UPDATE sync_devices SET applied = 0;
             DELETE FROM sync_devices WHERE id NOT IN (SELECT device FROM sync_fields
                                                       UNION SELECT device FROM sync_shown);",
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The id to import a node under: `id`, or when that node was erased for good on every device
    /// another one, always the same. What was erased never comes back under its own id: the other
    /// devices would not take it.
    pub fn id_to_import(&self, id: &NodeId) -> Result<NodeId> {
        let mut id = *id;
        while state::is_purged(&self.conn, &id.to_string())? {
            id = NodeId::parse(&state::ulid_of(
                id.created_at().0.max(0) as u64,
                &id.to_string(),
            ))?;
        }
        Ok(id)
    }

    /// Whether something changed here since the last capture.
    pub fn has_local_changes(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_dirty)
                 OR EXISTS (SELECT 1 FROM sync_base)",
            [],
            |row| row.get(0),
        )?)
    }

    /// Whether something changed here since the last capture, besides what the space had before
    /// sync.
    pub fn has_changes_since_capture(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM sync_dirty)";
        Ok(self.conn.query_row(sql, [], |row| row.get(0))?)
    }

    /// Works on the replicated state in one transaction: if `work` fails, nothing is written.
    pub fn replicate<T, E: From<Error>>(
        &mut self,
        work: impl FnOnce(&mut Replica<'_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        if let Some(name) = store::get(&self.conn, keys::RENAME)? {
            // Stopped between writing the name and the manifest.
            self.take_name(&name)?;
        }
        let name = Manifest::read(self.path())?.name;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::from)?;
        let mut replica = Replica::open(tx, name)?;
        let out = work(&mut replica)?;
        let done = replica.finish()?;
        remove_blob_files(self.path(), &done.blobs);
        for node in done.nodes {
            let _ = std::fs::remove_dir_all(self.loro_dir(&node));
        }
        if let Some(name) = done.renamed {
            self.take_name(&name)?;
        }
        Ok(out)
    }

    fn take_name(&mut self, name: &str) -> Result<()> {
        self.write_name(name)?;
        store::set(&self.conn, keys::RENAME, None)
    }

    /// The whole replicated state, read while others go on writing.
    pub fn sync_snapshot(&mut self) -> Result<Update> {
        let tx = self.conn.transaction()?;
        state::snapshot(&tx)
    }
}

/// The account in the name of a device.
fn account_of(device: &str) -> &str {
    device.split_once('.').map_or("", |(account, _)| account)
}

struct Done {
    renamed: Option<String>,
    blobs: Vec<String>,
    nodes: Vec<NodeId>,
}

impl<'a> Replica<'a> {
    fn open(tx: Transaction<'a>, name: String) -> Result<Replica<'a>> {
        let device = store::get(&tx, keys::DEVICE)?
            .ok_or_else(|| Error::Invalid("sync is not set up for this space".into()))?;
        let clock = store::number(&tx, keys::CLOCK)?;
        let base = tx.query_row("SELECT EXISTS (SELECT 1 FROM sync_base)", [], |r| r.get(0))?;
        // Nobody else sees it: it is gone when the transaction ends.
        store::set(&tx, keys::APPLYING, Some("1"))?;
        let mut replica = Replica {
            tx,
            name,
            renamed: None,
            clock,
            base,
            captured: false,
            pending: false,
            numbered: false,
            renamed_files: BTreeSet::new(),
            stale: Stale::default(),
            revived: BTreeSet::new(),
            purged_blobs: Vec::new(),
            purged_nodes: Vec::new(),
            kept: Vec::new(),
            written: Vec::new(),
            devices: BTreeMap::new(),
            device: String::new(),
        };
        replica.device_row(&device)?;
        replica.device = device;
        Ok(replica)
    }

    fn finish(mut self) -> Result<Done> {
        // What applying wrote is already in the replicated state: it is not a change to send.
        for node in std::mem::take(&mut self.renamed_files) {
            self.refile(&node)?;
        }
        if self.captured {
            self.clear_dirty()?;
        }
        self.refresh_links()?;
        if self.renamed.is_some() {
            store::set(&self.tx, keys::RENAME, self.renamed.as_deref())?;
        }
        store::set(&self.tx, keys::CLOCK, Some(&self.clock.to_string()))?;
        store::set(&self.tx, keys::APPLYING, None)?;
        self.tx.commit()?;
        Ok(Done {
            renamed: self.renamed,
            blobs: self.purged_blobs,
            nodes: self.purged_nodes,
        })
    }

    /// This device's id in the space.
    pub fn device(&self) -> &str {
        &self.device
    }

    /// Whether this device took a number for an update in this transaction.
    pub fn is_numbered(&self) -> bool {
        self.numbered
    }

    /// Whether content the space had before sync is still to be captured, by
    /// [`capture_base`](Self::capture_base). What others wrote of the same things waits in the
    /// state until then.
    pub fn is_base_pending(&self) -> bool {
        self.base
    }

    /// The next moment of the hybrid clock: later than every change this device has seen.
    fn tick(&mut self) -> u64 {
        let now = (Timestamp::now().0.max(0) as u64) << 16;
        // Past it nobody would take what is written here.
        self.clock = (self.clock + 1).max(now).min(wire::MAX_CLOCK);
        self.clock
    }

    fn device_row(&mut self, device: &str) -> Result<i64> {
        if let Some(found) = self.devices.get(device) {
            return Ok(*found);
        }
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_devices (device) VALUES (?1)",
            [device],
        )?;
        let row = self.tx.query_row(
            "SELECT id FROM sync_devices WHERE device = ?1",
            [device],
            |row| row.get(0),
        )?;
        self.devices.insert(device.to_owned(), row);
        Ok(row)
    }

    /// The account of the person of this device: what comes before the dot in its name.
    fn account(&self) -> &str {
        account_of(&self.device)
    }

    /// Whether a thing the space had before sync is still to be captured.
    fn in_base(&self, entity: Entity, id: &str) -> Result<bool> {
        Ok(self.base
            && self
                .tx
                .prepare_cached("SELECT 1 FROM sync_base WHERE entity = ?1 AND id = ?2")?
                .exists([entity.as_str(), id])?)
    }

    fn leave_base(&self, entity: Entity, id: &str) -> Result<()> {
        self.tx
            .prepare_cached("DELETE FROM sync_base WHERE entity = ?1 AND id = ?2")?
            .execute([entity.as_str(), id])?;
        Ok(())
    }

    /// Takes some of the notes the triggers left: the ones `filter` allows, at most `limit`.
    /// What they say about links is kept apart.
    fn take_dirty(&mut self, filter: &str, limit: usize) -> Result<Vec<(Entity, String)>> {
        let rows: Vec<(String, String)> = {
            let mut stmt = self.tx.prepare_cached(&format!(
                "SELECT entity, id FROM sync_dirty WHERE {filter} LIMIT ?1"
            ))?;
            let rows = stmt.query_map([limit as i64], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut dirty = Vec::new();
        for (entity, id) in rows {
            self.tx
                .prepare_cached("DELETE FROM sync_dirty WHERE entity = ?1 AND id = ?2")?
                .execute([&entity, &id])?;
            match entity.as_str() {
                "name" => {
                    self.stale.names.insert(id);
                }
                "key" => {
                    self.stale.keys.insert(id);
                }
                "path" => {
                    self.stale.paths.insert(id);
                }
                _ => {
                    if let Some(entity) = Entity::parse(&entity) {
                        if entity == Entity::Node {
                            self.stale.nodes.insert(id.clone());
                        }
                        dirty.push((entity, id));
                    }
                }
            }
        }
        Ok(dirty)
    }

    /// Drops the notes of what applying wrote: it is in the state already.
    fn clear_dirty(&mut self) -> Result<()> {
        self.take_dirty("entity IN ('node', 'name', 'key', 'path')", usize::MAX >> 1)?;
        self.tx.execute("DELETE FROM sync_dirty", [])?;
        Ok(())
    }
}

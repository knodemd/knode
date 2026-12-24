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

mod capture;
mod materialise;
mod state;
mod store;
mod wire;

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Transaction, TransactionBehavior};

pub use store::{Outgoing, Waiting};
pub use wire::{Entity, Group, Op, Update, Who, is_device};

use crate::attachments::remove_blob_files;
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
    devices: BTreeMap<String, i64>,
}

#[derive(Default)]
struct Stale {
    nodes: BTreeSet<String>,
    names: BTreeSet<String>,
    keys: BTreeSet<String>,
    paths: BTreeSet<String>,
}

impl Space {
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
        store::mark_seen(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets everything about sync but the nodes that were erased for good. The content of the
    /// space stays as it is.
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
        tx.execute_batch(
            "DELETE FROM sync_state;
             DELETE FROM sync_dirty;
             DELETE FROM sync_base;
             DELETE FROM sync_fields WHERE NOT (entity = 'node' AND field = 'purged');
             DELETE FROM sync_members;
             DELETE FROM sync_docs;
             DELETE FROM sync_changes;
             DELETE FROM sync_outbox;
             DELETE FROM sync_inbox;
             DELETE FROM sync_blobs;
             UPDATE sync_devices SET applied = 0;
             DELETE FROM sync_devices WHERE id NOT IN (SELECT device FROM sync_fields);",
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
        self.rename(name)?;
        store::set(&self.conn, keys::RENAME, None)
    }

    /// The whole replicated state, read while others go on writing.
    pub fn sync_snapshot(&mut self) -> Result<Update> {
        let tx = self.conn.transaction()?;
        state::snapshot(&tx)
    }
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
        self.clock = (self.clock + 1).max(now);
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

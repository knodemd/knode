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
pub use wire::{Entity, Group, Op, Update, Who};

use crate::attachments::remove_blob_files;
use crate::{Error, Manifest, NodeId, Result, Space, Timestamp, setting_keys};

/// How texts merge. Implemented with Loro by `knode-sync`.
pub trait Bodies {
    /// Changes a document, or starts one, so its text is `text`. Returns the document and the
    /// changes to send, or `None` when the text is already that.
    fn edit(&mut self, doc: Option<&[u8]>, text: &str) -> Result<Option<(Vec<u8>, Vec<u8>)>>;
    /// Merges changes made elsewhere into a document.
    fn merge(&mut self, doc: Option<&[u8]>, changes: &[u8]) -> Result<Vec<u8>>;
    /// The text of a document.
    fn text(&mut self, doc: &[u8]) -> Result<String>;
}

/// The settings of a space that travel. The rest are about one machine.
const SHARED_SETTINGS: &[&str] = &[setting_keys::SPACE_ICON, setting_keys::CAPTURE_ENABLED];

/// Names in `sync_state`.
mod keys {
    pub const DEVICE: &str = "device";
    pub const FORMER: &str = "former_devices";
    pub const CLOCK: &str = "clock";
    pub const SEQ: &str = "seq";
    /// Present until the content the space had before sync has been captured.
    pub const BASE: &str = "base";
    pub const CHANGE: &str = "last_change";
    pub const HISTORY: &str = "last_history";
}

/// The replicated state of a space, in one transaction.
pub struct Replica<'a> {
    tx: Transaction<'a>,
    name: String,
    renamed: Option<String>,
    device: String,
    me: i64,
    clock: u64,
    base: bool,
    captured: bool,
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

    /// Starts noting what changes, as `device`. The content the space has now is captured by
    /// the first [`Replica::capture`].
    pub fn enable_sync(&mut self, device: &str) -> Result<()> {
        let device = NodeId::parse(device)?.to_string();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if store::get(&tx, keys::DEVICE)?.is_some() {
            return Err(Error::Invalid(
                "sync is already set up for this space".into(),
            ));
        }
        store::set(&tx, keys::DEVICE, Some(&device))?;
        store::set(&tx, keys::BASE, Some("1"))?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets everything about sync. The content of the space stays as it is.
    pub fn disable_sync(&mut self) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in [
            "sync_state",
            "sync_dirty",
            "sync_fields",
            "sync_members",
            "sync_docs",
            "sync_changes",
            "sync_outbox",
            "sync_inbox",
            "sync_blobs",
            "sync_devices",
        ] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether something changed here since the last capture.
    pub fn has_local_changes(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_dirty)
                 OR EXISTS (SELECT 1 FROM sync_state WHERE key = 'base')",
            [],
            |row| row.get(0),
        )?)
    }

    /// Works on the replicated state in one transaction: if `work` fails, nothing is written.
    pub fn replicate<T, E: From<Error>>(
        &mut self,
        work: impl FnOnce(&mut Replica<'_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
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
            self.rename(&name)?;
        }
        Ok(out)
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
        let base = store::get(&tx, keys::BASE)?.is_some();
        let mut replica = Replica {
            tx,
            name,
            renamed: None,
            me: 0,
            clock,
            base,
            captured: false,
            stale: Stale::default(),
            revived: BTreeSet::new(),
            purged_blobs: Vec::new(),
            purged_nodes: Vec::new(),
            devices: BTreeMap::new(),
            device: String::new(),
        };
        replica.me = replica.device_row(&device)?;
        replica.device = device;
        Ok(replica)
    }

    fn finish(mut self) -> Result<Done> {
        // What applying wrote is already in the replicated state: it is not a change to send.
        if self.captured {
            self.take_dirty()?;
        }
        self.refresh_links()?;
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

    /// Whether the content the space had before sync is still to be captured. Updates applied
    /// before that are merged with it by the next [`capture`](Self::capture).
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

    /// Takes the notes the triggers left, keeping what they say about links.
    fn take_dirty(&mut self) -> Result<BTreeSet<(Entity, String)>> {
        let mut dirty = BTreeSet::new();
        {
            let mut stmt = self
                .tx
                .prepare_cached("SELECT entity, id FROM sync_dirty")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let (entity, id): (String, String) = (row.get(0)?, row.get(1)?);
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
                            dirty.insert((entity, id));
                        }
                    }
                }
            }
        }
        self.tx.execute("DELETE FROM sync_dirty", [])?;
        Ok(dirty)
    }
}

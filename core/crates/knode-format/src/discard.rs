//! Files a person chose not to keep: their attachment is gone, and their bytes stay in `blobs/`
//! until the days to put them back are over.
//!
//! What was discarded from a node is one row of `settings`, `media.discarded.<node id>`, a JSON
//! list of [`Discarded`]. Settings, not properties of the node: an import and an agent write the
//! properties of nodes, and neither may say when an original is freed. A blob named here counts as
//! used, so nothing but [`Space::free_expired`], [`Space::free_discarded`] and the purge of its
//! node (the last two only a person can do) removes it.
//!
//! Every change is one transaction, and the bytes of a new file are on disk before it starts: a
//! full disk or a crash leaves the file attached or listed here, never neither.

use std::collections::BTreeSet;
use std::io::Read;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::attachments::{
    add_attachment, blob_file_exists, clean_name, drop_unused, insert_blob, name_taken, next_name,
    remove_attachment, remove_blob_files, store,
};
use crate::history::hashes_removed_by_hand;
use crate::moving::moved_away;
use crate::space::{
    Fields, Write, add_change, add_change_with_detail, apply_fields, provenance_id, read_node,
    read_properties, record, write_properties,
};
use crate::types::ChangeOp;
use crate::{
    Error, Node, NodeId, NodeUpdate, Properties, Provenance, Result, Space, Timestamp, actions,
};

/// How many days a discarded file can be put back.
pub const KEEP_DAYS: i64 = 30;

/// The settings with what each node had discarded start with this.
pub(crate) const SETTING_PREFIX: &str = "media.discarded.";

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// A file a person chose not to keep, still in the space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discarded {
    /// Its name in the node.
    pub name: String,
    /// The hash of its bytes.
    pub hash: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was discarded, in Unix milliseconds.
    pub at: i64,
    /// The name of the smaller copy made of it, if one was; it may have been discarded since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smaller: Option<String>,
    /// The hash of the smaller copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    /// How long it has waited to be freed, in milliseconds, as counted by [`Space::free_expired`].
    pub waited: i64,
    /// When that was last counted, in Unix milliseconds.
    pub counted: i64,
}

impl Discarded {
    /// When it is freed, in Unix milliseconds, if Knode goes on running until then.
    pub fn until(&self) -> i64 {
        self.counted + (KEEP_DAYS * DAY_MS - self.waited).max(0)
    }

    /// Counts the time since it was last counted, a day at most. A clock set wrong, forward or
    /// back, does not make its time run out.
    fn count(&mut self, now: i64) -> bool {
        let mut time = Waited {
            waited: self.waited,
            counted: self.counted,
        };
        let changed = time.count(now);
        (self.waited, self.counted) = (time.waited, time.counted);
        changed
    }

    fn is_over(&self) -> bool {
        self.waited >= KEEP_DAYS * DAY_MS
    }
}

/// How long something has waited to be freed, and when that was last counted.
pub(crate) struct Waited {
    pub waited: i64,
    pub counted: i64,
}

impl Waited {
    /// See [`Discarded::count`].
    pub fn count(&mut self, now: i64) -> bool {
        let passed = now.saturating_sub(self.counted);
        if (0..HOUR_MS).contains(&passed) {
            return false;
        }
        self.waited += passed.clamp(0, DAY_MS);
        self.counted = now;
        true
    }

    pub fn is_over(&self) -> bool {
        self.waited >= KEEP_DAYS * DAY_MS
    }
}

/// What else a node changes when one of its files gets another name: [`Space::discard`].
#[derive(Debug, Clone, Default)]
pub struct FileRename {
    /// The new body; `None` leaves it.
    pub body: Option<String>,
    /// The properties to set.
    pub properties: Properties,
}

/// Works out what a node changes when its file `old` is called `new`: `(node, properties, old,
/// new)`.
pub type Rename = fn(&Node, &Properties, &str, &str) -> FileRename;

pub(crate) fn of_node(conn: &Connection, node: &NodeId) -> Result<Vec<Discarded>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [format!("{SETTING_PREFIX}{node}")],
            |row| row.get(0),
        )
        .optional()?;
    value.map_or(Ok(Vec::new()), |v| parse(&v))
}

fn parse(value: &str) -> Result<Vec<Discarded>> {
    serde_json::from_str(value)
        .map_err(|e| Error::Invalid(format!("the list of discarded files cannot be read: {e}")))
}

fn all(conn: &Connection) -> Result<Vec<(NodeId, Vec<Discarded>)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT substr(key, length(?1) + 1), value FROM settings
         WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key",
    )?;
    let rows: Vec<(String, String)> = stmt
        .query_map([SETTING_PREFIX], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    rows.into_iter()
        .map(|(node, value)| Ok((NodeId::parse(&node)?, parse(&value)?)))
        .collect()
}

pub(crate) fn put(tx: &Transaction<'_>, node: &NodeId, list: &[Discarded]) -> Result<()> {
    let key = format!("{SETTING_PREFIX}{node}");
    if list.is_empty() {
        tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    } else {
        let value = serde_json::to_string(list)
            .map_err(|e| Error::Invalid(format!("the discarded files cannot be written: {e}")))?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
    }
    Ok(())
}

/// Gives what was discarded from a deleted node the id its copy has.
pub(crate) fn rename(conn: &Connection, node: &str, copy: &str) -> Result<()> {
    conn.execute(
        "UPDATE settings SET key = ?1 || ?3 WHERE key = ?1 || ?2",
        params![SETTING_PREFIX, node, copy],
    )?;
    Ok(())
}

/// Whether a discarded file names a blob.
pub(crate) fn names_blob(conn: &Connection, hash: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM settings
                        WHERE substr(key, 1, length(?1)) = ?1 AND instr(value, ?2) > 0)",
        [SETTING_PREFIX, hash],
        |row| row.get(0),
    )?)
}

/// Removes an attachment because it was discarded or replaced, not taken out of the note by hand.
fn take_out(
    tx: &Transaction<'_>,
    node: &NodeId,
    name: &str,
    hash: &str,
    prov: i64,
    now: Timestamp,
) -> Result<()> {
    remove_attachment(tx, node, name, prov, now)?;
    let detail = serde_json::json!({ "name": name, "hash": hash, "discarded": true }).to_string();
    let subject = node.to_string();
    let action = actions::ATTACHMENT_REMOVE;
    add_change_with_detail(tx, now, prov, action, &subject, None, &detail)?;
    Ok(())
}

/// Attaches a blob of the space under `name`, or the next free one, and returns the name.
fn put_in(
    tx: &Transaction<'_>,
    node: &NodeId,
    name: &str,
    hash: &str,
    prov: i64,
    now: Timestamp,
) -> Result<String> {
    let (chosen, there) = next_name(tx, node, name, hash)?;
    if !there {
        add_attachment(tx, node, &chosen, hash, prov, now)?;
        let detail = serde_json::json!({ "name": chosen, "hash": hash }).to_string();
        let subject = node.to_string();
        let action = actions::ATTACHMENT_ADD;
        add_change_with_detail(tx, now, prov, action, &subject, None, &detail)?;
    }
    Ok(chosen)
}

fn rename_file(
    tx: &Transaction<'_>,
    node: &NodeId,
    old: &str,
    new: &str,
    rename: Rename,
    prov: i64,
    now: Timestamp,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let current = read_node(tx, node)?.ok_or(Error::NotFound(*node))?;
    let properties = read_properties(tx, node)?;
    let renamed = rename(&current, &properties, old, new);
    let update = NodeUpdate {
        body: renamed.body,
        ..Default::default()
    };
    let fields = Fields::diff(&current, update)?;
    if !fields.is_empty() {
        let subject = node.to_string();
        let change = add_change(tx, now, prov, actions::NODE_UPDATE, &subject, None)?;
        apply_fields(tx, node, &fields, &Write { prov, now, change })?;
        record(tx, node, ChangeOp::Update, prov, now, change, None)?;
    }
    write_properties(tx, node, &renamed.properties, prov, now)
}

impl Space {
    /// What was discarded from a node and is still listed.
    pub fn discarded_of(&self, node: &NodeId) -> Result<Vec<Discarded>> {
        of_node(&self.conn, node)
    }

    /// The discarded files that can be put back, with their node and its title, the last
    /// discarded first. Those of a deleted node are listed; those of a node that moved to another
    /// space are listed there.
    pub fn discarded(&self) -> Result<Vec<(NodeId, String, Discarded)>> {
        let mut found = Vec::new();
        for (node, list) in all(&self.conn)? {
            let title = match read_node(&self.conn, &node)? {
                Some(n) => n.title,
                None if moved_away(&self.conn, &node)?.is_some() => continue,
                None => self
                    .history(&node)?
                    .pop()
                    .map(|h| h.title)
                    .unwrap_or_default(),
            };
            let attached = self.attachments(&node)?;
            for file in list {
                // One put back through the history is not waiting for anything.
                if blob_file_exists(self.path(), &file.hash)
                    && !attached.iter().any(|a| a.hash == file.hash)
                {
                    found.push((node, title.clone(), file));
                }
            }
        }
        found.sort_by_key(|(_, _, f)| std::cmp::Reverse(f.at));
        Ok(found)
    }

    /// Takes a file out of a node, to be freed after [`KEEP_DAYS`] days, and puts `copy` (a name
    /// and its bytes) in its place if there is one. `hash` is the file the person saw: when the
    /// node has other bytes under that name now, this fails. Discarding a smaller copy leaves its
    /// original listed, not the copy. Only a person can.
    ///
    /// All of it is done or none: the copy is on disk first, and the attachments, the list and
    /// what `rename` changes are written in one transaction. Recorded as an `attachment.remove`
    /// (with `"discarded": true`) and an `attachment.add`.
    pub fn discard(
        &mut self,
        node: &NodeId,
        name: &str,
        hash: &str,
        copy: Option<(&str, &mut dyn Read)>,
        rename: Rename,
        by: &Provenance,
    ) -> Result<()> {
        crate::access::person_only(by, "discard a file of a space")?;
        let missing = || Error::Invalid(format!("{name} is not in the space on this device"));
        if !blob_file_exists(self.path(), hash) {
            return Err(missing());
        }
        let package = self.path().to_path_buf();
        let stored = match copy {
            Some((wanted, reader)) => {
                let wanted = clean_name(wanted)?;
                let stored = store(&package, &mut self.ids, reader, &wanted)?;
                Some((wanted, stored))
            }
            None => None,
        };
        let now = Timestamp::now();
        let tx = self.conn.transaction()?;
        if name_taken(&tx, node, name)?.as_deref() != Some(hash) {
            return Err(Error::Invalid(format!(
                "{name} changed or was removed meanwhile"
            )));
        }
        let size: i64 = tx
            .query_row("SELECT size FROM blobs WHERE hash = ?1", [hash], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(missing)?;
        let prov = provenance_id(&tx, by)?;
        let mut list = of_node(&tx, node)?;
        take_out(&tx, node, name, hash, prov, now)?;
        let is_copy = |e: &&mut Discarded| {
            e.smaller.as_deref() == Some(name) && e.copy.as_deref() == Some(hash)
        };
        if let (None, Some(original)) = (&stored, list.iter_mut().find(is_copy)) {
            original.at = now.0;
            original.waited = 0;
            original.counted = now.0;
        } else {
            let mut entry = Discarded {
                name: name.to_string(),
                hash: hash.to_string(),
                size: size as u64,
                at: now.0,
                smaller: None,
                copy: None,
                waited: 0,
                counted: now.0,
            };
            if let Some((wanted, stored)) = &stored {
                insert_blob(&tx, stored, prov, now)?;
                let kept = put_in(&tx, node, wanted, &stored.hash, prov, now)?;
                rename_file(&tx, node, name, &kept, rename, prov, now)?;
                entry.smaller = Some(kept);
                entry.copy = Some(stored.hash.clone());
            }
            list.retain(|e| e.name != entry.name || e.hash != entry.hash);
            list.push(entry);
        }
        put(&tx, node, &list)?;
        tx.commit()?;
        Ok(())
    }

    /// Puts back a discarded file, in place of its smaller copy if that is still there, and
    /// returns the name it got. `hash` says which, when several had that name. Writes no file, so
    /// a full disk leaves everything as it was.
    pub fn put_back(
        &mut self,
        node: &NodeId,
        name: &str,
        hash: Option<&str>,
        rename: Rename,
        by: &Provenance,
    ) -> Result<String> {
        crate::access::person_only(by, "put back a file of a space")?;
        let package = self.path().to_path_buf();
        let now = Timestamp::now();
        // Read inside the transaction: another process may be discarding from the same node.
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut list = of_node(&tx, node)?;
        let index = list
            .iter()
            .rposition(|e| e.name == name && hash.is_none_or(|h| h == e.hash))
            .ok_or_else(|| Error::Invalid(format!("{name} was not discarded, or was freed")))?;
        let entry = list.remove(index);
        if !blob_file_exists(&package, &entry.hash) {
            return Err(Error::Invalid(format!(
                "{name} is no longer in the space: it was freed"
            )));
        }
        if read_node(&tx, node)?.is_none() {
            return Err(Error::Invalid(format!(
                "the note of {name} was deleted: bring the note back first"
            )));
        }
        let prov = provenance_id(&tx, by)?;
        // What the node calls it now: the copy's name, unless another file has that name.
        let mut called = Some(entry.smaller.as_deref().unwrap_or(&entry.name));
        if let Some(name) = called
            && let Some(there) = name_taken(&tx, node, name)?
        {
            if entry.copy.as_ref() == Some(&there) {
                take_out(&tx, node, name, &there, prov, now)?;
            } else {
                called = None;
            }
        }
        let restored = put_in(&tx, node, &entry.name, &entry.hash, prov, now)?;
        if let Some(called) = called {
            rename_file(&tx, node, called, &restored, rename, prov, now)?;
        }
        put(&tx, node, &list)?;
        tx.commit()?;
        Ok(restored)
    }

    /// Frees the files whose [`KEEP_DAYS`] days are over at `now`, and returns their hashes: what
    /// the person was told when discarding them. A blob still used, discarded from another node
    /// with days left, or removed by hand from a note (its undo needs it) stays.
    ///
    /// The days are those counted here, one at most each time: call it at least once a day. A
    /// wrong clock can only make a file stay longer.
    ///
    /// It also erases the notes of Recently Deleted that are the copy of one erased for good on
    /// another device, 30 days after the news came, counted in the same way.
    pub fn free_expired(&mut self, now: Timestamp, by: &Provenance) -> Result<Vec<String>> {
        let tx = self.conn.transaction()?;
        let mut hashes = BTreeSet::new();
        for (node, mut list) in all(&tx)? {
            let mut changed = false;
            for file in &mut list {
                changed |= file.count(now.0);
            }
            if !changed {
                continue;
            }
            for file in list.iter().filter(|f| f.is_over()) {
                hashes.insert(file.hash.clone());
                hashes.extend(file.copy.clone());
            }
            list.retain(|f| !f.is_over());
            put(&tx, &node, &list)?;
        }
        if !hashes.is_empty() {
            for hash in hashes_removed_by_hand(&tx)? {
                hashes.remove(&hash);
            }
        }
        let over = crate::replica::copies_over(&tx, now)?;
        for node in &over {
            hashes.extend(crate::replica::erase_copy(&tx, node)?);
        }
        let dropped = drop_unused(&tx, hashes)?;
        if !dropped.is_empty() {
            let prov = provenance_id(&tx, by)?;
            let detail = serde_json::json!({ "hashes": dropped }).to_string();
            add_change_with_detail(&tx, now, prov, actions::BLOBS_PURGE, "", None, &detail)?;
        }
        tx.commit()?;
        remove_blob_files(self.path(), &dropped);
        if !over.is_empty() || crate::replica::residue_waits(&self.conn)? {
            self.clear_erased();
        }
        Ok(dropped)
    }
}

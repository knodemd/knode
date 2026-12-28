//! The small tables of sync: values, sealed updates to send and updates that wait.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, params};

use super::state::{PURGE, is_purged};
use super::wire::COMPRESSED;
use super::{Bodies, Entity, Group, Op, Replica, Update, Who, keys};
use crate::{Error, Result, Space, Timestamp};

/// A sealed update of this device, ready to send as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// Its number, from 1.
    pub seq: u64,
    /// The epoch of the key it is encrypted with.
    pub epoch: u32,
    /// The encrypted bytes, with the nonce first.
    pub ct: Vec<u8>,
    /// The signature of its header and bytes.
    pub signature: Vec<u8>,
}

/// A verified update of another device that waits for one that has not arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The device that made it.
    pub device: String,
    /// Its number.
    pub seq: u64,
    /// The update, decrypted.
    pub payload: Vec<u8>,
}

pub(super) fn get(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT value FROM sync_state WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()?)
}

pub(super) fn number(conn: &Connection, key: &str) -> Result<u64> {
    Ok(get(conn, key)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

pub(super) fn set(conn: &Connection, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => conn.execute(
            "INSERT INTO sync_state (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?,
        None => conn.execute("DELETE FROM sync_state WHERE key = ?1", [key])?,
    };
    Ok(())
}

/// Everything in the change log up to now is captured, or came from another device.
pub(super) fn mark_seen(conn: &Connection) -> Result<()> {
    for (key, table, column) in [
        (keys::CHANGE, "changes", "id"),
        (keys::HISTORY, "history", "seq"),
    ] {
        let last: i64 = conn.query_row(
            &format!("SELECT coalesce(max({column}), 0) FROM {table}"),
            [],
            |r| r.get(0),
        )?;
        // The newest rows may have been removed since, by a run of edits that became one.
        let last = last.max(number(conn, key)? as i64);
        set(conn, key, Some(&last.to_string()))?;
    }
    Ok(())
}

fn outbox(conn: &Connection, limit: usize) -> Result<Vec<Outgoing>> {
    let mut stmt = conn.prepare_cached(
        "SELECT seq, epoch, ct, signature FROM sync_outbox ORDER BY seq LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |row| {
        Ok(Outgoing {
            seq: row.get::<_, i64>(0)? as u64,
            epoch: row.get(1)?,
            ct: row.get(2)?,
            signature: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn applied(conn: &Connection) -> Result<Vec<(String, u64)>> {
    let mut stmt =
        conn.prepare_cached("SELECT device, applied FROM sync_devices WHERE applied > 0")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A waiting update without what it says of nodes erased for good, or `None` when it says nothing
/// of them. It keeps its number, so what follows it does not wait for ever. One this version
/// cannot read stays as it is.
fn without_erased(
    payload: &[u8],
    erased: &dyn Fn(&str) -> Result<bool>,
) -> Result<Option<Vec<u8>>> {
    let Ok(mut update) = Update::decode(payload) else {
        return Ok(None);
    };
    let mut found = false;
    for group in &mut update.groups {
        let mut ops = Vec::new();
        for op in std::mem::take(&mut group.ops) {
            let gone = match &op {
                Op::Field { field, .. } if field == PURGE => false,
                Op::Field { entity, id, .. } | Op::Member { entity, id, .. } => {
                    matches!(entity, Entity::Node | Entity::Link) && erased(id)?
                }
                Op::Body { node, .. } => erased(node)?,
            };
            found |= gone;
            if !gone {
                ops.push(op);
            }
        }
        group.ops = ops;
        if erased(&group.subject)? && group.detail != "{}" {
            group.detail = "{}".into();
            found = true;
        }
    }
    found.then(|| update.encode()).transpose()
}

/// Takes what waiting updates say of a node that was erased for good out of them.
pub(super) fn forget_waiting(conn: &Connection, id: &str) -> Result<()> {
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = conn.prepare_cached(
            // The bytes of one that is compressed do not say what it names.
            "SELECT rowid, payload FROM sync_inbox
             WHERE instr(payload, CAST(?1 AS BLOB)) > 0 OR substr(payload, 1, 1) = ?2",
        )?;
        let rows = stmt.query_map(params![id, [COMPRESSED]], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (row, payload) in rows {
        if let Some(clean) = without_erased(&payload, &|other| Ok(other == id))? {
            conn.execute(
                "UPDATE sync_inbox SET payload = ?2 WHERE rowid = ?1",
                params![row, clean],
            )?;
        }
    }
    Ok(())
}

impl Space {
    /// A value the sync engine keeps in the space.
    pub fn sync_value(&self, key: &str) -> Result<Option<String>> {
        get(&self.conn, &format!("engine.{key}"))
    }

    /// Keeps a value of the sync engine in the space, or removes it.
    pub fn set_sync_value(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        set(&self.conn, &format!("engine.{key}"), value)
    }

    /// The last number of this device a carrier took.
    pub fn sync_sent(&self) -> Result<u64> {
        let Some(device) = self.sync_device()? else {
            return Ok(0);
        };
        let applied = applied(&self.conn)?.into_iter();
        let here = applied.filter(|(d, _)| *d == device).map(|(_, seq)| seq);
        Ok(here.sum::<u64>().saturating_sub(self.sync_waiting()?.0))
    }

    /// The sealed updates no carrier has taken yet, oldest first.
    pub fn sync_outbox(&self, limit: usize) -> Result<Vec<Outgoing>> {
        outbox(&self.conn, limit)
    }

    /// The last update applied of each device, this one included.
    pub fn sync_applied(&self) -> Result<Vec<(String, u64)>> {
        applied(&self.conn)
    }

    /// How many updates wait to be sent, and how many of other devices wait for one that has
    /// not arrived.
    pub fn sync_waiting(&self) -> Result<(u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT (SELECT count(*) FROM sync_outbox), (SELECT count(*) FROM sync_inbox)",
            [],
            |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
        )?)
    }

    /// Whether this version can read every waiting update.
    pub fn sync_waiting_is_read(&self) -> Result<bool> {
        let mut stmt = self.conn.prepare("SELECT payload FROM sync_inbox")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if Update::decode(row.get_ref(0)?.as_blob().unwrap_or_default()).is_err() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// How many updates of each device wait for one that has not arrived.
    pub fn sync_waiting_of(&self) -> Result<Vec<(String, u64)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT device, count(*) FROM sync_inbox GROUP BY device")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The updates that wait whole.
    pub fn sync_waiting_each(&self) -> Result<Vec<(String, u64)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT device, seq FROM sync_inbox")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The last update of each device that waits, whole or some change of it.
    pub fn sync_waiting_last(&self) -> Result<Vec<(String, u64)>> {
        waiting_last(&self.conn)
    }

    /// Whether some notes have a document of when this space synced before, not used yet.
    pub fn sync_was_on(&self) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM sync_left)";
        Ok(self.conn.query_row(sql, [], |row| row.get(0))?)
    }

    /// How many updates of each device had a text that builds on changes that are not here.
    pub fn sync_held(&self) -> Result<Vec<(String, u64)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT signer, count(*) FROM sync_held GROUP BY signer")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a change kept apart is to be tried again, or was kept since before `gone`.
    pub fn sync_held_is_due(&self, gone: Timestamp) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM sync_held WHERE due = 1)
                       OR EXISTS (SELECT 1 FROM sync_held WHERE at < ?1)";
        Ok(self.conn.query_row(sql, [gone.0], |r| r.get(0))?)
    }

    /// Tries every change kept apart again: who may bring what changed.
    pub fn sync_try_held_again(&mut self) -> Result<()> {
        self.conn.execute("UPDATE sync_held SET due = 1", [])?;
        Ok(())
    }

    /// The blobs with a file here that no carrier is known to have.
    pub fn blobs_to_send(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT a.hash FROM attachments a
             WHERE a.hash NOT IN (SELECT hash FROM sync_blobs)
                 AND a.node_id NOT IN (SELECT node_id FROM sync_aside) ORDER BY a.hash",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for hash in rows {
            let hash = hash?;
            if self.blob_path(&hash)?.is_some() {
                out.push(hash);
            }
        }
        Ok(out)
    }

    /// Notes that the carrier `device` syncs through has a blob. When the space goes on as another
    /// device by now it may be with another carrier, so nothing is noted.
    pub fn blob_sent(&mut self, hash: &str, device: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sync_blobs (hash)
             SELECT ?1 WHERE EXISTS (SELECT 1 FROM sync_state WHERE key = ?2 AND value = ?3)",
            [hash, keys::DEVICE, device],
        )?;
        Ok(())
    }

    /// Forgets which blobs the carrier has, to look at each again: one put back from a backup may
    /// have lost some.
    pub fn forget_sent_blobs(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM sync_blobs", [])?;
        Ok(())
    }

    /// The attachments whose file is not on this device yet.
    pub fn missing_blobs(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT hash FROM attachments
                 WHERE node_id NOT IN (SELECT node_id FROM sync_aside) ORDER BY hash",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for hash in rows {
            let hash = hash?;
            if self.blob_path(&hash)?.is_none() {
                out.push(hash);
            }
        }
        Ok(out)
    }
}

impl Replica<'_> {
    /// A value the sync engine keeps in the space.
    pub fn value(&self, key: &str) -> Result<Option<String>> {
        get(&self.tx, &format!("engine.{key}"))
    }

    /// Keeps a value of the sync engine, or removes it.
    pub fn set_value(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        set(&self.tx, &format!("engine.{key}"), value)
    }

    /// The last update applied of each device, this one included.
    pub fn applied(&self) -> Result<Vec<(String, u64)>> {
        applied(&self.tx)
    }

    /// Takes back that a node was erased for good, when nobody else took it.
    pub fn take_back_purge(&mut self, node: &str) -> Result<()> {
        self.tx.execute(
            "DELETE FROM sync_fields WHERE entity = 'node' AND id = ?1 AND field = 'purged'",
            [node],
        )?;
        Ok(())
    }

    /// Asks for every update again. Applying one twice changes nothing.
    pub fn forget_applied(&mut self) -> Result<()> {
        self.tx.execute(
            "DELETE FROM sync_state WHERE substr(key, 1, length(?1)) = ?1",
            [keys::PROVEN],
        )?;
        self.tx.execute(
            "UPDATE sync_devices SET applied = 0 WHERE device <> ?1",
            [&self.device],
        )?;
        self.tx.execute("DELETE FROM sync_inbox", [])?;
        Ok(())
    }

    /// The last update applied of one device.
    pub fn applied_of(&self, device: &str) -> Result<u64> {
        Ok(self
            .tx
            .prepare_cached("SELECT applied FROM sync_devices WHERE device = ?1")?
            .query_row([device], |row| row.get::<_, i64>(0))
            .optional()?
            .unwrap_or(0) as u64)
    }

    /// Notes that everything of a device up to `seq` is applied.
    pub fn set_applied(&mut self, device: &str, seq: u64) -> Result<()> {
        let row = self.device_row(device)?;
        self.tx.execute(
            "UPDATE sync_devices SET applied = max(applied, ?2) WHERE id = ?1",
            params![row, seq as i64],
        )?;
        self.tx.execute(
            "DELETE FROM sync_inbox WHERE device = ?1 AND seq <= ?2",
            params![device, seq as i64],
        )?;
        Ok(())
    }

    /// Notes that a snapshot says it has everything of a device up to `seq`. Nothing proves it, so
    /// an update that comes after all is applied too.
    pub(super) fn cover(&mut self, device: &str, seq: u64) -> Result<()> {
        let had = self.applied_of(device)?;
        if seq <= had {
            return Ok(());
        }
        let key = format!("{}{device}", keys::PROVEN);
        if get(&self.tx, &key)?.is_none() {
            set(&self.tx, &key, Some(&had.to_string()))?;
        }
        let row = self.device_row(device)?;
        self.tx.execute(
            "UPDATE sync_devices SET applied = ?2 WHERE id = ?1",
            params![row, seq as i64],
        )?;
        Ok(())
    }

    /// The last update of a device that was applied itself: what comes later is not known only
    /// because a snapshot said so.
    pub fn proven_of(&self, device: &str) -> Result<u64> {
        let proven = get(&self.tx, &format!("{}{device}", keys::PROVEN))?;
        match proven.and_then(|seq| seq.parse().ok()) {
            Some(seq) => Ok(seq),
            None => self.applied_of(device),
        }
    }

    /// Notes that the update `seq` of a device was applied itself.
    pub fn prove(&mut self, device: &str, seq: u64) -> Result<()> {
        let applied = self.applied_of(device)?;
        let key = format!("{}{device}", keys::PROVEN);
        if seq >= applied {
            set(&self.tx, &key, None)?;
        } else if self.proven_of(device)? < seq {
            set(&self.tx, &key, Some(&seq.to_string()))?;
        }
        self.set_applied(device, seq)
    }

    /// Goes back to the first `seq` updates of a device: the carrier lost the rest, so nobody is
    /// told to wait for them.
    pub fn lower_applied(&mut self, device: &str, seq: u64) -> Result<()> {
        set(&self.tx, &format!("{}{device}", keys::PROVEN), None)?;
        self.tx.execute(
            "UPDATE sync_devices SET applied = min(applied, ?2) WHERE device = ?1",
            params![device, seq as i64],
        )?;
        Ok(())
    }

    /// Puts another document, or none, in the place of one of a node. The text of the node stays,
    /// and what the document does not have of it is captured as written here.
    pub fn replace_doc(
        &mut self,
        node: &str,
        clock: u64,
        device: &str,
        doc: Option<&[u8]>,
    ) -> Result<()> {
        let row = self.device_row(device)?;
        let place = "node_id = ?1 AND clock = ?2 AND device = ?3";
        match doc {
            Some(doc) => self.tx.execute(
                &format!("UPDATE sync_docs SET doc = ?4 WHERE {place}"),
                params![node, clock as i64, row, doc],
            )?,
            None => self.tx.execute(
                &format!("DELETE FROM sync_docs WHERE {place}"),
                params![node, clock as i64, row],
            )?,
        };
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_dirty (entity, id) VALUES ('node', ?1)",
            [node],
        )?;
        Ok(())
    }

    /// The document as it was before it got other names, and how far each peer went in the one with
    /// them: see [`keep_unnamed`](Self::keep_unnamed).
    pub fn unnamed(
        &self,
        node: &str,
        clock: u64,
        device: &str,
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let sql = "SELECT doc, ends FROM sync_unnamed
                   WHERE node_id = ?1 AND clock = ?2 AND device = ?3";
        let mut stmt = self.tx.prepare_cached(sql)?;
        let row = stmt.query_row(params![node, clock as i64, device], |r| {
            Ok((r.get(0)?, r.get(1)?))
        });
        Ok(row.optional()?)
    }

    /// Keeps a document as it was before it got other names, or forgets it.
    pub fn keep_unnamed(
        &mut self,
        node: &str,
        clock: u64,
        device: &str,
        kept: Option<(&[u8], &[u8])>,
    ) -> Result<()> {
        self.tx.execute(
            "DELETE FROM sync_unnamed WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
            params![node, clock as i64, device],
        )?;
        if let Some((doc, ends)) = kept {
            self.tx.execute(
                "INSERT INTO sync_unnamed (node_id, clock, device, ends, doc)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![node, clock as i64, device, ends, doc],
            )?;
        }
        Ok(())
    }

    /// Writes the text of a node again as its documents say.
    pub fn show_again(&mut self, node: &str, bodies: &mut dyn Bodies) -> Result<()> {
        let node = (Entity::Node, node.to_owned());
        self.materialise(&BTreeSet::from([node]), None, bodies)
    }

    /// Takes the next number for an update of this device.
    pub fn next_seq(&mut self) -> Result<u64> {
        let seq = number(&self.tx, keys::SEQ)? + 1;
        set(&self.tx, keys::SEQ, Some(&seq.to_string()))?;
        self.numbered = true;
        self.set_applied(&self.device.clone(), seq)?;
        Ok(seq)
    }

    /// Keeps a sealed update to send.
    pub fn queue(&mut self, update: &Outgoing) -> Result<()> {
        self.tx.execute(
            "INSERT INTO sync_outbox (seq, epoch, ct, signature) VALUES (?1, ?2, ?3, ?4)",
            params![update.seq as i64, update.epoch, update.ct, update.signature],
        )?;
        Ok(())
    }

    /// Forgets the updates up to `seq`: the carrier has them.
    pub fn sent(&mut self, seq: u64) -> Result<()> {
        self.tx
            .execute("DELETE FROM sync_outbox WHERE seq <= ?1", [seq as i64])?;
        Ok(())
    }

    /// The updates not sent yet, oldest first.
    pub fn outbox(&self) -> Result<Vec<Outgoing>> {
        outbox(&self.tx, usize::MAX >> 1)
    }

    /// The last update of this device a carrier has taken.
    pub fn last_sent(&self) -> Result<u64> {
        let waiting: i64 = self
            .tx
            .query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))?;
        Ok(self
            .applied_of(&self.device)?
            .saturating_sub(waiting as u64))
    }

    /// Goes on as a new device: another copy of the space may write as this one. `sent` is the
    /// last update of the old id that is in the space and in the carrier. The updates that were
    /// queued are dropped, for the caller to queue again: the changes `again`, by their number
    /// here, get their name from the new id, and the rest keep the one others know them by.
    pub fn become_device(&mut self, device: &str, sent: u64, again: &[i64]) -> Result<()> {
        if !super::is_device(device) {
            return Err(Error::Invalid(format!(
                "{device} is not the id of a device"
            )));
        }
        let old = std::mem::replace(&mut self.device, device.to_owned());
        self.tx.execute("DELETE FROM sync_outbox", [])?;
        self.tx.execute(
            "UPDATE sync_devices SET applied = ?2 WHERE device = ?1",
            params![old, sent as i64],
        )?;
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_changes (uid, change_id)
             SELECT ?1 || ':' || id, id FROM changes
             WHERE id <= ?2 AND id NOT IN (SELECT change_id FROM sync_changes)",
            params![old, number(&self.tx, keys::CHANGE)? as i64],
        )?;
        for change in again {
            self.tx.execute(
                "DELETE FROM sync_changes WHERE uid = ?1",
                [format!("{old}:{change}")],
            )?;
        }
        set(&self.tx, keys::DEVICE, Some(device))?;
        set(&self.tx, keys::SEQ, Some("0"))?;
        self.device_row(device)?;
        Ok(())
    }

    /// Keeps an update until the ones before it arrive.
    pub fn wait(&mut self, waiting: &Waiting) -> Result<()> {
        let clean = without_erased(&waiting.payload, &|id| is_purged(&self.tx, id))?;
        let payload = clean.as_ref().unwrap_or(&waiting.payload);
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_inbox (device, seq, payload) VALUES (?1, ?2, ?3)",
            params![waiting.device, waiting.seq as i64, payload],
        )?;
        Ok(())
    }

    /// The last update of each device that waits.
    pub fn waiting_last(&self) -> Result<Vec<(String, u64)>> {
        waiting_last(&self.tx)
    }

    /// Forgets the waiting updates of a device past `seq`, and the changes kept apart from them: the
    /// carrier lost them, and whoever has what they said says it again under other names.
    pub fn forget_waiting(&mut self, device: &str, seq: u64) -> Result<()> {
        self.tx.execute(
            "DELETE FROM sync_inbox WHERE device = ?1 AND seq > ?2",
            params![device, seq as i64],
        )?;
        self.tx.execute(
            "DELETE FROM sync_held WHERE signer = ?1 AND seq > ?2",
            params![device, seq as i64],
        )?;
        Ok(())
    }

    /// Keeps apart a change of a text that builds on others that are not here.
    pub(super) fn hold(&mut self, signer: &str, op: &Op, devices: &[String]) -> Result<()> {
        if let Op::Body {
            node,
            clock,
            device,
            edited,
            data,
        } = op
            && let Some(device) = devices.get(*device as usize)
        {
            self.tx
                .prepare_cached(
                    "INSERT INTO sync_held (signer, node_id, clock, device, edited, data, at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?
                .execute(params![
                    signer,
                    node,
                    *clock as i64,
                    device,
                    *edited as i64,
                    data,
                    Timestamp::now().0
                ])?;
        }
        Ok(())
    }

    /// Notes the number of the update that the last changes kept apart came in.
    pub fn note_held(&mut self, signer: &str, seq: u64) -> Result<()> {
        self.tx
            .prepare_cached("UPDATE sync_held SET seq = ?2 WHERE signer = ?1 AND seq = 0")?
            .execute(params![signer, seq as i64])?;
        Ok(())
    }

    /// The next change kept apart to try again: its number, the device that sent it and the change,
    /// as an update of its own. The ones of a device in a document go in order: they build on it.
    pub fn held(&self) -> Result<Option<(i64, String, Update)>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT n, signer, node_id, clock, device, edited, data FROM sync_held
             WHERE due = 1 ORDER BY n LIMIT 1",
        )?;
        let next = stmt.query_row([], |r| {
            let op = Op::Body {
                node: r.get(2)?,
                clock: r.get::<_, i64>(3)? as u64,
                device: 0,
                edited: r.get::<_, i64>(5)? as u64,
                data: r.get(6)?,
            };
            let mut update = Update {
                devices: vec![r.get(4)?],
                ..Update::default()
            };
            update.groups.push(Group {
                uid: String::new(),
                at: 0,
                by: Who::knode(),
                action: String::new(),
                subject: String::new(),
                undoes: String::new(),
                detail: String::new(),
                ops: vec![op],
            });
            Ok((r.get(0)?, r.get(1)?, update))
        });
        Ok(next.optional()?)
    }

    /// Notes that a change kept apart still waits, and with it the ones of the same device in the
    /// same document, which build on it.
    pub fn keep_held(&mut self, held: i64) -> Result<()> {
        self.tx
            .prepare_cached(
                "UPDATE sync_held SET due = 0
                 WHERE node_id = (SELECT node_id FROM sync_held WHERE n = ?1)
                     AND (signer, clock, device)
                         = (SELECT signer, clock, device FROM sync_held WHERE n = ?1)",
            )?
            .execute([held])?;
        Ok(())
    }

    /// Forgets a change that was kept apart.
    pub fn let_go(&mut self, held: i64) -> Result<()> {
        self.tx
            .prepare_cached("DELETE FROM sync_held WHERE n = ?1")?
            .execute([held])?;
        Ok(())
    }

    /// Forgets the changes kept apart since before some moment.
    pub fn let_go_before(&mut self, at: Timestamp) -> Result<()> {
        self.tx
            .execute("DELETE FROM sync_held WHERE at < ?1", [at.0])?;
        Ok(())
    }

    /// The first waiting update of each device.
    pub fn waiting(&self) -> Result<Vec<Waiting>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT device, seq, payload FROM sync_inbox i
             WHERE seq = (SELECT min(seq) FROM sync_inbox WHERE device = i.device)
             ORDER BY device",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Waiting {
                device: row.get(0)?,
                seq: row.get::<_, i64>(1)? as u64,
                payload: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn waiting_last(conn: &Connection) -> Result<Vec<(String, u64)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT device, max(seq) FROM (
             SELECT device, seq FROM sync_inbox UNION ALL SELECT signer, seq FROM sync_held
         ) GROUP BY device",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

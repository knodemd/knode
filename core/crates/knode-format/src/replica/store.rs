//! The small tables of sync: values, sealed updates to send and updates that wait.

use rusqlite::{Connection, OptionalExtension, params};

use super::{Replica, keys};
use crate::{NodeId, Result, Space};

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

impl Space {
    /// A value the sync engine keeps in the space.
    pub fn sync_value(&self, key: &str) -> Result<Option<String>> {
        get(&self.conn, &format!("engine.{key}"))
    }

    /// Keeps a value of the sync engine in the space, or removes it.
    pub fn set_sync_value(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        set(&self.conn, &format!("engine.{key}"), value)
    }

    /// The sealed updates no carrier has taken yet, oldest first.
    pub fn sync_outbox(&self, limit: usize) -> Result<Vec<Outgoing>> {
        let mut stmt = self.conn.prepare_cached(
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

    /// How many updates wait to be sent, and how many of other devices wait for one that has
    /// not arrived.
    pub fn sync_waiting(&self) -> Result<(u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT (SELECT count(*) FROM sync_outbox), (SELECT count(*) FROM sync_inbox)",
            [],
            |row| Ok((row.get::<_, i64>(0)? as u64, row.get::<_, i64>(1)? as u64)),
        )?)
    }

    /// The blobs with a file here that no carrier is known to have.
    pub fn blobs_to_send(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT a.hash FROM attachments a
             WHERE a.hash NOT IN (SELECT hash FROM sync_blobs) ORDER BY a.hash",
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

    /// Notes that the carrier has a blob.
    pub fn blob_sent(&mut self, hash: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO sync_blobs (hash) VALUES (?1)",
            [hash],
        )?;
        Ok(())
    }

    /// The attachments whose file is not on this device yet.
    pub fn missing_blobs(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT DISTINCT hash FROM attachments ORDER BY hash")?;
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
        let mut stmt = self
            .tx
            .prepare_cached("SELECT device, applied FROM sync_devices WHERE applied > 0")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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

    /// Takes the next number for an update of this device.
    pub fn next_seq(&mut self) -> Result<u64> {
        let seq = number(&self.tx, keys::SEQ)? + 1;
        set(&self.tx, keys::SEQ, Some(&seq.to_string()))?;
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

    /// Every update not sent yet, taken out of the queue.
    pub fn take_outbox(&mut self) -> Result<Vec<Outgoing>> {
        let out = {
            let mut stmt = self
                .tx
                .prepare("SELECT seq, epoch, ct, signature FROM sync_outbox ORDER BY seq")?;
            let rows = stmt.query_map([], |row| {
                Ok(Outgoing {
                    seq: row.get::<_, i64>(0)? as u64,
                    epoch: row.get(1)?,
                    ct: row.get(2)?,
                    signature: row.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        self.tx.execute("DELETE FROM sync_outbox", [])?;
        Ok(out)
    }

    /// Goes on as a new device: someone else wrote as this one, as happens when the space was
    /// put back from an old copy. `written` is the last update of the old id in the space.
    pub fn become_device(&mut self, device: &str, written: u64) -> Result<()> {
        let device = NodeId::parse(device)?.to_string();
        let old = self.device.clone();
        self.tx.execute(
            "UPDATE sync_devices SET applied = ?2 WHERE device = ?1",
            params![old, written as i64],
        )?;
        let mut former = get(&self.tx, keys::FORMER)?.unwrap_or_default();
        former.push_str(&old);
        former.push(' ');
        set(&self.tx, keys::FORMER, Some(&former))?;
        set(&self.tx, keys::DEVICE, Some(&device))?;
        set(&self.tx, keys::SEQ, Some("0"))?;
        self.me = self.device_row(&device)?;
        self.device = device;
        Ok(())
    }

    /// Keeps an update until the ones before it arrive.
    pub fn wait(&mut self, waiting: &Waiting) -> Result<()> {
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_inbox (device, seq, payload) VALUES (?1, ?2, ?3)",
            params![waiting.device, waiting.seq as i64, waiting.payload],
        )?;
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

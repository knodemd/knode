//! What a space remembers of its notes from when it stopped syncing until it does again: what this
//! device had written in each one, so a note someone erases meanwhile, without having seen that,
//! does not take it along, and one nobody touched goes.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Bodies, Entity, Kept, Replica, keys, store};
use crate::Result;

/// How the text of a note was when sync stopped.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Left {
    /// The hash of the text. Empty when it had something sync had not taken yet.
    text: String,
    /// Up to where this device had written in it.
    own: Vec<String>,
    /// For a note that was deleted when sync started again: its last version in the history. What
    /// others have of it may bring it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<i64>,
}

/// A note as this device has it, or had it before it was deleted.
struct Here {
    title: String,
    body: String,
    by: i64,
}

fn hash_of(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn key_of(id: &str) -> String {
    format!("{}{id}", keys::LEFT)
}

fn read(conn: &Connection, id: &str) -> Result<Option<Left>> {
    let text = store::get(conn, &key_of(id))?;
    Ok(text.map(|text| serde_json::from_str(&text).unwrap_or_default()))
}

fn write(conn: &Connection, id: &str, left: &Left) -> Result<()> {
    let text = serde_json::to_string(left).unwrap_or_default();
    store::set(conn, &key_of(id), Some(&text))
}

/// The last version of a note, also of a deleted one, or that version of its history.
fn here(conn: &Connection, id: &str, version: Option<i64>) -> Result<Option<Here>> {
    let read = |r: &rusqlite::Row<'_>| {
        Ok(Here {
            title: r.get(0)?,
            body: r.get(1)?,
            by: r.get(2)?,
        })
    };
    let now = conn
        .prepare_cached("SELECT title, body, updated_by FROM nodes WHERE id = ?1 AND ?2 IS NULL")?
        .query_row(params![id, version], read)
        .optional()?;
    if now.is_some() {
        return Ok(now);
    }
    Ok(conn
        .prepare_cached(
            "SELECT title, body, changed_by FROM history
             WHERE node_id = ?1 AND (?2 IS NULL OR seq = ?2) ORDER BY seq DESC LIMIT 1",
        )?
        .query_row(params![id, version], read)
        .optional()?)
}

/// Notes what this device had written in each note, before sync forgets it. With `again`, also
/// which ones it deleted: sync starts again at once, and they are not to come back.
pub(super) fn note_all(conn: &Connection, again: bool) -> Result<()> {
    let ids: Vec<String> = {
        // One still waiting for its turn is as it was when sync stopped before.
        let mut stmt = conn.prepare(
            "SELECT DISTINCT node_id FROM history h
             WHERE NOT EXISTS (SELECT 1 FROM sync_base b
                               WHERE b.entity = 'node' AND b.id = h.node_id)",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in ids {
        let dirty = conn
            .prepare_cached("SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = ?1")?
            .exists([&id])?;
        let own: Vec<String> = {
            let mut stmt = conn.prepare_cached(
                "SELECT own FROM sync_docs WHERE node_id = ?1 AND own IS NOT NULL
                 ORDER BY edited DESC",
            )?;
            let rows = stmt.query_map([&id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let known = conn
            .prepare_cached("SELECT 1 FROM sync_docs WHERE node_id = ?1")?
            .exists([&id])?;
        if !known && !dirty && read(conn, &id)?.is_some() {
            // Deleted before sync began here, and nothing came of it since.
            continue;
        }
        let text = match here(conn, &id, None)? {
            Some(here) if known && !dirty => hash_of(&here.body),
            _ => String::new(),
        };
        let left = Left {
            text,
            own,
            version: None,
        };
        write(conn, &id, &left)?;
    }
    if again {
        conn.execute(
            "INSERT OR REPLACE INTO sync_state (key, value)
             SELECT ?1 || h.node_id, max(h.changed_at) FROM history h
             WHERE h.op = 'delete'
                 AND EXISTS (SELECT 1 FROM sync_fields f
                             WHERE f.entity = 'node' AND f.id = h.node_id
                                 AND f.field <> 'purged')
                 AND NOT EXISTS (SELECT 1 FROM nodes n WHERE n.id = h.node_id)
             GROUP BY h.node_id",
            [keys::GONE],
        )?;
    }
    Ok(())
}

/// Before sync starts: notes what this device has of the notes deleted in it.
pub(super) fn note_deleted(conn: &Connection) -> Result<()> {
    let deleted: Vec<(String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT h.node_id, max(h.seq) FROM history h
             WHERE NOT EXISTS (SELECT 1 FROM nodes n WHERE n.id = h.node_id)
                 AND NOT EXISTS (SELECT 1 FROM sync_fields f WHERE f.entity = 'node'
                                 AND f.id = h.node_id AND f.field = 'purged')
             GROUP BY h.node_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, version) in deleted {
        let mut left = read(conn, &id)?.unwrap_or_default();
        left.version = Some(version);
        write(conn, &id, &left)?;
    }
    Ok(())
}

impl Replica<'_> {
    /// Whether whoever erased a note had not seen something this device has in it from when it
    /// did not sync. When it cannot be known, it had not.
    fn left_unseen(
        &self,
        id: &str,
        body: &str,
        seen: &[&str],
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let left = read(&self.tx, id)?.unwrap_or_default();
        if left.text == hash_of(body) {
            let mut saw = |last: &String| seen.iter().any(|seen| bodies.has_seen(seen, last));
            return Ok(!left.own.iter().all(&mut saw));
        }
        let start = bodies.start(&start_of(id, body), body)?;
        let mut same = vec![start];
        for doc in self.docs_of(id)? {
            if bodies.text(&doc)? == body {
                same.push(doc);
            }
        }
        for doc in same {
            let last = bodies.last(&doc)?;
            if seen.iter().any(|seen| bodies.has_seen(seen, &last)) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn docs_of(&self, id: &str) -> Result<Vec<Vec<u8>>> {
        let sql = "SELECT doc FROM sync_docs WHERE node_id = ?1";
        let mut stmt = self.tx.prepare_cached(sql)?;
        let rows = stmt.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Compares what a purge saw with what this device has of a note from when it did not sync.
    /// For one whose turn has not come, notes the answer: it may still be edited until then.
    /// Returns whether that was all there was to see to.
    pub(super) fn meet_purge(
        &mut self,
        id: &str,
        seen: &[&str],
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let base = self.in_base(Entity::Node, id)?;
        if !base && read(&self.tx, id)?.is_none() {
            return Ok(false);
        }
        let version = read(&self.tx, id)?.and_then(|left| left.version);
        let Some(here) = here(&self.tx, id, version)? else {
            return Ok(false);
        };
        let unseen = self.left_unseen(id, &here.body, seen, bodies)?;
        if base {
            let text = if unseen {
                String::new()
            } else {
                hash_of(&here.body)
            };
            write(
                &self.tx,
                id,
                &Left {
                    text,
                    ..Left::default()
                },
            )?;
            return Ok(true);
        }
        self.forget_left(id)?;
        if unseen {
            self.keep(here);
        }
        Ok(unseen)
    }

    /// Keeps the text of a note that is about to go because someone erased it, when they had not
    /// seen it.
    pub(super) fn keep_left(&mut self, id: &str) -> Result<()> {
        let left = read(&self.tx, id)?.unwrap_or_default();
        self.forget_left(id)?;
        match here(&self.tx, id, None)? {
            Some(here) if left.text != hash_of(&here.body) => self.keep(here),
            _ => {}
        }
        Ok(())
    }

    fn keep(&mut self, here: Here) {
        self.kept.push(Kept {
            title: here.title,
            body: here.body,
            by: here.by,
        });
    }

    /// Once the text of a note is in a document: what this device wrote in it goes on being its
    /// own there.
    pub(super) fn own_left(
        &mut self,
        id: &str,
        body: &str,
        (clock, device): (u64, &str),
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        let left = read(&self.tx, id)?.unwrap_or_default();
        self.forget_left(id)?;
        let own = if left.text == hash_of(body) {
            left.own.into_iter().next()
        } else {
            match self.doc_of(id, clock, device)? {
                Some(doc) => Some(bodies.last(&doc)?),
                None => None,
            }
        };
        let row = self.device_row(device)?;
        self.tx.execute(
            "UPDATE sync_docs SET own = coalesce(own, ?4)
             WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
            params![id, clock as i64, row, own],
        )?;
        Ok(())
    }

    pub(super) fn forget_left(&self, id: &str) -> Result<()> {
        store::set(&self.tx, &key_of(id), None)
    }

    /// When this device deleted a note, if sync started again since and it has not been said.
    pub(super) fn take_gone(&self, id: &str) -> Result<Option<i64>> {
        let key = format!("{}{id}", keys::GONE);
        let at = store::get(&self.tx, &key)?;
        store::set(&self.tx, &key, None)?;
        Ok(at.and_then(|at| at.parse().ok()))
    }
}

/// What the document of a text from before sync is made from: the same text of the same note is
/// the same document on every device.
pub(super) fn start_of(id: &str, body: &str) -> String {
    format!("{id}\n{body}")
}

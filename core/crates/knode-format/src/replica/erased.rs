//! Notes erased for good on one device, seen from the others.
//!
//! On the device where a person erases a note it goes at once. To the rest a purge says that the
//! node is over, and nothing about what they had: each moves its own copy, whole, to Recently
//! Deleted. That copy is a deleted note with an id of its own that only this device knows, so it is
//! read, restored and erased as any other, and it never travels: restored, it is a new note.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::state::{PURGE, forget_state};
use super::wire::{Held, LAST_CLOCK};
use super::{Bodies, Entity, Replica, Who, account_of, keys, store};
use crate::discard::Waited;
use crate::space::{
    DELETED_PROPERTIES, Write, add_change_with_detail, delete_in, new_id, provenance_id, read_node,
};
use crate::{NodeId, Provenance, Result, Timestamp, actions};

/// Whether a deleted node is the copy of one that was erased for good on another device.
pub(crate) fn is_copy(conn: &Connection, id: &NodeId) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM sync_aside WHERE node_id = ?1")?
        .exists([id.to_string()])?)
}

/// Whether the file may still have content deleted before deletions were written over.
pub(crate) fn has_residue(conn: &Connection) -> Result<bool> {
    Ok(store::get(conn, keys::RESIDUE)?.is_some())
}

/// Whether something was erased for good and what is left of it could not be cleared then.
pub(crate) fn residue_waits(conn: &Connection) -> Result<bool> {
    let residue = store::get(conn, keys::RESIDUE)?;
    Ok(matches!(residue.as_deref(), Some("erased" | "journal")))
}

/// Whether the file itself is clean and only the journal may have old content.
pub(crate) fn only_journal_waits(conn: &Connection) -> Result<bool> {
    Ok(store::get(conn, keys::RESIDUE)?.as_deref() == Some("journal"))
}

/// Notes what, after an erasure, may still have old content: the file, or only its journal.
pub(crate) fn note_residue(conn: &Connection, file: bool, journal: bool) -> Result<()> {
    let left = match (file, journal) {
        (true, _) => Some("erased"),
        (false, true) => Some("journal"),
        (false, false) => None,
    };
    store::set(conn, keys::RESIDUE, left)
}

/// Counts the days of the copies, as those of a discarded file, and returns the ones whose days are
/// over.
pub(crate) fn copies_over(conn: &Connection, now: Timestamp) -> Result<Vec<NodeId>> {
    let copies: Vec<(String, Waited)> = {
        let mut stmt = conn.prepare(
            "SELECT node_id, waited, counted FROM sync_aside
             WHERE node_id NOT IN (SELECT id FROM nodes)",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                Waited {
                    waited: r.get(1)?,
                    counted: r.get(2)?,
                },
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::new();
    for (id, mut time) in copies {
        if time.count(now.0) {
            conn.execute(
                "UPDATE sync_aside SET waited = ?2, counted = ?3 WHERE node_id = ?1",
                params![id, time.waited, time.counted],
            )?;
        }
        if time.is_over() {
            out.push(NodeId::parse(&id)?);
        }
    }
    Ok(out)
}

/// Erases a copy. It is of this device alone, so also who may only read the space can. Returns the
/// blobs to remove.
pub(crate) fn erase_copy(tx: &Transaction<'_>, id: &NodeId) -> Result<Vec<String>> {
    store::set(tx, keys::APPLYING, Some("1"))?;
    let blobs = crate::history::purge_in(tx, id, None)?;
    store::set(tx, keys::APPLYING, None)?;
    Ok(blobs)
}

/// Whether a view is the canvas of a copy.
pub(super) fn is_of_copy(conn: &Connection, view: &str) -> Result<bool> {
    let sql = "SELECT 1 FROM views v JOIN sync_aside a ON a.node_id = v.node_id WHERE v.id = ?1";
    Ok(conn.prepare_cached(sql)?.exists([view])?)
}

/// Notes that a deleted node is back. A copy is from now on a note like any other, and so is its
/// canvas.
pub(crate) fn restored(conn: &Connection, id: &NodeId) -> Result<()> {
    let id = id.to_string();
    let was = conn.execute("DELETE FROM sync_aside WHERE node_id = ?1", [&id])? > 0;
    if was && store::get(conn, keys::DEVICE)?.is_some() {
        conn.execute(
            "INSERT OR IGNORE INTO sync_dirty (entity, id)
             SELECT 'view', id FROM views WHERE node_id = ?1",
            [&id],
        )?;
    }
    Ok(())
}

/// Forgets everything sync keeps of a node its person erases here.
pub(crate) fn forget_erased(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM sync_aside WHERE node_id = ?1", [id])?;
    for entity in [Entity::Node, Entity::Link] {
        let key = format!("{}{}:{id}", keys::LEFT_OUT, entity.as_str());
        store::set(conn, &key, None)?;
    }
    forget_state(conn, id)
}

/// Notes for the other devices that a node is over, while the space syncs or stops only to start
/// again. It is a fact from now on, whatever happens to sync before it is sent.
pub(crate) fn note_purge(
    conn: &Connection,
    id: &NodeId,
    now: Timestamp,
    by: &Provenance,
) -> Result<()> {
    let device = match store::get(conn, keys::DEVICE)? {
        Some(device) => Some(device),
        None => store::get(conn, keys::WAS)?,
    };
    let Some(device) = device else { return Ok(()) };
    let clock = (store::number(conn, keys::CLOCK)? + 1)
        .max((now.0.max(0) as u64) << 16)
        .min(LAST_CLOCK);
    store::set(conn, keys::CLOCK, Some(&clock.to_string()))?;
    conn.execute(
        "INSERT OR IGNORE INTO sync_devices (device) VALUES (?1)",
        [&device],
    )?;
    let value = Held {
        v: true.into(),
        at: now.0,
        by: Who::of(by),
    };
    conn.execute(
        "INSERT OR IGNORE INTO sync_fields (entity, id, field, value, clock, device)
         SELECT 'node', ?1, ?2, ?3, ?4, id FROM sync_devices WHERE device = ?5",
        params![id.to_string(), PURGE, value.text(), clock as i64, device],
    )?;
    if store::get(conn, keys::DEVICE)?.is_some() {
        // One that was deleted already leaves nothing else to note.
        conn.execute(
            "INSERT OR IGNORE INTO sync_dirty (entity, id) VALUES ('node', ?1)",
            [id.to_string()],
        )?;
    }
    Ok(())
}

impl Replica<'_> {
    /// Whether this device has, or had, anything of a node.
    pub fn knows(&self, id: &str) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM nodes WHERE id = ?1)
                       OR EXISTS (SELECT 1 FROM history WHERE node_id = ?1)
                       OR EXISTS (SELECT 1 FROM sync_docs WHERE node_id = ?1)
                       OR EXISTS (SELECT 1 FROM sync_left WHERE node_id = ?1)";
        Ok(self.tx.prepare_cached(sql)?.query_row([id], |r| r.get(0))?)
    }

    /// A node was erased for good on another device: moves what this one has of it to Recently
    /// Deleted, before the state forgets it. It is the only thing that takes content away because
    /// of others, and it erases nothing. The text as it was on screen goes with its history, its
    /// files and its canvas; the text of each other document of the note, in a note of its own.
    pub(super) fn set_aside(&mut self, id: &str, by: &Who, bodies: &mut dyn Bodies) -> Result<()> {
        let node = NodeId::parse(id)?;
        let (now, prov) = (Timestamp::now(), provenance_id(&self.tx, &by.provenance())?);
        let mut texts = BTreeSet::new();
        for table in ["sync_docs", "sync_left"] {
            let sql = format!("SELECT doc FROM {table} WHERE node_id = ?1");
            let docs: Vec<Vec<u8>> = {
                let mut stmt = self.tx.prepare(&sql)?;
                let rows = stmt.query_map([id], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for doc in docs {
                texts.insert(bodies.text(&doc)?);
            }
        }
        let mine = self.wrote_here(id)?;
        if let Some(found) = read_node(&self.tx, &node)? {
            let change = self.deletion(id, now, prov)?;
            delete_in(&self.tx, &node, &found.title, &Write { prov, now, change })?;
        }
        let last: Option<(i64, String)> = self
            .tx
            .query_row(
                "SELECT seq, body FROM history WHERE node_id = ?1 ORDER BY seq DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let mut unseen = mine;
        if let Some((_, body)) = &last {
            texts.remove(body);
        }
        for text in texts.iter().filter(|text| !text.is_empty()) {
            let copy = new_id().to_string();
            let change = self.deletion(&copy, now, prov)?;
            let title = self.title_of(id)?;
            self.tx.execute(
                "INSERT INTO history (node_id, op, changed_at, changed_by, kind, title, body,
                                      change_id)
                 VALUES (?1, 'delete', ?2, ?3, ?4, ?5, ?6, ?7)",
                params![copy, now.0, prov, crate::kinds::NOTE, title, text, change],
            )?;
            // The person is told once, of the note itself when there is one.
            self.note_copy(&copy, now, last.is_none() && std::mem::take(&mut unseen))?;
        }
        if last.is_some() {
            let copy = new_id().to_string();
            self.rename_deleted(id, &copy)?;
            self.note_copy(&copy, now, mine)?;
        } else {
            // Its canvas comes even when the node was deleted before this device ever saw it.
            crate::views::purge_node_views(&self.tx, &node)?;
        }
        self.leave_base(Entity::Node, id)?;
        self.purged_nodes.push(node);
        Ok(())
    }

    fn note_copy(&self, copy: &str, now: Timestamp, unseen: bool) -> Result<()> {
        self.tx.execute(
            "INSERT INTO sync_aside (node_id, at, unseen, waited, counted)
             VALUES (?1, ?2, ?3, 0, ?2)",
            params![copy, now.0, unseen],
        )?;
        Ok(())
    }

    fn deletion(&self, id: &str, now: Timestamp, prov: i64) -> Result<crate::ChangeId> {
        add_change_with_detail(&self.tx, now, prov, actions::NODE_DELETE, id, None, "{}")
    }

    fn title_of(&self, id: &str) -> Result<String> {
        let state = super::state::in_state(&self.tx, Entity::Node, id)?.text("title");
        if let Some(title) = state {
            return Ok(title);
        }
        let sql = "SELECT title FROM history WHERE node_id = ?1 ORDER BY seq DESC LIMIT 1";
        let last: Option<String> = self.tx.query_row(sql, [id], |r| r.get(0)).optional()?;
        Ok(last.unwrap_or_else(|| "Untitled".into()))
    }

    /// Whether the person of this device wrote any version of a node, here or on another of theirs.
    fn wrote_here(&self, id: &str) -> Result<bool> {
        let sql =
            "SELECT s.uid FROM history h LEFT JOIN sync_changes s ON s.change_id = h.change_id
                   WHERE h.node_id = ?1 AND h.op <> 'delete'";
        let mut stmt = self.tx.prepare_cached(sql)?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            match row.get::<_, Option<String>>(0)? {
                Some(uid) if account_of(&uid) != self.account() => {}
                _ => return Ok(true),
            }
        }
        Ok(false)
    }

    /// Gives a deleted node, with all that is kept of it, another id.
    fn rename_deleted(&self, id: &str, copy: &str) -> Result<()> {
        let from = params![id, copy];
        for sql in [
            "UPDATE history SET node_id = ?2 WHERE node_id = ?1",
            "UPDATE link_history SET source_id = ?2 WHERE source_id = ?1",
            "UPDATE link_history SET target_id = ?2 WHERE target_id = ?1",
            "UPDATE changes SET subject = ?2 WHERE subject = ?1",
            "UPDATE attachments SET node_id = ?2 WHERE node_id = ?1",
            // If they are restored, whoever carries the space may have dropped them by then.
            "DELETE FROM sync_blobs WHERE ?1 <> ?2
                 AND hash IN (SELECT hash FROM attachments WHERE node_id = ?2)",
        ] {
            self.tx.prepare_cached(sql)?.execute(from)?;
        }
        crate::discard::rename(&self.tx, id, copy)?;
        crate::views::set_aside(&self.tx, id, copy)?;
        // The properties it had are in the change that deleted it, under its id.
        self.tx.execute(
            "UPDATE changes SET detail = replace(detail, '\"' || ?1 || '\"', '\"' || ?2 || '\"')
             WHERE id IN (SELECT change_id FROM history WHERE node_id = ?2 AND op = 'delete')
                 AND CASE WHEN json_valid(detail)
                     THEN json_extract(detail, '$.' || ?3) END IS NOT NULL",
            params![id, copy, DELETED_PROPERTIES],
        )?;
        Ok(())
    }
}

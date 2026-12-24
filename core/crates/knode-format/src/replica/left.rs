//! What a purge must have seen before a text of this device goes with it.
//!
//! Each text this device wrote in a note has with it what proves that someone saw it: a version of
//! a document. Those of the documents here are in `sync_docs`. The rest are texts from before sync
//! began, or from when it stopped: the one on screen stays in the note, with a hash that says
//! whether it is still the same, and the others in `sync_texts`. What nothing proves was not seen.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Bodies, Entity, Kept, Replica, Who, keys, store};
use crate::Result;
use crate::space::provenance_id;

/// A version of a document, which its clock and the device that started it name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct At(pub u64, pub String, pub String);

/// How the text of a note was when sync stopped.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Left {
    /// The hash of the title and the text. Empty when it had something sync had not taken yet.
    text: String,
    /// What proves that someone saw what this device had written in it: nothing when it had not.
    own: Vec<At>,
}

/// A text this device has of a note.
struct Text {
    title: String,
    body: String,
    by: i64,
    own: Vec<At>,
}

fn hash_of(title: &str, body: &str) -> String {
    let hash = Sha256::digest(format!("{title}\n{body}").as_bytes());
    hash[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn key_of(id: &str) -> String {
    format!("{}{id}", keys::LEFT)
}

fn list(own: &[At]) -> String {
    serde_json::to_string(own).unwrap_or_default()
}

fn write(conn: &Connection, id: &str, left: &Left) -> Result<()> {
    let text = serde_json::to_string(left).unwrap_or_default();
    store::set(conn, &key_of(id), Some(&text))
}

/// The last text of a note, also of a deleted one, with what is known of it since sync stopped.
/// `None` when nothing in it is of this device.
fn left_text(conn: &Connection, id: &str) -> Result<Option<Text>> {
    let read = |r: &rusqlite::Row<'_>| {
        Ok(Text {
            title: r.get(0)?,
            body: r.get(1)?,
            by: r.get(2)?,
            own: Vec::new(),
        })
    };
    let now = conn
        .prepare_cached("SELECT title, body, updated_by FROM nodes WHERE id = ?1")?
        .query_row([id], read)
        .optional()?;
    let now = match now {
        Some(now) => Some(now),
        None => conn
            .prepare_cached(
                "SELECT title, body, changed_by FROM history
                 WHERE node_id = ?1 ORDER BY seq DESC LIMIT 1",
            )?
            .query_row([id], read)
            .optional()?,
    };
    let Some(mut now) = now else { return Ok(None) };
    let left = store::get(conn, &key_of(id))?;
    let left: Left = left
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if left.text == hash_of(&now.title, &now.body) {
        if left.own.is_empty() {
            return Ok(None);
        }
        now.own = left.own;
    }
    Ok(Some(now))
}

fn insert(conn: &Connection, id: &str, text: &Text) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO sync_texts (node_id, title, body, by, own) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![id, text.title, text.body, text.by, list(&text.own)])?;
    Ok(())
}

/// Keeps the last text of a deleted note apart, as others may bring the note back with another.
fn set_apart(conn: &Connection, id: &str) -> Result<()> {
    if let Some(text) = left_text(conn, id)? {
        insert(conn, id, &text)?;
    }
    store::set(conn, &key_of(id), None)
}

/// Notes that nothing in the text a note has now is of this device, or is still to be seen to.
fn nothing_left(conn: &Connection, id: &str) -> Result<()> {
    store::set(conn, &key_of(id), None)?;
    if let Some(now) = left_text(conn, id)? {
        let text = hash_of(&now.title, &now.body);
        let own = Vec::new();
        write(conn, id, &Left { text, own })?;
    }
    Ok(())
}

/// Who wrote last on this device in a note: changes that came from others have the number they
/// have there.
fn author_here(conn: &Transaction<'_>, id: &str) -> Result<i64> {
    let by: Option<i64> = conn
        .prepare_cached(
            "SELECT h.changed_by FROM history h
             LEFT JOIN sync_changes s ON s.change_id = h.change_id
             WHERE h.node_id = ?1 AND (s.uid IS NULL OR s.uid LIKE '%:' || h.change_id)
             ORDER BY h.seq DESC LIMIT 1",
        )?
        .query_row([id], |r| r.get(0))
        .optional()?;
    match by {
        Some(by) => Ok(by),
        None => provenance_id(conn, &Who::knode().provenance()),
    }
}

/// Forgets everything sync keeps of a note that was erased, but that it was.
pub(crate) fn forget_erased(conn: &Connection, id: &str) -> Result<()> {
    conn.prepare_cached("DELETE FROM sync_texts WHERE node_id = ?1")?
        .execute([id])?;
    if store::get(conn, keys::DEVICE)?.is_none() {
        // While the space syncs, the purge still has to say what was seen: merging it removes this.
        conn.execute("DELETE FROM sync_shown WHERE node_id = ?1", [id])?;
    }
    for key in [
        keys::LEFT.to_owned(),
        keys::GONE.to_owned(),
        keys::KEPT.to_owned(),
        format!("{}{}:", keys::LEFT_OUT, Entity::Node.as_str()),
        format!("{}{}:", keys::LEFT_OUT, Entity::Link.as_str()),
    ] {
        store::set(conn, &format!("{key}{id}"), None)?;
    }
    Ok(())
}

/// Notes what this device had written in each note, before sync forgets it. With `again`, also
/// what the deletions here had seen: sync starts again at once, and those notes are not to come
/// back.
pub(super) fn note_all(conn: &Transaction<'_>, again: bool) -> Result<()> {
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
        let alive = conn
            .prepare_cached("SELECT 1 FROM nodes WHERE id = ?1")?
            .exists([&id])?;
        // The first one is the text of the note.
        let docs: Vec<(i64, i64, Option<String>)> = {
            let mut stmt = conn.prepare_cached(
                "SELECT s.clock, s.device, s.own FROM sync_docs s
                 JOIN sync_devices d ON d.id = s.device WHERE s.node_id = ?1
                 ORDER BY s.edited DESC, s.clock DESC, d.device DESC",
            )?;
            let rows = stmt.query_map([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut on_screen = Vec::new();
        for (at, (clock, device, own)) in docs.iter().enumerate() {
            let Some(own) = own else { continue };
            if alive && at == 0 {
                on_screen = serde_json::from_str(own).unwrap_or_default();
                continue;
            }
            conn.prepare_cached(
                "INSERT INTO sync_texts (node_id, title, doc, by, own)
                 SELECT ?1, coalesce((SELECT title FROM nodes WHERE id = ?1),
                                     (SELECT title FROM history WHERE node_id = ?1
                                      ORDER BY seq DESC LIMIT 1), ''), doc, ?4, own
                 FROM sync_docs WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
            )?
            .execute(params![id, clock, device, author_here(conn, &id)?])?;
        }
        if dirty || (alive && docs.is_empty()) {
            store::set(conn, &key_of(&id), None)?;
            continue;
        }
        nothing_left(conn, &id)?;
        if !on_screen.is_empty()
            && let Some(mut left) = store::get(conn, &key_of(&id))?
                .and_then(|text| serde_json::from_str::<Left>(&text).ok())
        {
            left.own = on_screen;
            write(conn, &id, &left)?;
        }
    }
    if again {
        note_deletions(conn)?;
    }
    Ok(())
}

/// Notes, for each note that is deleted here and others know, the edits its deletion had seen: the
/// last one of each device.
fn note_deletions(conn: &Connection) -> Result<()> {
    let ids: Vec<(String, bool)> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT f.id, EXISTS (SELECT 1 FROM sync_dirty d
                                           WHERE d.entity = 'node' AND d.id = f.id)
             FROM sync_fields f
             WHERE f.entity = 'node' AND f.field <> 'purged'
                 AND NOT EXISTS (SELECT 1 FROM nodes n WHERE n.id = f.id)
                 AND NOT EXISTS (SELECT 1 FROM sync_base b
                                 WHERE b.entity = 'node' AND b.id = f.id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, dirty) in ids {
        // One that sync had not taken yet saw all there was: it was on screen.
        note_deletion(conn, &id, dirty)?;
    }
    Ok(())
}

/// Notes the edits the deletion of a note had seen: what was taken out, and with `all`, all the
/// state has.
pub(super) fn note_deletion(conn: &Connection, id: &str, all: bool) -> Result<()> {
    let seen: Vec<(String, u64)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.device, CASE WHEN ?2 THEN max(m.added, m.removed) ELSE m.removed END
             FROM sync_members m JOIN sync_devices d ON d.id = m.device
             WHERE m.entity = 'node' AND m.id = ?1 AND m.member = ''",
        )?;
        let rows = stmt.query_map(params![id, all], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)? as u64))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let text = serde_json::to_string(&seen).unwrap_or_default();
    store::set(conn, &format!("{}{id}", keys::GONE), Some(&text))
}

/// Before sync starts: keeps apart what this device has of the notes deleted in it.
pub(super) fn note_deleted(conn: &Connection) -> Result<()> {
    let deleted: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT h.node_id FROM history h
             WHERE NOT EXISTS (SELECT 1 FROM nodes n WHERE n.id = h.node_id)
                 AND NOT EXISTS (SELECT 1 FROM sync_fields f WHERE f.entity = 'node'
                                 AND f.id = h.node_id AND f.field = 'purged')",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in deleted {
        set_apart(conn, &id)?;
        nothing_left(conn, &id)?;
    }
    Ok(())
}

impl Replica<'_> {
    /// The texts of this device in a note that `seen` does not prove were seen, but the ones that
    /// are whole in another. `base` is whether the text of the note itself is still to be captured.
    fn unseen(
        &self,
        id: &str,
        seen: &[At],
        base: bool,
        bodies: &mut dyn Bodies,
    ) -> Result<Vec<Text>> {
        let mut texts = Vec::new();
        if base {
            texts.extend(left_text(&self.tx, id)?);
        }
        let mut found: Vec<(Option<String>, Option<Vec<u8>>, Text)> = {
            let mut stmt = self.tx.prepare_cached(
                "SELECT body, doc, title, by, own FROM sync_texts WHERE node_id = ?1 ORDER BY n",
            )?;
            let rows = stmt.query_map([id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    text_of(r.get(2)?, r.get(3)?, r.get(4)?),
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        {
            let title = super::state::in_state(&self.tx, Entity::Node, id)?
                .text("title")
                .unwrap_or_default();
            let mut stmt = self.tx.prepare_cached(
                "SELECT doc, own FROM sync_docs WHERE node_id = ?1 AND own IS NOT NULL
                 ORDER BY edited DESC",
            )?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                let by = author_here(&self.tx, id)?;
                let text = text_of(title.clone(), by, r.get(1)?);
                found.push((None, Some(r.get(0)?), text));
            }
        }
        for (body, doc, mut text) in found {
            text.body = match (body, doc) {
                (Some(body), _) => body,
                (None, Some(doc)) => bodies.text(&doc)?,
                (None, None) => continue,
            };
            texts.push(text);
        }
        let mut unseen: Vec<Text> = Vec::new();
        for text in texts {
            if self.is_seen(id, &text, seen, bodies)? {
                continue;
            }
            let inside = |a: &Text, b: &Text| a.title == b.title && b.body.contains(&a.body);
            if unseen.iter().any(|other| inside(&text, other)) {
                continue;
            }
            unseen.retain(|other| !inside(other, &text));
            unseen.push(text);
        }
        Ok(unseen)
    }

    /// Whether someone who saw these versions had seen a text.
    fn is_seen(&self, id: &str, text: &Text, seen: &[At], bodies: &mut dyn Bodies) -> Result<bool> {
        let had = |bodies: &dyn Bodies, at: &At| {
            seen.iter()
                .any(|s| s.0 == at.0 && s.1 == at.1 && bodies.has_seen(&s.2, &at.2))
        };
        if text.own.iter().any(|at| had(bodies, at)) {
            return Ok(true);
        }
        // The same text in another document is the same text.
        let (seed, doc) = (
            start_of(id, &text.body),
            bodies.start(&start_of(id, &text.body), &text.body)?,
        );
        let start = At(0, super::state::ulid_of(0, &seed), bodies.version(&doc)?);
        if had(bodies, &start) {
            return Ok(true);
        }
        for (clock, device, doc) in self.docs_of(id)? {
            let at = At(clock, device, bodies.version(&doc)?);
            if had(bodies, &at) && bodies.text(&doc)? == text.body {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn docs_of(&self, id: &str) -> Result<Vec<(u64, String, Vec<u8>)>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT s.clock, d.device, s.doc FROM sync_docs s
             JOIN sync_devices d ON d.id = s.device WHERE s.node_id = ?1",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Before a purge takes a note from the state: sees to the texts of this device it does not
    /// prove were seen. For a note whose turn has not come they wait, as it may still be edited
    /// until then.
    pub(super) fn meet_purge(
        &mut self,
        id: &str,
        purge: &Value,
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        // What cannot be read proves nothing.
        let seen: Vec<At> = serde_json::from_value(purge["seen"].clone()).unwrap_or_default();
        if !self.in_base(Entity::Node, id)? {
            let unseen = self.unseen(id, &seen, false, bodies)?;
            self.forget_texts(id)?;
            self.keep(unseen);
            return Ok(());
        }
        let on_screen = match left_text(&self.tx, id)? {
            Some(text) => !self.is_seen(id, &text, &seen, bodies)?,
            None => false,
        };
        let unseen = self.unseen(id, &seen, false, bodies)?;
        self.forget_texts(id)?;
        for text in unseen {
            insert(&self.tx, id, &text)?;
        }
        if !on_screen {
            nothing_left(&self.tx, id)?;
        }
        Ok(())
    }

    /// At the turn of a note that was erased: keeps what the purge had not seen.
    pub(super) fn keep_left(&mut self, id: &str, bodies: &mut dyn Bodies) -> Result<()> {
        let unseen = self.unseen(id, &[], true, bodies)?;
        self.forget_texts(id)?;
        self.keep(unseen);
        Ok(())
    }

    fn keep(&mut self, unseen: Vec<Text>) {
        self.kept.extend(unseen.into_iter().map(|text| Kept {
            title: text.title,
            body: text.body,
            by: text.by,
        }));
    }

    /// Forgets the texts of this device in a note: its person erases it, or they were seen to.
    pub(super) fn forget_texts(&self, id: &str) -> Result<()> {
        store::set(&self.tx, &key_of(id), None)?;
        self.tx
            .execute("DELETE FROM sync_texts WHERE node_id = ?1", [id])?;
        self.tx
            .execute("UPDATE sync_docs SET own = NULL WHERE node_id = ?1", [id])?;
        Ok(())
    }

    /// Whether the text this device has of a note from before sync is in the state, so whoever
    /// deleted it there had seen it.
    pub(super) fn left_is_in_state(&self, id: &str, bodies: &mut dyn Bodies) -> Result<bool> {
        let Some(text) = left_text(&self.tx, id)? else {
            return Ok(true);
        };
        let mut all = Vec::new();
        for (clock, device, doc) in self.docs_of(id)? {
            all.push(At(clock, device, bodies.version(&doc)?));
        }
        self.is_seen(id, &text, &all, bodies)
    }

    /// The turn of a note that is, or is going to be, deleted here: its text goes on being of this
    /// device, whatever others make of the note.
    pub(super) fn set_left_apart(&self, id: &str) -> Result<()> {
        set_apart(&self.tx, id)
    }

    /// Once the text of a note is in a document: what this device wrote in it goes on being its
    /// own there.
    pub(super) fn own_left(
        &mut self,
        id: &str,
        (clock, device): (u64, &str),
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        let text = left_text(&self.tx, id)?;
        store::set(&self.tx, &key_of(id), None)?;
        let Some(doc) = self.doc_of(id, clock, device)? else {
            return Ok(());
        };
        let version = bodies.version(&doc)?;
        if let Some(mut text) = text {
            text.own.push(At(clock, device.to_owned(), version.clone()));
            let row = self.device_row(device)?;
            self.tx.execute(
                "UPDATE sync_docs SET own = coalesce(own, ?4)
                 WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
                params![id, clock as i64, row, list(&text.own)],
            )?;
        }
        self.show(id, At(clock, device.to_owned(), version))
    }

    /// Notes that this device wrote in a document, which is now at this version.
    pub(super) fn own(&mut self, id: &str, at: At) -> Result<()> {
        let row = self.device_row(&at.1)?;
        self.tx.execute(
            "UPDATE sync_docs SET own = ?4 WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
            params![id, at.0 as i64, row, list(std::slice::from_ref(&at))],
        )?;
        self.show(id, at)
    }

    /// Notes the version of a document that is on screen here.
    pub(super) fn show(&mut self, id: &str, at: At) -> Result<()> {
        let row = self.device_row(&at.1)?;
        self.tx
            .prepare_cached(
                "INSERT INTO sync_shown (node_id, clock, device, version, n)
                 SELECT ?1, ?2, ?3, ?4, coalesce(max(n), 0) + 1 FROM sync_shown WHERE node_id = ?1
                 ON CONFLICT (node_id, clock, device) DO UPDATE SET
                     version = excluded.version, n = excluded.n",
            )?
            .execute(params![id, at.0 as i64, row, at.2])?;
        Ok(())
    }

    /// Whether all of a document was on screen here, and none other after it.
    pub(super) fn is_shown(
        &self,
        id: &str,
        (clock, device, doc): &(u64, String, Vec<u8>),
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let shown = self.shown(id)?;
        let version = bodies.version(doc)?;
        Ok(shown
            .last()
            .is_some_and(|s| s.0 == *clock && s.1 == *device && bodies.has_seen(&s.2, &version)))
    }

    /// The version of each document of a note that was last on screen here, for a purge to say.
    pub(super) fn shown(&self, id: &str) -> Result<Vec<At>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT s.clock, d.device, s.version FROM sync_shown s
             JOIN sync_devices d ON d.id = s.device WHERE s.node_id = ?1
             ORDER BY s.n",
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok(At(r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The edits the deletion of a note here had seen, by device, if sync started again since and
    /// it has not been said.
    pub(super) fn take_gone(&self, id: &str) -> Result<Vec<(String, u64)>> {
        let key = format!("{}{id}", keys::GONE);
        let seen = store::get(&self.tx, &key)?;
        store::set(&self.tx, &key, None)?;
        Ok(seen
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default())
    }
}

fn text_of(title: String, by: i64, own: String) -> Text {
    Text {
        title,
        body: String::new(),
        by,
        own: serde_json::from_str(&own).unwrap_or_default(),
    }
}

/// What the document of a text from before sync is made from: the same text of the same note is
/// the same document on every device.
pub(super) fn start_of(id: &str, body: &str) -> String {
    format!("{id}\n{body}")
}

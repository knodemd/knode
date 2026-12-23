//! What changed here, as an update for the other devices.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::state::{LINK_SEPARATOR, Shown, has_life, in_state, in_tables};
use super::wire::Held;
use super::{Bodies, Entity, Group, Op, Replica, Update, Who, keys, store};
use crate::space::DELETED_PROPERTIES;
use crate::{ChangeId, ChangeOp, Result, actions};

/// How a difference between the tables and the state is read.
#[derive(Clone, Copy, PartialEq)]
enum Reading {
    /// The tables are what the state was, changed: whatever is missing was removed.
    Edited,
    /// The space had its own content before it was joined with the state of other devices:
    /// nothing is removed, and where both have a value ours counts only when it is newer.
    Joined { newer: bool },
}

struct Author {
    at: i64,
    by: Who,
}

/// The last group about a subject, or a new one without a change of its own.
fn group_of(update: &mut Update, subject: &str, author: &Author) -> usize {
    let found = update.groups.iter().rposition(|g| g.subject == subject);
    found.unwrap_or_else(|| {
        update.groups.push(Group {
            uid: String::new(),
            at: author.at,
            by: author.by.clone(),
            action: String::new(),
            subject: subject.to_owned(),
            undoes: String::new(),
            detail: String::new(),
            ops: Vec::new(),
        });
        update.groups.len() - 1
    })
}

impl Replica<'_> {
    /// Everything that changed in the space since the last capture, whoever wrote it, already
    /// part of the state here. Empty when nothing did. Must run before [`apply`](Self::apply) in
    /// the same transaction.
    pub fn capture(&mut self, bodies: &mut dyn Bodies) -> Result<Update> {
        let mut update = Update::default();
        for (device, seq) in self.applied()? {
            if device != self.device {
                let index = update.index(&device);
                update.after.push((index, seq));
            }
        }
        self.captured = true;
        if self.base {
            self.capture_base(&mut update, bodies)?;
        } else {
            self.capture_changes(&mut update, bodies)?;
        }
        update.groups.retain(|g| !g.ops.is_empty());
        Ok(update)
    }

    fn capture_changes(&mut self, update: &mut Update, bodies: &mut dyn Bodies) -> Result<()> {
        self.replay_changes(update, bodies)?;
        let dirty = self.take_dirty()?;
        // A folder removed and added again has a new id for the same path: the removal goes first.
        let (gone, here): (Vec<_>, Vec<_>) = dirty
            .into_iter()
            .partition(|(entity, id)| *entity == Entity::Folder && !self.has_folder(id));
        let (nodes, rest): (Vec<_>, Vec<_>) = gone
            .into_iter()
            .chain(here)
            .partition(|(entity, _)| *entity == Entity::Node);
        for (entity, id) in nodes {
            self.capture_one(update, entity, &id, Reading::Edited, bodies)?;
        }
        self.restore_links()?;
        for (entity, id) in rest {
            self.capture_one(update, entity, &id, Reading::Edited, bodies)?;
        }
        self.capture_one(update, Entity::Space, "", Reading::Edited, bodies)
    }

    fn has_folder(&self, id: &str) -> bool {
        self.tx
            .query_row("SELECT 1 FROM folders WHERE id = ?1", [id], |_| Ok(()))
            .is_ok()
    }

    /// Goes through the changes made here one by one, so the other devices get each version of a
    /// node with its author, not only the last one.
    fn replay_changes(&mut self, update: &mut Update, bodies: &mut dyn Bodies) -> Result<()> {
        struct Row {
            id: ChangeId,
            at: i64,
            by: Who,
            action: String,
            subject: String,
            undoes: Option<ChangeId>,
            detail: String,
        }
        struct Version {
            node: String,
            op: String,
            at: i64,
            by: Who,
            kind: String,
            title: String,
            body: String,
            tags: String,
        }
        let after = store::number(&self.tx, keys::CHANGE)? as i64;
        let seen = store::number(&self.tx, keys::HISTORY)? as i64;
        let rows: Vec<Row> = {
            let mut stmt = self.tx.prepare_cached(
                "SELECT c.id, c.changed_at, p.actor_kind, p.actor, p.session, p.source,
                        c.action, c.subject, c.undoes, c.detail
                 FROM changes c JOIN provenance p ON p.id = c.changed_by
                 WHERE c.id > ?1 ORDER BY c.id",
            )?;
            let rows = stmt.query_map([after], |r| {
                Ok(Row {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    by: Who(r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?),
                    action: r.get(6)?,
                    subject: r.get(7)?,
                    undoes: r.get(8)?,
                    detail: r.get(9)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for row in rows {
            let mut detail: Value = serde_json::from_str(&row.detail).unwrap_or_else(|_| json!({}));
            if let Some(object) = detail.as_object_mut() {
                // Each device keeps these itself when it deletes the node.
                object.remove(DELETED_PROPERTIES);
            }
            let undoes = match row.undoes {
                Some(undone) => self.uid(undone)?,
                None => String::new(),
            };
            let mut group = Group {
                uid: format!("{}:{}", self.device, row.id),
                at: row.at,
                by: row.by,
                undoes,
                detail: if row.action == actions::NODE_PURGE {
                    "{}".into()
                } else {
                    detail.to_string()
                },
                action: row.action,
                subject: row.subject,
                ops: Vec::new(),
            };
            if group.action == actions::NODE_PURGE {
                let value = Held {
                    v: true.into(),
                    at: group.at,
                    by: group.by.clone(),
                };
                let clock = self.tick();
                let op = Op::Field {
                    entity: Entity::Node,
                    id: group.subject.clone(),
                    field: "purged".into(),
                    value: Some(value.text()),
                    clock,
                    device: update.index(&self.device),
                };
                self.merge(&op, &update.devices, bodies)?;
                group.ops.push(op);
            }
            let versions: Vec<Version> = {
                let mut stmt = self.tx.prepare_cached(
                    "SELECT h.node_id, h.op, h.changed_at, p.actor_kind, p.actor, p.session,
                            p.source, h.kind, h.title, h.body, h.tags
                     FROM history h JOIN provenance p ON p.id = h.changed_by
                     WHERE h.change_id = ?1 AND h.seq > ?2 ORDER BY h.seq",
                )?;
                let rows = stmt.query_map(params![row.id, seen], |r| {
                    Ok(Version {
                        node: r.get(0)?,
                        op: r.get(1)?,
                        at: r.get(2)?,
                        by: Who(r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?),
                        kind: r.get(7)?,
                        title: r.get(8)?,
                        body: r.get(9)?,
                        tags: r.get(10)?,
                    })
                })?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for version in versions {
                let state = in_state(&self.tx, Entity::Node, &version.node)?;
                let mut shown = state.clone();
                shown.alive = version.op != ChangeOp::Delete.as_str();
                if shown.alive {
                    let held = |v: Value| Held {
                        v,
                        at: version.at,
                        by: version.by.clone(),
                    };
                    let stamp = held(json!([version.at, version.by]));
                    shown
                        .fields
                        .insert("kind".into(), held(version.kind.into()));
                    shown
                        .fields
                        .insert("title".into(), held(version.title.into()));
                    shown
                        .fields
                        .entry("created".into())
                        .or_insert_with(|| stamp.clone());
                    shown.fields.insert("updated".into(), stamp);
                    let tags: Vec<String> = serde_json::from_str(&version.tags).unwrap_or_default();
                    shown.members = tags.into_iter().map(|t| (t, held(Value::Null))).collect();
                }
                let ops = self.difference(
                    update,
                    Entity::Node,
                    &version.node,
                    &shown,
                    &state,
                    Reading::Edited,
                    Some(&version.body).filter(|_| shown.alive),
                    bodies,
                )?;
                group.ops.extend(ops);
            }
            update.groups.push(group);
        }
        self.mark_seen()
    }

    /// Everything in the change log up to now is captured, or came from another device.
    pub(super) fn mark_seen(&mut self) -> Result<()> {
        for (key, table, column) in [
            (keys::CHANGE, "changes", "id"),
            (keys::HISTORY, "history", "seq"),
        ] {
            let last: i64 = self.tx.query_row(
                &format!("SELECT coalesce(max({column}), 0) FROM {table}"),
                [],
                |r| r.get(0),
            )?;
            // The newest rows may have been removed since, by a run of edits that became one.
            let last = last.max(store::number(&self.tx, key)? as i64);
            store::set(&self.tx, key, Some(&last.to_string()))?;
        }
        Ok(())
    }

    /// The name every device knows a change by.
    fn uid(&self, change: ChangeId) -> Result<String> {
        Ok(self
            .tx
            .prepare_cached("SELECT uid FROM sync_changes WHERE change_id = ?1")?
            .query_row([change], |r| r.get(0))
            .optional()?
            .unwrap_or_else(|| format!("{}:{change}", self.device)))
    }

    fn capture_one(
        &mut self,
        update: &mut Update,
        entity: Entity,
        id: &str,
        reading: Reading,
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        if matches!(entity, Entity::Node | Entity::Link) && self.is_purged(id)? {
            return Ok(());
        }
        let name = self.name.clone();
        let Some(shown) = in_tables(&self.tx, entity, id, &name)? else {
            return Ok(());
        };
        let state = in_state(&self.tx, entity, id)?;
        let body: Option<String> = if entity == Entity::Node && shown.alive {
            self.tx
                .prepare_cached("SELECT body FROM nodes WHERE id = ?1")?
                .query_row([id], |r| r.get(0))
                .optional()?
        } else {
            None
        };
        let mut ops = self.difference(
            update,
            entity,
            id,
            &shown,
            &state,
            reading,
            body.as_ref(),
            bodies,
        )?;
        if entity == Entity::Folder && !shown.alive && state.alive {
            // The same folder added on two devices is one folder to a person: it goes as one.
            for (other, twin) in self.folders_in_state()? {
                if other != id
                    && twin.text("kind") == state.text("kind")
                    && twin.text("path") == state.text("path")
                {
                    let gone = Shown::default();
                    ops.extend(
                        self.difference(
                            update, entity, &other, &gone, &twin, reading, None, bodies,
                        )?,
                    );
                }
            }
        }
        if ops.is_empty() {
            return Ok(());
        }
        let author = self.author_of(entity, id, &shown)?;
        let group = group_of(update, id, &author);
        update.groups[group].ops.extend(ops);
        Ok(())
    }

    pub(super) fn folders_in_state(&self) -> Result<Vec<(String, Shown)>> {
        let ids: Vec<String> = {
            let mut stmt = self.tx.prepare_cached(
                "SELECT DISTINCT id FROM sync_fields WHERE entity = 'folder' ORDER BY id",
            )?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            let shown = in_state(&self.tx, Entity::Folder, &id)?;
            if shown.alive {
                out.push((id, shown));
            }
        }
        Ok(out)
    }

    /// Who made a difference that has no change of its own: whoever wrote the thing last, else
    /// whoever made the last change to the space.
    fn author_of(&self, entity: Entity, id: &str, shown: &Shown) -> Result<Author> {
        let last = |filter: &str, value: &str| {
            self.tx
                .prepare_cached(&format!(
                    "SELECT c.changed_at, p.actor_kind, p.actor, p.session, p.source
                     FROM changes c JOIN provenance p ON p.id = c.changed_by
                     WHERE {filter} ORDER BY c.id DESC LIMIT 1"
                ))?
                .query_row([value], |r| {
                    Ok(Author {
                        at: r.get(0)?,
                        by: Who(r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?),
                    })
                })
                .optional()
        };
        let own = match entity {
            Entity::Node if shown.alive => shown.fields.get("updated"),
            _ => None,
        };
        if let Some(held) = own {
            return Ok(Author {
                at: held.at,
                by: held.by.clone(),
            });
        }
        let found = match last("c.subject = ?1", id)? {
            Some(found) => Some(found),
            None => last("?1 = ?1", "")?,
        };
        Ok(found.unwrap_or(Author {
            at: 0,
            by: Who::knode(),
        }))
    }

    /// The pieces that take the state from `state` to `shown`, already merged into it.
    #[allow(clippy::too_many_arguments)]
    fn difference(
        &mut self,
        update: &mut Update,
        entity: Entity,
        id: &str,
        shown: &Shown,
        state: &Shown,
        reading: Reading,
        body: Option<&String>,
        bodies: &mut dyn Bodies,
    ) -> Result<Vec<Op>> {
        let life = has_life(entity);
        let mut ops = Vec::new();
        if life && !shown.alive {
            // The content of a deleted thing stays in the state: an edit made elsewhere at the
            // same time brings it back whole.
            if state.alive && reading == Reading::Edited {
                ops.extend(self.removal(update, entity, id, "")?);
            }
            return self.merged(update, ops, bodies);
        }
        if life
            && reading == (Reading::Joined { newer: false })
            && !state.alive
            && !state.fields.is_empty()
        {
            // Deleted elsewhere, and nothing newer here.
            return Ok(ops);
        }
        let me = update.index(&self.device.clone());
        let clock = self.tick();
        let field = |field: &str, value: Option<String>| Op::Field {
            entity,
            id: id.to_owned(),
            field: field.to_owned(),
            value,
            clock,
            device: me,
        };
        let ours_wins = |has: bool| match reading {
            Reading::Edited => true,
            Reading::Joined { newer } => newer || !has,
        };
        for (name, held) in &shown.fields {
            let known = state.fields.get(name);
            if known.is_none_or(|k| k.v != held.v) && ours_wins(known.is_some()) {
                ops.push(field(name, Some(held.text())));
            }
        }
        if reading == Reading::Edited {
            for name in state
                .fields
                .keys()
                .filter(|f| !shown.fields.contains_key(*f))
            {
                ops.push(field(name, None));
            }
            for member in state.members.keys() {
                if !shown.members.contains_key(member)
                    && !(entity == Entity::Link && self.link_is_hidden(id, member)?)
                {
                    ops.extend(self.removal(update, entity, id, member)?);
                }
            }
        }
        for (member, held) in &shown.members {
            if !state.members.contains_key(member) {
                ops.push(Op::Member {
                    entity,
                    id: id.to_owned(),
                    member: member.clone(),
                    device: me,
                    added: clock,
                    removed: 0,
                    value: Some(held.text()),
                });
            }
        }
        if let Some(body) = body {
            let doc = self.doc(id)?;
            if ours_wins(doc.is_some()) {
                let edited = bodies.edit(doc.as_ref().map(|(_, _, d)| d.as_slice()), body)?;
                if let Some((_, data)) = edited {
                    let (clock, device) = match &doc {
                        Some((clock, device, _)) => (*clock, update.index(device)),
                        None => (clock, me),
                    };
                    ops.push(Op::Body {
                        node: id.to_owned(),
                        clock,
                        device,
                        data,
                    });
                }
            }
        }
        if entity == Entity::Node && !state.alive && !state.fields.is_empty() {
            self.revived.insert(id.to_owned());
        }
        // Any edit says the thing should exist: a deletion that had not seen it does not win.
        if life && (!ops.is_empty() || !state.alive) {
            ops.insert(
                0,
                Op::Member {
                    entity,
                    id: id.to_owned(),
                    member: String::new(),
                    device: me,
                    added: clock,
                    removed: 0,
                    value: None,
                },
            );
        }
        self.merged(update, ops, bodies)
    }

    fn merged(
        &mut self,
        update: &Update,
        ops: Vec<Op>,
        bodies: &mut dyn Bodies,
    ) -> Result<Vec<Op>> {
        for op in &ops {
            self.merge(op, &update.devices, bodies)?;
        }
        Ok(ops)
    }

    /// Whether a link is missing from the tables only because one of its nodes is.
    fn link_is_hidden(&self, source: &str, member: &str) -> Result<bool> {
        let target = member
            .split_once(LINK_SEPARATOR)
            .map_or("", |(_, target)| target);
        Ok(self.tx.query_row(
            "SELECT count(DISTINCT id) FROM nodes WHERE id IN (?1, ?2)",
            [source, target],
            |r| r.get::<_, i64>(0),
        )? < if source == target { 1 } else { 2 })
    }

    /// Takes out a member as far as this device has seen it added.
    fn removal(
        &self,
        update: &mut Update,
        entity: Entity,
        id: &str,
        member: &str,
    ) -> Result<Vec<Op>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT d.device, m.added FROM sync_members m JOIN sync_devices d ON d.id = m.device
             WHERE m.entity = ?1 AND m.id = ?2 AND m.member = ?3 AND m.added > m.removed",
        )?;
        let rows = stmt.query_map(params![entity.as_str(), id, member], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (device, seen) = row?;
            out.push(Op::Member {
                entity,
                id: id.to_owned(),
                member: member.to_owned(),
                device: update.index(&device),
                added: 0,
                removed: seen,
                value: None,
            });
        }
        Ok(out)
    }

    /// Captures the content the space had before sync, merged with whatever other devices
    /// already sent.
    fn capture_base(&mut self, update: &mut Update, bodies: &mut dyn Bodies) -> Result<()> {
        let joining: bool =
            self.tx
                .query_row("SELECT EXISTS (SELECT 1 FROM sync_fields)", [], |r| {
                    r.get(0)
                })?;
        self.take_dirty()?;
        let mut things: Vec<(Entity, String)> = vec![(Entity::Space, String::new())];
        for (entity, sql) in [
            (Entity::Setting, "SELECT key FROM settings"),
            (Entity::LinkKind, "SELECT kind FROM link_kinds"),
            (Entity::Node, "SELECT id FROM nodes ORDER BY seq"),
            (
                Entity::Link,
                "SELECT DISTINCT source_id FROM links WHERE kind <> 'mentions'",
            ),
            (Entity::Folder, "SELECT id FROM folders"),
            (Entity::View, "SELECT id FROM views"),
        ] {
            let mut stmt = self.tx.prepare(sql)?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            for id in rows {
                things.push((entity, id?));
            }
        }
        for (entity, id) in &things {
            if *entity == Entity::Node {
                self.stale.nodes.insert(id.clone());
            }
            let reading = if joining && self.joins(*entity, id, bodies)? {
                Reading::Joined { newer: true }
            } else {
                Reading::Joined { newer: false }
            };
            self.capture_one(update, *entity, id, reading, bodies)?;
        }
        self.base = false;
        store::set(&self.tx, keys::BASE, None)?;
        if joining {
            let mut all: BTreeSet<(Entity, String)> = things.into_iter().collect();
            for table in ["sync_fields", "sync_members"] {
                let mut stmt = self
                    .tx
                    .prepare(&format!("SELECT DISTINCT entity, id FROM {table}"))?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    if let Some(entity) = Entity::parse(&r.get::<_, String>(0)?) {
                        all.insert((entity, r.get(1)?));
                    }
                }
            }
            self.materialise(&all, None, bodies)?;
        }
        self.mark_seen()
    }

    /// Whether, of a node both this space and the other devices have, the copy here is newer.
    fn joins(&mut self, entity: Entity, id: &str, bodies: &mut dyn Bodies) -> Result<bool> {
        if entity != Entity::Node {
            return Ok(false);
        }
        let state = in_state(&self.tx, entity, id)?;
        let Some(theirs) = state.fields.get("updated") else {
            return Ok(true);
        };
        let ours: Option<(i64, String)> = self
            .tx
            .query_row(
                "SELECT updated_at, body FROM nodes WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((at, body)) = ours else {
            return Ok(false);
        };
        if at != theirs.at {
            return Ok(at > theirs.at);
        }
        // Written at the same moment: the same copy, unless the text says otherwise.
        let same = match self.doc(id)? {
            Some((_, _, doc)) => bodies.text(&doc)? == body,
            None => false,
        };
        Ok(!same && state.alive)
    }
}

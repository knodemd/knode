//! What changed here, as an update for the other devices.
//!
//! What the space had before sync goes in as the state of one more replica: every value with the
//! time it was really written, so an old copy never wins by joining late, whatever part of what
//! the others wrote has arrived.

use std::collections::BTreeSet;
use std::time::Instant;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::left::{At, note_deletion, start_of};
use super::state::{LINK_SEPARATOR, Shown, file_of, has_life, in_state, in_tables, ulid_of, valid};
use super::wire::{Held, MAX_CLOCK};
use super::{Bodies, Entity, Group, Op, Replica, Update, Who, keys, store};
use crate::space::DELETED_PROPERTIES;
use crate::{ChangeId, ChangeOp, Result, actions};

/// How many notes of the triggers are looked at together.
const CHUNK: usize = 200;
const LINKS: &str = "entity IN ('name', 'key', 'path')";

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
    /// the same transaction. What the space had before sync goes with
    /// [`capture_base`](Self::capture_base).
    pub fn capture(&mut self, bodies: &mut dyn Bodies) -> Result<Update> {
        Ok(self.capture_until(None, bodies)?.0)
    }

    /// As [`capture`](Self::capture), but stops after `until`, so a long import does not keep
    /// other programs from writing. Returns whether something is left for another transaction.
    pub fn capture_until(
        &mut self,
        until: Option<Instant>,
        bodies: &mut dyn Bodies,
    ) -> Result<(Update, bool)> {
        let mut update = self.new_update()?;
        let more = self.capture_changes(&mut update, until, bodies)?;
        self.captured = !more;
        update.groups.retain(|g| !g.ops.is_empty());
        Ok((update, more))
    }

    fn new_update(&self) -> Result<Update> {
        let mut update = Update::default();
        for (device, seq) in self.applied()? {
            if device != self.device {
                let index = update.index(&device);
                update.after.push((index, seq));
            }
        }
        Ok(update)
    }

    fn capture_changes(
        &mut self,
        update: &mut Update,
        until: Option<Instant>,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let late = || until.is_some_and(|until| Instant::now() >= until);
        if self.replay_changes(update, &late, bodies)? {
            return Ok(true);
        }
        // A folder removed and added again has a new id for the same path: the removal goes first.
        let folders = self.take_dirty("entity = 'folder'", usize::MAX >> 1)?;
        let (gone, here): (Vec<_>, Vec<_>) = folders
            .into_iter()
            .partition(|(_, id)| !self.has_folder(id));
        for (entity, id) in gone.into_iter().chain(here) {
            self.capture_one(update, entity, &id, bodies)?;
        }
        // Nodes before the links between them.
        for filter in ["entity = 'node'", LINKS, "1"] {
            loop {
                let chunk = self.take_dirty(filter, CHUNK)?;
                let none = chunk.is_empty();
                for (entity, id) in chunk {
                    self.capture_one(update, entity, &id, bodies)?;
                }
                if filter != LINKS && none {
                    break;
                }
                if late() {
                    self.restore_links()?;
                    return Ok(true);
                }
                if filter == LINKS && !self.has_dirty_links()? {
                    break;
                }
            }
            self.restore_links()?;
        }
        self.capture_one(update, Entity::Space, "", bodies)?;
        Ok(false)
    }

    fn has_dirty_links(&self) -> Result<bool> {
        let sql = format!("SELECT EXISTS (SELECT 1 FROM sync_dirty WHERE {LINKS})");
        Ok(self.tx.prepare_cached(&sql)?.query_row([], |r| r.get(0))?)
    }

    fn has_folder(&self, id: &str) -> bool {
        self.tx
            .query_row("SELECT 1 FROM folders WHERE id = ?1", [id], |_| Ok(()))
            .is_ok()
    }

    /// Goes through the changes made here one by one, so the other devices get each version of a
    /// node with its author, not only the last one.
    fn replay_changes(
        &mut self,
        update: &mut Update,
        late: &dyn Fn() -> bool,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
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
                 WHERE c.id > ?1 ORDER BY c.id LIMIT 1000",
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
        let more = rows.len() == 1000;
        for (at, row) in rows.into_iter().enumerate() {
            if at > 0 && late() {
                return Ok(true);
            }
            let change = row.id;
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
                    v: json!({ "seen": self.shown(&group.subject)? }),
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
                // What this device had, its own person erases.
                self.forget_texts(&group.subject)?;
                self.leave_base(Entity::Node, &group.subject)?;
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
                // One from before sync goes as it is now.
                if self.in_base(Entity::Node, &version.node)? {
                    continue;
                }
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
                    shown.members.retain(|m, _| file_of(m).is_some());
                    let tags = tags.into_iter().map(|t| (t, held(Value::Null)));
                    shown.members.extend(tags);
                }
                let ops = self.difference(
                    update,
                    Entity::Node,
                    &version.node,
                    &shown,
                    &state,
                    shown.alive.then_some(&version.body),
                    bodies,
                )?;
                group.ops.extend(ops);
            }
            update.groups.push(group);
            store::set(&self.tx, keys::CHANGE, Some(&change.to_string()))?;
        }
        if more {
            return if late() {
                Ok(true)
            } else {
                self.replay_changes(update, late, bodies)
            };
        }
        store::mark_seen(&self.tx)?;
        Ok(false)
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
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        if matches!(entity, Entity::Node | Entity::Link) && self.is_purged(id)? {
            return Ok(());
        }
        let name = self.name.clone();
        let Some(mut shown) = in_tables(&self.tx, entity, id, &name)? else {
            return Ok(());
        };
        if self.in_base(entity, id)? {
            if shown.alive {
                return Ok(());
            }
            if entity == Entity::Node {
                // Deleted here before its turn came. What others wrote of it was not on screen:
                // the deletion had seen it only if it says the same.
                if self.left_is_in_state(id, bodies)? && self.is_text_of_state(id, bodies)? {
                    note_deletion(&self.tx, id, true)?;
                }
                return Ok(());
            }
            self.leave_base(entity, id)?;
        }
        let left_out = format!("{}{}:{id}", keys::LEFT_OUT, entity.as_str());
        store::set(&self.tx, &left_out, None)?;
        let state = in_state(&self.tx, entity, id)?;
        if entity == Entity::Node && shown.alive {
            self.name_files(id, &mut shown, &state);
        }
        let body = self.body_of(entity, id)?;
        let mut ops = self.difference(update, entity, id, &shown, &state, body.as_ref(), bodies)?;
        if entity == Entity::Folder && !shown.alive && state.alive {
            // The same folder added on two devices is one folder to a person: it goes as one.
            for (other, twin) in self.folders_in_state()? {
                if other != id
                    && twin.text("kind") == state.text("kind")
                    && twin.text("path") == state.text("path")
                {
                    let gone = Shown::default();
                    ops.extend(
                        self.difference(update, entity, &other, &gone, &twin, None, bodies)?,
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

    fn body_of(&self, entity: Entity, id: &str) -> Result<Option<String>> {
        if entity != Entity::Node {
            return Ok(None);
        }
        Ok(self
            .tx
            .prepare_cached("SELECT body FROM nodes WHERE id = ?1")?
            .query_row([id], |r| r.get(0))
            .optional()?)
    }

    /// Gives the files of a node the members the state has them under: one may go by another name
    /// in the tables because two files had the same.
    fn name_files(&mut self, id: &str, shown: &mut Shown, state: &Shown) {
        let known = state.files();
        let odd: Vec<(String, String)> = shown
            .members
            .keys()
            .filter(|m| !state.members.contains_key(*m))
            .filter_map(|m| {
                let (name, hash) = file_of(m)?;
                let member = known.get(name)?;
                (file_of(member)?.1 == hash).then(|| (m.clone(), member.clone()))
            })
            .collect();
        for (from, to) in odd {
            if let Some(held) = shown.members.remove(&from) {
                shown.members.insert(to, held);
            }
        }
        if shown.files() != known {
            self.renamed_files.insert(id.to_owned());
        }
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
        body: Option<&String>,
        bodies: &mut dyn Bodies,
    ) -> Result<Vec<Op>> {
        let life = has_life(entity);
        let mut ops = Vec::new();
        if life && !shown.alive {
            // The content of a deleted thing stays in the state: an edit made elsewhere at the
            // same time brings it back whole.
            if state.alive {
                ops.extend(self.removal(update, entity, id, "")?);
            }
            return self.merged(update, ops, bodies);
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
        for (name, held) in &shown.fields {
            if state.fields.get(name).is_none_or(|known| known.v != held.v) {
                ops.push(field(name, Some(held.text())));
            }
        }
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
        let mut written = None;
        if let Some(body) = body {
            // Someone who had not seen all of a document does not change it: they start another.
            let doc = match self.doc(id)? {
                Some(doc) if self.is_shown(id, &doc, bodies)? || bodies.text(&doc.2)? == *body => {
                    Some(doc)
                }
                _ => None,
            };
            let edited = bodies.edit(doc.as_ref().map(|(_, _, d)| d.as_slice()), body)?;
            if let Some((whole, data)) = edited {
                let (started, name) = match &doc {
                    Some((started, name, _)) => (*started, name.clone()),
                    None => (clock, self.device.clone()),
                };
                let device = update.index(&name);
                written = Some(At(started, name, bodies.version(&whole)?));
                ops.push(Op::Body {
                    node: id.to_owned(),
                    clock: started,
                    device,
                    edited: clock,
                    data,
                });
            } else if let Some((clock, device, doc)) = doc {
                self.show(id, At(clock, device, bodies.version(&doc)?))?;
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
        let ops = self.merged(update, ops, bodies)?;
        if let Some(at) = written {
            self.own(id, at)?;
        }
        Ok(ops)
    }

    fn merged(
        &mut self,
        update: &Update,
        mut ops: Vec<Op>,
        bodies: &mut dyn Bodies,
    ) -> Result<Vec<Op>> {
        for op in ops.iter().filter(|op| !valid(op)) {
            let (Op::Field { entity, id, .. } | Op::Member { entity, id, .. }) = op else {
                continue;
            };
            let key = format!("{}{}:{id}", keys::LEFT_OUT, entity.as_str());
            store::set(&self.tx, &key, Some("1"))?;
        }
        ops.retain(valid);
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

    /// Takes in what the space had before sync, until `until`, merged with whatever others wrote
    /// of the same things. Returns what they do not have, and whether something is left. Local
    /// changes must have been captured first, in the same transaction.
    pub fn capture_base(
        &mut self,
        until: Option<Instant>,
        bodies: &mut dyn Bodies,
    ) -> Result<(Update, bool)> {
        let mut update = self.new_update()?;
        let mut met: BTreeSet<(Entity, String)> = BTreeSet::new();
        while self.base {
            let chunk: Vec<(String, String)> = {
                let mut stmt = self
                    .tx
                    .prepare_cached("SELECT entity, id FROM sync_base ORDER BY n LIMIT ?1")?;
                let rows = stmt.query_map([CHUNK as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            self.base = !chunk.is_empty();
            let mut late = false;
            for (entity, id) in chunk {
                let Some(entity) = Entity::parse(&entity) else {
                    continue;
                };
                // The folders are compared all together.
                late = entity != Entity::Folder && until.is_some_and(|u| Instant::now() >= u);
                if late {
                    break;
                }
                self.leave_base(entity, &id)?;
                if self.capture_own(&mut update, entity, &id, bodies)? {
                    met.insert((entity, id));
                }
            }
            if late {
                break;
            }
        }
        update.groups.retain(|g| !g.ops.is_empty());
        self.materialise(&met, None, bodies)?;
        self.write_all_kept()?;
        self.restore_links()?;
        store::mark_seen(&self.tx)?;
        let left = "SELECT EXISTS (SELECT 1 FROM sync_base)";
        self.base = self.tx.query_row(left, [], |r| r.get(0))?;
        Ok((update, self.base))
    }

    /// Merges one thing the space had before sync into the state, with the times it says.
    /// Returns whether others had written it too, so the tables may have to change.
    fn capture_own(
        &mut self,
        update: &mut Update,
        entity: Entity,
        id: &str,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let state = in_state(&self.tx, entity, id)?;
        let purged = matches!(entity, Entity::Node | Entity::Link) && self.is_purged(id)?;
        if purged && entity == Entity::Node {
            self.say_purged(update, id)?;
            self.keep_left(id, bodies)?;
        }
        let life = has_life(entity);
        let mut met = purged
            || entity == Entity::Folder
            || !state.fields.is_empty()
            || !state.members.is_empty()
            || (life && state.alive);
        let name = self.name.clone();
        let shown = in_tables(&self.tx, entity, id, &name)?.filter(|s| s.alive && !purged);
        let Some(shown) = shown else {
            if entity == Entity::Node && !purged {
                self.set_left_apart(id)?;
                let ops = self.deletion_again(update, id)?;
                let ops = self.merged(update, ops, bodies)?;
                if !ops.is_empty() {
                    let author = self.author_of(entity, id, &Shown::default())?;
                    let group = group_of(update, id, &author);
                    update.groups[group].ops.extend(ops);
                }
            }
            return Ok(met);
        };
        if life
            && !state.alive
            && !state.fields.is_empty()
            && shown.newest() <= state.newest()
            && (entity != Entity::Node || self.left_is_in_state(id, bodies)?)
        {
            // Deleted elsewhere, by someone who had what is here.
            if entity == Entity::Node {
                self.set_left_apart(id)?;
            }
            return Ok(met);
        }
        // A value without a date is older than any with one, and the one of the first device
        // stays.
        let founder = store::get(&self.tx, keys::FOUNDER)?.is_some();
        let clock_of =
            |at: i64| ((at.max(0) as u64) << 16).clamp(1 + u64::from(founder), MAX_CLOCK);
        let me = update.index(&self.device.clone());
        let mut ops = Vec::new();
        for (field, held) in &shown.fields {
            if state
                .fields
                .get(field)
                .is_some_and(|known| known.v == held.v)
            {
                continue;
            }
            let at = match (entity, field.as_str()) {
                (Entity::Node, "title" | "kind") => self.written_at(id, field, held.at)?,
                _ => held.at,
            };
            ops.push(Op::Field {
                entity,
                id: id.to_owned(),
                field: field.clone(),
                value: Some(held.text()),
                clock: clock_of(at),
                device: me,
            });
        }
        for (member, held) in &shown.members {
            let added = clock_of(held.at);
            let removed: i64 = self
                .tx
                .prepare_cached(
                    "SELECT coalesce(max(removed), 0) FROM sync_members
                     WHERE entity = ?1 AND id = ?2 AND member = ?3",
                )?
                .query_row([entity.as_str(), id, member], |r| r.get(0))?;
            // One that others had and took out is not added again by an old copy.
            if state.members.contains_key(member) {
                continue;
            }
            if added <= removed as u64 {
                // It goes from here too.
                met = true;
            } else {
                ops.push(Op::Member {
                    entity,
                    id: id.to_owned(),
                    member: member.clone(),
                    device: me,
                    added,
                    removed: 0,
                    value: Some(held.text()),
                });
            }
        }
        // The document with the text of the note.
        let mut text = None;
        if let Some(body) = self.body_of(entity, id)? {
            let same = match self.doc(id)? {
                Some((clock, device, doc)) if bodies.text(&doc)? == body => Some((clock, device)),
                _ => None,
            };
            let seed = start_of(id, &body);
            let has_it = same.is_some();
            text = Some(same.unwrap_or_else(|| (0, ulid_of(0, &seed))));
            if !has_it {
                ops.push(Op::Body {
                    node: id.to_owned(),
                    clock: 0,
                    device: update.index(&ulid_of(0, &seed)),
                    edited: clock_of(self.written_at(id, "body", shown.newest())?),
                    data: bodies.start(&seed, &body)?,
                });
            }
        }
        if entity == Entity::Node && !state.alive {
            self.revived.insert(id.to_owned());
        }
        if life && (!ops.is_empty() || !state.alive) {
            ops.insert(
                0,
                Op::Member {
                    entity,
                    id: id.to_owned(),
                    member: String::new(),
                    device: me,
                    added: clock_of(shown.newest()),
                    removed: 0,
                    value: None,
                },
            );
        }
        let ops = self.merged(update, ops, bodies)?;
        if let Some((clock, device)) = text {
            self.own_left(id, (clock, &device), bodies)?;
        }
        if !ops.is_empty() {
            let author = self.author_of(entity, id, &shown)?;
            let group = group_of(update, id, &author);
            update.groups[group].ops.extend(ops);
        }
        Ok(met)
    }

    /// Whether the last text a deleted note had here is the one of the state.
    fn is_text_of_state(&self, id: &str, bodies: &mut dyn Bodies) -> Result<bool> {
        let here: Option<String> = self
            .tx
            .prepare_cached(
                "SELECT body FROM history WHERE node_id = ?1 ORDER BY seq DESC LIMIT 1",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?;
        Ok(match (here, self.doc(id)?) {
            (Some(here), Some((_, _, doc))) => bodies.text(&doc)? == here,
            _ => false,
        })
    }

    /// Says a deletion again, for the edits it had seen and no other.
    fn deletion_again(&self, update: &mut Update, id: &str) -> Result<Vec<Op>> {
        let mut ops = Vec::new();
        for (device, seen) in self.take_gone(id)? {
            let known: Option<(i64, i64)> = self
                .tx
                .prepare_cached(
                    "SELECT m.added, m.removed FROM sync_members m
                     JOIN sync_devices d ON d.id = m.device
                     WHERE m.entity = 'node' AND m.id = ?1 AND m.member = '' AND d.device = ?2",
                )?
                .query_row([id, &device], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if known.is_some_and(|(added, removed)| added > removed && seen > removed as u64) {
                ops.push(Op::Member {
                    entity: Entity::Node,
                    id: id.to_owned(),
                    member: String::new(),
                    device: update.index(&device),
                    added: 0,
                    removed: seen,
                    value: None,
                });
            }
        }
        Ok(ops)
    }

    /// Says again that a node was erased for good: when this device took the space out of sync the
    /// others may not have known yet.
    fn say_purged(&self, update: &mut Update, id: &str) -> Result<()> {
        let (value, clock, device): (String, i64, String) = self
            .tx
            .prepare_cached(
                "SELECT f.value, f.clock, d.device
                 FROM sync_fields f JOIN sync_devices d ON d.id = f.device
                 WHERE f.entity = 'node' AND f.id = ?1 AND f.field = 'purged'",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let Some(held) = Held::parse(&value) else {
            return Ok(());
        };
        let device = update.index(&device);
        let author = Author {
            at: held.at,
            by: held.by,
        };
        let group = group_of(update, id, &author);
        update.groups[group].ops.push(Op::Field {
            entity: Entity::Node,
            id: id.to_owned(),
            field: "purged".into(),
            value: Some(value),
            clock: clock as u64,
            device,
        });
        Ok(())
    }

    /// When a part of a node got the value it has, by its history: a new tag does not make an old
    /// text new.
    fn written_at(&self, id: &str, part: &str, or: i64) -> Result<i64> {
        let found: Option<i64> = self
            .tx
            .prepare_cached(&format!(
                "SELECT h.changed_at FROM history h JOIN nodes n ON n.id = h.node_id
                 WHERE h.node_id = ?1 AND h.{part} = n.{part}
                     AND h.op <> 'delete' AND h.seq > coalesce(
                     (SELECT max(o.seq) FROM history o
                      WHERE o.node_id = ?1 AND o.{part} <> n.{part}), 0)
                 ORDER BY h.seq LIMIT 1"
            ))?
            .query_row([id], |r| r.get(0))
            .optional()?;
        // An import writes the history now, and the note says when it was really written.
        Ok(found.map_or(or, |at| at.min(or)))
    }
}

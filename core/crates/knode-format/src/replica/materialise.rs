//! Changes of other devices, written to the tables every reader reads.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::state::{
    LINK_SEPARATOR, Shown, capture_choice, capture_field, date, file_of, in_state, in_tables,
    shared_view_settings, value_field,
};
use super::wire::{CLOCK_STEP, Held, MAX_CLOCK};
use super::{
    Bodies, Entity, Group, Op, Replica, Source, Update, Who, account_of, is_device, keys, store,
};
use crate::others::{ask_again, folder_capture, folder_chosen, folder_unasked, has_others};
use crate::space::{
    Content, DELETED_PROPERTIES, Fields, Write, add_change_with_detail, apply_fields, delete_in,
    insert_link, insert_node, provenance_id, read_node, record, refresh_body_links, remove_link,
    resolve_waiting_links, set_tags,
};
use crate::types::ChangeOp;
use crate::{
    ChangeId, Error, FolderCapture, NodeId, Result, Timestamp, actions, link_kinds, property_keys,
    setting_keys,
};

/// The row in `changes` for what is being applied, made when something is first written.
struct Log<'g> {
    group: Option<&'g Group>,
    change: Option<ChangeId>,
}

impl Replica<'_> {
    /// Merges an update of another device and writes the result, with history rows by its
    /// authors. Local changes must have been captured first, in the same transaction. Returns
    /// `false`, and changes nothing, when it builds on changes that are not here.
    ///
    /// An update says only what its signer may: the choices about capture of their own account, and
    /// changes under names of their own devices.
    pub fn apply(
        &mut self,
        update: &Update,
        source: Source<'_>,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        if !self.captured {
            return Err(Error::Invalid(
                "the changes made here must be captured before others are applied".into(),
            ));
        }
        let signer = match source {
            Source::Update(device) => Some(device),
            Source::Snapshot => None,
        };
        // No honest device writes a clock so far past all it had seen, so what it saw is to come.
        let most = self.clock.saturating_add(CLOCK_STEP).max(MAX_CLOCK);
        if signer.is_some() && update.newest() > most {
            return Ok(false);
        }
        self.signer = signer.map(str::to_owned);
        let applied = self.apply_from(update, signer, bodies);
        self.signer = None;
        applied
    }

    fn apply_from(
        &mut self,
        update: &Update,
        signer: Option<&str>,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        self.tx.execute_batch("SAVEPOINT apply")?;
        let name = (self.name.clone(), self.renamed.clone());
        let purged = (self.purged_blobs.len(), self.purged_nodes.len());
        self.pending = false;
        for group in &update.groups {
            let mut touched = BTreeSet::new();
            let may = |op: &&Op| signer.is_none_or(|device| may_say(op, account_of(device)));
            for op in group.ops.iter().filter(may) {
                touched.extend(self.merge(op, &update.devices, bodies)?);
            }
            if self.pending {
                self.tx.execute_batch("ROLLBACK TO apply; RELEASE apply")?;
                self.devices.clear();
                (self.name, self.renamed) = name;
                self.purged_blobs.truncate(purged.0);
                self.purged_nodes.truncate(purged.1);
                return Ok(false);
            }
            self.materialise(&touched, Some(&head_from(group, signer)), bodies)?;
        }
        // Only a snapshot has the content of the updates of others.
        let covers = update.covers.iter().filter(|_| signer.is_none());
        for (device, seq) in covers {
            if let Some(device) = update.devices.get(*device as usize)
                && *device != self.device
                && is_device(device)
            {
                self.set_applied(&device.clone(), *seq)?;
            }
        }
        store::mark_seen(&self.tx)?;
        self.tx.execute_batch("RELEASE apply")?;
        Ok(true)
    }

    /// Writes to the tables what the state has of some things. One the tables do not take stays
    /// only in the state, and counts as left out.
    pub(super) fn materialise(
        &mut self,
        touched: &BTreeSet<(Entity, String)>,
        group: Option<&Group>,
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        let all = self.attempt(|r| r.materialise_all(touched, group, bodies))?;
        if all.is_some() {
            return Ok(());
        }
        for thing in touched {
            let one = BTreeSet::from([thing.clone()]);
            let done = self.attempt(|r| r.materialise_all(&one, group, bodies))?;
            if done.is_none() {
                let key = format!("{}{}:{}", keys::LEFT_OUT, thing.0.as_str(), thing.1);
                store::set(&self.tx, &key, Some("1"))?;
            }
        }
        Ok(())
    }

    fn materialise_all(
        &mut self,
        touched: &BTreeSet<(Entity, String)>,
        group: Option<&Group>,
        bodies: &mut dyn Bodies,
    ) -> Result<()> {
        // What the space had before sync is not written over: its turn comes in `capture_base`.
        let mut ready = BTreeSet::new();
        for thing in touched {
            if !self.in_base(thing.0, &thing.1)? {
                ready.insert(thing.clone());
            }
        }
        let touched = &ready;
        let mut log = Log {
            group: group.filter(|g| !g.action.is_empty()),
            change: None,
        };
        let of = |wanted: Entity| {
            touched
                .iter()
                .filter(move |(entity, _)| *entity == wanted)
                .map(|(_, id)| id)
        };
        for kind in of(Entity::LinkKind) {
            self.write_link_kind(kind, &mut log)?;
        }
        let mut sources: BTreeSet<String> = of(Entity::Link).cloned().collect();
        for id in of(Entity::Node) {
            if self.write_node(id, &mut log, bodies)? {
                // Links to and from it could not be there before.
                sources.extend(self.linked_with(id)?);
            }
        }
        for source in &sources {
            self.write_links(source, &mut log, true)?;
        }
        for id in of(Entity::View) {
            self.write_view(id, &mut log)?;
        }
        if of(Entity::Folder).next().is_some() {
            self.write_folders(&mut log)?;
        }
        for key in of(Entity::Setting) {
            self.write_setting(key, &mut log)?;
        }
        if of(Entity::Space).next().is_some()
            && let Some(name) = in_state(&self.tx, Entity::Space, "")?.text("name")
            && name != self.name
        {
            self.name.clone_from(&name);
            self.renamed = Some(name);
        }
        Ok(())
    }

    fn author(&self, by: &Who) -> Result<i64> {
        provenance_id(&self.tx, &by.provenance())
    }

    /// The change to record under: the one of the group, made once, or `None` when the group
    /// has none of its own.
    fn change(&self, log: &mut Log<'_>) -> Result<Option<Write>> {
        let Some(group) = log.group else {
            return Ok(None);
        };
        let prov = self.author(&group.by)?;
        let now = Timestamp(group.at);
        if let Some(change) = log.change {
            return Ok(Some(Write { prov, now, change }));
        }
        // A change too big for one update comes in several: they are the same change.
        let known: Option<ChangeId> = self
            .tx
            .prepare_cached(
                "SELECT s.change_id FROM sync_changes s JOIN changes c ON c.id = s.change_id
                 WHERE s.uid = ?1",
            )?
            .query_row([&group.uid], |r| r.get(0))
            .optional()?;
        let change = match known {
            Some(change) => change,
            None => {
                let undoes = self.change_named(&group.undoes)?;
                let detail = if group.detail.is_empty() {
                    "{}"
                } else {
                    &group.detail
                };
                let change = add_change_with_detail(
                    &self.tx,
                    now,
                    prov,
                    &group.action,
                    &group.subject,
                    undoes,
                    detail,
                )?;
                self.tx.execute(
                    "INSERT OR REPLACE INTO sync_changes (uid, change_id) VALUES (?1, ?2)",
                    params![group.uid, change],
                )?;
                change
            }
        };
        log.change = Some(change);
        Ok(Some(Write { prov, now, change }))
    }

    /// The change here that every device knows by a name.
    fn change_named(&self, uid: &str) -> Result<Option<ChangeId>> {
        let Some((device, number)) = uid.split_once(':') else {
            return Ok(None);
        };
        let found: Option<ChangeId> = self
            .tx
            .query_row(
                "SELECT change_id FROM sync_changes WHERE uid = ?1",
                [uid],
                |r| r.get(0),
            )
            .optional()?;
        let id = match found {
            Some(id) => Some(id),
            None if device == self.device => number.parse().ok(),
            None => None,
        };
        let Some(id) = id else { return Ok(None) };
        Ok(self
            .tx
            .prepare_cached("SELECT 1 FROM changes WHERE id = ?1")?
            .exists([id])?
            .then_some(id))
    }

    /// The change to record a node's version under.
    fn node_change(
        &self,
        log: &mut Log<'_>,
        action: &str,
        id: &str,
        shown: &Shown,
    ) -> Result<Write> {
        if let Some(write) = self.change(log)? {
            return Ok(write);
        }
        let (at, by) = shown
            .fields
            .get("updated")
            .map_or((0, Who::knode()), |h| (h.at, h.by.clone()));
        let prov = self.author(&by)?;
        let now = Timestamp(at);
        let change = add_change_with_detail(&self.tx, now, prov, action, id, None, "{}")?;
        // Whoever it was, it was not written here now.
        if let Some(signer) = &self.signer {
            self.tx.execute(
                "INSERT OR IGNORE INTO sync_changes (uid, change_id) VALUES (?1, ?2)",
                params![format!("{signer}:state-{change}"), change],
            )?;
            return Ok(Write { prov, now, change });
        }
        self.tx.execute(
            "INSERT OR IGNORE INTO sync_changes (uid, change_id)
             SELECT d.device || ':state-' || ?2, ?2 FROM sync_fields f
             JOIN sync_devices d ON d.id = f.device
             WHERE f.entity = 'node' AND f.id = ?1 AND f.field = 'updated'",
            params![id, change],
        )?;
        Ok(Write { prov, now, change })
    }

    /// Writes a node as the state has it. Returns whether it is new in the tables.
    /// Leaves in Recently Deleted the text a note had when all had deleted it: this device may
    /// have shown an older one.
    fn deleted_with(&self, id: &str, bodies: &mut dyn Bodies) -> Result<()> {
        let Some((_, _, doc)) = self.doc(id)? else {
            return Ok(());
        };
        self.tx
            .prepare_cached(
                "INSERT INTO history (node_id, op, changed_at, changed_by, kind, title, body, tags,
                                      change_id)
                 SELECT node_id, op, changed_at, changed_by, kind, title, ?2, tags, change_id
                 FROM (SELECT * FROM history WHERE node_id = ?1 ORDER BY seq DESC LIMIT 1)
                 WHERE op = 'delete' AND body <> ?2",
            )?
            .execute(params![id, bodies.text(&doc)?])?;
        Ok(())
    }

    fn has_history(&self, id: &str) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM history WHERE node_id = ?1)";
        let mut stmt = self.tx.prepare_cached(sql)?;
        Ok(stmt.query_row([id], |r| r.get(0))?)
    }

    fn write_node(
        &mut self,
        key: &str,
        log: &mut Log<'_>,
        bodies: &mut dyn Bodies,
    ) -> Result<bool> {
        let id = NodeId::parse(key)?;
        let current = read_node(&self.tx, &id)?;
        if self.is_purged(key)? {
            // What was here is in Recently Deleted by now. The record that it was erased stays, as on the device that did it.
            self.change(log)?;
            return Ok(false);
        }
        let shown = in_state(&self.tx, Entity::Node, key)?;
        if !shown.alive {
            if let Some(node) = current {
                let write = self.node_change(log, actions::NODE_DELETE, key, &shown)?;
                delete_in(&self.tx, &id, &node.title, &write)?;
            }
            self.deleted_with(key, bodies)?;
            // Its files too, so whoever restores it here does not take one out without knowing.
            if self.has_history(key)? {
                self.write_attachments(key, &shown, log)?;
            }
            return Ok(false);
        }
        let (Some(kind), Some(title)) = (shown.text("kind"), shown.text("title")) else {
            return Ok(false);
        };
        let body = match self.doc(key)? {
            Some((_, _, doc)) => bodies.text(&doc)?,
            None => String::new(),
        };
        let content = Content {
            kind,
            title,
            body,
            tags: shown
                .members
                .keys()
                .filter(|m| file_of(m).is_none())
                .cloned()
                .collect(),
        };
        let stamp = |field: &str| {
            shown
                .fields
                .get(field)
                .map_or((0, Who::knode()), |h| (h.at, h.by.clone()))
        };
        let (created_at, created_by) = stamp("created");
        let (updated_at, updated_by) = stamp("updated");
        let created_by = self.author(&created_by)?;
        let updated_by = self.author(&updated_by)?;
        let new = current.is_none();
        match current {
            None => {
                // A copy of one erased elsewhere, which a twin of this package restored: here too
                // it is from now on a note like any other.
                self.tx
                    .execute("DELETE FROM sync_aside WHERE node_id = ?1", [key])?;
                insert_node(
                    &self.tx,
                    &id,
                    &content,
                    (Timestamp(created_at), created_by),
                    updated_by,
                    Timestamp(updated_at),
                )?;
                let write = self.node_change(log, actions::NODE_CREATE, key, &shown)?;
                record(
                    &self.tx,
                    &id,
                    ChangeOp::Create,
                    write.prov,
                    write.now,
                    write.change,
                    None,
                )?;
            }
            Some(node) => {
                let fields = Fields::to(&node, &content);
                if !fields.is_empty() {
                    let write = self.node_change(log, actions::NODE_UPDATE, key, &shown)?;
                    apply_fields(&self.tx, &id, &fields, &write)?;
                    if node.title != content.title {
                        resolve_waiting_links(
                            &self.tx,
                            &id,
                            &content.title,
                            write.prov,
                            write.now,
                        )?;
                    }
                    record(
                        &self.tx,
                        &id,
                        ChangeOp::Update,
                        write.prov,
                        write.now,
                        write.change,
                        None,
                    )?;
                }
            }
        }
        self.tx.execute(
            "UPDATE nodes SET created_at = ?2, created_by = ?3, updated_at = ?4, updated_by = ?5
             WHERE id = ?1",
            params![key, created_at, created_by, updated_at, updated_by],
        )?;
        // Two devices that tagged it at once: the set is the same whatever the history says.
        set_tags(&self.tx, &id, &content.tags)?;
        self.write_properties(key, &shown)?;
        self.write_attachments(key, &shown, log)?;
        Ok(new)
    }

    fn write_properties(&self, id: &str, shown: &Shown) -> Result<()> {
        let now = in_tables(&self.tx, Entity::Node, id, "")?.unwrap_or_default();
        for (field, held) in &shown.fields {
            let (Some(key), Some(value)) = (field.strip_prefix("p:"), held.v.as_str()) else {
                continue;
            };
            if now.fields.get(field).is_some_and(|h| h.v == held.v) {
                continue;
            }
            self.tx
                .prepare_cached(
                    "INSERT INTO properties (node_id, key, value, updated_at, updated_by)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (node_id, key) DO UPDATE SET value = excluded.value,
                         updated_at = excluded.updated_at, updated_by = excluded.updated_by",
                )?
                .execute(params![id, key, value, held.at, self.author(&held.by)?])?;
        }
        for field in now.fields.keys() {
            if let Some(key) = field.strip_prefix("p:")
                && !shown.fields.contains_key(field)
            {
                self.tx.execute(
                    "DELETE FROM properties WHERE node_id = ?1 AND key = ?2",
                    [id, key],
                )?;
            }
        }
        Ok(())
    }

    /// Gives the files of a node the names the state gives them.
    pub(super) fn refile(&self, id: &str) -> Result<()> {
        let shown = in_state(&self.tx, Entity::Node, id)?;
        let mut log = Log {
            group: None,
            change: None,
        };
        if read_node(&self.tx, &NodeId::parse(id)?)?.is_some() {
            self.write_attachments(id, &shown, &mut log)?;
        }
        Ok(())
    }

    fn write_attachments(&self, id: &str, shown: &Shown, log: &mut Log<'_>) -> Result<()> {
        let now: BTreeMap<String, String> = {
            let mut stmt = self
                .tx
                .prepare_cached("SELECT name, hash FROM attachments WHERE node_id = ?1")?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let wanted = shown.files();
        let hash_of = |member: &str| file_of(member).map(|(_, hash)| hash.to_owned());
        for (name, hash) in &now {
            if wanted.get(name).and_then(|m| hash_of(m)).as_ref() != Some(hash) {
                self.change(log)?;
                self.tx.execute(
                    "DELETE FROM attachments WHERE node_id = ?1 AND name = ?2",
                    [id, name],
                )?;
            }
        }
        for (name, member) in &wanted {
            let (Some(hash), Some(held)) = (hash_of(member), shown.members.get(member)) else {
                continue;
            };
            let (Some(size), Some(media)) = (
                held.v.get(0).and_then(Value::as_i64).filter(|s| *s >= 0),
                held.v.get(1).and_then(Value::as_str),
            ) else {
                continue;
            };
            if now.get(name) == Some(&hash) {
                continue;
            }
            self.change(log)?;
            let prov = self.author(&held.by)?;
            self.tx.execute(
                "INSERT OR IGNORE INTO blobs (hash, size, media_type, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![hash, size, media, held.at, prov],
            )?;
            self.tx.execute(
                "INSERT INTO attachments (node_id, name, hash, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, name, hash, held.at, prov],
            )?;
        }
        Ok(())
    }

    /// A node and the nodes with a link to it, as the state has them.
    fn linked_with(&self, id: &str) -> Result<Vec<String>> {
        let mut stmt = self.tx.prepare_cached(
            "SELECT DISTINCT id FROM sync_members
             WHERE entity = 'link' AND substr(member, -26) = ?1
             UNION SELECT ?1",
        )?;
        let rows = stmt.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Puts back the links of the nodes that came back here. Deleting a node does not remove its
    /// links from the state, so every device shows them again with the node.
    pub(super) fn restore_links(&mut self) -> Result<()> {
        let mut log = Log {
            group: None,
            change: None,
        };
        for id in std::mem::take(&mut self.revived) {
            for source in self.linked_with(&id)? {
                self.write_links(&source, &mut log, false)?;
            }
        }
        Ok(())
    }

    /// Writes the links made by hand from a node, as far as both ends exist. With `exactly`, the
    /// ones the state does not have go.
    fn write_links(&self, source: &str, log: &mut Log<'_>, exactly: bool) -> Result<()> {
        let from = NodeId::parse(source)?;
        let exists = |id: &str| {
            self.tx
                .prepare_cached("SELECT 1 FROM nodes WHERE id = ?1")?
                .exists([id])
        };
        if !exists(source)? || self.in_base(Entity::Link, source)? {
            return Ok(());
        }
        let shown = in_state(&self.tx, Entity::Link, source)?;
        let now = in_tables(&self.tx, Entity::Link, source, "")?.unwrap_or_default();
        for member in now
            .members
            .keys()
            .filter(|m| exactly && !shown.members.contains_key(*m))
        {
            let Some((kind, target)) = member.split_once(LINK_SEPARATOR) else {
                continue;
            };
            match self.change(log)? {
                Some(write) => {
                    remove_link(&self.tx, &from, kind, &NodeId::parse(target)?, write.change)?;
                }
                None => {
                    self.tx.execute(
                        "DELETE FROM links WHERE source_id = ?1 AND kind = ?2 AND target_id = ?3",
                        [source, kind, target],
                    )?;
                }
            }
        }
        for (member, held) in &shown.members {
            let Some((kind, target)) = member.split_once(LINK_SEPARATOR) else {
                continue;
            };
            if now.members.contains_key(member) || !exists(target)? {
                continue;
            }
            let prov = self.author(&held.by)?;
            match self.change(log)? {
                Some(write) => {
                    insert_link(&self.tx, &from, kind, &NodeId::parse(target)?, &write)?;
                    self.tx.execute(
                        "UPDATE links SET created_at = ?4, created_by = ?5
                         WHERE source_id = ?1 AND kind = ?2 AND target_id = ?3",
                        params![source, kind, target, held.at, prov],
                    )?;
                }
                None => {
                    self.tx.execute(
                        "INSERT INTO links (source_id, kind, target_id, created_at, created_by)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![source, kind, target, held.at, prov],
                    )?;
                }
            }
        }
        Ok(())
    }

    fn write_link_kind(&self, kind: &str, log: &mut Log<'_>) -> Result<()> {
        let shown = in_state(&self.tx, Entity::LinkKind, kind)?;
        let now = in_tables(&self.tx, Entity::LinkKind, kind, "")?.unwrap_or_default();
        let row = shown.fields.get("row");
        if row.map(|h| &h.v) == now.fields.get("row").map(|h| &h.v) {
            return Ok(());
        }
        self.change(log)?;
        let Some(held) = row else {
            self.tx
                .execute("DELETE FROM link_kinds WHERE kind = ?1", [kind])?;
            return Ok(());
        };
        let text = |i: usize| held.v.get(i).and_then(Value::as_str).unwrap_or_default();
        let fits = |t: &str, least: usize| (least..=64).contains(&t.chars().count());
        if !fits(text(0), 1) || !fits(text(1), 0) || !["directed", "symmetric"].contains(&text(2)) {
            return Ok(());
        }
        self.tx.execute(
            "INSERT INTO link_kinds (kind, label, inverse_label, direction, description,
                                     created_at, created_by, updated_at, updated_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6, ?7)
             ON CONFLICT (kind) DO UPDATE SET label = excluded.label,
                 inverse_label = excluded.inverse_label, direction = excluded.direction,
                 description = excluded.description, updated_at = excluded.updated_at,
                 updated_by = excluded.updated_by",
            params![
                kind,
                text(0),
                text(1),
                text(2),
                text(3),
                held.at,
                self.author(&held.by)?
            ],
        )?;
        Ok(())
    }

    fn write_setting(&self, key: &str, log: &mut Log<'_>) -> Result<()> {
        let field = value_field(key, self.account());
        let shown = in_state(&self.tx, Entity::Setting, key)?.text(&field);
        let now = in_tables(&self.tx, Entity::Setting, key, "")?
            .unwrap_or_default()
            .text(&field);
        if shown == now {
            return Ok(());
        }
        self.change(log)?;
        // Without a value it is on.
        let on = |value: &Option<String>| value.as_ref().is_none_or(|v| v == "on");
        if key == setting_keys::CAPTURE_ENABLED && on(&shown) != on(&now) {
            ask_again(&self.tx)?;
        }
        match shown {
            Some(value) => self.tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                [key, &value],
            )?,
            None => self
                .tx
                .execute("DELETE FROM settings WHERE key = ?1", [key])?,
        };
        Ok(())
    }

    /// Writes the project folders. When two devices added the same one, the oldest id is the
    /// folder everywhere.
    fn write_folders(&self, log: &mut Log<'_>) -> Result<()> {
        let waiting = "SELECT EXISTS (SELECT 1 FROM sync_base WHERE entity = 'folder')";
        if self.tx.query_row(waiting, [], |r| r.get(0))? {
            return Ok(());
        }
        let mine = capture_field(self.account());
        let others = has_others(&self.tx)?;
        // What the person chose for a folder, also when it was added twice.
        let mut chosen: BTreeMap<(String, String), Held> = BTreeMap::new();
        let mut wanted: BTreeMap<(String, String), (String, Shown)> = BTreeMap::new();
        for (id, shown) in self.folders_in_state()? {
            if let (Some(kind), Some(path)) = (shown.text("kind"), shown.text("path"))
                && super::state::folder_travels(&kind, &path)
            {
                if let Some(held) = shown.fields.get(&mine) {
                    let first = chosen.entry((kind.clone(), path.clone()));
                    first.or_insert_with(|| held.clone());
                }
                wanted.entry((kind, path)).or_insert((id, shown));
            }
        }
        let rows: Vec<(String, String, String)> = {
            let mut stmt = self
                .tx
                .prepare_cached("SELECT id, kind, path FROM folders")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (id, kind, path) in rows {
            let keep = !super::state::folder_travels(&kind, &path)
                || wanted.get(&(kind, path)).is_some_and(|(w, _)| *w == id);
            if !keep {
                self.change(log)?;
                self.tx
                    .execute("DELETE FROM folders WHERE id = ?1", [&id])?;
            }
        }
        for ((kind, path), (id, shown)) in wanted {
            let now = in_tables(&self.tx, Entity::Folder, &id, "")?.unwrap_or_default();
            let rules = shown.text("rules").unwrap_or_else(|| "{}".into());
            let held = chosen.get(&(kind.clone(), path.clone()));
            let was_on = self.captures(&id)?;
            let is =
                |capture: &str| held.is_some_and(|h| h.v == capture_choice(capture, &path, &rules));
            // Off as the person said, whatever the folder takes now.
            let off = held.is_some_and(|h| h.v[0] == "off");
            // With other people in the space, what arrives never turns it on here, nor makes it
            // take more.
            let same = || {
                now.text("rules")
                    .is_some_and(|now| takes_no_more(&now, &rules))
            };
            let on = is("on") && (!others || (was_on && same()));
            let unasked = !on && !off;
            let capture = if on { "on" } else { "off" };
            let known = now.alive
                && was_on == on
                && now.text("rules").as_ref() == Some(&rules)
                && (folder_capture(&self.tx, &id)? == Some(FolderCapture::Unasked)) == unasked;
            if known {
                continue;
            }
            self.change(log)?;
            let stamp = |field: &str| -> Result<(i64, i64)> {
                match shown.fields.get(field) {
                    Some(held) => Ok((held.at, self.author(&held.by)?)),
                    None => Ok((0, self.author(&Who::knode())?)),
                }
            };
            let created = stamp("created")?;
            let updated = stamp("rules")?.max(stamp(&mine)?);
            self.tx.execute(
                "INSERT INTO folders (id, kind, path, capture, rules, created_at, created_by,
                                      updated_at, updated_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (id) DO UPDATE SET capture = excluded.capture,
                     rules = excluded.rules, updated_at = excluded.updated_at,
                     updated_by = excluded.updated_by",
                params![
                    id, kind, path, capture, rules, created.0, created.1, updated.0, updated.1
                ],
            )?;
            match unasked {
                true => folder_unasked(&self.tx, &id)?,
                false => folder_chosen(&self.tx, &id, was_on, on)?,
            }
        }
        Ok(())
    }

    /// Whether a folder of the tables takes conversations.
    fn captures(&self, id: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM folders WHERE id = ?1 AND capture = 'on'";
        Ok(self.tx.prepare_cached(sql)?.exists([id])?)
    }

    fn write_view(&self, id: &str, log: &mut Log<'_>) -> Result<()> {
        let shown = in_state(&self.tx, Entity::View, id)?;
        let now = in_tables(&self.tx, Entity::View, id, "")?.unwrap_or_default();
        if !shown.alive {
            if now.alive {
                self.change(log)?;
                self.tx.execute("DELETE FROM views WHERE id = ?1", [id])?;
            }
            return Ok(());
        }
        let same = |field: &str| {
            now.fields.get(field).map(|h| &h.v) == shown.fields.get(field).map(|h| &h.v)
        };
        if !(now.alive && ["kind", "name", "node", "settings"].into_iter().all(same)) {
            let Some(kind) = shown.text("kind") else {
                return Ok(());
            };
            let node = shown.text("node");
            // A node has one canvas: of two made at once, the oldest id is it everywhere.
            if let Some(node) = &node {
                let other: Option<String> = self
                    .tx
                    .query_row(
                        "SELECT id FROM views WHERE node_id = ?1 AND id <> ?2",
                        [node.as_str(), id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match other {
                    // It was here before sync: this one waits until it is in the state.
                    Some(other) if self.in_base(Entity::View, &other)? => {
                        self.tx.execute(
                            "INSERT OR IGNORE INTO sync_base (entity, id) VALUES ('view', ?1)",
                            [id],
                        )?;
                        return Ok(());
                    }
                    Some(other) if other.as_str() < id => return Ok(()),
                    Some(other) => {
                        self.tx
                            .execute("DELETE FROM views WHERE id = ?1", [other])?;
                    }
                    None => {}
                }
            }
            self.change(log)?;
            let old: Option<String> = self
                .tx
                .query_row("SELECT settings FROM views WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()?;
            // Where this device was looking stays its own.
            let viewport = old
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v.get("viewport").cloned());
            let mut settings: Value = serde_json::from_str(&shared_view_settings(
                &shown.text("settings").unwrap_or_default(),
            ))
            .unwrap_or_default();
            if let (Some(object), Some(viewport)) = (settings.as_object_mut(), viewport) {
                object.insert("viewport".into(), viewport);
            }
            let stamp = |field: &str| -> Result<(i64, i64)> {
                match shown.fields.get(field) {
                    Some(held) => Ok((held.at, self.author(&held.by)?)),
                    None => Ok((0, self.author(&Who::knode())?)),
                }
            };
            let created = stamp("created")?;
            let updated = stamp("settings")?.max(stamp("name")?);
            self.tx.execute(
                "INSERT INTO views (id, kind, name, node_id, settings, created_at, created_by,
                                    updated_at, updated_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name,
                     node_id = excluded.node_id, settings = excluded.settings,
                     updated_at = excluded.updated_at, updated_by = excluded.updated_by",
                params![
                    id,
                    kind,
                    shown.text("name").unwrap_or_default(),
                    node,
                    settings.to_string(),
                    created.0,
                    created.1,
                    updated.0,
                    updated.1
                ],
            )?;
        }
        for field in now.fields.keys().filter(|f| !shown.fields.contains_key(*f)) {
            if let Some(group) = field.strip_prefix("g:") {
                self.tx
                    .execute("DELETE FROM view_groups WHERE id = ?1", [group])?;
            } else if let Some(node) = field.strip_prefix("p:") {
                self.tx.execute(
                    "DELETE FROM positions WHERE view_id = ?1 AND node_id = ?2",
                    [id, node],
                )?;
            }
        }
        for (field, held) in &shown.fields {
            if let Some(group) = field.strip_prefix("g:")
                && !same(field)
            {
                self.write_group(id, group, held)?;
            }
        }
        for (field, held) in &shown.fields {
            if let Some(node) = field.strip_prefix("p:")
                && !same(field)
            {
                self.write_position(id, node, held)?;
            }
        }
        Ok(())
    }

    fn write_group(&self, view: &str, group: &str, held: &Held) -> Result<()> {
        let at = |i| number(&held.v, i);
        let (Some(x), Some(y), Some(width), Some(height)) = (at(1), at(2), at(3), at(4)) else {
            return Ok(());
        };
        if group.len() != 26 || width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        self.tx.execute(
            "INSERT INTO view_groups (id, view_id, label, x, y, width, height, display,
                                      updated_at, updated_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (id) DO UPDATE SET label = excluded.label, x = excluded.x,
                 y = excluded.y, width = excluded.width, height = excluded.height,
                 display = excluded.display, updated_at = excluded.updated_at,
                 updated_by = excluded.updated_by",
            params![
                group,
                view,
                held.v.get(0).and_then(Value::as_str).unwrap_or_default(),
                x,
                y,
                width,
                height,
                display(&held.v, 5),
                held.at,
                self.author(&held.by)?
            ],
        )?;
        Ok(())
    }

    fn write_position(&self, view: &str, node: &str, held: &Held) -> Result<()> {
        let at = |i| number(&held.v, i);
        let (Some(x), Some(y)) = (at(0), at(1)) else {
            return Ok(());
        };
        let size = match (at(2), at(3)) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w, h)),
            _ => None,
        };
        if NodeId::parse(node).is_err() {
            return Ok(());
        }
        self.tx.execute(
            "INSERT INTO positions (view_id, node_id, x, y, width, height, z, display, group_id,
                                    updated_at, updated_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                     (SELECT id FROM view_groups WHERE id = ?9), ?10, ?11)
             ON CONFLICT (view_id, node_id) DO UPDATE SET x = excluded.x, y = excluded.y,
                 width = excluded.width, height = excluded.height, z = excluded.z,
                 display = excluded.display, group_id = excluded.group_id,
                 updated_at = excluded.updated_at, updated_by = excluded.updated_by",
            params![
                view,
                node,
                x,
                y,
                size.map(|s| s.0),
                size.map(|s| s.1),
                held.v.get(4).and_then(Value::as_i64).unwrap_or(0),
                display(&held.v, 5),
                held.v.get(6).and_then(Value::as_str),
                held.at,
                self.author(&held.by)?
            ],
        )?;
        Ok(())
    }

    /// Works out again where the `[[links]]` that a change of names, paths or bodies may have
    /// moved point to. The result depends only on the content, so every device gets the same.
    pub(super) fn refresh_links(&mut self) -> Result<()> {
        let stale = std::mem::take(&mut self.stale);
        let mut sources = stale.nodes;
        let mut add = |sql: &str, value: &str| -> Result<()> {
            let mut stmt = self.tx.prepare_cached(sql)?;
            let rows = stmt.query_map(params![value, link_kinds::MENTIONS], |r| r.get(0))?;
            for id in rows {
                sources.insert(id?);
            }
            Ok(())
        };
        for id in &stale.names {
            add(
                "SELECT source_id FROM links WHERE target_id = ?1 AND kind = ?2",
                id,
            )?;
        }
        const BY_KEY: &str = "SELECT l.source_id FROM links l JOIN nodes t ON t.id = l.target_id
             WHERE t.title_key = ?1 AND l.kind = ?2";
        const WAITING: &str =
            "SELECT source_id FROM unresolved_links WHERE target_key = ?1 AND ?2 <> ''";
        for key in &stale.keys {
            add(BY_KEY, key)?;
            add(WAITING, key)?;
        }
        if !stale.paths.is_empty() {
            // Whoever links to a file of the same name, by any path, may mean this one now.
            let wanted: BTreeSet<String> = stale.paths.iter().map(|p| file_name(p)).collect();
            let near = |sql: &str, of: &str| -> Result<Vec<String>> {
                let mut stmt = self.tx.prepare_cached(sql)?;
                let mut rows = stmt.query([of])?;
                let mut out = Vec::new();
                while let Some(r) = rows.next()? {
                    if wanted.contains(&file_name(&r.get::<_, String>(1)?)) {
                        out.push(r.get(0)?);
                    }
                }
                Ok(out)
            };
            let waiting = near(
                "SELECT source_id, target_key FROM unresolved_links WHERE ?1 = ''",
                "",
            )?;
            let same_name = near(
                "SELECT node_id, value FROM properties WHERE key = ?1",
                property_keys::MARKDOWN_PATH,
            )?;
            for id in same_name {
                add(
                    "SELECT source_id FROM links WHERE target_id = ?1 AND kind = ?2",
                    &id,
                )?;
            }
            sources.extend(waiting);
        }
        for source in sources {
            let written: Option<(i64, i64)> = self
                .tx
                .prepare_cached("SELECT updated_by, updated_at FROM nodes WHERE id = ?1")?
                .query_row([&source], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if let Some((prov, at)) = written {
                refresh_body_links(&self.tx, &NodeId::parse(&source)?, prov, Timestamp(at))?;
            }
        }
        Ok(())
    }
}

/// Whether a folder with the rules `then` takes nothing it did not take with the rules `now`.
fn takes_no_more(now: &str, then: &str) -> bool {
    let left_out = |rules: &str| -> Value {
        let rules: Value = serde_json::from_str(rules).unwrap_or_default();
        rules["exclude"].clone()
    };
    let (now, then) = (left_out(now), left_out(then));
    now == then
        || match (now.as_array(), then.as_array()) {
            (Some(now), Some(then)) => now.iter().all(|pattern| then.contains(pattern)),
            (None, _) => now.is_null(),
            _ => false,
        }
}

/// Whether an account may say this in an update: what a person wants captured, only they say.
fn may_say(op: &Op, account: &str) -> bool {
    match op {
        Op::Field {
            entity: Entity::Setting | Entity::Folder,
            field,
            ..
        } => match field.split_once(':') {
            Some(("v" | "capture", whose)) => whose == account,
            _ => true,
        },
        _ => true,
    }
}

/// What a change says of itself, as far as it is believed: its name is one of its signer, and its
/// details are a JSON object. A snapshot has the state and no changes.
fn head_from(group: &Group, signer: Option<&str>) -> Group {
    let mut head = group.clone_head();
    let Some(signer) = signer else {
        head.action.clear();
        return head;
    };
    let named = head.uid.rsplit_once(':').map(|(device, _)| device);
    if !named.is_some_and(|d| is_device(d) && account_of(d) == account_of(signer)) {
        head.uid = format!("{signer}:as-{}", head.uid.replace(':', "-"));
    }
    head.at = date(head.at);
    let mut detail: Value = serde_json::from_str(&head.detail).unwrap_or_default();
    head.detail = match detail.as_object_mut() {
        Some(object) => {
            // Each device keeps these itself when it deletes the node.
            object.remove(DELETED_PROPERTIES);
            detail.to_string()
        }
        None => "{}".into(),
    };
    head
}

/// The last part of a path as links are compared, without `.md`.
fn file_name(path: &str) -> String {
    let key = knode_md::title_key(path);
    let name = key.rsplit('/').next().unwrap_or(&key);
    name.strip_suffix(".md").unwrap_or(name).to_owned()
}

fn number(value: &Value, index: usize) -> Option<f64> {
    value
        .get(index)?
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
}

fn display(value: &Value, index: usize) -> &'static str {
    match value.get(index).and_then(Value::as_str) {
        Some("collapsed") => "collapsed",
        _ => "open",
    }
}

//! One thing seen two ways, as the tables show it and as the replicated state has it, and how
//! pieces of other devices merge into that state.

use std::collections::{BTreeMap, BTreeSet, btree_map};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::store::{applied, forget_waiting};
use super::wire::{Held, LAST_CLOCK, is_device};
use super::{Bodies, Entity, Op, Replica, SHARED_SETTINGS, Update, Who};
use crate::attachments::fit;
use crate::others::folder_capture;
use crate::space::{check_link_kind, check_name, check_property_key, check_title, clean_tags};
use crate::{FolderCapture, NodeId, Result, folder_kinds, link_kinds, setting_keys};

/// Between the kind and the target of a link in the name of its member.
pub(super) const LINK_SEPARATOR: char = '\u{1f}';

/// Before the name and the hash of an attached file in the name of its member. No tag has it.
const FILE: char = '\u{1f}';

/// The member of a node for a file attached to it. Its value is the size and the media type.
pub(super) fn file_member(name: &str, hash: &str) -> String {
    format!("{FILE}{hash}{FILE}{name}")
}

/// The name and the hash of the file a member of a node is, or `None` for a tag.
pub(super) fn file_of(member: &str) -> Option<(&str, &str)> {
    let (hash, name) = member.strip_prefix(FILE)?.split_once(FILE)?;
    Some((name, hash))
}

/// A ULID made of a time and a text, always the same.
pub(super) fn ulid_of(ms: u64, text: &str) -> String {
    let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
    let random = hash[..16]
        .iter()
        .fold(0u128, |n, byte| n << 8 | u128::from(*byte));
    ulid::Ulid::from_parts(ms, random).to_string()
}

/// The values and members of one thing.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Shown {
    pub alive: bool,
    pub fields: BTreeMap<String, Held>,
    pub members: BTreeMap<String, Held>,
}

impl Shown {
    pub fn text(&self, field: &str) -> Option<String> {
        self.fields.get(field)?.v.as_str().map(str::to_owned)
    }

    /// When it was last written, as far as its values say.
    pub fn newest(&self) -> i64 {
        let all = self.fields.values().chain(self.members.values());
        all.map(|h| h.at).max().unwrap_or(0)
    }

    /// The files attached to a node, by the name each one has in the tables, with its member. A
    /// note keeps every file that was attached to it: of several with the same name the first
    /// keeps it, and the others get part of their hash in theirs, the same on every device.
    pub fn files(&self) -> BTreeMap<String, String> {
        let mut found: Vec<(&str, i64, &str, &String)> = self
            .members
            .iter()
            .filter_map(|(m, held)| file_of(m).map(|(name, hash)| (name, held.at, hash, m)))
            .collect();
        found.sort_unstable();
        let mut out = BTreeMap::new();
        let mut late = Vec::new();
        for (name, _, hash, member) in found {
            if out.contains_key(name) {
                late.push((name, hash, member));
            } else {
                out.insert(name.to_owned(), member.clone());
            }
        }
        for (name, hash, member) in late {
            for part in [8, 64] {
                let other = fit(name, &format!(" ({})", hash.get(..part).unwrap_or(hash)));
                if let btree_map::Entry::Vacant(free) = out.entry(other) {
                    free.insert(member.clone());
                    break;
                }
            }
        }
        out
    }
}

/// Whether a kind of thing is created and deleted, rather than only having values.
pub(super) fn has_life(entity: Entity) -> bool {
    matches!(entity, Entity::Node | Entity::View | Entity::Folder)
}

/// The field of a node that says it was erased for good.
pub(super) const PURGE: &str = "purged";

/// Whether a node was erased for good.
const PURGED: &str = "SELECT 1 FROM sync_fields
     WHERE entity = 'node' AND id = ?1 AND field = 'purged'";

const BY: &str = "p.actor_kind, p.actor, p.session, p.source";

fn who(row: &Row<'_>, at: usize) -> rusqlite::Result<Who> {
    Ok(Who(
        row.get(at)?,
        row.get(at + 1)?,
        row.get(at + 2)?,
        row.get(at + 3)?,
    ))
}

/// A number exactly as it is: JSON numbers may lose the last bit when read back.
fn exact(number: Option<f64>) -> Value {
    number.map_or(Value::Null, |n| Value::String(format!("{n:?}")))
}

/// Whether a folder means something on another machine: a project under the home folder.
pub(super) fn folder_travels(kind: &str, path: &str) -> bool {
    kind == folder_kinds::PROJECT && (path == "~" || path.starts_with("~/"))
}

/// What a folder of the state takes, and who chose it: the choice of a person is theirs alone, and
/// is about the folder as it was when they made it.
pub(super) fn capture_choice(capture: &str, path: &str, rules: &str) -> Value {
    let rules: Value = serde_json::from_str(rules).unwrap_or_default();
    json!([capture, path, rules["exclude"]])
}

/// The field with the capture of a folder one account chose.
pub(super) fn capture_field(account: &str) -> String {
    format!("capture:{account}")
}

/// The field with the value of a setting: whether conversations are captured is for each person
/// to say.
pub(super) fn value_field(key: &str, account: &str) -> String {
    match key {
        setting_keys::CAPTURE_ENABLED => format!("v:{account}"),
        _ => "v".into(),
    }
}

fn account(conn: &Connection) -> Result<String> {
    let device = super::store::get(conn, super::keys::DEVICE)?.unwrap_or_default();
    Ok(super::account_of(&device).to_owned())
}

/// The settings of a view without where this device was looking.
pub(super) fn shared_view_settings(settings: &str) -> String {
    let mut value: Value = serde_json::from_str(settings).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.remove("viewport");
    }
    value.to_string()
}

/// A thing as the tables have it, or `None` when it is not replicated.
pub(super) fn in_tables(
    conn: &Connection,
    entity: Entity,
    id: &str,
    name: &str,
) -> Result<Option<Shown>> {
    let mut out = Shown {
        alive: true,
        ..Shown::default()
    };
    let held = |v: Value, at: i64, by: Who| Held { v, at, by };
    match entity {
        Entity::Node => {
            let row = conn
                .prepare_cached(
                    "SELECT n.kind, n.title, n.created_at, n.updated_at,
                            c.actor_kind, c.actor, c.session, c.source,
                            u.actor_kind, u.actor, u.session, u.source
                     FROM nodes n JOIN provenance c ON c.id = n.created_by
                     JOIN provenance u ON u.id = n.updated_by WHERE n.id = ?1",
                )?
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        (r.get::<_, i64>(2)?, who(r, 4)?),
                        (r.get::<_, i64>(3)?, who(r, 8)?),
                    ))
                })
                .optional()?;
            let Some((kind, title, created, updated)) = row else {
                out.alive = false;
                // A deleted node keeps its files.
                out.members = files_here(conn, id)?;
                return Ok(Some(out));
            };
            let mut put = |field: &str, v: Value, (at, by): &(i64, Who)| {
                out.fields.insert(field.into(), held(v, *at, by.clone()));
            };
            put("kind", kind.into(), &updated);
            put("title", title.into(), &updated);
            put("created", json!([created.0, created.1]), &created);
            put("updated", json!([updated.0, updated.1]), &updated);
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT x.key, x.value, x.updated_at, {BY} FROM properties x
                 JOIN provenance p ON p.id = x.updated_by WHERE x.node_id = ?1"
            ))?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                out.fields.insert(
                    format!("p:{}", r.get::<_, String>(0)?),
                    held(r.get::<_, String>(1)?.into(), r.get(2)?, who(r, 3)?),
                );
            }
            out.members.extend(files_here(conn, id)?);
            let mut stmt = conn.prepare_cached("SELECT tag FROM tags WHERE node_id = ?1")?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                out.members
                    .insert(r.get(0)?, held(Value::Null, updated.0, updated.1.clone()));
            }
        }
        Entity::Link => {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT x.kind, x.target_id, x.created_at, {BY} FROM links x
                 JOIN provenance p ON p.id = x.created_by
                 WHERE x.source_id = ?1 AND x.kind <> ?2"
            ))?;
            let mut rows = stmt.query(params![id, link_kinds::MENTIONS])?;
            while let Some(r) = rows.next()? {
                let member = format!(
                    "{}{LINK_SEPARATOR}{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                );
                out.members
                    .insert(member, held(Value::Null, r.get(2)?, who(r, 3)?));
            }
        }
        Entity::LinkKind => {
            let row = conn
                .prepare_cached(&format!(
                    "SELECT x.label, x.inverse_label, x.direction, x.description, x.updated_at, {BY}
                     FROM link_kinds x JOIN provenance p ON p.id = x.updated_by WHERE x.kind = ?1"
                ))?
                .query_row([id], |r| {
                    let v = json!([
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?
                    ]);
                    Ok(held(v, r.get(4)?, who(r, 5)?))
                })
                .optional()?;
            out.fields.extend(row.map(|row| ("row".to_owned(), row)));
        }
        Entity::Setting => {
            if !SHARED_SETTINGS.contains(&id) {
                return Ok(None);
            }
            let value: Option<String> = conn
                .prepare_cached("SELECT value FROM settings WHERE key = ?1")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            let last = conn
                .prepare_cached(&format!(
                    "SELECT x.changed_at, {BY} FROM changes x
                     JOIN provenance p ON p.id = x.changed_by
                     WHERE x.subject = ?1 ORDER BY x.id DESC LIMIT 1"
                ))?
                .query_row([id], |r| Ok((r.get::<_, i64>(0)?, who(r, 1)?)))
                .optional()?
                .unwrap_or((0, Who::knode()));
            let field = value_field(id, &account(conn)?);
            out.fields
                .extend(value.map(|v| (field, held(v.into(), last.0, last.1))));
        }
        Entity::Space => {
            out.fields
                .insert("name".into(), held(name.into(), 0, Who::knode()));
        }
        Entity::Folder => {
            let row = conn
                .prepare_cached(&format!(
                    "SELECT x.kind, x.path, x.capture, x.rules, x.created_at, x.updated_at, {BY},
                            u.actor_kind, u.actor, u.session, u.source
                     FROM folders x JOIN provenance p ON p.id = x.created_by
                     JOIN provenance u ON u.id = x.updated_by WHERE x.id = ?1"
                ))?
                .query_row([id], |r| {
                    let text = |i| r.get::<_, String>(i);
                    Ok((
                        [text(0)?, text(1)?, text(2)?, text(3)?],
                        (r.get::<_, i64>(4)?, who(r, 6)?),
                        (r.get::<_, i64>(5)?, who(r, 10)?),
                    ))
                })
                .optional()?;
            let Some(([kind, path, capture, rules], created, updated)) = row else {
                out.alive = false;
                return Ok(Some(out));
            };
            if !folder_travels(&kind, &path) {
                return Ok(None);
            }
            let choice = capture_choice(&capture, &path, &rules);
            if folder_capture(conn, id)? != Some(FolderCapture::Unasked) {
                out.fields.insert(
                    capture_field(&account(conn)?),
                    held(choice, updated.0, updated.1.clone()),
                );
            }
            for (field, v) in [("kind", kind), ("path", path), ("rules", rules)] {
                out.fields
                    .insert(field.into(), held(v.into(), updated.0, updated.1.clone()));
            }
            out.fields.insert(
                "created".into(),
                held(json!([created.0, created.1]), created.0, created.1.clone()),
            );
        }
        Entity::View => {
            let row = conn
                .prepare_cached(&format!(
                    "SELECT x.kind, x.name, x.node_id, x.settings, x.created_at, x.updated_at, {BY},
                            u.actor_kind, u.actor, u.session, u.source
                     FROM views x JOIN provenance p ON p.id = x.created_by
                     JOIN provenance u ON u.id = x.updated_by WHERE x.id = ?1"
                ))?
                .query_row([id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                        (r.get::<_, i64>(4)?, who(r, 6)?),
                        (r.get::<_, i64>(5)?, who(r, 10)?),
                    ))
                })
                .optional()?;
            let Some((kind, name, node, settings, created, updated)) = row else {
                out.alive = false;
                return Ok(Some(out));
            };
            for (field, v) in [
                ("kind", Value::from(kind)),
                ("name", name.into()),
                ("node", node.into()),
                ("settings", shared_view_settings(&settings).into()),
            ] {
                out.fields
                    .insert(field.into(), held(v, updated.0, updated.1.clone()));
            }
            out.fields.insert(
                "created".into(),
                held(json!([created.0, created.1]), created.0, created.1.clone()),
            );
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT x.id, x.label, x.x, x.y, x.width, x.height, x.display, x.updated_at, {BY}
                 FROM view_groups x JOIN provenance p ON p.id = x.updated_by WHERE x.view_id = ?1"
            ))?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                let v = json!([
                    r.get::<_, String>(1)?,
                    exact(r.get(2)?),
                    exact(r.get(3)?),
                    exact(r.get(4)?),
                    exact(r.get(5)?),
                    r.get::<_, String>(6)?
                ]);
                out.fields.insert(
                    format!("g:{}", r.get::<_, String>(0)?),
                    held(v, r.get(7)?, who(r, 8)?),
                );
            }
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT x.node_id, x.x, x.y, x.width, x.height, x.z, x.display, x.group_id,
                        x.updated_at, {BY}
                 FROM positions x JOIN provenance p ON p.id = x.updated_by WHERE x.view_id = ?1"
            ))?;
            let mut rows = stmt.query([id])?;
            while let Some(r) = rows.next()? {
                let v = json!([
                    exact(r.get(1)?),
                    exact(r.get(2)?),
                    exact(r.get(3)?),
                    exact(r.get(4)?),
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?
                ]);
                out.fields.insert(
                    format!("p:{}", r.get::<_, String>(0)?),
                    held(v, r.get(8)?, who(r, 9)?),
                );
            }
        }
    }
    Ok(Some(out))
}

/// The files of a node as the tables show them, also of a deleted one.
fn files_here(conn: &Connection, id: &str) -> Result<BTreeMap<String, Held>> {
    let mut out = BTreeMap::new();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT x.name, x.hash, b.size, b.media_type, x.created_at, {BY}
         FROM attachments x JOIN blobs b ON b.hash = x.hash
         JOIN provenance p ON p.id = x.created_by WHERE x.node_id = ?1"
    ))?;
    let mut rows = stmt.query([id])?;
    while let Some(r) = rows.next()? {
        let member = file_member(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?);
        let v = json!([r.get::<_, i64>(2)?, r.get::<_, String>(3)?]);
        let (at, by) = (r.get(4)?, who(r, 5)?);
        out.insert(member, Held { v, at, by });
    }
    Ok(out)
}

/// A thing as the replicated state has it.
pub(super) fn in_state(conn: &Connection, entity: Entity, id: &str) -> Result<Shown> {
    let mut out = Shown {
        alive: !has_life(entity),
        ..Shown::default()
    };
    let mut stmt = conn.prepare_cached(
        "SELECT field, value FROM sync_fields
         WHERE entity = ?1 AND id = ?2 AND value IS NOT NULL",
    )?;
    let mut rows = stmt.query(params![entity.as_str(), id])?;
    while let Some(row) = rows.next()? {
        if let Some(held) = Held::parse(&row.get::<_, String>(1)?) {
            out.fields.insert(row.get(0)?, held);
        }
    }
    let mut stmt = conn.prepare_cached(
        "SELECT m.member, m.value FROM sync_members m JOIN sync_devices d ON d.id = m.device
         WHERE m.entity = ?1 AND m.id = ?2 AND m.added > m.removed
         ORDER BY m.member, m.added, d.device",
    )?;
    let mut rows = stmt.query(params![entity.as_str(), id])?;
    while let Some(row) = rows.next()? {
        let member: String = row.get(0)?;
        if member.is_empty() {
            out.alive = true;
        } else if let Some(held) = row
            .get::<_, Option<String>>(1)?
            .and_then(|v| Held::parse(&v))
        {
            out.members.insert(member, held);
        }
    }
    if matches!(entity, Entity::Folder | Entity::Setting) {
        // What someone else chose for themselves is not about this device.
        let me = account(conn)?;
        out.fields.retain(|f, _| match f.split_once(':') {
            Some(("capture" | "v", whose)) => whose == me,
            _ => true,
        });
    }
    if entity == Entity::View {
        // What an erased node left in views is erased with it.
        let mut stmt = conn.prepare_cached(PURGED)?;
        let mut gone = Vec::new();
        for node in out.fields.keys().filter_map(|f| f.strip_prefix("p:")) {
            if stmt.exists([node])? {
                gone.push(format!("p:{node}"));
            }
        }
        for field in gone {
            out.fields.remove(&field);
        }
        if let Some(node) = out.text("node") {
            out.alive &= !stmt.exists([node])?;
        }
        // A node placed in a group that is gone is in no group.
        let groups: BTreeSet<String> = out
            .fields
            .keys()
            .filter_map(|f| f.strip_prefix("g:").map(str::to_owned))
            .collect();
        for (field, held) in &mut out.fields {
            if let (true, Some(group)) = (field.starts_with("p:"), held.v.get_mut(6))
                && group.as_str().is_some_and(|g| !groups.contains(g))
            {
                *group = Value::Null;
            }
        }
    }
    Ok(out)
}

/// Whether a text is an id as it is always written.
fn is_id(text: &str) -> bool {
    NodeId::parse(text).is_ok_and(|id| id.to_string() == text)
}

/// The first millisecond of the year 0 and the last of the year 9999: what a date may be.
const DATES: std::ops::RangeInclusive<i64> = -62_167_219_200_000..=253_402_300_799_999;

/// The date of something another device sent, or the nearest one there is.
pub(super) fn date(at: i64) -> i64 {
    at.clamp(*DATES.start(), *DATES.end())
}

/// Whether a text has between `least` and `most` characters, as the tables count them: for SQLite
/// a text ends at its first NUL.
fn fits(text: &str, least: usize, most: usize) -> bool {
    !text.contains('\0') && (least..=most).contains(&text.chars().count())
}

/// Whether a text is a JSON object.
fn is_object(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object())
}

/// Whether a table takes the value of a field. What the tables check, and what is read back as
/// JSON, is checked here first.
fn value_fits(entity: Entity, id: &str, field: &str, v: &Value) -> bool {
    let text = v.as_str();
    let is = |good: &dyn Fn(&str) -> bool| text.is_some_and(good);
    match (entity, field) {
        (Entity::Node, "title") => is(&|t| check_title(t).is_ok_and(|clean| clean == t)),
        (Entity::Node, "kind") => is(&|t| check_name("node kind", t).is_ok()),
        (Entity::Node, _) if field.starts_with("p:") => {
            text.is_some() && check_property_key(&field[2..]).is_ok()
        }
        (Entity::Space, _) => is(&|t| !t.trim().is_empty()),
        (Entity::Setting, _) => match id {
            setting_keys::SPACE_ICON => is(&|t| fits(t, 1, 64)),
            _ => is(&|t| fits(t, 0, 64)),
        },
        (Entity::LinkKind, "row") => {
            let part = |i: usize| v.get(i).and_then(Value::as_str);
            part(0).is_some_and(|t| fits(t, 1, 64))
                && part(1).is_some_and(|t| fits(t, 0, 64))
                && part(2).is_some_and(|t| ["directed", "symmetric"].contains(&t))
                && part(3).is_some()
        }
        (Entity::View, "kind") => is(&|t| fits(t, 1, 64)),
        (Entity::View, "name") => text.is_some(),
        (Entity::View, "node") => v.is_null() || is(&is_id),
        (Entity::View, "settings") | (Entity::Folder, "rules") => is(&is_object),
        (Entity::View, _) if field.starts_with("p:") => is_id(&field[2..]),
        (Entity::View, _) if field.starts_with("g:") => {
            let group = &field[2..];
            group.len() == 26 && group.bytes().all(|b| b.is_ascii_alphanumeric())
        }
        (Entity::Folder, "kind" | "path") => is(&|t| !t.is_empty() && !t.contains('\0')),
        _ => true,
    }
}

/// Whether a piece may enter the state. Every device decides the same, so a piece that would
/// break a table is left out everywhere.
pub(super) fn valid(op: &Op) -> bool {
    match op {
        Op::Body {
            node,
            clock,
            edited,
            ..
        } => is_id(node) && *clock <= LAST_CLOCK && *edited <= LAST_CLOCK,
        Op::Member {
            entity,
            id,
            member,
            added,
            removed,
            value,
            ..
        } => {
            let member_ok = member.is_empty()
                || match entity {
                    Entity::Node => match file_of(member) {
                        Some((name, hash)) => {
                            let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
                            hash.len() == 64 && hash.bytes().all(hex) && fits(name, 1, 255)
                        }
                        None => clean_tags(std::slice::from_ref(member))
                            .is_ok_and(|tags| tags == [member.clone()]),
                    },
                    Entity::Link => member.split_once(LINK_SEPARATOR).is_some_and(|(k, to)| {
                        is_id(to)
                            && k != link_kinds::MENTIONS
                            && check_link_kind(k).is_ok_and(|clean| clean == k)
                    }),
                    _ => false,
                };
            is_id(id)
                && member_ok
                && *added <= LAST_CLOCK
                && *removed <= LAST_CLOCK
                && value
                    .as_ref()
                    .is_none_or(|v| Held::parse(v).is_some_and(|held| DATES.contains(&held.at)))
        }
        Op::Field {
            entity,
            id,
            field,
            value,
            clock,
            ..
        } => {
            let id_ok = match entity {
                Entity::Node | Entity::View | Entity::Folder | Entity::Link => is_id(id),
                Entity::Setting => SHARED_SETTINGS.contains(&id.as_str()),
                Entity::Space => id.is_empty(),
                Entity::LinkKind => check_link_kind(id).is_ok_and(|clean| clean == *id),
            };
            let purge = *entity == Entity::Node && field == PURGE;
            let value_ok = match value.as_deref().map(Held::parse) {
                // Never taken back, and it says nothing but who did it.
                held if purge => {
                    matches!(held, Some(Some(held)) if held.v == true && DATES.contains(&held.at))
                }
                None => true,
                Some(None) => false,
                Some(Some(held)) if !DATES.contains(&held.at) => false,
                Some(Some(held)) => value_fits(*entity, id, field, &held.v),
            };
            id_ok && value_ok && *clock <= LAST_CLOCK
        }
    }
}

/// Forgets all of a node that travels, but that it was erased.
pub(super) fn forget_state(conn: &Connection, id: &str) -> Result<()> {
    for sql in [
        "DELETE FROM sync_fields
         WHERE entity IN ('node', 'link') AND id = ?1 AND field <> 'purged'",
        "DELETE FROM sync_members WHERE entity IN ('node', 'link') AND id = ?1",
        "DELETE FROM sync_docs WHERE node_id = ?1",
        "DELETE FROM sync_left WHERE node_id = ?1",
        "DELETE FROM sync_unnamed WHERE node_id = ?1",
        "DELETE FROM sync_held WHERE node_id = ?1",
    ] {
        conn.prepare_cached(sql)?.execute([id])?;
    }
    forget_waiting(conn, id)
}

/// Whether a node was erased for good: nothing about it comes back.
pub(crate) fn is_purged(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.prepare_cached(PURGED)?.exists([id])?)
}

impl Replica<'_> {
    pub(crate) fn is_purged(&self, id: &str) -> Result<bool> {
        is_purged(&self.tx, id)
    }

    /// Merges a piece. Returns what it changed, if anything.
    pub(super) fn merge(
        &mut self,
        op: &Op,
        names: &[String],
        bodies: &mut dyn Bodies,
    ) -> Result<Option<(Entity, String)>> {
        let index = match op {
            Op::Field { device, .. } | Op::Member { device, .. } | Op::Body { device, .. } => {
                *device
            }
        };
        let Some(device) = names.get(index as usize).filter(|d| is_device(d)) else {
            return Ok(None);
        };
        if !valid(op) {
            return Ok(None);
        }
        let row = self.device_row(device)?;
        match op {
            Op::Field {
                entity,
                id,
                field,
                value,
                clock,
                ..
            } => {
                self.clock = self.clock.max(*clock);
                let purge = *entity == Entity::Node && field == PURGE;
                if matches!(entity, Entity::Node | Entity::Link) && self.is_purged(id)? && !purge {
                    return Ok(None);
                }
                if purge
                    && !self.is_purged(id)?
                    && let Some(held) = value.as_deref().and_then(Held::parse)
                {
                    // Whatever is wrong with what this device has of it stays as it is.
                    self.attempt(|r| r.set_aside(id, &held.by, bodies))?;
                }
                let changed = self
                    .tx
                    .prepare_cached(
                        "INSERT INTO sync_fields (entity, id, field, value, clock, device)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT (entity, id, field) DO UPDATE SET
                         value = excluded.value, clock = excluded.clock, device = excluded.device
                     WHERE excluded.clock > clock OR (excluded.clock = clock AND
                         (SELECT device FROM sync_devices WHERE id = excluded.device)
                         > (SELECT device FROM sync_devices WHERE id = sync_fields.device))
                         OR (excluded.clock = clock AND excluded.device = device
                             AND coalesce(excluded.value, '') > coalesce(value, ''))",
                    )?
                    .execute(params![
                        entity.as_str(),
                        id,
                        field,
                        value,
                        *clock as i64,
                        row
                    ])?;
                if purge {
                    forget_state(&self.tx, id)?;
                }
                Ok((changed > 0).then(|| (*entity, id.clone())))
            }
            Op::Member {
                entity,
                id,
                member,
                added,
                removed,
                value,
                ..
            } => {
                self.clock = self.clock.max(*added).max(*removed);
                if matches!(entity, Entity::Node | Entity::Link) && self.is_purged(id)? {
                    return Ok(None);
                }
                let changed = self.tx.prepare_cached(
                    "INSERT INTO sync_members (entity, id, member, device, added, removed, value)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT (entity, id, member, device) DO UPDATE SET
                         value = CASE
                             WHEN excluded.added > added THEN excluded.value
                             WHEN excluded.added = added AND added > 0
                                 AND coalesce(excluded.value, '') > coalesce(value, '')
                             THEN excluded.value ELSE value END,
                         added = max(added, excluded.added),
                         removed = max(removed, excluded.removed)
                     WHERE excluded.added > added OR excluded.removed > removed
                         OR (excluded.added = added AND added > 0
                             AND coalesce(excluded.value, '') > coalesce(value, ''))",
                )?
                .execute(params![
                    entity.as_str(),
                    id,
                    member,
                    row,
                    *added as i64,
                    *removed as i64,
                    value
                ])?;
                Ok((changed > 0).then(|| (*entity, id.clone())))
            }
            Op::Body {
                node,
                clock,
                edited,
                data,
                ..
            } => {
                self.clock = self.clock.max(*clock).max(*edited);
                if self.is_purged(node)? {
                    return Ok(None);
                }
                let current: Option<(u64, Vec<u8>)> = self
                    .tx
                    .prepare_cached(
                        "SELECT edited, doc FROM sync_docs
                         WHERE node_id = ?1 AND clock = ?2 AND device = ?3",
                    )?
                    .query_row(params![node, *clock as i64, row], |r| {
                        Ok((r.get::<_, i64>(0)? as u64, r.get(1)?))
                    })
                    .optional()?;
                let doc = current.as_ref().map(|(_, doc)| doc.as_slice());
                // Bytes that are not Loro updates are left out, as every device does.
                let Ok(merged) = bodies.merge(doc, data) else {
                    return Ok(None);
                };
                let Some(merged) = merged else {
                    match self.signer.clone().filter(|_| bodies.may_hold()) {
                        Some(signer) => self.hold(&signer, op, names)?,
                        None => self.pending = true,
                    }
                    return Ok(None);
                };
                let edited = current.map_or(*edited, |(before, _)| before.max(*edited));
                self.tx
                    .prepare_cached(
                        "INSERT INTO sync_docs (node_id, clock, device, edited, doc)
                         VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT (node_id, clock, device) DO UPDATE SET
                             edited = excluded.edited, doc = excluded.doc",
                    )?
                    .execute(params![node, *clock as i64, row, edited as i64, merged])?;
                // What was kept apart may build on this.
                self.tx
                    .prepare_cached("UPDATE sync_held SET due = 1 WHERE node_id = ?1")?
                    .execute([node])?;
                Ok(Some((Entity::Node, node.clone())))
            }
        }
    }

    /// The document with some changes of a text, by the name it has.
    pub fn doc_of(&self, node: &str, clock: u64, device: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .tx
            .prepare_cached(
                "SELECT s.doc FROM sync_docs s JOIN sync_devices d ON d.id = s.device
                 WHERE s.node_id = ?1 AND s.clock = ?2 AND d.device = ?3",
            )?
            .query_row(params![node, clock as i64, device], |r| r.get(0))
            .optional()?)
    }

    /// The document with the text of a node, the one edited last: its clock, the device that
    /// started it and its bytes.
    pub(super) fn doc(&self, node: &str) -> Result<Option<(u64, String, Vec<u8>)>> {
        Ok(self
            .tx
            .prepare_cached(
                "SELECT s.clock, d.device, s.doc FROM sync_docs s
                 JOIN sync_devices d ON d.id = s.device WHERE s.node_id = ?1
                 ORDER BY s.edited DESC, s.clock DESC, d.device DESC LIMIT 1",
            )?
            .query_row([node], |row| {
                Ok((row.get::<_, i64>(0)? as u64, row.get(1)?, row.get(2)?))
            })
            .optional()?)
    }

    /// Every piece of the state, to start a new device or one that was away for long.
    pub fn snapshot(&self) -> Result<Update> {
        snapshot(&self.tx)
    }
}

/// Every piece of the replicated state, and which updates of each device are in it.
pub(super) fn snapshot(conn: &Connection) -> Result<Update> {
    let mut update = Update::default();
    for (device, seq) in applied(conn)? {
        let index = update.index(&device);
        update.covers.push((index, seq));
    }
    let mut ops: BTreeMap<(Entity, String), Vec<Op>> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.entity, f.id, f.field, f.value, f.clock, d.device
             FROM sync_fields f JOIN sync_devices d ON d.id = f.device",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let Some(entity) = Entity::parse(&r.get::<_, String>(0)?) else {
                continue;
            };
            let id: String = r.get(1)?;
            ops.entry((entity, id.clone()))
                .or_default()
                .push(Op::Field {
                    entity,
                    id,
                    field: r.get(2)?,
                    value: r.get(3)?,
                    clock: r.get::<_, i64>(4)? as u64,
                    device: update.index(&r.get::<_, String>(5)?),
                });
        }
        let mut stmt = conn.prepare(
            "SELECT m.entity, m.id, m.member, m.added, m.removed, m.value, d.device
             FROM sync_members m JOIN sync_devices d ON d.id = m.device",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let Some(entity) = Entity::parse(&r.get::<_, String>(0)?) else {
                continue;
            };
            let id: String = r.get(1)?;
            ops.entry((entity, id.clone()))
                .or_default()
                .push(Op::Member {
                    entity,
                    id,
                    member: r.get(2)?,
                    added: r.get::<_, i64>(3)? as u64,
                    removed: r.get::<_, i64>(4)? as u64,
                    value: r.get(5)?,
                    device: update.index(&r.get::<_, String>(6)?),
                });
        }
        let mut stmt = conn.prepare(
            "SELECT s.node_id, s.clock, s.doc, d.device, s.edited
             FROM sync_docs s JOIN sync_devices d ON d.id = s.device",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let node: String = r.get(0)?;
            ops.entry((Entity::Node, node.clone()))
                .or_default()
                .push(Op::Body {
                    node,
                    clock: r.get::<_, i64>(1)? as u64,
                    edited: r.get::<_, i64>(4)? as u64,
                    data: r.get(2)?,
                    device: update.index(&r.get::<_, String>(3)?),
                });
        }
    }
    update.groups.push(super::Group {
        uid: String::new(),
        at: 0,
        by: Who::knode(),
        action: String::new(),
        subject: String::new(),
        undoes: String::new(),
        detail: String::new(),
        ops: ops.into_values().flatten().collect(),
    });
    Ok(update)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_purge_says_so_and_nothing_else_is_one() {
        let purge = |value: Option<&str>| Op::Field {
            entity: Entity::Node,
            id: NodeId::parse("01ARZ3NDEKTSV4RRFFQ69G5FAV")
                .unwrap()
                .to_string(),
            field: PURGE.into(),
            value: value.map(str::to_owned),
            clock: 1,
            device: 0,
        };
        assert!(valid(&purge(Some(r#"[true,1,["person","Ada","",""]]"#))));
        for bad in [
            None,
            Some("true"),
            Some("not JSON"),
            Some(r#"[null,1,["person","Ada","",""]]"#),
            Some(r#"[false,1,["person","Ada","",""]]"#),
            Some(r#"[{"seen":[]},1,["person","Ada","",""]]"#),
        ] {
            assert!(!valid(&purge(bad)), "{bad:?}");
        }
    }
}

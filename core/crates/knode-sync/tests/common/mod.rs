//! What a space can hold and all that can happen to it, for tests that compare devices.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use knode_format::{NewNode, NodeId, NodeUpdate, PositionSpec, Properties, Provenance, Space};

/// A deterministic generator, so a failure is repeated from its seed.
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % below.max(1) as u64) as usize
    }
}

pub fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// The database, past the library.
pub fn raw(space: &Space) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(space.path().join("knode.db")).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    conn
}

pub const TITLES: [&str; 5] = ["Alpha", "Beta", "ALPHA", "Gamma delta", "Über"];
pub const KEEPER: &str = "Keeper";

fn edit(space: &mut Space, id: &NodeId, by: &Provenance, update: NodeUpdate) {
    space.update_node(id, update, by).unwrap();
}

/// Does something to a space, of every kind there is. Notes named "Keep" go in `kept`: nothing
/// deletes them.
pub fn act(space: &mut Space, by: &Provenance, kept: &mut BTreeSet<NodeId>, dice: &mut Dice) {
    if dice.roll(6) == 0 {
        let text = format!("n {}", dice.roll(1000));
        let keeper = Provenance::person(KEEPER);
        let node = space.create_node(NewNode::note("Keep", text), &keeper);
        kept.insert(node.unwrap().id);
        return;
    }
    let ids: Vec<NodeId> = {
        let conn = raw(space);
        let mut stmt = conn
            .prepare("SELECT id FROM nodes WHERE title <> 'Keep' ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|id| NodeId::parse(&id.unwrap()).unwrap())
            .collect()
    };
    let title = TITLES[dice.roll(5)];
    if ids.is_empty() || dice.roll(9) == 0 {
        let body = format!("[[{}]] start", TITLES[dice.roll(5)]);
        space.create_node(NewNode::note(title, body), by).unwrap();
        return;
    }
    let id = ids[dice.roll(ids.len())];
    let to = ids[dice.roll(ids.len())];
    match dice.roll(20) {
        0..=4 => {
            let old = space.get_node(&id).unwrap().unwrap().body;
            let mut lines: Vec<String> = old.split('\n').map(str::to_owned).collect();
            let at = dice.roll(lines.len());
            let word = dice.roll(1000);
            match dice.roll(4) {
                0 => drop(lines.remove(at)),
                1 => lines[at] = format!("👩‍👩‍👧 [[{title}]] {word}"),
                _ => lines.insert(at, format!("línea {word} [[{title}|x]]")),
            }
            if dice.roll(60) == 0 {
                lines.push("word ".repeat(10_000));
            }
            let update = NodeUpdate {
                body: Some(lines.join("\n")),
                ..NodeUpdate::default()
            };
            edit(space, &id, by, update);
        }
        5 => {
            let update = NodeUpdate {
                title: Some(title.into()),
                kind: Some(["note", "project", "idea"][dice.roll(3)].into()),
                ..NodeUpdate::default()
            };
            edit(space, &id, by, update);
        }
        6 | 7 => {
            let tags = (0..4).filter(|_| dice.roll(2) == 0);
            let update = NodeUpdate {
                tags: Some(tags.map(|n| format!("t{n}")).collect()),
                ..NodeUpdate::default()
            };
            edit(space, &id, by, update);
        }
        8 => {
            let path = ["a/Alpha.md", "b/Alpha.md", "Beta.md"][dice.roll(3)];
            let mut some = Properties::new();
            some.insert("markdown.path".into(), path.into());
            some.insert("k".into(), dice.roll(9).to_string());
            space.set_properties(&id, &some, by).unwrap();
        }
        9 => drop(space.remove_property(&id, "k").unwrap()),
        10 | 11 => {
            let kind = ["related", "part-of"][dice.roll(2)];
            let _ = space.link(&id, &to, kind, by);
        }
        12 => drop(space.unlink_by(&id, &to, "related", by)),
        13 => space.delete_node(&id, by).unwrap(),
        14 | 15 => {
            let mut changes = space.changes(30, None).unwrap();
            changes.retain(|c| c.changed_by.actor != KEEPER);
            if !changes.is_empty() {
                let change = changes[dice.roll(changes.len())].id;
                let _ = space.undo(change, by, dice.roll(2) == 0);
            }
        }
        16 => {
            let sql = [
                "INSERT OR REPLACE INTO tags (node_id, tag) VALUES (?1, 'raw')",
                "DELETE FROM links WHERE source_id = ?1 AND kind <> 'mentions'",
                "DELETE FROM properties WHERE node_id = ?1",
            ][dice.roll(3)];
            raw(space).execute(sql, [id.to_string()]).unwrap();
        }
        17 => {
            let mut views = space.views().unwrap();
            views.retain(|v| v.node_id.is_some());
            if views.is_empty() || dice.roll(4) == 0 {
                space.create_canvas(NewNode::note("Board", ""), by).unwrap();
            } else {
                let view = &views[dice.roll(views.len())];
                let at = PositionSpec::at(id, dice.roll(100) as f64 / 3.0, 2.0);
                let _ = space.set_positions(&view.id, &[at], by);
            }
        }
        18 => {
            let bytes = dice.roll(5).to_string();
            let _ = space.attach(&id, "f.txt", bytes.as_bytes(), by);
        }
        _ if dice.roll(3) == 0 => drop(space.purge(&id, by)),
        _ => space.rename(["One", "Two"][dice.roll(2)]).unwrap(),
    }
}

/// Takes out, until `conn` closes, the notes made of what a purge had not seen: they are only on
/// the device that made them.
pub fn without_kept(space: &Space, conn: &rusqlite::Connection) {
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    for (id, _) in space.sync_kept().unwrap() {
        // Whoever links to it by its title means the next oldest of that name, or waits for one.
        let next = "(SELECT o.id FROM nodes o WHERE o.title_key = n.title_key AND o.id <> n.id
                     ORDER BY o.created_at, o.id LIMIT 1)";
        let from = "FROM links l JOIN nodes n ON n.id = l.target_id
                    WHERE n.id = ?1 AND l.kind = 'mentions' AND l.source_id <> ?1";
        for sql in [
            format!(
                "INSERT OR IGNORE INTO links (source_id, kind, target_id, created_at, created_by)
                 SELECT l.source_id, l.kind, {next}, l.created_at, l.created_by {from}
                 AND {next} IS NOT NULL"
            ),
            format!(
                "INSERT OR IGNORE INTO unresolved_links (source_id, target_key, target)
                 SELECT l.source_id, n.title_key, n.title {from} AND {next} IS NULL"
            ),
        ] {
            conn.execute(&sql, [id.to_string()]).unwrap();
        }
        conn.execute("DELETE FROM nodes WHERE id = ?1", [id.to_string()])
            .unwrap();
    }
}

pub fn dump(space: &Space) -> BTreeMap<&'static str, Vec<String>> {
    let conn = raw(space);
    without_kept(space, &conn);
    let mut out = BTreeMap::new();
    for (name, sql) in [
        (
            "nodes",
            "SELECT id || '|' || kind || '|' || title || '|' || body || '|' || plain || '|' ||
             created_at || '|' || updated_at FROM nodes",
        ),
        ("tags", "SELECT node_id || tag FROM tags"),
        (
            "properties",
            "SELECT node_id || key || value FROM properties",
        ),
        (
            "links",
            "SELECT source_id || ' ' || kind || ' ' || target_id FROM links",
        ),
        (
            "unresolved",
            "SELECT source_id || ' ' || target_key FROM unresolved_links",
        ),
        (
            "attachments",
            "SELECT node_id || name || hash FROM attachments
             WHERE node_id IN (SELECT id FROM nodes)",
        ),
        ("views", "SELECT id || coalesce(node_id, '') FROM views"),
        ("positions", "SELECT view_id || node_id || x FROM positions"),
        (
            "state: fields",
            "SELECT entity || ' ' || f.id || ' ' || field || ' ' ||
             coalesce(substr(value, 1, 80), 'NONE') || ' ' || clock || ' ' || d.device
             FROM sync_fields f JOIN sync_devices d ON d.id = f.device",
        ),
        (
            "state: members",
            "SELECT entity || ' ' || m.id || ' ' || member || ' ' || d.device || ' ' || added ||
             ' ' || removed FROM sync_members m JOIN sync_devices d ON d.id = m.device",
        ),
        (
            "state: texts",
            "SELECT node_id || ' ' || s.clock || ' ' || d.device || ' ' || s.edited
             FROM sync_docs s JOIN sync_devices d ON d.id = s.device",
        ),
        (
            "problems",
            "SELECT * FROM pragma_integrity_check WHERE integrity_check <> 'ok'
             UNION ALL SELECT \"table\" FROM pragma_foreign_key_check",
        ),
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        let mut rows: Vec<String> = rows.map(Result::unwrap).collect();
        rows.sort();
        out.insert(name, rows);
    }
    let check = "INSERT INTO nodes_fts (nodes_fts, rank) VALUES ('integrity-check', 1)";
    conn.execute(check, []).unwrap();
    out.insert("name", vec![space.manifest().name.clone()]);
    out
}

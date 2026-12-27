//! Devices that hold the same space end the same, whatever they did and however their updates
//! arrive.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use knode_format::replica::{Replica, Source, Update};
use knode_format::{
    FolderSpec, GroupSpec, LinkKindSpec, NewNode, NodeId, NodeUpdate, PositionSpec, Properties,
    Provenance, Space,
};
use knode_sync::LoroBodies;
use ulid::Ulid;

/// A small deterministic generator, so a failure is repeated from its seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below.max(1) as u64) as usize
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> Option<&'a T> {
        (!from.is_empty()).then(|| &from[self.roll(from.len())])
    }
}

struct Device {
    space: Space,
    bodies: LoroBodies,
    by: Provenance,
    sent: Vec<Update>,
    id: String,
    /// Updates of others that arrived and wait for their turn.
    inbox: Vec<(usize, usize)>,
}

const WORDS: &[&str] = &[
    "tomato",
    "[[Plan]]",
    "basil",
    "[[Notes]]",
    "café",
    "🌱",
    "[[Garden]]",
    "[[Old#Part]]",
    "water",
    "[[Projects/Plan]]",
    "line\n",
    "soil",
];
const TITLES: &[&str] = &["Plan", "Notes", "Garden", "Old", "Work"];

fn nodes(space: &Space) -> Vec<NodeId> {
    space
        .recent(1000)
        .unwrap()
        .into_iter()
        .map(|n| n.id)
        .collect()
}

/// One random operation of any kind.
fn act(space: &mut Space, by: &Provenance, dice: &mut Dice) {
    let all = nodes(space);
    let some = dice.pick(&all).copied();
    let other = dice.pick(&all).copied();
    let word = WORDS[dice.roll(WORDS.len())];
    let title = TITLES[dice.roll(TITLES.len())];
    match (dice.roll(24), some, other) {
        (0..=2, ..) | (_, None, _) => {
            let mut new = NewNode::note(title, format!("Start {word}"));
            if dice.roll(6) == 0 {
                new.kind = "project".into();
            }
            space.create_node(new, by).unwrap();
        }
        (3..=8, Some(id), _) => {
            let body = space.get_node(&id).unwrap().unwrap().body;
            let mut chars: Vec<char> = body.chars().collect();
            let at = dice.roll(chars.len() + 1);
            if dice.roll(3) == 0 && !chars.is_empty() {
                let end = (at + 4).min(chars.len());
                chars.drain(at.min(end)..end);
            } else {
                chars.splice(at..at, format!(" {word} ").chars());
            }
            let update = NodeUpdate {
                body: Some(chars.into_iter().collect()),
                ..NodeUpdate::default()
            };
            space.update_node(&id, update, by).unwrap();
        }
        (9, Some(id), _) => {
            let update = NodeUpdate {
                title: Some(title.into()),
                ..NodeUpdate::default()
            };
            space.update_node(&id, update, by).unwrap();
        }
        (10 | 11, Some(id), _) => {
            let mut tags = space.get_node(&id).unwrap().unwrap().tags;
            if dice.roll(2) == 0 && !tags.is_empty() {
                tags.remove(dice.roll(tags.len()));
            } else {
                tags.push(format!("tag{}", dice.roll(4)));
            }
            let update = NodeUpdate {
                tags: Some(tags),
                ..NodeUpdate::default()
            };
            space.update_node(&id, update, by).unwrap();
        }
        (12 | 13, Some(id), _) => {
            let key = ["status", "markdown.path"][dice.roll(2)];
            if dice.roll(4) == 0 {
                space.remove_property(&id, key).unwrap();
            } else {
                let value = ["Projects/Plan.md", "Work/Notes.md", "Garden.md"][dice.roll(3)];
                let mut properties = Properties::new();
                properties.insert(key.into(), value.into());
                space.set_properties(&id, &properties, by).unwrap();
            }
        }
        (14 | 15, Some(from), Some(to)) => {
            let kind = ["related", "part-of"][dice.roll(2)];
            if dice.roll(3) == 0 {
                space.unlink_by(&from, &to, kind, by).unwrap();
            } else {
                // Refused when it would put each inside the other.
                let _ = space.link(&from, &to, kind, by);
            }
        }
        (16, Some(id), _) => space.delete_node(&id, by).unwrap(),
        (17, ..) => {
            let changes = space.changes(20, None).unwrap();
            if let Some(change) = dice.pick(&changes) {
                // Not every change can be undone.
                let _ = space.undo(change.id, by, true);
            }
        }
        (18, Some(id), _) => {
            let name = format!("file{}.txt", dice.roll(3));
            if dice.roll(3) == 0 {
                space.detach(&id, &name, by).unwrap();
            } else {
                let bytes = word.as_bytes().to_vec();
                let _ = space.attach(&id, &name, bytes.as_slice(), by);
            }
        }
        (19, ..) => {
            let folders = space.folders().unwrap();
            if let (0, Some(folder)) = (dice.roll(3), dice.pick(&folders)) {
                space.remove_folder(&folder.id, by).unwrap();
            } else {
                let path = format!("~/Work/app{}", dice.roll(3));
                let spec = FolderSpec {
                    id: None,
                    kind: "project".into(),
                    path,
                    capture: dice.roll(2) == 0,
                    rules: serde_json::json!({}),
                };
                space.set_folder(&spec, by).unwrap();
            }
        }
        (20, ..) => {
            if dice.roll(2) == 0 {
                let icon = ["🌱", "📚"][dice.roll(2)];
                space.set_setting("space.icon", Some(icon), by).unwrap();
            } else {
                space.rename(["Garden", "House"][dice.roll(2)]).unwrap();
            }
        }
        (21, ..) => {
            let label = ["Blocks", "Stops"][dice.roll(2)];
            let spec = LinkKindSpec::directed("blocks", label, "Blocked by");
            space.set_link_kind(&spec, by).unwrap();
        }
        (22, Some(id), _) => {
            let canvases: Vec<_> = space
                .views()
                .unwrap()
                .into_iter()
                .filter(|v| v.kind == "canvas")
                .collect();
            let Some(view) = dice.pick(&canvases) else {
                space.create_canvas(NewNode::note("Board", ""), by).unwrap();
                return;
            };
            let groups = space.groups(&view.id).unwrap();
            match dice.roll(5) {
                0 => {
                    if let Some(group) = dice.pick(&groups) {
                        space.remove_group(&group.id).unwrap();
                    }
                }
                1 => {
                    let spec = GroupSpec {
                        id: None,
                        label: word.trim().into(),
                        x: 0.1 + dice.roll(9) as f64 / 7.0,
                        y: 1.0,
                        width: 100.0,
                        height: 50.0,
                        display: Default::default(),
                    };
                    space.set_group(&view.id, &spec, by).unwrap();
                }
                2 => {
                    space.remove_positions(&view.id, &[id]).unwrap();
                }
                _ => {
                    let x = dice.roll(1000) as f64 / 7.0;
                    let mut at = PositionSpec::at(id, x, 1.0 / 3.0);
                    at.group_id = dice.pick(&groups).map(|g| g.id.clone());
                    space.set_positions(&view.id, &[at], by).unwrap();
                }
            }
        }
        (_, Some(id), _) => {
            if dice.roll(4) == 0 {
                space.purge(&id, &Provenance::person("Ada")).unwrap();
            }
        }
    }
}

/// Everything a reader can see that must be the same everywhere, by table.
fn state(space: &Space) -> BTreeMap<String, Vec<String>> {
    let conn = common::raw(space);
    common::without_copies(&conn);
    let mut out = BTreeMap::new();
    let by = |alias: &str| {
        format!("(SELECT actor_kind || actor || session FROM provenance WHERE id = {alias})")
    };
    for (name, sql) in [
        (
            "nodes",
            format!(
                "SELECT id, kind, title, title_key, body, plain, created_at, updated_at, {}, {}
                 FROM nodes",
                by("created_by"),
                by("updated_by")
            ),
        ),
        ("tags", "SELECT node_id, tag FROM tags".into()),
        (
            "properties",
            "SELECT node_id, key, value FROM properties".into(),
        ),
        (
            "links",
            "SELECT source_id, kind, target_id FROM links".into(),
        ),
        (
            "waiting",
            "SELECT source_id, target_key FROM unresolved_links".into(),
        ),
        (
            "attachments",
            "SELECT node_id, name, hash FROM attachments WHERE node_id IN (SELECT id FROM nodes)"
                .into(),
        ),
        (
            "folders",
            "SELECT id, kind, path, capture, rules FROM folders".into(),
        ),
        (
            "settings",
            "SELECT key, value FROM settings WHERE key <> 'space.id'".into(),
        ),
        (
            "link_kinds",
            "SELECT kind, label, inverse_label, direction, description FROM link_kinds".into(),
        ),
        ("views", "SELECT id, kind, name, node_id FROM views".into()),
        (
            "groups",
            "SELECT id, view_id, label, x, y, width, height, display FROM view_groups".into(),
        ),
        (
            "positions",
            "SELECT view_id, node_id, x, y, width, z, display, group_id FROM positions".into(),
        ),
        (
            "found",
            "SELECT rowid IS NOT NULL, title FROM nodes_fts WHERE nodes_fts MATCH 'tomato OR plan'"
                .into(),
        ),
        (
            "fields",
            "SELECT entity, id, field, value, clock, device FROM (
                 SELECT f.entity, f.id, f.field, f.value, f.clock, d.device
                 FROM sync_fields f JOIN sync_devices d ON d.id = f.device)"
                .into(),
        ),
        (
            "members",
            "SELECT entity, m.id, member, d.device, added, removed
             FROM sync_members m JOIN sync_devices d ON d.id = m.device"
                .into(),
        ),
    ] {
        let mut stmt = conn.prepare(&sql).unwrap();
        let columns = stmt.column_count();
        let mut rows: Vec<String> = stmt
            .query_map([], |row| {
                Ok((0..columns)
                    .map(|i| {
                        let value: rusqlite::types::Value = row.get(i).unwrap();
                        match value {
                            rusqlite::types::Value::Text(text) => text.replace('\u{1f}', ">"),
                            other => format!("{other:?}"),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" | "))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        out.insert(name.to_owned(), rows);
    }
    out.insert("name".into(), vec![space.manifest().name.clone()]);
    let problems: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(problems, "ok");
    out
}

/// Fails with only the rows that differ.
fn same(seed: u64, what: &str, left: &Space, right: &Space) {
    let (left, right) = (state(left), state(right));
    let mut out = String::new();
    for (table, rows) in &left {
        let theirs = &right[table];
        for row in rows.iter().filter(|r| !theirs.contains(r)) {
            out.push_str(&format!("{table} - {row}\n"));
        }
        for row in theirs.iter().filter(|r| !rows.contains(r)) {
            out.push_str(&format!("{table} + {row}\n"));
        }
        if rows.len() != theirs.len() {
            out.push_str(&format!(
                "{table}: {} and {} rows\n",
                rows.len(),
                theirs.len()
            ));
        }
    }
    assert!(out.is_empty(), "seed {seed}: {what} differs\n{out}");
}

impl Device {
    fn new(dir: &Path, name: &str, id: &str) -> Device {
        let mut space =
            Space::create_with_id(dir.join(format!("{name}.knode")), "Garden", id).unwrap();
        let device = Ulid::generate().to_string();
        space.enable_sync(&device, false).unwrap();
        Device {
            space,
            bodies: LoroBodies::default(),
            by: Provenance::person(name),
            sent: Vec::new(),
            id: device,
            inbox: Vec::new(),
        }
    }

    /// What the space had before sync: its name and kinds of links.
    fn capture_base(&mut self) {
        self.keep(|replica, bodies| {
            let (update, more) = replica.capture_base(None, bodies)?;
            assert!(!more);
            Ok(update)
        });
    }

    fn capture(&mut self) {
        self.keep(|replica, bodies| replica.capture(bodies));
    }

    fn keep(
        &mut self,
        capture: impl FnOnce(&mut Replica<'_>, &mut LoroBodies) -> knode_format::Result<Update>,
    ) {
        let bodies = &mut self.bodies;
        let update = self
            .space
            .replicate(|replica| -> knode_format::Result<_> {
                let update = capture(replica, bodies)?;
                if !update.is_empty() {
                    replica.next_seq()?;
                }
                Ok(update)
            })
            .unwrap();
        if !update.is_empty() {
            let bytes = update.encode().unwrap();
            self.sent.push(Update::decode(&bytes).unwrap());
        }
    }
}

/// Applies what arrived as far as its order allows, as the engine does.
fn deliver(devices: &mut [Device], to: usize) {
    devices[to].capture();
    loop {
        let mut ready = None;
        for (at, (from, seq)) in devices[to].inbox.iter().enumerate() {
            let id = devices[*from].id.clone();
            let update = devices[*from].sent[*seq].clone();
            let (known, applied) = devices[to]
                .space
                .replicate(|r| -> knode_format::Result<_> {
                    let known = r.applied_of(&id)?;
                    let mut after = true;
                    for (device, seq) in &update.after {
                        let device = &update.devices[*device as usize];
                        after &= r.applied_of(device)? >= *seq;
                    }
                    Ok((known, after))
                })
                .unwrap();
            if known > *seq as u64 {
                ready = Some((at, None));
                break;
            }
            if applied && known == *seq as u64 {
                ready = Some((at, Some((id, *seq as u64 + 1, update))));
                break;
            }
        }
        let Some((at, work)) = ready else { return };
        devices[to].inbox.remove(at);
        if let Some((id, seq, update)) = work {
            let device = &mut devices[to];
            let bodies = &mut device.bodies;
            device
                .space
                .replicate(|r| -> knode_format::Result<_> {
                    assert!(
                        r.capture(bodies)?.is_empty(),
                        "nothing new was written here"
                    );
                    assert!(r.apply(&update, Source::Update(&id), bodies)?);
                    r.set_applied(&id, seq)
                })
                .unwrap();
        }
    }
}

fn run(seed: u64, count: usize, steps: usize) {
    let dir = tempfile::tempdir().unwrap();
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let id = Ulid::generate().to_string();
    let mut devices: Vec<Device> = (0..count)
        .map(|n| Device::new(dir.path(), &format!("Ada{n}"), &id))
        .collect();
    for device in &mut devices {
        device.capture_base();
    }
    let mut delivered = vec![vec![0; count]; count];
    for _ in 0..steps {
        let who = dice.roll(count);
        for _ in 0..=dice.roll(3) {
            let device = &mut devices[who];
            act(&mut device.space, &device.by.clone(), &mut dice);
        }
        if dice.roll(3) > 0 {
            devices[who].capture();
        }
        if dice.roll(3) == 0 {
            let to = dice.roll(count);
            for from in 0..count {
                if from == to {
                    continue;
                }
                let sent = devices[from].sent.len();
                // Out of order, some late, some twice.
                let upto = delivered[to][from] + dice.roll(sent - delivered[to][from] + 1);
                let mut seqs: Vec<usize> = (delivered[to][from]..upto).collect();
                if sent > 0 && dice.roll(3) == 0 {
                    seqs.push(dice.roll(sent));
                }
                for i in (1..seqs.len()).rev() {
                    seqs.swap(i, dice.roll(i + 1));
                }
                delivered[to][from] = upto;
                let inbox = &mut devices[to].inbox;
                inbox.extend(seqs.into_iter().map(|s| (from, s)));
            }
            deliver(&mut devices, to);
        }
    }
    for device in &mut devices {
        device.capture();
    }
    for to in 0..count {
        for from in (0..count).rev().filter(|f| *f != to) {
            let all = (0..devices[from].sent.len()).rev().map(|s| (from, s));
            let all: Vec<_> = all.collect();
            devices[to].inbox.extend(all);
        }
        let before = devices[to].sent.len();
        deliver(&mut devices, to);
        assert!(
            devices[to].inbox.is_empty(),
            "seed {seed}: updates left waiting"
        );
        assert_eq!(devices[to].sent.len(), before);
    }
    for n in 1..count {
        same(
            seed,
            &format!("device {n}"),
            &devices[0].space,
            &devices[n].space,
        );
    }
    for (n, device) in devices.iter_mut().enumerate() {
        let sent = device.sent.len();
        device.capture();
        assert_eq!(device.sent.len(), sent, "seed {seed}: device {n} echoes");
    }
    // A device that starts from a snapshot is the same as one that saw every update.
    let bytes = devices[0]
        .space
        .sync_snapshot()
        .and_then(|s| s.encode())
        .unwrap();
    let mut late = Device::new(dir.path(), "Late", &id);
    let bodies = &mut late.bodies;
    let snapshot = Update::decode(&bytes).unwrap();
    late.space
        .replicate(|r| -> knode_format::Result<_> {
            assert!(r.capture(bodies)?.is_empty());
            assert!(r.apply(&snapshot, Source::Snapshot, bodies)?);
            assert!(r.capture(bodies)?.is_empty());
            Ok(())
        })
        .unwrap();
    late.capture_base();
    same(
        seed,
        "a device from the snapshot",
        &devices[0].space,
        &late.space,
    );
}

#[test]
fn devices_converge_whatever_happens() {
    let seeds: Vec<u64> = match std::env::var("KNODE_SYNC_SEEDS") {
        Ok(range) => {
            let (from, to) = range.split_once("..").expect("from..to");
            (from.parse().unwrap()..to.parse().unwrap()).collect()
        }
        // 710: a copy restored on one device while another keeps its own. 1204: a canvas set aside
        // that had a node erased later; it depends on the time, so not every run has it.
        Err(_) => (1..25).chain([710, 1204]).collect(),
    };
    for seed in seeds {
        run(seed, 2 + (seed % 3) as usize, 60);
    }
}

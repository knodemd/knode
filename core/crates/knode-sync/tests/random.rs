//! Devices that sync through folders end the same and lose no note, whatever happens to them:
//! copies of a folder that lag, arrive in pieces and in any order, and get conflicted copies;
//! packages copied, put back from a backup and taken out of sync; compaction in the middle; clocks
//! days apart; writes past the library; very large notes.
//!
//! `KNODE_SYNC_SEEDS=1..2001 cargo test --release -p knode-sync --test random` runs more seeds, and
//! `KNODE_SYNC_TRACE=1` tells what each one does.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use knode_format::{NewNode, NodeId, NodeUpdate, PositionSpec, Properties, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport};
use ulid::Ulid;

/// A deterministic generator, so a failure is repeated from its seed.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % below.max(1) as u64) as usize
    }
}

/// What may happen in a seed.
#[derive(Clone, Copy, Debug)]
struct Chaos {
    /// Each device has its own copy of the folder, and a program that syncs it.
    lagging: bool,
    restores: bool,
    copies: bool,
    compacts: bool,
    leaves: bool,
    /// What the engine knows about copies of a package.
    notes: Notes,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Notes {
    /// Nothing is noted, as if every run were on another computer.
    None,
    /// Every device has its own Knode home, and copies may share it.
    Home,
    /// Whole computers are cloned with their notes: only the carrier can tell.
    Cloned,
}

impl Chaos {
    fn of(seed: u64) -> Chaos {
        let on = |bit: u64| seed & (1 << bit) != 0;
        let notes = [Notes::Home, Notes::None, Notes::Cloned][(seed / 32 % 3) as usize];
        Chaos {
            lagging: on(0),
            restores: on(1),
            copies: on(2),
            compacts: on(3),
            // A clone that leaves before it learns that there are two is not told apart from one
            // whose updates everyone has.
            leaves: on(4) && notes != Notes::Cloned,
            notes,
        }
    }
}

type Files = BTreeMap<PathBuf, Vec<u8>>;

/// The copy of the folder of one computer, and what its program last agreed with the others.
struct Folder {
    path: PathBuf,
    agreed: Files,
}

fn read(root: &Path, at: &Path, into: &mut Files) {
    for entry in fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read(root, &path, into);
        } else {
            let name = path.strip_prefix(root).unwrap().to_owned();
            into.insert(name, fs::read(&path).unwrap());
        }
    }
}

impl Folder {
    /// What a program like Dropbox does, one file at a time and in any order: some files stay for
    /// the next time, some arrive cut. `all` ends everything there is to do.
    fn exchange(&mut self, server: &mut Files, dice: &mut Dice, all: bool) {
        let mut here = Files::new();
        read(&self.path, &self.path, &mut here);
        let names: BTreeSet<PathBuf> = here.keys().chain(server.keys()).cloned().collect();
        let hurry = all || dice.roll(3) == 0;
        for name in names {
            let whole =
                name.ends_with("space.json") || name.components().any(|c| c.as_os_str() == "log");
            if !whole && !hurry && dice.roll(3) == 0 {
                continue;
            }
            let (ours, theirs, agreed) =
                (here.get(&name), server.get(&name), self.agreed.get(&name));
            let file = self.path.join(&name);
            if ours == theirs {
                match ours {
                    Some(bytes) => self.agreed.insert(name, bytes.clone()),
                    None => self.agreed.remove(&name),
                };
            } else if theirs == agreed || (theirs.is_none() && ours != agreed) {
                match ours.cloned() {
                    Some(bytes) => {
                        server.insert(name.clone(), bytes.clone());
                        self.agreed.insert(name, bytes);
                    }
                    None => {
                        server.remove(&name);
                        self.agreed.remove(&name);
                    }
                }
            } else {
                if ours != agreed
                    && let Some(ours) = ours
                {
                    let id = Ulid::generate();
                    let text = name.file_name().unwrap().to_str().unwrap();
                    fs::write(
                        file.with_file_name(format!("{text} (conflicted copy {id})")),
                        ours,
                    )
                    .unwrap();
                }
                match theirs {
                    Some(bytes) => {
                        fs::create_dir_all(file.parent().unwrap()).unwrap();
                        let cut = !whole && !all && dice.roll(8) == 0;
                        let upto = if cut {
                            dice.roll(bytes.len())
                        } else {
                            bytes.len()
                        };
                        fs::write(&file, &bytes[..upto]).unwrap();
                        // Its program knows that a cut file is not a change of this computer.
                        let known = bytes[..upto].to_vec();
                        self.agreed.insert(name, known);
                    }
                    None => {
                        fs::remove_file(&file).unwrap();
                        self.agreed.remove(&name);
                    }
                }
            }
        }
    }
}

struct Device {
    space: Space,
    engine: Engine,
    by: Provenance,
    home: PathBuf,
    folder: usize,
    backup: Option<(PathBuf, BTreeSet<NodeId>)>,
    /// Notes nobody deletes, that this device has.
    kept: BTreeSet<NodeId>,
}

struct World {
    dir: tempfile::TempDir,
    person: String,
    chaos: Chaos,
    server: Files,
    folders: Vec<Folder>,
    /// Notes that nobody deletes and that reached a carrier.
    safe: BTreeSet<NodeId>,
}

fn copy(from: &Path, to: &Path) {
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
fn raw(space: &Space) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(space.path().join("knode.db")).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    conn
}

const TITLES: [&str; 5] = ["Alpha", "Beta", "ALPHA", "Gamma delta", "Über"];
const KEEPER: &str = "Keeper";

fn edit(space: &mut Space, id: &NodeId, by: &Provenance, update: NodeUpdate) {
    space.update_node(id, update, by).unwrap();
}

impl Device {
    fn act(&mut self, dice: &mut Dice) {
        let by = self.by.clone();
        if dice.roll(6) == 0 {
            let text = format!("n {}", dice.roll(1000));
            let keeper = Provenance::person(KEEPER);
            let node = self.space.create_node(NewNode::note("Keep", text), &keeper);
            self.kept.insert(node.unwrap().id);
            return;
        }
        let ids: Vec<NodeId> = {
            let conn = raw(&self.space);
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
            self.space
                .create_node(NewNode::note(title, body), &by)
                .unwrap();
            return;
        }
        let space = &mut self.space;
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
                edit(space, &id, &by, update);
            }
            5 => {
                let update = NodeUpdate {
                    title: Some(title.into()),
                    kind: Some(["note", "project", "idea"][dice.roll(3)].into()),
                    ..NodeUpdate::default()
                };
                edit(space, &id, &by, update);
            }
            6 | 7 => {
                let tags = (0..4).filter(|_| dice.roll(2) == 0);
                let update = NodeUpdate {
                    tags: Some(tags.map(|n| format!("t{n}")).collect()),
                    ..NodeUpdate::default()
                };
                edit(space, &id, &by, update);
            }
            8 => {
                let path = ["a/Alpha.md", "b/Alpha.md", "Beta.md"][dice.roll(3)];
                let mut some = Properties::new();
                some.insert("markdown.path".into(), path.into());
                some.insert("k".into(), dice.roll(9).to_string());
                space.set_properties(&id, &some, &by).unwrap();
            }
            9 => drop(space.remove_property(&id, "k").unwrap()),
            10 | 11 => {
                let kind = ["related", "part-of"][dice.roll(2)];
                let _ = space.link(&id, &to, kind, &by);
            }
            12 => drop(space.unlink_by(&id, &to, "related", &by)),
            13 => space.delete_node(&id, &by).unwrap(),
            14 | 15 => {
                let mut changes = space.changes(30, None).unwrap();
                changes.retain(|c| c.changed_by.actor != KEEPER);
                if !changes.is_empty() {
                    let change = changes[dice.roll(changes.len())].id;
                    let _ = space.undo(change, &by, dice.roll(2) == 0);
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
                    space
                        .create_canvas(NewNode::note("Board", ""), &by)
                        .unwrap();
                } else {
                    let view = &views[dice.roll(views.len())];
                    let at = PositionSpec::at(id, dice.roll(100) as f64 / 3.0, 2.0);
                    let _ = space.set_positions(&view.id, &[at], &by);
                }
            }
            18 => {
                let bytes = dice.roll(5).to_string();
                let _ = space.attach(&id, "f.txt", bytes.as_bytes(), &by);
            }
            _ if dice.roll(3) == 0 => drop(space.purge(&id, &by)),
            _ => space.rename(["One", "Two"][dice.roll(2)]).unwrap(),
        }
    }

    /// The clock of the device runs days ahead from now on.
    fn skew(&self, dice: &mut Dice) {
        let ahead = dice.roll(20) as u64 * 86_400_000;
        let clock = (Ulid::generate().timestamp_ms() + ahead) << 16;
        raw(&self.space)
            .execute(
                "INSERT INTO sync_state (key, value) VALUES ('clock', ?1) ON CONFLICT (key)
                 DO UPDATE SET value = max(CAST(value AS INTEGER), CAST(?1 AS INTEGER))",
                [clock.to_string()],
            )
            .unwrap();
    }
}

impl World {
    fn person(&self) -> Person {
        Person::from_phrase(&self.person).unwrap()
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join(format!("{}.knode", Ulid::generate()))
    }

    fn engine(&self, home: &Path) -> Engine {
        let engine = Engine::new(self.person());
        match self.chaos.notes {
            Notes::None => engine,
            Notes::Home => engine.noting_in(home),
            Notes::Cloned => engine.believing_packages(),
        }
    }

    fn carrier(&self, device: &Device) -> FolderTransport {
        let path = &self.folders[device.folder].path;
        let carrier = FolderTransport::new(path, &self.person());
        // Two clones that nothing here can tell apart are found by their updates. They must see
        // each other's before those are removed: section 6 of SPEC-DRAFT.md.
        if self.chaos.notes == Notes::Cloned && self.chaos.lagging && self.chaos.copies {
            return carrier;
        }
        carrier.keeping(Duration::ZERO)
    }

    /// The folder of a new computer, or the only one there is.
    fn new_folder(&mut self, dice: &mut Dice) -> usize {
        if !self.chaos.lagging && !self.folders.is_empty() {
            return 0;
        }
        let path = self
            .dir
            .path()
            .join(format!("folder {}", self.folders.len()));
        fs::create_dir_all(&path).unwrap();
        let mut folder = Folder {
            path,
            agreed: Files::new(),
        };
        folder.exchange(&mut self.server, dice, false);
        self.folders.push(folder);
        self.folders.len() - 1
    }

    fn exchange(&mut self, folder: usize, dice: &mut Dice, all: bool) {
        if self.chaos.lagging {
            self.folders[folder].exchange(&mut self.server, dice, all);
        }
    }

    fn add(&mut self, space: Space, by: String, dice: &mut Dice) -> Device {
        let home = self.path();
        let folder = self.new_folder(dice);
        let mut device = Device {
            space,
            engine: self.engine(&home),
            by: Provenance::person(by),
            home,
            folder,
            backup: None,
            kept: BTreeSet::new(),
        };
        let carrier = self.carrier(&device);
        device.engine.set_up(&mut device.space, &carrier).unwrap();
        device
    }

    fn sync(&mut self, device: &mut Device) -> Result<knode_sync::Report, String> {
        let carrier = self.carrier(device);
        let synced = device.engine.sync(&mut device.space, &carrier);
        let report = synced.map_err(|e| format!("sync: {e}"))?;
        // A snapshot that is still arriving reads as a damaged one.
        if report.refused.iter().any(|r| !r.device.is_empty()) {
            return Err(format!("refused {:?}", report.refused));
        }
        if std::env::var("KNODE_SYNC_TRACE").is_ok() {
            for id in device.kept.difference(&self.safe) {
                println!("{} sent {id}", device.by.actor);
            }
        }
        self.safe.extend(&device.kept);
        Ok(report)
    }
}

fn dump(space: &Space) -> BTreeMap<&'static str, Vec<String>> {
    let conn = raw(space);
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

fn short(rows: &[String], not_in: &[String]) -> Vec<String> {
    rows.iter()
        .filter(|r| !not_in.contains(r))
        .map(|r| r.chars().take(200).collect())
        .collect()
}

fn run(seed: u64) -> Result<(), String> {
    let chaos = Chaos::of(seed);
    let trace = std::env::var("KNODE_SYNC_TRACE").is_ok();
    let mut dice = Dice(seed);
    let mut world = World {
        dir: tempfile::tempdir().unwrap(),
        person: Person::generate().phrase().to_string(),
        chaos,
        server: Files::new(),
        folders: Vec::new(),
        safe: BTreeSet::new(),
    };
    // Two devices that had the same space before sync and changed it apart, and three without it.
    let mut first = Space::create(world.path(), "One").unwrap();
    first
        .create_node(NewNode::note("Alpha", "a\nb\nc"), &Provenance::person("P"))
        .unwrap();
    let twin = world.path();
    copy(first.path(), &twin);
    let id = first.manifest().id.clone();
    let mut first = Some(first);
    let mut devices: Vec<Device> = Vec::new();
    for n in 0..5 {
        let space = match n {
            0 => first.take().unwrap(),
            1 => Space::open(&twin).unwrap(),
            _ => Space::create_with_id(world.path(), "One", &id).unwrap(),
        };
        let mut device = world.add(space, format!("P{n}"), &mut dice);
        for _ in 0..if n < 2 { 4 } else { 0 } {
            device.act(&mut dice);
        }
        device.skew(&mut dice);
        world
            .sync(&mut device)
            .map_err(|e| format!("first {n}: {e}"))?;
        world.exchange(device.folder, &mut dice, n == 0);
        devices.push(device);
    }
    for step in 0..60 {
        let n = dice.roll(devices.len());
        let mut device = devices.swap_remove(n);
        for _ in 0..dice.roll(4) {
            device.act(&mut dice);
        }
        let what = dice.roll(15);
        if trace {
            let applied = device.space.sync_applied().unwrap();
            let applied: Vec<String> = applied
                .iter()
                .map(|(d, seq)| format!("{}:{seq}", &d[d.len() - 4..]))
                .collect();
            let id = device.space.sync_device().unwrap().unwrap();
            let (by, id) = (&device.by.actor, &id[id.len() - 4..]);
            println!("{step}: {by} {id} does {what}, has {}", applied.join(" "));
        }
        let failed = |e: String| format!("step {step}, {what}: {e}");
        match what {
            0..=6 => {
                world.exchange(device.folder, &mut dice, false);
                world.sync(&mut device).map_err(failed)?;
                world.exchange(device.folder, &mut dice, false);
            }
            7 => device.skew(&mut dice),
            8 => {
                let captured = device.engine.capture(&mut device.space);
                captured.map_err(|e| failed(e.to_string()))?;
            }
            9 | 10 if chaos.compacts => {
                let carrier = world.carrier(&device);
                // It may say no when something is still on its way.
                let _ = device.engine.compact(&mut device.space, &carrier);
            }
            11 if chaos.restores => {
                let path = world.path();
                copy(device.space.path(), &path);
                device.backup = Some((path, device.kept.clone()));
            }
            12 if chaos.restores => {
                if let Some((path, kept)) = device.backup.take() {
                    device.space = Space::open(&path).unwrap();
                    device.engine = world.engine(&device.home);
                    device.kept = kept;
                }
            }
            13 if chaos.copies && devices.len() < 7 => {
                let path = world.path();
                copy(device.space.path(), &path);
                let home = match dice.roll(2) {
                    0 => device.home.clone(),
                    _ => world.path(),
                };
                let folder = world.new_folder(&mut dice);
                devices.push(Device {
                    space: Space::open(&path).unwrap(),
                    engine: world.engine(&home),
                    by: Provenance::person("Copy"),
                    home,
                    folder,
                    backup: None,
                    kept: device.kept.clone(),
                });
            }
            14 if chaos.leaves && dice.roll(2) == 0 => {
                device.space.disable_sync().unwrap();
                device.act(&mut dice);
                let carrier = world.carrier(&device);
                device.engine.set_up(&mut device.space, &carrier).unwrap();
            }
            _ => {}
        }
        devices.push(device);
    }
    let mut quiet = 0;
    for round in 0..u32::MAX {
        let mut busy = 0;
        for (n, device) in devices.iter_mut().enumerate() {
            let folder = device.folder;
            world.exchange(folder, &mut dice, true);
            let report = world.sync(device).map_err(|e| format!("end {n}: {e}"))?;
            world.exchange(folder, &mut dice, true);
            if trace {
                println!("round {round}, {n}: {report:?}");
            }
            busy += report.refused.len() as u64;
            busy += report.sent + report.received + report.waiting + report.missing;
        }
        quiet = if busy == 0 { quiet + 1 } else { 0 };
        if quiet == 2 {
            break;
        }
        if round == 12 {
            return Err(format!("still {busy} updates after everything was quiet"));
        }
    }
    let space = Space::create_with_id(world.path(), "One", &id).unwrap();
    let folder = devices[0].folder;
    let mut fresh = world.add(space, "Fresh".into(), &mut dice);
    fresh.folder = folder;
    world.sync(&mut fresh)?;
    devices.push(fresh);
    let whole = dump(&devices[0].space);
    for (n, device) in devices.iter().enumerate() {
        let mut different = Vec::new();
        for (what, rows) in dump(&device.space) {
            if what == "problems" && !rows.is_empty() {
                return Err(format!("device {n}: {rows:?}"));
            }
            if whole[what] != rows {
                different.push(format!(
                    "{what}: device 0 {:?} / device {n} of {} {:?}",
                    short(&whole[what], &rows),
                    devices.len(),
                    short(&rows, &whole[what])
                ));
            }
        }
        if !different.is_empty() {
            //TMP
            println!(
                "took KEEP 0 {:?} by {}, n {:?} by {}",
                devices[0].space.path(),
                devices[0].by.actor,
                device.space.path(),
                device.by.actor
            );
            std::mem::forget(std::mem::replace(
                &mut world.dir,
                tempfile::tempdir().unwrap(),
            ));
            //END
            return Err(different.join("\n"));
        }
        let gone = |id: &&NodeId| device.space.get_node(id).unwrap().is_none();
        let lost: Vec<_> = world.safe.iter().filter(gone).collect();
        if !lost.is_empty() {
            return Err(format!("device {n} lost notes nobody deleted: {lost:?}"));
        }
    }
    Ok(())
}

#[test]
fn devices_end_the_same_and_lose_nothing() {
    let seeds: Vec<u64> = match std::env::var("KNODE_SYNC_SEEDS") {
        Ok(range) => {
            let (from, to) = range.split_once("..").expect("from..to");
            (from.parse().unwrap()..to.parse().unwrap()).collect()
        }
        // Each kind of trouble alone, and all at once with each kind of notes.
        Err(_) => vec![0, 1, 2, 4, 8, 16, 31, 63, 95],
    };
    let mut bad = Vec::new();
    for seed in seeds {
        let done = std::panic::catch_unwind(|| run(seed));
        if let Err(e) = done.unwrap_or_else(|_| Err("it panicked".into())) {
            println!(
                "seed {seed} {:?}: {}",
                Chaos::of(seed),
                e.chars().take(2000).collect::<String>()
            );
            bad.push(seed);
        }
    }
    assert!(bad.is_empty(), "seeds that fail: {bad:?}");
}

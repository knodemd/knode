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

use knode_format::{NewNode, NodeId, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport};
use ulid::Ulid;

mod common;
use common::{Dice, KEEPER, act, copy, dump, raw};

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

impl Device {
    fn act(&mut self, dice: &mut Dice) {
        act(&mut self.space, &self.by, &mut self.kept, dice);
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

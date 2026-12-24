//! Three devices of one person do things at random: write, delete, restore, erase for good, stop
//! syncing and start again, change the key at the same time as another, close the program. No text
//! may go from the device of its author unless whoever erased it had it in the note or its
//! history, and the devices end with the same notes.
//!
//! `KNODE_SYNC_SEEDS=1..2001 cargo test --release -p knode-sync --test lost_text` runs more seeds,
//! and `KNODE_SYNC_TRACE=1` says what each one did.

mod folders;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use knode_format::{NodeId, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, Report, SyncError};

use folders::*;

const STEPS: usize = 40;

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % n
    }
}

/// Everything a person can still read of the notes on a device.
fn everything(device: &Device, ids: &[NodeId]) -> String {
    let mut out: String = texts(device).into_iter().map(|(_, b)| b + "\n").collect();
    for id in ids {
        for version in device.space.history(id).unwrap() {
            out += &version.body;
        }
    }
    out
}

/// The files of a space, by their path in it.
fn files(root: &Path) -> BTreeSet<PathBuf> {
    fn walk(root: &Path, at: &Path, out: &mut BTreeSet<PathBuf>) {
        for entry in fs::read_dir(at).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_owned());
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

fn put(from: &Path, to: &Path, file: &Path) {
    let there = to.join(file);
    fs::create_dir_all(there.parent().unwrap()).unwrap();
    fs::copy(from.join(file), there).unwrap();
}

/// What a program that mirrors a folder does with it and the store, which can be the folder of
/// another device. Of two entries of the log with one number the store keeps its own, and the
/// folder goes back to what the store has. `skip` picks files that do not arrive this time.
fn exchange(store: &Path, folder: &Path, mut skip: impl FnMut() -> bool) {
    let (there, here) = (files(store), files(folder));
    for file in here.iter().filter(|f| f.starts_with("cut")) {
        // The core took it out of the log: only then does it leave the store.
        let number = file.file_name().unwrap().to_str().unwrap()[..20].to_owned();
        let entry = Path::new("log").join(number);
        let same =
            |root: &Path| fs::read(root.join(&entry)).ok() == fs::read(folder.join(file)).ok();
        if !here.contains(&entry) && there.contains(&entry) && same(store) {
            fs::remove_file(store.join(&entry)).unwrap();
        }
    }
    let there: BTreeSet<_> = files(store).union(&BTreeSet::new()).cloned().collect();
    let forked = here.intersection(&there).any(|file| {
        file.starts_with("log")
            && fs::read(store.join(file)).ok() != fs::read(folder.join(file)).ok()
    });
    if forked {
        fs::remove_dir_all(folder).unwrap();
        for file in &there {
            put(store, folder, file);
        }
        return;
    }
    for file in there.difference(&here) {
        if !skip() {
            put(store, folder, file);
        }
    }
    for file in here.difference(&there).filter(|f| !f.starts_with("cut")) {
        put(folder, store, file);
    }
}

struct World {
    dir: tempfile::TempDir,
    phrase: String,
    devices: Vec<Device>,
    /// Whether the devices meet in a store, or their folders two by two.
    store: bool,
    space: String,
}

impl World {
    fn meet(&self, i: usize, j: usize, skip: impl FnMut() -> bool) {
        let place = Path::new("spaces").join(&self.space);
        if self.store {
            exchange(
                &self.dir.path().join("store").join(place),
                &self.devices[i].here(),
                skip,
            );
        } else if i != j {
            exchange(&self.devices[j].here(), &self.devices[i].here(), skip);
        }
    }
}

/// A round as the service and the apps do it: what was refused is asked for again.
fn round_of(device: &mut Device) -> Result<Report, SyncError> {
    let carrier = device.carrier();
    device.engine.start_over(&mut device.space, &carrier)?;
    device.try_sync()
}

/// Returns how many notes were made of texts whoever erased them had in fact read.
fn run(seed: u64) -> Result<usize, String> {
    let dir = tempfile::tempdir().unwrap();
    let ada = Provenance::person("Ada");
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let phrase = phrase();
    let space = Space::create(dir.path().join("0.knode"), "Garden").unwrap();
    let space_id = space.manifest().id.clone();
    let mut first = Device::new(dir.path(), &phrase, "0", space);
    let ids: Vec<NodeId> = (0..3)
        .map(|i| first.note(&format!("N{i}"), &format!("start{i}.")))
        .collect();
    first.sync();
    copy(&first.folder, &dir.path().join("store"));
    let mut world = World {
        dir,
        phrase,
        devices: vec![first],
        store: seed % 2 == 0,
        space: space_id.clone(),
    };
    for i in 1..3 {
        let root = world.dir.path();
        copy(&world.devices[0].folder, &root.join(format!("{i}-carrier")));
        let space = root.join(format!("{i}.knode"));
        let space = Space::create_with_id(space, "Garden", &space_id).unwrap();
        let mut device = Device::new(root, &world.phrase, &i.to_string(), space);
        device.sync();
        world.devices.push(device);
    }
    // Half the seeds have forks too.
    let forks = seed % 4 < 2;
    let mut on = [true; 3];
    let mut wrote: Vec<(usize, usize, String)> = Vec::new();
    let mut read: BTreeSet<String> = BTreeSet::new();
    let mut steps = Vec::new();
    for step in 0..STEPS {
        let (i, k) = (r.below(3) as usize, r.below(3) as usize);
        let id = ids[k];
        let alive = world.devices[i].space.get_node(&id).unwrap().is_some();
        let action = r.below(16);
        let device = &mut world.devices[i];
        let did = match action {
            0..=2 if alive => {
                let text = format!("<{step}>");
                let body = device.body(&id) + &text;
                device.write(&id, &body);
                wrote.push((i, k, text));
                format!("write N{k}")
            }
            3 if alive => {
                device.space.delete_node(&id, &ada).unwrap();
                format!("delete N{k}")
            }
            4 if !alive => {
                if device.space.history(&id).unwrap().is_empty() {
                    continue;
                }
                restore(device, &id);
                format!("restore N{k}")
            }
            5 if r.below(3) == 0 => {
                let versions = device.space.history(&id).unwrap();
                if versions.is_empty() {
                    continue;
                }
                for (whose, note, text) in &wrote {
                    let had = versions.iter().any(|v| v.body.contains(text));
                    if *note == k && (*whose == i || had) {
                        read.insert(text.clone());
                    }
                }
                if alive {
                    device.space.delete_node(&id, &ada).unwrap();
                }
                device.space.purge(&id, &ada).unwrap();
                format!("erase N{k}")
            }
            6 => {
                on[i] = !on[i];
                if on[i] {
                    start(device);
                    "start".into()
                } else {
                    stop(device);
                    "stop".into()
                }
            }
            7..=9 if on[i] => match round_of(device) {
                Ok(report) if report.refused.is_empty() => "sync".into(),
                Ok(report) => format!("sync: {:?}", report.refused),
                Err(e) => format!("sync: {e}"),
            },
            10 if on[i] => {
                device.engine.capture(&mut device.space).unwrap();
                "capture".into()
            }
            11 => {
                device.engine = Engine::new(Person::from_phrase(&world.phrase).unwrap());
                "open again".into()
            }
            12 if on[i] && forks => {
                let carrier = device.carrier();
                match device.engine.change_key(&mut device.space, &carrier) {
                    Ok(_) => "change key".into(),
                    Err(e) => format!("change key: {e}"),
                }
            }
            13..=15 => {
                let j = (i + 1 + r.below(2) as usize) % 3;
                world.meet(i, j, || r.below(8) == 0);
                format!("meet {j}")
            }
            _ => continue,
        };
        steps.push(format!("<{step}> {i} {did}"));
        std::thread::sleep(Duration::from_millis(2));
    }
    let trace = std::env::var("KNODE_SYNC_TRACE").is_ok();
    for (i, device) in world.devices.iter_mut().enumerate() {
        if !on[i] {
            start(device);
        }
    }
    let mut stopped = Vec::new();
    for round in 0..8 {
        stopped.clear();
        for i in 0..3 {
            let report = round_of(&mut world.devices[i]);
            if trace {
                println!("round {round} {i}: {report:?}");
            }
            if let Err(e) = report {
                stopped.push(format!("{i} stops: {e}"));
            }
            if trace {
                println!("round {round} {i}: {:?}", texts(&world.devices[i]));
            }
            for j in 0..3 {
                world.meet(i, j, || false);
            }
        }
    }
    let mut why = stopped;
    for (whose, k, text) in &wrote {
        if !read.contains(text) && !everything(&world.devices[*whose], &ids).contains(text) {
            why.push(format!("lost {text} of {whose} in N{k}"));
        }
    }
    for id in &ids {
        let notes: Vec<_> = world
            .devices
            .iter()
            .map(|d| d.space.get_node(id).unwrap().map(|n| (n.title, n.body)))
            .collect();
        if notes[0] != notes[1] || notes[1] != notes[2] {
            why.push(format!("they differ: {notes:?}"));
        }
    }
    if trace {
        println!("{}", steps.join("\n"));
    }
    if !why.is_empty() {
        return Err(format!("{why:?}\n  {}", steps.join("; ")));
    }
    let mut needless = 0;
    for (i, device) in world.devices.iter().enumerate() {
        for (id, _) in device.space.sync_kept().unwrap() {
            let body = device.body(&id);
            let own = wrote.iter().filter(|(w, _, t)| *w == i && body.contains(t));
            needless +=
                usize::from(own.clone().count() == own.filter(|w| read.contains(&w.2)).count());
        }
    }
    Ok(needless)
}

#[test]
fn no_text_is_lost_and_devices_end_the_same() {
    let seeds: Vec<u64> = match std::env::var("KNODE_SYNC_SEEDS") {
        Ok(range) => {
            let (from, to) = range.split_once("..").expect("from..to");
            (from.parse().unwrap()..to.parse().unwrap()).collect()
        }
        Err(_) => (1..17).collect(),
    };
    let (mut bad, mut needless) = (Vec::new(), 0);
    let count = seeds.len();
    for seed in seeds {
        match std::panic::catch_unwind(|| run(seed)).unwrap_or_else(|_| Err("it panicked".into())) {
            Ok(notes) => needless += notes,
            Err(why) => {
                println!("seed {seed}: {why}");
                bad.push(seed);
            }
        }
    }
    println!(
        "{} of {count} bad, {needless} notes more than needed",
        bad.len()
    );
    assert!(bad.is_empty(), "seeds that fail: {bad:?}");
}

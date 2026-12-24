//! Three devices do things at random: write, write anew, rename, attach, delete, restore, erase for
//! good, stop syncing and start again, make a snapshot, change the key at the same time as another,
//! close the program, go back to a backup of the package. They are of one person, with a folder each
//! that another program mirrors, or of two, one of them an editor, with a server.
//!
//! At the end each text and each file someone wrote is on the device they wrote it on, in a note or
//! in Recently Deleted, unless its person erased it there, or replaced it in an edit that had it on
//! screen. That it is in the history of a note does not count. Every device has the same notes, and
//! none of them is one that was erased for good.
//!
//! `KNODE_SYNC_SEEDS=1..2001 cargo test --release -p knode-sync --test lost_text` runs more seeds,
//! and `KNODE_SYNC_TRACE=1` says what each one did. Without `KNODE_CLOUD_BIN` there is no server.

#[allow(dead_code)]
#[path = "common/cloud.rs"]
mod cloud;
mod folders;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::teams::InviteLink;
use knode_sync::{Engine, FolderTransport, HttpTransport, Report, Role, SyncError, Transport};
use ulid::Ulid;

use folders::{copy, phrase};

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

/// How many updates a snapshot says it covers.
fn covered(snapshot: &Path) -> u64 {
    let bytes = fs::read(snapshot).unwrap();
    let cursor = bytes.split(|b| *b == b'\n').nth(2).unwrap_or_default();
    let cursor = String::from_utf8_lossy(cursor);
    let numbers = cursor.split(|c: char| !c.is_ascii_alphanumeric());
    numbers.filter_map(|n| n.parse::<u64>().ok()).sum()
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
    for file in here
        .intersection(&there)
        .filter(|f| f.starts_with("snapshots"))
    {
        // Written again under the same name: the one that covers more is the newer.
        match covered(&store.join(file)).cmp(&covered(&folder.join(file))) {
            Ordering::Less => put(folder, store, file),
            Ordering::Greater => put(store, folder, file),
            Ordering::Equal => {}
        }
    }
    for file in here.difference(&there).filter(|f| !f.starts_with("cut")) {
        put(folder, store, file);
    }
}

/// How a device reaches the others.
enum Way {
    Folder(PathBuf),
    Server(HttpTransport),
}

struct Device {
    phrase: String,
    by: Provenance,
    way: Way,
    /// Where it notes which package is its own.
    notes: PathBuf,
    engine: Engine,
    space: Space,
    on: bool,
    /// The step of its last good round.
    synced: usize,
    backup: Option<(PathBuf, bool, usize)>,
}

impl Device {
    fn with<T>(&mut self, work: impl FnOnce(&mut Engine, &mut Space, &dyn Transport) -> T) -> T {
        let folder;
        let carrier: &dyn Transport = match &self.way {
            Way::Server(server) => server,
            Way::Folder(at) => {
                let person = Person::from_phrase(&self.phrase).unwrap();
                folder = FolderTransport::new(at, &person).keeping(Duration::ZERO);
                &folder
            }
        };
        work(&mut self.engine, &mut self.space, carrier)
    }

    fn open_again(&mut self) {
        let person = Person::from_phrase(&self.phrase).unwrap();
        self.engine = Engine::new(person).noting_in(&self.notes);
    }

    fn start(&mut self) {
        self.with(|engine, space, carrier| engine.set_up(space, carrier))
            .unwrap();
        self.on = true;
    }

    /// A round as the service and the apps do it: what was refused is asked for again.
    fn round(&mut self) -> Result<Report, SyncError> {
        self.with(|engine, space, carrier| {
            engine.start_over(space, carrier)?;
            engine.sync(space, carrier)
        })
    }

    fn here(&self) -> PathBuf {
        let Way::Folder(at) = &self.way else {
            unreachable!()
        };
        at.join("spaces").join(&self.space.manifest().id)
    }

    fn body(&self, id: &NodeId) -> String {
        self.space.get_node(id).unwrap().unwrap().body
    }

    fn write(&mut self, id: &NodeId, body: Option<String>, title: Option<String>) {
        let update = NodeUpdate {
            body,
            title,
            ..NodeUpdate::default()
        };
        self.space.update_node(id, update, &self.by).unwrap();
    }

    fn alive(&self) -> Vec<NodeId> {
        let mut all: Vec<_> = self.space.recent(1000).unwrap();
        all.sort_by_key(|n| n.id);
        all.into_iter().map(|n| n.id).collect()
    }

    fn gone(&self) -> Vec<NodeId> {
        let mut all: Vec<_> = self.space.deleted_nodes(1000).unwrap();
        all.sort_by_key(|n| n.id);
        all.into_iter().map(|n| n.id).collect()
    }

    fn last_text(&self, id: &NodeId) -> String {
        self.space.history(id).unwrap().pop().unwrap().body
    }

    fn files_of(&self, id: &NodeId) -> String {
        let files = self.space.attachments(id).unwrap();
        let step = |name: &str| name.trim_end_matches(".txt").parse().unwrap();
        files.iter().map(|f| file(step(&f.name))).collect()
    }

    /// What the person can read without looking for old versions, and the names of the files.
    fn everything(&self) -> String {
        let mut out = String::new();
        for id in self.alive() {
            out += &(self.body(&id) + &self.files_of(&id));
        }
        for id in self.gone() {
            out += &(self.last_text(&id) + &self.files_of(&id));
        }
        out
    }
}

/// What someone wrote in a step: one letter of its own, which an edit cannot cut in two.
fn word(step: usize) -> String {
    char::from_u32(0x4E00 + step as u32).unwrap().to_string()
}

/// A file someone attached in a step.
fn file(step: usize) -> String {
    char::from_u32(0x5E00 + step as u32).unwrap().to_string()
}

fn words(text: &str) -> BTreeSet<String> {
    let ours = text.chars().filter(|c| !c.is_ascii());
    ours.map(String::from).collect()
}

/// `<12>` for each word of a text, and `[12]` for each file.
fn show(text: &str) -> String {
    let one = |c: char| match u32::from(c) {
        n @ 0x4E00..0x5E00 => format!("<{}>", n - 0x4E00),
        n @ 0x5E00..0x6E00 => format!("[{}]", n - 0x5E00),
        _ => c.to_string(),
    };
    text.chars().map(one).collect()
}

fn unshow(w: &str) -> String {
    match w[1..w.len() - 1].parse() {
        Ok(n) if w.starts_with('<') => word(n),
        Ok(n) => file(n),
        _ => w.into(),
    }
}

struct World {
    dir: tempfile::TempDir,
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

fn server() -> Option<&'static str> {
    static SERVER: OnceLock<Option<(cloud::Server, tempfile::TempDir, String)>> = OnceLock::new();
    let server = SERVER.get_or_init(|| {
        let program = cloud::program()?;
        let dir = tempfile::tempdir().unwrap();
        let server = cloud::Server::start(&program, &dir.path().join("data"));
        let url = server.url();
        Some((server, dir, url))
    });
    server.as_ref().map(|(_, _, url)| url.as_str())
}

fn device(
    dir: &Path,
    i: usize,
    phrase: &str,
    who: &str,
    url: Option<&str>,
    space: Space,
) -> Device {
    let person = || Person::from_phrase(phrase).unwrap();
    let way = match url {
        Some(url) => {
            let id = Ulid::generate().to_string();
            Way::Server(HttpTransport::new(url, person(), &id, "device").unwrap())
        }
        None => {
            let folder = dir.join(format!("{i}-carrier"));
            fs::create_dir_all(&folder).unwrap();
            Way::Folder(folder)
        }
    };
    let notes = dir.join(format!("{i}-notes"));
    Device {
        phrase: phrase.into(),
        by: Provenance::person(who),
        engine: Engine::new(person()).noting_in(&notes),
        notes,
        way,
        space,
        on: false,
        synced: 0,
        backup: None,
    }
}

fn world(seed: u64) -> (World, bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let url = if seed % 5 == 4 { server() } else { None };
    let ada = phrase();
    let space = Space::create(root.join("0.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let mut first = device(&root, 0, &ada, "Ada", url, space);
    if let Way::Server(server) = &first.way {
        server.register("Ada", None).unwrap();
    }
    first.start();
    for i in 0..3 {
        let note = NewNode::note(format!("N{i}"), format!("start{i}."));
        first.space.create_node(note, &first.by).unwrap();
    }
    first.round().unwrap();
    if url.is_none() {
        copy(&root.join("0-carrier"), &root.join("store"));
    }
    let mut grace = None;
    if url.is_some() {
        let made = first.with(|e, s, c| e.invite(s, c, Role::Editor, None).unwrap());
        grace = Some((phrase(), InviteLink::parse(&made.link).unwrap()));
    }
    let mut world = World {
        dir,
        devices: vec![first],
        store: seed % 2 == 0,
        space: id.clone(),
    };
    for i in 1..3 {
        let space = Space::create_with_id(root.join(format!("{i}.knode")), "Garden", &id).unwrap();
        let mut one = match &grace {
            Some((phrase, link)) if i == 2 => {
                let mut one = device(&root, i, phrase, "Grace", url, space);
                let Way::Server(server) = &one.way else {
                    unreachable!()
                };
                server.register("Grace", Some(&link.code)).unwrap();
                one.engine.accept_invite(link, server).unwrap();
                world.devices[0].round().unwrap();
                one
            }
            _ => device(&root, i, &ada, "Ada", url, space),
        };
        if url.is_none() {
            copy(&root.join("0-carrier"), &root.join(format!("{i}-carrier")));
        }
        one.start();
        one.round().unwrap();
        world.devices.push(one);
    }
    (world, url.is_some())
}

/// What was written, and what became of it as far as its person decided.
#[derive(Default)]
struct Told {
    /// Each word or file: on which device, in which step and in which note.
    wrote: BTreeMap<String, (usize, usize, NodeId)>,
    /// What went from the device its person was at when they erased it, or when they put a backup
    /// of the package back.
    erased: BTreeSet<(usize, String)>,
    /// What was sent after the backup its device went back to: it comes back with its note, if the
    /// note was not over.
    back: BTreeSet<(usize, String)>,
    /// What an edit that had it on screen replaced.
    replaced: BTreeSet<String>,
    /// The notes erased for good while the space synced, and whether that was sent, or else where
    /// it still is.
    over: BTreeMap<NodeId, Option<(usize, usize)>>,
    /// The notes that travel. The rest are the copies of one device.
    shared: BTreeSet<NodeId>,
    /// What was ever in a copy of a device.
    copies: BTreeSet<(usize, String)>,
}

fn run(seed: u64) -> Result<(), String> {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut world, server) = world(seed);
    let forks = seed % 5 < 2;
    let mut told = Told {
        shared: world.devices[0].alive().into_iter().collect(),
        ..Told::default()
    };
    let mut steps = Vec::new();
    for step in 1..=STEPS {
        let i = r.below(3) as usize;
        let device = &mut world.devices[i];
        for id in device.gone() {
            if !told.shared.contains(&id) {
                let text = device.last_text(&id) + &device.files_of(&id);
                told.copies.extend(words(&text).into_iter().map(|w| (i, w)));
            }
        }
        let (alive, gone) = (device.alive(), device.gone());
        let mut pick = |from: &[NodeId]| match from.len() {
            0 => None,
            n => Some(from[r.below(n as u64) as usize]),
        };
        let (here, dead) = (pick(&alive), pick(&gone));
        let name = |id: &NodeId| id.to_string()[22..].to_owned();
        let did = match (r.below(24), here, dead) {
            (0..=3, Some(id), _) => {
                let word = word(step);
                let body = device.body(&id);
                let body = match r.below(3) {
                    0 => word.clone() + &body,
                    _ => body + &word,
                };
                device.write(&id, Some(body), None);
                told.wrote.insert(word, (i, step, id));
                format!("write {}", name(&id))
            }
            (4, Some(id), _) => {
                let word = word(step);
                told.replaced.extend(words(&device.body(&id)));
                device.write(&id, Some(word.clone()), None);
                told.wrote.insert(word, (i, step, id));
                format!("write anew {}", name(&id))
            }
            (5, Some(id), _) => {
                device.write(&id, None, Some(format!("Title {step}")));
                format!("rename {}", name(&id))
            }
            (6, Some(id), _) => {
                let file = file(step);
                let called = format!("{step}.txt");
                let bytes = file.clone().into_bytes();
                device
                    .space
                    .attach(&id, &called, &bytes[..], &device.by)
                    .unwrap();
                told.wrote.insert(file, (i, step, id));
                format!("attach to {}", name(&id))
            }
            (7 | 8, Some(id), _) => {
                device.space.delete_node(&id, &device.by).unwrap();
                format!("delete {}", name(&id))
            }
            (9 | 10, _, Some(id)) => {
                let versions = device.space.history(&id).unwrap();
                let back = r.below(versions.len().min(3) as u64) as usize;
                let version = &versions[versions.len() - 1 - back];
                let kept = words(&version.body);
                let last = words(&device.last_text(&id));
                told.replaced.extend(last.difference(&kept).cloned());
                device.space.restore(&id, version.seq, &device.by).unwrap();
                told.shared.insert(id);
                format!("restore {} {back} back", name(&id))
            }
            (11 | 12, _, _) if r.below(2) == 0 => {
                let Some(id) = (if r.below(2) == 0 { here } else { dead })
                    .or(here)
                    .or(dead)
                else {
                    continue;
                };
                let is_shared = told.shared.contains(&id);
                let versions = device.space.history(&id).unwrap();
                let mut text: String = versions.iter().map(|v| v.body.as_str()).collect();
                text += &device.files_of(&id);
                if let Err(e) = device.space.purge(&id, &device.by) {
                    assert!(server && i == 2 && is_shared && device.on, "{e}");
                    continue;
                }
                told.erased.extend(words(&text).into_iter().map(|w| (i, w)));
                if is_shared && device.on {
                    told.over.insert(id, Some((i, step)));
                }
                format!("erase {}", name(&id))
            }
            (13, _, _) => {
                if device.on {
                    device.space.disable_sync().unwrap();
                    device.on = false;
                    "stop".into()
                } else {
                    device.start();
                    "start".into()
                }
            }
            (14..=17, _, _) if device.on => match device.round() {
                Ok(report) => {
                    device.synced = step;
                    for sent in told.over.values_mut() {
                        if sent.is_some_and(|(whose, _)| whose == i) {
                            *sent = None;
                        }
                    }
                    match report.refused.is_empty() {
                        true => "sync".into(),
                        false => format!("sync: {:?}", report.refused),
                    }
                }
                Err(e) => format!("sync: {e}"),
            },
            (18, _, _) if device.on => match r.below(3) {
                0 => match device.with(|e, s, c| e.compact(s, c)) {
                    Ok(()) => "snapshot".into(),
                    Err(e) => format!("snapshot: {e}"),
                },
                _ => {
                    device.engine.capture(&mut device.space).unwrap();
                    "capture".into()
                }
            },
            (19, _, _) if device.on && forks => match device.with(|e, s, c| e.change_key(s, c)) {
                Ok(_) => "change key".into(),
                Err(e) => format!("change key: {e}"),
            },
            (19, _, _) if !forks => match device.backup.take() {
                None => {
                    let to = world.dir.path().join(format!("backup-{step}"));
                    copy(device.space.path(), &to);
                    device.backup = Some((to, device.on, step));
                    "back up".into()
                }
                Some((from, on, made)) => {
                    let back = told
                        .wrote
                        .iter()
                        .filter(|(_, (whose, at, _))| *whose == i && *at > made);
                    told.back.extend(back.map(|(word, _)| (i, word.clone())));
                    // What was sent comes back from the others. The rest, and what was in the
                    // copies of notes erased elsewhere, was only here.
                    for (word, (whose, at, _)) in &told.wrote {
                        let only = *at > device.synced || told.copies.contains(&(i, word.clone()));
                        if *whose == i && only {
                            told.erased.insert((i, word.clone()));
                        }
                    }
                    told.over
                        .retain(|_, sent| sent.is_none_or(|(whose, _)| whose != i));
                    let path = device.space.path().to_owned();
                    let spare = world.dir.path().join(format!("spare-{step}.knode"));
                    let spare = Space::create(spare, "x").unwrap();
                    drop(std::mem::replace(&mut device.space, spare));
                    fs::remove_dir_all(&path).unwrap();
                    copy(&from, &path);
                    device.space = Space::open(&path).unwrap();
                    device.on = on;
                    device.open_again();
                    "put the backup back".into()
                }
            },
            (20, _, _) => {
                device.open_again();
                "open again".into()
            }
            (21..=23, _, _) if !server => {
                let j = (i + 1 + r.below(2) as usize) % 3;
                world.meet(i, j, || r.below(8) == 0);
                format!("meet {j}")
            }
            _ => continue,
        };
        steps.push(format!("<{step}> {i} {did}"));
        if let Ok(word) = std::env::var("KNODE_SYNC_WORD") {
            let word = unshow(&word);
            let has = |d: &Device| {
                d.on.to_string()
                    + if d.everything().contains(&word) {
                        " yes"
                    } else {
                        " no"
                    }
            };
            let all: Vec<_> = world.devices.iter().map(has).collect();
            println!("<{step}> {i} {did}: {}", all.join(", "));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let trace = std::env::var("KNODE_SYNC_TRACE").is_ok();
    for device in &mut world.devices {
        if !device.on {
            device.start();
        }
    }
    let mut why = Vec::new();
    for round in 0..8 {
        why.clear();
        for i in 0..3 {
            // What was refused is asked for again, which waits for hours.
            world.devices[i].with(|engine, space, carrier| {
                space.set_sync_value("rechecked", None).unwrap();
                engine.start_over(space, carrier).unwrap();
            });
            let report = world.devices[i].round();
            if trace {
                println!("round {round} {i}: {report:?}");
            }
            match report {
                Err(e) => why.push(format!("{i} stops: {e}")),
                Ok(r) if r.missing + r.waiting + r.lost + r.refused.len() as u64 > 0 => {
                    why.push(format!("{i} is not up to date: {r:?}"));
                }
                Ok(_) => {}
            }
            for j in 0..3 {
                if !server {
                    world.meet(i, j, || false);
                }
            }
        }
    }
    if let Ok(word) = std::env::var("KNODE_SYNC_WORD") {
        let word = unshow(&word);
        for (i, d) in world.devices.iter().enumerate() {
            for id in d.alive().into_iter().chain(d.gone()) {
                let h = d.space.history(&id).unwrap();
                if h.iter().any(|v| v.body.contains(&word)) || word == id.to_string()[22..] {
                    let node = d.space.get_node(&id).unwrap().map(|n| n.body);
                    let h: Vec<_> = h.iter().map(|v| v.body.as_str()).collect();
                    println!("{}", show(&format!("= {i} {id} {node:?} {h:?}")));
                }
            }
        }
    }
    let all: Vec<String> = world.devices.iter().map(Device::everything).collect();
    for (word, (whose, _, id)) in &told.wrote {
        let one = (*whose, word.clone());
        let decided = told.replaced.contains(word)
            || told.erased.contains(&one)
            || (told.back.contains(&one) && told.over.contains_key(id));
        if !decided && !all[*whose].contains(word) {
            why.push(format!("lost {word} of {whose}"));
        }
    }
    let notes = |device: &Device| -> Vec<_> {
        let of = |id| {
            let node = device.space.get_node(&id).unwrap().unwrap();
            (id, node.title, node.body, device.files_of(&id))
        };
        device.alive().into_iter().map(of).collect()
    };
    let shown: Vec<_> = world.devices.iter().map(notes).collect();
    if shown[0] != shown[1] || shown[1] != shown[2] {
        why.push(format!("they differ: {shown:#?}"));
    }
    for (id, ..) in &shown[0] {
        if told.over.contains_key(id) {
            why.push(format!("{id} came back"));
        }
    }
    let mut copies = BTreeSet::new();
    for id in world.devices.iter().flat_map(Device::gone) {
        if !told.shared.contains(&id) && !copies.insert(id) {
            why.push(format!("the copy {id} travelled"));
        }
    }
    if trace {
        println!("{}", steps.join("\n"));
    }
    match why.is_empty() {
        true => Ok(()),
        false => Err(show(&format!(
            "{}\n  {}",
            why.join("\n  "),
            steps.join("; ")
        ))),
    }
}

#[test]
fn no_text_is_lost_and_devices_end_the_same() {
    let seeds: Vec<u64> = match std::env::var("KNODE_SYNC_SEEDS") {
        Ok(range) => {
            let (from, to) = range.split_once("..").expect("from..to");
            (from.parse().unwrap()..to.parse().unwrap()).collect()
        }
        Err(_) => (1..26).collect(),
    };
    let mut bad = Vec::new();
    let count = seeds.len();
    for seed in seeds {
        let done = std::panic::catch_unwind(|| run(seed));
        if let Err(why) = done.unwrap_or_else(|_| Err("it panicked".into())) {
            println!("seed {seed}: {why}");
            bad.push(seed);
        }
    }
    println!("{} of {count} bad", bad.len());
    assert!(bad.is_empty(), "seeds that fail: {bad:?}");
}

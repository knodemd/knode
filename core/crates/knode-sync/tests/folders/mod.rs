//! Devices of one person, each with a folder of its own that another program mirrors.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport, Report, SyncError};

pub struct Device {
    pub space: Space,
    pub engine: Engine,
    pub folder: PathBuf,
    pub person: Person,
}

impl Device {
    pub fn new(dir: &Path, phrase: &str, name: &str, space: Space) -> Device {
        let person = Person::from_phrase(phrase).unwrap();
        let folder = dir.join(format!("{name}-carrier"));
        fs::create_dir_all(&folder).unwrap();
        let mut device = Device {
            space,
            engine: Engine::new(Person::from_phrase(phrase).unwrap()),
            folder,
            person,
        };
        let carrier = device.carrier();
        device.engine.set_up(&mut device.space, &carrier).unwrap();
        device
    }

    pub fn carrier(&self) -> FolderTransport {
        FolderTransport::new(&self.folder, &self.person)
    }

    pub fn sync(&mut self) -> Report {
        self.try_sync().unwrap()
    }

    pub fn try_sync(&mut self) -> Result<Report, SyncError> {
        let carrier = self.carrier();
        self.engine.sync(&mut self.space, &carrier)
    }

    pub fn change_key(&mut self) {
        let carrier = self.carrier();
        self.engine.change_key(&mut self.space, &carrier).unwrap();
    }

    pub fn here(&self) -> PathBuf {
        self.folder.join("spaces").join(&self.space.manifest().id)
    }

    pub fn note(&mut self, title: &str, body: &str) -> NodeId {
        let note = NewNode::note(title, body);
        self.space
            .create_node(note, &Provenance::person("Ada"))
            .unwrap()
            .id
    }

    pub fn write(&mut self, id: &NodeId, body: &str) {
        let update = NodeUpdate {
            body: Some(body.into()),
            ..NodeUpdate::default()
        };
        self.space
            .update_node(id, update, &Provenance::person("Ada"))
            .unwrap();
    }

    pub fn body(&self, id: &NodeId) -> String {
        self.space.get_node(id).unwrap().unwrap().body
    }
}

/// Copies the files `to` lacks.
pub fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let there = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &there);
        } else if !there.exists() {
            fs::copy(entry.path(), there).unwrap();
        }
    }
}

pub fn mirror(one: &Device, other: &Device) {
    copy(&one.folder, &other.folder);
    copy(&other.folder, &one.folder);
}

/// The folder of `loser` ends as the mirror leaves it: what `winner` sent, and nothing else.
pub fn replace(winner: &Device, loser: &Device) {
    fs::remove_dir_all(loser.here()).unwrap();
    copy(&winner.here(), &loser.here());
}

pub fn settle(one: &mut Device, other: &mut Device) {
    for _ in 0..3 {
        one.sync();
        other.sync();
        mirror(one, other);
    }
    let last = [one.sync(), other.sync()];
    for report in last {
        assert_eq!((report.refused, report.missing), (Vec::new(), 0));
        assert_eq!(report.waiting, 0);
    }
}

pub fn phrase() -> String {
    Person::generate().phrase().to_string()
}

pub fn two(dir: &Path) -> (Device, Device, NodeId) {
    let phrase = phrase();
    let space = Space::create(dir.join("Mac.knode"), "Garden").unwrap();
    let id = space.manifest().id.clone();
    let mut mac = Device::new(dir, &phrase, "Mac", space);
    let plan = mac.note("Plan", "One. Two.");
    mac.sync();
    copy(&mac.folder, &dir.join("Phone-carrier"));
    let space = Space::create_with_id(dir.join("Phone.knode"), "Garden", &id).unwrap();
    let mut phone = Device::new(dir, &phrase, "Phone", space);
    settle(&mut mac, &mut phone);
    (mac, phone, plan)
}

/// The title and the text of each note, sorted: two written in the same millisecond have no order.
pub fn texts(d: &Device) -> Vec<(String, String)> {
    let mut all: Vec<_> = d
        .space
        .recent(100)
        .unwrap()
        .into_iter()
        .map(|n| {
            let n = d.space.get_node(&n.id).unwrap().unwrap();
            (n.title, n.body)
        })
        .collect();
    all.sort();
    all
}

pub fn erase(device: &mut Device, id: &NodeId) {
    let ada = Provenance::person("Ada");
    device.space.delete_node(id, &ada).unwrap();
    device.space.purge(id, &ada).unwrap();
}

pub fn stop(device: &mut Device) {
    device.space.disable_sync().unwrap();
}

pub fn start(device: &mut Device) {
    let carrier = device.carrier();
    device.engine.set_up(&mut device.space, &carrier).unwrap();
}

/// How many notes have this in their text.
pub fn with(device: &Device, text: &str) -> usize {
    let all = texts(device);
    all.iter().filter(|(_, body)| body.contains(text)).count()
}

/// Brings a deleted note back.
pub fn restore(d: &mut Device, id: &NodeId) {
    let seq = d
        .space
        .history(id)
        .unwrap()
        .iter()
        .map(|h| h.seq)
        .max()
        .unwrap();
    d.space
        .restore(id, seq, &Provenance::person("Ada"))
        .unwrap();
}

/// The title and the last text of each note in Recently Deleted.
pub fn trash(device: &Device) -> Vec<(String, String)> {
    let gone = device.space.deleted_nodes(1000).unwrap();
    gone.iter()
        .map(|n| {
            let last = device.space.history(&n.id).unwrap().pop().unwrap();
            (last.title, last.body)
        })
        .collect()
}

/// How many notes in Recently Deleted have this in their text.
pub fn trash_with(device: &Device, text: &str) -> usize {
    let all = trash(device);
    all.iter().filter(|(_, body)| body.contains(text)).count()
}

/// Puts the package of a device back as a copy of it has it, and opens the program again.
pub fn put_back(device: &mut Device, backup: &Path, spare: &Path) {
    let path = device.space.path().to_owned();
    let phrase = device.person.phrase().to_string();
    let spare = spare.join(format!("{}.knode", ulid::Ulid::generate()));
    // The package cannot be changed while it is open.
    let empty = Space::create(&spare, "x").unwrap();
    drop(std::mem::replace(&mut device.space, empty));
    fs::remove_dir_all(&path).unwrap();
    copy(backup, &path);
    device.space = Space::open(&path).unwrap();
    device.engine = Engine::new(Person::from_phrase(&phrase).unwrap());
    fs::remove_dir_all(spare).unwrap();
}

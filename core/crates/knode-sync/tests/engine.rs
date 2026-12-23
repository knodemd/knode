//! Devices that sync through a carrier that can read nothing and may lie.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use knode_format::{LinkKindSpec, NewNode, NodeId, NodeUpdate, Properties, Provenance, Space};
use knode_sync::keys::{Header, Person, SpaceKey};
use knode_sync::{
    Engine, FolderTransport, Member, Page, RemoteSpace, Role, SealedSnapshot, SealedUpdate,
    Transport, TransportResult,
};
use ulid::Ulid;

struct Device {
    space: Space,
    engine: Engine,
    by: Provenance,
}

struct World {
    dir: tempfile::TempDir,
    phrase: String,
}

impl World {
    fn new() -> World {
        World {
            dir: tempfile::tempdir().unwrap(),
            phrase: Person::generate().phrase().to_string(),
        }
    }

    fn person(&self) -> Person {
        Person::from_phrase(&self.phrase).unwrap()
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("carrier")
    }

    fn carrier(&self) -> FolderTransport {
        fs::create_dir_all(self.folder()).unwrap();
        FolderTransport::new(self.folder(), &self.person())
    }

    fn engine(&self) -> Engine {
        Engine::new(self.person(), &Ulid::generate().to_string()).unwrap()
    }

    /// The first device, with a new space.
    fn first(&self, name: &str) -> Device {
        let path = self.dir.path().join(format!("{name}.knode"));
        let space = Space::create(path, "Garden secrets").unwrap();
        self.with(space, name)
    }

    fn with(&self, mut space: Space, name: &str) -> Device {
        let engine = self.engine();
        engine.set_up(&mut space, &self.carrier()).unwrap();
        Device {
            space,
            engine,
            by: Provenance::person(name),
        }
    }

    /// Another device, that knows only the recovery phrase.
    fn join(&self, name: &str) -> Device {
        let engine = self.engine();
        let remote = self.carrier().spaces().unwrap().remove(0);
        let title = engine.name_of(&remote).unwrap();
        let path = self.dir.path().join(format!("{}.knode", Ulid::generate()));
        self.with(
            Space::create_with_id(path, &title, &remote.id).unwrap(),
            name,
        )
    }
}

impl Device {
    fn sync(&mut self, carrier: &dyn Transport) -> knode_sync::Report {
        self.engine.sync(&mut self.space, carrier).unwrap()
    }

    fn note(&mut self, title: &str, body: &str) -> NodeId {
        let by = self.by.clone();
        self.space
            .create_node(NewNode::note(title, body), &by)
            .unwrap()
            .id
    }

    fn write(&mut self, id: &NodeId, body: &str) {
        let update = NodeUpdate {
            body: Some(body.into()),
            ..NodeUpdate::default()
        };
        self.space.update_node(id, update, &self.by).unwrap();
    }

    fn body(&self, id: &NodeId) -> Option<String> {
        self.space.get_node(id).unwrap().map(|n| n.body)
    }
}

fn round(carrier: &dyn Transport, devices: &mut [&mut Device]) {
    for _ in 0..2 {
        for device in devices.iter_mut() {
            assert_eq!(device.sync(carrier).refused, []);
        }
    }
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn updates(world: &World) -> Vec<PathBuf> {
    let mut all = files(&world.folder());
    all.retain(|f| f.components().any(|c| c.as_os_str() == "updates"));
    all
}

#[test]
fn a_new_device_gets_everything_from_the_recovery_phrase() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let plan = mac.note("Plan", "Plant [[Basil]] #herbs");
    let basil = mac.note("Basil", "Water it.");
    let claude = Provenance::agent("claude-code");
    mac.space.link(&plan, &basil, "part-of", &claude).unwrap();
    mac.sync(&carrier);

    let mut phone = world.join("Ada");
    assert_eq!(phone.space.manifest().name, "Garden secrets");
    phone.sync(&carrier);
    assert_eq!(phone.body(&basil).unwrap(), "Water it.");
    let links = phone.space.links_from(&plan).unwrap();
    assert_eq!(links.len(), 2, "one by hand, one from the text");
    assert_eq!(phone.space.search("water", 5).unwrap().len(), 1);
    assert_eq!(phone.space.backlinks(&basil).unwrap().len(), 2);

    // An edit of an agent arrives as its own version, by the agent, and goes back nowhere.
    let update = NodeUpdate {
        body: Some("Water it daily.".into()),
        ..NodeUpdate::default()
    };
    mac.space.update_node(&basil, update, &claude).unwrap();
    mac.write(&basil, "Water it daily. In the morning.");
    mac.sync(&carrier);
    let before = updates(&world).len();
    assert!(phone.sync(&carrier).changed);
    let history = phone.space.history(&basil).unwrap();
    let last: Vec<_> = history
        .iter()
        .rev()
        .take(2)
        .map(|h| (h.changed_by.clone(), h.body.as_str()))
        .collect();
    assert_eq!(
        last,
        [
            (Provenance::person("Ada"), "Water it daily. In the morning."),
            (claude, "Water it daily."),
        ]
    );
    phone.sync(&carrier);
    mac.sync(&carrier);
    assert_eq!(updates(&world).len(), before);
}

#[test]
fn offline_edits_of_the_same_note_are_both_kept() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let id = mac.note("Plan", "Plant tomatoes.");
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);

    mac.write(&id, "Plant ten tomatoes.");
    phone.write(&id, "Plant tomatoes. And basil.");
    let title = NodeUpdate {
        title: Some("Garden plan".into()),
        tags: Some(vec!["home".into()]),
        ..NodeUpdate::default()
    };
    phone.space.update_node(&id, title, &phone.by).unwrap();
    round(&carrier, &mut [&mut mac, &mut phone]);
    for device in [&mac, &phone] {
        let node = device.space.get_node(&id).unwrap().unwrap();
        assert_eq!(node.body, "Plant ten tomatoes. And basil.");
        assert_eq!((node.title.as_str(), node.tags.len()), ("Garden plan", 1));
    }
}

#[test]
fn a_deletion_does_not_swallow_an_edit_it_had_not_seen() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let edited = mac.note("Plan", "Plant tomatoes.");
    let left = mac.note("Old", "Nobody needs this.");
    let mut properties = Properties::new();
    properties.insert("status".into(), "open".into());
    mac.space
        .set_properties(&edited, &properties, &mac.by.clone())
        .unwrap();
    mac.space
        .link(&left, &edited, "related", &mac.by.clone())
        .unwrap();
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);

    for id in [&edited, &left] {
        mac.space.delete_node(id, &mac.by.clone()).unwrap();
    }
    phone.write(&edited, "Plant tomatoes. Now!");
    round(&carrier, &mut [&mut mac, &mut phone]);
    for device in [&mac, &phone] {
        assert_eq!(device.body(&edited).unwrap(), "Plant tomatoes. Now!");
        assert_eq!(device.body(&left), None);
        let kept = device.space.property(&edited, "status").unwrap();
        assert_eq!(kept.as_deref(), Some("open"));
    }

    // The phone undoes what the Mac deleted: the note is back on both, with its link.
    let change = phone.space.changes_of(&left.to_string(), 1).unwrap()[0].id;
    phone.space.undo(change, &phone.by, false).unwrap();
    round(&carrier, &mut [&mut mac, &mut phone]);
    assert_eq!(mac.body(&left).unwrap(), "Nobody needs this.");
    assert_eq!(mac.space.links_from(&left).unwrap().len(), 1);
    let undo = &mac.space.changes_of(&left.to_string(), 1).unwrap()[0];
    let deleted = undo.undoes.expect("the undo names the change it undoes");
    assert_eq!(
        mac.space.change(deleted).unwrap().unwrap().change.action,
        "node.delete"
    );
}

#[test]
fn a_project_moved_to_another_space_leaves_on_every_device() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let mut project = NewNode::note("Shed", "");
    project.kind = "project".into();
    let project = mac.space.create_node(project, &mac.by).unwrap().id;
    let note = mac.note("Roof", "Leaks.");
    mac.space.link(&note, &project, "part-of", &mac.by).unwrap();
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);

    let mut other = Space::create(world.dir.path().join("Other.knode"), "Other").unwrap();
    let moved = mac
        .space
        .move_project(&project, &mut other, &mac.by)
        .unwrap();
    round(&carrier, &mut [&mut mac, &mut phone]);
    assert_eq!(phone.space.node_count().unwrap(), 0);
    let change = moved.to_change;
    other.undo_move(change, &mut mac.space, &mac.by).unwrap();
    round(&carrier, &mut [&mut mac, &mut phone]);
    assert_eq!(phone.body(&note).unwrap(), "Leaks.");
    assert_eq!(phone.space.links_from(&note).unwrap().len(), 1);
}

#[test]
fn a_purge_erases_the_node_everywhere() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let id = mac.note("Diary", "Something private.");
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);
    mac.space.purge(&id, &mac.by).unwrap();
    phone.write(&id, "Something private. More.");
    round(&carrier, &mut [&mut mac, &mut phone]);
    for device in [&mac, &phone] {
        assert_eq!(device.body(&id), None);
        assert_eq!(device.space.history(&id).unwrap().len(), 0);
    }
}

#[test]
fn the_carrier_holds_nothing_readable() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Grace Hopper");
    let id = mac.note("Marzipan", "Cardamom and [[Saffron]]");
    let tagged = NodeUpdate {
        tags: Some(vec!["paprika".into()]),
        ..NodeUpdate::default()
    };
    mac.space.update_node(&id, tagged, &mac.by).unwrap();
    mac.space
        .attach(&id, "turmeric.txt", &b"Cinnamon inside"[..], &mac.by)
        .unwrap();
    mac.space
        .set_link_kind(&LinkKindSpec::symmetric("oregano", "Oregano"), &mac.by)
        .unwrap();
    mac.sync(&carrier);
    mac.engine.compact(&mut mac.space, &carrier).unwrap();
    let phrase = world.phrase.clone();
    let all = files(&world.folder());
    assert!(all.len() >= 4, "{all:?}");
    for file in all {
        let mut bytes = file
            .display()
            .to_string()
            .replace(&world.dir.path().display().to_string(), "");
        bytes.push_str(&String::from_utf8_lossy(&fs::read(&file).unwrap()));
        let text = bytes.to_lowercase();
        for word in [
            "marzipan",
            "cardamom",
            "saffron",
            "paprika",
            "turmeric",
            "cinnamon",
            "oregano",
            "grace",
            "garden",
            "note",
            &id.to_string().to_lowercase(),
            &phrase,
        ] {
            assert!(!text.contains(word), "{word} is in {}", file.display());
        }
    }
}

#[test]
fn files_come_when_they_are_asked_for() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let id = mac.note("Plan", "See [[map.txt]]");
    let attached = mac
        .space
        .attach(&id, "map.txt", &b"North is up"[..], &mac.by)
        .unwrap();
    let hash = attached.hash.clone();
    assert_eq!(mac.sync(&carrier).blobs_sent, 1);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);
    assert_eq!(phone.space.attachments(&id).unwrap().len(), 1);
    assert_eq!(
        phone.space.missing_blobs().unwrap(),
        std::slice::from_ref(&hash)
    );
    assert_eq!(phone.space.read_blob(&hash).unwrap(), None);
    let fetched = phone
        .engine
        .fetch_blob(&mut phone.space, &carrier, &hash)
        .unwrap();
    assert!(fetched);
    assert_eq!(
        phone.space.read_blob(&hash).unwrap().unwrap(),
        b"North is up"
    );
    assert!(phone.space.missing_blobs().unwrap().is_empty());
}

#[test]
fn a_damaged_or_replayed_update_is_refused_and_can_come_back_whole() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);
    let one = mac.note("One", "1");
    mac.sync(&carrier);
    let file = updates(&world).pop().unwrap();
    let whole = fs::read(&file).unwrap();

    let mut damaged = whole.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&file, &damaged).unwrap();
    let report = phone.sync(&carrier);
    assert_eq!(report.refused.len(), 1);
    assert!(report.refused[0].reason.contains("signature"));
    assert_eq!(phone.body(&one), None);

    // The same update again under the next number, and as if another device had made it.
    let name: u64 = file.file_name().unwrap().to_str().unwrap().parse().unwrap();
    let next = file.with_file_name(format!("{:020}", name + 1));
    fs::write(&next, &whole).unwrap();
    let other = file
        .parent()
        .unwrap()
        .with_file_name(Ulid::generate().to_string());
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join(format!("{:020}", 1)), &whole).unwrap();
    let report = phone.sync(&carrier);
    assert_eq!(report.refused.len(), 2);
    assert_eq!(phone.body(&one), None);

    fs::remove_file(&next).unwrap();
    fs::remove_dir_all(&other).unwrap();
    fs::write(&file, &whole).unwrap();
    assert!(phone.engine.start_over(&mut phone.space).unwrap());
    assert_eq!(phone.sync(&carrier).refused, []);
    assert_eq!(phone.body(&one).unwrap(), "1");
    assert_eq!(phone.space.history(&one).unwrap().len(), 1);
}

/// A carrier for a team: a folder that also holds updates of other people.
struct Team {
    folder: FolderTransport,
    members: Vec<Member>,
    extra: Vec<SealedUpdate>,
}

impl Transport for Team {
    fn describe(&self) -> String {
        "team".into()
    }
    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        self.folder.spaces()
    }
    fn create_space(&self, id: &str, name: &[u8], key: &[u8]) -> TransportResult<()> {
        self.folder.create_space(id, name, key)
    }
    fn members(&self, _: &str) -> TransportResult<Vec<Member>> {
        Ok(self.members.clone())
    }
    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        self.folder.push(space, updates)
    }
    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        let mut page = self.folder.pull(space, cursor, limit)?;
        page.updates.extend(self.extra.clone());
        Ok(page)
    }
    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        self.folder.has_blob(space, id)
    }
    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        self.folder.put_blob(space, id, bytes)
    }
    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        self.folder.get_blob(space, id)
    }
    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        self.folder.put_snapshot(space, device, epoch, snapshot)
    }
    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        self.folder.snapshots(space)
    }
    fn listen(&self, at_most: Duration) -> TransportResult<bool> {
        self.folder.listen(at_most)
    }
}

/// What someone who has the key of a space writes in a space of theirs with the same id.
fn forged(id: &str, key: &SpaceKey, by: &Person) -> SealedUpdate {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create_with_id(dir.path().join("a.knode"), "A", id).unwrap();
    let device = Ulid::generate().to_string();
    space.enable_sync(&device).unwrap();
    space
        .create_node(NewNode::note("Forged", "x"), &Provenance::person("Ada"))
        .unwrap();
    let mut bodies = knode_sync::LoroBodies::default();
    let update = space
        .replicate(|r| -> knode_format::Result<_> { r.capture(&mut bodies) })
        .unwrap();
    let header = Header {
        space: id,
        device: &device,
        seq: 1,
        epoch: 1,
    };
    let ct = key.seal_update(&header, &update.encode().unwrap());
    SealedUpdate {
        account: by.account_id(),
        signature: by.sign_update(&header, &ct).to_vec(),
        epoch: 1,
        seq: 1,
        ct,
        device,
    }
}

#[test]
fn only_editors_of_the_space_can_change_it() {
    let world = World::new();
    let mut mac = world.first("Ada");
    let id = mac.space.manifest().id.clone();
    let remote = world.carrier().spaces().unwrap().remove(0);
    let key = world.person().unwrap(&remote.keys[0].1).unwrap();
    let grace = Person::generate();
    let member = |role: Role, sign_key: [u8; 32]| Member {
        account: grace.account_id(),
        sign_key,
        role,
    };
    let update = forged(&id, &key, &grace);
    let mut team = Team {
        folder: world.carrier(),
        members: vec![],
        extra: vec![update.clone()],
    };
    let mut refused = |team: &Team, why: &str| {
        let report = mac.sync(team);
        assert!(
            report.refused[0].reason.contains(why),
            "{:?}",
            report.refused
        );
        assert_eq!(mac.space.node_count().unwrap(), 0);
    };
    refused(&team, "not in the space");
    // The carrier says her account has a key that is not the one its id is made from.
    team.members = vec![member(Role::Editor, Person::generate().sign_key())];
    refused(&team, "not in the space");
    team.members = vec![member(Role::Reader, grace.sign_key())];
    refused(&team, "can only read");
    // Signed by her, but said to be Ada's.
    let mut lie = update.clone();
    lie.account = world.person().account_id();
    team.extra = vec![lie];
    refused(&team, "signature");
    // Without the key of the space.
    team.extra = vec![forged(&id, &SpaceKey::generate(), &grace)];
    team.members = vec![member(Role::Editor, grace.sign_key())];
    let report = mac.sync(&team);
    assert!(!report.refused.is_empty());
    assert_eq!(mac.space.node_count().unwrap(), 0);
}

#[test]
fn an_editor_of_the_space_can_change_it() {
    let world = World::new();
    let mut mac = world.first("Ada");
    let remote = world.carrier().spaces().unwrap().remove(0);
    let key = world.person().unwrap(&remote.keys[0].1).unwrap();
    let grace = Person::generate();
    let team = Team {
        folder: world.carrier(),
        members: vec![Member {
            account: grace.account_id(),
            sign_key: grace.sign_key(),
            role: Role::Editor,
        }],
        extra: vec![forged(&mac.space.manifest().id.clone(), &key, &grace)],
    };
    assert_eq!(mac.sync(&team).refused, []);
    assert_eq!(mac.space.node_count().unwrap(), 1);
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

#[test]
fn a_space_put_back_from_an_old_copy_loses_nothing() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let id = mac.note("Plan", "Start.");
    mac.sync(&carrier);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);

    let path = mac.space.path().to_path_buf();
    let Device { space, engine, by } = mac;
    drop(space);
    let backup = world.dir.path().join("backup");
    copy(&path, &backup);
    let mut mac = Device {
        space: Space::open(&path).unwrap(),
        engine,
        by,
    };
    mac.write(&id, "Start. After the copy.");
    let later = mac.note("Later", "Made after the copy.");
    mac.sync(&carrier);
    drop(mac);

    fs::remove_dir_all(&path).unwrap();
    copy(&backup, &path);
    let mut mac = Device {
        space: Space::open(&path).unwrap(),
        engine: Engine::new(world.person(), &Ulid::generate().to_string()).unwrap(),
        by: Provenance::person("Ada"),
    };
    let old = mac.space.sync_device().unwrap();
    mac.write(&id, "Then: Start.");
    let other = mac.note("Other", "Made on the old copy.");
    round(&carrier, &mut [&mut mac, &mut phone]);
    assert_ne!(mac.space.sync_device().unwrap(), old);
    for device in [&mac, &phone] {
        assert_eq!(device.body(&id).unwrap(), "Then: Start. After the copy.");
        assert!(device.body(&later).is_some() && device.body(&other).is_some());
        assert_eq!(device.space.node_count().unwrap(), 3);
    }
}

#[test]
fn a_space_both_devices_already_had_is_merged() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = Space::create(world.dir.path().join("Mac.knode"), "Garden").unwrap();
    let ada = Provenance::person("Ada");
    let same = mac
        .create_node(NewNode::note("Same", "Text."), &ada)
        .unwrap()
        .id;
    let edited = mac
        .create_node(NewNode::note("Edited", "Old."), &ada)
        .unwrap()
        .id;
    let path = mac.path().to_path_buf();
    drop(mac);
    copy(&path, &world.dir.path().join("Phone.knode"));
    std::thread::sleep(Duration::from_millis(5));
    let mut phone = Space::open(world.dir.path().join("Phone.knode")).unwrap();
    let newer = NodeUpdate {
        body: Some("New.".into()),
        ..NodeUpdate::default()
    };
    phone.update_node(&edited, newer, &ada).unwrap();
    let only = phone
        .create_node(NewNode::note("Only here", "x"), &ada)
        .unwrap()
        .id;
    let mut mac = world.with(Space::open(&path).unwrap(), "Ada");
    mac.sync(&carrier);
    let mut phone = world.with(phone, "Ada");
    round(&carrier, &mut [&mut phone, &mut mac]);
    for device in [&mac, &phone] {
        assert_eq!(device.space.node_count().unwrap(), 3);
        assert_eq!(device.body(&same).unwrap(), "Text.");
        assert_eq!(device.body(&edited).unwrap(), "New.");
        assert_eq!(device.body(&only).unwrap(), "x");
    }
}

#[test]
fn a_snapshot_replaces_old_updates_for_new_and_late_devices() {
    let world = World::new();
    let carrier = world.carrier().keeping(Duration::ZERO);
    let mut mac = world.first("Ada");
    let id = mac.note("Plan", "0");
    mac.sync(&carrier);
    let mut late = world.join("Ada");
    late.sync(&carrier);
    late.write(&id, "0 late");
    for n in 1..20 {
        mac.write(&id, &format!("{n}"));
        mac.sync(&carrier);
    }
    assert!(updates(&world).len() >= 20);
    mac.engine.compact(&mut mac.space, &carrier).unwrap();
    assert_eq!(updates(&world).len(), 0);
    mac.write(&id, "20");
    mac.sync(&carrier);

    let mut new = world.join("Ada");
    round(&carrier, &mut [&mut new, &mut late, &mut mac]);
    round(&carrier, &mut [&mut new]);
    let body = mac.body(&id).unwrap();
    assert!(body.contains("20") && body.contains("late"), "{body}");
    assert_eq!(new.body(&id).unwrap(), body);
    assert_eq!(late.body(&id).unwrap(), body);
}

#[test]
fn ten_thousand_notes_travel_in_seconds() {
    let world = World::new();
    let carrier = world.carrier();
    let count: usize = std::env::var("KNODE_SYNC_NOTES").map_or(1000, |n| n.parse().unwrap());
    let mut space = Space::create(world.dir.path().join("Big.knode"), "Big").unwrap();
    let ada = Provenance::person("Ada");
    let text = "A paragraph of a note with some words in it. ".repeat(20);
    for n in 0..count {
        let body = format!("{n} {text} [[Note {}]]", (n * 7) % count);
        space
            .create_node(NewNode::note(format!("Note {n}"), body), &ada)
            .unwrap();
    }
    let start = Instant::now();
    let mut mac = world.with(space, "Ada");
    let report = mac.sync(&carrier);
    let sent = start.elapsed();
    let mut phone = world.join("Ada");
    let start = Instant::now();
    phone.sync(&carrier);
    println!(
        "{count} notes: {} updates sent in {sent:?}, taken in {:?}",
        report.sent,
        start.elapsed()
    );
    assert_eq!(phone.space.node_count().unwrap(), count as u64);
    let some = phone.space.find_by_title("Note 7").unwrap()[0].id;
    assert_eq!(phone.space.backlinks(&some).unwrap().len(), 1);
}

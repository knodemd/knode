//! Devices that sync through a carrier that can read nothing and may lie.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use knode_format::replica::{Entity, Op};
use knode_format::{
    FileRename, LinkKindSpec, NewNode, Node, NodeId, NodeUpdate, Properties, Provenance, Space,
};
use knode_sync::keys::{Header, Person, SpaceKey, SpaceKeys};
use knode_sync::log::{Entry, Log, LogError, Position};
use knode_sync::{
    Engine, FolderTransport, Page, RemoteSpace, Role, SealedKey, SealedSnapshot, SealedUpdate,
    SyncError, Transport, TransportResult,
};
use sha2::{Digest, Sha256};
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
        Engine::new(self.person())
    }

    /// The first device, with a new space.
    fn first(&self, name: &str) -> Device {
        let path = self.dir.path().join(format!("{name}.knode"));
        let space = Space::create(path, "Garden secrets").unwrap();
        self.with(space, name)
    }

    fn with(&self, mut space: Space, name: &str) -> Device {
        let mut engine = self.engine();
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
        let title = engine.look(&remote, &self.carrier()).unwrap().name;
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
            // Quoted, as in JSON: the four letters alone turn up by chance in the random ids and
            // keys that each file starts with.
            "\"note\"",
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

/// What a person keeps of a photo is the same on every device, and choosing it brings no file.
#[test]
fn what_is_kept_of_media_goes_to_every_device() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("Ada");
    let id = mac.note("Photos", "![[big.jpg]] ![[scan.jpg]]");
    let mut attach = |name: &str, bytes: &[u8]| {
        let made = mac.space.attach(&id, name, bytes, &mac.by).unwrap();
        made.hash
    };
    let big = attach("big.jpg", &[1; 9000]);
    let scan = attach("scan.jpg", &[2; 9000]);
    assert_eq!(mac.sync(&carrier).blobs_sent, 2);
    let mut phone = world.join("Ada");
    phone.sync(&carrier);

    // The rows come, with their sizes, and the bytes stay away until someone opens them.
    let rows = phone.space.attachments(&id).unwrap();
    assert!(rows.iter().all(|a| a.size == 9000));
    assert_eq!(phone.space.missing_blobs().unwrap().len(), 2);
    // A file that is not on a device cannot be made smaller there.
    let none = |_: &Node, _: &Properties, _: &str, _: &str| FileRename::default();
    let by = phone.by.clone();
    let refused = phone.space.discard(&id, "big.jpg", &big, None, none, &by);
    assert!(refused.is_err());

    // A smaller copy of one, and only the text of the other.
    let by = mac.by.clone();
    let small = &mut &[3; 100][..];
    mac.space
        .discard(&id, "big.jpg", &big, Some(("big.jpg", small)), none, &by)
        .unwrap();
    mac.space
        .discard(&id, "scan.jpg", &scan, None, none, &by)
        .unwrap();
    assert_eq!(mac.sync(&carrier).blobs_sent, 1);
    phone.sync(&carrier);
    let rows = phone.space.attachments(&id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].size, 100);
    assert_eq!(phone.space.missing_blobs().unwrap(), [rows[0].hash.clone()]);

    // Put back within its days, the original is a file like any other for the rest.
    mac.space
        .put_back(&id, "scan.jpg", Some(&scan), none, &by)
        .unwrap();
    mac.sync(&carrier);
    phone.sync(&carrier);
    assert!(
        phone
            .engine
            .fetch_blob(&mut phone.space, &carrier, &scan)
            .unwrap()
    );
}

fn seq_of(file: &Path) -> u64 {
    let name = file.file_name().unwrap().to_str().unwrap();
    name.split_once('-').unwrap().0.parse().unwrap()
}

/// Writes an update beside another, under the name that number and content have.
fn named(beside: &Path, seq: u64, bytes: &[u8]) -> PathBuf {
    let mark: String = Sha256::digest(bytes)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = beside.with_file_name(format!("{seq:020}-{mark}"));
    fs::write(&file, bytes).unwrap();
    file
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

    // Half downloaded or damaged on the way: it has not arrived yet, and it is said.
    let mut damaged = whole.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for not_yet in [&damaged[..], &whole[..whole.len() / 2], &[]] {
        fs::write(&file, not_yet).unwrap();
        let report = phone.sync(&carrier);
        assert_eq!((report.refused.len(), report.missing), (0, 1));
        assert_eq!(phone.body(&one), None);
    }
    fs::remove_file(&file).unwrap();

    // Changed by someone who gave it the name of its new content.
    let changed = named(&file, seq_of(&file), &damaged);
    let report = phone.sync(&carrier);
    assert_eq!(report.refused.len(), 1);
    assert!(report.refused[0].reason.contains("signature"));
    assert_eq!(report.missing, 1);
    assert_eq!(phone.body(&one), None);
    fs::remove_file(&changed).unwrap();

    // The same update again under the next number, and as if another device had made it.
    let next = named(&file, seq_of(&file) + 1, &whole);
    let other = file
        .parent()
        .unwrap()
        .with_file_name(Ulid::generate().to_string());
    fs::create_dir_all(&other).unwrap();
    named(&other.join("x"), 1, &whole);
    let report = phone.sync(&carrier);
    assert_eq!(report.refused.len(), 2);
    assert_eq!(phone.body(&one), None);

    fs::remove_file(&next).unwrap();
    fs::remove_dir_all(&other).unwrap();
    fs::write(&file, &whole).unwrap();
    assert!(phone.engine.start_over(&mut phone.space, &carrier).unwrap());
    assert_eq!(phone.sync(&carrier).refused, []);
    assert_eq!(phone.body(&one).unwrap(), "1");
    assert_eq!(phone.space.history(&one).unwrap().len(), 1);
}

/// A carrier that is not honest: it changes what it has of the folder.
#[derive(Default)]
struct Lies {
    /// Updates of others.
    extra: Vec<SealedUpdate>,
    /// Another log, or one with less.
    log: Option<Vec<Vec<u8>>>,
    /// Other spaces.
    spaces: Option<Vec<RemoteSpace>>,
}

struct Team {
    folder: FolderTransport,
    lies: Lies,
}

impl Transport for Team {
    fn describe(&self) -> String {
        "team".into()
    }
    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        match &self.lies.spaces {
            Some(spaces) => Ok(spaces.clone()),
            None => self.folder.spaces(),
        }
    }
    fn create_space(&self, id: &str, name: &[u8], key: &[u8], entry: &[u8]) -> TransportResult<()> {
        self.folder.create_space(id, name, key, entry)
    }
    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        match &self.lies.log {
            Some(log) => Ok(log.iter().skip(after as usize).cloned().collect()),
            None => self.folder.log(space, after),
        }
    }
    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        self.folder.append_log(space, after, entries, keys)
    }
    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        self.folder.push(space, updates)
    }
    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        let mut page = self.folder.pull(space, cursor, limit)?;
        page.updates.extend(self.lies.extra.clone());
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
fn forged(id: &str, key: &SpaceKey, epoch: u32, by: &Person, at: Position) -> SealedUpdate {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create_with_id(dir.path().join("a.knode"), "A", id).unwrap();
    let device = Ulid::generate().to_string();
    let name = format!("{}.{device}", by.account_id());
    space.enable_sync(&name, false).unwrap();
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
        epoch,
    };
    let ct = key.seal_update(&header, &at.before(&update.encode().unwrap()));
    SealedUpdate {
        account: by.account_id(),
        signature: by.sign_update(&header, &ct).to_vec(),
        epoch,
        seq: 1,
        ct,
        device,
    }
}

fn member(who: &Person, role: Role) -> Entry {
    Entry::Member {
        account: who.account_id(),
        role,
        sign_key: who.sign_key(),
        box_key: who.box_key(),
        last: Vec::new(),
    }
}

impl World {
    fn team(&self, lies: Lies) -> Team {
        Team {
            folder: self.carrier(),
            lies,
        }
    }

    fn log(&self, id: &str) -> Log {
        Log::read(id, self.carrier().log(id, 0).unwrap()).unwrap()
    }

    /// The newest key of the only space.
    fn key(&self, epoch: u32) -> SpaceKey {
        let remote = self.carrier().spaces().unwrap().remove(0);
        let sealed = remote.keys.iter().find(|(e, _)| *e == epoch).unwrap();
        self.person().unwrap(&sealed.1).unwrap()
    }
}

impl Device {
    fn members(&mut self, carrier: &dyn Transport, changes: &[Entry]) {
        self.engine
            .change_members(&mut self.space, carrier, changes)
            .unwrap();
    }

    fn fails(&mut self, carrier: &dyn Transport) -> SyncError {
        self.engine.sync(&mut self.space, carrier).unwrap_err()
    }
}

#[test]
fn only_editors_of_the_space_can_change_it() {
    let world = World::new();
    let mut mac = world.first("Ada");
    let id = mac.space.manifest().id.clone();
    let (key, grace) = (world.key(1), Person::generate());
    let mut refused = |updates: Vec<SealedUpdate>, why: &str| {
        let team = world.team(Lies {
            extra: updates,
            ..Lies::default()
        });
        let report = mac.sync(&team);
        assert!(
            report.refused[0].reason.contains(why),
            "{why}: {:?}",
            report.refused
        );
        assert_eq!(mac.space.node_count().unwrap(), 0);
    };
    let alone = world.log(&id).head();
    let stranger = forged(&id, &key, 1, &grace, alone);
    refused(vec![stranger.clone()], "not in the space");
    // Signed by her, but said to be Ada's.
    let mut lie = stranger;
    lie.account = world.person().account_id();
    refused(vec![lie], "signature");

    world
        .join("Ada 2")
        .members(&world.carrier(), &[member(&grace, Role::Reader)]);
    let reads = world.log(&id).head();
    refused(vec![forged(&id, &key, 1, &grace, reads)], "can only read");
    world
        .join("Ada 3")
        .members(&world.carrier(), &[member(&grace, Role::Editor)]);
    let writes = world.log(&id).head();
    // Before she could write, in another log, and without the key of the space.
    refused(vec![forged(&id, &key, 1, &grace, reads)], "can only read");
    refused(vec![forged(&id, &key, 1, &grace, alone)], "was not in");
    let other = Position {
        n: writes.n,
        hash: [1; 32],
    };
    refused(vec![forged(&id, &key, 1, &grace, other)], "another log");
    let locked = forged(&id, &SpaceKey::generate(), 1, &grace, writes);
    refused(vec![locked], "");

    let team = world.team(Lies {
        extra: vec![forged(&id, &key, 1, &grace, writes)],
        ..Lies::default()
    });
    mac.engine
        .start_over(&mut mac.space, &world.carrier())
        .unwrap();
    assert_eq!(mac.sync(&team).refused, []);
    assert_eq!(mac.space.node_count().unwrap(), 1);
}

#[test]
fn a_planted_member_stops_the_space() {
    let world = World::new();
    let mut mac = world.first("Ada");
    mac.note("Mine", "x");
    mac.sync(&world.carrier());
    let id = mac.space.manifest().id.clone();
    let mallory = Person::generate();
    // The carrier makes a log of its own that lets Mallory in, and plays the good one after it.
    let mut own = Log::read(&id, [Log::create(&id, &mallory, &SpaceKey::generate())]).unwrap();
    own.add(&mallory, &member(&world.person(), Role::Owner))
        .unwrap();
    let mut spliced = world.log(&id).entries().to_vec();
    spliced.push(own.entries()[1].clone());
    let mut lies = world.team(Lies {
        log: Some(spliced),
        extra: vec![forged(&id, &world.key(1), 1, &mallory, own.head())],
        ..Lies::default()
    });
    assert!(matches!(
        mac.fails(&lies),
        SyncError::Log(LogError::Rule(2, _) | LogError::Broken(2))
    ));
    lies.lies.log = Some(own.entries().to_vec());
    assert!(matches!(
        mac.fails(&lies),
        SyncError::Log(LogError::Changed)
    ));
    assert_eq!(mac.space.node_count().unwrap(), 1);
    // A device that starts now does not believe who made it either.
    let remote = world.carrier().spaces().unwrap().remove(0);
    assert!(matches!(
        mac.engine.look(&remote, &lies),
        Err(SyncError::Log(LogError::Root))
    ));
    assert_eq!(mac.sync(&world.carrier()).refused, []);
}

#[test]
fn a_planted_key_is_refused() {
    let world = World::new();
    let mut mac = world.first("Ada");
    let id = mac.space.manifest().id.clone();
    let mut remote = world.carrier().spaces().unwrap().remove(0);
    let planted = SpaceKey::generate();
    remote.keys = vec![(1, planted.wrap(&world.person().box_key()).unwrap())];
    let lies = world.team(Lies {
        spaces: Some(vec![remote.clone()]),
        ..Lies::default()
    });
    let path = world.dir.path().join("planted.knode");
    let mut space = Space::create_with_id(path, "A", &id).unwrap();
    assert!(matches!(
        world.engine().set_up(&mut space, &lies),
        Err(SyncError::Log(LogError::Key))
    ));
    assert_eq!(space.sync_device().unwrap(), None);

    // The same for the key of a new epoch.
    let grace = Person::generate();
    mac.members(&world.carrier(), &[member(&grace, Role::Editor)]);
    let mut late = world.join("Ada 2");
    let out = Entry::Remove {
        account: grace.account_id(),
        last: Vec::new(),
    };
    mac.members(&world.carrier(), &[out]);
    remote.keys = world.carrier().spaces().unwrap().remove(0).keys;
    remote.keys[1] = (2, planted.wrap(&world.person().box_key()).unwrap());
    let lies = world.team(Lies {
        spaces: Some(vec![remote]),
        ..Lies::default()
    });
    let missing = late.sync(&lies).keys_missing;
    assert_eq!((missing.len(), missing[0].epoch), (1, 2));
    assert_eq!(missing[0].made_by, world.person().account_id());
    late.sync(&world.carrier());
}

#[test]
fn whoever_leaves_reads_and_writes_nothing_new() {
    let world = World::new();
    let (mut mac, grace) = (world.first("Ada"), Person::generate());
    let mut laptop = world.join("Ada 2");
    let id = mac.space.manifest().id.clone();
    mac.members(&world.carrier(), &[member(&grace, Role::Editor)]);
    let inside = world.log(&id).head();
    laptop.sync(&world.carrier());
    laptop.note("Written offline", "before knowing");
    laptop.engine.capture(&mut laptop.space).unwrap();
    let before = forged(&id, &world.key(1), 1, &grace, inside);
    world.carrier().push(&id, &[before]).unwrap();
    mac.sync(&world.carrier());
    let out = Entry::Remove {
        account: grace.account_id(),
        last: Vec::new(),
    };
    mac.members(&world.carrier(), &[out]);
    let log = world.log(&id);
    assert_eq!(log.epoch(), 2);
    let (old, new) = (world.key(1), world.key(2));
    assert_ne!(old, new);

    mac.note("After she left", "secret");
    mac.sync(&world.carrier());
    round(&world.carrier(), &mut [&mut laptop, &mut mac]);
    for device in [&laptop, &mac] {
        assert_eq!(device.space.node_count().unwrap(), 3);
    }
    let newest = files(&world.folder())
        .into_iter()
        .filter(|f| f.to_string_lossy().contains("/updates/"))
        .count();
    assert!(newest >= 2);
    // What she wrote before is taken; anything that says it is later is not.
    let team = world.team(Lies {
        extra: vec![
            forged(&id, &old, 1, &grace, log.head()),
            forged(&id, &old, 1, &world.person(), log.head()),
        ],
        ..Lies::default()
    });
    let report = mac.sync(&team);
    let reasons: Vec<&str> = report.refused.iter().map(|r| r.reason.as_str()).collect();
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons[0].contains("was not in the space"));
    assert!(reasons[1].contains("a key that was not in use"));
    assert_eq!(mac.space.node_count().unwrap(), 3);
}

#[test]
fn a_log_that_goes_back_is_noticed_and_given_back() {
    let world = World::new();
    let (mut mac, grace) = (world.first("Ada"), Person::generate());
    let id = mac.space.manifest().id.clone();
    mac.members(&world.carrier(), &[member(&grace, Role::Editor)]);
    let mut fork = world.log(&id);
    let out = Entry::Remove {
        account: grace.account_id(),
        last: Vec::new(),
    };
    mac.members(&world.carrier(), std::slice::from_ref(&out));
    let good = world.log(&id);

    // The carrier shows the log from before she left, and will not take the rest.
    let lies = world.team(Lies {
        log: Some(fork.entries().to_vec()),
        ..Lies::default()
    });
    assert!(mac.engine.sync(&mut mac.space, &lies).is_err());
    // It has another end.
    fork.add(&world.person(), &member(&grace, Role::Reader))
        .unwrap();
    let lies = world.team(Lies {
        log: Some(fork.entries().to_vec()),
        ..Lies::default()
    });
    assert!(mac.engine.sync(&mut mac.space, &lies).is_err());

    // A folder put back from a copy gets what it lost.
    let space = world.folder().join("spaces").join(&id);
    let mut last: Vec<PathBuf> = files(&space.join("log"));
    last.sort();
    for file in &last[1..] {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir_all(space.join("keys")).unwrap();
    assert!(mac.sync(&world.carrier()).log_restored);
    assert_eq!(world.log(&id).entries(), good.entries());
    let mut late = world.join("Ada 2");
    late.note("Still works", "");
    round(&world.carrier(), &mut [&mut late, &mut mac]);
    assert_eq!(mac.space.node_count().unwrap(), 1);
}

#[test]
fn a_withheld_entry_is_noticed() {
    let world = World::new();
    let (mut mac, mut laptop) = (world.first("Ada"), world.join("Ada 2"));
    let id = mac.space.manifest().id.clone();
    let old = world.log(&id).entries().to_vec();
    mac.members(
        &world.carrier(),
        &[member(&Person::generate(), Role::Reader)],
    );
    mac.note("After the change", "x");
    mac.sync(&world.carrier());
    let lies = world.team(Lies {
        log: Some(old),
        ..Lies::default()
    });
    let report = laptop.sync(&lies);
    assert!(report.refused[0].reason.contains("kept back"));
    assert_eq!(laptop.space.node_count().unwrap(), 0);
    assert!(
        laptop
            .engine
            .start_over(&mut laptop.space, &world.carrier())
            .unwrap()
    );
    assert_eq!(laptop.sync(&world.carrier()).refused, []);
    assert_eq!(laptop.space.node_count().unwrap(), 1);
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
        engine: Engine::new(world.person()),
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
    // The newest stays: it says how far this device got.
    assert_eq!(updates(&world).len(), 1);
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

#[test]
fn a_reference_to_another_space_travels_in_the_text() {
    let world = World::new();
    let carrier = world.carrier();
    let mut mac = world.first("mac");
    let link = "[[knode:01JZWORK000000000000000000/01JZN0TE000000000000000000|my take]]";
    let id = mac.note("Pricing", &format!("As in {link}."));
    mac.sync(&carrier);
    let mut phone = world.join("phone");
    phone.sync(&carrier);
    assert_eq!(phone.body(&id).unwrap(), format!("As in {link}."));

    // Edited on both devices at once: the reference stays whole, and is a row on neither.
    mac.write(&id, &format!("Today. As in {link}."));
    phone.write(&id, &format!("As in {link}. The end."));
    for _ in 0..2 {
        round(&carrier, &mut [&mut mac, &mut phone]);
    }
    for device in [&mac, &phone] {
        assert_eq!(
            device.body(&id).unwrap(),
            format!("Today. As in {link}. The end.")
        );
        assert!(device.space.links_from(&id).unwrap().is_empty());
        assert!(device.space.unresolved_links(&id).unwrap().is_empty());
        assert_eq!(device.space.search("take", 5).unwrap().len(), 1);
        assert!(device.space.search("knode", 5).unwrap().is_empty());
    }
}

/// In a folder the snapshot of an editor may be all that is left of an update, so it is read. What
/// it says it has of someone goes no further than what the folder has.
#[test]
fn an_editor_hides_no_update_of_a_folder() {
    let world = World::new();
    let carrier = world.carrier();
    let (mut mac, grace) = (world.first("Ada"), Person::generate());
    mac.members(&carrier, &[member(&grace, Role::Editor)]);
    mac.note("First", "x");
    let mut phone = world.join("Ada 2");
    round(&carrier, &mut [&mut mac, &mut phone]);

    let id = mac.space.manifest().id.clone();
    let theirs = mac.space.sync_device().unwrap().unwrap();
    let mut update = phone.space.sync_snapshot().unwrap();
    for (device, seq) in &mut update.covers {
        if update.devices[*device as usize] == theirs {
            *seq += 1_000_000;
        }
    }
    let only = Op::Field {
        entity: Entity::Setting,
        id: knode_format::setting_keys::SPACE_ICON.into(),
        field: "v".into(),
        value: Some(r#"["leaf",1,["person","Grace","",""]]"#.into()),
        clock: 1,
        device: 0,
    };
    update.groups[0].ops.push(only);
    let covers = update.covers.iter().map(|(device, seq)| {
        let name = &update.devices[*device as usize];
        (name.split_once('.').unwrap().1.to_owned(), *seq)
    });
    let cursor = carrier.cursor_of(&covers.collect::<Vec<_>>()).unwrap();
    let mut plain = (cursor.len() as u32).to_be_bytes().to_vec();
    plain.extend_from_slice(cursor.as_bytes());
    plain.extend_from_slice(&update.encode().unwrap());
    let log = world.log(&id);
    let mut keys = SpaceKeys::default();
    keys.insert(1, world.key(1));
    let plain = log.head().before(&plain);
    let sealed = SealedSnapshot {
        account: grace.account_id(),
        cursor,
        bytes: keys.seal_snapshot(&id, &grace, &plain).unwrap(),
    };
    let device = ulid::Ulid::generate().to_string();
    carrier.put_snapshot(&id, &device, 1, &sealed).unwrap();
    phone.sync(&carrier);
    let icon = phone.space.setting(knode_format::setting_keys::SPACE_ICON);
    assert_eq!(icon.unwrap().as_deref(), Some("leaf"), "it was read");

    let note = mac.note("After", "WRITTEN AFTER");
    mac.sync(&carrier);
    phone.sync(&carrier);
    assert_eq!(phone.body(&note).as_deref(), Some("WRITTEN AFTER"));
}

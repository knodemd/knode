//! What the second review of sync found: nothing a person wrote is lost, stuck or sent unasked.
//! They run a real server, and are skipped without `KNODE_CLOUD_BIN`.

use std::path::Path;
use std::time::Duration;

use knode_format::{
    FolderCapture, FolderSpec, NewNode, NodeId, NodeUpdate, Provenance, Space, setting_keys,
};
use knode_sync::keys::Person;
use knode_sync::teams::InviteLink;
use knode_sync::{Engine, HttpTransport, Report, Role, SyncError, Transport, TransportError};
use knode_sync::{
    FolderTransport, Page, RemoteSpace, SealedKey, SealedSnapshot, SealedUpdate, SpaceState,
};
use ulid::Ulid;

mod common;
#[allow(dead_code)]
#[path = "common/cloud.rs"]
mod server;
use common::dump;
use server::{Server, program};

struct Device {
    name: &'static str,
    who: Provenance,
    engine: Engine,
    carrier: HttpTransport,
    space: Option<Space>,
}

struct Somebody(String);

impl Somebody {
    fn new() -> Somebody {
        Somebody(Person::generate().phrase().to_string())
    }

    fn person(&self) -> Person {
        Person::from_phrase(&self.0).unwrap()
    }

    fn device(&self, dir: &Path, url: &str, who: &str, name: &'static str) -> Device {
        let id = Ulid::generate().to_string();
        Device {
            name,
            who: Provenance::person(who),
            engine: Engine::new(self.person()).noting_in(dir.join(format!("notes-{name}"))),
            carrier: HttpTransport::new(url, self.person(), &id, name).unwrap(),
            space: None,
        }
    }
}

impl Device {
    fn make(&mut self, dir: &Path, name: &str) -> String {
        let path = dir.join(format!("{}.knode", self.name));
        let mut space = Space::create(path, name).unwrap();
        self.engine.set_up(&mut space, &self.carrier).unwrap();
        let id = space.manifest().id.clone();
        self.space = Some(space);
        id
    }

    fn bring(&mut self, dir: &Path, id: &str) {
        let remote = self.carrier.spaces().unwrap();
        let remote = remote.iter().find(|s| s.id == id).unwrap();
        let name = self.engine.look(remote, &self.carrier).unwrap().name;
        let path = dir.join(format!("{}.knode", self.name));
        let mut space = Space::create_with_id(path, &name, id).unwrap();
        self.engine.set_up(&mut space, &self.carrier).unwrap();
        self.space = Some(space);
    }

    fn space(&mut self) -> &mut Space {
        self.space.as_mut().unwrap()
    }

    fn try_sync(&mut self) -> Result<Report, SyncError> {
        self.engine
            .sync(self.space.as_mut().unwrap(), &self.carrier)
    }

    fn sync(&mut self) -> Report {
        let name = self.name;
        let report = self.try_sync().unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(report.refused, [], "{name}");
        report
    }

    fn write(&mut self, title: &str, body: &str) -> NodeId {
        let who = self.who.clone();
        let made = self.space().create_node(NewNode::note(title, body), &who);
        made.unwrap().id
    }

    fn body(&mut self, id: &NodeId) -> Option<String> {
        self.space().get_node(id).unwrap().map(|n| n.body)
    }

    fn invite(&mut self, role: Role) -> InviteLink {
        let space = self.space.as_mut().unwrap();
        let made = self.engine.invite(space, &self.carrier, role, None);
        InviteLink::parse(&made.unwrap().link).unwrap()
    }
}

/// Rounds until nobody has anything to say, and then everyone has the same.
fn settle(devices: &mut [&mut Device]) {
    for _ in 0..12 {
        let mut quiet = true;
        for device in devices.iter_mut() {
            let report = device.sync();
            quiet &= report.sent + report.received == 0 && !report.team_changed;
            quiet &= report.waiting + report.missing == 0;
        }
        if quiet {
            break;
        }
    }
    let all: Vec<_> = devices
        .iter_mut()
        .map(|d| (d.name, dump(d.space())))
        .collect();
    for (name, other) in &all[1..] {
        for (part, rows) in &all[0].1 {
            assert_eq!(&other[part], rows, "{name}, {part}");
        }
    }
}

fn register(who: &str, device: &Device) {
    device.carrier.register(who, None).unwrap();
}

fn three(dir: &Path, url: &str) -> (Somebody, [Device; 3], String) {
    let ada = Somebody::new();
    let mut a = ada.device(dir, url, "Ada", "a");
    register("Ada", &a);
    let id = a.make(dir, "S");
    a.sync();
    let mut b = ada.device(dir, url, "Ada", "b");
    let mut c = ada.device(dir, url, "Ada", "c");
    b.bring(dir, &id);
    c.bring(dir, &id);
    b.sync();
    c.sync();
    (ada, [a, b, c], id)
}

/// Text that does not compress.
fn noise(seed: u64, len: usize) -> String {
    let mut x = seed;
    let letter = |i: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        match i % 80 {
            79 => '\n',
            _ => char::from(b'a' + (x % 26) as u8),
        }
    };
    (0..len).map(letter).collect()
}

fn edit(device: &mut Device, id: &NodeId, body: &str) {
    let who = device.who.clone();
    let update = NodeUpdate {
        body: Some(body.into()),
        ..NodeUpdate::default()
    };
    device.space().update_node(id, update, &who).unwrap();
}

#[test]
fn a_big_note_travels_and_stops_nothing() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (_, [mut a, mut b, _], _) = three(dir, &server.url());
    let text = noise(1, 9_000_000);
    let big = a.write("Big", &text);
    let small = a.write("Small", "later");
    a.sync();
    b.sync();
    assert_eq!(b.body(&small).as_deref(), Some("later"));
    assert!(b.body(&big).unwrap() == text, "it came whole");
    // Another big change, on top of what was there.
    let more = format!("{}{text}", noise(5, 3_000_000));
    edit(&mut a, &big, &more);
    a.sync();
    b.sync();
    assert!(b.body(&big).unwrap() == more);
}

#[test]
fn what_a_server_never_takes_is_named() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (_, [mut a, _, _], _) = three(dir, &server.url());
    let id = a.write("Heavy", "");
    let who = a.who.clone();
    // Bigger than the 8 MiB a server takes, also compressed.
    let value = noise(3, 15_000_000);
    a.space().set_property(&id, "blob", &value, &who).unwrap();
    let error = a.try_sync().unwrap_err().to_string();
    assert!(error.contains("\"Heavy\""), "{error}");
}

#[test]
fn a_long_history_is_given_back_after_a_restore() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let (_, [mut a, mut b, _], _) = three(dir, &server.url());
    let id = a.write("Log", "");
    a.sync();
    let backup = dir.join("backup");
    server.backup(&backup);
    for i in 0..14 {
        edit(&mut a, &id, &noise(7 + i, 700_000));
        a.sync();
    }
    server.restore(Some(&backup));
    a.sync();
    b.sync();
    assert!(b.body(&id) == a.body(&id));
}

/// Every order in which three devices may meet a server that was restored: one that wrote, one
/// that has it and one that was asleep.
#[test]
fn every_order_after_a_restore_ends_the_same() {
    let Some(program) = program() else { return };
    let orders = [
        [0usize, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for order in orders {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut server = Server::start(&program, &dir.join("server"));
        let (who, mut d, id) = three(dir, &server.url());
        for x in &mut d {
            x.write("first", "");
            x.sync();
        }
        for x in &mut d {
            x.sync();
        }
        let backup = dir.join("backup");
        server.backup(&backup);
        let mut notes = vec![];
        for title in ["lost 1", "lost 2"] {
            notes.push(d[2].write(title, "x"));
            d[2].sync();
        }
        d[1].sync();
        server.restore(Some(&backup));
        for i in order {
            d[i].sync();
        }
        notes.push(d[2].write("after", "from c"));
        notes.push(d[1].write("after b", "from b"));
        let [a, b, c] = &mut d;
        settle(&mut [c, b, a]);
        for note in &notes {
            assert!(a.body(note).is_some(), "order {order:?}");
        }
        // A new device starts from what the server has.
        let mut late = who.device(dir, &server.url(), "Ada", "late");
        late.bring(dir, &id);
        settle(&mut [&mut late, a, b, c]);
    }
}

/// The device that wrote it never comes back.
#[test]
fn what_only_one_device_has_after_a_restore_reaches_the_rest() {
    let Some(program) = program() else { return };
    for first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut server = Server::start(&program, &dir.join("server"));
        let (_, [mut a, mut b, mut c], _) = three(dir, &server.url());
        for x in [&mut a, &mut b, &mut c] {
            x.write("first", "");
            x.sync();
        }
        for x in [&mut a, &mut b, &mut c] {
            x.sync();
        }
        let backup = dir.join("backup");
        server.backup(&backup);
        let note = c.write("lost", "x");
        c.sync();
        b.sync();
        server.restore(Some(&backup));
        drop(c);
        if first {
            a.sync();
        }
        b.sync();
        a.sync();
        assert!(a.body(&note).is_some(), "a first: {first}");
        settle(&mut [&mut a, &mut b]);
    }
}

#[test]
fn a_purge_moves_the_copy_of_the_others_to_recently_deleted() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (_, [mut a, mut b, mut c], _) = three(dir, &server.url());
    let id = a.write("Thesis", "one line");
    a.sync();
    b.sync();
    c.sync();
    edit(&mut b, &id, "a week of work");
    let who = a.who.clone();
    a.space().purge(&id, &who).unwrap();
    settle(&mut [&mut a, &mut b, &mut c]);
    assert!(a.space().deleted_nodes(9).unwrap().is_empty());
    // What was written before the news came is in the copy of everyone else too.
    for x in [&mut b, &mut c] {
        assert_eq!(x.body(&id), None);
        let kept = x.space().sync_kept().unwrap();
        assert_eq!(kept.len(), 1);
        let (copy, title) = kept[0].clone();
        assert_eq!(title, "Thesis");
        assert_eq!(x.space().deleted_nodes(9).unwrap()[0].id, copy);
        let versions = x.space().history(&copy).unwrap();
        assert_eq!(versions.last().unwrap().body, "a week of work");
        assert_eq!(versions[0].body, "one line");
        x.space().sync_kept_seen(&[copy]).unwrap();
        assert_eq!(x.space().sync_kept().unwrap(), []);
    }
    // Put back, it is a new note, and everyone gets it.
    let copy = b.space().deleted_nodes(9).unwrap()[0].id;
    let last = b.space().history(&copy).unwrap().last().unwrap().seq;
    let who = b.who.clone();
    b.space().restore(&copy, last, &who).unwrap();
    settle(&mut [&mut b, &mut a, &mut c]);
    assert_eq!(a.body(&copy).as_deref(), Some("a week of work"));
    // From then on it is as any other: erasing it is for everyone.
    b.space().purge(&copy, &who).unwrap();
    settle(&mut [&mut b, &mut a, &mut c]);
    assert_eq!((a.body(&copy), b.body(&copy)), (None, None));
    assert!(b.space().deleted_nodes(9).unwrap().is_empty());
    assert_eq!(a.space().deleted_nodes(9).unwrap().len(), 1);
}

/// Ada's space with Grace in it.
fn team(dir: &Path, url: &str, role: Role) -> (Device, Device) {
    let (ada, grace) = (Somebody::new(), Somebody::new());
    let mut a = ada.device(dir, url, "Ada", "ada");
    let mut g = grace.device(dir, url, "Grace", "grace");
    register("Ada", &a);
    register("Grace", &g);
    let id = a.make(dir, "S");
    a.sync();
    let link = a.invite(role);
    g.engine.accept_invite(&link, &g.carrier).unwrap();
    a.sync();
    g.bring(dir, &id);
    settle(&mut [&mut a, &mut g]);
    (a, g)
}

#[test]
fn an_editor_deletes_and_does_not_purge() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (mut a, mut g) = team(dir, &server.url(), Role::Editor);
    let id = a.write("Plan", "text");
    settle(&mut [&mut a, &mut g]);
    let who = g.who.clone();
    let error = g.space().purge(&id, &who).unwrap_err().to_string();
    assert!(error.contains("owners and admins"), "{error}");
    // Someone who does it anyway, with another program, erases it for nobody else.
    g.space().set_may_purge(true).unwrap();
    g.space().purge(&id, &who).unwrap();
    g.sync();
    a.sync();
    assert_eq!(a.body(&id).as_deref(), Some("text"));
}

/// As [`settle`], for what each person chooses, which is not the same for both.
fn both(a: &mut Device, g: &mut Device) {
    for _ in 0..3 {
        a.sync();
        g.sync();
    }
}

#[test]
fn capture_is_a_choice_of_each_person() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let server = Server::start(&program, &dir.join("server"));
    let (mut a, mut g) = team(dir, &server.url(), Role::Editor);
    assert_eq!(g.space().capture_among_others().unwrap(), Some(false));
    assert_eq!(a.space().capture_among_others().unwrap(), Some(false));
    let (ada, grace) = (a.who.clone(), g.who.clone());
    let folder = |rules: &str| FolderSpec {
        id: None,
        kind: "project".into(),
        path: "~/app".into(),
        capture: true,
        rules: serde_json::from_str(rules).unwrap(),
    };
    let key = setting_keys::CAPTURE_ENABLED;
    let narrow = folder(r#"{"exclude": ["secret"]}"#);
    a.space().set_folder(&narrow, &ada).unwrap();
    a.space().set_setting(key, Some("on"), &ada).unwrap();
    both(&mut a, &mut g);
    let there = g.space().folders().unwrap().remove(0);
    assert!(!there.capture, "nobody turned it on here");
    assert_eq!(g.space().setting(key).unwrap(), None);
    let asks = Some(FolderCapture::Unasked);
    assert_eq!(g.space().folder_capture(&there.id).unwrap(), asks);

    // Grace's choices are hers, and Ada's stay.
    g.space().set_setting(key, Some("off"), &grace).unwrap();
    g.space().set_folder(&narrow, &grace).unwrap();
    both(&mut a, &mut g);
    assert_eq!(a.space().setting(key).unwrap().as_deref(), Some("on"));
    assert_eq!(g.space().setting(key).unwrap().as_deref(), Some("off"));
    assert!(g.space().folders().unwrap()[0].capture);
    let since = g.space().folder_capture(&there.id).unwrap();
    assert!(matches!(since, Some(FolderCapture::Since(_))), "{since:?}");

    // Someone else makes the folder take more: it is asked again.
    a.space().set_folder(&folder("{}"), &ada).unwrap();
    both(&mut a, &mut g);
    assert!(!g.space().folders().unwrap()[0].capture);
    assert_eq!(g.space().folder_capture(&there.id).unwrap(), asks);
    assert!(a.space().folders().unwrap()[0].capture);
}

#[test]
fn a_refused_snapshot_does_not_fail_the_round() {
    let Some(program) = program() else { return };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let mut server = Server::start(&program, &dir.join("server"));
    let (_, [mut a, mut b, _], _) = three(dir, &server.url());
    a.write("one", "");
    a.sync();
    let backup = dir.join("backup");
    server.backup(&backup);
    let note = b.write("two", "");
    b.sync();
    a.sync();
    server.restore(Some(&backup));
    let full = Full(a.carrier);
    let space = a.space.as_mut().unwrap();
    let report = a.engine.sync(space, &full).unwrap();
    assert!(report.snapshot_refused.unwrap().contains("no room"));
    assert!(space.get_node(&note).unwrap().is_some());
    // It is not tried again in every round, and it is still due.
    let report = a.engine.sync(space, &full).unwrap();
    assert_eq!(report.snapshot_refused, None);
    assert!(space.sync_value("snapshot_due").unwrap().is_some());
}

/// A server whose disk is full: it takes no snapshot.
struct Full(HttpTransport);

type Answer<T> = Result<T, TransportError>;

impl Transport for Full {
    fn describe(&self) -> String {
        self.0.describe()
    }
    fn spaces(&self) -> Answer<Vec<RemoteSpace>> {
        self.0.spaces()
    }
    fn create_space(&self, id: &str, name: &[u8], key: &[u8], entry: &[u8]) -> Answer<()> {
        self.0.create_space(id, name, key, entry)
    }
    fn log(&self, space: &str, after: u64) -> Answer<Vec<Vec<u8>>> {
        self.0.log(space, after)
    }
    fn append_log(&self, s: &str, after: u64, e: &[Vec<u8>], keys: &[SealedKey]) -> Answer<()> {
        self.0.append_log(s, after, e, keys)
    }
    fn state(&self, space: &str, device: &str) -> Answer<Option<SpaceState>> {
        self.0.state(space, device)
    }
    fn push(&self, space: &str, updates: &[SealedUpdate]) -> Answer<()> {
        self.0.push(space, updates)
    }
    fn pull(&self, space: &str, cursor: &str, limit: usize) -> Answer<Page> {
        self.0.pull(space, cursor, limit)
    }
    fn has_blob(&self, space: &str, id: &str) -> Answer<bool> {
        self.0.has_blob(space, id)
    }
    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> Answer<()> {
        self.0.put_blob(space, id, bytes)
    }
    fn get_blob(&self, space: &str, id: &str) -> Answer<Option<Vec<u8>>> {
        self.0.get_blob(space, id)
    }
    fn put_snapshot(&self, _: &str, _: &str, _: u32, _: &SealedSnapshot) -> Answer<()> {
        Err(TransportError::Refused {
            code: "storage_full".into(),
            message: "there is no room".into(),
        })
    }
    fn snapshots(&self, space: &str) -> Answer<Vec<SealedSnapshot>> {
        self.0.snapshots(space)
    }
    fn listen(&self, at_most: Duration) -> Answer<bool> {
        self.0.listen(at_most)
    }
}

/// A space that syncs through a folder.
fn alone(dir: &Path) -> (Engine, FolderTransport, Space) {
    let person = Person::generate();
    std::fs::create_dir(dir.join("folder")).unwrap();
    let carrier = FolderTransport::new(dir.join("folder"), &person);
    let mut engine = Engine::new(person).noting_in(dir.join("notes"));
    let mut space = Space::create(dir.join("S.knode"), "S").unwrap();
    engine.set_up(&mut space, &carrier).unwrap();
    engine.sync(&mut space, &carrier).unwrap();
    (engine, carrier, space)
}

#[test]
fn what_cannot_travel_is_counted() {
    // The last two are the shape of an attached file in the state of sync.
    for tag in ["not a tag", "a\u{1f}b", "\u{1f}h\u{1f}n", "\u{1f}\u{1f}"] {
        cannot_travel(tag);
    }
}

fn cannot_travel(tag: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (mut engine, carrier, mut space) = alone(dir.path());
    let who = Provenance::person("Ada");
    let node = space.create_node(NewNode::note("One", ""), &who).unwrap();
    let id = node.id.to_string();
    let add = "INSERT INTO tags (node_id, tag) VALUES (?1, ?2)";
    common::raw(&space).execute(add, [&id, tag]).unwrap();
    let report = engine.sync(&mut space, &carrier).unwrap();
    assert_eq!((report.left_out, report.sent), (1, 1));
    let away = "DELETE FROM tags WHERE node_id = ?1";
    common::raw(&space).execute(away, [&id]).unwrap();
    space
        .update_node(
            &node.id,
            NodeUpdate {
                body: Some("x".into()),
                ..Default::default()
            },
            &who,
        )
        .unwrap();
    assert_eq!(engine.sync(&mut space, &carrier).unwrap().left_out, 0);
}

/// A device goes on past the last clock its time could give, and others take it.
#[test]
fn a_clock_goes_on_past_the_last_one_of_the_time() {
    let dir = tempfile::tempdir().unwrap();
    let (mut engine, carrier, mut space) = alone(dir.path());
    let last = knode_format::replica::MAX_CLOCK;
    let set = "INSERT OR REPLACE INTO sync_state (key, value) VALUES ('clock', ?1)";
    common::raw(&space)
        .execute(set, [last.to_string()])
        .unwrap();
    let who = Provenance::person("Ada");
    space.create_node(NewNode::note("One", ""), &who).unwrap();
    engine.sync(&mut space, &carrier).unwrap();
    let highest = "SELECT max(clock) FROM sync_fields";
    let highest: i64 = common::raw(&space)
        .query_row(highest, [], |r| r.get(0))
        .unwrap();
    assert!((1..100).contains(&(highest as u64 - last)));
}

/// How often a word is in the files of a folder.
fn copies_of(word: &str, dir: &Path) -> usize {
    let mut count = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        count += match path.is_dir() {
            true => copies_of(word, &path),
            false => {
                let bytes = std::fs::read(&path).unwrap();
                let word = word.as_bytes();
                bytes.windows(word.len()).filter(|w| *w == word).count()
            }
        };
    }
    count
}

/// What a person erases for good is in no file of the space any more: not in the tables, the
/// history, the search index, the state of sync or the journal of the database.
#[test]
fn a_note_erased_for_good_is_in_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut engine, carrier, mut space) = alone(dir.path());
    let who = Provenance::person("Ada");
    let mut others = Vec::new();
    for i in 0..40 {
        let note = NewNode::note(format!("Note {i}"), "filler text ".repeat(150));
        others.push(space.create_node(note, &who).unwrap().id);
    }
    let body = |i: usize| format!("xylophone {i} ").repeat(400);
    let mut new = NewNode::note("The xylophone", body(0));
    new.tags = vec!["xylophone".into()];
    let note = space.create_node(new, &who).unwrap().id;
    let key = knode_format::Properties::from([("x.key".to_owned(), "xylophone".to_owned())]);
    space.set_properties(&note, &key, &who).unwrap();
    space
        .attach(&note, "xylophone.txt", &b"the xylophone"[..], &who)
        .unwrap();
    engine.sync(&mut space, &carrier).unwrap();
    for (i, other) in others.iter().enumerate().take(6).skip(1) {
        let update = NodeUpdate {
            body: Some(body(i)),
            ..Default::default()
        };
        space.update_node(&note, update, &who).unwrap();
        let update = NodeUpdate {
            body: Some(format!("filler {i} ").repeat(300)),
            ..Default::default()
        };
        space.update_node(other, update, &who).unwrap();
        engine.sync(&mut space, &carrier).unwrap();
    }
    space.delete_node(&note, &who).unwrap();
    engine.sync(&mut space, &carrier).unwrap();
    assert!(copies_of("xylophone", space.path()) > 0);
    space.purge(&note, &who).unwrap();
    assert_eq!(copies_of("xylophone", space.path()), 0, "at once");
    engine.sync(&mut space, &carrier).unwrap();
    let path = space.path().to_owned();
    drop(space);
    assert_eq!(copies_of("xylophone", &path), 0, "closed");
}

/// Something that cannot be read is asked for a few times, and then no more.
#[test]
fn a_refused_update_is_not_asked_for_for_ever() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, carrier, mut space) = alone(dir.path());
    let mut asked = 0;
    for _ in 0..20 {
        // As a round that finds it refused again, long after.
        space.set_sync_value("recheck", Some("1")).unwrap();
        space.set_sync_value("rechecking", None).unwrap();
        let done = space.sync_value("rechecked").unwrap().unwrap_or_default();
        let tries = done.split(' ').next().unwrap();
        let later = (!tries.is_empty()).then(|| format!("{tries} 0"));
        space.set_sync_value("rechecked", later.as_deref()).unwrap();
        asked += usize::from(engine.start_over(&mut space, &carrier).unwrap());
    }
    assert_eq!(asked, 4);
    // And not before its time.
    space.set_sync_value("recheck", Some("1")).unwrap();
    space.set_sync_value("rechecked", None).unwrap();
    assert!(engine.start_over(&mut space, &carrier).unwrap());
    space.set_sync_value("recheck", Some("1")).unwrap();
    assert!(!engine.start_over(&mut space, &carrier).unwrap());
}

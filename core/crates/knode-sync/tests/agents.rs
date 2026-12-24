//! Agents go on writing while a space syncs: no write fails, waits for long or is lost.
//!
//! `cargo test --release -p knode-sync --test agents -- --nocapture --test-threads 1` tries 10,000
//! notes and a note of a megabyte, and tells how long the longest wait was.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use knode_format::{NewNode, NodeId, NodeUpdate, Properties, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport};

/// A write of an agent fails after waiting this long for others.
const PATIENCE: Duration = Duration::from_secs(5);

struct World {
    dir: tempfile::TempDir,
    phrase: String,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("carrier")).unwrap();
        World {
            dir,
            phrase: Person::generate().phrase().to_string(),
        }
    }

    fn carrier(&self) -> FolderTransport {
        let person = Person::from_phrase(&self.phrase).unwrap();
        FolderTransport::new(self.dir.path().join("carrier"), &person).keeping(Duration::ZERO)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(format!("{name}.knode"))
    }

    fn set_up(&self, space: &mut Space) -> Engine {
        let person = Person::from_phrase(&self.phrase).unwrap();
        let mut engine = Engine::new(person).noting_in(self.dir.path().join("notes"));
        engine.set_up(space, &self.carrier()).unwrap();
        engine
    }
}

/// What an agent wrote, as it must be, and the longest one of its writes took.
struct Written {
    notes: Vec<NodeId>,
    longest: Duration,
}

/// An agent that writes through its own connection until it is told to stop.
fn agent(path: &Path, stop: &Arc<AtomicBool>) -> JoinHandle<Written> {
    let (path, stop) = (path.to_path_buf(), stop.clone());
    std::thread::spawn(move || {
        let by = Provenance::agent("codex");
        let mut space = Space::open(path).unwrap();
        let mut written = Written {
            notes: Vec::new(),
            longest: Duration::ZERO,
        };
        while !stop.load(Ordering::SeqCst) {
            let start = Instant::now();
            let title = format!("Agent {}", written.notes.len());
            let note = space.create_node(NewNode::note(title, "one"), &by).unwrap();
            let update = NodeUpdate {
                body: Some("one two".into()),
                ..NodeUpdate::default()
            };
            space.update_node(&note.id, update, &by).unwrap();
            written.longest = written.longest.max(start.elapsed());
            written.notes.push(note.id);
            std::thread::sleep(Duration::from_millis(5));
        }
        written
    })
}

/// Syncs while an agent writes.
fn watched(what: &str, space: &mut Space, work: impl FnOnce(&mut Space)) -> Vec<NodeId> {
    let stop = Arc::new(AtomicBool::new(false));
    let agent = agent(space.path(), &stop);
    let start = Instant::now();
    work(space);
    let took = start.elapsed();
    stop.store(true, Ordering::SeqCst);
    let written = agent.join().unwrap();
    println!(
        "took {took:?}, {} writes of an agent, the longest {:?}: {what}",
        written.notes.len(),
        written.longest
    );
    assert!(written.longest < PATIENCE, "{what}: {:?}", written.longest);
    written.notes
}

fn has_all(space: &Space, notes: &[NodeId]) {
    for id in notes {
        assert_eq!(space.get_node(id).unwrap().unwrap().body, "one two");
    }
}

#[test]
fn an_agent_writes_during_the_first_sync_of_a_large_space() {
    // A build without optimization is ten times slower: it only shows that it works.
    let count = if cfg!(debug_assertions) {
        1_500
    } else {
        10_000
    };
    let world = World::new();
    let carrier = world.carrier();
    let ada = Provenance::person("Ada");
    let mut mac = Space::create(world.path("Mac"), "Garden").unwrap();
    for n in 0..count {
        let mut properties = Properties::new();
        properties.insert("markdown.path".into(), format!("f{}/Note {n}.md", n % 50));
        let body = format!("[[Note {}]] {}", n / 2, "word ".repeat(100));
        let note = NewNode::note(format!("Note {n}"), body);
        mac.create_node_with_properties(note, &properties, &ada)
            .unwrap();
    }
    let mut mac_engine = world.set_up(&mut mac);
    let mut notes = watched("the first device", &mut mac, |space| {
        mac_engine.sync(space, &carrier).unwrap();
    });
    let id = mac.manifest().id.clone();
    let mut phone = Space::create_with_id(world.path("Phone"), "Garden", &id).unwrap();
    let mut phone_engine = world.set_up(&mut phone);
    notes.extend(watched("the second device", &mut phone, |space| {
        phone_engine.sync(space, &carrier).unwrap();
    }));
    for _ in 0..2 {
        phone_engine.sync(&mut phone, &carrier).unwrap();
        mac_engine.sync(&mut mac, &carrier).unwrap();
    }
    for space in [&mac, &phone] {
        assert_eq!(space.node_count().unwrap(), (count + notes.len()) as u64);
        has_all(space, &notes);
    }
}

#[test]
fn an_agent_writes_while_a_big_note_syncs() {
    let world = World::new();
    let carrier = world.carrier();
    let ada = Provenance::person("Ada");
    let mut space = Space::create(world.path("Mac"), "Garden").unwrap();
    let lines = if cfg!(debug_assertions) {
        6_000
    } else {
        60_000
    };
    let text = |k: usize| -> String {
        (0..lines)
            .map(|n| format!("{k} {} line\n", n * k))
            .collect()
    };
    let log = space
        .create_node(NewNode::note("Log", text(3)), &ada)
        .unwrap();
    let mut engine = world.set_up(&mut space);
    let mut notes = watched("a note of a megabyte", &mut space, |space| {
        engine.sync(space, &carrier).unwrap();
    });
    let update = NodeUpdate {
        body: Some(text(7)),
        ..NodeUpdate::default()
    };
    space.update_node(&log.id, update, &ada).unwrap();
    notes.extend(watched(
        "every line of it is another",
        &mut space,
        |space| {
            engine.sync(space, &carrier).unwrap();
        },
    ));
    assert_eq!(space.get_node(&log.id).unwrap().unwrap().body, text(7));
    has_all(&space, &notes);
}

#[test]
fn agents_on_two_devices_lose_nothing() {
    let world = World::new();
    let carrier = world.carrier();
    let mut one = Space::create(world.path("One"), "Garden").unwrap();
    let mut one_engine = world.set_up(&mut one);
    let id = one.manifest().id.clone();
    let mut two = Space::create_with_id(world.path("Two"), "Garden", &id).unwrap();
    let mut two_engine = world.set_up(&mut two);
    let stop = Arc::new(AtomicBool::new(false));
    let agents = [agent(one.path(), &stop), agent(two.path(), &stop)];
    let end = Instant::now() + Duration::from_secs(5);
    let mut rounds = 0;
    while Instant::now() < end {
        one_engine.sync(&mut one, &carrier).unwrap();
        two_engine.sync(&mut two, &carrier).unwrap();
        rounds += 1;
        if rounds % 5 == 0 {
            one_engine.compact(&mut one, &carrier).unwrap();
        }
    }
    stop.store(true, Ordering::SeqCst);
    let mut notes = Vec::new();
    for agent in agents {
        let written = agent.join().unwrap();
        assert!(written.longest < PATIENCE);
        notes.extend(written.notes);
    }
    for _ in 0..2 {
        one_engine.sync(&mut one, &carrier).unwrap();
        two_engine.sync(&mut two, &carrier).unwrap();
    }
    for space in [&one, &two] {
        assert_eq!(space.node_count().unwrap(), notes.len() as u64);
        has_all(space, &notes);
    }
}

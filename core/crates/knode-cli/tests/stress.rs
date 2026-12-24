//! Many programs writing to one space at once, killed in the middle, on a disk that fails (#48).
//! Every write that was answered must be there afterwards, once, and the space must be whole.
//!
//! `cargo test -p knode-cli --test stress -- --ignored --nocapture --test-threads 1`
//!
//! `KNODE_STRESS_SECONDS` is how long the writers run (20 by default). `KNODE_STRESS_SMALL_DISK`
//! is the folder of a small disk made for this, of 16 to 64 MB, which the test fills. See
//! `docs/stress-tests.md`.

#![cfg(unix)]

mod common;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use std::{env, fs};

use common::Sandbox;
use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_mcp::{Backend, DirectBackend};
use knode_service::Client;
use knode_service::protocol::DocSplice;
use serde_json::{Value, json};

/// Notes that every writer adds to at the same time.
const SHARED: usize = 3;
/// How long the same shared notes are used: they grow, and with them each version kept.
const SHARED_FOR: Duration = Duration::from_secs(10);
const PATIENCE: Duration = Duration::from_secs(60);

fn seconds() -> u64 {
    env::var("KNODE_STRESS_SECONDS")
        .ok()
        .map(|s| s.parse().expect("KNODE_STRESS_SECONDS is a number"))
        .unwrap_or(20)
}

struct Random(u64);

impl Random {
    fn new() -> Random {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
        Random((now ^ NEXT.fetch_add(1, Ordering::Relaxed) << 32) | 1)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Every write has a word of its own, so it can be looked for afterwards.
fn word(writer: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("w{writer}x{}x{n}x", std::process::id())
}

/// A write that was answered: it must never be lost.
#[derive(Debug, Clone)]
enum Acked {
    /// The word is in the body of this node, or of any node for a writer that is not told which.
    Text {
        node: Option<NodeId>,
        word: String,
    },
    Attachment {
        node: NodeId,
        name: String,
        content: String,
    },
    Link {
        from: NodeId,
        to: NodeId,
    },
}

/// What the writers did, by the way they write.
#[derive(Default)]
struct Journal {
    acked: Mutex<Vec<(&'static str, Acked)>>,
    /// Writes with no answer: the service or the writer was killed. They may be there or not.
    unanswered: Mutex<BTreeMap<&'static str, u64>>,
    /// Errors nobody caused by killing something.
    unexpected: Mutex<Vec<String>>,
    kills: Mutex<BTreeMap<&'static str, u64>>,
}

impl Journal {
    fn ack(&self, path: &'static str, acked: Acked) {
        self.acked.lock().unwrap().push((path, acked));
    }

    fn no_answer(&self, path: &'static str) {
        *self.unanswered.lock().unwrap().entry(path).or_default() += 1;
    }

    fn killed(&self, what: &'static str) {
        *self.kills.lock().unwrap().entry(what).or_default() += 1;
    }

    /// A failed write: expected only while the service is being killed, and only when the error
    /// says that the service went away.
    fn failed(&self, path: &'static str, error: &str, storm: bool) {
        let gone = [
            "connection to Knode Service closed",
            "Knode Service cannot be reached",
            "Broken pipe",
        ];
        if storm && gone.iter().any(|g| error.contains(g)) {
            self.no_answer(path);
        } else {
            self.unexpected
                .lock()
                .unwrap()
                .push(format!("{path}: {error}"));
        }
    }

    fn counts(&self) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        for (path, _) in self.acked.lock().unwrap().iter() {
            *counts.entry(*path).or_default() += 1;
        }
        counts
    }

    fn print(&self, took: Duration) {
        let counts = self.counts();
        let total: usize = counts.values().sum();
        println!(
            "{total} writes answered in {:.0?} ({:.0} a second): {counts:?}",
            took,
            total as f64 / took.as_secs_f64()
        );
        println!("without an answer: {:?}", self.unanswered.lock().unwrap());
        println!("killed: {:?}", self.kills.lock().unwrap());
    }
}

struct World {
    sb: Sandbox,
    space: PathBuf,
    journal: Journal,
    shared: Mutex<Vec<NodeId>>,
    stop: AtomicBool,
    storm: AtomicBool,
}

impl World {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn storm(&self) -> bool {
        self.storm.load(Ordering::SeqCst)
    }

    fn shared(&self, random: &mut Random) -> NodeId {
        let shared = self.shared.lock().unwrap();
        shared[random.below(shared.len() as u64) as usize]
    }

    /// The service, started if it is not running, as the app does.
    fn client(&self) -> knode_service::Result<Client> {
        let mut run = self.sb.cmd();
        run.args(["service", "run"]);
        knode_service::connect_or_spawn_with(
            self.sb.knode_home().join("service.sock"),
            run,
            Duration::from_secs(30),
        )
    }

    fn new_shared_notes(&self) {
        let by = Provenance::person("Ada");
        let deadline = Instant::now() + PATIENCE;
        let mut notes = Vec::new();
        while notes.len() < SHARED {
            assert!(Instant::now() < deadline, "no shared notes could be made");
            let title = format!("Shared {}", word("shared"));
            let new = NewNode::note(title, "Everyone writes here.");
            if let Ok(node) = self
                .client()
                .and_then(|c| c.create_node(&self.space, new, &by))
            {
                notes.push(node.id);
            }
        }
        *self.shared.lock().unwrap() = notes;
    }
}

fn kill_9(pid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-9", &pid.to_string()])
        .stderr(Stdio::null())
        .status();
}

/// An agent: a `knode mcp` process.
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl Mcp {
    fn start(sb: &Sandbox) -> Option<Mcp> {
        let mut child = sb
            .cmd()
            .args(["mcp", "--agent", "gemini-cli"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let lines = lines_of(&mut child);
        let mut mcp = Mcp {
            child,
            stdin,
            lines,
            next_id: 1,
        };
        mcp.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "stress", "version": "1" } }),
        )?;
        mcp.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        Some(mcp)
    }

    fn send(&mut self, message: &Value) {
        let _ = writeln!(self.stdin, "{message}").and_then(|()| self.stdin.flush());
    }

    fn ask(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    fn answer(&mut self, id: u64) -> Option<Value> {
        loop {
            let line = match self.lines.recv_timeout(PATIENCE) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("knode mcp does not answer"),
            };
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return Some(message["result"].clone());
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Option<Value> {
        let id = self.ask(method, params);
        self.answer(id)
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        self.kill();
    }
}

fn lines_of(child: &mut Child) -> mpsc::Receiver<String> {
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn base64(text: &str) -> String {
    use ::base64::Engine;
    ::base64::engine::general_purpose::STANDARD.encode(text)
}

/// Agents write notes, add to the shared ones, attach files and link, and are killed at times
/// with a write on its way.
fn agent(world: &World) {
    let mut random = Random::new();
    let mut last: Option<NodeId> = None;
    while !world.stopped() {
        let Some(mut mcp) = Mcp::start(&world.sb) else {
            world.journal.failed("agents", "did not start", false);
            return;
        };
        while !world.stopped() {
            let word = word("agent");
            let shared = world.shared(&mut random);
            let (tool, arguments) = match (random.below(8), last) {
                (0..3, _) => (
                    "write_node",
                    json!({ "id": shared.to_string(), "body": word, "append": true }),
                ),
                (3, Some(node)) => (
                    "attach_file",
                    json!({ "node": node.to_string(), "name": format!("{word}.txt"),
                        "content_base64": base64(&word) }),
                ),
                (4, Some(node)) => (
                    "link_nodes",
                    json!({ "from": node.to_string(), "to": shared.to_string(),
                        "kind": "part-of" }),
                ),
                _ => (
                    "write_node",
                    json!({ "title": format!("Note {word}"), "body": word }),
                ),
            };
            let id = mcp.ask(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            );
            if world.storm() && random.below(15) == 0 {
                thread::sleep(Duration::from_micros(random.below(4000)));
                mcp.kill();
                world.journal.killed("agent");
            }
            let Some(result) = mcp.answer(id) else {
                world.journal.no_answer("agents");
                break;
            };
            if result["isError"] != false {
                world
                    .journal
                    .failed("agents", &result.to_string(), world.storm());
                continue;
            }
            let content = &result["structuredContent"];
            let acked = match tool {
                "attach_file" => Acked::Attachment {
                    node: last.unwrap(),
                    name: format!("{word}.txt"),
                    content: word,
                },
                "link_nodes" => Acked::Link {
                    from: last.unwrap(),
                    to: shared,
                },
                _ => {
                    let node: NodeId = content["node"]["id"].as_str().unwrap().parse().unwrap();
                    if content["result"] == "created" {
                        last = Some(node);
                    }
                    Acked::Text {
                        node: Some(node),
                        word,
                    }
                }
            };
            world.journal.ack("agents", acked);
        }
    }
}

/// The app writes through the service with its own connection: notes, and typing in a shared
/// note from the version it had, which others have changed since.
fn app(world: &World) {
    let by = Provenance::person("Ada");
    let mut random = Random::new();
    while !world.stopped() {
        let client = match world.client() {
            Ok(client) => client,
            Err(e) => {
                world.journal.failed("app", &e.to_string(), world.storm());
                continue;
            }
        };
        let mut open: HashMap<NodeId, String> = HashMap::new();
        while !world.stopped() {
            let word = word("app");
            let result = if random.below(2) == 0 {
                let note = NewNode::note(format!("Note {word}"), &word);
                client
                    .create_node(&world.space, note, &by)
                    .map(|node| node.id)
            } else {
                let node = world.shared(&mut random);
                let version = match open.get(&node) {
                    Some(version) => Ok(version.clone()),
                    None => client.open_doc(&world.space, &node).map(|doc| doc.version),
                };
                version.and_then(|version| {
                    // At the start, where it cannot land inside the word of another write.
                    let splice = DocSplice {
                        at: 0,
                        delete: 0,
                        insert: format!("{word} "),
                    };
                    let edited =
                        client.edit_doc(&world.space, &node, Some(&version), &[splice], &by)?;
                    open.insert(node, edited.seen);
                    Ok(node)
                })
            };
            match result {
                Ok(node) => world.journal.ack(
                    "app",
                    Acked::Text {
                        node: Some(node),
                        word,
                    },
                ),
                Err(e) => {
                    world.journal.failed("app", &e.to_string(), world.storm());
                    break;
                }
            }
        }
    }
}

/// `knode import`, one process for each note.
fn command_line(world: &World) {
    while !world.stopped() {
        let word = word("cli");
        let file = world.sb.path(&format!("{word}.md"));
        fs::write(&file, format!("{word}\n")).unwrap();
        let out = world.sb.run(&["import", file.to_str().unwrap()]);
        if out.status.success() {
            world
                .journal
                .ack("command line", Acked::Text { node: None, word });
        } else {
            let error = String::from_utf8_lossy(&out.stderr);
            world.journal.failed("command line", &error, world.storm());
        }
        fs::remove_file(&file).unwrap();
    }
}

/// Programs that open the space themselves, as `knode` does when the service cannot run. Each is
/// killed after a while; what it said it wrote before must be there.
fn direct(world: &World) {
    let mut random = Random::new();
    while !world.stopped() {
        let shared: Vec<String> = world
            .shared
            .lock()
            .unwrap()
            .iter()
            .map(NodeId::to_string)
            .collect();
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "a_program_that_opens_the_space_itself"])
            .args(["--ignored", "--nocapture"])
            .env("KNODE_STRESS_SPACE", &world.space)
            .env("KNODE_STRESS_SHARED", shared.join(","))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = lines_of(&mut child);
        let until = Instant::now() + Duration::from_millis(300 + random.below(3000));
        while Instant::now() < until && !world.stopped() {
            thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let status = child.wait().unwrap();
        if !world.stopped() && status.code().is_some() {
            world
                .journal
                .failed("direct", "it stopped by itself", false);
        }
        world.journal.killed("direct writer");
        for line in lines {
            // The test harness may have written something before it on the same line.
            if let Some((_, rest)) = line.split_once("ACK ") {
                let (node, word) = rest.split_once(' ').unwrap();
                world.journal.ack(
                    "direct",
                    Acked::Text {
                        node: Some(node.parse().unwrap()),
                        word: word.to_string(),
                    },
                );
            } else if let Some((_, error)) = line.split_once("ERROR ") {
                world.journal.failed("direct", error, false);
            }
        }
    }
}

/// Not a test: the program [`direct`] runs, with a space given in the environment.
#[test]
#[ignore = "run by the other tests"]
fn a_program_that_opens_the_space_itself() {
    let Some(space) = env::var_os("KNODE_STRESS_SPACE") else {
        return;
    };
    let shared: Vec<NodeId> = env::var("KNODE_STRESS_SHARED")
        .unwrap()
        .split(',')
        .map(|id| id.parse().unwrap())
        .collect();
    let by = Provenance::person("Ada");
    let backend = DirectBackend::new(PathBuf::from(space));
    let mut random = Random::new();
    loop {
        let word = word("direct");
        let result = if random.below(2) == 0 {
            let node = shared[random.below(shared.len() as u64) as usize];
            backend
                .append_body(&node, &word, &by)
                .map(|written| written.node.id)
        } else {
            let node = backend.create_node(NewNode::note(format!("Note {word}"), ""), &by);
            node.and_then(|node| {
                let update = NodeUpdate {
                    body: Some(word.clone()),
                    ..Default::default()
                };
                backend.update_node(&node.id, update, &by)
            })
            .map(|node| node.id)
        };
        // One write for each line, so a line is whole or is not there.
        let line = match result {
            Ok(node) => format!("ACK {node} {word}\n"),
            Err(e) => format!("ERROR {e}\n"),
        };
        std::io::stdout().write_all(line.as_bytes()).unwrap();
        // SQLite does not queue who waits to write: with no pause this program would take most
        // of the turns, and the others would hardly write.
        thread::sleep(Duration::from_millis(random.below(20)));
    }
}

/// Kills the service again and again while everybody writes.
fn killer(world: &World) {
    let mut random = Random::new();
    while !world.stopped() {
        thread::sleep(Duration::from_millis(200 + random.below(1500)));
        if !world.storm() {
            continue;
        }
        let socket = world.sb.knode_home().join("service.sock");
        if let Ok(status) = Client::connect(socket).and_then(|c| c.status()) {
            kill_9(status.pid);
            world.journal.killed("service");
        }
    }
}

/// Opens the space after everything was killed and looks for every write that was answered.
fn check(space: &Path, acked: &[(&'static str, Acked)]) {
    let db = rusqlite::Connection::open(space.join("knode.db")).unwrap();
    let integrity: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let orphans: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(orphans, 0, "rows that point at nothing");
    db.execute_batch("INSERT INTO nodes_fts (nodes_fts, rank) VALUES ('integrity-check', 1)")
        .expect("the full-text index agrees with the notes");
    drop(db);

    let mut opened = Space::open(space).unwrap();
    let count = opened.node_count().unwrap() as usize;
    let bodies: HashMap<NodeId, String> = opened
        .recent(count + 1)
        .unwrap()
        .into_iter()
        .map(|n| (n.id, opened.get_node(&n.id).unwrap().unwrap().body))
        .collect();
    assert_eq!(bodies.len(), count);

    // Every word there is, with the notes it is in: a write must not be made twice either.
    let mut places: HashMap<&str, Vec<NodeId>> = HashMap::new();
    for (id, body) in &bodies {
        for word in body.split(|c: char| !c.is_ascii_alphanumeric()) {
            if word.starts_with('w') && word.ends_with('x') {
                places.entry(word).or_default().push(*id);
            }
        }
    }
    let twice: Vec<_> = places.iter().filter(|(_, at)| at.len() > 1).collect();
    assert!(twice.is_empty(), "written twice: {twice:?}");

    let mut lost = Vec::new();
    for (n, (path, write)) in acked.iter().enumerate() {
        let there = match write {
            Acked::Text { node, word } => {
                let at = places.get(word.as_str()).map(|at| at[0]);
                let there = at.is_some() && (node.is_none() || *node == at);
                // Searching for all of them would take most of the time.
                there
                    && (n % 20 != 0
                        || opened
                            .search(word, 5)
                            .unwrap()
                            .iter()
                            .any(|hit| Some(hit.node.id) == at))
            }
            Acked::Attachment {
                node,
                name,
                content,
            } => opened
                .attachment(node, name)
                .unwrap()
                .and_then(|a| opened.read_blob(&a.hash).unwrap())
                .is_some_and(|bytes| bytes == content.as_bytes()),
            Acked::Link { from, to } => opened
                .links_from(from)
                .unwrap()
                .iter()
                .any(|l| l.to == *to && l.kind == "part-of"),
        };
        if !there {
            lost.push(format!("{path}: {write:?}"));
        }
    }
    assert!(
        lost.is_empty(),
        "{} of {} writes lost, such as {:#?}",
        lost.len(),
        acked.len(),
        &lost[..lost.len().min(5)]
    );

    // The space still takes writes, in the notes edited together too.
    let by = Provenance::person("Ada");
    let edited = acked.iter().find_map(|(_, write)| match write {
        Acked::Link { to, .. } => Some(*to),
        _ => None,
    });
    if let Some(node) = edited {
        let docs = DirectBackend::new(space);
        let body = docs.append_body(&node, "After it all.", &by).unwrap();
        assert!(body.node.body.starts_with(bodies[&node].trim_end()));
        assert!(body.node.body.ends_with("After it all."));
    }
    opened
        .create_node(NewNode::note("After it all", ""), &by)
        .unwrap();
    println!("{count} notes checked, {} writes, none lost", acked.len());
}

#[test]
#[ignore = "takes a while"]
fn everybody_writes_at_once_while_programs_are_killed() {
    let sb = Sandbox::new();
    sb.ok(&["init", "stress"]);
    sb.connect_agent();
    let world = Arc::new(World {
        space: sb.space("stress"),
        sb,
        journal: Journal::default(),
        shared: Mutex::default(),
        stop: AtomicBool::new(false),
        storm: AtomicBool::new(false),
    });
    world.new_shared_notes();

    let started = Instant::now();
    let mut threads = Vec::new();
    for (writer, how_many) in [
        (agent as fn(&World), 4),
        (app, 2),
        (command_line, 1),
        (direct, 2),
        (killer, 1),
    ] {
        for _ in 0..how_many {
            let world = Arc::clone(&world);
            threads.push(thread::spawn(move || writer(&world)));
        }
    }
    // A quarter of the time with nobody killing the service: then every write must succeed.
    let length = Duration::from_secs(seconds());
    let mut changed = started;
    while started.elapsed() < length && threads.iter().all(|t| !t.is_finished()) {
        thread::sleep(Duration::from_millis(100));
        if started.elapsed() > length / 4 {
            world.storm.store(true, Ordering::SeqCst);
        }
        if changed.elapsed() > SHARED_FOR {
            world.new_shared_notes();
            changed = Instant::now();
        }
    }
    world.stop.store(true, Ordering::SeqCst);
    for thread in threads {
        thread.join().unwrap();
    }
    let took = started.elapsed();
    if let Ok(status) = world.client().and_then(|c| c.status()) {
        kill_9(status.pid);
        world.journal.killed("service");
    }

    world.journal.print(took);
    let unexpected = world.journal.unexpected.lock().unwrap();
    let failures = unexpected.len();
    let some: Vec<_> = unexpected.iter().take(5).collect();
    check(&world.space, &world.journal.acked.lock().unwrap());
    assert_eq!(failures, 0, "writes that failed for no reason: {some:#?}");
    let counts = world.journal.counts();
    for path in ["agents", "app", "command line", "direct"] {
        assert!(counts.contains_key(path), "nothing written by {path}");
    }
}

/// Writes notes and files through the service until several writes in a row fail, and returns
/// what was answered.
fn write_until_full(client: &Client, space: &Path) -> Vec<(&'static str, Acked)> {
    let by = Provenance::person("Ada");
    let padding = "All work and no play makes a full disk. ".repeat(500);
    let mut acked = Vec::new();
    let mut failed = 0;
    let deadline = Instant::now() + PATIENCE * 3;
    while failed < 20 {
        assert!(Instant::now() < deadline, "the disk is never full");
        let word = word("full");
        // Once it is full, small writes too: some may still fit.
        let body = if failed % 2 == 0 {
            format!("{word} {padding}")
        } else {
            word.clone()
        };
        match client.create_node(space, NewNode::note(format!("Note {word}"), body), &by) {
            Ok(node) => {
                failed = 0;
                acked.push((
                    "app",
                    Acked::Text {
                        node: Some(node.id),
                        word,
                    },
                ));
            }
            Err(knode_service::Error::Rpc(error)) => {
                if failed == 0 {
                    println!("refused after {} writes: {}", acked.len(), error.message);
                }
                failed += 1;
            }
            Err(e) => panic!("the service went away: {e}"),
        }
    }
    acked
}

#[test]
#[ignore = "takes a while"]
fn nothing_is_lost_when_files_cannot_grow() {
    let sb = Sandbox::new();
    sb.ok(&["init", "stress"]);
    sb.ok(&["service", "stop"]);
    let space = sb.space("stress");
    // A limit on the size of a file stops a write halfway, as a full disk does, with no disk to
    // set up: 8 MB, in blocks of 512 bytes.
    let mut limited = Command::new("/bin/sh");
    limited
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 16384; exec \"$0\" service run",
        ])
        .arg(env!("CARGO_BIN_EXE_knode"))
        .env_clear();
    for (key, value) in sb.cmd().get_envs() {
        limited.env(key, value.unwrap());
    }
    let socket = sb.knode_home().join("service.sock");
    let client = knode_service::connect_or_spawn_with(&socket, limited, PATIENCE).unwrap();
    let acked = write_until_full(&client, &space);
    assert!(acked.len() > 50, "only {} writes", acked.len());
    // What was there is still read.
    let Acked::Text { word, .. } = &acked[0].1 else {
        unreachable!()
    };
    assert_eq!(client.search(&space, word, 5).unwrap().len(), 1);
    kill_9(client.status().unwrap().pid);
    check(&space, &acked);
}

#[test]
#[ignore = "takes a while"]
fn nothing_is_lost_when_the_disk_is_full() {
    let Some(disk) = env::var_os("KNODE_STRESS_SMALL_DISK").map(PathBuf::from) else {
        println!("KNODE_STRESS_SMALL_DISK is not set: not tested");
        return;
    };
    let sb = Sandbox::new();
    let space = disk.join("stress.knode");
    assert!(!space.exists(), "{} is there already", space.display());
    // Space to give back afterwards: a full disk does not open a space again.
    let ballast = disk.join("ballast");
    fs::write(&ballast, vec![1; 4 << 20]).unwrap();
    sb.ok(&["init", "stress", "--dir", disk.to_str().unwrap()]);
    let socket = sb.knode_home().join("service.sock");
    let client = Client::connect(&socket).unwrap();
    let acked = write_until_full(&client, &space);
    kill_9(client.status().unwrap().pid);
    fs::remove_file(&ballast).unwrap();
    check(&space, &acked);
    fs::remove_dir_all(&space).unwrap();
}

#[test]
#[ignore = "takes a while"]
fn a_read_only_space_refuses_writes_and_stays_whole() {
    let sb = Sandbox::new();
    sb.ok(&["init", "stress"]);
    let space = sb.space("stress");
    let by = Provenance::person("Ada");
    let word = word("before");
    let socket = sb.knode_home().join("service.sock");
    let node = Client::connect(&socket)
        .unwrap()
        .create_node(&space, NewNode::note("Before", &word), &by)
        .unwrap();
    sb.ok(&["service", "stop"]);

    let set = |folder: u32, file: u32| {
        fs::set_permissions(&space, fs::Permissions::from_mode(folder)).unwrap();
        for name in ["knode.db", "manifest.json"] {
            fs::set_permissions(space.join(name), fs::Permissions::from_mode(file)).unwrap();
        }
    };
    set(0o555, 0o444);
    if fs::write(space.join("probe"), "").is_ok() {
        set(0o755, 0o644);
        println!("this user writes anywhere (root): not tested");
        return;
    }
    sb.ok(&["service", "start"]);
    let client = Client::connect(&socket).unwrap();
    let refused = client.create_node(&space, NewNode::note("While", ""), &by);
    set(0o755, 0o644);
    println!(
        "refused: {}",
        refused.expect_err("a write to a read-only space")
    );

    client
        .create_node(&space, NewNode::note("After", ""), &by)
        .unwrap();
    kill_9(client.status().unwrap().pid);
    let acked = Acked::Text {
        node: Some(node.id),
        word,
    };
    check(&space, &[("app", acked)]);
}

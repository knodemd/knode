//! A program killed at any moment while it writes and syncs: the next one goes on, and nothing
//! that was written is lost, here or on the other device.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use knode_format::{NewNode, NodeId, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, FolderTransport};

fn engine(dir: &Path, phrase: &str) -> (Engine, FolderTransport) {
    let person = || Person::from_phrase(phrase).unwrap();
    let carrier = FolderTransport::new(dir.join("carrier"), &person()).keeping(Duration::ZERO);
    (Engine::new(person()).noting_in(dir.join("notes")), carrier)
}

/// What the program does until it is killed. It says every note it has written.
fn write_and_sync(dir: &Path, phrase: &str) {
    let (mut engine, carrier) = engine(dir, phrase);
    let mut space = Space::open(dir.join("Mac.knode")).unwrap();
    let ada = Provenance::person("Ada");
    for n in 0..u32::MAX {
        let note = NewNode::note(format!("Note {n}"), "word ".repeat(500));
        println!("wrote {}", space.create_node(note, &ada).unwrap().id);
        engine.sync(&mut space, &carrier).unwrap();
        if n % 5 == 4 {
            engine.compact(&mut space, &carrier).unwrap();
        }
    }
}

#[test]
fn nothing_is_lost_when_the_program_is_killed() {
    if let Ok(dir) = std::env::var("KNODE_SYNC_KILLED") {
        let phrase = std::env::var("KNODE_SYNC_KILLED_PHRASE").unwrap();
        write_and_sync(Path::new(&dir), &phrase);
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::create_dir_all(dir.join("carrier")).unwrap();
    let phrase = Person::generate().phrase().to_string();
    let (mut mac_engine, carrier) = engine(dir, &phrase);
    let mut mac = Space::create(dir.join("Mac.knode"), "Garden").unwrap();
    mac_engine.set_up(&mut mac, &carrier).unwrap();
    mac_engine.sync(&mut mac, &carrier).unwrap();
    let id = mac.manifest().id.clone();
    let mut devices = vec![mac.sync_device().unwrap()];
    drop(mac);
    let mut phone_engine = Engine::new(Person::from_phrase(&phrase).unwrap());
    let mut phone = Space::create_with_id(dir.join("Phone.knode"), "Garden", &id).unwrap();
    phone_engine.set_up(&mut phone, &carrier).unwrap();

    let mut written: Vec<NodeId> = Vec::new();
    for n in 0..12u64 {
        let mut program = Command::new(std::env::current_exe().unwrap())
            .args([
                "nothing_is_lost_when_the_program_is_killed",
                "--exact",
                "--nocapture",
            ])
            .env("KNODE_SYNC_KILLED", dir)
            .env("KNODE_SYNC_KILLED_PHRASE", &phrase)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(program.stdout.take().unwrap()).lines();
        let mut note = |line: String| {
            if let Some((_, id)) = line.split_once("wrote ") {
                written.push(NodeId::parse(id).unwrap());
                return true;
            }
            false
        };
        while !note(said.next().expect("the program works").unwrap()) {}
        std::thread::sleep(Duration::from_millis(n * 37 % 200));
        program.kill().unwrap();
        program.wait().unwrap();
        for line in said.map_while(Result::ok) {
            note(line);
        }
        let mac = Space::open(dir.join("Mac.knode")).unwrap();
        devices.push(mac.sync_device().unwrap());
        assert!(
            phone_engine
                .sync(&mut phone, &carrier)
                .unwrap()
                .refused
                .is_empty()
        );
    }
    devices.dedup();
    assert_eq!(devices.len(), 1, "a program that was killed is no copy");

    let mut mac = Space::open(dir.join("Mac.knode")).unwrap();
    for _ in 0..2 {
        mac_engine.sync(&mut mac, &carrier).unwrap();
        phone_engine.sync(&mut phone, &carrier).unwrap();
    }
    assert!(written.len() >= 12);
    for id in &written {
        assert!(mac.get_node(id).unwrap().is_some());
        assert!(phone.get_node(id).unwrap().is_some());
    }
    assert_eq!(mac.node_count().unwrap(), phone.node_count().unwrap());
}

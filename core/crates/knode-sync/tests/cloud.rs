//! Sync through a real Knode Cloud server. Run it with the server's program:
//! `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-sync --test cloud -- --ignored`.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use knode_format::{NewNode, NodeUpdate, Provenance, Space};
use knode_sync::keys::Person;
use knode_sync::{Engine, HttpTransport, Transport, TransportError};
use ulid::Ulid;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(data: &Path, port: u16) -> Server {
    let program = std::env::var("KNODE_CLOUD_BIN").expect("KNODE_CLOUD_BIN");
    let child = Command::new(program)
        .arg("serve")
        .env("KNODE_CLOUD_DATA", data)
        .env("KNODE_CLOUD_LISTEN", format!("127.0.0.1:{port}"))
        .env("KNODE_CLOUD_REGISTRATION", "open")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = Server(child);
    let start = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the server did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    server
}

#[test]
#[ignore = "needs the Knode Cloud server in KNODE_CLOUD_BIN"]
fn two_devices_sync_through_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = format!("http://127.0.0.1:{port}");
    let (data, early) = (dir.path().join("data"), dir.path().join("early"));
    let server = serve(&data, port);
    let phrase = Person::generate().phrase().to_string();
    let person = || Person::from_phrase(&phrase).unwrap();
    let ada = Provenance::person("Ada");
    let client = |name: &str| {
        let device = Ulid::generate().to_string();
        let carrier = HttpTransport::new(&url, person(), &device, name).unwrap();
        (Engine::new(person(), &device).unwrap(), carrier)
    };

    let (mut mac_engine, mac_carrier) = client("Mac");
    assert_eq!(mac_carrier.spaces(), Err(TransportError::UnknownAccount));
    assert_eq!(mac_carrier.server().unwrap()["registration"], "open");
    mac_carrier.register("Ada", None).unwrap();
    mac_carrier.register("Ada", None).unwrap();
    let mut mac = Space::create(dir.path().join("Mac.knode"), "Garden").unwrap();
    let plan = mac
        .create_node(NewNode::note("Plan", "Plant."), &ada)
        .unwrap()
        .id;
    let hash = mac
        .attach(&plan, "map.txt", &b"North"[..], &ada)
        .unwrap()
        .hash;
    mac_engine.set_up(&mut mac, &mac_carrier).unwrap();
    let report = mac_engine.sync(&mut mac, &mac_carrier).unwrap();
    assert_eq!((report.refused.len(), report.blobs_sent), (0, 1));

    let (mut phone_engine, phone_carrier) = client("Phone");
    let remote = phone_carrier.spaces().unwrap().remove(0);
    let name = phone_engine.look(&remote, &phone_carrier).unwrap().name;
    assert_eq!(name, "Garden");
    let path = dir.path().join("Phone.knode");
    let mut phone = Space::create_with_id(path, &name, &remote.id).unwrap();
    phone_engine.set_up(&mut phone, &phone_carrier).unwrap();
    phone_engine.sync(&mut phone, &phone_carrier).unwrap();
    assert_eq!(phone.get_node(&plan).unwrap().unwrap().body, "Plant.");
    assert!(
        phone_engine
            .fetch_blob(&mut phone, &phone_carrier, &hash)
            .unwrap()
    );
    assert_eq!(phone.read_blob(&hash).unwrap().unwrap(), b"North");

    // The Mac hears that something changed.
    let listening = std::thread::spawn(move || {
        let heard = mac_carrier.listen(Duration::from_secs(10));
        (heard, mac_carrier)
    });
    std::thread::sleep(Duration::from_millis(500));
    let write = |space: &mut Space, body: &str| {
        let update = NodeUpdate {
            body: Some(body.into()),
            ..NodeUpdate::default()
        };
        space.update_node(&plan, update, &ada).unwrap();
    };
    write(&mut phone, "Plant. Water.");
    phone_engine.sync(&mut phone, &phone_carrier).unwrap();
    let (heard, mac_carrier) = listening.join().unwrap();
    assert_eq!(heard, Ok(true));
    mac_engine.sync(&mut mac, &mac_carrier).unwrap();
    assert_eq!(mac.get_node(&plan).unwrap().unwrap().body, "Plant. Water.");
    assert_eq!(mac_carrier.listen(Duration::from_secs(1)), Ok(false));

    // A third device starts from a snapshot.
    mac_engine.compact(&mut mac, &mac_carrier).unwrap();
    assert_eq!(mac_carrier.snapshots(&remote.id).unwrap().len(), 1);
    let (mut third_engine, third_carrier) = client("Laptop");
    let path = dir.path().join("Laptop.knode");
    let mut third = Space::create_with_id(path, &name, &remote.id).unwrap();
    third_engine.set_up(&mut third, &third_carrier).unwrap();
    third_engine.sync(&mut third, &third_carrier).unwrap();
    assert_eq!(
        third.get_node(&plan).unwrap().unwrap().body,
        "Plant. Water."
    );

    // The server is put back from an old copy: what it lost comes back from the devices.
    drop(server);
    copy(&data, &early);
    let server = serve(&data, port);
    for n in 0..3 {
        write(&mut mac, &format!("Plant. Water. {n}"));
        mac_engine.sync(&mut mac, &mac_carrier).unwrap();
    }
    drop(server);
    std::fs::remove_dir_all(&data).unwrap();
    copy(&early, &data);
    let _server = serve(&data, port);
    write(&mut mac, "Plant. Water. 3");
    for _ in 0..2 {
        assert_eq!(mac_engine.sync(&mut mac, &mac_carrier).unwrap().refused, []);
        assert_eq!(
            phone_engine
                .sync(&mut phone, &phone_carrier)
                .unwrap()
                .refused,
            []
        );
    }
    assert_eq!(
        phone.get_node(&plan).unwrap().unwrap().body,
        "Plant. Water. 3"
    );
    write(&mut phone, "Plant. Water. 4");
    phone_engine.sync(&mut phone, &phone_carrier).unwrap();
    mac_engine.sync(&mut mac, &mac_carrier).unwrap();
    assert_eq!(
        mac.get_node(&plan).unwrap().unwrap().body,
        "Plant. Water. 4"
    );
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

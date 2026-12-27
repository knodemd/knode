//! The devices of a person: the server of this computer and connecting another with a QR. With the
//! real server: `KNODE_CLOUD_BIN=.../knode-cloud cargo test -p knode-service --test devices`.

use std::fs;
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use knode_format::{NewNode, Provenance};
use knode_service::keys::MemoryKeyStore;
use knode_service::{
    Client, Config, Connecting, ConnectingState, DevicesHostKind, DevicesOptions, Error,
    HostReadiness, RpcError, ServiceHandle, SyncOptions, start,
};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(40);

/// The real server, or `None`: whoever has only this repository can still run its tests.
fn program() -> Option<PathBuf> {
    let found = std::env::var_os("KNODE_CLOUD_BIN").map(PathBuf::from);
    if found.is_none() {
        eprintln!("SKIPPED: set KNODE_CLOUD_BIN to the knode-cloud program to run this");
    }
    found
}

/// A stand-in for `tailscale` that keeps what it was told in files next to it.
fn fake_tailscale(dir: &Path) -> PathBuf {
    let program = dir.join("tailscale");
    let script = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls.log"
if [ -f "$here/down" ]; then echo "Tailscale is not running" >&2; exit 1; fi
case "$*" in
  "status --json --peers=false")
    domains='["mac.example.ts.net"]'
    if [ -f "$here/headscale" ]; then domains=null; fi
    echo "{\"BackendState\":\"Running\",\"Version\":\"1.104.4\",\"Self\":{\"DNSName\":\"mac.example.ts.net.\"},\"CertDomains\":$domains}" ;;
  "serve status --json")
    cat "$here/serve.json" 2>/dev/null || echo "{}" ;;
  "serve --bg --https="*)
    port=${3#--https=}
    echo "{\"TCP\":{\"$port\":{\"HTTPS\":true}},\"Web\":{\"mac.example.ts.net:$port\":{\"Handlers\":{\"/\":{\"Proxy\":\"$4\"}}}}}" > "$here/serve.new"
    mv "$here/serve.new" "$here/serve.json" ;;
  "serve --https="*" off")
    rm -f "$here/serve.json" ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#;
    script_at(&program, script);
    program
}

/// Writes a program and waits until it can run: one that another test starts at that moment holds
/// a copy of the open file for an instant, and the system runs none that is open.
fn script_at(program: &Path, text: &str) {
    fs::write(program, text).unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
    let quiet = || std::process::Stdio::null();
    until(
        || {
            let mut run = std::process::Command::new(program);
            run.stdout(quiet()).stderr(quiet()).status().is_ok()
        },
        |runs| *runs,
    );
}

struct Computer {
    home: PathBuf,
    options: DevicesOptions,
    secrets: Arc<MemoryKeyStore>,
    service: Option<ServiceHandle>,
    client: Client,
}

impl Computer {
    fn new(dir: &Path, name: &str, cloud: Option<PathBuf>) -> Computer {
        let options = DevicesOptions {
            cloud: Some(cloud.unwrap_or_else(|| dir.join("nothing"))),
            tailscale: Some(fake_tailscale(dir)),
            local: true,
        };
        let (home, secrets) = (dir.join(name), Arc::new(MemoryKeyStore::new()));
        let (service, client) = Self::serve(&home, &secrets, &options);
        Computer {
            home,
            options,
            secrets,
            service: Some(service),
            client,
        }
    }

    fn serve(
        home: &Path,
        secrets: &Arc<MemoryKeyStore>,
        options: &DevicesOptions,
    ) -> (ServiceHandle, Client) {
        let sync = SyncOptions {
            every: Duration::from_millis(50),
            backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
            listen: Duration::from_millis(300),
            secrets: Some(secrets.clone()),
        };
        let config = Config::new(home)
            .with_sync(sync)
            .with_devices(options.clone());
        let service = start(config).unwrap();
        let client = Client::connect(service.socket_path()).unwrap();
        (service, client)
    }

    fn stop(&mut self) {
        if let Some(service) = self.service.take() {
            service.stop().unwrap();
        }
    }

    fn restart(&mut self) {
        self.stop();
        let (service, client) = Self::serve(&self.home, &self.secrets, &self.options);
        self.service = Some(service);
        self.client = client;
    }

    fn space(&self, name: &str) -> PathBuf {
        let path = self.home.join(format!("{name}.knode"));
        self.client.create_space(&path, name).unwrap();
        let ada = Provenance::person("Ada");
        let note = NewNode::note(format!("{name} plan"), "Ship it.");
        self.client.create_node(&path, note, &ada).unwrap();
        fs::canonicalize(path).unwrap()
    }

    fn until(&self, id: &str, what: ConnectingState) -> Connecting {
        until(
            || self.client.devices_connecting(id).unwrap(),
            |now| now.state == what,
        )
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn until<T: std::fmt::Debug>(look: impl Fn() -> T, done: impl Fn(&T) -> bool) -> T {
    let started = Instant::now();
    loop {
        let now = look();
        if done(&now) {
            return now;
        }
        assert!(started.elapsed() < WAIT, "still {now:?}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn error(result: Result<impl std::fmt::Debug, Error>) -> RpcError {
    match result {
        Err(Error::Rpc(e)) => e,
        other => panic!("not an error of the service: {other:?}"),
    }
}

fn kind(result: Result<impl std::fmt::Debug, Error>) -> String {
    error(result).kind().unwrap().to_owned()
}

fn listens(url: &str) -> bool {
    TcpStream::connect(url.strip_prefix("http://").unwrap()).is_ok()
}

/// A server that the test runs by itself, and ends with it.
struct Apart(std::process::Child);

impl Drop for Apart {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn setup() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

#[test]
fn it_says_what_is_missing() {
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", None);
    let look = || mac.client.devices_host().unwrap();
    let host = look();
    assert_eq!(host.kind, DevicesHostKind::Here);
    assert_eq!(host.readiness, HostReadiness::NoProgram);
    assert!(!host.ready && host.advice.is_some());
    // Any file will do: nothing runs yet.
    fs::write(dir.join("nothing"), "").unwrap();
    assert_eq!(look().readiness, HostReadiness::Ready);
    fs::write(dir.join("headscale"), "").unwrap();
    let host = look();
    assert_eq!(host.readiness, HostReadiness::NoCertificates);
    assert!(host.advice.unwrap().contains("Headscale"));
    let start = mac.client.devices_host_start(None);
    assert_eq!(kind(start), "devices_no_certificates");
    fs::write(dir.join("down"), "").unwrap();
    assert_eq!(look().readiness, HostReadiness::TailscaleOff);
    fs::remove_file(dir.join("down")).unwrap();
    fs::remove_file(dir.join("headscale")).unwrap();
    fs::write(
        dir.join("serve.json"),
        r#"{"TCP":{"8443":{},"10000":{}},"AllowFunnel":{"mac.example.ts.net:443":true}}"#,
    )
    .unwrap();
    // 443 is free and was left open to the internet.
    assert_eq!(look().readiness, HostReadiness::NoFreePort);
    fs::remove_file(dir.join("tailscale")).unwrap();
    assert_eq!(look().readiness, HostReadiness::TailscaleMissing);
    let calls = fs::read_to_string(dir.join("calls.log")).unwrap();
    assert!(!calls.contains("--bg"), "looking changes nothing: {calls}");
    assert!(!mac.home.join("devices-host.json").exists());

    // And without a server nothing can be connected.
    let none: [&Path; 0] = [];
    let connect = mac.client.devices_connect(&none, None);
    assert_eq!(kind(connect), "devices_no_host");
    let join = mac.client.devices_join("knode://pair#v9.x", None, None);
    assert_eq!(kind(join), "devices_newer");
    let join = error(
        mac.client
            .devices_join("knode://pair#v1.secret", None, None),
    );
    assert_eq!(join.kind(), Some("devices_not_a_link"));
    assert!(!join.message.contains("secret"));
}

#[test]
fn a_program_that_does_not_start_is_said_and_leaves_nothing() {
    let (_dir, dir) = setup();
    let program = dir.join("knode-cloud");
    script_at(
        &program,
        "#!/bin/sh\necho 'knode-cloud: no luck' >&2\nexit 1\n",
    );
    let mac = Computer::new(&dir, "mac", Some(program));
    let failed = error(mac.client.devices_host_start(None));
    assert_eq!(failed.kind(), Some("devices_host_failed"));
    assert!(failed.message.contains("no luck"), "{}", failed.message);
    assert!(!mac.home.join("devices-host.json").exists());
    assert!(!dir.join("serve.json").exists());
    assert!(mac.client.sync_status().unwrap().carriers.is_empty());
}

#[test]
fn a_computer_becomes_the_server_and_another_comes_in() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mut mac = Computer::new(&dir, "mac", Some(program));
    let (work, home) = (mac.space("Work"), mac.space("Home"));

    let started = mac.client.devices_host_start(Some("Ada")).unwrap();
    assert_eq!(started.phrase.as_ref().unwrap().split(' ').count(), 24);
    assert!(!format!("{started:?}").contains(started.phrase.as_ref().unwrap()));
    let host = started.host;
    assert!(host.ready && host.running, "{host:?}");
    let url = host.url.clone().unwrap();
    let again = mac.client.devices_host_start(None).unwrap();
    assert_eq!((again.phrase, again.host), (None, host.clone()));
    let calls = fs::read_to_string(dir.join("calls.log")).unwrap();
    assert!(calls.contains("serve --bg --https=8443 http://127.0.0.1:"));
    assert!(!calls.contains("funnel"), "only the tailnet: {calls}");
    assert!(mac.home.join("Knode Cloud/knode-cloud.db").exists());

    // A QR that is closed, and one that takes the place of another.
    let first = mac.client.devices_connect(&[&work], None).unwrap();
    assert_eq!(first.state, ConnectingState::Waiting);
    let shown = mac.client.devices_connecting(&first.id).unwrap();
    assert_eq!(shown.link, None, "said once");
    let offer = mac.client.devices_connect(&[&work, &home], None).unwrap();
    assert_eq!(
        mac.client.devices_connecting(&first.id).unwrap().state,
        ConnectingState::Refused
    );

    let link = offer.link.clone().unwrap();
    let laptop = Computer::new(&dir, "laptop", None);
    let asked = laptop
        .client
        .devices_join(&link, Some("Ada's laptop"), None)
        .unwrap();
    assert_eq!(asked.state, ConnectingState::Asking);
    let asking = mac.until(&offer.id, ConnectingState::Asking);
    assert_eq!(asking.name.as_deref(), Some("Ada's laptop"));
    assert_eq!(asking.number, asked.number);
    let wrong = mac.client.devices_approve(&offer.id, Some("no"));
    assert_eq!(kind(wrong), "devices_wrong_number");
    let number = asking.number.as_deref();
    let approved = mac.client.devices_approve(&offer.id, number).unwrap();
    assert_eq!(approved.state, ConnectingState::Approved);
    assert_eq!(
        kind(mac.client.devices_approve(&offer.id, number)),
        "devices_not_asking"
    );
    let done = until(
        || laptop.client.devices_connecting(&asked.id).unwrap(),
        |now| now.connected || now.state == ConnectingState::Failed,
    );
    assert_eq!(done.state, ConnectingState::Approved, "{done:?}");
    until(
        || mac.client.devices_connecting(&offer.id).unwrap(),
        |now| now.connected,
    );
    assert_eq!(done.spaces.len(), 2);
    for (space, title) in done.spaces.iter().zip(["Work plan", "Home plan"]) {
        assert_eq!(space.error, None);
        let path = space.space.clone().unwrap();
        assert!(path.starts_with(laptop.home.join("spaces")));
        until(
            || laptop.client.recent(&path, 10).unwrap(),
            |notes| notes.iter().any(|n| n.title == title),
        );
    }
    let status = |of: &Computer| of.client.sync_status().unwrap();
    assert_eq!(status(&laptop).account, status(&mac).account);
    let config = fs::read_to_string(laptop.home.join("config.toml")).unwrap();
    assert!(config.contains("Work.knode") && config.contains("Home.knode"));

    // Both see both. The name stays although the laptop signs in with another.
    let list = laptop.client.devices_list().unwrap();
    assert_eq!((list.devices.len(), list.silent.len()), (2, 0));
    assert!(list.devices[0].current);
    assert_eq!(list.devices[0].name, "Ada's laptop");
    let mine = &list.devices[1];
    let list = laptop.client.devices_rename(&mine.id, "Big Mac").unwrap();
    assert_eq!(list.devices[1].name, "Big Mac");
    let this = mac.client.devices_remove(&mine.id);
    assert_eq!(kind(this), "devices_this_one");

    // It comes back with the service, at the same address, and only then is reachable.
    mac.stop();
    assert!(!listens(&url) && !dir.join("serve.json").exists());
    mac.restart();
    until(|| mac.client.devices_host().unwrap(), |host| host.ready);
    assert_eq!(mac.client.devices_host().unwrap().url, Some(url.clone()));
    assert!(listens(&url) && dir.join("serve.json").exists());

    // Someone with another account is told so before anything is asked.
    let other = Computer::new(&dir, "other", None);
    let folder = dir.join("carrier");
    fs::create_dir(&folder).unwrap();
    let folder = knode_service::Carrier::Folder { path: folder };
    other.client.sync_set_up(&folder, None, None).unwrap();
    let offer = mac.client.devices_connect(&[&work], None).unwrap();
    let link = offer.link.clone().unwrap();
    let refused = other.client.devices_join(&link, None, None);
    assert_eq!(kind(refused), "devices_other_account");

    // Saying no.
    let tablet = Computer::new(&dir, "tablet", None);
    let asked = tablet.client.devices_join(&link, None, None).unwrap();
    mac.until(&offer.id, ConnectingState::Asking);
    let refused = mac.client.devices_refuse(&offer.id).unwrap();
    assert_eq!(refused.state, ConnectingState::Refused);
    tablet.until(&asked.id, ConnectingState::Refused);
    assert!(tablet.client.sync_status().unwrap().carriers.is_empty());

    let laptop_there = mac.client.devices_list().unwrap().devices;
    let laptop_there = laptop_there.iter().find(|d| !d.current).unwrap();
    let left = mac.client.devices_remove(&laptop_there.id).unwrap();
    assert_eq!(left.devices.len(), 1);

    let stopped = mac.client.devices_host_stop().unwrap();
    assert!(!stopped.running && !stopped.ready);
    assert_eq!(stopped.readiness, HostReadiness::Ready);
    assert!(!listens(&url) && !dir.join("serve.json").exists());
    mac.restart();
    assert!(!mac.client.devices_host().unwrap().running, "it stays off");
    let back = mac.client.devices_host_start(None).unwrap();
    assert_eq!((back.phrase, back.host.url), (None, Some(url)));

    // Nothing that was written down has the secrets.
    let phrase = mac.client.sync_phrase().unwrap();
    for file in ["devices-host.json", "knode-cloud.log", "sync.json"] {
        let text = fs::read_to_string(mac.home.join(file)).unwrap();
        assert!(!text.contains(&phrase) && !text.contains("v1."), "{file}");
    }
}

#[test]
fn a_server_that_runs_already_is_used_and_left_alone() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mut mac = Computer::new(&dir, "mac", Some(program.clone()));
    let data = mac.home.join("Knode Cloud");
    // Below the ports the system gives out by itself, so nothing takes it before the server.
    let port = (30_000 + (std::process::id() % 5_000) as u16..)
        .find(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .unwrap();
    let url = format!("http://127.0.0.1:{port}");
    let run = |with_url: bool| {
        let mut server = std::process::Command::new(&program);
        server.env_clear().arg("--data").arg(&data);
        server.args(["serve", "--listen", &format!("127.0.0.1:{port}")]);
        if with_url {
            server.args(["--public-url", &url]);
        }
        let server = Apart(server.stdout(std::process::Stdio::null()).spawn().unwrap());
        until(|| data.join("running.json").exists(), |there| *there);
        server
    };
    let server = run(false);
    let host = mac.client.devices_host().unwrap();
    assert_eq!(host.readiness, HostReadiness::LocalOnly);
    drop(server);
    fs::remove_file(data.join("running.json")).unwrap();

    let server = run(true);
    let host = mac.client.devices_host().unwrap();
    assert!(host.running && !host.ready, "{host:?}");
    let started = mac.client.devices_host_start(Some("Ada")).unwrap();
    assert!(started.phrase.is_some() && started.host.ready);
    assert_eq!(started.host.url.as_ref(), Some(&url));
    assert!(!dir.join("serve.json").exists());
    let stop = mac.client.devices_host_stop();
    assert_eq!(kind(stop), "devices_host_external");
    mac.restart();
    assert!(mac.client.devices_host().unwrap().ready);
    mac.stop();
    assert!(listens(&url), "it is not ours to stop");
    drop(server);
}

#[test]
fn only_the_tailnet_and_only_the_address_the_devices_know() {
    use knode_service::tailscale::{BRIEF, plan_private, publish_private, unpublish_private};
    let (_dir, dir) = setup();
    let program = fake_tailscale(&dir);
    let place = plan_private(Some(&program), 4999).unwrap();
    assert_eq!(place.url, "https://mac.example.ts.net:8443");
    let publish = |url: &str| publish_private(&program, Some(url), 8443, 4999, BRIEF);
    let renamed = publish("https://old.example.ts.net:8443").unwrap_err();
    assert!(renamed.contains("old.example"), "{renamed}");
    let serve = dir.join("serve.json");
    assert!(!serve.exists());
    publish(&place.url).unwrap();
    publish(&place.url).unwrap();
    assert_eq!(plan_private(Some(&program), 4999).unwrap(), place);
    // What serves something else is left alone.
    assert_eq!(
        plan_private(Some(&program), 5000).unwrap().https_port,
        10000
    );
    unpublish_private(&program, 5000, BRIEF).unwrap();
    assert!(serve.exists());
    unpublish_private(&program, 4999, BRIEF).unwrap();
    assert!(!serve.exists());
    // Someone turned Funnel on there.
    fs::write(
        &serve,
        r#"{"AllowFunnel":{"mac.example.ts.net:8443":true}}"#,
    )
    .unwrap();
    let open = publish(&place.url).unwrap_err();
    assert!(open.contains("whole internet"), "{open}");
    let calls = fs::read_to_string(dir.join("calls.log")).unwrap();
    assert_eq!(calls.matches("--bg").count(), 1);
}

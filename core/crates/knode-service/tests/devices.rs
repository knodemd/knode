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
if [ -f "$here/slow" ]; then sleep "$(cat "$here/slow")"; fi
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
            check_every: Duration::from_millis(200),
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

    /// Gives the server here a port that no other test looks for, as it is stopped for a while.
    fn with_own_port(self) -> Computer {
        let port = free_port();
        let file = serde_json::json!({
            "version": 1, "on": false, "url": format!("http://127.0.0.1:{port}"), "port": port,
            "https_port": 8443, "data": data_of(&self), "external": false,
        });
        fs::write(self.home.join("devices-host.json"), file.to_string()).unwrap();
        self
    }

    /// Starts the server here, for Ada. Other tests look for a free port at the same moment.
    fn start_host(&self) -> knode_service::DevicesHostStarted {
        until(
            || self.client.devices_host_start(Some("Ada")),
            |started| match started {
                Err(Error::Rpc(e)) => !e.message.contains("Address already in use"),
                _ => true,
            },
        )
        .unwrap()
    }

    fn joined(&self, id: &str) -> Connecting {
        until(
            || self.client.devices_connecting(id).unwrap(),
            |now| now.connected || now.state == ConnectingState::Failed,
        )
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

    let started = mac.start_host();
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
    // Nothing changes on the laptop before its person says yes too.
    let confirming = laptop.until(&asked.id, ConnectingState::Confirming);
    assert_eq!(confirming.person.as_deref(), Some("Ada"));
    let code = mac.client.sync_status().unwrap().code;
    assert_eq!(confirming.person_code, code);
    assert!(laptop.client.sync_status().unwrap().carriers.is_empty());
    laptop.client.devices_accept(&asked.id).unwrap();
    let twice = laptop.client.devices_accept(&asked.id);
    assert_eq!(kind(twice), "devices_not_confirming");
    let done = laptop.joined(&asked.id);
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

/// Where the server of a home keeps everything.
fn data_of(mac: &Computer) -> PathBuf {
    mac.home.join("Knode Cloud")
}

/// Below the ports the system gives out by itself, so nothing takes it before a server does.
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let base = 30_000 + (std::process::id() % 5_000) as u16;
    loop {
        let port = base + NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Runs a server as launchd does, and not Knode.
fn run_apart(program: &Path, data: &Path, port: u16, public_url: Option<&str>) -> Apart {
    let _ = fs::remove_file(data.join("running.json"));
    let mut server = std::process::Command::new(program);
    server.env_clear().arg("--data").arg(data);
    server.args(["serve", "--listen", &format!("127.0.0.1:{port}")]);
    if let Some(url) = public_url {
        server.args(["--public-url", url]);
    }
    let server = Apart(server.stdout(std::process::Stdio::null()).spawn().unwrap());
    until(|| data.join("running.json").exists(), |there| *there);
    server
}

/// The server of before devices were connected with a QR: it holds its folder, writes nothing down
/// and has no such address. It ends with the test.
struct Old {
    _lock: fs::File,
    over: Arc<std::sync::atomic::AtomicBool>,
}

impl Old {
    fn run(data: &Path, port: u16) -> Old {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        fs::create_dir_all(data).unwrap();
        let _ = fs::remove_file(data.join("running.json"));
        let settings =
            format!("listen = \"127.0.0.1:{port}\"\npublic_url = \"http://127.0.0.1:{port}\"\n");
        fs::write(data.join("knode-cloud.toml"), settings).unwrap();
        let lock = fs::File::create(data.join("server.lock")).unwrap();
        // SAFETY: flock only reads the descriptor, which stays open for the call.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ended = over.clone();
        std::thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                if ended.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let mut asked = [0; 2048];
                let n = client.read(&mut asked).unwrap_or(0);
                let (status, body) = match asked[..n].starts_with(b"GET /healthz ") {
                    true => ("200 OK", "ok"),
                    false => (
                        "404 Not Found",
                        r#"{"error":{"code":"not_found","message":"no"}}"#,
                    ),
                };
                let length = body.len();
                let _ = write!(
                    client,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            }
        });
        Old { _lock: lock, over }
    }
}

impl Drop for Old {
    fn drop(&mut self) {
        self.over.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// What `tailscale serve` says once a person made a port of this computer reachable by hand.
fn served(port: u16, public: bool) -> String {
    format!(
        r#"{{"TCP":{{"8443":{{"HTTPS":true}}}},"Web":{{"mac.example.ts.net:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{port}"}}}}}}}},"AllowFunnel":{{"mac.example.ts.net:8443":{public}}}}}"#
    )
}

#[test]
fn a_server_that_runs_already_is_used_and_left_alone() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mut mac = Computer::new(&dir, "mac", Some(program.clone()));
    let (data, port) = (data_of(&mac), free_port());
    let url = format!("http://127.0.0.1:{port}");
    let server = run_apart(&program, &data, port, None);
    let host = mac.client.devices_host().unwrap();
    assert_eq!(host.readiness, HostReadiness::LocalOnly);
    drop(server);

    let server = run_apart(&program, &data, port, Some(&url));
    let host = mac.client.devices_host().unwrap();
    assert!(host.running && !host.ready, "{host:?}");
    let started = mac.start_host();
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

    // Down, it is for whoever runs it to start. There is no settings file to tell.
    mac.restart();
    let host = mac.client.devices_host().unwrap();
    assert_eq!(host.readiness, HostReadiness::Stopped, "{host:?}");
    assert!(!host.ready && !host.running);
    let start = mac.client.devices_host_start(None);
    assert_eq!(kind(start), "devices_stopped");
    assert!(!listens(&url));
}

#[test]
fn a_server_that_moves_to_another_program_keeps_its_address() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mut mac = Computer::new(&dir, "mac", Some(program.clone()));
    let host = mac.start_host().host;
    let url = host.url.unwrap();
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    mac.stop();

    // The person gives the same folder and port to launchd, and serves it by hand.
    let server = run_apart(&program, &data_of(&mac), port, Some(&url));
    let serve = dir.join("serve.json");
    fs::write(&serve, served(port, false)).unwrap();
    fs::remove_file(dir.join("calls.log")).unwrap();
    mac.restart();
    let settings = || fs::read_to_string(mac.home.join("devices-host.json")).unwrap();
    until(settings, |text| text.contains(r#""external": true"#));
    let host = mac.client.devices_host().unwrap();
    assert!(host.ready && host.running, "{host:?}");
    assert!(mac.client.devices_host_start(None).unwrap().host.ready);
    let stop = mac.client.devices_host_stop();
    assert_eq!(kind(stop), "devices_host_external");
    mac.stop();
    knode_service::devices::take_away(&mac.home, &mac.options).unwrap();
    assert!(listens(&url) && serve.exists(), "neither is ours");
    let calls = fs::read_to_string(dir.join("calls.log")).unwrap_or_default();
    assert!(!calls.contains("off"), "{calls}");
    drop(server);
}

#[test]
fn an_address_is_only_taken_away_when_it_is_of_this_home() {
    let (_dir, dir) = setup();
    let (serve, home) = (dir.join("serve.json"), dir.join("home"));
    fs::create_dir(&home).unwrap();
    let options = DevicesOptions {
        cloud: None,
        tailscale: Some(fake_tailscale(&dir)),
        local: true,
        check_every: Duration::from_secs(60),
    };
    let port = free_port();
    let take_away = |on: bool| {
        fs::write(&serve, served(port, false)).unwrap();
        let file = serde_json::json!({
            "version": 1, "on": on, "url": format!("http://127.0.0.1:{port}"), "port": port,
            "https_port": 8443, "data": home.join("Knode Cloud"), "external": false,
        });
        fs::write(home.join("devices-host.json"), file.to_string()).unwrap();
        knode_service::devices::take_away(&home, &options).unwrap();
        !serve.exists()
    };
    assert!(
        !take_away(false),
        "it was off: another home has the port now"
    );
    assert!(take_away(true));
    // The server of another home answers there.
    let other = Old::run(&dir.join("other"), port);
    assert!(!take_away(true));
    drop(other);
}

#[test]
fn a_server_from_before_the_qr_is_said_to_be_old() {
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", None);
    let port = free_port();
    let _old = Old::run(&data_of(&mac), port);
    let host = mac.client.devices_host().unwrap();
    assert_eq!(host.readiness, HostReadiness::ServerOld, "{host:?}");
    assert!(host.running && !host.ready && host.advice.is_some());
    let start = mac.client.devices_host_start(None);
    assert_eq!(kind(start), "devices_server_old");
    assert!(!mac.home.join("devices-host.json").exists());
    let calls = fs::read_to_string(dir.join("calls.log")).unwrap_or_default();
    assert!(!calls.contains("--bg") && !calls.contains("off"), "{calls}");
}

/// The one of a person who set it up by hand and syncs through it already.
#[test]
fn the_same_when_sync_uses_it_already() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", None);
    let (data, port) = (data_of(&mac), free_port());
    let url = format!("http://127.0.0.1:{port}");
    fs::write(dir.join("serve.json"), served(port, false)).unwrap();
    let carrier = knode_service::Carrier::Cloud { url: url.clone() };
    let look = || mac.client.devices_host().unwrap();
    {
        let _new = run_apart(&program, &data, port, Some(&url));
        mac.client.sync_set_up(&carrier, Some("Ada"), None).unwrap();
        let host = look();
        assert!(host.ready && host.running, "{host:?}");
        assert_eq!(host.kind, DevicesHostKind::Here);
        let stop = mac.client.devices_host_stop();
        assert_eq!(kind(stop), "devices_host_external");
    }
    {
        let _old = Old::run(&data, port);
        let host = look();
        assert_eq!(host.readiness, HostReadiness::ServerOld, "{host:?}");
        assert_eq!(host.kind, DevicesHostKind::Here);
        assert_eq!(host.url.as_ref(), Some(&url));
        assert!(host.running && !host.ready && host.carrier.is_some());
        let start = mac.client.devices_host_start(None);
        assert_eq!(kind(start), "devices_server_old");
    }
    let host = look();
    assert_eq!(host.readiness, HostReadiness::Stopped, "{host:?}");
    assert!(!mac.home.join("devices-host.json").exists());
    assert!(dir.join("serve.json").exists());
}

#[test]
fn an_address_that_someone_changes_is_put_right() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", Some(program));
    let host = mac.start_host().host;
    let port: u16 = host
        .url
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let serve = dir.join("serve.json");
    fs::remove_file(&serve).unwrap();
    until(|| serve.exists(), |there| *there);

    // Open to the whole internet: it is taken away, and it is said. The fake forgets that it was
    // open, so it comes back only for the tailnet.
    fs::write(dir.join("serve.new"), served(port, true)).unwrap();
    fs::rename(dir.join("serve.new"), &serve).unwrap();
    let said = until(|| mac.client.devices_host().unwrap(), |host| !host.ready);
    assert!(said.error.unwrap().contains("whole internet"));
    until(|| mac.client.devices_host().unwrap(), |host| host.ready);
    let now = fs::read_to_string(&serve).unwrap();
    assert!(
        !now.contains(r#":true}}"#) || !now.contains("AllowFunnel"),
        "{now}"
    );
}

#[test]
fn a_device_that_comes_back_keeps_its_spaces_and_what_it_wrote() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", Some(program));
    let work = mac.space("Work");
    mac.start_host();
    let laptop = Computer::new(&dir, "laptop", None);
    let connect = || {
        let offer = mac.client.devices_connect(&[&work], None).unwrap();
        let link = offer.link.clone().unwrap();
        let asked = laptop.client.devices_join(&link, None, None).unwrap();
        mac.until(&offer.id, ConnectingState::Asking);
        mac.client.devices_approve(&offer.id, None).unwrap();
        laptop.until(&asked.id, ConnectingState::Confirming);
        laptop.client.devices_accept(&asked.id).unwrap();
        let done = laptop.joined(&asked.id);
        assert_eq!(done.spaces[0].error, None);
        done.spaces[0].space.clone().unwrap()
    };
    let path = connect();
    let has = |of: &Computer, space: &Path, title: &str| {
        until(
            || of.client.recent(space, 10).unwrap(),
            |notes| notes.iter().any(|n| n.title == title),
        );
    };
    has(&laptop, &path, "Work plan");
    laptop.client.sync_stop().unwrap();
    let note = NewNode::note("On the train", "Written alone.");
    let ada = Provenance::person("Ada");
    laptop.client.create_node(&path, note, &ada).unwrap();

    assert_eq!(connect(), path);
    has(&mac, &work, "On the train");
    let spaces = fs::read_dir(laptop.home.join("spaces")).unwrap();
    assert_eq!(spaces.count(), 1);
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

/// Tailscale may take longer than the service waits for anything else. What it runs itself is never
/// taken for the server of someone else, which nothing would start again.
#[test]
fn a_slow_tailscale_never_makes_its_own_server_someone_elses() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mut mac = Computer::new(&dir, "mac", Some(program)).with_own_port();
    let url = mac.start_host().host.url;
    let is_ours = |mac: &Computer| {
        let file = fs::read_to_string(mac.home.join("devices-host.json")).unwrap();
        assert!(file.contains(r#""external": false"#), "{file}");
        assert!(mac.client.devices_host().unwrap().ours);
    };
    mac.stop();
    fs::write(dir.join("slow"), "9.7").unwrap();
    mac.restart();
    // Tailscale is asked from here on.
    until(|| mac.client.devices_host().unwrap(), |host| host.running);
    // Other requests go on meanwhile.
    let other = Client::connect(mac.service.as_ref().unwrap().socket_path()).unwrap();
    let started = std::thread::scope(|scope| {
        let start = scope.spawn(|| mac.client.devices_host_start(None).unwrap().host);
        while !start.is_finished() {
            let asked = Instant::now();
            other.devices_host().unwrap();
            other.sync_status().unwrap();
            assert!(asked.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(500));
        }
        start.join().unwrap()
    });
    assert!(started.ready && started.running, "{started:?}");
    // And it stays so once whatever was on its way is over.
    std::thread::sleep(Duration::from_secs(8));
    assert!(mac.client.devices_host().unwrap().running);
    is_ours(&mac);

    // Stopping waits for what Tailscale does, and then starting again does work.
    fs::write(dir.join("slow"), "3").unwrap();
    let stopped = mac.client.devices_host_stop().unwrap();
    assert!(!stopped.running, "{stopped:?}");
    let host = mac.client.devices_host_start(None).unwrap().host;
    assert!(host.ready && host.url == url, "{host:?}");
    is_ours(&mac);
    fs::remove_file(dir.join("slow")).unwrap();
}

/// Connects `there` with the QR of `mac`, and says where the space came.
fn come_in(mac: &Computer, there: &Computer, space: &Path) -> PathBuf {
    let offer = mac.client.devices_connect(&[space], None).unwrap();
    let link = offer.link.clone().unwrap();
    let asked = there.client.devices_join(&link, None, None).unwrap();
    mac.until(&offer.id, ConnectingState::Asking);
    mac.client.devices_approve(&offer.id, None).unwrap();
    let is_new = there.client.sync_status().unwrap().carriers.is_empty();
    if is_new {
        there.until(&asked.id, ConnectingState::Confirming);
        there.client.devices_accept(&asked.id).unwrap();
    }
    let done = there.joined(&asked.id);
    assert_eq!(done.spaces[0].error, None, "{done:?}");
    done.spaces[0].space.clone().unwrap()
}

fn has(of: &Computer, space: &Path, title: &str) {
    until(
        || of.client.recent(space, 10).unwrap(),
        |notes| notes.iter().any(|n| n.title == title),
    );
}

#[test]
fn after_stopping_everything_the_phrase_goes_on_with_the_same_account() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", Some(program)).with_own_port();
    let work = mac.space("Work");
    let phrase = mac.start_host().phrase.unwrap();
    let phone = Computer::new(&dir, "phone", None);
    let there = come_in(&mac, &phone, &work);
    has(&phone, &there, "Work plan");
    let account = phone.client.sync_status().unwrap().account.unwrap();

    let in_use = mac.client.devices_host_clear();
    assert_eq!(kind(in_use), "devices_host_in_use");
    mac.client.sync_stop().unwrap();
    mac.client.devices_host_stop().unwrap();
    let needed = mac.client.devices_host_start(Some("Ada"));
    assert_eq!(kind(needed), "devices_phrase_needed");
    let host = mac.client.devices_host().unwrap();
    assert!(
        !host.running && host.ours,
        "nothing starts for it: {host:?}"
    );
    assert!(!mac.client.sync_status().unwrap().phrase_kept);

    let other = knode_sync::keys::Person::generate().phrase().to_string();
    let wrong = mac.client.devices_host_start_with(&other);
    assert_eq!(kind(wrong), "sync_unknown_account");
    assert!(!mac.client.sync_status().unwrap().phrase_kept);
    let started = mac.client.devices_host_start_with(&phrase).unwrap();
    assert!(started.host.ready && started.phrase.is_none());
    let status = mac.client.sync_status().unwrap();
    assert_eq!(status.account.as_ref(), Some(&account));

    assert_eq!(come_in(&mac, &phone, &work), there);
    let now = phone.client.sync_status().unwrap().account;
    assert_eq!(now, Some(account));
    let ada = Provenance::person("Ada");
    let note = NewNode::note("After", "It goes on.");
    mac.client.create_node(&work, note, &ada).unwrap();
    has(&phone, &there, "After");
}

#[test]
fn whoever_lost_the_phrase_starts_again_and_keeps_the_notes() {
    let Some(program) = program() else { return };
    let (_dir, dir) = setup();
    let mac = Computer::new(&dir, "mac", Some(program.clone())).with_own_port();
    let work = mac.space("Work");
    let first = mac.start_host();
    mac.client.devices_connect(&[&work], None).unwrap();
    mac.client.sync_stop().unwrap();

    // Also while it runs.
    let host = mac.client.devices_host_clear().unwrap();
    assert!(!host.running && !data_of(&mac).exists(), "{host:?}");
    has(&mac, &work, "Work plan");
    let again = mac.client.devices_host_start(Some("Ada")).unwrap();
    assert!(again.phrase.is_some() && again.phrase != first.phrase);
    assert_eq!(again.host.url, first.host.url);
    let phone = Computer::new(&dir, "phone", None);
    let there = come_in(&mac, &phone, &work);
    has(&phone, &there, "Work plan");
    mac.client.sync_stop().unwrap();
    mac.client.devices_host_stop().unwrap();

    // What something else runs is not ours to empty.
    let url = first.host.url.unwrap();
    let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();
    let _server = run_apart(&program, &data_of(&mac), port, Some(&url));
    let needed = mac.client.devices_host_start(None);
    assert_eq!(kind(needed), "devices_phrase_needed");
    let clear = mac.client.devices_host_clear();
    assert_eq!(kind(clear), "devices_host_external");
    assert!(data_of(&mac).join("knode-cloud.db").exists());
}

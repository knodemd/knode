//! Knode Cloud on this computer: the server the person's devices meet at when they have none.
//!
//! The service runs the `knode-cloud` program, which listens on this computer only, and Tailscale
//! lets the devices of the person's tailnet reach it. Never the internet. It starts and stops with
//! the service. When something else runs one on the same folder, such as launchd, that one is used
//! and left alone.
//!
//! The devices sign the address of the server, so it is chosen once and kept in
//! [`DEVICES_HOST_FILE`]. What cannot have it back says so, and never takes another.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{DevicesOptions, HostReadiness, failure};
use crate::lock;
use crate::protocol::RpcError;
use crate::server::lock_ignoring_poison;
use crate::tailscale::{self, PrivatePlace, Readiness};

/// The file in the Knode home that says how Knode Cloud runs on this computer.
pub const DEVICES_HOST_FILE: &str = "devices-host.json";
/// What `knode-cloud` says, in the Knode home. It never has ids, names, keys or codes.
const LOG: &str = "knode-cloud.log";
/// The program.
const PROGRAM: &str = "knode-cloud";
/// The usual port of Knode Cloud, and how many are tried from there.
const PORTS: std::ops::Range<u16> = 4747..4797;

/// What to do about a server that something else ran.
pub(super) const STOPPED: &str = "Knode Cloud is set up on this computer and does not run: start it \
                                  as you did before, then try again.";

/// How long a server has to answer after it started.
const START: Duration = Duration::from_secs(20);
/// How long one that the last service left may take to end.
const LEFT_BEHIND: Duration = Duration::from_secs(10);
/// How long it has to end by itself.
const END: Duration = Duration::from_secs(8);
/// How often Tailscale is asked again when it could not be.
const AGAIN: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct HostFile {
    version: u32,
    /// Whether it runs with the service.
    pub on: bool,
    pub url: String,
    port: u16,
    https_port: u16,
    data: PathBuf,
    /// Whether something else runs it.
    external: bool,
}

/// How it is right now.
#[derive(Debug, Clone, Default)]
pub(super) struct Health {
    pub running: bool,
    /// Whether the other devices can reach it.
    pub published: bool,
    /// Whether the program that holds the folder is a child of this service.
    child: bool,
    pub error: Option<String>,
}

pub(super) struct Host {
    home: PathBuf,
    options: DevicesOptions,
    health: Arc<Mutex<Health>>,
    /// Ends the thread that keeps the server up. It answers when it is done.
    stop: Mutex<Option<Sender<Sender<()>>>>,
    /// Held while it starts or stops.
    changing: Mutex<()>,
}

/// A server of this computer that this service does not run, at an address sync uses.
pub(super) enum Apart {
    /// It answers at this port.
    Runs(u16),
    Stopped,
}

/// A server that runs on the folder, as it says itself.
struct Found {
    listen: SocketAddr,
    public_url: Option<String>,
}

/// What would be done to have a server here.
pub(super) enum Plan {
    /// It runs already, and something else keeps it up.
    Running(HostFile),
    /// It can be started so.
    Can(HostFile),
    Cannot(HostReadiness, String),
}

impl HostFile {
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Host {
    pub fn new(home: &Path, options: DevicesOptions) -> Host {
        Host {
            home: home.to_path_buf(),
            options,
            health: Arc::default(),
            stop: Mutex::default(),
            changing: Mutex::default(),
        }
    }

    /// Runs it again, if it ran when the service stopped.
    pub fn resume(&self) {
        let _changing = lock_ignoring_poison(&self.changing);
        match self.file() {
            Ok(Some(file)) if file.on && !file.external => self.keep_up(file),
            Ok(_) => {}
            Err(e) => lock_ignoring_poison(&self.health).error = Some(e.message),
        }
    }

    pub fn file(&self) -> Result<Option<HostFile>, RpcError> {
        read_file(&self.home).map_err(failure)
    }

    fn save(&self, file: &HostFile) -> Result<(), RpcError> {
        save_file(&self.home, file).map_err(failure)
    }

    pub fn health(&self) -> Health {
        let external = self.file().ok().flatten().filter(|f| f.on && f.external);
        match external {
            Some(file) => {
                let running = is_held(&file.data) && answers(file.port);
                Health {
                    running,
                    published: running,
                    child: false,
                    error: (!running).then(|| {
                        "the Knode Cloud of this computer does not run: start it again".to_owned()
                    }),
                }
            }
            None => lock_ignoring_poison(&self.health).clone(),
        }
    }

    /// The server that someone set up on this computer by hand, when `url` is its address.
    pub fn apart(&self, url: &str) -> Option<Apart> {
        let data = self.data();
        if is_held(&data) {
            let found = running(&data).filter(|found| found.public_url.as_deref() == Some(url));
            return found.map(|found| Apart::Runs(found.listen.port()));
        }
        let set_up = settings(&data).and_then(|found| found.public_url);
        (set_up.as_deref() == Some(url)).then_some(Apart::Stopped)
    }

    fn data(&self) -> PathBuf {
        // Another Knode home is another installation, with a server of its own.
        let usual = std::env::var_os(knode_config::KNODE_HOME_VAR).is_none_or(|v| v.is_empty())
            && crate::knode_home().is_ok_and(|home| home == self.home);
        let name = match cfg!(target_os = "macos") {
            true => "Knode Cloud",
            false => "knode-cloud",
        };
        match usual {
            true => self.home.with_file_name(name),
            false => self.home.join("Knode Cloud"),
        }
    }

    /// What would be done. Changes nothing.
    pub fn plan(&self) -> Result<Plan, RpcError> {
        let cannot = |readiness, advice: &str| Ok(Plan::Cannot(readiness, advice.to_owned()));
        let known = self.file()?;
        let data = known
            .as_ref()
            .map_or_else(|| self.data(), |f| f.data.clone());
        let ours = lock_ignoring_poison(&self.health).child;
        if !ours && is_held(&data) {
            let Some(found) = running(&data) else {
                return cannot(
                    HostReadiness::LocalOnly,
                    "Knode Cloud runs on this computer already, and does not say at which \
                     address: update it, or stop it and try again.",
                );
            };
            let Some(url) = found.public_url else {
                return cannot(
                    HostReadiness::LocalOnly,
                    "The Knode Cloud that runs on this computer is for this computer only: stop \
                     it and try again, or give it a public_url.",
                );
            };
            if known.as_ref().is_some_and(|known| known.url != url) {
                return cannot(
                    HostReadiness::LocalOnly,
                    "The Knode Cloud of this computer has another address than your devices know: \
                     give it back the one it had in its settings.",
                );
            }
            return Ok(Plan::Running(HostFile {
                version: 1,
                on: true,
                url,
                port: found.listen.port(),
                https_port: known.map_or(0, |f| f.https_port),
                data,
                external: true,
            }));
        }
        // What something else ran is for it to start: a copy of ours would take its folder.
        let set_up = || data.join("knode-cloud.toml").exists();
        if known.as_ref().map_or_else(set_up, |f| f.external) {
            return cannot(HostReadiness::Stopped, STOPPED);
        }
        if self.program().is_none() {
            return cannot(
                HostReadiness::NoProgram,
                "The knode-cloud program is not on this computer: install the Knode app, or \
                 Knode Cloud from https://github.com/knodemd/cloud.",
            );
        }
        if let Some(file) = known {
            return Ok(Plan::Can(HostFile { on: true, ..file }));
        }
        let Some(port) = PORTS
            .into_iter()
            .find(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, *port)).is_ok())
        else {
            return cannot(
                HostReadiness::NoFreePort,
                "The ports 4747 to 4796 of this computer are all taken: close what uses them and \
                 try again.",
            );
        };
        let place = match self.options.is_apart() {
            true => Ok(PrivatePlace {
                program: PathBuf::new(),
                url: String::new(),
                https_port: 0,
            }),
            false => tailscale::plan_private(self.options.tailscale.as_deref(), port),
        };
        match place {
            Ok(PrivatePlace {
                url, https_port, ..
            }) => {
                let url = match self.options.local {
                    true => format!("http://127.0.0.1:{port}"),
                    false => url,
                };
                Ok(Plan::Can(HostFile {
                    version: 1,
                    on: true,
                    url,
                    port,
                    https_port,
                    data,
                    external: false,
                }))
            }
            Err((readiness, advice)) => Ok(Plan::Cannot(
                match readiness {
                    Readiness::NotInstalled => HostReadiness::TailscaleMissing,
                    Readiness::TooOld => HostReadiness::TailscaleOld,
                    Readiness::NoCertificates => HostReadiness::NoCertificates,
                    Readiness::NoFreePort => HostReadiness::NoFreePort,
                    Readiness::NotRunning | Readiness::Ready => HostReadiness::TailscaleOff,
                },
                advice,
            )),
        }
    }

    /// Runs it and waits until the other devices can reach it.
    pub fn start(&self) -> Result<HostFile, RpcError> {
        let _changing = lock_ignoring_poison(&self.changing);
        // One that the service before this one left ends by itself in a moment.
        let known = self.file()?;
        if let Some(file) = known.as_ref().filter(|f| !f.external)
            && lock_ignoring_poison(&self.stop).is_none()
        {
            wait_for_the_last(&file.data);
        }
        let file = match self.plan()? {
            Plan::Running(file) => {
                self.save(&file)?;
                return Ok(file);
            }
            Plan::Cannot(readiness, advice) => {
                return Err(failure(advice).with_kind(&format!("devices_{}", readiness.as_str())));
            }
            Plan::Can(file) => file,
        };
        // Before anything is reachable, so that it can always be taken away.
        self.save(&file)?;
        let health = lock_ignoring_poison(&self.health).clone();
        if !(health.running && health.published) {
            // Again from the start, rather than after the wait of the last try.
            self.end();
            self.keep_up(file.clone());
        }
        let end = Instant::now() + START + tailscale::PATIENT;
        loop {
            let health = self.health();
            if health.running && health.published {
                // Something else may have started one meanwhile.
                return Ok(self.file()?.unwrap_or(file));
            }
            if health.error.is_some() || Instant::now() > end {
                if known.is_none() {
                    // Nothing depends on it yet: another try may choose another port.
                    self.end();
                    let _ = std::fs::remove_file(self.home.join(DEVICES_HOST_FILE));
                }
                let why = health.error;
                let why = why.unwrap_or_else(|| "Knode Cloud takes too long to start".into());
                return Err(failure(why).with_kind("devices_host_failed"));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Takes its address away and stops it, also the next time the service starts. What it holds
    /// stays, and starting it again gives it the same address.
    pub fn stop(&self) -> Result<(), RpcError> {
        let _changing = lock_ignoring_poison(&self.changing);
        let Some(file) = self.file()?.filter(|f| f.on) else {
            return Ok(());
        };
        if !file.external {
            self.end();
            wait_for_the_last(&file.data);
        }
        if file.external || is_held(&file.data) {
            return Err(not_ours());
        }
        // Only said once Tailscale says it too.
        take_away_port(&self.options, &file).map_err(failure)?;
        self.save(&HostFile { on: false, ..file })?;
        *lock_ignoring_poison(&self.health) = Health::default();
        Ok(())
    }

    /// Ends the thread with the server and its address, until the service starts again.
    pub fn end(&self) {
        let Some(stop) = lock_ignoring_poison(&self.stop).take() else {
            return;
        };
        let (done, wait) = channel();
        if stop.send(done).is_ok() {
            let _ = wait.recv_timeout(END + tailscale::BRIEF * 3);
        }
    }

    /// An invitation to the server, which only whoever runs it can make.
    pub fn invite(&self, file: &HostFile) -> Result<String, RpcError> {
        let program = self
            .program()
            .ok_or_else(|| failure("the knode-cloud program is not on this computer"))?;
        let made = Command::new(program)
            .arg("--data")
            .arg(&file.data)
            .args(["invite", "--days", "1"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| failure(format!("knode-cloud: {e}")))?;
        let code = String::from_utf8_lossy(&made.stdout).trim().to_owned();
        match made.status.success() && !code.is_empty() {
            true => Ok(code),
            false => Err(failure("Knode Cloud could not make an invitation")),
        }
    }

    fn program(&self) -> Option<PathBuf> {
        find_program(self.options.cloud.as_deref())
    }

    fn keep_up(&self, file: HostFile) {
        *lock_ignoring_poison(&self.health) = Health::default();
        let (stop, asked) = channel();
        let keeper = Keeper {
            home: self.home.clone(),
            file,
            program: self.program(),
            log: self.home.join(LOG),
            options: self.options.clone(),
            health: self.health.clone(),
        };
        let started = thread::Builder::new()
            .name("knode-cloud".into())
            .spawn(move || keeper.run(&asked));
        match started {
            Ok(_) => *lock_ignoring_poison(&self.stop) = Some(stop),
            Err(e) => lock_ignoring_poison(&self.health).error = Some(e.to_string()),
        }
    }
}

fn read_file(home: &Path) -> Result<Option<HostFile>, String> {
    let path = home.join(DEVICES_HOST_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("{} cannot be read: {e}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} cannot be read: {e}", path.display())),
    }
}

fn save_file(home: &Path, file: &HostFile) -> Result<(), String> {
    let write = || {
        let path = home.join(DEVICES_HOST_FILE);
        let new = path.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(file)?)?;
        std::fs::rename(&new, &path)
    };
    write().map_err(|e: io::Error| format!("{DEVICES_HOST_FILE}: {e}"))
}

pub(super) fn not_ours() -> RpcError {
    failure("something else runs the Knode Cloud of this computer: stop it there")
        .with_kind("devices_host_external")
}

/// Takes the address of Knode Cloud away from the tailnet, for when the service was killed and
/// could not. Fine when there is none.
pub fn take_away(home: &Path, options: &DevicesOptions) -> Result<(), String> {
    match read_file(home)? {
        Some(file) if file.on && !file.external => {
            wait_for_the_last(&file.data);
            take_away_port(options, &file)
        }
        _ => Ok(()),
    }
}

/// Only once the server of this home has ended.
fn take_away_port(options: &DevicesOptions, file: &HostFile) -> Result<(), String> {
    // A server that answers there now is another one, of launchd or of another Knode home, and
    // the address leads to it.
    if options.is_apart() || is_held(&file.data) || answers(file.port) {
        return Ok(());
    }
    match tailscale::find(options.tailscale.as_deref()) {
        Some(program) => tailscale::unpublish_private(&program, file.port, tailscale::PATIENT),
        // Then nothing is reachable through it.
        None => Ok(()),
    }
}

/// Finds `knode-cloud`: `given`, next to this program, in the app, or on `PATH`.
fn find_program(given: Option<&Path>) -> Option<PathBuf> {
    if let Some(given) = given {
        return given.is_file().then(|| given.to_path_buf());
    }
    let mut folders = Vec::new();
    for exe in std::env::current_exe().into_iter().flat_map(|exe| {
        let real = std::fs::canonicalize(&exe).ok();
        [Some(exe), real].into_iter().flatten()
    }) {
        let Some(folder) = exe.parent() else { continue };
        folders.push(folder.to_path_buf());
        // Knode.app/Contents/MacOS and its like.
        if let Some(contents) = folder.parent().filter(|c| c.ends_with("Contents")) {
            folders.push(contents.join("Helpers"));
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    folders.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    // The service may run from a `knode` of Homebrew while the app that carries it is installed.
    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        folders.extend(
            [Some(PathBuf::from("/")), home]
                .into_iter()
                .flatten()
                .map(|root| root.join("Applications/Knode.app/Contents/Helpers")),
        );
    }
    let mut files = folders.into_iter().map(|folder| folder.join(PROGRAM));
    files.find(|file| file.is_file())
}

/// What Knode Cloud answers on a port of this computer: the status.
fn status(port: u16, path: &str) -> Option<u16> {
    let ask = || -> io::Result<Vec<u8>> {
        let brief = Duration::from_secs(2);
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut server = TcpStream::connect_timeout(&to, brief)?;
        server.set_read_timeout(Some(brief))?;
        server.set_write_timeout(Some(brief))?;
        let host = format!("127.0.0.1:{port}");
        // In one piece: some read no further than the first.
        let ask = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        server.write_all(ask.as_bytes())?;
        let mut said = Vec::new();
        let _ = server.take(4096).read_to_end(&mut said);
        Ok(said)
    };
    let said = ask().ok()?;
    let said = said.strip_prefix(b"HTTP/1.1 ")?.get(..3)?;
    std::str::from_utf8(said).ok()?.parse().ok()
}

fn answers(port: u16) -> bool {
    status(port, "/healthz") == Some(200)
}

/// Whether the server of a port is from before devices were connected through it.
pub(super) fn is_old(port: u16) -> bool {
    status(port, "/v1/pairings") == Some(404)
}

/// Whether a server uses the folder.
fn is_held(data: &Path) -> bool {
    lock::is_held(&data.join("server.lock"))
}

#[derive(Deserialize)]
struct Running {
    listen: SocketAddr,
    public_url: Option<String>,
    #[serde(default)]
    pid: Option<u32>,
}

/// What the server that holds the folder wrote down, unless it is what a dead one left.
fn said(data: &Path) -> Option<Running> {
    let bytes = std::fs::read(data.join("running.json")).ok()?;
    let said: Running = serde_json::from_slice(&bytes).ok()?;
    let is_alive = |pid: u32| {
        // SAFETY: signal 0 only asks whether the process is there.
        let asked = unsafe { libc::kill(pid as libc::pid_t, 0) };
        asked == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    };
    said.pid.is_none_or(is_alive).then_some(said)
}

fn plain(url: &str) -> String {
    url.trim_end_matches('/').to_lowercase()
}

/// What the settings of a server say, for one that writes nothing down.
fn settings(data: &Path) -> Option<Found> {
    let settings = std::fs::read_to_string(data.join("knode-cloud.toml")).ok()?;
    // Only before the first table, where these two are.
    let value = |key: &str| {
        let mut lines = settings.lines().take_while(|l| !l.trim().starts_with('['));
        let line = lines.find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim())
        })?;
        let quote = line.chars().next().filter(|c| ['"', '\''].contains(c))?;
        Some(line[1..].split(quote).next()?.to_owned())
    };
    Some(Found {
        listen: match value("listen") {
            Some(listen) => listen.parse().ok()?,
            None => SocketAddr::from((Ipv4Addr::LOCALHOST, PORTS.start)),
        },
        public_url: value("public_url").map(|url| plain(&url)),
    })
}

/// The server that holds the folder, once it answers.
fn running(data: &Path) -> Option<Found> {
    let found = match said(data) {
        Some(said) => Found {
            listen: said.listen,
            public_url: said.public_url.map(|url| plain(&url)),
        },
        None => settings(data)?,
    };
    answers(found.listen.port()).then_some(found)
}

fn wait_for_the_last(data: &Path) {
    let end = Instant::now() + LEFT_BEHIND;
    while is_held(data) && Instant::now() < end {
        thread::sleep(Duration::from_millis(100));
    }
}

/// Keeps one server up and reachable, on a thread of its own.
struct Keeper {
    home: PathBuf,
    file: HostFile,
    program: Option<PathBuf>,
    log: PathBuf,
    options: DevicesOptions,
    health: Arc<Mutex<Health>>,
}

/// Why the thread of a server ends.
enum Over {
    Asked(Option<Sender<()>>),
    /// Something else keeps it up from now on.
    Adopted,
}

impl Keeper {
    fn say(&self, change: impl FnOnce(&mut Health)) {
        change(&mut lock_ignoring_poison(&self.health));
    }

    fn run(&self, asked: &Receiver<Sender<()>>) {
        let mut failures = 0u32;
        let done = loop {
            match self.once(asked) {
                Ok(Over::Asked(done)) => break done,
                Ok(Over::Adopted) => break None,
                Err(why) => self.say(|h| {
                    *h = Health {
                        error: Some(why),
                        ..Health::default()
                    }
                }),
            }
            failures += 1;
            let wait = Duration::from_secs(1 << failures.min(6));
            match asked.recv_timeout(wait) {
                Ok(done) => break Some(done),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        self.say(|h| *h = Health::default());
        if let Some(done) = done {
            let _ = done.send(());
        }
    }

    /// The folder belongs to a server that something else started, such as launchd: from now on it
    /// is used and left alone, with its address.
    fn adopt(&self) -> Result<Over, String> {
        let found = running(&self.file.data)
            .filter(|found| found.public_url.as_deref() == Some(self.file.url.as_str()));
        let found = found.ok_or(
            "something else runs a Knode Cloud on this computer, and not at the address your \
             devices know: give it that address, or stop it",
        )?;
        let file = HostFile {
            external: true,
            port: found.listen.port(),
            ..self.file.clone()
        };
        save_file(&self.home, &file)?;
        Ok(Over::Adopted)
    }

    /// Whether the server that answers is the child, and not one that something else started at
    /// the same port.
    fn is_ours(&self, server: &Server) -> bool {
        said(&self.file.data).is_some_and(|said| said.pid == Some(server.0.id()))
            && answers(self.file.port)
    }

    /// Runs the server until someone asks to stop it, or it ends by itself, which is an error.
    /// Nothing is published, nor taken away, before the child is the one that answers.
    fn once(&self, asked: &Receiver<Sender<()>>) -> Result<Over, String> {
        wait_for_the_last(&self.file.data);
        if is_held(&self.file.data) {
            return self.adopt();
        }
        let mut server = self.spawn()?;
        self.say(|h| h.child = true);
        let started = Instant::now();
        let (mut running, mut next) = (false, Instant::now());
        let done = loop {
            let wait = match running {
                true => Duration::from_millis(500),
                false => Duration::from_millis(50),
            };
            match asked.recv_timeout(wait) {
                Ok(done) => break Some(done),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if server.0.try_wait().is_ok_and(|ended| ended.is_some()) {
                self.say(|h| h.child = false);
                if is_held(&self.file.data) {
                    return self.adopt();
                }
                if running {
                    self.say_if_wrong(take_away_port(&self.options, &self.file));
                }
                return Err(self.last_words());
            }
            if !running {
                running = self.is_ours(&server);
                if !running && started.elapsed() > START {
                    return Err("Knode Cloud does not answer".into());
                }
                self.say(|h| h.running = running);
            }
            // Again from time to time: anyone can change what Tailscale serves.
            if running && Instant::now() >= next {
                let result = self.publish();
                let published = result.is_ok();
                self.say(|h| {
                    h.published = published;
                    h.error = result.err();
                });
                next = Instant::now()
                    + match published {
                        true => self.options.check_every,
                        false => AGAIN.min(self.options.check_every),
                    };
            }
        };
        // First the address, so that it never leads to whatever comes to the port next.
        if running {
            self.unpublish();
        }
        server.end();
        self.say(|h| h.child = false);
        Ok(Over::Asked(done))
    }

    fn publish(&self) -> Result<(), String> {
        if self.options.is_apart() {
            return Ok(());
        }
        let program = tailscale::find(self.options.tailscale.as_deref())
            .ok_or("Tailscale is not on this computer any more")?;
        let HostFile {
            url,
            port,
            https_port,
            ..
        } = &self.file;
        let url = (!self.options.local).then_some(url.as_str());
        tailscale::publish_private(&program, url, *https_port, *port, tailscale::PATIENT)
    }

    fn unpublish(&self) {
        if self.options.is_apart() {
            return;
        }
        if let Some(program) = tailscale::find(self.options.tailscale.as_deref()) {
            let port = self.file.port;
            let done = tailscale::unpublish_private(&program, port, tailscale::BRIEF);
            self.say_if_wrong(done);
        }
    }

    fn say_if_wrong(&self, done: Result<(), String>) {
        if let Err(e) = done {
            eprintln!("Knode Service: {e}");
        }
    }

    fn spawn(&self) -> Result<Server, String> {
        let program = self.program.as_ref().filter(|p| p.is_file());
        let program = program.ok_or("the knode-cloud program is not on this computer any more")?;
        let log = std::fs::File::create(&self.log).map_err(|e| e.to_string())?;
        let copy = log.try_clone().map_err(|e| e.to_string())?;
        // What is set for another server in the environment is not for this one.
        let vars = std::env::vars_os()
            .filter(|(name, _)| !name.to_string_lossy().starts_with("KNODE_CLOUD_"));
        Command::new(program)
            .env_clear()
            .envs(vars)
            // Only people of the person's own come in, and Tailscale says who asks.
            .env("KNODE_CLOUD_REGISTRATION", "invite")
            .env("KNODE_CLOUD_BEHIND_PROXY", "true")
            .arg("--data")
            .arg(&self.file.data)
            .args(["serve", "--until-stdin-closes", "--listen"])
            .arg(format!("127.0.0.1:{}", self.file.port))
            .args(["--public-url", &self.file.url])
            .stdin(Stdio::piped())
            .stdout(log)
            .stderr(copy)
            .spawn()
            .map(Server)
            .map_err(|e| format!("cannot run {}: {e}", program.display()))
    }

    /// Why the server ended, as it said.
    fn last_words(&self) -> String {
        let said = std::fs::read_to_string(&self.log).unwrap_or_default();
        let last = said.lines().rfind(|line| !line.trim().is_empty());
        let last = last.map(|l| l.trim_start_matches("knode-cloud: ").chars().take(300));
        match last.map(|l| l.collect::<String>()) {
            Some(last) => format!("Knode Cloud stopped: {last}"),
            None => "Knode Cloud stopped".into(),
        }
    }
}

/// The program that runs. It ends with whoever holds this, and by itself if that one is killed.
struct Server(Child);

impl Server {
    fn end(&mut self) {
        drop(self.0.stdin.take());
        let end = Instant::now() + END;
        while Instant::now() < end {
            if !matches!(self.0.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_says_nothing_is_found_by_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                let _ = client.read(&mut [0; 1024]);
                let _ = client.write_all(b"HTTP/1.1 200 OK\r\n\r\nok");
            }
        });
        let settings = format!(
            "# public_url = \"https://no.example\"\nlisten = '127.0.0.1:{port}'\n\
             public_url = \"https://Mac.example.ts.net/\" # mine\n[limits]\nlisten = 'x'\n"
        );
        std::fs::write(dir.path().join("knode-cloud.toml"), settings).unwrap();
        let found = running(dir.path()).unwrap();
        assert_eq!(found.listen.port(), port);
        assert_eq!(found.public_url.unwrap(), "https://mac.example.ts.net");
    }

    #[test]
    fn a_program_that_is_named_and_not_there_is_not_looked_for_elsewhere() {
        assert_eq!(find_program(Some(Path::new("/nowhere/knode-cloud"))), None);
    }
}

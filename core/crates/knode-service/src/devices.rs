//! The devices of a person: connecting one with a QR, seeing them all in one place, and the
//! server they meet at when the person has none.
//!
//! Sync does the work ([`crate::sync`]); this is what a person sees of it. The QR and the secret
//! of the person never go to the log, to a file or to an error.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use knode_format::Space;
use knode_sync::keys::{Person, account_code};
use knode_sync::pairing::{Approved, Asking, Join, Offer, PairingError, PairingLink, Standing};
use knode_sync::{HttpTransport, SyncError};
use serde::{Deserialize, Serialize};

use crate::protocol::{RpcError, codes};
use crate::server::lock_ignoring_poison;
use crate::sync::{Carrier, SyncRuntime};

mod host;

use host::{Apart, Host, HostFile, Plan};
pub use host::{DEVICES_HOST_FILE, take_away};

/// How long one request waits for the other device.
const WAIT: Duration = Duration::from_secs(20);
/// How often it is looked whether a second device asked, while the person decides.
const LOOK: Duration = Duration::from_secs(3);
/// How long a server that does not answer is left alone.
const PAUSE: Duration = Duration::from_secs(2);
/// How long the first request to a new address may take: Tailscale asks for its certificate then.
const FIRST: Duration = Duration::from_secs(120);
/// How long a server that did not say of which version it is, is not asked again.
const SILENT: Duration = Duration::from_secs(30);
/// How long the device that joins waits for its person to say yes, in seconds.
const CONFIRM: i64 = 10 * 60;
/// How many are told about after they ended.
const KEPT: usize = 8;

/// How Knode Service runs a server for the devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicesOptions {
    /// The `knode-cloud` program, or `None` to look for it. `KNODE_CLOUD_BIN`.
    pub cloud: Option<PathBuf>,
    /// The `tailscale` program, or `None` to look for it. `KNODE_TAILSCALE`.
    pub tailscale: Option<PathBuf>,
    /// For tests: the address is one of this computer, with `http`, and Tailscale is only asked
    /// when `tailscale` says which. `KNODE_CLOUD_LOCAL=1`.
    pub local: bool,
    /// How often it is looked whether Tailscale still leads to the server, and nobody else does.
    pub check_every: Duration,
}

impl Default for DevicesOptions {
    fn default() -> Self {
        let file = |name| std::env::var_os(name).filter(|v| !v.is_empty());
        DevicesOptions {
            cloud: file("KNODE_CLOUD_BIN").map(PathBuf::from),
            tailscale: file(crate::tailscale::TAILSCALE_VAR).map(PathBuf::from),
            local: file("KNODE_CLOUD_LOCAL").is_some_and(|v| v == "1"),
            check_every: Duration::from_secs(60),
        }
    }
}

impl DevicesOptions {
    /// Whether the real Tailscale of this computer must be left alone.
    fn is_apart(&self) -> bool {
        self.local && self.tailscale.is_none()
    }
}

/// Where the devices meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicesHostKind {
    /// A server that sync uses already.
    Server,
    /// Knode Cloud on this computer.
    Here,
}

/// Whether this computer can be where the devices meet, or what is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostReadiness {
    /// It can, or does.
    Ready,
    /// Tailscale is not on this computer.
    TailscaleMissing,
    /// It is, but it is signed out or off.
    TailscaleOff,
    /// It is too old.
    TailscaleOld,
    /// The tailnet gives no `https` certificates, as with Headscale.
    NoCertificates,
    /// The `knode-cloud` program is not on this computer.
    NoProgram,
    /// Every port that could be used is taken.
    NoFreePort,
    /// Someone set Knode Cloud up here by hand, and it does not run.
    Stopped,
    /// Knode Cloud runs here, with an address only this computer reaches or another than before.
    LocalOnly,
    /// The server that is used, here or elsewhere, is of a version that cannot connect devices.
    ServerOld,
}

impl HostReadiness {
    fn as_str(self) -> &'static str {
        match self {
            HostReadiness::Ready => "ready",
            HostReadiness::TailscaleMissing => "tailscale_missing",
            HostReadiness::TailscaleOff => "tailscale_off",
            HostReadiness::TailscaleOld => "tailscale_old",
            HostReadiness::NoCertificates => "no_certificates",
            HostReadiness::NoProgram => "no_program",
            HostReadiness::NoFreePort => "no_free_port",
            HostReadiness::Stopped => "stopped",
            HostReadiness::LocalOnly => "local_only",
            HostReadiness::ServerOld => "server_old",
        }
    }
}

/// Where the devices of the person meet, or would: the answer of `devices.host`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicesHost {
    /// A server that is set up, or this computer.
    pub kind: DevicesHostKind,
    /// Whether a device can be connected now. If not, and `readiness` is `ready`,
    /// `devices.host_start` makes it so.
    pub ready: bool,
    /// Whether `devices.host_start` can work, or what is missing.
    pub readiness: HostReadiness,
    /// What to do about it, in one or two sentences for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
    /// The address the devices use, or would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The id of the carrier of sync, once it is set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carrier: Option<String>,
    /// Whether Knode Cloud runs on this computer and is where they meet.
    #[serde(default)]
    pub running: bool,
    /// Whether the one on this computer is run by Knode and not by something else, so that
    /// `devices.host_clear` can empty it.
    #[serde(default)]
    pub ours: bool,
    /// What is wrong with the one on this computer now. It is tried again by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The answer of `devices.host_start`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevicesHostStarted {
    /// The recovery phrase, when this set sync up for the first time, as
    /// [`SyncSetUp::phrase`](crate::SyncSetUp::phrase).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phrase: Option<String>,
    /// How it is now.
    pub host: DevicesHost,
}

impl fmt::Debug for DevicesHostStarted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DevicesHostStarted")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// How connecting a device goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectingState {
    /// Nobody scanned the QR yet.
    Waiting,
    /// Both devices show `number`: the person compares them, and approves on the one with the QR.
    Asking,
    /// Joining: the other device said yes, and nothing changed here yet. The person says whether
    /// these are their notes, by `person` and `person_code`: `devices.accept` or `devices.refuse`.
    Confirming,
    /// The person said yes. `connected` says when the other device has what it needs.
    Approved,
    /// The person said no, or closed it.
    Refused,
    /// Nobody finished in time.
    Expired,
    /// Something went wrong: `error` says what.
    Failed,
}

/// A space that comes to a device that joined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComingSpace {
    /// The id every device knows it by.
    pub id: String,
    /// Where it is on this device, once it is there. Its content goes on coming, as `sync.status`
    /// says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<PathBuf>,
    /// Why it could not come. `sync.bring` tries again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A device that is being connected, from either side: the answer of `devices.connect`,
/// `devices.join`, `devices.connecting`, `devices.approve` and `devices.refuse`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connecting {
    /// What names it here.
    pub id: String,
    /// How it goes.
    pub state: ConnectingState,
    /// When it is over, in seconds since 1970.
    pub expires_at: i64,
    /// The text of the QR, only in the answer of `devices.connect`. Whoever has it can ask to come
    /// in: show it and keep it nowhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// With the QR: what the device that asks calls itself. Joining: the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Six digits, the same on both devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// Joining: the name of whose notes come here, as they call themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// Joining: the code of their account, the same that `sync.status` says on their devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person_code: Option<String>,
    /// Whether everything is done: the other device has the answer or, joining, this one is set up
    /// and each space came or says why not.
    #[serde(default)]
    pub connected: bool,
    /// Why it failed, for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The short code of `error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    /// Joining: the spaces that come.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<ComingSpace>,
}

impl fmt::Debug for Connecting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connecting")
            .field("id", &self.id)
            .field("state", &self.state)
            .field("connected", &self.connected)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// The same device as one server knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceOnServer {
    /// The id of the carrier.
    pub carrier: String,
    /// The id of the device there.
    pub id: String,
}

/// A device of the person: an item of `devices.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonDevice {
    /// What names it in `devices.remove` and `devices.rename`.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Whether it is this one.
    #[serde(default)]
    pub current: bool,
    /// When it was connected, in seconds since 1970.
    pub created_at: i64,
    /// When a server heard from it last.
    pub last_seen_at: i64,
    /// Where it is signed in. A device has another id on each server, so only this one is known to
    /// be the same on several; another one may be more than one item.
    pub servers: Vec<DeviceOnServer>,
}

/// A server that could not say which devices it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SilentServer {
    /// The id of the carrier.
    pub carrier: String,
    /// Its address.
    pub url: String,
    /// Why, for a person.
    pub error: String,
}

/// The answer of `devices.list`, `devices.remove` and `devices.rename`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonDevices {
    /// This one first, and then the last seen first.
    pub devices: Vec<PersonDevice>,
    /// The servers whose devices are missing here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub silent: Vec<SilentServer>,
}

fn failure(message: impl Into<String>) -> RpcError {
    RpcError::new(codes::SYNC, message).with_kind("devices")
}

impl From<PairingError> for RpcError {
    fn from(e: PairingError) -> Self {
        let kind = format!("devices_{}", e.code());
        failure(e.to_string()).with_kind(&kind)
    }
}

/// One that is being connected.
struct Session {
    now: Mutex<Connecting>,
    /// The side with the QR.
    offer: Option<Offer>,
    /// Who asks, until the person decides.
    asking: Mutex<Option<Asking>>,
    /// What goes with the answer: the name of the person and the spaces.
    gives: (String, Vec<String>),
    over: AtomicBool,
}

impl Session {
    fn new(expires_at: i64, offer: Option<Offer>, gives: (String, Vec<String>)) -> Session {
        Session {
            now: Mutex::new(Connecting {
                id: ulid::Ulid::generate().to_string(),
                state: ConnectingState::Waiting,
                expires_at,
                link: None,
                name: None,
                number: None,
                person: None,
                person_code: None,
                connected: false,
                error: None,
                error_kind: None,
                spaces: Vec::new(),
            }),
            offer,
            asking: Mutex::default(),
            gives,
            over: AtomicBool::new(false),
        }
    }

    fn look(&self) -> Connecting {
        lock_ignoring_poison(&self.now).clone()
    }

    fn change(&self, change: impl FnOnce(&mut Connecting)) {
        change(&mut lock_ignoring_poison(&self.now));
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::Acquire)
    }

    fn end(&self, state: ConnectingState, error: Option<RpcError>) {
        // What the person decided stays, whatever the server says after.
        if self.over.swap(true, Ordering::AcqRel) {
            return;
        }
        *lock_ignoring_poison(&self.asking) = None;
        self.change(|now| {
            now.state = state;
            now.error_kind = error.as_ref().and_then(|e| e.kind().map(str::to_owned));
            now.error = error.map(|e| e.message);
        });
    }

    /// Says no, unless the person said yes before.
    fn refuse(&self) {
        {
            // Waits for an answer that is being sent.
            let mut asking = lock_ignoring_poison(&self.asking);
            if self.is_over() || self.look().state == ConnectingState::Approved {
                return;
            }
            // A yes whose reply was lost: what the other device took cannot be taken back.
            if let (Some(offer), Some(who)) = (&self.offer, asking.as_ref())
                && offer.was_answered()
                && offer.still_asking(who) == Ok(Standing::Approved)
                && offer.taken(Duration::ZERO) == Ok(true)
            {
                *asking = None;
                self.change(|now| now.state = ConnectingState::Approved);
                return;
            }
            *asking = None;
        }
        self.end(ConnectingState::Refused, None);
        if let Some(offer) = &self.offer {
            // It ends by itself if the server is away.
            let _ = offer.close();
        }
    }

    fn fail(&self, e: PairingError) {
        match e {
            PairingError::Expired => self.end(ConnectingState::Expired, None),
            PairingError::Refused => self.end(ConnectingState::Refused, None),
            e => self.end(ConnectingState::Failed, Some(e.into())),
        }
    }

    /// Whether to try again after an error: the server may be away for a moment.
    fn may_pass(&self, e: &PairingError) -> bool {
        let passes = matches!(e.code(), "unreachable" | "wait");
        passes && now_seconds() < self.look().expires_at
    }

    /// The thread of the side with the QR.
    fn host(&self) {
        let Some(offer) = &self.offer else { return };
        while !self.is_over() {
            if now_seconds() >= self.look().expires_at {
                self.fail(PairingError::Expired);
                break;
            }
            let state = self.look().state;
            let done = match state {
                ConnectingState::Waiting => offer.wait(WAIT).map(|asking| {
                    if let Some(asking) = asking {
                        let shown = asking.clone();
                        *lock_ignoring_poison(&self.asking) = Some(asking);
                        self.change(|now| {
                            now.state = ConnectingState::Asking;
                            now.name = Some(shown.name);
                            now.number = Some(shown.number);
                        });
                    }
                }),
                ConnectingState::Asking => {
                    thread::sleep(LOOK);
                    // Held, so that no answer is sent while it is looked at.
                    let mut asking = lock_ignoring_poison(&self.asking);
                    let standing = asking.as_ref().map(|who| offer.still_asking(who));
                    standing.transpose().map(|standing| {
                        if standing == Some(Standing::Approved) {
                            *asking = None;
                            self.change(|now| now.state = ConnectingState::Approved);
                        }
                    })
                }
                ConnectingState::Approved => offer.taken(WAIT).map(|taken| {
                    if taken {
                        self.change(|now| now.connected = true);
                        self.over.store(true, Ordering::Release);
                    }
                }),
                _ => break,
            };
            match done {
                Ok(()) => {}
                Err(e) if self.may_pass(&e) => thread::sleep(PAUSE),
                Err(e) => self.fail(e),
            }
        }
        // What was given stays until the other device says that it came, or the time is over.
        if !self.look().connected {
            let _ = offer.close();
        }
    }
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// The devices of one Knode home.
pub(crate) struct DevicesRuntime {
    home: PathBuf,
    sync: Arc<SyncRuntime>,
    host: Host,
    sessions: Mutex<Vec<Arc<Session>>>,
    /// Held while a server is started and an account is opened on it.
    starting: Mutex<()>,
    /// Which servers of other computers can connect devices, by address, or when they were asked
    /// and did not say.
    known: Mutex<HashMap<String, Option<Instant>>>,
}

impl DevicesRuntime {
    /// Starts the server of this computer again, if it was on.
    pub(crate) fn start(home: &Path, sync: Arc<SyncRuntime>, options: DevicesOptions) -> Self {
        let host = Host::new(home, options);
        host.resume();
        DevicesRuntime {
            home: home.to_path_buf(),
            sync,
            host,
            sessions: Mutex::default(),
            starting: Mutex::default(),
            known: Mutex::default(),
        }
    }

    /// The service is stopping. Blocking, for a few seconds at most.
    pub(crate) fn shut_down(&self) {
        let sessions = std::mem::take(&mut *lock_ignoring_poison(&self.sessions));
        let (done, wait) = std::sync::mpsc::channel();
        // Nobody waits long for a server that does not answer.
        let _ = run("knode-connect-end", move || {
            for session in sessions {
                session.refuse();
            }
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(PAUSE);
        self.host.close();
    }

    /// The server the devices meet at: `wanted`, the one of this computer, or the first.
    fn server(&self, wanted: Option<&str>) -> Result<Option<(String, String)>, RpcError> {
        let ours = self.host.file()?.map(|file| file.url);
        let servers = self.sync.servers();
        let found = match wanted {
            Some(id) => servers.iter().find(|(_, lane)| lane.ids().0 == id),
            None => servers
                .iter()
                .find(|(url, _)| Some(url) == ours.as_ref())
                .or_else(|| servers.first()),
        };
        if wanted.is_some() && found.is_none() {
            return Err(
                failure("no server of this device has that id: see sync.status")
                    .with_kind("sync_no_carrier"),
            );
        }
        Ok(found.map(|(url, lane)| (url.clone(), lane.ids().0.to_owned())))
    }

    pub(crate) fn host(&self) -> Result<DevicesHost, RpcError> {
        let server = self.server(None)?;
        let file = self.host.file()?;
        let here = |file: &HostFile| server.as_ref().is_none_or(|(url, _)| *url == file.url);
        let mut answer = DevicesHost {
            kind: DevicesHostKind::Server,
            ready: true,
            readiness: HostReadiness::Ready,
            advice: None,
            url: server.as_ref().map(|(url, _)| url.clone()),
            carrier: server.as_ref().map(|(_, id)| id.clone()),
            running: false,
            ours: self.host.is_ours(),
            error: None,
        };
        let old = |answer: &mut DevicesHost, advice: &str| {
            answer.ready = false;
            answer.readiness = HostReadiness::ServerOld;
            answer.advice = Some(advice.to_owned());
        };
        const UPDATE: &str = "The Knode Cloud that runs on this computer is too old to connect \
                              devices: update it and start it again.";
        if let Some((url, carrier)) = &server
            && !file.as_ref().is_some_and(here)
        {
            match self.host.apart(url) {
                Some(Apart::Runs(port)) => {
                    answer.kind = DevicesHostKind::Here;
                    answer.running = true;
                    if host::is_old(port) {
                        old(&mut answer, UPDATE);
                    }
                }
                Some(Apart::Stopped) => {
                    answer.kind = DevicesHostKind::Here;
                    answer.ready = false;
                    answer.readiness = HostReadiness::Stopped;
                    answer.advice = Some(host::STOPPED.to_owned());
                }
                None if self.is_old(url, carrier) => old(
                    &mut answer,
                    "Your server is too old to connect devices: whoever runs it has to update \
                     Knode Cloud there.",
                ),
                None => {}
            }
            return Ok(answer);
        }
        answer.kind = DevicesHostKind::Here;
        if file.as_ref().is_some_and(|file| file.on) {
            let health = self.host.health();
            answer.running = health.running;
            answer.ready = health.running && health.published && server.is_some();
            answer.error = health.error;
            if health.running
                && let Some(file) = file
            {
                if host::is_old(file.port()) {
                    old(&mut answer, UPDATE);
                }
                answer.url = Some(file.url);
                return Ok(answer);
            }
        }
        answer.ready = false;
        match self.host.plan()? {
            Plan::Running(file) => {
                answer.running = true;
                answer.ready = server.is_some();
                if host::is_old(file.port()) {
                    old(&mut answer, UPDATE);
                }
                answer.url = Some(file.url);
            }
            Plan::Can(file) => answer.url = Some(file.url),
            Plan::Cannot(readiness, advice) => {
                answer.readiness = readiness;
                answer.advice = Some(advice);
            }
        }
        Ok(answer)
    }

    /// Whether the server of another computer cannot connect devices. One that does not answer may.
    fn is_old(&self, url: &str, carrier: &str) -> bool {
        match lock_ignoring_poison(&self.known).get(url) {
            Some(None) => return false,
            Some(Some(asked)) if asked.elapsed() < SILENT => return false,
            _ => {}
        }
        let knows = self
            .transport(carrier)
            .map(|server| server.knows_pairings());
        let knows = knows.ok().and_then(|knows| knows.ok());
        if knows != Some(false) {
            let known = knows.is_none().then(Instant::now);
            lock_ignoring_poison(&self.known).insert(url.to_owned(), known);
        }
        knows == Some(false)
    }

    /// `phrase` is for a server that has the account of the person when this device forgot it.
    pub(crate) fn host_start(
        &self,
        name: Option<&str>,
        phrase: Option<&str>,
    ) -> Result<DevicesHostStarted, RpcError> {
        let _starting = lock_ignoring_poison(&self.starting);
        let now = self.host()?;
        if now.ready {
            return Ok(DevicesHostStarted {
                phrase: None,
                host: now,
            });
        }
        // Another program runs it, so there is nothing to start.
        if matches!(
            now.readiness,
            HostReadiness::ServerOld | HostReadiness::Stopped
        ) {
            let advice = now.advice.unwrap_or_default();
            let kind = format!("devices_{}", now.readiness.as_str());
            return Err(failure(advice).with_kind(&kind));
        }
        // Before anything starts: another account would never see what is there.
        match phrase {
            _ if now.carrier.is_some() => {}
            Some(phrase) => {
                Person::from_phrase(phrase).map_err(SyncError::from)?;
            }
            None if self.sync.account()?.is_none() && self.host.has_accounts()? == Some(true) => {
                return Err(failure(
                    "Knode Cloud on this computer has your account already, and this device \
                     forgot its recovery phrase: give the 24 words to go on with it.",
                )
                .with_kind("devices_phrase_needed"));
            }
            None => {}
        }
        let file = self.host.start()?;
        let phrase = match (now.carrier, phrase) {
            (Some(_), _) => None,
            (None, Some(phrase)) => self.enter(&file, |carrier| {
                self.sync.join(carrier, Some(phrase)).map(|_| None)
            })?,
            (None, None) => self.open_account(&file, name.unwrap_or("Knode"))?,
        };
        Ok(DevicesHostStarted {
            phrase,
            host: self.host()?,
        })
    }

    /// Opens the account of the person on the server of this computer.
    fn open_account(&self, file: &HostFile, name: &str) -> Result<Option<String>, RpcError> {
        let invite = self.host.invite(file)?;
        self.enter(file, |carrier| {
            let done = self.sync.set_up(carrier, name, Some(&invite))?;
            Ok(done.phrase)
        })
    }

    /// Adds the server of this computer to sync, once it can be reached.
    fn enter(
        &self,
        file: &HostFile,
        add: impl Fn(Carrier) -> Result<Option<String>, RpcError>,
    ) -> Result<Option<String>, RpcError> {
        let end = Instant::now() + FIRST;
        loop {
            let carrier = Carrier::Cloud {
                url: file.url.clone(),
            };
            match add(carrier) {
                Err(e) if e.kind() == Some("sync_carrier_exists") => return Ok(None),
                // A new address may take a while to answer.
                Err(e) if e.kind() == Some("sync_unreachable") && Instant::now() < end => {
                    thread::sleep(PAUSE);
                }
                done => return done,
            }
        }
    }

    /// Empties the server that Knode runs on this computer, for a person who lost the recovery
    /// phrase of what it holds. The notes of this device stay.
    pub(crate) fn host_clear(&self) -> Result<DevicesHost, RpcError> {
        let _starting = lock_ignoring_poison(&self.starting);
        let file = self.host.file()?;
        let mut servers = self.sync.servers().into_iter();
        if servers.any(|(url, _)| file.as_ref().is_some_and(|file| file.url == url)) {
            return Err(failure(
                "this device syncs through the Knode Cloud of this computer: stop sync first",
            )
            .with_kind("devices_host_in_use"));
        }
        self.host.clear()?;
        self.host()
    }

    pub(crate) fn host_stop(&self) -> Result<DevicesHost, RpcError> {
        let now = self.host()?;
        if now.running && self.host.file()?.is_none() {
            return Err(host::not_ours());
        }
        self.host.stop()?;
        self.host()
    }

    fn session(&self, id: &str) -> Result<Arc<Session>, RpcError> {
        let sessions = lock_ignoring_poison(&self.sessions);
        let found = sessions.iter().find(|s| s.look().id == id).cloned();
        found.ok_or_else(|| {
            failure("no device is being connected with that id: start again")
                .with_kind("devices_not_connecting")
        })
    }

    /// Closes the ones of before, whose QR is not on the screen any more. An account has only so
    /// many open.
    fn close_others(&self) {
        let others = lock_ignoring_poison(&self.sessions).clone();
        for other in others {
            other.refuse();
        }
    }

    fn keep(&self, session: &Arc<Session>) {
        let mut sessions = lock_ignoring_poison(&self.sessions);
        sessions.push(session.clone());
        let extra = sessions.len().saturating_sub(KEPT);
        sessions.drain(..extra);
    }

    /// Makes a QR. The chosen spaces start syncing now, if they did not.
    pub(crate) fn connect(
        &self,
        spaces: &[PathBuf],
        carrier: Option<&str>,
    ) -> Result<Connecting, RpcError> {
        let (_, carrier) = self.server(carrier)?.ok_or_else(|| {
            failure("there is no server for the devices to meet at: use devices.host_start first")
                .with_kind("devices_no_host")
        })?;
        let mut ids = Vec::new();
        for space in spaces {
            self.sync.add(space, Some(&carrier))?;
            ids.push(Space::open(space)?.manifest().id.clone());
        }
        ids.dedup();
        if ids.len() > knode_sync::pairing::MAX_SPACES {
            return Err(PairingError::TooManySpaces.into());
        }
        let server = self.transport(&carrier)?;
        let name = server.my_name()?;
        self.close_others();
        let offer = Offer::open(server)?;
        let link = offer.link().to_string();
        let session = Session::new(offer.expires_at(), Some(offer), (name, ids));
        let session = Arc::new(session);
        self.keep(&session);
        run("knode-connect", {
            let session = session.clone();
            move || session.host()
        })?;
        Ok(Connecting {
            link: Some(link),
            ..session.look()
        })
    }

    fn transport(&self, carrier: &str) -> Result<Arc<HttpTransport>, RpcError> {
        let servers = self.sync.servers();
        let lane = servers.iter().find(|(_, lane)| lane.ids().0 == carrier);
        lane.ok_or_else(|| failure("the server was removed meanwhile"))?
            .1
            .transport()
    }

    pub(crate) fn connecting(&self, id: &str) -> Result<Connecting, RpcError> {
        Ok(self.session(id)?.look())
    }

    /// Lets the device in. `number` is the one the person saw: with another nothing happens.
    pub(crate) fn approve(&self, id: &str, number: Option<&str>) -> Result<Connecting, RpcError> {
        let session = self.session(id)?;
        let nobody = || {
            failure("no device waits for an answer: look at how it goes, or start again")
                .with_kind("devices_not_asking")
        };
        // Held until the answer is sent, so that it is sent once.
        let mut asking = lock_ignoring_poison(&session.asking);
        let (Some(offer), Some(who)) = (&session.offer, asking.as_ref()) else {
            return Err(nobody());
        };
        if session.is_over() {
            return Err(nobody());
        }
        if number.is_some_and(|number| number != who.number) {
            return Err(failure("that is not the number of the device that asks")
                .with_kind("devices_wrong_number"));
        }
        let (name, spaces) = &session.gives;
        match offer.approve(who, name, spaces) {
            Ok(()) => {
                *asking = None;
                session.change(|now| now.state = ConnectingState::Approved);
                Ok(session.look())
            }
            Err(e) => {
                drop(asking);
                if !session.may_pass(&e) {
                    session.fail(e.clone());
                }
                Err(e.into())
            }
        }
    }

    /// Says no, or closes it. Also for the device that joins, which stops waiting.
    pub(crate) fn refuse(&self, id: &str) -> Result<Connecting, RpcError> {
        let session = self.session(id)?;
        session.refuse();
        Ok(session.look())
    }

    /// The person of this device says that these are their notes, so it is set up.
    pub(crate) fn accept(&self, id: &str) -> Result<Connecting, RpcError> {
        let session = self.session(id)?;
        let mut now = lock_ignoring_poison(&session.now);
        if session.is_over() || now.state != ConnectingState::Confirming {
            return Err(failure("nothing waits for a yes on this device")
                .with_kind("devices_not_confirming"));
        }
        now.state = ConnectingState::Approved;
        Ok(now.clone())
    }

    /// Asks to come in with the QR of another device, and brings what the person chose there.
    pub(crate) fn join(
        self: &Arc<Self>,
        link: &str,
        device_name: Option<&str>,
        folder: Option<PathBuf>,
    ) -> Result<Connecting, RpcError> {
        let link = PairingLink::parse(link)?;
        if folder.as_ref().is_some_and(|folder| !folder.is_absolute()) {
            return Err(RpcError::invalid_params("folder is not an absolute path"));
        }
        let current = self.sync.account()?;
        let name = device_name.unwrap_or(crate::sync::device_name());
        self.close_others();
        let join = Join::ask(link, name, current.as_deref())?;
        let session = Arc::new(Session::new(join.expires_at(), None, Default::default()));
        session.change(|now| {
            now.state = ConnectingState::Asking;
            now.name = Some(join.host().to_owned());
            now.number = Some(join.number());
        });
        self.keep(&session);
        let (this, there) = (self.clone(), session.clone());
        let renamed = device_name.map(str::to_owned);
        let is_new = current.is_none();
        run("knode-join", move || {
            this.wait_to_join(&there, &join, is_new, renamed.as_deref(), folder);
        })?;
        Ok(session.look())
    }

    fn wait_to_join(
        &self,
        session: &Session,
        join: &Join,
        is_new: bool,
        device_name: Option<&str>,
        folder: Option<PathBuf>,
    ) {
        let approved = loop {
            // The person closed it: what comes now is not taken.
            if session.is_over() {
                return;
            }
            match join.wait(WAIT) {
                Ok(Some(approved)) => break approved,
                Ok(None) => {}
                Err(e) if session.may_pass(&e) => thread::sleep(PAUSE),
                Err(e) => return session.fail(e),
            }
        };
        if session.is_over() {
            return;
        }
        // A device that syncs already only gets here with the QR of its own person.
        let next = match is_new {
            true => ConnectingState::Confirming,
            false => ConnectingState::Approved,
        };
        session.change(|now| {
            now.state = next;
            now.person = Some(approved.name.clone());
            now.person_code = Some(account_code(join.account()));
            if is_new {
                now.expires_at = now_seconds() + CONFIRM;
            }
            let coming = approved.spaces.iter().map(|id| ComingSpace {
                id: id.clone(),
                space: None,
                error: None,
            });
            now.spaces = coming.collect();
        });
        // Anyone can show a QR of their own: nothing changes here before a yes.
        while session.look().state == ConnectingState::Confirming {
            if now_seconds() >= session.look().expires_at {
                return session.fail(PairingError::Expired);
            }
            thread::sleep(Duration::from_millis(100));
        }
        if session.is_over() {
            return;
        }
        match self.settle(session, &approved, device_name, folder) {
            Ok(()) => {
                session.change(|now| now.connected = true);
                session.over.store(true, Ordering::Release);
            }
            Err(e) => session.end(ConnectingState::Failed, Some(e)),
        }
    }

    /// Sets this device up as one of the person's.
    fn settle(
        &self,
        session: &Session,
        approved: &Approved,
        device_name: Option<&str>,
        folder: Option<PathBuf>,
    ) -> Result<(), RpcError> {
        let carrier = Carrier::Cloud {
            url: approved.address.clone(),
        };
        let phrase = approved.person.phrase();
        match self.sync.join(carrier, Some(&phrase)) {
            Ok(_) => {}
            Err(e) if e.kind() == Some("sync_carrier_exists") => {}
            Err(e) => return Err(e),
        }
        let servers = self.sync.servers();
        let lane = servers.iter().find(|(url, _)| *url == approved.address);
        let lane = &lane.ok_or_else(|| failure("sync was stopped meanwhile"))?.1;
        let (id, device) = lane.ids();
        if let Some(name) = device_name {
            // It is only a name: an old server without it is no reason to stop.
            let _ = lane.transport()?.rename_device(device, name);
        }
        let there = self.sync.carried(Some(id))?;
        let here = self.sync.status().spaces;
        let paths = self.paths(folder);
        let packages = self.packages(&paths);
        for space in &approved.spaces {
            let brought = match here.iter().find(|s| s.id == *space) {
                Some(synced) => Ok(synced.space.clone()),
                // It was here before: both are merged, with what was written meanwhile.
                None if packages.contains_key(space) => {
                    let path = &packages[space];
                    let added = self.sync.add(path, Some(id));
                    added.map(|_| path.clone())
                }
                None => {
                    let name = there.iter().find(|s| s.id == *space);
                    let name = name.map_or("Space", |s| s.name.as_str());
                    self.bring(space, name, id, &paths)
                }
            };
            session.change(|now| {
                if let Some(coming) = now.spaces.iter_mut().find(|s| s.id == *space) {
                    match brought {
                        Ok(path) => coming.space = Some(path),
                        Err(e) => coming.error = Some(e.message),
                    }
                }
            });
        }
        Ok(())
    }

    /// The spaces of this device, by id: those in the settings, and in the folders of spaces.
    fn packages(&self, paths: &knode_config::Paths) -> HashMap<String, PathBuf> {
        let config = knode_config::Config::load(paths).unwrap_or_default();
        let mut found: Vec<PathBuf> = config.default_space.into_iter().collect();
        found.extend(config.spaces);
        for paths in [&self.paths(None), paths] {
            found.extend(paths.spaces_in_dir().unwrap_or_default());
        }
        let mut packages = HashMap::new();
        for path in found {
            if let Some(id) = crate::sync::manifest_id(&path) {
                packages.entry(id).or_insert(path);
            }
        }
        packages
    }

    fn paths(&self, folder: Option<PathBuf>) -> knode_config::Paths {
        let usual = crate::paths::paths().ok().filter(|p| p.home == self.home);
        let mut paths = usual.unwrap_or_else(|| knode_config::Paths {
            home: self.home.clone(),
            spaces_dir: self.home.join("spaces"),
        });
        if let Some(folder) = folder {
            paths.spaces_dir = folder;
        }
        paths
    }

    fn bring(
        &self,
        id: &str,
        name: &str,
        carrier: &str,
        paths: &knode_config::Paths,
    ) -> Result<PathBuf, RpcError> {
        std::fs::create_dir_all(&paths.spaces_dir)
            .map_err(|e| failure(format!("{}: {e}", paths.spaces_dir.display())))?;
        // Another space may have the same name.
        let mut names = std::iter::once(name.to_owned())
            .chain((2..100).map(|n| format!("{name} {n}")))
            .map(|name| paths.space_path(&name));
        let path = names
            .find(|path| !path.exists())
            .ok_or_else(|| failure(format!("too many spaces are called {name}")))?;
        self.sync.bring(id, &path, Some(carrier))?;
        // So that the other programs find it. Never the default by itself.
        let remembered = knode_config::Config::load(paths).and_then(|mut config| {
            config.remember_space(&path);
            config.save(paths)
        });
        if let Err(e) = remembered {
            eprintln!("Knode Service: a space that came is not in the settings: {e}");
        }
        Ok(path)
    }

    /// The devices of every server.
    pub(crate) fn list(&self) -> Result<PersonDevices, RpcError> {
        let mut answer = PersonDevices::default();
        for (url, lane) in self.sync.servers() {
            let (carrier, _) = lane.ids();
            let found = match lane.devices() {
                Ok(found) => found,
                Err(e) => {
                    answer.silent.push(SilentServer {
                        carrier: carrier.to_owned(),
                        url,
                        error: e.message,
                    });
                    continue;
                }
            };
            for device in found {
                let server = DeviceOnServer {
                    carrier: carrier.to_owned(),
                    id: device.id.clone(),
                };
                let there = answer
                    .devices
                    .iter_mut()
                    .find(|d| d.id == device.id || (d.current && device.current));
                match there {
                    Some(there) => {
                        there.created_at = there.created_at.min(device.created_at);
                        there.last_seen_at = there.last_seen_at.max(device.last_seen_at);
                        there.servers.push(server);
                    }
                    None => answer.devices.push(PersonDevice {
                        id: device.id,
                        name: device.name,
                        current: device.current,
                        created_at: device.created_at,
                        last_seen_at: device.last_seen_at,
                        servers: vec![server],
                    }),
                }
            }
        }
        answer
            .devices
            .sort_by_key(|d| (!d.current, std::cmp::Reverse(d.last_seen_at)));
        Ok(answer)
    }

    fn find(&self, id: &str) -> Result<PersonDevice, RpcError> {
        let list = self.list()?;
        let found = list.devices.into_iter();
        let mut found = found.filter(|d| d.servers.iter().any(|s| s.id == id));
        found.next().ok_or_else(|| match list.silent.first() {
            Some(silent) => failure(format!("{} does not answer: {}", silent.url, silent.error))
                .with_kind("sync_unreachable"),
            None => {
                failure("no device has that id: see devices.list").with_kind("devices_no_device")
            }
        })
    }

    fn on_each(
        &self,
        device: &PersonDevice,
        act: impl Fn(&HttpTransport, &str) -> Result<(), knode_sync::TransportError>,
    ) -> Result<(), RpcError> {
        for server in &device.servers {
            act(&*self.transport(&server.carrier)?, &server.id)?;
        }
        Ok(())
    }

    /// Signs a device out of every server that knows it by this id. What it has stays on it.
    pub(crate) fn remove(&self, id: &str) -> Result<PersonDevices, RpcError> {
        let device = self.find(id)?;
        if device.current {
            return Err(
                failure("that is this device: stop sync here instead, with sync.stop")
                    .with_kind("devices_this_one"),
            );
        }
        self.on_each(&device, |server, id| server.sign_out(id))?;
        self.list()
    }

    pub(crate) fn rename(&self, id: &str, name: &str) -> Result<PersonDevices, RpcError> {
        let device = self.find(id)?;
        self.on_each(&device, |server, id| server.rename_device(id, name))?;
        self.list()
    }
}

fn run(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), RpcError> {
    thread::Builder::new()
        .name(name.into())
        .spawn(work)
        .map(drop)
        .map_err(|e| failure(e.to_string()))
}

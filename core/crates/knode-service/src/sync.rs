//! Sync of spaces between a person's devices, run by Knode Service: which carrier takes the
//! encrypted updates, which spaces travel and how each one is doing. The work itself is
//! [`knode_sync::Engine`]'s.
//!
//! `sync.json` in the Knode home says the carrier and the spaces. The secret of the person is
//! only in the system's credential store. Without that file no thread asks anything and no
//! space notes its changes.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use knode_format::{ChangeId, MANIFEST_FILE, NodeId, Space, actions};
use knode_sync::keys::{Person, account_code, plain_text};
use knode_sync::log::LogError;
use knode_sync::teams::{InviteLink, Standing, read_invite_name};
use knode_sync::{
    Engine, FolderTransport, HttpTransport, Role, SyncError, Teams, Transport, TransportError,
};
use serde::{Deserialize, Serialize};

use crate::keys::{KeyStore, write_private};
use crate::protocol::{RpcError, codes};
use crate::server::{State, last_change, lock_ignoring_poison};
use crate::sources::pause_all;
use crate::spaces::{SpaceEventKind, captures_now};
use crate::team::{
    ChangeAuthor, InviteAccepted, InviteCapture, InviteLook, NewNoteLink, NewTeamInvite, NoteLink,
    SyncDevice, Team, TeamInvite, TeamPerson,
};

/// The file in the Knode home that says how this device syncs. It holds no secret.
pub const SYNC_FILE: &str = "sync.json";

/// The folder in the Knode home that tells the spaces of this device from their copies.
const COPIES: &str = "sync-copies";
/// The name the secret is filed under. An agent's name never starts with `_`.
const SECRET: &str = "_sync";
/// How often updates that were refused are asked for again.
const START_OVER: Duration = Duration::from_secs(10 * 60);
/// How long the service waits for a round to end when it stops.
const STOP_WAIT: Duration = Duration::from_secs(5);
/// How long a change to what syncs waits for a round that a slow carrier holds.
const TURN_WAIT: Duration = Duration::from_secs(10);

/// How long stopping waits for one.
const STOP_TURN_WAIT: Duration = Duration::from_millis(500);

/// How Knode Service runs sync.
#[derive(Clone)]
pub struct SyncOptions {
    /// How often the spaces are asked whether something changed on this device.
    pub every: Duration,
    /// The first wait after an error; it doubles with every error in a row.
    pub backoff: Duration,
    /// The longest wait after errors.
    pub max_backoff: Duration,
    /// How long the carrier is listened to before every space takes a round anyway.
    pub listen: Duration,
    /// Where the secret is kept, or `None` for the system's credential store.
    pub secrets: Option<Arc<dyn KeyStore>>,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            every: Duration::from_secs(2),
            backoff: Duration::from_secs(5),
            max_backoff: Duration::from_secs(5 * 60),
            listen: Duration::from_secs(60),
            secrets: None,
        }
    }
}

impl fmt::Debug for SyncOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncOptions")
            .field("every", &self.every)
            .field("backoff", &self.backoff)
            .field("max_backoff", &self.max_backoff)
            .field("listen", &self.listen)
            .finish_non_exhaustive()
    }
}

impl PartialEq for SyncOptions {
    fn eq(&self, other: &Self) -> bool {
        let secrets = match (&self.secrets, &other.secrets) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        secrets
            && (self.every, self.backoff, self.max_backoff, self.listen)
                == (other.every, other.backoff, other.max_backoff, other.listen)
    }
}

impl Eq for SyncOptions {}

/// What takes the encrypted updates from one device to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Carrier {
    /// A folder every device can reach: a disk, a NAS, a folder another program syncs.
    Folder {
        /// Its absolute path on this device.
        path: PathBuf,
    },
    /// Knode Cloud, or a server of one's own.
    Cloud {
        /// Its address, such as `https://cloud.example.com`.
        url: String,
    },
}

/// How a space is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    /// Its first round has not started.
    Waiting,
    /// A round is running.
    Syncing,
    /// Everything was sent and received.
    UpToDate,
    /// The round went well, but something the other devices made is not here: it has not reached
    /// the carrier whole, waits for something that has not, or was refused.
    Incomplete,
    /// The carrier cannot be reached: it is tried again, and changes wait here.
    Offline,
    /// Something is wrong; `error` says what. It is tried again, further apart.
    Failed,
}

/// A key of a space that this device did not get, or got wrong. What was locked with it is held
/// back until it comes, or until an owner or an admin changes the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingKey {
    /// Which key.
    pub epoch: u32,
    /// The account that made it: they, or the server, are to blame.
    pub made_by: String,
    /// The name of that account, if it is known.
    #[serde(default)]
    pub name: String,
}

/// A space that syncs on this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncedSpace {
    /// The id every device knows it by.
    pub id: String,
    /// Where it is on this device.
    pub space: PathBuf,
    /// How it is doing.
    pub state: SyncState,
    /// What went wrong in the last round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The short code of `error`, the same as `data.kind` of the error of a call: `sync_gone`,
    /// `sync_signed_out`, `sync_log` and so on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`. `None` until its
    /// first round. A reader's copy refuses changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// How many people accepted an invitation and wait for someone to let them in.
    #[serde(default)]
    pub people_waiting: u64,
    /// Updates made here that nobody else gets, because the person may only read the space now.
    #[serde(default)]
    pub kept_here: u64,
    /// When the last good round ended, in milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<i64>,
    /// Updates of this device that wait to be sent.
    #[serde(default)]
    pub to_send: u64,
    /// Updates that arrived and wait for an earlier one.
    #[serde(default)]
    pub waiting: u64,
    /// Updates other devices made that have not arrived, or were refused.
    #[serde(default)]
    pub missing: u64,
    /// Attached files that are not on this device yet: `sync.fetch` brings one.
    #[serde(default)]
    pub missing_files: u64,
    /// Updates that were not applied because their signature, their author or their content was
    /// wrong, and files the carrier would not take, with the reason. The first ten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// Notes made here of what someone had not seen when they erased a note for good. Nobody else
    /// gets them until the person changes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept_notes: Vec<KeptNote>,
    /// Things that do not travel, because another program wrote in them something Knode never
    /// would, such as a tag with a space.
    #[serde(default)]
    pub left_out: u64,
    /// Why the carrier does not take a snapshot, such as a full disk. Everything is sent and
    /// received anyway; new devices take longer to start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_refused: Option<String>,
    /// The keys of the space that are missing here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys_missing: Vec<MissingKey>,
}

/// A note of [`SyncedSpace::kept_notes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptNote {
    /// Its id.
    pub id: NodeId,
    /// Its title, that of the note that was erased.
    pub title: String,
}

/// How sync is set up on this device: the answer of `sync.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatus {
    /// What carries the updates, or `None` when sync is not set up.
    #[serde(default)]
    pub carrier: Option<Carrier>,
    /// The person, as their devices and the carrier know them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The part of the account that others compare with what they see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The id of this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// What keeps every space from syncing, such as a secret that cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The spaces that sync here.
    #[serde(default)]
    pub spaces: Vec<SyncedSpace>,
}

/// A space of the person, as the carrier has it: an item of `sync.spaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedSpace {
    /// The id every device knows it by.
    pub id: String,
    /// Its name when it was added.
    pub name: String,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`.
    pub role: String,
    /// Whether the person accepted an invitation to it and nobody has let them in yet; then it
    /// has no name and no role.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// Why it cannot be believed or opened; then it has no name and no role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Where it is on this device, when it syncs here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<PathBuf>,
}

/// The answer of `sync.set_up`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSetUp {
    /// The 24 words that open the person's spaces on another device. Whoever has them reads
    /// everything, and nobody can give them back when they are lost.
    pub phrase: String,
    /// How sync is now.
    pub status: SyncStatus,
}

impl fmt::Debug for SyncSetUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncSetUp")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct File {
    version: u32,
    carrier: Carrier,
    account: String,
    device: String,
    #[serde(default)]
    spaces: Vec<Entry>,
    /// What each read-only link shows: the server only knows its id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    links: Vec<KeptLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeptLink {
    id: String,
    title: String,
    space: PathBuf,
    node: NodeId,
}

/// The person with their carrier, ready to work.
struct Account {
    person: Person,
    transport: Arc<dyn Transport>,
    /// The same as `transport`, when a server carries the updates.
    server: Option<Arc<HttpTransport>>,
    copies: PathBuf,
    interrupt: Arc<AtomicBool>,
}

impl Account {
    fn engine(&self) -> Result<Engine, SyncError> {
        Ok(Engine::new(copy(&self.person)?).noting_in(&self.copies))
    }

    /// The engine of the worker, that others may interrupt.
    fn worker(&self) -> Result<Engine, SyncError> {
        Ok(self.engine()?.stopping_with(self.interrupt.clone()))
    }
}

fn copy(person: &Person) -> Result<Person, SyncError> {
    Ok(Person::from_phrase(&person.phrase())?)
}

/// What the worker knows of a space besides `sync.json`.
#[derive(Debug, Clone, Default)]
struct Progress {
    state: Option<SyncState>,
    error: Option<String>,
    error_kind: Option<String>,
    role: Option<String>,
    people_waiting: u64,
    kept_here: u64,
    synced_at: Option<i64>,
    to_send: u64,
    waiting: u64,
    missing: u64,
    missing_files: u64,
    refused: Vec<String>,
    kept_notes: Vec<KeptNote>,
    left_out: u64,
    snapshot_refused: Option<String>,
    keys_missing: Vec<MissingKey>,
}

#[derive(Default)]
struct Inner {
    file: Option<File>,
    /// Why `sync.json` could not be read, when it is there. Sync was on then, and its account
    /// is not replaced.
    damaged: Option<String>,
    account: Option<Arc<Account>>,
    error: Option<String>,
    progress: BTreeMap<String, Progress>,
}

enum Wake {
    /// The carrier may have something new.
    Remote,
    /// The person asked, or changed what syncs: do not wait for the next try.
    Now,
    Stop,
}

/// The sync of one Knode home.
pub(crate) struct SyncRuntime {
    home: PathBuf,
    options: SyncOptions,
    secrets: Arc<dyn KeyStore>,
    inner: Mutex<Inner>,
    /// Held for a round, and while what syncs changes, so a space never stops syncing in the
    /// middle of one. Locked before `inner` and before any space.
    work: Mutex<()>,
    /// Tells the round that runs to end soon, for someone who waits for `work`.
    interrupt: Arc<AtomicBool>,
    wake: Mutex<Sender<Wake>>,
    /// Changes with the account, so a listener of an old one ends.
    generation: AtomicU64,
    stopping: AtomicBool,
}

/// The thread of a running [`SyncRuntime`].
pub(crate) struct SyncTask {
    runtime: Arc<SyncRuntime>,
    thread: thread::JoinHandle<()>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn failure(message: impl Into<String>) -> RpcError {
    RpcError::new(codes::SYNC, message).with_kind("sync")
}

fn not_set_up() -> RpcError {
    failure("sync is not set up on this device")
}

impl From<SyncError> for RpcError {
    fn from(e: SyncError) -> Self {
        let kind = match &e {
            SyncError::Format(_) => {
                let SyncError::Format(e) = e else {
                    unreachable!()
                };
                return e.into();
            }
            SyncError::Transport(e) => match e {
                TransportError::Unreachable(_) => "sync_unreachable".into(),
                TransportError::Wait { .. } => "sync_wait".into(),
                TransportError::UnknownAccount => "sync_unknown_account".into(),
                TransportError::SignedOut => "sync_signed_out".into(),
                TransportError::Refused { code, .. } => format!("sync_{code}"),
                TransportError::NotFound
                | TransportError::Conflict
                | TransportError::LogConflict => "sync".into(),
            },
            SyncError::Key(_) => "sync_key".into(),
            SyncError::Log(LogError::Waiting) => "sync_not_let_in".into(),
            SyncError::Log(_) => "sync_log".into(),
            SyncError::Gone => "sync_gone".into(),
            SyncError::Team { code, .. } => format!("team_{code}"),
            SyncError::Setup(_) | SyncError::Stopped => "sync".into(),
        };
        RpcError::new(codes::SYNC, e.to_string()).with_kind(&kind)
    }
}

impl From<TransportError> for RpcError {
    fn from(e: TransportError) -> Self {
        SyncError::from(e).into()
    }
}

/// The one thing a carrier is told about the device: it is not worth more than that.
fn device_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "Mac"
    } else {
        "Computer"
    }
}

fn check_carrier(carrier: &Carrier) -> Result<(), RpcError> {
    match carrier {
        Carrier::Folder { path } if !path.is_absolute() => Err(RpcError::invalid_params(format!(
            "{} is not an absolute path",
            path.display()
        ))),
        Carrier::Folder { path } if !path.is_dir() => {
            Err(failure(format!("there is no folder at {}", path.display())))
        }
        // Its address is checked when it is first used.
        Carrier::Cloud { .. } | Carrier::Folder { .. } => Ok(()),
    }
}

impl SyncRuntime {
    fn path(&self) -> PathBuf {
        self.home.join(SYNC_FILE)
    }

    fn save(&self, file: Option<&File>) -> io::Result<()> {
        match file {
            Some(file) => {
                let text = serde_json::to_vec_pretty(file).map_err(io::Error::other)?;
                write_private(&self.path(), &text)
            }
            None => match std::fs::remove_file(self.path()) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    }

    /// Waits for its turn to change what syncs, and asks the round that runs to end: what it did
    /// stays done, and the next one goes on from there.
    fn turn(&self) -> Result<MutexGuard<'_, ()>, RpcError> {
        let end = Instant::now() + TURN_WAIT;
        let turn = loop {
            match self.work.try_lock() {
                Ok(turn) => break Some(turn),
                Err(TryLockError::Poisoned(e)) => break Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() > end => break None,
                Err(TryLockError::WouldBlock) => self.interrupt.store(true, Ordering::SeqCst),
            }
            thread::sleep(Duration::from_millis(10));
        };
        self.interrupt.store(false, Ordering::SeqCst);
        turn.ok_or_else(|| failure("sync is busy with a slow carrier: try again in a moment"))
    }

    /// As [`turn`](Self::turn), for someone who stops syncing: a round that waits for a server that
    /// does not answer is not waited for. It finds sync off in the space when it goes on, writes
    /// nothing more and ends; what syncs again takes a whole [`turn`](Self::turn).
    fn brief_turn(&self) -> Option<MutexGuard<'_, ()>> {
        let end = Instant::now() + STOP_TURN_WAIT;
        loop {
            match self.work.try_lock() {
                Ok(turn) => return Some(turn),
                Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(TryLockError::WouldBlock) if Instant::now() > end => return None,
                Err(TryLockError::WouldBlock) => self.interrupt.store(true, Ordering::SeqCst),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wake(&self, wake: Wake) {
        let _ = lock_ignoring_poison(&self.wake).send(wake);
    }

    fn connect(
        &self,
        carrier: &Carrier,
        person: Person,
        device: &str,
    ) -> Result<Account, SyncError> {
        let mut server = None;
        let transport: Arc<dyn Transport> = match carrier {
            Carrier::Folder { path } => Arc::new(FolderTransport::new(path, &person)),
            Carrier::Cloud { url } => {
                let made = HttpTransport::new(url, copy(&person)?, device, device_name())?;
                server.insert(Arc::new(made)).clone()
            }
        };
        Ok(Account {
            person,
            transport,
            server,
            copies: self.home.join(COPIES),
            interrupt: self.interrupt.clone(),
        })
    }

    /// The account, reading its secret the first time.
    fn account(self: &Arc<Self>) -> Result<Arc<Account>, RpcError> {
        let file = {
            let inner = lock_ignoring_poison(&self.inner);
            if let Some(account) = &inner.account {
                return Ok(account.clone());
            }
            if let Some(why) = &inner.damaged {
                return Err(failure(why));
            }
            inner.file.clone().ok_or_else(not_set_up)?
        };
        let person = self.read_person()?;
        if person.account_id() != file.account {
            return Err(failure(
                "the secret of sync belongs to another account: stop sync and join again with the \
                 recovery phrase",
            ));
        }
        let account = self.connect(&file.carrier, person, &file.device)?;
        Ok(self.use_account(account))
    }

    fn read_person(&self) -> Result<Person, RpcError> {
        let phrase = self
            .secrets
            .get(SECRET)
            .map_err(|e| failure(format!("the secret of sync cannot be read: {e}")))?
            .ok_or_else(|| {
                failure(format!(
                    "the secret of sync is not in {}: stop sync and join again with the recovery \
                     phrase",
                    self.secrets.describe()
                ))
            })?;
        Ok(Person::from_phrase(&phrase).map_err(SyncError::from)?)
    }

    fn use_account(self: &Arc<Self>, account: Account) -> Arc<Account> {
        let account = Arc::new(account);
        let mut inner = lock_ignoring_poison(&self.inner);
        if let Some(there) = &inner.account {
            return there.clone();
        }
        inner.account = Some(account.clone());
        drop(inner);
        self.listen(account.transport.clone());
        account
    }

    /// Listens to the carrier in a thread of its own, which nobody waits for: a server may take
    /// a while to let go of it. It holds no space.
    fn listen(self: &Arc<Self>, transport: Arc<dyn Transport>) {
        let mine = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let runtime = Arc::downgrade(self);
        let options = self.options.clone();
        let _ = thread::Builder::new()
            .name("knode-sync-listen".into())
            .spawn(move || {
                let mut wait = options.backoff;
                loop {
                    let heard = transport.listen(options.listen);
                    let Some(runtime) = runtime.upgrade() else {
                        break;
                    };
                    if runtime.stopping.load(Ordering::SeqCst)
                        || runtime.generation.load(Ordering::SeqCst) != mine
                    {
                        break;
                    }
                    if heard.is_ok() {
                        wait = options.backoff;
                        runtime.wake(Wake::Remote);
                        continue;
                    }
                    drop(runtime);
                    thread::sleep(wait);
                    wait = (wait * 2).min(options.max_backoff);
                }
            });
    }

    pub(crate) fn status(&self) -> SyncStatus {
        let inner = lock_ignoring_poison(&self.inner);
        let Some(file) = &inner.file else {
            return SyncStatus {
                error: inner.damaged.clone(),
                ..SyncStatus::default()
            };
        };
        let spaces = file
            .spaces
            .iter()
            .map(|entry| {
                let p = inner.progress.get(&entry.id).cloned().unwrap_or_default();
                SyncedSpace {
                    id: entry.id.clone(),
                    space: entry.path.clone(),
                    state: p.state.unwrap_or(SyncState::Waiting),
                    error: p.error,
                    error_kind: p.error_kind,
                    role: p.role,
                    people_waiting: p.people_waiting,
                    kept_here: p.kept_here,
                    synced_at: p.synced_at,
                    to_send: p.to_send,
                    waiting: p.waiting,
                    missing: p.missing,
                    missing_files: p.missing_files,
                    refused: p.refused,
                    kept_notes: p.kept_notes.clone(),
                    left_out: p.left_out,
                    snapshot_refused: p.snapshot_refused.clone(),
                    keys_missing: p.keys_missing,
                }
            })
            .collect();
        SyncStatus {
            carrier: Some(file.carrier.clone()),
            account: Some(file.account.clone()),
            code: Some(account_code(&file.account)),
            device: Some(file.device.clone()),
            error: inner.error.clone(),
            spaces,
        }
    }

    /// Makes a new account on the carrier.
    pub(crate) fn set_up(
        self: &Arc<Self>,
        carrier: Carrier,
        name: &str,
        invite: Option<&str>,
    ) -> Result<SyncSetUp, RpcError> {
        let person = Person::generate();
        let phrase = person.phrase().to_string();
        self.start_with(carrier, person, |account| {
            if let Some(server) = &account.server {
                server.register(name, invite)?;
            }
            Ok(())
        })?;
        Ok(SyncSetUp {
            phrase,
            status: self.status(),
        })
    }

    /// Joins the account of the recovery phrase.
    pub(crate) fn join(
        self: &Arc<Self>,
        carrier: Carrier,
        phrase: &str,
    ) -> Result<SyncStatus, RpcError> {
        let person = Person::from_phrase(phrase).map_err(SyncError::from)?;
        self.start_with(carrier, person, |account| {
            let spaces = account.transport.spaces()?;
            // A folder does not know who has an account: an empty one is the wrong folder, or
            // one that has not finished downloading.
            if account.server.is_none() && spaces.is_empty() {
                return Err(failure(
                    "the folder has nothing for this recovery phrase: check that it is the same \
                     folder, that it has finished downloading and that the other device has \
                     added a space",
                ));
            }
            Ok(())
        })?;
        Ok(self.status())
    }

    fn start_with(
        self: &Arc<Self>,
        carrier: Carrier,
        person: Person,
        check: impl FnOnce(&Account) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        check_carrier(&carrier)?;
        let _work = self.turn()?;
        {
            let inner = lock_ignoring_poison(&self.inner);
            if let Some(why) = &inner.damaged {
                return Err(failure(why));
            }
            if inner.file.is_some() {
                return Err(failure(
                    "sync is already set up on this device: stop it first",
                ));
            }
        }
        let device = ulid::Ulid::generate().to_string();
        let file = File {
            version: 1,
            carrier: carrier.clone(),
            account: person.account_id(),
            device: device.clone(),
            spaces: Vec::new(),
            links: Vec::new(),
        };
        // Kept before the server is told: an account whose secret was lost is of no use.
        self.secrets
            .set(SECRET, &person.phrase())
            .map_err(|e| failure(format!("the secret of sync cannot be kept: {e}")))?;
        let started = self
            .connect(&carrier, person, &device)
            .map_err(RpcError::from)
            .and_then(|account| {
                check(&account)?;
                self.save(Some(&file)).map_err(knode_format::Error::from)?;
                Ok(account)
            });
        let account = match started {
            Ok(account) => account,
            Err(e) => {
                let _ = self.secrets.delete(SECRET);
                return Err(e);
            }
        };
        *lock_ignoring_poison(&self.inner) = Inner {
            file: Some(file),
            ..Inner::default()
        };
        self.use_account(account);
        self.wake(Wake::Now);
        Ok(())
    }

    /// The recovery phrase, to write it down again.
    pub(crate) fn phrase(self: &Arc<Self>) -> Result<String, RpcError> {
        if lock_ignoring_poison(&self.inner).damaged.is_some() {
            return Ok(self.read_person()?.phrase().to_string());
        }
        Ok(self.account()?.person.phrase().to_string())
    }

    /// The spaces the carrier has for the person.
    pub(crate) fn carried(self: &Arc<Self>) -> Result<Vec<CarriedSpace>, RpcError> {
        let account = self.account()?;
        let engine = account.engine()?;
        let here = lock_ignoring_poison(&self.inner)
            .file
            .as_ref()
            .map(|f| f.spaces.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        for remote in account.transport.spaces()? {
            let (name, role, error) = match engine.look(&remote, &*account.transport) {
                Ok(space) => (
                    plain_text(&space.name),
                    space.role.as_str().to_owned(),
                    None,
                ),
                Err(_) if remote.waiting => Default::default(),
                Err(e) if e.is_temporary() => return Err(e.into()),
                Err(e) => (
                    String::new(),
                    String::new(),
                    Some(plain_text(&e.to_string())),
                ),
            };
            out.push(CarriedSpace {
                name,
                role,
                waiting: remote.waiting,
                error,
                space: here
                    .iter()
                    .find(|e| e.id == remote.id)
                    .map(|e| e.path.clone()),
                id: remote.id,
            });
        }
        Ok(out)
    }

    fn change_spaces(&self, change: impl FnOnce(&mut Vec<Entry>)) -> Result<(), RpcError> {
        self.change_file(|file| change(&mut file.spaces))
    }

    fn change_file(&self, change: impl FnOnce(&mut File)) -> Result<(), RpcError> {
        let mut inner = lock_ignoring_poison(&self.inner);
        let mut file = inner.file.clone().ok_or_else(not_set_up)?;
        change(&mut file);
        self.save(Some(&file)).map_err(knode_format::Error::from)?;
        inner.file = Some(file);
        Ok(())
    }

    /// Starts syncing a space of this device.
    pub(crate) fn add(self: &Arc<Self>, path: &Path) -> Result<SyncStatus, RpcError> {
        let account = self.account()?;
        let _work = self.turn()?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        let mut space = Space::open(&path)?;
        let id = space.manifest().id.clone();
        let there = lock_ignoring_poison(&self.inner)
            .file
            .as_ref()
            .ok_or_else(not_set_up)?
            .spaces
            .iter()
            .find(|e| e.id == id)
            .cloned();
        match there {
            Some(there) if there.path == path => return Ok(self.status()),
            // The package was moved: what it knows of sync went with it.
            Some(there) if !there.path.exists() && space.sync_device()?.is_some() => {}
            Some(there) if there.path.exists() => {
                return Err(failure(format!(
                    "another copy of this space already syncs on this device: {}",
                    there.path.display()
                )));
            }
            _ => {
                // What is left of another account, or of a copy of the package.
                space.disable_sync()?;
                account.engine()?.set_up(&mut space, &*account.transport)?;
                if space.capture_among_others()?.is_some() {
                    pause_all(&mut space)?;
                }
            }
        }
        self.change_spaces(|spaces| {
            spaces.retain(|e| e.id != id);
            spaces.push(Entry {
                id: id.clone(),
                path,
            });
        })?;
        lock_ignoring_poison(&self.inner).progress.remove(&id);
        self.wake(Wake::Now);
        Ok(self.status())
    }

    /// Makes a package at `path` for a space the carrier has and starts syncing it.
    pub(crate) fn bring(self: &Arc<Self>, id: &str, path: &Path) -> Result<SyncStatus, RpcError> {
        if !path.is_absolute() {
            return Err(RpcError::invalid_params(format!(
                "{} is not an absolute path",
                path.display()
            )));
        }
        let account = self.account()?;
        if let Some(there) = self.status().spaces.into_iter().find(|s| s.id == id) {
            return Err(failure(format!(
                "this space already syncs on this device: {}",
                there.space.display()
            )));
        }
        let remote = account
            .transport
            .spaces()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(TransportError::NotFound)?;
        let name = account.engine()?.look(&remote, &*account.transport)?.name;
        // One left empty by a try that was cut short is as good as a new one.
        if !is_left_empty(path, id) {
            drop(Space::create_with_id(path, &name, id)?);
        }
        self.add(path).inspect_err(|_| {
            // Made just now, and empty.
            let _ = std::fs::remove_dir_all(path);
        })
    }

    /// Stops syncing a space here. Its content stays, here and on the carrier.
    pub(crate) fn remove(&self, path: &Path) -> Result<SyncStatus, RpcError> {
        let _work = self.brief_turn();
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let entry = self
            .status()
            .spaces
            .into_iter()
            .find(|s| s.space == path)
            .ok_or_else(|| failure(format!("{} does not sync here", path.display())))?;
        if path.exists() {
            Space::open(&path)?.disable_sync()?;
        }
        self.change_spaces(|spaces| spaces.retain(|e| e.id != entry.id))?;
        lock_ignoring_poison(&self.inner).progress.remove(&entry.id);
        Ok(self.status())
    }

    /// Stops sync on this device and forgets its secret. Every space keeps its content, here and
    /// on the carrier.
    pub(crate) fn stop(&self) -> Result<(), RpcError> {
        let _work = self.brief_turn();
        let file = {
            let inner = lock_ignoring_poison(&self.inner);
            if inner.file.is_none() && inner.damaged.is_none() {
                return Ok(());
            }
            inner.file.clone()
        };
        self.secrets
            .delete(SECRET)
            .map_err(|e| failure(format!("the secret of sync cannot be removed: {e}")))?;
        for entry in file.iter().flat_map(|f| &f.spaces) {
            let stopped = Space::open(&entry.path).and_then(|mut space| space.disable_sync());
            if let Err(e) = stopped {
                eprintln!("Knode Service: sync of {}: {e}", entry.path.display());
            }
        }
        self.save(None).map_err(knode_format::Error::from)?;
        self.generation.fetch_add(1, Ordering::SeqCst);
        let account = lock_ignoring_poison(&self.inner).account.clone();
        if let (Some(server), Some(file)) = (account.and_then(|a| a.server.clone()), file) {
            // So the server does not list a device that is not there any more. Nobody waits for
            // a server that does not answer.
            let _ = thread::Builder::new()
                .name("knode-sync-sign-out".into())
                .spawn(move || server.sign_out(&file.device));
        }
        *lock_ignoring_poison(&self.inner) = Inner::default();
        Ok(())
    }

    /// Tries every space now.
    pub(crate) fn now(&self) -> Result<(), RpcError> {
        if lock_ignoring_poison(&self.inner).file.is_none() {
            return Err(not_set_up());
        }
        self.wake(Wake::Now);
        Ok(())
    }

    /// Brings the file of an attachment that is not on this device. Returns whether the carrier
    /// has it.
    pub(crate) fn fetch(self: &Arc<Self>, path: &Path, hash: &str) -> Result<bool, RpcError> {
        let account = self.account()?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        if !self.status().spaces.iter().any(|s| s.space == path) {
            return Err(failure(format!("{} does not sync here", path.display())));
        }
        let mut space = Space::open(&path)?;
        let there = account
            .engine()?
            .fetch_blob(&mut space, &*account.transport, hash)?;
        let missing = space.missing_blobs()?.len() as u64;
        if let Some(p) = lock_ignoring_poison(&self.inner)
            .progress
            .get_mut(&space.manifest().id)
        {
            p.missing_files = missing;
        }
        Ok(there)
    }

    // ---- people ----

    /// Works on a space that syncs here, while no round runs.
    fn on<T>(
        self: &Arc<Self>,
        path: &Path,
        act: impl FnOnce(&Engine, &mut Space, &dyn Transport) -> Result<T, SyncError>,
    ) -> Result<T, RpcError> {
        let account = self.account()?;
        let path = self.synced(path)?;
        let _work = self.turn()?;
        let mut space = Space::open(&path)?;
        let done = act(&account.engine()?, &mut space, &*account.transport)?;
        self.wake(Wake::Now);
        Ok(done)
    }

    /// The path of a space, if it syncs here.
    fn synced(&self, path: &Path) -> Result<PathBuf, RpcError> {
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        match self.status().spaces.iter().any(|s| s.space == path) {
            true => Ok(path),
            false => Err(failure(format!("{} does not sync here", path.display()))),
        }
    }

    fn server(self: &Arc<Self>) -> Result<Arc<HttpTransport>, RpcError> {
        let server = self.account()?.server.clone();
        server.ok_or_else(no_server)
    }

    /// Who is in a space. Asks the carrier when it can, and says what is known when it cannot.
    pub(crate) fn team(self: &Arc<Self>, path: &Path) -> Result<Team, RpcError> {
        let account = self.account()?;
        let path = self.synced(path)?;
        let engine = account.engine()?;
        let mut space = Space::open(&path)?;
        // A round that runs learns the same.
        if let Ok(_work) = self.work.try_lock() {
            match engine.refresh_people(&mut space, &*account.transport) {
                Err(SyncError::Team { .. }) | Ok(()) => {}
                Err(e) if e.is_temporary() => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Team {
            id: space.manifest().id.clone(),
            role: engine.my_role(&space)?.as_str().to_owned(),
            people: engine
                .people(&space)?
                .into_iter()
                .map(|p| TeamPerson {
                    account: p.account,
                    name: p.name,
                    code: p.code,
                    known_as: p.known_as,
                    role: p.role.map(|r| r.as_str().to_owned()),
                    waiting: p.standing == Standing::Waiting,
                    you: p.you,
                })
                .collect(),
        })
    }

    pub(crate) fn invite(
        self: &Arc<Self>,
        path: &Path,
        role: &str,
        expires_in: Option<i64>,
    ) -> Result<NewTeamInvite, RpcError> {
        let role = read_role(role)?;
        let (made, capture, paused_sources) = self.on(path, |engine, space, carrier| {
            let before = captures_now(space)?;
            let made = engine.invite(space, carrier, role, expires_in)?;
            let capture = match (before, captures_now(space)?) {
                (_, true) => InviteCapture::On,
                (true, false) => InviteCapture::Stopped,
                (false, false) => InviteCapture::Off,
            };
            let paused = match made.first {
                true => pause_all(space)?,
                false => Vec::new(),
            };
            Ok((made, capture, paused))
        })?;
        Ok(NewTeamInvite {
            link: made.link,
            invite: made.invite.into(),
            capture,
            paused_sources,
        })
    }

    pub(crate) fn invites(self: &Arc<Self>, path: &Path) -> Result<Vec<TeamInvite>, RpcError> {
        let account = self.account()?;
        let space = Space::open(self.synced(path)?)?;
        let found = account.engine()?.invites(&space, &*account.transport)?;
        Ok(found.into_iter().map(TeamInvite::from).collect())
    }

    pub(crate) fn cancel_invite(self: &Arc<Self>, path: &Path, id: &str) -> Result<(), RpcError> {
        let id = read_invite_name(id)
            .ok_or_else(|| RpcError::invalid_params("that is not the id of an invitation"))?;
        self.on(path, |engine, space, carrier| {
            engine.cancel_invite(space, carrier, &id)
        })
    }

    /// What an invitation is for. While sync is off only its server is known: an account there
    /// is what lets one ask.
    pub(crate) fn look_at_invite(self: &Arc<Self>, link: &str) -> Result<InviteLook, RpcError> {
        let link = InviteLink::parse(link)?;
        let mut look = InviteLook {
            server: link.server.clone(),
            invited: None,
        };
        if lock_ignoring_poison(&self.inner).file.is_some() {
            let account = self.account()?;
            let invited = account
                .engine()?
                .look_at_invite(&link, &*account.transport)?;
            look.invited = Some(invited.into());
        }
        Ok(look)
    }

    /// Accepts an invitation. While sync is off it opens an account on the server first, with
    /// `name` and the code of the invitation, and gives its recovery phrase.
    pub(crate) fn accept_invite(
        self: &Arc<Self>,
        link: &str,
        name: Option<&str>,
    ) -> Result<InviteAccepted, RpcError> {
        let link = InviteLink::parse(link)?;
        let mut phrase = None;
        if lock_ignoring_poison(&self.inner).file.is_none() {
            let name = name.ok_or_else(|| {
                RpcError::invalid_params("give a name: the others in the space see it")
            })?;
            let url = link.server.clone();
            let made = self.set_up(Carrier::Cloud { url }, name, Some(&link.code))?;
            phrase = Some(made.phrase);
        }
        let account = self.account()?;
        let accepted = account
            .engine()?
            .accept_invite(&link, &*account.transport)
            .map_err(RpcError::from)
            .map_err(|mut e| {
                if phrase.is_some() {
                    e.message.push_str(
                        ". Sync is on now with a new account: write its recovery phrase down",
                    );
                }
                e
            })?;
        Ok(InviteAccepted {
            invited: accepted.into(),
            phrase,
        })
    }

    pub(crate) fn let_in(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
        role: &str,
    ) -> Result<Team, RpcError> {
        let role = read_role(role)?;
        self.on(path, |engine, space, carrier| {
            engine.let_in(space, carrier, account, role)
        })?;
        self.team(path)
    }

    pub(crate) fn set_role(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
        role: &str,
    ) -> Result<Team, RpcError> {
        let role = read_role(role)?;
        self.on(path, |engine, space, carrier| {
            engine.set_role(space, carrier, account, role)
        })?;
        self.team(path)
    }

    pub(crate) fn remove_person(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
    ) -> Result<Team, RpcError> {
        if self.account()?.person.account_id() == account {
            return Err(RpcError::invalid_params(
                "that is you: use team.leave to leave the space",
            ));
        }
        self.on(path, |engine, space, carrier| {
            engine.remove_person(space, carrier, account)
        })?;
        self.team(path)
    }

    /// Locks what comes next with a new key.
    pub(crate) fn change_key(self: &Arc<Self>, path: &Path) -> Result<Team, RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.change_key(space, carrier)
        })?;
        self.team(path)
    }

    /// Leaves a space. Its copy stays on this device, does not sync any more and can be changed.
    pub(crate) fn leave(self: &Arc<Self>, path: &Path) -> Result<SyncStatus, RpcError> {
        self.on(path, |engine, space, carrier| engine.leave(space, carrier))?;
        self.remove(path)
    }

    pub(crate) fn pass_ownership(
        self: &Arc<Self>,
        path: &Path,
        account: &str,
    ) -> Result<Team, RpcError> {
        self.on(path, |engine, space, carrier| {
            engine.pass_ownership(space, carrier, account)
        })?;
        self.team(path)
    }

    /// Who made some changes, by the signature that brought them.
    pub(crate) fn authors(
        self: &Arc<Self>,
        path: &Path,
        changes: &[ChangeId],
    ) -> Result<Vec<ChangeAuthor>, RpcError> {
        let account = self.account()?;
        let space = Space::open(self.synced(path)?)?;
        let me = account.person.account_id();
        let found = account.engine()?.authors(&space, changes)?;
        Ok(found
            .into_iter()
            .map(|(change, account, name)| ChangeAuthor {
                change,
                you: account == me,
                account,
                name,
            })
            .collect())
    }

    // ---- links to one note ----

    pub(crate) fn share(
        self: &Arc<Self>,
        path: &Path,
        node: NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, RpcError> {
        let account = self.account()?;
        // The note need not be in a space that syncs: the link holds a copy of its text.
        let space = Space::open(path)?;
        let title = space
            .get_node(&node)?
            .ok_or(knode_format::Error::NotFound(node))?
            .title;
        let made = account
            .engine()?
            .share_note(&space, &*account.transport, &node, expires_in)?;
        let kept = KeptLink {
            id: made.id.clone(),
            title,
            space: path.to_owned(),
            node,
        };
        self.change_file(|file| file.links.push(kept))?;
        Ok(NewNoteLink {
            id: made.id,
            link: made.link,
        })
    }

    pub(crate) fn shared(self: &Arc<Self>) -> Result<Vec<NoteLink>, RpcError> {
        let account = self.account()?;
        let found = teams(&account)?.shared()?;
        let kept = lock_ignoring_poison(&self.inner)
            .file
            .as_ref()
            .map(|f| f.links.clone())
            .unwrap_or_default();
        Ok(found
            .into_iter()
            .map(|link| {
                let kept = kept.iter().find(|k| k.id == link.id);
                NoteLink {
                    title: kept.map(|k| k.title.clone()),
                    space: kept.map(|k| k.space.clone()),
                    node: kept.map(|k| k.node),
                    id: link.id,
                    created_at: link.created_at,
                    expires_at: link.expires_at,
                }
            })
            .collect())
    }

    pub(crate) fn unshare(self: &Arc<Self>, id: &str) -> Result<(), RpcError> {
        let account = self.account()?;
        teams(&account)?.unshare(id)?;
        self.change_file(|file| file.links.retain(|l| l.id != id))
    }

    // ---- the account on a server ----

    pub(crate) fn devices(self: &Arc<Self>) -> Result<Vec<SyncDevice>, RpcError> {
        let found = self.server()?.devices()?;
        Ok(found
            .into_iter()
            .map(|d| SyncDevice {
                id: d.id,
                name: d.name,
                created_at: d.created_at,
                last_seen_at: d.last_seen_at,
                current: d.current,
            })
            .collect())
    }

    pub(crate) fn sign_out(self: &Arc<Self>, device: &str) -> Result<(), RpcError> {
        let here = self.status().device;
        if here.as_deref() == Some(device) {
            return Err(RpcError::invalid_params(
                "that is this device: use sync.stop to stop sync here",
            ));
        }
        Ok(self.server()?.sign_out(device)?)
    }

    /// The name the others see, after changing it if there is a new one.
    pub(crate) fn name(self: &Arc<Self>, new: Option<&str>) -> Result<String, RpcError> {
        let server = self.server()?;
        if let Some(new) = new {
            server.rename_me(new)?;
        }
        Ok(server.my_name()?)
    }

    fn progress(&self, id: &str, change: impl FnOnce(&mut Progress)) {
        let mut inner = lock_ignoring_poison(&self.inner);
        change(inner.progress.entry(id.to_owned()).or_default());
    }
}

fn read_role(role: &str) -> Result<Role, RpcError> {
    Role::parse(role).ok_or_else(|| {
        RpcError::invalid_params(format!(
            "{role:?} is not a role: owner, admin, editor or reader"
        ))
    })
}

fn teams(account: &Account) -> Result<&dyn Teams, RpcError> {
    account.transport.teams().ok_or_else(no_server)
}

fn no_server() -> RpcError {
    failure("this needs a server: sync goes through a folder on this device")
        .with_kind("team_no_teams")
}

/// A space the worker keeps open between rounds.
struct Open {
    space: Space,
    /// The manifest when it was last read: a rename changes nothing else.
    manifest: Option<std::time::SystemTime>,
    failures: u32,
    next: Instant,
    due: bool,
    checked: Instant,
}

fn manifest_time(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path.join(MANIFEST_FILE))
        .and_then(|m| m.modified())
        .ok()
}

impl SyncTask {
    /// Starts the worker. While sync is not set up it only waits to be told that it is.
    pub(crate) fn start(
        state: Arc<State>,
        home: PathBuf,
        options: SyncOptions,
    ) -> io::Result<Self> {
        let secrets = options
            .secrets
            .clone()
            .unwrap_or_else(|| Arc::from(crate::sources::source_key_store(&home)));
        let (wake, woken) = channel();
        let mut inner = Inner::default();
        let read = match std::fs::read(home.join(SYNC_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        match read {
            Ok(file) => inner.file = file,
            Err(e) => {
                eprintln!("Knode Service: {SYNC_FILE} cannot be read: {e}");
                inner.damaged = Some(format!(
                    "{} cannot be read, so nothing syncs: {e}. Write the recovery phrase down, \
                     stop sync and join again with it",
                    home.join(SYNC_FILE).display()
                ));
            }
        }
        let runtime = Arc::new(SyncRuntime {
            home,
            options,
            secrets,
            inner: Mutex::new(inner),
            work: Mutex::new(()),
            interrupt: Arc::default(),
            wake: Mutex::new(wake),
            generation: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
        });
        state.set_sync(Some(runtime.clone()));
        let thread = {
            let runtime = runtime.clone();
            thread::Builder::new()
                .name("knode-sync".into())
                .spawn(move || work(&state, &runtime, &woken))?
        };
        Ok(SyncTask { runtime, thread })
    }

    /// Stops the worker. A round that waits for a slow carrier is not waited for longer than
    /// a few seconds: what it was writing is in one transaction.
    pub(crate) fn stop(self) {
        self.runtime.stopping.store(true, Ordering::SeqCst);
        self.runtime.interrupt.store(true, Ordering::SeqCst);
        self.runtime.wake(Wake::Stop);
        let end = Instant::now() + STOP_WAIT;
        while !self.thread.is_finished() {
            if Instant::now() > end {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.thread.join();
    }
}

fn work(state: &State, runtime: &Arc<SyncRuntime>, woken: &Receiver<Wake>) {
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut engine: Option<(u64, Engine)> = None;
    let mut account_retry = (0u32, Instant::now());
    loop {
        let set_up = lock_ignoring_poison(&runtime.inner)
            .file
            .as_ref()
            .is_some_and(|f| !f.spaces.is_empty());
        let mut wakes = Vec::new();
        if set_up {
            match woken.recv_timeout(runtime.options.every) {
                Ok(wake) => wakes.push(wake),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            open.clear();
            match woken.recv() {
                Ok(wake) => wakes.push(wake),
                Err(_) => return,
            }
        }
        wakes.extend(woken.try_iter());
        if wakes.iter().any(|w| matches!(w, Wake::Stop)) || runtime.stopping.load(Ordering::SeqCst)
        {
            return;
        }
        let now = wakes.iter().any(|w| matches!(w, Wake::Now));
        let remote = wakes.iter().any(|w| matches!(w, Wake::Remote));

        let entries = lock_ignoring_poison(&runtime.inner)
            .file
            .as_ref()
            .map(|f| f.spaces.clone())
            .unwrap_or_default();
        open.retain(|id, o| {
            entries
                .iter()
                .any(|e| e.id == *id && e.path == o.space.path())
        });
        if entries.is_empty() || (!now && Instant::now() < account_retry.1) {
            continue;
        }
        let account = match runtime.account() {
            Ok(account) => {
                account_retry = (0, Instant::now());
                lock_ignoring_poison(&runtime.inner).error = None;
                account
            }
            Err(e) => {
                account_retry = (
                    account_retry.0 + 1,
                    Instant::now() + wait_after(&runtime.options, account_retry.0),
                );
                lock_ignoring_poison(&runtime.inner).error = Some(e.message);
                continue;
            }
        };
        let generation = runtime.generation.load(Ordering::SeqCst);
        if engine.as_ref().is_none_or(|(g, _)| *g != generation) {
            match account.worker() {
                Ok(made) => engine = Some((generation, made)),
                Err(e) => {
                    lock_ignoring_poison(&runtime.inner).error = Some(e.to_string());
                    continue;
                }
            }
        }
        let Some((_, engine)) = engine.as_mut() else {
            continue;
        };
        for entry in entries {
            if runtime.stopping.load(Ordering::SeqCst) {
                return;
            }
            let _work = lock_ignoring_poison(&runtime.work);
            // Whoever interrupted the last one has had their turn.
            runtime.interrupt.store(false, Ordering::SeqCst);
            if runtime.stopping.load(Ordering::SeqCst) {
                return;
            }
            // It may have stopped syncing since the list was made.
            if !runtime.status().spaces.iter().any(|s| s.id == entry.id) {
                continue;
            }
            one(
                state, runtime, &account, engine, &mut open, &entry, now, remote,
            );
        }
    }
}

fn wait_after(options: &SyncOptions, failures: u32) -> Duration {
    options
        .backoff
        .saturating_mul(1 << failures.min(16))
        .min(options.max_backoff)
}

/// Looks at one space, and runs a round when there is a reason to.
#[allow(clippy::too_many_arguments)]
fn one(
    state: &State,
    runtime: &SyncRuntime,
    account: &Account,
    engine: &mut Engine,
    open: &mut HashMap<String, Open>,
    entry: &Entry,
    now: bool,
    remote: bool,
) {
    let id = &entry.id;
    // Another package may be at the path now.
    let same = |o: &Open| manifest_id(&entry.path).as_deref() == Some(&o.space.manifest().id);
    if open.get(id).is_some_and(|o| !same(o)) {
        open.remove(id);
    }
    if !open.contains_key(id) {
        match open_space(entry) {
            Ok(space) => {
                open.insert(
                    id.clone(),
                    Open {
                        space,
                        manifest: None,
                        failures: 0,
                        next: Instant::now(),
                        due: true,
                        checked: Instant::now(),
                    },
                );
            }
            Err(message) => {
                runtime.progress(id, |p| {
                    p.state = Some(SyncState::Failed);
                    p.error = Some(message);
                });
                return;
            }
        }
    }
    let Some(o) = open.get_mut(id) else { return };
    let manifest = manifest_time(&entry.path);
    o.due |= now || remote || manifest != o.manifest || o.space.has_local_changes().unwrap_or(true);
    if !o.due || (!now && Instant::now() < o.next) {
        return;
    }
    runtime.progress(id, |p| p.state = Some(SyncState::Syncing));
    if o.checked.elapsed() >= START_OVER {
        o.checked = Instant::now();
        let _ = engine.start_over(&mut o.space, &*account.transport);
    }
    let mark = last_change(&o.space).unwrap_or(0);
    let name = state_name(&entry.path);
    let alone = o.space.capture_among_others().is_ok_and(|o| o.is_none());
    let done = engine.sync(&mut o.space, &*account.transport);
    if alone && o.space.capture_among_others().is_ok_and(|o| o.is_some()) {
        // Someone came in, invited from another device.
        if let Err(e) = pause_all(&mut o.space) {
            eprintln!("Knode Service: {}: {e}", entry.path.display());
        }
        state.reroute(&o.space);
    }
    // Even a round that failed may have applied something before.
    announce(state, &entry.path, &o.space, mark, name.as_deref());
    let (to_send, waiting) = o.space.sync_waiting().unwrap_or_default();
    let missing = o.space.missing_blobs().map_or(0, |m| m.len() as u64);
    match done {
        Ok(report) => {
            o.failures = 0;
            o.next = Instant::now();
            o.due = false;
            o.manifest = manifest;
            let mut refused: Vec<String> = report
                .refused
                .iter()
                .map(|r| format!("update {} of device {}: {}", r.seq, r.device, r.reason))
                .collect();
            refused.extend(
                report
                    .files_refused
                    .iter()
                    .map(|(hash, reason)| format!("file {hash}: {reason}")),
            );
            refused.truncate(10);
            let still_refused = Engine::has_refused(&o.space).unwrap_or(true);
            let role = engine.my_role(&o.space).ok();
            let people_waiting = engine.people(&o.space).map_or(0, |people| {
                people
                    .iter()
                    .filter(|p| p.standing == Standing::Waiting)
                    .count() as u64
            });
            let snapshot_waits = Engine::has_snapshot_refused(&o.space).unwrap_or(false);
            let kept_notes = o.space.sync_kept().unwrap_or_default();
            let kept_notes = kept_notes
                .into_iter()
                .map(|(id, title)| KeptNote { id, title })
                .collect();
            let names = match report.keys_missing.is_empty() {
                true => Vec::new(),
                false => engine.people(&o.space).unwrap_or_default(),
            };
            let keys_missing: Vec<MissingKey> = report
                .keys_missing
                .iter()
                .map(|key| MissingKey {
                    epoch: key.epoch,
                    name: names
                        .iter()
                        .find(|p| p.account == key.made_by)
                        .map(|p| p.name.clone())
                        .unwrap_or_default(),
                    made_by: key.made_by.clone(),
                })
                .collect();
            runtime.progress(id, |p| {
                p.keys_missing = keys_missing;
                p.error = None;
                p.error_kind = None;
                p.role = role.map(|r| r.as_str().to_owned());
                p.people_waiting = people_waiting;
                p.kept_here = report.kept_here;
                p.synced_at = Some(now_ms());
                p.to_send = to_send;
                p.waiting = waiting;
                p.missing = report.missing;
                p.missing_files = missing;
                p.kept_notes = kept_notes;
                p.left_out = report.left_out;
                p.snapshot_refused = report.snapshot_refused.or(p.snapshot_refused.take());
                if !snapshot_waits {
                    p.snapshot_refused = None;
                }
                // A quiet round does not hide what an earlier one refused until it is tried
                // again.
                if !refused.is_empty() || report.received > 0 || !still_refused {
                    p.refused = refused;
                }
                let whole =
                    p.waiting + p.missing == 0 && p.refused.is_empty() && p.keys_missing.is_empty();
                p.state = Some(match whole {
                    true => SyncState::UpToDate,
                    false => SyncState::Incomplete,
                });
            });
        }
        // It goes on after whoever asked for it.
        Err(SyncError::Stopped) => runtime.progress(id, |p| p.state = Some(SyncState::Waiting)),
        Err(e) => {
            let wait = wait_after(&runtime.options, o.failures).max(e.wait().unwrap_or_default());
            o.failures += 1;
            o.next = Instant::now() + wait;
            let state = if e.is_temporary() {
                SyncState::Offline
            } else {
                SyncState::Failed
            };
            let e = RpcError::from(e);
            runtime.progress(id, |p| {
                p.state = Some(state);
                p.error_kind = e.kind().map(str::to_owned);
                p.error = Some(e.message);
                p.to_send = to_send;
                p.waiting = waiting;
                p.missing_files = missing;
            });
        }
    }
}

/// Whether at `path` there is only what [`SyncRuntime::bring`] makes first: a space with that id
/// and nothing in it.
fn is_left_empty(path: &Path, id: &str) -> bool {
    manifest_id(path).as_deref() == Some(id)
        && Space::open(path).is_ok_and(|space| {
            space.sync_device().is_ok_and(|d| d.is_none())
                && space.recent(1).is_ok_and(|n| n.is_empty())
                && space.changes(1, None).is_ok_and(|c| c.is_empty())
        })
}

fn manifest_id(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path.join(MANIFEST_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(value["id"].as_str()?.to_owned())
}

fn state_name(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path.join(MANIFEST_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(value["name"].as_str()?.to_owned())
}

fn open_space(entry: &Entry) -> Result<Space, String> {
    let space = Space::open(&entry.path).map_err(|e| e.to_string())?;
    if space.manifest().id != entry.id {
        return Err(format!(
            "the space at {} is not the one that syncs",
            entry.path.display()
        ));
    }
    match space.sync_device() {
        Ok(Some(_)) => Ok(space),
        Ok(None) => Err("sync is off inside the space: stop syncing it and add it again".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Tells the clients, the index and the live Markdown folder what a round wrote.
fn announce(state: &State, path: &Path, synced: &Space, mark: ChangeId, name: Option<&str>) {
    let Some(shared) = state.open_space(path) else {
        return;
    };
    let mut shared = lock_ignoring_poison(&shared);
    let new_name = state_name(path);
    if new_name.as_deref() != name
        && let Some(new_name) = new_name
    {
        if let Err(e) = shared.rename(&new_name) {
            eprintln!("Knode Service: {}: {e}", path.display());
        }
        state.notify_space(&shared, SpaceEventKind::Renamed, |e| {
            e.name = Some(new_name.clone());
        });
    }
    if last_change(synced).unwrap_or(mark) == mark {
        return;
    }
    if let Err(e) = state.notify_since(&shared, mark) {
        eprintln!("Knode Service: {}: {}", path.display(), e.message);
    }
    for (kind, subject) in changed_parts(&shared, mark).unwrap_or_default() {
        state.notify_space(&shared, kind, |e| match kind {
            SpaceEventKind::Settings => e.key = Some(subject.clone()),
            SpaceEventKind::Folders => e.folder = Some(subject.clone()),
            SpaceEventKind::LinkKinds => e.link_kind = Some(subject.clone()),
            SpaceEventKind::Views => e.view = Some(subject.clone()),
            SpaceEventKind::Renamed => {}
        });
    }
}

/// The settings, folders, kinds of link and views the changes after `mark` wrote.
fn changed_parts(space: &Space, mark: ChangeId) -> Result<Vec<(SpaceEventKind, String)>, RpcError> {
    let mut parts = Vec::new();
    let mut before = None;
    loop {
        let page = space.changes(200, before)?;
        let Some(last) = page.last() else { break };
        before = Some(last.id);
        let old = last.id <= mark;
        for change in page.into_iter().filter(|c| c.id > mark) {
            let kind = match change.action.as_str() {
                actions::SETTINGS_SET => SpaceEventKind::Settings,
                actions::FOLDER_SET | actions::FOLDER_REMOVE => SpaceEventKind::Folders,
                actions::LINK_KIND_SET | actions::LINK_KIND_REMOVE => SpaceEventKind::LinkKinds,
                actions::VIEW_SET | actions::VIEW_REMOVE => SpaceEventKind::Views,
                _ => continue,
            };
            if !parts.contains(&(kind, change.subject.clone())) {
                parts.push((kind, change.subject));
            }
        }
        if old {
            break;
        }
    }
    parts.reverse();
    Ok(parts)
}

//! Sync of spaces between a person's devices, run by Knode Service: which carrier takes the
//! encrypted updates, which spaces travel and how each one is doing. The work itself is
//! [`knode_sync::Engine`]'s.
//!
//! A device can have several carriers at once, such as iCloud or a folder for the person's own
//! notes and a server for those of a team, and each space goes through one. `sync.json` in the
//! Knode home says the carriers and their spaces. The secret of the person, one for all of them,
//! is only in the system's credential store. Without that file no thread asks anything and no
//! space notes its changes.

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use knode_format::{NodeId, Space};
use knode_sync::keys::{Person, account_code};
use knode_sync::links::LinkScope;
use knode_sync::log::LogError;
use knode_sync::teams::InviteLink;
use knode_sync::{SyncError, Teams, TransportError};
use serde::{Deserialize, Serialize};

use crate::keys::{KeyStore, write_private};
use crate::protocol::{RpcError, codes};
use crate::server::{State, lock_ignoring_poison};
use crate::team::{
    CloudStorage, InviteAccepted, InviteLook, NewNoteLink, NoteLink, SpaceLinkContents,
};

use lane::links::KeptLink;
pub(crate) use lane::manifest_id;
use lane::{Account, Lane};

mod lane;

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
    /// The space is not on the carrier any more for this person: an owner deleted it, or they were
    /// taken out, as `error_kind` says. The copy stays and does not sync.
    Gone,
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
    /// The id of the carrier it goes through.
    pub carrier: String,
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
    /// Updates this device sent that are not in the carrier any more. What they had is sent again
    /// in a while.
    #[serde(default)]
    pub lost: u64,
    /// Attached files that are not on this device yet: `sync.fetch` brings one.
    #[serde(default)]
    pub missing_files: u64,
    /// Updates that were not applied because their signature, their author or their content was
    /// wrong, and files the carrier would not take, with the reason. The first ten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
    /// Notes someone erased for good on another device and the person had written in: what this
    /// device had of each is in Recently Deleted, only here, for 30 days. `sync.kept_seen` takes
    /// them off the list.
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
    /// Its id in Recently Deleted.
    pub id: NodeId,
    /// Its title.
    pub title: String,
}

/// A carrier of this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCarrier {
    /// What names it on this device.
    pub id: String,
    /// What it is.
    #[serde(flatten)]
    pub carrier: Carrier,
    /// The person, as it knows them. The same for all: it comes from the recovery phrase.
    pub account: String,
    /// The id of this device there.
    pub device: String,
    /// What keeps every space from syncing through it, such as a secret that cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The short code of `error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    /// How many read-only links made on this device work there, as far as it knows, with those
    /// that wait to end. Once the carrier is removed they cannot be ended from here.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub links: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// How sync is set up on this device: the answer of `sync.status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatus {
    /// The person, as their devices and the carriers know them. `None` when sync is not set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The part of the account that others compare with what they see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Why nothing syncs: the file that says how cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What carries the updates. Empty when sync is not set up.
    #[serde(default)]
    pub carriers: Vec<SyncCarrier>,
    /// The spaces that sync here, of every carrier.
    #[serde(default)]
    pub spaces: Vec<SyncedSpace>,
    /// Whether sync is off and the recovery phrase is still on this device: `sync.set_up` uses
    /// it, `sync.phrase` shows it and only `sync.stop` forgets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub phrase_kept: bool,
    /// In the answer of `sync.stop` and `sync.remove_carrier`: how many read-only links made on
    /// this device go on working, and cannot be ended from it any more.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub links_left: usize,
}

/// A space of the person, as the carrier has it: an item of `sync.spaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedSpace {
    /// The id every device knows it by.
    pub id: String,
    /// The id of the carrier that has it.
    pub carrier: String,
    /// Its name when it was added.
    pub name: String,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`.
    pub role: String,
    /// Whether the person accepted an invitation to it and nobody has let them in yet; then it
    /// has no name and no role.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// Whether the person waited and an owner or an admin said no, in the last 30 days. It has
    /// no name and no role either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refused: bool,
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
    /// The 24 words that open the person's spaces on another device, when this is the first
    /// carrier. Whoever has them reads everything, and nobody can give them back when they are
    /// lost. Another carrier uses the ones there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phrase: Option<String>,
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

/// The shape of `sync.json`.
const VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct File {
    version: u32,
    account: String,
    carriers: Vec<Held>,
}

/// A carrier in `sync.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Held {
    id: String,
    #[serde(flatten)]
    carrier: Carrier,
    device: String,
    #[serde(default)]
    spaces: Vec<Entry>,
    /// What each read-only link shows: the server only knows its id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    links: Vec<KeptLink>,
    /// The links that show a whole space. Apart, because the versions before them read no `links`
    /// without a node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    space_links: Vec<KeptLink>,
}

#[derive(Default)]
struct Kept {
    file: Option<File>,
    /// Why `sync.json` could not be read, when it is there. Sync was on then, and its account
    /// is not replaced.
    damaged: Option<String>,
}

/// What the carriers have in common.
struct Shared {
    home: PathBuf,
    options: SyncOptions,
    secrets: Arc<dyn KeyStore>,
    kept: Mutex<Kept>,
    /// Whether the key store has a phrase, once it was asked.
    phrase_kept: Mutex<Option<bool>>,
}

impl Shared {
    fn path(&self) -> PathBuf {
        self.home.join(SYNC_FILE)
    }

    fn save(&self, file: Option<&File>) -> Result<(), RpcError> {
        let done = match file {
            Some(file) => serde_json::to_vec_pretty(file)
                .map_err(io::Error::other)
                .and_then(|text| write_private(&self.path(), &text)),
            None => match std::fs::remove_file(self.path()) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        Ok(done.map_err(knode_format::Error::from)?)
    }

    fn file(&self) -> Option<File> {
        lock_ignoring_poison(&self.kept).file.clone()
    }

    fn held(&self, id: &str) -> Option<Held> {
        let kept = lock_ignoring_poison(&self.kept);
        let mut held = kept.file.iter().flat_map(|f| &f.carriers);
        held.find(|h| h.id == id).cloned()
    }

    /// Changes what the file says of a carrier, if it is still there.
    fn change(&self, id: &str, change: impl FnOnce(&mut Held)) -> Result<(), RpcError> {
        let mut kept = lock_ignoring_poison(&self.kept);
        let mut file = kept.file.clone().ok_or_else(not_set_up)?;
        let held = file.carriers.iter_mut().find(|h| h.id == id);
        change(held.ok_or_else(|| no_carrier(id))?);
        self.save(Some(&file))?;
        kept.file = Some(file);
        Ok(())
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

    /// The person of the phrase that is kept, also when no file says that sync is set up.
    fn kept_person(&self) -> Result<Option<Person>, RpcError> {
        let phrase = self
            .secrets
            .get(SECRET)
            .map_err(|e| failure(format!("the secret of sync cannot be read: {e}")))?;
        *lock_ignoring_poison(&self.phrase_kept) = Some(phrase.is_some());
        Ok(match phrase {
            Some(phrase) => Some(Person::from_phrase(&phrase).map_err(SyncError::from)?),
            None => None,
        })
    }

    fn keep_person(&self, person: &Person) -> Result<(), RpcError> {
        self.secrets
            .set(SECRET, &person.phrase())
            .map_err(|e| failure(format!("the secret of sync cannot be kept: {e}")))?;
        *lock_ignoring_poison(&self.phrase_kept) = Some(true);
        Ok(())
    }

    /// Whether the phrase is still here although sync is off. Asks the key store once.
    fn has_phrase(&self) -> bool {
        let known = *lock_ignoring_poison(&self.phrase_kept);
        known.unwrap_or_else(|| self.kept_person().is_ok_and(|person| person.is_some()))
    }

    /// The person, if the secret is still that of the file.
    fn person(&self) -> Result<Person, RpcError> {
        let account = {
            let kept = lock_ignoring_poison(&self.kept);
            if let Some(why) = &kept.damaged {
                return Err(failure(why));
            }
            let file = kept.file.as_ref().ok_or_else(not_set_up)?;
            file.account.clone()
        };
        let person = self.read_person()?;
        if person.account_id() != account {
            return Err(failure(
                "the secret of sync belongs to another account: stop sync and join again with the \
                 recovery phrase",
            ));
        }
        Ok(person)
    }
}

/// The sync of one Knode home: its carriers, and which space goes through which.
pub(crate) struct SyncRuntime {
    shared: Arc<Shared>,
    /// To start the thread of a new carrier.
    state: Weak<State>,
    lanes: Mutex<Vec<Arc<Lane>>>,
    /// Carriers that were stopped. One that is slow may still have a space open for a while.
    ended: Mutex<Vec<Weak<Lane>>>,
    /// Held while a carrier is added.
    adding: Mutex<()>,
    /// The spaces that are being added, by id: one goes to one carrier at a time.
    claimed: Mutex<HashSet<String>>,
}

/// The right to say which carrier a space goes through.
struct Claim<'a>(&'a SyncRuntime, String);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        lock_ignoring_poison(&self.0.claimed).remove(&self.1);
    }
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
            SyncError::Log(LogError::Newer(_)) => "sync_update_needed".into(),
            SyncError::Log(_) => "sync_log".into(),
            SyncError::Gone => "sync_gone".into(),
            SyncError::Deleted => "sync_space_deleted".into(),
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

fn no_carrier(id: &str) -> RpcError {
    failure(format!(
        "no carrier of this device has the id {id:?}: see sync.status"
    ))
    .with_kind("sync_no_carrier")
}

fn other_phrase() -> RpcError {
    failure(
        "that is not the recovery phrase of this device, and one phrase opens all its carriers: \
         leave it out to use the one there is, or stop sync first",
    )
    .with_kind("sync_other_phrase")
}

fn phrase_kept() -> RpcError {
    failure(
        "this device still keeps another recovery phrase, and it may be the only copy: write it \
         down, then stop sync, which forgets it, and try again. Leave the phrase out to use the \
         one there is",
    )
    .with_kind("sync_phrase_kept")
}

fn same_carrier(a: &Carrier, b: &Carrier) -> bool {
    let real = |path: &PathBuf| std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
    match (a, b) {
        (Carrier::Folder { path: a }, Carrier::Folder { path: b }) => real(a) == real(b),
        _ => a == b,
    }
}

impl fmt::Display for Carrier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Carrier::Folder { path } => write!(f, "the folder {}", path.display()),
            Carrier::Cloud { url } => write!(f, "the server {url}"),
        }
    }
}

/// The one thing a carrier is told about the device: it is not worth more than that.
pub(crate) fn device_name() -> &'static str {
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

fn no_server() -> RpcError {
    failure("this needs a server: sync goes through a folder on this device")
        .with_kind("team_no_teams")
}

impl SyncRuntime {
    /// Reads `sync.json` and starts a thread for each carrier. While sync is not set up there is
    /// none.
    pub(crate) fn start(
        state: &Arc<State>,
        home: PathBuf,
        options: SyncOptions,
    ) -> io::Result<Arc<Self>> {
        let secrets = options
            .secrets
            .clone()
            .unwrap_or_else(|| Arc::from(crate::sources::source_key_store(&home)));
        let mut kept = Kept::default();
        let read = match std::fs::read(home.join(SYNC_FILE)) {
            Ok(bytes) => match serde_json::from_slice::<File>(&bytes) {
                Ok(file) if file.version != VERSION => Err(format!(
                    "it is of another version of Knode, {}",
                    file.version
                )),
                Ok(file) => Ok(Some(file)),
                Err(e) => Err(e.to_string()),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        match read {
            Ok(file) => kept.file = file,
            Err(e) => {
                eprintln!("Knode Service: {SYNC_FILE} cannot be read: {e}");
                kept.damaged = Some(format!(
                    "{} cannot be read, so nothing syncs: {e}. Write the recovery phrase down, \
                     stop sync and join again with it",
                    home.join(SYNC_FILE).display()
                ));
            }
        }
        let held = kept.file.iter().flat_map(|f| f.carriers.clone());
        let held: Vec<Held> = held.collect();
        let shared = Arc::new(Shared {
            home,
            options,
            secrets,
            kept: Mutex::new(kept),
            phrase_kept: Mutex::default(),
        });
        let mut lanes = Vec::new();
        for held in &held {
            lanes.push(Lane::start(state.clone(), shared.clone(), held, None)?);
        }
        let runtime = Arc::new(SyncRuntime {
            shared,
            state: Arc::downgrade(state),
            lanes: Mutex::new(lanes),
            ended: Mutex::default(),
            adding: Mutex::default(),
            claimed: Mutex::default(),
        });
        state.set_sync(Some(runtime.clone()));
        // The service may have stopped after something was erased and before its links were noted.
        let spaces = runtime.shared.spaces_of_links();
        if !spaces.is_empty() {
            let runtime = runtime.clone();
            thread::Builder::new()
                .name("knode-links".into())
                .spawn(move || {
                    for space in spaces.iter().filter_map(|path| Space::open(path).ok()) {
                        runtime.erased(&space);
                    }
                })?;
        }
        Ok(runtime)
    }

    /// Ends the threads. A round that waits for a slow carrier is not waited for longer than a
    /// few seconds: what it was writing is in one transaction.
    pub(crate) fn shut_down(&self) {
        let lanes = self.lanes();
        for lane in &lanes {
            lane.halt();
        }
        let end = Instant::now() + STOP_WAIT;
        for lane in &lanes {
            lane.wait(end);
        }
    }

    fn lanes(&self) -> Vec<Arc<Lane>> {
        lock_ignoring_poison(&self.lanes).clone()
    }

    /// Whether sync is set up, or why it cannot be told.
    fn check_set_up(&self) -> Result<(), RpcError> {
        let kept = lock_ignoring_poison(&self.shared.kept);
        match &*kept {
            Kept {
                damaged: Some(why), ..
            } => Err(failure(why)),
            Kept { file: None, .. } => Err(not_set_up()),
            _ => Ok(()),
        }
    }

    /// The carrier with an id, or the only one there is. `servers` leaves folders out.
    fn choose(&self, id: Option<&str>, servers: bool) -> Result<Arc<Lane>, RpcError> {
        self.check_set_up()?;
        let lanes = self.lanes();
        if let Some(id) = id {
            let found = lanes.into_iter().find(|l| l.id == id);
            return found.ok_or_else(|| no_carrier(id));
        }
        let mut lanes: Vec<_> = lanes
            .into_iter()
            .filter(|l| !servers || l.is_server())
            .collect();
        match lanes.len() {
            0 => Err(no_server()),
            1 => Ok(lanes.remove(0)),
            _ => {
                let names: Vec<String> = lanes
                    .iter()
                    .map(|l| format!("{} is {}", l.id, l.carrier))
                    .collect();
                Err(failure(format!(
                    "say which carrier, by its id: {}",
                    names.join(", ")
                ))
                .with_kind("sync_which_carrier"))
            }
        }
    }

    /// The servers of this device, with their addresses.
    pub(crate) fn servers(&self) -> Vec<(String, Arc<Lane>)> {
        let lanes = self.lanes().into_iter();
        lanes
            .filter_map(|lane| match &lane.carrier {
                Carrier::Cloud { url } => Some((url.clone(), lane.clone())),
                Carrier::Folder { .. } => None,
            })
            .collect()
    }

    /// The account this device syncs with, or whose phrase it keeps.
    pub(crate) fn account(&self) -> Result<Option<String>, RpcError> {
        let kept = {
            let kept = lock_ignoring_poison(&self.shared.kept);
            if let Some(why) = &kept.damaged {
                return Err(failure(why));
            }
            kept.file.as_ref().map(|file| file.account.clone())
        };
        match kept {
            Some(account) => Ok(Some(account)),
            None => Ok(self.shared.kept_person()?.map(|p| p.account_id())),
        }
    }

    fn with_space(&self, is_it: impl Fn(&Entry) -> bool) -> Option<Arc<Lane>> {
        let mut lanes = self.lanes().into_iter();
        lanes.find(|l| l.entries().iter().any(&is_it))
    }

    /// The carrier a space of this device goes through.
    pub(crate) fn of(&self, path: &Path) -> Result<Arc<Lane>, RpcError> {
        self.check_set_up()?;
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        match self.with_space(|e| e.path == real) {
            Some(lane) => Ok(lane),
            None if !real.exists() => Err(knode_format::Error::NotASpace(real).into()),
            None => Err(failure(format!("{} does not sync here", path.display()))),
        }
    }

    pub(crate) fn status(&self) -> SyncStatus {
        let (file, damaged) = {
            let kept = lock_ignoring_poison(&self.shared.kept);
            (kept.file.clone(), kept.damaged.clone())
        };
        let Some(file) = file else {
            return SyncStatus {
                phrase_kept: self.shared.has_phrase(),
                error: damaged,
                ..SyncStatus::default()
            };
        };
        let lanes = self.lanes();
        let (mut carriers, mut spaces) = (Vec::new(), Vec::new());
        for held in file.carriers {
            let lane = lanes.iter().find(|l| l.id == held.id);
            let links = held.links_left();
            for entry in held.spaces {
                let p = lane.map(|l| l.progress_of(&entry.id)).unwrap_or_default();
                spaces.push(SyncedSpace {
                    id: entry.id,
                    space: entry.path,
                    carrier: held.id.clone(),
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
                    lost: p.lost,
                    missing_files: p.missing_files,
                    refused: p.refused,
                    kept_notes: p.kept_notes,
                    left_out: p.left_out,
                    snapshot_refused: p.snapshot_refused,
                    keys_missing: p.keys_missing,
                });
            }
            let (error, error_kind) = lane.and_then(|l| l.error()).unzip();
            carriers.push(SyncCarrier {
                id: held.id,
                carrier: held.carrier,
                account: file.account.clone(),
                device: held.device,
                error,
                error_kind: error_kind.flatten(),
                links,
            });
        }
        SyncStatus {
            code: Some(account_code(&file.account)),
            account: Some(file.account),
            error: None,
            carriers,
            spaces,
            phrase_kept: false,
            links_left: 0,
        }
    }

    /// Adds a carrier with a new account on it. The first one makes the recovery phrase; the
    /// others go by the one there is.
    pub(crate) fn set_up(
        &self,
        carrier: Carrier,
        name: &str,
        invite: Option<&str>,
    ) -> Result<SyncSetUp, RpcError> {
        let register = |account: &Account| {
            if let Some(server) = &account.server {
                server.register(name, invite)?;
            }
            Ok(())
        };
        let phrase = self.add_carrier(carrier, None, true, register)?;
        Ok(SyncSetUp {
            phrase,
            status: self.status(),
        })
    }

    /// Adds a carrier that knows the person of the recovery phrase already. The phrase can be left
    /// out when this device has it.
    pub(crate) fn join(
        &self,
        carrier: Carrier,
        phrase: Option<&str>,
    ) -> Result<SyncStatus, RpcError> {
        let person = match phrase {
            Some(phrase) => Some(Person::from_phrase(phrase).map_err(SyncError::from)?),
            None => None,
        };
        self.add_carrier(carrier, person, false, |account| {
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

    /// Returns the recovery phrase when sync was off.
    fn add_carrier(
        &self,
        carrier: Carrier,
        given: Option<Person>,
        make: bool,
        check: impl FnOnce(&Account) -> Result<(), RpcError>,
    ) -> Result<Option<String>, RpcError> {
        check_carrier(&carrier)?;
        let was_given = given.is_some();
        let (before, person) = self.person_for(given, make)?;
        let mut held = Held {
            id: ulid::Ulid::generate().to_string(),
            carrier,
            device: ulid::Ulid::generate().to_string(),
            spaces: Vec::new(),
            links: Vec::new(),
            space_links: Vec::new(),
        };
        let account_id = person.account_id();
        let words = person.phrase();
        // From here on it may wait for a server that does not answer, so it holds nothing that
        // another carrier needs.
        let account = Account::connect(&self.shared, &held.carrier, person, &held.device)?;
        if let Some(server) = &account.server {
            // As the links of its invitations write it.
            held.carrier = Carrier::Cloud {
                url: Teams::address(&**server).to_owned(),
            };
        }
        let exists = |there: &Held| {
            let why = format!("this device already syncs through {}", there.carrier);
            failure(why).with_kind("sync_carrier_exists")
        };
        let mut there = before.iter().flat_map(|f| &f.carriers);
        if let Some(there) = there.find(|h| same_carrier(&h.carrier, &held.carrier)) {
            return Err(exists(there));
        }
        check(&account)?;
        {
            let _adding = lock_ignoring_poison(&self.adding);
            let mut kept = lock_ignoring_poison(&self.shared.kept);
            match self.shared.kept_person()? {
                Some(there) if there.account_id() != account_id => return Err(phrase_kept()),
                Some(_) => {}
                None if was_given => self.shared.keep_person(&account.person)?,
                None => return Err(failure("sync was stopped meanwhile")),
            }
            let mut file = match &kept.file {
                Some(file) if file.account != account_id => return Err(other_phrase()),
                Some(file) => file.clone(),
                None => File {
                    version: VERSION,
                    account: account_id,
                    carriers: Vec::new(),
                },
            };
            // Another call may have added the same one meanwhile.
            if let Some(there) = file.carriers.iter().find(|h| h.carrier == held.carrier) {
                return Err(exists(there));
            }
            file.carriers.push(held.clone());
            self.shared.save(Some(&file))?;
            kept.file = Some(file);
        }
        let state = self.state.upgrade().ok_or_else(not_set_up)?;
        let lane = Lane::start(state, self.shared.clone(), &held, Some(account))
            .map_err(knode_format::Error::from)?;
        lock_ignoring_poison(&self.lanes).push(lane.clone());
        if self.shared.held(&held.id).is_none() {
            self.end(&lane, true);
            return Err(failure("sync was stopped meanwhile"));
        }
        // Also one that was here already: whoever starts from nothing has to be able to note it.
        Ok(before.is_none().then(|| words.to_string()))
    }

    /// The person of a new carrier, and what `sync.json` says now. The phrase that is on this
    /// device is the one that counts, also when the file is not there: it may be the only copy.
    fn person_for(
        &self,
        given: Option<Person>,
        make: bool,
    ) -> Result<(Option<File>, Person), RpcError> {
        let _adding = lock_ignoring_poison(&self.adding);
        let before = {
            let kept = lock_ignoring_poison(&self.shared.kept);
            if let Some(why) = &kept.damaged {
                return Err(failure(why));
            }
            kept.file.clone()
        };
        if let Some(file) = &before {
            let person = match given {
                Some(given) if given.account_id() != file.account => return Err(other_phrase()),
                Some(given) => given,
                None => self.shared.person()?,
            };
            return Ok((before, person));
        }
        let person = match (self.shared.kept_person()?, given) {
            (Some(there), Some(given)) if there.account_id() != given.account_id() => {
                return Err(phrase_kept());
            }
            (Some(there), _) => there,
            (None, Some(given)) => given,
            (None, None) if make => {
                // Kept before a server is told: an account whose secret was lost is of no use.
                let person = Person::generate();
                self.shared.keep_person(&person)?;
                person
            }
            (None, None) => {
                return Err(RpcError::invalid_params(
                    "give the recovery phrase: this device has none yet",
                ));
            }
        };
        Ok((None, person))
    }

    /// The recovery phrase, to write it down again.
    pub(crate) fn phrase(&self) -> Result<String, RpcError> {
        let (damaged, off) = {
            let kept = lock_ignoring_poison(&self.shared.kept);
            (kept.damaged.is_some(), kept.file.is_none())
        };
        let person = match (damaged, off) {
            (true, _) => self.shared.read_person()?,
            (false, true) => self.shared.kept_person()?.ok_or_else(not_set_up)?,
            (false, false) => self.shared.person()?,
        };
        Ok(person.phrase().to_string())
    }

    /// The spaces a carrier has for the person.
    pub(crate) fn carried(&self, carrier: Option<&str>) -> Result<Vec<CarriedSpace>, RpcError> {
        self.choose(carrier, false)?.carried()
    }

    /// Waits until nobody else says where a space goes.
    fn claim(&self, id: &str) -> Result<Claim<'_>, RpcError> {
        let end = Instant::now() + TURN_WAIT;
        loop {
            if lock_ignoring_poison(&self.claimed).insert(id.to_owned()) {
                return Ok(Claim(self, id.to_owned()));
            }
            if Instant::now() > end {
                return Err(failure(
                    "this space is being added to a slow carrier: try again in a moment",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until no other carrier has a space open that went through it until now: what a slow
    /// one brings late must not get into the new one.
    fn wait_for_others(&self, id: &str, but: &Lane) -> Result<(), RpcError> {
        let end = Instant::now() + TURN_WAIT;
        loop {
            let mut others = self.lanes();
            {
                let mut ended = lock_ignoring_poison(&self.ended);
                ended.retain(|lane| lane.strong_count() > 0);
                others.extend(ended.iter().filter_map(Weak::upgrade));
            }
            if !others.iter().any(|l| l.id != but.id && l.is_on(id)) {
                return Ok(());
            }
            if Instant::now() > end {
                return Err(failure(
                    "the carrier this space went through is slow to let go of it: try again in a \
                     moment",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Starts syncing a space of this device. One that goes through a carrier stays there.
    pub(crate) fn add(&self, path: &Path, carrier: Option<&str>) -> Result<SyncStatus, RpcError> {
        self.check_set_up()?;
        let path = std::fs::canonicalize(path)
            .map_err(|_| knode_format::Error::NotASpace(path.to_path_buf()))?;
        let id = Space::open(&path)?.manifest().id.clone();
        let _claim = self.claim(&id)?;
        let lane = match (self.with_space(|e| e.id == id), carrier) {
            (Some(there), Some(wanted)) if there.id != wanted => {
                self.choose(carrier, false)?;
                return Err(failure(format!(
                    "this space syncs through {}, and a space has one carrier. To change it, stop \
                     syncing it on every device, with everything sent and every file here, and \
                     then add it to the other carrier on each",
                    there.carrier
                ))
                .with_kind("sync_other_carrier"));
            }
            (Some(there), _) => there,
            (None, _) => self.choose(carrier, false)?,
        };
        self.wait_for_others(&id, &lane)?;
        lane.add(&path)?;
        Ok(self.status())
    }

    /// Makes a package at `path` for a space a carrier has and starts syncing it.
    pub(crate) fn bring(
        &self,
        id: &str,
        path: &Path,
        carrier: Option<&str>,
    ) -> Result<SyncStatus, RpcError> {
        if !path.is_absolute() {
            return Err(RpcError::invalid_params(format!(
                "{} is not an absolute path",
                path.display()
            )));
        }
        let lane = self.choose(carrier, false)?;
        let _claim = self.claim(id)?;
        if let Some(there) = self.status().spaces.into_iter().find(|s| s.id == id) {
            return Err(failure(format!(
                "this space already syncs on this device: {}",
                there.space.display()
            )));
        }
        self.wait_for_others(id, &lane)?;
        lane.bring(id, path)?;
        Ok(self.status())
    }

    /// Stops syncing a space here. Its content stays, here and on the carrier.
    pub(crate) fn remove(&self, path: &Path) -> Result<SyncStatus, RpcError> {
        self.of(path)?.remove(path)?;
        Ok(self.status())
    }

    /// Stops sync on this device and forgets its secret. Every space keeps its content, here and
    /// on the carriers. The answer is how many read-only links made here go on.
    pub(crate) fn stop(&self) -> Result<usize, RpcError> {
        let links = self.lanes().iter().map(|lane| lane.settle_links()).sum();
        {
            // Whoever adds a carrier meanwhile finds that the phrase is gone, and stops.
            let kept = lock_ignoring_poison(&self.shared.kept);
            let off = kept.file.is_none() && kept.damaged.is_none();
            if off && self.shared.secrets.get(SECRET).is_ok_and(|s| s.is_none()) {
                return Ok(0);
            }
            self.shared
                .secrets
                .delete(SECRET)
                .map_err(|e| failure(format!("the secret of sync cannot be removed: {e}")))?;
            *lock_ignoring_poison(&self.shared.phrase_kept) = Some(false);
        }
        for lane in self.lanes() {
            self.end(&lane, true);
        }
        let mut kept = lock_ignoring_poison(&self.shared.kept);
        self.shared.save(None)?;
        *kept = Kept::default();
        Ok(links)
    }

    fn end(&self, lane: &Arc<Lane>, sign_out: bool) {
        lane.close(sign_out);
        lock_ignoring_poison(&self.lanes).retain(|l| l.id != lane.id);
        lock_ignoring_poison(&self.ended).push(Arc::downgrade(lane));
    }

    /// Stops one carrier. Its spaces keep their content, here and there. After the last one sync
    /// is off, and the recovery phrase stays: what is there opens with nothing else.
    pub(crate) fn remove_carrier(&self, id: &str) -> Result<SyncStatus, RpcError> {
        let lane = self.choose(Some(id), false)?;
        let links_left = lane.settle_links();
        self.forget(&lane, true)?;
        Ok(SyncStatus {
            links_left,
            ..self.status()
        })
    }

    fn forget(&self, lane: &Arc<Lane>, sign_out: bool) -> Result<(), RpcError> {
        let _adding = lock_ignoring_poison(&self.adding);
        self.end(lane, sign_out);
        let mut kept = lock_ignoring_poison(&self.shared.kept);
        let mut file = kept.file.clone().ok_or_else(not_set_up)?;
        file.carriers.retain(|h| h.id != lane.id);
        let file = (!file.carriers.is_empty()).then_some(file);
        self.shared.save(file.as_ref())?;
        kept.file = file;
        Ok(())
    }

    /// Deletes the account of the person from a server and stops that carrier. What is on this
    /// device stays.
    pub(crate) fn delete_account(&self, id: &str, anyway: bool) -> Result<SyncStatus, RpcError> {
        let lane = self.choose(Some(id), false)?;
        lane.delete_account(anyway)?;
        self.forget(&lane, false)?;
        Ok(self.status())
    }

    /// Deletes a space from its server, for everyone, and stops syncing it here.
    pub(crate) fn delete_space(
        &self,
        path: &Path,
        name: &str,
        anyway: bool,
    ) -> Result<SyncStatus, RpcError> {
        self.of(path)?.delete_space(path, name, anyway)?;
        Ok(self.status())
    }

    pub(crate) fn leave(&self, path: &Path) -> Result<SyncStatus, RpcError> {
        self.of(path)?.leave(path)?;
        Ok(self.status())
    }

    /// Tries every space now, of one carrier or of all.
    pub(crate) fn now(&self, carrier: Option<&str>) -> Result<(), RpcError> {
        self.check_set_up()?;
        let lanes = match carrier {
            Some(_) => vec![self.choose(carrier, false)?],
            None => self.lanes(),
        };
        for lane in lanes {
            lane.try_now();
        }
        Ok(())
    }

    /// The carrier of a server, for what only a server does.
    pub(crate) fn server(&self, carrier: Option<&str>) -> Result<Arc<Lane>, RpcError> {
        self.choose(carrier, true)
    }

    // ---- invitations to spaces of others ----

    fn of_link(&self, link: &InviteLink) -> Option<Arc<Lane>> {
        let url = link.server.trim_end_matches('/').to_lowercase();
        let wanted = Carrier::Cloud { url };
        self.lanes().into_iter().find(|l| l.carrier == wanted)
    }

    /// What an invitation is for. When its server is not a carrier of this device only its
    /// address is known: an account there is what lets one ask.
    pub(crate) fn look_at_invite(&self, link: &str) -> Result<InviteLook, RpcError> {
        let link = InviteLink::parse(link)?;
        let invited = match self.of_link(&link) {
            Some(lane) => Some(lane.look_at_invite(&link)?.into()),
            None => None,
        };
        Ok(InviteLook {
            server: link.server,
            invited,
        })
    }

    /// Accepts an invitation. When its server is not a carrier of this device it is added first,
    /// with an account that has `name` and the code of the invitation. The recovery phrase is in
    /// the answer only if the person had none.
    pub(crate) fn accept_invite(
        &self,
        link: &str,
        name: Option<&str>,
    ) -> Result<InviteAccepted, RpcError> {
        let link = InviteLink::parse(link)?;
        let (mut phrase, mut added) = (None, false);
        let lane = match self.of_link(&link) {
            Some(lane) => lane,
            None => {
                let name = name.ok_or_else(|| {
                    RpcError::invalid_params("give a name: the others in the space see it")
                })?;
                let url = link.server.clone();
                phrase = self
                    .set_up(Carrier::Cloud { url }, name, Some(&link.code))?
                    .phrase;
                added = true;
                self.of_link(&link).ok_or_else(not_set_up)?
            }
        };
        let accepted = lane.accept_invite(&link).map_err(|mut e| {
            e.message.push_str(match (&phrase, added) {
                (Some(_), _) => {
                    ". Sync is on now with a new account: write its recovery phrase down"
                }
                (None, true) => ". This server is one of your carriers now",
                _ => "",
            });
            e
        })?;
        Ok(InviteAccepted {
            invited: accepted.into(),
            phrase,
        })
    }

    // ---- read-only links ----

    /// The note need not be in a space that syncs: the link holds a copy of its text.
    pub(crate) fn share(
        &self,
        path: &Path,
        node: NodeId,
        expires_in: Option<i64>,
        carrier: Option<&str>,
    ) -> Result<NewNoteLink, RpcError> {
        self.for_links(path, carrier)?.share(path, node, expires_in)
    }

    pub(crate) fn share_space(
        &self,
        path: &Path,
        scope: &LinkScope,
        agreed: &str,
        expires_in: Option<i64>,
        carrier: Option<&str>,
    ) -> Result<(NewNoteLink, SpaceLinkContents), RpcError> {
        self.for_links(path, carrier)?
            .share_space(path, scope, agreed, expires_in)
    }

    /// The links made on this device that show a node now. It asks nobody.
    pub(crate) fn links_showing(&self, node: &NodeId) -> Vec<NoteLink> {
        self.shared.links_showing(node)
    }

    /// After something may have been erased for good in a space, or moved to it: ends the links that
    /// show what was erased, now or when their servers answer, and follows what moved.
    pub(crate) fn erased(&self, space: &Space) {
        match self.shared.end_links_of_erased(space) {
            Ok(true) => self.lanes().iter().for_each(|lane| lane.try_links()),
            Ok(false) => {}
            Err(e) => eprintln!("Knode Service: links to erased notes: {}", e.message),
        }
    }

    /// Where a link goes: the server of its space, or the one there is.
    fn for_links(&self, path: &Path, carrier: Option<&str>) -> Result<Arc<Lane>, RpcError> {
        let of_space = self.of(path).ok().filter(|l| l.is_server());
        match (carrier, of_space) {
            (None, Some(lane)) => Ok(lane),
            _ => self.choose(carrier, true),
        }
    }

    /// How much a space takes on its server, asked now. `None` when it is on no server, or the
    /// server does not say.
    pub(crate) fn cloud_storage(&self, path: &Path) -> Result<Option<CloudStorage>, RpcError> {
        match self.of(path) {
            Ok(lane) if lane.is_server() => lane.cloud_storage(path),
            _ => Ok(None),
        }
    }

    /// The same as the server last said it, asking nobody.
    pub(crate) fn known_storage(&self, path: &Path, id: &str) -> Option<CloudStorage> {
        self.of(path).ok()?.known_storage(id)
    }

    /// The server of a link made here, or the one there is.
    pub(crate) fn of_note_link(
        &self,
        id: &str,
        carrier: Option<&str>,
    ) -> Result<Arc<Lane>, RpcError> {
        let made_here = || {
            let file = self.shared.file()?;
            let mut held = file.carriers.into_iter();
            Some(held.find(|h| h.made_link(id))?.id)
        };
        match carrier {
            Some(_) => self.choose(carrier, true),
            None => self.choose(made_here().as_deref(), true),
        }
    }
}

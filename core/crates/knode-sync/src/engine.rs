//! Keeps a space the same on every device of its people, through a [`Transport`].
//!
//! What changes here is captured as an update, encrypted, signed and queued in the space itself,
//! so nothing is lost while there is no connection. What arrives is checked before anything else:
//! who signed it, whether they may write, and that it opens with the key of the space. Updates
//! are applied in order, each after the ones its author had seen; the rest wait.
//!
//! The space is locked for writing only a moment at a time: what a round does is cut into
//! transactions, and the carrier is never asked inside one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::{
    ADMIN_SNAPSHOT_CLOCK, Entity, Group, MAX_CLOCK, Op, Outgoing, Replica, SNAPSHOT_CLOCK, Source,
    Update, Waiting,
};
use knode_format::{NodeId, Space, Timestamp};
use serde_json::json;

use crate::LoroBodies;
use crate::bodies::Others;
use crate::copies::Copies;
use crate::keys::{Header, KeyError, Person, SpaceKey, SpaceKeys, plain_text, put};
use crate::log::{
    Entry, Head, Log, LogError, MAX_DEVICES, Position, commit, ends_writing, hash_of, is_device,
};
use crate::transport::{
    Page, RemoteSpace, Role, SealedKey, SealedSnapshot, SealedUpdate, SpaceState, Transport,
    TransportError,
};

/// How big an update may get, in bytes, before it is split.
const UPDATE_BYTES: usize = 1024 * 1024;
/// How big the changes of one text may be, in bytes, before they are cut too.
const TEXT_BYTES: usize = 2 * 1024 * 1024;
/// What an update never grows past by adding to it. Servers take at least 8 MiB.
const UPDATE_MOST: usize = 4 * 1024 * 1024;
/// How many things an update may hold before it is split: they are written together.
const UPDATE_THINGS: usize = 250;
/// How long a transaction goes on before others get a turn, as far as a single piece of work
/// allows.
const TURN: Duration = Duration::from_millis(300);
/// How long the space is left alone after a turn. SQLite asks again every 100 ms for a lock that
/// is taken, so with a shorter pause a program that waits may never find it free.
const PAUSE: Duration = Duration::from_millis(120);
/// How much is sent at a time.
const PUSH_BYTES: usize = 4 * 1024 * 1024;
const PUSH_COUNT: usize = 200;
const PULL_COUNT: usize = 200;
/// How much of what a new device reads before its first round it keeps for it, in bytes.
const READ_BEFORE: usize = 32 * 1024 * 1024;
/// The server the space syncs through, or nothing for another carrier: it has only one.
const THROUGH: &str = "through";
/// A device makes a snapshot after this many updates it has not covered with one.
const SNAPSHOT_AFTER: u64 = 500;

const CURSOR: &str = "cursor";
const KEYS: &str = "keys";
const LOG: &str = "log";
/// The epochs whose key was not here in the last round.
const LACKED: &str = "lacked";
/// How often someone could write no more, and the entry that last did it to this person.
const ENDED: &str = "ended";
/// Marks what is queued without the key of the space: see [`Work::queue`].
const HELD: u32 = 0;
/// A carrier that sends more than this that cannot be applied, in one round, is not heard further.
const MAX_REFUSED: usize = 100_000;
const SNAPSHOT_AT: &str = "snapshot_at";
const RECHECK: &str = "recheck";
/// When the carrier came back from a backup last, as far as this device knows.
const RESTORED: &str = "restored";
/// When this device last sent again what the carrier had lost, in seconds since 1970.
const FILES_IN: &str = "files_in";
/// See [`Engine::mend`].
const MENDED: &str = "mended";
/// When the content of all the files of this device in a folder was last looked at.
const FILES_CHECKED: &str = "files_checked";
/// When this device last made the space again in a server that had lost it.
const MADE_AGAIN: &str = "made_again";
/// The hashes of the entries of the log this device had and gave up for those of another.
const LOST_BRANCH: &str = "lost_branch";
/// The id this device had in the branch it gave up and its last update, as JSON, until all it had
/// is said again: the others may have no key for those updates.
const GAVE_UP: &str = "gave_up";
/// Present after the carrier came back from a backup, until its snapshot has everything in here:
/// the last update of each device, as JSON. The carrier may have lost those.
const SNAPSHOT_DUE: &str = "snapshot_due";
/// Present after a server came back from a backup, until what it lost is sent again. With
/// [`GIVE_ALL`] everything is, whatever it lost.
const GIVE_BACK: &str = "give_back";
const GIVE_ALL: &str = "all";
/// The same for someone who can only read: their texts are right already, and nothing was sent.
const GIVE_NONE: &str = "none";
/// What [`Space::disable_sync`] keeps of [`LOG`] and [`KEYS`].
const LOG_WAS: &str = "log_was";
const KEYS_WAS: &str = "keys_was";
const THROUGH_WAS: &str = "through_was";
/// See [`Never`].
const NEVER: &str = "never";
/// How many people were in the space the last time an admin made a snapshot for the new ones.
const SNAPSHOT_FOR: &str = "snapshot_for";
/// How long a change of a text is kept while what it builds on does not come, in seconds.
const HELD_MOST: i64 = 30 * 24 * 60 * 60;
/// The cursor up to which everything is applied.
const WHOLE: &str = "whole";
/// Since when each device has an update waiting, and since when some are refused (under
/// [`REFUSED`]), as JSON.
const NOT_WHOLE: &str = "not_whole";
const REFUSED: &str = "refused";
/// How long an update waits before a snapshot goes past it, in seconds. By then every honest one
/// had what it builds on.
const WAITS_MOST: i64 = 2 * 24 * 60 * 60;
/// The snapshot of the carrier that was looked at last.
const SNAPSHOT_SEEN: &str = "snapshot_seen";
/// See [`Purges`].
const PURGES: &str = "purges";
/// When a snapshot the carrier refused is tried again.
const SNAPSHOT_RETRY: &str = "snapshot_retry";
const SNAPSHOT_WAIT: i64 = 60 * 60;
/// How many times updates that were refused were asked for again, and when to do it next.
const RECHECKED: &str = "rechecked";
/// Present while what was refused is being asked for again.
const RECHECKING: &str = "rechecking";
/// How long to wait before asking again, each time, in seconds. Then no more, unless something new
/// is refused or who is in the space changes.
const RECHECK_WAITS: [i64; 4] = [0, 60 * 60, 6 * 60 * 60, 24 * 60 * 60];
/// A carrier that says every moment that it lost everything is not believed more often.
const MEND_AGAIN: i64 = 60 * 60;
/// The same for a folder, which only what fills it empties.
const FOLDER_MEND_AGAIN: i64 = 60;
/// How often the content of every file of this device in a folder is looked at, in seconds. Those
/// written since the last time are looked at in each round.
const FILES_CHECK: i64 = 24 * 60 * 60;
/// The mark that tells this copy of the package from others (see [`Copies`]).
const MARK: &str = "mark";

/// Why a space could not be synced.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// Reading or writing the space failed.
    #[error(transparent)]
    Format(#[from] knode_format::Error),
    /// The carrier said no, or cannot be reached.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// A key or a signature is wrong.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// The log that says who is in the space cannot be believed, or leaves this person out.
    #[error(transparent)]
    Log(#[from] LogError),
    /// The carrier has no such space for this person: it is gone, or they were taken out. The
    /// carrier does not say which.
    #[error(
        "this space is not on the server any more, or you were taken out of it: what you have stays \
         on this device. If you could only read it, stop syncing it here to be able to change it"
    )]
    Gone,
    /// An owner deleted the space from the carrier, for everyone and for good.
    #[error(
        "an owner deleted this space from the server: what you have stays on this device and does \
         not sync any more"
    )]
    Deleted,
    /// Something about who is in the space cannot be done.
    #[error("{message}")]
    Team {
        /// A short code.
        code: &'static str,
        /// Why, for a person.
        message: String,
    },
    /// Sync is not set up for the space, or is set up in another way.
    #[error("{0}")]
    Setup(String),
    /// The program asked to stop. What was done stays done.
    #[error("sync was stopped")]
    Stopped,
}

impl SyncError {
    /// Whether trying again later may be enough.
    pub fn is_temporary(&self) -> bool {
        use TransportError::{Unreachable, Wait};
        matches!(self, SyncError::Transport(Unreachable(_) | Wait { .. }))
    }

    /// Whether the space is not there for this person any more.
    pub fn is_over(&self) -> bool {
        matches!(self, SyncError::Gone | SyncError::Deleted)
    }

    /// How long the carrier asks to be left alone.
    pub fn wait(&self) -> Option<Duration> {
        match self {
            SyncError::Transport(TransportError::Wait { seconds, .. }) => {
                Some(Duration::from_secs(*seconds))
            }
            _ => None,
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, SyncError>;

/// An update that was not applied, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The device it says it is from.
    pub device: String,
    /// Its number.
    pub seq: u64,
    /// Why.
    pub reason: String,
}

/// What a round of sync did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Updates sent.
    pub sent: u64,
    /// Updates of other devices applied.
    pub received: u64,
    /// Files sent.
    pub blobs_sent: u64,
    /// Files the carrier did not take, by hash, and why.
    pub files_refused: Vec<(String, String)>,
    /// Updates that wait for one that has not arrived.
    pub waiting: u64,
    /// Updates others made that are not here: they have not arrived, are damaged, or were refused.
    /// While there are any, or some wait, the space is not up to date.
    pub missing: u64,
    /// Updates this device sent that are not in the carrier any more. What they had is sent again
    /// in a while, and until then the space is not up to date.
    pub lost: u64,
    /// Updates refused.
    pub refused: Vec<Refusal>,
    /// Whether the space holds changes of others now.
    pub changed: bool,
    /// The carrier had lost the end of the log of the space, and this device gave it back.
    pub log_restored: bool,
    /// The log in the folder has an entry that does not follow the ones before it. It waits for
    /// the one it follows, and this device goes on with the log up to there.
    pub log_waiting: bool,
    /// Updates that are only here because the person may only read the space now, or because the
    /// key it uses now is not here.
    pub kept_here: u64,
    /// The keys of the space that are not here. What is locked with them cannot be read, and
    /// while the last one is missing nothing is sent.
    pub keys_missing: Vec<MissingKey>,
    /// Whether who is in the space, or what they may do, changed.
    pub team_changed: bool,
    /// Why the carrier did not take a snapshot. Everything was sent and received anyway.
    pub snapshot_refused: Option<String>,
    /// Things of the space that do not travel, because no device would take them as they are.
    pub left_out: u64,
}

/// A key of the space this device does not have: the carrier does not give it, or gave one that is
/// not what the log names. Only the carrier or whoever made it can be to blame, and nothing here
/// tells which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingKey {
    /// The epoch.
    pub epoch: u32,
    /// The account that made it.
    pub made_by: String,
}

/// What a carrier has, or knows of, that could not be brought to this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unbrought {
    /// Attached files.
    pub files: u64,
    /// Updates of other devices.
    pub updates: u64,
}

impl Unbrought {
    /// Whether everything is here.
    pub fn is_nothing(&self) -> bool {
        *self == Unbrought::default()
    }
}

impl std::fmt::Display for Unbrought {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = |n: u64, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        match (self.files, self.updates) {
            (files, 0) => write!(f, "{}", count(files, "file")),
            (0, updates) => write!(f, "{}", count(updates, "change")),
            (files, updates) => {
                write!(
                    f,
                    "{} and {}",
                    count(files, "file"),
                    count(updates, "change")
                )
            }
        }
    }
}

/// A space of the carrier, as its log and its keys show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    /// Its id.
    pub id: String,
    /// Its name when it was added.
    pub name: String,
    /// What the person may do in it.
    pub role: Role,
}

/// Who is in a space and with which keys: the only answer to who may write.
pub(crate) struct Trust {
    pub(crate) log: Log,
    pub(crate) keys: SpaceKeys,
}

impl Trust {
    fn at(&self) -> Position {
        self.log.head()
    }

    /// The key new content is encrypted with.
    pub(crate) fn key(&self) -> Result<(u32, &SpaceKey)> {
        let epoch = self.log.epoch();
        let key = self.keys.get(epoch).ok_or(KeyError::Locked)?;
        Ok((epoch, key))
    }

    /// The keys, opened with the person's secret. One the log does not name is left out.
    fn open_keys<'a>(
        log: &Log,
        person: &Person,
        wrapped: impl IntoIterator<Item = (u32, &'a [u8])>,
    ) -> SpaceKeys {
        let mut keys = SpaceKeys::default();
        for (epoch, wrapped) in wrapped {
            if let Ok(key) = person.unwrap(wrapped)
                && log.check_key(epoch, &key).is_ok()
            {
                keys.insert(epoch, key);
            }
        }
        keys
    }

    /// Whether an update that counted when the log had `n` entries does not any more.
    fn is_late(&self, name: &str, seq: u64, n: u64) -> bool {
        let (account, device) = name.split_once('.').unwrap_or_default();
        !self.log.counts(account, device, seq, n)
    }

    /// Whether the key new content is encrypted with is here.
    fn has_key(&self) -> bool {
        self.keys.get(self.log.epoch()).is_some()
    }

    /// The keys the log names that are not here.
    pub(crate) fn missing(&self) -> Vec<MissingKey> {
        let lacks = |epoch: &u32| self.keys.get(*epoch).is_none();
        (1..=self.log.epoch())
            .filter(lacks)
            .map(|epoch| MissingKey {
                epoch,
                made_by: self.log.epoch_by(epoch).unwrap_or_default().to_owned(),
            })
            .collect()
    }
}

/// Why an update is not applied.
struct Refused {
    reason: String,
    /// Its author had seen entries of the log that are not here.
    ahead: bool,
    /// Its author could not write any more, by a log that was not on the server then.
    late: bool,
}

/// The updates a server took from someone after the entry that ended what they could write, which it
/// had lost for a while: the first one of each device. Nobody applies them. What others wrote on top,
/// in an update that names one, they write again under other names.
type Never = BTreeMap<String, u64>;

impl<T: Into<String>> From<T> for Refused {
    fn from(reason: T) -> Self {
        Refused {
            reason: reason.into(),
            ahead: false,
            late: false,
        }
    }
}

/// Syncs the spaces of one person on one device.
pub struct Engine {
    pub(crate) person: Person,
    bodies: LoroBodies,
    copies: Copies,
    stop: Arc<AtomicBool>,
    /// How long the space has been locked since others had their turn, and when it ended.
    held: (Duration, Option<Instant>),
    /// The last update of this device the server says it has.
    head: u64,
    /// Whether the server says that it was put back too soon after the last time to believe it.
    early: bool,
    /// What was read of the server before the round, by space and by the cursor it was asked
    /// from: see [`Engine::learn_purges`].
    read_before: HashMap<String, HashMap<String, Page>>,
    /// How far the log of each space was checked already.
    checked: Mutex<BTreeMap<String, Position>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("person", &self.person)
            .finish_non_exhaustive()
    }
}

/// An update that passed every check.
struct Checked {
    /// The account and the id of its device.
    device: String,
    seq: u64,
    signature: Vec<u8>,
    payload: Vec<u8>,
}

/// The name of a device in the space: nobody else can write as it.
fn name_of(account: &str, device: &str) -> String {
    format!("{account}.{device}")
}

/// The id of a device as carriers know it.
fn id_of(name: &str) -> &str {
    name.split_once('.').map_or(name, |(_, id)| id)
}

/// How a transaction went.
enum Turn {
    Done,
    /// There is more to do.
    More,
    /// Another copy of the package writes as this device.
    Stranger,
}

impl Engine {
    /// The engine of a person. Each package it syncs goes on under a device id of its own, and
    /// under a new one in every engine, unless [`noting_in`](Self::noting_in) says where to
    /// remember it.
    pub fn new(person: Person) -> Engine {
        Engine {
            bodies: LoroBodies::of(&person.account_id()),
            person,
            head: 0,
            early: false,
            copies: Copies::default(),
            stop: Arc::default(),
            held: Default::default(),
            read_before: HashMap::new(),
            checked: Mutex::default(),
        }
    }

    /// Notes in a folder of this computer, outside every package, which copy of a package goes on
    /// under its device id. A package that was copied or put back from a backup gets another one.
    pub fn noting_in(mut self, folder: impl Into<PathBuf>) -> Engine {
        self.copies.folder = Some(folder.into());
        self
    }

    /// Ends a round soon after `stop` becomes true, with [`SyncError::Stopped`].
    pub fn stopping_with(mut self, stop: Arc<AtomicBool>) -> Engine {
        self.stop = stop;
        self
    }

    /// Believes that every package is the one that goes on under its device id, as if a whole
    /// computer had been cloned. For tests of what the carrier tells.
    #[doc(hidden)]
    pub fn believing_packages(mut self) -> Engine {
        self.copies.believe = true;
        self
    }

    /// The person.
    pub fn person(&self) -> &Person {
        &self.person
    }

    /// The name of a space of the carrier and what the person may do in it.
    pub fn look(&self, remote: &RemoteSpace, transport: &dyn Transport) -> Result<Carried> {
        let trust = self.first_trust(remote, transport)?;
        Ok(Carried {
            id: remote.id.clone(),
            name: plain_text(&trust.keys.open_name(&remote.id, &remote.name_ct)?),
            role: self.role(&trust.log)?,
        })
    }

    pub(crate) fn role(&self, log: &Log) -> Result<Role> {
        let me = log.member(&self.person.account_id());
        Ok(me.ok_or(LogError::NotIn)?.role)
    }

    /// Reads the log of a space this device knows nothing of yet.
    fn first_trust(&self, remote: &RemoteSpace, transport: &dyn Transport) -> Result<Trust> {
        let entries = transport.log(&remote.id, 0)?;
        let (log, waits) = Log::read_together(&remote.id, &entries)?;
        if waits && (transport.teams().is_some() || !log.is_only_of(&self.person)) {
            return Err(LogError::Apart(log.head().n + 1).into());
        }
        log.trusted_by(&self.person)?;
        let keys = self.keys_of(&log, remote, transport);
        if keys.newest().is_none() {
            return Err(LogError::Key.into());
        }
        Ok(Trust { log, keys })
    }

    /// Opens the keys the carrier has for this person. One that is not the key of the log is
    /// dropped there, so that an owner or an admin sends the good one.
    fn keys_of(&self, log: &Log, remote: &RemoteSpace, transport: &dyn Transport) -> SpaceKeys {
        let wrapped = remote.keys.iter().map(|(e, k)| (*e, k.as_slice()));
        let opened = Trust::open_keys(log, &self.person, wrapped);
        if let Some(teams) = transport.teams() {
            for (epoch, _) in &remote.keys {
                if opened.get(*epoch).is_none() {
                    let _ = teams.drop_key(&remote.id, *epoch);
                }
            }
        }
        opened
    }

    /// Sets sync up for a space. When the carrier already has it, the content of both is merged;
    /// else it is added. The content travels with the next [`sync`](Self::sync).
    pub fn set_up(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        if space.sync_device()?.is_some() {
            return Err(SyncError::Setup(
                "sync is already set up for this space".into(),
            ));
        }
        let id = space.manifest().id.clone();
        let find = || -> Result<Option<RemoteSpace>> {
            Ok(transport.spaces()?.into_iter().find(|s| s.id == id))
        };
        let mut found = find()?;
        if found.is_none()
            && let Some(was) = self.was_there(space, transport)?
        {
            // The server lost it whole. Another log would leave everybody else out.
            self.make_lost_again(space, &was, transport)?;
            found = Some(find()?.ok_or(TransportError::NotFound)?);
        }
        let founder = found.is_none();
        let remote = match found {
            Some(remote) => remote,
            None => {
                let key = SpaceKey::generate();
                let wrapped = key.wrap(&self.person.box_key())?;
                let entry = Log::create(&id, &self.person, &key);
                let mut keys = SpaceKeys::default();
                keys.insert(1, key);
                let name = keys.seal_name(&id, &space.manifest().name)?;
                transport.create_space(&id, &name, &wrapped, &entry)?;
                // Read back: another device may have added it at the same moment.
                find()?.ok_or(TransportError::NotFound)?
            }
        };
        let mut trust = self.first_trust(&remote, transport)?;
        let mut kept = Vec::new();
        if transport.teams().is_some() {
            if let Some(log) = self.known_before(space, &trust.log)? {
                trust.log = log;
            }
            kept = self.keep_known_keys(space, &mut trust)?;
        }
        let device = ulid::Ulid::generate().to_string();
        let mark = ulid::Ulid::generate().to_string();
        self.copies
            .note(&format!("{id}-{device}"), vec![mark.clone()])
            .map_err(knode_format::Error::from)?;
        let again = space.sync_was_on()?;
        space.enable_sync(&name_of(&self.person.account_id(), &device), founder)?;
        if again && !founder && transport.teams().is_some() {
            // The server may have been put back from a backup while the space did not sync here, and
            // the others wrote again what it lost of the texts this device still has.
            space.set_sync_value(GIVE_BACK, Some("1"))?;
        }
        space.set_sync_value(MARK, Some(&mark))?;
        space.set_sync_value(THROUGH, Some(through(transport)))?;
        if trust.log.members().len() > 1 {
            // Nothing on this device writes into it by itself until its person says so.
            space.meet_others(true)?;
        }
        keep_log(space, &trust.log)?;
        space.set_sync_value(KEYS, Some(&json!(kept).to_string()))?;
        keep_keys(space, &trust.keys, &remote)?;
        space.set_sync_value(LOG_WAS, None)?;
        space.set_sync_value(KEYS_WAS, None)?;
        space.set_sync_value(THROUGH_WAS, None)?;
        space.set_sync_value(ENDED, Some(&self.ended(&trust.log)))?;
        space.set_may_purge(self.role(&trust.log)? >= Role::Admin)?;
        space.set_starts_sync_again(false)?;
        Ok(())
    }

    /// The log and the keys of when the space stopped syncing here, if it did through this server.
    fn was_there(&self, space: &Space, transport: &dyn Transport) -> Result<Option<Trust>> {
        let there = transport.teams().map(|teams| teams.address());
        if there.is_none() || space.sync_value(THROUGH_WAS)? != there.map(|at| at.to_owned()) {
            return Ok(None);
        }
        let Some(log) = self.kept_log(space)? else {
            return Ok(None);
        };
        if matches!(log.trusted_by(&self.person), Err(LogError::Root)) {
            // It is of another account of theirs: this one was never in it.
            return Ok(None);
        }
        let me = self.person.account_id();
        let alone = log.members().keys().eq([&me]);
        if alone && !log.made_by(&self.person) {
            // Whoever made it is out, and there is nobody to leave out: this person may begin anew.
            return Ok(None);
        }
        let keys = SpaceKeys::default();
        let mut trust = Trust { log, keys };
        self.keep_known_keys(space, &mut trust)?;
        Ok(Some(trust))
    }

    /// Brings back a space a server lost whole, or says what became of it.
    fn make_lost_again(&self, space: &Space, was: &Trust, transport: &dyn Transport) -> Result<()> {
        if self.role(&was.log).is_ok() && was.log.made_by(&self.person) {
            return self.make_again(space, was, transport);
        }
        match transport.log(&space.manifest().id, 0) {
            Err(TransportError::Refused { code, .. }) if code == "space_deleted" => {
                Err(SyncError::Deleted)
            }
            Ok(_) | Err(TransportError::NotFound) => Err(SyncError::Gone),
            Err(e) => Err(e.into()),
        }
    }

    /// The log as it was when the space stopped syncing here.
    fn kept_log(&self, space: &Space) -> Result<Option<Log>> {
        let read = |text: String| serde_json::from_str::<Vec<String>>(&text).ok();
        let Some(kept) = space.sync_value(LOG_WAS)?.and_then(read) else {
            return Ok(None);
        };
        let entries: Vec<_> = kept
            .iter()
            .map(|e| BASE64.decode(e).unwrap_or_default())
            .collect();
        Ok(Log::read(&space.manifest().id, &entries).ok())
    }

    /// The log as it was when the space stopped syncing here, when it goes on from the one of the
    /// server: that one came back from a backup and nobody gave it the rest yet. Without it, this
    /// device would not know who wrote some of the texts it has.
    fn known_before(&self, space: &Space, there: &Log) -> Result<Option<Log>> {
        let goes_on = |log: &Log| {
            let (kept, there) = (log.entries(), there.entries());
            kept.len() > there.len()
                && kept.starts_with(there)
                && log.trusted_by(&self.person).is_ok()
        };
        Ok(self.kept_log(space)?.filter(goes_on))
    }

    /// Adds the keys of when the space stopped syncing here that are good for its log: a server that
    /// came back from a backup may have lost them, and this device may be the only one who can give
    /// them to the others. Returns them sealed.
    fn keep_known_keys(&self, space: &Space, trust: &mut Trust) -> Result<Vec<(u32, String)>> {
        let read = |text: String| serde_json::from_str::<Vec<(u32, String)>>(&text).ok();
        let kept = space.sync_value(KEYS_WAS)?.and_then(read);
        let mut good = Vec::new();
        for (epoch, sealed) in kept.unwrap_or_default() {
            let bytes = BASE64.decode(&sealed).unwrap_or_default();
            let opened = Trust::open_keys(&trust.log, &self.person, [(epoch, bytes.as_slice())]);
            if let Some(key) = opened.get(epoch) {
                trust.keys.insert(epoch, key.clone());
                good.push((epoch, sealed));
            }
        }
        Ok(good)
    }

    fn start_again(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        if space.sync_device()?.is_some() {
            space.disable_sync()?;
        }
        self.set_up(space, transport)
    }

    /// What this device knows of the log and the keys, checked again.
    pub(crate) fn trust(&self, space: &Space) -> Result<Trust> {
        let none = || SyncError::Setup("sync is not set up for this space".into());
        let kept: Vec<String> = space
            .sync_value(LOG)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or_else(none)?;
        let entries: Vec<_> = kept
            .iter()
            .map(|e| BASE64.decode(e).unwrap_or_default())
            .collect();
        let id = &space.manifest().id;
        let checked = |engine: &Engine| {
            let known = engine.checked.lock().unwrap_or_else(|e| e.into_inner());
            known.get(id).copied()
        };
        let log = match checked(self) {
            Some(known) => Log::read_again(id, &entries, &known)?,
            None => Log::read(id, &entries)?,
        };
        let mut known = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        known.insert(id.clone(), log.head());
        drop(known);
        log.trusted_by(&self.person)?;
        let kept: Vec<(u32, String)> = space
            .sync_value(KEYS)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or_else(none)?;
        let wrapped: Vec<(u32, Vec<u8>)> = kept
            .into_iter()
            .filter_map(|(epoch, key)| Some((epoch, BASE64.decode(key).ok()?)))
            .collect();
        let wrapped = wrapped.iter().map(|(e, k)| (*e, k.as_slice()));
        let keys = Trust::open_keys(&log, &self.person, wrapped);
        Ok(Trust { log, keys })
    }

    /// Takes the new entries of the log of the carrier and the keys they name. A log that is not
    /// a longer copy of the one this device saw is not taken; one that only lost its end, as a
    /// server put back from a backup, gets it again.
    pub(crate) fn refresh(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        report: &mut Report,
    ) -> Result<Trust> {
        // Another one would take the space for new, or for one it lost.
        if let Some(teams) = transport.teams()
            && let Some(there) = space.sync_value(THROUGH)?
            && there != teams.address()
        {
            return Err(SyncError::Setup(
                "this space syncs through another carrier: stop syncing it there first".into(),
            ));
        }
        let trust = self.trust(space)?;
        let id = space.manifest().id.clone();
        if transport.teams().is_none() {
            self.cut_lost_branch(space, &trust.log, transport)?;
        }
        let head = trust.at();
        // From the last one known: the chain in it stands for everything before.
        let page = match transport.log(&id, head.n - 1) {
            Err(TransportError::NotFound) if transport.teams().is_some() => {
                self.make_again(space, &trust, transport)?;
                // It is empty, which this device saw itself: it need not wait to fill it.
                let today = now_seconds();
                let made = space.sync_value(MADE_AGAIN)?;
                let made = made.and_then(|at| at.parse::<i64>().ok());
                if made.is_none_or(|at| (today - at).abs() > MEND_AGAIN) {
                    space.set_sync_value(MENDED, None)?;
                    space.set_sync_value(MADE_AGAIN, Some(&today.to_string()))?;
                }
                report.log_restored = true;
                return Ok(trust);
            }
            Err(TransportError::Refused { code, .. }) if code == "space_deleted" => {
                return Err(SyncError::Deleted);
            }
            page => page?,
        };
        let Some((last, new)) = page.split_first() else {
            let theirs = transport.log(&id, 0)?;
            if theirs.is_empty() || !trust.log.entries().starts_with(&theirs) {
                return Err(LogError::Changed.into());
            }
            self.give_back(&id, &trust, theirs.len(), transport)?;
            report.log_restored = true;
            return Ok(trust);
        };
        if trust.log.entries().last() != Some(last) {
            return Err(LogError::Changed.into());
        }
        let Trust { mut log, mut keys } = trust;
        let trust_len = log.entries().len();
        let own = transport.teams().is_none() && log.is_only_of(&self.person);
        for entry in new {
            match log.push(entry) {
                // One that belongs elsewhere waits in the folder: what it follows may be on its way.
                Err(LogError::Apart(_)) if own => {
                    report.log_waiting = true;
                    break;
                }
                done => done?,
            }
            report.team_changed = true;
        }
        if log.entries().len() > trust_len {
            // Before anything else, and whatever becomes of the keys: an older log cannot bring
            // someone back in, and a key nobody can open cannot stop who takes its maker out.
            keep_log(space, &log)?;
            log.trusted_by(&self.person)?;
        }
        let lacks = |keys: &SpaceKeys| (1..=log.epoch()).any(|epoch| keys.get(epoch).is_none());
        if lacks(&keys)
            && let Some(remote) = transport.spaces()?.into_iter().find(|s| s.id == id)
        {
            let given = self.keys_of(&log, &remote, transport);
            keep_keys(space, &given, &remote)?;
            for epoch in 1..=log.epoch() {
                if let Some(key) = given.get(epoch) {
                    keys.insert(epoch, key.clone());
                }
            }
        }
        Ok(Trust { log, keys })
    }

    /// Moves out of the log of a folder the entries of a branch that lost: the program that fills it
    /// keeps one of two branches this person made on two devices, and may do it while one of them
    /// adds to the other. An entry is of the lost branch when the one it follows is, and that is
    /// known only of the entries this device had there itself, and of what follows them. One that
    /// follows something else, or is of a kind this version does not know, stays.
    fn cut_lost_branch(
        &self,
        space: &mut Space,
        log: &Log,
        transport: &dyn Transport,
    ) -> Result<()> {
        let id = space.manifest().id.clone();
        let there = match transport.log(&id, 0) {
            Err(TransportError::NotFound) => return Ok(()),
            there => there?,
        };
        let known = log.entries();
        let same = known.iter().zip(&there).take_while(|(a, b)| a == b).count();
        if same == 0 || same == there.len() || !log.is_only_of(&self.person) {
            return Ok(());
        }
        // A branch that lost once may be the one that stayed in the end.
        let mut lost = lost_branch(space)?;
        for entry in &known[..same] {
            lost.remove(&BASE64.encode(hash_of(entry)));
        }
        lost.extend(
            known[same..]
                .iter()
                .map(|entry| BASE64.encode(hash_of(entry))),
        );
        let me = self.person.account_id();
        let mut cut = Vec::new();
        for (n, entry) in (1..).zip(&there).skip(same) {
            let Some(head) = Head::of(&id, entry) else {
                continue;
            };
            let follows = lost.contains(&BASE64.encode(head.previous));
            if follows && head.actor == me && !head.is_newer() {
                lost.insert(BASE64.encode(hash_of(entry)));
                cut.push((n, entry));
            }
        }
        // From the end, so what is left has no hole if it stops half way.
        for (n, entry) in cut.into_iter().rev() {
            transport.cut_log(&id, n, entry)?;
        }
        Ok(())
    }

    /// Counts how often someone could write no more, and says when it last was this person.
    fn ended(&self, log: &Log) -> String {
        json!([log.ends(), log.ended(&self.person.account_id())]).to_string()
    }

    /// The keys of the space this device does not have, and who made them.
    pub fn missing_keys(&self, space: &Space) -> Result<Vec<MissingKey>> {
        Ok(self.trust(space)?.missing())
    }

    /// Notes which keys are missing. When one came that was not here, what it opens is asked for
    /// again.
    fn keep_lacked(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        trust: &Trust,
    ) -> Result<()> {
        let lacks: Vec<u32> = trust.missing().iter().map(|key| key.epoch).collect();
        let before: Vec<u32> = space
            .sync_value(LACKED)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        if lacks == before {
            return Ok(());
        }
        if before.iter().any(|epoch| !lacks.contains(epoch)) {
            // Whatever was tried without it does not count.
            space.set_sync_value(RECHECKED, None)?;
            self.start_over(space, transport)?;
        }
        let lacks = (!lacks.is_empty()).then(|| json!(lacks).to_string());
        space.set_sync_value(LACKED, lacks.as_deref())?;
        Ok(())
    }

    /// The carrier does not have the space. Whoever made it can bring it back, with its log, to a
    /// server that lost everything; it refuses when the space is there and the person is out.
    fn make_again(&self, space: &Space, trust: &Trust, transport: &dyn Transport) -> Result<()> {
        let id = &space.manifest().id;
        if !trust.log.made_by(&self.person) {
            return Err(SyncError::Gone);
        }
        let key = trust.keys.get(1).ok_or(KeyError::Locked)?;
        let wrapped = key.wrap(&self.person.box_key())?;
        let name = trust.keys.seal_name(id, &space.manifest().name)?;
        let first = &trust.log.entries()[0];
        match transport.make_space_again(id, &name, &wrapped, first) {
            Ok(()) => self.give_back(id, trust, 1, transport),
            Err(TransportError::Refused { code, .. }) if code == "space_exists" => {
                Err(SyncError::Gone)
            }
            Err(TransportError::Refused { code, .. }) if code == "space_deleted" => {
                Err(SyncError::Deleted)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Adds the entries a carrier lost, all of them signed by whoever made them, with the keys
    /// this person may give.
    fn give_back(
        &self,
        id: &str,
        trust: &Trust,
        have: usize,
        transport: &dyn Transport,
    ) -> Result<()> {
        let missing = &trust.log.entries()[have..];
        if missing.is_empty() {
            return Ok(());
        }
        let me = self.person.account_id();
        let manages = self.role(&trust.log)? >= Role::Admin;
        let mut keys = Vec::new();
        for (account, member) in trust.log.members() {
            if !manages && *account != me {
                continue;
            }
            // Someone who was in already has the keys of before.
            let was_in = trust.log.role_at(account, have as u64).is_some();
            let from = if was_in {
                trust.log.epoch_at(have as u64)
            } else {
                0
            };
            for epoch in from + 1..=trust.log.epoch() {
                keys.extend(sealed(trust, account, &member.box_key, epoch)?);
            }
        }
        transport.give_log_back(id, have as u64, missing, &keys)?;
        Ok(())
    }

    /// Changes who is in a space. Taking someone out changes its key too, in the same step, so
    /// they cannot read what comes after.
    pub fn change_members(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        changes: &[Entry],
    ) -> Result<()> {
        self.amend(space, transport, false, |_| Ok(changes.to_vec()))?;
        Ok(())
    }

    /// Changes the key of a space although nobody left: when the one in use cannot be opened, or
    /// others may have it. Everyone in the space gets the new one.
    pub fn change_key(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        self.amend(space, transport, true, |_| Ok(Vec::new()))?;
        Ok(())
    }

    /// The change, with the last number of each device of someone who will not write any more, as
    /// the signatures of their updates show it. With what a copy of the space knows it only
    /// looks at what came since its last round; without one, at every update.
    pub(crate) fn with_last(
        &self,
        id: &str,
        known: Option<&Space>,
        transport: &dyn Transport,
        log: &Log,
        change: &Entry,
    ) -> Result<Entry> {
        let mut change = change.clone();
        let (account, then, last) = match &mut change {
            Entry::Remove { account, last } => (account, None, last),
            Entry::Member {
                account,
                role,
                last,
                ..
            } => (account, Some(*role), last),
            _ => return Ok(change),
        };
        let before = log.member(account).map(|member| member.role);
        let Some(sign_key) = log.sign_key(account) else {
            return Ok(change);
        };
        if !ends_writing(before, then) {
            return Ok(change);
        }
        let mut found = BTreeMap::<String, u64>::new();
        let mut cursor = String::new();
        if let Some(space) = known {
            cursor = space.sync_value(CURSOR)?.unwrap_or_default();
            for (name, seq) in space
                .sync_applied()?
                .into_iter()
                .chain(space.sync_waiting_of()?)
            {
                if name.split_once('.').is_some_and(|(who, _)| who == account) {
                    *found.entry(id_of(&name).to_owned()).or_default() += seq;
                }
            }
        }
        loop {
            self.go_on()?;
            let page = transport.pull(id, &cursor, PULL_COUNT)?;
            for update in page.updates.iter().filter(|u| u.account == *account) {
                let header = Header {
                    space: id,
                    device: &update.device,
                    seq: update.seq,
                    epoch: update.epoch,
                };
                let next = found.get(&update.device).copied().unwrap_or(0) + 1;
                if update.seq == next
                    && header
                        .verify(sign_key, &update.ct, &update.signature)
                        .is_ok()
                {
                    found.insert(update.device.clone(), next);
                }
            }
            if !page.more || page.updates.is_empty() || page.cursor == cursor {
                break;
            }
            cursor = page.cursor;
        }
        let mut found: Vec<(String, u64)> = found
            .into_iter()
            .filter(|(device, seq)| *seq > 0 && is_device(device))
            .collect();
        // Nobody has that many. Of someone who does, the ones that wrote most count.
        found.sort_by_key(|(_, seq)| std::cmp::Reverse(*seq));
        found.truncate(MAX_DEVICES);
        found.sort();
        *last = found;
        Ok(change)
    }

    /// Adds to the log what `plan` makes of it, again from the start when someone else adds
    /// something first. Whoever comes in gets every key; when someone is taken out, or has left
    /// before, everyone who stays gets a new one.
    pub(crate) fn amend(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        new_key: bool,
        plan: impl Fn(&Log) -> Result<Vec<Entry>>,
    ) -> Result<Trust> {
        let id = space.manifest().id.clone();
        let me = self.person.account_id();
        let mut whole = false;
        for _ in 0..5 {
            let trust = self.refresh(space, transport, &mut Report::default())?;
            let after = trust.at().n;
            let changes = plan(&trust.log)?;
            let mut log = trust.log.clone();
            let mut entries = Vec::new();
            let known = (!whole).then_some(&*space);
            for change in &changes {
                let change = self.with_last(&id, known, transport, &log, change)?;
                entries.push(log.add(&self.person, &change)?);
            }
            let mut keys = Vec::new();
            for (account, member) in log.members() {
                if trust.log.member(account).is_none() {
                    for epoch in 1..=trust.log.epoch() {
                        keys.extend(sealed(&trust, account, &member.box_key, epoch)?);
                    }
                }
            }
            // A plan with nothing in it is about the key. One that is missing here may be missing
            // everywhere, so whoever changes something mends that too.
            let stays = log.member(&me).is_some_and(|m| m.role >= Role::Admin);
            let mends = !trust.has_key() && !entries.is_empty();
            if stays && (log.needs_epoch() || new_key || mends) {
                let key = SpaceKey::generate();
                let epoch = log.epoch() + 1;
                let commit = commit(&id, epoch, &key);
                entries.push(log.add(&self.person, &Entry::Epoch { epoch, commit })?);
                for (account, member) in log.members() {
                    keys.push(SealedKey {
                        account: account.clone(),
                        epoch,
                        key: key.wrap(&member.box_key)?,
                    });
                }
            }
            if entries.is_empty() {
                return Ok(trust);
            }
            match transport.append_log(&id, after, &entries, &keys) {
                Ok(()) if log.member(&me).is_none() => {
                    // Whoever left cannot ask for it any more.
                    keep_log(space, &log)?;
                    return Ok(Trust { log, ..trust });
                }
                Ok(()) => return self.refresh(space, transport, &mut Report::default()),
                Err(TransportError::LogConflict) => {}
                // They sent more meanwhile, or something this device never saw.
                Err(TransportError::Refused { code, .. })
                    if code == "updates_missing" && !whole =>
                {
                    whole = true;
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(TransportError::LogConflict.into())
    }

    fn go_on(&self) -> Result<()> {
        match self.stop.load(Ordering::SeqCst) {
            true => Err(SyncError::Stopped),
            false => Ok(()),
        }
    }

    /// Leaves the space alone for a moment when it has been locked for a whole turn.
    fn give_way(&mut self) {
        let free = self.held.1.map_or(PAUSE, |end| end.elapsed());
        if free < PAUSE && self.held.0 >= TURN {
            std::thread::sleep(PAUSE - free);
        }
        if free >= PAUSE || self.held.0 >= TURN {
            self.held.0 = Duration::ZERO;
        }
    }

    /// Works on the space in one transaction, as the only copy of the package that writes under
    /// its device id: another copy becomes another device first.
    fn write<T>(
        &mut self,
        space: &mut Space,
        trust: &Trust,
        work: impl FnOnce(&mut Replica<'_>, &Work<'_>, &mut LoroBodies) -> Result<T>,
    ) -> Result<T> {
        self.go_on()?;
        if Timestamp::now().0.max(0) as u64 >= MAX_CLOCK >> 16 {
            return Err(SyncError::Setup(
                "the clock of this computer is past the year 2200: set it right to sync".into(),
            ));
        }
        self.give_way();
        let id = space.manifest().id.clone();
        let Engine {
            person,
            bodies,
            copies,
            ..
        } = self;
        let with = Work {
            id: &id,
            person,
            trust,
        };
        let mut noted = None;
        let start = Instant::now();
        let out = space.replicate(|replica| -> Result<T> {
            let mark = replica.value(MARK)?;
            let known = copies.knows(&with.copy_of(replica), mark.as_deref());
            if !known {
                with.go_on_as_new_device(replica, Again::Queued, bodies)?;
            }
            if let Some(folder) = &copies.folder {
                bodies.note_in(folder.join(format!("{}.trying", with.copy_of(replica))));
            }
            let out = work(replica, &with, bodies)?;
            if !known || replica.is_numbered() {
                let next = ulid::Ulid::generate().to_string();
                let name = with.copy_of(replica);
                let marks = mark.into_iter().filter(|_| known).chain([next.clone()]);
                // Noted before the package has it: stopping between the two leaves both good.
                copies
                    .note(&name, marks.collect())
                    .map_err(knode_format::Error::from)?;
                replica.set_value(MARK, Some(&next))?;
                noted = Some((name, next));
            }
            Ok(out)
        })?;
        self.held = (self.held.0 + start.elapsed(), Some(Instant::now()));
        if let Some((name, mark)) = noted {
            // If it fails, the note still has the mark, with the one before.
            let _ = self.copies.note(&name, vec![mark]);
        }
        Ok(out)
    }

    /// Queues what changed here, without sending it. [`sync`](Self::sync) does it too. What the
    /// space had before sync waits for the first round.
    pub fn capture(&mut self, space: &mut Space) -> Result<()> {
        if !space.has_local_changes()? {
            return Ok(());
        }
        let trust = self.trust(space)?;
        self.capture_all(space, &trust)
    }

    /// One round: takes what others sent, then sends what changed here, then the files.
    pub fn sync(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        if space.starts_sync_again()? {
            self.start_again(space, transport)?;
        }
        let mut report = self.rounds(space, transport)?;
        let left_out = self.bodies.take_left_out().into_iter();
        report.refused.extend(left_out.map(|reason| Refusal {
            device: String::new(),
            seq: 0,
            reason,
        }));
        report.left_out = space.sync_left_out()?;
        Ok(report)
    }

    fn rounds(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        let done = self.try_rounds(space, transport);
        match &done {
            // The line was cut: the next round goes on from what came. Not from the last page, which
            // says that nothing comes after it.
            Err(e) if e.is_temporary() => {
                if let Some(pages) = self.read_before.get_mut(&space.manifest().id) {
                    pages.retain(|_, page| page.more);
                }
            }
            _ => {
                self.read_before.remove(&space.manifest().id);
            }
        }
        done
    }

    /// A page of a space that was read before, once.
    fn read_page(&mut self, space: &str, cursor: &str) -> Option<Page> {
        self.read_before.get_mut(space)?.remove(cursor)
    }

    fn try_rounds(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        match self.round(space, transport) {
            // Another copy of this space wrote as this device, where no note could tell.
            Err(SyncError::Transport(TransportError::Conflict)) => {
                self.send_everything(space)?;
                self.round(space, transport)
            }
            // The carrier lost updates it had, as a server put back from a backup.
            Err(SyncError::Transport(TransportError::Refused { code, .. }))
                if code == "seq_gap" =>
            {
                if transport.teams().is_some() {
                    space.set_sync_value(GIVE_BACK, Some(GIVE_ALL))?;
                } else {
                    self.send_everything(space)?;
                }
                self.round(space, transport)
            }
            Err(SyncError::Log(LogError::Changed)) if self.take_theirs(space, transport)? => {
                self.round(space, transport)
            }
            done => done,
        }
    }

    /// Two devices of one person made the same entry of the log while they could not see each
    /// other: the first one, by adding the same space, or a later one, by changing its key. The
    /// carrier kept that of the other device, so what this one sent since is under a key nobody
    /// has. It starts again from the log of the carrier and merges what it has, as a space both
    /// already had. Returns whether that was it.
    ///
    /// Only for a space nobody else was ever in: every entry is signed by this person, so a
    /// carrier can choose between two they made and never let anyone in.
    fn take_theirs(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<bool> {
        if transport.teams().is_some() {
            return Ok(false);
        }
        let id = space.manifest().id.clone();
        let Some(remote) = transport.spaces()?.into_iter().find(|s| s.id == id) else {
            return Ok(false);
        };
        let theirs = match self.first_trust(&remote, transport) {
            Ok(trust) => trust.log,
            Err(e) if e.is_temporary() => return Err(e),
            Err(_) => return Ok(false),
        };
        let ours = self.trust(space)?.log;
        let (one, other) = (ours.entries(), theirs.entries());
        let forked = !one.starts_with(other) && !other.starts_with(one);
        if !forked || !ours.is_only_of(&self.person) || !theirs.is_only_of(&self.person) {
            return Ok(false);
        }
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        checked.remove(&id);
        drop(checked);
        // More of the branch that lost may come: it is known by what it follows.
        let same = one.iter().zip(other).take_while(|(a, b)| a == b).count();
        let mut lost = lost_branch(space)?;
        lost.extend(
            one[same..]
                .iter()
                .map(|entry| BASE64.encode(hash_of(entry))),
        );
        for entry in other {
            lost.remove(&BASE64.encode(hash_of(entry)));
        }
        // Whatever stops it from here on, the next round goes on.
        space.set_starts_sync_again(true)?;
        let was = space.sync_device()?;
        let sent = space.sync_applied()?;
        let was = sent
            .into_iter()
            .find(|(device, _)| Some(device) == was.as_ref());
        self.start_again(space, transport)?;
        space.set_sync_value(LOST_BRANCH, Some(&json!(lost).to_string()))?;
        space.set_sync_value(GAVE_UP, was.map(|was| json!(was).to_string()).as_deref())?;
        Ok(true)
    }

    /// Goes on as a new device and queues the whole state as its first updates: whatever became
    /// of the updates of the old one, everything this space has reaches the others.
    fn send_everything(&mut self, space: &mut Space) -> Result<()> {
        let trust = self.trust(space)?;
        self.write(space, &trust, |replica, with, bodies| {
            with.queue_changes(replica, bodies)?;
            with.go_on_as_new_device(replica, Again::Everything, bodies)
        })
    }

    fn round(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        let id = space.manifest().id.clone();
        let mut report = Report::default();
        let mut trust = self.refresh(space, transport, &mut report)?;
        self.keep_lacked(space, transport, &trust)?;
        let (state, lost) = self.mend(space, transport)?;
        report.lost = lost;
        self.keep_role(space, &trust)?;
        if let Some(changed) = self.tend(space, transport, &trust, state.as_ref())? {
            trust = changed;
            report.team_changed = true;
        }
        report.keys_missing = trust.missing();
        self.welcome(space, transport, &trust)?;
        // A server keeps every update, so a new device reads again those with a text that is kept
        // apart here. In a folder a snapshot takes their place: there the whole update waits.
        let holds = transport.teams().is_some() && trust.log.everyone().count() > 1;
        self.bodies.hold(holds);
        self.capture_all(space, &trust)?;
        if self.early {
            // Nothing from the server is merged with what is here until this device believes it, and
            // then it compares both.
            let queued = space.sync_waiting()?.0;
            if self.role(&trust.log)? == Role::Reader || !trust.has_key() {
                report.kept_here = queued;
            } else {
                report.lost = report.lost.max(queued);
            }
            report.waiting = waiting(space)?;
            report.missing = 1;
            return Ok(report);
        }
        let gives = match space.sync_value(GIVE_BACK)?.as_deref() {
            Some(GIVE_NONE) => self.role(&trust.log)? != Role::Reader,
            value => value.is_some(),
        };
        // What waits may have what it needed since. After a restore it may be what others wrote again
        // and a round that did not end left there: see below.
        if !gives {
            self.drain(space, &trust, Erased::Wait, &mut report)?;
        }
        if space.sync_value(CURSOR)?.is_none() {
            self.apply_snapshots(space, transport, &trust, &mut report)?;
        }
        let mut cursor = space.sync_value(CURSOR)?.unwrap_or_default();
        let mut tried_snapshots = false;
        let mut there = There::default();
        let mut known = never(space.sync_value(NEVER)?);
        let mut late = known.clone();
        if gives {
            cursor.clear();
        }
        let mut heads;
        let mut variants;
        loop {
            self.go_on()?;
            let page = match self.read_page(&id, &cursor) {
                Some(page) => page,
                None => transport.pull(&id, &cursor, PULL_COUNT)?,
            };
            let stuck = page.more && (page.updates.is_empty() || page.cursor == cursor);
            if (stuck && !page.gap) || report.refused.len() > MAX_REFUSED {
                let why = "the updates of this space do not end";
                return Err(TransportError::refused("bad_answer", why).into());
            }
            if page.gap && page.updates.is_empty() && !tried_snapshots {
                tried_snapshots = true;
                self.apply_snapshots(space, transport, &trust, &mut report)?;
                cursor = space.sync_value(CURSOR)?.unwrap_or_default();
                continue;
            }
            let mut checked = Vec::new();
            let look = |trust: &Trust| -> Vec<_> {
                let updates = page.updates.iter();
                updates.map(|update| check(&id, update, trust)).collect()
            };
            let mut verdicts = look(&trust);
            if verdicts.iter().any(|v| v.as_ref().is_err_and(|e| e.ahead)) {
                let had = trust.log.entries().len();
                trust = self.refresh(space, transport, &mut report)?;
                self.keep_role(space, &trust)?;
                // What the new entries say is about everything that was read, not only from here.
                if trust.log.entries().len() > had {
                    known = never(space.sync_value(NEVER)?);
                    for (device, first) in &known {
                        let seen = late.entry(device.clone()).or_insert(*first);
                        *seen = (*seen).min(*first);
                    }
                    if gives {
                        cursor.clear();
                        there = There::default();
                        continue;
                    }
                }
                verdicts = look(&trust);
            }
            for (update, verdict) in page.updates.iter().zip(verdicts) {
                match verdict {
                    Ok(payload) => {
                        if gives {
                            there.note(&trust, update, &payload, &late);
                        }
                        checked.push(Checked {
                            device: name_of(&update.account, &update.device),
                            seq: update.seq,
                            signature: update.signature.clone(),
                            payload,
                        });
                    }
                    Err(refused) => {
                        if refused.late && transport.teams().is_some() {
                            let device = name_of(&update.account, &update.device);
                            let first = late.entry(device).or_insert(update.seq);
                            *first = update.seq.min(*first);
                        }
                        report.refused.push(Refusal {
                            device: update.device.clone(),
                            seq: update.seq,
                            reason: refused.reason,
                        });
                    }
                }
            }
            if late != known {
                // Before what may name them.
                space.set_sync_value(NEVER, Some(&json!(late).to_string()))?;
            }
            self.receive(space, &trust, checked, &page.cursor, &page.forked)?;
            let erased = if page.more {
                Erased::Wait
            } else {
                Erased::Last
            };
            // What others wrote again of what a server lost goes in once this device has given it
            // the same names: before, it would be there twice for a moment.
            if !gives {
                self.drain(space, &trust, erased, &mut report)?;
            }
            heads = page.heads;
            variants = page.variants;
            let done = !page.more && (page.updates.is_empty() || page.cursor == cursor);
            cursor = page.cursor;
            if done || (!page.more && !page.gap) {
                break;
            }
        }
        if gives {
            // What came before the server lost it, and this device had not applied yet, whole or some
            // change of it: maybe nobody else has it.
            let past = |(device, seq): (String, u64)| there.last_of(&device) < seq;
            let past = space.sync_waiting_last()?.into_iter().any(past);
            let was_on = space.sync_was_on()?;
            if past || was_on {
                self.drain(space, &trust, Erased::Last, &mut report)?;
                self.try_held(space, &trust, &mut report)?;
            }
            if was_on {
                // The texts of when it synced before are merged there.
                self.capture_base(space, &trust)?;
            }
            self.give_what_was_lost(space, &trust, &there)?;
            self.drain(space, &trust, Erased::Last, &mut report)?;
        }
        // After the server lost updates, what some device had of them is only in a snapshot, and
        // nothing else says that it is missing.
        // An update nobody has the key of any more may be there too.
        let refused = report.refused.iter().any(|r| !r.device.is_empty());
        self.try_held(space, &trust, &mut report)?;
        let waits = waiting(space)? > 0;
        match &state {
            Some(state) if state.restored_at.is_some() || waits => {
                self.see_snapshot(space, transport, &trust, state, &mut report)?;
            }
            None if (refused || waits) && !tried_snapshots => {
                self.apply_snapshots(space, transport, &trust, &mut report)?;
            }
            _ => {}
        }
        if refused {
            space.set_sync_value(RECHECK, Some("1"))?;
            if space.sync_value(RECHECKING)?.is_none() {
                space.set_sync_value(RECHECKED, None)?;
                let mut since = not_whole(space)?;
                since.remove(REFUSED);
                space.set_sync_value(NOT_WHOLE, Some(&json!(since).to_string()))?;
            }
        }
        if report.team_changed {
            space.set_sync_value(RECHECKED, None)?;
        }
        space.set_sync_value(RECHECKING, None)?;

        let unseen = self.apply_variants(space, &trust, &variants, &mut report)?;

        self.capture_base(space, &trust)?;
        self.capture_all(space, &trust)?;
        if transport.teams().is_none() {
            // The program that fills a folder may have replaced the log since the round began, and
            // what is queued would be under a key nobody has.
            self.refresh(space, transport, &mut report)?;
        }
        self.send(space, transport, &id, &trust, &mut report)?;
        self.send_blobs(space, transport, &id, &trust, &mut report)?;
        self.try_held(space, &trust, &mut report)?;
        report.waiting = waiting(space)?;
        report.missing = missing(space, &heads)? + unseen;
        if state.is_none() {
            self.owe_lost(space, &heads)?;
        }
        if is_whole(space, &report)? {
            let cursor = space.sync_value(CURSOR)?;
            if space.sync_value(WHOLE)? != cursor {
                space.set_sync_value(WHOLE, cursor.as_deref())?;
            }
        }
        let before = not_whole(space)?;
        let waiting = space.sync_waiting_of()?.into_iter();
        let waiting = waiting.chain(space.sync_held()?);
        let mut now: Vec<String> = waiting.map(|(device, _)| device).collect();
        now.extend(space.sync_value(RECHECK)?.map(|_| REFUSED.to_owned()));
        let since = |what: String| {
            let at = before.get(&what).copied();
            (what, at.unwrap_or_else(now_seconds))
        };
        let now: BTreeMap<_, _> = now.into_iter().map(since).collect();
        if now != before {
            let now = (!now.is_empty()).then(|| json!(now).to_string());
            space.set_sync_value(NOT_WHOLE, now.as_deref())?;
        }
        self.snapshot_if_due(space, transport, &id, &trust, &mut report)?;
        Ok(report)
    }

    /// Sends again, as updates of a new device, what a server that came back from a backup has not:
    /// a snapshot would do only until someone else puts another in its place. From here on nothing
    /// this device writes names an update the server lost, so nobody waits for one.
    ///
    /// Nobody takes from an editor what other people wrote (see [`LoroBodies::refuse`]). So everyone
    /// writes the texts that were lost under the same new names, of nobody, also whoever wrote them
    /// and whoever can only read: see [`LoroBodies::renamed`].
    fn give_what_was_lost(
        &mut self,
        space: &mut Space,
        trust: &Trust,
        there: &There,
    ) -> Result<()> {
        let value = space.sync_value(GIVE_BACK)?;
        let all = value.as_deref() == Some(GIVE_ALL);
        let reads = self.role(&trust.log)? == Role::Reader;
        self.write(space, trust, |replica, with, bodies| {
            with.queue_changes(replica, bodies)?;
            let old = replica.device().to_owned();
            let sent = replica.last_sent()?;
            let last = |device: &str| there.last_of(device);
            let applied = replica.applied()?;
            let gone = applied
                .iter()
                .filter(|(device, seq)| *device != old && last(device) < *seq);
            let gone: Vec<_> = gone.map(|(device, _)| device.clone()).collect();
            // What this device sent without an answer, or while it did not sync, shows only in the
            // texts.
            let renamed = with.rename_lost_texts(replica, there, bodies)?;
            let lost = all || renamed || last(&old) < sent || !gone.is_empty();
            for (device, _) in replica.waiting_last()? {
                replica.forget_waiting(&device, last(&device))?;
            }
            // If the server is put back again from a newer backup, they are read again.
            for device in &gone {
                replica.lower_applied(device, last(device))?;
            }
            if reads {
                return Ok(replica.set_value(GIVE_BACK, Some(GIVE_NONE))?);
            }
            if lost {
                with.go_on_as_new_device(replica, Again::Restored, bodies)?;
                replica.lower_applied(&old, last(&old))?;
            }
            Ok(replica.set_value(GIVE_BACK, None)?)
        })
    }

    /// A folder may lose what another device sent, or this one under an id it had before: whoever has
    /// it makes a snapshot.
    fn owe_lost(&self, space: &mut Space, heads: &[(String, u64)]) -> Result<()> {
        let heads: BTreeMap<_, _> = heads.iter().cloned().collect();
        let ours = space.sync_device()?;
        let mut lost = space.sync_applied()?;
        lost.retain(|(device, seq)| {
            let there = heads.get(id_of(device)).copied().unwrap_or(0);
            Some(device) != ours.as_ref() && there < *seq
        });
        if !lost.is_empty() {
            let mut due = owed(space)?.unwrap_or_default();
            owe(&mut due, lost);
            space.set_sync_value(SNAPSHOT_DUE, Some(&json!(due).to_string()))?;
        }
        Ok(())
    }

    /// Compares what a carrier that keeps track of it has with what was sent. One that came back
    /// from a backup gets everything again: the updates it lost are not kept, but their content
    /// is.
    /// Returns how many updates of this device are gone from it and wait to be sent again.
    fn mend(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
    ) -> Result<(Option<SpaceState>, u64)> {
        let id = space.manifest().id.clone();
        self.head = 0;
        self.early = false;
        if let Some(place) = transport.files_in()? {
            if space.sync_value(FILES_IN)?.as_ref() != Some(&place) {
                space.forget_sent_blobs()?;
                space.set_sync_value(FILES_IN, Some(&place))?;
            }
        }
        let device = space.sync_device()?.unwrap_or_default();
        let sent = space.sync_sent()?;
        let mended = space
            .sync_value(MENDED)?
            .and_then(|v| v.parse::<i64>().ok());
        let today = now_seconds();
        let Some(state) = transport.state(&id, id_of(&device))? else {
            let checked = space
                .sync_value(FILES_CHECKED)?
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|at| (0..FILES_CHECK).contains(&(today - at)));
            let since = checked.map(|at| UNIX_EPOCH + Duration::from_secs(at.max(0) as u64));
            let lost = transport.lacks(&id, id_of(&device), sent, since)?;
            if checked.is_none() {
                space.set_sync_value(FILES_CHECKED, Some(&today.to_string()))?;
            }
            if lost == 0 || mended.is_some_and(|at| (today - at).abs() <= FOLDER_MEND_AGAIN) {
                return Ok((None, lost));
            }
            space.set_sync_value(MENDED, Some(&today.to_string()))?;
            // What only a snapshot had of the old id, and of others, needs one again.
            let owed: BTreeMap<_, _> = space.sync_applied()?.into_iter().collect();
            space.set_sync_value(SNAPSHOT_DUE, Some(&json!(owed).to_string()))?;
            self.send_everything(space)?;
            return Ok((None, 0));
        };
        let now = state
            .restored_at
            .map_or("never".into(), |at| at.to_string());
        let known = space.sync_value(RESTORED)?;
        let restored = known.is_some() && known.as_ref() != Some(&now);
        let may = mended.is_none_or(|at| (today - at).abs() > MEND_AGAIN);
        // Someone who can only read now sends nothing again, so what the server lacks of them stays so.
        let told = !restored && space.sync_value(GIVE_BACK)?.as_deref() == Some(GIVE_NONE);
        let lacks = state.last_seq < sent && !told;
        self.early = restored && !may;
        self.head = state.last_seq;
        if (restored || lacks) && may {
            space.forget_sent_blobs()?;
            if space.sync_value(GIVE_BACK)?.as_deref() != Some(GIVE_ALL) {
                space.set_sync_value(GIVE_BACK, Some("1"))?;
            }
            if owed(space)?.is_none() {
                // Its snapshot is as old as the backup.
                space.set_sync_value(SNAPSHOT_DUE, Some("{}"))?;
            }
            // The cursor is of the server as it was.
            space.set_sync_value(WHOLE, None)?;
            space.set_sync_value(MENDED, Some(&today.to_string()))?;
        }
        if !restored || may {
            space.set_sync_value(RESTORED, Some(&now))?;
        }
        let lost = if may || !lacks {
            0
        } else {
            sent.saturating_sub(state.last_seq)
        };
        Ok((Some(state), lost))
    }

    /// Makes the space on this device refuse changes while the person may only read it. Someone
    /// who can write again sends all they have, with what they had not sent.
    fn keep_role(&mut self, space: &mut Space, trust: &Trust) -> Result<()> {
        let role = self.role(&trust.log)?;
        let reads = role == Role::Reader;
        space.set_may_purge(role >= Role::Admin)?;
        if trust.log.members().len() > 1 {
            space.meet_others(false)?;
        }
        let ended = self.ended(&trust.log);
        let before = space.sync_value(ENDED)?;
        let was = |text: &str| serde_json::from_str::<(u64, u64)>(text).unwrap_or_default();
        let (known, now) = (was(before.as_deref().unwrap_or_default()), was(&ended));
        let changes = space.is_read_only()? != reads;
        // What was queued before does not count any more, also when this device was away while
        // the person was out, or could only read, and saw none of it.
        if !reads && (changes || known.1 != now.1) {
            let mut untaken = Vec::new();
            if role < Role::Admin {
                // What was erased and not even noted yet too.
                self.capture_all(space, trust)?;
                untaken = self.untaken_purges(space, trust)?;
            }
            self.take_back_purges(space, trust, &untaken)?;
            if space.sync_value(GIVE_BACK)?.is_some() {
                // It could only read when the server lost something: see what first.
                space.set_sync_value(GIVE_BACK, Some(GIVE_ALL))?;
            } else {
                self.send_everything(space)?;
            }
            self.read_again(space, trust, &untaken)?;
        }
        if changes {
            space.set_read_only(reads)?;
        }
        if known != now {
            // While the server did not have the entry that ended it, this device may have taken what
            // they went on writing. Nobody else will.
            let then = trust.log.ended_at(known.0);
            let late = |(name, seq): (String, u64)| trust.is_late(&name, seq, then);
            let served = space.sync_value(THROUGH)?.is_some_and(|at| !at.is_empty());
            if served
                && space.sync_value(GIVE_BACK)?.as_deref() != Some(GIVE_ALL)
                && space.sync_applied()?.into_iter().any(late)
            {
                space.set_sync_value(GIVE_BACK, Some("1"))?;
            }
            if served {
                self.drop_late(space, trust, then)?;
            }
            // The last snapshot may be of someone who does not count now.
            if known.0 != now.0 && role >= Role::Admin {
                space.set_sync_value(SNAPSHOT_DUE, Some("1"))?;
            }
            space.set_sync_value(ENDED, Some(&ended))?;
        }
        Ok(())
    }

    /// Forgets the late updates that wait, read before this device had the entry that says so.
    fn drop_late(&mut self, space: &mut Space, trust: &Trust, then: u64) -> Result<()> {
        let mut waiting = space.sync_waiting_each()?;
        waiting.retain(|(name, seq)| trust.is_late(name, *seq, then));
        if waiting.is_empty() {
            return Ok(());
        }
        self.write(space, trust, |replica, _, _| {
            let mut late = never(replica.value(NEVER)?);
            for (device, seq) in &waiting {
                replica.forget_waiting(device, seq - 1)?;
                let first = late.entry(device.clone()).or_insert(*seq);
                *first = (*first).min(*seq);
            }
            Ok(replica.set_value(NEVER, Some(&json!(late).to_string()))?)
        })
    }

    /// The notes this person erased for good and that nobody took from them, because by then they
    /// were not an admin any more.
    fn untaken_purges(&self, space: &Space, trust: &Trust) -> Result<Vec<String>> {
        let me = self.person.account_id();
        let taken = |(device, seq, n): &(String, u64, u64)| {
            trust.log.counts(&me, device, *seq, *n) && trust.log.purges(&me, *n)
        };
        let said = purges(space.sync_value(PURGES)?).into_iter();
        Ok(said
            .filter(|(_, places)| !places.iter().any(taken))
            .map(|(node, _)| node)
            .collect())
    }

    /// Those notes come back here too, so every device has the same.
    fn take_back_purges(&mut self, space: &mut Space, trust: &Trust, of: &[String]) -> Result<()> {
        if of.is_empty() {
            return Ok(());
        }
        self.write(space, trust, |replica, with, bodies| {
            with.queue_changes(replica, bodies)?;
            for node in of {
                replica.take_back_purge(node)?;
            }
            Ok(())
        })
    }

    /// Reads all there is in the carrier again: what was here of those notes is gone.
    fn read_again(&mut self, space: &mut Space, trust: &Trust, of: &[String]) -> Result<()> {
        if of.is_empty() {
            return Ok(());
        }
        self.write(space, trust, |replica, _, _| {
            let mut said = purges(replica.value(PURGES)?);
            said.retain(|node, _| !of.contains(node));
            replica.set_value(PURGES, Some(&json!(said).to_string()))?;
            replica.forget_applied()?;
            replica.set_value(CURSOR, None)?;
            replica.set_value(SNAPSHOT_SEEN, None)?;
            Ok(())
        })
    }

    /// Whether an earlier round refused an update that was not asked for again since.
    pub fn has_refused(space: &Space) -> Result<bool> {
        Ok(space.sync_value(RECHECK)?.is_some())
    }

    /// Whether the carrier did not take a snapshot, and it is tried again later.
    pub fn has_snapshot_refused(space: &Space) -> Result<bool> {
        Ok(space.sync_value(SNAPSHOT_RETRY)?.is_some())
    }

    /// Asks again for every update that is not applied: some may have been refused because they
    /// arrived broken. What is already applied is not applied twice.
    pub fn start_over(&self, space: &mut Space, transport: &dyn Transport) -> Result<bool> {
        if space.sync_value(RECHECK)?.is_none() {
            space.set_sync_value(RECHECKED, None)?;
            return Ok(false);
        }
        let done = space.sync_value(RECHECKED)?.unwrap_or_default();
        let (tries, next) = done.split_once(' ').unwrap_or_default();
        let (tries, next): (usize, i64) = (tries.parse().unwrap_or(0), next.parse().unwrap_or(0));
        let now = now_seconds();
        if tries >= RECHECK_WAITS.len() || now < next {
            return Ok(false);
        }
        let next = now + RECHECK_WAITS.get(tries + 1).unwrap_or(&0);
        space.set_sync_value(RECHECKED, Some(&format!("{} {next}", tries + 1)))?;
        space.set_sync_value(RECHECKING, Some("1"))?;
        let cursor = transport
            .cursor_of(&applied_ids(space)?)
            .unwrap_or_default();
        space.set_sync_value(RECHECK, None)?;
        space.set_sync_value(CURSOR, Some(&cursor))?;
        Ok(true)
    }

    /// Keeps what arrived, to be applied in its turn.
    fn receive(
        &mut self,
        space: &mut Space,
        trust: &Trust,
        updates: Vec<Checked>,
        cursor: &str,
        forked: &[String],
    ) -> Result<()> {
        if updates.is_empty() && space.sync_value(CURSOR)?.as_deref() == Some(cursor) {
            return Ok(());
        }
        self.write(space, trust, |replica, with, bodies| {
            with.queue_changes(replica, bodies)?;
            let alone = with.is_alone(replica, &updates)?;
            if !alone || forked.iter().any(|d| d == id_of(replica.device())) {
                with.go_on_as_new_device(replica, Again::Everything, bodies)?;
            }
            for update in updates {
                if update.seq > replica.proven_of(&update.device)? {
                    replica.wait(&Waiting {
                        device: update.device,
                        seq: update.seq,
                        payload: update.payload,
                    })?;
                }
            }
            replica.set_value(CURSOR, Some(cursor))?;
            Ok(())
        })
    }

    /// Applies the waiting updates whose turn has come.
    fn drain(
        &mut self,
        space: &mut Space,
        trust: &Trust,
        erased: Erased,
        report: &mut Report,
    ) -> Result<()> {
        let head = self.head;
        while space.sync_waiting()?.1 > 0 {
            let mut received = 0;
            let turn = self.write(space, trust, |replica, with, bodies| {
                with.queue_changes(replica, bodies)?;
                let until = Instant::now() + TURN;
                let turn = drain(replica, with, bodies, head, until, erased, &mut received)?;
                if matches!(turn, Turn::Stranger) {
                    with.go_on_as_new_device(replica, Again::Everything, bodies)?;
                }
                Ok(turn)
            })?;
            report.received += received;
            report.changed |= received > 0;
            if matches!(turn, Turn::Done) {
                break;
            }
        }
        Ok(())
    }

    /// Tries again the changes of texts that were kept apart: what they build on may be here now.
    fn try_held(&mut self, space: &mut Space, trust: &Trust, report: &mut Report) -> Result<()> {
        if report.team_changed {
            space.sync_try_held_again()?;
        }
        let gone = Timestamp(Timestamp::now().0 - HELD_MOST * 1000);
        let mut more = space.sync_held_is_due(gone)?;
        while more {
            let mut merged = 0;
            more = self.write(space, trust, |replica, with, bodies| {
                with.queue_changes(replica, bodies)?;
                bodies.hold(false);
                let until = Instant::now() + TURN;
                let more = with.try_held(replica, bodies, gone, until, &mut merged);
                bodies.hold(true);
                more
            })?;
            report.changed |= merged > 0;
        }
        Ok(())
    }

    /// Whoever comes in starts from a snapshot of an owner or an admin: what was written before
    /// they were in the space may build on something only that brings to them.
    fn welcome(&self, space: &mut Space, transport: &dyn Transport, trust: &Trust) -> Result<()> {
        if transport.teams().is_none() || self.role(&trust.log)? < Role::Admin {
            return Ok(());
        }
        let now = trust.log.everyone().count();
        let known = space.sync_value(SNAPSHOT_FOR)?;
        let known = known.and_then(|n| n.parse::<usize>().ok());
        if known == Some(now) {
            return Ok(());
        }
        if known.is_some_and(|known| known < now) && owed(space)?.is_none() {
            let owed: BTreeMap<_, _> = space.sync_applied()?.into_iter().collect();
            space.set_sync_value(SNAPSHOT_DUE, Some(&json!(owed).to_string()))?;
        }
        space.set_sync_value(SNAPSHOT_FOR, Some(&now.to_string()))?;
        Ok(())
    }

    /// Applies every one of the different updates that two copies of a package sent under one
    /// number. Those copies send all they have again when they see it, but one of them may be
    /// gone by then. Returns how many could not be applied yet.
    fn apply_variants(
        &mut self,
        space: &mut Space,
        trust: &Trust,
        variants: &[SealedUpdate],
        report: &mut Report,
    ) -> Result<u64> {
        let id = space.manifest().id.clone();
        let mut left = 0;
        for update in variants {
            let mark: String = update
                .signature
                .iter()
                .take(8)
                .map(|b| format!("{b:02x}"))
                .collect();
            let key = format!("variant:{}:{}:{mark}", update.device, update.seq);
            if space.sync_value(&key)?.is_some() {
                continue;
            }
            // One that is refused was not made by a copy.
            let Ok(payload) = check(&id, update, trust) else {
                continue;
            };
            let device = name_of(&update.account, &update.device);
            let applied = self.write(space, trust, |replica, with, bodies| {
                with.queue_changes(replica, bodies)?;
                // Its turn comes first.
                if replica.applied_of(&device)? < update.seq {
                    return Ok(false);
                }
                let Ok(content) = Update::decode(&payload) else {
                    return Ok(false);
                };
                let applied = with.apply(replica, &content, &device, bodies)?;
                replica.note_held(&device, update.seq)?;
                if applied {
                    replica.set_value(&key, Some("1"))?;
                }
                Ok(applied)
            })?;
            report.changed |= applied;
            left += u64::from(!applied);
        }
        // What waited may build on one of them.
        self.drain(space, trust, Erased::Last, report)?;
        Ok(left)
    }

    fn capture_all(&mut self, space: &mut Space, trust: &Trust) -> Result<()> {
        while space.has_changes_since_capture()? {
            let more = self.write(space, trust, |replica, with, bodies| {
                let until = Some(Instant::now() + TURN);
                let (update, more) = replica.capture_until(until, bodies)?;
                with.queue_all(replica, update, bodies)?;
                Ok(more)
            })?;
            if !more {
                break;
            }
        }
        Ok(())
    }

    /// Takes in what the space had before sync, after what others have so far.
    fn capture_base(&mut self, space: &mut Space, trust: &Trust) -> Result<()> {
        loop {
            let more = self.write(space, trust, |replica, with, bodies| {
                if !replica.is_base_pending() {
                    return Ok(false);
                }
                with.queue_changes(replica, bodies)?;
                let until = Some(Instant::now() + TURN);
                let (update, more) = replica.capture_base(until, bodies)?;
                // What a reader had before stays on this device.
                if !with.reads() {
                    with.queue_all(replica, update, bodies)?;
                }
                Ok(more)
            })?;
            if !more {
                break;
            }
        }
        if let Some(was) = space.sync_value(GAVE_UP)? {
            let (device, last): (String, u64) = serde_json::from_str(&was).unwrap_or_default();
            let mut owed: BTreeMap<_, _> = owed(space)?.unwrap_or_default();
            self.write(space, trust, |replica, _, _| {
                Ok(replica.set_applied(&device, last)?)
            })?;
            // A snapshot says it to the others.
            owe(&mut owed, [(device, last)]);
            space.set_sync_value(SNAPSHOT_DUE, Some(&json!(owed).to_string()))?;
            space.set_sync_value(GAVE_UP, None)?;
        }
        Ok(())
    }

    fn send(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        trust: &Trust,
        report: &mut Report,
    ) -> Result<()> {
        if self.role(&trust.log)? == Role::Reader {
            report.kept_here = space.sync_waiting()?.0;
            return Ok(());
        }
        loop {
            let device = space.sync_device()?.unwrap_or_default();
            let mut size = 0;
            let batch: Vec<Outgoing> = space
                .sync_outbox(PUSH_COUNT)?
                .into_iter()
                .take_while(|u| u.epoch != HELD)
                .take_while(|u| {
                    let first = size == 0;
                    size += u.ct.len();
                    first || size <= PUSH_BYTES
                })
                .collect();
            let Some(last) = batch.last().map(|u| u.seq) else {
                if space.sync_outbox(1)?.is_empty() {
                    return Ok(());
                }
                if !trust.has_key() {
                    report.kept_here = space.sync_waiting()?.0;
                    return Ok(());
                }
                // The key came: what waited for it goes out under it.
                self.write(space, trust, |replica, with, bodies| {
                    with.go_on_as_new_device(replica, Again::Queued, bodies)
                })?;
                continue;
            };
            let biggest = batch.iter().max_by_key(|u| u.ct.len()).cloned();
            let updates: Vec<SealedUpdate> = batch
                .into_iter()
                .map(|u| SealedUpdate {
                    account: self.person.account_id(),
                    device: id_of(&device).to_owned(),
                    seq: u.seq,
                    epoch: u.epoch,
                    ct: u.ct,
                    signature: u.signature,
                })
                .collect();
            transport.push(id, &updates).map_err(|e| match (e, &biggest) {
                (TransportError::Refused { code, message }, Some(biggest))
                    if code == "too_large" =>
                {
                    let what = name_what(space, id, &device, biggest, trust);
                    let message = match what {
                        Some(title) => format!(
                            "\"{title}\" has something bigger than the server accepts, and nothing \
                             is sent until it is smaller"
                        ),
                        None => message,
                    };
                    TransportError::Refused { code, message }
                }
                (e, _) => e,
            })?;
            report.sent += updates.len() as u64;
            self.write(space, trust, |replica, _, _| {
                // Unless it went on as another device meanwhile.
                if replica.device() == device {
                    replica.sent(last)?;
                }
                Ok(())
            })?;
        }
    }

    fn send_blobs(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        trust: &Trust,
        report: &mut Report,
    ) -> Result<()> {
        let ready = trust.has_key() && trust.keys.get(1).is_some();
        if self.role(&trust.log)? == Role::Reader || !ready {
            return Ok(());
        }
        let device = space.sync_device()?.unwrap_or_default();
        for hash in space.blobs_to_send()? {
            self.go_on()?;
            let name = blob_name(&trust.keys, &hash)?;
            if !transport.has_blob(id, &name)? {
                // A file that was damaged here is not sent: another device may have it whole.
                let Ok(Some(bytes)) = space.read_blob(&hash) else {
                    continue;
                };
                match transport.put_blob(id, &name, &trust.keys.seal_blob(id, &name, &bytes)?) {
                    Ok(()) => report.blobs_sent += 1,
                    // One file it does not take, such as a too big one, does not stop the rest.
                    Err(e @ TransportError::Refused { .. }) => {
                        report.files_refused.push((hash, e.to_string()));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            space.blob_sent(&hash, &device)?;
        }
        Ok(())
    }

    /// Brings the file of an attachment that is not on this device. Returns whether the carrier
    /// has it: the device that attached it may not have sent it yet.
    pub fn fetch_blob(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        hash: &str,
    ) -> Result<bool> {
        if space.blob_path(hash)?.is_some() {
            return Ok(true);
        }
        let id = space.manifest().id.clone();
        // The space may move to another carrier before the file is here.
        let device = space.sync_device()?.unwrap_or_default();
        let trust = self.trust(space)?;
        let name = blob_name(&trust.keys, hash)?;
        let Some(ct) = transport.get_blob(&id, &name)? else {
            return Ok(false);
        };
        space.fill_blob(hash, &trust.keys.open_blob(&id, &name, &ct)?)?;
        space.blob_sent(hash, &device)?;
        Ok(true)
    }

    /// Takes what is new and brings every file this device lacks, before the carrier forgets the
    /// space. Returns what could not come.
    pub fn bring_all(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Unbrought> {
        let report = self.sync(space, transport)?;
        let mut left = Unbrought {
            files: 0,
            updates: report.waiting + report.missing,
        };
        for hash in space.missing_blobs()? {
            self.go_on()?;
            match self.fetch_blob(space, transport, &hash) {
                Ok(true) => {}
                // The device that has it never sent it, or it is damaged there.
                Ok(false)
                | Err(SyncError::Key(_) | SyncError::Transport(TransportError::Refused { .. })) => {
                    left.files += 1;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(left)
    }

    /// Merges the snapshots of the carrier that have something this space does not.
    fn apply_snapshots(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        trust: &Trust,
        report: &mut Report,
    ) -> Result<()> {
        let id = space.manifest().id.clone();
        let believed = |snapshot: &SealedSnapshot| {
            snapshot.account == self.person.account_id()
                || trust.log.held(&snapshot.account, Role::Admin, trust.at().n)
        };
        let mut snapshots: Vec<_> = transport
            .snapshots(&id)?
            .into_iter()
            .map(|snapshot| (believed(&snapshot), snapshot))
            .collect();
        // A server keeps every update, and what it loses comes back as updates. So nobody has to
        // read the snapshot of an editor: it could have what no update has, and whatever is written
        // on top of that would reach nobody once another snapshot is in its place.
        if transport.teams().is_some() {
            snapshots.retain(|(believed, _)| *believed);
        }
        let last = match snapshots.is_empty() {
            true => None,
            false => transport.last_of_each(&id)?,
        };
        let last_of = |device: &str| {
            let mut all = last.iter().flatten();
            all.find(|(d, _)| d == id_of(device)).map(|(_, seq)| *seq)
        };
        if space.sync_value(CURSOR)?.is_none() {
            self.learn_purges(space, transport, trust, &snapshots)?;
        }
        for (believed, snapshot) in snapshots {
            let Some((cursor, mut update, seen)) = open_snapshot(&id, &snapshot, trust) else {
                report.refused.push(Refusal {
                    device: String::new(),
                    seq: 0,
                    reason: "a snapshot is not one of this space, or has not arrived whole".into(),
                });
                continue;
            };
            let devices = &update.devices;
            let head = self.head;
            let mine = snapshot.account == self.person.account_id();
            if !believed {
                // No more than what can be seen to exist.
                let known = |(d, seq): &(u32, u64)| {
                    let most = last_of(devices.get(*d as usize)?)?;
                    Some((*d, most.min(*seq)))
                };
                update.covers = update.covers.iter().filter_map(known).collect();
            }
            let covers: Vec<(String, u64)> = update
                .covers
                .iter()
                .filter_map(|(d, seq)| Some((devices.get(*d as usize)?.clone(), *seq)))
                .collect();
            if transport.teams().is_some()
                && covers.iter().any(|(d, seq)| trust.is_late(d, *seq, seen))
            {
                // It has what nobody takes any more, from before a server got its log back. The
                // others have that text under other names, and the updates bring it.
                continue;
            }
            let new = self.write(space, trust, |replica, with, bodies| {
                with.queue_changes(replica, bodies)?;
                let sent = replica.last_sent()?;
                if (mine || head > sent)
                    && covers
                        .iter()
                        .any(|(d, seq)| d == replica.device() && *seq > sent)
                {
                    with.go_on_as_new_device(replica, Again::Everything, bodies)?;
                }
                let mut new = false;
                for (device, seq) in &covers {
                    new |= replica.applied_of(device)? < *seq;
                }
                Ok(new || !believed)
            })?;
            if let Some(before) = owed(space)?.filter(|_| believed) {
                let has = |(device, seq): (&String, &u64)| {
                    covers.iter().any(|(d, s)| d == device && s >= seq)
                };
                let all = before.iter().all(has);
                let mut owed = before;
                owe(&mut owed, covers.iter().cloned());
                let owed = json!(owed).to_string();
                space.set_sync_value(SNAPSHOT_DUE, (!all).then_some(owed.as_str()))?;
            }
            // In parts, each whole nodes. The last one says what it covers, so one that is not
            // applied to the end is applied again.
            let (mut whole, mut waits) = (true, false);
            for part in split(update).into_iter().filter(|_| new) {
                (whole, waits) = self.write(space, trust, |replica, with, bodies| {
                    with.queue_changes(replica, bodies)?;
                    bodies.refuse(Others::default());
                    let whole = replica.apply(&part, Source::Snapshot, bodies)?;
                    // The program ended with a text of it before: it is tried again later.
                    Ok((whole, !whole && bodies.put_off()))
                })?;
                if !whole {
                    break;
                }
                report.changed = true;
            }
            if !whole {
                report.refused.push(Refusal {
                    device: String::new(),
                    seq: 0,
                    reason: if waits {
                        "Knode ended while it read a snapshot: it is tried again later".into()
                    } else {
                        "a snapshot has only part of a text".into()
                    },
                });
                continue;
            }
            // What the carrier has past them is still read, whatever the snapshot says.
            let ids: Vec<_> = covers
                .iter()
                .map(|(d, s)| (id_of(d).to_owned(), last_of(d).unwrap_or(*s).min(*s)))
                .collect();
            let exact = transport.cursor_of(&ids);
            if exact.is_none() && !believed {
                self.drain(space, trust, Erased::Wait, report)?;
                continue;
            }
            let cursor = exact.unwrap_or(cursor);
            if space.sync_value(WHOLE)?.is_none() {
                space.set_sync_value(WHOLE, Some(&cursor))?;
            }
            let now = space.sync_value(CURSOR)?.unwrap_or_default();
            let cursor = transport.join_cursors(&now, &cursor);
            space.set_sync_value(CURSOR, Some(&cursor))?;
            self.drain(space, trust, Erased::Wait, report)?;
        }
        Ok(())
    }

    /// Notes which nodes are over before a space that has just joined takes what the others wrote,
    /// so the text of one erased by then never gets here: the updates and the snapshots of before
    /// still have it. Only of nodes this device knows nothing of: what it has of any other goes to
    /// Recently Deleted, with all that is still to come. What a server sent for this is kept for the
    /// round, or for the next one if the line is cut, up to [`READ_BEFORE`], so a new device does not ask for everything twice. A folder is
    /// read again: what fills it may have brought more.
    fn learn_purges(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        trust: &Trust,
        snapshots: &[(bool, SealedSnapshot)],
    ) -> Result<()> {
        let id = space.manifest().id.clone();
        let mut found = Vec::new();
        let mut cursor = String::new();
        let keeps = transport.teams().is_some();
        // Those of other spaces, whose line was cut, count too.
        let others = self.read_before.iter().filter(|(space, _)| **space != id);
        let mut kept: usize = others
            .flat_map(|(_, pages)| pages.values())
            .flat_map(|page| &page.updates)
            .map(|update| update.ct.len())
            .sum();
        for (believed, snapshot) in snapshots {
            let Some((at, update, _)) = open_snapshot(&id, snapshot, trust) else {
                continue;
            };
            let covers = update.covers.iter();
            let covers: Vec<_> = covers
                .filter_map(|(d, seq)| {
                    Some((id_of(update.devices.get(*d as usize)?).to_owned(), *seq))
                })
                .collect();
            let at = transport.cursor_of(&covers).unwrap_or(at);
            if *believed {
                cursor = transport.join_cursors(&cursor, &at);
            }
            found.extend(only_purges(update).map(|purges| (None, purges)));
        }
        loop {
            self.go_on()?;
            let page = match self.read_page(&id, &cursor) {
                Some(page) => page,
                None => transport.pull(&id, &cursor, PULL_COUNT)?,
            };
            for update in page.updates.iter().chain(&page.variants) {
                let device = name_of(&update.account, &update.device);
                if let Ok(payload) = check(&id, update, trust)
                    && let Ok(update) = Update::decode(&payload)
                    && let Some(purges) = only_purges(update)
                {
                    found.push((Some(device), purges));
                }
            }
            let next = page.cursor.clone();
            let ends = !page.more || page.updates.is_empty() || next == cursor;
            kept += page.updates.iter().map(|u| u.ct.len()).sum::<usize>();
            if keeps && kept <= READ_BEFORE {
                let pages = self.read_before.entry(id.clone()).or_default();
                pages.insert(cursor, page);
            }
            if ends {
                break;
            }
            cursor = next;
        }
        if found.is_empty() {
            return Ok(());
        }
        self.write(space, trust, |replica, with, bodies| {
            with.queue_changes(replica, bodies)?;
            for (device, mut update) in found {
                for group in &mut update.groups {
                    let mut unknown = Vec::new();
                    for op in std::mem::take(&mut group.ops) {
                        if let Op::Field { id, .. } = &op
                            && !replica.knows(id)?
                        {
                            unknown.push(op);
                        }
                    }
                    group.ops = unknown;
                }
                update.groups.retain(|group| !group.ops.is_empty());
                let source = device.as_deref().map_or(Source::Snapshot, Source::Update);
                bodies.refuse(Others::default());
                replica.apply(&update, source, bodies)?;
            }
            Ok(())
        })
    }

    fn snapshot_if_due(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        trust: &Trust,
        report: &mut Report,
    ) -> Result<()> {
        let last: u64 = space
            .sync_value(SNAPSHOT_AT)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let now: u64 = space.sync_applied()?.iter().map(|(_, seq)| seq).sum();
        if now < last + SNAPSHOT_AFTER && space.sync_value(SNAPSHOT_DUE)?.is_none() {
            return Ok(());
        }
        let retry = space.sync_value(SNAPSHOT_RETRY)?;
        let retry = retry.and_then(|at| at.parse::<i64>().ok());
        let today = now_seconds();
        if retry.is_some_and(|at| today < at && at - today <= SNAPSHOT_WAIT) {
            return Ok(());
        }
        let cursor = space.sync_value(CURSOR)?.unwrap_or_default();
        let whole = is_whole(space, report)?;
        match self.snapshot(space, transport, id, trust, &cursor, whole, report) {
            Err(SyncError::Transport(e @ TransportError::Refused { .. })) => {
                let next = (today + SNAPSHOT_WAIT).to_string();
                space.set_sync_value(SNAPSHOT_RETRY, Some(&next))?;
                report.snapshot_refused = Some(e.to_string());
                Ok(())
            }
            done => done.map(|_| ()),
        }
    }

    /// Whether what is not applied here has waited for so long that it never will be, on any device.
    /// Not so when it could be read with a key or a version of Knode this device does not have.
    fn waits_for_nothing(&self, space: &Space, trust: &Trust, report: &Report) -> Result<bool> {
        let since = not_whole(space)?;
        let long = !since.is_empty() && since.values().all(|at| now_seconds() - at > WAITS_MOST);
        Ok(long
            && report.missing == 0
            && trust.missing().is_empty()
            && space.sync_waiting_is_read()?)
    }

    /// Merges the snapshot of the carrier, when it is not one this device has seen.
    fn see_snapshot(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        trust: &Trust,
        state: &SpaceState,
        report: &mut Report,
    ) -> Result<bool> {
        let Some(snapshot) = &state.snapshot else {
            return Ok(false);
        };
        if space.sync_value(SNAPSHOT_SEEN)?.as_ref() == Some(snapshot) {
            return Ok(false);
        }
        self.apply_snapshots(space, transport, trust, report)?;
        space.set_sync_value(SNAPSHOT_SEEN, Some(snapshot))?;
        Ok(true)
    }

    /// Makes a snapshot now, so new devices start from it and the carrier can drop old updates.
    pub fn compact(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        // Takes what is new first: the snapshot must have everything its cursor covers.
        let mut report = self.sync(space, transport)?;
        let whole = is_whole(space, &report)?;
        let id = space.manifest().id.clone();
        let trust = self.trust(space)?;
        let cursor = space.sync_value(CURSOR)?.unwrap_or_default();
        let page = transport.pull(&id, &cursor, PULL_COUNT)?;
        // Only this device's own updates may be past the cursor: they are in the snapshot.
        let account = self.person.account_id();
        let device = space.sync_device()?;
        let only_ours = page
            .updates
            .iter()
            .all(|u| u.account == account && device.as_deref().map(id_of) == Some(&u.device));
        let cursor = if only_ours && !page.more && !page.gap {
            page.cursor
        } else {
            cursor
        };
        if self.snapshot(space, transport, &id, &trust, &cursor, whole, &mut report)? {
            return Ok(());
        }
        Err(SyncError::Setup(
            "some updates have not arrived whole, so nothing can be cleared yet".into(),
        ))
    }

    /// Makes a snapshot of what is applied here. For a carrier whose cursor cannot say exactly
    /// that, only when `whole`: everything up to the cursor is applied. Returns whether it could.
    #[allow(clippy::too_many_arguments)]
    fn snapshot(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        trust: &Trust,
        cursor: &str,
        whole: bool,
        report: &mut Report,
    ) -> Result<bool> {
        if self.role(&trust.log)? == Role::Reader {
            return Ok(true);
        }
        if self.early || !trust.has_key() {
            return Ok(false);
        }
        // The carrier keeps only the last one, so this one must have what that has: it may be the
        // only place left with what a server lost.
        let mut cursor = cursor.to_owned();
        let mut tracked = true;
        for _ in 0..3 {
            let device = space.sync_device()?.unwrap_or_default();
            let Some(state) = transport.state(id, id_of(&device))? else {
                tracked = false;
                break;
            };
            let due = space.sync_value(SNAPSHOT_DUE)?.is_some();
            if !self.see_snapshot(space, transport, trust, &state, report)? {
                break;
            }
            cursor = space.sync_value(CURSOR)?.unwrap_or_default();
            if due && space.sync_value(SNAPSHOT_DUE)?.is_none() {
                return Ok(true);
            }
        }
        let ends_early = !whole;
        let mut whole = whole;
        if !whole {
            // Something waits, maybe for ever: this one ends before it, so whoever starts from here
            // reads it too. What nobody could apply in so long is left behind.
            let gone = self.waits_for_nothing(space, trust, report)?;
            let up_to = if gone { CURSOR } else { WHOLE };
            cursor = space.sync_value(up_to)?.unwrap_or_default();
            whole = true;
        }
        let cursor = cursor.as_str();
        let update = space.sync_snapshot()?;
        let admin = self.role(&trust.log)? >= Role::Admin;
        if !admin && has_purges(&update) || update.newest() > snapshot_clock(admin) {
            // Nobody would take it whole from this person: an owner or an admin makes it.
            return Ok(true);
        }
        let covers: Vec<(String, u64)> = update
            .covers
            .iter()
            .map(|(d, seq)| (id_of(&update.devices[*d as usize]).to_owned(), *seq))
            .collect();
        let exact = transport.cursor_of(&covers);
        if exact.is_none() && (!whole || cursor.is_empty()) {
            return Ok(false);
        }
        let cursor = exact.as_deref().unwrap_or(cursor);
        let applied: u64 = covers.iter().map(|(_, seq)| seq).sum();
        let device = space.sync_device()?.unwrap_or_default();
        // The carrier is told the cursor too, but only the one in here is believed.
        let mut plain = Vec::new();
        put(&mut plain, cursor.as_bytes());
        plain.extend_from_slice(&update.encode()?);
        let plain = trust.at().before(&plain);
        let (epoch, _) = trust.key()?;
        let bytes = trust.keys.seal_snapshot(id, &self.person, &plain)?;
        let sealed = SealedSnapshot {
            account: self.person.account_id(),
            cursor: cursor.to_owned(),
            bytes,
        };
        match transport.put_snapshot(id, id_of(&device), epoch, &sealed) {
            Ok(()) => {}
            // Another device was faster, or the server was put back from a backup: next time.
            Err(TransportError::Refused { code, .. }) if code == "older_snapshot" && ends_early => {
                // The same one would be refused again each round.
                let next = (now_seconds() + SNAPSHOT_WAIT).to_string();
                return Ok(space
                    .set_sync_value(SNAPSHOT_RETRY, Some(&next))
                    .map(|()| true)?);
            }
            Err(TransportError::Refused { code, .. })
                if ["older_snapshot", "wrong_cursor", "wrong_epoch"].contains(&code.as_str()) => {}
            Err(e) => return Err(e.into()),
        }
        space.set_sync_value(SNAPSHOT_AT, Some(&applied.to_string()))?;
        space.set_sync_value(SNAPSHOT_RETRY, None)?;
        if !tracked {
            // Nobody else will say that it is there.
            space.set_sync_value(SNAPSHOT_DUE, None)?;
        }
        Ok(true)
    }
}

fn through(transport: &dyn Transport) -> &str {
    transport.teams().map_or("", |teams| teams.address())
}

pub(crate) fn now_seconds() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |d| d.as_secs() as i64)
}

/// The key of an epoch, for someone in the space, if it is here.
pub(crate) fn sealed(
    trust: &Trust,
    account: &str,
    box_key: &[u8; 32],
    epoch: u32,
) -> Result<Option<SealedKey>> {
    let Some(key) = trust.keys.get(epoch) else {
        return Ok(None);
    };
    Ok(Some(SealedKey {
        account: account.to_owned(),
        epoch,
        key: key.wrap(box_key)?,
    }))
}

/// What the snapshot of the carrier must have for this device to stop making them: see
/// [`SNAPSHOT_DUE`].
fn lost_branch(space: &Space) -> Result<BTreeSet<String>> {
    let text = space.sync_value(LOST_BRANCH)?;
    Ok(text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

/// The notes this person erased for good, with the device, the number and the place in the log of
/// each update that said so.
type Purges = BTreeMap<String, Vec<(String, u64, u64)>>;

fn purges(kept: Option<String>) -> Purges {
    kept.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// See [`NOT_WHOLE`].
fn never(kept: Option<String>) -> Never {
    kept.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Whether an update names one that nobody applies.
fn builds_on_late(update: &Update, late: &Never) -> bool {
    update.after.iter().any(|(device, seq)| {
        let device = update.devices.get(*device as usize);
        device
            .and_then(|d| late.get(d))
            .is_some_and(|first| seq >= first)
    })
}

fn not_whole(space: &Space) -> Result<BTreeMap<String, i64>> {
    let value = space.sync_value(NOT_WHOLE)?;
    Ok(value
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

fn owed(space: &Space) -> Result<Option<BTreeMap<String, u64>>> {
    let value = space.sync_value(SNAPSHOT_DUE)?;
    Ok(value.map(|v| serde_json::from_str(&v).unwrap_or_default()))
}

fn owe(owed: &mut BTreeMap<String, u64>, more: impl IntoIterator<Item = (String, u64)>) {
    for (device, seq) in more {
        let last = owed.entry(device).or_default();
        *last = seq.max(*last);
    }
}

/// The title of the note that makes an update of this device big.
fn name_what(
    space: &Space,
    id: &str,
    device: &str,
    update: &Outgoing,
    trust: &Trust,
) -> Option<String> {
    let header = Header {
        space: id,
        device: id_of(device),
        seq: update.seq,
        epoch: update.epoch,
    };
    let key = trust.keys.get(update.epoch)?;
    let plain = key.open_update(&header, &update.ct).ok()?;
    let update = Update::decode(Position::split(&plain)?.1).ok()?;
    let ops = update.groups.iter().flat_map(|g| &g.ops);
    let node = match ops.max_by_key(|op| Update::weight_of(op))? {
        Op::Field { id, .. } | Op::Member { id, .. } => id,
        Op::Body { node, .. } => node,
    };
    let node = space.get_node(&NodeId::parse(node).ok()?).ok()??;
    Some(node.title)
}

/// Whether everything the carrier gave is applied.
fn is_whole(space: &Space, report: &Report) -> Result<bool> {
    let behind = report.waiting + report.missing;
    Ok(behind == 0 && space.sync_value(RECHECK)?.is_none())
}

/// How many updates wait here, whole or only one of their texts.
fn waiting(space: &Space) -> Result<u64> {
    let held: u64 = space.sync_held()?.iter().map(|(_, n)| n).sum();
    Ok(space.sync_waiting()?.1 + held)
}

/// What is applied, by the ids carriers know.
fn applied_ids(space: &Space) -> Result<Vec<(String, u64)>> {
    let applied = space.sync_applied()?.into_iter();
    Ok(applied
        .map(|(d, seq)| (id_of(&d).to_owned(), seq))
        .collect())
}

/// How many updates the carrier knows of that are neither applied nor waiting here.
fn missing(space: &Space, heads: &[(String, u64)]) -> Result<u64> {
    let applied = applied_ids(space)?;
    let waiting = space.sync_waiting_of()?;
    let mut count = 0u64;
    for (device, last) in heads {
        let of = |all: &[(String, u64)]| {
            let found = all.iter().filter(|(d, _)| id_of(d) == device);
            found.map(|(_, n)| *n).max().unwrap_or(0)
        };
        let here = of(&applied).saturating_add(of(&waiting));
        count = count.saturating_add(last.saturating_sub(here));
    }
    Ok(count)
}

fn keep_log(space: &mut Space, log: &Log) -> Result<()> {
    let entries: Vec<String> = log.entries().iter().map(|e| BASE64.encode(e)).collect();
    space.set_sync_value(LOG, Some(&json!(entries).to_string()))?;
    Ok(())
}

/// Keeps the sealed keys in the space, to work without asking the carrier. Only the person's
/// secret, which is never there, opens them. One that is here stays, whatever the carrier gives.
fn keep_keys(space: &mut Space, good: &SpaceKeys, remote: &RemoteSpace) -> Result<()> {
    let kept: Vec<(u32, String)> = space
        .sync_value(KEYS)?
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut keys: BTreeMap<u32, String> = remote
        .keys
        .iter()
        .filter(|(epoch, _)| good.get(*epoch).is_some())
        .map(|(epoch, key)| (*epoch, BASE64.encode(key)))
        .collect();
    keys.extend(kept);
    let keys: Vec<_> = keys.into_iter().collect();
    space.set_sync_value(KEYS, Some(&json!(keys).to_string()))?;
    Ok(())
}

/// Everyone whose texts an account may not bring: nobody, for an owner or an admin.
fn others_than(trust: &Trust, account: &str) -> Others {
    if trust.log.ever_admin(account) {
        return Others::default();
    }
    Others::than(account, trust.log.everyone())
}

/// What a server has, as the updates it gives show it.
#[derive(Default)]
struct There {
    /// The last update of each device.
    last: BTreeMap<String, u64>,
    /// How far each peer goes in each document: the node, and the clock and the device it has.
    texts: BTreeMap<(String, u64, String), loro::VersionVector>,
}

impl There {
    fn last_of(&self, device: &str) -> u64 {
        self.last.get(device).copied().unwrap_or(0)
    }

    fn note(&mut self, trust: &Trust, update: &SealedUpdate, payload: &[u8], late: &Never) {
        let last = self.last.entry(name_of(&update.account, &update.device));
        let last = last.or_default();
        *last = update.seq.max(*last);
        let Ok(content) = Update::decode(payload) else {
            return;
        };
        if builds_on_late(&content, late) {
            // Its texts are written again.
            return;
        }
        let others = others_than(trust, &update.account);
        for op in content.groups.iter().flat_map(|g| &g.ops) {
            if let Op::Body {
                node,
                clock,
                device,
                data,
                ..
            } = op
                && let Some(device) = content.devices.get(*device as usize)
            {
                let name = (node.clone(), *clock, device.clone());
                LoroBodies::note_ends(self.texts.entry(name).or_default(), data, &others);
            }
        }
    }
}

/// Decides whether an update may be applied, and decrypts it.
fn check(
    space: &str,
    update: &SealedUpdate,
    trust: &Trust,
) -> std::result::Result<Vec<u8>, Refused> {
    let header = Header {
        space,
        device: &update.device,
        seq: update.seq,
        epoch: update.epoch,
    };
    if NodeId::parse(&update.device).is_err() || update.seq == 0 {
        return Err("it is not well formed".into());
    }
    let unknown = Refused {
        reason: "it is from someone who is not in the space".into(),
        ahead: true,
        late: false,
    };
    let sign_key = trust.log.sign_key(&update.account).ok_or(unknown)?;
    header
        .verify(sign_key, &update.ct, &update.signature)
        .map_err(|e| e.to_string())?;
    let key = trust.keys.get(update.epoch).ok_or(Refused {
        reason: "the key it is locked with is not on this device".into(),
        ahead: true,
        late: false,
    })?;
    let plain = key
        .open_update(&header, &update.ct)
        .map_err(|e| e.to_string())?;
    let (at, payload) = Position::split(&plain).ok_or("it is not well formed")?;
    may_write(trust, &update.account, &at, update.epoch)?;
    if !trust
        .log
        .counts(&update.account, &update.device, update.seq, at.n)
    {
        return Err(Refused {
            reason: "its author was taken out, or could only read, before it was sent".into(),
            ahead: false,
            late: true,
        });
    }
    match trust.log.purges(&update.account, at.n) {
        true => Ok(payload.to_vec()),
        false => Ok(without_purges(payload)),
    }
}

/// What an editor wrote, without the notes it erases for good: only owners and admins do that.
fn without_purges(payload: &[u8]) -> Vec<u8> {
    let Ok(mut update) = Update::decode(payload) else {
        return payload.to_vec();
    };
    if !has_purges(&update) {
        return payload.to_vec();
    }
    drop_purges(&mut update);
    update.encode().unwrap_or_else(|_| payload.to_vec())
}

fn is_purge(op: &Op) -> bool {
    matches!(op, Op::Field { entity: Entity::Node, field, .. } if field == "purged")
}

fn has_purges(update: &Update) -> bool {
    update.groups.iter().flat_map(|g| &g.ops).any(is_purge)
}

fn drop_purges(update: &mut Update) {
    for group in &mut update.groups {
        group.ops.retain(|op| !is_purge(op));
    }
    update.groups.retain(|g| !g.ops.is_empty());
}

/// What an update says of the notes erased for good, if it says anything.
fn only_purges(mut update: Update) -> Option<Update> {
    if !has_purges(&update) {
        return None;
    }
    update.after.clear();
    update.covers.clear();
    for group in &mut update.groups {
        group.ops.retain(is_purge);
    }
    update.groups.retain(|g| !g.ops.is_empty());
    Some(update)
}

/// Checks a snapshot and decrypts it: its cursor, its content and how long the log was for its author.
fn open_snapshot(
    space: &str,
    snapshot: &SealedSnapshot,
    trust: &Trust,
) -> Option<(String, Update, u64)> {
    let sign_key = trust.log.sign_key(&snapshot.account)?;
    let epoch = u32::from_be_bytes(snapshot.bytes.get(64..68)?.try_into().ok()?);
    let opened = trust.keys.open_snapshot(space, sign_key, &snapshot.bytes);
    let plain = opened.ok()?;
    let (at, rest) = Position::split(&plain)?;
    may_write(trust, &snapshot.account, &at, epoch).ok()?;
    // Nothing says when a snapshot was made, so it takes an author who could write ever since.
    if !trust.log.held(&snapshot.account, Role::Editor, at.n) {
        return None;
    }
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let (cursor, update) = rest.split_at_checked(u32::from_be_bytes(*len) as usize)?;
    let cursor = String::from_utf8(cursor.to_vec()).ok()?;
    let mut update = Update::decode(update).ok()?;
    // As in an update, only owners and admins erase for good.
    let admin = trust.log.held(&snapshot.account, Role::Admin, at.n);
    if !admin {
        drop_purges(&mut update);
    }
    if update.newest() > snapshot_clock(admin) {
        return None;
    }
    Some((cursor, update, at.n))
}

/// The highest clock a snapshot may have. Nothing in it says what its author had seen, so past
/// this one there is always room for what others write.
fn snapshot_clock(admin: bool) -> u64 {
    match admin {
        true => ADMIN_SNAPSHOT_CLOCK,
        false => SNAPSHOT_CLOCK,
    }
}

/// Whether someone could write in the space where they were in its log, with that key.
fn may_write(
    trust: &Trust,
    account: &str,
    at: &Position,
    epoch: u32,
) -> std::result::Result<(), Refused> {
    match trust.log.has(at) {
        Some(true) => {}
        Some(false) => return Err("its author saw another log of the space".into()),
        None => {
            return Err(Refused {
                reason: "its author saw changes of who is in the space that have not arrived \
                         here: they may be kept back"
                    .into(),
                ahead: true,
                late: false,
            });
        }
    }
    match trust.log.role_at(account, at.n) {
        None => Err("its author was not in the space".into()),
        Some(Role::Reader) => Err("its author can only read this space".into()),
        Some(_) if trust.log.epoch_at(at.n) != epoch => {
            Err("it is locked with a key that was not in use".into())
        }
        Some(_) => Ok(()),
    }
}

fn blob_name(keys: &SpaceKeys, hash: &str) -> Result<String> {
    let content: Option<Vec<u8>> = (0..hash.len() / 2)
        .map(|i| u8::from_str_radix(hash.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    let content = content
        .and_then(|c| c.try_into().ok())
        .ok_or(KeyError::Key)?;
    Ok(keys.get(1).ok_or(KeyError::Locked)?.blob_id(&content))
}

/// What sealing the updates of a space takes.
struct Work<'a> {
    id: &'a str,
    person: &'a Person,
    trust: &'a Trust,
}

impl Work<'_> {
    /// Whether the person may only read the space.
    fn reads(&self) -> bool {
        let me = self.trust.log.member(&self.person.account_id());
        me.is_some_and(|m| m.role == Role::Reader)
    }

    /// Whether a device is of this person.
    fn is_mine(&self, device: &str) -> bool {
        let account = device.split_once('.').map(|(account, _)| account);
        account == Some(self.person.account_id().as_str())
    }

    /// The name of the note about the package.
    fn copy_of(&self, replica: &Replica<'_>) -> String {
        format!("{}-{}", self.id, id_of(replica.device()))
    }

    /// Applies an update of a device, with only the texts its account may bring.
    fn apply(
        &self,
        replica: &mut Replica<'_>,
        update: &Update,
        device: &str,
        bodies: &mut LoroBodies,
    ) -> Result<bool> {
        let account = device.split_once('.').map_or("", |(account, _)| account);
        bodies.refuse(others_than(self.trust, account));
        let applied = replica.apply(update, Source::Update(device), bodies);
        bodies.refuse(Others::default());
        Ok(applied?)
    }

    /// Tries the changes that were kept apart and whose document changed since, and forgets those of
    /// before `gone`. Returns whether there are more to try.
    fn try_held(
        &self,
        replica: &mut Replica<'_>,
        bodies: &mut LoroBodies,
        gone: Timestamp,
        until: Instant,
        count: &mut u64,
    ) -> Result<bool> {
        replica.let_go_before(gone)?;
        while let Some((n, signer, update)) = replica.held()? {
            if self.apply(replica, &update, &signer, bodies)? {
                replica.let_go(n)?;
                *count += 1;
            } else {
                replica.keep_held(n)?;
            }
            if Instant::now() >= until {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Writes what the server lost of the texts under the names everybody gives it. Returns whether
    /// it had lost some.
    fn rename_lost_texts(
        &self,
        replica: &mut Replica<'_>,
        there: &There,
        bodies: &mut LoroBodies,
    ) -> Result<bool> {
        let owned = Others::all(self.trust.log.everyone());
        let state = replica.snapshot()?;
        let mut nodes = BTreeSet::new();
        for op in state.groups.iter().flat_map(|g| &g.ops) {
            let Op::Body {
                node,
                clock,
                device,
                data,
                ..
            } = op
            else {
                continue;
            };
            let device = &state.devices[*device as usize];
            let name = (node.clone(), *clock, device.clone());
            let known = there.texts.get(&name).cloned().unwrap_or_default();
            let name = format!("{node}\0{clock}\0{device}");
            // After an earlier restore this device may have given it other names. When the server has
            // all of it as it was, from a newer backup, those go away.
            let kept = replica.unnamed(node, *clock, device)?;
            let before = kept.and_then(|(doc, ends)| bodies.as_it_was(&doc, &ends, data));
            let whole = before.filter(|doc| bodies.renamed(&name, doc, &known, &owned).is_none());
            if let Some(doc) = whole {
                replica.keep_unnamed(node, *clock, device, None)?;
                replica.replace_doc(node, *clock, device, Some(&doc))?;
                nodes.insert(node.clone());
                continue;
            }
            // One that cannot be written again stays as it is, and stops no other.
            if let Some(doc) = bodies.renamed(&name, data, &known, &owned) {
                let ends = LoroBodies::ends(&doc);
                let keep = ends.as_ref().map(|ends| (data.as_slice(), ends.as_slice()));
                replica.keep_unnamed(node, *clock, device, keep)?;
                replica.replace_doc(node, *clock, device, Some(&doc))?;
                nodes.insert(node.clone());
            }
        }
        for node in &nodes {
            replica.show_again(node, bodies)?;
        }
        Ok(!nodes.is_empty())
    }

    /// Captures what changed here and queues it, sealed, in the same transaction.
    fn queue_changes(&self, replica: &mut Replica<'_>, bodies: &mut LoroBodies) -> Result<()> {
        let update = replica.capture(bodies)?;
        self.queue_all(replica, update, bodies)
    }

    fn queue_all(
        &self,
        replica: &mut Replica<'_>,
        mut update: Update,
        bodies: &LoroBodies,
    ) -> Result<()> {
        cut_texts(replica, &mut update, bodies)?;
        for part in split(update) {
            self.queue(replica, &part)?;
        }
        Ok(())
    }

    fn queue(&self, replica: &mut Replica<'_>, update: &Update) -> Result<()> {
        let key = self.trust.key().ok();
        let epoch = key.map_or(HELD, |(epoch, _)| epoch);
        let seq = replica.next_seq()?;
        let device = replica.device().to_owned();
        let header = Header {
            space: self.id,
            device: id_of(&device),
            seq,
            epoch,
        };
        self.note_purges(replica, update, seq)?;
        let plain = self.trust.at().before(&update.encode()?);
        // Without the key in use it waits here, locked for this person only: under an older key
        // whoever was taken out could read it.
        let ct = match key {
            Some((_, key)) => key.seal_update(&header, &plain),
            None => self.person.hold(&header, &plain),
        };
        let signature = self.person.sign_update(&header, &ct).to_vec();
        replica.queue(&Outgoing {
            seq,
            epoch,
            ct,
            signature,
        })?;
        Ok(())
    }

    /// Keeps in which update, and where in the log, this person erased each note for good.
    fn note_purges(&self, replica: &mut Replica<'_>, update: &Update, seq: u64) -> Result<()> {
        let me = self.person.account_id();
        let ours = |device: &u32| {
            let name = update.devices.get(*device as usize);
            name.and_then(|name| name.split_once('.'))
                .is_some_and(|(account, _)| account == me)
        };
        let ops = update.groups.iter().flat_map(|g| &g.ops);
        let found: Vec<&String> = ops
            .filter(|op| is_purge(op))
            .filter_map(|op| match op {
                Op::Field { id, device, .. } if ours(device) => Some(id),
                _ => None,
            })
            .collect();
        if found.is_empty() {
            return Ok(());
        }
        let mut all = purges(replica.value(PURGES)?);
        let place = (id_of(replica.device()).to_owned(), seq, self.trust.at().n);
        for node in found {
            all.entry(node.clone()).or_default().push(place.clone());
        }
        replica.set_value(PURGES, Some(&json!(all).to_string()))?;
        Ok(())
    }

    /// Whether what came under the id of this device was written by this copy of the package.
    /// Notes which of the queued updates the carrier has, although its answer did not arrive.
    fn is_alone(&self, replica: &mut Replica<'_>, updates: &[Checked]) -> Result<bool> {
        let sent = replica.last_sent()?;
        let mut arrived = 0;
        let queued = replica.outbox()?;
        for update in updates.iter().filter(|u| u.device == replica.device()) {
            if let Some(ours) = queued.iter().find(|q| q.seq == update.seq) {
                if ours.signature != update.signature {
                    return Ok(false);
                }
                arrived = update.seq;
            } else if update.seq > sent {
                return Ok(false);
            }
        }
        if arrived > 0 {
            replica.sent(arrived)?;
        }
        Ok(true)
    }

    /// Goes on under a device id nothing ever used, and queues again what was not sent. With
    /// `everything`, also the whole state: the others may lack updates this one sent, because
    /// another copy sent different ones under the same numbers.
    fn go_on_as_new_device(
        &self,
        replica: &mut Replica<'_>,
        again: Again,
        bodies: &LoroBodies,
    ) -> Result<()> {
        let (everything, restored) = (again != Again::Queued, again == Again::Restored);
        let old = replica.device().to_owned();
        let sent = replica.last_sent()?;
        let mut queued = Vec::new();
        for update in replica.outbox()? {
            let header = Header {
                space: self.id,
                device: id_of(&old),
                seq: update.seq,
                epoch: update.epoch,
            };
            let plain = match update.epoch {
                HELD => self.person.open_held(&header, &update.ct)?,
                epoch => {
                    let key = self.trust.keys.get(epoch).ok_or(KeyError::Locked)?;
                    key.open_update(&header, &update.ct)?
                }
            };
            let (_, plain) = Position::split(&plain).ok_or(KeyError::Locked)?;
            queued.push(Update::decode(plain)?);
        }
        let number = |uid: &str| {
            uid.strip_prefix(&old)?
                .strip_prefix(':')?
                .parse::<i64>()
                .ok()
        };
        let again: Vec<i64> = queued
            .iter()
            .flat_map(|u| &u.groups)
            .filter_map(|g| number(&g.uid))
            .collect();
        let device = name_of(
            &self.person.account_id(),
            &ulid::Ulid::generate().to_string(),
        );
        replica.become_device(&device, sent, &again)?;
        if everything {
            // Before the rest, and after nothing: updates of others may build on what only the
            // old device had, so they wait for this one.
            let mut state = replica.snapshot()?;
            // The numbers of the old device may stand for other updates elsewhere.
            state.covers.clear();
            state.after.clear();
            self.queue_all(replica, state, bodies)?;
        }
        for mut update in queued {
            if everything {
                // All it builds on went before it.
                update.after.clear();
                if restored {
                    // The state has the texts, maybe under other names.
                    let groups = update.groups.iter_mut();
                    groups.for_each(|g| g.ops.retain(|op| !matches!(op, Op::Body { .. })));
                }
            } else {
                let index = update.index(&old);
                update.after.retain(|(d, _)| *d != index);
                if sent > 0 {
                    update.after.push((index, sent));
                }
            }
            for group in &mut update.groups {
                for uid in [&mut group.uid, &mut group.undoes] {
                    if let Some(n) = number(uid).filter(|n| again.contains(n)) {
                        *uid = format!("{device}:{n}");
                    }
                }
            }
            self.queue(replica, &update)?;
        }
        Ok(())
    }
}

/// Cuts the changes of texts too big for one update into several, each one after what it builds on.
fn cut_texts(replica: &Replica<'_>, update: &mut Update, bodies: &LoroBodies) -> Result<()> {
    for group in &mut update.groups {
        let big = |op: &Op| matches!(op, Op::Body { data, .. } if data.len() > TEXT_BYTES);
        if !group.ops.iter().any(big) {
            continue;
        }
        let mut ops = Vec::new();
        for op in std::mem::take(&mut group.ops) {
            let Op::Body {
                node,
                clock,
                device,
                edited,
                data,
            } = op
            else {
                ops.push(op);
                continue;
            };
            let name = update.devices.get(device as usize);
            let doc = match name {
                Some(name) if data.len() > TEXT_BYTES => replica.doc_of(&node, clock, name)?,
                _ => None,
            };
            let pieces = match doc {
                Some(doc) => bodies.cut(&doc, &data, TEXT_BYTES)?,
                None => vec![data],
            };
            ops.extend(pieces.into_iter().map(|data| Op::Body {
                node: node.clone(),
                clock,
                device,
                edited,
                data,
            }));
        }
        group.ops = ops;
    }
    Ok(())
}

/// Cuts an update into ones of a size carriers take. A change that does not fit in one goes on
/// in the next, under the same name.
fn split(update: Update) -> Vec<Update> {
    let Update {
        devices,
        after,
        covers,
        groups,
    } = update;
    let mut out = Vec::new();
    let mut part: Vec<Group> = Vec::new();
    let mut size = 0;
    let mut things = 0;
    let mut close = |part: &mut Vec<Group>| {
        out.push(Update {
            devices: devices.clone(),
            after: after.clone(),
            covers: Vec::new(),
            groups: std::mem::take(part),
        });
    };
    let id = |op: &Op| match op {
        Op::Field { id, .. } | Op::Member { id, .. } => id.clone(),
        Op::Body { node, .. } => node.clone(),
    };
    for mut group in groups {
        while !group.ops.is_empty() {
            let mut taken = 0;
            let mut full = false;
            let head = group.clone_head();
            size += Update::weight(&head);
            while let Some(op) = group.ops.get(taken) {
                full =
                    size + Update::weight_of(op) > UPDATE_MOST && (taken > 0 || !part.is_empty());
                if full {
                    break;
                }
                // Whole nodes only, unless a single one is bigger than an update.
                let same = taken > 0 && id(&group.ops[taken - 1]) == id(op);
                if (size >= UPDATE_BYTES || things >= UPDATE_THINGS) && !same {
                    break;
                }
                things += usize::from(!same);
                size += Update::weight_of(op);
                taken += 1;
            }
            if taken > 0 {
                let rest = group.ops.split_off(taken);
                part.push(Group {
                    ops: std::mem::replace(&mut group.ops, rest),
                    ..head
                });
            }
            if full || size >= UPDATE_BYTES || things >= UPDATE_THINGS {
                close(&mut part);
                size = 0;
                things = 0;
            }
        }
    }
    if !part.is_empty() {
        close(&mut part);
    }
    // It has the state of the others only once all of its parts are there.
    if let Some(last) = out.last_mut() {
        last.covers = covers;
    }
    out
}

/// What a device sends again when it goes on under a new id.
#[derive(Clone, Copy, PartialEq)]
enum Again {
    /// What was not sent.
    Queued,
    /// The whole state too.
    Everything,
    /// The same, after a server lost some of it.
    Restored,
}

/// When the updates that say that a note is over are applied. What others wrote in it before they
/// knew counts only if it comes first: it may be nowhere else by now.
#[derive(Clone, Copy, PartialEq)]
enum Erased {
    /// Not yet: there is more to ask the carrier for.
    Wait,
    /// After everything else that can be applied.
    Last,
}

/// Applies the waiting updates whose turn has come, until `until`.
/// `head` is the last update of this device the server has.
fn drain(
    replica: &mut Replica<'_>,
    with: &Work<'_>,
    bodies: &mut LoroBodies,
    head: u64,
    until: Instant,
    erased: Erased,
    count: &mut u64,
) -> Result<Turn> {
    // Whether one with purges may be next.
    let mut last = false;
    let late = never(replica.value(NEVER)?);
    loop {
        let mut moved = false;
        for waiting in replica.waiting()? {
            let applied = replica.applied_of(&waiting.device)?;
            if waiting.seq > applied + 1 {
                continue;
            }
            if waiting.seq > replica.proven_of(&waiting.device)? {
                // One this version cannot read waits for the next version of Knode.
                let Ok(mut update) = Update::decode(&waiting.payload) else {
                    continue;
                };
                if builds_on_late(&update, &late) {
                    // Whoever wrote it writes its texts again, on what everybody has.
                    for group in &mut update.groups {
                        group.ops.retain(|op| !matches!(op, Op::Body { .. }));
                    }
                }
                let mut ready = true;
                for (device, seq) in &update.after {
                    let Some(device) = update.devices.get(*device as usize) else {
                        continue;
                    };
                    // It names an update of this device that was never sent. Only its person or
                    // the server can know of one: anyone else would make it start again at will.
                    if device == replica.device() && *seq > replica.last_sent()? {
                        let mine = with.is_mine(&waiting.device);
                        if mine || head > replica.last_sent()? {
                            return Ok(Turn::Stranger);
                        }
                    }
                    let most = late.get(device).map_or(*seq, |first| (*seq).min(first - 1));
                    ready &= replica.applied_of(device)? >= most;
                }
                if !last && has_purges(&update) {
                    continue;
                }
                // One that builds on changes that are not here waits, whatever the numbers say.
                if !ready || !with.apply(replica, &update, &waiting.device, bodies)? {
                    continue;
                }
                replica.note_held(&waiting.device, waiting.seq)?;
                *count += 1;
            }
            replica.prove(&waiting.device, waiting.seq)?;
            moved = true;
            if Instant::now() >= until {
                return Ok(Turn::More);
            }
            if last {
                break;
            }
        }
        if !moved && (last || erased == Erased::Wait) {
            return Ok(Turn::Done);
        }
        last = !moved;
    }
}

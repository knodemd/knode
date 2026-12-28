//! Sync without Knode Service, for iOS and for carriers only an app can reach, such as iCloud:
//! the app gives a [`SyncCarrier`] and calls [`KnodeSync::sync`] when something changed here or
//! there. The keys, the encryption, the log of who is in a space and the merge are all on this
//! side: a carrier only moves bytes. A server is the one carrier that also has other people.
//!
//! Every call blocks while the carrier works. Call them away from the main thread.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use knode_format as format;
use knode_sync::keys::Person;
use knode_sync::links::{LinkScope, link_contents};
use knode_sync::log::LogError;
use knode_sync::teams::{self, InviteLink, Standing};
use knode_sync::{
    Engine, FolderTransport, HttpTransport, RemoteSpace, Role, SealedKey, SealedSnapshot,
    SealedUpdate, SyncError, Teams, Transport, TransportError, TransportResult,
};

use crate::{KnodeError, KnodeSpace};

/// Why a carrier could not do something.
#[derive(Debug, Clone, thiserror::Error, uniffi::Error)]
pub enum SyncCarrierError {
    /// It cannot be reached now, such as with no network. Trying again later is enough.
    #[error("{message}")]
    Unreachable {
        /// Why, for a person.
        message: String,
    },
    /// Another update with this device and number, and other bytes, is already there.
    #[error("another update with the same number is already there")]
    Conflict,
    /// The log of the space does not have as many entries as the caller thinks.
    #[error("the log has other entries")]
    LogConflict,
    /// It has no such space.
    #[error("the space is not there")]
    NotFound,
    /// It said no: trying the same again does not help.
    #[error("{message}")]
    Refused {
        /// A short code. `space_exists` when a space is added twice.
        code: String,
        /// Why, for a person.
        message: String,
    },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for SyncCarrierError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        SyncCarrierError::Unreachable { message: e.reason }
    }
}

impl From<SyncCarrierError> for TransportError {
    fn from(e: SyncCarrierError) -> Self {
        match e {
            SyncCarrierError::Unreachable { message } => TransportError::Unreachable(message),
            SyncCarrierError::Conflict => TransportError::Conflict,
            SyncCarrierError::LogConflict => TransportError::LogConflict,
            SyncCarrierError::NotFound => TransportError::NotFound,
            SyncCarrierError::Refused { code, message } => {
                TransportError::Refused { code, message }
            }
        }
    }
}

/// The key of a space sealed to an account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncSealedKey {
    /// The account.
    pub account: String,
    /// The epoch of the key.
    pub epoch: u32,
    /// The sealed key.
    pub bytes: Vec<u8>,
}

/// A space, as the carrier keeps it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierSpace {
    /// Its id.
    pub id: String,
    /// Its encrypted name.
    pub name: Vec<u8>,
    /// Its keys, sealed to this account. Several of one epoch are fine.
    pub keys: Vec<SyncSealedKey>,
}

/// An encrypted and signed update.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierUpdate {
    /// The account that signed it.
    pub account: String,
    /// The device that made it.
    pub device: String,
    /// Its number on that device, from 1.
    pub seq: u64,
    /// The epoch of the key it is locked with.
    pub epoch: u32,
    /// The encrypted content.
    pub bytes: Vec<u8>,
    /// The signature.
    pub signature: Vec<u8>,
}

/// The last update a carrier knows of a device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierHead {
    /// The device.
    pub device: String,
    /// The highest number of an update of it, whether it can be given now or not.
    pub last: u64,
}

/// Some updates, and where to go on.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierPage {
    /// The updates. Those of one device must come in order.
    pub updates: Vec<SyncCarrierUpdate>,
    /// Where the next page starts, in any form the carrier likes.
    pub cursor: String,
    /// Whether there are more now.
    pub more: bool,
    /// Whether updates after the cursor asked for were already dropped: a snapshot has them.
    pub gap: bool,
    /// In the last page, the last update the carrier knows of each device, as far as it can
    /// tell: also of one whose record is there and whose content has not downloaded. What is not
    /// here by then counts as missing, and the space is not up to date. Empty when it cannot tell.
    pub heads: Vec<SyncCarrierHead>,
}

/// An encrypted and signed snapshot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierSnapshot {
    /// The account that signed it.
    pub account: String,
    /// A cursor of a page: updates up to it may be dropped.
    pub cursor: String,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// What takes encrypted updates and files from one device to another. Implemented by the app.
/// Nothing it says is believed without a signature, and nothing it holds can be read by it.
#[uniffi::export(with_foreign)]
pub trait SyncCarrier: Send + Sync {
    /// What it is, for a person.
    fn describe(&self) -> String;
    /// The spaces of the person.
    fn spaces(&self) -> Result<Vec<SyncCarrierSpace>, SyncCarrierError>;
    /// Adds a space with the first entry of its log, in one step and only if it is not there:
    /// else `Refused` with the code `space_exists`.
    fn create_space(
        &self,
        id: String,
        name: Vec<u8>,
        key: Vec<u8>,
        entry: Vec<u8>,
    ) -> Result<(), SyncCarrierError>;
    /// The entries of the log of a space after the first `after`, in order.
    fn log(&self, space: String, after: u64) -> Result<Vec<Vec<u8>>, SyncCarrierError>;
    /// Adds entries to a log that has exactly `after` of them, and keeps the keys. One record per
    /// entry, made only if it is not there: else `LogConflict`.
    fn append_log(
        &self,
        space: String,
        after: u64,
        entries: Vec<Vec<u8>>,
        keys: Vec<SyncSealedKey>,
    ) -> Result<(), SyncCarrierError>;
    /// Keeps updates of one device. One that is there with the same bytes is fine.
    fn push(&self, space: String, updates: Vec<SyncCarrierUpdate>) -> Result<(), SyncCarrierError>;
    /// The updates after a cursor; the empty one is the start.
    fn pull(
        &self,
        space: String,
        cursor: String,
        limit: u32,
    ) -> Result<SyncCarrierPage, SyncCarrierError>;
    /// A cursor that covers what both cover, or either of them.
    fn join_cursors(&self, one: String, other: String) -> String;
    /// Whether it has a file.
    fn has_file(&self, space: String, id: String) -> Result<bool, SyncCarrierError>;
    /// Keeps an encrypted file.
    fn put_file(&self, space: String, id: String, bytes: Vec<u8>) -> Result<(), SyncCarrierError>;
    /// An encrypted file, or `None`.
    fn get_file(&self, space: String, id: String) -> Result<Option<Vec<u8>>, SyncCarrierError>;
    /// Keeps the snapshot of a device in place of its last one.
    fn put_snapshot(
        &self,
        space: String,
        device: String,
        snapshot: SyncCarrierSnapshot,
    ) -> Result<(), SyncCarrierError>;
    /// The snapshots there are.
    fn snapshots(&self, space: String) -> Result<Vec<SyncCarrierSnapshot>, SyncCarrierError>;
}

/// The app's carrier, as the engine wants it.
struct Foreign(Arc<dyn SyncCarrier>);

impl Transport for Foreign {
    fn describe(&self) -> String {
        self.0.describe()
    }

    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        let spaces = self.0.spaces()?.into_iter().map(|s| RemoteSpace {
            id: s.id,
            name_ct: s.name,
            keys: s.keys.into_iter().map(|k| (k.epoch, k.bytes)).collect(),
            waiting: false,
        });
        Ok(spaces.collect())
    }

    fn create_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        let (name, key) = (name_ct.to_vec(), wrapped_key.to_vec());
        Ok(self.0.create_space(id.into(), name, key, entry.to_vec())?)
    }

    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        Ok(self.0.log(space.into(), after)?)
    }

    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        let sealed = keys.iter().map(|k| SyncSealedKey {
            account: k.account.clone(),
            epoch: k.epoch,
            bytes: k.key.clone(),
        });
        let sealed = sealed.collect();
        Ok(self
            .0
            .append_log(space.into(), after, entries.to_vec(), sealed)?)
    }

    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        let updates = updates.iter().map(|u| SyncCarrierUpdate {
            account: u.account.clone(),
            device: u.device.clone(),
            seq: u.seq,
            epoch: u.epoch,
            bytes: u.ct.clone(),
            signature: u.signature.clone(),
        });
        Ok(self.0.push(space.into(), updates.collect())?)
    }

    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<knode_sync::Page> {
        let limit = u32::try_from(limit).unwrap_or(u32::MAX);
        let page = self.0.pull(space.into(), cursor.into(), limit)?;
        let updates = page.updates.into_iter().map(|u| SealedUpdate {
            account: u.account,
            device: u.device,
            seq: u.seq,
            epoch: u.epoch,
            ct: u.bytes,
            signature: u.signature,
        });
        Ok(knode_sync::Page {
            updates: updates.collect(),
            cursor: page.cursor,
            more: page.more,
            gap: page.gap,
            heads: page.heads.into_iter().map(|h| (h.device, h.last)).collect(),
            ..knode_sync::Page::default()
        })
    }

    fn join_cursors(&self, one: &str, other: &str) -> String {
        self.0.join_cursors(one.into(), other.into())
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        Ok(self.0.has_file(space.into(), id.into())?)
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        Ok(self.0.put_file(space.into(), id.into(), bytes.to_vec())?)
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        Ok(self.0.get_file(space.into(), id.into())?)
    }

    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        _: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let snapshot = SyncCarrierSnapshot {
            account: snapshot.account.clone(),
            cursor: snapshot.cursor.clone(),
            bytes: snapshot.bytes.clone(),
        };
        Ok(self.0.put_snapshot(space.into(), device.into(), snapshot)?)
    }

    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        let snapshots = self.0.snapshots(space.into())?;
        let snapshots = snapshots.into_iter().map(|s| SealedSnapshot {
            account: s.account,
            cursor: s.cursor,
            bytes: s.bytes,
        });
        Ok(snapshots.collect())
    }

    /// The app hears of changes by its own means, such as a notification of iCloud.
    fn listen(&self, _: Duration) -> TransportResult<bool> {
        Ok(false)
    }
}

/// A space of the person that the carrier has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CarriedSpace {
    /// Its id.
    pub id: String,
    /// Its name when it was added.
    pub name: String,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`.
    pub role: String,
    /// Whether the person accepted an invitation to it and nobody has let them in yet; then it
    /// has no name and no role.
    pub waiting: bool,
    /// Whether they waited and an owner or an admin said no, in the last 30 days. It has no name
    /// and no role either.
    pub refused: bool,
}

/// A note whose copy here is in Recently Deleted because someone erased it on another device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptNote {
    /// The id of the copy, for [`KnodeSync::kept_notes_seen`].
    pub id: String,
    /// Its title.
    pub title: String,
}

/// How far the download of a round is, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SyncProgress {
    /// What came.
    pub received: u64,
    /// About how much there is in all, as far as the server said. When it is all here, the notes
    /// are still being put in place.
    pub expected: u64,
}

/// What one round did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncReport {
    /// Updates sent.
    pub sent: u64,
    /// Updates of others applied.
    pub received: u64,
    /// Files sent.
    pub files_sent: u64,
    /// Updates that arrived and wait for an earlier one.
    pub waiting: u64,
    /// Updates others made that have not arrived, or were refused. The space is up to date only
    /// when nothing waits, is missing or was refused.
    pub missing: u64,
    /// Updates this device sent that are not in the carrier any more. What they had is sent again
    /// in a while, and until then the space is not up to date.
    #[uniffi(default = 0)]
    pub lost: u64,
    /// Attached files that are not on this device yet.
    pub missing_files: u64,
    /// Whether the content of the space changed here.
    pub changed: bool,
    /// Why some updates were not applied or some files not sent, for a person.
    pub refused: Vec<String>,
    /// What the person may do in the space now. The space of a `reader` refuses changes.
    pub role: String,
    /// Updates made here that nobody else gets, because the person may only read the space now.
    pub kept_here: u64,
    /// Whether who is in the space, or what they may do, changed.
    pub team_changed: bool,
    /// How many people accepted an invitation and wait for someone to let them in.
    pub people_waiting: u64,
    /// The notes someone erased for good on another device and the person had written
    /// in: what this device had of each is in Recently Deleted, only here, for 30 days. They are
    /// listed until [`KnodeSync::kept_notes_seen`].
    pub kept_notes: Vec<KeptNote>,
    /// Why the carrier did not take a snapshot. The round was good anyway.
    pub snapshot_refused: Option<String>,
    /// Things that do not travel, because another program wrote in them something Knode never
    /// would.
    pub left_out: u64,
    /// The keys of the space this device did not get, or got wrong. What was locked with them is
    /// held back until they come, or until an owner or an admin calls `change_key`.
    pub keys_missing: Vec<MissingSpaceKey>,
}

/// A key of a space that this device does not have.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MissingSpaceKey {
    /// Which key.
    pub epoch: u32,
    /// The account that made it: they, or the server, are to blame.
    pub made_by: String,
}

/// Someone in a space, or who waits to be let in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamPerson {
    /// Their account. Two people may go by the same name, never by the same account.
    pub account: String,
    /// The name they chose, as the server says it. Empty while it is not known.
    pub name: String,
    /// The part of the account to compare with what they see on their own device, before letting
    /// them in, making them an admin or passing the space on: the server says the names, so it
    /// could give someone the name of another.
    pub code: String,
    /// What this device knew them as, when that was something else.
    pub known_as: Option<String>,
    /// What they may do or, while they wait, what their invitation says, if it is known.
    pub role: Option<String>,
    /// Whether they accepted an invitation and nobody has let them in.
    pub waiting: bool,
    /// Whether it is the person of this device.
    pub you: bool,
}

/// An invitation nobody has used yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamInvite {
    /// What names it. It does not let anyone in.
    pub id: String,
    /// What the guest will be.
    pub role: String,
    /// The account that made it.
    pub created_by: String,
    /// When it ends, in seconds since 1970.
    pub expires_at: i64,
}

/// An invitation just made.
#[derive(Clone, uniffi::Record)]
pub struct NewTeamInvite {
    /// The whole link, for the guest only. It is not kept anywhere: it cannot be shown again.
    pub link: String,
    /// The invitation.
    pub invite: TeamInvite,
    /// Whether nobody else had the space until now: capture into it has stopped on this device
    /// until the person turns it on again. Say so.
    pub first: bool,
}

/// Where the link of an invitation goes, without asking anyone.
#[derive(Clone, uniffi::Record)]
pub struct TeamInviteLink {
    /// The address of the server.
    pub server: String,
    /// The code of the invitation, which also opens an account on that server.
    pub code: String,
}

/// What an invitation is for.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamInvited {
    /// The id of the space. Its name can only be read once in it.
    pub space: String,
    /// What the guest will be.
    pub role: String,
    /// Who invites: their account.
    pub account: String,
    /// Who invites: the name the server gives.
    pub name: String,
    /// When it ends, in seconds since 1970.
    pub expires_at: i64,
}

/// Who made a change that arrived from another device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangeAuthor {
    /// The change.
    pub change: i64,
    /// The account whose signature brought it.
    pub account: String,
    /// The name that person goes by. Empty when it is not known.
    pub name: String,
    /// Whether it is the person of this device.
    pub you: bool,
}

/// A read-only link to one note, just made.
#[derive(Clone, uniffi::Record)]
pub struct NewNoteLink {
    /// Its id, to end it.
    pub id: String,
    /// The whole link. It is not kept anywhere: it cannot be shown again.
    pub link: String,
    /// The nodes it shows. The app keeps them: `KnodeSpace.gone` says later whether one was
    /// deleted, and a link that shows one erased for good has to end.
    pub shown: Vec<String>,
}

impl From<knode_sync::links::NewLink> for NewNoteLink {
    fn from(made: knode_sync::links::NewLink) -> NewNoteLink {
        NewNoteLink {
            id: made.id,
            link: made.link,
            shown: made.shown.iter().map(ToString::to_string).collect(),
        }
    }
}

fn link_scope(project: Option<String>, everything: bool) -> Result<LinkScope, KnodeError> {
    let project = project.map(|id| {
        let parsed = format::NodeId::parse(&id);
        parsed.map_err(|_| KnodeError::NotFound { id })
    });
    Ok(LinkScope {
        project: project.transpose()?,
        everything,
    })
}

/// What the link of a space shows, or would show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpaceLinkContents {
    /// The name on its page.
    pub name: String,
    /// How many things it shows, whatever they are.
    pub notes: u64,
    /// How many of them are imported documents, web pages and books.
    pub documents: u64,
    /// The titles of the first of those documents.
    pub document_titles: Vec<String>,
    /// How many of them are conversations, messages, events, people, photos and recordings.
    pub others: u64,
    /// How many documents, conversations, messages, events, people, photos and recordings stay out.
    pub left_out: u64,
    /// Whether it is too much for a link.
    pub too_large: bool,
    /// The title of the first note that is too long for a link, when there is one. No link is
    /// made then.
    pub too_long: Option<String>,
    /// What stands for all it shows, with the text: `share_space` takes it, and makes no link of
    /// anything else.
    pub digest: String,
}

/// How much a space takes on its server, and the limit that stops this person first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CloudStorage {
    /// Everything in the space there, encrypted.
    pub space: u64,
    /// What this person sent of it.
    pub yours: u64,
    /// Whether the space counts for this person's account, as it does for whoever made it.
    pub counts_for_you: bool,
    /// What counts against the limit: all the spaces and links of the account if the space counts
    /// for it, and `yours` if not.
    pub used: u64,
    /// The most `used` may be. `None` when the server has no limit.
    pub limit: Option<u64>,
    /// Whether nine tenths of the limit are used.
    pub almost_full: bool,
}

/// A read-only link that works. The server does not know what it shows: an app that wants to say
/// it keeps the title by the id.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoteLink {
    /// Its id.
    pub id: String,
    /// When it was made, in seconds since 1970.
    pub created_at: i64,
    /// When it ends by itself.
    pub expires_at: Option<i64>,
}

/// A device of the person on the server.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncDevice {
    /// Its id.
    pub id: String,
    /// The name it gave.
    pub name: String,
    /// When it signed in first, in seconds since 1970.
    pub created_at: i64,
    /// When it asked for something last.
    pub last_seen_at: i64,
    /// Whether it is this one.
    pub current: bool,
}

pub(crate) fn sync_error(e: SyncError) -> KnodeError {
    match e {
        SyncError::Format(e) => e.into(),
        e if e.is_temporary() => KnodeError::SyncOffline {
            message: e.to_string(),
        },
        e => KnodeError::Sync {
            code: code_of(&e),
            message: e.to_string(),
        },
    }
}

fn code_of(e: &SyncError) -> String {
    let code = match e {
        SyncError::Transport(TransportError::Refused { code, .. }) => code,
        SyncError::Transport(TransportError::SignedOut) => "signed_out",
        SyncError::Transport(TransportError::UnknownAccount) => "unknown_account",
        SyncError::Transport(TransportError::NotFound) => "not_found",
        SyncError::Team { code, .. } => code,
        SyncError::Gone => "gone",
        SyncError::Deleted => "space_deleted",
        SyncError::Key(_) => "key",
        SyncError::Log(LogError::Waiting) => "not_let_in",
        SyncError::Log(LogError::Newer(_)) => "update_needed",
        SyncError::Log(_) => "log",
        _ => "other",
    };
    code.to_owned()
}

pub(crate) fn wrong(code: &str, message: &str) -> KnodeError {
    KnodeError::Sync {
        code: code.into(),
        message: message.into(),
    }
}

fn read_role(role: &str) -> Result<Role, KnodeError> {
    Role::parse(role).ok_or_else(|| KnodeError::Invalid {
        message: format!("{role:?} is not a role: owner, admin, editor or reader"),
    })
}

fn invite_record(invite: knode_sync::Invite) -> TeamInvite {
    TeamInvite {
        id: teams::invite_name(&invite.id),
        role: invite.role.as_str().into(),
        created_by: invite.created_by,
        expires_at: invite.expires_at,
    }
}

fn invited_record(invited: teams::Invited) -> TeamInvited {
    TeamInvited {
        space: invited.space,
        role: invited.role.as_str().into(),
        account: invited.account,
        name: invited.name,
        expires_at: invited.expires_at,
    }
}

/// A new id for this device, for [`KnodeSync::through_server`]. The app makes it once, when sync
/// is set up, and keeps it; a device that was signed out needs another.
#[uniffi::export]
pub fn new_sync_device() -> String {
    ulid::Ulid::generate().to_string()
}

/// Reads the link of an invitation, to know its server before there is an account on it.
#[uniffi::export]
pub fn read_invite_link(link: String) -> Result<TeamInviteLink, KnodeError> {
    let link = InviteLink::parse(&link).map_err(sync_error)?;
    Ok(TeamInviteLink {
        server: link.server,
        code: link.code,
    })
}

/// The file name of the package of a space with this name, such as `Work.knode`: always one plain
/// name, whatever the name of the space holds.
#[uniffi::export]
pub fn package_name(name: String) -> String {
    knode_config::package_name(name.trim())
}

/// A new recovery phrase: 24 words that stand for the person's secret. The app shows it once and
/// keeps it in the Keychain, never in a file.
#[uniffi::export]
pub fn new_recovery_phrase() -> String {
    Person::generate().phrase().to_string()
}

#[uniffi::export]
impl KnodeSpace {
    /// Drops what the space knows of a sync this device has no record of, such as in one that
    /// came from the backup of another device. Its content stays and can be changed again.
    pub fn stop_sync(&self) -> Result<(), KnodeError> {
        let mut space = self.lock();
        if space.sync_device()?.is_some() {
            space.disable_sync()?;
        }
        Ok(())
    }
}

/// Keeps spaces the same on every device of a person through a carrier.
#[derive(uniffi::Object)]
pub struct KnodeSync {
    engine: Mutex<Engine>,
    carrier: Arc<dyn Transport>,
    server: Option<Arc<HttpTransport>>,
    /// The space of the round that runs.
    current: Mutex<Option<String>>,
}

impl KnodeSync {
    fn with(
        phrase: &str,
        notes: String,
        carrier: impl FnOnce(&Person) -> Arc<dyn Transport>,
    ) -> Result<Self, KnodeError> {
        let person = Person::from_phrase(phrase).map_err(|e| sync_error(e.into()))?;
        let carrier = carrier(&person);
        let engine = Engine::new(person).noting_in(notes);
        Ok(KnodeSync {
            engine: Mutex::new(engine),
            carrier,
            server: None,
            current: Mutex::default(),
        })
    }

    fn server(&self) -> Result<&HttpTransport, KnodeError> {
        self.server
            .as_deref()
            .ok_or_else(|| wrong("no_teams", "this needs a server"))
    }

    /// Does something about the people of a space, on a connection of its own.
    fn on<T>(
        &self,
        space: &KnodeSpace,
        act: impl FnOnce(&mut Engine, &mut format::Space, &dyn Transport) -> Result<T, SyncError>,
    ) -> Result<T, KnodeError> {
        let mut space = aside(space)?;
        act(&mut self.engine(), &mut space, &*self.carrier).map_err(sync_error)
    }

    /// A round of a space begins, or none runs any more.
    fn counts(&self, space: Option<String>) {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(server) = self.server.as_ref().filter(|_| space.is_some()) {
            server.start_counting();
        }
        *current = space;
    }

    fn engine(&self) -> std::sync::MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Another connection to a space: the app's stays free while the carrier works.
fn aside(space: &KnodeSpace) -> Result<format::Space, KnodeError> {
    let path = space.lock().path().to_path_buf();
    Ok(format::Space::open(path)?)
}

#[uniffi::export]
impl KnodeSync {
    /// Sync through the app's carrier, as the person of a recovery phrase. `notes` is a folder of
    /// this device, outside every space and every backup, that tells a space from its copies:
    /// always the same one, such as one in the app's support files.
    #[uniffi::constructor]
    pub fn new(
        phrase: String,
        notes: String,
        carrier: Arc<dyn SyncCarrier>,
    ) -> Result<Arc<Self>, KnodeError> {
        Self::with(&phrase, notes, |_| Arc::new(Foreign(carrier))).map(Arc::new)
    }

    /// Sync through a folder every device reaches. `notes` is as in [`new`](Self::new).
    #[uniffi::constructor]
    pub fn through_folder(
        phrase: String,
        notes: String,
        folder: String,
    ) -> Result<Arc<Self>, KnodeError> {
        Self::with(&phrase, notes, |person| {
            Arc::new(FolderTransport::new(folder, person))
        })
        .map(Arc::new)
    }

    /// Sync through Knode Cloud or a server of one's own, at an `https` address. `notes` is as in
    /// [`new`](Self::new), `device` comes from [`new_sync_device`] and `device_name` is what the
    /// person sees in the list of their devices. It asks the server nothing yet: a new person
    /// calls [`register`](Self::register) once.
    #[uniffi::constructor]
    pub fn through_server(
        phrase: String,
        notes: String,
        url: String,
        device: String,
        device_name: String,
    ) -> Result<Arc<Self>, KnodeError> {
        let person = Person::from_phrase(&phrase).map_err(|e| sync_error(e.into()))?;
        let server = HttpTransport::new(&url, person, &device, &device_name)
            .map_err(|e| sync_error(e.into()))?;
        let server = Arc::new(server);
        let mut sync = Self::with(&phrase, notes, |_| server.clone())?;
        sync.server = Some(server);
        Ok(Arc::new(sync))
    }

    /// Opens an account on the server for the person of the recovery phrase. `name` is what others
    /// see. `invite` is a code of the server, or the one of an invitation to a space, for a server
    /// that is not open to everyone.
    pub fn register(&self, name: String, invite: Option<String>) -> Result<(), KnodeError> {
        let server = self.server()?;
        let done = server.register(&name, invite.as_deref());
        done.map_err(|e| sync_error(e.into()))
    }

    /// Waits for news of the server, at most some seconds. Returns whether there may be any, and
    /// then it is time to call [`sync`](Self::sync). Call it in a loop, in a thread of its own; it
    /// can run at the same time as every other call. Other carriers return `false` at once.
    pub fn listen(&self, seconds: u32) -> Result<bool, KnodeError> {
        let at_most = Duration::from_secs(seconds.into());
        self.carrier
            .listen(at_most)
            .map_err(|e| sync_error(e.into()))
    }

    /// Stops talking to the server, or goes on. A round that runs ends with `SyncOffline` and lets
    /// go of its space, at the latest when the server answers what it was asked. An app calls it
    /// before iOS suspends it, which ends an app that keeps a space open. Other carriers do nothing.
    pub fn pause(&self, paused: bool) {
        if let Some(server) = &self.server {
            server.pause(paused);
        }
    }

    /// The devices of the person on the server.
    pub fn devices(&self) -> Result<Vec<SyncDevice>, KnodeError> {
        let devices = self.server()?.devices();
        let devices = devices.map_err(|e| sync_error(e.into()))?.into_iter();
        Ok(devices
            .map(|d| SyncDevice {
                id: d.id,
                name: d.name,
                created_at: d.created_at,
                last_seen_at: d.last_seen_at,
                current: d.current,
            })
            .collect())
    }

    /// Gives a device another name, that every device of the person sees. An old server answers
    /// `old_server`.
    pub fn rename_device(&self, device: String, name: String) -> Result<(), KnodeError> {
        let done = self.server()?.rename_device(&device, &name);
        done.map_err(|e| sync_error(e.into()))
    }

    /// Signs a device out of the server, for good. For this one, only when sync stops here.
    pub fn sign_out(&self, device: String) -> Result<(), KnodeError> {
        let done = self.server()?.sign_out(&device);
        done.map_err(|e| sync_error(e.into()))
    }

    /// The name the others see.
    pub fn my_name(&self) -> Result<String, KnodeError> {
        self.server()?.my_name().map_err(|e| sync_error(e.into()))
    }

    /// Changes the name the others see.
    pub fn rename_me(&self, name: String) -> Result<(), KnodeError> {
        let done = self.server()?.rename_me(&name);
        done.map_err(|e| sync_error(e.into()))
    }

    /// Who is in a space, and then who waits to be let in. Asks the server when it can, and says
    /// what is known when it cannot be reached.
    pub fn people(&self, space: &KnodeSpace) -> Result<Vec<TeamPerson>, KnodeError> {
        let people = self.on(space, |engine, space, carrier| {
            match engine.refresh_people(space, carrier) {
                Err(e) if !e.is_temporary() && !matches!(e, SyncError::Team { .. }) => Err(e),
                _ => engine.people(space),
            }
        })?;
        Ok(people
            .into_iter()
            .map(|p| TeamPerson {
                account: p.account,
                name: p.name,
                code: p.code,
                known_as: p.known_as,
                role: p.role.map(|r| r.as_str().into()),
                waiting: p.standing == Standing::Waiting,
                you: p.you,
            })
            .collect())
    }

    /// Makes an invitation for one person: `admin`, `editor` or `reader`. `expires_in` is in
    /// seconds, a week if left out.
    pub fn invite(
        &self,
        space: &KnodeSpace,
        role: String,
        expires_in: Option<i64>,
    ) -> Result<NewTeamInvite, KnodeError> {
        let role = read_role(&role)?;
        let made = self.on(space, |engine, space, carrier| {
            engine.invite(space, carrier, role, expires_in)
        })?;
        Ok(NewTeamInvite {
            link: made.link,
            first: made.first,
            invite: invite_record(made.invite),
        })
    }

    /// The invitations nobody has used yet. For owners and admins.
    pub fn invites(&self, space: &KnodeSpace) -> Result<Vec<TeamInvite>, KnodeError> {
        let invites = self.on(space, |engine, space, carrier| {
            engine.invites(space, carrier)
        })?;
        Ok(invites.into_iter().map(invite_record).collect())
    }

    /// Ends an invitation, by its id.
    pub fn cancel_invite(&self, space: &KnodeSpace, id: String) -> Result<(), KnodeError> {
        let id = teams::read_invite_name(&id).ok_or_else(|| KnodeError::Invalid {
            message: "that is not the id of an invitation".into(),
        })?;
        self.on(space, |engine, space, carrier| {
            engine.cancel_invite(space, carrier, &id)
        })
    }

    /// What the link of an invitation is for. It accepts nothing.
    pub fn look_at_invite(&self, link: String) -> Result<TeamInvited, KnodeError> {
        let link = InviteLink::parse(&link).map_err(sync_error)?;
        let found = self.engine().look_at_invite(&link, &*self.carrier);
        found.map(invited_record).map_err(sync_error)
    }

    /// Accepts an invitation. [`spaces`](Self::spaces) says `waiting` until a device of an owner
    /// or an admin lets the guest in, which it does by itself.
    pub fn accept_invite(&self, link: String) -> Result<TeamInvited, KnodeError> {
        let link = InviteLink::parse(&link).map_err(sync_error)?;
        let done = self.engine().accept_invite(&link, &*self.carrier);
        done.map(invited_record).map_err(sync_error)
    }

    /// Lets in someone who waits.
    pub fn let_in(
        &self,
        space: &KnodeSpace,
        account: String,
        role: String,
    ) -> Result<(), KnodeError> {
        let role = read_role(&role)?;
        self.on(space, |engine, space, carrier| {
            engine.let_in(space, carrier, &account, role)
        })
    }

    /// Changes what someone may do.
    pub fn set_role(
        &self,
        space: &KnodeSpace,
        account: String,
        role: String,
    ) -> Result<(), KnodeError> {
        let role = read_role(&role)?;
        self.on(space, |engine, space, carrier| {
            engine.set_role(space, carrier, &account, role)
        })
    }

    /// Takes someone out. They keep what they already have; what comes next has a new key.
    pub fn remove_person(&self, space: &KnodeSpace, account: String) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.remove_person(space, carrier, &account)
        })
    }

    /// Locks what comes next in a space with a new key. For owners and admins, when a round says
    /// that a key is missing.
    pub fn change_key(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.change_key(space, carrier)
        })
    }

    /// Says no to someone who waits. They are told, and get nothing.
    pub fn refuse(&self, space: &KnodeSpace, account: String) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.refuse(space, carrier, &account)
        })
    }

    /// Deletes a space from the server, for everyone and for good, and stops syncing it here. For
    /// owners. `name` is its name, that the person wrote. Every copy stays on its device. First it
    /// brings every file this device lacks: refused with `files_missing` while one could not come.
    /// Files the other people never downloaded are lost for them.
    pub fn delete_space(&self, space: &KnodeSpace, name: String) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.delete_space(space, carrier, &name, false)
        })?;
        self.remove(space)
    }

    /// As [`delete_space`](Self::delete_space), also when something could not be brought to this
    /// device and is lost.
    pub fn delete_space_anyway(&self, space: &KnodeSpace, name: String) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.delete_space(space, carrier, &name, true)
        })?;
        self.remove(space)
    }

    /// Deletes the account of the person from the server, with the spaces only they are in, and
    /// leaves the others. Refused with `owns_shared` while they own a space with other people.
    /// Afterwards the app calls [`remove`](Self::remove) for each space that synced through this
    /// server. What is on the devices stays.
    ///
    /// It takes no space of this device for safe, so it is refused with `spaces_missing` while the
    /// server has any: see [`delete_account_with`](Self::delete_account_with).
    pub fn delete_account(&self) -> Result<(), KnodeError> {
        self.delete_account_with(Vec::new(), false)
    }

    /// As [`delete_account`](Self::delete_account), told which spaces sync here through this
    /// server. First it brings every file they lack. Unless `anyway`, it is refused with
    /// `files_missing` while one could not come and with `spaces_missing` while the server has a
    /// space that is not here. One that failed half way can be called again until it ends.
    pub fn delete_account_with(
        &self,
        spaces: Vec<Arc<KnodeSpace>>,
        anyway: bool,
    ) -> Result<(), KnodeError> {
        let here: Result<Vec<format::Space>, _> = spaces.iter().map(|space| aside(space)).collect();
        let mut here = here?;
        let mut here: Vec<&mut format::Space> = here.iter_mut().collect();
        self.engine()
            .delete_account(&*self.carrier, &mut here, anyway)
            .map_err(sync_error)
    }

    /// Leaves a space and stops syncing it here. Its content stays and can be changed.
    pub fn leave(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| engine.leave(space, carrier))?;
        self.remove(space)
    }

    /// Makes someone else the owner. The person stays as an admin.
    pub fn pass_ownership(&self, space: &KnodeSpace, account: String) -> Result<(), KnodeError> {
        self.on(space, |engine, space, carrier| {
            engine.pass_ownership(space, carrier, &account)
        })
    }

    /// Who made some changes, by the signature that brought them. A change of this device that was
    /// not sent yet is not in the answer.
    pub fn authors(
        &self,
        space: &KnodeSpace,
        changes: Vec<i64>,
    ) -> Result<Vec<ChangeAuthor>, KnodeError> {
        let me = self.account();
        let found = self.on(space, |engine, space, _| engine.authors(space, &changes))?;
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

    /// Makes a link that shows one note, as it is now, to whoever has it. `expires_in` is in
    /// seconds; without it the link works until it is ended.
    pub fn share_note(
        &self,
        space: &KnodeSpace,
        note: String,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, KnodeError> {
        let id = format::NodeId::parse(&note).map_err(|_| KnodeError::NotFound { id: note })?;
        let made = self.on(space, |engine, space, carrier| {
            engine.share_note(space, carrier, &id, expires_in)
        })?;
        Ok(made.into())
    }

    /// What a link to the space, or to one of its projects, would show now. With `everything`,
    /// also its imported documents, conversations, messages, events, people, photos and
    /// recordings. It asks nobody.
    pub fn preview_space_link(
        &self,
        space: &KnodeSpace,
        project: Option<String>,
        everything: bool,
    ) -> Result<SpaceLinkContents, KnodeError> {
        let scope = link_scope(project, everything)?;
        let found = link_contents(&aside(space)?, &scope).map_err(sync_error)?;
        Ok(SpaceLinkContents {
            name: found.name,
            notes: found.notes as u64,
            documents: found.documents as u64,
            document_titles: found.document_titles,
            others: found.others as u64,
            left_out: found.left_out as u64,
            too_large: found.too_large,
            too_long: found.too_long,
            digest: found.digest,
        })
    }

    /// Makes a link that shows the notes of a space, or of a project, as they are now, to whoever
    /// has it. `digest` is the one `preview_space_link` said: when the link would show anything
    /// else by now, none is made. The rest is as in `share_note`.
    pub fn share_space(
        &self,
        space: &KnodeSpace,
        project: Option<String>,
        everything: bool,
        digest: String,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink, KnodeError> {
        let scope = link_scope(project, everything)?;
        let (made, _) = self.on(space, |engine, space, carrier| {
            engine.share_space(space, carrier, &scope, &digest, expires_in)
        })?;
        Ok(made.into())
    }

    /// How much a space takes on the server. `None` when the server does not say.
    pub fn cloud_storage(&self, space: &KnodeSpace) -> Result<Option<CloudStorage>, KnodeError> {
        let id = aside(space)?.manifest().id.clone();
        let usage = Teams::usage(self.server()?, &id).map_err(|e| sync_error(e.into()))?;
        Ok(usage.map(|usage| CloudStorage {
            space: usage.space,
            yours: usage.yours,
            counts_for_you: usage.counts_for_you,
            used: usage.used,
            limit: usage.limit,
            almost_full: usage.is_almost_full(),
        }))
    }

    /// The links that work.
    pub fn shared_notes(&self) -> Result<Vec<NoteLink>, KnodeError> {
        let links = Teams::shared(self.server()?).map_err(|e| sync_error(e.into()))?;
        Ok(links
            .into_iter()
            .map(|l| NoteLink {
                id: l.id,
                created_at: l.created_at,
                expires_at: l.expires_at,
            })
            .collect())
    }

    /// Ends a link. Nobody can open it any more.
    pub fn stop_sharing(&self, id: String) -> Result<(), KnodeError> {
        Teams::unshare(self.server()?, &id).map_err(|e| sync_error(e.into()))
    }

    /// The id of the person's account.
    pub fn account(&self) -> String {
        self.engine().person().account_id()
    }

    /// The part of the person's account that others compare before they let them in: the `code` of
    /// [`TeamPerson`], also while they are in no space yet.
    pub fn code(&self) -> String {
        knode_sync::keys::account_code(&self.account())
    }

    /// The spaces of the person that the carrier has. One whose log or keys cannot be believed
    /// is an error.
    pub fn spaces(&self) -> Result<Vec<CarriedSpace>, KnodeError> {
        let engine = self.engine();
        let spaces = self.carrier.spaces().map_err(|e| sync_error(e.into()))?;
        let refusals = match self.carrier.teams() {
            Some(teams) => teams.refusals().map_err(|e| sync_error(e.into()))?,
            None => Vec::new(),
        };
        let nameless = |id: &str, waiting| CarriedSpace {
            id: id.to_owned(),
            name: String::new(),
            role: String::new(),
            waiting,
            refused: !waiting,
        };
        let refused = refusals.iter().map(|id| Ok(nameless(id, false)));
        spaces
            .iter()
            .map(|remote| {
                if remote.waiting {
                    return Ok(nameless(&remote.id, true));
                }
                let space = engine.look(remote, &*self.carrier).map_err(sync_error)?;
                Ok(CarriedSpace {
                    id: space.id,
                    name: space.name,
                    role: space.role.as_str().into(),
                    waiting: false,
                    refused: false,
                })
            })
            .chain(refused)
            .collect()
    }

    /// Starts syncing a space. When the carrier has it already, both are merged. The content
    /// travels with the next [`sync`](Self::sync). What the space knew of an earlier sync, such as
    /// that of the device whose backup this one was made from, is dropped first.
    pub fn add(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        let mut space = aside(space)?;
        let mut engine = self.engine();
        space.disable_sync()?;
        engine
            .set_up(&mut space, &*self.carrier)
            .map_err(sync_error)
    }

    /// Makes a space at `path` for one the carrier has, and starts syncing it.
    pub fn bring(&self, id: String, path: String) -> Result<Arc<KnodeSpace>, KnodeError> {
        let found = self.spaces()?.into_iter().find(|s| s.id == id);
        let found = found.ok_or(KnodeError::NotFound { id })?;
        if found.waiting || found.refused {
            return Err(wrong("not_let_in", "nobody has let you in this space yet"));
        }
        let space = format::Space::create_with_id(&path, &found.name, &found.id)?;
        let space = Arc::new(KnodeSpace {
            space: Mutex::new(space),
        });
        if let Err(e) = self.add(&space) {
            let _ = std::fs::remove_dir_all(Path::new(&path));
            return Err(e);
        }
        Ok(space)
    }

    /// Whether a space syncs on this device.
    pub fn is_on(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        Ok(space.lock().sync_device()?.is_some())
    }

    /// Notes that the person was told of these notes, by id, of [`SyncReport::kept_notes`]. Others
    /// that arrived meanwhile stay to be told.
    pub fn kept_notes_seen(&self, space: &KnodeSpace, ids: Vec<String>) -> Result<(), KnodeError> {
        let ids = ids
            .iter()
            .map(|id| crate::parse_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(space.lock().sync_kept_seen(&ids)?)
    }

    /// Stops syncing a space here. Its content stays, here and on the carrier.
    pub fn remove(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        let _engine = self.engine();
        Ok(space.lock().disable_sync()?)
    }

    /// Whether something changed here since the last round.
    pub fn has_changes(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        Ok(space.lock().has_local_changes()?)
    }

    /// One round: takes what others sent, then sends what changed here and the files.
    pub fn sync(&self, space: &KnodeSpace) -> Result<SyncReport, KnodeError> {
        let mut other = aside(space)?;
        let mut engine = self.engine();
        self.counts(Some(other.manifest().id.clone()));
        let done = engine.sync(&mut other, &*self.carrier);
        self.counts(None);
        let standing = engine.my_role(&other).and_then(|role| {
            let people = engine.people(&other)?;
            let waiting = people.iter().filter(|p| p.standing == Standing::Waiting);
            Ok((role, waiting.count() as u64))
        });
        drop(engine);
        let name = format::Space::open(other.path())?.manifest().name.clone();
        let mut shown = space.lock();
        if shown.manifest().name != name {
            shown.rename(&name)?;
        }
        drop(shown);
        let report = done.map_err(sync_error)?;
        let (role, people_waiting) = standing.map_err(sync_error)?;
        let kept_notes = other.sync_kept()?.into_iter().map(|(id, title)| KeptNote {
            id: id.to_string(),
            title,
        });
        let kept_notes = kept_notes.collect();
        let mut refused: Vec<String> = report.refused.into_iter().map(|r| r.reason).collect();
        refused.extend(report.files_refused.into_iter().map(|(_, reason)| reason));
        Ok(SyncReport {
            sent: report.sent,
            received: report.received,
            files_sent: report.blobs_sent,
            waiting: report.waiting,
            missing: report.missing,
            lost: report.lost,
            missing_files: other.missing_blobs()?.len() as u64,
            changed: report.changed,
            refused,
            role: role.as_str().into(),
            kept_here: report.kept_here,
            team_changed: report.team_changed,
            people_waiting,
            kept_notes,
            snapshot_refused: report.snapshot_refused,
            left_out: report.left_out,
            keys_missing: report
                .keys_missing
                .into_iter()
                .map(|key| MissingSpaceKey {
                    epoch: key.epoch,
                    made_by: key.made_by,
                })
                .collect(),
        })
    }

    /// How much of what the round of a space downloads is here, for a progress bar. Nothing when no
    /// round of it runs or its carrier does not say. It waits for nothing: ask at any time.
    pub fn progress(&self, space: String) -> Option<SyncProgress> {
        let current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let server = self.server.as_ref().filter(|_| *current == Some(space))?;
        let (received, expected) = server.counted();
        Some(SyncProgress { received, expected })
    }

    /// Asks again, in the next round, for updates that were refused: some may have arrived
    /// broken. Returns whether there were any.
    pub fn try_refused_again(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        let mut space = aside(space)?;
        self.engine()
            .start_over(&mut space, &*self.carrier)
            .map_err(sync_error)
    }

    /// The hashes of the attached files that are not on this device yet.
    pub fn missing_files(&self, space: &KnodeSpace) -> Result<Vec<String>, KnodeError> {
        Ok(space.lock().missing_blobs()?)
    }

    /// Brings an attached file to this device. Returns whether the carrier has it.
    pub fn fetch_file(&self, space: &KnodeSpace, hash: String) -> Result<bool, KnodeError> {
        let mut space = aside(space)?;
        self.engine()
            .fetch_blob(&mut space, &*self.carrier, &hash)
            .map_err(sync_error)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::cloud;
    use crate::{ActorKind, Provenance};

    /// What an app would write: everything in memory.
    #[derive(Default)]
    struct Memory(Mutex<Kept>);

    #[derive(Default)]
    struct Kept {
        spaces: BTreeMap<String, SyncCarrierSpace>,
        logs: BTreeMap<String, Vec<Vec<u8>>>,
        updates: BTreeMap<String, Vec<SyncCarrierUpdate>>,
        files: BTreeMap<String, Vec<u8>>,
        offline: bool,
        /// How many of the last updates have a record here and no content yet.
        late: usize,
    }

    impl Memory {
        fn kept(&self) -> Result<std::sync::MutexGuard<'_, Kept>, SyncCarrierError> {
            let kept = self.0.lock().unwrap();
            if kept.offline {
                return Err(SyncCarrierError::Unreachable {
                    message: "no network".into(),
                });
            }
            Ok(kept)
        }
    }

    impl SyncCarrier for Memory {
        fn describe(&self) -> String {
            "memory".into()
        }
        fn spaces(&self) -> Result<Vec<SyncCarrierSpace>, SyncCarrierError> {
            Ok(self.kept()?.spaces.values().cloned().collect())
        }
        fn create_space(
            &self,
            id: String,
            name: Vec<u8>,
            key: Vec<u8>,
            entry: Vec<u8>,
        ) -> Result<(), SyncCarrierError> {
            let mut kept = self.kept()?;
            let keys = vec![SyncSealedKey {
                account: String::new(),
                epoch: 1,
                bytes: key,
            }];
            kept.logs.insert(id.clone(), vec![entry]);
            kept.spaces
                .insert(id.clone(), SyncCarrierSpace { id, name, keys });
            Ok(())
        }
        fn log(&self, space: String, after: u64) -> Result<Vec<Vec<u8>>, SyncCarrierError> {
            let kept = self.kept()?;
            let log = kept.logs.get(&space).ok_or(SyncCarrierError::NotFound)?;
            Ok(log.iter().skip(after as usize).cloned().collect())
        }
        fn append_log(
            &self,
            _: String,
            _: u64,
            _: Vec<Vec<u8>>,
            _: Vec<SyncSealedKey>,
        ) -> Result<(), SyncCarrierError> {
            Err(SyncCarrierError::LogConflict)
        }
        fn push(
            &self,
            space: String,
            updates: Vec<SyncCarrierUpdate>,
        ) -> Result<(), SyncCarrierError> {
            self.kept()?
                .updates
                .entry(space)
                .or_default()
                .extend(updates);
            Ok(())
        }
        fn pull(
            &self,
            space: String,
            cursor: String,
            limit: u32,
        ) -> Result<SyncCarrierPage, SyncCarrierError> {
            let kept = self.kept()?;
            let all = kept.updates.get(&space).cloned().unwrap_or_default();
            let from = cursor.parse().unwrap_or(0);
            let there = all.len() - kept.late;
            let mut last = BTreeMap::new();
            for update in &all {
                last.insert(update.device.clone(), update.seq);
            }
            let updates = all.into_iter().take(there).skip(from);
            let updates: Vec<_> = updates.take(limit as usize).collect();
            Ok(SyncCarrierPage {
                heads: last
                    .into_iter()
                    .map(|(device, last)| SyncCarrierHead { device, last })
                    .collect(),
                cursor: (from + updates.len()).to_string(),
                more: updates.len() == limit as usize,
                gap: false,
                updates,
            })
        }
        fn join_cursors(&self, _: String, other: String) -> String {
            other
        }
        fn has_file(&self, _: String, id: String) -> Result<bool, SyncCarrierError> {
            Ok(self.kept()?.files.contains_key(&id))
        }
        fn put_file(&self, _: String, id: String, bytes: Vec<u8>) -> Result<(), SyncCarrierError> {
            self.kept()?.files.insert(id, bytes);
            Ok(())
        }
        fn get_file(&self, _: String, id: String) -> Result<Option<Vec<u8>>, SyncCarrierError> {
            Ok(self.kept()?.files.get(&id).cloned())
        }
        fn put_snapshot(
            &self,
            _: String,
            _: String,
            _: SyncCarrierSnapshot,
        ) -> Result<(), SyncCarrierError> {
            Ok(())
        }
        fn snapshots(&self, _: String) -> Result<Vec<SyncCarrierSnapshot>, SyncCarrierError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn two_apps_sync_through_a_carrier_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let carrier = Arc::new(Memory::default());
        let phrase = new_recovery_phrase();
        let open =
            |notes: &str| KnodeSync::new(phrase.clone(), path(notes), carrier.clone()).unwrap();
        let (mac, phone) = (open("mac notes"), open("phone notes"));
        assert_eq!(mac.account(), phone.account());
        let ada = Provenance {
            kind: ActorKind::Person,
            actor: "Ada".into(),
            session: None,
            source: None,
        };

        let here = KnodeSpace::create(path("mac.knode"), "Garden".into()).unwrap();
        let note = here
            .create_node("Plan".into(), "Plums".into(), ada.clone())
            .unwrap();
        assert!(!mac.is_on(&here).unwrap());
        mac.add(&here).unwrap();
        mac.sync(&here).unwrap();

        let carried = phone.spaces().unwrap();
        assert_eq!(
            (carried[0].name.as_str(), carried[0].role.as_str()),
            ("Garden", "owner")
        );
        let there = phone
            .bring(carried[0].id.clone(), path("phone.knode"))
            .unwrap();
        assert!(phone.sync(&there).unwrap().changed);
        assert_eq!(
            there.get_node(note.id.clone()).unwrap().unwrap().body,
            "Plums"
        );

        carrier.0.lock().unwrap().offline = true;
        there.rename("Orchard".into()).unwrap();
        there
            .create_node("Pears".into(), "January".into(), ada.clone())
            .unwrap();
        assert!(phone.has_changes(&there).unwrap());
        assert!(matches!(
            phone.sync(&there),
            Err(KnodeError::SyncOffline { .. })
        ));
        carrier.0.lock().unwrap().offline = false;
        phone.sync(&there).unwrap();
        assert_eq!(mac.sync(&here).unwrap().refused, Vec::<String>::new());
        assert_eq!(here.recent(10).unwrap().len(), 2);
        assert_eq!(here.info().unwrap().name, "Orchard");

        // The carrier knows of an update whose content has not arrived.
        carrier.0.lock().unwrap().late = 1;
        here.create_node("Figs".into(), "September".into(), ada.clone())
            .unwrap();
        mac.sync(&here).unwrap();
        let report = phone.sync(&there).unwrap();
        assert_eq!((report.missing, report.received), (1, 0));
        carrier.0.lock().unwrap().late = 0;
        let report = phone.sync(&there).unwrap();
        assert_eq!((report.missing, report.received), (0, 1));

        // What the phone had of a note erased on the Mac is told until it is seen.
        phone.sync(&there).unwrap();
        there
            .update_node(note.id.clone(), None, Some("Figs".into()), ada.clone())
            .unwrap();
        phone.sync(&there).unwrap();
        mac.sync(&here).unwrap();
        here.delete_node(note.id.clone(), ada.clone()).unwrap();
        let id = note.id.parse().unwrap();
        let ids = vec![note.id.clone()];
        assert_eq!(here.gone(ids.clone()).unwrap().deleted, ids);
        here.lock().purge(&id, &ada.clone().into()).unwrap();
        assert!(mac.sync(&here).unwrap().kept_notes.is_empty());
        for _ in 0..2 {
            let kept = phone.sync(&there).unwrap().kept_notes;
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].title, "Plan");
        }
        // What it had is in Recently Deleted, and all the same the note was erased.
        assert_eq!(there.gone(ids.clone()).unwrap().erased, ids);
        // Only the ones shown: another may have arrived meanwhile.
        phone.kept_notes_seen(&there, vec![]).unwrap();
        let kept = phone.sync(&there).unwrap().kept_notes;
        assert_eq!(kept.len(), 1);
        let shown = kept.into_iter().map(|note| note.id).collect();
        phone.kept_notes_seen(&there, shown).unwrap();
        assert!(phone.sync(&there).unwrap().kept_notes.is_empty());
        assert_eq!(there.deleted_nodes(10).unwrap().len(), 1);

        // A carrier of the app has no other people.
        assert_eq!(phone.people(&there).unwrap().len(), 1);
        let alone = phone.invite(&there, "editor".into(), None).err().unwrap();
        assert!(matches!(alone, KnodeError::Sync { code, .. } if code == "no_teams"));

        phone.remove(&there).unwrap();
        assert!(!phone.is_on(&there).unwrap());
        assert_eq!(there.recent(10).unwrap().len(), 2);
    }

    fn code<T>(done: Result<T, KnodeError>) -> String {
        match done {
            Err(KnodeError::Sync { code, .. }) => code,
            Err(e) => panic!("another error: {e}"),
            Ok(_) => panic!("it went well"),
        }
    }

    #[test]
    fn two_people_share_a_space_through_a_server() {
        let Some(program) = cloud::program() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let server = cloud::Server::start(&program, &dir.path().join("server"));
        let open = |phrase: String, notes: &str| {
            let (device, name) = (new_sync_device(), "Phone".to_owned());
            KnodeSync::through_server(phrase, path(notes), server.url(), device, name).unwrap()
        };
        let person = Provenance {
            kind: ActorKind::Person,
            actor: "user".into(),
            session: None,
            source: None,
        };
        let ada = open(new_recovery_phrase(), "ada notes");
        assert_eq!(code(ada.spaces()), "unknown_account");
        ada.register("Ada".into(), None).unwrap();
        let garden = KnodeSpace::create(path("ada.knode"), "Garden".into()).unwrap();
        let note = garden
            .create_node("Plums".into(), "July".into(), person.clone())
            .unwrap();
        ada.add(&garden).unwrap();
        assert_eq!(ada.sync(&garden).unwrap().role, "owner");
        ada.pause(true);
        let paused = ada.sync(&garden).unwrap_err();
        assert!(matches!(paused, KnodeError::SyncOffline { .. }));
        ada.pause(false);
        ada.sync(&garden).unwrap();

        let made = ada.invite(&garden, "reader".into(), None).unwrap();
        assert_eq!(ada.invites(&garden).unwrap(), [made.invite]);
        let link = read_invite_link(made.link.clone()).unwrap();
        assert_eq!(link.server, server.url());
        assert_eq!(
            code(read_invite_link("https://example.com".into())),
            "bad_link"
        );
        let grace = open(new_recovery_phrase(), "grace notes");
        grace.register("Grace".into(), Some(link.code)).unwrap();
        assert_eq!(grace.look_at_invite(made.link.clone()).unwrap().name, "Ada");
        let id = grace.accept_invite(made.link).unwrap().space;
        assert!(grace.spaces().unwrap()[0].waiting);
        assert_eq!(
            code(grace.bring(id.clone(), path("grace.knode"))),
            "not_let_in"
        );
        assert!(ada.sync(&garden).unwrap().team_changed);
        let hers = grace.bring(id, path("grace.knode")).unwrap();
        assert_eq!(grace.sync(&hers).unwrap().role, "reader");
        assert!(matches!(
            hers.create_node("No".into(), String::new(), person.clone()),
            Err(KnodeError::ReadOnly { .. })
        ));
        let people = ada.people(&garden).unwrap();
        assert_eq!(people.len(), 2);
        assert!(people.iter().any(|p| !p.you && p.code == grace.code()));
        ada.set_role(&garden, grace.account(), "editor".into())
            .unwrap();
        grace.sync(&hers).unwrap();
        let pears = hers
            .create_node("Pears".into(), String::new(), person)
            .unwrap();
        grace.sync(&hers).unwrap();
        ada.sync(&garden).unwrap();
        let change = garden.changes_of(pears.id, 1).unwrap()[0].id;
        assert_eq!(ada.authors(&garden, vec![change]).unwrap()[0].name, "Grace");

        let link = ada.share_note(&garden, note.id.clone(), Some(60)).unwrap();
        assert_eq!(ada.shared_notes().unwrap()[0].id, link.id);
        ada.stop_sharing(link.id).unwrap();
        let shows = ada.preview_space_link(&garden, None, false).unwrap();
        assert!(shows.notes > 0 && !shows.too_large, "{shows:?}");
        let digest = shows.digest.clone();
        let old = ada.share_space(&garden, None, false, "other".into(), None);
        assert_eq!(code(old), "contents_changed");
        let link = ada.share_space(&garden, None, false, digest, None).unwrap();
        assert!(link.shown.contains(&note.id));
        assert!(link.link.contains('#'));
        ada.stop_sharing(link.id).unwrap();
        let size = ada.cloud_storage(&garden).unwrap().unwrap();
        assert!(size.space > 0 && size.counts_for_you && size.limit.is_none());
        assert!(ada.shared_notes().unwrap().is_empty());
        assert_eq!(ada.devices().unwrap().len(), 1);

        assert_eq!(code(ada.leave(&garden)), "last_owner");
        ada.pass_ownership(&garden, grace.account()).unwrap();
        ada.leave(&garden).unwrap();
        assert!(!ada.is_on(&garden).unwrap());
        grace.sync(&hers).unwrap();
        assert_eq!(grace.people(&hers).unwrap().len(), 1);

        // A link with another end proves nothing, so a person decides, and says no.
        let link = grace.invite(&hers, "editor".into(), None).unwrap().link;
        let (open_part, _) = link.rsplit_once('.').unwrap();
        ada.accept_invite(format!("{open_part}.{}", "A".repeat(43)))
            .unwrap();
        grace.sync(&hers).unwrap();
        grace.refuse(&hers, ada.account()).unwrap();
        assert_eq!(code(grace.refuse(&hers, ada.account())), "not_waiting");
        let told = ada.spaces().unwrap();
        assert!(told[0].refused && !told[0].waiting);

        let link = grace.invite(&hers, "editor".into(), None).unwrap().link;
        ada.accept_invite(link).unwrap();
        grace.sync(&hers).unwrap();
        ada.add(&garden).unwrap();
        ada.sync(&garden).unwrap();
        assert_eq!(
            code(ada.delete_space(&garden, "Garden".into())),
            "owners_only"
        );
        assert_eq!(code(grace.delete_account()), "owns_shared");
        assert_eq!(code(grace.delete_space(&hers, "Shed".into())), "wrong_name");
        grace.delete_space(&hers, "Garden".into()).unwrap();
        assert!(!grace.is_on(&hers).unwrap());
        assert_eq!(code(ada.sync(&garden)), "space_deleted");
        let shed = KnodeSpace::create(path("shed.knode"), "Shed".into()).unwrap();
        ada.add(&shed).unwrap();
        ada.sync(&shed).unwrap();
        assert_eq!(code(ada.delete_account()), "spaces_missing");
        for _ in 0..2 {
            ada.delete_account_with(vec![shed.clone()], false).unwrap();
        }
        grace.delete_account().unwrap();
        assert_eq!(code(grace.spaces()), "unknown_account");
    }

    #[test]
    fn a_space_from_the_backup_of_another_device_syncs_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let carrier = Arc::new(Memory::default());
        let phrase = new_recovery_phrase();
        let ada = Provenance {
            kind: ActorKind::Person,
            actor: "Ada".into(),
            session: None,
            source: None,
        };
        let old = KnodeSync::new(phrase.clone(), path("old notes"), carrier.clone()).unwrap();
        let here = KnodeSpace::create(path("phone.knode"), "Garden".into()).unwrap();
        old.add(&here).unwrap();
        old.sync(&here).unwrap();
        here.create_node("Unsent".into(), "Plums".into(), ada)
            .unwrap();
        // The backup has the package, and nothing of the engine.
        let new = KnodeSync::new(phrase.clone(), path("new notes"), carrier.clone()).unwrap();
        here.stop_sync().unwrap();
        here.stop_sync().unwrap();
        assert!(!new.is_on(&here).unwrap());
        for _ in 0..2 {
            new.add(&here).unwrap();
            new.sync(&here).unwrap();
        }
        let third = KnodeSync::new(phrase, path("third notes"), carrier).unwrap();
        let id = here.info().unwrap().id;
        let there = third.bring(id, path("mac.knode")).unwrap();
        third.sync(&there).unwrap();
        assert_eq!(there.recent(9).unwrap().len(), 1);
    }
}

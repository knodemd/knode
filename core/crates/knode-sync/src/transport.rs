//! What carries sealed updates between devices, and what the engine asks of it.

use std::time::{Duration, SystemTime};

/// Why a carrier did not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// It cannot be reached now. Trying again later is enough.
    #[error("it cannot be reached: {0}")]
    Unreachable(String),
    /// Another update with this device's number is already there.
    #[error("this device already sent another update with the same number")]
    Conflict,
    /// Someone else added to the log of the space first.
    #[error("someone else changed who is in the space at the same moment")]
    LogConflict,
    /// It has no such space, or this account has no part in it.
    #[error("the space is not there")]
    NotFound,
    /// It asks to wait: too many requests, or too much at once.
    #[error("{message}")]
    Wait {
        /// How long, in seconds.
        seconds: u64,
        /// Why, for a person.
        message: String,
    },
    /// Someone signed this device out, for good.
    #[error(
        "this device was signed out of the server: stop sync here and join again with the recovery \
         phrase"
    )]
    SignedOut,
    /// This account must join the server first.
    #[error("the server does not know this account")]
    UnknownAccount,
    /// It said no: trying the same again does not help.
    #[error("{message}")]
    Refused {
        /// A short code, as the carrier gives it.
        code: String,
        /// Why, for a person.
        message: String,
    },
}

impl TransportError {
    pub(crate) fn refused(code: &str, message: impl Into<String>) -> Self {
        TransportError::Refused {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// The result of asking a carrier.
pub type TransportResult<T> = std::result::Result<T, TransportError>;

/// An encrypted, signed update as carriers hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedUpdate {
    /// The account that signed it.
    pub account: String,
    /// The device that made it.
    pub device: String,
    /// Its number in the device and space, from 1.
    pub seq: u64,
    /// The epoch of the key it is encrypted with.
    pub epoch: u32,
    /// The nonce and the ciphertext.
    pub ct: Vec<u8>,
    /// The signature of the header and the hash of `ct`.
    pub signature: Vec<u8>,
}

/// Some updates, in the order the carrier has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    /// The updates. Those of one device come in order.
    pub updates: Vec<SealedUpdate>,
    /// Where to go on from.
    pub cursor: String,
    /// Whether there are more now.
    pub more: bool,
    /// Whether there are updates past the cursor that are not here: ones that were removed, which
    /// a snapshot has, or that have not arrived. A carrier that removes updates must say so also
    /// when it has no later one of that device.
    pub gap: bool,
    /// The last number the carrier knows of each device, as far as it can tell. Only a hint: a
    /// space whose own numbers are behind these is not up to date.
    pub heads: Vec<(String, u64)>,
    /// Devices with two different updates of one number: two copies of a package wrote as one
    /// device while they could not see each other.
    pub forked: Vec<String>,
    /// Every update there is of those devices, in the last page. Only one of each number comes in
    /// `updates`, nothing says that all devices take the same, and one may be gone by now.
    pub variants: Vec<SealedUpdate>,
}

/// What a member may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// Reads.
    Reader,
    /// Reads and writes.
    Editor,
    /// Also adds and removes people.
    Admin,
    /// Also deletes the space.
    Owner,
}

impl Role {
    /// Reads a role by its name.
    pub fn parse(text: &str) -> Option<Role> {
        match text {
            "reader" => Some(Role::Reader),
            "editor" => Some(Role::Editor),
            "admin" => Some(Role::Admin),
            "owner" => Some(Role::Owner),
            _ => None,
        }
    }

    /// The name of the role.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Reader => "reader",
            Role::Editor => "editor",
            Role::Admin => "admin",
            Role::Owner => "owner",
        }
    }
}

/// A space the account takes part in, as the carrier knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSpace {
    /// Its id.
    pub id: String,
    /// Its name, encrypted.
    pub name_ct: Vec<u8>,
    /// Its keys sealed to this account, by epoch.
    pub keys: Vec<(u32, Vec<u8>)>,
    /// Whether the person accepted an invitation and nobody has let them in yet.
    pub waiting: bool,
}

/// What a carrier that keeps track of it says about a space. For speed: nothing is believed
/// because of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpaceState {
    /// The last number it has of the device that asks.
    pub last_seq: u64,
    /// When it came back from a backup last, in seconds since 1970.
    pub restored_at: Option<i64>,
    /// Something that changes with its snapshot.
    pub snapshot: Option<String>,
}

/// Everything in a space up to a point, sealed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedSnapshot {
    /// The account that signed it.
    pub account: String,
    /// The updates it covers.
    pub cursor: String,
    /// The signature and the ciphertext.
    pub bytes: Vec<u8>,
}

/// The key of an epoch of a space, sealed to someone who is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedKey {
    /// Their account.
    pub account: String,
    /// The epoch.
    pub epoch: u32,
    /// The sealed key.
    pub key: Vec<u8>,
}

/// An invitation nobody has used yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// What names it: the SHA-256 of its code.
    pub id: [u8; 32],
    /// What the guest will be.
    pub role: Role,
    /// The account that made it.
    pub created_by: String,
    /// When it ends, in seconds since 1970.
    pub expires_at: i64,
}

/// What a carrier says about an invitation to whoever has its code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    /// The space.
    pub space: String,
    /// What the guest will be.
    pub role: Role,
    /// Who invites: their account.
    pub account: String,
    /// Who invites: the name they chose.
    pub name: String,
    /// When it ends, in seconds since 1970.
    pub expires_at: i64,
}

/// What a carrier knows of someone in a space, or who waits, that is not in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMember {
    /// Their account.
    pub account: String,
    /// The name they chose. Empty when their account is gone.
    pub name: String,
    /// The role of the invitation they used, while they wait.
    pub role: Option<Role>,
    /// The epochs whose key it has for them.
    pub epochs: Vec<u32>,
    /// While they wait, what whoever invited them noted for their own devices.
    pub record: Option<Vec<u8>>,
}

/// A read-only link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedLink {
    /// Its id, which is in its address.
    pub id: String,
    /// When it was made, in seconds since 1970.
    pub created_at: i64,
    /// When it ends.
    pub expires_at: Option<i64>,
}

/// How much a space takes on a server, and the limit that stops this account first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Everything in the space, as the server keeps it: encrypted, and with the older versions.
    pub space: u64,
    /// What this account sent of it.
    pub yours: u64,
    /// Whether the space counts for this account, as it does for whoever made it.
    pub counts_for_you: bool,
    /// What counts against `limit`: every space and link of this account if the space counts for
    /// it, and `yours` if not.
    pub used: u64,
    /// The most `used` may be. `None` when whoever runs the server set no limit.
    pub limit: Option<u64>,
}

impl Usage {
    /// Whether `adding` bytes would not fit.
    pub fn is_past(&self, adding: u64) -> bool {
        self.limit
            .is_some_and(|limit| self.used.saturating_add(adding) > limit)
    }

    /// Whether nine tenths of the limit are used.
    pub fn is_almost_full(&self) -> bool {
        self.limit
            .is_some_and(|limit| self.used >= limit - limit / 10)
    }
}

/// What a carrier for several people does besides carrying: invitations, names and links. Nothing
/// it says lets anyone in: that takes an entry of the log signed by an owner or an admin.
pub trait Teams: Send + Sync {
    /// Its address, that links start with.
    fn address(&self) -> &str;
    /// Makes an invitation, named by the hash of a code the carrier is not told. `expires_in` is
    /// in seconds. `record` goes back to its maker's devices with whoever uses it.
    fn invite(
        &self,
        space: &str,
        id: &[u8; 32],
        role: Role,
        expires_in: i64,
        record: &[u8],
    ) -> TransportResult<()>;
    /// The open invitations of a space.
    fn invites(&self, space: &str) -> TransportResult<Vec<Invite>>;
    /// Cancels one.
    fn cancel_invite(&self, space: &str, id: &[u8; 32]) -> TransportResult<()>;
    /// What an invitation is for.
    fn invitation(&self, code: &str) -> TransportResult<Invitation>;
    /// The log of the space of an invitation, for its guest.
    fn invitation_log(&self, code: &str) -> TransportResult<Vec<Vec<u8>>>;
    /// Uses an invitation: adds the guest's entry to the log.
    fn accept(&self, code: &str, entry: &[u8]) -> TransportResult<()>;
    /// Everyone who is or was in a space, or waits.
    fn members(&self, space: &str) -> TransportResult<Vec<RemoteMember>>;
    /// The spaces where this account waited and was told no.
    fn refusals(&self) -> TransportResult<Vec<String>>;
    /// Deletes a space for everyone, for good.
    fn delete_space(&self, space: &str) -> TransportResult<()>;
    /// Deletes this account, with the spaces only it is in.
    fn delete_account(&self) -> TransportResult<()>;
    /// Drops a key of this account that is not the one of the log, so that it gets another.
    fn drop_key(&self, space: &str, epoch: u32) -> TransportResult<()>;
    /// How much a space takes. `None` from a server that does not say it yet.
    fn usage(&self, space: &str) -> TransportResult<Option<Usage>>;
    /// Keeps something for whoever has its link. Returns its id.
    fn share(&self, ct: &[u8], expires_at: Option<i64>) -> TransportResult<String>;
    /// The links of this account.
    fn shared(&self) -> TransportResult<Vec<SharedLink>>;
    /// Ends a link.
    fn unshare(&self, id: &str) -> TransportResult<()>;
}

/// Something that carries encrypted updates and files: a folder, a server, iCloud. It never
/// needs to read them, and the engine never trusts what it says about them.
pub trait Transport: Send + Sync {
    /// What it is, for a person: a path or an address.
    fn describe(&self) -> String;

    /// The spaces of the account.
    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>>;

    /// Adds a space, with its encrypted name, its key sealed to the account and the first entry
    /// of its log. Adding one that is already there is refused.
    fn create_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()>;

    /// The same with a space it lost whole: everybody who has it compares it with what came back.
    fn make_space_again(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        self.create_space(id, name_ct, wrapped_key, entry)
    }

    /// The entries of the log of a space after the first `after`, in order.
    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>>;

    /// Adds entries to a log that has `after` of them, or none when it has more or fewer:
    /// [`TransportError::LogConflict`]. `keys` are those the entries call for: of a new epoch for
    /// each account, or of every epoch for someone who comes in. With no entries it only keeps the
    /// keys. A carrier may give several keys of one epoch: the log says which is good.
    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()>;

    /// The same with entries it had and lost: what they say of others is from when it had more.
    fn give_log_back(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        self.append_log(space, after, entries, keys)
    }

    /// What it says about a space to one of the person's devices, or `None` when it keeps no
    /// track of that.
    fn state(&self, _space: &str, _device: &str) -> TransportResult<Option<SpaceState>> {
        Ok(None)
    }

    /// How many of the first `sent` updates of a device are neither there, whole, nor in a snapshot,
    /// for a carrier that keeps no track of them (see [`state`](Self::state)). Something may have
    /// emptied it, damaged it or put it back as it was before. `checked` is when the content of all
    /// of them was last looked at: without it, it is looked at again, and else only that of the
    /// ones written since. A damaged one goes away, so whoever has it whole may bring it back.
    fn lacks(
        &self,
        _space: &str,
        _device: &str,
        _sent: u64,
        _checked: Option<SystemTime>,
    ) -> TransportResult<u64> {
        Ok(0)
    }

    /// Moves the entry `n` out of a log and keeps it aside, if it is still `entry`: it is of a
    /// branch that lost. Only for a carrier that lets anything be written in its log.
    fn cut_log(&self, _space: &str, _n: u64, _entry: &[u8]) -> TransportResult<()> {
        Ok(())
    }

    /// What it does for several people, or `None` when it is for the devices of one.
    fn teams(&self) -> Option<&dyn Teams> {
        None
    }

    /// Takes updates of one device, in order. One that is already there with the same bytes is
    /// accepted.
    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()>;

    /// The updates after a cursor. The empty cursor is the start.
    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page>;

    /// A cursor that covers what both cover, or either of them.
    fn join_cursors(&self, _one: &str, other: &str) -> String {
        other.to_owned()
    }

    /// The cursor of whoever has these updates and nothing else, by device, for a carrier that
    /// can tell. Else a snapshot is made only when everything up to the cursor is applied.
    fn cursor_of(&self, _applied: &[(String, u64)]) -> Option<String> {
        None
    }

    /// The last update it has itself of each device, whatever its snapshots say, or `None` when it
    /// cannot tell without giving them all.
    fn last_of_each(&self, _space: &str) -> TransportResult<Option<Vec<(String, u64)>>> {
        Ok(None)
    }

    /// Names the place its files are in, for a carrier that may go on in an empty one: with another
    /// name, every file is offered to it again.
    fn files_in(&self) -> TransportResult<Option<String>> {
        Ok(None)
    }

    /// Whether it has a file.
    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool>;

    /// Keeps an encrypted file.
    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()>;

    /// An encrypted file, or `None` when it is not there.
    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>>;

    /// Keeps a snapshot made by a device in place of its last one, and may drop the updates it
    /// covers once it can be read back whole.
    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()>;

    /// The snapshots there are.
    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>>;

    /// Waits until something may have changed, at most this long. Returns whether it did.
    fn listen(&self, at_most: Duration) -> TransportResult<bool>;
}

#[cfg(test)]
mod tests {
    use super::Usage;

    #[test]
    fn a_limit_warns_before_it_is_reached() {
        let of = |used, limit| Usage {
            space: used,
            yours: used,
            counts_for_you: true,
            used,
            limit,
        };
        assert!(!of(89, Some(100)).is_almost_full());
        assert!(of(90, Some(100)).is_almost_full());
        assert!(!of(90, Some(100)).is_past(10));
        assert!(of(90, Some(100)).is_past(11));
        assert!(!of(u64::MAX, None).is_past(1) && !of(u64::MAX, None).is_almost_full());
    }
}

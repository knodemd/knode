//! What the `team.*`, `share.*` and account methods answer: the people of a space that syncs
//! through a server, invitations, read-only links and the devices of the person. The work is
//! [`knode_sync::teams`]'s and the calls are in [`crate::sync`].

use std::fmt;
use std::path::PathBuf;

use knode_format::{ChangeId, NodeId};
use knode_ingest::storage::Check;
use knode_sync::links::LinkContents;
use knode_sync::teams::{Invited, invite_name};
use knode_sync::{Invite, Usage};
use serde::{Deserialize, Serialize};

/// The people of a space: the answer of `team.people` and of what changes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    /// The id of the space.
    pub id: String,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`.
    pub role: String,
    /// Everyone in it, owners first, and then who waits to be let in.
    pub people: Vec<TeamPerson>,
}

/// Someone in a space, or who waits to be let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamPerson {
    /// Their account. Two people may go by the same name, never by the same account.
    pub account: String,
    /// The name they chose, as the server says it. Empty while it is not known.
    #[serde(default)]
    pub name: String,
    /// The part of the account to compare with what they see on their own device, before letting
    /// them in or giving them more: the server says the names, so it could give someone the name
    /// of another.
    #[serde(default)]
    pub code: String,
    /// What this device knew them as, when that was something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_as: Option<String>,
    /// What they may do or, while they wait, what their invitation says, if it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Whether they accepted an invitation and nobody has let them in. It means that they could
    /// not prove that they had its link, or that no owner or admin has been online since.
    #[serde(default)]
    pub waiting: bool,
    /// Whether it is the person of this device.
    #[serde(default)]
    pub you: bool,
}

/// An invitation nobody has used yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

impl From<Invite> for TeamInvite {
    fn from(invite: Invite) -> Self {
        TeamInvite {
            id: invite_name(&invite.id),
            role: invite.role.as_str().to_owned(),
            created_by: invite.created_by,
            expires_at: invite.expires_at,
        }
    }
}

/// An invitation just made. Its link is not kept anywhere: it cannot be shown again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTeamInvite {
    /// The whole link. Whoever has it can come in, once, so it goes only to the guest.
    pub link: String,
    /// The invitation.
    pub invite: TeamInvite,
    /// How captured conversations stand, which whoever comes in would read.
    #[serde(default)]
    pub capture: InviteCapture,
    /// The connectors that wrote into the space, paused by this first invitation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paused_sources: Vec<String>,
}

/// How the conversations with agents stand in a space when someone is invited to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InviteCapture {
    /// None are captured into it on this device.
    #[default]
    Off,
    /// They were, and that has stopped until the person turns capture on again. The ones already
    /// there will be read by whoever comes in.
    Stopped,
    /// They are, because the person turned that on knowing that other people have the space.
    On,
}

impl fmt::Debug for NewTeamInvite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewTeamInvite")
            .field("invite", &self.invite)
            .finish_non_exhaustive()
    }
}

/// What an invitation is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

impl From<Invited> for TeamInvited {
    fn from(invited: Invited) -> Self {
        TeamInvited {
            space: invited.space,
            role: invited.role.as_str().to_owned(),
            account: invited.account,
            name: invited.name,
            expires_at: invited.expires_at,
        }
    }
}

/// The answer of `team.look`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteLook {
    /// The address of the server of the space.
    pub server: String,
    /// What the invitation is for, or `None` when its server is not a carrier of this device: only
    /// someone with an account can ask the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invited: Option<TeamInvited>,
}

/// The answer of `team.accept`. The space arrives when someone in it lets the guest in, which
/// the device of an owner or an admin does by itself; until then `sync.spaces` says `waiting`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteAccepted {
    /// What was accepted.
    pub invited: TeamInvited,
    /// The recovery phrase of the account that was opened for it, if the person had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phrase: Option<String>,
}

impl fmt::Debug for InviteAccepted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteAccepted")
            .field("invited", &self.invited)
            .finish_non_exhaustive()
    }
}

/// Who made a change that arrived from another device: an item of `team.authors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeAuthor {
    /// The change.
    pub change: ChangeId,
    /// The account whose signature brought it.
    pub account: String,
    /// The name that person goes by. Empty when it is not known.
    #[serde(default)]
    pub name: String,
    /// Whether it is the person of this device.
    #[serde(default)]
    pub you: bool,
}

/// A read-only link just made. It is not kept anywhere: it cannot be shown again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewNoteLink {
    /// Its id, to end it.
    pub id: String,
    /// The whole link, with the key of the text after the `#`.
    pub link: String,
}

impl fmt::Debug for NewNoteLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NewNoteLink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The link of a space just made: the answer of `share.create_space`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewSpaceLink {
    /// The link.
    #[serde(flatten)]
    pub made: NewNoteLink,
    /// What it shows.
    pub contents: SpaceLinkContents,
}

/// What a read-only link shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkShows {
    /// One note.
    Note,
    /// The notes of a space.
    Space,
    /// The notes of a project, and of the projects inside it.
    Project,
}

/// What the link of a space shows, or would show: the answer of `share.preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceLinkContents {
    /// The name on its page: that of the space or of the project.
    pub name: String,
    /// How many things it shows, whatever they are.
    pub notes: usize,
    /// How many of them are imported documents, web pages and books.
    pub documents: usize,
    /// The titles of the first of those documents.
    pub document_titles: Vec<String>,
    /// How many of them are conversations, messages, events, people, photos and recordings.
    pub others: usize,
    /// How many documents, conversations, messages, events, people, photos and recordings stay out.
    pub left_out: usize,
    /// Whether it is too much for a link.
    pub too_large: bool,
    /// The title of the first note that is too long for a link, when there is one. No link is
    /// made then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub too_long: Option<String>,
    /// What stands for all it shows, with the text: `share.create_space` takes it, and makes no
    /// link of anything else.
    pub digest: String,
}

impl From<LinkContents> for SpaceLinkContents {
    fn from(found: LinkContents) -> SpaceLinkContents {
        SpaceLinkContents {
            name: found.name,
            notes: found.notes,
            documents: found.documents,
            document_titles: found.document_titles,
            others: found.others,
            left_out: found.left_out,
            too_large: found.too_large,
            too_long: found.too_long,
            digest: found.digest,
        }
    }
}

/// How much a space takes on its server, and the limit that stops this person first: the answer
/// of `storage.cloud`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudStorage {
    /// The address of the server.
    pub server: String,
    /// Everything in the space there: encrypted, and with what older versions take.
    pub space: u64,
    /// What this person sent of it.
    pub yours: u64,
    /// Whether the space counts for this person's account, as it does for whoever made it.
    pub counts_for_you: bool,
    /// What counts against the limit: all the spaces and links of the account if the space counts
    /// for it, and `yours` if not.
    pub used: u64,
    /// The most `used` may be. Absent when the server has no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    /// Whether nine tenths of the limit are used.
    pub almost_full: bool,
}

impl CloudStorage {
    /// Whether `adding` bytes would not fit.
    pub fn is_past(&self, adding: u64) -> bool {
        self.limit
            .is_some_and(|limit| self.used.saturating_add(adding) > limit)
    }

    pub(crate) fn new(server: String, usage: &Usage) -> CloudStorage {
        CloudStorage {
            server,
            space: usage.space,
            yours: usage.yours,
            counts_for_you: usage.counts_for_you,
            used: usage.used,
            limit: usage.limit,
            almost_full: usage.is_almost_full(),
        }
    }
}

/// What a space would take after adding some bytes: the answer of `storage.check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageCheck {
    /// What it would take on this device.
    #[serde(flatten)]
    pub here: Check,
    /// What the server of the space said last, while the service runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudStorage>,
    /// Whether the bytes would not fit there: they would stay on this device only.
    #[serde(default)]
    pub past_cloud: bool,
}

impl StorageCheck {
    pub(crate) fn new(here: Check, adding: u64, cloud: Option<CloudStorage>) -> StorageCheck {
        StorageCheck {
            here,
            past_cloud: cloud.as_ref().is_some_and(|cloud| cloud.is_past(adding)),
            cloud,
        }
    }
}

/// Why a link does not work any more, or soon will not: a note it shows was erased for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkOver {
    /// The server has not answered yet, and the link still works.
    Ending,
    /// Nobody can open it.
    Ended,
}

/// A read-only link: an item of `share.list` and `share.showing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteLink {
    /// Its id.
    pub id: String,
    /// The id of the carrier whose server has it.
    #[serde(default)]
    pub carrier: String,
    /// Whether it shows one note, a whole space or a project, when the link was made on this
    /// device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<LinkShows>,
    /// The title the note had, or the name of the space or of the project, when the link was made
    /// on this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The space of the note, when the link was made on this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<PathBuf>,
    /// The note or the project, when the link was made on this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    /// Whether something it shows is not in the space any more, or the space is not where it was.
    /// The link still shows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// Whether it ends because a note it shows was erased for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<LinkOver>,
    /// When it was made, in seconds since 1970.
    pub created_at: i64,
    /// When it ends by itself, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// Why the server could not be asked. Then this is what this device knows of the link, and
    /// it may have ended by itself or from another device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchecked: Option<String>,
}

/// A device that signed in to the server: an item of `sync.devices`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncDevice {
    /// Its id.
    pub id: String,
    /// The name it gave, such as `Mac`.
    pub name: String,
    /// When it signed in first, in seconds since 1970.
    pub created_at: i64,
    /// When it asked for something last, in seconds since 1970.
    pub last_seen_at: i64,
    /// Whether it is this one.
    #[serde(default)]
    pub current: bool,
}

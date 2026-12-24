//! [`Client`] methods for `sync.*`, `team.*` and `share.*`. People only.

use std::path::Path;

use knode_format::{ChangeId, NodeId};
use serde_json::{Value, json};

use super::{Client, space_path};
use crate::Result;
use crate::protocol::methods;
use crate::sync::{CarriedSpace, Carrier, SyncSetUp, SyncStatus};
use crate::team::{
    ChangeAuthor, CloudStorage, InviteAccepted, InviteLook, NewNoteLink, NewSpaceLink,
    NewTeamInvite, NoteLink, SpaceLinkContents, SyncDevice, Team, TeamInvite,
};

impl Client {
    fn sync_call<T: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        self.request(method, params)
    }

    /// How sync is set up on this device, and how each space is doing.
    pub fn sync_status(&self) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_STATUS, json!({}))
    }

    /// Adds a carrier with a new account on it. The answer of the first one has the recovery
    /// phrase, which the person must keep: another device needs it to join. The next ones use it.
    pub fn sync_set_up(
        &self,
        carrier: &Carrier,
        name: Option<&str>,
        invite: Option<&str>,
    ) -> Result<SyncSetUp> {
        self.sync_call(
            methods::SYNC_SET_UP,
            json!({ "carrier": carrier, "name": name, "invite": invite }),
        )
    }

    /// Adds a carrier that has the account of a recovery phrase, which can be left out when this
    /// device has it from another carrier.
    pub fn sync_join(&self, carrier: &Carrier, phrase: Option<&str>) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_JOIN,
            json!({ "carrier": carrier, "phrase": phrase }),
        )
    }

    /// The recovery phrase, to write it down again.
    pub fn sync_phrase(&self) -> Result<String> {
        self.sync_call(methods::SYNC_PHRASE, json!({}))
    }

    /// The spaces of the person that a carrier has. Here and below, `carrier` is the id of one,
    /// as [`sync_status`](Self::sync_status) says it, and is only needed when there are several.
    pub fn sync_spaces(&self, carrier: Option<&str>) -> Result<Vec<CarriedSpace>> {
        self.sync_call(methods::SYNC_SPACES, json!({ "carrier": carrier }))
    }

    /// Starts syncing a space of this device. When the carrier has it already, both are merged.
    pub fn sync_add(&self, space: impl AsRef<Path>, carrier: Option<&str>) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_ADD,
            json!({ "space": space_path(space.as_ref())?, "carrier": carrier }),
        )
    }

    /// Makes a package at `space` for the space `id` of the carrier and starts syncing it.
    pub fn sync_bring(
        &self,
        id: &str,
        space: impl AsRef<Path>,
        carrier: Option<&str>,
    ) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_BRING,
            json!({ "id": id, "space": space_path(space.as_ref())?, "carrier": carrier }),
        )
    }

    /// Stops syncing a space on this device. Its content stays, here and on the carrier.
    pub fn sync_remove(&self, space: impl AsRef<Path>) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_REMOVE,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Tries every space now, without waiting for the next time.
    pub fn sync_now(&self) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_NOW, json!({}))
    }

    /// Brings the file of an attachment that is not on this device yet. Returns whether the
    /// carrier has it.
    pub fn sync_fetch(&self, space: impl AsRef<Path>, hash: &str) -> Result<bool> {
        self.sync_call(
            methods::SYNC_FETCH,
            json!({ "space": space_path(space.as_ref())?, "hash": hash }),
        )
    }

    /// Notes that the person was told of these notes of
    /// [`SyncedSpace::kept_notes`](crate::sync::SyncedSpace::kept_notes): the status leaves them out.
    pub fn sync_kept_seen(&self, space: impl AsRef<Path>, ids: &[NodeId]) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_KEPT_SEEN,
            json!({ "space": space_path(space.as_ref())?, "ids": ids }),
        )
    }

    /// Stops one carrier on this device. Its spaces keep their content.
    pub fn sync_remove_carrier(&self, id: &str) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_REMOVE_CARRIER, json!({ "id": id }))
    }

    /// Deletes a space from its server, for everyone and for good, as its owner. `name` is its
    /// name, that the person wrote. Every copy stays on its device. First what this device lacks
    /// is brought: it is refused with the kind `team_files_missing` while something could not
    /// come. Files the other people never downloaded are lost for them.
    pub fn sync_delete_space(&self, space: impl AsRef<Path>, name: &str) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_DELETE_SPACE,
            json!({ "space": space_path(space.as_ref())?, "name": name }),
        )
    }

    /// As [`sync_delete_space`](Self::sync_delete_space), also when something of it could not be
    /// brought to this device and is lost.
    pub fn sync_delete_space_anyway(
        &self,
        space: impl AsRef<Path>,
        name: &str,
    ) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_DELETE_SPACE,
            json!({ "space": space_path(space.as_ref())?, "name": name, "anyway": true }),
        )
    }

    /// Deletes the account of the person from a server, with the spaces only they are in, and
    /// stops that carrier. What is on this device stays. First what this device lacks is brought:
    /// it is refused with the kind `team_files_missing` or `team_spaces_missing` while something
    /// could not come.
    pub fn sync_delete_account(&self, carrier: &str) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_DELETE_ACCOUNT, json!({ "carrier": carrier }))
    }

    /// As [`sync_delete_account`](Self::sync_delete_account), also when something could not be
    /// brought to this device and is lost.
    pub fn sync_delete_account_anyway(&self, carrier: &str) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_DELETE_ACCOUNT,
            json!({ "carrier": carrier, "anyway": true }),
        )
    }

    /// Stops sync on this device, with every carrier, and forgets the recovery phrase: without
    /// it nobody opens what is on the carriers. The spaces keep their content.
    pub fn sync_stop(&self) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_STOP, json!({}))
    }

    /// The devices of the person on the server.
    pub fn sync_devices(&self, carrier: Option<&str>) -> Result<Vec<SyncDevice>> {
        self.sync_call(methods::SYNC_DEVICES, json!({ "carrier": carrier }))
    }

    /// Signs another device of the person out of the server, for good. Returns the ones left.
    pub fn sync_sign_out(&self, device: &str, carrier: Option<&str>) -> Result<Vec<SyncDevice>> {
        self.sync_call(
            methods::SYNC_SIGN_OUT,
            json!({ "id": device, "carrier": carrier }),
        )
    }

    /// The name the others see, after changing it if there is a new one.
    pub fn sync_name(&self, new: Option<&str>, carrier: Option<&str>) -> Result<String> {
        self.sync_call(
            methods::SYNC_NAME,
            json!({ "name": new, "carrier": carrier }),
        )
    }

    /// Who is in a space, and who waits to be let in.
    pub fn team(&self, space: impl AsRef<Path>) -> Result<Team> {
        self.sync_call(
            methods::TEAM_PEOPLE,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Makes an invitation for one person: `admin`, `editor` or `reader`. `expires_in` is in
    /// seconds, a week if left out.
    pub fn team_invite(
        &self,
        space: impl AsRef<Path>,
        role: &str,
        expires_in: Option<i64>,
    ) -> Result<NewTeamInvite> {
        self.sync_call(
            methods::TEAM_INVITE,
            json!({ "space": space_path(space.as_ref())?, "role": role, "expires_in": expires_in }),
        )
    }

    /// The invitations nobody has used yet.
    pub fn team_invites(&self, space: impl AsRef<Path>) -> Result<Vec<TeamInvite>> {
        self.sync_call(
            methods::TEAM_INVITES,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Ends an invitation. Returns the ones left.
    pub fn team_cancel_invite(&self, space: impl AsRef<Path>, id: &str) -> Result<Vec<TeamInvite>> {
        self.sync_call(
            methods::TEAM_CANCEL_INVITE,
            json!({ "space": space_path(space.as_ref())?, "id": id }),
        )
    }

    /// What the link of an invitation is for.
    pub fn team_look(&self, link: &str) -> Result<InviteLook> {
        self.sync_call(methods::TEAM_LOOK, json!({ "link": link }))
    }

    /// Accepts an invitation. When its server is not a carrier of this device it is added first,
    /// with an account called `name`. The answer has the recovery phrase if there was none.
    pub fn team_accept(&self, link: &str, name: Option<&str>) -> Result<InviteAccepted> {
        self.sync_call(methods::TEAM_ACCEPT, json!({ "link": link, "name": name }))
    }

    /// Lets in someone who waits.
    pub fn team_let_in(&self, space: impl AsRef<Path>, account: &str, role: &str) -> Result<Team> {
        self.sync_call(
            methods::TEAM_LET_IN,
            json!({ "space": space_path(space.as_ref())?, "account": account, "role": role }),
        )
    }

    /// Says no to someone who waits. They are told, and get nothing.
    pub fn team_refuse(&self, space: impl AsRef<Path>, account: &str) -> Result<Team> {
        self.sync_call(
            methods::TEAM_REFUSE,
            json!({ "space": space_path(space.as_ref())?, "account": account }),
        )
    }

    /// Changes what someone may do.
    pub fn team_set_role(
        &self,
        space: impl AsRef<Path>,
        account: &str,
        role: &str,
    ) -> Result<Team> {
        self.sync_call(
            methods::TEAM_SET_ROLE,
            json!({ "space": space_path(space.as_ref())?, "account": account, "role": role }),
        )
    }

    /// Takes someone out. They keep what they already have, and get nothing that comes next.
    pub fn team_remove(&self, space: impl AsRef<Path>, account: &str) -> Result<Team> {
        self.sync_call(
            methods::TEAM_REMOVE,
            json!({ "space": space_path(space.as_ref())?, "account": account }),
        )
    }

    /// Leaves a space and stops syncing it here. Its content stays on this device.
    pub fn team_leave(&self, space: impl AsRef<Path>) -> Result<SyncStatus> {
        self.sync_call(
            methods::TEAM_LEAVE,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Locks what comes next in a space with a new key. For owners and admins, when the space
    /// says that a key is missing.
    pub fn team_change_key(&self, space: impl AsRef<Path>) -> Result<Team> {
        self.sync_call(
            methods::TEAM_CHANGE_KEY,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Makes someone else the owner. The person stays as an admin.
    pub fn team_pass_ownership(&self, space: impl AsRef<Path>, account: &str) -> Result<Team> {
        self.sync_call(
            methods::TEAM_PASS_OWNERSHIP,
            json!({ "space": space_path(space.as_ref())?, "account": account }),
        )
    }

    /// Who made some changes, by the signature that brought them. A change made on this device
    /// that was never sent is not in the answer.
    pub fn team_authors(
        &self,
        space: impl AsRef<Path>,
        changes: &[ChangeId],
    ) -> Result<Vec<ChangeAuthor>> {
        self.sync_call(
            methods::TEAM_AUTHORS,
            json!({ "space": space_path(space.as_ref())?, "changes": changes }),
        )
    }

    /// Makes a link that shows one note as it is now to whoever has it. `expires_in` is in
    /// seconds; without it the link works until it is ended. Without `carrier` it goes to the server
    /// of the space, or to the only one there is.
    pub fn share_note(
        &self,
        space: impl AsRef<Path>,
        note: &NodeId,
        expires_in: Option<i64>,
        carrier: Option<&str>,
    ) -> Result<NewNoteLink> {
        self.sync_call(
            methods::SHARE_CREATE,
            json!({
                "space": space_path(space.as_ref())?,
                "id": note,
                "expires_in": expires_in,
                "carrier": carrier,
            }),
        )
    }

    /// What the link of a space would show, or of one of its projects. With `everything`, also its
    /// imported documents, conversations, messages, events, people, photos and recordings.
    pub fn preview_space_link(
        &self,
        space: impl AsRef<Path>,
        project: Option<&NodeId>,
        everything: bool,
    ) -> Result<SpaceLinkContents> {
        self.sync_call(
            methods::SHARE_PREVIEW,
            json!({
                "space": space_path(space.as_ref())?,
                "project": project,
                "everything": everything,
            }),
        )
    }

    /// Makes a link that shows the same as [`preview_space_link`](Self::preview_space_link) says,
    /// as it is now. `digest` is the one it said: when the link would show others by now, none is
    /// made. The rest is as in [`share_note`](Self::share_note).
    pub fn share_space(
        &self,
        space: impl AsRef<Path>,
        project: Option<&NodeId>,
        everything: bool,
        digest: &str,
        expires_in: Option<i64>,
        carrier: Option<&str>,
    ) -> Result<NewSpaceLink> {
        self.sync_call(
            methods::SHARE_CREATE_SPACE,
            json!({
                "space": space_path(space.as_ref())?,
                "project": project,
                "everything": everything,
                "digest": digest,
                "expires_in": expires_in,
                "carrier": carrier,
            }),
        )
    }

    /// How much a space takes on the server it syncs through, asked now. `None` when it is on no
    /// server, or the server does not say.
    pub fn cloud_storage(&self, space: impl AsRef<Path>) -> Result<Option<CloudStorage>> {
        self.sync_call(
            methods::STORAGE_CLOUD,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// The links made on this device that show a note now, asking no server. Those made on other
    /// devices are not known.
    pub fn links_showing(&self, space: impl AsRef<Path>, note: &NodeId) -> Result<Vec<NoteLink>> {
        self.sync_call(
            methods::SHARE_SHOWING,
            json!({ "space": space_path(space.as_ref())?, "id": note }),
        )
    }

    /// The links that work on a server.
    pub fn shared_notes(&self, carrier: Option<&str>) -> Result<Vec<NoteLink>> {
        self.sync_call(methods::SHARE_LIST, json!({ "carrier": carrier }))
    }

    /// Ends a link. Returns the ones left.
    pub fn unshare_note(&self, id: &str, carrier: Option<&str>) -> Result<Vec<NoteLink>> {
        self.sync_call(
            methods::SHARE_REVOKE,
            json!({ "id": id, "carrier": carrier }),
        )
    }
}

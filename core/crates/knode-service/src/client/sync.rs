//! [`Client`] methods for `sync.*`, `team.*` and `share.*`. People only.

use std::path::Path;

use knode_format::{ChangeId, NodeId};
use serde_json::{Value, json};

use super::{Client, space_path};
use crate::Result;
use crate::protocol::methods;
use crate::sync::{CarriedSpace, Carrier, SyncSetUp, SyncStatus};
use crate::team::{
    ChangeAuthor, InviteAccepted, InviteLook, NewNoteLink, NewTeamInvite, NoteLink, SyncDevice,
    Team, TeamInvite,
};

impl Client {
    fn sync_call<T: serde::de::DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        self.request(method, params)
    }

    /// How sync is set up on this device, and how each space is doing.
    pub fn sync_status(&self) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_STATUS, json!({}))
    }

    /// Sets sync up with a new account on `carrier`. The answer has the recovery phrase, which
    /// the person must keep: another device needs it to join.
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

    /// Sets sync up with the account of a recovery phrase.
    pub fn sync_join(&self, carrier: &Carrier, phrase: &str) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_JOIN,
            json!({ "carrier": carrier, "phrase": phrase }),
        )
    }

    /// The recovery phrase, to write it down again.
    pub fn sync_phrase(&self) -> Result<String> {
        self.sync_call(methods::SYNC_PHRASE, json!({}))
    }

    /// The spaces of the person that the carrier has.
    pub fn sync_spaces(&self) -> Result<Vec<CarriedSpace>> {
        self.sync_call(methods::SYNC_SPACES, json!({}))
    }

    /// Starts syncing a space of this device. When the carrier has it already, both are merged.
    pub fn sync_add(&self, space: impl AsRef<Path>) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_ADD,
            json!({ "space": space_path(space.as_ref())? }),
        )
    }

    /// Makes a package at `space` for the space `id` of the carrier and starts syncing it.
    pub fn sync_bring(&self, id: &str, space: impl AsRef<Path>) -> Result<SyncStatus> {
        self.sync_call(
            methods::SYNC_BRING,
            json!({ "id": id, "space": space_path(space.as_ref())? }),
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

    /// Stops sync on this device and forgets its secret. The spaces keep their content.
    pub fn sync_stop(&self) -> Result<SyncStatus> {
        self.sync_call(methods::SYNC_STOP, json!({}))
    }

    /// The devices of the person on the server.
    pub fn sync_devices(&self) -> Result<Vec<SyncDevice>> {
        self.sync_call(methods::SYNC_DEVICES, json!({}))
    }

    /// Signs another device of the person out of the server, for good. Returns the ones left.
    pub fn sync_sign_out(&self, device: &str) -> Result<Vec<SyncDevice>> {
        self.sync_call(methods::SYNC_SIGN_OUT, json!({ "id": device }))
    }

    /// The name the others see, after changing it if there is a new one.
    pub fn sync_name(&self, new: Option<&str>) -> Result<String> {
        self.sync_call(methods::SYNC_NAME, json!({ "name": new }))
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

    /// Accepts an invitation. While sync is off it opens an account on its server first, with
    /// `name`, and the answer has the recovery phrase.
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
    /// seconds; without it the link works until it is ended.
    pub fn share_note(
        &self,
        space: impl AsRef<Path>,
        note: &NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewNoteLink> {
        self.sync_call(
            methods::SHARE_CREATE,
            json!({ "space": space_path(space.as_ref())?, "id": note, "expires_in": expires_in }),
        )
    }

    /// The links that work.
    pub fn shared_notes(&self) -> Result<Vec<NoteLink>> {
        self.sync_call(methods::SHARE_LIST, json!({}))
    }

    /// Ends a link. Returns the ones left.
    pub fn unshare_note(&self, id: &str) -> Result<Vec<NoteLink>> {
        self.sync_call(methods::SHARE_REVOKE, json!({ "id": id }))
    }
}

//! `sync.*`, `team.*` and `share.*`: sync of spaces between a person's devices and with other
//! people ([`crate::sync`]). Blocking: called on a
//! blocking thread, like [`super::call`]. People only: an agent never sees the recovery phrase
//! nor decides where a space goes.

use std::path::PathBuf;
use std::sync::Arc;

use knode_format::{ChangeId, NodeId};
use knode_sync::links::{LinkScope, link_contents};
use serde::Deserialize;
use serde_json::Value;

use super::{State, params, to_value};
use crate::protocol::{RpcError, codes, methods};
use crate::sync::{Carrier, SyncRuntime, SyncStatus};
use crate::team::{NewSpaceLink, SpaceLinkContents};

#[derive(Deserialize)]
struct SetUpParams {
    carrier: Carrier,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    invite: Option<String>,
}

#[derive(Deserialize)]
struct JoinParams {
    carrier: Carrier,
    #[serde(default)]
    phrase: Option<String>,
}

#[derive(Deserialize)]
struct SpaceParams {
    space: PathBuf,
}

#[derive(Deserialize)]
struct BringParams {
    id: String,
    space: PathBuf,
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct AddParams {
    space: PathBuf,
    #[serde(default)]
    carrier: Option<String>,
}

/// The id of a carrier, which can be left out when there is only one it can be.
#[derive(Deserialize)]
struct CarrierParams {
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct DeleteSpaceParams {
    space: PathBuf,
    /// The name of the space, as the person wrote it to say that they mean it.
    name: String,
    /// Also when something of it could not be brought to this device.
    #[serde(default)]
    anyway: bool,
}

/// What cannot be undone always says which.
#[derive(Deserialize)]
struct DeleteAccountParams {
    carrier: String,
    /// Also when something could not be brought to this device.
    #[serde(default)]
    anyway: bool,
}

#[derive(Deserialize)]
struct KeptSeenParams {
    space: PathBuf,
    ids: Vec<NodeId>,
}

#[derive(Deserialize)]
struct FetchParams {
    space: PathBuf,
    hash: String,
}

#[derive(Deserialize)]
struct PersonParams {
    space: PathBuf,
    account: String,
}

#[derive(Deserialize)]
struct RoleParams {
    space: PathBuf,
    account: String,
    role: String,
}

#[derive(Deserialize)]
struct InviteParams {
    space: PathBuf,
    role: String,
    #[serde(default)]
    expires_in: Option<i64>,
}

#[derive(Deserialize)]
struct InviteIdParams {
    space: PathBuf,
    id: String,
}

#[derive(Deserialize)]
struct LinkParams {
    link: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct AuthorsParams {
    space: PathBuf,
    changes: Vec<ChangeId>,
}

#[derive(Deserialize)]
struct ShareParams {
    space: PathBuf,
    id: NodeId,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct ShareSpaceParams {
    space: PathBuf,
    #[serde(default)]
    project: Option<NodeId>,
    #[serde(default)]
    everything: bool,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct NameParams {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    carrier: Option<String>,
}

fn runtime(state: &State) -> Result<Arc<SyncRuntime>, RpcError> {
    state.sync().ok_or_else(|| {
        RpcError::new(codes::SYNC, "this Knode Service does not run sync").with_kind("sync")
    })
}

pub(super) fn call(state: &State, method: &str, raw: Value) -> Result<Value, RpcError> {
    if method == methods::SYNC_STATUS {
        return to_value(state.sync().map(|sync| sync.status()).unwrap_or_default());
    }
    let sync = runtime(state)?;
    match method {
        methods::SYNC_SET_UP => {
            let p: SetUpParams = params(method, raw)?;
            let name = p.name.as_deref().unwrap_or("Knode");
            to_value(sync.set_up(p.carrier, name, p.invite.as_deref())?)
        }
        methods::SYNC_JOIN => {
            let p: JoinParams = params(method, raw)?;
            to_value(sync.join(p.carrier, p.phrase.as_deref())?)
        }
        methods::SYNC_PHRASE => to_value(sync.phrase()?),
        methods::SYNC_SPACES => {
            let p: CarrierParams = params(method, raw)?;
            to_value(sync.carried(p.carrier.as_deref())?)
        }
        methods::SYNC_ADD => {
            let p: AddParams = params(method, raw)?;
            to_value(sync.add(&p.space, p.carrier.as_deref())?)
        }
        methods::SYNC_BRING => {
            let p: BringParams = params(method, raw)?;
            to_value(sync.bring(&p.id, &p.space, p.carrier.as_deref())?)
        }
        methods::SYNC_REMOVE => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.remove(&p.space)?)
        }
        methods::SYNC_NOW => {
            let p: CarrierParams = params(method, raw)?;
            sync.now(p.carrier.as_deref())?;
            to_value(sync.status())
        }
        methods::SYNC_FETCH => {
            let p: FetchParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.fetch(&p.space, &p.hash)?)
        }
        methods::SYNC_KEPT_SEEN => {
            let p: KeptSeenParams = params(method, raw)?;
            sync.of(&p.space)?.kept_seen(&p.space, &p.ids)?;
            to_value(sync.status())
        }
        methods::SYNC_REMOVE_CARRIER => {
            let p: IdParams = params(method, raw)?;
            to_value(sync.remove_carrier(&p.id)?)
        }
        methods::SYNC_DELETE_SPACE => {
            let p: DeleteSpaceParams = params(method, raw)?;
            to_value(sync.delete_space(&p.space, &p.name, p.anyway)?)
        }
        methods::SYNC_DELETE_ACCOUNT => {
            let p: DeleteAccountParams = params(method, raw)?;
            to_value(sync.delete_account(&p.carrier, p.anyway)?)
        }
        methods::SYNC_STOP => {
            let links_left = sync.stop()?;
            to_value(SyncStatus {
                links_left,
                ..sync.status()
            })
        }
        methods::SYNC_DEVICES => {
            let p: CarrierParams = params(method, raw)?;
            to_value(sync.server(p.carrier.as_deref())?.devices()?)
        }
        methods::SYNC_SIGN_OUT => {
            let p: IdParams = params(method, raw)?;
            let server = sync.server(p.carrier.as_deref())?;
            server.sign_out(&p.id)?;
            to_value(server.devices()?)
        }
        methods::SYNC_NAME => {
            let p: NameParams = params(method, raw)?;
            let server = sync.server(p.carrier.as_deref())?;
            to_value(server.name(p.name.as_deref())?)
        }
        methods::TEAM_PEOPLE => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.team(&p.space)?)
        }
        methods::TEAM_INVITE => {
            let p: InviteParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.invite(&p.space, &p.role, p.expires_in)?)
        }
        methods::TEAM_INVITES => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.invites(&p.space)?)
        }
        methods::TEAM_CANCEL_INVITE => {
            let p: InviteIdParams = params(method, raw)?;
            let lane = sync.of(&p.space)?;
            lane.cancel_invite(&p.space, &p.id)?;
            to_value(lane.invites(&p.space)?)
        }
        methods::TEAM_LOOK => {
            let p: LinkParams = params(method, raw)?;
            to_value(sync.look_at_invite(&p.link)?)
        }
        methods::TEAM_ACCEPT => {
            let p: LinkParams = params(method, raw)?;
            to_value(sync.accept_invite(&p.link, p.name.as_deref())?)
        }
        methods::TEAM_LET_IN => {
            let p: RoleParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.let_in(&p.space, &p.account, &p.role)?)
        }
        methods::TEAM_REFUSE => {
            let p: PersonParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.refuse(&p.space, &p.account)?)
        }
        methods::TEAM_SET_ROLE => {
            let p: RoleParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.set_role(&p.space, &p.account, &p.role)?)
        }
        methods::TEAM_REMOVE => {
            let p: PersonParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.remove_person(&p.space, &p.account)?)
        }
        methods::TEAM_CHANGE_KEY => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.change_key(&p.space)?)
        }
        methods::TEAM_LEAVE => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.leave(&p.space)?)
        }
        methods::TEAM_PASS_OWNERSHIP => {
            let p: PersonParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.pass_ownership(&p.space, &p.account)?)
        }
        methods::TEAM_AUTHORS => {
            let p: AuthorsParams = params(method, raw)?;
            to_value(sync.of(&p.space)?.authors(&p.space, &p.changes)?)
        }
        methods::SHARE_CREATE => {
            let p: ShareParams = params(method, raw)?;
            to_value(sync.share(&p.space, p.id, p.expires_in, p.carrier.as_deref())?)
        }
        methods::SHARE_PREVIEW | methods::SHARE_CREATE_SPACE => {
            let p: ShareSpaceParams = params(method, raw)?;
            let scope = LinkScope {
                project: p.project,
                everything: p.everything,
            };
            if method == methods::SHARE_PREVIEW {
                let space = knode_format::Space::open(&p.space)?;
                return to_value(SpaceLinkContents::from(link_contents(&space, &scope)?));
            }
            let agreed = p.digest.ok_or_else(|| {
                RpcError::invalid_params("give the digest of share.preview, which the person saw")
            })?;
            let (made, contents) = sync.share_space(
                &p.space,
                &scope,
                &agreed,
                p.expires_in,
                p.carrier.as_deref(),
            )?;
            to_value(NewSpaceLink { made, contents })
        }
        methods::SHARE_SHOWING => {
            let p: ShareParams = params(method, raw)?;
            to_value(sync.links_showing(&p.id))
        }
        methods::SHARE_LIST => {
            let p: CarrierParams = params(method, raw)?;
            to_value(sync.server(p.carrier.as_deref())?.shared()?)
        }
        methods::SHARE_REVOKE => {
            let p: IdParams = params(method, raw)?;
            let server = sync.of_note_link(&p.id, p.carrier.as_deref())?;
            server.unshare(&p.id)?;
            to_value(server.shared()?)
        }
        _ => Err(RpcError::new(
            codes::METHOD_NOT_FOUND,
            format!("no method named {method:?}"),
        )),
    }
}

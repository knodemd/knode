//! `sync.*`: sync of spaces between a person's devices ([`crate::sync`]). Blocking: called on a
//! blocking thread, like [`super::call`]. People only: an agent never sees the recovery phrase
//! nor decides where a space goes.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use super::{State, params, to_value};
use crate::protocol::{RpcError, codes, methods};
use crate::sync::{Carrier, SyncRuntime};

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
    phrase: String,
}

#[derive(Deserialize)]
struct SpaceParams {
    space: PathBuf,
}

#[derive(Deserialize)]
struct BringParams {
    id: String,
    space: PathBuf,
}

#[derive(Deserialize)]
struct FetchParams {
    space: PathBuf,
    hash: String,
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
            to_value(sync.join(p.carrier, &p.phrase)?)
        }
        methods::SYNC_PHRASE => to_value(sync.phrase()?),
        methods::SYNC_SPACES => to_value(sync.carried()?),
        methods::SYNC_ADD => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.add(&p.space)?)
        }
        methods::SYNC_BRING => {
            let p: BringParams = params(method, raw)?;
            to_value(sync.bring(&p.id, &p.space)?)
        }
        methods::SYNC_REMOVE => {
            let p: SpaceParams = params(method, raw)?;
            to_value(sync.remove(&p.space)?)
        }
        methods::SYNC_NOW => {
            sync.now()?;
            to_value(sync.status())
        }
        methods::SYNC_FETCH => {
            let p: FetchParams = params(method, raw)?;
            to_value(sync.fetch(&p.space, &p.hash)?)
        }
        methods::SYNC_STOP => {
            sync.stop()?;
            to_value(sync.status())
        }
        _ => Err(RpcError::new(
            codes::METHOD_NOT_FOUND,
            format!("no method named {method:?}"),
        )),
    }
}

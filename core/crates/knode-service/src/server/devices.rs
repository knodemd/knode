//! `devices.*`: the devices of the person ([`crate::devices`]). Blocking, and for people only: an
//! agent never lets a device in.

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

use super::{State, params, to_value};
use crate::protocol::{RpcError, codes, methods};

#[derive(Deserialize)]
struct StartParams {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    phrase: Option<String>,
}

#[derive(Deserialize)]
struct ConnectParams {
    #[serde(default)]
    spaces: Vec<PathBuf>,
    #[serde(default)]
    carrier: Option<String>,
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
struct ApproveParams {
    id: String,
    #[serde(default)]
    number: Option<String>,
}

#[derive(Deserialize)]
struct JoinParams {
    link: String,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    folder: Option<PathBuf>,
}

#[derive(Deserialize)]
struct RenameParams {
    id: String,
    name: String,
}

pub(super) fn call(state: &State, method: &str, raw: Value) -> Result<Value, RpcError> {
    let devices = state.devices().ok_or_else(|| {
        RpcError::new(codes::SYNC, "this Knode Service does not run sync").with_kind("sync")
    })?;
    match method {
        methods::DEVICES_HOST => to_value(devices.host()?),
        methods::DEVICES_HOST_START => {
            let p: StartParams = params(method, raw)?;
            to_value(devices.host_start(p.name.as_deref(), p.phrase.as_deref())?)
        }
        methods::DEVICES_HOST_CLEAR => to_value(devices.host_clear()?),
        methods::DEVICES_HOST_STOP => to_value(devices.host_stop()?),
        methods::DEVICES_CONNECT => {
            let p: ConnectParams = params(method, raw)?;
            to_value(devices.connect(&p.spaces, p.carrier.as_deref())?)
        }
        methods::DEVICES_CONNECTING => {
            let p: IdParams = params(method, raw)?;
            to_value(devices.connecting(&p.id)?)
        }
        methods::DEVICES_APPROVE => {
            let p: ApproveParams = params(method, raw)?;
            to_value(devices.approve(&p.id, p.number.as_deref())?)
        }
        methods::DEVICES_REFUSE => {
            let p: IdParams = params(method, raw)?;
            to_value(devices.refuse(&p.id)?)
        }
        methods::DEVICES_ACCEPT => {
            let p: IdParams = params(method, raw)?;
            to_value(devices.accept(&p.id)?)
        }
        methods::DEVICES_JOIN => {
            let p: JoinParams = params(method, raw)?;
            to_value(devices.join(&p.link, p.device_name.as_deref(), p.folder)?)
        }
        methods::DEVICES_LIST => to_value(devices.list()?),
        methods::DEVICES_REMOVE => {
            let p: IdParams = params(method, raw)?;
            to_value(devices.remove(&p.id)?)
        }
        methods::DEVICES_RENAME => {
            let p: RenameParams = params(method, raw)?;
            to_value(devices.rename(&p.id, &p.name)?)
        }
        _ => Err(RpcError::new(
            codes::METHOD_NOT_FOUND,
            format!("no method named {method:?}"),
        )),
    }
}

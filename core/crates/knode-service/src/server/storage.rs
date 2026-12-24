//! `storage.*`: how much room a space takes, what fills it, and its limits
//! ([`knode_ingest::storage`]). Blocking: called on a blocking thread, like [`super::call`].
//! People only. Sizes are computed here, on the device.

use std::path::PathBuf;

use knode_format::{NodeId, Provenance, Timestamp};
use knode_ingest::{keep, storage};
use serde::Deserialize;
use serde_json::Value;

use super::{State, lock_ignoring_poison, params, to_value};
use crate::protocol::{ChangeKind, RpcError, codes, methods};
use crate::spaces::SpaceEventKind;
use crate::team::StorageCheck;

/// The most largest files `storage.summary` lists.
const MAX_TOP: usize = 200;

#[derive(Debug, Deserialize)]
struct SummaryParams {
    space: PathBuf,
    /// How many of the largest files to list.
    #[serde(default)]
    top: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct CheckParams {
    space: PathBuf,
    /// The bytes about to be added.
    size: u64,
}

#[derive(Debug, Deserialize)]
struct ConfigureParams {
    space: PathBuf,
    /// The soft limit in bytes; `0` never warns.
    #[serde(default)]
    warn_at: Option<u64>,
    by: Provenance,
}

#[derive(Debug, Deserialize)]
struct SpaceParams {
    space: PathBuf,
}

#[derive(Debug, Deserialize)]
struct FilesParams {
    space: PathBuf,
    /// Only those this source, agent or person added.
    #[serde(default)]
    source: Option<String>,
}

#[derive(Debug, Deserialize)]
struct KeepParams {
    space: PathBuf,
    node: NodeId,
    /// The file's name in the node.
    name: String,
    /// The file the person chose about: another under that name by now is left alone.
    #[serde(default)]
    hash: Option<String>,
    keep: keep::Keep,
    /// The smaller copy, made by the app.
    #[serde(default)]
    copy: Option<PathBuf>,
    by: Provenance,
}

#[derive(Debug, Deserialize)]
struct RestoreParams {
    space: PathBuf,
    node: NodeId,
    name: String,
    /// Which one, when several files of that name were discarded.
    #[serde(default)]
    hash: Option<String>,
    by: Provenance,
}

#[derive(Debug, Deserialize)]
struct FreeParams {
    space: PathBuf,
    by: Provenance,
}

pub(super) fn call(state: &State, method: &str, raw: Value) -> Result<Value, RpcError> {
    match method {
        methods::STORAGE_SUMMARY => {
            let p: SummaryParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            // Files discarded too long ago to be put back go now, so the sizes are true.
            space.free_expired(Timestamp::now(), &Provenance::system())?;
            let top = p.top.unwrap_or(storage::DEFAULT_TOP).min(MAX_TOP);
            to_value(storage::summary(&space, top)?)
        }
        methods::STORAGE_CHECK => {
            let p: CheckParams = params(method, raw)?;
            let (check, id) = {
                let space = state.space(&p.space)?;
                let space = lock_ignoring_poison(&space);
                (storage::check(&space, p.size)?, space.manifest().id.clone())
            };
            let sync = state.sync();
            let cloud = sync.and_then(|sync| sync.known_storage(&p.space, &id));
            to_value(StorageCheck::new(check, p.size, cloud))
        }
        methods::STORAGE_CLOUD => {
            let p: SpaceParams = params(method, raw)?;
            to_value(match state.sync() {
                Some(sync) => sync.cloud_storage(&p.space)?,
                None => None,
            })
        }
        methods::STORAGE_CONFIGURE => {
            let p: ConfigureParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let before = storage::limits(&space)?;
            let after = storage::set_limits(&mut space, p.warn_at, &p.by)?;
            if after.warn_at != before.warn_at {
                state.notify_space(&space, SpaceEventKind::Settings, |e| {
                    e.key = Some(storage::WARN_AT_SETTING.to_string());
                });
            }
            to_value(after)
        }
        methods::STORAGE_FILES => {
            let p: FilesParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(keep::files(&space, p.source.as_deref())?)
        }
        methods::STORAGE_KEEP => {
            let p: KeepParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            let (hash, copy) = (p.hash.as_deref(), p.copy.as_deref());
            let freed = keep::keep(&mut space, &p.node, &p.name, hash, p.keep, copy, &p.by)?;
            state.notify(&space, p.node, ChangeKind::Update);
            to_value(freed)
        }
        methods::STORAGE_RESTORE => {
            let p: RestoreParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            keep::restore(&mut space, &p.node, &p.name, p.hash.as_deref(), &p.by)?;
            state.notify(&space, p.node, ChangeKind::Update);
            to_value(true)
        }
        methods::STORAGE_DISCARDED => {
            let p: FilesParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let space = lock_ignoring_poison(&space);
            to_value(keep::discarded(&space)?)
        }
        methods::STORAGE_FREE => {
            let p: FreeParams = params(method, raw)?;
            let space = state.space(&p.space)?;
            let mut space = lock_ignoring_poison(&space);
            to_value(keep::free(&mut space, &p.by)?)
        }
        _ => Err(RpcError::new(
            codes::METHOD_NOT_FOUND,
            format!("no method named {method:?}"),
        )),
    }
}

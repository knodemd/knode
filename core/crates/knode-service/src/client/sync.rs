//! [`Client`] methods for `sync.*`. People only.

use std::path::Path;

use serde_json::{Value, json};

use super::{Client, space_path};
use crate::Result;
use crate::protocol::methods;
use crate::sync::{CarriedSpace, Carrier, SyncSetUp, SyncStatus};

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
}

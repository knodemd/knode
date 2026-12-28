//! [`Client`] methods for `devices.*`. People only.

use std::path::Path;

use serde_json::json;

use super::{Client, space_path};
use crate::Result;
use crate::devices::{Connecting, DevicesHost, DevicesHostStarted, PersonDevices};
use crate::protocol::methods;

impl Client {
    /// Where the person's devices meet, or what is missing for this computer to be it.
    pub fn devices_host(&self) -> Result<DevicesHost> {
        self.request(methods::DEVICES_HOST, json!({}))
    }

    /// Has a server for the devices, running Knode Cloud here when there is none. `name` is what
    /// others see the person with. It may take a minute the first time: other requests on the same
    /// connection wait for it.
    pub fn devices_host_start(&self, name: Option<&str>) -> Result<DevicesHostStarted> {
        self.request(methods::DEVICES_HOST_START, json!({ "name": name }))
    }

    /// [`Self::devices_host_start`] for a person whose account is on the server of this computer
    /// already, which this device forgot: it says so with `devices_phrase_needed`.
    pub fn devices_host_start_with(&self, phrase: &str) -> Result<DevicesHostStarted> {
        self.request(methods::DEVICES_HOST_START, json!({ "phrase": phrase }))
    }

    /// Stops the Knode Cloud that Knode runs on this computer and deletes all it holds, for a
    /// person who lost its recovery phrase. Not while this device syncs through it. The notes of
    /// this device stay.
    pub fn devices_host_clear(&self) -> Result<DevicesHost> {
        self.request(methods::DEVICES_HOST_CLEAR, json!({}))
    }

    /// Stops the Knode Cloud of this computer and takes its address away. What it holds stays.
    pub fn devices_host_stop(&self) -> Result<DevicesHost> {
        self.request(methods::DEVICES_HOST_STOP, json!({}))
    }

    /// Makes a QR to connect a device, with the spaces that go to it. Its `link` is what the QR
    /// says.
    pub fn devices_connect(
        &self,
        spaces: &[impl AsRef<Path>],
        carrier: Option<&str>,
    ) -> Result<Connecting> {
        let spaces: Result<Vec<_>> = spaces.iter().map(|s| space_path(s.as_ref())).collect();
        self.request(
            methods::DEVICES_CONNECT,
            json!({ "spaces": spaces?, "carrier": carrier }),
        )
    }

    /// How connecting a device goes, from either side. Ask about once a second.
    pub fn devices_connecting(&self, id: &str) -> Result<Connecting> {
        self.request(methods::DEVICES_CONNECTING, json!({ "id": id }))
    }

    /// Lets the device that asks in, after the person said that `number` is what it shows.
    pub fn devices_approve(&self, id: &str, number: Option<&str>) -> Result<Connecting> {
        self.request(
            methods::DEVICES_APPROVE,
            json!({ "id": id, "number": number }),
        )
    }

    /// Says no, or closes the QR, or stops asking to come in.
    pub fn devices_refuse(&self, id: &str) -> Result<Connecting> {
        self.request(methods::DEVICES_REFUSE, json!({ "id": id }))
    }

    /// Asks to come in with the text of the QR of another device. The spaces chosen there come to
    /// `folder`, or to where new spaces go.
    pub fn devices_join(
        &self,
        link: &str,
        device_name: Option<&str>,
        folder: Option<&Path>,
    ) -> Result<Connecting> {
        self.request(
            methods::DEVICES_JOIN,
            json!({ "link": link, "device_name": device_name, "folder": folder }),
        )
    }

    /// Says yes on the device that joins, after the person saw whose notes come: `person` and
    /// `person_code`. Until then nothing changes here.
    pub fn devices_accept(&self, id: &str) -> Result<Connecting> {
        self.request(methods::DEVICES_ACCEPT, json!({ "id": id }))
    }

    /// The devices of the person, on all their servers.
    pub fn devices_list(&self) -> Result<PersonDevices> {
        self.request(methods::DEVICES_LIST, json!({}))
    }

    /// Signs a device out. What it has stays on it.
    pub fn devices_remove(&self, id: &str) -> Result<PersonDevices> {
        self.request(methods::DEVICES_REMOVE, json!({ "id": id }))
    }

    /// Gives a device another name.
    pub fn devices_rename(&self, id: &str, name: &str) -> Result<PersonDevices> {
        self.request(methods::DEVICES_RENAME, json!({ "id": id, "name": name }))
    }
}

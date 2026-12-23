//! Keeps a space the same on every device of its people, through a [`Transport`].
//!
//! What changes here is captured as an update, encrypted, signed and queued in the space itself,
//! so nothing is lost while there is no connection. What arrives is checked before anything else:
//! who signed it, whether they may write, and that it opens with the key of the space. Updates
//! are applied in order, each after the ones its author had seen; the rest wait.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::{Group, Op, Outgoing, Replica, Update, Waiting};
use knode_format::{NodeId, Space};
use serde_json::{Value, json};

use crate::LoroBodies;
use crate::keys::{Header, KeyError, Person, SpaceKey, SpaceKeys, account_id};
use crate::transport::{
    Member, RemoteSpace, Role, SealedSnapshot, SealedUpdate, Transport, TransportError,
};

/// How big an update may get, in bytes, before it is split.
const UPDATE_BYTES: usize = 1024 * 1024;
/// How much is sent at a time.
const PUSH_BYTES: usize = 4 * 1024 * 1024;
const PUSH_COUNT: usize = 200;
const PULL_COUNT: usize = 200;
/// A device makes a snapshot after this many updates it has not covered with one.
const SNAPSHOT_AFTER: u64 = 500;

const CURSOR: &str = "cursor";
const KEYS: &str = "keys";
const ROLE: &str = "role";
const MEMBERS: &str = "members";
const SNAPSHOT_AT: &str = "snapshot_at";
const RECHECK: &str = "recheck";

/// Why a space could not be synced.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// Reading or writing the space failed.
    #[error(transparent)]
    Format(#[from] knode_format::Error),
    /// The carrier said no, or cannot be reached.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// A key or a signature is wrong.
    #[error(transparent)]
    Key(#[from] KeyError),
    /// Sync is not set up for the space, or is set up in another way.
    #[error("{0}")]
    Setup(String),
}

impl SyncError {
    /// Whether trying again later may be enough.
    pub fn is_temporary(&self) -> bool {
        matches!(self, SyncError::Transport(TransportError::Unreachable(_)))
    }
}

type Result<T> = std::result::Result<T, SyncError>;

/// An update that was not applied, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The device it says it is from.
    pub device: String,
    /// Its number.
    pub seq: u64,
    /// Why.
    pub reason: String,
}

/// What a round of sync did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Updates sent.
    pub sent: u64,
    /// Updates of other devices applied.
    pub received: u64,
    /// Files sent.
    pub blobs_sent: u64,
    /// Files the carrier did not take, by hash, and why.
    pub files_refused: Vec<(String, String)>,
    /// Updates that wait for one that has not arrived.
    pub waiting: u64,
    /// Updates refused.
    pub refused: Vec<Refusal>,
    /// Whether the space holds changes of others now.
    pub changed: bool,
}

/// Syncs the spaces of one person on one device.
pub struct Engine {
    person: Person,
    device: String,
    bodies: LoroBodies,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("person", &self.person)
            .field("device", &self.device)
            .finish()
    }
}

/// An update that passed every check.
struct Checked {
    device: String,
    seq: u64,
    epoch: u32,
    signature: Vec<u8>,
    payload: Vec<u8>,
}

impl Engine {
    /// The engine of a person on the device with this id, a ULID made once per device.
    pub fn new(person: Person, device: &str) -> Result<Engine> {
        Ok(Engine {
            person,
            device: NodeId::parse(device)?.to_string(),
            bodies: LoroBodies::default(),
        })
    }

    /// The person.
    pub fn person(&self) -> &Person {
        &self.person
    }

    /// The name of a space of the carrier.
    pub fn name_of(&self, remote: &RemoteSpace) -> Result<String> {
        Ok(self
            .open_keys(remote)?
            .open_name(&remote.id, &remote.name_ct)?)
    }

    fn open_keys(&self, remote: &RemoteSpace) -> Result<SpaceKeys> {
        let mut keys = SpaceKeys::default();
        for (epoch, wrapped) in &remote.keys {
            keys.insert(*epoch, self.person.unwrap(wrapped)?);
        }
        Ok(keys)
    }

    /// Sets sync up for a space. When the carrier already has it, the content of both is merged;
    /// else it is added. The content travels with the next [`sync`](Self::sync).
    pub fn set_up(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        if space.sync_device()?.is_some() {
            return Err(SyncError::Setup(
                "sync is already set up for this space".into(),
            ));
        }
        let id = space.manifest().id.clone();
        let find = || -> Result<Option<RemoteSpace>> {
            Ok(transport.spaces()?.into_iter().find(|s| s.id == id))
        };
        let remote = match find()? {
            Some(remote) => remote,
            None => {
                let key = SpaceKey::generate();
                let wrapped = key.wrap(&self.person.box_key())?;
                let mut keys = SpaceKeys::default();
                keys.insert(1, key);
                let name = keys.seal_name(&id, &space.manifest().name)?;
                transport.create_space(&id, &name, &wrapped)?;
                // Read back: another device may have added it at the same moment.
                find()?.ok_or(TransportError::NotFound)?
            }
        };
        self.open_keys(&remote)?;
        space.enable_sync(&self.device)?;
        self.keep_keys(space, &remote)?;
        Ok(())
    }

    /// Keeps the sealed keys in the space, to work without asking the carrier. Only the person's
    /// secret, which is never there, opens them.
    fn keep_keys(&self, space: &mut Space, remote: &RemoteSpace) -> Result<()> {
        let keys: BTreeMap<String, String> = remote
            .keys
            .iter()
            .map(|(epoch, key)| (epoch.to_string(), BASE64.encode(key)))
            .collect();
        space.set_sync_value(KEYS, Some(&json!(keys).to_string()))?;
        space.set_sync_value(ROLE, Some(remote.role.as_str()))?;
        Ok(())
    }

    fn keys(&self, space: &Space) -> Result<SpaceKeys> {
        let kept: BTreeMap<String, String> = space
            .sync_value(KEYS)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or_else(|| SyncError::Setup("sync is not set up for this space".into()))?;
        let mut keys = SpaceKeys::default();
        for (epoch, wrapped) in kept {
            if let (Ok(epoch), Ok(wrapped)) = (epoch.parse(), BASE64.decode(wrapped)) {
                keys.insert(epoch, self.person.unwrap(&wrapped)?);
            }
        }
        Ok(keys)
    }

    /// Asks the carrier for the keys and the role again, as after someone left the space.
    pub fn refresh_keys(&self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        let id = space.manifest().id.clone();
        let remote = transport
            .spaces()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(TransportError::NotFound)?;
        self.keep_keys(space, &remote)
    }

    /// Queues what changed here, without sending it. [`sync`](Self::sync) does it too.
    pub fn capture(&mut self, space: &mut Space) -> Result<()> {
        // Until the first round, what others have is not known: both are merged then.
        if !space.has_local_changes()? {
            return Ok(());
        }
        let keys = self.keys(space)?;
        let id = space.manifest().id.clone();
        let (person, bodies) = (&self.person, &mut self.bodies);
        space.replicate(|replica| {
            if replica.is_base_pending() {
                return Ok(());
            }
            queue_changes(replica, &id, person, &keys, bodies)
        })
    }

    /// One round: takes what others sent, then sends what changed here, then the files.
    pub fn sync(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        match self.round(space, transport) {
            // A copy of this space is in use elsewhere under this device's id. Taking what it
            // sent gives this one a new id.
            Err(SyncError::Transport(TransportError::Conflict)) => self.round(space, transport),
            // The carrier lost updates it had, as a server put back from a backup.
            Err(SyncError::Transport(TransportError::Refused { code, .. }))
                if code == "seq_gap" =>
            {
                self.send_everything(space)?;
                self.round(space, transport)
            }
            done => done,
        }
    }

    /// Queues the whole state as the first updates of a new device id, so a carrier that lost
    /// updates has everything this device has again.
    fn send_everything(&mut self, space: &mut Space) -> Result<()> {
        let id = space.manifest().id.clone();
        let keys = self.keys(space)?;
        let (person, bodies) = (&self.person, &mut self.bodies);
        space.replicate(|replica| -> Result<()> {
            queue_changes(replica, &id, person, &keys, bodies)?;
            replica.take_outbox()?;
            let old = replica.device().to_owned();
            let written = replica.applied_of(&old)?;
            let state = replica.snapshot()?;
            replica.become_device(&ulid::Ulid::generate().to_string(), written)?;
            for part in split(state) {
                queue(replica, &id, person, &keys, &part)?;
            }
            Ok(())
        })
    }

    fn round(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<Report> {
        let id = space.manifest().id.clone();
        let mut keys = self.keys(space)?;
        let mut report = Report::default();
        if space.sync_value(CURSOR)?.is_none() {
            self.apply_snapshots(space, transport, &keys, &mut report)?;
        }
        let mut members = self.members(space)?;
        let mut cursor = space.sync_value(CURSOR)?.unwrap_or_default();
        let mut tried_snapshots = false;
        loop {
            let page = transport.pull(&id, &cursor, PULL_COUNT)?;
            if page.gap && page.updates.is_empty() && !tried_snapshots {
                tried_snapshots = true;
                self.apply_snapshots(space, transport, &keys, &mut report)?;
                cursor = space.sync_value(CURSOR)?.unwrap_or_default();
                continue;
            }
            let strange = |u: &SealedUpdate| {
                u.account != self.person.account_id() && !members.contains_key(&u.account)
            };
            if page.updates.iter().any(strange) {
                members = self.refresh_members(space, transport, &id)?;
            }
            if page
                .updates
                .iter()
                .any(|u| u.epoch > 0 && keys.get(u.epoch).is_none())
            {
                self.refresh_keys(space, transport)?;
                keys = self.keys(space)?;
            }
            let mut checked = Vec::new();
            for update in &page.updates {
                match self.check(&id, update, &keys, &members) {
                    Ok(payload) => checked.push(Checked {
                        device: update.device.clone(),
                        seq: update.seq,
                        epoch: update.epoch,
                        signature: update.signature.clone(),
                        payload,
                    }),
                    Err(reason) => report.refused.push(Refusal {
                        device: update.device.clone(),
                        seq: update.seq,
                        reason,
                    }),
                }
            }
            self.receive(space, &id, &keys, checked, &page.cursor, &mut report)?;
            let done = !page.more && (page.updates.is_empty() || page.cursor == cursor);
            cursor = page.cursor;
            if done || (!page.more && !page.gap) {
                break;
            }
        }
        if !report.refused.is_empty() {
            space.set_sync_value(RECHECK, Some("1"))?;
        }

        self.capture_all(space, &id, &keys)?;
        self.send(space, transport, &id, &mut report)?;
        self.send_blobs(space, transport, &id, &keys, &mut report)?;
        report.waiting = space.sync_waiting()?.1;
        if report.waiting == 0 && space.sync_value(RECHECK)?.is_none() {
            self.snapshot_if_due(space, transport, &id, &keys, &cursor)?;
        }
        Ok(report)
    }

    /// Asks for every update again: some may have been refused because they arrived broken.
    /// What is already applied is not applied twice.
    pub fn start_over(&self, space: &mut Space) -> Result<bool> {
        if space.sync_value(RECHECK)?.is_none() {
            return Ok(false);
        }
        space.set_sync_value(RECHECK, None)?;
        space.set_sync_value(CURSOR, Some(""))?;
        Ok(true)
    }

    /// Decides whether an update may be applied, and decrypts it.
    fn check(
        &self,
        space: &str,
        update: &SealedUpdate,
        keys: &SpaceKeys,
        members: &BTreeMap<String, Known>,
    ) -> std::result::Result<Vec<u8>, String> {
        let header = Header {
            space,
            device: &update.device,
            seq: update.seq,
            epoch: update.epoch,
        };
        if NodeId::parse(&update.device).is_err() || update.seq == 0 {
            return Err("it is not well formed".into());
        }
        let own = Known {
            sign_key: self.person.sign_key(),
            role: Role::Owner,
        };
        let author = if update.account == self.person.account_id() {
            &own
        } else {
            members
                .get(&update.account)
                .ok_or("it is from someone who is not in the space")?
        };
        if account_id(&author.sign_key) != update.account {
            return Err("the account and its key do not match".into());
        }
        header
            .verify(&author.sign_key, &update.ct, &update.signature)
            .map_err(|e| e.to_string())?;
        if author.role < Role::Editor {
            return Err("its author can only read this space".into());
        }
        let key = keys
            .get(update.epoch)
            .ok_or("the key it is locked with is not on this device")?;
        key.open_update(&header, &update.ct)
            .map_err(|e| e.to_string())
    }

    fn receive(
        &mut self,
        space: &mut Space,
        id: &str,
        keys: &SpaceKeys,
        updates: Vec<Checked>,
        cursor: &str,
        report: &mut Report,
    ) -> Result<()> {
        let (person, bodies) = (&self.person, &mut self.bodies);
        let mut received = 0;
        space.replicate(|replica| -> Result<()> {
            if !updates.is_empty() {
                go_on_as_new_device(replica, id, person, keys, &updates)?;
                if !replica.is_base_pending() {
                    queue_changes(replica, id, person, keys, bodies)?;
                }
                for update in updates {
                    if update.seq > replica.applied_of(&update.device)? {
                        replica.wait(&Waiting {
                            device: update.device,
                            seq: update.seq,
                            payload: update.payload,
                        })?;
                    }
                }
                received = drain(replica, bodies)?;
            }
            replica.set_value(CURSOR, Some(cursor))?;
            Ok(())
        })?;
        report.received += received;
        report.changed |= received > 0;
        Ok(())
    }

    fn capture_all(&mut self, space: &mut Space, id: &str, keys: &SpaceKeys) -> Result<()> {
        if !space.has_local_changes()? {
            return Ok(());
        }
        let (person, bodies) = (&self.person, &mut self.bodies);
        space.replicate(|replica| queue_changes(replica, id, person, keys, bodies))
    }

    fn send(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        report: &mut Report,
    ) -> Result<()> {
        loop {
            let mut size = 0;
            let batch: Vec<Outgoing> = space
                .sync_outbox(PUSH_COUNT)?
                .into_iter()
                .take_while(|u| {
                    let first = size == 0;
                    size += u.ct.len();
                    first || size <= PUSH_BYTES
                })
                .collect();
            let Some(last) = batch.last().map(|u| u.seq) else {
                return Ok(());
            };
            if space.sync_value(ROLE)?.as_deref() == Some(Role::Reader.as_str()) {
                return Err(TransportError::refused(
                    "read_only",
                    "you can only read this space: what you change here stays on this device",
                )
                .into());
            }
            let device = space.sync_device()?.unwrap_or_default();
            let updates: Vec<SealedUpdate> = batch
                .into_iter()
                .map(|u| SealedUpdate {
                    account: self.person.account_id(),
                    device: device.clone(),
                    seq: u.seq,
                    epoch: u.epoch,
                    ct: u.ct,
                    signature: u.signature,
                })
                .collect();
            transport.push(id, &updates)?;
            report.sent += updates.len() as u64;
            space.replicate(|replica| -> Result<()> { Ok(replica.sent(last)?) })?;
        }
    }

    fn send_blobs(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        keys: &SpaceKeys,
        report: &mut Report,
    ) -> Result<()> {
        for hash in space.blobs_to_send()? {
            let name = blob_name(keys, &hash)?;
            if !transport.has_blob(id, &name)? {
                // A file that was damaged here is not sent: another device may have it whole.
                let Ok(Some(bytes)) = space.read_blob(&hash) else {
                    continue;
                };
                match transport.put_blob(id, &name, &keys.seal_blob(id, &name, &bytes)?) {
                    Ok(()) => report.blobs_sent += 1,
                    // One file it does not take, such as a too big one, does not stop the rest.
                    Err(e @ TransportError::Refused { .. }) => {
                        report.files_refused.push((hash, e.to_string()));
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            space.blob_sent(&hash)?;
        }
        Ok(())
    }

    /// Brings the file of an attachment that is not on this device. Returns whether the carrier
    /// has it: the device that attached it may not have sent it yet.
    pub fn fetch_blob(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        hash: &str,
    ) -> Result<bool> {
        if space.blob_path(hash)?.is_some() {
            return Ok(true);
        }
        let id = space.manifest().id.clone();
        let keys = self.keys(space)?;
        let name = blob_name(&keys, hash)?;
        let Some(ct) = transport.get_blob(&id, &name)? else {
            return Ok(false);
        };
        space.fill_blob(hash, &keys.open_blob(&id, &name, &ct)?)?;
        space.blob_sent(hash)?;
        Ok(true)
    }

    fn members(&self, space: &Space) -> Result<BTreeMap<String, Known>> {
        let kept: Value = space
            .sync_value(MEMBERS)?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut out = BTreeMap::new();
        for (account, known) in kept.as_object().into_iter().flatten() {
            let key = BASE64
                .decode(known[0].as_str().unwrap_or_default())
                .ok()
                .and_then(|key| key.try_into().ok());
            let role = known[1].as_str().and_then(Role::parse);
            if let (Some(sign_key), Some(role)) = (key, role) {
                out.insert(account.clone(), Known { sign_key, role });
            }
        }
        Ok(out)
    }

    /// Asks the carrier who is in the space. Someone who left stays known as they were: what
    /// they wrote before is still theirs, and the carrier takes nothing more from them.
    fn refresh_members(
        &self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
    ) -> Result<BTreeMap<String, Known>> {
        let mut known = self.members(space)?;
        for Member {
            account,
            sign_key,
            role,
        } in transport.members(id)?
        {
            // The id is made from the key: a carrier cannot give someone another key.
            if account_id(&sign_key) == account {
                known.insert(account, Known { sign_key, role });
            }
        }
        let kept: Value = known
            .iter()
            .map(|(account, k)| {
                (
                    account.clone(),
                    json!([BASE64.encode(k.sign_key), k.role.as_str()]),
                )
            })
            .collect::<serde_json::Map<_, _>>()
            .into();
        space.set_sync_value(MEMBERS, Some(&kept.to_string()))?;
        Ok(known)
    }

    /// Merges the snapshots of the carrier, to start from them instead of from every update.
    fn apply_snapshots(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        keys: &SpaceKeys,
        report: &mut Report,
    ) -> Result<()> {
        let id = space.manifest().id.clone();
        let snapshots = transport.snapshots(&id)?;
        if snapshots.is_empty() {
            return Ok(());
        }
        let members = self.refresh_members(space, transport, &id)?;
        for snapshot in snapshots {
            let author = members
                .get(&snapshot.account)
                .filter(|m| m.role >= Role::Editor);
            let opened = author.and_then(|author| {
                keys.open_snapshot(&id, &author.sign_key, &snapshot.bytes)
                    .ok()
            });
            let Some(update) = opened.and_then(|bytes| Update::decode(&bytes).ok()) else {
                report.refused.push(Refusal {
                    device: String::new(),
                    seq: 0,
                    reason: "a snapshot is not one of this space".into(),
                });
                continue;
            };
            let (person, bodies) = (&self.person, &mut self.bodies);
            space.replicate(|replica| -> Result<()> {
                if !replica.is_base_pending() {
                    queue_changes(replica, &id, person, keys, bodies)?;
                }
                replica.apply(&update, bodies)?;
                drain(replica, bodies)?;
                let cursor = replica.value(CURSOR)?.unwrap_or_default();
                let cursor = transport.join_cursors(&cursor, &snapshot.cursor);
                replica.set_value(CURSOR, Some(&cursor))?;
                Ok(())
            })?;
            report.changed = true;
        }
        Ok(())
    }

    fn snapshot_if_due(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        keys: &SpaceKeys,
        cursor: &str,
    ) -> Result<()> {
        let last: u64 = space
            .sync_value(SNAPSHOT_AT)?
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let applied = |replica: &mut Replica<'_>| -> Result<u64> {
            Ok(replica.applied()?.iter().map(|(_, seq)| seq).sum())
        };
        let now = space.replicate(applied)?;
        if now < last + SNAPSHOT_AFTER {
            return Ok(());
        }
        self.snapshot(space, transport, id, keys, cursor)
    }

    /// Makes a snapshot now, so new devices start from it and the carrier can drop old updates.
    pub fn compact(&mut self, space: &mut Space, transport: &dyn Transport) -> Result<()> {
        // Takes what is new first: the snapshot must have everything its cursor covers.
        let report = self.sync(space, transport)?;
        if report.waiting > 0 || space.sync_value(RECHECK)?.is_some() {
            return Err(SyncError::Setup(
                "some updates have not arrived whole, so nothing can be cleared yet".into(),
            ));
        }
        let id = space.manifest().id.clone();
        let keys = self.keys(space)?;
        let cursor = space.sync_value(CURSOR)?.unwrap_or_default();
        let page = transport.pull(&id, &cursor, PULL_COUNT)?;
        // Only this device's own updates may be past the cursor: they are in the snapshot.
        let account = self.person.account_id();
        let device = space.sync_device()?;
        let only_ours = page
            .updates
            .iter()
            .all(|u| u.account == account && Some(&u.device) == device.as_ref());
        let cursor = if only_ours && !page.more && !page.gap {
            page.cursor
        } else {
            cursor
        };
        self.snapshot(space, transport, &id, &keys, &cursor)
    }

    fn snapshot(
        &mut self,
        space: &mut Space,
        transport: &dyn Transport,
        id: &str,
        keys: &SpaceKeys,
        cursor: &str,
    ) -> Result<()> {
        if cursor.is_empty() || space.sync_value(ROLE)?.as_deref() == Some("reader") {
            return Ok(());
        }
        let (update, device, applied) = space.replicate(|replica| -> Result<_> {
            let applied: u64 = replica.applied()?.iter().map(|(_, seq)| seq).sum();
            Ok((replica.snapshot()?, replica.device().to_owned(), applied))
        })?;
        let bytes = keys.seal_snapshot(id, &self.person, &update.encode()?)?;
        let (epoch, _) = keys.newest().ok_or(KeyError::Key)?;
        let sealed = SealedSnapshot {
            account: self.person.account_id(),
            cursor: cursor.to_owned(),
            bytes,
        };
        match transport.put_snapshot(id, &device, epoch, &sealed) {
            Ok(()) => {}
            // Another device was faster, or the server was put back from a backup: next time.
            Err(TransportError::Refused { code, .. })
                if ["older_snapshot", "wrong_cursor"].contains(&code.as_str()) => {}
            Err(e) => return Err(e.into()),
        }
        space.set_sync_value(SNAPSHOT_AT, Some(&applied.to_string()))?;
        Ok(())
    }
}

/// Someone in the space, as this device knows them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    sign_key: [u8; 32],
    role: Role,
}

fn blob_name(keys: &SpaceKeys, hash: &str) -> Result<String> {
    let content: Option<Vec<u8>> = (0..hash.len() / 2)
        .map(|i| u8::from_str_radix(hash.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    let content = content
        .and_then(|c| c.try_into().ok())
        .ok_or(KeyError::Key)?;
    Ok(keys.get(1).ok_or(KeyError::Locked)?.blob_id(&content))
}

/// Captures what changed here and queues it, sealed, in the same transaction.
fn queue_changes(
    replica: &mut Replica<'_>,
    space: &str,
    person: &Person,
    keys: &SpaceKeys,
    bodies: &mut LoroBodies,
) -> Result<()> {
    let update = replica.capture(bodies)?;
    if update.is_empty() {
        return Ok(());
    }
    for part in split(update) {
        queue(replica, space, person, keys, &part)?;
    }
    Ok(())
}

fn queue(
    replica: &mut Replica<'_>,
    space: &str,
    person: &Person,
    keys: &SpaceKeys,
    update: &Update,
) -> Result<()> {
    let (epoch, key) = keys.newest().ok_or(KeyError::Key)?;
    let seq = replica.next_seq()?;
    let device = replica.device().to_owned();
    let header = Header {
        space,
        device: &device,
        seq,
        epoch,
    };
    let ct = key.seal_update(&header, &update.encode()?);
    let signature = person.sign_update(&header, &ct).to_vec();
    replica.queue(&Outgoing {
        seq,
        epoch,
        ct,
        signature,
    })?;
    Ok(())
}

/// Cuts an update into ones of a size carriers take. A change that does not fit in one goes on
/// in the next, under the same name.
fn split(update: Update) -> Vec<Update> {
    let Update {
        devices,
        after,
        covers,
        groups,
    } = update;
    let mut out = Vec::new();
    let mut part: Vec<Group> = Vec::new();
    let mut size = 0;
    let mut close = |part: &mut Vec<Group>| {
        out.push(Update {
            devices: devices.clone(),
            after: after.clone(),
            covers: Vec::new(),
            groups: std::mem::take(part),
        });
    };
    let id = |op: &Op| match op {
        Op::Field { id, .. } | Op::Member { id, .. } => id.clone(),
        Op::Body { node, .. } => node.clone(),
    };
    for mut group in groups {
        while !group.ops.is_empty() {
            let mut taken = 0;
            let head = group.clone_head();
            size += Update::weight(&head);
            while let Some(op) = group.ops.get(taken) {
                // Whole nodes only, unless a single one is bigger than an update.
                let same = taken > 0 && id(&group.ops[taken - 1]) == id(op);
                if size >= UPDATE_BYTES && !same {
                    break;
                }
                size += Update::weight_of(op);
                taken += 1;
            }
            if taken > 0 {
                let rest = group.ops.split_off(taken);
                part.push(Group {
                    ops: std::mem::replace(&mut group.ops, rest),
                    ..head
                });
            }
            if size >= UPDATE_BYTES {
                close(&mut part);
                size = 0;
            }
        }
    }
    if !part.is_empty() {
        close(&mut part);
    }
    // It has the state of the others only once all of its parts are there.
    if let Some(last) = out.last_mut() {
        last.covers = covers;
    }
    out
}

/// Applies the waiting updates whose turn has come. Returns how many.
fn drain(replica: &mut Replica<'_>, bodies: &mut LoroBodies) -> Result<u64> {
    let mut count = 0;
    loop {
        let mut moved = false;
        for waiting in replica.waiting()? {
            let applied = replica.applied_of(&waiting.device)?;
            if waiting.seq > applied + 1 {
                continue;
            }
            if waiting.seq == applied + 1 {
                // One this version cannot read waits for the next version of Knode.
                let Ok(update) = Update::decode(&waiting.payload) else {
                    continue;
                };
                let mut ready = true;
                for (device, seq) in &update.after {
                    if let Some(device) = update.devices.get(*device as usize) {
                        ready &= replica.applied_of(device)? >= *seq;
                    }
                }
                if !ready {
                    continue;
                }
                replica.apply(&update, bodies)?;
                count += 1;
            }
            replica.set_applied(&waiting.device, waiting.seq.max(applied))?;
            moved = true;
        }
        if !moved {
            return Ok(count);
        }
    }
}

/// A space put back from an old copy finds updates of this device it does not remember. Going on
/// with the same numbers would clash with them, so it goes on under a new device id, and takes
/// what the old one wrote like anyone else's.
fn go_on_as_new_device(
    replica: &mut Replica<'_>,
    space: &str,
    person: &Person,
    keys: &SpaceKeys,
    updates: &[Checked],
) -> Result<()> {
    let device = replica.device().to_owned();
    let mine: Vec<&Checked> = updates.iter().filter(|u| u.device == device).collect();
    if mine.is_empty() {
        return Ok(());
    }
    let queued = replica.take_outbox()?;
    let known = replica.applied_of(&device)? - queued.len() as u64;
    let strange = mine.iter().any(|update| {
        update.seq > known
            && !queued.iter().any(|q| {
                q.seq == update.seq && q.epoch == update.epoch && q.signature == update.signature
            })
    });
    if !strange {
        // They may be ours that arrived although the answer did not: those are sent.
        let arrived = mine.iter().map(|u| u.seq).max().unwrap_or(0);
        for update in queued.iter().filter(|q| q.seq > arrived) {
            replica.queue(update)?;
        }
        return Ok(());
    }
    replica.become_device(&ulid::Ulid::generate().to_string(), known)?;
    for old in queued {
        let header = Header {
            space,
            device: &device,
            seq: old.seq,
            epoch: old.epoch,
        };
        let key = keys.get(old.epoch).ok_or(KeyError::Locked)?;
        let mut update = Update::decode(&key.open_update(&header, &old.ct)?)?;
        let index = update.index(&device);
        update.after.retain(|(d, _)| *d != index);
        if known > 0 {
            update.after.push((index, known));
        }
        queue(replica, space, person, keys, &update)?;
    }
    Ok(())
}

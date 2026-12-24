//! Sync without Knode Service, for iOS and for carriers only an app can reach, such as iCloud:
//! the app gives a [`SyncCarrier`] and calls [`KnodeSync::sync`] when something changed here or
//! there. The keys, the encryption, the log of who is in a space and the merge are all on this
//! side: a carrier only moves bytes.
//!
//! Every call blocks while the carrier works. Call them away from the main thread.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use knode_format as format;
use knode_sync::keys::Person;
use knode_sync::{
    Engine, EpochKeys, FolderTransport, RemoteSpace, SealedSnapshot, SealedUpdate, SyncError,
    Transport, TransportError, TransportResult,
};

use crate::{KnodeError, KnodeSpace};

/// Why a carrier could not do something.
#[derive(Debug, Clone, thiserror::Error, uniffi::Error)]
pub enum SyncCarrierError {
    /// It cannot be reached now, such as with no network. Trying again later is enough.
    #[error("{message}")]
    Unreachable {
        /// Why, for a person.
        message: String,
    },
    /// Another update with this device and number, and other bytes, is already there.
    #[error("another update with the same number is already there")]
    Conflict,
    /// The log of the space does not have as many entries as the caller thinks.
    #[error("the log has other entries")]
    LogConflict,
    /// It has no such space.
    #[error("the space is not there")]
    NotFound,
    /// It said no: trying the same again does not help.
    #[error("{message}")]
    Refused {
        /// A short code. `space_exists` when a space is added twice.
        code: String,
        /// Why, for a person.
        message: String,
    },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for SyncCarrierError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        SyncCarrierError::Unreachable { message: e.reason }
    }
}

impl From<SyncCarrierError> for TransportError {
    fn from(e: SyncCarrierError) -> Self {
        match e {
            SyncCarrierError::Unreachable { message } => TransportError::Unreachable(message),
            SyncCarrierError::Conflict => TransportError::Conflict,
            SyncCarrierError::LogConflict => TransportError::LogConflict,
            SyncCarrierError::NotFound => TransportError::NotFound,
            SyncCarrierError::Refused { code, message } => {
                TransportError::Refused { code, message }
            }
        }
    }
}

/// The key of a space sealed to an account.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncSealedKey {
    /// The account.
    pub account: String,
    /// The epoch of the key.
    pub epoch: u32,
    /// The sealed key.
    pub bytes: Vec<u8>,
}

/// A space, as the carrier keeps it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierSpace {
    /// Its id.
    pub id: String,
    /// Its encrypted name.
    pub name: Vec<u8>,
    /// Its keys, sealed to this account. Several of one epoch are fine.
    pub keys: Vec<SyncSealedKey>,
}

/// An encrypted and signed update.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierUpdate {
    /// The account that signed it.
    pub account: String,
    /// The device that made it.
    pub device: String,
    /// Its number on that device, from 1.
    pub seq: u64,
    /// The epoch of the key it is locked with.
    pub epoch: u32,
    /// The encrypted content.
    pub bytes: Vec<u8>,
    /// The signature.
    pub signature: Vec<u8>,
}

/// Some updates, and where to go on.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierPage {
    /// The updates. Those of one device must come in order.
    pub updates: Vec<SyncCarrierUpdate>,
    /// Where the next page starts, in any form the carrier likes.
    pub cursor: String,
    /// Whether there are more now.
    pub more: bool,
    /// Whether updates after the cursor asked for were already dropped: a snapshot has them.
    pub gap: bool,
}

/// An encrypted and signed snapshot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncCarrierSnapshot {
    /// The account that signed it.
    pub account: String,
    /// A cursor of a page: updates up to it may be dropped.
    pub cursor: String,
    /// The bytes.
    pub bytes: Vec<u8>,
}

/// What takes encrypted updates and files from one device to another. Implemented by the app.
/// Nothing it says is believed without a signature, and nothing it holds can be read by it.
#[uniffi::export(with_foreign)]
pub trait SyncCarrier: Send + Sync {
    /// What it is, for a person.
    fn describe(&self) -> String;
    /// The spaces of the person.
    fn spaces(&self) -> Result<Vec<SyncCarrierSpace>, SyncCarrierError>;
    /// Adds a space with the first entry of its log, in one step and only if it is not there:
    /// else `Refused` with the code `space_exists`.
    fn create_space(
        &self,
        id: String,
        name: Vec<u8>,
        key: Vec<u8>,
        entry: Vec<u8>,
    ) -> Result<(), SyncCarrierError>;
    /// The entries of the log of a space after the first `after`, in order.
    fn log(&self, space: String, after: u64) -> Result<Vec<Vec<u8>>, SyncCarrierError>;
    /// Adds entries to a log that has exactly `after` of them, and keeps the keys. One record per
    /// entry, made only if it is not there: else `LogConflict`.
    fn append_log(
        &self,
        space: String,
        after: u64,
        entries: Vec<Vec<u8>>,
        keys: Vec<SyncSealedKey>,
    ) -> Result<(), SyncCarrierError>;
    /// Keeps updates of one device. One that is there with the same bytes is fine.
    fn push(&self, space: String, updates: Vec<SyncCarrierUpdate>) -> Result<(), SyncCarrierError>;
    /// The updates after a cursor; the empty one is the start.
    fn pull(
        &self,
        space: String,
        cursor: String,
        limit: u32,
    ) -> Result<SyncCarrierPage, SyncCarrierError>;
    /// A cursor that covers what both cover, or either of them.
    fn join_cursors(&self, one: String, other: String) -> String;
    /// Whether it has a file.
    fn has_file(&self, space: String, id: String) -> Result<bool, SyncCarrierError>;
    /// Keeps an encrypted file.
    fn put_file(&self, space: String, id: String, bytes: Vec<u8>) -> Result<(), SyncCarrierError>;
    /// An encrypted file, or `None`.
    fn get_file(&self, space: String, id: String) -> Result<Option<Vec<u8>>, SyncCarrierError>;
    /// Keeps the snapshot of a device in place of its last one.
    fn put_snapshot(
        &self,
        space: String,
        device: String,
        snapshot: SyncCarrierSnapshot,
    ) -> Result<(), SyncCarrierError>;
    /// The snapshots there are.
    fn snapshots(&self, space: String) -> Result<Vec<SyncCarrierSnapshot>, SyncCarrierError>;
}

/// The app's carrier, as the engine wants it.
struct Foreign(Arc<dyn SyncCarrier>);

impl Transport for Foreign {
    fn describe(&self) -> String {
        self.0.describe()
    }

    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        let spaces = self.0.spaces()?.into_iter().map(|s| RemoteSpace {
            id: s.id,
            name_ct: s.name,
            keys: s.keys.into_iter().map(|k| (k.epoch, k.bytes)).collect(),
        });
        Ok(spaces.collect())
    }

    fn create_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        let (name, key) = (name_ct.to_vec(), wrapped_key.to_vec());
        Ok(self.0.create_space(id.into(), name, key, entry.to_vec())?)
    }

    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        Ok(self.0.log(space.into(), after)?)
    }

    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: Option<&EpochKeys>,
    ) -> TransportResult<()> {
        let sealed = keys.into_iter().flat_map(|k| {
            k.keys.iter().map(|(account, bytes)| SyncSealedKey {
                account: account.clone(),
                epoch: k.epoch,
                bytes: bytes.clone(),
            })
        });
        let sealed = sealed.collect();
        Ok(self
            .0
            .append_log(space.into(), after, entries.to_vec(), sealed)?)
    }

    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        let updates = updates.iter().map(|u| SyncCarrierUpdate {
            account: u.account.clone(),
            device: u.device.clone(),
            seq: u.seq,
            epoch: u.epoch,
            bytes: u.ct.clone(),
            signature: u.signature.clone(),
        });
        Ok(self.0.push(space.into(), updates.collect())?)
    }

    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<knode_sync::Page> {
        let limit = u32::try_from(limit).unwrap_or(u32::MAX);
        let page = self.0.pull(space.into(), cursor.into(), limit)?;
        let updates = page.updates.into_iter().map(|u| SealedUpdate {
            account: u.account,
            device: u.device,
            seq: u.seq,
            epoch: u.epoch,
            ct: u.bytes,
            signature: u.signature,
        });
        Ok(knode_sync::Page {
            updates: updates.collect(),
            cursor: page.cursor,
            more: page.more,
            gap: page.gap,
            ..knode_sync::Page::default()
        })
    }

    fn join_cursors(&self, one: &str, other: &str) -> String {
        self.0.join_cursors(one.into(), other.into())
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        Ok(self.0.has_file(space.into(), id.into())?)
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        Ok(self.0.put_file(space.into(), id.into(), bytes.to_vec())?)
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        Ok(self.0.get_file(space.into(), id.into())?)
    }

    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        _: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let snapshot = SyncCarrierSnapshot {
            account: snapshot.account.clone(),
            cursor: snapshot.cursor.clone(),
            bytes: snapshot.bytes.clone(),
        };
        Ok(self.0.put_snapshot(space.into(), device.into(), snapshot)?)
    }

    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        let snapshots = self.0.snapshots(space.into())?;
        let snapshots = snapshots.into_iter().map(|s| SealedSnapshot {
            account: s.account,
            cursor: s.cursor,
            bytes: s.bytes,
        });
        Ok(snapshots.collect())
    }

    /// The app hears of changes by its own means, such as a notification of iCloud.
    fn listen(&self, _: Duration) -> TransportResult<bool> {
        Ok(false)
    }
}

/// A space of the person that the carrier has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CarriedSpace {
    /// Its id.
    pub id: String,
    /// Its name when it was added.
    pub name: String,
    /// What the person may do in it: `owner`, `admin`, `editor` or `reader`.
    pub role: String,
}

/// What one round did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncReport {
    /// Updates sent.
    pub sent: u64,
    /// Updates of others applied.
    pub received: u64,
    /// Files sent.
    pub files_sent: u64,
    /// Updates that arrived and wait for an earlier one.
    pub waiting: u64,
    /// Updates others made that have not arrived, or were refused. The space is up to date only
    /// when nothing waits, is missing or was refused.
    pub missing: u64,
    /// Attached files that are not on this device yet.
    pub missing_files: u64,
    /// Whether the content of the space changed here.
    pub changed: bool,
    /// Why some updates were not applied or some files not sent, for a person.
    pub refused: Vec<String>,
}

fn sync_error(e: SyncError) -> KnodeError {
    match e {
        SyncError::Format(e) => e.into(),
        e if e.is_temporary() => KnodeError::SyncOffline {
            message: e.to_string(),
        },
        e => KnodeError::Sync {
            message: e.to_string(),
        },
    }
}

/// A new recovery phrase: 24 words that stand for the person's secret. The app shows it once and
/// keeps it in the Keychain, never in a file.
#[uniffi::export]
pub fn new_recovery_phrase() -> String {
    Person::generate().phrase().to_string()
}

/// Keeps spaces the same on every device of a person through a carrier.
#[derive(uniffi::Object)]
pub struct KnodeSync {
    engine: Mutex<Engine>,
    carrier: Box<dyn Transport>,
}

impl KnodeSync {
    fn with(
        phrase: &str,
        notes: String,
        carrier: impl FnOnce(&Person) -> Box<dyn Transport>,
    ) -> Result<Arc<Self>, KnodeError> {
        let person = Person::from_phrase(phrase).map_err(|e| sync_error(e.into()))?;
        let carrier = carrier(&person);
        let engine = Engine::new(person).noting_in(notes);
        Ok(Arc::new(KnodeSync {
            engine: Mutex::new(engine),
            carrier,
        }))
    }

    fn engine(&self) -> std::sync::MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Another connection to a space: the app's stays free while the carrier works.
fn aside(space: &KnodeSpace) -> Result<format::Space, KnodeError> {
    let path = space.lock().path().to_path_buf();
    Ok(format::Space::open(path)?)
}

#[uniffi::export]
impl KnodeSync {
    /// Sync through the app's carrier, as the person of a recovery phrase. `notes` is a folder of
    /// this device, outside every space and every backup, that tells a space from its copies:
    /// always the same one, such as one in the app's support files.
    #[uniffi::constructor]
    pub fn new(
        phrase: String,
        notes: String,
        carrier: Arc<dyn SyncCarrier>,
    ) -> Result<Arc<Self>, KnodeError> {
        Self::with(&phrase, notes, |_| Box::new(Foreign(carrier)))
    }

    /// Sync through a folder every device reaches. `notes` is as in [`new`](Self::new).
    #[uniffi::constructor]
    pub fn through_folder(
        phrase: String,
        notes: String,
        folder: String,
    ) -> Result<Arc<Self>, KnodeError> {
        Self::with(&phrase, notes, |person| {
            Box::new(FolderTransport::new(folder, person))
        })
    }

    /// The id of the person's account.
    pub fn account(&self) -> String {
        self.engine().person().account_id()
    }

    /// The spaces of the person that the carrier has. One whose log or keys cannot be believed
    /// is an error.
    pub fn spaces(&self) -> Result<Vec<CarriedSpace>, KnodeError> {
        let engine = self.engine();
        let spaces = self.carrier.spaces().map_err(|e| sync_error(e.into()))?;
        spaces
            .iter()
            .map(|remote| {
                let space = engine.look(remote, &*self.carrier).map_err(sync_error)?;
                Ok(CarriedSpace {
                    id: space.id,
                    name: space.name,
                    role: space.role.as_str().into(),
                })
            })
            .collect()
    }

    /// Starts syncing a space. When the carrier has it already, both are merged. The content
    /// travels with the next [`sync`](Self::sync).
    pub fn add(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        let mut space = aside(space)?;
        self.engine()
            .set_up(&mut space, &*self.carrier)
            .map_err(sync_error)
    }

    /// Makes a space at `path` for one the carrier has, and starts syncing it.
    pub fn bring(&self, id: String, path: String) -> Result<Arc<KnodeSpace>, KnodeError> {
        let found = self.spaces()?.into_iter().find(|s| s.id == id);
        let found = found.ok_or(KnodeError::NotFound { id })?;
        let space = format::Space::create_with_id(&path, &found.name, &found.id)?;
        let space = Arc::new(KnodeSpace {
            space: Mutex::new(space),
        });
        if let Err(e) = self.add(&space) {
            let _ = std::fs::remove_dir_all(Path::new(&path));
            return Err(e);
        }
        Ok(space)
    }

    /// Whether a space syncs on this device.
    pub fn is_on(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        Ok(space.lock().sync_device()?.is_some())
    }

    /// Stops syncing a space here. Its content stays, here and on the carrier.
    pub fn remove(&self, space: &KnodeSpace) -> Result<(), KnodeError> {
        let _engine = self.engine();
        Ok(space.lock().disable_sync()?)
    }

    /// Whether something changed here since the last round.
    pub fn has_changes(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        Ok(space.lock().has_local_changes()?)
    }

    /// One round: takes what others sent, then sends what changed here and the files.
    pub fn sync(&self, space: &KnodeSpace) -> Result<SyncReport, KnodeError> {
        let mut other = aside(space)?;
        let done = self.engine().sync(&mut other, &*self.carrier);
        let name = format::Space::open(other.path())?.manifest().name.clone();
        let mut shown = space.lock();
        if shown.manifest().name != name {
            shown.rename(&name)?;
        }
        drop(shown);
        let report = done.map_err(sync_error)?;
        let mut refused: Vec<String> = report.refused.into_iter().map(|r| r.reason).collect();
        refused.extend(report.files_refused.into_iter().map(|(_, reason)| reason));
        Ok(SyncReport {
            sent: report.sent,
            received: report.received,
            files_sent: report.blobs_sent,
            waiting: report.waiting,
            missing: report.missing,
            missing_files: other.missing_blobs()?.len() as u64,
            changed: report.changed,
            refused,
        })
    }

    /// Asks again, in the next round, for updates that were refused: some may have arrived
    /// broken. Returns whether there were any.
    pub fn try_refused_again(&self, space: &KnodeSpace) -> Result<bool, KnodeError> {
        let mut space = aside(space)?;
        self.engine()
            .start_over(&mut space, &*self.carrier)
            .map_err(sync_error)
    }

    /// The hashes of the attached files that are not on this device yet.
    pub fn missing_files(&self, space: &KnodeSpace) -> Result<Vec<String>, KnodeError> {
        Ok(space.lock().missing_blobs()?)
    }

    /// Brings an attached file to this device. Returns whether the carrier has it.
    pub fn fetch_file(&self, space: &KnodeSpace, hash: String) -> Result<bool, KnodeError> {
        let mut space = aside(space)?;
        self.engine()
            .fetch_blob(&mut space, &*self.carrier, &hash)
            .map_err(sync_error)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{ActorKind, Provenance};

    /// What an app would write: everything in memory.
    #[derive(Default)]
    struct Memory(Mutex<Kept>);

    #[derive(Default)]
    struct Kept {
        spaces: BTreeMap<String, SyncCarrierSpace>,
        logs: BTreeMap<String, Vec<Vec<u8>>>,
        updates: BTreeMap<String, Vec<SyncCarrierUpdate>>,
        files: BTreeMap<String, Vec<u8>>,
        offline: bool,
    }

    impl Memory {
        fn kept(&self) -> Result<std::sync::MutexGuard<'_, Kept>, SyncCarrierError> {
            let kept = self.0.lock().unwrap();
            if kept.offline {
                return Err(SyncCarrierError::Unreachable {
                    message: "no network".into(),
                });
            }
            Ok(kept)
        }
    }

    impl SyncCarrier for Memory {
        fn describe(&self) -> String {
            "memory".into()
        }
        fn spaces(&self) -> Result<Vec<SyncCarrierSpace>, SyncCarrierError> {
            Ok(self.kept()?.spaces.values().cloned().collect())
        }
        fn create_space(
            &self,
            id: String,
            name: Vec<u8>,
            key: Vec<u8>,
            entry: Vec<u8>,
        ) -> Result<(), SyncCarrierError> {
            let mut kept = self.kept()?;
            let keys = vec![SyncSealedKey {
                account: String::new(),
                epoch: 1,
                bytes: key,
            }];
            kept.logs.insert(id.clone(), vec![entry]);
            kept.spaces
                .insert(id.clone(), SyncCarrierSpace { id, name, keys });
            Ok(())
        }
        fn log(&self, space: String, after: u64) -> Result<Vec<Vec<u8>>, SyncCarrierError> {
            let kept = self.kept()?;
            let log = kept.logs.get(&space).ok_or(SyncCarrierError::NotFound)?;
            Ok(log.iter().skip(after as usize).cloned().collect())
        }
        fn append_log(
            &self,
            _: String,
            _: u64,
            _: Vec<Vec<u8>>,
            _: Vec<SyncSealedKey>,
        ) -> Result<(), SyncCarrierError> {
            Err(SyncCarrierError::LogConflict)
        }
        fn push(
            &self,
            space: String,
            updates: Vec<SyncCarrierUpdate>,
        ) -> Result<(), SyncCarrierError> {
            self.kept()?
                .updates
                .entry(space)
                .or_default()
                .extend(updates);
            Ok(())
        }
        fn pull(
            &self,
            space: String,
            cursor: String,
            limit: u32,
        ) -> Result<SyncCarrierPage, SyncCarrierError> {
            let kept = self.kept()?;
            let all = kept.updates.get(&space).cloned().unwrap_or_default();
            let from = cursor.parse().unwrap_or(0);
            let updates: Vec<_> = all.into_iter().skip(from).take(limit as usize).collect();
            Ok(SyncCarrierPage {
                cursor: (from + updates.len()).to_string(),
                more: updates.len() == limit as usize,
                gap: false,
                updates,
            })
        }
        fn join_cursors(&self, _: String, other: String) -> String {
            other
        }
        fn has_file(&self, _: String, id: String) -> Result<bool, SyncCarrierError> {
            Ok(self.kept()?.files.contains_key(&id))
        }
        fn put_file(&self, _: String, id: String, bytes: Vec<u8>) -> Result<(), SyncCarrierError> {
            self.kept()?.files.insert(id, bytes);
            Ok(())
        }
        fn get_file(&self, _: String, id: String) -> Result<Option<Vec<u8>>, SyncCarrierError> {
            Ok(self.kept()?.files.get(&id).cloned())
        }
        fn put_snapshot(
            &self,
            _: String,
            _: String,
            _: SyncCarrierSnapshot,
        ) -> Result<(), SyncCarrierError> {
            Ok(())
        }
        fn snapshots(&self, _: String) -> Result<Vec<SyncCarrierSnapshot>, SyncCarrierError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn two_apps_sync_through_a_carrier_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        let carrier = Arc::new(Memory::default());
        let phrase = new_recovery_phrase();
        let open =
            |notes: &str| KnodeSync::new(phrase.clone(), path(notes), carrier.clone()).unwrap();
        let (mac, phone) = (open("mac notes"), open("phone notes"));
        assert_eq!(mac.account(), phone.account());
        let ada = Provenance {
            kind: ActorKind::Person,
            actor: "Ada".into(),
            session: None,
            source: None,
        };

        let here = KnodeSpace::create(path("mac.knode"), "Garden".into()).unwrap();
        let note = here
            .create_node("Plan".into(), "Plums".into(), ada.clone())
            .unwrap();
        assert!(!mac.is_on(&here).unwrap());
        mac.add(&here).unwrap();
        mac.sync(&here).unwrap();

        let carried = phone.spaces().unwrap();
        assert_eq!(
            (carried[0].name.as_str(), carried[0].role.as_str()),
            ("Garden", "owner")
        );
        let there = phone
            .bring(carried[0].id.clone(), path("phone.knode"))
            .unwrap();
        assert!(phone.sync(&there).unwrap().changed);
        assert_eq!(
            there.get_node(note.id.clone()).unwrap().unwrap().body,
            "Plums"
        );

        carrier.0.lock().unwrap().offline = true;
        there.rename("Orchard".into()).unwrap();
        there
            .create_node("Pears".into(), "January".into(), ada)
            .unwrap();
        assert!(phone.has_changes(&there).unwrap());
        assert!(matches!(
            phone.sync(&there),
            Err(KnodeError::SyncOffline { .. })
        ));
        carrier.0.lock().unwrap().offline = false;
        phone.sync(&there).unwrap();
        assert_eq!(mac.sync(&here).unwrap().refused, Vec::<String>::new());
        assert_eq!(here.recent(10).unwrap().len(), 2);
        assert_eq!(here.info().unwrap().name, "Orchard");

        phone.remove(&there).unwrap();
        assert!(!phone.is_on(&there).unwrap());
        assert_eq!(there.recent(10).unwrap().len(), 2);
    }
}

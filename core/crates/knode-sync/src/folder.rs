//! A shared folder as carrier: an external disk, a NAS, a folder another program keeps in sync.
//! For one person's own devices. Whoever can see the folder sees sizes and times, not content.
//!
//! ```text
//! spaces/<space id>/space.json            who it belongs to, its encrypted name and sealed key
//! spaces/<space id>/updates/<device>/     one file per update, named by its number
//! spaces/<space id>/snapshots/<device>    everything up to a point, by the device that made it
//! spaces/<space id>/blobs/<ab>/<id>       encrypted files
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde_json::{Value, json};

use crate::keys::Person;
use crate::transport::{
    Member, Page, RemoteSpace, Role, SealedSnapshot, SealedUpdate, Transport, TransportError,
    TransportResult,
};

/// How long update files stay after a snapshot covers them, so a device that was away for a few
/// days still gets every version and not only the last one.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Sync through a folder.
pub struct FolderTransport {
    root: PathBuf,
    account: String,
    sign_key: [u8; 32],
    keep: Duration,
    seen: AtomicU64,
}

fn unreachable(e: io::Error) -> TransportError {
    TransportError::Unreachable(e.to_string())
}

fn read(path: &Path) -> TransportResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreachable(e)),
    }
}

/// Writes a whole file or none of it.
fn write(path: &Path, bytes: &[u8]) -> TransportResult<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(unreachable)?;
    let temporary = folder.join(format!(".{}.tmp", ulid::Ulid::generate()));
    let written = fs::File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map_err(unreachable)
}

fn names(folder: &Path) -> TransportResult<Vec<String>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unreachable(e)),
    };
    let mut out: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    out.sort();
    Ok(out)
}

type Cursor = BTreeMap<String, u64>;

fn parse_cursor(text: &str) -> Cursor {
    text.split(',')
        .filter_map(|part| {
            let (device, seq) = part.split_once(':')?;
            Some((device.to_owned(), seq.parse().ok()?))
        })
        .collect()
}

fn write_cursor(cursor: &Cursor) -> String {
    let parts: Vec<String> = cursor.iter().map(|(d, s)| format!("{d}:{s}")).collect();
    parts.join(",")
}

/// An id is part of a path: only letters and digits.
fn part(id: &str) -> TransportResult<&str> {
    if !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(id)
    } else {
        Err(TransportError::NotFound)
    }
}

impl FolderTransport {
    /// Sync through the folder at `root`, which must exist, as this person.
    pub fn new(root: impl Into<PathBuf>, person: &Person) -> Self {
        FolderTransport {
            root: root.into(),
            account: person.account_id(),
            sign_key: person.sign_key(),
            keep: KEEP,
            seen: AtomicU64::new(0),
        }
    }

    /// Removes updates as soon as a snapshot has been covering them this long.
    pub fn keeping(mut self, keep: Duration) -> Self {
        self.keep = keep;
        self
    }

    /// The folder is never made: at the path of a disk that is not plugged in, a new one would
    /// look like an empty carrier.
    fn present(&self) -> TransportResult<()> {
        if self.root.is_dir() {
            return Ok(());
        }
        Err(TransportError::Unreachable(format!(
            "the folder {} is not there",
            self.root.display()
        )))
    }

    fn space(&self, id: &str) -> TransportResult<PathBuf> {
        self.present()?;
        Ok(self.root.join("spaces").join(part(id)?))
    }

    fn info(&self, id: &str) -> TransportResult<Option<Value>> {
        let Some(bytes) = read(&self.space(id)?.join("space.json"))? else {
            return Ok(None);
        };
        Ok(serde_json::from_slice(&bytes).ok())
    }

    fn update_file(&self, space: &str, device: &str, seq: u64) -> TransportResult<PathBuf> {
        Ok(self
            .space(space)?
            .join("updates")
            .join(part(device)?)
            .join(format!("{seq:020}")))
    }

    fn numbers(&self, space: &str, device: &str) -> TransportResult<Vec<u64>> {
        let folder = self.space(space)?.join("updates").join(part(device)?);
        Ok(names(&folder)?
            .iter()
            .filter_map(|n| n.parse().ok())
            .collect())
    }

    /// Something that changes when a file arrives anywhere in the folder.
    fn mark(&self) -> u64 {
        let mut mark = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |text: &str| {
            for byte in text.bytes() {
                mark = (mark ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
        };
        let spaces = self.root.join("spaces");
        for space in names(&spaces).unwrap_or_default() {
            mix(&space);
            let updates = spaces.join(&space).join("updates");
            for device in names(&updates).unwrap_or_default() {
                mix(&device);
                let last = names(&updates.join(&device)).unwrap_or_default();
                mix(&format!("{}{:?}", last.len(), last.last()));
            }
        }
        mark
    }
}

impl Transport for FolderTransport {
    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    fn spaces(&self) -> TransportResult<Vec<RemoteSpace>> {
        self.present()?;
        let mut out = Vec::new();
        for id in names(&self.root.join("spaces"))? {
            let Some(info) = self.info(&id)? else {
                continue;
            };
            let bytes = |key: &str| BASE64.decode(info[key].as_str().unwrap_or_default()).ok();
            if info["account"].as_str() != Some(&self.account) {
                continue;
            }
            if let (Some(name_ct), Some(key)) = (bytes("name"), bytes("key")) {
                out.push(RemoteSpace {
                    id,
                    name_ct,
                    role: Role::Owner,
                    keys: vec![(1, key)],
                });
            }
        }
        Ok(out)
    }

    fn create_space(&self, id: &str, name_ct: &[u8], wrapped_key: &[u8]) -> TransportResult<()> {
        let file = self.space(id)?.join("space.json");
        if file.exists() {
            return Err(TransportError::refused(
                "space_exists",
                "the space is already in this folder",
            ));
        }
        let info = json!({
            "version": 1,
            "account": self.account,
            "name": BASE64.encode(name_ct),
            "key": BASE64.encode(wrapped_key),
        });
        write(&file, info.to_string().as_bytes())
    }

    fn members(&self, _space: &str) -> TransportResult<Vec<Member>> {
        Ok(vec![Member {
            account: self.account.clone(),
            sign_key: self.sign_key,
            role: Role::Owner,
        }])
    }

    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        if self.info(space)?.is_none() {
            return Err(TransportError::NotFound);
        }
        for update in updates {
            let file = self.update_file(space, &update.device, update.seq)?;
            let mut bytes = update.account.as_bytes().to_vec();
            bytes.push(b'\n');
            bytes.extend_from_slice(&update.epoch.to_be_bytes());
            bytes.extend_from_slice(&update.signature);
            bytes.extend_from_slice(&update.ct);
            match read(&file)? {
                Some(there) if there == bytes => {}
                Some(_) => return Err(TransportError::Conflict),
                None => write(&file, &bytes)?,
            }
        }
        Ok(())
    }

    fn pull(&self, space: &str, cursor: &str, limit: usize) -> TransportResult<Page> {
        if self.info(space)?.is_none() {
            return Err(TransportError::NotFound);
        }
        let mut at = parse_cursor(cursor);
        let mut page = Page::default();
        for device in names(&self.space(space)?.join("updates"))? {
            // Copies another program made of a folder, such as `name 2`, are not devices.
            if part(&device).is_err() {
                continue;
            }
            let after = at.get(&device).copied().unwrap_or(0);
            let mut next = after + 1;
            for seq in self.numbers(space, &device)? {
                if seq < next {
                    continue;
                }
                if seq > next {
                    page.gap = true;
                    break;
                }
                if page.updates.len() >= limit {
                    page.more = true;
                    break;
                }
                let Some(bytes) = read(&self.update_file(space, &device, seq)?)? else {
                    break;
                };
                // A file that is not one of ours counts as an update nobody signed.
                let mut update = SealedUpdate {
                    account: String::new(),
                    device: device.clone(),
                    seq,
                    epoch: 0,
                    ct: Vec::new(),
                    signature: Vec::new(),
                };
                if let Some(line) = bytes.iter().position(|b| *b == b'\n')
                    && let Some((epoch, rest)) = bytes[line + 1..].split_first_chunk::<4>()
                    && let Some((signature, ct)) = rest.split_at_checked(64)
                {
                    update.account = String::from_utf8_lossy(&bytes[..line]).into_owned();
                    update.epoch = u32::from_be_bytes(*epoch);
                    update.signature = signature.to_vec();
                    update.ct = ct.to_vec();
                }
                page.updates.push(update);
                next += 1;
            }
            if next > after + 1 {
                at.insert(device, next - 1);
            }
        }
        page.cursor = write_cursor(&at);
        Ok(page)
    }

    fn join_cursors(&self, one: &str, other: &str) -> String {
        let mut out = parse_cursor(one);
        for (device, seq) in parse_cursor(other) {
            let at = out.entry(device).or_default();
            *at = seq.max(*at);
        }
        write_cursor(&out)
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        Ok(self.blob_file(space, id)?.is_file())
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        write(&self.blob_file(space, id)?, bytes)
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        read(&self.blob_file(space, id)?)
    }

    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        _epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let file = self.space(space)?.join("snapshots").join(part(device)?);
        let mut bytes = format!("{}\n{}\n", snapshot.account, snapshot.cursor).into_bytes();
        bytes.extend_from_slice(&snapshot.bytes);
        write(&file, &bytes)?;
        for (device, covered) in parse_cursor(&snapshot.cursor) {
            for seq in self.numbers(space, &device)? {
                let file = self.update_file(space, &device, seq)?;
                let old = fs::metadata(&file)
                    .and_then(|m| m.modified())
                    .is_ok_and(|at| {
                        SystemTime::now()
                            .duration_since(at)
                            .is_ok_and(|age| age >= self.keep)
                    });
                if seq > covered || !old {
                    // The ones that stay are always the last ones, with no hole among them.
                    break;
                }
                fs::remove_file(&file).map_err(unreachable)?;
            }
        }
        Ok(())
    }

    fn snapshots(&self, space: &str) -> TransportResult<Vec<SealedSnapshot>> {
        let folder = self.space(space)?.join("snapshots");
        let mut out = Vec::new();
        for name in names(&folder)? {
            let Some(bytes) = read(&folder.join(name))? else {
                continue;
            };
            let mut parts = bytes.splitn(3, |b| *b == b'\n');
            if let (Some(account), Some(cursor), Some(rest)) =
                (parts.next(), parts.next(), parts.next())
            {
                out.push(SealedSnapshot {
                    account: String::from_utf8_lossy(account).into_owned(),
                    cursor: String::from_utf8_lossy(cursor).into_owned(),
                    bytes: rest.to_vec(),
                });
            }
        }
        Ok(out)
    }

    fn listen(&self, at_most: Duration) -> TransportResult<bool> {
        let start = Instant::now();
        loop {
            let mark = self.mark();
            if self.seen.swap(mark, Ordering::Relaxed) != mark {
                return Ok(true);
            }
            let left = at_most.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(left.min(LOOK_EVERY));
        }
    }
}

impl FolderTransport {
    fn blob_file(&self, space: &str, id: &str) -> TransportResult<PathBuf> {
        let id = part(id)?;
        Ok(self
            .space(space)?
            .join("blobs")
            .join(id.get(..2).unwrap_or(id))
            .join(id))
    }
}

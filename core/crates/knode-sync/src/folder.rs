//! A shared folder as carrier: an external disk, a NAS, a folder another program keeps in sync.
//! For one person's own devices. Whoever can see the folder sees sizes and times, not content.
//!
//! ```text
//! spaces/<space id>/space.json            who it belongs to, its encrypted name, its sealed key and
//!                                         the first entry of its log
//! spaces/<space id>/log/<n>               the other entries, one file each, never written again
//! spaces/<space id>/cut/<n>-<mark>        an entry taken out of the log: it is of a branch that lost
//! spaces/<space id>/keys/<epoch>-<id>     the sealed keys of later epochs
//! spaces/<space id>/updates/<device>/     one file per update, <number>-<start of its SHA-256>
//! spaces/<space id>/snapshots/<device>    everything up to a point, by the device that made it
//! spaces/<space id>/blobs/<ab>/<id>       encrypted files
//! spaces/<space id>/blobs/<ab>/<id>.away  the file is not here, and the other program has it
//! spaces/<space id>/blobs/<ab>/<id>.want  someone here asks for a file that is away
//! ```
//!
//! Another program may bring the files late, in any order, half written, or rename one of two with
//! the same name. The hash in the name of an update tells a whole one, by whatever name, and
//! keeps two different ones apart.
//!
//! So that a big file is not on a device twice for good, a program that mirrors the folder
//! somewhere else, such as the Knode apps with iCloud, may take one out once it has it: it writes
//! the empty `.away` first and removes the file after. Reading a file that is away writes the empty
//! `.want` and answers that it is not here yet. The program puts the file back whole, and reading
//! it removes `.want`: from then on it may leave again. Without such a program there are no marks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::keys::Person;
use crate::transport::{
    Page, RemoteSpace, SealedKey, SealedSnapshot, SealedUpdate, Transport, TransportError,
    TransportResult,
};

/// How long a snapshot of another device may take to arrive whole.
const ARRIVING: Duration = Duration::from_secs(24 * 60 * 60);
/// How long update files stay after a snapshot covers them, so a device that was away for a few
/// days still gets every version and not only the last one.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The endings of the marks beside a file that is away: see the head of this module.
const AWAY: &str = "away";
/// Written by a program that mirrors the folder: another content when it starts again in a place that
/// may be empty.
const MIRROR: &str = ".mirror";
const WANT: &str = "want";
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// No update is smaller: its account and a line feed, the epoch, the signature and a nonce.
const LEAST: u64 = 26 + 1 + 4 + 64 + 24;
/// How much is read at a time, unless a single update is bigger.
const PAGE_BYTES: usize = 16 * 1024 * 1024;

/// Sync through a folder.
pub struct FolderTransport {
    root: PathBuf,
    account: String,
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

/// Writes a whole file that nobody wrote before. Returns whether it did.
fn write_new(path: &Path, bytes: &[u8]) -> TransportResult<bool> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let temporary = folder.join(format!(".{}.new", ulid::Ulid::generate()));
    write(&temporary, bytes)?;
    let done = match fs::hard_link(&temporary, path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            // A disk without links, such as exFAT: still made by one device only.
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .and_then(|mut file| {
                    let whole = file.write_all(bytes).and_then(|()| file.sync_all());
                    // Half a file would stay for good: nobody writes it again.
                    whole.inspect_err(|_| {
                        let _ = fs::remove_file(path);
                    })
                })
        }
        done => done,
    };
    let _ = fs::remove_file(&temporary);
    match done {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(unreachable(e)),
    }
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

/// The device a folder of updates is of. Another program may have made a second one, such as
/// `<device> 2` or `<device> (conflicted copy)`, with some of its files.
fn device_of(folder: &str) -> Option<&str> {
    let (device, rest) = folder.split_at_checked(26)?;
    let copy = rest.is_empty() || rest.starts_with([' ', '(', '-', '_']);
    (copy && part(device).is_ok()).then_some(device)
}

fn mark_of(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether a file was written after a moment. Some disks only keep even seconds.
fn is_newer(path: &Path, than: Option<SystemTime>) -> bool {
    let than = than.and_then(|at| at.checked_sub(Duration::from_secs(2)));
    let written = fs::metadata(path).and_then(|found| found.modified()).ok();
    than.zip(written).is_none_or(|(than, at)| at >= than)
}

/// The file of a snapshot: a line for the account, one for the cursor and one for the mark of all
/// the rest, and the bytes.
fn write_snapshot(snapshot: &SealedSnapshot) -> Vec<u8> {
    let mut head = format!("{}\n{}\n", snapshot.account, snapshot.cursor).into_bytes();
    let mark = mark_of(&[&head[..], &snapshot.bytes].concat());
    head.extend_from_slice(format!("{mark}\n").as_bytes());
    head.extend_from_slice(&snapshot.bytes);
    head
}

fn read_snapshot(file: &[u8]) -> Option<SealedSnapshot> {
    let mut parts = file.splitn(4, |b| *b == b'\n');
    let text = |part: &[u8]| String::from_utf8_lossy(part).into_owned();
    let (account, cursor) = (text(parts.next()?), text(parts.next()?));
    let _mark = parts.next()?;
    Some(SealedSnapshot {
        account,
        cursor,
        bytes: parts.next()?.to_vec(),
    })
}

/// Whether the file of a snapshot is all as it was written.
fn is_whole_snapshot(file: &[u8]) -> bool {
    read_snapshot(file).is_some_and(|snapshot| write_snapshot(&snapshot) == file)
}

/// What an update has, from the first of its files that has arrived whole.
fn whole_of(mark: &str, paths: &[PathBuf]) -> TransportResult<Option<Vec<u8>>> {
    for path in paths {
        let bytes = read(path)?.filter(|bytes| mark_of(bytes) == mark);
        if bytes.is_some() {
            return Ok(bytes);
        }
    }
    Ok(None)
}

/// Whether a file of this device is as it wrote it. Its content is read when it was written after
/// `checked`, or without one. A damaged one is removed.
fn is_whole(path: &Path, mark: &str, checked: Option<SystemTime>) -> TransportResult<bool> {
    let found = match fs::metadata(path) {
        Ok(found) => found,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(unreachable(e)),
    };
    // Some disks only keep even seconds.
    let since = checked.and_then(|at| at.checked_sub(Duration::from_secs(2)));
    let old = since.is_some_and(|since| found.modified().is_ok_and(|at| at < since));
    if old && found.len() >= LEAST {
        return Ok(true);
    }
    let Some(bytes) = read(path)? else {
        return Ok(false);
    };
    if mark_of(&bytes) == mark {
        return Ok(true);
    }
    fs::remove_file(path).map_err(unreachable)?;
    Ok(false)
}

/// The update in a file. One that is not ours counts as an update nobody signed.
fn unpack(device: &str, seq: u64, bytes: &[u8]) -> SealedUpdate {
    let mut update = SealedUpdate {
        account: String::new(),
        device: device.to_owned(),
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
    update
}

/// The number and the hash in the name of a file of an update, whatever follows them.
fn update_of(name: &str) -> Option<(u64, &str)> {
    let (seq, rest) = name.split_at_checked(20)?;
    let mark = rest.strip_prefix('-')?.get(..16)?;
    let hex = mark.bytes().all(|b| b.is_ascii_hexdigit());
    hex.then_some((seq.parse().ok()?, mark))
}

/// The files of the updates of a device, by number and hash.
type Files = BTreeMap<u64, BTreeMap<String, Vec<PathBuf>>>;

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

    fn log_file(&self, space: &str, n: u64) -> TransportResult<PathBuf> {
        Ok(self.space(space)?.join("log").join(format!("{n:020}")))
    }

    fn cut_file(&self, space: &str, n: u64, entry: &[u8]) -> TransportResult<PathBuf> {
        let name = format!("{n:020}-{}", mark_of(entry));
        Ok(self.space(space)?.join("cut").join(name))
    }

    fn updates(&self, space: &str) -> TransportResult<BTreeMap<String, Files>> {
        let root = self.space(space)?.join("updates");
        let mut out: BTreeMap<String, Files> = BTreeMap::new();
        for folder in names(&root)? {
            let Some(device) = device_of(&folder) else {
                continue;
            };
            let files = out.entry(device.to_owned()).or_default();
            for name in names(&root.join(&folder))? {
                if let Some((seq, mark)) = update_of(&name) {
                    let same = files.entry(seq).or_default();
                    let path = root.join(&folder).join(&name);
                    same.entry(mark.to_owned()).or_default().push(path);
                }
            }
        }
        Ok(out)
    }

    /// The snapshots with what each says it covers, which is not to be believed.
    fn snapshot_files(&self, space: &str) -> TransportResult<Vec<(PathBuf, Cursor)>> {
        let folder = self.space(space)?.join("snapshots");
        let mut out = Vec::new();
        for name in names(&folder)? {
            let path = folder.join(name);
            let read = || -> io::Result<Cursor> {
                let mut lines = io::BufReader::new(fs::File::open(&path)?).split(b'\n');
                lines.next().transpose()?;
                let cursor = lines.next().transpose()?.unwrap_or_default();
                Ok(parse_cursor(&String::from_utf8_lossy(&cursor)))
            };
            match read() {
                Ok(cursor) => out.push((path, cursor)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(unreachable(e)),
            }
        }
        Ok(out)
    }

    /// Removes the snapshots that are not as they were written: what they say they cover is nowhere.
    /// One of another device may still be arriving, for a day.
    fn drop_damaged_snapshots(
        &self,
        space: &str,
        device: &str,
        checked: Option<SystemTime>,
    ) -> TransportResult<()> {
        let folder = self.space(space)?.join("snapshots");
        for name in names(&folder)? {
            let path = folder.join(&name);
            if name != device && is_newer(&path, SystemTime::now().checked_sub(ARRIVING)) {
                continue;
            }
            if checked.is_some() && !is_newer(&path, checked) {
                continue;
            }
            let Some(bytes) = read(&path)? else { continue };
            if !is_whole_snapshot(&bytes) {
                fs::remove_file(&path).map_err(unreachable)?;
            }
        }
        Ok(())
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
            let log = names(&spaces.join(&space).join("log")).unwrap_or_default();
            mix(&log.len().to_string());
            let updates = spaces.join(&space).join("updates");
            for device in names(&updates).unwrap_or_default() {
                mix(&device);
                let last = names(&updates.join(&device)).unwrap_or_default();
                mix(&format!("{}{:?}", last.len(), last.last()));
            }
            for snapshot in names(&spaces.join(&space).join("snapshots")).unwrap_or_default() {
                mix(&snapshot);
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
                let mut keys = vec![(1, key)];
                let folder = self.space(&id)?.join("keys");
                for name in names(&folder)? {
                    let epoch = name.split('-').next().and_then(|e| e.parse().ok());
                    if let (Some(epoch), Some(key)) = (epoch, read(&folder.join(&name))?) {
                        keys.push((epoch, key));
                    }
                }
                out.push(RemoteSpace {
                    id,
                    name_ct,
                    keys,
                    waiting: false,
                });
            }
        }
        Ok(out)
    }

    fn create_space(
        &self,
        id: &str,
        name_ct: &[u8],
        wrapped_key: &[u8],
        entry: &[u8],
    ) -> TransportResult<()> {
        let info = json!({
            "version": 1,
            "account": self.account,
            "name": BASE64.encode(name_ct),
            "key": BASE64.encode(wrapped_key),
            "entry": BASE64.encode(entry),
        });
        // One file, made once: the key and the entry that names it never come from two devices.
        let file = self.space(id)?.join("space.json");
        if write_new(&file, info.to_string().as_bytes())? {
            Ok(())
        } else {
            Err(TransportError::refused(
                "space_exists",
                "the space is already in this folder",
            ))
        }
    }

    fn log(&self, space: &str, after: u64) -> TransportResult<Vec<Vec<u8>>> {
        let info = self.info(space)?.ok_or(TransportError::NotFound)?;
        let first = BASE64
            .decode(info["entry"].as_str().unwrap_or_default())
            .unwrap_or_default();
        let mut out = vec![first];
        while let Some(entry) = read(&self.log_file(space, out.len() as u64 + 1)?)? {
            out.push(entry);
        }
        Ok(out.split_off(out.len().min(usize::try_from(after).unwrap_or(usize::MAX))))
    }

    fn append_log(
        &self,
        space: &str,
        after: u64,
        entries: &[Vec<u8>],
        keys: &[SealedKey],
    ) -> TransportResult<()> {
        let there = self.log(space, 0)?;
        if there.len() as u64 != after {
            return Err(TransportError::LogConflict);
        }
        // The key goes first: an epoch nobody has the key of would stop every device.
        for sealed in keys.iter().filter(|k| k.account == self.account) {
            // Two devices may try the same epoch: the log says whose key is the good one.
            let name = format!("{}-{}", sealed.epoch, ulid::Ulid::generate());
            write(&self.space(space)?.join("keys").join(name), &sealed.key)?;
        }
        for (n, entry) in (after + 1..).zip(entries) {
            if !write_new(&self.log_file(space, n)?, entry)? {
                return Err(TransportError::LogConflict);
            }
            // One that was taken out and is given back is not to be taken out of anywhere.
            match fs::remove_file(self.cut_file(space, n, entry)?) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(unreachable(e)),
                _ => {}
            }
        }
        // The program that fills the folder may have put other entries under these meanwhile.
        if !self.log(space, 0)?.starts_with(&there) {
            // These follow what is no longer there. From the end, so there is never a hole.
            for (n, entry) in (after + 1..).zip(entries).collect::<Vec<_>>().iter().rev() {
                self.cut_log(space, *n, entry)?;
            }
            return Err(TransportError::LogConflict);
        }
        Ok(())
    }

    fn lacks(
        &self,
        space: &str,
        device: &str,
        sent: u64,
        checked: Option<SystemTime>,
    ) -> TransportResult<u64> {
        if sent == 0 {
            return Ok(0);
        }
        let mut there = self.updates(space)?.remove(device).unwrap_or_default();
        for marks in there.values_mut() {
            for (mark, paths) in marks.iter_mut() {
                let mut whole = Vec::new();
                for path in std::mem::take(paths) {
                    if is_whole(&path, mark, checked)? {
                        whole.push(path);
                    }
                }
                *paths = whole;
            }
            marks.retain(|_, paths| !paths.is_empty());
        }
        there.retain(|_, marks| !marks.is_empty());
        let of_those = there.range(..=sent).count() as u64;
        if of_those == sent {
            return Ok(0);
        }
        self.drop_damaged_snapshots(space, device, checked)?;
        let covers = self.snapshot_files(space)?;
        let covers = covers.iter().filter_map(|(_, covers)| covers.get(device));
        let covered = covers.max().copied().unwrap_or(0).min(sent);
        let past = there.range(..=sent).filter(|(n, _)| **n > covered);
        Ok(sent - covered - past.count() as u64)
    }

    fn cut_log(&self, space: &str, n: u64, entry: &[u8]) -> TransportResult<()> {
        let file = self.log_file(space, n)?;
        if read(&file)?.as_deref() != Some(entry) {
            return Ok(());
        }
        let aside = self.cut_file(space, n, entry)?;
        fs::create_dir_all(aside.parent().unwrap_or(&aside)).map_err(unreachable)?;
        fs::rename(&file, &aside).map_err(unreachable)?;
        // The program that fills the folder may have put another one there at that moment.
        if let Some(other) = read(&aside)?.filter(|bytes| bytes != entry) {
            write_new(&file, &other)?;
            write(&aside, entry)?;
        }
        Ok(())
    }

    fn push(&self, space: &str, updates: &[SealedUpdate]) -> TransportResult<()> {
        if self.info(space)?.is_none() {
            return Err(TransportError::NotFound);
        }
        let there = self.updates(space)?;
        for update in updates {
            let mut bytes = update.account.as_bytes().to_vec();
            bytes.push(b'\n');
            bytes.extend_from_slice(&update.epoch.to_be_bytes());
            bytes.extend_from_slice(&update.signature);
            bytes.extend_from_slice(&update.ct);
            let mark = mark_of(&bytes);
            let same = there.get(&update.device).and_then(|d| d.get(&update.seq));
            if same.is_some_and(|marks| marks.keys().any(|m| *m != mark)) {
                return Err(TransportError::Conflict);
            }
            let folder = self.space(space)?.join("updates");
            let name = format!("{:020}-{mark}", update.seq);
            let file = folder.join(part(&update.device)?).join(name);
            if !write_new(&file, &bytes)? && read(&file)?.as_ref() != Some(&bytes) {
                // What is there by this name is not whole.
                write(&file, &bytes)?;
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
        let mut size = 0;
        let mut heads = Cursor::new();
        for (device, files) in self.updates(space)? {
            if let Some(last) = files.keys().next_back() {
                heads.insert(device.clone(), *last);
            }
            if files.values().any(|marks| marks.len() > 1) {
                page.forked.push(device.clone());
                for (seq, marks) in &files {
                    for (mark, paths) in marks {
                        if let Some(bytes) = whole_of(mark, paths)? {
                            page.variants.push(unpack(&device, *seq, &bytes));
                        }
                    }
                }
            }
            let after = at.get(&device).copied().unwrap_or(0);
            let mut next = after + 1;
            for (seq, marks) in files.range(next..) {
                if page.updates.len() >= limit || size >= PAGE_BYTES {
                    page.more = true;
                    break;
                }
                let mut whole = None;
                if *seq == next {
                    for (mark, paths) in marks {
                        whole = whole.or(whole_of(mark, paths)?);
                    }
                }
                // Missing, or not all of it has arrived.
                let Some(bytes) = whole else {
                    page.gap = true;
                    break;
                };
                size += bytes.len();
                page.updates.push(unpack(&device, *seq, &bytes));
                next += 1;
            }
            if next > after + 1 {
                at.insert(device, next - 1);
            }
        }
        // Updates may be gone with nothing after them: only the snapshots tell.
        for (_, covers) in self.snapshot_files(space)? {
            for (device, seq) in covers {
                page.gap |= !page.more && at.get(&device).copied().unwrap_or(0) < seq;
                let head = heads.entry(device).or_default();
                *head = seq.max(*head);
            }
        }
        if page.more {
            page.variants.clear();
        }
        page.heads = heads.into_iter().collect();
        page.cursor = write_cursor(&at);
        Ok(page)
    }

    fn last_of_each(&self, space: &str) -> TransportResult<Option<Vec<(String, u64)>>> {
        let last = |(device, files): (String, Files)| Some((device, *files.keys().next_back()?));
        Ok(Some(
            self.updates(space)?.into_iter().filter_map(last).collect(),
        ))
    }

    fn cursor_of(&self, applied: &[(String, u64)]) -> Option<String> {
        Some(write_cursor(&applied.iter().cloned().collect()))
    }

    fn join_cursors(&self, one: &str, other: &str) -> String {
        let mut out = parse_cursor(one);
        for (device, seq) in parse_cursor(other) {
            let at = out.entry(device).or_default();
            *at = seq.max(*at);
        }
        write_cursor(&out)
    }

    fn files_in(&self) -> TransportResult<Option<String>> {
        let mark = read(&self.root.join(MIRROR))?;
        // Other lines are for the program that fills the folder.
        let first = |m: &[u8]| m.split(|b| *b == b'\n').next().map(<[u8]>::to_vec);
        let first = mark.and_then(|m| first(&m));
        Ok(first.map(|m| String::from_utf8_lossy(&m).into_owned()))
    }

    fn has_blob(&self, space: &str, id: &str) -> TransportResult<bool> {
        let file = self.blob_file(space, id)?;
        Ok(file.is_file() || file.with_extension(AWAY).is_file())
    }

    fn put_blob(&self, space: &str, id: &str, bytes: &[u8]) -> TransportResult<()> {
        write(&self.blob_file(space, id)?, bytes)
    }

    fn get_blob(&self, space: &str, id: &str) -> TransportResult<Option<Vec<u8>>> {
        let file = self.blob_file(space, id)?;
        let want = file.with_extension(WANT);
        let bytes = read(&file)?;
        if bytes.is_some() {
            let _ = fs::remove_file(want);
        } else if file.with_extension(AWAY).is_file() && !want.exists() {
            write(&want, b"")?;
        }
        Ok(bytes)
    }

    fn put_snapshot(
        &self,
        space: &str,
        device: &str,
        _epoch: u32,
        snapshot: &SealedSnapshot,
    ) -> TransportResult<()> {
        let file = self.space(space)?.join("snapshots").join(part(device)?);
        let bytes = write_snapshot(snapshot);
        write(&file, &bytes)?;
        if read(&file)?.as_ref() != Some(&bytes) {
            return Ok(());
        }
        let covers = parse_cursor(&snapshot.cursor);
        for (path, older) in self.snapshot_files(space)? {
            let covered = |(d, seq): (&String, &u64)| covers.get(d).is_some_and(|c| c >= seq);
            if path != file && !older.is_empty() && older.iter().all(covered) {
                fs::remove_file(&path).map_err(unreachable)?;
            }
        }
        for (device, files) in self.updates(space)? {
            // Two copies wrote as this device: the files stay until both have seen it.
            if files.values().any(|marks| marks.len() > 1) {
                continue;
            }
            let covered = covers.get(&device).copied().unwrap_or(0);
            // The last one stays, to tell whoever was away that there is something.
            let all_but_last = files.len().saturating_sub(1);
            for (seq, marks) in files.iter().take(all_but_last) {
                let paths: BTreeSet<&PathBuf> = marks.values().flatten().collect();
                let old = |file: &&PathBuf| {
                    fs::metadata(file)
                        .and_then(|m| m.modified())
                        .is_ok_and(|at| {
                            SystemTime::now()
                                .duration_since(at)
                                .is_ok_and(|age| age >= self.keep)
                        })
                };
                if *seq > covered || !paths.iter().all(old) {
                    // The ones that stay are always the last ones, with no hole among them.
                    break;
                }
                for path in paths {
                    fs::remove_file(path).map_err(unreachable)?;
                }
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
            out.extend(read_snapshot(&bytes));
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

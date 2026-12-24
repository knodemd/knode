//! What another member may put in a document: only changes to the text of a note.
//!
//! Loro reads what others send, and a member with a changed program sends any bytes, with a right
//! checksum. So nothing of others reaches Loro before it is looked at here. A note is one text,
//! while Loro also has maps, lists, trees, styles and kinds it does not know yet, where damaged
//! bytes have made it panic ([#1445](https://github.com/loro-dev/loro/issues/1445),
//! [#1446](https://github.com/loro-dev/loro/issues/1446)): an update with any of them is not one
//! Knode made. Neither is one that says it has many more operations than its bytes can hold.
//!
//! A snapshot has the text besides the operations that make it, and the two may not agree. Only
//! its operations are taken, as an update, and each device makes the text again.
//!
//! What gets through runs under [`guarded`]: a panic nobody foresaw is an error like any other. And
//! [`crate::trying`] is for what ends the program anyway.

use std::io::Read as _;
use std::ops::Deref;
use std::panic::{AssertUnwindSafe, catch_unwind};

use loro::{ImportStatus, LoroDoc, LoroError};
use serde_columnar::columnar;
use xxhash_rust::xxh32::xxh32;

use crate::BODY;

type Read<T> = Result<T, LoroError>;

const MAGIC: &[u8] = b"loro";
/// The magic bytes, 12 unused ones, the checksum and the kind.
const HEAD: usize = 22;
const SNAPSHOT: [u8; 2] = [0, 3];
const UPDATES: [u8; 2] = [0, 4];
const SEED: u32 = u32::from_le_bytes(*b"LORO");
/// A text, as the kind of a container.
const TEXT: u8 = 2;
/// Text that is written, and text that is taken out, as kinds of operations.
const INSERT: u8 = 5;
const DELETE: u8 = 9;
/// How many operations a member may make in a document.
const MOST_COUNT: usize = i32::MAX as usize;
/// How many operations an update may have besides one for each two of its bytes: many alike take
/// almost none.
const MOST_ALIKE: usize = 500_000;
/// How many bytes a snapshot may have once it is not compressed.
const MOST_BYTES: usize = 64 * 1024 * 1024;

fn refuse(why: &str) -> LoroError {
    LoroError::DecodeError(format!("not changes to the text of a note: {why}").into())
}

/// Reads bytes in order.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, len: usize) -> Read<&'a [u8]> {
        let (taken, rest) = self
            .0
            .split_at_checked(len)
            .ok_or_else(|| refuse("it is cut short"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Read<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Read<usize> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]).into())
    }

    fn u32(&mut self) -> Read<usize> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
    }

    /// A number in LEB128, of 32 bits at most.
    fn number(&mut self) -> Read<usize> {
        let mut number = 0u64;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.byte()?;
            number |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return u32::try_from(number)
                    .map(|n| n as usize)
                    .map_err(|_| refuse("a number is too big"));
            }
        }
        Err(refuse("a number is too long"))
    }

    fn piece(&mut self) -> Read<&'a [u8]> {
        let len = self.number()?;
        self.take(len)
    }
}

// The columns of a block of changes, as Loro writes them.

#[columnar(vec, ser, de, iterable)]
#[derive(Debug, Clone)]
struct Container {
    #[columnar(strategy = "BoolRle")]
    is_root: bool,
    #[columnar(strategy = "Rle")]
    kind: u8,
    #[columnar(strategy = "Rle")]
    peer: usize,
    #[columnar(strategy = "DeltaRle")]
    name: i32,
}

#[columnar(vec, ser, de, iterable)]
#[derive(Debug, Clone)]
struct Operation {
    #[columnar(strategy = "DeltaRle")]
    container: u32,
    #[columnar(strategy = "DeltaRle")]
    at: i32,
    #[columnar(strategy = "Rle")]
    kind: u8,
    #[columnar(strategy = "Rle")]
    len: u32,
}

#[columnar(ser, de)]
struct Operations {
    #[columnar(class = "vec", iter = "Operation")]
    all: Vec<Operation>,
}

#[columnar(vec, ser, de, iterable)]
#[derive(Debug, Clone)]
struct Deletion {
    #[columnar(strategy = "DeltaRle")]
    peer: usize,
    #[columnar(strategy = "DeltaRle")]
    first: i32,
    #[columnar(strategy = "DeltaRle")]
    len: isize,
}

#[columnar(ser, de)]
struct Deletions {
    #[columnar(class = "vec", iter = "Deletion")]
    all: Vec<Deletion>,
}

/// Looks at a block of changes. `left` is how many operations more there may be.
fn look(block: &[u8], left: &mut usize) -> Read<()> {
    let mut block = Bytes(block);
    let first = block.number()?;
    let count = block.number()?;
    for _ in 0..3 {
        // The clocks, and how many changes there are: Loro checks them.
        block.number()?;
    }
    let (_changes, _times) = (block.piece()?, block.piece()?);
    let (containers, names, places) = (block.piece()?, block.piece()?, block.piece()?);
    let (operations, deletions, _values) = (block.piece()?, block.piece()?, block.piece()?);
    if !block.0.is_empty() || !places.is_empty() {
        return Err(refuse("it has more than text"));
    }
    let mut names = Bytes(names);
    if names.piece()? != BODY.as_bytes() || !names.0.is_empty() {
        return Err(refuse("it is not about the body"));
    }
    // These are written one by one, so they are as many as their bytes at most.
    let containers = serde_columnar::from_bytes::<Vec<Container>>(containers)?;
    let body = |c: &Container| c.is_root && c.kind == TEXT && c.peer == 0 && c.name == 0;
    if containers.len() != 1 || !containers.iter().all(body) {
        return Err(refuse("it is not only about the body"));
    }
    let mut deletions = match deletions {
        [] => None,
        some => Some(serde_columnar::iter_from_bytes::<Deletions>(some)?.all),
    };
    let mut total = 0usize;
    for operation in serde_columnar::iter_from_bytes::<Operations>(operations)?.all {
        let operation = operation?;
        *left = left
            .checked_sub(1)
            .ok_or_else(|| refuse("it has too many operations"))?;
        let len = operation.len as usize;
        let at = usize::try_from(operation.at).map_err(|_| refuse("it writes before the start"))?;
        let right = match operation.kind {
            _ if operation.container != 0 || len == 0 => false,
            INSERT => true,
            DELETE => {
                let deletion = deletions.as_mut().and_then(Iterator::next).transpose()?;
                // One with fewer than none goes backwards, from its last place.
                deletion.is_some_and(|d| {
                    let last = usize::try_from(d.first)
                        .ok()
                        .and_then(|n| n.checked_add(len));
                    d.len.unsigned_abs() == len
                        && (d.len > 0 || len <= at + 1)
                        && last.is_some_and(|last| last <= MOST_COUNT)
                })
            }
            _ => false,
        };
        if !right {
            return Err(refuse("it does more than write text"));
        }
        total = total.saturating_add(len);
    }
    if total != count || first.saturating_add(count) > MOST_COUNT {
        return Err(refuse("its operations are not as many as it says"));
    }
    Ok(())
}

/// Adds the changes of a snapshot to `out`, as updates have them. They are in a sorted table
/// (`loro-kv-store`), in blocks that may be compressed.
fn take_changes(table: &[u8], out: &mut Vec<u8>) -> Read<()> {
    if table.is_empty() {
        return Ok(());
    }
    let mut left = MOST_BYTES;
    let mut head = Bytes(table);
    if head.take(4)? != b"LORO" || head.byte()? != 0 {
        return Err(refuse("its table is of another kind"));
    }
    let first = table.len() - head.0.len();
    let body = table.len().saturating_sub(4);
    let end = Bytes(&table[body..]).u32()?;
    let index = table
        .get(end..body)
        .filter(|_| end >= first)
        .ok_or_else(|| refuse("its table has no index"))?;
    let mut index = Bytes(index);
    let mut blocks = Vec::new();
    for _ in 0..index.u32()? {
        let at = index.u32()?;
        let len = index.u16()?;
        let key = index.take(len)?;
        let kind = index.byte()?;
        if kind & 0x80 == 0 {
            let len = index.u16()?;
            index.take(len)?;
        }
        blocks.push((at, key, kind));
    }
    let ends = blocks.iter().skip(1).map(|(at, ..)| *at).chain([end]);
    for ((at, key, kind), to) in blocks.iter().zip(ends) {
        // Each ends with a checksum. The bytes have one of their own already.
        let raw = to
            .checked_sub(4)
            .filter(|to| to <= &end && *at >= first)
            .and_then(|to| table.get(*at..to))
            .ok_or_else(|| refuse("its table is damaged"))?;
        let mut data = Vec::new();
        match kind & 0x7f {
            0 => data.extend_from_slice(raw),
            1 => {
                lz4_flex::frame::FrameDecoder::new(raw)
                    .take(left as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(|_| refuse("it is compressed wrong"))?;
            }
            _ => return Err(refuse("it is compressed in another way")),
        }
        left = left
            .checked_sub(data.len())
            .ok_or_else(|| refuse("it is too big"))?;
        if kind & 0x80 != 0 {
            take_change(key, &data, out)?;
            continue;
        }
        // Where each value starts, and how many there are, are at the end.
        let count = Bytes(&data[data.len().saturating_sub(2)..]).u16()?;
        let starts = data
            .len()
            .checked_sub(2 * (count + 1))
            .filter(|_| count > 0)
            .ok_or_else(|| refuse("a block of its table is damaged"))?;
        let mut offsets = Bytes(&data[starts..data.len() - 2]);
        let mut from = offsets.u16()?;
        for n in 0..count {
            let to = if n + 1 < count {
                offsets.u16()?
            } else {
                starts
            };
            let entry = data
                .get(from..to)
                .filter(|_| to <= starts)
                .ok_or_else(|| refuse("a block of its table is damaged"))?;
            let mut entry = Bytes(entry);
            if n == 0 {
                take_change(key, entry.0, out)?;
            } else {
                let same = usize::from(entry.byte()?);
                let len = entry.u16()?;
                let same = key
                    .get(..same)
                    .ok_or_else(|| refuse("a key of its table is damaged"))?;
                let key = [same, entry.take(len)?].concat();
                take_change(&key, entry.0, out)?;
            }
            from = to;
        }
    }
    Ok(())
}

/// Adds one value of the table of a snapshot, when it is a block of changes.
fn take_change(key: &[u8], value: &[u8], out: &mut Vec<u8>) -> Read<()> {
    match key {
        // What the operations say already.
        b"vv" | b"fr" => Ok(()),
        // One without its first operations, which Knode does not make: nothing could be checked
        // against what it says came before. An empty one says nothing.
        b"sv" | b"sf" if value.len() <= 1 => Ok(()),
        _ if key.len() == 12 => {
            if !value.is_empty() {
                let mut len = value.len();
                while len >= 0x80 {
                    out.push(len as u8 | 0x80);
                    len >>= 7;
                }
                out.push(len as u8);
                out.extend_from_slice(value);
            }
            Ok(())
        }
        _ => Err(refuse("its table has something else")),
    }
}

/// The changes in the bytes of another member, as an update that only writes the text of a note.
pub(crate) fn checked(bytes: &[u8]) -> Read<Vec<u8>> {
    let mut rest = Bytes(bytes);
    let head = rest.take(HEAD)?;
    if !head.starts_with(MAGIC) || head[16..20] != xxh32(&bytes[20..], SEED).to_le_bytes() {
        return Err(refuse("it is damaged"));
    }
    let updates = if head[20..] == UPDATES {
        bytes.to_vec()
    } else if head[20..] == SNAPSHOT {
        let mut out = vec![0; HEAD];
        let len = rest.u32()?;
        take_changes(rest.take(len)?, &mut out)?;
        out[..4].copy_from_slice(MAGIC);
        out[20..HEAD].copy_from_slice(&UPDATES);
        let sum = xxh32(&out[20..], SEED);
        out[16..20].copy_from_slice(&sum.to_le_bytes());
        out
    } else {
        return Err(refuse("it is of another kind"));
    };
    let mut blocks = Bytes(&updates[HEAD..]);
    let mut left = MOST_ALIKE + updates.len() / 2;
    while !blocks.0.is_empty() {
        look(blocks.piece()?, &mut left)?;
    }
    Ok(updates)
}

/// A document that is let go, and not closed, when Loro panics with it: closing it would find its
/// locks poisoned and panic again, which ends the program.
#[derive(Debug)]
pub(crate) struct Doc(Option<LoroDoc>);

impl Doc {
    pub fn new() -> Doc {
        Doc(Some(LoroDoc::new()))
    }
}

impl Deref for Doc {
    type Target = LoroDoc;

    fn deref(&self) -> &LoroDoc {
        self.0.as_ref().expect("it is there until it is dropped")
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        if std::thread::panicking() {
            std::mem::forget(self.0.take());
        }
    }
}

/// Runs `work`, and turns a panic of Loro into an error. The documents it makes must be [`Doc`].
pub(crate) fn guarded<T>(
    work: impl FnOnce() -> knode_format::Result<T>,
) -> knode_format::Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        Err(knode_format::Error::Invalid(
            "Loro stopped while it worked on a text".into(),
        ))
    })
}

/// Brings changes of others into a document that stays open. When Loro panics with it nothing
/// can be done with the document any more: it is left empty, to be read again.
pub(crate) fn import(doc: &mut LoroDoc, parts: &[Vec<u8>]) -> Result<ImportStatus, Bad> {
    let parts: Vec<_> = parts
        .iter()
        .map(|bytes| checked(bytes))
        .collect::<Read<_>>()
        .map_err(Bad::Refused)?;
    let done = catch_unwind(AssertUnwindSafe(|| match parts.as_slice() {
        [one] => doc.import(one),
        parts => doc.import_batch(parts),
    }));
    match done {
        Ok(done) => done.map_err(Bad::Refused),
        Err(_) => {
            std::mem::forget(std::mem::replace(doc, LoroDoc::new()));
            Err(Bad::Emptied(refuse("Loro stopped while it read it")))
        }
    }
}

/// Why changes are not in an open document.
#[derive(Debug)]
pub(crate) enum Bad {
    /// The document is as it was.
    Refused(LoroError),
    /// The document has nothing now.
    Emptied(LoroError),
}

impl From<Bad> for LoroError {
    fn from(bad: Bad) -> LoroError {
        match bad {
            Bad::Refused(e) | Bad::Emptied(e) => e,
        }
    }
}

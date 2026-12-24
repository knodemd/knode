//! Texts of a member who changed the program: any bytes, with a right checksum. None of them may
//! end the program, stop it or take its memory, and the honest ones go on.
//!
//! The fuzz takes a moment here. For longer:
//! `KNODE_FUZZ_SECS=600 KNODE_FUZZ_SEED=3 cargo test --release -p knode-sync --test hostile_text fuzz -- --nocapture`

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use knode_format::replica::{Bodies, Group, Op, Outgoing, Update, Who};
use knode_format::{NewNode, NodeId, Provenance, Space};
use knode_sync::keys::{Header, Person};
use knode_sync::log::Log;
use knode_sync::loro::{ExportMode, LoroDoc, LoroMap};
use knode_sync::{BODY, BodyEdit, Docs, Engine, FolderTransport, LoroBodies, Report, Transport};
use sha2::{Digest, Sha256};
use ulid::Ulid;
use xxhash_rust::xxh32::xxh32;

/// Two updates that ended the program with Loro 1.16.2, in debug and in release.
const ENDED: [&str; 2] = [
    "6c6f726f0000000000000000000000001a47887500044400020002011001f051875862fa3daf0101000000000005010000010006010401000004090161016204006f6479000f01040204000303000202040b020401000403010900",
    "6c6f726f000000000000000000000000e44552dd0004440802000201100113dcb5538b02227e0101000008000005010000010006010401000004090161016204006f6479000f010402040003e4000202040b020401000403010900",
];

/// How much memory each thread has taken, and the most it had.
struct Counting;

thread_local! {
    static NOW: Cell<isize> = const { Cell::new(0) };
    static MOST: Cell<isize> = const { Cell::new(0) };
    static PANICS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

// SAFETY: it only counts, and leaves the work to the allocator of the system.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = NOW.try_with(|now| {
            now.set(now.get() + layout.size() as isize);
            let _ = MOST.try_with(|most| most.set(most.get().max(now.get())));
        });
        // SAFETY: the same call.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let _ = NOW.try_with(|now| now.set(now.get() - layout.size() as isize));
        // SAFETY: the same call.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most memory `work` had at once, in megabytes, and how long it took.
fn cost<T>(work: impl FnOnce() -> T) -> (T, isize, Duration) {
    let start = NOW.get();
    MOST.set(start);
    let clock = Instant::now();
    let done = work();
    (done, (MOST.get() - start) >> 20, clock.elapsed())
}

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digit).collect()
}

/// Makes the checksum right again.
fn seal(bytes: &mut [u8]) {
    let sum = xxh32(&bytes[20..], u32::from_le_bytes(*b"LORO"));
    bytes[16..20].copy_from_slice(&sum.to_le_bytes());
}

fn blob(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = [b"loro".as_slice(), &[0; 17], &[kind], body].concat();
    seal(&mut out);
    out
}

fn number(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    out
}

fn read(bytes: &mut &[u8]) -> u64 {
    let (mut n, mut shift) = (0, 0);
    loop {
        let byte = bytes[0];
        *bytes = &bytes[1..];
        n |= u64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            return n;
        }
    }
}

/// A block of changes, taken apart: five numbers and eight pieces.
#[derive(Debug, Clone)]
struct Block {
    numbers: Vec<u64>,
    pieces: Vec<Vec<u8>>,
}

impl Block {
    fn all(update: &[u8]) -> Vec<Block> {
        let mut rest = &update[22..];
        let mut out = Vec::new();
        while !rest.is_empty() {
            let len = read(&mut rest) as usize;
            let (mut block, after) = rest.split_at(len);
            rest = after;
            let numbers = (0..5).map(|_| read(&mut block)).collect();
            let mut pieces = Vec::new();
            for _ in 0..8 {
                let len = read(&mut block) as usize;
                pieces.push(block[..len].to_vec());
                block = &block[len..];
            }
            out.push(Block { numbers, pieces });
        }
        out
    }

    fn encode(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self.numbers.iter().flat_map(|n| number(*n)).collect();
        for piece in &self.pieces {
            out.extend(number(piece.len() as u64));
            out.extend(piece);
        }
        out
    }
}

fn update_of(blocks: &[Block]) -> Vec<u8> {
    let mut body = Vec::new();
    for block in blocks {
        let block = block.encode();
        body.extend(number(block.len() as u64));
        body.extend(block);
    }
    blob(4, &body)
}

/// A snapshot whose table has these values, each in a block of its own, compressed or not.
fn snapshot_of(values: &[(Vec<u8>, Vec<u8>, bool)], state: &[u8]) -> Vec<u8> {
    let seed = u32::from_le_bytes(*b"LORO");
    let mut table = b"LORO\0".to_vec();
    let mut index = (values.len() as u32).to_le_bytes().to_vec();
    for (key, value, compressed) in values {
        index.extend((table.len() as u32).to_le_bytes());
        index.extend((key.len() as u16).to_le_bytes());
        index.extend(key);
        index.push(0x80 | u8::from(*compressed));
        let sum = xxh32(value, seed).to_le_bytes();
        table.extend(value);
        table.extend(sum);
    }
    index.extend(xxh32(&index[4..], seed).to_le_bytes());
    let end = (table.len() as u32).to_le_bytes();
    let table = [table, index, end.to_vec()].concat();
    let mut body = Vec::new();
    for part in [table.as_slice(), state, &[]] {
        body.extend((part.len() as u32).to_le_bytes());
        body.extend(part);
    }
    blob(3, &body)
}

fn key(n: u8) -> Vec<u8> {
    [&[n; 8][..], &[0; 4]].concat()
}

/// Columns of numbers that repeat, as `serde_columnar` writes them: how many, and which.
fn run(count: u64, value: u64) -> Vec<u8> {
    [number(count * 2), number(value * 2)].concat()
}

/// Rows of a table, a column after another.
fn columns(all: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![1, all.len() as u8];
    for column in all {
        out.extend(number(column.len() as u64));
        out.extend(column);
    }
    out
}

#[test]
fn the_updates_that_ended_the_program_are_refused() {
    let mut bodies = LoroBodies::default();
    let doc = bodies.start("note", "What was there.").unwrap();
    let (_, honest) = LoroBodies::default()
        .edit(Some(&doc), "What was there. And more.")
        .unwrap()
        .unwrap();
    for bad in ENDED.map(bytes) {
        assert!(bodies.merge(Some(&doc), &bad).is_err());
        assert!(bodies.merge(None, &bad).is_err());
        assert_eq!(bodies.text(&doc).unwrap(), "What was there.");
        let after = bodies.merge(Some(&doc), &honest).unwrap().unwrap();
        assert_eq!(bodies.text(&after).unwrap(), "What was there. And more.");
    }
}

/// Everything honest: of this version and of 1.16.2, updates and snapshots, big and empty.
#[test]
fn honest_changes_get_through() {
    let mut bodies = LoroBodies::default();
    let old: Vec<Vec<u8>> = include_str!("loro-1.16.txt")
        .lines()
        .map(|line| STANDARD.decode(line).unwrap())
        .collect();
    let long: String = (0..400)
        .map(|n| format!("Line {n} of a note 👩\u{200d}👩\u{200d}👧\n"))
        .collect();
    let start = bodies.merge(None, &old[0]).unwrap().unwrap();
    assert_eq!(bodies.text(&start).unwrap(), long);
    let one = bodies.merge(Some(&start), &old[1]).unwrap().unwrap();
    let whole = bodies.merge(Some(&start), &old[2]).unwrap().unwrap();
    let text = bodies.text(&old[2]).unwrap();
    assert!(text.contains("ñandú") && text.contains("more"));
    assert_eq!(bodies.text(&one).unwrap(), text);
    assert_eq!(bodies.text(&whole).unwrap(), text);
    for empty in &old[3..] {
        let doc = bodies.merge(None, empty).unwrap().unwrap();
        assert_eq!(bodies.text(&doc).unwrap(), "");
        assert_eq!(
            bodies.merge(Some(&start), empty).unwrap().map(|_| ()),
            Some(())
        );
    }

    // One text by many hands, each going on from what another left.
    let mut doc = bodies.start("n", "Start").unwrap();
    let mut all = Vec::new();
    for n in 0..60 {
        let text = bodies.text(&doc).unwrap();
        let text = match n % 4 {
            0 => format!("{n} ñ {text}\n"),
            1 => text.replace('1', "👧 one"),
            2 => text.chars().filter(|c| *c != 'a').collect(),
            _ => format!("{text}{}", "many words ".repeat(n * 20)),
        };
        if let Some((next, change)) = LoroBodies::default().edit(Some(&doc), &text).unwrap() {
            all.push(change);
            doc = next;
        }
    }
    let start = bodies.start("n", "Start").unwrap();
    let mut other = start.clone();
    for change in &all {
        other = bodies.merge(Some(&other), change).unwrap().unwrap();
    }
    let text = bodies.text(&doc).unwrap();
    assert_eq!(bodies.text(&other).unwrap(), text);
    let fresh = bodies.merge(None, &doc).unwrap().unwrap();
    assert_eq!(bodies.text(&fresh).unwrap(), text);

    // An edit all over a big text: very many operations.
    let big = "a b ".repeat(200_000);
    let doc = bodies.start("big", &big).unwrap();
    assert_eq!(bodies.merge(None, &doc).unwrap().map(|_| ()), Some(()));
    let (next, change) = bodies
        .edit(Some(&doc), &big.replace('b', ""))
        .unwrap()
        .unwrap();
    let merged = bodies.merge(Some(&doc), &change).unwrap().unwrap();
    assert_eq!(bodies.text(&merged).unwrap(), bodies.text(&next).unwrap());
}

/// The text a snapshot says it has is not believed: only what was done to get to it.
#[test]
fn a_snapshot_cannot_say_another_text() {
    let mut bodies = LoroBodies::default();
    let (mine, theirs) = (
        bodies.start("a", "What was written.").unwrap(),
        bodies.start("b", "What nobody wrote").unwrap(),
    );
    let parts = |snapshot: &[u8]| {
        let len = |at: usize| u32::from_le_bytes(snapshot[at..at + 4].try_into().unwrap()) as usize;
        let table = 26 + len(22);
        (table, table + 4 + len(table))
    };
    let ((table, _), (from, to)) = (parts(&mine), parts(&theirs));
    let body = [&mine[22..table], &theirs[from..to], &[0; 4]].concat();
    let doc = bodies.merge(None, &blob(3, &body)).unwrap().unwrap();
    assert_eq!(bodies.text(&doc).unwrap(), "What was written.");
}

/// What Loro can do and a note has not: it is refused, though Loro would take it.
#[test]
fn only_text_gets_through() {
    let mut bodies = LoroBodies::default();
    let doc = bodies.start("note", "A text").unwrap();
    let make = |work: &dyn Fn(&LoroDoc)| {
        let doc = LoroDoc::new();
        work(&doc);
        doc.commit();
        [ExportMode::all_updates(), ExportMode::Snapshot].map(|mode| doc.export(mode).unwrap())
    };
    let kinds: [&dyn Fn(&LoroDoc); 6] = [
        &|doc| {
            drop(
                doc.get_map(BODY)
                    .insert_container("b", LoroMap::new())
                    .unwrap(),
            )
        },
        &|doc| doc.get_list(BODY).insert(0, 1).unwrap(),
        &|doc| {
            let _ = doc.get_tree(BODY).create(None).unwrap();
        },
        &|doc| doc.get_text("other").insert(0, "text").unwrap(),
        &|doc| {
            doc.get_text(BODY).insert(0, "text").unwrap();
            doc.get_text(BODY).mark(0..2, "bold", true).unwrap();
        },
        &|doc| {
            doc.get_text(BODY).insert(0, "text").unwrap();
            doc.get_text("other").insert(0, "text").unwrap();
        },
    ];
    for (n, work) in kinds.into_iter().enumerate() {
        for update in make(work) {
            assert!(bodies.merge(Some(&doc), &update).is_err(), "{n}");
        }
    }
}

/// Few bytes that say they are many.
#[test]
fn small_updates_take_no_memory() {
    let mut bodies = LoroBodies::default();
    let doc = bodies.start("note", "Some text").unwrap();
    let (_, change) = bodies.edit(Some(&doc), "Some").unwrap().unwrap();
    let mut bombs = Vec::new();
    let some = Block::all(&change).remove(0);
    // Taking out one character, billions of times.
    for count in [1_000_000, 100_000_000, i32::MAX as u64] {
        let mut block = some.clone();
        (block.numbers[1], block.numbers[3]) = (count, count);
        let ones = [number(count * 2), vec![1]].concat();
        let kinds = [number(count * 2), vec![9]].concat();
        block.pieces[5] = columns(&[run(count, 0), run(count, 0), kinds, ones]);
        let first = [run(1, 1), run(count - 1, 0)].concat();
        block.pieces[6] = columns(&[run(count, 0), run(count, 0), first]);
        bombs.push(update_of(&[block]));
    }
    // Taking out two thousand million characters at once, in an update that is merged in pieces.
    let (_, long) = bodies
        .edit(Some(&doc), &"Many words. ".repeat(8000))
        .unwrap()
        .unwrap();
    let mut blocks = Block::all(&long);
    let count = i32::MAX as u64;
    let mut block = some;
    (block.numbers[1], block.numbers[3]) = (count, count);
    let len = [vec![2], number(count)].concat();
    block.pieces[5] = columns(&[run(1, 0), run(1, 0), vec![2, 9], len]);
    block.pieces[6] = columns(&[run(1, 0), run(1, 0), run(1, count)]);
    blocks.push(block);
    bombs.push(update_of(&blocks));
    // Two gigabytes of nothing, compressed.
    let mut frame = b"\x04\x22\x4d\x18\x60\x70\x73".to_vec();
    let mut one = vec![0x1f, 0, 1, 0];
    one.extend(vec![255; (4 << 20) / 255 - 1]);
    one.extend([0, 0x50, 0, 0, 0, 0, 0]);
    for _ in 0..500 {
        frame.extend((one.len() as u32).to_le_bytes());
        frame.extend(&one);
    }
    frame.extend([0; 4]);
    bombs.push(snapshot_of(&[(key(1), frame.clone(), true)], &[]));
    bombs.push(snapshot_of(
        &(1..4)
            .map(|n| (key(n), frame.clone(), true))
            .collect::<Vec<_>>(),
        &[],
    ));
    for (n, bomb) in bombs.iter().enumerate() {
        for doc in [Some(doc.as_slice()), None] {
            let (done, memory, time) = cost(|| bodies.merge(doc, bomb));
            println!("{n}: {} bytes, {memory} MB, {time:?}, {done:?}", bomb.len());
            assert!(done.is_err(), "{n}: {done:?}");
            assert!(
                memory < 200 + (bomb.len() >> 20) as isize,
                "{n}: {memory} MB"
            );
            assert!(time < Duration::from_secs(20), "{n}: {time:?}");
        }
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }

    fn number(&mut self) -> u64 {
        const ODD: [u64; 9] = [
            0,
            1,
            2,
            127,
            128,
            65_535,
            i32::MAX as u64,
            u32::MAX as u64,
            1 << 40,
        ];
        match self.below(3) {
            0 => ODD[self.below(ODD.len())],
            1 => self.below(40) as u64,
            _ => self.below(1 << 22) as u64,
        }
    }

    fn damage(&mut self, bytes: &mut Vec<u8>, from: usize) {
        for _ in 0..=self.below(4) {
            if bytes.len() <= from {
                return;
            }
            let at = from + self.below(bytes.len() - from);
            match self.below(8) {
                0 => bytes[at] = 0xff,
                1 => bytes[at] = 0,
                2 | 3 => bytes[at] ^= 1 << self.below(8),
                4 => bytes[at] = self.below(256) as u8,
                5 => bytes[at] = bytes[at].wrapping_add([1, 2, 254, 255][self.below(4)]),
                6 => drop(bytes.remove(at)),
                _ => {
                    let put = number(self.number());
                    bytes.splice(at..at, put);
                }
            }
        }
    }

    /// Changes an update knowing how it is made: its checksums and lengths stay right.
    fn restructure(&mut self, blocks: &mut Vec<Block>, donors: &[Vec<Block>]) {
        for _ in 0..=self.below(3) {
            let at = self.below(blocks.len());
            let Some(block) = blocks.get_mut(at) else {
                return;
            };
            let donor = &donors[self.below(donors.len())];
            let other = &donor[self.below(donor.len())];
            match self.below(9) {
                0 => {
                    let n = self.below(5);
                    block.numbers[n] = self.number() & 0xffff_ffff;
                }
                1 => {
                    let n = self.below(5);
                    block.numbers[n] =
                        block.numbers[n].wrapping_add([1, u64::MAX][self.below(2)]) & 0xffff_ffff;
                }
                2 => {
                    let n = self.below(8);
                    block.pieces[n].clone_from(&other.pieces[n]);
                }
                3 => blocks.push(other.clone()),
                4 => drop(blocks.remove(at)),
                5 => {
                    let twice = blocks[at].clone();
                    blocks.push(twice);
                }
                // The heads, the operations, what is taken out and the texts.
                n => {
                    let n = [0, 5, 6, 7, 0, 5][n - 6 + self.below(4)];
                    self.damage(&mut block.pieces[n], 0);
                }
            }
        }
    }
}

/// Honest updates and documents of several shapes, to be damaged.
fn honest() -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut bodies = LoroBodies::default();
    let start = bodies.start("n", "Some text to begin with. 12345").unwrap();
    let mut out = vec![start.clone()];
    let mut doc = start;
    for text in [
        "Some other text to go on with, 👩\u{200d}👩\u{200d}👧 long. 12345",
        "Sme thr txt t g n wth, 👩\u{200d}👩\u{200d}👧 lng. 12345",
        "",
        "Written again after it was empty, and longer than it was before.",
        "Written again, longer. After it was empty, and than it was before.",
    ] {
        let (next, change) = LoroBodies::default()
            .edit(Some(&doc), text)
            .unwrap()
            .unwrap();
        // Something else at the same time, from the same place.
        let (_, aside) = LoroBodies::default()
            .edit(Some(&doc), &format!("aside {text} aside"))
            .unwrap()
            .unwrap();
        doc = bodies.merge(Some(&next), &aside).unwrap().unwrap();
        out.extend([change, aside, doc.clone()]);
    }
    let whole = LoroDoc::new();
    whole.import(&doc).unwrap();
    out.push(whole.export(ExportMode::all_updates()).unwrap());
    let odd = LoroDoc::new();
    let map = odd.get_map(BODY);
    map.insert("a", 1).unwrap();
    map.insert_container("b", LoroMap::new()).unwrap();
    odd.get_text(BODY).insert(0, "text").unwrap();
    odd.get_text(BODY).mark(0..2, "bold", true).unwrap();
    odd.commit();
    out.push(odd.export(ExportMode::all_updates()).unwrap());
    (doc, out)
}

#[test]
fn fuzz() {
    let long = std::env::var("KNODE_FUZZ_SECS")
        .ok()
        .map(|s| s.parse().unwrap());
    let seed = std::env::var("KNODE_FUZZ_SEED").map_or(7, |s| s.parse().unwrap());
    let keep = std::env::var_os("KNODE_FUZZ_KEEP");
    let (doc, honest) = honest();
    let updates: Vec<Vec<Block>> = honest
        .iter()
        .filter(|bytes| bytes[21] == 4)
        .map(|bytes| Block::all(bytes))
        .collect();
    let mut again = Block::all(&honest[1]);
    assert_eq!(
        update_of(&again),
        honest[1],
        "it is taken apart and put together right"
    );
    again.pop();
    let long_text = "Many words, and more. ".repeat(4000);
    let big = LoroBodies::default().edit(Some(&honest[0]), &long_text);
    let big = Block::all(&big.unwrap().unwrap().1);
    let others = std::panic::take_hook();
    let mine = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() != mine {
            return others(info);
        }
        let at = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()));
        PANICS.with_borrow_mut(|all| all.push(at.unwrap_or_default()));
    }));
    let mut random = Random(seed);
    let mut panics = BTreeMap::<String, (usize, Vec<u8>)>::new();
    let (mut tries, mut merged, mut slowest, mut biggest) = (0, 0, Duration::ZERO, 0);
    let clock = Instant::now();
    while long.map_or(tries < 4000, |secs| clock.elapsed().as_secs() < secs) {
        tries += 1;
        let bad = match random.below(4) {
            0 => {
                let mut bytes = honest[random.below(honest.len())].clone();
                random.damage(&mut bytes, 22);
                seal(&mut bytes);
                bytes
            }
            1 => {
                // In a snapshot, where the checks of Loro are others.
                let mut blocks = updates[random.below(updates.len())].clone();
                random.restructure(&mut blocks, &updates);
                let mut values: Vec<_> = blocks
                    .iter()
                    .enumerate()
                    .map(|(n, block)| (key(n as u8 + 1), block.encode(), false))
                    .collect();
                if random.below(4) == 0 && !values.is_empty() {
                    let at = random.below(values.len());
                    random.damage(&mut values[at].1, 0);
                }
                snapshot_of(&values, &[])
            }
            _ => {
                let mut blocks = updates[random.below(updates.len())].clone();
                // Big ones are merged in pieces.
                if random.below(60) == 0 {
                    blocks.extend(big.iter().cloned());
                }
                random.restructure(&mut blocks, &updates);
                update_of(&blocks)
            }
        };
        if let Some(path) = &keep {
            fs::write(path, &bad).unwrap();
        }
        let ((), memory, time) = cost(|| {
            for doc in [Some(doc.as_slice()), None, Some(honest[0].as_slice())] {
                let mut bodies = LoroBodies::default();
                let Ok(Some(next)) = bodies.merge(doc, &bad) else {
                    continue;
                };
                merged += 1;
                // Whatever got in, the note can be read, written and sent.
                let text = bodies.text(&next).unwrap();
                let (more, change) = bodies
                    .edit(Some(&next), &format!("Before. {text} After."))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    bodies.text(&more).unwrap(),
                    format!("Before. {text} After.")
                );
                let there = bodies.merge(Some(&next), &change).unwrap().unwrap();
                assert_eq!(
                    bodies.text(&there).unwrap(),
                    format!("Before. {text} After.")
                );
                bodies.merge(None, &more).unwrap().unwrap();
            }
        });
        for at in PANICS.take() {
            panics.entry(at).or_insert_with(|| (0, bad.clone())).0 += 1;
        }
        slowest = slowest.max(time);
        biggest = biggest.max(memory);
    }
    println!("{tries} tries, {merged} merged, slowest {slowest:?}, most memory {biggest} MB");
    for (at, (count, bytes)) in &panics {
        println!("{count} panics at {at}: {}", URL_SAFE_NO_PAD.encode(bytes));
    }
    assert_eq!(panics.len(), 0);
    assert!(merged > tries / 20, "most of it never got to Loro");
    assert!(slowest < Duration::from_secs(20) && biggest < 200);
}

/// The files of a text that is edited together, which may have come with the package.
#[test]
fn a_bad_file_or_edit_ends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut space = Space::create(dir.path().join("Garden.knode"), "Garden").unwrap();
    let ada = Provenance::person("Ada");
    let note = NewNode::note("Plan", "What was there.");
    let id = space.create_node(note, &ada).unwrap().id;
    let mut docs = Docs::new();
    docs.apply_local_edit(&mut space, &id, BodyEdit::insert(0, "Now: "), &ada)
        .unwrap();
    let updates = space.loro_dir(&id).join("updates");
    for (n, bad) in ENDED.map(bytes).iter().enumerate() {
        fs::write(
            updates.join(format!("01M5D1QX7W3E9Y2A6K0B8C4F5{n}.loro")),
            bad,
        )
        .unwrap();
        assert!(docs.merge_updates(&mut space, &id, bad).is_err());
        for docs in [&mut docs, &mut Docs::new()] {
            let open = docs.open_doc(&mut space, &id).unwrap();
            assert_eq!(open.text, "Now: What was there.");
        }
    }
    docs.apply_local_edit(&mut space, &id, BodyEdit::insert(0, "And "), &ada)
        .unwrap();
    let text = space.get_node(&id).unwrap().unwrap().body;
    assert_eq!(text, "And Now: What was there.");
}

struct Device {
    engine: Engine,
    carrier: FolderTransport,
    space: Space,
}

impl Device {
    fn new(dir: &Path, person: &Person, name: &str, id: Option<&str>) -> Device {
        let copy = || Person::from_phrase(person.phrase().as_ref()).unwrap();
        let carrier = FolderTransport::new(dir.join("carrier"), person).keeping(Duration::ZERO);
        let mut engine = Engine::new(copy()).noting_in(dir.join(name));
        let path = dir.join(format!("{name}.knode"));
        let mut space = match id {
            Some(id) => Space::create_with_id(path, "Garden", id).unwrap(),
            None => Space::create(path, "Garden").unwrap(),
        };
        engine.set_up(&mut space, &carrier).unwrap();
        Device {
            engine,
            carrier,
            space,
        }
    }

    fn sync(&mut self) -> Report {
        self.engine.sync(&mut self.space, &self.carrier).unwrap()
    }

    fn write(&mut self, title: &str, body: &str) -> NodeId {
        let note = NewNode::note(title, body);
        let made = self.space.create_node(note, &Provenance::person("Ada"));
        made.unwrap().id
    }

    fn body(&self, id: &NodeId) -> Option<String> {
        self.space.get_node(id).unwrap().map(|n| n.body)
    }

    /// Sends these bytes as changes to the text of a note, as a changed program can.
    fn send(&mut self, person: &Person, node: &str, data: Vec<u8>) {
        let id = self.space.manifest().id.clone();
        let name = self.space.sync_device().unwrap().unwrap();
        let ours = name.split_once('.').unwrap().1.to_owned();
        let kept = self.space.sync_value("keys").unwrap().unwrap();
        let kept: Vec<(u32, String)> = serde_json::from_str(&kept).unwrap();
        let log = Log::read(&id, self.carrier.log(&id, 0).unwrap()).unwrap();
        let (epoch, key) = kept.iter().find(|(e, _)| *e == log.epoch()).unwrap();
        let key = person
            .unwrap(&URL_SAFE_NO_PAD.decode(key).unwrap())
            .unwrap();
        let send = |r: &mut knode_format::replica::Replica<'_>| {
            let seq = r.next_seq()?;
            let update = Update {
                devices: vec![name.clone()],
                after: vec![],
                covers: vec![],
                groups: vec![Group {
                    uid: format!("{name}:{}", 900_000 + seq),
                    at: knode_format::Timestamp::now().0,
                    by: Who(
                        "person".into(),
                        "Grace".into(),
                        String::new(),
                        String::new(),
                    ),
                    action: "node.update".into(),
                    subject: node.into(),
                    undoes: String::new(),
                    detail: "{}".into(),
                    ops: vec![Op::Body {
                        node: node.into(),
                        clock: 1,
                        device: 0,
                        edited: 1,
                        data,
                    }],
                }],
            };
            let header = Header {
                space: &id,
                device: &ours,
                seq,
                epoch: *epoch,
            };
            let ct = key.seal_update(&header, &log.head().before(&update.encode()?));
            let signature = person.sign_update(&header, &ct).to_vec();
            r.queue(&Outgoing {
                seq,
                epoch: *epoch,
                ct,
                signature,
            })
        };
        self.space
            .replicate::<_, knode_format::Error>(send)
            .unwrap();
    }
}

fn three(dir: &Path) -> (Person, [Device; 3]) {
    fs::create_dir_all(dir.join("carrier")).unwrap();
    let person = Person::generate();
    let mut mac = Device::new(dir, &person, "mac", None);
    mac.sync();
    let id = mac.space.manifest().id.clone();
    let phone = Device::new(dir, &person, "phone", Some(&id));
    let laptop = Device::new(dir, &person, "laptop", Some(&id));
    (person, [mac, phone, laptop])
}

#[test]
fn a_bad_text_is_left_out_once_and_everyone_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (person, [mut mac, mut phone, mut laptop]) = three(dir.path());
    let note = mac.write("Plan", "What was there.");
    for device in [&mut mac, &mut phone, &mut laptop] {
        device.sync();
    }
    for bad in ENDED.map(bytes) {
        laptop.send(&person, &note.to_string(), bad.clone());
        laptop.send(&person, &Ulid::generate().to_string(), bad);
    }
    // What the same editor writes after it, and the others at the same time.
    let after = laptop.write("After", "Written after the bad ones.");
    laptop.sync();
    let mine = mac.write("Mine", "Written meanwhile.");
    for _ in 0..3 {
        for device in [&mut mac, &mut phone] {
            let report = device.sync();
            assert_eq!((report.waiting, report.refused.len()), (0, 0));
        }
    }
    for device in [&mac, &phone] {
        assert_eq!(device.body(&note).as_deref(), Some("What was there."));
        assert_eq!(
            device.body(&after).as_deref(),
            Some("Written after the bad ones.")
        );
        assert_eq!(device.body(&mine).as_deref(), Some("Written meanwhile."));
        assert_eq!(device.space.sync_waiting().unwrap(), (0, 0));
    }
}

/// As if the program had ended while it merged an update that nothing is wrong with.
#[test]
fn an_update_the_program_ended_with_waits_for_another_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (person, [mut mac, mut phone, mut laptop]) = three(dir.path());
    phone.sync();
    let (node, text) = (Ulid::generate().to_string(), "An honest text.");
    let data = LoroBodies::default().start("n", text).unwrap();
    let hash = Sha256::digest(&data);
    let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let notes = || {
        let all = fs::read_dir(dir.path().join("phone")).unwrap();
        let mut all = all.map(|f| f.unwrap().path());
        all.find(|p| p.extension().is_some_and(|e| e == "trying"))
    };
    phone.write("Before", "So that it notes something.");
    phone.sync();
    let trying = notes().expect("it notes what it merges");
    fs::write(&trying, &name).unwrap();
    laptop.send(&person, &node, data);
    laptop.sync();

    let mine = mac.write("Mine", "Written meanwhile.");
    mac.sync();
    let report = phone.sync();
    assert_eq!(report.waiting, 1, "it is set aside");
    assert_eq!(phone.body(&mine).as_deref(), Some("Written meanwhile."));
    let doc = |device: &mut Device| {
        let read = |r: &mut knode_format::replica::Replica<'_>| r.snapshot();
        let state = device.space.replicate::<_, knode_format::Error>(read);
        let state = state.unwrap();
        let mut ops = state.groups.iter().flat_map(|g| &g.ops);
        ops.any(|op| matches!(op, Op::Body { node: n, .. } if *n == node))
    };
    assert!(!doc(&mut phone));

    // An hour later.
    let list = trying.with_extension("ended");
    let text = fs::read_to_string(&list).unwrap();
    let words: Vec<_> = text.trim().split(' ').collect();
    let at: u64 = words[2].parse().unwrap();
    fs::write(&list, format!("{} {} {}\n", words[0], words[1], at - 3600)).unwrap();
    assert_eq!(phone.sync().waiting, 0);
    assert!(doc(&mut phone));
    assert!(!list.exists());
}

/// One that is left out because the program ended each time is told, once.
#[test]
fn a_text_that_is_given_up_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let (person, [mut mac, mut phone, mut laptop]) = three(dir.path());
    phone.write("Before", "So that it notes something.");
    phone.sync();
    let data = LoroBodies::default().start("n", "An honest text.").unwrap();
    let hash = Sha256::digest(&data);
    let name: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let mut all = fs::read_dir(dir.path().join("phone")).unwrap();
    let trying = all.find_map(|f| {
        let path = f.unwrap().path();
        path.extension()
            .is_some_and(|e| e == "trying")
            .then_some(path)
    });
    let list = trying.unwrap().with_extension("ended");
    fs::write(&list, format!("{name} 3 1\n")).unwrap();
    laptop.send(&person, &Ulid::generate().to_string(), data);
    laptop.sync();
    let report = phone.sync();
    assert_eq!((report.waiting, report.refused.len()), (0, 1));
    assert!(report.refused[0].reason.contains("left out"));
    assert!(phone.sync().refused.is_empty(), "only once");
    assert!(mac.sync().refused.is_empty());
}

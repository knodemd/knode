//! Node bodies as Loro documents, for the replicated state of a space.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::Bodies;
use loro::{
    ExportMode, ID, IdSpan, JsonOp, JsonOpContent, JsonTextOp as TextOp, LoroDoc, VersionVector,
};
use sha2::{Digest, Sha256};

use crate::gate::{self, Doc, guarded};
use crate::trying::{Trying, Turn};
use crate::{BODY, set_text};

/// Changes of more bytes than this are merged in pieces.
const BIG_CHANGE: usize = 64 * 1024;
/// How many operations, one for each character, a piece has.
const PIECE: i32 = 16 * 1024;

/// Merges bodies with Loro. A Loro peer of it writes in one document and in one line: a document
/// that does not end where the peer left it, such as one put back from an old copy, one made again
/// or one of a transaction that was given up, gets a new one. So no two operations have one name.
#[derive(Debug, Default)]
pub struct LoroBodies {
    /// Where each peer of this run left its document.
    ends: HashMap<u64, i32>,
    /// What is being merged, for the next run if this one ends in the middle.
    trying: Trying,
    /// The mark of the peers this person writes with.
    mine: Option<u32>,
    /// Whose peers may not go on in what is merged now.
    others: Others,
    /// Why some texts were left out since this was last asked.
    left_out: Vec<String>,
    /// Whether changes that build on others that are not here are kept apart.
    holds: bool,
    /// Whether the last changes wait only because the program ended with them.
    later: bool,
}

/// The first 24 bits of the Loro peers an account writes with. The next 28 are random and the last 12
/// are 0. So whose a peer is can be told wherever its operations come from, also from a snapshot.
/// With other last bits it is of nobody: see [`lost_peer`].
pub(crate) fn mark_of(account: &str) -> u32 {
    let hash = Sha256::digest(format!("knode-peer-v1\0{account}").as_bytes());
    u32::from_be_bytes([0, hash[0], hash[1], hash[2]])
}

/// The peer with the mark of someone and these 28 bits.
pub(crate) fn peer_of(mark: u32, random: u32) -> u64 {
    u64::from(mark) << 40 | u64::from(random >> 4) << 12
}

/// The marks of everyone but whoever signed some changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Others(Vec<u32>);

impl Others {
    /// `accounts` is everyone who was ever in the space, in the order they came. If two have one
    /// mark it is of the first: nobody can make an account to have that of someone else.
    pub fn than<'a>(signer: &str, accounts: impl IntoIterator<Item = &'a str>) -> Others {
        let mut owners = BTreeMap::new();
        for account in accounts {
            owners.entry(mark_of(account)).or_insert(account);
        }
        owners.retain(|_, account| *account != signer);
        Others(owners.into_keys().collect())
    }

    /// The marks of all of them, when they are more than one: a space of one person has nobody else
    /// who could bring what they wrote.
    pub fn all<'a>(accounts: impl IntoIterator<Item = &'a str>) -> Others {
        let mut marks: Vec<u32> = accounts.into_iter().map(mark_of).collect();
        if marks.len() < 2 {
            marks.clear();
        }
        Others(marks)
    }

    /// Whether a peer is of one of them.
    fn have(&self, peer: u64) -> bool {
        peer & 0xFFF == 0 && self.0.contains(&((peer >> 40) as u32))
    }
}

/// Where the loss of each peer starts that some operations are or build on.
type Losses = BTreeMap<u64, i32>;

/// Operations of one peer in a row that have the same losses behind them.
struct Run {
    start: i32,
    peer: u64,
    losses: Losses,
}

/// The peer of what a server lost of `peer`, or that builds on what it lost, in the document `name`:
/// the same with other last bits, so it is of nobody. Loro puts what was written in one place at the
/// same time in the order of the peers, and what came later counts positions from there: this one
/// has to be before and after the same peers as the old one, or later changes would fall on other
/// letters.
///
/// Operations with one name have to be the same everywhere, with what they build on. So the name
/// comes from every loss behind them: after another backup, where something else is lost, it is
/// another one.
fn lost_peer(name: &str, peer: u64, losses: &Losses, runs: &[Run]) -> u64 {
    let mut text = format!("knode-lost-v1\0{name}\0{peer}");
    for (peer, start) in losses {
        text.push_str(&format!("\0{peer}\0{start}"));
    }
    let hash = Sha256::digest(text.as_bytes());
    let mut last = u64::from(u16::from_be_bytes([hash[0], hash[1]]) % 4094);
    loop {
        let new = peer & !0xFFF | (last + 1);
        // Everybody who has a run has the ones before it.
        if new != peer && runs.iter().all(|run| run.peer != new) {
            return new;
        }
        last = (last + 1) % 4094;
    }
}

/// The name an operation has now.
fn now(runs: &HashMap<u64, Vec<Run>>, id: ID) -> ID {
    match run_of(runs, id) {
        Some(run) => ID::new(run.peer, id.counter - run.start),
        None => id,
    }
}

fn run_of(runs: &HashMap<u64, Vec<Run>>, id: ID) -> Option<&Run> {
    let runs = runs.get(&id.peer)?;
    runs.iter().rev().find(|run| run.start <= id.counter)
}

/// How far each peer goes in some changes or in a document.
fn ends_of(bytes: &[u8]) -> knode_format::Result<VersionVector> {
    let meta = LoroDoc::decode_import_blob_meta(bytes, false).map_err(invalid)?;
    Ok(meta.partial_end_vv)
}

fn invalid(e: impl std::fmt::Display) -> knode_format::Error {
    knode_format::Error::Invalid(format!("Loro: {e}"))
}

impl LoroBodies {
    /// For what a person writes: nobody else can go on with their peers.
    pub(crate) fn of(account: &str) -> LoroBodies {
        LoroBodies {
            mine: Some(mark_of(account)),
            ..LoroBodies::default()
        }
    }

    /// Changes merged from now on wait while they have operations of these people that are not
    /// here: those come from them. If someone else could bring them, what their author wrote under
    /// the same names later would be taken for known, and nobody would see it.
    pub(crate) fn refuse(&mut self, others: Others) {
        self.others = others;
    }

    /// Whether changes that build on others that are not here are kept apart from now on, so the
    /// rest of their update is applied.
    pub(crate) fn hold(&mut self, holds: bool) {
        self.holds = holds;
    }

    /// Why some texts were left out since this was last asked.
    pub(crate) fn take_left_out(&mut self) -> Vec<String> {
        std::mem::take(&mut self.left_out)
    }

    /// A peer nothing in the document was written with, nor in another one in this run.
    fn new_peer(&self, before: &VersionVector) -> Option<u64> {
        let mark = self.mine?;
        loop {
            let peer = peer_of(mark, ulid::Ulid::generate().random() as u32);
            if before.get(&peer).is_none() && !self.ends.contains_key(&peer) {
                return Some(peer);
            }
        }
    }

    /// Adds to `known` how far each peer goes in some changes, but not those of `others`.
    pub(crate) fn note_ends(known: &mut VersionVector, changes: &[u8], others: &Others) {
        let ends = gate::guarded(|| ends_of(changes)).unwrap_or_default();
        for (peer, end) in ends.iter().filter(|(peer, _)| !others.have(**peer)) {
            if known.get(peer).is_none_or(|had| had < end) {
                known.insert(*peer, *end);
            }
        }
    }

    /// How far each peer goes in a document, to give back to [`as_it_was`](Self::as_it_was).
    pub(crate) fn ends(doc: &[u8]) -> Option<Vec<u8>> {
        Some(gate::guarded(|| ends_of(doc)).ok()?.encode())
    }

    /// `before` with what came since the document that took its place went as far as `ends`, or
    /// nothing when some of that builds on the names only the other one has.
    pub(crate) fn as_it_was(&self, before: &[u8], ends: &[u8], now: &[u8]) -> Option<Vec<u8>> {
        let made = || {
            let ends = VersionVector::decode(ends).map_err(invalid)?;
            let new = self.load(Some(now))?;
            let since = new.export(ExportMode::updates(&ends)).map_err(invalid)?;
            let doc = self.load(Some(before))?;
            if doc.import(&since).map_err(invalid)?.pending.is_some() {
                return Ok(None);
            }
            doc.export(ExportMode::Snapshot).map(Some).map_err(invalid)
        };
        guarded(made).ok().flatten()
    }

    /// The document with what a server lost under other peers, when it has some: `known` is how far
    /// each peer goes in what the server has, and only the peers of the people of `owned` change.
    ///
    /// The new peer comes from the old one, the document and where the loss starts. So everybody who
    /// has some of what was lost makes the same operations of it, whoever wrote it and whenever they
    /// come back, and it is there once. It is of nobody, so anyone can bring it.
    pub(crate) fn renamed(
        &mut self,
        name: &str,
        doc: &[u8],
        known: &VersionVector,
        owned: &Others,
    ) -> Option<Vec<u8>> {
        let new = guarded(|| self.write_lost_again(name, doc, known, owned));
        new.unwrap_or_else(|e| {
            self.left_out
                .push(format!("a text a server lost could not be sent again: {e}"));
            None
        })
    }

    fn write_lost_again(
        &self,
        name: &str,
        doc: &[u8],
        known: &VersionVector,
        owned: &Others,
    ) -> knode_format::Result<Option<Vec<u8>>> {
        let ends = ends_of(doc)?;
        let known = |peer: &u64, end: i32| match owned.have(*peer) {
            true => known.get(peer).copied().unwrap_or(0).min(end),
            false => end,
        };
        if ends.iter().all(|(peer, end)| known(peer, *end) == *end) {
            return Ok(None);
        }
        let old = self.load(Some(doc))?;
        let spans: Vec<_> = ends
            .iter()
            .map(|(peer, end)| IdSpan::new(*peer, 0, known(peer, *end)))
            .filter(|span| span.counter.end > 0)
            .collect();
        let new = Doc::new();
        if !spans.is_empty() {
            let part = ExportMode::updates_in_range(spans);
            // What builds on something that was lost waits inside, and is not in the document.
            new.import(&old.export(part).map_err(invalid)?)
                .map_err(invalid)?;
        }
        // Without what waits.
        let new = match new.oplog_vv().iter().any(|(_, end)| *end > 0) {
            true => self.load(Some(
                &new.export(ExportMode::all_updates()).map_err(invalid)?,
            ))?,
            false => Doc::new(),
        };
        let has = new.oplog_vv();
        let mut lost = old
            .export_json_updates_without_peer_compression(&has, &old.oplog_vv())
            .map_err(invalid)?;
        // Each one after what it builds on.
        lost.changes.sort_by_key(|c| (c.lamport, c.id.peer));
        let mut runs: HashMap<u64, Vec<Run>> = HashMap::new();
        for change in &lost.changes {
            let ID { peer, counter } = change.id;
            let before = runs.get(&peer).and_then(|runs| runs.last());
            let mut losses = before.map(|run| run.losses.clone()).unwrap_or_default();
            if owned.have(peer) {
                let start = has.get(&peer).copied().unwrap_or(0);
                losses.insert(peer, start);
            }
            for run in change.deps.iter().filter_map(|dep| run_of(&runs, *dep)) {
                losses.extend(run.losses.iter().map(|(peer, start)| (*peer, *start)));
            }
            if losses.is_empty() || before.is_some_and(|run| run.losses == losses) {
                continue;
            }
            let runs = runs.entry(peer).or_default();
            let new = lost_peer(name, peer, &losses, runs);
            runs.push(Run {
                start: counter,
                peer: new,
                losses,
            });
        }
        for change in &mut lost.changes {
            let from = change.id.counter;
            change.id = now(&runs, change.id);
            let moved = change.id.counter - from;
            for dep in &mut change.deps {
                *dep = now(&runs, *dep);
            }
            for mut op in std::mem::take(&mut change.ops) {
                op.counter += moved;
                let JsonOpContent::Text(TextOp::Delete { pos, len, start_id }) = op.content else {
                    change.ops.push(op);
                    continue;
                };
                // One that takes out text of several runs is as many.
                let end = start_id.counter + len.abs();
                let starts = runs.get(&start_id.peer).into_iter().flatten();
                let starts = starts.map(|run| run.start);
                let mut cuts = vec![start_id.counter];
                cuts.extend(starts.filter(|at| (start_id.counter + 1..end).contains(at)));
                cuts.push(end);
                let mut parts: Vec<_> = cuts.windows(2).map(|w| (w[0], w[1] - w[0])).collect();
                if len < 0 {
                    // It goes backwards, from its last character.
                    parts.reverse();
                }
                let (mut counter, mut pos) = (op.counter, pos);
                for (at, count) in parts {
                    let start_id = now(&runs, ID::new(start_id.peer, at));
                    let len = if len < 0 { -count } else { count };
                    change.ops.push(JsonOp {
                        content: JsonOpContent::Text(TextOp::Delete { pos, len, start_id }),
                        container: op.container.clone(),
                        counter,
                    });
                    counter += count;
                    pos += len.min(0);
                }
            }
        }
        let status = new.import_json_updates(lost).map_err(invalid)?;
        if status.pending.is_some() {
            return Err(invalid("what a server lost could not be written again"));
        }
        new.export(ExportMode::Snapshot).map(Some).map_err(invalid)
    }

    /// Notes in this file what is being merged, so an update that ends the program is not merged
    /// again as soon as it starts. Reads what the last run left there.
    pub(crate) fn note_in(&mut self, file: PathBuf) {
        self.trying.open(file);
    }

    /// Whether changes had to wait since this was last asked, as the program ended with them.
    pub(crate) fn put_off(&mut self) -> bool {
        self.trying.put_off()
    }

    /// Cuts changes of a text into pieces of about `limit` bytes at most, each one after what it
    /// builds on. `doc` is the document with the changes in it.
    pub(crate) fn cut(
        &self,
        doc: &[u8],
        changes: &[u8],
        limit: usize,
    ) -> knode_format::Result<Vec<Vec<u8>>> {
        let all = Doc::new();
        all.detach();
        all.import(doc).map_err(invalid)?;
        let meta = LoroDoc::decode_import_blob_meta(changes, false).map_err(invalid)?;
        let mut runs = Vec::new();
        for (peer, end) in meta.partial_end_vv.iter() {
            let mut at = meta.partial_start_vv.get(peer).copied().unwrap_or(0);
            while at < *end {
                let change = all
                    .get_change(ID::new(*peer, at))
                    .ok_or_else(|| invalid("a change is not in its document"))?;
                let first = change.id.counter;
                let to = (first + change.len as i32).min(*end);
                let clock = change.lamport + (at - first) as u32;
                runs.push((clock, IdSpan::new(*peer, at, to)));
                at = to;
            }
        }
        // What a change builds on has a lower clock.
        runs.sort_by_key(|(clock, span)| (*clock, span.peer));
        let mut out = Vec::new();
        let mut piece = Vec::new();
        let mut room = limit as i32 / 2;
        for (_, span) in runs {
            let mut at = span.counter.start;
            while at < span.counter.end {
                let to = at.saturating_add(room).min(span.counter.end);
                piece.push(IdSpan::new(span.peer, at, to));
                room -= to - at;
                at = to;
                if room <= 0 {
                    export(&all, std::mem::take(&mut piece), limit, &mut out)?;
                    room = limit as i32 / 2;
                }
            }
        }
        if !piece.is_empty() {
            export(&all, piece, limit, &mut out)?;
        }
        Ok(out)
    }

    fn load(&self, doc: Option<&[u8]>) -> knode_format::Result<Doc> {
        let loaded = Doc::new();
        if let Some(doc) = doc {
            loaded.import(doc).map_err(invalid)?;
        }
        Ok(loaded)
    }
}

/// Writes some operations out, in halves while they are too many bytes.
fn export(
    doc: &LoroDoc,
    mut spans: Vec<IdSpan>,
    limit: usize,
    out: &mut Vec<Vec<u8>>,
) -> knode_format::Result<()> {
    let bytes = doc
        .export(ExportMode::updates_in_range(spans.clone()))
        .map_err(invalid)?;
    let count: i32 = spans.iter().map(|s| s.counter.end - s.counter.start).sum();
    if bytes.len() <= limit || count < 2 {
        out.push(bytes);
        return Ok(());
    }
    let mut left = count / 2;
    let mut first = Vec::new();
    while left > 0 {
        let span = spans.remove(0);
        let to = (span.counter.start + left).min(span.counter.end);
        left -= to - span.counter.start;
        first.push(IdSpan::new(span.peer, span.counter.start, to));
        if to < span.counter.end {
            spans.insert(0, IdSpan::new(span.peer, to, span.counter.end));
        }
    }
    export(doc, first, limit, out)?;
    export(doc, spans, limit, out)
}

/// Merges many operations, a few at a time. The time Loro takes to bring in one long insertion
/// grows with the square of its length: seconds for a megabyte, and milliseconds in pieces.
/// Returns whether nothing they build on is missing.
fn merge_in_pieces(
    doc: &LoroDoc,
    old: Option<&[u8]>,
    changes: &[u8],
) -> knode_format::Result<bool> {
    // Only the operations, without the text they make.
    let all = Doc::new();
    all.detach();
    for part in old.into_iter().chain([changes]) {
        if all.import(part).map_err(invalid)?.pending.is_some() {
            return Ok(false);
        }
    }
    let (have, want) = (doc.oplog_vv(), all.oplog_vv());
    for (peer, end) in want.iter() {
        let mut at = have.get(peer).copied().unwrap_or(0);
        while at < *end {
            let to = at.saturating_add(PIECE).min(*end);
            let piece = ExportMode::updates_in_range(vec![IdSpan::new(*peer, at, to)]);
            // A piece that builds on one of another author waits for it inside the document.
            doc.import(&all.export(piece).map_err(invalid)?)
                .map_err(invalid)?;
            at = to;
        }
    }
    if doc.oplog_vv() != want {
        doc.import(changes).map_err(invalid)?;
    }
    Ok(true)
}

/// The same as [`Bodies`], for documents that Loro can read.
impl LoroBodies {
    fn edit_text(
        &mut self,
        doc: Option<&[u8]>,
        text: &str,
    ) -> knode_format::Result<Option<(Vec<u8>, Vec<u8>)>> {
        let new = doc.is_none();
        let doc = self.load(doc)?;
        let body = doc.get_text(BODY);
        if !new && body.to_string() == text {
            return Ok(None);
        }
        let before = doc.oplog_vv();
        let mine = before
            .iter()
            .find(|(peer, end)| self.ends.get(peer) == Some(end));
        let peer = mine.map(|(peer, _)| *peer);
        // Without one, the document goes on with the random peer it was loaded with.
        if let Some(peer) = peer.or_else(|| self.new_peer(&before)) {
            doc.set_peer_id(peer).map_err(invalid)?;
        }
        set_text(&body, text).map_err(invalid)?;
        doc.commit();
        let peer = doc.peer_id();
        if let Some(end) = doc.oplog_vv().get(&peer) {
            self.ends.insert(peer, *end);
        }
        let changes = doc.export(ExportMode::updates(&before)).map_err(invalid)?;
        let all = doc.export(ExportMode::Snapshot).map_err(invalid)?;
        Ok(Some((all, changes)))
    }

    fn start_text(&self, seed: &str, text: &str) -> knode_format::Result<Vec<u8>> {
        let doc = Doc::new();
        // The peer stands for the note and its text, so it never makes two different operations.
        let hash = Sha256::digest(seed.as_bytes());
        let peer = hash[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b));
        doc.set_peer_id(peer.min(u64::MAX - 1)).map_err(invalid)?;
        doc.get_text(BODY).insert(0, text).map_err(invalid)?;
        doc.commit();
        doc.export(ExportMode::Snapshot).map_err(invalid)
    }

    /// Merges changes that [`gate::checked`] let through.
    fn merge_checked(
        &self,
        old: Option<&[u8]>,
        changes: &[u8],
    ) -> knode_format::Result<Option<Vec<u8>>> {
        let doc = self.load(old)?;
        if changes.len() <= BIG_CHANGE {
            if doc.import(changes).map_err(invalid)?.pending.is_some() {
                return Ok(None);
            }
        } else if !merge_in_pieces(&doc, old, changes)? {
            return Ok(None);
        }
        let whole = doc.export(ExportMode::Snapshot).map_err(invalid)?;
        // One that cannot be opened again would take the note with it.
        if self.load(Some(&whole))?.get_text(BODY).to_string() != doc.get_text(BODY).to_string() {
            return Err(invalid("the document is not the same once it is saved"));
        }
        Ok(Some(whole))
    }
}

impl Bodies for LoroBodies {
    fn edit(
        &mut self,
        doc: Option<&[u8]>,
        text: &str,
    ) -> knode_format::Result<Option<(Vec<u8>, Vec<u8>)>> {
        guarded(|| self.edit_text(doc, text))
    }

    fn start(&mut self, seed: &str, text: &str) -> knode_format::Result<Vec<u8>> {
        guarded(|| self.start_text(seed, text))
    }

    fn merge(
        &mut self,
        doc: Option<&[u8]>,
        changes: &[u8],
    ) -> knode_format::Result<Option<Vec<u8>>> {
        let name = Trying::name(changes);
        self.later = false;
        match self.trying.start(&name) {
            Turn::Now => {}
            // As one that builds on changes that are not here: it stays, and others go on.
            Turn::Later => {
                self.later = true;
                return Ok(None);
            }
            Turn::Never => {
                let why = "Knode ended each time it merged a change to a text: it is left out here";
                self.left_out.push(why.into());
                return Err(invalid(why));
            }
        }
        // One Knode does not make is left out by every device. Any other may be honest.
        let mut honest = false;
        let merged = guarded(|| {
            let changes = gate::checked(changes).map_err(invalid)?;
            honest = true;
            if !self.others.0.is_empty() {
                let known = doc.map(ends_of).transpose()?.unwrap_or_default();
                let new = |(peer, end): (&u64, &i32)| {
                    self.others.have(*peer) && known.get(peer).is_none_or(|had| had < end)
                };
                if ends_of(&changes)?.iter().any(new) {
                    return Ok(None);
                }
            }
            self.merge_checked(doc, &changes)
        });
        self.trying.end(&name);
        if let (true, Err(e)) = (honest, &merged) {
            self.left_out
                .push(format!("a change to a text could not be merged here: {e}"));
        }
        merged
    }

    fn may_hold(&self) -> bool {
        self.holds && !self.later
    }

    fn text(&mut self, doc: &[u8]) -> knode_format::Result<String> {
        guarded(|| Ok(self.load(Some(doc))?.get_text(BODY).to_string()))
    }

    fn version(&mut self, doc: &[u8]) -> knode_format::Result<String> {
        guarded(|| {
            // Only the head of the document, without its text.
            let meta = LoroDoc::decode_import_blob_meta(doc, false).map_err(invalid)?;
            Ok(BASE64.encode(meta.partial_end_vv.encode()))
        })
    }

    fn has_seen(&self, seen: &str, version: &str) -> bool {
        let read = |text: &str| VersionVector::decode(&BASE64.decode(text).ok()?).ok();
        matches!((read(seen), read(version)), (Some(seen), Some(version)) if seen.includes_vv(&version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_made_again_never_repeats_an_operation() {
        let mut ada = LoroBodies::default();
        let start = ada.start("note", "Start.").unwrap();
        let (one, first) = ada.edit(Some(&start), "Start. One.").unwrap().unwrap();
        let (one, second) = ada.edit(Some(&one), "Start. One. Two.").unwrap().unwrap();
        let peers = |doc: &[u8]| ada.load(Some(doc)).unwrap().oplog_vv().len();
        assert_eq!(peers(&one), 2, "one peer goes on in its document");
        let (other, third) = ada.edit(Some(&start), "Start. 3.").unwrap().unwrap();
        let (seen, last) = (ada.version(&one).unwrap(), ada.version(&other).unwrap());
        assert!(!ada.has_seen(&seen, &last) && !ada.has_seen(&last, &seen));
        let all = [&first, &second, &third].iter().fold(start, |doc, part| {
            ada.merge(Some(&doc), part).unwrap().unwrap()
        });
        let text = ada.text(&all).unwrap();
        assert!(text.contains("One. Two.") && text.contains('3'), "{text}");
        let whole = ada.version(&all).unwrap();
        assert!(ada.has_seen(&whole, &last));
    }

    /// Who has only part of what was lost, and who wrote it, make the same of it.
    #[test]
    fn what_was_lost_is_the_same_whoever_writes_it_again() {
        let owned = Others::all(["ada", "grace", "vera"]);
        let (mut ada, mut grace) = (LoroBodies::of("ada"), LoroBodies::of("grace"));
        let edit = |who: &mut LoroBodies, doc: &[u8], text: &str| {
            who.edit(Some(doc), text).unwrap().unwrap().0
        };
        let start = ada.edit(None, "One. Two. Three. Four.").unwrap().unwrap().0;
        let known = ends_of(&start).unwrap();
        // It takes out text of before and after, and a colleague goes on from there.
        let one = edit(&mut ada, &start, "One. Two. Three. Four. Lost words. More.");
        let two = edit(&mut ada, &one, "One. Two. Three. More.");
        let three = edit(&mut grace, &two, "One. Two. GRACE. Three. More.");
        let four = edit(&mut ada, &three, "One. GRACE. Three. More. End.");
        let merged = [&one, &two, &three, &four].map(|doc| {
            let new = grace.renamed("note", doc, &known, &owned).unwrap();
            assert_eq!(grace.text(&new).unwrap(), ada.text(doc).unwrap());
            let peers = |doc: &[u8]| ends_of(doc).unwrap();
            let lost =
                |(peer, end): (&u64, &i32)| owned.have(*peer) && known.get(peer) != Some(end);
            assert!(!peers(&new).iter().any(lost), "nothing of anyone is left");
            assert_eq!(grace.renamed("note", &new, &known, &owned), None);
            new
        });
        for order in [[0, 1, 2, 3], [3, 2, 1, 0], [1, 3, 0, 2]] {
            let mut all = start.clone();
            for n in order {
                all = grace.merge(Some(&all), &merged[n]).unwrap().unwrap();
            }
            assert_eq!(grace.text(&all).unwrap(), "One. GRACE. Three. More. End.");
        }
        // Nothing of the document was left.
        let none = VersionVector::default();
        let (new, other) = [&one, &four]
            .map(|doc| grace.renamed("note", doc, &none, &owned).unwrap())
            .into();
        let all = grace.merge(Some(&new), &other).unwrap().unwrap();
        assert_eq!(grace.text(&all).unwrap(), "One. GRACE. Three. More. End.");
    }

    /// Text taken out backwards, as with the delete key, from after the loss to before it.
    #[test]
    fn a_deletion_across_the_loss_is_cut_in_two() {
        let mut bodies = LoroBodies::default();
        let owned = Others::all(["ada", "grace"]);
        for backwards in [true, false] {
            let doc = LoroDoc::new();
            doc.set_peer_id(peer_of(mark_of("ada"), 7 << 4)).unwrap();
            let text = doc.get_text(BODY);
            text.insert(0, "abcdef").unwrap();
            doc.commit();
            let known = doc.oplog_vv();
            text.insert(6, "ghijkl").unwrap();
            doc.commit();
            if backwards {
                for at in (3..9).rev() {
                    text.delete(at, 1).unwrap();
                }
            } else {
                text.delete(3, 6).unwrap();
            }
            text.insert(3, "-").unwrap();
            doc.commit();
            let doc = doc.export(ExportMode::Snapshot).unwrap();
            let new = bodies.renamed("note", &doc, &known, &owned);
            let new = bodies.load(new.as_deref()).unwrap();
            assert_eq!(new.get_text(BODY).to_string(), "abc-jkl");
        }
    }

    #[test]
    fn a_big_change_is_merged_in_pieces_and_is_the_same() {
        let (mut ada, mut grace) = (LoroBodies::default(), LoroBodies::default());
        let long =
            |word: &str| -> String { (0..30_000).map(|n| format!("{word} {n}\n")).collect() };
        let start = ada.start("note", "Start.\n").unwrap();
        let (one, first) = ada.edit(Some(&start), &long("ada")).unwrap().unwrap();
        // Grace goes on from it, and Ada from what Grace wrote.
        let two = grace.merge(Some(&start), &first).unwrap().unwrap();
        assert_eq!(grace.text(&two).unwrap(), long("ada"));
        let both = format!("{}{}", long("ada"), long("grace"));
        let (_, second) = grace.edit(Some(&two), &both).unwrap().unwrap();
        assert!(second.len() > BIG_CHANGE);
        let merged = ada.merge(Some(&one), &second).unwrap().unwrap();
        assert_eq!(ada.text(&merged).unwrap(), both);
        let (_, third) = ada.edit(Some(&merged), &long("end")).unwrap().unwrap();
        assert_eq!(
            grace.merge(Some(&start), &third).unwrap(),
            None,
            "it lacks two"
        );
        assert_eq!(grace.merge(None, &second).unwrap(), None);
        // Everything at once, by several authors.
        let last = ada.merge(Some(&merged), &third).unwrap().unwrap();
        let whole = ada.load(Some(&last)).unwrap();
        let updates = whole.export(ExportMode::all_updates()).unwrap();
        let fresh = grace.merge(None, &updates).unwrap().unwrap();
        assert_eq!(grace.text(&fresh).unwrap(), long("end"));
    }

    /// Writes, merges and a server that loses the end of what it had, at random, by two devices of
    /// one person and two of others. Whoever writes it again and in whichever order it is merged,
    /// the text is the one there was.
    #[test]
    fn what_was_lost_reads_the_same_when_it_is_written_again() {
        let runs = std::env::var("KNODE_SYNC_SEEDS").map_or(300_u64, |r| r.parse().unwrap_or(300));
        for seed in 1..=runs {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut random = |n: usize| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 11) as usize % n
            };
            let names = ["ada", "ada", "grace", "vera"];
            let owned = Others::all(["ada", "grace", "vera"]);
            let mut bodies = LoroBodies::default();
            let mut who = names.map(LoroBodies::of);
            let start = bodies.start("note", "Start of it.").unwrap();
            let mut docs = vec![start.clone(); names.len()];
            let mut server = start;
            let mut known = None;
            let steps = 10 + random(30);
            let loss = 1 + random(steps - 1);
            for step in 0..steps {
                if step == loss {
                    known = Some(ends_of(&server).unwrap());
                }
                let w = random(names.len());
                if random(3) == 0 {
                    if known.is_none() {
                        server = bodies.merge(Some(&server), &docs[w]).unwrap().unwrap();
                        docs[w] = server.clone();
                    } else {
                        let other = docs[random(names.len())].clone();
                        docs[w] = bodies.merge(Some(&docs[w]), &other).unwrap().unwrap();
                    }
                    continue;
                }
                let mut text: Vec<char> = bodies.text(&docs[w]).unwrap().chars().collect();
                let mut at = match random(3) {
                    0 => text.len(),
                    _ => random(text.len() + 1),
                };
                if random(3) == 0 {
                    text.drain(at..(at + 1 + random(6)).min(text.len()));
                    at = at.min(text.len());
                }
                let first = 0x4E00 + 8 * step as u32;
                let word = (0..1 + random(5) as u32).map(|n| char::from_u32(first + n).unwrap());
                text.splice(at..at, word.collect::<Vec<_>>());
                let text: String = text.into_iter().collect();
                if let Some((doc, _)) = who[w].edit(Some(&docs[w]), &text).unwrap() {
                    docs[w] = doc;
                }
            }
            let known = known.unwrap();
            let mut whole = server.clone();
            for doc in &docs {
                whole = bodies.merge(Some(&whole), doc).unwrap().unwrap();
            }
            let was = bodies.text(&whole).unwrap();
            let mut again = vec![server];
            for doc in &docs {
                let new = bodies.renamed("note", doc, &known, &owned);
                assert_eq!(bodies.take_left_out(), Vec::<String>::new(), "seed {seed}");
                let new = new.unwrap_or_else(|| doc.clone());
                let same = bodies.text(&new).unwrap() == bodies.text(doc).unwrap();
                assert!(same, "seed {seed}: the text of a device changed");
                again.push(new);
            }
            for _ in 0..3 {
                let mut left = again.clone();
                let mut all = None;
                while !left.is_empty() {
                    let doc = left.remove(random(left.len()));
                    all = bodies.merge(all.as_deref(), &doc).unwrap().or(all);
                }
                assert_eq!(bodies.text(&all.unwrap()).unwrap(), was, "seed {seed}");
            }
        }
    }
}

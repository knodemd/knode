//! Node bodies as Loro documents, for the replicated state of a space.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::Bodies;
use loro::event::Diff;
use loro::{ExportMode, ID, IdSpan, LoroDoc, TextDelta, VersionVector};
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

/// How many characters what was added to a text must have to know it again by itself, and next to
/// where it was added.
const KNOWN_ALONE: usize = 12;
const KNOWN_BESIDE: usize = 4;

/// The first half of the Loro peers an account writes with. The second half is random. So whose a
/// peer is can be told wherever its operations come from, also from a snapshot.
pub(crate) fn mark_of(account: &str) -> u32 {
    let hash = Sha256::digest(format!("knode-peer-v1\0{account}").as_bytes());
    u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]])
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

    /// Whether a peer is of one of them.
    fn have(&self, peer: u64) -> bool {
        self.0.contains(&((peer >> 32) as u32))
    }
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
        let mark = u64::from(self.mine?) << 32;
        loop {
            let random = ulid::Ulid::generate().random() as u32;
            let peer = mark | u64::from(random);
            if peer != u64::MAX && before.get(&peer).is_none() && !self.ends.contains_key(&peer) {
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

    /// The document with only what is `known`, when it has more of `others`; without any text,
    /// when nothing of it is known.
    pub(crate) fn only_known(
        &self,
        doc: &[u8],
        known: &VersionVector,
        others: &Others,
    ) -> knode_format::Result<Option<Option<Vec<u8>>>> {
        guarded(|| {
            let ends = ends_of(doc)?;
            let known_of = |peer: &u64| known.get(peer).copied().unwrap_or(0);
            if !ends
                .iter()
                .any(|(peer, end)| others.have(*peer) && known_of(peer) < *end)
            {
                return Ok(None);
            }
            let doc = self.load(Some(doc))?;
            let part = self.part_of(&doc, |peer, end| known_of(peer).min(end))?;
            Ok(Some(part.map(|(bytes, _)| bytes)))
        })
    }

    /// A document that has more of `others` than what is `known`, as two parts for whoever may not
    /// bring that: what can be read without it, if anything, and the rest of what is not of
    /// `others`, which waits for it. `None` when it has nothing else of them.
    #[allow(clippy::type_complexity)]
    pub(crate) fn without_lost(
        &self,
        doc: &[u8],
        known: &VersionVector,
        others: &Others,
    ) -> knode_format::Result<Option<(Option<Vec<u8>>, Option<Vec<u8>>)>> {
        guarded(|| {
            let ends = ends_of(doc)?;
            let may = |peer: &u64, end: i32| match others.have(*peer) {
                true => known.get(peer).copied().unwrap_or(0).min(end),
                false => end,
            };
            if ends.iter().all(|(peer, end)| may(peer, *end) == *end) {
                return Ok(None);
            }
            let doc = self.load(Some(doc))?;
            let (part, has) = self.part_of(&doc, may)?.unzip();
            let has = has.unwrap_or_default();
            let rest: Vec<_> = ends
                .iter()
                .filter(|(peer, _)| !others.have(**peer))
                .map(|(peer, end)| IdSpan::new(*peer, has.get(peer).copied().unwrap_or(0), *end))
                .filter(|span| span.counter.start < span.counter.end)
                .collect();
            let rest = (!rest.is_empty())
                .then(|| doc.export(ExportMode::updates_in_range(rest)))
                .transpose()
                .map_err(invalid)?;
            Ok(Some((part, rest)))
        })
    }

    /// A document with the operations of each peer up to `to`, but not those that build on one
    /// that is left out, and how far each goes in it. `None` when nothing is left.
    fn part_of(
        &self,
        doc: &LoroDoc,
        to: impl Fn(&u64, i32) -> i32,
    ) -> knode_format::Result<Option<(Vec<u8>, VersionVector)>> {
        let spans: Vec<_> = doc
            .oplog_vv()
            .iter()
            .map(|(peer, end)| IdSpan::new(*peer, 0, to(peer, *end)))
            .filter(|span| span.counter.end > 0)
            .collect();
        if spans.is_empty() {
            return Ok(None);
        }
        let part = doc
            .export(ExportMode::updates_in_range(spans))
            .map_err(invalid)?;
        let part = self.load(Some(&part))?;
        let has = part.oplog_vv();
        if has.iter().all(|(_, end)| *end == 0) {
            return Ok(None);
        }
        let bytes = part.export(ExportMode::Snapshot).map_err(invalid)?;
        Ok(Some((bytes, has)))
    }

    /// The text of a document with what `text` changes in it, but without what was added there and
    /// the document has already: someone else wrote it again.
    pub(crate) fn text_with_missing(&self, doc: &[u8], text: &str) -> knode_format::Result<String> {
        guarded(|| {
            let doc = self.load(Some(doc))?;
            let body = doc.get_text(BODY);
            let old = body.to_string();
            let before = doc.state_frontiers();
            set_text(&body, text).map_err(invalid)?;
            doc.commit();
            let after = doc.state_frontiers();
            let old_chars: Vec<char> = old.chars().collect();
            let (mut out, mut at) = (String::new(), 0);
            for (_, diff) in doc.diff(&before, &after).map_err(invalid)?.iter() {
                let Diff::Text(parts) = diff else { continue };
                for part in parts {
                    match part {
                        TextDelta::Retain { retain, .. } => {
                            let to = (at + retain).min(old_chars.len());
                            out.extend(&old_chars[at..to]);
                            at = to;
                        }
                        TextDelta::Delete { delete } => at = (at + delete).min(old_chars.len()),
                        TextDelta::Insert { insert, .. } => {
                            if !has_already(&old, &old_chars, at, insert) {
                                out.push_str(insert);
                            }
                        }
                    }
                }
            }
            out.extend(&old_chars[at..]);
            Ok(out)
        })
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

/// Whether a text has what would be added to it at `at`: anywhere, or just before or after when it
/// is short. What is too short to tell is taken as new.
fn has_already(text: &str, chars: &[char], at: usize, added: &str) -> bool {
    let words = added.trim();
    if words.chars().count() >= KNOWN_ALONE {
        return text.contains(words);
    }
    let added: Vec<char> = added.chars().collect();
    let known = words.chars().count() >= KNOWN_BESIDE && words.chars().any(char::is_alphabetic);
    known && (chars[..at].ends_with(&added) || chars[at..].starts_with(&added))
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
}

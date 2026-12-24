//! Node bodies as Loro documents, for the replicated state of a space.

use std::collections::HashMap;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use knode_format::replica::Bodies;
use loro::{ExportMode, ID, IdSpan, LoroDoc, VersionVector};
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
}

fn invalid(e: impl std::fmt::Display) -> knode_format::Error {
    knode_format::Error::Invalid(format!("Loro: {e}"))
}

impl LoroBodies {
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
        // Without one, the document goes on with the random peer it was loaded with.
        if let Some((peer, _)) = mine {
            doc.set_peer_id(*peer).map_err(invalid)?;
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
        match self.trying.start(&name) {
            Turn::Now => {}
            // As one that builds on changes that are not here: it stays, and others go on.
            Turn::Later => return Ok(None),
            Turn::Never => {
                return Err(invalid(
                    "the program ended each time it merged these changes",
                ));
            }
        }
        let merged = guarded(|| {
            let changes = gate::checked(changes).map_err(invalid)?;
            self.merge_checked(doc, &changes)
        });
        self.trying.end(&name);
        merged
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

//! Node bodies as Loro documents, for the replicated state of a space.

use knode_format::replica::Bodies;
use loro::{ExportMode, IdSpan, LoroDoc};
use sha2::{Digest, Sha256};

use crate::{BODY, set_text};

/// Changes of more bytes than this are merged in pieces.
const BIG_CHANGE: usize = 64 * 1024;
/// How many operations, one for each character, a piece has.
const PIECE: i32 = 16 * 1024;

/// Merges bodies with Loro. One per program run: it edits as a new random Loro peer, so a space
/// put back from an old copy never repeats an operation.
#[derive(Debug)]
pub struct LoroBodies {
    peer: u64,
}

impl Default for LoroBodies {
    fn default() -> Self {
        LoroBodies {
            peer: LoroDoc::new().peer_id(),
        }
    }
}

fn invalid(e: impl std::fmt::Display) -> knode_format::Error {
    knode_format::Error::Invalid(format!("Loro: {e}"))
}

impl LoroBodies {
    fn load(&self, doc: Option<&[u8]>) -> knode_format::Result<LoroDoc> {
        let loaded = LoroDoc::new();
        if let Some(doc) = doc {
            loaded.import(doc).map_err(invalid)?;
        }
        Ok(loaded)
    }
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
    let all = LoroDoc::new();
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

impl Bodies for LoroBodies {
    fn edit(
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
        doc.set_peer_id(self.peer).map_err(invalid)?;
        let before = doc.oplog_vv();
        set_text(&body, text).map_err(invalid)?;
        doc.commit();
        let changes = doc.export(ExportMode::updates(&before)).map_err(invalid)?;
        let all = doc.export(ExportMode::Snapshot).map_err(invalid)?;
        Ok(Some((all, changes)))
    }

    fn start(&mut self, seed: &str, text: &str) -> knode_format::Result<Vec<u8>> {
        let doc = LoroDoc::new();
        // The peer stands for the note and its text, so it never makes two different operations.
        let hash = Sha256::digest(seed.as_bytes());
        let peer = hash[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b));
        doc.set_peer_id(peer.min(u64::MAX - 1)).map_err(invalid)?;
        doc.get_text(BODY).insert(0, text).map_err(invalid)?;
        doc.commit();
        doc.export(ExportMode::Snapshot).map_err(invalid)
    }

    fn merge(
        &mut self,
        doc: Option<&[u8]>,
        changes: &[u8],
    ) -> knode_format::Result<Option<Vec<u8>>> {
        let old = doc;
        let doc = self.load(old)?;
        if changes.len() <= BIG_CHANGE {
            if doc.import(changes).map_err(invalid)?.pending.is_some() {
                return Ok(None);
            }
        } else if !merge_in_pieces(&doc, old, changes)? {
            return Ok(None);
        }
        doc.export(ExportMode::Snapshot).map(Some).map_err(invalid)
    }

    fn text(&mut self, doc: &[u8]) -> knode_format::Result<String> {
        Ok(self.load(Some(doc))?.get_text(BODY).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

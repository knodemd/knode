//! Node bodies as Loro documents, for the replicated state of a space.

use knode_format::replica::Bodies;
use loro::{ExportMode, LoroDoc};

use crate::{BODY, set_text};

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

    fn merge(&mut self, doc: Option<&[u8]>, changes: &[u8]) -> knode_format::Result<Vec<u8>> {
        let doc = self.load(doc)?;
        doc.import(changes).map_err(invalid)?;
        doc.export(ExportMode::Snapshot).map_err(invalid)
    }

    fn text(&mut self, doc: &[u8]) -> knode_format::Result<String> {
        Ok(self.load(Some(doc))?.get_text(BODY).to_string())
    }
}

//! What the conformance suite of the format asks of this crate (`tests/conformance.rs`), as the
//! service itself answers it. Nothing else uses it.

use std::collections::BTreeSet;
use std::path::Path;

use knode_format::{GrantLevel, Provenance, Result, Space};

/// The ids of the spaces a conversation held in `project` and read from `file` goes to (15.5).
pub fn destinations<'a>(
    spaces: impl IntoIterator<Item = &'a Space>,
    default: Option<String>,
    project: &Path,
    file: &Path,
) -> Result<Vec<String>> {
    crate::capture::destinations(spaces, default, project, file)
}

/// Makes the conversations of project folders part of their project (15.5).
pub fn file_conversations(space: &mut Space, by: &Provenance) -> Result<()> {
    crate::spaces::link_conversations(space, &BTreeSet::new(), by).map(drop)
}

/// Whether a path matches a pattern of a folder's rules (15.4).
pub fn matches(pattern: &str, path: &str) -> bool {
    crate::spaces::glob(pattern, path)
}

/// What an agent with this id and key may do in the space (16.6).
pub fn level(space: &Space, agent: &str, fingerprint: &str) -> Result<GrantLevel> {
    crate::auth::level_by_key(space, agent, fingerprint)
}

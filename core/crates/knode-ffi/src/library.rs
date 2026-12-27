//! Tags, titles and deleted notes: what an app needs to browse a space on its own, without Knode
//! Service.

use knode_format as format;

use crate::{KnodeSpace, Node, NodeSummary, Provenance, RecentNode, Result, excerpt, parse_id};

/// A tag in use.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagCount {
    /// The tag, lower case, without `#`.
    pub tag: String,
    /// How many nodes have it.
    pub nodes: u64,
}

/// The nodes of a list that are not in the space any more.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct GoneNodes {
    /// Those that may come back: deleted, or moved to another space.
    pub deleted: Vec<String>,
    /// Those a person erased for good, here or on another device.
    pub erased: Vec<String>,
}

/// A node that was deleted and can be brought back.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeletedNode {
    /// The node id, a ULID.
    pub id: String,
    /// Its title when it was deleted.
    pub title: String,
    /// What it was, such as `note`.
    pub kind: String,
    /// When it was deleted, in Unix milliseconds.
    pub deleted_at: i64,
    /// The change that deleted it.
    pub change: i64,
    /// Its last version: `restore` takes it and brings the node back.
    pub version: i64,
    /// When it goes by itself, in Unix milliseconds, for the copy of a note erased for good on
    /// another device. Any other deleted node stays until a person erases it.
    pub until: Option<i64>,
    /// Whether the person may erase it for good.
    pub may_erase: bool,
}

#[uniffi::export]
impl KnodeSpace {
    /// Creates a project: a node of kind `project` that other nodes can be part of.
    pub fn create_project(&self, title: String, by: Provenance) -> Result<Node> {
        let new = format::NewNode::note(title, "").with_kind(format::kinds::PROJECT);
        Ok(self.lock().create_node(new, &by.into())?.into())
    }

    /// Every tag in use and how many nodes have it, by name.
    pub fn tags(&self) -> Result<Vec<TagCount>> {
        let tags = self.lock().tags()?;
        Ok(tags
            .into_iter()
            .map(|(tag, nodes)| TagCount { tag, nodes })
            .collect())
    }

    /// The nodes with this tag, most recently changed first.
    pub fn tagged(&self, tag: String, limit: u32) -> Result<Vec<RecentNode>> {
        let space = self.lock();
        space
            .tagged(&tag, limit as usize)?
            .into_iter()
            .map(|summary| {
                let excerpt = space
                    .get_node(&summary.id)?
                    .map(|node| excerpt(&node.title, &node.body))
                    .unwrap_or_default();
                Ok(RecentNode {
                    node: summary.into(),
                    excerpt,
                })
            })
            .collect()
    }

    /// Replaces the tags of a node and returns it as it is now. A tag is one word; `#` and
    /// capitals are taken off.
    pub fn set_tags(&self, id: String, tags: Vec<String>, by: Provenance) -> Result<Node> {
        let id = parse_id(&id)?;
        let update = format::NodeUpdate {
            tags: Some(tags),
            ..Default::default()
        };
        Ok(self.lock().update_node(&id, update, &by.into())?.into())
    }

    /// The nodes with this title, without regard to case, oldest first: a `[[link]]` with this
    /// title points at the first one.
    pub fn find_by_title(&self, title: String) -> Result<Vec<NodeSummary>> {
        let nodes = self.lock().find_by_title(&title)?;
        Ok(nodes.into_iter().map(NodeSummary::from).collect())
    }

    /// Erases a node and every version of it for good, as its person: nothing brings it back. If
    /// the space syncs, the other devices move their copy to Recently Deleted for 30 days. Only if
    /// it is still in Recently Deleted with this `version`, the one `deleted_nodes` gave.
    pub fn purge(&self, id: String, version: i64, by: Provenance) -> Result<()> {
        let id = parse_id(&id)?;
        self.lock().purge_deleted(&id, version, &by.into())?;
        Ok(())
    }

    /// The nodes that are deleted and can be brought back, most recently deleted first.
    pub fn deleted_nodes(&self, limit: u32) -> Result<Vec<DeletedNode>> {
        let nodes = self.lock().deleted_nodes(limit as usize)?;
        Ok(nodes
            .into_iter()
            .map(|n| DeletedNode {
                id: n.id.to_string(),
                title: n.title,
                kind: n.kind,
                deleted_at: n.deleted_at.as_millis(),
                change: n.change,
                version: n.version,
                until: n.until.map(|at| at.as_millis()),
                may_erase: n.may_erase,
            })
            .collect())
    }

    /// Which of these nodes are not in the space any more, as those a link shows. An id that is
    /// not one is left out.
    pub fn gone(&self, ids: Vec<String>) -> Result<GoneNodes> {
        let ids: Vec<_> = ids.iter().filter_map(|id| id.parse().ok()).collect();
        let gone = self.lock().gone(&ids)?;
        let text = |ids: Vec<format::NodeId>| ids.iter().map(ToString::to_string).collect();
        Ok(GoneNodes {
            deleted: text(gone.deleted),
            erased: text(gone.erased),
        })
    }
}

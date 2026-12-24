//! Read and write `.knode` spaces from Swift and JavaScript.
//!
//! A small, typed layer over [`knode_format`], which has the whole format. The Swift package calls
//! it through UniFFI (the `swift` feature) and the npm package as WebAssembly ([`json`]). The apps
//! of Knode use `knode-ffi` instead, which changes with them.
//!
//! ```
//! use knode_bindings::{Author, NewNode, Space};
//!
//! # let dir = tempfile::tempdir().unwrap();
//! # let path = dir.path().join("Garden.knode").display().to_string();
//! let space = Space::create(path, "Garden".into())?;
//! let ada = Author::person("Ada");
//! let node = space.create_node(NewNode::note("Beds", "Tomato and [[Basil]]."), ada)?;
//! assert_eq!(space.search("tom".into(), 10)?[0].id, node.id);
//! # Ok::<(), knode_bindings::KnodeError>(())
//! ```

#![warn(missing_docs)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use knode_format as format;
use serde::{Deserialize, Serialize};

pub mod json;

#[cfg(feature = "swift")]
uniffi::setup_scaffolding!();

/// Everything that can go wrong.
#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "swift", derive(uniffi::Error))]
pub enum KnodeError {
    /// The path is not a `.knode` package, or one is already there.
    #[error("{reason}")]
    NotASpace {
        /// What is wrong.
        reason: String,
    },
    /// The space was written by a newer version of the format, or its files do not agree.
    #[error("{reason}")]
    Unsupported {
        /// What is wrong.
        reason: String,
    },
    /// No node has this id.
    #[error("{reason}")]
    NotFound {
        /// What is missing.
        reason: String,
    },
    /// A value breaks a rule of the format, such as an empty title.
    #[error("{reason}")]
    Invalid {
        /// What is wrong.
        reason: String,
    },
    /// A file or the database could not be read or written.
    #[error("{reason}")]
    Storage {
        /// What went wrong.
        reason: String,
    },
}

impl KnodeError {
    /// A name for the kind of error, for languages without its type.
    pub fn code(&self) -> &'static str {
        match self {
            KnodeError::NotASpace { .. } => "not-a-space",
            KnodeError::Unsupported { .. } => "unsupported",
            KnodeError::NotFound { .. } => "not-found",
            KnodeError::Invalid { .. } => "invalid",
            KnodeError::Storage { .. } => "storage",
        }
    }
}

impl From<format::Error> for KnodeError {
    fn from(error: format::Error) -> Self {
        use format::Error as E;
        let reason = error.to_string();
        match error {
            E::NotASpace(_) | E::AlreadyExists(_) => KnodeError::NotASpace { reason },
            E::UnsupportedFormat { .. } | E::NewerSchema { .. } | E::MismatchedSpace { .. } => {
                KnodeError::Unsupported { reason }
            }
            E::NotFound(_) | E::ChangeNotFound(_) => KnodeError::NotFound { reason },
            E::Io(_) | E::Sqlite(_) | E::Manifest(_) => KnodeError::Storage { reason },
            _ => KnodeError::Invalid { reason },
        }
    }
}

/// The result of every call.
pub type Result<T, E = KnodeError> = std::result::Result<T, E>;

/// Who makes a change: the provenance of the format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct Author {
    /// The name of the person, or the stable, lower-case name of the agent.
    pub name: String,
    /// Whether it is an agent, not a person.
    #[serde(default)]
    #[cfg_attr(feature = "swift", uniffi(default = false))]
    pub agent: bool,
    /// The session of the agent.
    #[serde(default)]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub session: Option<String>,
    /// Where the content comes from: a file, a URL, a project folder.
    #[serde(default)]
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub source: Option<String>,
}

impl Author {
    /// A person.
    pub fn person(name: impl Into<String>) -> Self {
        Author {
            name: name.into(),
            agent: false,
            session: None,
            source: None,
        }
    }
}

impl From<Author> for format::Provenance {
    fn from(author: Author) -> Self {
        format::Provenance {
            kind: if author.agent {
                format::ActorKind::Agent
            } else {
                format::ActorKind::Person
            },
            actor: author.name,
            session: author.session,
            source: author.source,
        }
    }
}

/// A node to create.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct NewNode {
    /// The title. Not empty, without `[`, `]` or `|`.
    pub title: String,
    /// The text, in Markdown.
    #[cfg_attr(feature = "swift", uniffi(default = ""))]
    pub body: String,
    /// The kind; empty for `note`.
    #[cfg_attr(feature = "swift", uniffi(default = ""))]
    pub kind: String,
    /// The tags.
    #[cfg_attr(feature = "swift", uniffi(default = []))]
    pub tags: Vec<String>,
    /// The properties.
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub properties: Option<HashMap<String, String>>,
}

impl NewNode {
    /// A note with a title and a text.
    pub fn note(title: impl Into<String>, body: impl Into<String>) -> Self {
        NewNode {
            title: title.into(),
            body: body.into(),
            ..Default::default()
        }
    }
}

/// What to change in a node. What is absent stays.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct NodeChanges {
    /// A new title. The `[[links]]` that point at the node are rewritten.
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub title: Option<String>,
    /// A new text.
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub body: Option<String>,
    /// Another kind.
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub kind: Option<String>,
    /// All the tags it has from now on.
    #[cfg_attr(feature = "swift", uniffi(default = None))]
    pub tags: Option<Vec<String>>,
}

/// A node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct Node {
    /// Its id, a ULID.
    pub id: String,
    /// Its kind, such as `note`.
    pub kind: String,
    /// Its title.
    pub title: String,
    /// Its text, in Markdown.
    pub body: String,
    /// Its tags, in order.
    pub tags: Vec<String>,
    /// Its properties.
    pub properties: HashMap<String, String>,
    /// When it was created, in milliseconds since 1970.
    pub created_at: i64,
    /// When it last changed.
    pub updated_at: i64,
    /// The name of who created it.
    pub created_by: String,
    /// The name of who last changed it.
    pub updated_by: String,
}

/// A node in a list, without its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct NodeSummary {
    /// Its id.
    pub id: String,
    /// Its kind.
    pub kind: String,
    /// Its title.
    pub title: String,
    /// When it last changed.
    pub updated_at: i64,
    /// In a search, the text around the match, with the words found between `**`. Empty
    /// otherwise.
    pub snippet: String,
}

/// A link of a node, read from that node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct Link {
    /// The kind of link, such as `mentions` or `part-of`.
    pub kind: String,
    /// How it reads from the node: `part of`, or `has part` from the other side.
    pub label: String,
    /// Whether it starts from the node.
    pub outgoing: bool,
    /// The id of the node at the other end.
    pub id: String,
    /// The title of the node at the other end.
    pub title: String,
}

/// A version of a node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct Version {
    /// Its number in the space, to restore it.
    pub number: i64,
    /// `create`, `update` or `delete`.
    pub operation: String,
    /// When.
    pub changed_at: i64,
    /// The name of who made it.
    pub changed_by: String,
    /// The title it had.
    pub title: String,
    /// The text it had.
    pub body: String,
}

/// A `[[link]]` in a text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "swift", derive(uniffi::Record))]
pub struct WikiLink {
    /// What it points at, with its `#heading`.
    pub destination: String,
    /// The text shown instead, if any.
    pub label: Option<String>,
    /// Whether it is written `![[...]]`.
    pub embed: bool,
}

/// The plain text of a Markdown text, as searches read it.
#[cfg_attr(feature = "swift", uniffi::export)]
pub fn plain_text(markdown: String) -> String {
    knode_md::plain_text(&markdown)
}

/// The `[[links]]` of a Markdown text, in order.
#[cfg_attr(feature = "swift", uniffi::export)]
pub fn wiki_links(markdown: String) -> Vec<WikiLink> {
    knode_md::wiki_links(&markdown)
        .into_iter()
        .map(|link| WikiLink {
            destination: link.destination,
            label: link.label,
            embed: link.embed,
        })
        .collect()
}

/// An open `.knode` space. Only one program should write to a space at a time.
#[derive(Debug)]
#[cfg_attr(feature = "swift", derive(uniffi::Object))]
pub struct Space {
    space: Mutex<format::Space>,
}

fn id(text: &str) -> Result<format::NodeId> {
    Ok(format::NodeId::parse(text)?)
}

fn summary(node: format::NodeSummary, snippet: String) -> NodeSummary {
    NodeSummary {
        id: node.id.to_string(),
        kind: node.kind,
        title: node.title,
        updated_at: node.updated_at.as_millis(),
        snippet,
    }
}

impl Space {
    fn lock(&self) -> MutexGuard<'_, format::Space> {
        self.space.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(space: &format::Space, node: format::Node) -> Result<Node> {
        Ok(Node {
            properties: space.properties(&node.id)?.into_iter().collect(),
            id: node.id.to_string(),
            kind: node.kind,
            title: node.title,
            body: node.body,
            tags: node.tags,
            created_at: node.created_at.as_millis(),
            updated_at: node.updated_at.as_millis(),
            created_by: node.created_by.actor,
            updated_by: node.updated_by.actor,
        })
    }
}

#[cfg_attr(feature = "swift", uniffi::export)]
impl Space {
    /// Creates an empty space at `path`, which must end in `.knode` and not exist.
    #[cfg_attr(feature = "swift", uniffi::constructor)]
    pub fn create(path: String, name: String) -> Result<Arc<Self>> {
        let space = Mutex::new(format::Space::create(path, &name)?);
        Ok(Arc::new(Space { space }))
    }

    /// Opens a space. One of an earlier version of the format is brought up to date.
    #[cfg_attr(feature = "swift", uniffi::constructor)]
    pub fn open(path: String) -> Result<Arc<Self>> {
        let space = Mutex::new(format::Space::open(path)?);
        Ok(Arc::new(Space { space }))
    }

    /// The id of the space, which never changes.
    pub fn id(&self) -> String {
        self.lock().manifest().id.clone()
    }

    /// The name of the space.
    pub fn name(&self) -> String {
        self.lock().manifest().name.clone()
    }

    /// How many nodes it has.
    pub fn count(&self) -> Result<u64> {
        Ok(self.lock().node_count()?)
    }

    /// The node with this id, or nothing.
    pub fn node(&self, id: String) -> Result<Option<Node>> {
        let space = self.lock();
        let node = space.get_node(&self::id(&id)?)?;
        node.map(|node| Self::read(&space, node)).transpose()
    }

    /// The nodes that changed last, newest first.
    pub fn recent(&self, limit: u32) -> Result<Vec<NodeSummary>> {
        let nodes = self.lock().recent(limit as usize)?;
        Ok(nodes
            .into_iter()
            .map(|n| summary(n, String::new()))
            .collect())
    }

    /// The nodes with every word of `query`, best first. The last word may be unfinished.
    pub fn search(&self, query: String, limit: u32) -> Result<Vec<NodeSummary>> {
        let hits = self.lock().search(&query, limit as usize)?;
        Ok(hits
            .into_iter()
            .map(|hit| summary(hit.node, hit.snippet))
            .collect())
    }

    /// The links of a node, from it and to it.
    pub fn links(&self, id: String) -> Result<Vec<Link>> {
        let links = self.lock().node_links(&self::id(&id)?)?;
        Ok(links
            .into_iter()
            .map(|link| Link {
                kind: link.link.kind,
                label: link.label,
                outgoing: link.outgoing,
                id: link.node.to_string(),
                title: link.title,
            })
            .collect())
    }

    /// Every version of a node, newest first, also after it is deleted.
    pub fn history(&self, id: String) -> Result<Vec<Version>> {
        let mut versions = self.lock().history(&self::id(&id)?)?;
        versions.sort_by_key(|version| std::cmp::Reverse(version.seq));
        Ok(versions
            .into_iter()
            .map(|version| Version {
                number: version.seq,
                operation: match version.op {
                    format::ChangeOp::Create => "create",
                    format::ChangeOp::Update => "update",
                    format::ChangeOp::Delete => "delete",
                }
                .into(),
                changed_at: version.changed_at.as_millis(),
                changed_by: version.changed_by.actor,
                title: version.title,
                body: version.body,
            })
            .collect())
    }

    /// Creates a node. The `[[links]]` of its text become links.
    pub fn create_node(&self, node: NewNode, by: Author) -> Result<Node> {
        let new = format::NewNode {
            kind: node.kind,
            title: node.title,
            body: node.body,
            tags: node.tags,
        };
        let properties = node.properties.unwrap_or_default().into_iter().collect();
        let mut space = self.lock();
        let node = space.create_node_with_properties(new, &properties, &by.into())?;
        Self::read(&space, node)
    }

    /// Changes a node.
    pub fn update_node(&self, id: String, changes: NodeChanges, by: Author) -> Result<Node> {
        let update = format::NodeUpdate {
            kind: changes.kind,
            title: changes.title,
            body: changes.body,
            tags: changes.tags,
        };
        let mut space = self.lock();
        let node = space.update_node(&self::id(&id)?, update, &by.into())?;
        Self::read(&space, node)
    }

    /// Sets properties of a node; the others stay.
    pub fn set_properties(
        &self,
        id: String,
        properties: HashMap<String, String>,
        by: Author,
    ) -> Result<()> {
        let properties = properties.into_iter().collect();
        self.lock()
            .set_properties(&self::id(&id)?, &properties, &by.into())?;
        Ok(())
    }

    /// Deletes a node. Its versions stay, so it can be restored.
    pub fn delete_node(&self, id: String, by: Author) -> Result<()> {
        Ok(self.lock().delete_node(&self::id(&id)?, &by.into())?)
    }

    /// Puts a node back to a version of its [`history`](Self::history), also a deleted one.
    pub fn restore(&self, id: String, version: i64, by: Author) -> Result<Node> {
        let mut space = self.lock();
        let node = space.restore(&self::id(&id)?, version, &by.into())?;
        Self::read(&space, node)
    }

    /// Links two nodes with a kind of the format, such as `related` or `part-of`, or one the
    /// space defines.
    pub fn link(&self, from: String, kind: String, to: String, by: Author) -> Result<()> {
        self.lock()
            .link(&self::id(&from)?, &self::id(&to)?, &kind, &by.into())?;
        Ok(())
    }

    /// Removes a link made by hand. Answers whether there was one.
    pub fn unlink(&self, from: String, kind: String, to: String, by: Author) -> Result<bool> {
        let (from, to) = (self::id(&from)?, self::id(&to)?);
        Ok(self.lock().unlink_by(&from, &to, &kind, &by.into())?)
    }
}

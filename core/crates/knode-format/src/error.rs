use std::path::PathBuf;

use crate::{ChangeId, NodeId};

/// Everything that can go wrong reading or writing a space.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A file in the package could not be read or written.
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    /// `knode.db` returned an error.
    #[error("database error: {0}")]
    Sqlite(#[source] rusqlite::Error),
    /// `manifest.json` is missing a field or is not valid JSON.
    #[error("invalid manifest.json: {0}")]
    Manifest(String),
    /// A space cannot be created where one already exists.
    #[error("{0} already exists")]
    AlreadyExists(PathBuf),
    /// The path is not a `.knode` package.
    #[error("{0} is not a .knode package")]
    NotASpace(PathBuf),
    /// The space uses a format version this library does not read.
    #[error("format version {found} is not supported (this library reads version {supported})")]
    UnsupportedFormat {
        /// The `format` in `manifest.json`.
        found: u64,
        /// The format version this library reads and writes.
        supported: u64,
    },
    /// `knode.db` was written by a newer version of Knode.
    #[error("knode.db has schema version {found}, newer than {supported}; update Knode")]
    NewerSchema {
        /// The `user_version` of the database.
        found: u32,
        /// The newest schema version this library knows.
        supported: u32,
    },
    /// `knode.db` belongs to a different space than `manifest.json`.
    #[error("knode.db belongs to space {found}, but manifest.json names {expected}")]
    MismatchedSpace {
        /// The id in `manifest.json`.
        expected: String,
        /// The id stored in `knode.db`.
        found: String,
    },
    /// No node has this id.
    #[error("node {0} not found")]
    NotFound(NodeId),
    /// An argument broke a rule of the format, such as an empty title or a bad kind.
    #[error("{0}")]
    Invalid(String),
    /// No change has this id.
    #[error("change {0} not found")]
    ChangeNotFound(ChangeId),
    /// The change cannot be undone: its action cannot be undone, or the versions it needs were
    /// purged.
    #[error("change {change} cannot be undone: {reason}")]
    CannotUndo {
        /// The change.
        change: ChangeId,
        /// Why not.
        reason: String,
    },
    /// The change was already undone, and that undo has not been undone.
    #[error("change {change} was already undone by change {undone_by}")]
    AlreadyUndone {
        /// The change.
        change: ChangeId,
        /// The undo.
        undone_by: ChangeId,
    },
    /// Later changes touched what the change touched; undoing it would overwrite them.
    #[error(
        "undoing change {change} would overwrite later changes {}",
        later.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
    )]
    UndoConflict {
        /// The change.
        change: ChangeId,
        /// The later changes, oldest first.
        later: Vec<ChangeId>,
    },
    /// A link kind cannot be removed, or change direction, while links have it.
    #[error("link kind {kind} is used by {links} links; remove them first")]
    LinkKindInUse {
        /// The kind.
        kind: String,
        /// How many links have it.
        links: u64,
    },
    /// Search by meaning cannot run here: sqlite-vec is not loaded, or the space has no
    /// embedding model in use (schema version 4, spec section 19).
    #[error("search by meaning is not available: {0}")]
    VectorSearchUnavailable(String),
    /// Only a person may do this, never an agent.
    #[error("only a person can {0}")]
    PersonOnly(String),
    /// The person may only read this space, which others share with them.
    #[error("you can read this space but not change it: ask its owner to make you an editor")]
    ReadOnly,
}

/// What the triggers of a space that is only read say (see [`Space::set_read_only`]).
///
/// [`Space::set_read_only`]: crate::Space::set_read_only
pub(crate) const READ_ONLY: &str = "knode: read only";

impl Error {
    /// Whether it is about what was to be written, and not about the disk, the database or
    /// another program: it would be the same the next time.
    pub(crate) fn is_of_content(&self) -> bool {
        use rusqlite::ErrorCode::{ConstraintViolation, TooBig, TypeMismatch};
        match self {
            Error::Invalid(_) => true,
            Error::Sqlite(rusqlite::Error::SqliteFailure(e, _)) => {
                matches!(e.code, ConstraintViolation | TooBig | TypeMismatch)
            }
            _ => false,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match &e {
            rusqlite::Error::SqliteFailure(_, Some(why)) if why == READ_ONLY => Error::ReadOnly,
            _ => Error::Sqlite(e),
        }
    }
}

/// A `Result` whose error is [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

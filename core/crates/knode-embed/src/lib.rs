//! Local semantic search for Knode.
//!
//! Knode finds notes by meaning with a small embedding model that runs on the device; nothing is
//! sent to a server. This crate is the engine:
//!
//! - [`ModelSpec`] describes a model and the files it needs, with their SHA-256. The default,
//!   [`ModelSpec::default_model`], is `multilingual-e5-small` (MIT, 384 dimensions, about 100
//!   languages).
//! - [`ensure_model`] downloads a model on first use into `$KNODE_HOME/models/<id>` and checks
//!   every file (needs the `download` feature, on by default).
//! - [`missing_pieces`] and [`assemble_model`] put a model in place that the system of a phone
//!   downloads, and [`slim_weights`] halves its size on disk.
//! - [`Embedder`] loads a model folder and turns text into normalized vectors.
//! - [`chunk()`] cuts a node into passages by the format's chunking rule `knode-1`.
//! - [`Indexer`] embeds the nodes of a space that wait for it, in batches, and stores their
//!   vectors through `knode-format`, which keeps them in sqlite-vec tables and searches them.
//! - [`GradualBatch`] does the same one chunk at a time, for a phone.
//! - [`rrf`] fuses rankings into one, as hybrid search does.

mod bert;
mod chunk;
#[cfg(feature = "download")]
mod download;
mod embedder;
mod error;
mod indexer;
mod install;
mod model;
mod rrf;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod unigram;
mod words;

pub use chunk::{
    CHUNK_MAX_CHARS, CHUNK_OVERLAP_CHARS, CHUNKING, Chunk, chunk, embedding_text, estimate_tokens,
};
#[cfg(feature = "download")]
pub use download::{Downloader, Progress, ensure_model};
pub use embedder::Embedder;
pub use error::{Error, Result};
pub use indexer::{BatchReport, GradualBatch, IndexProgress, IndexReport, Indexer, NodeEmbedding};
pub use install::{
    ModelPiece, PIECE_SIZE, assemble_model, delete_model, missing_pieces, slim_weights,
};
pub use model::{MANIFEST_FILE, MODEL_SERVER, Manifest, ModelFile, ModelSpec, Pooling, models_dir};
pub use rrf::{RRF_K, rrf, rrf_many};

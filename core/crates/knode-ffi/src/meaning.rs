//! Search by meaning inside the app, for a device without Knode Service: an iPhone or iPad.
//!
//! The app downloads the pieces [`meaning_download`] names, calls [`finish_meaning_download`] and
//! opens the [`MeaningModel`]. Notes are indexed in small steps: the
//! space gives a [`MeaningBatch`], the model embeds it without the space, and the space stores it.
//! The rules of search are those of Knode Service (section 19 of the .knode specification).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use knode_embed::{Embedder, GradualBatch, MANIFEST_FILE, MODEL_SERVER, Manifest, ModelSpec};
use knode_format::{EmbeddingModelSpec, SearchMode};

use crate::{KnodeError, KnodeSpace, Result, SearchHit};

fn embed_error(error: knode_embed::Error) -> KnodeError {
    match error {
        knode_embed::Error::Space(error) => error.into(),
        error => KnodeError::Storage {
            message: error.to_string(),
        },
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What there is of the search model on this device, and what is left to download.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MeaningDownload {
    /// The folder of the model, once it is complete.
    pub folder: Option<String>,
    /// The size of the whole download, in bytes.
    pub size: u64,
    /// The pieces that did not arrive yet.
    pub missing: Vec<MeaningPiece>,
}

/// A piece of the search model to download.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MeaningPiece {
    /// Where the file it is part of is.
    pub url: String,
    /// The bytes of the file to ask for, for the `Range` of an HTTP request.
    pub range: String,
    /// How many bytes it has.
    pub length: u64,
    /// Where to move it once it arrived, in a folder that may not be there yet.
    pub path: String,
}

/// Looks at what there is of the search model in the folder `models`: the same files, from the same
/// place, that Knode uses on a computer.
#[uniffi::export]
pub fn meaning_download(models: String) -> MeaningDownload {
    download_in(&ModelSpec::default_model(), Path::new(&models))
}

/// Puts the pieces that arrived together, checks every file against its SHA-256 and makes the model
/// ready, which takes a few seconds. Returns whether the model is complete. When a file is not the
/// expected one its pieces are deleted and the call fails.
#[uniffi::export]
pub fn finish_meaning_download(models: String) -> Result<bool> {
    finish_in(&ModelSpec::default_model(), Path::new(&models))
}

/// Deletes the search model and what was downloaded of it. What the spaces know of their notes
/// stays, so turning search by meaning on again starts from there.
#[uniffi::export]
pub fn delete_meaning_model(models: String) -> Result<()> {
    knode_embed::delete_model(&ModelSpec::default_model(), Path::new(&models)).map_err(embed_error)
}

fn download_in(spec: &ModelSpec, models: &Path) -> MeaningDownload {
    let folder = models.join(&spec.id);
    MeaningDownload {
        folder: folder
            .join(MANIFEST_FILE)
            .is_file()
            .then(|| folder.display().to_string()),
        size: spec.download_size(),
        missing: knode_embed::missing_pieces(spec, models)
            .into_iter()
            .map(|piece| MeaningPiece {
                url: spec.file_url(MODEL_SERVER, &piece.file),
                range: format!("bytes={}-{}", piece.offset, piece.offset + piece.length - 1),
                length: piece.length,
                path: piece.path.display().to_string(),
            })
            .collect(),
    }
}

fn finish_in(spec: &ModelSpec, models: &Path) -> Result<bool> {
    let Some(folder) = knode_embed::assemble_model(spec, models).map_err(embed_error)? else {
        return Ok(false);
    };
    // The model works as it came: without room to rewrite it, it only takes more.
    let _ = knode_embed::slim_weights(&folder);
    Ok(true)
}

/// The search model on this device. It is loaded into memory by the first call that needs it, and
/// let go with [`MeaningModel::unload`].
#[derive(uniffi::Object)]
pub struct MeaningModel {
    folder: PathBuf,
    spec: EmbeddingModelSpec,
    embedder: Mutex<Option<Arc<Embedder>>>,
}

#[uniffi::export]
impl MeaningModel {
    /// The model in `folder`, which must be complete. Reads only its description.
    #[uniffi::constructor]
    pub fn open(folder: String) -> Result<Arc<Self>> {
        let folder = PathBuf::from(folder);
        let spec = Manifest::read(&folder)
            .map_err(embed_error)?
            .embedding_spec();
        Ok(Arc::new(MeaningModel {
            folder,
            spec,
            embedder: Mutex::new(None),
        }))
    }

    /// Whether it is in memory.
    pub fn is_loaded(&self) -> bool {
        // Being loaded now is not loaded yet, and is no reason to wait.
        self.embedder.try_lock().is_ok_and(|slot| slot.is_some())
    }

    /// Lets go of the memory it takes, about 80 MB, once the call that is using it ends.
    pub fn unload(&self) {
        lock(&self.embedder).take();
    }

    /// What `text` means, to search with [`KnodeSpace::search_by_meaning`].
    pub fn query(&self, text: String) -> Result<Arc<MeaningQuery>> {
        let vector = self.embedder()?.embed_query(&text).map_err(embed_error)?;
        Ok(Arc::new(MeaningQuery {
            spec: self.spec.clone(),
            vector,
        }))
    }
}

impl MeaningModel {
    fn embedder(&self) -> Result<Arc<Embedder>> {
        let mut slot = lock(&self.embedder);
        if let Some(embedder) = slot.as_ref() {
            return Ok(embedder.clone());
        }
        let embedder = Arc::new(Embedder::load(&self.folder).map_err(embed_error)?);
        *slot = Some(embedder.clone());
        Ok(embedder)
    }
}

/// What a query means to a [`MeaningModel`].
#[derive(uniffi::Object)]
pub struct MeaningQuery {
    spec: EmbeddingModelSpec,
    vector: Vec<f32>,
}

/// A few notes that wait to be indexed. It keeps no file open, so it outlives the space being
/// closed, and it goes on where it stopped.
#[derive(uniffi::Object)]
pub struct MeaningBatch {
    batch: Mutex<GradualBatch>,
    stopped: AtomicBool,
}

#[uniffi::export]
impl MeaningBatch {
    /// Reads the notes with the model, piece by piece, until they are done (`true`) or
    /// [`MeaningBatch::stop`] is called (`false`). Called again, it goes on.
    pub fn embed(&self, model: Arc<MeaningModel>) -> Result<bool> {
        if self.stopped.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let embedder = model.embedder()?;
        lock(&self.batch)
            .embed(&embedder, || !self.stopped.load(Ordering::Relaxed))
            .map_err(embed_error)
    }

    /// Stops [`MeaningBatch::embed`] after the piece it is on, a fraction of a second, until
    /// [`MeaningBatch::resume`]. Never waits.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    /// Lets [`MeaningBatch::embed`] go on.
    pub fn resume(&self) {
        self.stopped.store(false, Ordering::Relaxed);
    }
}

/// How far a space is indexed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MeaningIndex {
    /// Its notes.
    pub notes: u64,
    /// The notes that wait: new, changed or never indexed.
    pub waiting: u64,
}

/// What [`KnodeSpace::search_by_meaning`] found.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MeaningResults {
    /// The results, best first.
    pub hits: Vec<SearchHit>,
    /// Whether meaning was used. When it was not, the results are those of
    /// [`KnodeSpace::search`].
    pub by_meaning: bool,
    /// The notes found by their words only, because they are not indexed yet.
    pub waiting: u64,
}

#[uniffi::export]
impl KnodeSpace {
    /// Searches by words and by meaning together, best match first. Without `meaning`, or while
    /// the space is not indexed with its model, it searches by words.
    pub fn search_by_meaning(
        &self,
        query: String,
        meaning: Option<Arc<MeaningQuery>>,
        limit: u32,
    ) -> Result<MeaningResults> {
        let space = self.lock();
        let limit = limit as usize;
        if let Some(meaning) = meaning
            && space.vector_search_available()
            && let Some(model) = space.embedding_model()?
            && model.spec == meaning.spec
        {
            let found =
                space.hybrid_search(&query, Some(&meaning.vector), SearchMode::Hybrid, limit)?;
            return Ok(MeaningResults {
                hits: found
                    .hits
                    .into_iter()
                    .map(|hit| SearchHit {
                        node: hit.node.into(),
                        snippet: hit.snippet,
                        score: hit.score,
                    })
                    .collect(),
                by_meaning: found.mode == SearchMode::Hybrid,
                waiting: space.stale_node_count(model.id)?,
            });
        }
        let hits = space.search(&query, limit)?;
        Ok(MeaningResults {
            hits: hits.into_iter().map(SearchHit::from).collect(),
            by_meaning: false,
            waiting: space.node_count()?,
        })
    }

    /// The next notes to index, at most `size`, the ones changed last first, or `None` when every
    /// note is indexed.
    pub fn meaning_batch(
        &self,
        model: Arc<MeaningModel>,
        size: u32,
    ) -> Result<Option<Arc<MeaningBatch>>> {
        let batch = GradualBatch::read(&mut self.lock(), &model.spec, size as usize)
            .map_err(embed_error)?;
        Ok(batch.map(|batch| {
            Arc::new(MeaningBatch {
                batch: Mutex::new(batch),
                stopped: AtomicBool::new(false),
            })
        }))
    }

    /// Stores a batch and returns how many of its notes are indexed now. A note that changed
    /// meanwhile waits again.
    pub fn store_meaning(&self, batch: Arc<MeaningBatch>) -> Result<u64> {
        let batch = lock(&batch.batch);
        let report = batch.store(&mut self.lock()).map_err(embed_error)?;
        Ok(report.stored)
    }

    /// How far the space is indexed with this model.
    pub fn meaning_index(&self, model: Arc<MeaningModel>) -> Result<MeaningIndex> {
        let space = self.lock();
        let notes = space.node_count()?;
        let known = space
            .embedding_models()?
            .into_iter()
            .find(|known| known.spec == model.spec);
        let waiting = match known {
            Some(known) => space.stale_node_count(known.id)?,
            None => notes,
        };
        Ok(MeaningIndex { notes, waiting })
    }
}

#[cfg(test)]
mod tests {
    use knode_embed::test_support::write_tiny_model;

    use super::*;
    use crate::{ActorKind, Provenance};

    fn ada() -> Provenance {
        Provenance {
            kind: ActorKind::Person,
            actor: "Ada".into(),
            session: None,
            source: None,
        }
    }

    fn space(dir: &Path) -> Arc<KnodeSpace> {
        KnodeSpace::create(
            dir.join("Ada.knode").display().to_string(),
            "Ada".to_string(),
        )
        .unwrap()
    }

    fn tiny(dir: &Path) -> Arc<MeaningModel> {
        let folder = dir.join("tiny-test");
        std::fs::create_dir_all(&folder).unwrap();
        write_tiny_model(&folder);
        MeaningModel::open(folder.display().to_string()).unwrap()
    }

    #[test]
    fn finds_by_meaning_what_words_miss() {
        let dir = tempfile::tempdir().unwrap();
        let (space, model) = (space(dir.path()), tiny(dir.path()));
        for (title, body) in [("One", "the cat sat"), ("Two", "a dog ran far away")] {
            space.create_node(title.into(), body.into(), ada()).unwrap();
        }
        let index = space.meaning_index(model.clone()).unwrap();
        assert_eq!((index.notes, index.waiting), (2, 2));
        assert!(!model.is_loaded());

        // Not indexed yet: by words, and it says so.
        let query = model.query("zebra".into()).unwrap();
        assert!(model.is_loaded());
        let search = |text: &str, query: &Arc<MeaningQuery>| {
            space
                .search_by_meaning(text.into(), Some(query.clone()), 10)
                .unwrap()
        };
        let found = search("zebra", &query);
        assert_eq!((found.hits.len(), found.by_meaning), (0, false));

        let batch = space.meaning_batch(model.clone(), 1).unwrap().unwrap();
        assert!(batch.embed(model.clone()).unwrap());
        assert_eq!(space.store_meaning(batch).unwrap(), 1);
        let found = search("zebra", &query);
        assert_eq!((found.hits.len(), found.by_meaning), (1, true));
        assert_eq!(found.waiting, 1);

        // Letting the model go loses nothing: it is loaded again.
        model.unload();
        assert!(!model.is_loaded());
        let batch = space.meaning_batch(model.clone(), 8).unwrap().unwrap();
        assert!(batch.embed(model.clone()).unwrap());
        assert_eq!(space.store_meaning(batch).unwrap(), 1);
        assert!(space.meaning_batch(model.clone(), 8).unwrap().is_none());
        assert_eq!(space.meaning_index(model.clone()).unwrap().waiting, 0);
        assert_eq!(search("zebra", &query).hits.len(), 2);
        // Words count too, and come first.
        assert_eq!(search("dog", &query).hits[0].node.title, "Two");

        // Without the meaning of the query it is the search by words.
        let words = space.search_by_meaning("dog".into(), None, 10).unwrap();
        assert!(!words.by_meaning);
        assert_eq!(words.hits, space.search("dog".into(), 10).unwrap());
    }

    #[test]
    fn a_query_of_another_model_is_not_compared() {
        let dir = tempfile::tempdir().unwrap();
        let (space, model) = (space(dir.path()), tiny(dir.path()));
        space
            .create_node("One".into(), "the cat sat".into(), ada())
            .unwrap();
        let batch = space.meaning_batch(model.clone(), 8).unwrap().unwrap();
        batch.embed(model.clone()).unwrap();
        space.store_meaning(batch).unwrap();
        let mut other = MeaningQuery {
            spec: model.spec.clone(),
            vector: model.query("zebra".into()).unwrap().vector.clone(),
        };
        other.spec.revision = "2".into();
        let found = space
            .search_by_meaning("zebra".into(), Some(Arc::new(other)), 10)
            .unwrap();
        assert_eq!((found.hits.len(), found.by_meaning), (0, false));
    }

    #[test]
    fn a_batch_that_was_stopped_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let (space, model) = (space(dir.path()), tiny(dir.path()));
        space
            .create_node("One".into(), "the cat sat".into(), ada())
            .unwrap();
        let batch = space.meaning_batch(model.clone(), 8).unwrap().unwrap();
        batch.stop();
        assert!(!batch.embed(model.clone()).unwrap());
        assert!(!model.is_loaded());
        assert_eq!(space.store_meaning(batch.clone()).unwrap(), 0);
        batch.resume();
        assert!(batch.embed(model.clone()).unwrap());
        assert_eq!(space.store_meaning(batch).unwrap(), 1);
    }

    #[test]
    fn asks_for_the_files_of_the_computer_and_refuses_others() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path().join("models").display().to_string();
        let download = meaning_download(models.clone());
        assert_eq!(download.folder, None);
        assert_eq!(download.size, ModelSpec::default_model().download_size());
        let lengths: u64 = download.missing.iter().map(|piece| piece.length).sum();
        assert_eq!(lengths, download.size);
        assert_eq!(download.missing[0].range, "bytes=0-654");
        assert!(download.missing.iter().all(|piece| {
            piece
                .url
                .starts_with("https://huggingface.co/intfloat/multilingual-e5-small/resolve/")
        }));
        assert!(!finish_meaning_download(models.clone()).unwrap());

        let first = &download.missing[0];
        std::fs::create_dir_all(Path::new(&first.path).parent().unwrap()).unwrap();
        std::fs::write(&first.path, vec![b' '; first.length as usize]).unwrap();
        assert!(finish_meaning_download(models.clone()).is_err());
        assert_eq!(meaning_download(models.clone()), download);
        delete_meaning_model(models).unwrap();
    }
}

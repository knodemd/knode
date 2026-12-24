//! Putting a model in place when it is downloaded by someone else, such as the system of a phone,
//! which goes on downloading while the app is closed.
//!
//! [`missing_pieces`] says what to download and where to put it: in pieces, so a download that is
//! stopped loses little. [`assemble_model`] joins the pieces, checks every file and completes the
//! model folder. [`slim_weights`] then halves what the model takes on disk without changing a
//! number.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use half::f16;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::model::{MANIFEST_FILE, ModelFile, ModelSpec};
use crate::{Error, Result};

const WEIGHTS: &str = "model.safetensors";

/// The most bytes of one [`ModelPiece`].
pub const PIECE_SIZE: u64 = 16 << 20;

/// A part of a model file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPiece {
    /// The file it is part of.
    pub file: ModelFile,
    /// Its first byte in the file.
    pub offset: u64,
    /// How many bytes it has.
    pub length: u64,
    /// Where to put it, whole, once it arrived.
    pub path: PathBuf,
}

fn pieces_dir(spec: &ModelSpec, models_dir: &Path) -> PathBuf {
    models_dir.join(format!("{}.pieces", spec.id))
}

fn pieces_of(file: &ModelFile, dir: &Path) -> Vec<ModelPiece> {
    (0..file.size.div_ceil(PIECE_SIZE))
        .map(|index| {
            let offset = index * PIECE_SIZE;
            ModelPiece {
                file: file.clone(),
                offset,
                length: PIECE_SIZE.min(file.size - offset),
                path: dir.join(format!("{}.{index}", file.name)),
            }
        })
        .collect()
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |found| found.len())
}

/// Where the pieces of a file are joined.
fn joined_path(file: &ModelFile, dir: &Path) -> PathBuf {
    dir.join(format!("{}.joined", file.name))
}

/// The pieces of the model that did not arrive yet, none when the model is complete or only
/// [`assemble_model`] is left to do. Only looks: the folder they go to may not be there.
pub fn missing_pieces(spec: &ModelSpec, models_dir: &Path) -> Vec<ModelPiece> {
    let dir = pieces_dir(spec, models_dir);
    let mut missing = Vec::new();
    for file in missing_files(spec, models_dir) {
        let joined = len(&joined_path(&file, &dir));
        missing.extend(pieces_of(&file, &dir).into_iter().filter(|piece| {
            joined < piece.offset + piece.length && len(&piece.path) != piece.length
        }));
    }
    missing
}

/// Joins the pieces of every file that has them all, checks it against its SHA-256 and moves it
/// into the model folder. Returns the folder once the model is complete, or `None` while pieces are
/// missing. A file that is not the expected one is deleted with its pieces and the call fails with
/// [`Error::Checksum`]: it is missing again. Stopped at any point, it goes on the next time.
pub fn assemble_model(spec: &ModelSpec, models_dir: &Path) -> Result<Option<PathBuf>> {
    let dir = pieces_dir(spec, models_dir);
    let missing = missing_pieces(spec, models_dir);
    for file in missing_files(spec, models_dir) {
        if missing.iter().any(|piece| piece.file == file) {
            continue;
        }
        let joined = joined_path(&file, &dir);
        for piece in pieces_of(&file, &dir) {
            // One that is gone is in the joined file already.
            if len(&piece.path) == piece.length {
                append(&joined, &piece).map_err(|err| Error::io(&joined, err))?;
                std::fs::remove_file(&piece.path).map_err(|err| Error::io(&piece.path, err))?;
            }
        }
        accept_file(spec, models_dir, &file, &joined)?;
    }
    if !missing.is_empty() {
        return Ok(None);
    }
    let folder = finish_model(spec, models_dir)?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(Some(folder))
}

fn append(joined: &Path, piece: &ModelPiece) -> std::io::Result<()> {
    let mut out = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(joined)?;
    // What was half written the last time is written again.
    out.set_len(piece.offset)?;
    out.seek(SeekFrom::End(0))?;
    std::io::copy(&mut File::open(&piece.path)?, &mut out)?;
    out.sync_all()
}

/// Deletes the model and everything downloaded of it.
pub fn delete_model(spec: &ModelSpec, models_dir: &Path) -> Result<()> {
    // The manifest first: without it the rest is not a model, whatever happens next.
    let dir = models_dir.join(&spec.id);
    for path in [dir.join(MANIFEST_FILE), dir, pieces_dir(spec, models_dir)] {
        let done = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match done {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::io(&path, err));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The files of the model that are not in `models_dir/<id>` yet; none when the model is complete.
/// A file is there only once it was checked.
fn missing_files(spec: &ModelSpec, models_dir: &Path) -> Vec<ModelFile> {
    let dir = models_dir.join(&spec.id);
    if dir.join(MANIFEST_FILE).is_file() {
        return Vec::new();
    }
    spec.files
        .iter()
        .filter(|file| {
            std::fs::metadata(dir.join(&file.name)).map_or(true, |found| found.len() != file.size)
        })
        .cloned()
        .collect()
}

fn accept_file(spec: &ModelSpec, models_dir: &Path, file: &ModelFile, path: &Path) -> Result<()> {
    let dir = models_dir.join(&spec.id);
    let actual = sha256_of(path)?;
    if actual != file.sha256 {
        let _ = std::fs::remove_file(path);
        return Err(Error::Checksum {
            file: file.name.clone(),
            expected: file.sha256.clone(),
            actual,
        });
    }
    std::fs::create_dir_all(&dir).map_err(|err| Error::io(&dir, err))?;
    let to = dir.join(&file.name);
    std::fs::rename(path, &to).map_err(|err| Error::io(&to, err))
}

fn finish_model(spec: &ModelSpec, models_dir: &Path) -> Result<PathBuf> {
    let dir = models_dir.join(&spec.id);
    if !dir.join(MANIFEST_FILE).is_file() {
        spec.manifest().write(&dir)?;
    }
    Ok(dir)
}

/// Writes the 32-bit weights of a complete model folder as 16-bit ones, when not one of them
/// changes by it, and returns whether it did.
///
/// Models trained in half precision are often published in 32 bits, with half of every number
/// empty: multilingual-e5-small is one. The weights are read back as the same 32-bit numbers, so
/// the vectors are the same and so is the model (spec section 19.2). A model with a single number
/// that does not fit stays as it is.
pub fn slim_weights(model_dir: &Path) -> Result<bool> {
    let path = model_dir.join(WEIGHTS);
    let part = model_dir.join(format!("{WEIGHTS}.slim.part"));
    let done = write_slim(&path, &part);
    if !matches!(done, Ok(true)) {
        let _ = std::fs::remove_file(&part);
        return done;
    }
    std::fs::rename(&part, &path).map_err(|err| Error::io(&path, err))?;
    Ok(true)
}

struct Entry {
    name: String,
    is_float: bool,
    dtype: String,
    shape: Value,
    start: u64,
    len: u64,
}

fn write_slim(path: &Path, part: &Path) -> Result<bool> {
    let read = |err| Error::io(path, err);
    let write = |err| Error::io(part, err);
    let invalid = || Error::invalid(path, "the weights are not a safetensors file");

    let mut file = File::open(path).map_err(read)?;
    let size = file.metadata().map_err(read)?.len();
    let mut length = [0u8; 8];
    file.read_exact(&mut length).map_err(read)?;
    let header_len = u64::from_le_bytes(length);
    if header_len > size {
        return Err(invalid());
    }
    let mut header = vec![0u8; header_len as usize];
    file.read_exact(&mut header).map_err(read)?;
    let header: Map<String, Value> = serde_json::from_slice(&header).map_err(|_| invalid())?;
    let data = 8 + header_len;

    let mut entries = Vec::new();
    let mut slim = Map::new();
    for (name, value) in header {
        if name == "__metadata__" {
            slim.insert(name, value);
            continue;
        }
        let offset = |i: usize| value["data_offsets"][i].as_u64();
        let (Some(dtype), Some(from), Some(to)) = (value["dtype"].as_str(), offset(0), offset(1))
        else {
            return Err(invalid());
        };
        if from > to || data + to > size {
            return Err(invalid());
        }
        entries.push(Entry {
            name,
            is_float: dtype == "F32",
            dtype: dtype.to_string(),
            shape: value["shape"].clone(),
            start: from,
            len: to - from,
        });
    }
    if !entries.iter().any(|entry| entry.is_float) {
        return Ok(false);
    }
    // The wider numbers first, so every tensor stays aligned.
    entries.sort_by_key(|entry| (entry.is_float, entry.start));
    let mut at = 0;
    for entry in &entries {
        let len = if entry.is_float {
            entry.len / 2
        } else {
            entry.len
        };
        slim.insert(
            entry.name.clone(),
            json!({
                "dtype": if entry.is_float { "F16" } else { &entry.dtype },
                "shape": entry.shape,
                "data_offsets": [at, at + len],
            }),
        );
        at += len;
    }
    let mut header = serde_json::to_vec(&slim).expect("a header always serializes");
    header.resize(header.len().next_multiple_of(8), b' ');

    let mut out = BufWriter::new(File::create(part).map_err(write)?);
    out.write_all(&(header.len() as u64).to_le_bytes())
        .and_then(|()| out.write_all(&header))
        .map_err(write)?;
    let mut buf = vec![0u8; 1 << 18];
    let mut halves = Vec::with_capacity(buf.len() / 2);
    for entry in &entries {
        file.seek(SeekFrom::Start(data + entry.start))
            .map_err(read)?;
        let mut left = entry.len;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..n]).map_err(read)?;
            left -= n as u64;
            if !entry.is_float {
                out.write_all(&buf[..n]).map_err(write)?;
                continue;
            }
            halves.clear();
            for bytes in buf[..n].chunks_exact(4) {
                let number = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                let half = f16::from_f32(number);
                if half.to_f32().to_bits() != number.to_bits() {
                    return Ok(false);
                }
                halves.extend(half.to_le_bytes());
            }
            out.write_all(&halves).map_err(write)?;
        }
    }
    let file = out.into_inner().map_err(|err| write(err.into_error()))?;
    file.sync_all().map_err(write)?;
    Ok(true)
}

pub(crate) fn sha256_of(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(|err| Error::io(path, err))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf).map_err(|err| Error::io(path, err))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use candle_core::{DType, Device, safetensors};

    use super::*;
    use crate::test_support::write_tiny_model;
    use crate::{Embedder, Manifest};

    /// The tiny model as something to download: its files in one folder, and what describes them.
    fn published() -> (tempfile::TempDir, ModelSpec) {
        let source = tempfile::tempdir().unwrap();
        write_tiny_model(source.path());
        let manifest = Manifest::read(source.path()).unwrap();
        let files = ["config.json", "tokenizer.json", WEIGHTS].map(|name| ModelFile {
            name: name.into(),
            size: std::fs::metadata(source.path().join(name)).unwrap().len(),
            sha256: sha256_of(&source.path().join(name)).unwrap(),
        });
        let spec = ModelSpec {
            id: manifest.id,
            repo: manifest.source,
            revision: "1".into(),
            files: files.to_vec(),
            dimension: manifest.dimension,
            max_tokens: manifest.max_tokens,
            query_prefix: manifest.query_prefix,
            passage_prefix: manifest.passage_prefix,
            pooling: manifest.pooling,
        };
        (source, spec)
    }

    /// Puts a piece where it goes, as whoever downloads it does.
    fn arrive(piece: &ModelPiece, source: &Path) {
        std::fs::create_dir_all(piece.path.parent().unwrap()).unwrap();
        let bytes = std::fs::read(source.join(&piece.file.name)).unwrap();
        let range = piece.offset as usize..(piece.offset + piece.length) as usize;
        std::fs::write(&piece.path, &bytes[range]).unwrap();
    }

    #[test]
    fn a_model_is_complete_once_every_piece_arrived() {
        let (source, spec) = published();
        let models = tempfile::tempdir().unwrap();
        let pieces = missing_pieces(&spec, models.path());
        assert_eq!(pieces.len(), 3);
        for (index, piece) in pieces.iter().enumerate() {
            assert_eq!(assemble_model(&spec, models.path()).unwrap(), None);
            arrive(piece, source.path());
            let left = missing_pieces(&spec, models.path()).len();
            assert_eq!(left, 2 - index);
        }
        let dir = assemble_model(&spec, models.path()).unwrap().unwrap();
        assert_eq!(
            assemble_model(&spec, models.path()).unwrap(),
            Some(dir.clone())
        );
        assert!(!pieces_dir(&spec, models.path()).exists());
        Embedder::load(&dir).unwrap();

        delete_model(&spec, models.path()).unwrap();
        delete_model(&spec, models.path()).unwrap();
        assert!(!dir.exists());
        assert_eq!(missing_pieces(&spec, models.path()), pieces);
    }

    #[test]
    fn a_large_file_comes_in_pieces_and_joining_it_can_stop_anywhere() {
        let (source, mut spec) = published();
        let models = tempfile::tempdir().unwrap();
        let large: Vec<u8> = (0..PIECE_SIZE as usize * 2 + 5)
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(source.path().join("large"), &large).unwrap();
        spec.files = vec![ModelFile {
            name: "large".into(),
            size: large.len() as u64,
            sha256: sha256_of(&source.path().join("large")).unwrap(),
        }];
        let pieces = missing_pieces(&spec, models.path());
        let lengths: Vec<u64> = pieces.iter().map(|piece| piece.length).collect();
        assert_eq!(lengths, [PIECE_SIZE, PIECE_SIZE, 5]);
        std::fs::create_dir_all(pieces[1].path.parent().unwrap()).unwrap();
        // A piece cut short is missing.
        std::fs::write(&pieces[1].path, "short").unwrap();
        assert_eq!(missing_pieces(&spec, models.path()).len(), 3);
        for piece in &pieces {
            arrive(piece, source.path());
        }
        // Stopped after the first piece, with the second half written.
        let joined = joined_path(&spec.files[0], &pieces_dir(&spec, models.path()));
        std::fs::write(&joined, &large[..PIECE_SIZE as usize + 100]).unwrap();
        std::fs::remove_file(&pieces[0].path).unwrap();
        assert!(missing_pieces(&spec, models.path()).is_empty());

        let dir = assemble_model(&spec, models.path()).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("large")).unwrap(), large);
    }

    #[test]
    fn a_wrong_file_is_deleted_and_is_missing_again() {
        let (source, spec) = published();
        let models = tempfile::tempdir().unwrap();
        for piece in missing_pieces(&spec, models.path()) {
            arrive(&piece, source.path());
            if piece.file.name == WEIGHTS {
                std::fs::write(&piece.path, vec![0; piece.length as usize]).unwrap();
            }
        }
        let error = assemble_model(&spec, models.path()).unwrap_err();
        assert!(matches!(error, Error::Checksum { .. }), "{error}");
        let missing = missing_pieces(&spec, models.path());
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].file.name, WEIGHTS);
    }

    /// Rounds the weights of the tiny model to 16 bits, still written in 32.
    fn round(dir: &Path) {
        let path = dir.join(WEIGHTS);
        let tensors: HashMap<_, _> = safetensors::load(&path, &Device::Cpu)
            .unwrap()
            .into_iter()
            .map(|(name, tensor)| {
                let rounded = tensor.to_dtype(DType::F16).unwrap();
                (name, rounded.to_dtype(DType::F32).unwrap())
            })
            .collect();
        safetensors::save(&tensors, path).unwrap();
    }

    #[test]
    fn slim_weights_give_the_same_vectors() {
        let dir = tempfile::tempdir().unwrap();
        write_tiny_model(dir.path());
        round(dir.path());
        let texts = ["the cat sat", "a dog ran far away from the cat"];
        let before = Embedder::load_cpu(dir.path()).unwrap();
        let wide = std::fs::metadata(dir.path().join(WEIGHTS)).unwrap().len();

        assert!(slim_weights(dir.path()).unwrap());

        let slim = std::fs::metadata(dir.path().join(WEIGHTS)).unwrap().len();
        assert!(slim < wide * 3 / 4, "{slim} of {wide}");
        let after = Embedder::load_cpu(dir.path()).unwrap();
        assert_eq!(after.embed(&texts).unwrap(), before.embed(&texts).unwrap());
        assert_eq!(after.model_spec(), before.model_spec());
        // Nothing left to halve.
        assert!(!slim_weights(dir.path()).unwrap());
    }

    #[test]
    fn weights_that_would_change_stay_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        write_tiny_model(dir.path());
        let before = sha256_of(&dir.path().join(WEIGHTS)).unwrap();
        assert!(!slim_weights(dir.path()).unwrap());
        assert_eq!(sha256_of(&dir.path().join(WEIGHTS)).unwrap(), before);
        assert!(!dir.path().join("model.safetensors.slim.part").exists());
    }
}

//! Which copy of a package goes on under its device id.
//!
//! The numbers of the updates of a device never repeat, so a device id belongs to one living copy
//! of a package and not to its bytes: a package that was copied, or put back from a backup, goes
//! on as another device. To tell, the package and a note outside it, in the Knode home, hold the
//! same random mark, and both change it whenever the device numbers an update. A copy that is
//! older, or that stayed behind, has a mark the note does not.
//!
//! The home may be copied too, as when a computer is set up from another: a note also says which
//! file it is on its disk, so a copy of a note is worth nothing.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde_json::{Value, json};

/// The marks of the packages of this device.
#[derive(Debug, Default)]
pub(crate) struct Copies {
    /// Where the notes are, or `None` to keep them only as long as the program runs.
    pub folder: Option<PathBuf>,
    kept: HashMap<String, Vec<String>>,
    /// Believe every package, to try what the carrier alone can tell.
    pub believe: bool,
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn identity(_: &fs::Metadata) -> u64 {
    0
}

impl Copies {
    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.folder.as_ref()?.join(format!("{name}.json")))
    }

    /// Whether the package with this mark is the one that goes on under its device id.
    pub fn knows(&self, name: &str, mark: Option<&str>) -> bool {
        if self.believe {
            return true;
        }
        let Some(mark) = mark else { return false };
        let Some(file) = self.file(name) else {
            return self
                .kept
                .get(name)
                .is_some_and(|m| m.iter().any(|m| m == mark));
        };
        let read = || -> Option<bool> {
            let here = identity(&fs::metadata(&file).ok()?);
            let note: Value = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            let marks = note["marks"].as_array()?;
            Some(note["file"].as_u64()? == here && marks.iter().any(|m| m == mark))
        };
        read().unwrap_or(false)
    }

    /// Notes the marks a package may have: the one it has, and the one it is about to have.
    pub fn note(&mut self, name: &str, marks: Vec<String>) -> io::Result<()> {
        let Some(file) = self.file(name) else {
            self.kept.insert(name.to_owned(), marks);
            return Ok(());
        };
        let folder = self.folder.as_ref().expect("it has a file");
        fs::create_dir_all(folder)?;
        let temporary = folder.join(format!(".{}.tmp", ulid::Ulid::generate()));
        let write = || {
            let made = fs::File::create(&temporary)?;
            let note = json!({ "file": identity(&made.metadata()?), "marks": marks });
            io::Write::write_all(&mut &made, note.to_string().as_bytes())?;
            made.sync_all()?;
            fs::rename(&temporary, &file)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
    }
}

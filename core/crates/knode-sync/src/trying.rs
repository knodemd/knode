//! What is being merged, noted outside the package.
//!
//! What others send is looked at before it is merged ([`crate::gate`]), and a panic is caught. An
//! update could still end the program in a way nobody foresaw, such as taking all the memory, and
//! it would do so again each time the program starts. So its name is noted before it is merged and
//! taken off after. A name that is still there at the next start was being merged when the
//! program ended.
//!
//! Most programs that end then were only closed, as a phone does with an app out of sight. So the
//! update waits, as one that builds on changes that are not here, and has another turn later. Only
//! after it was there [`TURNS`] times is it left out for good.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// How many times a merge may end the program.
const TURNS: usize = 3;
/// How many seconds an update waits after each of them, but the last.
const WAITS: [u64; TURNS - 1] = [10 * 60, 24 * 60 * 60];
/// How long a name is.
const NAME: usize = 64;

/// What to do with an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    Now,
    Later,
    Never,
}

/// The updates that were being merged when the program ended.
#[derive(Debug, Default)]
pub(crate) struct Trying {
    path: PathBuf,
    /// Has the name of the update being merged. Without one nothing is noted.
    file: Option<File>,
    /// For each update, how many times the program ended with it, and when the last was found.
    left: BTreeMap<String, (usize, u64)>,
    put_off: bool,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |t| t.as_secs())
}

impl Trying {
    /// The name of an update: the hash of its bytes.
    pub fn name(changes: &[u8]) -> String {
        let hash = Sha256::digest(changes);
        hash.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Reads what another run left in the file, and notes what is merged from now on there. Only
    /// one program at a time may do it: the one that has the space locked. A device that cannot
    /// write there syncs without notes.
    pub fn open(&mut self, path: PathBuf) {
        self.put_off = false;
        self.path = path;
        self.file = self.read().ok();
    }

    fn list(&self) -> PathBuf {
        self.path.with_extension("ended")
    }

    fn read(&mut self) -> io::Result<File> {
        self.left.clear();
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        if let Ok(list) = fs::read_to_string(self.list()) {
            for line in list.lines() {
                let mut words = line.split(' ');
                if let (Some(name), Some(Ok(times)), Some(Ok(at))) = (
                    words.next().filter(|n| n.len() == NAME),
                    words.next().map(str::parse),
                    words.next().map(str::parse),
                ) {
                    self.left.insert(name.to_owned(), (times, at));
                }
            }
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.path)?;
        let mut name = String::new();
        // Anything but a whole name was not being merged yet.
        if file.read_to_string(&mut name).is_ok()
            && name.len() == NAME
            && name.bytes().all(|b| b.is_ascii_hexdigit())
        {
            let (times, at) = self.left.entry(name).or_default();
            (*times, *at) = (*times + 1, now());
            self.save()?;
            write(&mut file, &[b' '; NAME])?;
        }
        Ok(file)
    }

    fn save(&self) -> io::Result<()> {
        if self.left.is_empty() {
            return fs::remove_file(self.list());
        }
        let line = |(name, (times, at)): (&String, &(usize, u64))| format!("{name} {times} {at}\n");
        let new = self.path.with_extension("ended.tmp");
        fs::write(&new, self.left.iter().map(line).collect::<String>())?;
        fs::rename(new, self.list())
    }

    /// Notes that an update is about to be merged, if it is its turn.
    pub fn start(&mut self, name: &str) -> Turn {
        if let Some((times, at)) = self.left.get(name) {
            let Some(wait) = times.checked_sub(1).and_then(|n| WAITS.get(n)) else {
                return Turn::Never;
            };
            // Either way: the clock may have been set back.
            if now().abs_diff(*at) < *wait {
                self.put_off = true;
                return Turn::Later;
            }
        }
        if let Some(file) = &mut self.file {
            let _ = write(file, name.as_bytes());
        }
        Turn::Now
    }

    /// Whether an update had to wait for its turn since this was last asked.
    pub fn put_off(&mut self) -> bool {
        std::mem::take(&mut self.put_off)
    }

    /// Notes that the program did not end with the update.
    pub fn end(&mut self, name: &str) {
        if let Some(file) = &mut self.file {
            let _ = write(file, &[b' '; NAME]);
        }
        if self.left.remove(name).is_some() {
            let _ = self.save();
        }
    }
}

/// In place, and not waiting for the disk: what one program wrote is there for the next, unless
/// the whole computer stopped.
fn write(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// As if the last time was found some seconds before.
    fn before(path: &Path, seconds: u64) {
        let list = path.with_extension("ended");
        let text = fs::read_to_string(&list).unwrap();
        let words: Vec<_> = text.trim().split(' ').collect();
        let at: u64 = words[2].parse().unwrap();
        let line = format!("{} {} {}\n", words[0], words[1], at - seconds);
        fs::write(list, line).unwrap();
    }

    fn opened(path: &Path) -> Trying {
        let mut trying = Trying::default();
        trying.open(path.to_owned());
        assert!(trying.file.is_some());
        trying
    }

    #[test]
    fn an_update_the_program_ended_with_waits_and_then_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes").join("space.trying");
        let (bad, good) = (Trying::name(b"bad"), Trying::name(b"good"));
        assert_eq!(opened(&path).start(&bad), Turn::Now);
        for wait in WAITS {
            // The program ended: each start after it sets the update aside, and only it.
            for _ in 0..3 {
                let mut next = opened(&path);
                assert_eq!(next.start(&bad), Turn::Later);
                assert_eq!(next.start(&good), Turn::Now);
                next.end(&good);
            }
            before(&path, wait);
            assert_eq!(opened(&path).start(&bad), Turn::Now);
        }
        let mut last = opened(&path);
        assert_eq!(last.start(&bad), Turn::Never);
        assert_eq!(last.start(&good), Turn::Now);
    }

    #[test]
    fn an_update_that_was_only_unlucky_is_merged_later() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("space.trying");
        let name = Trying::name(b"honest");
        opened(&path).start(&name);
        assert_eq!(opened(&path).start(&name), Turn::Later);
        before(&path, WAITS[0]);
        let mut next = opened(&path);
        assert_eq!(next.start(&name), Turn::Now);
        next.end(&name);
        assert!(!path.with_extension("ended").exists());
        // It starts from nothing if it happens again.
        opened(&path).start(&name);
        assert_eq!(opened(&path).start(&name), Turn::Later);
    }
}

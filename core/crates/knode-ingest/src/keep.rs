//! What a space keeps of a photo, video or audio file it holds: the original, a smaller copy, or
//! only the text read in it.
//!
//! [`files`] lists the media files of a space, or those one source added, with what can be done to
//! each. [`keep`] does it to one file, [`restore`] takes it back, and [`free`] gives the room back.
//! What leaves the space is only its own copy: the person's file outside it is never touched.
//!
//! Nothing is lost at once. The file stays in the space's `blobs/` for [`KEEP_DAYS`] days, listed
//! by [`discarded`], and can be restored until then; [`Space::free_expired`] frees it after. Only
//! photos that were read and recordings that were transcribed can be kept as text. Making the
//! smaller copy needs the device's codecs, so the app makes it and hands it over.

use std::fs::File;
use std::path::Path;

use knode_format::{
    Discarded, Error, FileRename, Node, NodeId, Properties, Provenance, Result, Space,
};
use serde::{Deserialize, Serialize};

pub use knode_format::KEEP_DAYS;

use crate::{photos, recordings};

/// What to keep of a media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// A smaller copy in its place.
    Smaller,
    /// Only the text read in it.
    Text,
}

/// A media file of a space and what can be done to it: [`files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFile {
    /// Its node.
    pub node: NodeId,
    /// The node's title.
    pub title: String,
    /// Its name in the node.
    pub name: String,
    /// The hash of its bytes.
    pub hash: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its media type.
    pub media_type: String,
    /// Who attached it.
    pub added_by: String,
    /// Whether its text was read, so keeping only the text keeps something.
    pub has_text: bool,
    /// Whether it is a smaller copy already.
    pub is_smaller: bool,
}

/// A discarded file that can still be restored: [`discarded`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscardedFile {
    /// Its node.
    pub node: NodeId,
    /// The node's title.
    pub title: String,
    /// Its name in the node.
    pub name: String,
    /// The hash of its bytes.
    pub hash: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was discarded, in Unix milliseconds.
    pub at: i64,
    /// The name of the smaller copy made of it, if one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smaller: Option<String>,
    /// When it is freed, in Unix milliseconds. Later when Knode does not run every day.
    pub until: i64,
}

/// The photos, videos and audio of the space's photos and recordings, largest first; with
/// `source`, only those it added. Files of other notes are not media the space reads: they are
/// removed by hand.
pub fn files(space: &Space, source: Option<&str>) -> Result<Vec<MediaFile>> {
    let mut found = Vec::new();
    for file in space.stored_files()? {
        let Some(kind) = file.node_kind.as_deref() else {
            continue;
        };
        if !is_media(kind, &file.media_type) || source.is_some_and(|s| s != file.created_by.actor) {
            continue;
        }
        let entries = space.discarded_of(&file.node_id)?;
        found.push(MediaFile {
            has_text: has_text(space, &file.node_id, kind)?,
            is_smaller: is_copy(&entries, &file.name, &file.hash),
            node: file.node_id,
            title: file.node_title.unwrap_or_default(),
            name: file.name,
            hash: file.hash,
            size: file.size,
            media_type: file.media_type,
            added_by: file.created_by.actor,
        });
    }
    Ok(found)
}

/// Keeps a smaller copy of a file (`copy`, made on this device) or only its text. `hash` is the
/// file the person chose about, when the caller knows it: another one under that name by now is
/// left alone. Returns the bytes the space will have back once the file is freed. Fails, changing
/// nothing, when the text was not read yet or the copy is not smaller.
pub fn keep(
    space: &mut Space,
    node: &NodeId,
    name: &str,
    hash: Option<&str>,
    keep: Keep,
    copy: Option<&Path>,
    by: &Provenance,
) -> Result<u64> {
    let owner = space.get_node(node)?.ok_or(Error::NotFound(*node))?;
    let file = space
        .attachment(node, name)?
        .ok_or_else(|| Error::Invalid(format!("{} has no file named {name}", owner.title)))?;
    if hash.is_some_and(|h| h != file.hash) {
        return Err(Error::Invalid(format!("{name} changed meanwhile")));
    }
    if !is_media(&owner.kind, &file.media_type) {
        return Err(Error::Invalid(format!(
            "{name} is not the photo, video or audio of a photo or a recording"
        )));
    }
    if !has_text(space, node, &owner.kind)? {
        return Err(Error::Invalid(format!(
            "{} was not read yet: its file is still needed",
            owner.title
        )));
    }
    if keep == Keep::Text {
        space.discard(node, name, &file.hash, None, renamed, by)?;
        return Ok(file.size);
    }

    if is_copy(&space.discarded_of(node)?, name, &file.hash) {
        return Err(Error::Invalid(format!("{name} is a smaller copy already")));
    }
    let copy = copy.ok_or_else(|| Error::Invalid("no smaller copy was given".into()))?;
    let size = std::fs::metadata(copy)?.len();
    if size == 0 || size >= file.size {
        return Err(Error::Invalid(format!(
            "a copy of {name} would not be smaller"
        )));
    }
    // The copy takes the file's name, so its embed goes on showing it, unless it is another type
    // of file: then the body and the properties name the copy.
    let extension = |n: &str| {
        Path::new(n)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
    };
    let copied = copy.to_string_lossy();
    let wanted = if extension(name) == extension(&copied) {
        name.to_string()
    } else {
        let stem = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_string());
        format!("{stem}.{}", extension(&copied).unwrap_or_default())
    };
    let mut source = File::open(copy)?;
    let copy = Some((wanted.as_str(), &mut source as &mut dyn std::io::Read));
    space.discard(node, name, &file.hash, copy, renamed, by)?;
    Ok(file.size - size)
}

/// Puts back a file of a node that was discarded, in place of its smaller copy if it had one;
/// `hash` says which when several had that name. Fails when it was freed already.
pub fn restore(
    space: &mut Space,
    node: &NodeId,
    name: &str,
    hash: Option<&str>,
    by: &Provenance,
) -> Result<()> {
    space.put_back(node, name, hash, renamed, by).map(|_| ())
}

/// The files that can still be restored, the last discarded first.
pub fn discarded(space: &Space) -> Result<Vec<DiscardedFile>> {
    let files = space.discarded()?;
    Ok(files
        .into_iter()
        .map(|(node, title, file)| DiscardedFile {
            node,
            title,
            until: file.until(),
            name: file.name,
            hash: file.hash,
            size: file.size,
            at: file.at,
            smaller: file.smaller,
        })
        .collect())
}

/// Frees at once every discarded or removed file, which can then not be restored. Only a person
/// can. Returns the bytes freed.
pub fn free(space: &mut Space, by: &Provenance) -> Result<u64> {
    let before = space.blob_bytes()?;
    space.free_discarded(by)?;
    Ok(before.saturating_sub(space.blob_bytes()?))
}

/// Whether a file is the smaller copy of a discarded one, not another that took its name.
fn is_copy(entries: &[Discarded], name: &str, hash: &str) -> bool {
    entries
        .iter()
        .any(|e| e.smaller.as_deref() == Some(name) && e.copy.as_deref() == Some(hash))
}

fn is_media(node_kind: &str, media_type: &str) -> bool {
    let kind = media_type.split('/').next().unwrap_or_default();
    match kind {
        "image" => node_kind == photos::PHOTO_KIND,
        "audio" | "video" => node_kind.parse::<recordings::RecordingKind>().is_ok(),
        _ => false,
    }
}

/// Whether the text of a photo or a recording is in the space.
fn has_text(space: &Space, node: &NodeId, kind: &str) -> Result<bool> {
    Ok(if kind == photos::PHOTO_KIND {
        photos::get(space, node)?.reading == photos::ReadingState::Done
    } else {
        let recording = recordings::get(space, node)?;
        recording.transcript == recordings::TranscriptState::Done
            && recording.transcript_id.is_some()
    })
}

/// The body and the properties of a photo or a recording that name `new` instead of `old`.
fn renamed(node: &Node, properties: &Properties, old: &str, new: &str) -> FileRename {
    let mut changed = FileRename {
        body: Some(
            node.body
                .replace(&format!("![[{old}]]"), &format!("![[{new}]]")),
        ),
        ..Default::default()
    };
    let property = |key: &str| properties.get(key).map(String::as_str);
    if property(photos::keys::FILE) == Some(old) {
        changed
            .properties
            .insert(photos::keys::FILE.into(), new.into());
    }
    if let Some(tracks) = property(recordings::keys::TRACKS)
        && let Ok(mut list) = serde_json::from_str::<Vec<recordings::AudioTrack>>(tracks)
    {
        for track in list.iter_mut().filter(|t| t.name == old) {
            track.name = new.to_string();
        }
        if let Ok(value) = serde_json::to_string(&list) {
            changed
                .properties
                .insert(recordings::keys::TRACKS.into(), value);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photos::{NewPhoto, PhotoReading};
    use crate::recordings::{AudioInput, NewRecording, RecordingKind, Segment, Track, Transcript};
    use knode_format::{NewNode, NodeUpdate, Timestamp};
    use std::os::unix::fs::PermissionsExt;

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    fn keep(
        space: &mut Space,
        node: &NodeId,
        name: &str,
        what: Keep,
        copy: Option<&Path>,
        by: &Provenance,
    ) -> Result<u64> {
        super::keep(space, node, name, None, what, copy, by)
    }

    fn restore(space: &mut Space, node: &NodeId, name: &str, by: &Provenance) -> Result<()> {
        super::restore(space, node, name, None, by)
    }

    /// The service running for `days` days from `from`, looking once a day. Returns when it ends.
    fn pass(space: &mut Space, from: Timestamp, days: i64) -> Timestamp {
        for day in 1..=days {
            let now = Timestamp(from.0 + day * DAY_MS);
            space.free_expired(now, &Provenance::system()).unwrap();
        }
        Timestamp(from.0 + days * DAY_MS)
    }

    /// Runs `work` while no new file can be written to `blobs/`, as when the disk is full.
    fn full_disk<T>(space: &mut Space, work: impl FnOnce(&mut Space) -> T) -> T {
        let blobs = space.path().join("blobs");
        let mode = |m| std::fs::set_permissions(&blobs, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        let done = work(space);
        mode(0o755).unwrap();
        done
    }

    fn png(size: usize) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(size, 1);
        bytes
    }

    struct Fixture {
        dir: tempfile::TempDir,
        space: Space,
        ada: Provenance,
        photo: NodeId,
    }

    /// A space with one photo, `board.png`, read.
    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("S.knode"), "S").unwrap();
        let ada = Provenance::person("Ada");
        let path = dir.path().join("board.png");
        std::fs::write(&path, png(5000)).unwrap();
        let library = crate::sources::provenance("photos-library");
        let photo = photos::create(
            &mut space,
            &NewPhoto {
                path,
                title: "Board".into(),
                project: None,
                metadata: Default::default(),
            },
            &library,
        )
        .unwrap()
        .id;
        Fixture {
            dir,
            space,
            ada,
            photo,
        }
    }

    fn read(f: &mut Fixture) {
        let reading = PhotoReading {
            engine: "Test".into(),
            text: "Ship on Friday".into(),
            ..Default::default()
        };
        photos::set_reading(&mut f.space, &f.photo, &reading, &f.ada).unwrap();
    }

    #[test]
    fn only_the_text_and_back() {
        let mut f = fixture();
        // Its text was not read: its file is still needed.
        assert!(
            keep(
                &mut f.space,
                &f.photo,
                "board.png",
                Keep::Text,
                None,
                &f.ada
            )
            .is_err()
        );
        assert!(!files(&f.space, None).unwrap()[0].has_text);
        read(&mut f);
        let listed = files(&f.space, Some("photos-library")).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].has_text && !listed[0].is_smaller);
        assert!(files(&f.space, Some("voice-memos")).unwrap().is_empty());

        let freed = keep(
            &mut f.space,
            &f.photo,
            "board.png",
            Keep::Text,
            None,
            &f.ada,
        )
        .unwrap();
        assert_eq!(freed, 5000);
        assert!(f.space.attachments(&f.photo).unwrap().is_empty());
        let body = f.space.get_node(&f.photo).unwrap().unwrap().body;
        assert!(body.contains("Ship on Friday"));
        let waiting = discarded(&f.space).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].name, "board.png");
        assert_eq!(waiting[0].until, waiting[0].at + KEEP_DAYS * DAY_MS);
        // The person's own file is where it was.
        assert_eq!(
            std::fs::read(f.dir.path().join("board.png")).unwrap(),
            png(5000)
        );

        restore(&mut f.space, &f.photo, "board.png", &f.ada).unwrap();
        assert_eq!(f.space.attachments(&f.photo).unwrap()[0].size, 5000);
        assert!(discarded(&f.space).unwrap().is_empty());
    }

    #[test]
    fn a_smaller_copy_takes_the_name_or_is_named_everywhere() {
        let mut f = fixture();
        read(&mut f);
        let same = f.dir.path().join("copy.png");
        std::fs::write(&same, png(900)).unwrap();
        let big = f.dir.path().join("big.png");
        std::fs::write(&big, png(5001)).unwrap();
        let smaller = Keep::Smaller;
        assert!(
            keep(
                &mut f.space,
                &f.photo,
                "board.png",
                smaller,
                Some(&big),
                &f.ada
            )
            .is_err()
        );
        assert_eq!(f.space.attachments(&f.photo).unwrap()[0].size, 5000);

        let by = f.ada.clone();
        let freed = keep(
            &mut f.space,
            &f.photo,
            "board.png",
            smaller,
            Some(&same),
            &by,
        )
        .unwrap();
        assert_eq!(freed, 4100);
        let now = f.space.attachments(&f.photo).unwrap();
        assert_eq!((now.len(), now[0].name.as_str()), (1, "board.png"));
        assert!(files(&f.space, None).unwrap()[0].is_smaller);
        assert!(
            keep(
                &mut f.space,
                &f.photo,
                "board.png",
                smaller,
                Some(&same),
                &by
            )
            .is_err()
        );
        restore(&mut f.space, &f.photo, "board.png", &by).unwrap();

        // Another type of file: the body and the properties name the copy, and back.
        let jpeg = f.dir.path().join("copy.jpg");
        std::fs::write(&jpeg, [b"\xff\xd8\xff\xe0".as_slice(), &[0; 500]].concat()).unwrap();
        keep(
            &mut f.space,
            &f.photo,
            "board.png",
            smaller,
            Some(&jpeg),
            &by,
        )
        .unwrap();
        assert_eq!(photos::get(&f.space, &f.photo).unwrap().file, "board.jpg");
        let body = f.space.get_node(&f.photo).unwrap().unwrap().body;
        assert!(body.contains("![[board.jpg]]") && !body.contains("![[board.png]]"));
        // Then only the text: restoring still brings the original.
        keep(&mut f.space, &f.photo, "board.jpg", Keep::Text, None, &by).unwrap();
        restore(&mut f.space, &f.photo, "board.png", &by).unwrap();
        assert_eq!(f.space.attachments(&f.photo).unwrap()[0].size, 5000);
        let photo = photos::get(&f.space, &f.photo).unwrap();
        assert_eq!(photo.file, "board.png");
        let body = f.space.get_node(&f.photo).unwrap().unwrap().body;
        assert!(body.contains("![[board.png]]") && !body.contains("![[board.jpg]]"));
    }

    #[test]
    fn discarded_files_are_freed_after_their_days_and_only_they() {
        let mut f = fixture();
        read(&mut f);
        // A file removed by hand is not a discarded one: only `free` takes it.
        let note = f
            .space
            .create_node(NewNode::note("N", ""), &f.ada)
            .unwrap()
            .id;
        f.space
            .attach(&note, "gone.bin", &[3u8; 70][..], &f.ada)
            .unwrap();
        f.space.detach(&note, "gone.bin", &f.ada).unwrap();
        keep(
            &mut f.space,
            &f.photo,
            "board.png",
            Keep::Text,
            None,
            &f.ada,
        )
        .unwrap();

        let now = Timestamp::now();
        let later = pass(&mut f.space, now, KEEP_DAYS - 1);
        assert_eq!(f.space.blob_bytes().unwrap(), 5070);
        assert_eq!(discarded(&f.space).unwrap().len(), 1);
        pass(&mut f.space, later, 1);
        assert!(discarded(&f.space).unwrap().is_empty());
        assert!(restore(&mut f.space, &f.photo, "board.png", &f.ada).is_err());
        assert_eq!(f.space.blob_bytes().unwrap(), 70);

        assert!(free(&mut f.space, &Provenance::agent("codex")).is_err());
        let ada = f.ada.clone();
        assert_eq!(free(&mut f.space, &ada).unwrap(), 70);
    }

    #[test]
    fn a_recording_keeps_its_transcript_and_is_not_transcribed_again() {
        let mut f = fixture();
        let path = f.dir.path().join("memo.wav");
        let mut wav = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
        wav.resize(4000, 0);
        std::fs::write(&path, wav).unwrap();
        let new = NewRecording {
            kind: RecordingKind::VoiceMemo,
            title: "Memo".into(),
            started_at: 1_790_000_000_000,
            ended_at: 1_790_000_060_000,
            project: None,
            audio: vec![AudioInput {
                path,
                track: Track::Mixed,
            }],
            key: None,
            app: None,
            summaries: false,
            original: None,
        };
        let ada = f.ada.clone();
        let id = recordings::create(&mut f.space, &new, &ada).unwrap().id;
        assert!(keep(&mut f.space, &id, "memo.wav", Keep::Text, None, &ada).is_err());
        let transcript = Transcript {
            language: Some("en-US".into()),
            engine: "Test".into(),
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 900,
                speaker: "Me".into(),
                text: "Hello".into(),
            }],
        };
        recordings::set_transcript(&mut f.space, &id, &transcript, &ada).unwrap();
        // A copy of another type renames the track too.
        let copy = f.dir.path().join("small.m4a");
        std::fs::write(
            &copy,
            [b"\0\0\0\x20ftypM4A ".as_slice(), &[0; 300]].concat(),
        )
        .unwrap();
        keep(
            &mut f.space,
            &id,
            "memo.wav",
            Keep::Smaller,
            Some(&copy),
            &ada,
        )
        .unwrap();
        assert_eq!(
            recordings::get(&f.space, &id).unwrap().tracks[0].name,
            "memo.m4a"
        );
        keep(&mut f.space, &id, "memo.m4a", Keep::Text, None, &ada).unwrap();
        let retry = recordings::retry(&mut f.space, &id, recordings::Stage::Transcript, &ada);
        assert!(
            retry
                .unwrap_err()
                .to_string()
                .contains("audio was not kept")
        );
        assert_eq!(
            recordings::get(&f.space, &id).unwrap().transcript,
            recordings::TranscriptState::Done
        );
    }

    /// Another photo with the same bytes, as two of a photo library can have.
    fn same_photo(f: &mut Fixture) -> NodeId {
        let path = f.dir.path().join("same.png");
        std::fs::write(&path, png(5000)).unwrap();
        let new = NewPhoto {
            path,
            title: "Same".into(),
            project: None,
            metadata: Default::default(),
        };
        let library = crate::sources::provenance("photos-library");
        let id = photos::create_separate(&mut f.space, &new, "photos-library:2", &library)
            .unwrap()
            .id;
        let reading = PhotoReading {
            engine: "Test".into(),
            text: "x".into(),
            ..Default::default()
        };
        photos::set_reading(&mut f.space, &id, &reading, &f.ada).unwrap();
        assert_ne!(id, f.photo);
        id
    }

    #[test]
    fn a_file_two_nodes_discarded_stays_until_the_days_of_the_last_are_over() {
        let mut f = fixture();
        read(&mut f);
        let (a, b, ada) = (f.photo, same_photo(&mut f), f.ada.clone());
        keep(&mut f.space, &a, "board.png", Keep::Text, None, &ada).unwrap();
        let later = pass(&mut f.space, Timestamp::now(), 20);
        keep(&mut f.space, &b, "same.png", Keep::Text, None, &ada).unwrap();
        // Its count starts today, when the other has ten days left.
        let mut now = later;
        for _ in 0..10 {
            now = pass(&mut f.space, now, 1);
        }
        let left = discarded(&f.space).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].node, b);
        restore(&mut f.space, &b, "same.png", &ada).unwrap();
        assert_eq!(f.space.attachments(&b).unwrap()[0].size, 5000);
    }

    #[test]
    fn a_file_removed_by_hand_elsewhere_can_still_be_undone() {
        let mut f = fixture();
        read(&mut f);
        let (a, b, ada) = (f.photo, same_photo(&mut f), f.ada.clone());
        keep(&mut f.space, &a, "board.png", Keep::Text, None, &ada).unwrap();
        f.space.detach(&b, "same.png", &ada).unwrap();
        let removal = f.space.changes(1, None).unwrap()[0].id;
        pass(&mut f.space, Timestamp::now(), KEEP_DAYS + 1);
        assert!(discarded(&f.space).unwrap().is_empty());
        f.space.undo(removal, &ada, false).unwrap();
        assert_eq!(f.space.attachments(&b).unwrap()[0].size, 5000);
    }

    #[test]
    fn a_wrong_clock_does_not_free_anything_early() {
        let mut f = fixture();
        read(&mut f);
        let ada = f.ada.clone();
        keep(&mut f.space, &f.photo, "board.png", Keep::Text, None, &ada).unwrap();
        let (now, system) = (Timestamp::now(), Provenance::system());
        for days in [400, 0, 800, -300, 0] {
            let wrong = Timestamp(now.0 + days * DAY_MS);
            assert!(f.space.free_expired(wrong, &system).unwrap().is_empty());
        }
        assert_eq!(discarded(&f.space).unwrap().len(), 1);
        restore(&mut f.space, &f.photo, "board.png", &ada).unwrap();
    }

    #[test]
    fn a_full_disk_leaves_the_file_attached() {
        let mut f = fixture();
        read(&mut f);
        let copy = f.dir.path().join("small.png");
        std::fs::write(&copy, png(100)).unwrap();
        let (id, ada) = (f.photo, f.ada.clone());
        let smaller =
            |space: &mut Space| keep(space, &id, "board.png", Keep::Smaller, Some(&copy), &ada);
        assert!(full_disk(&mut f.space, smaller).is_err());
        assert_eq!(f.space.attachments(&id).unwrap()[0].size, 5000);
        assert!(discarded(&f.space).unwrap().is_empty());

        // Putting back writes no file, so it works on a full disk too.
        smaller(&mut f.space).unwrap();
        full_disk(&mut f.space, |s| restore(s, &id, "board.png", &ada)).unwrap();
        let files = f.space.attachments(&id).unwrap();
        assert_eq!((files.len(), files[0].size), (1, 5000));
    }

    #[test]
    fn a_change_that_cannot_be_written_whole_is_not_written() {
        let mut f = fixture();
        read(&mut f);
        let copy = f.dir.path().join("small.jpg");
        std::fs::write(&copy, [b"\xff\xd8\xff\xe0".as_slice(), &[0; 500]].concat()).unwrap();
        let (id, ada) = (f.photo, f.ada.clone());
        // Any write that fails after the file was taken out: here, the list of what was discarded.
        let db = rusqlite::Connection::open(f.space.path().join("knode.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON settings BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
        for (what, copy) in [(Keep::Text, None), (Keep::Smaller, Some(copy.as_path()))] {
            assert!(keep(&mut f.space, &id, "board.png", what, copy, &ada).is_err());
            let files = f.space.attachments(&id).unwrap();
            assert_eq!((files.len(), files[0].size), (1, 5000));
            assert_eq!(photos::get(&f.space, &id).unwrap().file, "board.png");
        }
        db.execute_batch("DROP TRIGGER broken").unwrap();
    }

    #[test]
    fn only_the_file_the_person_saw_is_replaced_and_a_new_one_is_not_taken_for_the_copy() {
        let mut f = fixture();
        read(&mut f);
        let copy = f.dir.path().join("small.png");
        std::fs::write(&copy, png(100)).unwrap();
        let (id, ada) = (f.photo, f.ada.clone());
        let seen = files(&f.space, None).unwrap()[0].hash.clone();
        keep(
            &mut f.space,
            &id,
            "board.png",
            Keep::Smaller,
            Some(&copy),
            &ada,
        )
        .unwrap();
        // The person puts another original where the copy was.
        f.space.detach(&id, "board.png", &ada).unwrap();
        f.space
            .attach(&id, "board.png", &png(7000)[..], &ada)
            .unwrap();
        let stale = super::keep(
            &mut f.space,
            &id,
            "board.png",
            Some(&seen),
            Keep::Text,
            None,
            &ada,
        );
        assert!(stale.unwrap_err().to_string().contains("changed"));
        assert!(!files(&f.space, None).unwrap()[0].is_smaller);
        keep(&mut f.space, &id, "board.png", Keep::Text, None, &ada).unwrap();
        // Both originals can be put back, each by its hash.
        let listed = discarded(&f.space).unwrap();
        assert_eq!(listed.len(), 2);
        for file in &listed {
            super::restore(&mut f.space, &id, &file.name, Some(&file.hash), &ada).unwrap();
        }
        let mut sizes: Vec<_> = f.space.attachments(&id).unwrap();
        sizes.sort_by_key(|a| a.size);
        let sizes: Vec<_> = sizes.iter().map(|a| a.size).collect();
        assert_eq!(sizes, [5000, 7000]);
    }

    #[test]
    fn deleting_or_purging_a_note_loses_no_file_another_can_put_back() {
        let mut f = fixture();
        read(&mut f);
        let (a, b, ada) = (f.photo, same_photo(&mut f), f.ada.clone());
        keep(&mut f.space, &a, "board.png", Keep::Text, None, &ada).unwrap();
        // Another note with the file is purged: the file stays for the one that discarded it.
        f.space.purge(&b, &ada).unwrap();
        assert_eq!(discarded(&f.space).unwrap().len(), 1);
        assert_eq!(f.space.purge_blobs(&ada).unwrap().len(), 0);
        // Its own note is deleted: still listed, and back once the note is.
        f.space.delete_node(&a, &ada).unwrap();
        let deletion = f.space.changes(1, None).unwrap()[0].id;
        assert_eq!(discarded(&f.space).unwrap()[0].title, "Board");
        let refused = restore(&mut f.space, &a, "board.png", &ada).unwrap_err();
        assert!(refused.to_string().contains("note back first"));
        f.space.undo(deletion, &ada, false).unwrap();
        restore(&mut f.space, &a, "board.png", &ada).unwrap();
        // Purging it is the person's own choice: what it had discarded goes with it.
        keep(&mut f.space, &a, "board.png", Keep::Text, None, &ada).unwrap();
        f.space.purge(&a, &ada).unwrap();
        assert!(discarded(&f.space).unwrap().is_empty());
        assert_eq!(f.space.blob_bytes().unwrap(), 0);
    }

    #[test]
    fn undoing_a_discard_in_the_history_leaves_nothing_to_put_back() {
        let mut f = fixture();
        read(&mut f);
        let ada = f.ada.clone();
        keep(&mut f.space, &f.photo, "board.png", Keep::Text, None, &ada).unwrap();
        let removal = f.space.changes(1, None).unwrap()[0].id;
        f.space.undo(removal, &ada, false).unwrap();
        assert!(discarded(&f.space).unwrap().is_empty());
        pass(&mut f.space, Timestamp::now(), KEEP_DAYS + 1);
        assert!(f.space.blob_bytes().unwrap() == 5000);
        // An update of the note by anyone changes nothing either.
        let update = NodeUpdate {
            body: Some("x".into()),
            ..Default::default()
        };
        let agent = Provenance::agent("codex");
        f.space.update_node(&f.photo, update, &agent).unwrap();
        let text = Keep::Text;
        assert!(keep(&mut f.space, &f.photo, "board.png", text, None, &agent).is_err());
        assert_eq!(f.space.attachments(&f.photo).unwrap().len(), 1);
    }

    #[test]
    fn a_meeting_without_one_of_its_tracks_is_not_transcribed_again() {
        let mut f = fixture();
        let ada = f.ada.clone();
        let track = |name: &str, byte: u8, track| {
            let path = f.dir.path().join(name);
            std::fs::write(&path, vec![byte; 4000]).unwrap();
            AudioInput { track, path }
        };
        let new = NewRecording {
            kind: RecordingKind::Meeting,
            title: "Call".into(),
            started_at: 0,
            ended_at: 1000,
            project: None,
            key: Some("k".into()),
            app: None,
            summaries: false,
            original: None,
            audio: vec![
                track("mic.wav", 1, Track::Microphone),
                track("others.wav", 2, Track::System),
            ],
        };
        let id = recordings::create(&mut f.space, &new, &ada).unwrap().id;
        let transcript = Transcript {
            engine: "Test".into(),
            language: None,
            segments: vec![Segment {
                start_ms: 0,
                end_ms: 900,
                speaker: "Me".into(),
                text: "Hello".into(),
            }],
        };
        let made = recordings::set_transcript(&mut f.space, &id, &transcript, &ada).unwrap();
        let others = made.tracks[1].name.clone();
        keep(&mut f.space, &id, &others, Keep::Text, None, &ada).unwrap();
        let again = recordings::Stage::Transcript;
        assert!(recordings::retry(&mut f.space, &id, again, &ada).is_err());
        let still = recordings::get(&f.space, &id).unwrap();
        assert_eq!(still.transcript, recordings::TranscriptState::Done);
        restore(&mut f.space, &id, &others, &ada).unwrap();
        recordings::retry(&mut f.space, &id, again, &ada).unwrap();
    }
}

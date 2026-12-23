//! What a space keeps of a photo, video or audio file it holds: the original, a smaller copy, or
//! only the text read in it.
//!
//! [`files`] lists the media files of a space, or those one source added, with what can be done to
//! each. [`keep`] does it to one file, [`restore`] takes it back, and [`free`] gives the room back.
//! What leaves the space is only its own copy: the person's file outside it is never touched.
//!
//! Nothing is lost at once. The file stays in the space's `blobs/` for [`KEEP_DAYS`] days, noted in
//! the node's [`DISCARDED`] property, and can be restored until then; [`free_expired`] frees it
//! after. Only photos that were read and recordings that were transcribed can be kept as text.
//! Making the smaller copy needs the device's codecs, so the app makes it and hands it over.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::Path;

use knode_format::{Error, NodeId, Provenance, Result, Space, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{photos, recordings};

/// The node property with the files a person chose not to keep, as JSON: [`Discarded`] entries.
pub const DISCARDED: &str = "media.discarded";

/// How many days a discarded file can be restored.
pub const KEEP_DAYS: i64 = 30;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What to keep of a media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// A smaller copy in its place.
    Smaller,
    /// Only the text read in it.
    Text,
}

/// A file a person chose not to keep, still in the space until [`free_expired`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discarded {
    /// Its name in the node.
    pub name: String,
    /// The hash of its bytes.
    pub hash: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was discarded, in Unix milliseconds.
    pub at: i64,
    /// The name of the smaller copy kept in its place; none when only the text is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smaller: Option<String>,
    /// The hash of the smaller copy, once it was discarded too: it is freed with the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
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
    /// The file.
    #[serde(flatten)]
    pub file: Discarded,
    /// When it is freed, in Unix milliseconds.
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
        let entries = entries(space, &file.node_id)?;
        found.push(MediaFile {
            has_text: has_text(space, &file.node_id, kind)?,
            is_smaller: entries
                .iter()
                .any(|e| e.smaller.as_deref() == Some(&file.name)),
            node: file.node_id,
            title: file.node_title.unwrap_or_default(),
            name: file.name,
            size: file.size,
            media_type: file.media_type,
            added_by: file.created_by.actor,
        });
    }
    Ok(found)
}

/// Keeps a smaller copy of a file (`copy`, made on this device) or only its text. Returns the bytes
/// the space will have back once the file is freed. Fails, changing nothing, when the text was not
/// read yet or the copy is not smaller.
pub fn keep(
    space: &mut Space,
    node: &NodeId,
    name: &str,
    keep: Keep,
    copy: Option<&Path>,
    by: &Provenance,
) -> Result<u64> {
    let owner = space.get_node(node)?.ok_or(Error::NotFound(*node))?;
    let file = space
        .attachment(node, name)?
        .ok_or_else(|| Error::Invalid(format!("{} has no file named {name}", owner.title)))?;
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
    let mut list = entries(space, node)?;
    if keep == Keep::Text {
        space.detach(node, name, by)?;
        // The smaller copy of a file goes too: what is noted is its original.
        if let Some(entry) = list.iter_mut().find(|e| e.smaller.as_deref() == Some(name)) {
            entry.smaller = None;
            entry.copy = Some(file.hash.clone());
            entry.at = Timestamp::now().0;
        } else {
            list.push(note(name, &file.hash, file.size, None));
        }
        write(space, node, &list, by)?;
        return Ok(file.size);
    }

    if list.iter().any(|e| e.smaller.as_deref() == Some(name)) {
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
    let source = File::open(copy)?;
    space.detach(node, name, by)?;
    let kept = match space.attach(node, &wanted, source, by) {
        Ok(kept) => kept,
        Err(e) => {
            put_back(space, node, name, &file.hash, by)?;
            return Err(e);
        }
    };
    rename(space, node, name, &kept.name, by)?;
    list.push(note(name, &file.hash, file.size, Some(kept.name)));
    write(space, node, &list, by)?;
    Ok(file.size - size)
}

/// Puts back a file of a node that was discarded, in place of its smaller copy if it had one.
/// Fails when it was freed already.
pub fn restore(space: &mut Space, node: &NodeId, name: &str, by: &Provenance) -> Result<()> {
    let mut list = entries(space, node)?;
    let index = list
        .iter()
        .position(|e| e.name == name)
        .ok_or_else(|| Error::Invalid(format!("{name} was not discarded")))?;
    let entry = list.remove(index);
    if space.blob_path(&entry.hash)?.is_none_or(|p| !p.is_file()) {
        return Err(Error::Invalid(format!(
            "{name} is no longer in the space: it was freed"
        )));
    }
    if let Some(smaller) = &entry.smaller {
        space.detach(node, smaller, by)?;
    }
    let restored = put_back(space, node, &entry.name, &entry.hash, by)?;
    rename(
        space,
        node,
        entry.smaller.as_deref().unwrap_or(&entry.name),
        &restored,
        by,
    )?;
    write(space, node, &list, by)
}

/// The files that can still be restored, the last discarded first.
pub fn discarded(space: &Space) -> Result<Vec<DiscardedFile>> {
    let mut found = Vec::new();
    for node in nodes_with_discarded(space)? {
        let title = space.get_node(&node)?.map(|n| n.title).unwrap_or_default();
        for file in entries(space, &node)? {
            if space.blob_path(&file.hash)?.is_some_and(|p| p.is_file()) {
                found.push(DiscardedFile {
                    node,
                    title: title.clone(),
                    until: file.at + KEEP_DAYS * DAY_MS,
                    file,
                });
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.file.at));
    Ok(found)
}

/// Frees at once every discarded or removed file, which can then not be restored. Only a person
/// can. Returns the bytes freed.
pub fn free(space: &mut Space, by: &Provenance) -> Result<u64> {
    let before = space.blob_bytes()?;
    space.purge_blobs(by)?;
    for node in nodes_with_discarded(space)? {
        write(space, &node, &[], by)?;
    }
    Ok(before.saturating_sub(space.blob_bytes()?))
}

/// Frees the files discarded more than [`KEEP_DAYS`] days before `now`, as the person who
/// discarded them was told. Returns the bytes freed.
pub fn free_expired(space: &mut Space, now: Timestamp, by: &Provenance) -> Result<u64> {
    let before = space.blob_bytes()?;
    let mut hashes = BTreeSet::new();
    let mut changed = Vec::new();
    for node in nodes_with_discarded(space)? {
        let (old, left): (Vec<_>, Vec<_>) = entries(space, &node)?
            .into_iter()
            .partition(|e| e.at + KEEP_DAYS * DAY_MS <= now.0);
        if !old.is_empty() {
            hashes.extend(
                old.into_iter()
                    .flat_map(|e| [Some(e.hash), e.copy])
                    .flatten(),
            );
            changed.push((node, left));
        }
    }
    if hashes.is_empty() {
        return Ok(0);
    }
    space.drop_unused_blobs(hashes, by)?;
    for (node, left) in changed {
        write(space, &node, &left, by)?;
    }
    Ok(before.saturating_sub(space.blob_bytes()?))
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

fn note(name: &str, hash: &str, size: u64, smaller: Option<String>) -> Discarded {
    Discarded {
        name: name.to_string(),
        hash: hash.to_string(),
        size,
        at: Timestamp::now().0,
        smaller,
        copy: None,
    }
}

fn entries(space: &Space, node: &NodeId) -> Result<Vec<Discarded>> {
    Ok(space
        .property(node, DISCARDED)?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

fn write(space: &mut Space, node: &NodeId, list: &[Discarded], by: &Provenance) -> Result<()> {
    if list.is_empty() {
        space.remove_property(node, DISCARDED)?;
    } else {
        let value = serde_json::to_string(list).unwrap_or_default();
        space.set_property(node, DISCARDED, &value, by)?;
    }
    Ok(())
}

fn nodes_with_discarded(space: &Space) -> Result<Vec<NodeId>> {
    Ok(space
        .find_by_property_key(DISCARDED)?
        .into_iter()
        .map(|n| n.id)
        .collect())
}

/// Attaches a blob of the space to a node again and returns the name it got.
fn put_back(
    space: &mut Space,
    node: &NodeId,
    name: &str,
    hash: &str,
    by: &Provenance,
) -> Result<String> {
    let path = space
        .blob_path(hash)?
        .ok_or_else(|| Error::Invalid(format!("{name} is no longer in the space")))?;
    Ok(space.attach(node, name, File::open(path)?, by)?.name)
}

/// Makes the body and the properties of a photo or a recording name `new` instead of `old`.
fn rename(space: &mut Space, node: &NodeId, old: &str, new: &str, by: &Provenance) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let current = space.get_node(node)?.ok_or(Error::NotFound(*node))?;
    let body = current
        .body
        .replace(&format!("![[{old}]]"), &format!("![[{new}]]"));
    if body != current.body {
        let update = knode_format::NodeUpdate {
            body: Some(body),
            ..Default::default()
        };
        space.update_node(node, update, by)?;
    }
    if space.property(node, photos::keys::FILE)?.as_deref() == Some(old) {
        space.set_property(node, photos::keys::FILE, new, by)?;
    }
    if let Some(tracks) = space.property(node, recordings::keys::TRACKS)?
        && let Ok(mut list) = serde_json::from_str::<Vec<recordings::AudioTrack>>(&tracks)
    {
        for track in list.iter_mut().filter(|t| t.name == old) {
            track.name = new.to_string();
        }
        let value = serde_json::to_string(&list).unwrap_or(tracks);
        space.set_property(node, recordings::keys::TRACKS, &value, by)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photos::{NewPhoto, PhotoReading};
    use crate::recordings::{AudioInput, NewRecording, RecordingKind, Segment, Track, Transcript};
    use knode_format::NewNode;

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
        assert_eq!(waiting[0].file.name, "board.png");
        // The person's own file is where it was.
        assert_eq!(
            std::fs::read(f.dir.path().join("board.png")).unwrap(),
            png(5000)
        );

        restore(&mut f.space, &f.photo, "board.png", &f.ada).unwrap();
        assert_eq!(f.space.attachments(&f.photo).unwrap()[0].size, 5000);
        assert!(discarded(&f.space).unwrap().is_empty());
        assert_eq!(f.space.property(&f.photo, DISCARDED).unwrap(), None);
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

        let system = Provenance::system();
        let now = Timestamp::now();
        assert_eq!(free_expired(&mut f.space, now, &system).unwrap(), 0);
        let later = Timestamp(now.0 + (KEEP_DAYS + 1) * DAY_MS);
        assert_eq!(free_expired(&mut f.space, later, &system).unwrap(), 5000);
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
}

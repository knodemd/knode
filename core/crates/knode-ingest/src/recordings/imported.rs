//! Meetings another app recorded, transcribed and summarised, such as Granola: [`take_in`]
//! stores one as the same nodes as a meeting Knode records, so people and agents find them in
//! the same way, a `meeting` with its minutes and a `transcript` `derived-from` it.
//!
//! There is no audio: the app that recorded it did the work, so nothing is left for the device
//! to do. When the other app changes a meeting, only the part that changed there is written
//! again, so what a person corrected here in the other parts stays. What is written outside
//! the minutes is never touched, and a meeting deleted here does not come back.

use std::collections::{BTreeMap, BTreeSet};

use knode_format::{
    NewNode, NodeId, NodeUpdate, Properties, Provenance, Result, Space, link_kinds,
};
use sha2::{Digest, Sha256};

use crate::chats::slack::clean_title;

use super::{
    MEETING_KIND, MINUTES_END, MINUTES_START, Segment, Source, SummaryState, TranscriptState,
    find_by_key, get, header, keys, one_line, place_minutes, place_transcript, render_turns,
};

/// The fingerprint of each part as the other app last gave it, as JSON: tells what changed
/// there from what a person changed here.
const PARTS: &str = "recording.imported";
/// The project the meeting was filed in, so one a person took out of it stays out.
const FILED: &str = "recording.filed";

/// A meeting of another app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedMeeting {
    /// What finds it again: `granola:<id>`.
    pub key: String,
    /// Where it comes from.
    pub source: Source,
    /// The name of the app, for people: `Granola`.
    pub app: String,
    /// Its title.
    pub title: String,
    /// When it started, in Unix milliseconds.
    pub started_at: i64,
    /// When it ended, in Unix milliseconds; the same as `started_at` when it is not known.
    pub ended_at: i64,
    /// The project it belongs to.
    pub project: Option<NodeId>,
    /// The names of who was there.
    pub people: Vec<String>,
    /// Its page in the app.
    pub link: Option<String>,
    /// The minutes the app wrote, in Markdown.
    pub summary: Option<String>,
    /// What was said, or `None` when the app does not give it.
    pub transcript: Option<ImportedTranscript>,
}

/// What was said in a meeting of another app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedTranscript {
    /// What was said, in order, with its time from the start of the meeting.
    pub segments: Vec<Segment>,
    /// Whether the times are real. An app may give none, and none are shown then.
    pub timed: bool,
}

/// What [`take_in`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakenIn {
    /// It was not in the space.
    Created,
    /// Something of it changed.
    Updated,
    /// The space has it as it is.
    Unchanged,
    /// The space had it and it was deleted, or moved to another space: it stays out.
    Gone,
}

/// Stores a meeting, or brings the one with its key in step. Taking in the same one twice
/// changes nothing, and one that was cut short is made whole.
///
/// `gone` holds the keys of the recordings deleted from the space. It is read the first time it is
/// needed, since it takes the whole history: give the same one, `None` at first, for a batch.
pub fn take_in(
    space: &mut Space,
    meeting: &ImportedMeeting,
    gone: &mut Option<BTreeSet<String>>,
    by: &Provenance,
) -> Result<TakenIn> {
    let title = match clean_title(&meeting.title) {
        t if t.is_empty() => format!("{} meeting", meeting.app),
        t => t,
    };
    let (id, created) = match find_by_key(space, &meeting.key)? {
        Some(id) => (id, false),
        None => {
            if gone.is_none() {
                *gone = Some(space.deleted_property_values(keys::KEY)?);
            }
            if gone.as_ref().is_some_and(|g| g.contains(&meeting.key)) {
                return Ok(TakenIn::Gone);
            }
            (create(space, meeting, &title, by)?, true)
        }
    };

    let old: BTreeMap<String, String> = space
        .property(&id, PARTS)?
        .and_then(|p| serde_json::from_str(&p).ok())
        .unwrap_or_default();
    let mut parts = old.clone();
    let mut props = Properties::new();

    let is_new = |name: &str, text: &str, parts: &mut BTreeMap<String, String>| {
        let mark = fingerprint(text);
        old.get(name) != Some(&mark) && {
            parts.insert(name.into(), mark);
            true
        }
    };

    if is_new("title", &title, &mut parts) && get(space, &id)?.title != title {
        space.update_node(
            &id,
            NodeUpdate {
                title: Some(title.clone()),
                ..Default::default()
            },
            by,
        )?;
    }
    // One given before stays when the app stops giving it.
    if let Some(transcript) = &meeting.transcript {
        let turns = render_turns(&transcript.segments, transcript.timed);
        if is_new("transcript", &turns, &mut parts) {
            let recording = get(space, &id)?;
            let body = format!("Transcribed by {}.{turns}", meeting.app);
            place_transcript(space, &recording, body, by)?;
            props.insert(
                keys::TRANSCRIPT.into(),
                TranscriptState::Done.as_str().into(),
            );
        }
    }
    if let Some(minutes) = minutes(meeting)
        && is_new("minutes", &minutes, &mut parts)
    {
        let recording = get(space, &id)?;
        place_minutes(space, &recording, &minutes, by)?;
        props.insert(keys::SUMMARY.into(), SummaryState::Done.as_str().into());
    }

    let mut filed = false;
    if let Some(project) = &meeting.project
        && space.property(&id, FILED)?.is_none()
    {
        if get(space, &id)?.project.is_none() {
            space.link(&id, project, link_kinds::PART_OF, by)?;
            filed = true;
        }
        props.insert(FILED.into(), project.to_string());
    }

    // Last: a step that failed is done again the next time.
    if parts != old {
        props.insert(
            PARTS.into(),
            serde_json::to_string(&parts).unwrap_or_default(),
        );
    }
    if !props.is_empty() {
        space.set_properties(&id, &props, by)?;
    }
    Ok(if created {
        TakenIn::Created
    } else if parts != old || filed {
        TakenIn::Updated
    } else {
        TakenIn::Unchanged
    })
}

fn create(
    space: &mut Space,
    meeting: &ImportedMeeting,
    title: &str,
    by: &Provenance,
) -> Result<NodeId> {
    let ended_at = meeting.ended_at.max(meeting.started_at);
    let mut body = header(meeting.started_at, ended_at, &chrono::Local);
    let people: Vec<String> = meeting
        .people
        .iter()
        .map(|p| one_line(p))
        .filter(|p| !p.is_empty())
        .collect();
    if !people.is_empty() {
        body.push_str(&format!("\n\nWith {}.", people.join(", ")));
    }
    if let Some(link) = meeting.link.as_deref().filter(|l| is_web_link(l)) {
        body.push_str(&format!("\n\n[Open in {}](<{link}>)", meeting.app));
    }
    body.push('\n');
    let props = Properties::from([
        (keys::KEY.into(), meeting.key.clone()),
        (keys::SOURCE.into(), meeting.source.to_string()),
        (keys::APP.into(), meeting.app.clone()),
        (keys::STARTED_AT.into(), meeting.started_at.to_string()),
        (keys::ENDED_AT.into(), ended_at.to_string()),
        (
            keys::DURATION_MS.into(),
            (ended_at - meeting.started_at).to_string(),
        ),
        (
            keys::TRANSCRIPT.into(),
            TranscriptState::Unavailable.to_string(),
        ),
        (keys::SUMMARY.into(), SummaryState::Off.to_string()),
    ]);
    let node = space.create_node_with_properties(
        NewNode::note(title, body).with_kind(MEETING_KIND),
        &props,
        by,
    )?;
    Ok(node.id)
}

/// The minutes the app wrote, or `None` when there are none.
fn minutes(meeting: &ImportedMeeting) -> Option<String> {
    // A line that reads as a marker would end the block early.
    let lines: Vec<&str> = meeting
        .summary
        .as_deref()?
        .lines()
        .filter(|l| ![MINUTES_START, MINUTES_END].contains(&l.trim()))
        .collect();
    let summary = lines.join("\n");
    let summary = summary.trim();
    (!summary.is_empty())
        .then(|| format!("## Summary\n\n{summary}\n\n_Written by {}._", meeting.app))
}

fn is_web_link(link: &str) -> bool {
    link.starts_with("https://") && !link.contains(['<', '>', ' ', '\n'])
}

fn fingerprint(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use knode_format::{Node, kinds};

    use super::super::{Stage, failed, pending, retry};
    use super::*;

    fn by() -> Provenance {
        crate::sources::provenance("granola")
    }

    fn space(dir: &std::path::Path) -> Space {
        Space::create(dir.join("Work.knode"), "Work").unwrap()
    }

    fn meeting() -> ImportedMeeting {
        ImportedMeeting {
            key: "granola:not_1".into(),
            source: Source::Granola,
            app: "Granola".into(),
            title: "Budget".into(),
            started_at: 1_795_343_400_000,
            ended_at: 1_795_345_200_000,
            project: None,
            people: vec!["Ana".into(), "Bo".into()],
            link: Some("https://notes.granola.ai/d/1".into()),
            summary: Some("### Money\n\n- Spent all".into()),
            transcript: Some(ImportedTranscript {
                segments: vec![Segment {
                    start_ms: 5_000,
                    end_ms: 6_000,
                    speaker: "Me".into(),
                    text: "Hello".into(),
                }],
                timed: true,
            }),
        }
    }

    fn take(space: &mut Space, meeting: &ImportedMeeting, by: &Provenance) -> Result<TakenIn> {
        take_in(space, meeting, &mut None, by)
    }

    #[test]
    fn a_title_no_note_can_have_is_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        let mut odd = meeting();
        odd.title = "[Weekly] Acme | Intro".into();
        take(&mut space, &odd, &by()).unwrap();
        assert_eq!(node(&space).title, "Weekly Acme Intro");
        assert_eq!(take(&mut space, &odd, &by()).unwrap(), TakenIn::Unchanged);
        odd.title = "[|]".into();
        take(&mut space, &odd, &by()).unwrap();
        assert_eq!(node(&space).title, "Granola meeting");
    }

    fn node(space: &Space) -> Node {
        let id = find_by_key(space, "granola:not_1").unwrap().unwrap();
        space.get_node(&id).unwrap().unwrap()
    }

    fn transcript(space: &Space) -> Node {
        let id = get(space, &node(space).id).unwrap().transcript_id.unwrap();
        space.get_node(&id).unwrap().unwrap()
    }

    fn write(space: &mut Space, id: &NodeId, body: String) {
        let update = NodeUpdate {
            body: Some(body),
            ..Default::default()
        };
        space
            .update_node(id, update, &Provenance::person("Ada"))
            .unwrap();
    }

    #[test]
    fn a_meeting_reads_like_one_of_knode() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        assert_eq!(
            take(&mut space, &meeting(), &by()).unwrap(),
            TakenIn::Created
        );
        let recording = get(&space, &node(&space).id).unwrap();
        assert_eq!(recording.source, Source::Granola);
        assert_eq!(recording.transcript, TranscriptState::Done);
        assert_eq!(recording.summary, SummaryState::Done);
        assert_eq!(recording.duration_ms, 1_800_000);
        let body = node(&space).body;
        for part in [
            "(30 minutes).",
            "With Ana, Bo.",
            "[Open in Granola](<https://notes.granola.ai/d/1>)",
            "- Spent all",
            "[[Transcript: Budget",
        ] {
            assert!(body.contains(part), "{part} is not in {body}");
        }
        assert_eq!(
            transcript(&space).body,
            "Transcribed by Granola.\n\n**Me** (00:00:05): Hello\n"
        );
        assert!(pending(&space).unwrap().is_empty());
        assert_eq!(
            take(&mut space, &meeting(), &by()).unwrap(),
            TakenIn::Unchanged
        );
    }

    #[test]
    fn only_what_changed_there_is_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        take(&mut space, &meeting(), &by()).unwrap();
        let t = transcript(&space);
        write(&mut space, &t.id, t.body.replace("Hello", "Hello, Ana"));
        let n = node(&space);
        write(&mut space, &n.id, format!("{}\nMine.\n", n.body));

        let mut changed = meeting();
        changed.summary = Some("New minutes".into());
        assert_eq!(take(&mut space, &changed, &by()).unwrap(), TakenIn::Updated);
        let body = node(&space).body;
        assert!(body.contains("New minutes") && !body.contains("Spent all"));
        assert!(body.contains("Mine."));
        assert!(transcript(&space).body.contains("Hello, Ana"));
    }

    #[test]
    fn a_deleted_meeting_stays_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        take(&mut space, &meeting(), &by()).unwrap();
        let id = node(&space).id;
        space.delete_node(&id, &Provenance::person("Ada")).unwrap();
        let mut changed = meeting();
        changed.title = "Other".into();
        assert_eq!(take(&mut space, &changed, &by()).unwrap(), TakenIn::Gone);
    }

    #[test]
    fn it_is_filed_once_even_later() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        take(&mut space, &meeting(), &by()).unwrap();
        let project = space
            .create_node(NewNode::note("Oats", "").with_kind(kinds::PROJECT), &by())
            .unwrap();
        let mut filed = meeting();
        filed.project = Some(project.id);
        assert_eq!(take(&mut space, &filed, &by()).unwrap(), TakenIn::Updated);
        let id = node(&space).id;
        assert_eq!(get(&space, &id).unwrap().project, Some(project.id));
        // Taken out by the person: it stays out.
        space.unlink(&id, &project.id, link_kinds::PART_OF).unwrap();
        assert_eq!(take(&mut space, &filed, &by()).unwrap(), TakenIn::Unchanged);
        assert_eq!(get(&space, &id).unwrap().project, None);
    }

    #[test]
    fn without_a_transcript_nothing_waits_for_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        let mut bare = meeting();
        bare.transcript = None;
        bare.summary = Some(format!("a\n{MINUTES_END}\nb"));
        take(&mut space, &bare, &by()).unwrap();
        let id = node(&space).id;
        assert_eq!(
            get(&space, &id).unwrap().transcript,
            TranscriptState::Unavailable
        );
        assert!(pending(&space).unwrap().is_empty());
        assert!(failed(&space).unwrap().is_empty());
        assert!(retry(&mut space, &id, Stage::Transcript, &by()).is_err());
        assert!(node(&space).body.contains("a\nb"));
    }

    #[test]
    fn times_the_app_does_not_know_are_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = space(dir.path());
        let mut untimed = meeting();
        untimed.transcript.as_mut().unwrap().timed = false;
        take(&mut space, &untimed, &by()).unwrap();
        assert!(transcript(&space).body.contains("**Me**: Hello"));
    }
}

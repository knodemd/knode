//! The connector against Granola in memory, answering as its OpenAPI description says.

use std::io;
use std::sync::Mutex;

use knode_format::{NewNode, NodeSummary, kinds};
use knode_ingest::recordings::{self, TranscriptState};
use serde_json::{Value, json};

use super::super::gmail::http::query_pairs;
use super::super::mail_test_support::MemSecrets;
use super::*;

const KEY: &str = "grn_test1234";

#[derive(Default)]
struct Granola {
    notes: Vec<Value>,
    folders: Vec<Value>,
    asked: Vec<String>,
    /// Notes whose transcript is too long to come with them.
    long: Vec<String>,
    no_transcripts: bool,
    stale_pages: bool,
    status: Option<u16>,
    /// Notes that cannot be given.
    broken: Vec<String>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Granola>>);

impl Fake {
    fn with<T>(&self, f: impl FnOnce(&mut Granola) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }

    /// The notes asked for one by one since the last time.
    fn downloaded(&self) -> usize {
        self.with(|g| {
            let n = g.asked.iter().filter(|a| a.contains("include=")).count();
            g.asked.clear();
            n
        })
    }
}

fn time(value: &Value) -> DateTime<Utc> {
    value.as_str().unwrap().parse().unwrap()
}

impl Http for Fake {
    fn get(&self, url: &str, bearer: &str) -> io::Result<HttpResponse> {
        let mut g = self.0.lock().unwrap();
        let path = url.strip_prefix(API).expect("only Granola is asked");
        g.asked.push(path.to_string());
        if bearer != KEY {
            return Ok(HttpResponse::json(401, &json!({"code": "INVALID_API_KEY"})));
        }
        if let Some(status) = g.status {
            return Ok(HttpResponse::json(status, &json!({})));
        }
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let query = query_pairs(query);
        let get = |k: &str| query.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let page = |items: Vec<Value>, name: &str| {
            let start: usize = get("cursor").map_or(0, |c| c.parse().unwrap());
            let size: usize = get("page_size").map_or(2, |c| c.parse().unwrap());
            assert!((1..=30).contains(&size));
            let end = (start + size).min(items.len());
            let more = end < items.len();
            json!({name: items[start..end], "hasMore": more,
                   "cursor": more.then(|| end.to_string())})
        };
        let answer = match path.trim_start_matches('/').split('/').collect::<Vec<_>>()[..] {
            ["folders"] => page(g.folders.clone(), "folders"),
            ["notes"] => {
                if g.stale_pages && get("cursor").is_some() {
                    return Ok(HttpResponse::json(400, &json!({})));
                }
                let after = |k: &str, note: &Value, field: &str| {
                    get(k).is_none_or(|t| time(&note[field]) > t.parse::<DateTime<Utc>>().unwrap())
                };
                let mut notes: Vec<Value> = g
                    .notes
                    .iter()
                    .filter(|n| after("updated_after", n, "updated_at"))
                    .filter(|n| after("created_after", n, "created_at"))
                    .cloned()
                    .collect();
                notes.sort_by_key(|n| std::cmp::Reverse(time(&n["created_at"])));
                page(notes, "notes")
            }
            ["notes", id] => {
                if g.broken.iter().any(|b| b == id) {
                    return Ok(HttpResponse::json(500, &json!({})));
                }
                let Some(note) = g.notes.iter().find(|n| n["id"] == id) else {
                    return Ok(HttpResponse::json(404, &json!({})));
                };
                let mut note = note.clone();
                if get("include") != Some("transcript") || g.no_transcripts {
                    note["transcript"] = Value::Null;
                } else if g.long.iter().any(|l| l == id) {
                    let error = json!({"code": "TRANSCRIPT_TOO_LARGE"});
                    return Ok(HttpResponse::json(413, &error));
                }
                note
            }
            ["notes", id, "transcript"] => {
                let note = g.notes.iter().find(|n| n["id"] == id).unwrap();
                page(note["transcript"].as_array().unwrap().clone(), "transcript")
            }
            _ => panic!("{path} is not in the API"),
        };
        Ok(HttpResponse::json(200, &answer))
    }

    fn post_form(&self, _: &str, _: &[(&str, &str)]) -> io::Result<HttpResponse> {
        panic!("nothing is ever sent to Granola")
    }
}

/// A note of that day of November 2026, at 10:00 UTC.
fn note(id: &str, day: u32, folders: &[Value]) -> Value {
    let at = |time: &str| format!("2026-11-{day:02}T{time}Z");
    json!({
        "id": id, "object": "note", "title": format!("Meeting {id}"),
        "owner": {"name": "Oat", "email": "oat@example.com"},
        "created_at": at("10:00:00"), "updated_at": at("10:40:00"), "deleted_at": null,
        "web_url": format!("https://notes.granola.ai/d/{id}"),
        "calendar_event": {
            "event_title": "Sync", "invitees": [], "organiser": null, "calendar_event_id": null,
            "scheduled_start_time": at("10:00:00"), "scheduled_end_time": at("11:00:00")
        },
        "attachments": [], "space_membership": [], "links": [],
        "attendees": [{"name": "Raisin", "email": "raisin@example.com"},
                      {"name": null, "email": "secret@example.com"}],
        "folder_membership": folders,
        "summary_text": "Spent it", "summary_markdown": "- **Spent** it",
        "private_notes_text": "Ask Bo", "private_notes_markdown": "Ask *Bo*",
        "transcript": [
            {"speaker": {"source": "microphone", "attribution": "me"}, "text": "Oats?",
             "start_time": at("10:01:00"), "end_time": at("10:01:02")},
            {"speaker": {"source": "speaker", "attribution": "them"}, "text": "Yes.",
             "start_time": at("10:01:03"), "end_time": at("10:01:04")},
            {"speaker": {"source": "speaker", "attribution": "them", "name": "Raisin"},
             "text": "All.", "start_time": at("10:30:00"), "end_time": at("10:31:00")}
        ]
    })
}

fn folder(id: &str, name: &str, parent: Option<&str>) -> Value {
    json!({"id": id, "object": "folder", "name": name, "parent_folder_id": parent,
           "space_id": null})
}

struct Fixture {
    granola: Fake,
    connector: GranolaConnector,
    secrets: MemSecrets,
    space: Space,
    cursor: Option<Cursor>,
    excluded: Vec<Container>,
    history: History,
    max_items: usize,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let granola = Fake::default();
        let secrets = MemSecrets::default();
        secrets.set(KEY_SECRET, KEY).unwrap();
        let dir = tempfile::tempdir().unwrap();
        Fixture {
            connector: GranolaConnector::with_http(Arc::new(granola.clone())),
            granola,
            secrets,
            space: Space::create(dir.path().join("Work.knode"), "Work").unwrap(),
            cursor: None,
            excluded: Vec::new(),
            history: History::Everything,
            max_items: 500,
            _dir: dir,
        }
    }

    fn request(&self) -> FetchRequest<'_> {
        FetchRequest {
            space_id: "space",
            cursor: self.cursor.as_ref(),
            history: self.history,
            since: Timestamp(time(&json!("2026-11-10T00:00:00Z")).timestamp_millis()),
            excluded: &self.excluded,
            max_items: self.max_items,
            secrets: &self.secrets,
            media_max_bytes: None,
        }
    }

    fn run(&mut self) -> Result<Written, SourceError> {
        let mut written = Written::default();
        for _ in 0..50 {
            let fetched = self.connector.fetch(&self.request())?;
            if let Some(batch) = fetched.batch {
                written += batch.write(&mut self.space, &super::super::provenance(ID))?;
            }
            self.cursor = Some(fetched.cursor);
            if !fetched.more {
                return Ok(written);
            }
        }
        panic!("it never ends");
    }

    fn meeting(&self, id: &str) -> Option<recordings::Recording> {
        let id = recordings::find_by_key(&self.space, &format!("granola:{id}")).unwrap()?;
        Some(recordings::get(&self.space, &id).unwrap())
    }

    fn body(&self, id: &NodeId) -> String {
        self.space.get_node(id).unwrap().unwrap().body
    }

    fn project(&mut self, name: &str) -> NodeId {
        let node = NewNode::note(name, "").with_kind(kinds::PROJECT);
        let by = Provenance::person("Ada");
        self.space.create_node(node, &by).unwrap().id
    }

    fn all(&self) -> Vec<NodeSummary> {
        self.space
            .find_by_property("recording.source", "granola")
            .unwrap()
    }
}

#[test]
fn a_note_becomes_a_meeting() {
    let mut f = Fixture::new();
    f.granola.with(|g| g.notes.push(note("a", 12, &[])));
    let written = f.run().unwrap();
    assert_eq!((written.items, written.created), (1, 2));
    let meeting = f.meeting("a").unwrap();
    assert_eq!(meeting.title, "Meeting a");
    assert_eq!(meeting.duration_ms, 30 * 60_000);
    let body = f.body(&meeting.id);
    for part in ["With Raisin.", "- **Spent** it", "notes.granola.ai/d/a"] {
        assert!(body.contains(part), "{part} is not in {body}");
    }
    assert!(!body.contains('@'), "no address is written");
    assert!(!body.contains("Ask"), "private notes stay in Granola");
    let said = f.body(&meeting.transcript_id.unwrap());
    assert!(said.contains("**Me** (00:00:00): Oats?"), "{said}");
    assert!(said.contains("**Others** (00:00:03): Yes."), "{said}");
    assert!(said.contains("**Raisin** (00:29:00): All."), "{said}");
}

#[test]
fn a_recording_of_a_watch_names_voices_and_makes_up_no_times() {
    let mut f = Fixture::new();
    let mut n = note("w", 12, &[]);
    // When it was written down, long after.
    let at = "2026-11-12T15:00:00Z";
    let item = |label: Option<&str>, text: &str| {
        let mut speaker = json!({"source": "microphone"});
        if let Some(label) = label {
            speaker["diarization_label"] = json!(label);
        }
        json!({"speaker": speaker, "text": text, "start_time": at, "end_time": at})
    };
    n["transcript"] = json!([
        item(Some("Speaker A"), "Hi"),
        item(Some("Speaker B"), "Hello"),
        item(None, "Bye")
    ]);
    f.granola.with(|g| g.notes.push(n));
    f.run().unwrap();
    let meeting = f.meeting("w").unwrap();
    // The calendar says how long it was.
    assert_eq!(meeting.duration_ms, 3_600_000);
    let start = time(&json!("2026-11-12T10:00:00Z")).timestamp_millis();
    assert_eq!(meeting.started_at, start);
    assert_eq!(
        f.body(&meeting.transcript_id.unwrap()),
        "Transcribed by Granola.\n\n**Speaker A**: Hi\n\n**Speaker B**: Hello\n\n**Unknown**: Bye\n"
    );
}

#[test]
fn it_reads_every_page_once() {
    let mut f = Fixture::new();
    f.max_items = 3;
    f.granola.with(|g| {
        g.notes = (1..=20).map(|d| note(&format!("n{d}"), d, &[])).collect();
    });
    assert_eq!(f.run().unwrap().items, 20);
    assert_eq!(f.granola.downloaded(), 20);
    // Only the last day is listed again; those in no folder are looked at, and nothing changes.
    assert_eq!(f.run().unwrap(), Written::default());
    assert!(f.granola.downloaded() <= 2);

    f.granola.with(|g| g.notes.push(note("new", 21, &[])));
    assert_eq!(f.run().unwrap().items, 1);
}

#[test]
fn a_page_that_is_no_longer_there_starts_the_list_again() {
    let mut f = Fixture::new();
    f.max_items = 2;
    f.granola
        .with(|g| g.notes = (1..=5).map(|d| note(&format!("n{d}"), d, &[])).collect());
    let first = f.connector.fetch(&f.request()).unwrap();
    f.cursor = Some(first.cursor);
    f.granola.with(|g| g.stale_pages = true);
    let again = f.connector.fetch(&f.request()).unwrap();
    assert!(again.more && again.batch.is_none());
    f.cursor = Some(again.cursor);
    f.granola.with(|g| g.stale_pages = false);
    f.run().unwrap();
    assert_eq!(f.all().len(), 5);
}

#[test]
fn a_folder_named_like_a_project_files_its_meetings() {
    let mut f = Fixture::new();
    let project = f.project("Muesli");
    f.project("Porridge");
    let (outer, inner, other) = (
        folder("fol_1", "muesli", None),
        folder("fol_2", "Weekly", Some("fol_1")),
        folder("fol_3", "Porridge", None),
    );
    f.granola.with(|g| {
        g.folders = vec![outer, inner.clone(), other.clone()];
        g.notes = vec![
            note("nested", 12, std::slice::from_ref(&inner)),
            note("both", 12, &[inner.clone(), other]),
            note("late", 12, &[]),
        ];
    });
    f.run().unwrap();
    assert_eq!(f.meeting("nested").unwrap().project, Some(project));
    assert_eq!(f.meeting("both").unwrap().project, None);
    assert_eq!(f.meeting("late").unwrap().project, None);

    // Filed afterwards, without Granola saying that it changed.
    f.granola
        .with(|g| g.notes[2]["folder_membership"] = json!([inner]));
    assert_eq!(f.run().unwrap().updated, 1);
    assert_eq!(f.meeting("late").unwrap().project, Some(project));
}

#[test]
fn excluded_folders_are_left_out_with_what_is_in_them() {
    let mut f = Fixture::new();
    let (private, inner, work) = (
        folder("fol_1", "Private", None),
        folder("fol_2", "Doctor", Some("fol_1")),
        folder("fol_3", "Work", None),
    );
    f.granola.with(|g| {
        g.folders = vec![private, inner.clone(), work.clone()];
        g.notes = vec![
            note("inner", 12, std::slice::from_ref(&inner)),
            note("shared", 12, &[work.clone(), inner]),
            note("work", 12, &[work]),
            note("loose", 12, &[]),
        ];
    });
    let names: Vec<String> = f
        .connector
        .containers(&f.request())
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(
        names,
        ["Private", "Private / Doctor", "Work", "Not in a folder"]
    );
    f.excluded = vec![
        Container::new("fol_1", "Private"),
        Container::new(NO_FOLDER, "Not in a folder"),
    ];
    assert_eq!(f.run().unwrap().items, 1);
    assert!(f.meeting("work").is_some());
}

#[test]
fn from_today_leaves_older_meetings_out() {
    let mut f = Fixture::new();
    f.history = History::FromToday;
    f.granola
        .with(|g| g.notes = vec![note("old", 9, &[]), note("new", 11, &[])]);
    f.run().unwrap();
    assert!(f.meeting("old").is_none() && f.meeting("new").is_some());
}

#[test]
fn a_long_transcript_comes_whole_and_a_kept_one_does_not() {
    let mut f = Fixture::new();
    f.granola.with(|g| {
        g.notes = vec![note("long", 12, &[])];
        g.long = vec!["long".into()];
    });
    f.run().unwrap();
    let said = f.meeting("long").unwrap().transcript_id.unwrap();
    assert!(f.body(&said).contains("Oats?") && f.body(&said).contains("All."));

    f.granola.with(|g| {
        g.no_transcripts = true;
        g.notes.push(note("kept", 13, &[]));
    });
    f.run().unwrap();
    let kept = f.meeting("kept").unwrap();
    assert_eq!(kept.transcript, TranscriptState::Unavailable);
    assert_eq!(kept.transcript_id, None);
    // What was read before stays.
    assert!(f.body(&said).contains("Oats?"));
}

#[test]
fn a_note_granola_cannot_give_holds_nothing_up() {
    let mut f = Fixture::new();
    f.granola.with(|g| {
        g.notes = vec![note("a", 12, &[]), note("bad", 13, &[])];
        g.broken = vec!["bad".into()];
    });
    assert_eq!(f.run().unwrap().items, 1);
    let cursor = f.cursor.clone().unwrap();
    assert!(f.connector.notice(&cursor).unwrap().contains("one meeting"));
    f.granola.with(|g| g.broken.clear());
    assert_eq!(f.run().unwrap().items, 1);
    assert!(f.meeting("bad").is_some());
    let cursor = f.cursor.clone().unwrap();
    assert_eq!(f.connector.notice(&cursor), None);

    // All of them is Granola's trouble: nothing is skipped.
    f.granola.with(|g| {
        g.notes = vec![note("c", 20, &[]), note("d", 20, &[])];
        g.broken = vec!["c".into(), "d".into()];
    });
    assert!(matches!(f.run(), Err(SourceError::Failed(_))));
    assert_eq!(f.cursor, Some(cursor));
    f.granola.with(|g| g.broken.clear());
    assert_eq!(f.run().unwrap().items, 2);
}

#[test]
fn notes_in_the_trash_stay_out() {
    let mut f = Fixture::new();
    let mut n = note("a", 12, &[]);
    n["deleted_at"] = json!("2026-11-13T10:00:00Z");
    f.granola.with(|g| g.notes.push(n));
    assert_eq!(f.run().unwrap().items, 0);
}

#[test]
fn a_note_in_no_folder_is_looked_at_again_for_a_day() {
    let mut f = Fixture::new();
    f.granola.with(|g| g.notes.push(note("a", 12, &[])));
    f.run().unwrap();
    f.granola.downloaded();
    f.run().unwrap();
    assert_eq!(f.granola.downloaded(), 1);
    // A day later.
    let mut place: Value = serde_json::from_str(f.cursor.as_ref().unwrap().as_str()).unwrap();
    let until = place["recent"]["a"]["again"].as_i64().unwrap();
    place["recent"]["a"]["again"] = json!(until - OVERLAP_MS - 60_000);
    f.cursor = Some(Cursor::new(place.to_string()));
    f.run().unwrap();
    assert_eq!(f.granola.downloaded(), 0);
}

#[test]
fn a_change_in_granola_arrives() {
    let mut f = Fixture::new();
    f.granola.with(|g| g.notes.push(note("a", 12, &[])));
    f.run().unwrap();
    f.granola.with(|g| {
        g.notes[0]["summary_markdown"] = json!("Better");
        g.notes[0]["updated_at"] = json!("2026-11-20T10:00:00Z");
    });
    assert_eq!(f.run().unwrap().updated, 1);
    assert!(f.body(&f.meeting("a").unwrap().id).contains("Better"));
    assert_eq!(f.all().len(), 1);
}

#[test]
fn signs_in_with_a_key_that_works() {
    let f = Fixture::new();
    let secrets = MemSecrets::default();
    let give = |key: &str| {
        let password = key.to_string();
        f.connector
            .sign_in(SignInStep::Password { password }, &secrets)
    };
    assert!(matches!(
        f.connector.sign_in_state(&secrets).unwrap(),
        SignInState::SignedOut
    ));
    assert!(matches!(give("sk-1"), Err(SourceError::SignIn(_))));
    assert!(matches!(give("grn_a\nb"), Err(SourceError::SignIn(_))));
    assert!(matches!(give("grn_wrong"), Err(SourceError::SignIn(_))));
    assert!(secrets.names().is_empty(), "a key that fails is not kept");
    let account = "API key ending in 1234".to_string();
    assert_eq!(
        give(&format!(" {KEY}\n")).unwrap(),
        SignInState::SignedIn { account }
    );
    assert!(f.connector.sign_out(&secrets).unwrap());
    assert!(secrets.names().is_empty());
}

#[test]
fn errors_say_what_to_do_and_lose_nothing() {
    let mut f = Fixture::new();
    f.granola.with(|g| {
        g.notes.push(note("a", 12, &[]));
        g.status = Some(429);
    });
    assert!(matches!(f.run(), Err(SourceError::Failed(_))));
    f.granola.with(|g| g.status = Some(403));
    assert!(matches!(f.run(), Err(SourceError::SignIn(_))));
    f.granola.with(|g| g.status = None);
    assert_eq!(f.run().unwrap().items, 1);
    f.secrets.set(KEY_SECRET, "grn_revoked").unwrap();
    assert!(matches!(f.run(), Err(SourceError::SignIn(_))));
}

//! The meetings of Granola, live: [`GranolaConnector`].
//!
//! Granola records and transcribes meetings on a computer, an iPhone or an Apple Watch. Its
//! public API (`https://public-api.granola.ai/v1`) gives each one with its summary, its
//! transcript, who was there and the folders it is in.
//!
//! - **Signing in**: an API key the person makes in Granola (a Business or Enterprise plan is
//!   needed), checked by asking for one note. It is kept in the system keychain
//!   (`_source-granola-key`), never in a space or a file. Nothing is ever changed in Granola.
//! - **Reading**: every five minutes the notes updated since the last run are listed. The list
//!   goes back a day further than needed, since a note can show up late (it is listed only once
//!   it has a summary); the cursor remembers the notes of that day, so they are not downloaded
//!   again unless they changed. One in no folder is looked at again for a day, because people
//!   file a meeting after it ends and Granola does not say that counts as a change.
//! - **Trouble**: a note Granola fails to give holds nothing else up. It is tried again in later
//!   runs, and the source says so meanwhile.
//! - **Private notes**, which Granola shows only to whoever wrote them, are left out: a space can
//!   be shared.
//! - **Writing**: each note becomes a `meeting` with its minutes and its transcript, the same as
//!   one Knode records ([`imported::take_in`]).
//! - **Projects**: a note in a folder named like a project of the space goes into that project.
//!   The closest folder decides; when its folders name two projects, neither does, and the
//!   person files it. No project is ever made or guessed.
//! - **Containers** are Granola's folders, and one for the notes in no folder
//!   ([`NO_FOLDER`]). A note in an excluded folder, or in one inside it, is left out even when
//!   it is in others too.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use knode_format::{NodeId, Provenance, Space, Timestamp};
use knode_ingest::recordings::imported::{self, ImportedMeeting, ImportedTranscript, TakenIn};
use knode_ingest::recordings::{Segment, Source};
use knode_ingest::sources::{
    Batch, Connector, Container, Cursor, FetchRequest, Fetched, History, Permission, Secrets,
    SignInState, SignInStep, SourceError, SourceInfo, Written,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::gmail::http::{Http, HttpResponse, UreqHttp, encode};

/// The id of the connector.
pub const ID: &str = "granola";
/// The secret holding the API key.
pub const KEY_SECRET: &str = "key";
/// The container of the notes in no folder.
pub const NO_FOLDER: &str = "none";

const API: &str = "https://public-api.granola.ai/v1";
/// The most notes a page of the list holds.
const MAX_PAGE: usize = 30;
/// How far back each run lists again.
const OVERLAP_MS: i64 = 24 * 3600 * 1000;
/// Granola allows five requests a second.
const PACE: Duration = Duration::from_millis(210);
/// The most notes that failed tried again in a run.
const MAX_RETRIES: usize = 5;
/// After this many tries, about a day of them, a note that fails is given up until it changes.
const MAX_TRIES: u32 = 288;
/// The most pages read of one list that is read whole, so a wrong answer cannot go on forever.
const MAX_PAGES: usize = 500;

const NOT_SIGNED_IN: &str = "add your Granola API key first: in the Mac app, Settings > Sources \
     > Granola > Connect; or run knode sources sign-in granola";

/// The meetings of Granola. See the [module](self).
pub struct GranolaConnector {
    http: Arc<dyn Http>,
    pace: Duration,
}

impl std::fmt::Debug for GranolaConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GranolaConnector").finish_non_exhaustive()
    }
}

impl Default for GranolaConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl GranolaConnector {
    /// The connector, over HTTPS.
    pub fn new() -> Self {
        GranolaConnector {
            http: Arc::new(UreqHttp::default()),
            pace: PACE,
        }
    }

    /// The connector over `http`, without waiting between requests: Granola in memory, in tests.
    pub fn with_http(http: Arc<dyn Http>) -> Self {
        GranolaConnector {
            http,
            pace: Duration::ZERO,
        }
    }

    fn client<'a>(&'a self, secrets: &dyn Secrets) -> Result<Client<'a>, SourceError> {
        let key = secrets
            .get(KEY_SECRET)?
            .ok_or_else(|| SourceError::SignIn(NOT_SIGNED_IN.into()))?;
        Ok(self.client_with(key))
    }

    fn client_with(&self, key: String) -> Client<'_> {
        Client {
            http: self.http.as_ref(),
            pace: self.pace,
            key,
        }
    }
}

/// The end of a key, enough for the person to tell which one it is.
fn describe(key: &str) -> String {
    let tail: String = key
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("API key ending in {tail}")
}

struct Client<'a> {
    http: &'a dyn Http,
    pace: Duration,
    key: String,
}

impl Client<'_> {
    fn ask(&self, path: &str) -> Result<HttpResponse, SourceError> {
        std::thread::sleep(self.pace);
        self.http
            .get(&format!("{API}{path}"), &self.key)
            .map_err(|e| SourceError::Failed(format!("Granola could not be reached: {e}")))
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, SourceError> {
        read(self.ask(path)?)
    }

    fn folders(&self) -> Result<Folders, SourceError> {
        let mut all = BTreeMap::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let page: FolderPage = self.get(&format!(
                "/folders?page_size={MAX_PAGE}{}",
                cursor_param(&cursor)
            ))?;
            all.extend(page.folders.into_iter().map(|f| (f.id.clone(), f)));
            cursor = page.cursor.filter(|_| page.has_more);
            if cursor.is_none() {
                break;
            }
        }
        Ok(Folders(all))
    }

    /// A note with its transcript, or `None` when it is gone.
    fn note(&self, id: &str) -> Result<Option<Note>, Trouble> {
        let path = format!("/notes/{}", encode(id));
        let answer = self
            .ask(&format!("{path}?include=transcript"))
            .map_err(Trouble::Run)?;
        if matches!(answer.status, 401 | 403 | 429) {
            return read(answer).map_err(Trouble::Run);
        }
        self.whole(&path, answer).map_err(Trouble::Note)
    }

    fn whole(&self, path: &str, answer: HttpResponse) -> Result<Option<Note>, SourceError> {
        match answer.status {
            404 => Ok(None),
            // Too long to come with the note: it is read in pages.
            413 => {
                let mut note: Note = self.get(path)?;
                note.transcript = self.transcript(path)?;
                Ok(Some(note))
            }
            _ => read(answer).map(Some),
        }
    }

    fn transcript(&self, note: &str) -> Result<Option<Vec<Item>>, SourceError> {
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        for page in 0..MAX_PAGES {
            let query = cursor
                .as_ref()
                .map(|c| format!("?cursor={}", encode(c)))
                .unwrap_or_default();
            let answer = self.ask(&format!("{note}/transcript{query}"))?;
            // The workspace keeps transcripts from the API.
            if page == 0 && matches!(answer.status, 403 | 404) {
                return Ok(None);
            }
            let page: TranscriptPage = read(answer)?;
            items.extend(page.transcript);
            cursor = page.cursor.filter(|_| page.has_more);
            if cursor.is_none() {
                return Ok(Some(items));
            }
        }
        // Never a part as if it were the whole.
        Err(SourceError::Failed(
            "a transcript of Granola does not end".into(),
        ))
    }
}

/// Why a note could not be read.
enum Trouble {
    /// Something about that note: the others may be fine.
    Note(SourceError),
    /// The key, the network or the limit of requests: it is the same for every note.
    Run(SourceError),
}

fn cursor_param(cursor: &Option<String>) -> String {
    cursor
        .as_ref()
        .map(|c| format!("&cursor={}", encode(c)))
        .unwrap_or_default()
}

fn read<T: DeserializeOwned>(answer: HttpResponse) -> Result<T, SourceError> {
    match answer.status {
        200..=299 => serde_json::from_slice(&answer.body).map_err(|e| {
            // Where, never what: the answer holds a meeting.
            SourceError::NeedsUpdate(format!(
                "Granola answered in a way Knode does not know (line {}, column {})",
                e.line(),
                e.column()
            ))
        }),
        401 => Err(SourceError::SignIn(format!(
            "Granola does not take the API key any more; {NOT_SIGNED_IN}"
        ))),
        403 => Err(SourceError::SignIn(
            "Granola does not let this API key read your notes. Make one in Granola with \
             access to your personal notes; it needs a Business or Enterprise plan"
                .into(),
        )),
        429 => Err(SourceError::Failed(
            "Granola asked to wait; Knode goes on in the next run".into(),
        )),
        status => Err(SourceError::Failed(format!(
            "Granola answered with an error ({status})"
        ))),
    }
}

#[derive(Debug, Deserialize)]
struct NotePage {
    notes: Vec<NoteSummary>,
    #[serde(rename = "hasMore")]
    has_more: bool,
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NoteSummary {
    id: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    /// Some keys see the notes in the trash too.
    #[serde(default)]
    deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct FolderPage {
    folders: Vec<Folder>,
    #[serde(rename = "hasMore")]
    has_more: bool,
    cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Folder {
    id: String,
    name: String,
    #[serde(default)]
    parent_folder_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TranscriptPage {
    transcript: Vec<Item>,
    #[serde(rename = "hasMore")]
    has_more: bool,
    cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Note {
    id: String,
    title: Option<String>,
    created_at: DateTime<Utc>,
    #[serde(default)]
    deleted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default)]
    calendar_event: Option<CalendarEvent>,
    #[serde(default)]
    attendees: Vec<User>,
    #[serde(default)]
    folder_membership: Vec<Folder>,
    #[serde(default)]
    summary_markdown: Option<String>,
    #[serde(default)]
    summary_text: Option<String>,
    #[serde(default)]
    transcript: Option<Vec<Item>>,
}

#[derive(Debug, Deserialize)]
struct User {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CalendarEvent {
    #[serde(default)]
    scheduled_start_time: Option<DateTime<Utc>>,
    #[serde(default)]
    scheduled_end_time: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct Item {
    speaker: Speaker,
    text: String,
    start_time: DateTime<Utc>,
    end_time: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct Speaker {
    #[serde(default)]
    source: String,
    #[serde(default)]
    attribution: Option<String>,
    #[serde(default)]
    diarization_label: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

impl Speaker {
    /// Who spoke, as Knode names people in its own transcripts.
    fn label(&self) -> String {
        let given = |s: &Option<String>| s.clone().filter(|s| !s.trim().is_empty());
        given(&self.name)
            .or_else(|| match self.attribution.as_deref() {
                Some("me") => Some("Me".into()),
                _ => None,
            })
            .or_else(|| given(&self.diarization_label))
            .unwrap_or_else(|| {
                if self.attribution.as_deref() == Some("them") || self.source == "speaker" {
                    "Others".into()
                } else {
                    // One microphone for a whole room: it can be anyone.
                    "Unknown".into()
                }
            })
    }
}

/// The folders of Granola, by id.
struct Folders(BTreeMap<String, Folder>);

impl Folders {
    /// The folder, then the ones it is in, from the closest out.
    fn path<'a>(&'a self, folder: &'a Folder) -> Vec<&'a Folder> {
        let mut path = vec![folder];
        let mut parent = folder.parent_folder_id.as_ref();
        while let Some(next) = parent.and_then(|id| self.0.get(id)) {
            if path.iter().any(|f| f.id == next.id) {
                break;
            }
            path.push(next);
            parent = next.parent_folder_id.as_ref();
        }
        path
    }

    fn is_excluded(&self, note: &Note, request: &FetchRequest<'_>) -> bool {
        if note.folder_membership.is_empty() {
            return request.is_excluded(NO_FOLDER);
        }
        note.folder_membership
            .iter()
            .flat_map(|f| self.path(f))
            .any(|f| request.is_excluded(&f.id))
    }
}

/// Where the connector is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    /// The key it was read with, as [`describe`] says it: another one starts again.
    key: String,
    /// Notes updated before this, in Unix milliseconds, were read. `None` until the first list
    /// was read whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    read_to: Option<i64>,
    /// The next page of the list being read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    /// The latest update seen in the list being read.
    #[serde(default)]
    latest: i64,
    /// The notes updated in the last day.
    #[serde(default)]
    recent: BTreeMap<String, Seen>,
    /// The notes that could not be read, and how many times each was tried.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    failed: BTreeMap<String, u32>,
}

/// A note that was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    /// When it was last updated, as Granola says.
    updated: i64,
    /// Until when it is looked at again, by the clock of this machine: it was in no folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    again: Option<i64>,
}

impl Place {
    fn load(cursor: Option<&Cursor>, key: &str) -> Place {
        let key = describe(key);
        cursor
            .and_then(|c| serde_json::from_str::<Place>(c.as_str()).ok())
            .filter(|p| p.key == key)
            .unwrap_or(Place {
                key,
                ..Default::default()
            })
    }

    fn save(&self) -> Cursor {
        Cursor::new(serde_json::to_string(self).unwrap_or_default())
    }

    fn query(&self, request: &FetchRequest<'_>) -> String {
        let time = |ms: i64| {
            DateTime::from_timestamp_millis(ms)
                .map(|t| encode(&t.to_rfc3339_opts(SecondsFormat::Millis, true)))
        };
        let mut query = format!("/notes?page_size={}", request.max_items.clamp(1, MAX_PAGE));
        if let Some(after) = self.read_to.and_then(|t| time(t - OVERLAP_MS)) {
            query.push_str(&format!("&updated_after={after}"));
        }
        if request.history == History::FromToday
            && let Some(since) = time(request.since.0)
        {
            query.push_str(&format!("&created_after={since}"));
        }
        query + &cursor_param(&self.page)
    }
}

impl Connector for GranolaConnector {
    fn info(&self) -> SourceInfo {
        SourceInfo::connector(
            ID,
            "Granola",
            "The meetings of Granola, with their summary and transcript, also those recorded \
             on an iPhone or an Apple Watch. Needs a Granola Business or Enterprise plan",
        )
        .needing([Permission::SignIn, Permission::Network])
        .excluding("folder")
    }

    fn containers(&self, request: &FetchRequest<'_>) -> Result<Vec<Container>, SourceError> {
        let folders = self.client(request.secrets)?.folders()?;
        let mut list: Vec<Container> = folders
            .0
            .values()
            .map(|folder| {
                let mut names: Vec<&str> = folders
                    .path(folder)
                    .iter()
                    .map(|f| f.name.as_str())
                    .collect();
                names.reverse();
                Container::new(&folder.id, names.join(" / "))
            })
            .collect();
        list.sort_by_key(|c| c.name.to_lowercase());
        list.push(Container::new(NO_FOLDER, "Not in a folder"));
        Ok(list)
    }

    fn notice(&self, cursor: &Cursor) -> Option<String> {
        let place: Place = serde_json::from_str(cursor.as_str()).ok()?;
        match place.failed.len() {
            0 => None,
            1 => Some("Granola could not give one meeting; Knode tries it again".into()),
            n => Some(format!(
                "Granola could not give {n} meetings; Knode tries them again"
            )),
        }
    }

    fn sign_in_state(&self, secrets: &dyn Secrets) -> Result<SignInState, SourceError> {
        Ok(match secrets.get(KEY_SECRET)? {
            Some(key) => SignInState::SignedIn {
                account: describe(&key),
            },
            None => SignInState::SignedOut,
        })
    }

    /// [`SignInStep::Start`], whose account is not read, then [`SignInStep::Password`] with the
    /// API key, checked by asking for one note.
    fn sign_in(&self, step: SignInStep, secrets: &dyn Secrets) -> Result<SignInState, SourceError> {
        match step {
            SignInStep::Start { .. } => Ok(SignInState::PasswordNeeded {
                hint: Some("an API key from Granola".into()),
            }),
            SignInStep::Password { password } => {
                let key = password.trim().to_string();
                // Also keeps what cannot be in a header out of one.
                if !key.starts_with("grn_") || !key.chars().all(|c| c.is_ascii_graphic()) {
                    return Err(SourceError::SignIn(
                        "that is not a Granola API key: they start with grn_".into(),
                    ));
                }
                let account = describe(&key);
                self.client_with(key.clone())
                    .get::<NotePage>("/notes?page_size=1")?;
                secrets.set(KEY_SECRET, &key)?;
                Ok(SignInState::SignedIn { account })
            }
            _ => Err(SourceError::SignIn(
                "Granola signs in with an API key".into(),
            )),
        }
    }

    fn sign_out(&self, secrets: &dyn Secrets) -> Result<bool, SourceError> {
        Ok(secrets.delete(KEY_SECRET)?)
    }

    fn fetch(&self, request: &FetchRequest<'_>) -> Result<Fetched, SourceError> {
        let client = self.client(request.secrets)?;
        let mut place = Place::load(request.cursor, &client.key);
        let answer = client.ask(&place.query(request))?;
        if place.page.is_some() && matches!(answer.status, 400 | 404) {
            // The list changed under its page: it is read again from the start.
            place.page = None;
            return Ok(Fetched::nothing(place.save()).with_more(true));
        }
        let list: NotePage = read(answer)?;
        let first_page = place.page.is_none();
        let now = Utc::now().timestamp_millis();

        let mut wanted = Vec::new();
        for note in &list.notes {
            let updated = note.updated_at.timestamp_millis();
            place.latest = place.latest.max(updated);
            let known = place
                .recent
                .get(&note.id)
                .is_some_and(|s| s.updated == updated && s.again.is_none_or(|t| now >= t));
            if !known
                && note.deleted_at.is_none()
                && request.wants(Timestamp(note.created_at.timestamp_millis()))
            {
                wanted.push((note.id.clone(), Some(updated)));
            }
        }
        let listed = wanted.len();
        // Once a run: with the first page of the list.
        if first_page {
            let retries = place.failed.keys().take(MAX_RETRIES);
            let retries: Vec<_> = retries
                .filter(|id| !wanted.iter().any(|(w, _)| w == *id))
                .map(|id| (id.clone(), None))
                .collect();
            wanted.extend(retries);
        }
        let mut meetings = Vec::new();
        if !wanted.is_empty() {
            let folders = client.folders()?;
            let mut errors = Vec::new();
            for (id, updated) in wanted {
                let note = match client.note(&id) {
                    Ok(note) => note,
                    Err(Trouble::Note(e)) => {
                        let tries = place.failed.entry(id.clone()).or_default();
                        *tries += 1;
                        if *tries >= MAX_TRIES {
                            place.failed.remove(&id);
                        }
                        // Not listed as new again: it is among the failed ones now.
                        if let Some(updated) = updated {
                            let again = None;
                            place.recent.insert(id, Seen { updated, again });
                            errors.push(e);
                        }
                        continue;
                    }
                    Err(Trouble::Run(e)) => return Err(e),
                };
                place.failed.remove(&id);
                let Some(note) = note.filter(|n| n.deleted_at.is_none()) else {
                    continue;
                };
                if let Some(updated) = updated {
                    // Kept from the first time, so it ends.
                    let again = match place.recent.get(&id) {
                        _ if !note.folder_membership.is_empty() => None,
                        Some(seen) if seen.again.is_some() => seen.again,
                        _ => Some(now + OVERLAP_MS),
                    };
                    place.recent.insert(id, Seen { updated, again });
                }
                if !folders.is_excluded(&note, request) {
                    meetings.push(Meeting::new(note, &folders));
                }
            }
            // Every one of several: the trouble is Granola, or this version of Knode, and not a
            // note. Nothing is saved, and the next run starts from the same place.
            if listed > 1
                && errors.len() == listed
                && let Some(error) = errors.pop()
            {
                return Err(error);
            }
        }

        place.page = list.cursor.filter(|_| list.has_more);
        let more = place.page.is_some();
        if !more {
            place.read_to = Some(place.read_to.unwrap_or(0).max(place.latest));
        }
        // Counted from the latest update and not from now: the clocks may differ.
        let day = place.latest - OVERLAP_MS;
        place.recent.retain(|_, seen| seen.updated >= day);
        let cursor = place.save();
        Ok(if meetings.is_empty() {
            Fetched::nothing(cursor)
        } else {
            Fetched::batch(MeetingBatch(meetings), cursor)
        }
        .with_more(more))
    }
}

/// A note ready to be written: its project is found by name in the space.
struct Meeting {
    meeting: ImportedMeeting,
    /// The names of each folder it is in, from the closest out.
    folders: Vec<Vec<String>>,
}

impl Meeting {
    fn new(note: Note, folders: &Folders) -> Meeting {
        let names = note
            .folder_membership
            .iter()
            .map(|f| folders.path(f).iter().map(|f| f.name.clone()).collect())
            .collect();
        let items = note.transcript.filter(|t| !t.is_empty());
        let first = items.iter().flatten().map(|i| i.start_time).min();
        let last = items.iter().flatten().map(|i| i.end_time).max();
        // Without times, every item says the same moment: when it was written down.
        let timed = first != last
            && items
                .as_ref()
                .is_some_and(|i| i.len() == 1 || i.iter().any(|x| Some(x.start_time) != first));
        let event = note.calendar_event;
        let started = first
            .filter(|_| timed)
            .or(event.as_ref().and_then(|e| e.scheduled_start_time))
            .unwrap_or(note.created_at);
        let ended = last
            .filter(|_| timed)
            .or(event.as_ref().and_then(|e| e.scheduled_end_time))
            .filter(|end| *end > started)
            .unwrap_or(started);
        let transcript = items.map(|items| ImportedTranscript {
            timed,
            segments: items
                .into_iter()
                .map(|item| Segment {
                    start_ms: (item.start_time - started).num_milliseconds(),
                    end_ms: (item.end_time - started).num_milliseconds(),
                    speaker: item.speaker.label(),
                    text: item.text,
                })
                .collect(),
        });
        Meeting {
            folders: names,
            meeting: ImportedMeeting {
                key: format!("{ID}:{}", note.id),
                source: Source::Granola,
                app: "Granola".into(),
                title: note.title.unwrap_or_default(),
                started_at: started.timestamp_millis(),
                ended_at: ended.timestamp_millis(),
                project: None,
                people: note.attendees.into_iter().filter_map(|u| u.name).collect(),
                link: note.web_url,
                summary: note.summary_markdown.or(note.summary_text),
                transcript,
            },
        }
    }
}

/// The project its folders name: the one of the closest folder of each, when they agree.
fn project_of(space: &Space, folders: &[Vec<String>]) -> knode_format::Result<Option<NodeId>> {
    let mut found = BTreeSet::new();
    for path in folders {
        for name in path {
            if let Some(project) = space.project_named(name)? {
                found.insert(project.id);
                break;
            }
        }
    }
    Ok(found.pop_first().filter(|_| found.is_empty()))
}

struct MeetingBatch(Vec<Meeting>);

impl Batch for MeetingBatch {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn write(self: Box<Self>, space: &mut Space, by: &Provenance) -> Result<Written, SourceError> {
        let mut written = Written::default();
        let mut gone = None;
        for Meeting {
            mut meeting,
            folders,
        } in self.0
        {
            meeting.project = project_of(space, &folders)?;
            match imported::take_in(space, &meeting, &mut gone, by)? {
                TakenIn::Created => {
                    written.items += 1;
                    // The transcript is a node of its own.
                    written.created += 1 + usize::from(meeting.transcript.is_some());
                }
                TakenIn::Updated => written.updated += 1,
                TakenIn::Unchanged | TakenIn::Gone => {}
            }
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests;

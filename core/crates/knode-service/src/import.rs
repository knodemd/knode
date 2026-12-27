//! `import.run`: everything a person brings into a space, from one path or URL.
//!
//! [`prepare`] tells what is at a path (or takes the kind the person names), without opening
//! the space; [`run`] then imports it and returns one [`ImportResult`] whatever the source:
//!
//! - data exports of Claude, ChatGPT and Gemini (Google Takeout), with [`knode_ingest`];
//! - Markdown: a folder (an export or an Obsidian vault) or one `.md` file;
//! - a Claude Code or Codex session file (`.jsonl`);
//! - reading, with [`knode_vault::reading`]: a PDF, a saved web page, a web page fetched from
//!   an `http` or `https` URL the person gave, Kindle clippings or a Kindle notebook, and
//!   Readwise CSV and Markdown exports;
//! - notes from other apps, with [`knode_vault::apps`]: Apple Notes, Bear, Notion and Evernote;
//! - mail, with [`knode_vault::mail`]: an `.mbox` file (Gmail through Google Takeout) or the
//!   Apple Mail store, with the folder, date and attachment options of
//!   [`MailOptions`](knode_vault::mail::MailOptions).
//! - chat exports, with [`knode_ingest::import_chat_export`]: WhatsApp, Telegram Desktop and
//!   Slack.
//! - the memory Claude Code keeps for each folder, with [`knode_vault::claude_memory`], each note
//!   `part-of` the project of the space its folder belongs to.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use knode_format::{NewNode, NodeId, NodeUpdate, Provenance, Space, kinds};
use knode_ingest::{Agent, ChatFormat, SessionReader, media, to_markdown};
use knode_vault::apps::{self, NoteApp};
use knode_vault::claude_memory::{self, MemoryOutcome};
use knode_vault::mail::{self, MailOptions, MailSource};
use knode_vault::reading::{self, Outcome, ReadingReport};
use serde::{Deserialize, Serialize};

use crate::maps::SkippedItem;

/// The kinds of source `import.run` reads, as `from` names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportSource {
    /// A Claude, ChatGPT or Gemini (Google Takeout) data export: the `.zip` or its folder.
    Export,
    /// A folder of Markdown files (an export or an Obsidian vault), or one `.md` file.
    Markdown,
    /// A Claude Code or Codex session file.
    Session,
    /// A PDF.
    Pdf,
    /// A web page: saved as `.html`, or fetched from an `http` or `https` URL.
    Web,
    /// Kindle highlights: `My Clippings.txt` or a notebook exported as HTML.
    Kindle,
    /// A Readwise export: the CSV, or the Markdown (a `.md` file or the unzipped folder).
    Readwise,
    /// Readwise through its API, with the token of this machine: only what changed since the
    /// last sync. People only.
    ReadwiseApi,
    /// Apple Notes: its database, or notes it exported as Markdown.
    AppleNotes,
    /// Bear: a backup, TextBundles, its database, or notes it exported as Markdown.
    Bear,
    /// Notion: the "Markdown & CSV" export, zipped or extracted.
    Notion,
    /// Evernote: `.enex` files, or a folder of them.
    Evernote,
    /// Mail in an `mbox` file: Gmail through Google Takeout, or a mailbox another app exported.
    Mbox,
    /// Apple Mail: its store on this Mac, or a folder of `.emlx` files.
    AppleMail,
    /// A WhatsApp chat export: the `.zip`, its folder, or the chat's `.txt`.
    #[serde(rename = "whatsapp")]
    WhatsApp,
    /// A Telegram Desktop export in JSON: the folder with `result.json`, a `.zip` of it, or the
    /// `result.json`.
    Telegram,
    /// A Slack workspace export: the `.zip` or its folder.
    Slack,
    /// The memory Claude Code keeps for each folder it works in: its `.claude` folder or the
    /// `projects` folder inside, by default the one of this machine.
    ClaudeCodeMemory,
    /// Photos (HEIC, JPEG, PNG), audio files and videos (MOV, MP4): one file, or every one in a
    /// folder. Each becomes a node with the original attached; the Mac app reads photos and
    /// transcribes audio and video on the device.
    Media,
}

impl ImportSource {
    /// Every source, in the order they are listed.
    pub const ALL: [ImportSource; 19] = [
        ImportSource::Export,
        ImportSource::Markdown,
        ImportSource::Session,
        ImportSource::Pdf,
        ImportSource::Web,
        ImportSource::Kindle,
        ImportSource::Readwise,
        ImportSource::ReadwiseApi,
        ImportSource::AppleNotes,
        ImportSource::Bear,
        ImportSource::Notion,
        ImportSource::Evernote,
        ImportSource::Mbox,
        ImportSource::AppleMail,
        ImportSource::WhatsApp,
        ImportSource::Telegram,
        ImportSource::Slack,
        ImportSource::ClaudeCodeMemory,
        ImportSource::Media,
    ];

    /// The name `from` takes: `export`, `markdown`, `session`, `pdf`, `web`, `kindle`,
    /// `readwise`, `readwise-api`, `apple-notes`, `bear`, `notion`, `evernote`, `mbox`,
    /// `apple-mail`, `whatsapp`, `telegram`, `slack`, `claude-code-memory`, `media`.
    pub fn id(self) -> &'static str {
        match self {
            ImportSource::Export => "export",
            ImportSource::Markdown => "markdown",
            ImportSource::Session => "session",
            ImportSource::Pdf => "pdf",
            ImportSource::Web => "web",
            ImportSource::Kindle => "kindle",
            ImportSource::Readwise => "readwise",
            ImportSource::ReadwiseApi => "readwise-api",
            ImportSource::AppleNotes => "apple-notes",
            ImportSource::Bear => "bear",
            ImportSource::Notion => "notion",
            ImportSource::Evernote => "evernote",
            ImportSource::Mbox => "mbox",
            ImportSource::AppleMail => "apple-mail",
            ImportSource::WhatsApp => "whatsapp",
            ImportSource::Telegram => "telegram",
            ImportSource::Slack => "slack",
            ImportSource::ClaudeCodeMemory => "claude-code-memory",
            ImportSource::Media => "media",
        }
    }

    /// The source with this [`id`](Self::id).
    pub fn from_id(id: &str) -> Option<ImportSource> {
        let id = id.trim().to_ascii_lowercase().replace('_', "-");
        ImportSource::ALL.into_iter().find(|s| s.id() == id)
    }

    fn app(self) -> Option<NoteApp> {
        match self {
            ImportSource::AppleNotes => Some(NoteApp::AppleNotes),
            ImportSource::Bear => Some(NoteApp::Bear),
            ImportSource::Notion => Some(NoteApp::Notion),
            ImportSource::Evernote => Some(NoteApp::Evernote),
            _ => None,
        }
    }

    fn mail(self) -> Option<MailSource> {
        match self {
            ImportSource::Mbox => Some(MailSource::Mbox),
            ImportSource::AppleMail => Some(MailSource::AppleMail),
            _ => None,
        }
    }

    fn chat(self) -> Option<ChatFormat> {
        match self {
            ImportSource::WhatsApp => Some(ChatFormat::WhatsApp),
            ImportSource::Telegram => Some(ChatFormat::Telegram),
            ImportSource::Slack => Some(ChatFormat::Slack),
            _ => None,
        }
    }

    fn of_mail(source: MailSource) -> ImportSource {
        match source {
            MailSource::Mbox => ImportSource::Mbox,
            _ => ImportSource::AppleMail,
        }
    }

    fn of_chat(format: ChatFormat) -> ImportSource {
        match format {
            ChatFormat::WhatsApp => ImportSource::WhatsApp,
            ChatFormat::Telegram => ImportSource::Telegram,
            ChatFormat::Slack => ImportSource::Slack,
            _ => ImportSource::WhatsApp,
        }
    }

    fn of_app(app: NoteApp) -> ImportSource {
        match app {
            NoteApp::AppleNotes => ImportSource::AppleNotes,
            NoteApp::Bear => ImportSource::Bear,
            NoteApp::Notion => ImportSource::Notion,
            _ => ImportSource::Evernote,
        }
    }
}

/// What happened to one node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportOutcome {
    /// The node is new.
    Created,
    /// The node changed.
    Updated,
    /// The node already had everything.
    Unchanged,
    /// The source changed, but so did the node, in Knode, since it was imported: it was left as
    /// it is.
    Edited,
}

/// One node an import created or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedNode {
    /// The node, when the importer names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<NodeId>,
    /// Its title, or the file it came from.
    pub title: String,
    /// What happened to it.
    pub outcome: ImportOutcome,
    /// How many highlights were added to it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub highlights: usize,
    /// Something worth knowing about it, such as a PDF without text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What `import.run` did, whatever it read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportResult {
    /// The kind of source read.
    pub source: ImportSource,
    /// What it was, for people: `Claude export`, `PDF`, `Kindle clippings`, `Bear`...
    pub format: String,
    /// The path or URL read.
    pub from: String,
    /// Nodes created.
    pub created: usize,
    /// Nodes changed.
    pub updated: usize,
    /// Nodes that were already up to date.
    pub unchanged: usize,
    /// Nodes left as they are because they were edited in Knode since the last import.
    #[serde(default)]
    pub edited: usize,
    /// Highlights added, in all.
    #[serde(default)]
    pub highlights: usize,
    /// Files attached to nodes.
    #[serde(default)]
    pub attached: usize,
    /// The nodes created or changed (and, for reading, every document read), in order.
    #[serde(default)]
    pub nodes: Vec<ImportedNode>,
    /// What could not be imported, and why; the rest was.
    #[serde(default)]
    pub skipped: Vec<SkippedItem>,
    /// What else is worth knowing: what was left out or read only in part.
    #[serde(default)]
    pub notes: Vec<String>,
    /// For a folder of Markdown files, such as an Obsidian vault: where each file went, what was
    /// left out and why, and the links and attachments that did not come through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<knode_vault::migration::MigrationReport>,
    /// How many nodes were linked `part-of` each project, by project title, for imports that
    /// link what they read to projects (Claude Code memory).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub linked: BTreeMap<String, usize>,
    /// What matched no project of the space and was imported without one: for Claude Code
    /// memory, the encoded folders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmatched: Vec<String>,
}

impl ImportResult {
    fn new(source: ImportSource, format: impl Into<String>, from: impl Into<String>) -> Self {
        ImportResult {
            source,
            format: format.into(),
            from: from.into(),
            created: 0,
            updated: 0,
            unchanged: 0,
            edited: 0,
            highlights: 0,
            attached: 0,
            nodes: Vec::new(),
            skipped: Vec::new(),
            notes: Vec::new(),
            report: None,
            linked: BTreeMap::new(),
            unmatched: Vec::new(),
        }
    }

    /// How many nodes were read, written or not: nothing read means nothing was imported.
    pub fn read(&self) -> usize {
        self.created + self.updated + self.unchanged + self.edited
    }

    fn node(&mut self, id: Option<NodeId>, title: impl Into<String>, outcome: ImportOutcome) {
        match outcome {
            ImportOutcome::Created => self.created += 1,
            ImportOutcome::Updated => self.updated += 1,
            ImportOutcome::Unchanged => self.unchanged += 1,
            ImportOutcome::Edited => self.edited += 1,
        }
        self.nodes.push(ImportedNode {
            id,
            title: title.into(),
            outcome,
            highlights: 0,
            note: None,
        });
    }

    fn skip(&mut self, item: impl Into<String>, reason: impl Into<String>) {
        self.skipped.push(SkippedItem {
            item: item.into(),
            reason: reason.into(),
        });
    }
}

/// Why an import could not run. What fails item by item does not fail the import: it is in
/// [`ImportResult::skipped`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ImportError {
    /// Nothing at the path.
    #[error("{} does not exist", .0.display())]
    NotFound(PathBuf),
    /// What is at the path is not something Knode imports, or not the kind named.
    #[error("{0}")]
    Unknown(String),
    /// macOS keeps Knode from reading another app's notes: the message says how to allow it.
    #[error("{0}")]
    NoAccess(String),
    /// The files could not be read, or a page could not be fetched.
    #[error("{0}")]
    Unreadable(String),
    /// The space returned an error.
    #[error(transparent)]
    Space(#[from] knode_format::Error),
}

/// The params of `import.run`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ImportRunParams {
    pub space: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ImportSource>,
    pub by: Provenance,
    /// The Readwise token, for `from` `readwise-api`, when the client has one; else the service
    /// reads its own. Never stored or logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Secret>,
    /// For `mbox` and `apple-mail`: the folders and dates to import, and whether to attach
    /// files. Left out: everything but spam and trash, without attachments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<MailOptions>,
    /// For a folder of Markdown files: import again the notes deleted in Knode since they were
    /// imported. Left out, they stay deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_deleted: bool,
}

/// A token: sent where it is needed, never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The sources `import.run` reads, for messages.
pub const SOURCES: &str = "a Claude, ChatGPT or Gemini data export, a folder of Markdown files, \
     a .md file, a Claude Code or Codex session (.jsonl), a PDF, a saved web page (.html), an \
     http(s) URL, Kindle's My Clippings.txt or notebook, a Readwise CSV or Markdown export, \
     Readwise through its API, an Apple Notes or Bear database, a Bear backup, a Notion export, an Evernote .enex file, \
     an .mbox file (Gmail through Google Takeout), Apple Mail's store, \
     a WhatsApp chat export, a Telegram Desktop export (JSON), a Slack workspace export \
     Claude Code's memory, or photos, audio files and videos";

/// What [`prepare`] found: what to read and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    input: Input,
    /// The program that reads the files when it is not one people started: Knode Service.
    reader: Option<PathBuf>,
    /// For a folder of Markdown files: import again the notes deleted in Knode.
    include_deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Input {
    Export(PathBuf),
    MarkdownFolder(PathBuf),
    MarkdownFile(PathBuf),
    Session(PathBuf),
    Pdf(PathBuf),
    Html(PathBuf),
    Url(String),
    KindleClippings(PathBuf),
    KindleNotebook(PathBuf),
    ReadwiseCsv(PathBuf),
    ReadwiseMarkdown(PathBuf),
    ReadwiseApi(Option<Secret>),
    App(NoteApp, PathBuf),
    Mail(MailSource, PathBuf, MailOptions),
    Chat(ChatFormat, PathBuf),
    ClaudeCodeMemory(PathBuf),
    Media(PathBuf),
}

impl Prepared {
    /// The kind of source found.
    pub fn source(&self) -> ImportSource {
        match &self.input {
            Input::Export(_) => ImportSource::Export,
            Input::MarkdownFolder(_) | Input::MarkdownFile(_) => ImportSource::Markdown,
            Input::Session(_) => ImportSource::Session,
            Input::Pdf(_) => ImportSource::Pdf,
            Input::Html(_) | Input::Url(_) => ImportSource::Web,
            Input::KindleClippings(_) | Input::KindleNotebook(_) => ImportSource::Kindle,
            Input::ReadwiseCsv(_) | Input::ReadwiseMarkdown(_) => ImportSource::Readwise,
            Input::ReadwiseApi(_) => ImportSource::ReadwiseApi,
            Input::App(app, _) => ImportSource::of_app(*app),
            Input::Mail(source, ..) => ImportSource::of_mail(*source),
            Input::Chat(format, _) => ImportSource::of_chat(*format),
            Input::ClaudeCodeMemory(_) => ImportSource::ClaudeCodeMemory,
            Input::Media(_) => ImportSource::Media,
        }
    }

    /// What it is, for people.
    pub fn format(&self) -> String {
        match &self.input {
            Input::Export(path) => knode_ingest::detect_export(path)
                .map(|f| f.to_string())
                .unwrap_or_else(|_| "data export".into()),
            Input::MarkdownFolder(_) => "folder of Markdown files".into(),
            Input::MarkdownFile(_) => "Markdown file".into(),
            Input::Session(_) => "agent session".into(),
            Input::Pdf(_) => "PDF".into(),
            Input::Html(_) => "saved web page".into(),
            Input::Url(_) => "web page".into(),
            Input::KindleClippings(_) => "Kindle clippings".into(),
            Input::KindleNotebook(_) => "Kindle notebook".into(),
            Input::ReadwiseCsv(_) => "Readwise CSV export".into(),
            Input::ReadwiseMarkdown(_) => "Readwise Markdown export".into(),
            Input::ReadwiseApi(_) => "Readwise API".into(),
            Input::App(app, _) => match app {
                NoteApp::AppleNotes => "Apple Notes".into(),
                NoteApp::Bear => "Bear".into(),
                NoteApp::Notion => "Notion export".into(),
                _ => "Evernote export".into(),
            },
            Input::Mail(source, ..) => match source {
                MailSource::Mbox => "mbox".into(),
                _ => "Apple Mail".into(),
            },
            Input::Chat(format, _) => format.to_string(),
            Input::ClaudeCodeMemory(_) => "Claude Code memory".into(),
            Input::Media(path) if path.is_dir() => "folder of media".into(),
            Input::Media(path) => match media::kind_of(path) {
                Some(media::MediaKind::Photo) => "photo".into(),
                Some(media::MediaKind::Video) => "video".into(),
                _ => "audio file".into(),
            },
        }
    }

    /// Whether it reads Readwise through its API, which needs a token.
    pub fn needs_readwise_token(&self) -> bool {
        matches!(self.input, Input::ReadwiseApi(_))
    }

    /// Gives the Readwise token to read Readwise through its API with; nothing otherwise.
    pub fn with_readwise_token(mut self, token: Option<String>) -> Self {
        if let Input::ReadwiseApi(slot) = &mut self.input {
            *slot = token.map(Secret);
        }
        self
    }

    /// Whether it reads mail, which takes [`MailOptions`].
    pub fn is_mail(&self) -> bool {
        matches!(self.input, Input::Mail(..))
    }

    /// Says that `program` reads the files: Knode Service. When macOS refuses to let it read
    /// a store that needs Full Disk Access, the error names it as the program to allow.
    pub fn read_by(mut self, program: impl Into<PathBuf>) -> Self {
        self.reader = Some(program.into());
        self
    }

    /// Whether it reads a folder of Markdown files.
    pub fn is_markdown_folder(&self) -> bool {
        matches!(self.input, Input::MarkdownFolder(_))
    }

    /// For a folder of Markdown files, imports again the notes deleted in Knode since they were
    /// imported, as new notes; nothing otherwise.
    pub fn with_include_deleted(mut self, include: bool) -> Self {
        self.include_deleted = include && self.is_markdown_folder();
        self
    }

    /// Gives the options to read mail with; nothing otherwise.
    pub fn with_mail_options(mut self, options: MailOptions) -> Self {
        if let Input::Mail(_, _, slot) = &mut self.input {
            *slot = options;
        }
        self
    }

    /// The path or URL to read.
    pub fn from(&self) -> String {
        match &self.input {
            Input::Url(url) => url.clone(),
            Input::ReadwiseApi(_) => "readwise.io".into(),
            Input::Export(p)
            | Input::MarkdownFolder(p)
            | Input::MarkdownFile(p)
            | Input::Session(p)
            | Input::Pdf(p)
            | Input::Html(p)
            | Input::KindleClippings(p)
            | Input::KindleNotebook(p)
            | Input::ReadwiseCsv(p)
            | Input::ReadwiseMarkdown(p)
            | Input::App(_, p)
            | Input::Mail(_, p, _)
            | Input::Chat(_, p)
            | Input::ClaudeCodeMemory(p)
            | Input::Media(p) => p.display().to_string(),
        }
    }
}

/// Whether `text` is a URL Knode fetches: `http` or `https`.
pub fn is_url(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Tells what to import: the page at `url` (only `http` and `https`, fetched when [`run`]
/// runs), or what is at `path`, as `from` names it or as found from the path and its content.
/// For Apple Notes and Bear, no path means the app's own notes on this Mac; for Claude Code
/// memory, the `projects` folder of `CLAUDE_CONFIG_DIR`, else of `~/.claude`. `path` must be
/// absolute.
pub fn prepare(
    path: Option<&Path>,
    url: Option<&str>,
    from: Option<ImportSource>,
) -> Result<Prepared, ImportError> {
    let input = match (path, url) {
        (Some(_), Some(_)) => {
            return Err(ImportError::Unknown(
                "give a path or a URL, not both".into(),
            ));
        }
        (None, Some(url)) => {
            if !is_url(url) {
                return Err(ImportError::Unknown(format!(
                    "only http and https pages can be fetched: {url}"
                )));
            }
            match from {
                None | Some(ImportSource::Web) => Input::Url(url.trim().to_string()),
                Some(other) => {
                    return Err(ImportError::Unknown(format!(
                        "a URL is a web page: it cannot be imported as {}",
                        other.id()
                    )));
                }
            }
        }
        (None, None) if from == Some(ImportSource::ReadwiseApi) => Input::ReadwiseApi(None),
        (None, None) if from == Some(ImportSource::AppleMail) => {
            let Some(location) = mail::apple_mail_location() else {
                return Err(ImportError::Unknown(
                    "Knode reads Apple Mail on a Mac only: export the mailboxes from Apple Mail \
                     and import the exported .mbox"
                        .into(),
                ));
            };
            Input::Mail(MailSource::AppleMail, location, MailOptions::default())
        }
        (None, None) if from == Some(ImportSource::Mbox) => {
            return Err(ImportError::Unknown(
                "name the .mbox file to import, or the folder it is in".into(),
            ));
        }
        (None, None) if from == Some(ImportSource::ClaudeCodeMemory) => {
            let Some(location) = claude_memory::default_location(|name| std::env::var_os(name))
            else {
                return Err(ImportError::Unknown(
                    "cannot tell where Claude Code keeps its memory: give the path of its \
                     .claude folder"
                        .into(),
                ));
            };
            if !location.is_dir() {
                return Err(ImportError::NotFound(location));
            }
            Input::ClaudeCodeMemory(location)
        }
        (None, None) => match from.and_then(ImportSource::app) {
            Some(app @ (NoteApp::AppleNotes | NoteApp::Bear)) => {
                let Some(location) = app.default_location() else {
                    return Err(ImportError::Unknown(format!(
                        "Knode reads the notes of {} on a Mac only: export them and import the \
                         exported files",
                        ImportSource::of_app(app).id()
                    )));
                };
                Input::App(app, location)
            }
            _ => {
                return Err(ImportError::Unknown(
                    "name what to import: a path or an http(s) URL".into(),
                ));
            }
        },
        (Some(path), None) => {
            if !path.is_absolute() {
                return Err(ImportError::Unknown(format!(
                    "path must be an absolute path: {}",
                    path.display()
                )));
            }
            if !path.exists() {
                return Err(ImportError::NotFound(path.to_path_buf()));
            }
            match from {
                Some(source) => named(source, path)?,
                None => detect(path)?,
            }
        }
    };
    Ok(Prepared {
        input,
        reader: None,
        include_deleted: false,
    })
}

/// What `path` is read as when the person names the kind.
fn named(source: ImportSource, path: &Path) -> Result<Input, ImportError> {
    let p = path.to_path_buf();
    let ext = extension(path);
    let not = |what: &str| {
        Err(ImportError::Unknown(format!(
            "{} is not {what}",
            path.display()
        )))
    };
    Ok(match source {
        ImportSource::Export => match knode_ingest::detect_export(path) {
            Ok(_) => Input::Export(p),
            Err(_) => return not("a Claude, ChatGPT or Gemini data export"),
        },
        ImportSource::Markdown if path.is_dir() => Input::MarkdownFolder(p),
        ImportSource::Markdown if matches!(ext.as_deref(), Some("md" | "markdown")) => {
            Input::MarkdownFile(p)
        }
        ImportSource::Markdown => return not("a folder of Markdown files or a .md file"),
        ImportSource::Session if path.is_file() => Input::Session(p),
        ImportSource::Session => return not("a session file"),
        ImportSource::Pdf if path.is_file() => Input::Pdf(p),
        ImportSource::Pdf => return not("a PDF file"),
        ImportSource::Web if path.is_file() => Input::Html(p),
        ImportSource::Web => return not("a saved web page (.html)"),
        ImportSource::Kindle if !path.is_file() => {
            return not("My Clippings.txt or a Kindle notebook (.html)");
        }
        ImportSource::Kindle if matches!(ext.as_deref(), Some("html" | "htm")) => {
            Input::KindleNotebook(p)
        }
        ImportSource::Kindle => Input::KindleClippings(p),
        ImportSource::Readwise if path.is_file() && ext.as_deref() == Some("csv") => {
            Input::ReadwiseCsv(p)
        }
        ImportSource::Readwise => Input::ReadwiseMarkdown(p),
        ImportSource::ReadwiseApi => {
            return Err(ImportError::Unknown(
                "readwise-api reads from Readwise, not from a file: leave the path out".into(),
            ));
        }
        ImportSource::AppleNotes
        | ImportSource::Bear
        | ImportSource::Notion
        | ImportSource::Evernote => Input::App(source.app().expect("a note app"), p),
        // Named as mail, a folder is read for the mail in it: an import that finds none says so.
        ImportSource::Mbox | ImportSource::AppleMail => Input::Mail(
            source.mail().expect("a mail source"),
            p,
            MailOptions::default(),
        ),
        ImportSource::WhatsApp | ImportSource::Telegram | ImportSource::Slack => {
            let format = source.chat().expect("a chat app");
            if !knode_ingest::is_chat_export(path, format) {
                return not(&format!("a {format}"));
            }
            Input::Chat(format, p)
        }
        ImportSource::ClaudeCodeMemory if path.is_dir() => {
            Input::ClaudeCodeMemory(claude_memory::projects_folder(path))
        }
        ImportSource::ClaudeCodeMemory => {
            return not("Claude Code's .claude folder or the projects folder inside it");
        }
        ImportSource::Media if path.is_dir() || media::kind_of(path).is_some() => Input::Media(p),
        ImportSource::Media => {
            return not("a photo (HEIC, JPEG, PNG), an audio file or a video (MOV, MP4)");
        }
    })
}

/// What `path` is, from its name and content.
fn detect(path: &Path) -> Result<Input, ImportError> {
    let p = path.to_path_buf();
    if path.is_file() {
        match extension(path).as_deref() {
            Some("pdf") => return Ok(Input::Pdf(p)),
            Some("html" | "htm") => {
                let head = read_start(path, 2 * 1024 * 1024);
                return Ok(if head.contains("bookTitle") && head.contains("noteText") {
                    Input::KindleNotebook(p)
                } else {
                    Input::Html(p)
                });
            }
            Some("jsonl") => return Ok(Input::Session(p)),
            Some("mbox") => return Ok(Input::Mail(MailSource::Mbox, p, MailOptions::default())),
            Some("emlx") => {
                return Ok(Input::Mail(
                    MailSource::AppleMail,
                    p,
                    MailOptions::default(),
                ));
            }
            Some("csv") if is_readwise_csv(path) => return Ok(Input::ReadwiseCsv(p)),
            Some("txt") if is_kindle_clippings(path) => return Ok(Input::KindleClippings(p)),
            _ if media::kind_of(path).is_some() => return Ok(Input::Media(p)),
            Some("md" | "markdown") => {
                return Ok(if is_readwise_markdown(&read_start(path, 256 * 1024)) {
                    Input::ReadwiseMarkdown(p)
                } else {
                    Input::MarkdownFile(p)
                });
            }
            _ => {}
        }
    }
    if knode_ingest::detect_export(path).is_ok() {
        return Ok(Input::Export(p));
    }
    if let Some(source) = mail::detect(path) {
        return Ok(Input::Mail(source, p, MailOptions::default()));
    }
    if let Some(format) = knode_ingest::detect_chat_export(path) {
        return Ok(Input::Chat(format, p));
    }
    if let Some(app) = apps::detect(path) {
        return Ok(Input::App(app, p));
    }
    if path.is_dir() {
        return Ok(if is_readwise_folder(path) {
            Input::ReadwiseMarkdown(p)
        } else {
            Input::MarkdownFolder(p)
        });
    }
    if path.is_file()
        && extension(path).as_deref() == Some("zip")
        && matches!(
            knode_ingest::detect_export(path),
            Err(knode_ingest::ImportError::Io(_))
        )
    {
        return Err(ImportError::Unreadable(format!(
            "{} cannot be opened: it is damaged, or it did not finish downloading. Download it again",
            path.display()
        )));
    }
    Err(ImportError::Unknown(format!(
        "{} is not something Knode imports: it takes {SOURCES}",
        path.display()
    )))
}

fn extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

/// The first `limit` bytes of a file, as text.
fn read_start(path: &Path, limit: u64) -> String {
    let mut bytes = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(limit).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A Readwise CSV export: its header names the highlight and the book.
fn is_readwise_csv(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut header = String::new();
    if BufReader::new(file).read_line(&mut header).is_err() {
        return false;
    }
    let header = header.trim_start_matches('\u{feff}');
    header.contains("Highlight") && header.contains("Book Title")
}

/// `My Clippings.txt`, by its name or by the separators between clippings.
fn is_kindle_clippings(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.contains("clippings")
        || read_start(path, 64 * 1024)
            .lines()
            .any(|l| l.trim_end() == "==========")
}

/// A file of the Readwise Markdown export: a `## Metadata` and a `## Highlights` section.
fn is_readwise_markdown(text: &str) -> bool {
    let mut metadata = false;
    let mut highlights = false;
    for line in text.lines() {
        match line.trim_end() {
            "## Metadata" => metadata = true,
            "## Highlights" => highlights = true,
            _ => {}
        }
    }
    metadata && highlights
}

/// The unzipped Readwise Markdown export: every `.md` file in it is a Readwise file.
fn is_readwise_folder(dir: &Path) -> bool {
    let mut files = Vec::new();
    collect_md(dir, 0, &mut files);
    !files.is_empty()
        && files
            .iter()
            .all(|f| is_readwise_markdown(&read_start(f, 256 * 1024)))
}

fn collect_md(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 || out.len() >= 200 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_md(&path, depth + 1, out);
        } else if matches!(extension(&path).as_deref(), Some("md" | "markdown")) {
            out.push(path);
        }
    }
}

/// Imports what [`prepare`] found into `space`, written by `by` (a session, by its agent).
pub fn run(
    space: &mut Space,
    what: &Prepared,
    by: &Provenance,
) -> Result<ImportResult, ImportError> {
    let mut result = ImportResult::new(what.source(), what.format(), what.from());
    match &what.input {
        Input::Export(path) => {
            let report = knode_ingest::import_export(space, path, by).map_err(ingest_error)?;
            result.format = report.format.to_string();
            for c in report.conversations.iter().chain(&report.projects) {
                let outcome = match c.op {
                    knode_format::ChangeOp::Create => ImportOutcome::Created,
                    _ => ImportOutcome::Updated,
                };
                result.node(Some(c.node_id), c.title.clone(), outcome);
            }
            result.unchanged += report.unchanged;
            for s in &report.skipped {
                result.skip(s.item.clone(), s.reason.clone());
            }
            if !report.projects.is_empty() {
                result.notes.push(format!(
                    "{} written or changed",
                    plural(report.projects.len(), "project")
                ));
            }
            if report.empty > 0 {
                result.notes.push(format!(
                    "{} with no messages left out",
                    plural(report.empty, "conversation")
                ));
            }
        }
        Input::MarkdownFolder(dir) => {
            let options = knode_vault::ImportOptions {
                include_deleted: what.include_deleted,
            };
            let report = knode_vault::import_with(space, dir, by, &options).map_err(vault_error)?;
            let id = |file: &String| report.nodes.get(file).copied();
            for file in &report.created {
                result.node(id(file), file.clone(), ImportOutcome::Created);
            }
            for file in &report.updated {
                result.node(id(file), file.clone(), ImportOutcome::Updated);
            }
            for file in &report.edited {
                result.node(id(file), file.clone(), ImportOutcome::Edited);
            }
            result.unchanged += report.unchanged;
            result.attached = report.attached.len();
            for s in report.skipped.iter().chain(&report.unlinked) {
                result.skip(s.path.clone(), s.reason.clone());
            }
            if !report.attachments.is_empty() {
                let n = report.attachments.len();
                result.notes.push(format!(
                    "Left out {} that {} not Markdown, such as images.",
                    plural(n, "file"),
                    if n == 1 { "is" } else { "are" }
                ));
            }
            if !report.deleted.is_empty() {
                let n = report.deleted.len();
                result.notes.push(format!(
                    "{} deleted in Knode since {} imported {} not imported again: import with \
                     --include-deleted to bring {} back.",
                    plural(n, "note"),
                    if n == 1 { "it was" } else { "they were" },
                    if n == 1 { "was" } else { "were" },
                    if n == 1 { "it" } else { "them" }
                ));
            }
            if report.created.len() + report.updated.len() + report.unchanged == 0
                && report.edited.is_empty()
                && report.skipped.is_empty()
                && report.deleted.is_empty()
            {
                // A folder that only holds chat exports, such as Telegram Desktop's with one
                // `ChatExport_*` folder for each: say how to import them.
                let exports = chat_exports_in(dir);
                let commands: Vec<String> = exports
                    .iter()
                    .map(|(format, path)| import_command(*format, path))
                    .collect();
                return Err(ImportError::Unknown(match exports.as_slice() {
                    [] => format!("{} has no Markdown (.md) files", dir.display()),
                    [(format, _)] => format!(
                        "{} has no Markdown (.md) files, but a {format} is in it: import it \
                         with {}.",
                        dir.display(),
                        commands[0]
                    ),
                    _ => format!(
                        "{} has no Markdown (.md) files, but {} chat exports are in it: import \
                         each one with {}.",
                        dir.display(),
                        exports.len(),
                        commands.join(", ")
                    ),
                }));
            }
            // A chat export among the notes is not imported with them: say how to.
            if let Some((format, inner)) = knode_ingest::chat_export_inside(dir) {
                result.notes.push(format!(
                    "A {format} is in this folder and was not imported with the notes: import \
                     it with {}.",
                    import_command(format, &inner)
                ));
            }
            result.report =
                Some(knode_vault::migration::report(space, dir, &report).map_err(vault_error)?);
        }
        Input::MarkdownFile(file) => markdown_file(space, file, by, &mut result)?,
        Input::Session(file) => session(space, file, &mut result)?,
        Input::Pdf(path) => reading_result(reading::import_pdf(space, path, by), &mut result)?,
        Input::Html(path) => {
            reading_result(reading::import_html(space, path, None, by), &mut result)?
        }
        Input::Url(url) => reading_result(reading::import_url(space, url, by), &mut result)?,
        Input::KindleClippings(path) => reading_result(
            reading::import_kindle_clippings(space, path, by),
            &mut result,
        )?,
        Input::KindleNotebook(path) => reading_result(
            reading::import_kindle_notebook(space, path, by),
            &mut result,
        )?,
        Input::ReadwiseCsv(path) => {
            reading_result(reading::import_readwise_csv(space, path, by), &mut result)?
        }
        Input::ReadwiseMarkdown(path) => reading_result(
            reading::import_readwise_markdown(space, path, by),
            &mut result,
        )?,
        Input::ReadwiseApi(token) => {
            let Some(Secret(token)) = token else {
                return Err(ImportError::Unknown(format!(
                    "no Readwise token: set {} or run `knode readwise token set`",
                    crate::readwise::TOKEN_VAR
                )));
            };
            reading_result(
                reading::import_readwise_api(space, token, None, by),
                &mut result,
            )?
        }
        Input::App(app, path) => {
            let report = apps::import_notes(space, *app, path, by).map_err(|e| {
                app_error(match &what.reader {
                    Some(program) => e.read_by(program),
                    None => e,
                })
            })?;
            for n in &report.created {
                result.node(Some(n.node_id), n.title.clone(), ImportOutcome::Created);
            }
            for n in &report.updated {
                result.node(Some(n.node_id), n.title.clone(), ImportOutcome::Updated);
            }
            result.unchanged += report.unchanged;
            result.attached = report.attached;
            for s in &report.skipped {
                result.skip(s.path.clone(), s.reason.clone());
            }
            result.notes.extend(report.limits.iter().cloned());
        }
        Input::Mail(source, path, options) => mail_result(
            mail::import_mail(space, *source, path, options, by).map_err(|e| match &what.reader {
                Some(program) => e.read_by(program),
                None => e,
            }),
            &mut result,
        )?,
        Input::Chat(format, path) => chats(space, *format, path, by, &mut result)?,
        Input::Media(path) => media_files(space, path, by, &mut result)?,
        Input::ClaudeCodeMemory(path) => {
            let report =
                claude_memory::import_claude_code_memory(space, path, by).map_err(vault_error)?;
            for n in &report.notes {
                let outcome = match n.outcome {
                    MemoryOutcome::Created => ImportOutcome::Created,
                    MemoryOutcome::Updated => ImportOutcome::Updated,
                    MemoryOutcome::Unchanged => ImportOutcome::Unchanged,
                    MemoryOutcome::Kept => ImportOutcome::Edited,
                };
                result.node(Some(n.id), n.title.clone(), outcome);
                result.nodes.last_mut().expect("just added").note = Some(match &n.project {
                    Some(project) => format!("part of {project}"),
                    None => format!("no project matches {}", n.folder),
                });
            }
            for s in &report.skipped {
                result.skip(s.path.clone(), s.reason.clone());
            }
            for (project, n) in &report.linked {
                result
                    .notes
                    .push(format!("{} part of {project}", plural(*n, "note")));
            }
            if !report.unmatched.is_empty() {
                result.notes.push(format!(
                    "{} matched no project of the space and {} imported without one: {}",
                    plural(report.unmatched.len(), "folder"),
                    if report.unmatched.len() == 1 {
                        "was"
                    } else {
                        "were"
                    },
                    report.unmatched.join(", ")
                ));
            }
            let indexes = report
                .left_out
                .iter()
                .filter(|l| l.reason == claude_memory::LEFT_OUT_INDEX)
                .count();
            if indexes > 0 {
                result.notes.push(format!(
                    "Left out {}: the index of the other memory files.",
                    if indexes == 1 {
                        "1 MEMORY.md".to_string()
                    } else {
                        format!("{indexes} MEMORY.md files")
                    }
                ));
            }
            for l in report
                .left_out
                .iter()
                .filter(|l| l.reason != claude_memory::LEFT_OUT_INDEX)
            {
                result
                    .notes
                    .push(format!("Left out {}: {}.", l.path, l.reason));
            }
            result.linked = report.linked;
            result.unmatched = report.unmatched;
        }
    }
    Ok(result)
}

/// The most media files one import reads from a folder.
const MEDIA_LIMIT: usize = 10_000;

/// Adds one media file, or every one in a folder (and the folders inside, three deep), each as
/// its own node. A file that cannot be added is skipped, with why.
fn media_files(
    space: &mut Space,
    path: &Path,
    by: &Provenance,
    result: &mut ImportResult,
) -> Result<(), ImportError> {
    let mut files = Vec::new();
    if path.is_dir() {
        collect_media(path, 0, &mut files);
        files.sort();
        if files.is_empty() {
            return Err(ImportError::Unknown(format!(
                "{} has no photos, audio files or videos",
                path.display()
            )));
        }
    } else {
        files.push(path.to_path_buf());
    }
    let (mut photos, mut recordings) = (0, 0);
    for file in &files {
        match media::add_file(space, file, None, by) {
            Ok(added) => {
                match added.node {
                    media::Added::Photo(_) => photos += 1,
                    media::Added::Recording(_) => recordings += 1,
                }
                let outcome = if added.created {
                    result.attached += 1;
                    ImportOutcome::Created
                } else {
                    ImportOutcome::Unchanged
                };
                result.node(Some(added.node.id()), added.node.title(), outcome);
            }
            Err(e) if files.len() == 1 => return Err(ImportError::Unknown(e.to_string())),
            Err(e) => result.skip(file.display().to_string(), e.to_string()),
        }
    }
    if photos > 0 {
        result.notes.push(
            "The Knode app for Mac reads the text in photos and what they show, on the device."
                .into(),
        );
    }
    if recordings > 0 {
        result
            .notes
            .push("The Knode app for Mac transcribes audio and video on the device.".into());
    }
    Ok(())
}

fn collect_media(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 || out.len() >= MEDIA_LIMIT {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_media(&path, depth + 1, out);
        } else if media::kind_of(&path).is_some() && out.len() < MEDIA_LIMIT {
            out.push(path);
        }
    }
}

fn mail_result(
    report: Result<mail::MailReport, mail::MailError>,
    result: &mut ImportResult,
) -> Result<(), ImportError> {
    let report = report.map_err(mail_error)?;
    for t in &report.created {
        result.node(Some(t.node_id), t.title.clone(), ImportOutcome::Created);
    }
    for t in &report.updated {
        result.node(Some(t.node_id), t.title.clone(), ImportOutcome::Updated);
    }
    result.unchanged += report.unchanged;
    result.attached = report.attached;
    for s in &report.skipped {
        result.skip(s.path.clone(), s.reason.clone());
    }
    result.notes.push(format!(
        "{} in {}",
        plural(report.messages, "message"),
        plural(report.read_threads(), "thread")
    ));
    if report.people > 0 {
        result.notes.push(format!(
            "{} added",
            if report.people == 1 {
                "1 person".to_string()
            } else {
                format!("{} people", report.people)
            }
        ));
    }
    if report.people_left_out > 0 {
        result.notes.push(format!(
            "{} not added as people: from mailing lists or bulk mail, recipients of messages \
             sent to more than {}, and Bcc of mail that was not sent",
            if report.people_left_out == 1 {
                "1 address".to_string()
            } else {
                format!("{} addresses", report.people_left_out)
            },
            mail::MAX_RECIPIENTS
        ));
    }
    if report.filtered > 0 {
        result.notes.push(format!(
            "{} left out by the folder and date filters",
            plural(report.filtered, "message")
        ));
    }
    if report.junk > 0 {
        result.notes.push(format!(
            "{} in spam or trash left out; name the folder to import {}",
            plural(report.junk, "message"),
            if report.junk == 1 { "it" } else { "them" }
        ));
    }
    if report.duplicates > 0 {
        result.notes.push(format!(
            "{} found in more than one folder, imported once",
            plural(report.duplicates, "message")
        ));
    }
    result.notes.extend(report.limits.iter().cloned());
    Ok(())
}

fn mail_error(error: mail::MailError) -> ImportError {
    match error {
        mail::MailError::Space(error) => ImportError::Space(error),
        mail::MailError::NotFound(path) => ImportError::NotFound(path),
        e @ mail::MailError::NoAccess { .. } => ImportError::NoAccess(e.to_string()),
        e @ (mail::MailError::NotRecognized { .. } | mail::MailError::Invalid(_)) => {
            ImportError::Unknown(e.to_string())
        }
        other => ImportError::Unreadable(other.to_string()),
    }
}

/// Imports a chat export: one node per chat, given only its new messages when imported again.
fn chats(
    space: &mut Space,
    format: ChatFormat,
    path: &Path,
    by: &Provenance,
    result: &mut ImportResult,
) -> Result<(), ImportError> {
    let report =
        knode_ingest::import_chat_export(space, path, Some(format), by).map_err(chat_error)?;
    for chat in &report.chats {
        let outcome = match chat.op {
            knode_format::ChangeOp::Create => ImportOutcome::Created,
            _ => ImportOutcome::Updated,
        };
        result.node(Some(chat.node_id), chat.title.clone(), outcome);
    }
    result.unchanged += report.unchanged;
    result.attached = report.attached;
    for s in &report.skipped {
        result.skip(s.item.clone(), s.reason.clone());
    }
    result.notes.extend(report.notes.iter().cloned());
    if report.messages > 0 {
        result
            .notes
            .push(format!("{} added.", plural(report.messages, "message")));
    }
    if report.missing > 0 {
        result.notes.push(format!(
            "{} named in the chats {} not in the export, marked as missing.",
            plural(report.missing, "file"),
            if report.missing == 1 { "is" } else { "are" }
        ));
    }
    if !report.people.is_empty() {
        result.notes.push(format!(
            "{} written for the members who wrote or were mentioned.",
            plural(report.people.len(), "person node")
        ));
    }
    if report.empty > 0 {
        result.notes.push(format!(
            "{} with no messages left out.",
            plural(report.empty, "chat")
        ));
    }
    Ok(())
}

/// The command that imports the chat export at `path`.
fn import_command(format: ChatFormat, path: &Path) -> String {
    format!("knode import --from {} \"{}\"", format.id(), path.display())
}

/// The chat exports in `dir`: each file or folder in it that is one, by name, or else the one
/// [`knode_ingest::chat_export_inside`] finds deeper down.
fn chat_exports_in(dir: &Path) -> Vec<(ChatFormat, PathBuf)> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map(|read| read.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    entries.sort();
    let found: Vec<(ChatFormat, PathBuf)> = entries
        .into_iter()
        .filter_map(|path| knode_ingest::detect_chat_export(&path).map(|format| (format, path)))
        .collect();
    if found.is_empty() {
        knode_ingest::chat_export_inside(dir).into_iter().collect()
    } else {
        found
    }
}

fn chat_error(error: knode_ingest::ChatImportError) -> ImportError {
    match error {
        knode_ingest::ChatImportError::Space(error) => ImportError::Space(error),
        e @ (knode_ingest::ChatImportError::NotRecognized { .. }
        | knode_ingest::ChatImportError::NoChatName(_)) => ImportError::Unknown(e.to_string()),
        other => ImportError::Unreadable(other.to_string()),
    }
}

fn reading_result(
    report: knode_vault::Result<ReadingReport>,
    result: &mut ImportResult,
) -> Result<(), ImportError> {
    let report = report.map_err(vault_error)?;
    for item in &report.imported {
        let outcome = match item.outcome {
            Outcome::Created => ImportOutcome::Created,
            Outcome::Updated => ImportOutcome::Updated,
            Outcome::Unchanged => ImportOutcome::Unchanged,
            _ => ImportOutcome::Edited,
        };
        result.node(Some(item.id), item.title.clone(), outcome);
        let node = result.nodes.last_mut().expect("just added");
        node.highlights = item.highlights;
        node.note = item.note.clone();
        result.highlights += item.highlights;
    }
    for s in &report.skipped {
        result.skip(s.path.clone(), s.reason.clone());
    }
    Ok(())
}

fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn ingest_error(error: knode_ingest::ImportError) -> ImportError {
    match error {
        knode_ingest::ImportError::Space(error) => ImportError::Space(error),
        knode_ingest::ImportError::UnknownFormat(_) => ImportError::Unknown(error.to_string()),
        other => ImportError::Unreadable(other.to_string()),
    }
}

fn vault_error(error: knode_vault::Error) -> ImportError {
    match error {
        knode_vault::Error::Space(error) => ImportError::Space(error),
        other => ImportError::Unreadable(other.to_string()),
    }
}

fn app_error(error: apps::ImportError) -> ImportError {
    match error {
        apps::ImportError::Space(error) => ImportError::Space(error),
        apps::ImportError::NotFound(path) => ImportError::NotFound(path),
        e @ apps::ImportError::NoAccess { .. } => ImportError::NoAccess(e.to_string()),
        e @ (apps::ImportError::NotRecognized { .. } | apps::ImportError::UnknownApp(_)) => {
            ImportError::Unknown(e.to_string())
        }
        other => ImportError::Unreadable(other.to_string()),
    }
}

// One Markdown file ------------------------------------------------------------------------

fn markdown_file(
    space: &mut Space,
    file: &Path,
    by: &Provenance,
    result: &mut ImportResult,
) -> Result<(), ImportError> {
    // The same reader as a folder: frontmatter as properties and the file as its identity, so
    // importing it again updates its node instead of making a copy. Titled by the `title` of
    // its frontmatter, else its first heading, else its file name.
    let text = fs::read_to_string(file)
        .map_err(|e| ImportError::Unreadable(format!("{}: {e}", file.display())))?;
    let title = frontmatter_title(&text).unwrap_or_else(|| markdown_title(&text, file));
    // The file is known by where it is, recorded as folders are, so files with the same name
    // in two folders are two notes.
    let key = crate::markdown::record_path(file);
    adopt_older_import(space, file, &text, &key, by)?;
    let report = knode_vault::import_file(space, file, &key, Some(title.clone()), by)
        .map_err(vault_error)?;
    // One file, one note: the report names it by its title, as before.
    if !report.created.is_empty() {
        result.node(None, title.clone(), ImportOutcome::Created);
    }
    if !report.updated.is_empty() {
        result.node(None, title, ImportOutcome::Updated);
    }
    result.unchanged += report.unchanged;
    result.attached = report.attached.len();
    for s in report.skipped.iter().chain(&report.unlinked) {
        result.skip(s.path.clone(), s.reason.clone());
    }
    Ok(())
}

/// Gives the key of `file` to the node an earlier version of Knode made from it, so importing
/// it now updates that node instead of making a second one. That version named the note by its
/// first heading or file name, kept the file as its body and recorded the file as the source of
/// the note; a node with that title that has the same body or that source, and was not imported
/// by the folder reader, is it.
fn adopt_older_import(
    space: &mut Space,
    file: &Path,
    text: &str,
    key: &str,
    by: &Provenance,
) -> Result<(), ImportError> {
    use knode_vault::property_keys as keys;
    if !space.find_by_property(keys::FILE, key)?.is_empty() {
        return Ok(());
    }
    let source = file.display().to_string();
    for found in space.find_by_title(&markdown_title(text, file))? {
        let Some(node) = space.get_node(&found.id)? else {
            continue;
        };
        if space.property(&node.id, keys::PATH)?.is_some()
            || space.property(&node.id, keys::FILE)?.is_some()
        {
            continue;
        }
        if node.body == text || node.created_by.source.as_deref() == Some(source.as_str()) {
            space.set_property(&node.id, keys::FILE, key, by)?;
            return Ok(());
        }
    }
    Ok(())
}

/// The `title:` of a Markdown file's frontmatter, when it has one.
fn frontmatter_title(text: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    for line in lines {
        if line.trim_end() == "---" {
            return None;
        }
        if let Some(value) = line.strip_prefix("title:") {
            let value = value.trim().trim_matches(['"', '\'']).trim();
            return (!value.is_empty()).then(|| value.to_owned());
        }
    }
    None
}

/// The title of a Markdown note: its first heading, else the file name without extension.
pub fn markdown_title(text: &str, path: &Path) -> String {
    first_heading(text).unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Untitled".to_string())
    })
}

/// The text of the first ATX heading (`# Title` to `###### Title`) outside code fences and
/// front matter.
fn first_heading(text: &str) -> Option<String> {
    let mut fence: Option<&str> = None;
    let mut lines = text.lines().peekable();
    if lines.peek().is_some_and(|l| l.trim_end() == "---") {
        lines.next();
        for line in lines.by_ref() {
            if matches!(line.trim_end(), "---" | "...") {
                break;
            }
        }
    }
    for line in lines {
        let trimmed = line.trim_start();
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            continue;
        }
        let level = trimmed.chars().take_while(|c| *c == '#').count();
        if !(1..=6).contains(&level) {
            continue;
        }
        let rest = &trimmed[level..];
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            continue;
        }
        let title = rest.trim().trim_end_matches('#').trim();
        if !title.is_empty() {
            return Some(title.to_string());
        }
    }
    None
}

// One agent session ------------------------------------------------------------------------

/// Which agent wrote a session file, from its first records and its name.
fn detect_agent(path: &Path) -> Result<Agent, ImportError> {
    let file = fs::File::open(path)
        .map_err(|e| ImportError::Unreadable(format!("cannot read {}: {e}", path.display())))?;
    for line in BufReader::new(file).lines().take(50) {
        let Ok(line) = line else { break };
        let Ok(record) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if record.get("sessionId").is_some() {
            return Ok(Agent::ClaudeCode);
        }
        if record.get("type").and_then(|t| t.as_str()) == Some("session_meta")
            || (record.get("id").is_some() && record.get("instructions").is_some())
        {
            return Ok(Agent::Codex);
        }
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.starts_with("rollout-") {
        return Ok(Agent::Codex);
    }
    Err(ImportError::Unknown(format!(
        "{} is not a Claude Code or Codex session file",
        path.display()
    )))
}

/// The session id in a file name: the whole name for Claude Code, the UUID at the end for
/// Codex (`rollout-<time>-<uuid>`).
fn session_id(agent: Agent, path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match agent {
        Agent::Codex => {
            let tail = stem
                .len()
                .checked_sub(36)
                .and_then(|start| stem.get(start..));
            match tail {
                Some(id) if id.chars().filter(|c| *c == '-').count() == 4 => id.to_string(),
                _ => stem,
            }
        }
        _ => stem,
    }
}

/// The Markdown of a conversation without its first line, the `# title` heading, since the
/// title is the node's own.
fn conversation_body(markdown: &str) -> String {
    match markdown.split_once('\n') {
        Some((first, rest)) if first.starts_with("# ") => rest.trim_start_matches('\n').to_string(),
        _ => markdown.to_string(),
    }
}

/// Imports a session as a `conversation` written by its agent, or updates the node of the same
/// session.
fn session(space: &mut Space, path: &Path, result: &mut ImportResult) -> Result<(), ImportError> {
    let agent = detect_agent(path)?;
    result.format = format!("{} session", agent.name());
    let mut reader = SessionReader::open(agent, path, session_id(agent, path));
    reader.poll().map_err(|e| {
        ImportError::Unreadable(format!("cannot read the session {}: {e}", path.display()))
    })?;
    let conversation = reader.into_conversation();
    if conversation.is_empty() {
        return Err(ImportError::Unknown(format!(
            "{} has no messages to import",
            path.display()
        )));
    }
    let title = conversation.title();
    let body = conversation_body(&to_markdown(&conversation));
    let mut by = Provenance::agent(agent.id()).with_session(conversation.session_id.clone());
    if let Some(project) = &conversation.project {
        by = by.with_source(project.display().to_string());
    }

    // The same session imported again updates its node instead of making a copy.
    for found in space.find_by_title(&title)? {
        let Some(node) = space.get_node(&found.id)? else {
            continue;
        };
        if node.kind == kinds::CONVERSATION
            && node.created_by.session.as_deref() == Some(conversation.session_id.as_str())
        {
            let update = NodeUpdate {
                body: Some(body),
                ..Default::default()
            };
            let before = node.updated_at;
            let node = space.update_node(&node.id, update, &by)?;
            let outcome = if node.updated_at == before {
                ImportOutcome::Unchanged
            } else {
                ImportOutcome::Updated
            };
            result.node(Some(node.id), title, outcome);
            return Ok(());
        }
    }
    let node = space.create_node(
        NewNode::note(title.clone(), body).with_kind(kinds::CONVERSATION),
        &by,
    )?;
    result.node(Some(node.id), title, ImportOutcome::Created);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_the_first_heading() {
        let p = Path::new("/x/file name.md");
        assert_eq!(markdown_title("# Hello #\n\ntext", p), "Hello");
        assert_eq!(
            markdown_title("intro\n\n## Second level\n", p),
            "Second level"
        );
        assert_eq!(markdown_title("```\n# not this\n```\n# This\n", p), "This");
        assert_eq!(markdown_title("---\ntitle: x\n---\n# After\n", p), "After");
        assert_eq!(markdown_title("#hashtag\n", p), "file name");
        assert_eq!(markdown_title("    # code\n", p), "file name");
        assert_eq!(markdown_title("", p), "file name");
    }

    #[test]
    fn session_ids_come_from_file_names() {
        assert_eq!(
            session_id(
                Agent::Codex,
                Path::new("rollout-2026-01-02T11-00-00-0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee.jsonl")
            ),
            "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee"
        );
        assert_eq!(
            session_id(Agent::ClaudeCode, Path::new("/p/abc.jsonl")),
            "abc"
        );
    }

    #[test]
    fn conversation_body_drops_the_title() {
        assert_eq!(conversation_body("# T\n\n## User\nhi\n"), "## User\nhi\n");
        assert_eq!(conversation_body("no title"), "no title");
    }

    #[test]
    fn sources_by_name() {
        for source in ImportSource::ALL {
            assert_eq!(ImportSource::from_id(source.id()), Some(source));
        }
        assert_eq!(
            ImportSource::from_id("Apple_Notes"),
            Some(ImportSource::AppleNotes)
        );
        assert_eq!(ImportSource::from_id("onenote"), None);
    }

    #[test]
    fn urls_are_http_or_https_only() {
        assert!(is_url("https://example.com/a"));
        assert!(is_url("HTTP://example.com"));
        assert!(!is_url("file:///etc/hosts"));
        assert!(!is_url("example.com"));
        let refused = prepare(None, Some("ftp://example.com/x"), None).unwrap_err();
        assert!(refused.to_string().contains("only http and https"));
        let refused = prepare(None, Some("https://example.com"), Some(ImportSource::Pdf));
        assert!(refused.is_err());
    }
}

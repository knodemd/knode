//! Capture conversations from AI agents.
//!
//! Every conversation with Claude Code, Codex, Gemini CLI, Copilot CLI, OpenCode, Amp, Aider,
//! Cursor, Windsurf, Cline or Roo Code becomes a [`Conversation`]: its agent, project, dates, title and turns, with tool calls
//! condensed to one line each and tool output left out. A conversation renders to Markdown with
//! [`to_markdown`]; its metadata stays structured. [`default_root`] says where each agent keeps
//! its sessions.
//!
//! ```no_run
//! use knode_ingest::{ProjectFilter, discover_all, read_session, to_markdown};
//!
//! let filter = ProjectFilter::excluding(["/Users/example/private"]);
//! for file in discover_all()? {
//!     if !filter.may_allow_file(&file) {
//!         continue;
//!     }
//!     let conversation = read_session(&file)?;
//!     if conversation.is_empty() || !filter.allows(&conversation) {
//!         continue;
//!     }
//!     println!("{}", to_markdown(&conversation));
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! To follow a file while the agent writes it, keep a [`SessionReader`] and call
//! [`SessionReader::poll`] when the file changes, or store its conversation and offset and
//! continue later with [`SessionReader::resume`].
//!
//! To keep a space current, [`Capture`] writes one `conversation` node per session and updates
//! it as the session grows, saving what it has read in a state file; [`Watcher`] follows the
//! session folders and hands [`Capture`] the files that changed.
//!
//! Conversations held on the web come from the data export of each service instead:
//! [`import_export`] reads a claude.ai export, a ChatGPT export or Gemini Apps activity from
//! Google Takeout, as a `.zip` or a folder, into the same `conversation` nodes.
//!
//! Chats between people come from the exports of the apps they were held in:
//! [`import_chat_export`] reads a WhatsApp chat export, a Telegram Desktop export or a Slack
//! workspace export into one `chat` node per chat, [`whatsapp_mac`] brings in the chats of
//! WhatsApp for Mac as they arrive, and [`telegram_live`] brings in Telegram chats as they
//! arrive, through the official API, as the same nodes.
//!
//! Connectors that keep bringing in what is new implement [`sources::Connector`]; Knode Service
//! runs them. [`imessage::IMessageConnector`] brings iMessage conversations in live, from a copy
//! of the Messages database of the Mac, into the same `chat` nodes, and
//! [`slack::SlackConnector`] brings in the Slack conversations the person is in, through the
//! Slack Web API, into the same nodes as a Slack export.
//!
//! Meetings recorded on the device, voice memos and audio files added by hand are stored by
//! [`recordings`], with their transcript and their summary. Photos are stored by [`photos`],
//! with what the device reads in them, and [`media`] adds any photo, audio file or video.
//! [`voice_memos::VoiceMemosConnector`] brings in the memos of Voice Memos on the Mac as
//! recordings, with their audio attached, for the app to transcribe.

mod aider;
mod amp;
pub mod calendar;
mod capture;
mod chats;
pub mod claude_code;
mod cline;
pub mod codex;
mod copilot;
mod cursor;
mod cursor_cli;
mod discover;
mod exports;
mod filter;
mod gemini;
pub mod keep;
pub mod media;
mod model;
mod opencode;
pub mod photos;
pub mod photos_library;
mod reader;
pub mod recordings;
mod redact;
mod render;
pub mod sources;
pub mod storage;

/// The Slack connector: see [`slack::SlackConnector`].
pub use chats::slack_live as slack;
mod text;
pub mod voice_memos;
mod vscdb;
mod watch;
mod windsurf;

pub use aider::HISTORY_FILE as AIDER_HISTORY_FILE;
pub use capture::{
    Capture, CaptureError, CaptureReport, Captured, Destinations, Upserted, write_session,
};
pub use chats::imessage;
pub use chats::telegram_live;
pub use chats::whatsapp_mac;
pub use chats::{
    CHAT_KIND, ChatFormat, ChatImportError, ChatImportReport, PERSON_KIND, chat_export_inside,
    detect_chat_export, import_chat_export, is_chat_export, keys as chat_keys, person_keys,
};
pub use discover::{
    AIDER_ROOT_VARIABLE, CLINE_ROOT_VARIABLE, CURSOR_ROOT_VARIABLE, ROO_CODE_ROOT_VARIABLE,
    SessionFile, WINDSURF_ROOT_VARIABLE, default_root, default_roots, discover, discover_all,
};
pub use exports::{
    CLAUDE_PROJECT_PROPERTY, ExportFormat, ImportError, ImportReport, Imported, Skipped,
    detect_export, import_export,
};
pub use filter::ProjectFilter;
pub use model::{Agent, Conversation, Message, Part, Role, Title, TitleSource, ToolCall};
pub use reader::{Error, Progress, SessionReader, read_session, read_sessions};
pub use redact::{REDACTED, count_secrets, redact_conversation, redact_secrets};
pub use render::{derive_title, to_markdown};
pub use watch::{Changes, WatchOptions, Watcher};

/// The version of this crate.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Applies one parsed record to a conversation, with the parser of its agent.
pub(crate) fn apply(conversation: &mut Conversation, record: &serde_json::Value) {
    match conversation.agent {
        Agent::ClaudeCode => claude_code::apply(conversation, record),
        Agent::Codex => codex::apply(conversation, record),
        Agent::GeminiCli => gemini::apply(conversation, record),
        Agent::CopilotCli => copilot::apply(conversation, record),
        // Read whole or as text, never a JSON record at a time.
        Agent::OpenCode
        | Agent::Amp
        | Agent::Aider
        | Agent::Cursor
        | Agent::CursorCli
        | Agent::Windsurf
        | Agent::Cline
        | Agent::RooCode
        | Agent::ClaudeAi
        | Agent::ChatGpt
        | Agent::GeminiWeb => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_a_version() {
        assert!(!super::version().is_empty());
    }
}

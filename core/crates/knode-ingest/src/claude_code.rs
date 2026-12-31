//! Claude Code sessions: `~/.claude/projects/<encoded project>/<session id>.jsonl`.
//!
//! Each line is a JSON record with a `type`. The ones read here:
//!
//! - `user` and `assistant`: `message.content` is a string or a list of blocks (`text`,
//!   `thinking`, `tool_use`, `tool_result`, `image`). Records also carry `timestamp`, `cwd`,
//!   `gitBranch`, `sessionId`, `isSidechain` and `isMeta`. An assistant reply is written as one
//!   record per block, and tool results come back as `user` records.
//!   What the person says through a tool is kept too: the answers to `AskUserQuestion` (in
//!   `toolUseResult`), with the questions and their options, and what they wrote when they
//!   turned a call down. So is the plan of `ExitPlanMode`.
//! - `attachment` of type `queued_command`: a message the person sent while the agent was
//!   working. It is written nowhere else. Notices of tasks and of other agents come the same way
//!   and are left out.
//! - `custom-title` (`customTitle`), `ai-title` (`aiTitle`) and the older `summary` (`summary`):
//!   titles.
//!
//! Everything else (other attachments, hooks, snapshots, usage, new record types) is ignored.

use serde_json::Value;

use crate::model::{Conversation, Part, Role, Title, TitleSource, ToolCall};
use crate::text::{SUMMARY_MAX, first_str, one_line, starts_with_tag, str_field, tag_content};

/// The model Claude Code names on records it writes itself, such as error notices.
const SYNTHETIC_MODEL: &str = "<synthetic>";

/// The tool that asks the person questions.
const ASK: &str = "AskUserQuestion";
/// The tool that shows the person a plan to approve.
const PLAN: &str = "ExitPlanMode";
/// What comes before the person's words in the result of a call they turned down.
const SAID: &str = "the user said:";

/// The directory name Claude Code uses for a project: every character other than an ASCII
/// letter or digit becomes `-`. The mapping cannot be reversed, so the project path is read from
/// the records, not from the directory name.
pub fn project_dir_name(project: &std::path::Path) -> String {
    project
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(crate) fn apply(conversation: &mut Conversation, record: &Value) {
    if let Some(at) = crate::text::timestamp(record.get("timestamp")) {
        conversation.saw_time(at);
    }
    match str_field(record, "type").unwrap_or_default() {
        "custom-title" => set_title(conversation, record, "customTitle", TitleSource::User),
        "ai-title" => set_title(conversation, record, "aiTitle", TitleSource::Agent),
        "summary" => set_title(conversation, record, "summary", TitleSource::Agent),
        "user" => message(conversation, record, Role::User),
        "assistant" => message(conversation, record, Role::Assistant),
        "attachment" => queued(conversation, record),
        _ => {}
    }
}

/// A message the person sent while the agent was working.
fn queued(conversation: &mut Conversation, record: &Value) {
    let Some(attachment) = record.get("attachment") else {
        return;
    };
    let flag = |value: &Value, key: &str| value.get(key).and_then(Value::as_bool) == Some(true);
    let origin = attachment
        .get("origin")
        .and_then(|origin| str_field(origin, "kind"));
    if str_field(attachment, "type") != Some("queued_command")
        || str_field(attachment, "commandMode").is_some_and(|mode| mode != "prompt")
        || origin.is_some_and(|kind| kind != "human")
        || flag(attachment, "isMeta")
        || flag(record, "isSidechain")
    {
        return;
    }
    let at = crate::text::timestamp(record.get("timestamp"));
    let typed = |text: &str| typed_text(text, Role::User).map(|text| Part::Text { text });
    let parts: Vec<Part> = match attachment.get("prompt") {
        Some(Value::String(text)) => typed(text).into_iter().collect(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| match str_field(block, "type")? {
                "text" => typed(str_field(block, "text")?),
                "image" => Some(Part::Image),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    for part in parts {
        conversation.push_part(Role::User, at, part);
    }
}

fn set_title(conversation: &mut Conversation, record: &Value, key: &str, source: TitleSource) {
    let Some(text) = first_str(record, &[key]) else {
        return;
    };
    let keep_existing = matches!(
        &conversation.recorded_title,
        Some(existing) if existing.source == TitleSource::User && source == TitleSource::Agent
    );
    if !keep_existing {
        conversation.recorded_title = Some(Title {
            text: one_line(text, 200),
            source,
        });
    }
}

fn message(conversation: &mut Conversation, record: &Value, role: Role) {
    if record.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || record.get("isMeta").and_then(Value::as_bool) == Some(true)
        || record.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
    {
        return;
    }
    let Some(message) = record.get("message") else {
        return;
    };
    if role == Role::Assistant {
        match str_field(message, "model") {
            Some(SYNTHETIC_MODEL) => return,
            Some(model) if !model.is_empty() => conversation.model = Some(model.to_string()),
            _ => {}
        }
    }
    if conversation.project.is_none() {
        if let Some(cwd) = first_str(record, &["cwd"]) {
            conversation.project = Some(cwd.into());
        }
    }
    if conversation.git_branch.is_none() {
        if let Some(branch) = first_str(record, &["gitBranch"]) {
            conversation.git_branch = Some(branch.to_string());
        }
    }

    let at = crate::text::timestamp(record.get("timestamp"));
    match message.get("content") {
        Some(Value::String(text)) => {
            if let Some(text) = typed_text(text, role) {
                conversation.push_part(role, at, Part::Text { text });
            }
        }
        Some(Value::Array(blocks)) => {
            for block in blocks {
                match str_field(block, "type").unwrap_or_default() {
                    "text" => {
                        if let Some(text) =
                            str_field(block, "text").and_then(|t| typed_text(t, role))
                        {
                            conversation.push_part(role, at, Part::Text { text });
                        }
                    }
                    "image" => conversation.push_part(role, at, Part::Image),
                    "tool_use" if role == Role::Assistant => {
                        let name = str_field(block, "name").unwrap_or("tool").to_string();
                        let summary = summarise(&name, block.get("input").unwrap_or(&Value::Null));
                        let id = str_field(block, "id").map(str::to_string);
                        conversation.push_part(
                            role,
                            at,
                            Part::Tool(ToolCall {
                                id,
                                name,
                                summary,
                                failed: false,
                            }),
                        );
                        if let Some(text) = shown(block) {
                            conversation.push_part(role, at, Part::Text { text });
                        }
                    }
                    "tool_result" => {
                        let Some(id) = str_field(block, "tool_use_id") else {
                            continue;
                        };
                        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                        if failed {
                            conversation.mark_failed(id);
                        }
                        let text = if failed {
                            said(block)
                        } else if conversation.tool_name(id) == Some(ASK) {
                            answers(record, block)
                        } else {
                            None
                        };
                        if let Some(text) = text {
                            conversation.push_part(Role::User, at, Part::Text { text });
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// What a tool call showed the person: the questions with their options, or the plan.
fn shown(call: &Value) -> Option<String> {
    let input = call.get("input")?;
    match str_field(call, "name")? {
        PLAN => str_field(input, "plan")
            .filter(|plan| !plan.trim().is_empty())
            .map(|plan| plan.trim_end().to_string()),
        ASK => {
            let mut out = Vec::new();
            for question in input.get("questions")?.as_array()? {
                let Some(text) = first_str(question, &["question"]) else {
                    continue;
                };
                let mut lines = vec![text.trim().to_string(), String::new()];
                let options = question.get("options").and_then(Value::as_array);
                for option in options.into_iter().flatten() {
                    let Some(label) = first_str(option, &["label"]) else {
                        continue;
                    };
                    lines.push(match first_str(option, &["description"]) {
                        Some(description) => {
                            format!("- {} — {}", joined(label), joined(description))
                        }
                        None => format!("- {}", joined(label)),
                    });
                }
                out.push(lines.join("\n").trim_end().to_string());
            }
            (!out.is_empty()).then(|| out.join("\n\n"))
        }
        _ => None,
    }
}

/// The person's answers to the questions of a call, each under its question, with the notes
/// they added. A version that does not record them apart leaves them in the result's text. A
/// credential they typed for a question that asks for one is replaced.
fn answers(record: &Value, result: &Value) -> Option<String> {
    let recorded = record.get("toolUseResult");
    let Some(answers) = recorded
        .and_then(|r| r.get("answers"))
        .and_then(Value::as_object)
        .filter(|answers| !answers.is_empty())
    else {
        return result_text(result).filter(|text| {
            [
                "Your questions have been answered",
                "User has answered your questions",
            ]
            .iter()
            .any(|start| text.starts_with(start))
        });
    };
    let mut out = Vec::new();
    for (question, answer) in answers {
        let answer = match answer {
            Value::String(text) if asks_secret(question) && !is_option(recorded, text) => {
                without_secret(text)
            }
            Value::String(text) => text.trim().to_string(),
            Value::Array(several) => several
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            _ => continue,
        };
        let mut text = format!("> {}\n\n{answer}", joined(question));
        let notes = recorded
            .and_then(|r| r.get("annotations"))
            .and_then(|a| a.get(question))
            .and_then(|a| first_str(a, &["notes"]));
        if let Some(notes) = notes {
            text.push_str("\n\n");
            text.push_str(&if asks_secret(question) {
                without_secret(notes)
            } else {
                notes.trim().to_string()
            });
        }
        out.push(text);
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

/// Whether a question asks for a credential, in English or Spanish. The answer alone does not say
/// that it is one, as `password = ...` does.
fn asks_secret(question: &str) -> bool {
    let question = question.to_lowercase();
    [
        "password",
        "passphrase",
        "passwd",
        "token",
        "secret",
        "api key",
        "api-key",
        "apikey",
        "access key",
        "private key",
        "credential",
        "contraseña",
        "clave",
        "secreto",
        "credencial",
    ]
    .iter()
    .any(|word| question.contains(word))
}

/// Whether the text is one of the options the question offered, which the agent wrote.
fn is_option(recorded: Option<&Value>, text: &str) -> bool {
    recorded
        .and_then(|r| r.get("questions"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|question| question.get("options")?.as_array())
        .flatten()
        .any(|option| str_field(option, "label") == Some(text))
}

/// The text with the words that can be a credential replaced: 8 characters or more, and not only
/// letters unless the answer is that one word.
fn without_secret(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .iter()
        .map(|word| {
            let long = word.chars().count() >= 8;
            let mixed = !word.chars().all(char::is_alphabetic);
            if long && (mixed || words.len() == 1) {
                crate::redact::REDACTED
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What the person wrote when they turned a call down, if anything.
fn said(result: &Value) -> Option<String> {
    let text = result_text(result)?;
    // Only the refusal Claude Code writes, not the output of a tool that has those words.
    if !text.starts_with("The user doesn't want to") {
        return None;
    }
    let words = text[text.find(SAID)? + SAID.len()..].trim();
    (!words.is_empty()).then(|| words.to_string())
}

/// The text of a tool result: a string, or a list of blocks.
fn result_text(result: &Value) -> Option<String> {
    match result.get("content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter_map(|block| str_field(block, "text"))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

/// The text on one line, whole.
fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text worth keeping from a text block: `None` for empty text and for context Claude Code
/// injects, except slash commands, which are kept as `/name args`.
fn typed_text(text: &str, role: Role) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    if role == Role::User && starts_with_tag(text) {
        let name = tag_content(text, "command-name")?;
        let args = tag_content(text, "command-args").unwrap_or_default();
        return Some(if args.is_empty() {
            name.to_string()
        } else {
            format!("{name} {args}")
        });
    }
    Some(text.trim_end().to_string())
}

/// A one-line summary of a tool's input.
fn summarise(name: &str, input: &Value) -> String {
    let keys: &[&str] = match name {
        "Bash" => &["command"],
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => &["file_path", "notebook_path"],
        "Grep" | "Glob" => &["pattern"],
        "WebFetch" => &["url"],
        "WebSearch" => &["query"],
        "Agent" | "Task" => &["description", "subagent_type"],
        "Skill" => &["skill"],
        "TodoWrite" => return "updated the task list".to_string(),
        _ => &[
            "description",
            "command",
            "file_path",
            "path",
            "url",
            "query",
            "pattern",
            "name",
        ],
    };
    first_str(input, keys)
        .map(|text| one_line(text, SUMMARY_MAX))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn encodes_project_directories_like_claude_code() {
        assert_eq!(
            project_dir_name(Path::new("/Users/example/my.project")),
            "-Users-example-my-project"
        );
    }

    #[test]
    fn keeps_slash_commands_and_drops_injected_context() {
        let command = "<command-name>/review</command-name>\n<command-args>12</command-args>";
        assert_eq!(
            typed_text(command, Role::User).as_deref(),
            Some("/review 12")
        );
        assert_eq!(
            typed_text(
                "<local-command-stdout>ok</local-command-stdout>",
                Role::User
            ),
            None
        );
        assert_eq!(typed_text("  ", Role::User), None);
    }
}

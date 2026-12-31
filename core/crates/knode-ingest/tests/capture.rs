use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use knode_ingest::{
    Agent, Error, Part, ProjectFilter, Role, SessionReader, TitleSource, discover, read_session,
    to_markdown,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn claude_root() -> PathBuf {
    fixtures().join("claude/projects")
}

fn codex_root() -> PathBuf {
    fixtures().join("codex/sessions")
}

const CLAUDE_SESSION: &str = "0f8e2c1a-1111-4222-8333-444455556666";
const CODEX_SESSION: &str = "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee";

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("knode-ingest");
    fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn discovers_claude_code_sessions_but_not_subagents() {
    let files = discover(Agent::ClaudeCode, &claude_root()).unwrap();
    let ids: Vec<&str> = files.iter().map(|f| f.session_id.as_str()).collect();
    assert_eq!(
        ids,
        ["7a7a7a7a-1111-4222-8333-444455556666", CLAUDE_SESSION]
    );
    assert!(
        files
            .iter()
            .all(|f| f.agent == Agent::ClaudeCode && f.len > 0)
    );
}

#[test]
fn discovers_codex_sessions_by_date_folder() {
    let files = discover(Agent::Codex, &codex_root()).unwrap();
    let ids: Vec<&str> = files.iter().map(|f| f.session_id.as_str()).collect();
    assert_eq!(ids, ["0195aaaa-bbbb-7ccc-8ddd-ffffffffffff", CODEX_SESSION]);
}

#[test]
fn a_missing_root_has_no_sessions() {
    let files = discover(Agent::Codex, &fixtures().join("does-not-exist")).unwrap();
    assert!(files.is_empty());
}

#[test]
fn reads_a_claude_code_session() {
    let file = discover(Agent::ClaudeCode, &claude_root())
        .unwrap()
        .into_iter()
        .find(|f| f.session_id == CLAUDE_SESSION)
        .unwrap();
    let conversation = read_session(&file).unwrap();

    assert_eq!(conversation.session_id, CLAUDE_SESSION);
    assert_eq!(
        conversation.project.as_deref(),
        Some(Path::new("/Users/example/project"))
    );
    assert_eq!(conversation.git_branch.as_deref(), Some("main"));
    assert_eq!(conversation.model.as_deref(), Some("claude-example-2"));
    assert_eq!(
        conversation.started_at.unwrap().to_rfc3339(),
        "2026-01-02T10:00:00+00:00"
    );
    assert_eq!(
        conversation.ended_at.unwrap().to_rfc3339(),
        "2026-01-02T10:02:03+00:00"
    );
    let title = conversation.recorded_title.as_ref().unwrap();
    assert_eq!(title.text, "Server health check");
    assert_eq!(title.source, TitleSource::User);

    let roles: Vec<Role> = conversation.messages.iter().map(|m| m.role).collect();
    use Role::{Assistant, User};
    assert_eq!(roles, [User, Assistant, User, Assistant, User, Assistant]);

    let first_reply = &conversation.messages[1];
    let tools: Vec<(&str, &str, bool)> = first_reply
        .tool_calls()
        .map(|c| (c.name.as_str(), c.summary.as_str(), c.failed))
        .collect();
    assert_eq!(
        tools,
        [
            ("Bash", "ls src", false),
            ("Edit", "/Users/example/project/src/server.rs", true),
            ("mcp__example__search", "health check", false),
        ]
    );
    assert_eq!(conversation.messages[2].parts.last(), Some(&Part::Image));
    assert_eq!(conversation.messages[4].text(), "/review 12");

    let markdown = to_markdown(&conversation);
    assert_eq!(
        markdown,
        include_str!("fixtures/claude/expected.md"),
        "rendered:\n{markdown}"
    );
}

#[test]
fn reads_a_codex_session() {
    let file = discover(Agent::Codex, &codex_root())
        .unwrap()
        .into_iter()
        .find(|f| f.session_id == CODEX_SESSION)
        .unwrap();
    let conversation = read_session(&file).unwrap();

    assert_eq!(conversation.session_id, CODEX_SESSION);
    assert_eq!(
        conversation.project.as_deref(),
        Some(Path::new("/Users/example/project"))
    );
    assert_eq!(conversation.git_branch.as_deref(), Some("feat/build"));
    assert_eq!(conversation.model.as_deref(), Some("gpt-example"));
    assert_eq!(conversation.recorded_title, None);
    assert_eq!(conversation.title(), "Why does the build fail?");
    assert_eq!(
        conversation.ended_at.unwrap().to_rfc3339(),
        "2026-01-02T11:01:06+00:00"
    );

    let markdown = to_markdown(&conversation);
    assert_eq!(
        markdown,
        include_str!("fixtures/codex/expected.md"),
        "rendered:\n{markdown}"
    );
}

#[test]
fn reads_older_codex_files_without_the_payload_wrapper() {
    let file = discover(Agent::Codex, &codex_root()).unwrap().remove(0);
    let conversation = read_session(&file).unwrap();
    assert_eq!(
        conversation.session_id,
        "0195aaaa-bbbb-7ccc-8ddd-ffffffffffff"
    );
    assert_eq!(conversation.messages.len(), 2);
    let call = conversation.messages[1].tool_calls().next().unwrap();
    assert_eq!(
        (call.name.as_str(), call.summary.as_str()),
        ("shell", "bash -lc ls")
    );
    assert_eq!(conversation.messages[1].text(), "Two files.");
}

#[test]
fn never_copies_tool_output_reasoning_or_injected_context() {
    for (agent, root) in [
        (Agent::ClaudeCode, claude_root()),
        (Agent::Codex, codex_root()),
    ] {
        for file in discover(agent, &root).unwrap() {
            let markdown = to_markdown(&read_session(&file).unwrap());
            for hidden in [
                "TOOL OUTPUT",
                "private reasoning",
                "SIDECHAIN",
                "injected",
                "LOCAL OUTPUT",
                "No response requested",
                "AGENTS CONTENT",
                "environment_context",
                "BASE INSTRUCTIONS",
                "ENCRYPTED",
                "DEV",
                "iVBOR",
            ] {
                assert!(!markdown.contains(hidden), "{hidden} leaked from {file:?}");
            }
        }
    }
}

#[test]
fn leaves_out_excluded_projects() {
    let filter = ProjectFilter::excluding(["/Users/example/private"]);
    let files = discover(Agent::ClaudeCode, &claude_root()).unwrap();
    let kept: Vec<&str> = files
        .iter()
        .filter(|f| filter.may_allow_file(f))
        .map(|f| f.session_id.as_str())
        .collect();
    assert_eq!(kept, [CLAUDE_SESSION]);

    let private = read_session(&files[0]).unwrap();
    assert!(!filter.allows(&private));
    let nested = ProjectFilter::excluding(["/Users/example"]);
    let project = read_session(&files[1]).unwrap();
    assert!(!nested.allows(&project));
    assert!(ProjectFilter::new().allows(&project));
}

/// Writes the fixture in pieces, cutting lines in half, and checks that reading in steps gives
/// the same conversation as reading it all at once.
fn reads_incrementally(agent: Agent, fixture: PathBuf, name: &str) {
    let content = fs::read(&fixture).unwrap();
    let whole = SessionReader::open(agent, &fixture, "id");
    let mut whole = whole;
    whole.poll().unwrap();

    let path = scratch(name);
    fs::write(&path, b"").unwrap();
    let mut reader = SessionReader::open(agent, &path, "id");
    let mut written = 0;
    for chunk in content.chunks(97) {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(chunk).unwrap();
        written += chunk.len();
        let progress = reader.poll().unwrap();
        assert!(progress.offset <= written as u64);
        assert_eq!(progress.offset, reader.offset());

        // Stop and resume from the saved state, as Knode Service would after a restart.
        let saved = serde_json::to_string(reader.conversation()).unwrap();
        reader = SessionReader::resume(
            &path,
            serde_json::from_str(&saved).unwrap(),
            reader.offset(),
        );
    }
    assert_eq!(reader.offset(), content.len() as u64);
    assert_eq!(reader.conversation(), whole.conversation());
}

#[test]
fn reads_a_claude_code_session_while_it_is_written() {
    let fixture = claude_root().join(format!("-Users-example-project/{CLAUDE_SESSION}.jsonl"));
    reads_incrementally(Agent::ClaudeCode, fixture, "claude-incremental.jsonl");
}

#[test]
fn reads_a_codex_session_while_it_is_written() {
    let fixture = codex_root().join(format!(
        "2026/01/02/rollout-2026-01-02T11-00-00-{CODEX_SESSION}.jsonl"
    ));
    reads_incrementally(Agent::Codex, fixture, "codex-incremental.jsonl");
}

#[test]
fn waits_for_an_unfinished_last_line() {
    let path = scratch("partial.jsonl");
    let first = r#"{"type":"user","timestamp":"2026-01-02T10:00:00Z","message":{"role":"user","content":"Hello"}}"#;
    let second = r#"{"type":"assistant","timestamp":"2026-01-02T10:00:01Z","message":{"role":"assistant","model":"m","content":[{"type":"text","text":"Hi"}]}}"#;
    let (head, tail) = second.split_at(40);
    fs::write(&path, format!("{first}\n{head}")).unwrap();

    let mut reader = SessionReader::open(Agent::ClaudeCode, &path, "id");
    let progress = reader.poll().unwrap();
    assert_eq!(
        (progress.records, progress.skipped, progress.new_messages),
        (1, 0, 1)
    );
    assert_eq!(progress.offset, first.len() as u64 + 1);

    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(tail.as_bytes()).unwrap();
    let progress = reader.poll().unwrap();
    assert_eq!((progress.records, progress.new_messages), (1, 1));
    assert_eq!(reader.conversation().messages[1].text(), "Hi");

    // The newline arrives later and changes nothing.
    file.write_all(b"\n").unwrap();
    assert_eq!(reader.poll().unwrap().records, 0);
    assert_eq!(reader.offset(), fs::metadata(&path).unwrap().len());
}

#[test]
fn reports_a_file_that_was_cut() {
    let path = scratch("cut.jsonl");
    fs::write(&path, "{}\n{}\n").unwrap();
    let mut reader = SessionReader::open(Agent::Codex, &path, "id");
    reader.poll().unwrap();
    fs::write(&path, "{}\n").unwrap();
    assert!(matches!(
        reader.poll(),
        Err(Error::Truncated { offset: 6, len: 3 })
    ));
}

/// Two spaces, one of which refuses everything.
struct OneRefuses {
    good: std::sync::Mutex<knode_format::Space>,
}

impl knode_ingest::Destinations for OneRefuses {
    fn routing(&self) -> String {
        "both".into()
    }

    fn route(&self, conversation: &knode_ingest::Conversation, _: &Path) -> Vec<String> {
        let to_both = conversation.session_id == "a";
        match to_both {
            true => vec!["refuses".into(), "good".into()],
            false => vec!["good".into()],
        }
    }

    fn with_space(
        &self,
        key: &str,
        write: &mut dyn FnMut(&mut knode_format::Space) -> Result<(), knode_ingest::CaptureError>,
    ) -> Result<(), knode_ingest::CaptureError> {
        match key {
            "good" => write(&mut self.good.lock().unwrap()),
            _ => Err(knode_format::Error::ReadOnly.into()),
        }
    }
}

#[test]
fn a_space_that_refuses_does_not_keep_the_rest_from_theirs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("projects");
    fs::create_dir_all(root.join("app")).unwrap();
    for (file, session) in [("a", "first"), ("b", "second")] {
        let line = serde_json::json!({
            "type": "user", "sessionId": session, "cwd": "/Users/example/app",
            "isSidechain": false, "uuid": session, "timestamp": "2026-01-02T10:00:00.000Z",
            "message": { "role": "user", "content": format!("Talk {session}") },
        });
        let path = root.join(format!("app/{file}.jsonl"));
        fs::write(path, format!("{line}\n")).unwrap();
    }
    let space = knode_format::Space::create(dir.path().join("S.knode"), "S").unwrap();
    let spaces = OneRefuses {
        good: std::sync::Mutex::new(space),
    };
    let mut capture = knode_ingest::Capture::open(dir.path().join("state.json"))
        .unwrap()
        .with_roots([(Agent::ClaudeCode, root)]);
    for _ in 0..2 {
        let report = capture.sync_all_to(&spaces).unwrap();
        assert_eq!(report.failed.len(), 1, "{report:?}");
    }
    let good = spaces.good.into_inner().unwrap();
    assert_eq!(good.recent(10).unwrap().len(), 2);
}

/// Reads Claude Code records given as JSON lines, in two steps when `split` says where.
fn claude_lines(lines: &[serde_json::Value], split: usize) -> knode_ingest::Conversation {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("-Users-example-project");
    fs::create_dir_all(&project).unwrap();
    let path = project.join("aaaaaaaa-1111-4222-8333-444455556666.jsonl");
    let text = |lines: &[serde_json::Value]| -> String {
        lines.iter().map(|line| format!("{line}\n")).collect()
    };
    fs::write(&path, text(&lines[..split])).unwrap();
    let file = discover(Agent::ClaudeCode, dir.path())
        .unwrap()
        .pop()
        .unwrap();
    let mut reader = SessionReader::new(&file);
    reader.poll().unwrap();
    // The state between reads is what capture keeps on disk.
    let state = serde_json::to_string(reader.conversation()).unwrap();
    let mut reader = SessionReader::resume(
        &path,
        serde_json::from_str(&state).unwrap(),
        reader.offset(),
    );
    fs::write(&path, text(lines)).unwrap();
    reader.poll().unwrap();
    reader.conversation().clone()
}

#[test]
fn keeps_what_the_person_says_through_claude_code_tools_and_while_it_works() {
    use serde_json::json;
    let ask = json!({"questions": [{"question": "Which storage?", "header": "Storage", "options": [
        {"label": "SQLite", "description": "One file"}, {"label": "Postgres"}]}]});
    let queued = |origin: &str, mode: &str, prompt: serde_json::Value| {
        json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": prompt,
            "commandMode": mode, "origin": {"kind": origin}}})
    };
    let lines = [
        json!({"type": "user", "message": {"content": "Build it"}}),
        json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "t1", "name": "AskUserQuestion", "input": ask}]}}),
        json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "Your questions have been answered"}]},
            "toolUseResult": {"answers": {"Which storage?": "SQLite"},
                "annotations": {"Which storage?": {"notes": "It has to work offline"}}}}),
        json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "t2", "name": "ExitPlanMode", "input": {"plan": "1. Write the schema"}},
            {"type": "tool_use", "id": "t3", "name": "Bash", "input": {"command": "cargo test"}}]}}),
        queued("human", "prompt", json!("Also add a backup")),
        queued(
            "human",
            "prompt",
            json!([{"type": "text", "text": "Like this one"}, {"type": "image"}]),
        ),
        queued("peer", "prompt", json!("report of another agent")),
        queued(
            "task-notification",
            "task-notification",
            json!("a task ended"),
        ),
        json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content":
                "The user doesn't want to proceed with this tool use. To tell you how to proceed, the user said:\nStart with the tests"},
            {"type": "tool_result", "tool_use_id": "t3", "is_error": true, "content":
                "error: the user said: tool output"}]}}),
    ];
    let whole = claude_lines(&lines, 1);
    // An answer read after a restart finds its question.
    for split in 2..lines.len() {
        assert_eq!(claude_lines(&lines, split), whole, "split at {split}");
    }
    let markdown = to_markdown(&whole);
    assert_eq!(
        markdown,
        "# Build it\n\n## User\n\nBuild it\n\n\
         ## Claude Code\n\n- `AskUserQuestion`\n\nWhich storage?\n\n- SQLite — One file\n- Postgres\n\n\
         ## User\n\n> Which storage?\n\nSQLite\n\nIt has to work offline\n\n\
         ## Claude Code\n\n- `ExitPlanMode` (failed)\n\n1. Write the schema\n\n- `Bash`: `cargo test` (failed)\n\n\
         ## User\n\nAlso add a backup\n\nLike this one\n\n_[image]_\n\nStart with the tests\n",
        "{markdown}"
    );
}

#[test]
fn a_credential_answered_to_claude_code_is_not_kept_and_an_option_is() {
    use serde_json::json;
    let ask = |question: &str, answer: &str, notes: &str| {
        let questions = json!([{"question": question, "options": [
            {"label": "Password", "description": "Username and password"},
            {"label": "KeychainAccess", "description": "Ask macOS"}]}]);
        let lines = [
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1",
                "name": "AskUserQuestion", "input": {"questions": questions}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1",
                "content": "Your questions have been answered"}]},
                "toolUseResult": {"questions": questions, "answers": {question: answer},
                    "annotations": {question: {"notes": notes}}}}),
        ];
        let mut conversation = claude_lines(&lines, 1);
        knode_ingest::redact_conversation(&mut conversation);
        to_markdown(&conversation)
    };
    // Made up for the test, not real credentials.
    let kept = ask(
        "What is the database password?",
        "hunter2hunter2",
        "or horse-battery-9 on staging",
    );
    assert!(
        !kept.contains("hunter2") && !kept.contains("horse"),
        "{kept}"
    );
    assert!(kept.contains("or [redacted] on staging"), "{kept}");
    // What the agent offered is no credential, and its description stays whole.
    let kept = ask("Where do we keep the token?", "KeychainAccess", "");
    assert!(kept.contains("\n\nKeychainAccess\n"), "{kept}");
    assert!(
        kept.contains("- Password — Username and password"),
        "{kept}"
    );
    // Any other question keeps its answer.
    let kept = ask("Which release name?", "winter-2027", "");
    assert!(kept.contains("winter-2027"), "{kept}");
}

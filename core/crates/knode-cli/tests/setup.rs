//! `knode setup`: what there is to set up, and the guides for agents.
#![cfg(unix)]

mod common;

use common::Sandbox;
use serde_json::Value;

fn items(sb: &Sandbox) -> Vec<Value> {
    let out: Value = serde_json::from_str(&sb.ok(&["setup", "--json"])).unwrap();
    out["items"].as_array().unwrap().clone()
}

fn item(sb: &Sandbox, id: &str) -> Value {
    items(sb)
        .into_iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("no item {id}"))
}

#[test]
fn says_what_is_missing_and_who_does_it() {
    let sb = Sandbox::new();
    // With nothing at all, the only thing to do is to make a space, and nothing is made by looking.
    let first = items(&sb);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["state"], "missing");
    assert_eq!(first[0]["guide"], "start");
    assert!(!sb.space("work").exists());

    sb.ok(&["init", "work"]);
    assert_eq!(item(&sb, "space")["state"], "done");
    assert_eq!(item(&sb, "login")["next"], "knode service install");
    assert_eq!(item(&sb, "projects")["state"], "missing");
    let connectors = item(&sb, "connectors");
    assert_eq!(connectors["state"], "optional");
    assert_eq!(connectors["guide"], "connectors");
    // A device and an agent from elsewhere need the person's yes.
    assert_eq!(item(&sb, "devices")["who"], "person");
    assert_eq!(item(&sb, "remote")["who"], "person");

    // A folder of work makes its project, and what is saved there goes to it.
    let site = sb.home().join("site");
    std::fs::create_dir_all(&site).unwrap();
    sb.ok(&[
        "folders",
        "add",
        site.to_str().unwrap(),
        "--kind",
        "project",
    ]);
    let projects = item(&sb, "projects");
    assert_eq!(projects["state"], "done", "{projects}");

    // A note outside every project is said, with how to see it.
    let note = sb.home().join("loose.md");
    std::fs::write(&note, "# Loose\n\nA note.\n").unwrap();
    sb.ok(&["import", note.to_str().unwrap()]);
    let unfiled = item(&sb, "unfiled");
    assert_eq!(unfiled["next"], "knode projects unfiled", "{unfiled}");
    assert_eq!(unfiled["guide"], "tidy");

    let text = sb.ok(&["setup"]);
    assert!(text.contains("Notes in no project"), "{text}");
}

/// A session of Claude Code in the sandbox.
fn claude_session(sb: &Sandbox) -> std::path::PathBuf {
    let dir = sb.path("claude/projects/-w-site");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("5e551011-0000-4000-8000-000000000001.jsonl");
    std::fs::write(
        &file,
        concat!(
            r#"{"type":"user","uuid":"u1","sessionId":"5e551011-0000-4000-8000-000000000001","timestamp":"2026-01-05T10:00:00.000Z","cwd":"/w/site","message":{"role":"user","content":"Which color did we pick?"}}"#,
            "\n",
            r#"{"type":"assistant","uuid":"a1","parentUuid":"u1","sessionId":"5e551011-0000-4000-8000-000000000001","timestamp":"2026-01-05T10:00:05.000Z","cwd":"/w/site","message":{"role":"assistant","content":[{"type":"text","text":"Teal, for the contrast."}]}}"#,
            "\n",
        ),
    )
    .unwrap();
    file
}

#[test]
fn says_when_conversations_are_not_kept_and_what_is_lost() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let look = || {
        let item = item(&sb, "conversations");
        let detail = item["detail"].as_str().unwrap().to_owned();
        (item, detail)
    };

    // A new space waits. Without sessions of Claude Code there is nothing to say about them.
    let (waits, detail) = look();
    assert_eq!(waits["state"], "optional");
    assert!(detail.contains("work is not set up"), "{detail}");
    assert!(!detail.contains("Claude Code"), "{detail}");

    let session = claude_session(&sb);
    sb.ok(&["spaces", "capture", "work", "off"]);
    let (off, detail) = look();
    assert_eq!(off["state"], "optional");
    assert_eq!(off["who"], "person");
    assert_eq!(off["next"], "knode spaces capture \"work\" on");
    assert!(detail.contains("not being kept in work."), "{detail}");
    assert!(detail.contains("after 30 days"), "{detail}");

    let settings = sb.path("claude/settings.json");
    std::fs::write(&settings, r#"{"cleanupPeriodDays": 7}"#).unwrap();
    assert!(look().1.contains("after 7 days"));
    std::fs::write(&settings, "not json").unwrap();
    assert!(look().1.contains("after 30 days"));
    // Looking turns nothing on.
    assert_eq!(look().0["state"], "optional");

    // What it says to run works, from then on, and an earlier one comes in by hand.
    sb.ok(&["spaces", "capture", "work", "on"]);
    let (on, detail) = look();
    assert_eq!(on["state"], "done");
    assert!(
        detail.contains("Kept in work, those started since 20"),
        "{detail}"
    );
    assert!(on.get("next").is_none(), "{on}");
    let out = sb.ok(&["import", session.to_str().unwrap()]);
    assert!(out.contains("1 new"), "{out}");
    assert!(sb.ok(&["search", "teal"]).contains("Which color"));

    // Another space keeps only those of its projects, and the switch of config.toml stops all.
    sb.ok(&["spaces", "capture", "work", "off"]);
    sb.ok(&["init", "team"]);
    sb.ok(&["spaces", "default", "work"]);
    assert!(!look().1.contains("team"));
    let site = sb.home().join("site");
    std::fs::create_dir_all(&site).unwrap();
    let site = site.to_str().unwrap();
    sb.ok(&[
        "--space", "team", "folders", "add", site, "--kind", "project",
    ]);
    let (_, detail) = look();
    assert!(
        detail.contains("Those of the projects of team are."),
        "{detail}"
    );

    let config = sb.knode_home().join("config.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("capture = false\n{text}")).unwrap();
    sb.ok(&["spaces", "capture", "work", "on"]);
    let (stopped, detail) = look();
    assert_eq!(stopped["state"], "optional");
    assert!(detail.contains("not being kept in any space"), "{detail}");
    let next = stopped["next"].as_str().unwrap();
    assert!(next.starts_with("Remove `capture = false` from "), "{next}");
}

#[test]
fn a_connected_source_and_a_space_no_agent_reads_count() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    assert_eq!(item(&sb, "private")["state"], "optional");
    sb.ok(&["init", "diary"]);
    let private = item(&sb, "private");
    assert_eq!(private["state"], "done");
    assert_eq!(private["detail"], "diary");
    #[cfg(target_os = "macos")]
    {
        sb.ok(&["sources", "connect", "voice-memos", "--paused"]);
        let connectors = item(&sb, "connectors");
        assert_eq!(connectors["state"], "attention", "{connectors}");
        assert!(
            connectors["detail"].as_str().unwrap().contains("to work"),
            "{connectors}"
        );
    }
}

#[test]
fn prints_every_guide_and_each_names_commands_that_exist() {
    let sb = Sandbox::new();
    for topic in ["start", "connectors", "devices", "remote", "tidy"] {
        let guide = sb.ok(&["setup", "guide", topic]);
        assert!(guide.starts_with("# "), "{topic}");
        for part in guide.split("knode ").skip(1) {
            let words: Vec<&str> = part.split_whitespace().take(4).collect();
            let command = match words.as_slice() {
                ["--space", _, command, ..] | [command, ..] => command,
                [] => continue,
            };
            let command = command.trim_matches(|c: char| !c.is_ascii_lowercase());
            if command.is_empty()
                || command == "version"
                || !part.starts_with(|c: char| c.is_ascii_lowercase() || c == '-')
            {
                continue;
            }
            let help = sb.cmd().args(["help", command]).output().unwrap();
            assert!(help.status.success(), "{topic}: knode {}", words.join(" "));
        }
    }
    assert!(sb.fails(&["setup", "guide", "other"]).contains("other"));
}

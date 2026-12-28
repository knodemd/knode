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

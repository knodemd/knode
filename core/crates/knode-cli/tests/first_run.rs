//! From nothing to a working space with the commands of the first run, and what `knode folders
//! check` says of the projects in it. No model runs: an agent here is a client of `knode mcp`.

mod common;

use std::fs;

use common::Sandbox;
use common::client::{Client, text};
use serde_json::{Value, json};

fn folders_check(sb: &Sandbox, extra: &[&str]) -> Value {
    let args = [&["folders", "check", "--json"], extra].concat();
    serde_json::from_str(&sb.ok(&args)).unwrap()
}

fn agent<'a>(project: &'a Value, name: &str) -> &'a Value {
    let agents = project["agents"].as_array().unwrap();
    agents
        .iter()
        .find(|a| a["name"] == name)
        .unwrap_or_else(|| panic!("{name} in {project}"))
}

/// The arguments of the step the first problem of `agent` offers.
fn step(agent: &Value) -> Vec<String> {
    serde_json::from_value(agent["check"]["problems"][0]["fix"]["args"].clone()).unwrap()
}

#[test]
fn from_an_empty_home_to_a_working_space() {
    let sb = Sandbox::new();
    // Two agents and some notes are on the machine; Knode never ran.
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    fs::create_dir_all(sb.path("codex")).unwrap();
    let vault = sb.home().join("My notes");
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join("Garden.md"), "Water the figs on Mondays.").unwrap();
    let list = if cfg!(target_os = "macos") {
        sb.home()
            .join("Library/Application Support/obsidian/obsidian.json")
    } else {
        sb.path("config/obsidian/obsidian.json")
    };
    fs::create_dir_all(list.parent().unwrap()).unwrap();
    let vaults = json!({ "vaults": { "a": { "path": vault, "ts": 1 } } });
    fs::write(&list, vaults.to_string()).unwrap();
    let memory = sb.path("claude/projects/-code-site/memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("deploys.md"), "Deploys go out on Tuesdays.").unwrap();
    assert!(!sb.knode_home().exists());

    // The first space, the default one.
    let out = sb.ok(&["init", "Memory"]);
    assert!(out.contains("It is now your default space"), "{out}");
    assert!(out.contains("knode connect --detected"), "{out}");
    assert!(out.contains("knode onboard found"), "{out}");

    // Every agent found, in one step. A preview first, which changes nothing.
    let gemini = sb.home().join(".gemini/settings.json");
    sb.ok(&["connect", "--detected", "--print"]);
    assert!(!gemini.exists());
    // Claude Code is found by its folder in some machines and its command is not here, so the
    // others are connected whatever happens to it.
    let out = sb.run(&["connect", "--detected"]);
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.contains("Gemini CLI"), "{out}");
    let listed: Value = serde_json::from_str(&sb.ok(&["connect", "--list", "--json"])).unwrap();
    for name in ["gemini-cli", "codex"] {
        let agents = listed["agents"].as_array().unwrap();
        let found = agents.iter().find(|a| a["name"] == name).unwrap();
        assert_eq!(found["connected"], true, "{found}");
    }
    let before = fs::read_to_string(&gemini).unwrap();
    let again = sb.run(&["connect", "--detected"]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("Already connected."));
    assert_eq!(fs::read_to_string(&gemini).unwrap(), before);

    // What can be brought in, and bringing it in.
    let found: Value = serde_json::from_str(&sb.ok(&["onboard", "found", "--json"])).unwrap();
    assert_eq!(found[0]["kind"], "obsidian_vault", "{found}");
    assert_eq!(found[0]["name"], "My notes");
    assert_eq!(found[1]["kind"], "claude_code_memory");
    assert_eq!(found[1]["notes"], 1);
    let shown = sb.ok(&["onboard", "found"]);
    assert!(shown.contains("My notes' --vault --preview"), "{shown}");
    sb.ok(&["import", vault.to_str().unwrap(), "--vault"]);
    sb.ok(&["import", "--from", "claude-code-memory"]);

    // An agent saves a decision; another one finds it in a new session, with what was imported.
    let mut session = Client::start(&sb, &["--agent", "gemini-cli"]);
    session.initialize("2025-06-18");
    let saved = session.call(
        "write_node",
        json!({ "title": "Storage decision", "body": "Keep one SQLite file per space." }),
    );
    assert_ne!(saved["isError"], true, "{saved}");
    session.finish();
    let mut session = Client::start(&sb, &["--agent", "codex"]);
    session.initialize("2025-06-18");
    for (words, expected) in [
        ("SQLite", "Storage decision"),
        ("figs", "Garden"),
        ("Tuesdays", "deploys"),
    ] {
        let found = session.call("search", json!({ "query": words }));
        assert!(text(&found).contains(expected), "{words}: {found}");
    }
    session.finish();
}

#[test]
fn connecting_the_detected_agents_goes_on_after_one_fails() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let gemini = sb.home().join(".gemini/settings.json");
    fs::create_dir_all(gemini.parent().unwrap()).unwrap();
    fs::write(&gemini, "not json").unwrap();
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    let err = sb.fails(&["connect", "--detected"]);
    assert!(
        err.contains("not connected: ") && err.contains("gemini"),
        "{err}"
    );
    assert!(sb.home().join(".cursor/mcp.json").exists());
    assert_eq!(fs::read_to_string(&gemini).unwrap(), "not json");
}

#[test]
fn folders_check_shows_the_space_and_the_agents_of_each_project() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    sb.ok(&["init", "personal"]);
    assert_eq!(folders_check(&sb, &[])["projects"], json!([]));
    let site = sb.home().join("code/site");
    let docs = site.join("docs");
    fs::create_dir_all(&docs).unwrap();
    let site = site.to_str().unwrap();
    sb.ok(&["--space", "personal", "folders", "add", site]);

    // Nobody connected yet: where it goes, and no agent.
    let report = folders_check(&sb, &[]);
    assert_eq!(report["any_agent"], false, "{report}");
    let project = &report["projects"][0];
    assert_eq!(project["path"], "~/code/site");
    assert_eq!(project["destinations"][0]["space_name"], "personal");
    assert_eq!(project["overlaps"], json!([]));

    // Connected to work, the default space: adding the folder gave no access to personal.
    sb.ok(&["connect", "gemini"]);
    let before = sb.ok(&["agents", "list"]);
    let report = folders_check(&sb, &[]);
    let gemini = agent(&report["projects"][0], "gemini-cli");
    assert_eq!(gemini["may"][0]["space_name"], "personal", "{gemini}");
    assert_eq!(gemini["may"][0]["level"], "none");
    assert_eq!(gemini["check"]["problems"][0]["code"], "wrong_space");
    let err = sb.fails(&["folders", "check"]);
    assert!(err.contains("does not reach the project's space"), "{err}");
    assert_eq!(sb.ok(&["agents", "list"]), before);

    // The step it offers solves it, once the person takes it.
    let grant = step(gemini);
    assert_eq!(grant[..3], ["agents", "grant", "gemini-cli"]);
    sb.ok(&grant.iter().map(String::as_str).collect::<Vec<_>>());
    let report = folders_check(&sb, &[]);
    let gemini = agent(&report["projects"][0], "gemini-cli");
    assert_eq!(gemini["check"]["ok"], true, "{gemini}");
    assert_eq!(gemini["may"][0]["level"], "write");
    let out = sb.ok(&["folders", "check"]);
    assert!(
        out.contains("Gemini CLI: may read and write \"personal\"."),
        "{out}"
    );
    assert!(out.contains("It does not change the space"), "{out}");

    // Fixed to another space by its settings, the folder does not move it; the step does.
    sb.ok(&["init", "other"]);
    sb.ok(&["--space", "other", "connect", "gemini"]);
    let report = folders_check(&sb, &[]);
    let gemini = agent(&report["projects"][0], "gemini-cli");
    assert_eq!(
        gemini["check"]["problems"][0]["fix"]["kind"], "follow",
        "{gemini}"
    );
    let follow = step(gemini);
    sb.ok(&follow.iter().map(String::as_str).collect::<Vec<_>>());
    sb.ok(&["folders", "check"]);

    // The same folder in two spaces is one project with two destinations, and which one the
    // agent should use is not known. Inside a project, the nearest folder answers.
    sb.ok(&["--space", "work", "folders", "add", site]);
    let report = folders_check(&sb, &[docs.to_str().unwrap()]);
    let projects = report["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["destinations"].as_array().unwrap().len(), 2);
    assert_eq!(projects[0]["overlaps"][0]["kind"], "same");
    let problems = &agent(&projects[0], "gemini-cli")["check"]["problems"];
    assert_eq!(problems[0]["code"], "ambiguous_project", "{problems}");
    assert!(problems[0].get("fix").is_none());
    let elsewhere = folders_check(&sb, &[sb.home().to_str().unwrap()]);
    assert_eq!(elsewhere["projects"], json!([]));
}

#[test]
fn folders_check_says_which_instructions_a_project_has() {
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let site = sb.home().join("site");
    fs::create_dir_all(&site).unwrap();
    let folder = site.to_str().unwrap();
    sb.ok(&["folders", "add", folder]);
    fs::create_dir_all(sb.path("codex")).unwrap();
    sb.ok(&["connect", "codex"]);
    let state = || {
        let report = folders_check(&sb, &[]);
        let all = report["projects"][0]["instructions"].clone();
        assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
        assert_eq!(all[0]["agent"], "codex");
        all[0]["state"].as_str().unwrap().to_string()
    };
    let instructions = |extra: &[&str]| {
        let args = ["instructions", "codex", "--project", folder, "--apply"];
        sb.ok(&[&args[..], extra].concat());
    };
    let file = site.join("AGENTS.md");
    fs::write(&file, "# Rules\n").unwrap();
    assert_eq!(state(), "missing");
    instructions(&[]);
    assert_eq!(state(), "current");
    // An older block, updated in place.
    let old = fs::read_to_string(&file).unwrap().replace("(v1)", "(v0)");
    fs::write(&file, old).unwrap();
    assert_eq!(state(), "outdated");
    instructions(&[]);
    assert_eq!(state(), "current");
    fs::write(site.join("AGENTS.override.md"), "mine").unwrap();
    assert_eq!(state(), "overridden");
    fs::remove_file(site.join("AGENTS.override.md")).unwrap();
    instructions(&["--remove"]);
    assert_eq!(state(), "missing");
    fs::write(&file, "<!-- knode:workflow:start -->\n").unwrap();
    assert_eq!(state(), "broken");
}

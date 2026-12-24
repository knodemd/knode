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

#[test]
fn an_agent_without_a_default_space_can_use_the_one_named() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    sb.ok(&["connect", "gemini"]);
    sb.ok(&["init", "Work"]);
    fs::write(sb.knode_home().join("config.toml"), "").unwrap();
    let work = sb.space("Work");
    let work = work.to_str().unwrap();
    let check = || -> Value {
        let args = ["--space", work, "connect", "gemini", "--check", "--json"];
        serde_json::from_str(&sb.ok(&args)).unwrap()
    };
    let report = check();
    let fix = &report["problems"][0]["fix"];
    assert_eq!(report["problems"][0]["code"], "no_space", "{report}");
    assert_eq!(fix["kind"], "fix", "{report}");
    assert_eq!(fix["grants"], true, "{report}");
    let args: Vec<String> = serde_json::from_value(fix["args"].clone()).unwrap();
    sb.ok(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(check()["ok"], true);
}

/// What `name` may do in each space, as `knode agents list` says it.
fn access_lines(sb: &Sandbox, name: &str) -> String {
    let out = sb.ok(&["agents", "list"]);
    out.lines()
        .skip_while(|l| !l.starts_with(name))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn agents_connected_before_there_is_a_space_get_it_afterwards() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    let out = sb.ok(&["connect", "--detected"]);
    assert!(out.contains("There is no space yet"), "{out}");
    sb.ok(&["init", "Memory"]);
    let space = sb.space("Memory");
    let space = space.to_str().unwrap();
    // One was told that it may see nothing: that stays.
    sb.ok(&["agents", "grant", "cursor", space, "none"]);
    assert!(!access_lines(&sb, "gemini-cli").contains("write"));

    let out = sb.ok(&["connect", "--detected"]);
    assert!(access_lines(&sb, "gemini-cli").contains("write"), "{out}");
    assert!(!access_lines(&sb, "cursor").contains("write"), "{out}");
    assert!(out.contains("It has no access to any space."), "{out}");
    let out = sb.ok(&["connect", "cursor"]);
    assert!(out.contains("which it may not see"), "{out}");
    assert!(!access_lines(&sb, "cursor").contains("write"), "{out}");
    // Nor does it bring back an agent whose key was revoked.
    sb.ok(&["agents", "revoke", "gemini-cli"]);
    let out = sb.ok(&["connect", "--detected"]);
    assert!(out.contains("Its key was revoked."), "{out}");
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");
}

fn taken_away(sb: &Sandbox, arg: &str) -> bool {
    let list: Value = serde_json::from_str(&sb.ok(&["connect", "--list", "--json"])).unwrap();
    let agents = list["agents"].as_array().unwrap();
    let agent = agents.iter().find(|a| a["agent"] == arg).unwrap();
    agent["taken_away"].as_bool().unwrap()
}

#[test]
fn access_taken_away_stays_so_when_the_default_space_changes() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    sb.ok(&["init", "A"]);
    let a = sb.space("A");
    sb.ok(&["connect", "gemini"]);
    assert!(!taken_away(&sb, "gemini"));
    sb.ok(&["agents", "grant", "gemini-cli", a.to_str().unwrap(), "none"]);
    sb.ok(&["init", "B", "--default"]);

    let out = sb.ok(&["connect", "--detected"]);
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");
    assert!(taken_away(&sb, "gemini"));
}

#[test]
fn a_revoked_agent_without_settings_is_not_connected_again() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    sb.ok(&["init", "A"]);
    sb.ok(&["connect", "gemini"]);
    sb.ok(&["agents", "revoke", "gemini-cli"]);
    let settings = sb.home().join(".gemini/settings.json");
    fs::remove_file(&settings).unwrap();

    let out = sb.ok(&["connect", "--detected"]);
    assert!(out.contains("Its key was revoked."), "{out}");
    assert!(!settings.exists());
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");
    assert!(taken_away(&sb, "gemini"));
    // By name, the person asks for it again.
    sb.ok(&["connect", "gemini"]);
    assert!(access_lines(&sb, "gemini-cli").contains("write"));
    assert!(!taken_away(&sb, "gemini"));
}

#[test]
fn a_refusal_in_a_space_that_is_not_here_still_counts() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    let disk = sb.home().join("disk");
    fs::create_dir_all(&disk).unwrap();
    sb.ok(&["init", "A", "--dir", disk.to_str().unwrap()]);
    sb.ok(&["connect", "gemini"]);
    let a = disk.join("A.knode");
    sb.ok(&["agents", "grant", "gemini-cli", a.to_str().unwrap(), "none"]);
    sb.ok(&["service", "stop"]);
    fs::rename(&disk, sb.home().join("away")).unwrap();
    fs::remove_file(sb.home().join(".gemini/settings.json")).unwrap();
    sb.ok(&["init", "B", "--default"]);

    let out = sb.ok(&["connect", "--detected"]);
    assert!(out.contains("cannot be read"), "{out}");
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");
}

#[test]
fn access_taken_away_while_a_disk_is_away_stays_so_when_it_comes_back() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    let disk = sb.home().join("disk");
    fs::create_dir_all(&disk).unwrap();
    let disk = fs::canonicalize(&disk).unwrap();
    sb.ok(&["init", "A", "--dir", disk.to_str().unwrap()]);
    keep_a_note(&sb);
    sb.ok(&["connect", "gemini"]);
    let a = disk.join("A.knode");
    let a = a.to_str().unwrap();
    let away = sb.home().join("away");
    fs::rename(&disk, &away).unwrap();
    sb.ok(&["agents", "grant", "gemini-cli", a, "none"]);
    sb.ok(&["init", "B", "--default"]);
    let out = sb.ok(&["connect", "--detected"]);
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");

    // Back: the grant inside the space no longer counts, for an agent with its own key.
    fs::rename(&away, &disk).unwrap();
    let mcp = ["--space", a, "--agent", "gemini-cli"];
    let refused = asked(&sb, &mcp);
    assert!(!refused.contains("Kept on the disk"), "{refused}");
    // Connecting it by name does not give it back, nor does a disk with another name.
    sb.ok(&["connect", "gemini", "--space", a]);
    let refused = asked(&sb, &mcp);
    assert!(!refused.contains("Kept on the disk"), "{refused}");
    let other = sb.home().join("Disk 1");
    fs::rename(&disk, &other).unwrap();
    let moved = other.join("A.knode");
    let moved = moved.to_str().unwrap();
    let there = ["--space", moved, "--agent", "gemini-cli"];
    let refused = asked(&sb, &there);
    assert!(!refused.contains("Kept on the disk"), "{refused}");
    sb.ok(&["connect", "gemini", "--space", moved]);
    let refused = asked(&sb, &there);
    assert!(!refused.contains("Kept on the disk"), "{refused}");
    fs::rename(&other, &disk).unwrap();
    // Given again, it counts again.
    sb.ok(&["agents", "grant", "gemini-cli", a, "read"]);
    let allowed = asked(&sb, &mcp);
    assert!(allowed.contains("Kept on the disk"), "{allowed}");
}

fn keep_a_note(sb: &Sandbox) {
    let note = sb.home().join("Kept on the disk.md");
    fs::write(&note, "Text").unwrap();
    sb.ok(&["import", note.to_str().unwrap()]);
}

/// What an agent that starts `knode mcp` with `args` is told of the last changes, or why it could
/// not start.
fn asked(sb: &Sandbox, args: &[&str]) -> String {
    let mut all = vec!["mcp"];
    all.extend(args);
    // Without input it ends at once, saying so only when it could start.
    let ended = sb.fails(&all);
    if !ended.contains("connection closed") {
        return ended;
    }
    let mut agent = Client::start(sb, args);
    agent.initialize("2025-06-18");
    let answer = agent.call("recent", json!({}));
    answer.to_string()
}

#[test]
fn an_agent_revoked_while_a_disk_is_away_gets_nothing_back_with_it() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    let disk = sb.home().join("disk");
    fs::create_dir_all(&disk).unwrap();
    let disk = fs::canonicalize(&disk).unwrap();
    sb.ok(&["init", "A", "--dir", disk.to_str().unwrap()]);
    keep_a_note(&sb);
    sb.ok(&["connect", "gemini"]);
    let away = sb.home().join("away");
    fs::rename(&disk, &away).unwrap();
    sb.ok(&["agents", "revoke", "gemini-cli"]);
    sb.ok(&["init", "B", "--default"]);
    sb.ok(&["connect", "gemini"]);
    fs::rename(&away, &disk).unwrap();

    let a = disk.join("A.knode");
    let refused = asked(
        &sb,
        &["--space", a.to_str().unwrap(), "--agent", "gemini-cli"],
    );
    assert!(!refused.contains("Kept on the disk"), "{refused}");
    // What the person is shown says the same.
    let listed = access_lines(&sb, "gemini-cli");
    let lines = listed.lines().filter(|l| l.contains("A.knode"));
    assert!(!lines.into_iter().any(|l| l.contains("write")), "{listed}");
}

/// A copy has the id of its space: that one of them is here does not say which was meant.
#[test]
fn an_agent_revoked_while_a_disk_is_away_gets_nothing_back_through_a_copy() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    sb.ok(&["init", "A"]);
    keep_a_note(&sb);
    sb.ok(&["connect", "gemini"]);
    let disk = fs::canonicalize(sb.space("A")).unwrap();
    let away = disk.with_file_name("Away.knode");
    let copy = disk.with_file_name("Copy.knode");
    let (at, here) = (disk.to_str().unwrap(), copy.to_str().unwrap());
    let copied = std::process::Command::new("cp")
        .args(["-R", at, here])
        .status();
    assert!(copied.unwrap().success());
    sb.ok(&["agents", "grant", "gemini-cli", here, "read"]);
    fs::rename(&disk, &away).unwrap();
    let said = sb.ok(&["agents", "grant", "gemini-cli", at, "none"]);
    assert!(said.contains("somewhere else"), "{said}");
    fs::rename(&away, &disk).unwrap();
    let refused = asked(&sb, &["--space", at, "--agent", "gemini-cli"]);
    assert!(!refused.contains("Kept on the disk"), "{refused}");
}

#[test]
fn an_agent_revoked_while_a_space_cannot_be_opened_gets_nothing_back() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    sb.ok(&["init", "A"]);
    keep_a_note(&sb);
    sb.ok(&["connect", "gemini"]);
    sb.ok(&["init", "B", "--default"]);
    sb.ok(&["service", "stop"]);
    let a = sb.space("A");
    fs::set_permissions(&a, fs::Permissions::from_mode(0o000)).unwrap();
    sb.ok(&["agents", "revoke", "gemini-cli"]);
    fs::set_permissions(&a, fs::Permissions::from_mode(0o755)).unwrap();
    sb.ok(&["connect", "gemini"]);
    let refused = asked(
        &sb,
        &["--space", a.to_str().unwrap(), "--agent", "gemini-cli"],
    );
    assert!(!refused.contains("Kept on the disk"), "{refused}");
}

#[test]
fn one_agent_found_here_is_connected_unless_it_was_revoked() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.home().join(".gemini")).unwrap();
    fs::create_dir_all(sb.home().join(".cursor")).unwrap();
    sb.ok(&["init", "A"]);
    sb.ok(&["connect", "gemini", "--detected"]);
    assert!(access_lines(&sb, "gemini-cli").contains("write"));
    assert!(!sb.home().join(".cursor/mcp.json").exists());

    // The service is stopped, so the list does not know: the command finds out by itself.
    sb.ok(&["agents", "revoke", "gemini-cli"]);
    fs::remove_file(sb.home().join(".gemini/settings.json")).unwrap();
    sb.ok(&["service", "stop"]);
    let out = sb.ok(&["connect", "gemini", "--detected"]);
    assert!(out.contains("Its key was revoked."), "{out}");
    assert!(!access_lines(&sb, "gemini-cli").contains("write"), "{out}");
}

#[test]
fn a_new_space_does_not_replace_a_default_that_is_on_a_disk_away() {
    let sb = Sandbox::new();
    let disk = sb.home().join("disk");
    fs::create_dir_all(&disk).unwrap();
    sb.ok(&["init", "A", "--dir", disk.to_str().unwrap()]);
    let away = sb.home().join("away");
    fs::rename(&disk, &away).unwrap();
    let out = sb.ok(&["init", "B"]);
    assert!(out.contains("Your default space is still"), "{out}");
    fs::rename(&away, &disk).unwrap();
    // One deleted from a folder that is here leaves its place to the next.
    fs::remove_dir_all(disk.join("A.knode")).unwrap();
    let out = sb.ok(&["init", "C"]);
    assert!(out.contains("It is now your default space."), "{out}");
}

#[test]
fn a_step_says_the_access_it_gives_and_the_access_left() {
    let sb = Sandbox::new();
    sb.ok(&["init", "main"]);
    sb.ok(&["init", "work"]);
    let site = sb.home().join("site");
    fs::create_dir_all(&site).unwrap();
    sb.ok(&["--space", "work", "folders", "add", site.to_str().unwrap()]);
    let fix = |code: &str| {
        let report = folders_check(&sb, &[]);
        let gemini = agent(&report["projects"][0], "gemini-cli").clone();
        let problems = gemini["check"]["problems"].as_array().unwrap().clone();
        assert_eq!(problems[0]["code"], code, "{gemini}");
        problems[0]["fix"].clone()
    };

    // Unknown to Knode: connecting comes first, and nothing offers what would fail.
    let settings = sb.home().join(".gemini/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let entry = json!({ "mcpServers": { "knode": { "command": "knode", "args": ["mcp", "--agent", "gemini-cli"] } } });
    fs::write(&settings, entry.to_string()).unwrap();
    let connect = fix("unknown_agent");
    assert_eq!(connect["kind"], "connect");
    assert_eq!(connect["grants"], true);
    let report = folders_check(&sb, &[]);
    let problems = &agent(&report["projects"][0], "gemini-cli")["check"]["problems"];
    assert_eq!(problems[1]["code"], "wrong_space", "{problems}");
    assert!(problems[1].get("fix").is_none(), "{problems}");

    // Fixed to one more space, with access to it only: following the project leaves it without
    // access outside projects, and says so.
    sb.ok(&["init", "other"]);
    sb.ok(&["--space", "other", "connect", "gemini"]);
    let follow = fix("wrong_space");
    assert_eq!(follow["kind"], "follow", "{follow}");
    assert_eq!(follow["grants"], false);
    assert_eq!(follow["access"], "none");

    // Without any, following gives it the default space, and says that instead.
    let other = sb.space("other");
    sb.ok(&[
        "agents",
        "grant",
        "gemini-cli",
        other.to_str().unwrap(),
        "none",
    ]);
    let follow = fix("wrong_space");
    assert_eq!(follow["grants"], true, "{follow}");
    assert_eq!(follow["access"], "write");

    // Not when the person took the default space away from it: doing it keeps that.
    let main = sb.space("main");
    sb.ok(&[
        "agents",
        "grant",
        "gemini-cli",
        main.to_str().unwrap(),
        "none",
    ]);
    let follow = fix("wrong_space");
    assert_eq!(follow["grants"], false, "{follow}");
    let args: Vec<String> = serde_json::from_value(follow["args"].clone()).unwrap();
    sb.ok(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(!access_lines(&sb, "gemini-cli").contains("write"));
}

#[cfg(unix)]
#[test]
fn a_claude_file_that_links_to_the_agents_file_is_that_file() {
    use std::os::unix::fs::symlink;
    let sb = Sandbox::new();
    sb.ok(&["init", "work"]);
    let site = sb.home().join("site");
    fs::create_dir_all(&site).unwrap();
    let folder = site.to_str().unwrap();
    sb.ok(&["folders", "add", folder]);
    let entry = json!({ "mcpServers": { "knode": { "command": "knode", "args": ["mcp", "--agent", "claude-code"] } } });
    fs::write(site.join(".mcp.json"), entry.to_string()).unwrap();
    let state = || {
        let report = folders_check(&sb, &[]);
        let one = report["projects"][0]["instructions"][0].clone();
        assert_eq!(one["agent"], "claude-code", "{report}");
        (
            one["state"].as_str().unwrap().to_string(),
            one["file"].as_str().unwrap().to_string(),
        )
    };
    let args = [
        "instructions",
        "claude-code",
        "--project",
        folder,
        "--apply",
    ];
    fs::write(site.join("AGENTS.md"), "# Rules\n").unwrap();
    symlink("AGENTS.md", site.join("CLAUDE.md")).unwrap();
    let (is, file) = state();
    assert_eq!(is, "missing");
    assert!(file.ends_with("/site/AGENTS.md"), "{file}");
    sb.ok(&args);
    assert_eq!(state().0, "current");
    assert!(site.join("CLAUDE.md").is_symlink());
    assert!(
        fs::read_to_string(site.join("AGENTS.md"))
            .unwrap()
            .starts_with("# Rules\n")
    );

    // A link out of the project is not followed, and is not called damaged.
    let outside = sb.home().join("mine.md");
    fs::write(&outside, "mine").unwrap();
    fs::remove_file(site.join("CLAUDE.md")).unwrap();
    symlink(&outside, site.join("CLAUDE.md")).unwrap();
    assert_eq!(state().0, "unreadable");
    let err = sb.fails(&args);
    assert!(err.contains("outside the project"), "{err}");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "mine");
}

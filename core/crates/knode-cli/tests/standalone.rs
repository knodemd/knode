//! `knode mcp --standalone`: a memory with nothing but the MCP server, and what it never does to
//! a Knode that is already here.

mod common;

use std::fs;
use std::path::Path;
use std::thread;

use common::Sandbox;
use common::client::{Client, text};
use serde_json::{Value, json};

/// A session of the client that calls itself `name`.
fn agent(sb: &Sandbox, name: &str) -> Client {
    let mut client = Client::start(sb, &["--standalone"]);
    client.initialize_as("2025-06-18", name);
    client
}

fn write(client: &mut Client, title: &str) -> Value {
    client.call("write_node", json!({ "title": title, "body": "plums" }))
}

/// Saves a note and expects it to work.
fn saves(client: &mut Client, title: &str) {
    let result = write(client, title);
    assert_ne!(result["isError"], true, "{result}");
}

/// Expects the agent to reach nothing, and returns what it is told.
fn stays_out(client: &mut Client) -> String {
    let result = write(client, "Should not be here");
    assert_eq!(result["isError"], true, "{result}");
    let found = client.call("search", json!({ "query": "plums" }));
    assert_eq!(found["isError"], true, "{found}");
    text(&result).to_owned()
}

fn spaces(sb: &Sandbox) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(sb.home().join("Knode"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".knode"))
        .collect();
    names.sort();
    names
}

fn config(sb: &Sandbox) -> String {
    fs::read_to_string(sb.knode_home().join("config.toml")).unwrap_or_default()
}

fn agents_file(sb: &Sandbox) -> String {
    fs::read_to_string(sb.knode_home().join("agents.json")).unwrap_or_default()
}

#[test]
fn the_first_call_makes_the_memory_and_connecting_alone_makes_nothing() {
    let sb = Sandbox::new();
    let mut one = Client::start(&sb, &["--standalone"]);
    let init = one.initialize_as("2025-06-18", "claude-code");
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("needs no setting up"), "{init}");
    assert!(!instructions.contains("setup_guide"), "{init}");
    assert!(!instructions.contains("Get started"), "{init}");
    one.request("tools/list", json!({}));
    assert_eq!(spaces(&sb), [""; 0]);
    assert!(!sb.knode_home().join("config.toml").exists());
    // Nor does a tool that does not exist.
    one.request("tools/call", json!({ "name": "nope", "arguments": {} }));
    assert_eq!(spaces(&sb), [""; 0]);

    saves(&mut one, "First idea");
    assert_eq!(spaces(&sb), ["Memory.knode"]);
    // The search model is not downloaded, and conversations are not captured.
    assert!(
        config(&sb).contains("embeddings = \"off\""),
        "{}",
        config(&sb)
    );
    assert!(!sb.knode_home().join("models").exists());
    let listed: Value = serde_json::from_str(&sb.ok(&["spaces", "--json"])).unwrap();
    assert!(listed.to_string().contains("\"capture\":false"), "{listed}");
    one.finish();

    // It is an ordinary space, and the note is by the agent.
    assert!(sb.ok(&["search", "plums"]).contains("by claude-code"));
    let mut again = agent(&sb, "claude-code");
    let found = again.call("search", json!({ "query": "plums" }));
    assert!(text(&found).contains("First idea"), "{found}");
    again.finish();
    assert_eq!(agents_file(&sb).matches("\"fingerprint\"").count(), 1);
}

#[test]
fn the_memory_is_an_ordinary_space_for_everything_else() {
    let sb = Sandbox::new();
    let mut one = agent(&sb, "t3-code");
    saves(&mut one, "First idea");
    let listed: Value = serde_json::from_str(&sb.ok(&["spaces", "--json"])).unwrap();
    let memory = &listed[0];
    assert_eq!(memory["name"], "Memory", "{listed}");
    assert_eq!(memory["default"], true, "{listed}");
    assert!(sb.ok(&["search", "plums"]).contains("by t3-code"));

    // An agent connected by name uses it with plain `knode mcp`, as in any other space.
    sb.ok(&["connect", "gemini"]);
    let mut two = Client::start(&sb, &["--agent", "gemini-cli"]);
    two.initialize_as("2025-06-18", "gemini-cli-mcp-client");
    let found = two.call("search", json!({ "query": "plums" }));
    assert!(text(&found).contains("First idea"), "{found}");
    saves(&mut two, "Second idea");
    two.finish();
    // The same agent in both ways is one agent with one key.
    let mut both = agent(&sb, "gemini-cli-mcp-client");
    saves(&mut both, "Third idea");
    both.finish();
    assert_eq!(agents_file(&sb).matches("\"fingerprint\"").count(), 2);
    one.finish();
}

#[test]
fn no_client_is_sent_to_the_app_and_any_name_gets_a_key() {
    let sb = Sandbox::new();
    // T3 Code may start servers through a relay that gives its own name, not the agent's.
    for client in ["t3-code", "claude-ai", ""] {
        // Before there is a memory, once there is one, and once the agent has its access.
        for _ in 0..2 {
            let mut one = Client::start(&sb, &["--standalone"]);
            let init = one.initialize_as("2025-06-18", client);
            let instructions = init["result"]["instructions"].as_str().unwrap();
            for other in ["Get started", "Knode app and", "setup_guide"] {
                assert!(!instructions.contains(other), "{client:?}: {init}");
            }
            saves(&mut one, "An idea");
            one.finish();
        }
    }
    let agents = agents_file(&sb);
    for name in ["t3-code", "claude-desktop", "mcp-client"] {
        assert!(
            agents.contains(&format!("\"name\": \"{name}\"")),
            "{agents}"
        );
    }
    assert_eq!(agents.matches("\"fingerprint\"").count(), 3);
}

#[test]
fn a_second_agent_joins_the_same_memory_with_its_own_key() {
    let sb = Sandbox::new();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "First idea");
    let mut two = agent(&sb, "Some New Agent");
    let found = two.call("search", json!({ "query": "plums" }));
    assert!(text(&found).contains("First idea"), "{found}");
    saves(&mut two, "Second idea");
    one.finish();
    two.finish();
    assert_eq!(spaces(&sb), ["Memory.knode"]);
    let agents = sb.ok(&["agents", "list"]);
    assert!(agents.contains("some-new-agent"), "{agents}");
    assert_eq!(agents_file(&sb).matches("\"fingerprint\"").count(), 2);
}

#[test]
fn agents_that_start_at_once_make_one_memory() {
    let sb = Sandbox::new();
    let mut clients: Vec<Client> = (0..4).map(|i| agent(&sb, &format!("agent-{i}"))).collect();
    // Two sessions of the same agent, too.
    clients.push(agent(&sb, "agent-0"));
    thread::scope(|scope| {
        for (i, client) in clients.iter_mut().enumerate() {
            scope.spawn(move || saves(client, &format!("Idea {i}")));
        }
    });
    for mut client in clients {
        let found = client.call("search", json!({ "query": "plums", "limit": 20 }));
        for i in 0..5 {
            assert!(text(&found).contains(&format!("Idea {i}")), "{found}");
        }
        client.finish();
    }
    assert_eq!(spaces(&sb), ["Memory.knode"]);
}

#[test]
fn nothing_is_given_on_a_machine_with_spaces_of_its_own() {
    let sb = Sandbox::new();
    sb.ok(&["init", "Memory"]);
    let before = (config(&sb), agents_file(&sb));
    let mut known = agent(&sb, "gemini-cli-mcp-client");
    let message = stays_out(&mut known);
    assert!(message.contains("`knode connect gemini`"), "{message}");
    let mut unknown = agent(&sb, "whoever");
    stays_out(&mut unknown);
    assert_eq!((config(&sb), agents_file(&sb)), before);
    assert_eq!(spaces(&sb), ["Memory.knode"]);

    // What it says works, without a new session.
    sb.ok(&["connect", "gemini"]);
    saves(&mut known, "Now it may");
    stays_out(&mut unknown);
    known.finish();
    unknown.finish();
}

#[test]
fn a_space_that_knode_was_not_told_about_is_the_persons_too() {
    let sb = Sandbox::new();
    sb.ok(&["init", "Diary"]);
    sb.ok(&["service", "stop"]);
    // Settings lost, such as on a new computer that brought only the notes.
    fs::remove_dir_all(sb.knode_home()).unwrap();
    let mut one = agent(&sb, "claude-code");
    stays_out(&mut one);
    one.finish();
    assert_eq!(spaces(&sb), ["Diary.knode"]);
}

#[test]
fn without_the_flag_nothing_is_made() {
    let sb = Sandbox::new();
    let mut one = Client::start(&sb, &["--agent", "claude-code"]);
    one.initialize_as("2025-06-18", "claude-code");
    assert!(stays_out(&mut one).contains("knode init"));
    one.finish();
    assert_eq!(spaces(&sb), [""; 0]);

    // Nor does it join a memory that is there.
    let mut two = agent(&sb, "codex");
    saves(&mut two, "An idea");
    two.finish();
    let mut one = Client::start(&sb, &["--agent", "claude-code"]);
    one.initialize_as("2025-06-18", "claude-code");
    assert!(stays_out(&mut one).contains("There is no key"));
    one.finish();
}

#[test]
fn an_agent_put_out_stays_out_whatever_it_calls_itself() {
    for how in [
        &["agents", "revoke", "claude-code"][..],
        &["agents", "grant", "claude-code", "Memory", "none"],
    ] {
        let sb = Sandbox::new();
        let mut one = agent(&sb, "claude-code");
        let mut two = agent(&sb, "codex");
        saves(&mut one, "First idea");
        saves(&mut two, "Second idea");
        sb.ok(how);
        assert_eq!(write(&mut one, "Third idea")["isError"], true, "{how:?}");
        one.finish();

        let mut one = agent(&sb, "claude-code");
        let message = stays_out(&mut one);
        assert!(message.contains("agents grant claude-code"), "{message}");
        let mut renamed = agent(&sb, "not-claude-code");
        let message = stays_out(&mut renamed);
        assert!(
            message.contains("agents grant not-claude-code"),
            "{message}"
        );
        // The others go on.
        saves(&mut two, "Third idea");

        // The person lets both in with what the message says, and nothing else is needed.
        let memory = sb.space("Memory");
        for (name, client) in [("claude-code", &mut one), ("not-claude-code", &mut renamed)] {
            sb.ok(&["agents", "grant", name, memory.to_str().unwrap(), "write"]);
            saves(client, "Back again");
        }
        for client in [one, two, renamed] {
            client.finish();
        }
    }
}

#[test]
fn an_agent_that_may_only_read_does_not_write_under_another_name() {
    let sb = Sandbox::new();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "First idea");
    one.finish();
    sb.ok(&["agents", "grant", "claude-code", "Memory", "read"]);
    let mut one = agent(&sb, "claude-code");
    assert_ne!(
        one.call("search", json!({ "query": "plums" }))["isError"],
        true
    );
    assert_eq!(write(&mut one, "Second idea")["isError"], true);
    one.finish();
    // A lost key is made again, with the level it had.
    fs::remove_file(sb.knode_home().join("agent-keys/claude-code.key")).unwrap();
    let mut one = agent(&sb, "claude-code");
    assert_ne!(
        one.call("search", json!({ "query": "plums" }))["isError"],
        true
    );
    assert_eq!(write(&mut one, "Second idea")["isError"], true);
    one.finish();
    let mut other = agent(&sb, "other");
    stays_out(&mut other);
    other.finish();
}

#[test]
fn nobody_joins_by_themselves_once_there_is_another_space() {
    let sb = Sandbox::new();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "First idea");
    sb.ok(&["init", "Work", "--default"]);
    let mut two = agent(&sb, "codex");
    stays_out(&mut two);
    two.finish();
    // The one that was in goes on in the memory, also in a new session, and sees no other.
    saves(&mut one, "Second idea");
    one.finish();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "Third idea");
    one.finish();
    let work = sb.space("Work");
    let work = work.to_str().unwrap();
    assert!(
        !sb.ok(&["--space", work, "search", "plums"])
            .contains("idea")
    );
    // Nor is a lost key made again for an agent with access to a space of the person.
    sb.ok(&["agents", "grant", "claude-code", work, "write"]);
    fs::remove_file(sb.knode_home().join("agent-keys/claude-code.key")).unwrap();
    let mut one = agent(&sb, "claude-code");
    stays_out(&mut one);
    one.finish();
}

#[test]
fn a_memory_that_was_deleted_is_not_made_again_and_another_in_its_place_is_not_it() {
    let sb = Sandbox::new();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "First idea");
    one.finish();
    sb.ok(&["service", "stop"]);
    fs::remove_dir_all(sb.space("Memory")).unwrap();
    for name in ["claude-code", "codex"] {
        let mut client = agent(&sb, name);
        let message = stays_out(&mut client);
        assert!(message.contains("not there now"), "{message}");
        client.finish();
    }
    assert_eq!(spaces(&sb), [""; 0]);

    sb.ok(&["init", "Memory", "--default"]);
    for name in ["claude-code", "codex"] {
        let mut client = agent(&sb, name);
        stays_out(&mut client);
        client.finish();
    }
}

#[test]
fn a_space_given_by_name_or_path_is_never_joined() {
    let sb = Sandbox::new();
    let missing = sb.path("Elsewhere.knode");
    let mut one = Client::start(&sb, &["--standalone", "--space", missing.to_str().unwrap()]);
    one.initialize_as("2025-06-18", "claude-code");
    stays_out(&mut one);
    one.finish();
    assert!(spaces(&sb).is_empty() && !Path::new(&missing).exists());
}

#[test]
fn the_choice_of_search_by_meaning_is_kept() {
    let sb = Sandbox::new();
    fs::create_dir_all(sb.knode_home()).unwrap();
    fs::write(sb.knode_home().join("config.toml"), "embeddings = \"on\"\n").unwrap();
    let mut one = agent(&sb, "claude-code");
    saves(&mut one, "First idea");
    one.finish();
    assert!(
        config(&sb).contains("embeddings = \"on\""),
        "{}",
        config(&sb)
    );
}

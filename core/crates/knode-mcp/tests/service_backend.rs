//! The MCP tools over Knode Service: a real service on a temporary Knode home.

#![cfg(unix)]

use std::path::PathBuf;

use knode_format::NewNode;
use knode_mcp::{Backend, BackendError, ServiceBackend, tools};
use knode_service::{Client, Config, start};
use serde_json::{Map, Value, json};

fn args(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn run(backend: &ServiceBackend, name: &str, value: Value) -> tools::ToolOutput {
    tools::call(backend, "claude-code", name, args(value)).expect("a known tool")
}

fn backend_for(socket: PathBuf, space: PathBuf) -> ServiceBackend {
    ServiceBackend::new(space, move || Client::connect(&socket)).unwrap()
}

#[test]
fn the_tools_write_and_read_through_the_service() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let service = start(Config::new(&home)).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Work.knode");
    Client::connect(&socket)
        .unwrap()
        .create_space(&space, "Work")
        .unwrap();

    let watcher = Client::connect(&socket).unwrap();
    let changes = watcher.subscribe(None).unwrap();

    let backend = backend_for(socket.clone(), space.clone());
    let out = run(
        &backend,
        "write_node",
        json!({"title": "Plan", "body": "Ship v0.1, see [[Roadmap]]."}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.structured.as_ref().unwrap()["result"], "created");
    // Every client of the service hears about it.
    assert!(
        changes
            .recv_timeout(std::time::Duration::from_secs(5))
            .is_some()
    );

    // Writing the same title again updates the node found through node.find_by_title.
    let out = run(
        &backend,
        "write_node",
        json!({"title": "plan", "body": "More.", "append": true}),
    );
    assert_eq!(out.structured.as_ref().unwrap()["result"], "updated");
    run(&backend, "write_node", json!({"title": "Roadmap"}));
    let out = run(
        &backend,
        "link_nodes",
        json!({"from": "Roadmap", "to": "Plan"}),
    );
    assert!(!out.is_error, "{}", out.text);

    let out = run(&backend, "read_node", json!({"title": "Plan"}));
    assert!(out.text.contains("Ship v0.1"), "{}", out.text);
    assert!(out.text.contains("More."), "{}", out.text);
    let out = run(&backend, "search", json!({"query": "ship"}));
    assert!(out.text.contains("Plan"), "{}", out.text);
    let out = run(&backend, "recent", json!({}));
    assert!(out.text.contains("Roadmap"), "{}", out.text);

    // The writes carry the agent's name.
    let found = backend.find_by_title("Plan").unwrap();
    let node = backend.get_node(&found[0].id).unwrap().unwrap();
    assert_eq!(node.updated_by.actor, "claude-code");

    // Errors say what is wrong.
    let out = run(
        &backend,
        "read_node",
        json!({"id": "01K83N6V4W5D2XQJ0Y7RZ9T1AB"}),
    );
    assert!(out.is_error);

    // After the service restarts, the next call connects again.
    drop((changes, watcher));
    service.stop().unwrap();
    assert!(matches!(
        backend.recent(5),
        Err(BackendError::Unavailable(_))
    ));
    let service = start(Config::new(&home)).unwrap();
    assert_eq!(backend.recent(5).unwrap().len(), 2);
    service.stop().unwrap();
}

#[test]
fn the_service_says_whether_a_space_is_set_up() {
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Fresh.knode");
    let client = Client::connect(&socket).unwrap();
    client.create_space(&space, "Fresh").unwrap();

    let backend = backend_for(socket.clone(), space.clone());
    assert!(!backend.is_set_up().unwrap());
    // What an agent writes is not the person's notes.
    for title in ["One", "Two", "Three"] {
        run(&backend, "write_node", json!({"title": title}));
    }
    assert!(!backend.is_set_up().unwrap());

    // Someone who starts empty answered already: no new session asks again.
    let empty = dir.path().join("Empty.knode");
    client.create_space(&empty, "Empty").unwrap();
    client
        .set_setting(
            &empty,
            knode_format::setting_keys::CAPTURE_ENABLED,
            Some("off"),
            &knode_format::Provenance::person("Ada"),
        )
        .unwrap();
    let answered = backend_for(socket.clone(), empty);
    assert!(answered.is_set_up().unwrap());

    let mut project = knode_format::NewNode::note("Web", "");
    project.kind = knode_format::kinds::PROJECT.into();
    client
        .create_node(&space, project, &knode_format::Provenance::person("Ada"))
        .unwrap();
    assert!(backend.is_set_up().unwrap());
}

#[test]
fn a_missing_space_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let backend = backend_for(
        service.socket_path().to_path_buf(),
        dir.path().join("Missing.knode"),
    );
    match backend.recent(5) {
        Err(BackendError::Unavailable(message)) => {
            assert!(message.contains("Missing.knode"), "{message}")
        }
        other => panic!("{other:?}"),
    }
    assert!(
        ServiceBackend::new("/x.knode", || Client::connect("/nonexistent/service.sock")).is_err()
    );
}

#[test]
fn history_and_undo_go_through_the_service() {
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Work.knode");
    Client::connect(&socket)
        .unwrap()
        .create_space(&space, "Work")
        .unwrap();
    let backend = backend_for(socket, space);

    run(
        &backend,
        "write_node",
        json!({"title": "Plan", "body": "One."}),
    );
    run(
        &backend,
        "write_node",
        json!({"title": "Plan", "body": "Two."}),
    );
    let out = run(&backend, "history", json!({"node": "Plan"}));
    assert!(!out.is_error, "{}", out.text);
    let update = out.structured.unwrap()["changes"][0]["id"]
        .as_i64()
        .unwrap();
    let out = run(&backend, "undo", json!({"change": update}));
    assert!(!out.is_error, "{}", out.text);
    let plan = backend.find_by_title("Plan").unwrap()[0].id;
    assert_eq!(backend.get_node(&plan).unwrap().unwrap().body, "One.");

    // Errors of the service reach the agent as tool errors that say what to do.
    let out = run(&backend, "undo", json!({"change": update}));
    assert!(out.is_error);
    assert!(out.text.contains("already undone"), "{}", out.text);
    assert_eq!(backend.history(&plan).unwrap().len(), 3);
    service.stop().unwrap();
}

/// Agents search by words and meaning through the service, which indexes in the background.
#[test]
fn search_modes_through_the_service() {
    use std::time::{Duration, Instant};

    use knode_service::IndexOptions;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let model = home.join("models/multilingual-e5-small");
    std::fs::create_dir_all(&model).unwrap();
    knode_embed::test_support::write_tiny_model(&model);
    let options = IndexOptions {
        pause_on_battery: false,
        debounce: Duration::from_millis(20),
        download: false,
    };
    let service = start(Config::new(&home).with_index(options)).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Work.knode");
    let client = Client::connect(&socket).unwrap();
    client.create_space(&space, "Work").unwrap();
    let backend = backend_for(socket.clone(), space.clone());
    for (title, body) in [("Cat", "the cat sat"), ("Dog", "a dog ran far away")] {
        let out = run(
            &backend,
            "write_node",
            json!({"title": title, "body": body}),
        );
        assert!(!out.is_error, "{}", out.text);
    }

    let space = std::fs::canonicalize(&space).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = client.index_status().unwrap();
        if status
            .spaces
            .iter()
            .any(|s| s.space == space && s.nodes == 2 && s.waiting == 0 && !s.indexing)
        {
            break;
        }
        assert!(Instant::now() < deadline, "not indexed: {status:#?}");
        std::thread::sleep(Duration::from_millis(20));
    }

    let out = run(&backend, "search", json!({"query": "cat"}));
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("(by words and meaning)"), "{}", out.text);
    let found = out.structured.unwrap();
    assert_eq!(found["mode"], "hybrid");
    assert!(found.get("note").is_none(), "{found}");
    assert_eq!(found["hits"].as_array().unwrap().len(), 2);
    assert_eq!(found["hits"][0]["node"]["title"], "Cat");

    let out = run(
        &backend,
        "search",
        json!({"query": "far", "mode": "meaning"}),
    );
    let found = out.structured.unwrap();
    assert_eq!(found["mode"], "meaning");
    assert!(found["hits"][0]["word_rank"].is_null());

    let out = run(&backend, "search", json!({"query": "cat", "mode": "words"}));
    let found = out.structured.unwrap();
    assert_eq!(found["mode"], "words");
    assert_eq!(found["hits"].as_array().unwrap().len(), 1);
    drop(backend);
    service.stop().unwrap();
}

fn space_with_service() -> (
    tempfile::TempDir,
    knode_service::ServiceHandle,
    PathBuf,
    PathBuf,
) {
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Work.knode");
    Client::connect(&socket)
        .unwrap()
        .create_space(&space, "Work")
        .unwrap();
    (dir, service, socket, space)
}

#[test]
fn a_rewrite_from_an_old_version_merges_with_what_the_person_typed() {
    let (_dir, _service, socket, space) = space_with_service();
    let backend = backend_for(socket.clone(), space.clone());
    let person = Client::connect(&socket).unwrap();
    let ada = knode_format::Provenance::person("Ada");
    let out = run(
        &backend,
        "write_node",
        json!({"title": "Plan", "body": "Ship v0.3."}),
    );
    let id = out.structured.unwrap()["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let node_id = knode_format::NodeId::parse(&id).unwrap();

    let read = run(&backend, "read_node", json!({"id": id}));
    let version = read.structured.unwrap()["version"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(read.text.contains("- version: `"), "{}", read.text);

    // The person types while the agent works on its rewrite.
    let open = person.open_doc(&space, &node_id).unwrap();
    let typed = knode_service::DocSplice {
        at: 0,
        delete: 0,
        insert: "Soon: ".into(),
    };
    person
        .edit_doc(&space, &node_id, Some(&open.version), &[typed], &ada)
        .unwrap();

    let out = run(
        &backend,
        "write_node",
        json!({"id": id, "body": "Ship v0.3 on Friday.", "version": version}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("merged"), "{}", out.text);
    assert_eq!(out.structured.unwrap()["merged"], true);
    let body = |b: &ServiceBackend| b.get_node(&node_id).unwrap().unwrap().body;
    assert_eq!(body(&backend), "Soon: Ship v0.3 on Friday.");

    // Without a version, the one the agent read last is used.
    let read = run(&backend, "read_node", json!({"id": id}));
    assert!(!read.is_error);
    let open = person.open_doc(&space, &node_id).unwrap();
    let typed = knode_service::DocSplice {
        at: 0,
        delete: 0,
        insert: "Now. ".into(),
    };
    person
        .edit_doc(&space, &node_id, Some(&open.version), &[typed], &ada)
        .unwrap();
    let out = run(
        &backend,
        "write_node",
        json!({"id": id, "body": "Soon: Ship v0.3 on Friday. Then rest."}),
    );
    assert_eq!(out.structured.unwrap()["merged"], true);
    assert_eq!(body(&backend), "Now. Soon: Ship v0.3 on Friday. Then rest.");

    // Appending adds to the end of the text as it is now.
    let out = run(
        &backend,
        "write_node",
        json!({"id": id, "body": "Notes.", "append": true}),
    );
    assert_eq!(out.structured.unwrap()["merged"], false);
    assert_eq!(
        body(&backend),
        "Now. Soon: Ship v0.3 on Friday. Then rest.\n\nNotes."
    );
}

#[test]
fn two_agents_rewriting_and_a_person_typing_lose_nothing() {
    let (_dir, _service, socket, space) = space_with_service();
    let setup = backend_for(socket.clone(), space.clone());
    let out = run(
        &setup,
        "write_node",
        json!({"title": "Log", "body": "# Log"}),
    );
    let id = out.structured.unwrap()["node"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let node_id = knode_format::NodeId::parse(&id).unwrap();
    let rounds = 10;

    let agents: Vec<_> = ["claude-code", "codex"]
        .into_iter()
        .map(|name| {
            let backend = backend_for(socket.clone(), space.clone());
            let id = id.clone();
            std::thread::spawn(move || {
                for i in 0..rounds {
                    let read =
                        tools::call(&backend, name, "read_node", args(json!({"id": id}))).unwrap();
                    let text = read.structured.unwrap()["node"]["body"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    let out = tools::call(
                        &backend,
                        name,
                        "write_node",
                        args(json!({"id": id, "body": format!("{text}\n- {name} {i}")})),
                    )
                    .unwrap();
                    assert!(!out.is_error, "{}", out.text);
                }
            })
        })
        .collect();
    let person = Client::connect(&socket).unwrap();
    let ada = knode_format::Provenance::person("Ada");
    let mut base = person.open_doc(&space, &node_id).unwrap().version;
    for i in 0..rounds {
        let typed = knode_service::DocSplice {
            at: 0,
            delete: 0,
            insert: format!("p{i} "),
        };
        let edited = person
            .edit_doc(&space, &node_id, Some(&base), &[typed], &ada)
            .unwrap();
        base = edited.seen;
    }
    for agent in agents {
        agent.join().unwrap();
    }
    let body = setup.get_node(&node_id).unwrap().unwrap().body;
    for i in 0..rounds {
        assert!(body.contains(&format!("p{i} ")), "{body}");
        assert!(body.contains(&format!("- claude-code {i}")), "{body}");
        assert!(body.contains(&format!("- codex {i}")), "{body}");
    }
}

#[test]
fn canvases_kinds_and_attachments_go_through_the_service_as_the_agent() {
    use knode_format::{GrantLevel, LinkKindSpec, NewNode, Provenance};
    use knode_service::FolderInput;
    use knode_service::keys::{fingerprint, generate_key};

    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = std::fs::canonicalize(dir.path())
        .unwrap()
        .join("Work.knode");
    let person = Client::connect(&socket).unwrap();
    let me = Provenance::person("Ada");
    person.create_space(&space, "Work").unwrap();
    let notes = std::fs::canonicalize(dir.path()).unwrap().join("notes");
    std::fs::create_dir(&notes).unwrap();
    std::fs::write(notes.join("sketch.svg"), "<svg/>").unwrap();
    person
        .set_folder(
            &space,
            &FolderInput {
                id: None,
                kind: "notes".into(),
                path: notes.to_string_lossy().into_owned(),
                capture: true,
                rules: json!({}),
            },
            &me,
        )
        .unwrap();
    person
        .set_link_kind(
            &space,
            &LinkKindSpec::symmetric("sibling-of", "sibling of"),
            &me,
        )
        .unwrap();
    let canvas = person.create_canvas(&space, "Launch", "", &me).unwrap();
    let plan = person
        .create_node(&space, NewNode::note("Plan", ""), &me)
        .unwrap();
    person
        .set_positions(
            &space,
            &canvas.id,
            &[knode_service::PositionInput::at(plan.id, 0.0, 0.0)],
            &me,
        )
        .unwrap();

    let key = generate_key().unwrap();
    person
        .add_agent("claude-code", "claude-code", &fingerprint(&key), &me)
        .unwrap();
    person
        .set_grant("claude-code", &space, GrantLevel::Write, &me)
        .unwrap();
    let agent = {
        let socket = socket.clone();
        ServiceBackend::new(space.clone(), move || {
            Client::connect_as_agent(&socket, &key)
        })
        .unwrap()
    };

    let out = run(&agent, "link_kinds", json!({}));
    assert!(
        out.text.contains("`sibling-of`: sibling of (both ways)"),
        "{}",
        out.text
    );
    let out = run(&agent, "read_canvas", json!({ "canvas": "Launch" }));
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("[[Plan]] (note"), "{}", out.text);

    let path = notes.join("sketch.svg");
    let out = run(
        &agent,
        "attach_file",
        json!({ "node": "Plan", "path": path.to_string_lossy() }),
    );
    assert!(!out.is_error, "{}", out.text);
    let attachment = &out.structured.unwrap()["attachment"];
    assert_eq!(attachment["created_by"]["actor"], "claude-code");
    let out = run(
        &agent,
        "read_attachment",
        json!({ "node": "Plan", "name": "sketch.svg" }),
    );
    assert_eq!(out.structured.unwrap()["text"], "<svg/>");
    // The agent never names a file to the service: attaching by path is for people.
    let refused = agent.attach_file(&plan.id, &path, &me);
    assert!(
        matches!(refused, Err(BackendError::Invalid(_))),
        "{refused:?}"
    );
    service.stop().unwrap();
}

#[test]
fn excerpts_follow_agent_read_grants_and_reject_revoked_access() {
    use knode_format::{GrantLevel, NewNode, Provenance};
    use knode_service::keys::{fingerprint, generate_key};
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let path = dir.path().join("Work.knode");
    let owner = Client::connect(&socket).unwrap();
    owner.create_space(&path, "Work").unwrap();
    let me = Provenance::person("Tester");
    let note = owner
        .create_node(&path, NewNode::note("Plan", "Local memory"), &me)
        .unwrap();
    let key = generate_key().unwrap();
    owner
        .add_agent("claude-code", "claude-code", &fingerprint(&key), &me)
        .unwrap();
    owner
        .set_grant("claude-code", &path, GrantLevel::Read, &me)
        .unwrap();
    let agent = ServiceBackend::new(path.clone(), move || {
        Client::connect_as_agent(&socket, &key)
    })
    .unwrap();
    let result = run(
        &agent,
        "read_excerpt",
        json!({"id":note.id.to_string(),"max_chars":5}),
    );
    assert!(!result.is_error, "{}", result.text);
    assert_eq!(result.structured.unwrap()["text"], "Local");
    owner
        .set_grant("claude-code", &path, GrantLevel::None, &me)
        .unwrap();
    let result = run(&agent, "read_excerpt", json!({"id":note.id.to_string()}));
    assert!(result.is_error);
    assert!(!result.text.contains("Local memory"));
    service.stop().unwrap();
}

/// Decision 0017: an agent reads every space it may read and saves to one, chosen by the folder
/// it works in. A space where it has `none` never shows.
#[test]
fn an_agent_reads_wide_and_writes_to_the_space_of_its_folder() {
    use knode_format::{GrantLevel, NewNode, Provenance};
    use knode_mcp::{Home, KnodeServer};
    use knode_service::FolderInput;
    use knode_service::keys::{fingerprint, generate_key};

    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let person = Client::connect(&socket).unwrap();
    let me = Provenance::person("Ada");
    let repo = dir.path().join("code/team-repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let space = |name: &str, folder: Option<&std::path::Path>| {
        let path = dir.path().join(format!("{name}.knode"));
        person.create_space(&path, name).unwrap();
        if let Some(folder) = folder {
            let input = FolderInput {
                id: None,
                kind: "project".into(),
                path: folder.to_string_lossy().into_owned(),
                capture: true,
                rules: json!({}),
            };
            person.set_folder(&path, &input, &me).unwrap();
        }
        person
            .create_node(
                &path,
                NewNode::note(format!("Roadmap of {name}"), "shared roadmap words"),
                &me,
            )
            .unwrap();
        path
    };
    let key = generate_key().unwrap();
    person
        .add_agent("claude-code", "claude-code", &fingerprint(&key), &me)
        .unwrap();
    let personal = space("Personal", Some(dir.path()));
    let team = space("Team", Some(&repo));
    // A space it may only read never takes its writes, even with a nearer project folder.
    let shared = space("Shared", Some(&repo.join("src")));
    let secret = space("Secret", None);
    for (path, level) in [
        (&personal, GrantLevel::Write),
        (&team, GrantLevel::Write),
        (&shared, GrantLevel::Read),
        (&secret, GrantLevel::None),
    ] {
        person.set_grant("claude-code", path, level, &me).unwrap();
    }
    let secret_note = person
        .create_node(
            &secret,
            NewNode::note("Hidden plan", "shared roadmap words"),
            &me,
        )
        .unwrap();
    let shared_note = person.find_by_title(&shared, "Roadmap of Shared").unwrap()[0].id;

    let agent = |given: bool, folder: Option<&std::path::Path>| {
        let socket = socket.clone();
        let key = key.clone();
        let backend = ServiceBackend::new(personal.clone(), move || {
            Client::connect_as_agent(&socket, &key)
        })
        .unwrap();
        KnodeServer::new(backend)
            .given(given)
            .working_in(folder.map(std::path::Path::to_path_buf))
    };
    let call = |server: &KnodeServer<ServiceBackend>, name: &str, value: Value| {
        server.call("claude-code", name, args(value)).unwrap()
    };
    let home = |server: &KnodeServer<ServiceBackend>| {
        server.with_reach(|r| r.home().name.unwrap_or("").to_string())
    };

    // In a nested project folder of the team space: it saves there.
    let server = agent(false, Some(&repo.join("src")));
    assert_eq!(server.with_reach(|r| r.why()), Home::Folder);
    assert_eq!(home(&server), "Team");
    let out = call(
        &server,
        "write_node",
        json!({"title": "Decision", "body": "x"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("in \"Team\""), "{}", out.text);
    assert_eq!(out.structured.as_ref().unwrap()["space"], "Team");
    assert_eq!(person.find_by_title(&team, "Decision").unwrap().len(), 1);
    // And in the project of that folder, unless it says another thing.
    let of_folder = person.projects(&team).unwrap()[0].node.title.clone();
    assert_eq!(out.structured.as_ref().unwrap()["project"], of_folder);
    assert!(out.text.contains("the folder you work in"), "{}", out.text);
    let out = call(
        &server,
        "write_node",
        json!({"title": "How I work", "project": "none"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert!(out.structured.as_ref().unwrap().get("project").is_none());
    // A note of that title in another project of the space is not written over from this folder.
    let other = person
        .create_node(&team, NewNode::note("Other", ""), &me)
        .unwrap();
    let kept = person
        .create_node_in(
            &team,
            NewNode::note("Shared title", "Kept."),
            Some(&other.id),
            &me,
        )
        .unwrap();
    let out = call(
        &server,
        "write_node",
        json!({"title": "Shared title", "body": "Mine."}),
    );
    assert_eq!(out.structured.as_ref().unwrap()["result"], "created");
    let kept = person.get_node(&team, &kept.id).unwrap().unwrap();
    assert_eq!(kept.body, "Kept.");
    let unfiled = person.notes_without_project(&team, 10).unwrap();
    assert!(unfiled.notes.iter().any(|n| n.title == "How I work"));
    assert!(unfiled.notes.iter().all(|n| n.title != "Decision"));
    assert!(
        person
            .find_by_title(&personal, "Decision")
            .unwrap()
            .is_empty()
    );
    let instructions = server.instructions(Some("claude-code"));
    assert!(instructions.contains("You read 3 spaces"), "{instructions}");
    assert!(!instructions.contains("Secret"), "{instructions}");

    // Reads cover every space it may read, each result naming its space, and never Secret.
    for (tool, value) in [
        ("search", json!({"query": "roadmap", "mode": "words"})),
        ("recent", json!({"limit": 50})),
        ("projects", json!({})),
    ] {
        let out = call(&server, tool, value);
        assert!(!out.is_error, "{tool}: {}", out.text);
        let data = out.structured.unwrap().to_string();
        assert!(
            !out.text.contains("Secret") && !out.text.contains("Hidden"),
            "{tool}: {}",
            out.text
        );
        assert!(
            !data.contains("Secret") && !data.contains("Hidden"),
            "{tool}: {data}"
        );
        if tool != "projects" {
            for name in ["Personal", "Team", "Shared"] {
                assert!(
                    out.text.contains(&format!("in \"{name}\"")),
                    "{tool}: {}",
                    out.text
                );
                assert!(
                    data.contains(&format!("\"space\":\"{name}\"")),
                    "{tool}: {data}"
                );
            }
        }
    }
    let out = call(&server, "projects", json!({}));
    assert!(out.text.contains("In \"Team\":"), "{}", out.text);

    // read_node takes an id from any space it reads, but not from a space it may not.
    let out = call(&server, "read_node", json!({"id": shared_note.to_string()}));
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.structured.unwrap()["node"]["space"], "Shared");
    let out = call(
        &server,
        "read_node",
        json!({"id": secret_note.id.to_string()}),
    );
    assert!(out.is_error);
    assert!(!out.text.contains("Hidden"), "{}", out.text);
    // It writes to one space only: a note of another space it reads is not changed from here.
    let out = call(
        &server,
        "write_node",
        json!({"id": shared_note.to_string(), "body": "changed"}),
    );
    assert!(out.is_error);
    assert!(out.text.contains("\"Shared\""), "{}", out.text);
    // Nor is a link removed there.
    let out = call(
        &server,
        "unlink_nodes",
        json!({"from": shared_note.to_string(), "to": "Decision", "kind": "part-of"}),
    );
    assert!(out.is_error);
    assert!(out.text.contains("\"Shared\""), "{}", out.text);

    // Each space numbers its own changes, so history names the space and undo needs it.
    let out = call(&server, "history", json!({"node": "Decision"}));
    let history = out.structured.unwrap();
    assert_eq!(history["space"], "Team", "{}", out.text);
    let change = history["changes"][0]["id"].clone();
    let out = call(&server, "undo", json!({ "change": change }));
    assert!(out.is_error);
    assert!(out.text.contains("Pass space"), "{}", out.text);
    let out = call(
        &server,
        "undo",
        json!({"change": change, "space": "Personal"}),
    );
    assert!(out.is_error);
    assert!(out.text.contains("Nothing was changed"), "{}", out.text);
    assert_eq!(person.find_by_title(&team, "Decision").unwrap().len(), 1);
    let out = call(&server, "undo", json!({"change": change, "space": "Team"}));
    assert!(!out.is_error, "{}", out.text);
    assert!(person.find_by_title(&team, "Decision").unwrap().is_empty());

    // The project folder goes to another space while the session is open: it follows it.
    let held = person.folders(&team).unwrap()[0].folder.id.clone();
    person.remove_folder(&team, &held, &me).unwrap();
    assert_eq!(home(&server), "Personal");
    let out = call(
        &server,
        "write_node",
        json!({"title": "After", "body": "x"}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(person.find_by_title(&personal, "After").unwrap().len(), 1);
    assert!(person.find_by_title(&team, "After").unwrap().is_empty());

    // No project folder of a space it may write to holds the folder: the default space.
    let outside = tempfile::tempdir().unwrap();
    let server = agent(false, Some(outside.path()));
    assert_eq!(server.with_reach(|r| r.why()), Home::Default);
    assert_eq!(home(&server), "Personal");
    // No folder at all, as from a client that gives none.
    assert_eq!(home(&agent(false, None)), "Personal");
    // The space given with --space wins over the folder.
    let server = agent(true, Some(&repo));
    assert_eq!(server.with_reach(|r| r.why()), Home::Given);
    assert_eq!(home(&server), "Personal");

    // Without its default space, it does not save in another by itself: it says where it may.
    for level in [GrantLevel::Read, GrantLevel::None] {
        person
            .set_grant("claude-code", &personal, level, &me)
            .unwrap();
        let server = agent(false, None);
        let said = server.instructions(Some("claude-code"));
        assert!(said.contains("You cannot save now"), "{said}");
        assert!(said.contains("\"Team\""), "{said}");
        assert!(!said.contains("Secret"), "{said}");
        let out = call(
            &server,
            "write_node",
            json!({"title": "Private", "body": "x"}),
        );
        assert!(out.is_error, "{}", out.text);
        assert!(person.find_by_title(&team, "Private").unwrap().is_empty());
    }
    service.stop().unwrap();
}

#[test]
fn a_link_to_a_title_several_nodes_have_says_where_it_went() {
    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let space = dir.path().join("Work.knode");
    let person = Client::connect(&socket).unwrap();
    person.create_space(&space, "Work").unwrap();
    let me = knode_format::Provenance::person("me");
    let note = person
        .create_node(&space, NewNode::note("API", "imported"), &me)
        .unwrap();
    let project = person
        .create_node(&space, NewNode::note("api", "").with_kind("project"), &me)
        .unwrap();
    let backend = backend_for(socket, space);
    run(&backend, "write_node", json!({"title": "Alone"}));

    // The project wins over the older note, and the result says so once.
    let out = run(
        &backend,
        "write_node",
        json!({"title": "Map", "body": "[[api]], [[API#Setup]], [[Alone]] and [[Nowhere]]"}),
    );
    let links = out.structured.as_ref().unwrap()["ambiguous_links"].clone();
    assert_eq!(links.as_array().unwrap().len(), 1, "{links}");
    assert_eq!(links[0]["linked"]["id"], project.id.to_string());
    assert_eq!(links[0]["others"][0]["id"], note.id.to_string());
    assert!(out.text.contains("several nodes"), "{}", out.text);

    // Also when the text links the other one by its id.
    let body = format!("[[api]], not [[{}|the imported one]]", note.id);
    let out = run(
        &backend,
        "write_node",
        json!({"title": "Map", "body": body}),
    );
    let links = out.structured.unwrap()["ambiguous_links"].clone();
    assert_eq!(links[0]["linked"]["id"], project.id.to_string());

    // Named by its id, nothing is ambiguous.
    let out = run(
        &backend,
        "write_node",
        json!({"title": "Map", "body": format!("[[{}|API]]", note.id)}),
    );
    assert!(out.structured.unwrap().get("ambiguous_links").is_none());
    assert!(!out.text.contains("several nodes"), "{}", out.text);
    service.stop().unwrap();
}

#[test]
fn references_to_other_spaces_are_only_for_who_can_read_both() {
    use knode_format::{GrantLevel, Provenance};
    use knode_mcp::KnodeServer;
    use knode_service::keys::{fingerprint, generate_key};

    let dir = tempfile::tempdir().unwrap();
    let service = start(Config::new(dir.path().join("home"))).unwrap();
    let socket = service.socket_path().to_path_buf();
    let person = Client::connect(&socket).unwrap();
    let me = Provenance::person("Ada");
    let space = |name: &str| {
        let path = dir.path().join(format!("{name}.knode"));
        person.create_space(&path, name).unwrap();
        path
    };
    let (team, personal) = (space("Team"), space("Personal"));
    let personal_id = person.open_space(&personal).unwrap().id;
    let target = person
        .create_node(&personal, NewNode::note("Salary talk", "Quiet."), &me)
        .unwrap()
        .id;
    let note = person
        .create_node(&team, NewNode::note("Pricing", "We wait."), &me)
        .unwrap()
        .id;
    let agent = |name: &str, reads_both: bool| {
        let key = generate_key().unwrap();
        person
            .add_agent(name, "claude-code", &fingerprint(&key), &me)
            .unwrap();
        person
            .set_grant(name, &team, GrantLevel::Write, &me)
            .unwrap();
        if reads_both {
            person
                .set_grant(name, &personal, GrantLevel::Read, &me)
                .unwrap();
        }
        let socket = socket.clone();
        let backend = ServiceBackend::new(team.clone(), move || {
            Client::connect_as_agent(&socket, &key)
        });
        KnodeServer::new(backend.unwrap()).given(true)
    };
    let (both, one) = (agent("both", true), agent("one", false));
    let call = |server: &KnodeServer<ServiceBackend>, name: &str, value: Value| {
        server.call("claude-code", name, args(value)).unwrap()
    };
    let stored = || person.get_node(&team, &note).unwrap().unwrap().body;

    // The words of a target given by id are for the agent to choose: the title is not added.
    let out = call(
        &both,
        "link_nodes",
        json!({"from": "Pricing", "to": target.to_string()}),
    );
    assert!(
        out.is_error && out.text.contains("Pass text"),
        "{}",
        out.text
    );
    let out = call(
        &both,
        "link_nodes",
        json!({"from": "Pricing", "to": "Personal:salary talk", "kind": "part-of"}),
    );
    assert!(
        out.is_error && out.text.contains("refers-to"),
        "{}",
        out.text
    );
    assert_eq!(stored(), "We wait.");

    // The agent only reads the target's space: that is enough.
    let link = json!({"from": "Pricing", "to": target.to_string(), "text": "my take"});
    let out = call(&both, "link_nodes", link.clone());
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(out.structured.unwrap()["link"]["kind"], "refers-to");
    let with = format!("We wait.\n\n[[knode:{personal_id}/{target}|my take]]");
    assert_eq!(stored(), with);
    call(&both, "link_nodes", link);
    assert_eq!(stored(), with, "linking twice does nothing more");
    assert!(person.backlinks(&personal, &target).unwrap().is_empty());

    let read = call(&both, "read_node", json!({"title": "Pricing"}));
    let references = &read.structured.as_ref().unwrap()["references"];
    assert_eq!(
        references,
        &json!([{"kind": "refers-to", "text": "my take", "space": "Personal",
                 "space_id": personal_id, "node": target.to_string(), "title": "Salary talk"}])
    );
    let next = call(&both, "read_node", json!({"id": references[0]["node"]}));
    assert!(next.text.contains("Quiet."), "{}", next.text);

    // Without access, every tool has the words alone.
    let version = person
        .history(&team, &note)
        .unwrap()
        .last()
        .map(|h| h.seq)
        .unwrap();
    for (name, value) in [
        ("read_node", json!({"title": "Pricing"})),
        ("read_excerpt", json!({"id": note.to_string()})),
        ("search", json!({"query": "take"})),
        ("recent", json!({})),
        ("history", json!({"node": "Pricing"})),
        ("history", json!({"node": "Pricing", "version": version})),
        ("projects", json!({})),
        ("write_node", json!({"title": "Pricing", "tags": ["money"]})),
        (
            "link_nodes",
            json!({"from": "Pricing", "to": target.to_string(), "text": "x"}),
        ),
        (
            "unlink_nodes",
            json!({"from": "Pricing", "to": "Personal:Salary talk"}),
        ),
    ] {
        let out = call(&one, name, value);
        let said = format!("{} {}", out.text, out.structured.unwrap_or_default());
        for secret in [&personal_id, "knode:", "Quiet"] {
            assert!(!said.contains(secret), "{name}: {secret} in {said}");
        }
        if name != "link_nodes" && name != "unlink_nodes" {
            assert!(!said.contains("Salary"), "{name}: {said}");
        }
        if name.starts_with("read") {
            assert!(said.contains("my take"), "{name}: {said}");
        }
    }
    // Asking for what is there and for what is not is answered the same.
    let ask = |to: &str| {
        let out = call(&one, "link_nodes", json!({"from": "Pricing", "to": to}));
        out.text.replace(to, "?")
    };
    assert_eq!(ask("Personal:Salary talk"), ask("Personal:Nothing here"));
    assert_eq!(ask(&target.to_string()), ask("01JZWORK000000000000000000"));

    // Adding to the note and rewriting it keep the reference this agent cannot see.
    let out = call(
        &one,
        "write_node",
        json!({"title": "Pricing", "body": "More.", "append": true}),
    );
    assert!(!out.is_error, "{}", out.text);
    let read = call(&one, "read_node", json!({"title": "Pricing"}));
    let version = read.structured.unwrap()["version"].clone();
    let out = call(
        &one,
        "write_node",
        json!({"title": "Pricing", "body": "We go.\n\nmy take\n\nMore.", "version": version}),
    );
    assert!(!out.is_error, "{}", out.text);
    assert_eq!(
        stored(),
        format!("We go.\n\n[[knode:{personal_id}/{target}|my take]]\n\nMore.")
    );

    let unlink = json!({"from": "Pricing", "to": "Personal:Salary talk"});
    let out = call(&both, "unlink_nodes", unlink.clone());
    assert_eq!(out.structured.unwrap()["removed"], true);
    assert_eq!(stored(), "We go.\n\nMore.");
    let out = call(&both, "unlink_nodes", unlink);
    assert_eq!(out.structured.unwrap()["removed"], false);
}

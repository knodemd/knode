//! References between spaces: who can follow them, and what everyone else sees.

use std::fs;
use std::path::{Path, PathBuf};

use knode_format::{GrantLevel, NewNode, NodeId, NodeUpdate, Provenance, Space};
use knode_service::keys::{fingerprint, generate_key};
use knode_service::{Client, Config, Error, ServiceHandle, start};
use serde_json::{Value, json};
use tempfile::TempDir;

fn ada() -> Provenance {
    Provenance::person("Ada")
}

struct Fixture {
    dir: TempDir,
    service: Option<ServiceHandle>,
    person: Client,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let service = start(Config::new(dir.path().join("home"))).unwrap();
        let person = Client::connect(service.socket_path()).unwrap();
        for name in ["Team", "Personal"] {
            person
                .create_space(dir.path().join(format!("{name}.knode")), name)
                .unwrap();
        }
        Fixture {
            dir,
            service: Some(service),
            person,
        }
    }

    fn space(&self, name: &str) -> PathBuf {
        fs::canonicalize(self.dir.path())
            .unwrap()
            .join(format!("{name}.knode"))
    }

    fn id_of(&self, name: &str) -> String {
        self.person.open_space(self.space(name)).unwrap().id
    }

    /// Adds an agent that may write in Team.
    fn agent(&self, name: &str) -> (String, Client) {
        let key = generate_key().unwrap();
        self.person
            .add_agent(name, "claude-code", &fingerprint(&key), &ada())
            .unwrap();
        self.grant(name, "Team", GrantLevel::Write);
        let client = Client::connect_as_agent(self.dir.path().join("home/service.sock"), &key);
        (key, client.unwrap())
    }

    fn grant(&self, agent: &str, space: &str, level: GrantLevel) {
        self.person
            .set_grant(agent, self.space(space), level, &ada())
            .unwrap();
    }

    fn note(&self, space: &str, title: &str, body: &str) -> NodeId {
        write(&self.person, &self.space(space), title, body)
    }

    fn body(&self, id: &NodeId) -> String {
        body(&self.person, &self.space("Team"), id)
    }
}

fn write(client: &Client, space: &Path, title: &str, body: &str) -> NodeId {
    let new = NewNode {
        title: title.into(),
        body: body.into(),
        ..Default::default()
    };
    client.create_node(space, new, &ada()).unwrap().id
}

fn body(client: &Client, space: &Path, id: &NodeId) -> String {
    client.get_node(space, id).unwrap().unwrap().body
}

/// Everything an agent is answered about a note, as JSON, files of an export included.
fn everything(client: &Client, space: &Path, id: &NodeId, out: &Path) -> Value {
    let mut answers = Vec::new();
    for (method, params) in [
        ("node.get", json!({ "id": id })),
        ("doc.open", json!({ "id": id })),
        ("history", json!({ "id": id })),
        ("changes", json!({ "limit": 50 })),
        ("changes", json!({ "limit": 50, "subject": id })),
        ("links.from", json!({ "id": id })),
        ("links.back", json!({ "id": id })),
        ("links.of", json!({ "id": id })),
        ("links.unresolved", json!({ "id": id })),
        ("links.references", json!({ "id": id })),
        (
            "search",
            json!({ "query": "take", "limit": 10, "mode": "words" }),
        ),
        (
            "search",
            json!({ "query": "Salary", "limit": 10, "mode": "words" }),
        ),
        (
            "search",
            json!({ "query": "knode", "limit": 10, "mode": "words" }),
        ),
        ("recent", json!({ "limit": 10 })),
        ("graph", json!({})),
        ("projects", json!({})),
        (
            "doc.edit",
            json!({ "id": id, "by": ada(), "splices": [{ "at": 100_000, "delete": 0, "insert": "x" }] }),
        ),
    ] {
        let mut params = params;
        params["space"] = json!(space);
        let answer = match client.call(method, params) {
            Ok(value) => value,
            Err(Error::Rpc(e)) => json!({ "error": e }),
            Err(e) => panic!("{method}: {e}"),
        };
        answers.push(json!({ method: answer }));
    }
    for change in client.changes_of(space, &id.to_string(), 50).unwrap() {
        let detail = client.call("change", json!({ "space": space, "id": change.id }));
        answers.push(detail.unwrap());
    }
    let _ = fs::remove_dir_all(out);
    client.export_markdown(space, out).unwrap();
    let mut files: Vec<(String, String)> = fs::read_dir(out)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(p).unwrap())
        })
        .collect();
    files.sort();
    answers.push(json!(files));
    json!(answers)
}

#[test]
fn what_cannot_be_followed_reads_the_same_whatever_the_reason() {
    let mut f = Fixture::new();
    let target = f.note("Personal", "Salary talk", "A secret plan.");
    let note = f.note(
        "Team",
        "Pricing",
        "Before.\n\nAs in [[Personal:Salary talk|my take]], we wait.\n\n`[[knode:x]]`",
    );
    let personal = f.id_of("Personal");
    let stored = f.body(&note);
    assert_eq!(
        stored,
        format!(
            "Before.\n\nAs in [[knode:{personal}/{target}|my take]], we wait.\n\n`[[knode:x]]`"
        )
    );
    let team = f.space("Team");
    let out = f.dir.path().join("out");
    let (key, agent) = f.agent("claude-code");

    // An agent that can read both follows it.
    f.grant("claude-code", "Personal", GrantLevel::Read);
    assert_eq!(body(&agent, &team, &note), stored);
    let found = agent.references(&team, &note).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Salary talk");
    assert_eq!(found[0].text, "my take");
    assert_eq!(found[0].kind, "refers-to");
    assert_eq!(found[0].space_name, "Personal");
    assert_eq!(found[0].node, target);

    // 1. No grant in the target's space.
    f.grant("claude-code", "Personal", GrantLevel::None);
    let no_access = everything(&agent, &team, &note, &out);
    let said = no_access.to_string();
    for secret in [
        personal.as_str(),
        &target.to_string(),
        "Salary talk",
        "Personal",
        "secret",
    ] {
        assert!(!said.contains(secret), "{secret} in {said}");
    }
    assert!(said.contains("As in my take, we wait."), "{said}");
    // Not even by how long the text is said to be.
    let shown = body(&agent, &team, &note).chars().count();
    assert!(
        said.contains(&format!("a text of {shown} characters")),
        "{said}"
    );

    // 2. The target deleted, for an agent that can read its space.
    f.grant("claude-code", "Personal", GrantLevel::Read);
    f.person
        .delete_node(f.space("Personal"), &target, &ada())
        .unwrap();
    assert_eq!(everything(&agent, &team, &note, &out), no_access);
    // The person sees the text as it is stored, and that it leads nowhere.
    assert!(f.person.references(&team, &note).unwrap().is_empty());

    // 3. The space no longer on this device.
    let home = f.dir.path().join("home");
    f.service.take().unwrap().stop().unwrap();
    fs::remove_dir_all(f.space("Personal")).unwrap();
    let service = start(Config::new(&home)).unwrap();
    let agent = Client::connect_as_agent(service.socket_path(), &key).unwrap();
    assert_eq!(everything(&agent, &team, &note, &out), no_access);
    drop(agent);
    service.stop().unwrap();

    // 4. A team member, on a device that never had the author's personal space.
    let theirs = tempfile::tempdir().unwrap();
    let service = start(Config::new(theirs.path().join("home"))).unwrap();
    let grace = Client::connect(service.socket_path()).unwrap();
    grace.open_space(&team).unwrap();
    assert!(grace.references(&team, &note).unwrap().is_empty());
    assert_eq!(body(&grace, &team, &note), stored);
    grace.export_markdown(&team, &out).unwrap();
    let file = fs::read_to_string(out.join("Pricing.md")).unwrap();
    assert!(file.contains("As in my take, we wait."), "{file}");
    assert!(!file.contains(&personal), "{file}");
    // Her own agent gets what the author's got, letter by letter.
    let key = generate_key().unwrap();
    grace
        .add_agent("their-agent", "claude-code", &fingerprint(&key), &ada())
        .unwrap();
    grace
        .set_grant("their-agent", &team, GrantLevel::Write, &ada())
        .unwrap();
    let agent = Client::connect_as_agent(service.socket_path(), &key).unwrap();
    let texts = |all: &Value| {
        all.as_array()
            .unwrap()
            .iter()
            .filter(|a| {
                [
                    "node.get",
                    "doc.open",
                    "history",
                    "links.references",
                    "links.of",
                ]
                .iter()
                .any(|m| a.get(m).is_some())
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        texts(&everything(&agent, &team, &note, &out)),
        texts(&no_access)
    );
}

#[test]
fn what_is_typed_becomes_a_reference_when_it_names_one_node_the_writer_can_read() {
    let f = Fixture::new();
    let personal = f.id_of("Personal");
    let target = f.note("Personal", "Pricing: my take", "");
    f.note("Personal", "Twice", "");
    f.note("Personal", "Twice", "");
    let link = |text: &str| format!("[[knode:{personal}/{target}|{text}]]");
    let written = |title: &str, body: &str| f.body(&f.note("Team", title, body));

    assert_eq!(
        written("a", "See [[personal:pricing: My  take]]."),
        format!("See {}.", link("pricing: My take"))
    );
    assert_eq!(
        written("b", "[[Personal: Pricing: my take|that]]"),
        link("that")
    );
    // None, several, or a space that is not there: as typed, and no word about it.
    for typed in [
        "[[Personal:Nothing]]",
        "[[Personal:Twice]]",
        "[[Nowhere:Pricing: my take]]",
        "`[[Personal:Pricing: my take]]`",
    ] {
        assert_eq!(written("n", typed), typed);
    }
    // A title of the same space wins, colon and all.
    f.note("Team", "Personal:Pricing: my take", "");
    let typed = "[[Personal:Pricing: my take]]";
    let id = f.note("Team", "c", typed);
    assert_eq!(f.body(&id), typed);
    assert_eq!(f.person.links_from(f.space("Team"), &id).unwrap().len(), 1);

    // An agent only names nodes of the spaces it can read, and learns nothing by trying.
    f.note("Personal", "Raise", "");
    let (_, agent) = f.agent("claude-code");
    let team = f.space("Team");
    let id = write(&agent, &team, "d", "[[Personal:Raise]] [[Personal:Nope]]");
    assert_eq!(
        body(&agent, &team, &id),
        "[[Personal:Raise]] [[Personal:Nope]]"
    );
    // Nor does it when a person who can read that space edits the note.
    let update = NodeUpdate {
        body: Some("[[Personal:Raise]] [[Personal:Nope]] ok".into()),
        ..Default::default()
    };
    f.person.update_node(&team, &id, update, &ada()).unwrap();
    assert_eq!(f.body(&id), "[[Personal:Raise]] [[Personal:Nope]] ok");
}

#[test]
fn a_reference_is_no_row_and_the_target_learns_nothing() {
    let f = Fixture::new();
    let target = f.note("Personal", "Take", "");
    let personal = f.space("Personal");
    let before = f.person.changes(&personal, 50, None).unwrap();
    let id = f.note("Team", "Pricing", "See [[Personal:Take]].");
    let team = f.space("Team");
    assert!(f.person.links_from(&team, &id).unwrap().is_empty());
    assert!(f.person.unresolved_links(&team, &id).unwrap().is_empty());
    assert!(f.person.backlinks(&personal, &target).unwrap().is_empty());

    // Renaming the target: the text stays the author's, and the title is the one it has now.
    let update = NodeUpdate {
        title: Some("Take two".into()),
        ..Default::default()
    };
    let stored = f.body(&id);
    f.person
        .update_node(&personal, &target, update, &ada())
        .unwrap();
    assert_eq!(f.body(&id), stored);
    assert!(stored.ends_with("|Take]]."), "{stored}");
    let found = f.person.references(&team, &id).unwrap();
    assert_eq!(
        (found[0].text.as_str(), found[0].title.as_str()),
        ("Take", "Take two")
    );
    // The rename is the only change the other space has had.
    let after = f.person.changes(&personal, 50, None).unwrap();
    assert_eq!(after.len(), before.len() + 1);

    // An export of the person keeps what they can follow, so it can be imported again.
    let out = f.dir.path().join("out");
    f.person.export_markdown(&team, &out).unwrap();
    let file = fs::read_to_string(out.join("Pricing.md")).unwrap();
    assert!(file.ends_with(&stored), "{file}");
}

#[test]
fn an_agent_that_rewrites_a_note_keeps_the_references_it_cannot_see() {
    let f = Fixture::new();
    f.note("Personal", "Take", "");
    let team = f.space("Team");
    let id = f.note(
        "Team",
        "Pricing",
        "One.\n\nSee [[Personal:Take|my take]] here.\n\nEnd.",
    );
    let link = {
        let body = f.body(&id);
        body[body.find("[[").unwrap()..body.find("]]").unwrap() + 2].to_owned()
    };
    let (_, agent) = f.agent("claude-code");
    let update = |client: &Client, body: String| {
        let update = NodeUpdate {
            body: Some(body),
            ..Default::default()
        };
        client.update_node(&team, &id, update, &ada()).unwrap()
    };

    // Without a version.
    let read = body(&agent, &team, &id);
    assert_eq!(read, "One.\n\nSee my take here.\n\nEnd.");
    let node = update(&agent, read.replace("One.", "Two."));
    assert_eq!(node.body, "Two.\n\nSee my take here.\n\nEnd.");
    assert_eq!(f.body(&id), format!("Two.\n\nSee {link} here.\n\nEnd."));

    // With the version it read, after someone else wrote.
    let open: Value = agent
        .call("doc.open", json!({ "space": team, "id": id }))
        .unwrap();
    f.person
        .write_doc(
            &team,
            &id,
            None,
            &format!("Zero.\n\nTwo.\n\nSee {link} here.\n\nEnd."),
            &ada(),
        )
        .unwrap();
    agent
        .call(
            "node.update",
            json!({ "space": team, "id": id, "version": open["version"], "by": ada(),
                    "body": "Two.\n\nSee my take here.\n\nThe end." }),
        )
        .unwrap();
    assert_eq!(
        f.body(&id),
        format!("Zero.\n\nTwo.\n\nSee {link} here.\n\nThe end.")
    );

    // By splices, which count in the text it was shown.
    let open: Value = agent
        .call("doc.open", json!({ "space": team, "id": id }))
        .unwrap();
    let at = open["text"].as_str().unwrap().chars().count();
    let answer = agent
        .call(
            "doc.edit",
            json!({ "space": team, "id": id, "version": open["version"], "by": ada(),
                    "splices": [{ "at": at, "delete": 0, "insert": "\n\nMore." }] }),
        )
        .unwrap();
    assert!(!answer.to_string().contains("knode:"), "{answer}");
    assert_eq!(
        f.body(&id),
        format!("Zero.\n\nTwo.\n\nSee {link} here.\n\nThe end.\n\nMore.")
    );

    // The raw updates of the document are not for agents.
    let refused = agent.call("doc.updates", json!({ "space": team, "id": id }));
    assert!(matches!(refused, Err(Error::Rpc(_))));
    // The agent may take the words out, and the reference goes with them.
    update(&agent, "Gone.".into());
    assert_eq!(f.body(&id), "Gone.");
}

#[test]
fn an_editor_hears_that_what_it_typed_became_a_reference() {
    let f = Fixture::new();
    f.note("Personal", "Take", "");
    let team = f.space("Team");
    let id = f.note("Team", "Pricing", "See [[Personal:Take]");
    let answer = f
        .person
        .call(
            "doc.edit",
            json!({ "space": team, "id": id, "by": ada(),
                    "splices": [{ "at": 20, "delete": 0, "insert": "]" }] }),
        )
        .unwrap();
    let text = answer["text"].as_str().unwrap();
    assert!(text.starts_with("See [[knode:") && text.ends_with("|Take]]"));
    assert_eq!(text, f.body(&id));
    assert_ne!(answer["version"], answer["seen"]);
    let open = f
        .person
        .call("doc.open", json!({ "space": team, "id": id }))
        .unwrap();
    assert_eq!(open["version"], answer["version"]);
}

#[test]
fn an_editor_that_goes_on_typing_over_what_it_sent_repeats_nothing() {
    let f = Fixture::new();
    f.note("Personal", "Take", "");
    let team = f.space("Team");
    let sent = "See [[Personal:Take]].";
    let id = f.note("Team", "Pricing", sent);
    let stored = f.body(&id);
    f.person
        .call(
            "node.update",
            json!({ "space": team, "id": id, "by": ada(), "base": sent,
                    "body": "See [[Personal:Take]]. And more." }),
        )
        .unwrap();
    assert_eq!(f.body(&id), format!("{stored} And more."));
}

#[test]
fn an_export_without_a_known_reader_has_only_the_words() {
    let f = Fixture::new();
    f.note("Personal", "Take", "");
    f.note("Team", "Pricing", "See [[Personal:Take|that]].");
    let team = f.space("Team");
    let Fixture {
        dir,
        service,
        person,
    } = f;
    drop(person);
    service.unwrap().stop().unwrap();
    let out = dir.path().join("out");
    knode_vault::export(&Space::open(&team).unwrap(), &out).unwrap();
    let file = fs::read_to_string(out.join("Pricing.md")).unwrap();
    assert!(file.ends_with("See that."), "{file}");
}

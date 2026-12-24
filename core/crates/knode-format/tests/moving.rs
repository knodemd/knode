//! Moving a project, with its notes, links, history, attachments and folders, to another space,
//! and undoing the move.

use std::fs;

use knode_format::{
    ActorKind, ChangeOp, Error, FileRename, FolderSpec, ImportedNode, NewNode, Node, NodeId,
    NodeUpdate, Properties, Provenance, Space, actions, folder_kinds, kinds, link_kinds,
    property_keys,
};
use tempfile::TempDir;

fn ada() -> Provenance {
    Provenance::person("Ada")
}

fn claude() -> Provenance {
    Provenance::agent("claude-code").with_session("5f1c")
}

fn project(space: &mut Space, title: &str) -> NodeId {
    space
        .create_node(
            NewNode {
                kind: kinds::PROJECT.into(),
                title: title.into(),
                ..Default::default()
            },
            &ada(),
        )
        .unwrap()
        .id
}

fn note(space: &mut Space, title: &str, body: &str) -> NodeId {
    space
        .create_node(NewNode::note(title, body), &ada())
        .unwrap()
        .id
}

/// A personal space and a team space. In the personal one: `Life`, a project that stays; `Acme`,
/// part of it, with `App` inside; `Spec` part of Acme, edited by an agent, with a file; `Plan`
/// part of App, mentioning Spec and `Brand`, a note that stays; a related link from Brand to Spec;
/// and a project folder that holds Acme.
struct Setup {
    _dir: TempDir,
    personal: Space,
    team: Space,
    life: NodeId,
    acme: NodeId,
    app: NodeId,
    spec: NodeId,
    plan: NodeId,
    brand: NodeId,
    folder: String,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let mut personal = Space::create(dir.path().join("Personal.knode"), "Personal").unwrap();
    let team = Space::create(dir.path().join("Acme team.knode"), "Acme team").unwrap();
    let life = project(&mut personal, "Life");
    let acme = project(&mut personal, "Acme");
    let app = project(&mut personal, "App");
    personal
        .link(&acme, &life, link_kinds::PART_OF, &ada())
        .unwrap();
    personal
        .link(&app, &acme, link_kinds::PART_OF, &ada())
        .unwrap();
    let brand = note(&mut personal, "Brand", "Blue and bold.");
    let spec = note(&mut personal, "Spec", "First draft.");
    personal
        .update_node(
            &spec,
            NodeUpdate {
                body: Some("Second draft, by the agent. ![[diagram.svg]]".into()),
                tags: Some(vec!["draft".into()]),
                ..Default::default()
            },
            &claude(),
        )
        .unwrap();
    personal
        .link(&spec, &acme, link_kinds::PART_OF, &ada())
        .unwrap();
    personal
        .attach(&spec, "diagram.svg", &b"<svg/>"[..], &ada())
        .unwrap();
    let plan = note(
        &mut personal,
        "Plan",
        "Follow [[Spec]], in the colours of [[Brand]].",
    );
    personal
        .link(&plan, &app, link_kinds::PART_OF, &ada())
        .unwrap();
    personal
        .set_property(&plan, property_keys::MARKDOWN_PATH, "Acme/Plan.md", &ada())
        .unwrap();
    personal
        .link(&brand, &spec, link_kinds::RELATED, &ada())
        .unwrap();
    let added = personal
        .add_folder(
            &FolderSpec {
                id: None,
                kind: folder_kinds::PROJECT.into(),
                path: "~/work/acme".into(),
                capture: true,
                rules: serde_json::json!({}),
            },
            &ada(),
        )
        .unwrap();
    assert_eq!(added.project.unwrap().node.id, acme);
    Setup {
        _dir: dir,
        personal,
        team,
        life,
        acme,
        app,
        spec,
        plan,
        brand,
        folder: added.folder.id,
    }
}

#[test]
fn a_preview_counts_what_moves_and_what_crosses() {
    let s = setup();
    let preview = s.personal.preview_move(&s.acme, &s.team).unwrap();
    let projects: Vec<NodeId> = preview.projects.iter().map(|p| p.id).collect();
    assert_eq!(projects, vec![s.acme, s.app]);
    assert_eq!(preview.notes, 2);
    assert_eq!(preview.attachments, 1);
    assert_eq!(preview.attachment_bytes, 6);
    // part-of App->Acme, Spec->Acme, Plan->App, and Plan mentions Spec.
    assert_eq!(preview.links_kept, 4);
    let mut crossing: Vec<(String, String, String)> = preview
        .crossing
        .iter()
        .map(|l| (l.from_title.clone(), l.kind.clone(), l.to_title.clone()))
        .collect();
    crossing.sort();
    assert_eq!(
        crossing,
        vec![
            ("Acme".into(), "part-of".into(), "Life".into()),
            ("Brand".into(), "related".into(), "Spec".into()),
            ("Plan".into(), "mentions".into(), "Brand".into()),
        ]
    );
    assert_eq!(preview.folders.len(), 1);
    assert!(preview.conflicts.is_empty());
    // Acme, App, Spec (twice) and Plan.
    assert_eq!(preview.versions, 5);
    // A preview writes nothing.
    assert!(s.team.get_node(&s.acme).unwrap().is_none());
}

#[test]
fn a_project_moves_with_its_notes_links_history_files_and_folders() {
    let mut s = setup();
    let history_before = s.personal.history(&s.spec).unwrap();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();

    // They are not deleted: they live on there.
    assert!(s.personal.deleted_nodes(10).unwrap().is_empty());

    // Same ids, bodies, tags and properties in the team space.
    for id in [s.acme, s.app, s.spec, s.plan] {
        assert!(s.team.get_node(&id).unwrap().is_some(), "{id}");
        assert!(s.personal.get_node(&id).unwrap().is_none(), "{id}");
    }
    let spec = s.team.get_node(&s.spec).unwrap().unwrap();
    assert_eq!(spec.body, "Second draft, by the agent. ![[diagram.svg]]");
    assert_eq!(spec.tags, vec!["draft".to_string()]);
    assert_eq!(spec.updated_by.actor, "claude-code");
    assert_eq!(
        s.team
            .property(&s.plan, property_keys::MARKDOWN_PATH)
            .unwrap()
            .as_deref(),
        Some("Acme/Plan.md")
    );

    // Every version, with who made it and when.
    let history = s.team.history(&s.spec).unwrap();
    assert_eq!(history.len(), history_before.len());
    for (after, before) in history.iter().zip(&history_before) {
        assert_eq!(
            (&after.body, after.changed_at, &after.changed_by),
            (&before.body, before.changed_at, &before.changed_by)
        );
        assert_eq!(after.change_id, Some(moved.to_change));
    }
    assert!(
        history
            .iter()
            .any(|v| v.changed_by.kind == ActorKind::Agent && v.op == ChangeOp::Update)
    );

    // Links among the moved nodes are kept; the ones to Life and Brand are not.
    let parents = |space: &Space, id: &NodeId| -> Vec<NodeId> {
        space
            .links_from(id)
            .unwrap()
            .into_iter()
            .filter(|l| l.kind == link_kinds::PART_OF)
            .map(|l| l.to)
            .collect()
    };
    assert_eq!(parents(&s.team, &s.app), vec![s.acme]);
    assert_eq!(parents(&s.team, &s.plan), vec![s.app]);
    assert!(parents(&s.team, &s.acme).is_empty());
    assert!(
        s.team
            .links_from(&s.plan)
            .unwrap()
            .iter()
            .any(|l| l.kind == link_kinds::MENTIONS && l.to == s.spec)
    );
    // [[Brand]] keeps its text and waits for a Brand in the team space.
    assert_eq!(s.team.unresolved_links(&s.plan).unwrap(), vec!["Brand"]);
    assert!(s.personal.backlinks(&s.brand).unwrap().is_empty());
    let projects = s.team.projects().unwrap();
    assert_eq!(projects.len(), 2);

    // The file came along.
    let attachment = s.team.attachment(&s.spec, "diagram.svg").unwrap().unwrap();
    assert_eq!(
        s.team.read_blob(&attachment.hash).unwrap().unwrap(),
        b"<svg/>"
    );

    // The folder moved, and holds Acme there.
    assert!(s.personal.folder(&s.folder).unwrap().is_none());
    let folders = s.team.folders_with_projects().unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].0.path, "~/work/acme");
    assert_eq!(folders[0].1.as_ref().unwrap().id, s.acme);

    // One change in each space; the one it left points at the other.
    let out = s
        .personal
        .change(moved.from_change)
        .unwrap()
        .unwrap()
        .change;
    assert_eq!(out.action, actions::PROJECT_MOVE);
    assert_eq!(out.detail["change"], serde_json::json!(moved.to_change));
    assert_eq!(out.detail["to"]["name"], "Acme team");
    let into = s.team.change(moved.to_change).unwrap().unwrap().change;
    assert_eq!(into.action, actions::PROJECT_MOVE);
    assert_eq!(into.changed_by.actor, "Ada");

    // Moved nodes are not restored or undone one space at a time.
    let deleted = s.personal.history(&s.spec).unwrap().pop().unwrap();
    assert_eq!(deleted.op, ChangeOp::Delete);
    assert!(matches!(
        s.personal.restore(&s.spec, deleted.seq, &ada()),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        s.personal.undo(moved.from_change, &ada(), false),
        Err(Error::CannotUndo { .. })
    ));
    assert!(matches!(
        s.team.undo(moved.to_change, &ada(), true),
        Err(Error::CannotUndo { .. })
    ));
}

#[test]
fn loro_documents_move_with_their_nodes() {
    let mut s = setup();
    let dir = s.personal.loro_dir(&s.spec).join("updates");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("01M5D1QX7W3E9Y2A6K0B8C4F5H.loro"), b"edits").unwrap();
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    let moved = s
        .team
        .loro_dir(&s.spec)
        .join("updates/01M5D1QX7W3E9Y2A6K0B8C4F5H.loro");
    assert_eq!(fs::read(moved).unwrap(), b"edits");
}

#[test]
fn only_a_person_moves_a_project() {
    let mut s = setup();
    assert!(matches!(
        s.personal.move_project(&s.acme, &mut s.team, &claude()),
        Err(Error::PersonOnly(_))
    ));
    assert!(s.team.get_node(&s.acme).unwrap().is_none());
}

#[test]
fn only_projects_move_and_not_twice() {
    let mut s = setup();
    assert!(matches!(
        s.personal.move_project(&s.spec, &mut s.team, &ada()),
        Err(Error::Invalid(_))
    ));
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    // Already there.
    let preview = s.team.preview_move(&s.acme, &s.team).unwrap();
    assert_eq!(
        preview.conflicts,
        vec!["it is already in that space".to_string()]
    );
    assert_eq!(preview.conflict_notices.len(), 1);
    assert_eq!(preview.conflict_notices[0].key, "move.same_space");
    assert_eq!(
        preview.conflict_notices[0].message,
        "it is already in that space"
    );
}

#[test]
fn a_move_is_undone_in_both_spaces() {
    let mut s = setup();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    // Undone from the team space, where it arrived.
    let undone = s
        .team
        .undo_move(moved.to_change, &mut s.personal, &ada())
        .unwrap();
    assert_eq!(undone.project, s.acme);
    assert_eq!(undone.from_change.undoes, Some(moved.from_change));
    assert_eq!(undone.to_change.undoes, Some(moved.to_change));

    for id in [s.acme, s.app, s.spec, s.plan] {
        assert!(s.personal.get_node(&id).unwrap().is_some(), "{id}");
        assert!(s.team.get_node(&id).unwrap().is_none(), "{id}");
        assert!(s.team.history(&id).unwrap().is_empty(), "{id}");
    }
    // Links come back, crossing ones included.
    assert!(
        s.personal
            .links_from(&s.acme)
            .unwrap()
            .iter()
            .any(|l| l.kind == link_kinds::PART_OF && l.to == s.life)
    );
    assert!(
        s.personal
            .links_from(&s.brand)
            .unwrap()
            .iter()
            .any(|l| l.kind == link_kinds::RELATED && l.to == s.spec)
    );
    assert!(
        s.personal
            .links_from(&s.plan)
            .unwrap()
            .iter()
            .any(|l| l.kind == link_kinds::MENTIONS && l.to == s.brand)
    );
    assert_eq!(
        s.personal
            .property(&s.plan, property_keys::MARKDOWN_PATH)
            .unwrap()
            .as_deref(),
        Some("Acme/Plan.md")
    );
    assert!(
        s.personal
            .attachment(&s.spec, "diagram.svg")
            .unwrap()
            .is_some()
    );
    assert!(s.personal.folder(&s.folder).unwrap().is_some());
    assert!(s.team.folders().unwrap().is_empty());
    assert!(s.team.attachment(&s.spec, "diagram.svg").unwrap().is_none());

    // Once.
    assert!(matches!(
        s.personal.undo_move(moved.from_change, &mut s.team, &ada()),
        Err(Error::AlreadyUndone { .. })
    ));
    // The undo is not undone one space at a time.
    assert!(matches!(
        s.personal.undo(undone.from_change.id, &ada(), true),
        Err(Error::CannotUndo { .. })
    ));
    // And the project can move again.
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    assert!(s.team.get_node(&s.plan).unwrap().is_some());
}

#[test]
fn later_work_is_not_undone_and_the_project_moves_back_with_it() {
    let mut s = setup();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    s.team
        .update_node(
            &s.spec,
            NodeUpdate {
                body: Some("Third draft, by the team.".into()),
                ..Default::default()
            },
            &Provenance::person("Grace"),
        )
        .unwrap();
    assert!(matches!(
        s.personal.undo_move(moved.from_change, &mut s.team, &ada()),
        Err(Error::UndoConflict { .. })
    ));
    let versions = s.team.history(&s.spec).unwrap().len();

    // Moving it back brings the team's version and every earlier one, once.
    s.team
        .move_project(&s.acme, &mut s.personal, &ada())
        .unwrap();
    let spec = s.personal.get_node(&s.spec).unwrap().unwrap();
    assert_eq!(spec.body, "Third draft, by the team.");
    let history = s.personal.history(&s.spec).unwrap();
    assert_eq!(history.len(), versions);
    assert!(history.iter().any(|v| v.changed_by.actor == "Grace"));
    assert!(history.iter().any(|v| v.changed_by.actor == "claude-code"));
    assert_eq!(
        s.personal.folders_with_projects().unwrap()[0]
            .1
            .as_ref()
            .unwrap()
            .id,
        s.acme
    );
}

#[test]
fn a_node_the_target_has_stops_the_move() {
    let mut s = setup();
    let spec = s.personal.get_node(&s.spec).unwrap().unwrap();
    s.team
        .import_node(
            ImportedNode {
                id: s.spec,
                node: NewNode::note("Spec", "Their copy."),
                created_at: spec.created_at,
                updated_at: spec.updated_at,
                created_by: ada(),
                updated_by: ada(),
            },
            &Properties::new(),
            &ada(),
        )
        .unwrap();
    let preview = s.personal.preview_move(&s.acme, &s.team).unwrap();
    assert_eq!(preview.conflicts.len(), 1, "{:?}", preview.conflicts);
    assert!(matches!(
        s.personal.move_project(&s.acme, &mut s.team, &ada()),
        Err(Error::Invalid(_))
    ));
    assert!(s.team.get_node(&s.acme).unwrap().is_none());
    assert!(s.personal.get_node(&s.acme).unwrap().is_some());
}

#[test]
fn a_canvas_stays_and_is_listed() {
    let mut s = setup();
    let canvas = s
        .personal
        .create_canvas(NewNode::note("Board", ""), &ada())
        .unwrap();
    let board = canvas.node_id.unwrap();
    s.personal
        .link(&board, &s.acme, link_kinds::PART_OF, &ada())
        .unwrap();
    let preview = s.personal.preview_move(&s.acme, &s.team).unwrap();
    let stays = preview.stays.iter().find(|x| x.node == Some(board));
    let notice = stays.unwrap().notice.as_ref().unwrap();
    assert_eq!(notice.key, "move.stays.canvas");
    assert_eq!(notice.message, stays.unwrap().reason);
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    assert!(s.personal.get_node(&board).unwrap().is_some());
}

/// A copy of a space as it is on disk now, to put back as a crash would leave it.
fn copy_space(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_space(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

#[test]
fn the_target_never_learns_the_titles_of_what_stays() {
    let mut s = setup();
    let secret = note(&mut s.personal, "Secret layoffs", "Private.");
    s.personal
        .link(&secret, &s.spec, link_kinds::RELATED, &ada())
        .unwrap();
    let by_id = note(&mut s.personal, "By id", &format!("See [[{secret}]]."));
    s.personal
        .link(&by_id, &s.acme, link_kinds::PART_OF, &ada())
        .unwrap();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    let there = s.team.change(moved.to_change).unwrap().unwrap().change;
    assert!(there.detail.get("crossing").is_none(), "{}", there.detail);
    assert!(!there.detail.to_string().contains("Secret"));
    assert_eq!(
        s.team.unresolved_links(&by_id).unwrap(),
        [secret.to_string()]
    );
    // What the author wrote as a title still waits for that title.
    assert_eq!(s.team.unresolved_links(&s.plan).unwrap(), ["Brand"]);
    // The space it left keeps them, and the move is still undone from either side.
    let here = s
        .personal
        .change(moved.from_change)
        .unwrap()
        .unwrap()
        .change;
    assert!(here.detail["crossing"].to_string().contains("Secret"));
    s.team
        .undo_move(moved.to_change, &mut s.personal, &ada())
        .unwrap();
    assert!(
        s.personal
            .links_from(&by_id)
            .unwrap()
            .iter()
            .any(|l| l.kind == link_kinds::MENTIONS && l.to == secret)
    );
}

#[test]
fn a_move_stopped_half_way_is_finished_by_moving_again() {
    let mut s = setup();
    let path = s.personal.path().to_path_buf();
    let before = s._dir.path().join("Before.knode");
    copy_space(&path, &before);
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    // The crash: the target was written and the source was not.
    let mut personal = Space::open(&before).unwrap();
    assert!(personal.get_node(&s.plan).unwrap().is_some());
    assert!(s.team.get_node(&s.plan).unwrap().is_some());

    let preview = personal.preview_move(&s.acme, &s.team).unwrap();
    assert!(preview.conflicts.is_empty(), "{:?}", preview.conflicts);
    assert_eq!(preview.folders.len(), 1);
    let moved = personal.move_project(&s.acme, &mut s.team, &ada()).unwrap();
    for id in [s.acme, s.app, s.spec, s.plan] {
        assert!(personal.get_node(&id).unwrap().is_none(), "{id}");
        assert!(s.team.get_node(&id).unwrap().is_some(), "{id}");
    }
    assert!(s.team.attachment(&s.spec, "diagram.svg").unwrap().is_some());
    assert_eq!(s.team.folders().unwrap().len(), 1);
    s.team
        .undo_move(moved.to_change, &mut personal, &ada())
        .unwrap();
    assert!(personal.get_node(&s.plan).unwrap().is_some());
}

#[test]
fn a_copy_left_half_way_and_changed_since_is_not_dropped() {
    let mut s = setup();
    let before = s._dir.path().join("Before.knode");
    copy_space(s.personal.path(), &before);
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    s.team
        .update_node(
            &s.plan,
            NodeUpdate {
                body: Some("Work done in the team space.".into()),
                ..Default::default()
            },
            &ada(),
        )
        .unwrap();
    let mut personal = Space::open(&before).unwrap();
    assert!(matches!(
        personal.move_project(&s.acme, &mut s.team, &ada()),
        Err(Error::Invalid(_))
    ));
    assert!(s.team.get_node(&s.plan).unwrap().is_some());
}

#[test]
fn an_undo_stopped_half_way_is_finished_by_undoing_again() {
    let mut s = setup();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    let before = s._dir.path().join("Before.knode");
    copy_space(s.team.path(), &before);
    s.personal
        .undo_move(moved.from_change, &mut s.team, &ada())
        .unwrap();
    let mut team = Space::open(&before).unwrap();
    assert!(team.get_node(&s.plan).unwrap().is_some());
    let undone = s
        .personal
        .undo_move(moved.from_change, &mut team, &ada())
        .unwrap();
    assert_eq!(undone.to_change.undoes, Some(moved.to_change));
    assert!(team.get_node(&s.plan).unwrap().is_none());
    assert!(s.personal.get_node(&s.plan).unwrap().is_some());
}

/// Change numbers repeat between spaces: two moves to two spaces may have the same one there.
#[test]
fn a_move_is_undone_in_the_space_it_went_to() {
    let mut s = setup();
    let mut other = Space::create(s._dir.path().join("Other.knode"), "Other").unwrap();
    let solo = project(&mut s.personal, "Solo");
    let first = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    let second = s.personal.move_project(&solo, &mut other, &ada()).unwrap();
    assert_eq!(first.to_change, second.to_change);
    let undone = s
        .team
        .undo_move(first.to_change, &mut s.personal, &ada())
        .unwrap();
    assert_eq!(undone.project, s.acme);
    assert!(s.personal.get_node(&solo).unwrap().is_none());
    assert!(other.get_node(&solo).unwrap().is_some());
}

fn conversation(space: &mut Space, title: &str, session: &str) -> NodeId {
    let id = space
        .create_node(
            NewNode {
                kind: kinds::CONVERSATION.into(),
                ..NewNode::note(title, "Hello")
            },
            &claude(),
        )
        .unwrap()
        .id;
    for (key, value) in [
        (property_keys::CONVERSATION_PROJECT, "~/work/acme"),
        (property_keys::CONVERSATION_SESSION, session),
    ] {
        space.set_property(&id, key, value, &claude()).unwrap();
    }
    id
}

#[test]
fn conversations_knode_put_in_the_project_do_not_stop_an_undo() {
    let mut s = setup();
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    let new = conversation(&mut s.team, "Held after", "s1");
    s.team
        .link(&new, &s.acme, link_kinds::PART_OF, &Provenance::system())
        .unwrap();
    s.personal
        .undo_move(moved.from_change, &mut s.team, &ada())
        .unwrap();
    assert!(s.personal.get_node(&s.acme).unwrap().is_some());
    assert!(s.team.get_node(&new).unwrap().is_some());
    assert!(s.team.links_from(&new).unwrap().is_empty());

    // One a person put there is their work.
    let moved = s
        .personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    s.team
        .link(&new, &s.acme, link_kinds::PART_OF, &ada())
        .unwrap();
    assert!(matches!(
        s.personal.undo_move(moved.from_change, &mut s.team, &ada()),
        Err(Error::UndoConflict { .. })
    ));
}

#[test]
fn a_conversation_taken_out_stays_out_when_the_project_comes_back() {
    let mut s = setup();
    let out = conversation(&mut s.personal, "Private matters", "s1");
    let system = Provenance::system();
    s.personal
        .link(&out, &s.acme, link_kinds::PART_OF, &system)
        .unwrap();
    s.personal
        .unlink(&out, &s.acme, link_kinds::PART_OF)
        .unwrap();
    assert_eq!(s.personal.sessions_taken_out().unwrap(), ["s1"]);
    s.personal
        .move_project(&s.acme, &mut s.team, &ada())
        .unwrap();
    s.team
        .move_project(&s.acme, &mut s.personal, &ada())
        .unwrap();
    assert!(
        s.personal
            .conversations_without_project()
            .unwrap()
            .is_empty()
    );
    assert_eq!(s.personal.sessions_taken_out().unwrap(), ["s1"]);
}

#[test]
fn what_was_discarded_can_be_put_back_after_a_move_and_after_undoing_it() {
    let dir = TempDir::new().unwrap();
    let mut work = Space::create(dir.path().join("Work.knode"), "Work").unwrap();
    let mut home = Space::create(dir.path().join("Home.knode"), "Home").unwrap();
    let site = project(&mut work, "Site");
    let plan = note(&mut work, "Plan", "x");
    work.link(&plan, &site, "part-of", &ada()).unwrap();
    let leave = |_: &Node, _: &Properties, _: &str, _: &str| FileRename::default();
    let discard = |space: &mut Space, name: &str, bytes: &[u8], copy: Option<&[u8]>| {
        let hash = space.attach(&plan, name, bytes, &ada()).unwrap().hash;
        let mut copy = copy;
        let copy = copy.as_mut().map(|c| (name, c as &mut dyn std::io::Read));
        space
            .discard(&plan, name, &hash, copy, leave, &ada())
            .unwrap();
    };
    discard(&mut work, "a.png", b"first original", None);
    discard(&mut work, "b.png", b"second original", Some(b"small"));

    let moved = work.move_project(&site, &mut home, &ada()).unwrap();
    assert_eq!(home.discarded().unwrap().len(), 2);
    assert!(
        work.discarded().unwrap().is_empty(),
        "listed where it is now"
    );

    // The space it left frees its own; the other still has them, also once the move is undone.
    work.free_discarded(&ada()).unwrap();
    work.undo_move(moved.from_change, &mut home, &ada())
        .unwrap();
    assert!(home.discarded().unwrap().is_empty());
    assert_eq!(home.blob_bytes().unwrap(), 0);
    assert_eq!(work.discarded().unwrap().len(), 2);

    // And moved again, both go back in their note there.
    work.move_project(&site, &mut home, &ada()).unwrap();
    for name in ["a.png", "b.png"] {
        home.put_back(&plan, name, None, leave, &ada()).unwrap();
    }
    let files = home.attachments(&plan).unwrap();
    let mut read: Vec<_> = files
        .iter()
        .map(|a| home.read_blob(&a.hash).unwrap().unwrap())
        .collect();
    read.sort();
    assert_eq!(
        read,
        [b"first original".to_vec(), b"second original".to_vec()]
    );
}

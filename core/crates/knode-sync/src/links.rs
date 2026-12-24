//! Read-only links: a copy of a note, or of the notes of a space, that anyone with the link reads
//! in a browser.
//!
//! A link is a copy of the moment it is made. The server keeps it encrypted, and its key is only
//! in the link, after the `#`, which browsers do not send. Only titles and text go in: never
//! files, history, properties or who wrote what. What came from elsewhere, such as imported
//! documents and conversations, stays out of the link of a space unless asked for. A reference to a node of another space is the
//! author's words alone.

use std::collections::HashSet;

use knode_format::{Node, NodeId, NodeSummary, Space, kinds, property_keys};
use knode_md::hide_references;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::engine::{Engine, Result, now_seconds};
use crate::keys::seal_link;
use crate::teams::{refuse, teams};
use crate::transport::Transport;

/// The most characters of a note its page shows.
const NOTE_TEXT: usize = 1_000_000;
/// The most bytes a server keeps for a link, less what encrypting adds.
const LINK_BYTES: usize = 8 * 1024 * 1024 - 28;
/// The most notes the page of a link lists.
const LINK_NOTES: usize = 5000;

/// What people and agents write. Everything else came from somewhere: documents, web pages and
/// books ([`kinds::SOURCE`]), conversations, messages, events, people, photos and recordings.
const WRITTEN: &[&str] = &[kinds::NOTE, kinds::DECISION, kinds::IDEA, kinds::PROJECT];

/// How many imported documents [`LinkContents`] names.
const NAMED: usize = 5;

/// A read-only link just made.
#[derive(Clone, PartialEq, Eq)]
pub struct NewLink {
    /// Its id, to end it.
    pub id: String,
    /// The whole link, with the key of the text after the `#`.
    pub link: String,
    /// The nodes it shows, to know later whether one was deleted.
    pub shown: Vec<NodeId>,
}

impl std::fmt::Debug for NewLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewLink")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// What the link of a space shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkScope {
    /// Only this project, with the projects inside it. The whole space when `None`.
    pub project: Option<NodeId>,
    /// Also what nobody wrote as a note: imported documents, web pages and books, conversations,
    /// messages, events, people, photos and recordings.
    pub everything: bool,
}

/// What the link of a space would show, to say it before it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkContents {
    /// The name on the page: that of the space or of the project.
    pub name: String,
    /// How many things it shows, whatever they are.
    pub notes: usize,
    /// How many of them are imported documents, web pages and books, and claude.ai projects, which
    /// have the text of their files.
    pub documents: usize,
    /// The titles of the first of those documents.
    pub document_titles: Vec<String>,
    /// How many of them are conversations, messages, events, people, photos and recordings.
    pub others: usize,
    /// How many stay out because [`LinkScope::everything`] is off.
    pub left_out: usize,
    /// Whether it is too much for a link.
    pub too_large: bool,
    /// The title of the first note that is too long for its page, when there is one. No link is
    /// made then: it would show the note cut.
    pub too_long: Option<String>,
    /// What stands for the name and for the id, kind, title and text of all it shows, for
    /// [`Engine::share_space`] to make a link of exactly that.
    pub digest: String,
}

/// What the link of a space would show now.
pub fn link_contents(space: &Space, scope: &LinkScope) -> Result<LinkContents> {
    Ok(collect(space, scope)?.0)
}

impl Engine {
    /// Makes a link that shows one note as it is now to whoever has it, with no account.
    /// `expires_in` is in seconds.
    pub fn share_note(
        &self,
        space: &Space,
        transport: &dyn Transport,
        note: &NodeId,
        expires_in: Option<i64>,
    ) -> Result<NewLink> {
        let node = space
            .get_node(note)?
            .ok_or(knode_format::Error::NotFound(*note))?;
        if is_too_long(&node.body) {
            return refuse("too_large", "the note is too long for a link");
        }
        let content = json!({ "v": 1, "nodes": [shown(&node.title, &node.body)] });
        keep(transport, &content, vec![*note], expires_in)
    }

    /// Makes a link that shows the notes of a space, or of one of its projects, as they are now
    /// to whoever has it, with no account. `expires_in` is in seconds. `agreed` is the
    /// [`digest`](LinkContents::digest) of what the person saw: when the link would show anything
    /// else by now, also another text of the same notes, none is made.
    pub fn share_space(
        &self,
        space: &Space,
        transport: &dyn Transport,
        scope: &LinkScope,
        agreed: &str,
        expires_in: Option<i64>,
    ) -> Result<(NewLink, LinkContents)> {
        teams(transport)?;
        let (contents, ids, nodes) = collect(space, scope)?;
        if contents.digest != agreed {
            return refuse(
                "contents_changed",
                "what the link would show has changed: look at it again before you make it",
            );
        }
        if contents.too_large {
            return refuse(
                "too_large",
                "that is too much for a link: share one project, or fewer notes",
            );
        }
        if let Some(title) = &contents.too_long {
            return refuse(
                "note_too_long",
                format!("\"{title}\" is too long for a link: split it, or share without it"),
            );
        }
        if nodes.is_empty() {
            return refuse("nothing_to_share", "there is no note to show");
        }
        let content = json!({ "v": 1, "space": contents.name, "nodes": nodes });
        Ok((keep(transport, &content, ids, expires_in)?, contents))
    }
}

fn keep(
    transport: &dyn Transport,
    content: &Value,
    shown: Vec<NodeId>,
    expires_in: Option<i64>,
) -> Result<NewLink> {
    let teams = teams(transport)?;
    let (key, ct) = seal_link(content.to_string().as_bytes());
    let id = teams.share(&ct, expires_in.map(|s| now_seconds().saturating_add(s)))?;
    use base64::Engine as _;
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key);
    let link = format!("{}/s/{id}#{key}", teams.address());
    Ok(NewLink { id, link, shown })
}

/// All that a link says of a node. The ids in a reference to another space stay out.
fn shown(title: &str, body: &str) -> Value {
    json!({ "title": title, "body": hide_references(body, |_| true) })
}

/// The project and the projects inside it.
fn projects_in(space: &Space, project: NodeId) -> Result<Vec<NodeSummary>> {
    let all = space.projects()?;
    let mut inside = HashSet::from([project]);
    loop {
        let before = inside.len();
        for p in &all {
            if p.parent.is_some_and(|parent| inside.contains(&parent)) {
                inside.insert(p.node.id);
            }
        }
        if inside.len() == before {
            break;
        }
    }
    let found = all.into_iter().map(|p| p.node);
    Ok(found.filter(|node| inside.contains(&node.id)).collect())
}

/// What a link shows: to say it, the nodes, and what goes of each.
type Collected = (LinkContents, Vec<NodeId>, Vec<Value>);

fn collect(space: &Space, scope: &LinkScope) -> Result<Collected> {
    let (name, mut nodes) = match scope.project {
        None => (space.manifest().name.clone(), space.recent(usize::MAX)?),
        Some(project) => {
            let mut nodes = projects_in(space, project)?;
            let Some(top) = nodes.iter().find(|node| node.id == project) else {
                return Err(knode_format::Error::NotFound(project).into());
            };
            let name = top.title.clone();
            for inside in nodes.clone() {
                nodes.extend(space.project_notes(&inside.id, usize::MAX)?);
            }
            let mut seen = HashSet::new();
            nodes.retain(|node| seen.insert(node.id));
            (name, nodes)
        }
    };
    let all = nodes.len();
    nodes.sort_by_cached_key(|node| (node.title.to_lowercase(), node.id));
    let mut contents = LinkContents {
        name,
        notes: 0,
        documents: 0,
        document_titles: Vec::new(),
        others: 0,
        left_out: 0,
        too_large: false,
        too_long: None,
        digest: String::new(),
    };
    let mut ids = Vec::new();
    let mut out = Vec::new();
    // The braces and the name around the notes.
    let mut size = 100 + json!(contents.name).to_string().len();
    // Of exactly what goes, read once: what is said, what is agreed to and what is sent are the
    // same.
    let mut digest = Sha256::new();
    digest.update(json!([contents.name]).to_string());
    for summary in nodes {
        // Its text is not needed to leave it out.
        if !scope.everything && !WRITTEN.contains(&summary.kind.as_str()) {
            continue;
        }
        let Some(node) = space.get_node(&summary.id)? else {
            continue;
        };
        let origin = origin(space, &node)?;
        // A canvas is a drawing: its page would be empty.
        if node.kind == kinds::CANVAS || !scope.everything && origin != Origin::Written {
            continue;
        }
        contents.notes += 1;
        match origin {
            Origin::Written => {}
            Origin::Document => {
                contents.documents += 1;
                if contents.document_titles.len() < NAMED {
                    contents.document_titles.push(node.title.clone());
                }
            }
            Origin::Other => contents.others += 1,
        }
        if contents.too_long.is_none() && is_too_long(&node.body) {
            contents.too_long = Some(node.title.clone());
        }
        let shown = shown(&node.title, &node.body);
        digest.update(json!([node.id, node.kind, shown]).to_string());
        size += shown.to_string().len() + 1;
        contents.too_large |= size > LINK_BYTES || contents.notes > LINK_NOTES;
        if contents.too_large {
            out.clear();
        } else {
            ids.push(node.id);
            out.push(shown);
        }
    }
    contents.left_out = all - contents.notes;
    let digest = digest.finalize();
    contents.digest = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((contents, ids, out))
}

/// Where the text of a node comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// A person or an agent wrote it, here or in the app its notes came from.
    Written,
    /// An imported document, web page or book, or a node an importer filled with them.
    Document,
    /// A conversation, a message, an event, a person, a photo, a recording or a kind not known.
    Other,
}

fn origin(space: &Space, node: &Node) -> Result<Origin> {
    Ok(match node.kind.as_str() {
        kinds::SOURCE => Origin::Document,
        kind if !WRITTEN.contains(&kind) => Origin::Other,
        // A project of claude.ai is a note with the text of its knowledge files.
        _ if space
            .property(&node.id, property_keys::CLAUDE_PROJECT)?
            .is_some() =>
        {
            Origin::Document
        }
        _ => Origin::Written,
    })
}

fn is_too_long(body: &str) -> bool {
    body.len() > NOTE_TEXT && body.chars().count() > NOTE_TEXT
}

#[cfg(test)]
mod tests {
    use super::*;
    use knode_format::{NewNode, Provenance, link_kinds};

    fn space(dir: &std::path::Path) -> (Space, Provenance) {
        let space = Space::create(dir.join("Garden.knode"), "Garden").unwrap();
        (space, Provenance::person("Ada"))
    }

    fn texts(nodes: &[Value]) -> Vec<&str> {
        nodes.iter().map(|n| n["title"].as_str().unwrap()).collect()
    }

    #[test]
    fn a_space_shows_what_people_wrote_unless_asked_for_everything() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        for (title, kind) in [
            ("Plums", "note"),
            ("apples", "decision"),
            ("Bank statement", "source"),
            ("Chat with Grace", "chat"),
            ("Session", "conversation"),
            ("IMG 1", "photo"),
            ("Something new", "a-kind-of-tomorrow"),
        ] {
            let node = NewNode::note(title, "text").with_kind(kind);
            space.create_node(node, &ada).unwrap();
        }
        let gone = space.create_node(NewNode::note("Gone", ""), &ada).unwrap();
        space.delete_node(&gone.id, &ada).unwrap();

        let (contents, _, nodes) = collect(&space, &LinkScope::default()).unwrap();
        assert_eq!(texts(&nodes), ["apples", "Plums"]);
        assert_eq!(contents.name, "Garden");
        assert_eq!((contents.notes, contents.left_out), (2, 5));

        let all = LinkScope {
            everything: true,
            ..LinkScope::default()
        };
        let (contents, _, nodes) = collect(&space, &all).unwrap();
        assert_eq!((contents.notes, contents.left_out), (7, 0));
        assert!(!texts(&nodes).contains(&"Gone"));
        assert_eq!((contents.documents, contents.others), (1, 4));
        assert_eq!(contents.document_titles, ["Bank statement"]);
    }

    #[test]
    fn the_digest_is_of_all_it_shows() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        let plums = space
            .create_node(NewNode::note("Plums", "ripe"), &ada)
            .unwrap()
            .id;
        let digest = |space: &Space, everything: bool| {
            let scope = LinkScope {
                everything,
                ..LinkScope::default()
            };
            link_contents(space, &scope).unwrap().digest
        };
        let mut seen = vec![digest(&space, false)];
        // What stays out does not count.
        let page = NewNode::note("A page", "").with_kind(kinds::SOURCE);
        space.create_node(page, &ada).unwrap();
        assert_eq!(digest(&space, false), seen[0]);
        seen.push(digest(&space, true));
        let edits = [
            (Some("Figs"), None, None),
            (None, Some("a secret"), None),
            (None, None, Some(kinds::IDEA)),
        ];
        for (title, body, kind) in edits {
            let edit = knode_format::NodeUpdate {
                title: title.map(Into::into),
                body: body.map(Into::into),
                kind: kind.map(Into::into),
                ..Default::default()
            };
            space.update_node(&plums, edit, &ada).unwrap();
            seen.push(digest(&space, false));
        }
        // The same text in another note.
        space.delete_node(&plums, &ada).unwrap();
        let again = NewNode::note("Figs", "a secret").with_kind(kinds::IDEA);
        space.create_node(again, &ada).unwrap();
        seen.push(digest(&space, false));
        space.rename("Orchard").unwrap();
        seen.push(digest(&space, false));
        let all = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), all);
    }

    #[test]
    fn what_an_importer_filled_stays_out_and_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        let project = NewNode::note("Taxes", "## Knowledge\n\nA payslip");
        let of = [(property_keys::CLAUDE_PROJECT.to_owned(), "one".to_owned())];
        space
            .create_node_with_properties(project, &of.into(), &ada)
            .unwrap();
        // From the notes of another app: it was written there.
        let from = ada.clone().with_source("/Users/ada/Vault/Plums.md");
        space
            .create_node(NewNode::note("Plums", ""), &from)
            .unwrap();
        let (contents, _, nodes) = collect(&space, &LinkScope::default()).unwrap();
        assert_eq!(texts(&nodes), ["Plums"]);
        assert_eq!((contents.documents, contents.left_out), (0, 1));
        let all = LinkScope {
            everything: true,
            ..LinkScope::default()
        };
        let contents = link_contents(&space, &all).unwrap();
        assert_eq!((contents.notes, contents.documents), (2, 1));
        assert_eq!(contents.document_titles, ["Taxes"]);
    }

    #[test]
    fn a_note_too_long_for_its_page_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        let long = |n: usize| NewNode::note("Diary", "ñ".repeat(n));
        let diary = space.create_node(long(NOTE_TEXT), &ada).unwrap().id;
        let contents = link_contents(&space, &LinkScope::default()).unwrap();
        assert_eq!((contents.too_long, contents.too_large), (None, false));
        let more = knode_format::NodeUpdate {
            body: Some(long(NOTE_TEXT + 1).body),
            ..Default::default()
        };
        space.update_node(&diary, more, &ada).unwrap();
        let contents = link_contents(&space, &LinkScope::default()).unwrap();
        assert_eq!(contents.too_long.as_deref(), Some("Diary"));
    }

    #[test]
    fn a_project_brings_the_projects_inside_it_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        let mut make = |title: &str, kind: &str, of: Option<NodeId>| {
            let node = NewNode::note(title, "").with_kind(kind);
            let id = space.create_node(node, &ada).unwrap().id;
            if let Some(of) = of {
                space.link(&id, &of, link_kinds::PART_OF, &ada).unwrap();
            }
            id
        };
        let garden = make("Garden plan", "project", None);
        let trees = make("Trees", "project", Some(garden));
        make("Plums", "note", Some(trees));
        make("Beds", "note", Some(garden));
        make("Salaries", "note", None);
        let other = make("Work", "project", None);
        make("Raise", "note", Some(other));
        let beds = make("Not a project", "note", None);

        let of = |project| LinkScope {
            project: Some(project),
            everything: true,
        };
        let (contents, _, nodes) = collect(&space, &of(garden)).unwrap();
        assert_eq!(contents.name, "Garden plan");
        assert_eq!(texts(&nodes), ["Beds", "Garden plan", "Plums", "Trees"]);
        assert!(collect(&space, &of(beds)).is_err());
    }

    #[test]
    fn nothing_but_the_words_of_another_space_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        let body = "See [[knode:01JZWORK000000000000000000/01JZN0TE000000000000000000|the plan]] \
                    and [[Plums]].";
        let id = space
            .create_node(NewNode::note("Beds", body), &ada)
            .unwrap()
            .id;
        let secret = &b"the bytes of a file"[..];
        space.attach(&id, "map.txt", secret, &ada).unwrap();
        let (_, _, nodes) = collect(&space, &LinkScope::default()).unwrap();
        // The whole of it: no ids, dates, authors, tags nor files.
        let only = json!({ "title": "Beds", "body": "See the plan and [[Plums]]." });
        assert_eq!(nodes, [only]);
    }

    #[test]
    fn too_much_is_said_before_it_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let (mut space, ada) = space(dir.path());
        for n in 0..3 {
            let body = "x".repeat(3_000_000);
            let node = NewNode::note(format!("Long {n}"), body);
            space.create_node(node, &ada).unwrap();
        }
        let contents = link_contents(&space, &LinkScope::default()).unwrap();
        assert!(contents.too_large && contents.notes == 3);
    }
}

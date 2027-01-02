//! The conformance suite of the format (`core/conformance/`), run against this core.
//!
//! This one program is both sides of it. `cargo test` starts it without arguments, and it runs the
//! suite's own runner, `run.py` (Python 3.9 or newer); the runner starts it again as `adapter`,
//! which answers the operations of the suite with the core. To run the suite by hand:
//!
//! ```sh
//! python3 conformance/run.py -v -- cargo test -q -p knode-service --test conformance -- adapter
//! ```

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, ExitCode};

use knode_format::{
    ActorKind, ChunkVector, EmbeddingModelSpec, Error, FileRename, FolderSpec, GrantLevel,
    GraphViewSpec, GroupSpec, ImportedNode, LinkKindSpec, NewNode, NodeId, NodeUpdate,
    PositionSpec, Properties, Provenance, SearchMode, Space, StaleNode, Timestamp, chunk_markdown,
};
use knode_service::{conformance, markdown::record_path};
use knode_sync::{BodyEdit, Docs};
use serde_json::{Map, Value, json};

/// Cases where the core does not do what the specification says. Each is an open question of the
/// format; the suite fails when one of them passes, so the list stays true.
const KNOWN: &[&str] = &[
    // A space nobody has set up yet gets no conversations: knodemd/format#56.
    "route-new-space",
];

fn main() -> ExitCode {
    if std::env::args().any(|arg| arg == "adapter") {
        adapter();
        return ExitCode::SUCCESS;
    }
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/run.py");
    let me = std::env::current_exe().expect("this program has a path");
    let mut run = Command::new("python3");
    run.arg(suite).arg("--all");
    for case in KNOWN {
        run.args(["--known", case]);
    }
    let status = run
        .arg("--")
        .arg(me)
        .arg("adapter")
        .status()
        .expect("the conformance suite needs python3");
    if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Answers one JSON request on each line of the standard input.
fn adapter() {
    let mut core = Core::default();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.expect("a line")).expect("a request");
        let answer = core
            .answer(&Request(&request))
            .unwrap_or_else(|Refused(code, message)| json!({ "error": code, "message": message }));
        let mut out = std::io::stdout().lock();
        writeln!(out, "{answer}").expect("the runner reads the answers");
        out.flush().expect("the runner reads the answers");
    }
}

/// An error, as the suite names it, and what the core says.
struct Refused(&'static str, String);

impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        let code = match &error {
            Error::NotASpace(_) => "not-a-space",
            Error::Manifest(_) => "invalid-manifest",
            Error::UnsupportedFormat { .. } => "unsupported-format",
            Error::NewerSchema { .. } => "unsupported-schema",
            Error::MismatchedSpace { .. } => "id-mismatch",
            Error::NotFound(_) => "not-found",
            Error::Invalid(_) | Error::AlreadyExists(_) => "invalid",
            Error::PersonOnly(_) => "person-only",
            Error::AlreadyUndone { .. } => "already-undone",
            Error::UndoConflict { .. } => "conflict",
            Error::CannotUndo { .. } => "cannot-undo",
            Error::LinkKindInUse { .. } => "in-use",
            Error::Sqlite(e) if e.to_string().contains("not a database") => "invalid-database",
            _ => "other",
        };
        Refused(code, error.to_string())
    }
}

impl From<knode_sync::Error> for Refused {
    fn from(error: knode_sync::Error) -> Self {
        match error {
            knode_sync::Error::Format(error) => error.into(),
            error => Refused("other", error.to_string()),
        }
    }
}

/// The fields of a request.
struct Request<'a>(&'a Value);

impl<'a> Request<'a> {
    fn text(&self, key: &str) -> &'a str {
        self.0[key].as_str().unwrap_or_default()
    }

    fn some(&self, key: &str) -> Option<String> {
        self.0[key].as_str().map(str::to_string)
    }

    fn whole(&self, key: &str) -> i64 {
        self.0[key].as_i64().unwrap_or_default()
    }

    fn real(&self, key: &str) -> f64 {
        self.0[key].as_f64().unwrap_or_default()
    }

    fn id(&self, key: &str) -> Result<NodeId, Error> {
        NodeId::parse(self.text(key))
    }

    fn read<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> T {
        match &self.0[key] {
            Value::Null => T::default(),
            value => serde_json::from_value(value.clone()).expect("a value of the right type"),
        }
    }

    fn who(&self, key: &str) -> Provenance {
        let who = Request(&self.0[key]);
        let kind = match who.text("kind") {
            "person" => ActorKind::Person,
            "agent" => ActorKind::Agent,
            _ => ActorKind::System,
        };
        Provenance {
            kind,
            actor: who.text("actor").into(),
            session: who.some("session").filter(|s| !s.is_empty()),
            source: who.some("source").filter(|s| !s.is_empty()),
        }
    }

    fn new_node(&self) -> NewNode {
        NewNode {
            kind: self.text("kind").into(),
            title: self.text("title").into(),
            body: self.text("body").into(),
            tags: self.read("tags"),
        }
    }

    fn vector(&self) -> Vec<f32> {
        self.read("vector")
    }
}

fn who(by: &Provenance) -> Value {
    json!({
        "kind": by.kind.as_str(),
        "actor": by.actor,
        "session": by.session.as_deref().unwrap_or_default(),
        "source": by.source.as_deref().unwrap_or_default(),
    })
}

fn on(capture: bool) -> &'static str {
    if capture { "on" } else { "off" }
}

#[derive(Default)]
struct Core {
    /// The spaces that are open, by what the case calls them.
    spaces: BTreeMap<String, Space>,
    docs: Docs,
}

/// What the suite calls the space of a request: the first one when it does not say.
fn called(ask: &Request, key: &str) -> String {
    ask.some(key).unwrap_or_else(|| "first".into())
}

/// Paths are recorded with the home folder of this machine: the suite says which it is.
fn live_in(home: &str) {
    // SAFETY: the adapter has one thread.
    unsafe { std::env::set_var("HOME", home) };
}

impl Core {
    fn answer(&mut self, ask: &Request) -> Result<Value, Refused> {
        let op = ask.text("op");
        match op {
            "open" | "create" => {
                let path = ask.text("path");
                let space = if op == "open" {
                    Space::open(path)?
                } else {
                    Space::create(path, ask.text("name"))?
                };
                let manifest = space.manifest();
                let answer = json!({ "id": manifest.id, "name": manifest.name });
                self.spaces.insert(called(ask, "in"), space);
                return Ok(answer);
            }
            "record-path" => {
                live_in(ask.text("home"));
                return Ok(json!({ "path": record_path(Path::new(ask.text("path"))) }));
            }
            "matches" => {
                let mut paths: Vec<String> = ask.read("paths");
                paths.retain(|path| conformance::matches(ask.text("pattern"), path));
                return Ok(json!({ "matches": paths }));
            }
            "route" => return self.route(ask),
            "move-project" | "undo-move" => return self.across(op, ask),
            "markdown" => {
                let read = knode_md::extract(ask.text("text"));
                let links: Vec<Value> = read
                    .links
                    .iter()
                    .map(|link| {
                        json!({
                            "destination": link.destination,
                            "label": link.label,
                            "embed": link.embed,
                        })
                    })
                    .collect();
                return Ok(json!({ "plain": read.plain, "links": links }));
            }
            "chunks" => {
                let chunks: Vec<Value> = chunk_markdown(ask.text("text"))
                    .iter()
                    .map(|c| json!({ "start": c.start, "end": c.end, "heading": c.heading }))
                    .collect();
                return Ok(json!({ "chunks": chunks }));
            }
            _ => {}
        }
        let space = self
            .spaces
            .get_mut(&called(ask, "in"))
            .expect("the space is open");
        match read(space, op, ask) {
            None => write(space, &mut self.docs, op, ask),
            Some(answer) => answer,
        }
    }

    /// The spaces a conversation goes to.
    fn route(&self, ask: &Request) -> Result<Value, Refused> {
        live_in(ask.text("home"));
        let id = |name: String| self.spaces[&name].manifest().id.clone();
        let found = conformance::destinations(
            self.spaces.values(),
            ask.some("default").map(id),
            Path::new(ask.text("path")),
            Path::new(ask.text("file")),
        )?;
        let names = self
            .spaces
            .iter()
            .filter(|(_, space)| found.contains(&space.manifest().id));
        Ok(json!({ "spaces": names.map(|(name, _)| name).collect::<Vec<_>>() }))
    }

    /// The operations that write two spaces.
    fn across(&mut self, op: &str, ask: &Request) -> Result<Value, Refused> {
        let by = &ask.who("by");
        let here = called(ask, "in");
        let mut space = self.spaces.remove(&here).expect("the space is open");
        let key = if op == "undo-move" { "other" } else { "to" };
        let other = self
            .spaces
            .get_mut(ask.text(key))
            .expect("the other space is open");
        let done = match op {
            "undo-move" => space.undo_move(ask.whole("change"), other, by).map(drop),
            _ => ask
                .id("id")
                .and_then(|id| space.move_project(&id, other, by).map(drop)),
        };
        self.spaces.insert(here, space);
        done?;
        Ok(json!({}))
    }
}

/// The operations that only read, or `None` for another one.
fn read(space: &Space, op: &str, ask: &Request) -> Option<Result<Value, Refused>> {
    let answer = || -> Result<Option<Value>, Refused> {
        Ok(Some(match op {
            "node" => node(space, &ask.id("id")?)?,
            "links" => {
                let mut links = space.node_links(&ask.id("id")?)?;
                links.sort_by_key(|l| (l.link.kind.clone(), l.node, l.outgoing));
                let links: Vec<Value> = links
                    .iter()
                    .map(|l| {
                        json!({
                            "kind": l.link.kind,
                            "node": l.node,
                            "outgoing": l.outgoing,
                            "label": l.label,
                        })
                    })
                    .collect();
                json!({ "links": links })
            }
            "unresolved" => json!({ "targets": space.unresolved_links(&ask.id("id")?)? }),
            "history" => {
                let mut versions = space.history(&ask.id("id")?)?;
                versions.sort_by_key(|v| v.seq);
                let versions: Vec<Value> = versions
                    .iter()
                    .map(|v| {
                        json!({
                            "seq": v.seq,
                            "op": v.op,
                            "changed_at": v.changed_at,
                            "by": who(&v.changed_by),
                            "kind": v.kind,
                            "title": v.title,
                            "body": v.body,
                            "tags": v.tags,
                            "change": v.change_id,
                            "restored_from": v.restored_from,
                        })
                    })
                    .collect();
                json!({ "versions": versions })
            }
            "changes" => {
                let mut changes = space.changes_of(ask.text("subject"), 100)?;
                changes.sort_by_key(|c| c.id);
                let changes: Vec<Value> = changes
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "changed_at": c.changed_at,
                            "by": who(&c.changed_by),
                            "action": c.action,
                            "subject": c.subject,
                            "undoes": c.undoes,
                            "detail": c.detail,
                        })
                    })
                    .collect();
                json!({ "changes": changes })
            }
            "settings" => json!({ "settings": space.settings()? }),
            "folders" => {
                let mut folders = space.folders()?;
                folders.sort_by(|a, b| a.id.cmp(&b.id));
                let folders: Vec<Value> = folders
                    .iter()
                    .map(|f| {
                        json!({
                            "id": f.id,
                            "kind": f.kind,
                            "path": f.path,
                            "capture": on(f.capture),
                            "rules": f.rules,
                        })
                    })
                    .collect();
                json!({ "folders": folders })
            }
            "agents" => agents(space)?,
            "level" => {
                let level = conformance::level(space, ask.text("agent"), ask.text("fingerprint"))?;
                json!({ "level": level.as_str() })
            }
            "export" => {
                knode_vault::export(space, ask.text("path"))
                    .map_err(|e| Refused("other", e.to_string()))?;
                json!({})
            }
            "link-kinds" => {
                let kinds: Vec<_> = space.link_kinds()?;
                let kinds: Vec<_> = kinds.iter().filter(|k| !k.built_in).collect();
                json!({ "kinds": kinds })
            }
            "views" => views(space)?,
            "blob" => {
                let bytes = space
                    .read_blob(ask.text("hash"))?
                    .ok_or_else(|| Refused("not-found", "no such file in blobs/".into()))?;
                json!({ "text": String::from_utf8_lossy(&bytes) })
            }
            "search" => {
                let mode = match ask.text("mode") {
                    "meaning" => SearchMode::Meaning,
                    "hybrid" => SearchMode::Hybrid,
                    _ => SearchMode::Words,
                };
                let vector = ask.vector();
                let vector = (!vector.is_empty()).then_some(vector.as_slice());
                let limit = ask.0["limit"].as_u64().unwrap_or(20) as usize;
                let found = space.hybrid_search(ask.text("query"), vector, mode, limit)?;
                let nodes: Vec<_> = found.hits.iter().map(|hit| hit.node.id).collect();
                json!({ "nodes": nodes })
            }
            _ => return Ok(None),
        }))
    };
    answer().transpose()
}

fn node(space: &Space, id: &NodeId) -> Result<Value, Refused> {
    let node = space.get_node(id)?.ok_or(Error::NotFound(*id))?;
    let attachments: Vec<Value> = space
        .attachments(id)?
        .iter()
        .map(|a| {
            json!({ "name": a.name, "hash": a.hash, "size": a.size, "media_type": a.media_type })
        })
        .collect();
    Ok(json!({
        "id": node.id,
        "kind": node.kind,
        "title": node.title,
        "body": node.body,
        "tags": node.tags,
        "created_at": node.created_at,
        "updated_at": node.updated_at,
        "created_by": who(&node.created_by),
        "updated_by": who(&node.updated_by),
        "properties": space.properties(id)?,
        "attachments": attachments,
    }))
}

fn agents(space: &Space) -> Result<Value, Refused> {
    let mut agents = space.agents()?;
    agents.sort_by(|a, b| a.id.cmp(&b.id));
    let mut answer = Vec::new();
    for agent in agents {
        let mut keys = space.agent_keys(&agent.id)?;
        keys.sort_by(|a, b| a.fingerprint.cmp(&b.fingerprint));
        let keys: Vec<Value> = keys
            .iter()
            .map(|k| json!({ "fingerprint": k.fingerprint, "valid": k.revoked_at.is_none() }))
            .collect();
        answer.push(json!({
            "id": agent.id,
            "name": agent.name,
            "kind": agent.kind,
            "level": space.grant(&agent.id)?.as_str(),
            "keys": keys,
        }));
    }
    Ok(json!({ "agents": answer }))
}

fn views(space: &Space) -> Result<Value, Refused> {
    let mut views = space.views()?;
    views.sort_by(|a, b| a.id.cmp(&b.id));
    let mut answer = Vec::new();
    for view in views {
        let mut positions = space.positions(&view.id)?;
        positions.sort_by_key(|p| p.node_id);
        let positions: Vec<Value> = positions
            .iter()
            .map(|p| {
                json!({
                    "node": p.node_id,
                    "x": p.x,
                    "y": p.y,
                    "width": p.width,
                    "height": p.height,
                    "z": p.z,
                    "display": p.display,
                    "group": p.group_id,
                })
            })
            .collect();
        answer.push(json!({
            "id": view.id,
            "kind": view.kind,
            "name": view.name,
            "node": view.node_id,
            "settings": view.settings,
            "positions": positions,
            "groups": space.groups(&view.id)?,
        }));
    }
    Ok(json!({ "views": answer }))
}

/// The operations that write. Those that make something answer with its `id`.
fn write(space: &mut Space, docs: &mut Docs, op: &str, ask: &Request) -> Result<Value, Refused> {
    let by = &ask.who("by");
    let mut answer = Map::new();
    let mut made = |id: String| {
        answer.insert("id".into(), id.into());
    };
    match op {
        "rename-space" => space.rename(ask.text("name"))?,
        "create-node" => {
            let properties: Properties = ask.read("properties");
            let node = space.create_node_with_properties(ask.new_node(), &properties, by)?;
            made(node.id.to_string());
        }
        "import-node" => {
            let imported = ImportedNode {
                id: ask.id("id")?,
                node: ask.new_node(),
                created_at: Timestamp(ask.whole("created_at")),
                updated_at: Timestamp(ask.whole("updated_at")),
                created_by: ask.who("created_by"),
                updated_by: ask.who("updated_by"),
            };
            space.import_node(imported, &Properties::new(), by)?;
        }
        "update-node" => {
            let update = NodeUpdate {
                kind: ask.some("kind"),
                title: ask.some("title"),
                body: ask.some("body"),
                tags: ask.read("tags"),
            };
            if ask.0["run"] == true {
                space.update_node_coalescing(&ask.id("id")?, update, by)?;
            } else {
                space.update_node(&ask.id("id")?, update, by)?;
            }
        }
        "delete-node" => space.delete_node(&ask.id("id")?, by)?,
        "purge-node" => drop(space.purge(&ask.id("id")?, by)?),
        "restore" => drop(space.restore(&ask.id("id")?, ask.whole("version"), by)?),
        "undo" => drop(space.undo(ask.whole("change"), by, false)?),
        "link" => drop(space.link(&ask.id("from")?, &ask.id("to")?, ask.text("kind"), by)?),
        "unlink" => {
            space.unlink_by(&ask.id("from")?, &ask.id("to")?, ask.text("kind"), by)?;
        }
        "set-properties" => {
            space.set_properties(&ask.id("id")?, &ask.read("properties"), by)?;
        }
        "remove-property" => {
            space.remove_property(&ask.id("id")?, ask.text("key"))?;
        }
        "set-setting" => {
            space.set_setting(ask.text("key"), ask.some("value").as_deref(), by)?;
        }
        "set-folder" => {
            let spec = FolderSpec {
                id: ask.some("id"),
                kind: ask.text("kind").into(),
                path: ask.text("path").into(),
                capture: ask.text("capture") == "on",
                rules: ask.0["rules"].clone(),
            };
            made(space.set_folder(&spec, by)?.id);
        }
        "remove-folder" => {
            space.remove_folder(ask.text("id"), by)?;
        }
        "add-agent" => made(
            space
                .add_agent(None, ask.text("name"), ask.text("kind"), by)?
                .id,
        ),
        "add-key" => {
            space.add_agent_key(ask.text("agent"), ask.text("fingerprint"), by)?;
        }
        "revoke-key" => {
            space.revoke_agent_key(ask.text("fingerprint"), by)?;
        }
        "set-grant" => {
            let level = match ask.text("level") {
                "read" => GrantLevel::Read,
                "write" => GrantLevel::Write,
                _ => GrantLevel::None,
            };
            space.set_grant(ask.text("agent"), level, by)?;
        }
        "set-link-kind" => {
            let spec: LinkKindSpec =
                serde_json::from_value(ask.0.clone()).expect("the fields of a link kind");
            space.set_link_kind(&spec, by)?;
        }
        "remove-link-kind" => {
            space.remove_link_kind(ask.text("kind"), by)?;
        }
        "set-view" => {
            let spec = GraphViewSpec {
                id: ask.some("id"),
                name: ask.text("name").into(),
                filter: ask.read("filter"),
            };
            made(space.set_graph_view(&spec, by)?.id);
        }
        "remove-view" => {
            space.remove_view(ask.text("id"), by)?;
        }
        "create-canvas" => made(space.create_canvas(ask.new_node(), by)?.id),
        "place" => {
            let mut positions = Vec::new();
            for position in ask.0["positions"].as_array().into_iter().flatten() {
                let position = Request(position);
                positions.push(PositionSpec {
                    node_id: position.id("node")?,
                    x: position.real("x"),
                    y: position.real("y"),
                    size: position.0["width"]
                        .as_f64()
                        .zip(position.0["height"].as_f64()),
                    z: position.whole("z"),
                    display: position.read("display"),
                    group_id: position.some("group"),
                });
            }
            space.set_positions(ask.text("view"), &positions, by)?;
        }
        "set-group" => {
            let spec = GroupSpec {
                id: ask.some("id"),
                label: ask.text("label").into(),
                x: ask.real("x"),
                y: ask.real("y"),
                width: ask.real("width"),
                height: ask.real("height"),
                display: ask.read("display"),
            };
            made(space.set_group(ask.text("view"), &spec, by)?.id);
        }
        "remove-group" => {
            space.remove_group(ask.text("id"))?;
        }
        "attach" => {
            let text = ask.text("text").as_bytes();
            let attached = space.attach(&ask.id("id")?, ask.text("name"), text, by)?;
            answer.insert("name".into(), attached.name.into());
        }
        "detach" => {
            space.detach(&ask.id("id")?, ask.text("name"), by)?;
        }
        "discard" => {
            let (id, name) = (ask.id("id")?, ask.text("name"));
            let attached = space.attachments(&id)?;
            let file = attached.iter().find(|a| a.name == name);
            let file = file.ok_or_else(|| Refused("not-found", format!("no file {name}")))?;
            let copy = Request(&ask.0["copy"]);
            let mut text = copy.text("text").as_bytes();
            let copy = copy.0.is_object().then(|| {
                let text: &mut dyn std::io::Read = &mut text;
                (copy.text("name"), text)
            });
            let same = |_: &_, _: &_, _: &str, _: &str| FileRename::default();
            space.discard(&id, name, &file.hash, copy, same, by)?;
        }
        "file-conversations" => {
            live_in(ask.text("home"));
            conformance::file_conversations(space, by)?;
        }
        "purge-blobs" => drop(space.purge_blobs(by)?),
        "add-model" => {
            let spec = EmbeddingModelSpec::new(ask.text("name"), ask.read("dimensions"));
            let model = space.add_embedding_model(&spec, by)?;
            answer.insert("id".into(), model.id.into());
        }
        "use-model" => space.use_embedding_model(ask.whole("model"), by)?,
        "embed" => {
            let id = ask.id("node")?;
            let node = space.get_node(&id)?.ok_or(Error::NotFound(id))?;
            let stale = StaleNode {
                id,
                plain: knode_md::plain_text(&node.body),
                title: node.title,
                body: node.body,
            };
            let chunks: Vec<ChunkVector> = stale
                .chunks()
                .into_iter()
                .map(|chunk| ChunkVector {
                    chunk,
                    vector: ask.vector(),
                })
                .collect();
            if !space.store_chunks(ask.whole("model"), &stale, &chunks)? {
                return Err(Refused("other", "the node changed".into()));
            }
        }
        "document" => {
            let document = docs.open_doc(space, &ask.id("id")?)?;
            answer.insert("text".into(), document.text.into());
        }
        "sync-body" => drop(docs.write_doc_to_sqlite(space, &ask.id("id")?)?),
        "compact" => drop(docs.compact(space, &ask.id("id")?)?),
        "edit-body" => {
            let edit = BodyEdit::text(ask.text("body"));
            docs.apply_local_edit(space, &ask.id("id")?, edit, by)?;
        }
        _ => return Err(Refused("unsupported", format!("no operation {op:?}"))),
    }
    Ok(Value::Object(answer))
}

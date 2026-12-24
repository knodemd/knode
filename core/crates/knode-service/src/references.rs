//! References to nodes of other spaces, `[[knode:<space id>/<node id>|text]]` (section 7.6 of the
//! [.knode specification](https://github.com/knodemd/format)).
//!
//! Every call of a person or an agent passes through [`run`]. On the way in, the
//! `[[Space:Title]]` they typed is stored by id when it names one node of a space they can read.
//! On the way out, a reference an agent cannot follow is the author's words alone, whatever the
//! reason: no access, no such node, or no such space on this device.
//!
//! Spaces are locked one at a time here, never one inside another.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use knode_format::{NodeId, link_kinds};
use knode_md::{Reference, body_references, hide_references, keep_references, store_references};
use knode_sync::Version;
use knode_sync::loro::{LoroDoc, VersionVector};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::auth::{AgentSession, readable_spaces};
use crate::protocol::*;
use crate::server::{State, call, known_spaces, lock_ignoring_poison, params, to_value};

/// A reference in the text of a node that its reader can follow: an item of the result of
/// `links.references`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceReference {
    /// Always `refers-to`.
    pub kind: String,
    /// The words the author wrote.
    pub text: String,
    /// The space of the node, as the service opened it.
    pub space: PathBuf,
    /// The id of that space.
    pub space_id: String,
    /// The name of that space.
    pub space_name: String,
    /// The node.
    pub node: NodeId,
    /// Its title now.
    pub title: String,
    /// Its kind.
    pub node_kind: String,
}

/// Who reads and writes.
#[derive(Clone, Copy)]
pub(crate) enum Reader<'a> {
    /// The person: every space of this device.
    Person,
    /// An agent: the spaces it was given.
    Agent(&'a AgentSession),
}

/// A space the reader can read.
struct Place {
    path: PathBuf,
    id: String,
    name: String,
}

/// The nodes references point at, looked up once each, in the spaces one reader can read.
struct Targets<'a> {
    state: &'a State,
    reader: Reader<'a>,
    places: Option<Vec<Place>>,
    found: HashMap<(String, String), Option<SpaceReference>>,
}

impl<'a> Targets<'a> {
    fn new(state: &'a State, reader: Reader<'a>) -> Self {
        Targets {
            state,
            reader,
            places: None,
            found: HashMap::new(),
        }
    }

    fn places(&mut self) -> &[Place] {
        let (state, reader) = (self.state, self.reader);
        self.places.get_or_insert_with(|| {
            let paths = match reader {
                Reader::Person => known_spaces(state),
                Reader::Agent(agent) => readable_spaces(state, agent)
                    .into_iter()
                    .map(|(path, _, _)| path)
                    .collect(),
            };
            let mut places: Vec<Place> = Vec::new();
            for path in paths {
                let Ok(space) = state.space(&path) else {
                    continue;
                };
                let space = lock_ignoring_poison(&space);
                if !places.iter().any(|p| p.path == space.path()) {
                    places.push(Place {
                        path: space.path().to_path_buf(),
                        id: space.manifest().id.to_ascii_uppercase(),
                        name: space.manifest().name.clone(),
                    });
                }
            }
            places
        })
    }

    /// The node a reference points at, if the reader can read it now.
    fn find(&mut self, reference: &Reference) -> Option<SpaceReference> {
        let key = (reference.space.clone(), reference.node.clone());
        if let Some(found) = self.found.get(&key) {
            return found.clone();
        }
        let state = self.state;
        let found = NodeId::parse(&reference.node).ok().and_then(|id| {
            self.places()
                .iter()
                .filter(|p| p.id == reference.space)
                .find_map(|place| {
                    let space = state.space(&place.path).ok()?;
                    let node = lock_ignoring_poison(&space).get_node(&id).ok()??;
                    Some(SpaceReference {
                        kind: link_kinds::REFERS_TO.into(),
                        text: String::new(),
                        space: place.path.clone(),
                        space_id: place.id.clone(),
                        space_name: place.name.clone(),
                        node: id,
                        title: node.title,
                        node_kind: node.kind,
                    })
                })
        });
        self.found.insert(key, found.clone());
        found
    }

    fn hidden(&mut self, reference: &Reference) -> bool {
        self.find(reference).is_none()
    }

    /// `text` with what was typed as `[[Space:Title]]` stored by id. What `before` already had
    /// stays as it was typed: another writer, who may read other spaces, left it so.
    fn store(&mut self, source: &Path, node: Option<&NodeId>, text: &str, before: &str) -> String {
        let old: HashSet<String> = knode_md::typed_references(before)
            .into_iter()
            .map(|t| t.destination)
            .collect();
        let state = self.state;
        let Ok(own) = state.space(source) else {
            return text.to_owned();
        };
        store_references(text, |typed| {
            if old.contains(&typed.destination) || typed.readings().is_empty() {
                return None;
            }
            // A title of the same space wins, colon and all.
            let (own_path, here) = {
                let own = lock_ignoring_poison(&own);
                (
                    own.path().to_path_buf(),
                    own.names_here(node, &typed.destination).unwrap_or(true),
                )
            };
            if here {
                return None;
            }
            let mut found = Vec::new();
            for place in self.places() {
                if place.path == own_path {
                    continue;
                }
                let Ok(space) = state.space(&place.path) else {
                    continue;
                };
                let named = lock_ignoring_poison(&space)
                    .named_by(typed)
                    .unwrap_or_default();
                found.extend(
                    named
                        .into_iter()
                        .map(|(id, title)| (place.id.clone(), id.to_string(), title)),
                );
            }
            match found.len() {
                1 => found.pop(),
                _ => None,
            }
        })
    }
}

/// Runs a method for `reader`, whose access was checked. Blocking, and with no space locked.
pub(crate) fn run(
    state: &State,
    reader: Reader<'_>,
    method: &str,
    mut raw: Value,
) -> Result<Value, RpcError> {
    let mut targets = Targets::new(state, reader);
    let result = match method {
        methods::LINKS_REFERENCES => references(state, &mut targets, raw),
        methods::VAULT_EXPORT => export(state, &mut targets, raw),
        methods::NODE_CREATE => {
            if let (Some(space), Some(body)) = (path_of(&raw), text_of(&raw, "body")) {
                raw["body"] = Value::String(targets.store(&space, None, &body, ""));
            }
            call(state, method, raw)
        }
        methods::NODE_UPDATE => {
            for_whole_text(state, &mut targets, &mut raw, "body");
            call(state, method, raw)
        }
        methods::DOC_EDIT => edit(state, &mut targets, raw),
        _ => call(state, method, raw),
    };
    match reader {
        Reader::Person => result,
        Reader::Agent(_) => match result {
            Ok(mut value) => {
                hide_in(&mut value, &mut targets);
                Ok(value)
            }
            Err(mut error) => {
                hide_text(&mut error.message, &mut targets);
                if let Some(data) = &mut error.data {
                    hide_in(data, &mut targets);
                }
                Err(error)
            }
        },
    }
}

/// `links.references`: the references in a node's text that the reader can follow.
fn references(state: &State, targets: &mut Targets<'_>, raw: Value) -> Result<Value, RpcError> {
    let p: NodeParams = params(methods::LINKS_REFERENCES, raw)?;
    let body = {
        let space = state.space(&p.space)?;
        let space = lock_ignoring_poison(&space);
        space.get_node(&p.id)?.map(|n| n.body)
    };
    let mut out: Vec<SpaceReference> = Vec::new();
    for reference in body_references(&body.unwrap_or_default()) {
        if let Some(found) = targets.find(&reference) {
            let found = SpaceReference {
                text: reference.text,
                ..found
            };
            if !out.contains(&found) {
                out.push(found);
            }
        }
    }
    to_value(out)
}

/// `vault.export`: the files have the references their reader can follow, and the words of the
/// rest.
fn export(state: &State, targets: &mut Targets<'_>, raw: Value) -> Result<Value, RpcError> {
    let p: VaultExportParams = params(methods::VAULT_EXPORT, raw)?;
    crate::server::require_absolute_dir(&p.dir)?;
    let space = state.space(&p.space)?;
    let bodies = lock_ignoring_poison(&space).bodies_with_references()?;
    let mut followed = HashSet::new();
    for (_, body) in bodies {
        for reference in knode_md::all_references(&body) {
            if !targets.hidden(&reference) {
                followed.insert((reference.space, reference.node));
            }
        }
    }
    let space = lock_ignoring_poison(&space);
    to_value(knode_vault::export_for(&space, &p.dir, followed)?)
}

/// `doc.edit`: the edit as it was made, then a second one that stores by id what it typed. The
/// editor gets the new text with the answer, as it gets anyone else's edit.
fn edit(state: &State, targets: &mut Targets<'_>, mut raw: Value) -> Result<Value, RpcError> {
    if matches!(targets.reader, Reader::Agent(_)) {
        whole_text(state, targets, &mut raw)?;
    }
    let (Some(space), Some(id)) = (path_of(&raw), node_of(&raw)) else {
        return call(state, methods::DOC_EDIT, raw);
    };
    let by = raw.get("by").cloned();
    let before = body_of(state, &space, &id).unwrap_or_default();
    let mut result = call(state, methods::DOC_EDIT, raw)?;
    let after = body_of(state, &space, &id).unwrap_or_default();
    let stored = targets.store(&space, Some(&id), &after, &before);
    if stored != after {
        let second = call(
            state,
            methods::DOC_EDIT,
            json!({
                "space": space,
                "id": id,
                "version": result["version"],
                "text": stored,
                "by": by,
            }),
        )?;
        result["version"] = second["version"].clone();
        result["text"] = match second["text"].clone() {
            Value::Null => Value::String(stored),
            text => text,
        };
    }
    Ok(result)
}

/// A new full text, in `key` of the params: the references an agent was not shown are put back,
/// and what the writer typed is stored by id.
fn for_whole_text(state: &State, targets: &mut Targets<'_>, raw: &mut Value, key: &str) {
    let (Some(space), Some(id), Some(mut text)) = (path_of(raw), node_of(raw), text_of(raw, key))
    else {
        return;
    };
    let now = body_of(state, &space, &id).unwrap_or_default();
    if matches!(targets.reader, Reader::Agent(_)) {
        let mut read = text_at(state, &space, &id, text_of(raw, "version").as_deref())
            .unwrap_or_else(|| now.clone());
        if let Some(base) = text_of(raw, "base") {
            read = keep_references(&read, &base, |r| targets.hidden(r));
            raw["base"] = Value::String(read.clone());
        }
        text = keep_references(&read, &text, |r| targets.hidden(r));
    }
    raw[key] = Value::String(targets.store(&space, Some(&id), &text, &now));
    // What was just stored by id is so in the text the writer started from too, or the two would
    // be merged as different changes.
    if let Some(base) = text_of(raw, "base") {
        raw["base"] = Value::String(targets.store(&space, Some(&id), &base, &now));
    }
}

/// An agent's `doc.edit` in terms of the text as it is stored: splices count in the text the
/// agent was shown, which is shorter when a reference in it is hidden.
fn whole_text(state: &State, targets: &mut Targets<'_>, raw: &mut Value) -> Result<(), RpcError> {
    #[derive(Deserialize)]
    struct Edit {
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        splices: Option<Vec<DocSplice>>,
        #[serde(default)]
        text: Option<String>,
    }
    let (Some(space), Some(id)) = (path_of(raw), node_of(raw)) else {
        return Ok(());
    };
    let Ok(edit) = serde_json::from_value::<Edit>(raw.clone()) else {
        return Ok(());
    };
    let Some(read) = text_at(state, &space, &id, edit.version.as_deref()) else {
        return Ok(());
    };
    let shown = hide_references(&read, |r| targets.hidden(r)).into_owned();
    if shown == read {
        return Ok(());
    }
    let text = match (edit.splices, edit.text) {
        (Some(splices), None) => {
            let mut text: Vec<char> = shown.chars().collect();
            for splice in splices {
                let len = text.len();
                let end = splice
                    .at
                    .checked_add(splice.delete)
                    .filter(|end| *end <= len)
                    .ok_or_else(|| {
                        RpcError::from(knode_format::Error::Invalid(format!(
                            "a splice at {} deleting {} is past the end of a text of {len} \
                             characters",
                            splice.at, splice.delete
                        )))
                    })?;
                text.splice(splice.at..end, splice.insert.chars());
            }
            text.into_iter().collect()
        }
        (None, Some(text)) => text,
        _ => return Ok(()),
    };
    raw["text"] = Value::String(keep_references(&read, &text, |r| targets.hidden(r)));
    if let Some(raw) = raw.as_object_mut() {
        raw.remove("splices");
    }
    Ok(())
}

fn path_of(raw: &Value) -> Option<PathBuf> {
    raw.get("space").and_then(Value::as_str).map(PathBuf::from)
}

fn node_of(raw: &Value) -> Option<NodeId> {
    NodeId::parse(raw.get("id")?.as_str()?).ok()
}

fn text_of(raw: &Value, key: &str) -> Option<String> {
    raw.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn body_of(state: &State, space: &Path, id: &NodeId) -> Option<String> {
    let space = state.space(space).ok()?;
    let node = lock_ignoring_poison(&space).get_node(id).ok()??;
    Some(node.body)
}

/// The body of a node as it was at `version` of its document, or as it is without one. `None`
/// when there is no such node or version: the call itself says what is wrong.
fn text_at(state: &State, space: &Path, id: &NodeId, version: Option<&str>) -> Option<String> {
    let Some(version) = version else {
        return body_of(state, space, id);
    };
    let version = Version::from_json(version).ok()?;
    let space = state.space(space).ok()?;
    let mut space = lock_ignoring_poison(&space);
    let mut docs = state.docs();
    let open = docs.open_doc(&mut space, id).ok()?;
    if open.version == version {
        return Some(open.text);
    }
    if !open.version.includes(&version) {
        return None;
    }
    let all = docs
        .export_updates_since(&mut space, id, &Version::empty())
        .ok()?;
    let doc = LoroDoc::new();
    doc.import(&all).ok()?;
    let mut then = VersionVector::new();
    for (peer, count) in version.peers() {
        then.insert(peer, i32::try_from(count).ok()?);
    }
    let past = doc.fork_at(&doc.vv_to_frontiers(&then)).ok()?;
    Some(past.get_text(knode_sync::BODY).to_string())
}

/// Hides, in every text of an answer, the references its reader cannot follow.
fn hide_in(value: &mut Value, targets: &mut Targets<'_>) {
    match value {
        Value::String(text) => hide_text(text, targets),
        Value::Array(items) => items.iter_mut().for_each(|v| hide_in(v, targets)),
        Value::Object(map) => map.values_mut().for_each(|v| hide_in(v, targets)),
        _ => {}
    }
}

fn hide_text(text: &mut String, targets: &mut Targets<'_>) {
    if let std::borrow::Cow::Owned(shown) = hide_references(text, |r| targets.hidden(r)) {
        *text = shown;
    }
}

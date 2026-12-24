//! References to nodes of other spaces, for an app that opens the spaces itself. With Knode
//! Service, `links.references` answers the same and the service stores what is typed.

use knode_format as format;

use crate::{KnodeSpace, Result, parse_id};

/// A reference in the text of a node to a node of a space on this device.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SpaceReference {
    /// The words the author wrote.
    pub text: String,
    /// The id of the other space.
    pub space_id: String,
    /// Where the other space is.
    pub space_path: String,
    /// Its name.
    pub space_name: String,
    /// The node there.
    pub node: String,
    /// Its title now.
    pub title: String,
}

#[uniffi::export]
impl KnodeSpace {
    /// The references in a node's text that lead to a node of the spaces at `spaces`, every space
    /// of this device. Show any other as its words, with no link.
    pub fn references(&self, id: String, spaces: Vec<String>) -> Result<Vec<SpaceReference>> {
        let id = parse_id(&id)?;
        let body = self.lock().get_node(&id)?.map(|n| n.body);
        let written = knode_md::body_references(&body.unwrap_or_default());
        if written.is_empty() {
            return Ok(Vec::new());
        }
        let spaces = open(&spaces);
        let mut found = Vec::new();
        for reference in written {
            let there = spaces.iter().find_map(|(path, space)| {
                if !space.manifest().id.eq_ignore_ascii_case(&reference.space) {
                    return None;
                }
                let node = space.get_node(&parse_id(&reference.node).ok()?).ok()??;
                Some(SpaceReference {
                    text: reference.text.clone(),
                    space_id: reference.space.clone(),
                    space_path: path.clone(),
                    space_name: space.manifest().name.clone(),
                    node: node.id.to_string(),
                    title: node.title,
                })
            });
            if let Some(there) = there
                && !found.contains(&there)
            {
                found.push(there);
            }
        }
        Ok(found)
    }

    /// `body` with each `[[Space name:Title]]` just typed stored by id, when it names exactly one
    /// node of the spaces at `spaces` and nothing of this space. `id` is the node it is the new
    /// text of, or `None` for a new one: what its text already had stays as it is.
    pub fn storing_references(
        &self,
        id: Option<String>,
        body: String,
        spaces: Vec<String>,
    ) -> Result<String> {
        let typed = knode_md::typed_references(&body);
        if typed.is_empty() {
            return Ok(body);
        }
        let id = id.as_deref().map(parse_id).transpose()?;
        let own = self.lock();
        let before = match &id {
            Some(id) => own.get_node(id)?.map(|n| n.body).unwrap_or_default(),
            None => String::new(),
        };
        let old = knode_md::typed_references(&before);
        let is_new = |t: &knode_md::TypedReference| {
            !old.iter().any(|o| o.destination == t.destination)
                && !own.names_here(id.as_ref(), &t.destination).unwrap_or(true)
        };
        if !typed.iter().any(is_new) {
            return Ok(body);
        }
        let own_id = own.manifest().id.clone();
        let spaces = open(&spaces);
        Ok(knode_md::store_references(&body, |typed| {
            if !is_new(typed) {
                return None;
            }
            let mut found = Vec::new();
            for (_, space) in spaces.iter().filter(|(_, s)| s.manifest().id != own_id) {
                for (node, title) in space.named_by(typed).unwrap_or_default() {
                    found.push((space.manifest().id.clone(), node.to_string(), title));
                }
            }
            match found.len() {
                1 => found.pop(),
                _ => None,
            }
        }))
    }
}

/// The spaces that open, each once. One that does not is as one that is not there.
fn open(paths: &[String]) -> Vec<(String, format::Space)> {
    let mut spaces: Vec<(String, format::Space)> = Vec::new();
    for path in paths {
        if spaces.iter().any(|(p, _)| p == path) {
            continue;
        }
        if let Ok(space) = format::Space::open(path) {
            spaces.push((path.clone(), space));
        }
    }
    spaces
}

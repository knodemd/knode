//! The same interface as JSON text, for WebAssembly, where only numbers cross.
//!
//! A call is `{"method": "createNode", "space": 1, ...}` with the arguments by name, and its
//! answer `{"ok": ...}` or `{"error": {"code", "message"}}`. `open` and `create` answer with the
//! number of the space, for the next calls; `close` frees it.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Author, KnodeError, NewNode, NodeChanges, Result, Space};

/// The spaces a program has open.
#[derive(Debug, Default)]
pub struct Spaces {
    open: HashMap<u32, Arc<Space>>,
    last: u32,
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
enum Call {
    PlainText {
        markdown: String,
    },
    WikiLinks {
        markdown: String,
    },
    Create {
        path: String,
        name: String,
    },
    Open {
        path: String,
    },
    Close {
        space: u32,
    },
    Info {
        space: u32,
    },
    Node {
        space: u32,
        id: String,
    },
    Recent {
        space: u32,
        limit: u32,
    },
    Search {
        space: u32,
        query: String,
        limit: u32,
    },
    Links {
        space: u32,
        id: String,
    },
    History {
        space: u32,
        id: String,
    },
    CreateNode {
        space: u32,
        node: NewNode,
        by: Author,
    },
    UpdateNode {
        space: u32,
        id: String,
        changes: NodeChanges,
        by: Author,
    },
    SetProperties {
        space: u32,
        id: String,
        properties: HashMap<String, String>,
        by: Author,
    },
    DeleteNode {
        space: u32,
        id: String,
        by: Author,
    },
    Restore {
        space: u32,
        id: String,
        version: i64,
        by: Author,
    },
    Link {
        space: u32,
        from: String,
        kind: String,
        to: String,
        by: Author,
    },
    Unlink {
        space: u32,
        from: String,
        kind: String,
        to: String,
        by: Author,
    },
}

impl Spaces {
    /// Answers one call.
    pub fn call(&mut self, request: &str) -> String {
        let answer = serde_json::from_str(request)
            .map_err(|e| KnodeError::Invalid {
                reason: e.to_string(),
            })
            .and_then(|call| self.answer(call));
        match answer {
            Ok(value) => json!({ "ok": value }),
            Err(e) => json!({ "error": { "code": e.code(), "message": e.to_string() } }),
        }
        .to_string()
    }

    fn at(&self, space: u32) -> Result<&Space> {
        self.open
            .get(&space)
            .map(Arc::as_ref)
            .ok_or_else(|| KnodeError::Invalid {
                reason: "the space is closed".into(),
            })
    }

    fn keep(&mut self, space: Arc<Space>) -> Value {
        self.last += 1;
        self.open.insert(self.last, space);
        self.last.into()
    }

    fn answer(&mut self, call: Call) -> Result<Value> {
        Ok(match call {
            Call::PlainText { markdown } => json!(crate::plain_text(markdown)),
            Call::WikiLinks { markdown } => json!(crate::wiki_links(markdown)),
            Call::Create { path, name } => {
                let space = Space::create(path, name)?;
                self.keep(space)
            }
            Call::Open { path } => {
                let space = Space::open(path)?;
                self.keep(space)
            }
            Call::Close { space } => json!(self.open.remove(&space).is_some()),
            Call::Info { space } => {
                let space = self.at(space)?;
                json!({ "id": space.id(), "name": space.name(), "count": space.count()? })
            }
            Call::Node { space, id } => json!(self.at(space)?.node(id)?),
            Call::Recent { space, limit } => json!(self.at(space)?.recent(limit)?),
            Call::Search {
                space,
                query,
                limit,
            } => json!(self.at(space)?.search(query, limit)?),
            Call::Links { space, id } => json!(self.at(space)?.links(id)?),
            Call::History { space, id } => json!(self.at(space)?.history(id)?),
            Call::CreateNode { space, node, by } => json!(self.at(space)?.create_node(node, by)?),
            Call::UpdateNode {
                space,
                id,
                changes,
                by,
            } => json!(self.at(space)?.update_node(id, changes, by)?),
            Call::SetProperties {
                space,
                id,
                properties,
                by,
            } => json!(self.at(space)?.set_properties(id, properties, by)?),
            Call::DeleteNode { space, id, by } => json!(self.at(space)?.delete_node(id, by)?),
            Call::Restore {
                space,
                id,
                version,
                by,
            } => json!(self.at(space)?.restore(id, version, by)?),
            Call::Link {
                space,
                from,
                kind,
                to,
                by,
            } => json!(self.at(space)?.link(from, kind, to, by)?),
            Call::Unlink {
                space,
                from,
                kind,
                to,
                by,
            } => json!(self.at(space)?.unlink(from, kind, to, by)?),
        })
    }
}

/// What WebAssembly exports. The caller asks for memory with `knode_alloc`, writes a call in
/// UTF-8 there, and passes it to `knode_call`, which frees it. The answer is a pointer to its length, as four
/// bytes in little endian, and its text; the caller frees it with `knode_free`.
#[cfg(target_family = "wasm")]
mod exports {
    use std::alloc::{Layout, alloc, dealloc};
    use std::cell::RefCell;

    use super::Spaces;

    thread_local! {
        static SPACES: RefCell<Spaces> = RefCell::default();
    }

    fn layout(size: usize) -> Layout {
        Layout::from_size_align(size.max(1), 4).expect("a size that fits in memory")
    }

    #[unsafe(no_mangle)]
    extern "C" fn knode_alloc(size: usize) -> *mut u8 {
        // SAFETY: the layout is never empty.
        unsafe { alloc(layout(size)) }
    }

    /// # Safety
    /// `at` comes from `knode_alloc` or `knode_call`, with the same size.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn knode_free(at: *mut u8, size: usize) {
        // SAFETY: what the caller promises.
        unsafe { dealloc(at, layout(size)) }
    }

    /// # Safety
    /// `at` comes from `knode_alloc(size)`, and all of it was written.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn knode_call(at: *mut u8, size: usize) -> *mut u8 {
        // SAFETY: what the caller promises.
        let request = unsafe { std::slice::from_raw_parts(at, size) }.to_vec();
        // SAFETY: the request was copied, and nothing else points at it.
        unsafe { knode_free(at, size) };
        let request = String::from_utf8_lossy(&request);
        let answer = SPACES.with_borrow_mut(|spaces| spaces.call(&request));
        let out = knode_alloc(answer.len() + 4);
        // SAFETY: `out` has room for the length and the text.
        unsafe {
            std::ptr::copy_nonoverlapping((answer.len() as u32).to_le_bytes().as_ptr(), out, 4);
            std::ptr::copy_nonoverlapping(answer.as_ptr(), out.add(4), answer.len());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_space_is_written_and_read_as_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Garden.knode");
        let mut spaces = Spaces::default();
        let mut ask = |call: Value| -> Value {
            serde_json::from_str(&spaces.call(&call.to_string())).unwrap()
        };
        let by = json!({ "name": "Ada" });
        let space = &ask(json!({ "method": "create", "path": path, "name": "Garden" }))["ok"];
        let beds = ask(json!({ "method": "createNode", "space": space, "by": by,
            "node": { "title": "Beds", "body": "Tomato.", "properties": { "mood": "good" } } }));
        let id = &beds["ok"]["id"];
        ask(json!({ "method": "createNode", "space": space, "by": by,
            "node": { "title": "Plan", "body": "See [[Beds]]." } }));
        let links = ask(json!({ "method": "links", "space": space, "id": id }));
        assert_eq!(links["ok"][0]["title"], "Plan");
        assert_eq!(links["ok"][0]["label"], "mentioned in");

        ask(
            json!({ "method": "updateNode", "space": space, "id": id, "by": by,
            "changes": { "body": "Basil." } }),
        );
        let found = ask(json!({ "method": "search", "space": space, "query": "bas", "limit": 5 }));
        assert_eq!(&found["ok"][0]["id"], id);
        ask(json!({ "method": "deleteNode", "space": space, "id": id, "by": by }));
        let versions = ask(json!({ "method": "history", "space": space, "id": id }));
        assert_eq!(versions["ok"][0]["operation"], "delete");
        let first = &versions["ok"][2]["number"];
        let back = ask(
            json!({ "method": "restore", "space": space, "id": id, "version": first, "by": by }),
        );
        assert_eq!(back["ok"]["body"], "Tomato.");

        assert_eq!(
            ask(json!({ "method": "close", "space": space }))["ok"],
            true
        );
        let closed = ask(json!({ "method": "info", "space": space }));
        assert_eq!(closed["error"]["code"], "invalid");
        let missing = ask(json!({ "method": "open", "path": dir.path().join("No.knode") }));
        assert_eq!(missing["error"]["code"], "not-a-space");
        assert_eq!(ask(json!({ "method": "fly" }))["error"]["code"], "invalid");
    }
}

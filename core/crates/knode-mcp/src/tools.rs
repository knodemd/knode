//! The tools agents call: `search`, `read_node`, `write_node`, `link_nodes`, `recent`,
//! `history`, `undo`, `delete_node`, `link_kinds`, `read_canvas`, `attach_file`, `read_attachment`,
//! `read_excerpt` and `setup_guide`.
//!
//! Each tool answers with Markdown for the model to read and the same data as structured
//! content that follows the tool's output schema. This module does not depend on the MCP SDK,
//! so the tools can be tested with any [`Backend`].

use std::fmt::Write as _;

use knode_format::{
    ActorKind, Change, ChangeId, HYBRID_LIST_SIZE, HybridHit, HybridResults, Link, Node, NodeId,
    NodeLink, NodeSummary, NodeUpdate, Project, Provenance, SearchMode, actions, kinds, link_kinds,
    merge_spaces,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::backend::{Backend, BackendError};
use crate::reach::{Reach, Reached};

mod excerpt;
mod maps;
mod similar;

pub use maps::{MAX_ATTACH_BYTES, MAX_TEXT_BYTES};

/// The most results `search` and `recent` return.
pub const MAX_LIMIT: usize = 50;
/// How many results `search` and `recent` return when no limit is given.
pub const DEFAULT_LIMIT: usize = 10;

/// A tool: its name, what it does and the shape of its input and output.
#[derive(Debug, Clone)]
pub struct ToolDefinition {
    /// The name agents call it by.
    pub name: &'static str,
    /// A title for people.
    pub title: &'static str,
    /// What it does and when to use it, for the model.
    pub description: &'static str,
    /// The JSON Schema of its arguments.
    pub input_schema: Value,
    /// The JSON Schema of its structured content.
    pub output_schema: Value,
    /// Whether it only reads.
    pub read_only: bool,
    /// Whether calling it twice with the same arguments does nothing more.
    pub idempotent: bool,
    /// Whether it may take back what was written before, rather than only add.
    pub destructive: bool,
}

/// What a tool call returns.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutput {
    /// Markdown for the model.
    pub text: String,
    /// The same result as data, following the output schema. `None` for errors.
    pub structured: Option<Value>,
    /// Whether the call failed. The text says why and what to do.
    pub is_error: bool,
}

impl ToolOutput {
    fn ok(text: String, structured: Value) -> Self {
        ToolOutput {
            text,
            structured: Some(structured),
            is_error: false,
        }
    }

    /// A call that failed, and why, for the agent.
    pub fn error(text: impl Into<String>) -> Self {
        ToolOutput {
            text: text.into(),
            structured: None,
            is_error: true,
        }
    }
}

impl From<BackendError> for ToolOutput {
    fn from(error: BackendError) -> Self {
        ToolOutput::error(error.to_string())
    }
}

/// The names of every tool, in the order they are listed.
pub const TOOL_NAMES: [&str; 16] = [
    "search",
    "read_node",
    "write_node",
    "link_nodes",
    "unlink_nodes",
    "projects",
    "recent",
    "history",
    "undo",
    "delete_node",
    "link_kinds",
    "read_canvas",
    "attach_file",
    "read_attachment",
    "read_excerpt",
    "setup_guide",
];

/// Every tool, in the order they are listed.
pub fn definitions() -> Vec<ToolDefinition> {
    let provenance = json!({
        "type": "object",
        "description": "Who made the change.",
        "properties": {
            "kind": { "type": "string", "enum": ["person", "agent", "system"] },
            "actor": { "type": "string", "description": "The person or agent, such as claude-code." }
        },
        "required": ["kind", "actor"]
    });
    let summary = json!({
        "type": "object",
        "properties": {
            "id": { "type": "string", "description": "The node id, a ULID." },
            "title": { "type": "string" },
            "kind": { "type": "string" },
            "created_at": { "type": "string", "description": "RFC 3339, UTC." },
            "updated_at": { "type": "string", "description": "RFC 3339, UTC." },
            "updated_by": provenance,
            "path": {
                "type": "string",
                "description": "The Markdown file the node was imported from, such as app/README.md: it tells apart nodes of the same title."
            },
            "space": { "type": "string", "description": "The space it is in, by name." },
        },
        "required": ["id", "title", "kind", "created_at", "updated_at", "updated_by"]
    });
    let project = json!({
        "type": "object",
        "properties": {
            "node": summary,
            "parent": { "type": "string", "description": "The id of the project it is part of." },
            "notes": { "type": "integer", "description": "How many nodes that are not projects are part of it." },
            "projects": { "type": "integer", "description": "How many projects are part of it." }
        },
        "required": ["node", "notes", "projects"]
    });
    let link = json!({
        "type": "object",
        "properties": {
            "from": { "type": "string" },
            "from_title": { "type": "string" },
            "to": { "type": "string" },
            "to_title": { "type": "string" },
            "kind": { "type": "string" },
            "created_at": { "type": "string" },
            "created_by": provenance
        },
        "required": ["from", "from_title", "to", "to_title", "kind", "created_at", "created_by"]
    });
    let node = json!({
        "type": "object",
        "properties": {
            "id": { "type": "string" },
            "title": { "type": "string" },
            "kind": { "type": "string" },
            "body": { "type": "string", "description": "The text, in Markdown." },
            "tags": { "type": "array", "items": { "type": "string" } },
            "created_at": { "type": "string" },
            "created_by": provenance,
            "updated_at": { "type": "string" },
            "updated_by": provenance,
            "space": { "type": "string", "description": "The space it is in, by name." },
        },
        "required": ["id", "title", "kind", "body", "tags", "created_at", "created_by", "updated_at", "updated_by"]
    });
    let limit = json!({
        "type": "integer",
        "minimum": 1,
        "maximum": MAX_LIMIT,
        "default": DEFAULT_LIMIT,
        "description": "How many nodes to return at most."
    });
    let node_ref = "A node id, or the exact title of a node (case and extra spaces are ignored).";
    let change = json!({
        "type": "object",
        "properties": {
            "id": { "type": "integer", "description": "The change id, to pass to undo." },
            "action": { "type": "string", "description": "What was done, such as node.create, node.update, node.delete, link.create or undo." },
            "subject": { "type": "string", "description": "What it was done to: a node id, or another subject such as a setting." },
            "subject_title": { "type": ["string", "null"], "description": "The current title of the node, or null when it is not a node that exists now." },
            "changed_at": { "type": "string", "description": "RFC 3339, UTC." },
            "changed_by": provenance,
            "undoes": { "type": ["integer", "null"], "description": "For an undo, the change it undid." }
        },
        "required": ["id", "action", "subject", "subject_title", "changed_at", "changed_by", "undoes"]
    });

    let attachment = maps::attachment_schema(&provenance);
    let labeled = json!({
        "type": "object",
        "properties": {
            "node": { "type": "string", "description": "The node at the other end." },
            "title": { "type": "string" },
            "kind": { "type": "string" },
            "label": { "type": "string", "description": "How the link reads from this node, such as part of or has part." },
            "outgoing": { "type": "boolean", "description": "true for a link from this node, false for a backlink." }
        },
        "required": ["node", "title", "kind", "label", "outgoing"]
    });
    let mut tools = vec![
        ToolDefinition {
            name: "search",
            title: "Search memory",
            description: "Search the user's Knode memory: the notes, decisions and past \
                conversations they and their agents have saved. Use it before answering \
                questions about earlier work, past decisions, preferences or project context, \
                and before writing a note, to update an existing one instead of making a \
                duplicate. By default (mode hybrid) it ranks matches by words and by meaning \
                together, so it also finds notes that say the same thing in other words or \
                another language. Mode words matches every word in titles and text, ignoring \
                case and accents, the last word also as a prefix: best for names, ids and exact \
                terms. Mode meaning finds notes by what they are about. When meaning is not \
                available yet (the search model is still downloading or the space is still \
                being indexed), the search runs by words; the result's mode says which ran and \
                its note says why. Covers every space you may read, ranked together; each \
                result names its space. Returns the best matches with a snippet; call \
                read_node for the full text.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to look for: a few distinctive words, or a short question in hybrid or meaning mode." },
                    "mode": {
                        "type": "string",
                        "enum": ["hybrid", "words", "meaning"],
                        "description": "hybrid (default): words and meaning ranked together. words: exact words only. meaning: by meaning only."
                    },
                    "limit": limit
                },
                "required": ["query"]
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "mode": {
                        "type": "string",
                        "enum": ["hybrid", "words", "meaning"],
                        "description": "The mode that ran: words when meaning was asked for but is not available yet."
                    },
                    "note": { "type": "string", "description": "Why the search ran by words, or that some notes were found by words only." },
                    "hits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "node": summary,
                                "snippet": { "type": "string", "description": "Text around the words found, matches in **bold**, or the start of the passage found by meaning." },
                                "score": { "type": "number", "description": "Higher is better." },
                                "word_rank": { "type": ["integer", "null"], "description": "Its place among the matches by words in its space, from 1." },
                                "meaning_rank": { "type": ["integer", "null"], "description": "Its place among the matches by meaning, from 1, in all the spaces searched." }
                            },
                            "required": ["node", "snippet", "score"]
                        }
                    }
                },
                "required": ["query", "mode", "hits"]
            }),
            read_only: true,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "read_node",
            title: "Read a node",
            description: "Read one node of the user's Knode memory in full: its Markdown text, \
                kind, tags, who wrote it and when, its links and backlinks with how each reads \
                (such as part of, has part), and its attached files. Pass the id from search or \
                recent, or the node's exact title; ids from any space you read work. [[Title]] in the text is a link to another \
                node you can read the same way, and [[knode:space id/node id|text]] to a node of another \
                space: keep it as it is when you rewrite the text; read_attachment reads an attached file. The version it returns lets write_node \
                merge your rewrite with what others change meanwhile. To get to one place of a very \
                long node, such as a captured conversation, use read_excerpt with find instead.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The node id, from search or recent." },
                    "title": { "type": "string", "description": "The exact title, when you do not have the id." }
                }
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "node": node,
                    "links": { "type": "array", "items": link, "description": "Links from this node." },
                    "backlinks": { "type": "array", "items": link, "description": "Links to this node." },
                    "labeled_links": { "type": "array", "items": labeled, "description": "Links going out, then backlinks, each with how it reads from this node. A link of a symmetric kind between two nodes is listed once." },
                    "references": {
                        "type": "array",
                        "description": "The nodes of other spaces the text refers to, those you can read. Pass node to read_node.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "kind": { "type": "string" },
                                "text": { "type": "string", "description": "The words of the author, which the link shows." },
                                "space": { "type": "string", "description": "The name of the other space." },
                                "space_id": { "type": "string" },
                                "node": { "type": "string", "description": "The id of the node there." },
                                "title": { "type": "string" }
                            },
                            "required": ["kind", "text", "space", "space_id", "node", "title"]
                        }
                    },
                    "attachments": { "type": "array", "items": attachment, "description": "Files attached to this node." },
                    "same_title": { "type": "array", "items": summary, "description": "Other nodes with the same title." },
                    "version": { "type": ["string", "null"], "description": "The version of the text read. Pass it to write_node with a new body." }
                },
                "required": ["node", "links", "backlinks", "labeled_links", "references", "attachments", "same_title"]
            }),
            read_only: true,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "write_node",
            title: "Write a node",
            description: "Save something worth remembering to the user's Knode memory, where \
                every agent and the user can find it later: a decision and its reasons, a \
                finding, a plan, a summary of what was worked out. Write the body in Markdown \
                (GitHub Flavored), and link other nodes by writing [[Their title]]; when several \
                nodes have that title, the result says which one the link went to, and \
                [[their id|Their title]] names one exactly, and [[Space name:Title]] refers to a \
                node of another space you read. With an id, \
                edits that node. Without one, edits the node with this exact title if there is \
                one, in the project given when you pass project, or creates it. Fields left out stay as they are; set append to add to the \
                end of the body instead of replacing it. When you rewrite a body you read, pass \
                the version read_node gave: if the user or another agent changed the node since, \
                your edit is merged with theirs instead of overwriting it. Search first to avoid \
                duplicates. Keep one topic per node, with a short, specific title that says what \
                it is about on its own. Every node about a project goes in it: pass project \
                (naming the project in the text does not put it there). Saves to one \
                space: the space of the project folder you work in, or the one Knode was \
                started with; the result names it.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The node to edit. Leave out to find the node by title or create it." },
                    "title": { "type": "string", "description": "The title. Required to create a node; with an id, renames it, and [[links]] to it follow." },
                    "body": { "type": "string", "description": "The text, in Markdown. Replaces the body unless append is true." },
                    "append": { "type": "boolean", "default": false, "description": "Add body to the end of the existing text, after a blank line." },
                    "version": { "type": "string", "description": "The version read_node gave for the text you rewrote. Changes made since are kept. Left out, the version you last read is used." },
                    "kind": { "type": "string", "description": "What the node is: note (the default), decision, idea, source, or another lower-case word." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags, replacing the current ones." },
                    "project": { "type": "string", "description": "The project the node is part of: its exact title or id, as projects lists them. For a node that is in another project, moves it. \"none\" for what is about no project, such as how the user likes to work. Left out, a new node goes in the project of the folder you work in, when Knode knows it, and a node you edit stays where it is." }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "result": { "type": "string", "enum": ["created", "updated", "unchanged"] },
                    "node": summary,
                    "project": { "type": "string", "description": "The project the node is part of now, by title. Absent when it is in none." },
                    "merged": { "type": "boolean", "description": "True when others changed the body since the version you read, and your edit was merged with theirs." },
                    "space": { "type": "string", "description": "The space the node was saved to, by name." },
                    "ambiguous_links": {
                        "type": "array",
                        "description": "The [[links]] of the body whose title several nodes have, with the one each went to and the others.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "link": { "type": "string" },
                                "linked": summary,
                                "others": { "type": "array", "items": summary }
                            },
                            "required": ["link", "linked", "others"]
                        }
                    },
                    "similar": {
                        "type": "array",
                        "description": "Only when a note was created: older notes that seem to be about the same topic, at most 3. If one is, read it, add what is new and delete the new one.",
                        "items": summary
                    }
                },
                "required": ["result", "node"]
            }),
            read_only: false,
            idempotent: false,
            destructive: false,
        },
        ToolDefinition {
            name: "link_nodes",
            title: "Link two nodes",
            description: "Link two nodes of the user's Knode memory with a kind that says how \
                they relate, so either can be found from the other: related (the default), \
                part-of (a note of a project), derived-from (a summary of a conversation), \
                answers (an answer to a question), contradicts, or a kind this space defines; \
                link_kinds lists them all with their meaning. Links written as [[Title]] in a \
                body are made automatically; this tool is for links that are not in the text. \
                The first node must be in the space you save to; the result names it. The second \
                may be in another space you read, as \"Space name:Title\" or an id: that link is \
                of the kind refers-to, is written at the end of the first node's text, and only \
                who can read both spaces sees more than its text. Linking twice does nothing \
                more.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": node_ref },
                    "to": { "type": "string", "description": node_ref },
                    "text": { "type": "string", "description": "For a node of another space: the words the link shows to everyone who reads the first node. Without it, the title as you wrote it in to. Required when to is an id." },
                    "kind": {
                        "type": "string",
                        "default": link_kinds::RELATED,
                        "description": "A kind from link_kinds: related (the default), part-of, derived-from, answers, contradicts, or one this space defines. Not mentions, which comes only from [[links]] in a body."
                    }
                },
                "required": ["from", "to"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "link": link,
                    "space": { "type": "string", "description": "The space the link was made in, by name." }
                },
                "required": ["link"]
            }),
            read_only: false,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "unlink_nodes",
            title: "Remove a link",
            description: "Remove a link between two nodes of the user's Knode memory that was \
                made by hand (with link_nodes or in the app), such as a part-of link that puts a \
                note or a project in the wrong project: unlink it, then link it to the right one \
                with link_nodes. Links written as [[Title]] in a body are removed by editing the \
                body with write_node. The first node must be in the space you save to; the result \
                names it. The second may be in another space you read: what refers to it in the \
                first node's text becomes plain text. Removing a link that is not there changes nothing.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": node_ref },
                    "to": { "type": "string", "description": node_ref },
                    "kind": {
                        "type": "string",
                        "default": link_kinds::RELATED,
                        "description": "The kind of the link: related (the default), part-of, derived-from, answers, contradicts, or one this space defines. Not mentions."
                    }
                },
                "required": ["from", "to"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "removed": { "type": "boolean", "description": "False when there was no such link." },
                    "from": { "type": "string", "description": "The id of the node the link started from." },
                    "to": { "type": "string", "description": "The id of the node it pointed at." },
                    "kind": { "type": "string" },
                    "space": { "type": "string", "description": "The space the link was removed from, by name." }
                },
                "required": ["removed", "from", "to", "kind"]
            }),
            read_only: false,
            idempotent: true,
            destructive: true,
        },
        ToolDefinition {
            name: "projects",
            title: "Projects",
            description: "List the projects of the user's Knode memory, as a tree, with how many \
                notes each has; or, given one by name or id, its notes, most recently changed \
                first, and the projects inside it. Start here when the work is about a project: \
                it finds the project's notes without searching, then read the ones you need \
                with read_node. It also says how many notes are in no project, and lists them with \
                project \"none\": use it when the user asks to tidy their memory, and put each \
                where it belongs with write_node. Covers every space you may read; each project \
                names its space.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "project": {
                        "type": "string",
                        "description": "A project's title or id. Leave it out to list every project. \"none\" lists the notes that are in no project."
                    },
                    "limit": limit
                }
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "projects": { "type": "array", "items": project },
                    "project": project,
                    "notes": { "type": "array", "items": summary },
                    "without_project": { "type": "integer", "description": "How many notes are in no project." }
                },
                "required": ["projects"]
            }),
            read_only: true,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "recent",
            title: "Recent nodes",
            description: "List the nodes of the user's Knode memory that changed most recently, \
                newest first, with who changed them, across every space you may read, each \
                naming its space. Use it to pick up where the user or another agent left off, \
                or to see what was saved lately.",
            input_schema: json!({
                "type": "object",
                "properties": { "limit": limit }
            }),
            output_schema: json!({
                "type": "object",
                "properties": { "nodes": { "type": "array", "items": summary } },
                "required": ["nodes"]
            }),
            read_only: true,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "history",
            title: "Change history",
            description: "List the latest changes to the user's Knode memory, newest first:                 who changed what and when, as a person or as an agent. Pass a node (its id or                 exact title) for the changes to that node only, including links made or removed                 from it; a deleted node's history is still there by id. Leave it out for the                 whole space. Use it to see what you or another agent wrote, or to find the id                 of a change of your own to pass to undo.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "node": { "type": "string", "description": node_ref },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_LIMIT,
                        "default": DEFAULT_LIMIT,
                        "description": "How many changes to return at most."
                    }
                }
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "node": { "type": ["string", "null"], "description": "The node id, or null for the whole space." },
                    "space": { "type": ["string", "null"], "description": "The space the changes are in, to pass to undo, when you read several." },
                    "changes": { "type": "array", "items": change }
                },
                "required": ["node", "changes"]
            }),
            read_only: true,
            idempotent: true,
            destructive: false,
        },
        ToolDefinition {
            name: "undo",
            title: "Undo a change",
            description: "Undo one change that you, this agent, made to the user's Knode memory:                 a node you created is deleted, a node you changed or deleted goes back to how it                 was just before, a link you made or removed is put back. Get the change id from                 history. Only your own changes can be undone here, and never when someone made                 a later change to the same nodes or links: then tell the user, who can undo it                 with `knode undo <change> --force` after checking. Nothing is lost: the undo is                 one more change, and undoing it redoes yours.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "change": { "type": "integer", "description": "The id of the change to undo, from history." },
                    "space": { "type": "string", "description": "The space the change is in, as history or the tool that made the change names it. Required when you read several spaces: each numbers its own changes." }
                },
                "required": ["change"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "undone": { "type": "integer", "description": "The change that was undone." },
                    "change": change
                },
                "required": ["undone", "change"]
            }),
            read_only: false,
            idempotent: false,
            destructive: true,
        },
        ToolDefinition {
            name: "delete_node",
            title: "Delete a node",
            description: "Delete a node of the user's Knode memory, with its tags and links. Only \
                delete when the user asks you to, or a node you wrote yourself by mistake, such \
                as a duplicate; to change a node, use write_node instead. [[links]] to it in \
                other nodes wait, and come back if a node with its title is written again. \
                Nothing is lost: the delete is a change in history, and undoing it brings the \
                node back as it was, with its tags, properties, attachments and links. Tell the \
                user the change id.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "node": { "type": "string", "description": node_ref }
                },
                "required": ["node"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "deleted": { "type": "string", "description": "The id of the deleted node." },
                    "title": { "type": "string" },
                    "change": { "type": ["integer", "null"], "description": "The change that deleted it; undo it to bring the node back." }
                },
                "required": ["deleted", "title", "change"]
            }),
            read_only: false,
            idempotent: false,
            destructive: true,
        },
    ];
    tools.extend(maps::definitions(node_ref, &provenance));
    tools.push(excerpt::definition());
    tools.push(ToolDefinition {
        name: "setup_guide",
        title: "Set up Knode",
        description: "Get the step-by-step guide to set up a part of Knode for the user, with the \
            knode command on this machine. start (the default) brings their notes, their projects \
            and the memory their agents keep into Knode: use it when Knode's instructions say \
            this space is not set up yet, or when the user asks to set Knode up or to bring their \
            notes in. connectors: their mail, chats, calendar and meetings. devices: their phone \
            or another computer. remote: Claude on the phone, claude.ai and ChatGPT. tidy: how to \
            write notes that are found later, and how to put a memory in order. Follow the guide \
            in order, ask the user only what it says to ask, in their language, and never change \
            the folder their notes are in. `knode setup` lists what is set up and what is missing.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "topic": {
                    "type": "string",
                    "enum": ["start", "connectors", "devices", "remote", "tidy"],
                    "default": "start",
                    "description": "The part to set up."
                },
                "source": {
                    "type": "string",
                    "description": "For start: the folder the user's notes are in, absolute or starting with ~/, if they already said. Leave it out and the guide says to ask them."
                }
            }
        }),
        output_schema: json!({
            "type": "object",
            "properties": {
                "source": { "type": ["string", "null"], "description": "The folder the guide is for, or null when the user has not said yet." },
                "guide": { "type": "string", "description": "The guide, in Markdown." }
            },
            "required": ["source", "guide"]
        }),
        read_only: true,
        idempotent: true,
        destructive: false,
    });
    tools
}

/// Runs a tool for the agent `agent` (the client name from MCP) on one space, or returns `None`
/// if there is no tool with this name.
pub fn call<B: Backend>(
    backend: &B,
    agent: &str,
    name: &str,
    arguments: Map<String, Value>,
) -> Option<ToolOutput> {
    call_in(&Reach::single(backend), agent, name, arguments)
}

/// Runs a tool for the agent `agent` on the spaces it reaches: `search`, `projects` and
/// `recent` cover every space it reads, tools given a node read it in the space that has it, and
/// tools that change something change the space it saves to. Returns `None` if there is no tool
/// with this name.
pub fn call_in(
    reach: &Reach<'_>,
    agent: &str,
    name: &str,
    arguments: Map<String, Value>,
) -> Option<ToolOutput> {
    let by = Provenance::agent(agent);
    let home = reach.home().backend;
    // The space of the node a tool is given, as `key` in the arguments.
    let of = |key: &str| {
        let reference = arguments.get(key).and_then(Value::as_str).unwrap_or("");
        reach.space_of(reference).backend
    };
    if let Some(reason) = reach.unsure()
        && SAVING_TOOLS.contains(&name)
    {
        return Some(ToolOutput::error(format!(
            "Nothing was changed: Knode cannot tell which space the folder you work in belongs \
             to, because {reason}. Try again; if it keeps failing, tell the user."
        )));
    }
    let output = match name {
        "search" => parse(arguments).and_then(|args| search(reach, args)),
        "read_node" => parse(arguments).and_then(|args| read_node(reach, args)),
        "read_excerpt" => {
            let backend = of("id");
            parse(arguments).and_then(|args| excerpt::read(backend, args))
        }
        "write_node" => parse(arguments).and_then(|args| write_node(reach, args, &by)),
        "link_nodes" => parse(arguments).and_then(|args| link_nodes(reach, args, &by)),
        "unlink_nodes" => parse(arguments).and_then(|args| unlink_nodes(reach, args, &by)),
        "recent" => parse(arguments).and_then(|args| recent(reach, args)),
        "projects" => parse(arguments).and_then(|args| projects(reach, args)),
        "history" => {
            let reference = arguments.get("node").and_then(Value::as_str).unwrap_or("");
            let space = reach.space_of(reference);
            parse(arguments).and_then(|args| history(reach, space, args))
        }
        "undo" => parse(arguments).and_then(|args| undo(reach, args, &by)),
        "delete_node" => parse(arguments).and_then(|args| delete_node(home, args, &by)),
        "link_kinds" => maps::link_kinds(home),
        "read_canvas" => {
            let backend = of("canvas");
            parse(arguments).and_then(|args| maps::read_canvas(backend, args))
        }
        "attach_file" => parse(arguments).and_then(|args| maps::attach_file(home, args, &by)),
        "read_attachment" => {
            let backend = of("node");
            parse(arguments).and_then(|args| maps::read_attachment(backend, args))
        }
        "setup_guide" => parse(arguments).and_then(|args| setup_guide(home, args)),
        _ => return None,
    };
    Some(output.unwrap_or_else(|e| e))
}

/// The tools that change the space the agent saves to.
const SAVING_TOOLS: [&str; 6] = [
    "write_node",
    "link_nodes",
    "unlink_nodes",
    "undo",
    "delete_node",
    "attach_file",
];

type Outcome = Result<ToolOutput, ToolOutput>;

fn parse<T: for<'de> Deserialize<'de>>(arguments: Map<String, Value>) -> Result<T, ToolOutput> {
    serde_json::from_value(Value::Object(arguments))
        .map_err(|e| ToolOutput::error(format!("Invalid arguments: {e}.")))
}

fn clamp_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    mode: Option<SearchMode>,
    limit: Option<usize>,
}

fn search(reach: &Reach<'_>, args: SearchArgs) -> Outcome {
    let query = args.query.trim();
    if query.is_empty() {
        return Err(ToolOutput::error(
            "The query is empty. Pass a few words to look for.",
        ));
    }
    let limit = clamp_limit(args.limit);
    let several = reach.is_several();
    // Of several spaces, their whole lists: a hit low in its own can be high in the merged one.
    let asked = if several { 2 * HYBRID_LIST_SIZE } else { limit };
    let mut searched: Vec<&Reached<'_>> = Vec::new();
    let mut lists: Vec<HybridResults> = Vec::new();
    let mut modes: Vec<SearchMode> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut failed = None;
    for space in reach.readable() {
        match space
            .backend
            .search(query, args.mode.unwrap_or_default(), asked)
        {
            Ok(found) => {
                modes.push(found.mode);
                if let Some(note) = found.note {
                    notes.push(match space.name.filter(|_| several) {
                        Some(name) => format!("In \"{name}\": {note}"),
                        None => note,
                    });
                }
                searched.push(space);
                lists.push(HybridResults {
                    mode: found.mode,
                    hits: found.hits,
                });
            }
            Err(error) if several => {
                notes.push(format!(
                    "\"{}\" could not be searched: {error}",
                    space.name.unwrap_or("A space")
                ));
                failed.get_or_insert(error);
            }
            Err(error) => return Err(error.into()),
        }
    }
    if modes.is_empty() {
        return Err(failed
            .map(ToolOutput::from)
            .unwrap_or_else(|| ToolOutput::error("No space can be searched.")));
    }
    // The space the agent saves to comes first, so it wins ties.
    let mut hits: Vec<(&Reached<'_>, HybridHit)> = merge_spaces(lists)
        .into_iter()
        .map(|(space, hit)| (searched[space], hit))
        .collect();
    hits.truncate(limit);
    // When one space could only search by words, say so for all.
    let mode = if modes.contains(&SearchMode::Words) {
        SearchMode::Words
    } else {
        modes[0]
    };
    let note = (!notes.is_empty()).then(|| notes.join(" "));
    let how = match mode {
        SearchMode::Words => "by words",
        SearchMode::Meaning => "by meaning",
        SearchMode::Hybrid => "by words and meaning",
    };
    let mut text = String::new();
    if let Some(note) = &note {
        let _ = writeln!(text, "Note: {note}\n");
    }
    let across = if several {
        format!(" in {} spaces", reach.readable().count())
    } else {
        String::new()
    };
    if hits.is_empty() {
        let _ = write!(
            text,
            "No nodes match \"{query}\" ({how}){across}. Try fewer or other words, or `recent` to see what changed lately."
        );
    } else {
        let _ = writeln!(
            text,
            "{} for \"{query}\" ({how}){across}:",
            count(hits.len(), "node")
        );
        for (i, (space, hit)) in hits.iter().enumerate() {
            let _ = write!(text, "\n{}. ", i + 1);
            summary_line(&mut text, &hit.node);
            space_line(&mut text, space, several);
            let snippet = one_line(&hit.snippet);
            if !snippet.is_empty() {
                let _ = write!(text, "\n   {snippet}");
            }
            text.push('\n');
        }
    }
    let mut structured = json!({
        "query": query,
        "mode": mode,
        "hits": hits.iter().map(|(space, hit)| hit_json(hit, space)).collect::<Vec<_>>(),
    });
    if let Some(note) = &note {
        structured["note"] = json!(note);
    }
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
struct ReadArgs {
    id: Option<String>,
    title: Option<String>,
}

fn read_node(reach: &Reach<'_>, args: ReadArgs) -> Outcome {
    let (space, node, same_title) = match (non_empty(args.id), non_empty(args.title)) {
        (Some(id), _) => {
            let id = parse_id(&id)?;
            let (space, node) = reach.find(&id)?.ok_or_else(|| {
                ToolOutput::error(format!("No node has the id {id}. Use search to find it."))
            })?;
            (space, node, Vec::new())
        }
        (None, Some(title)) => {
            let Some((space, mut found)) = reach.find_title(&title)? else {
                return Err(ToolOutput::error(format!(
                    "No node is titled \"{title}\". Use search to find it."
                )));
            };
            let first = found.remove(0);
            let node = space.backend.get_node(&first.id)?.ok_or_else(|| {
                ToolOutput::error(format!("The node \"{title}\" was just deleted."))
            })?;
            (space, node, found)
        }
        (None, None) => {
            return Err(ToolOutput::error("Pass the id of the node, or its title."));
        }
    };
    let backend = space.backend;
    let mut node = node;
    // The body and its version together, so a rewrite of it merges from exactly this text.
    let version = match backend.open_body(&node.id)? {
        Some(doc) => {
            node.body = doc.text;
            Some(doc.version)
        }
        None => None,
    };
    let links = backend.links_from(&node.id)?;
    let backlinks = backend.backlinks(&node.id)?;
    let labeled = backend.node_links(&node.id)?;
    let references = backend.references(&node.id)?;
    let attachments = backend.attachments(&node.id)?;

    let mut text = String::new();
    let _ = writeln!(text, "# {}\n", node.title);
    if node.body.trim().is_empty() {
        text.push_str("_(empty)_\n");
    } else {
        text.push_str(node.body.trim_end());
        text.push('\n');
    }
    let _ = writeln!(text, "\n---\n");
    let _ = writeln!(text, "- id: `{}`", node.id);
    let _ = writeln!(text, "- kind: {}", node.kind);
    if let Some(name) = space.name.filter(|_| reach.is_several()) {
        let _ = writeln!(text, "- space: {name}");
    }
    if !node.tags.is_empty() {
        let _ = writeln!(text, "- tags: {}", node.tags.join(", "));
    }
    let _ = writeln!(
        text,
        "- created: {} by {}",
        node.created_at,
        who(&node.created_by)
    );
    let _ = writeln!(
        text,
        "- updated: {} by {}",
        node.updated_at,
        who(&node.updated_by)
    );
    labeled_lines(&mut text, "links", labeled.iter().filter(|l| l.outgoing));
    labeled_lines(
        &mut text,
        "backlinks",
        labeled.iter().filter(|l| !l.outgoing),
    );
    if !references.is_empty() {
        let _ = writeln!(
            text,
            "- refers to, in other spaces (read_node takes the id):"
        );
        for r in &references {
            let _ = writeln!(
                text,
                "  - {} (id `{}`, space: {})",
                r.title, r.node, r.space
            );
        }
    }
    if !attachments.is_empty() {
        let _ = writeln!(text, "- attachments (read_attachment reads one):");
        for a in &attachments {
            let _ = writeln!(
                text,
                "  - {} ({}, {})",
                a.name,
                a.media_type,
                maps::size(a.size)
            );
        }
    }
    if !same_title.is_empty() {
        let ids: Vec<String> = same_title.iter().map(|n| format!("`{}`", n.id)).collect();
        let _ = writeln!(text, "- other nodes with this title: {}", ids.join(", "));
    }
    if let Some(version) = &version {
        let _ = writeln!(
            text,
            "- version: `{version}` (pass it to write_node with a new body)"
        );
    }

    let structured = json!({
        "node": with_space(node_json(&node), space),
        "links": links.iter().map(link_json).collect::<Vec<_>>(),
        "backlinks": backlinks.iter().map(link_json).collect::<Vec<_>>(),
        "labeled_links": labeled.iter().map(|l| json!({
            "node": l.node.to_string(),
            "title": l.title,
            "kind": l.link.kind,
            "label": l.label,
            "outgoing": l.outgoing,
        })).collect::<Vec<_>>(),
        "references": references,
        "attachments": attachments.iter().map(maps::attachment_json).collect::<Vec<_>>(),
        "same_title": same_title.iter().map(summary_json).collect::<Vec<_>>(),
        "version": version,
    });
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    id: Option<String>,
    title: Option<String>,
    body: Option<String>,
    #[serde(default)]
    append: bool,
    kind: Option<String>,
    tags: Option<Vec<String>>,
    version: Option<String>,
    project: Option<String>,
}

/// A `[[link]]` written by title when several nodes have that title.
struct AmbiguousLink {
    /// The title as written.
    written: String,
    /// The node it went to.
    linked: NodeSummary,
    /// The other nodes of that title.
    others: Vec<NodeSummary>,
}

/// The links in a node's body whose title several nodes have, each once, with where they went.
fn ambiguous_links(backend: &dyn Backend, node: &Node) -> Result<Vec<AmbiguousLink>, ToolOutput> {
    let mut found: Vec<AmbiguousLink> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut linked: Option<Vec<NodeId>> = None;
    for link in knode_md::wiki_links(&node.body) {
        // A title may hold a `#`: the whole destination first, then the part before it.
        for written in [link.destination, link.target] {
            let key = knode_md::title_key(&written);
            if NodeId::parse(&written).is_ok() || seen.contains(&key) {
                break;
            }
            let mut named = backend.find_by_title(&written)?;
            if named.is_empty() {
                continue;
            }
            seen.push(key);
            if named.len() > 1 {
                if linked.is_none() {
                    let links = backend.links_from(&node.id)?;
                    linked = Some(
                        links
                            .into_iter()
                            .filter(|l| l.kind == link_kinds::MENTIONS)
                            .map(|l| l.to)
                            .collect(),
                    );
                }
                let targets = linked.as_deref().unwrap_or_default();
                // A project goes first, as the space resolves links: the other may be linked
                // by its id in the same text.
                named.sort_by_key(|n| n.kind != kinds::PROJECT);
                // None when the link names an attachment of the node instead.
                if let Some(at) = named.iter().position(|n| targets.contains(&n.id)) {
                    let linked = named.remove(at);
                    found.push(AmbiguousLink {
                        written,
                        linked,
                        others: named,
                    });
                }
            }
            break;
        }
    }
    Ok(found)
}

/// A node told apart from others of its title: its kind, its file and its id.
fn described(node: &NodeSummary) -> String {
    match &node.path {
        Some(path) => format!("{} from {path} (id `{}`)", node.kind, node.id),
        None => format!("{} with the id `{}`", node.kind, node.id),
    }
}

/// What `project` of `write_node` asks for.
enum Filing {
    /// Left out.
    AsIs,
    /// `none`: in no project.
    Nowhere,
    /// In this project.
    In(NodeId),
}

/// The word that means no project, for `write_node` and `projects`. A project with that title
/// is still found by its id.
const NO_PROJECT: &str = "none";

/// How many projects a result names before it says how many more there are.
const NAMED_PROJECTS: usize = 30;

/// The titles of `projects`, for a sentence.
fn project_names(projects: &[Project]) -> String {
    let mut names: Vec<String> = projects
        .iter()
        .take(NAMED_PROJECTS)
        .map(|p| format!("\"{}\"", p.node.title))
        .collect();
    if projects.len() > NAMED_PROJECTS {
        names.push(format!("and {} more", projects.len() - NAMED_PROJECTS));
    }
    names.join(", ")
}

/// The project `wanted` names among those of the space the agent saves to.
fn filing(
    reach: &Reach<'_>,
    projects: &[Project],
    wanted: Option<String>,
) -> Result<Filing, ToolOutput> {
    let Some(wanted) = non_empty(wanted) else {
        return Ok(Filing::AsIs);
    };
    if wanted.eq_ignore_ascii_case(NO_PROJECT) {
        return Ok(Filing::Nowhere);
    }
    let name = wanted
        .strip_prefix("[[")
        .and_then(|w| w.strip_suffix("]]"))
        .unwrap_or(&wanted)
        .trim();
    if let Some(found) = projects.iter().find(|p| p.node.id.to_string() == name) {
        return Ok(Filing::In(found.node.id));
    }
    let key = knode_md::title_key(name);
    let named: Vec<&Project> = projects
        .iter()
        .filter(|p| knode_md::title_key(&p.node.title) == key)
        .collect();
    match named.as_slice() {
        [one] => Ok(Filing::In(one.node.id)),
        [] => {
            let elsewhere = reach.readable().find(|space| {
                !std::ptr::eq(*space, reach.home())
                    && space.backend.projects().is_ok_and(|all| {
                        all.iter().any(|p| {
                            p.node.id.to_string() == name
                                || knode_md::title_key(&p.node.title) == key
                        })
                    })
            });
            Err(ToolOutput::error(match elsewhere {
                Some(space) => format!(
                    "Nothing was saved: the project \"{name}\" is in the space \"{}\", which you \
                     read but do not save to here. You save to \"{}\".",
                    space.name.unwrap_or("another space"),
                    reach
                        .home()
                        .name
                        .unwrap_or("the space you were started with"),
                ),
                None if projects.is_empty() => format!(
                    "Nothing was saved: the space has no projects. To make this one, call \
                     write_node with the title \"{name}\" and kind \"{}\", then write the node again.",
                    kinds::PROJECT
                ),
                None => format!(
                    "Nothing was saved: no project is called \"{name}\". The projects are {}. If it \
                     is one of them, use its title; if it is new, call write_node with the title \
                     \"{name}\" and kind \"{}\", then write the node again.",
                    project_names(projects),
                    kinds::PROJECT
                ),
            }))
        }
        several => {
            let ids: Vec<String> = several.iter().map(|p| p.node.id.to_string()).collect();
            Err(ToolOutput::error(format!(
                "Nothing was saved: {} projects are called \"{name}\". Pass the id of the one you \
                 mean: {}.",
                several.len(),
                ids.join(", ")
            )))
        }
    }
}

/// The node that writing by title means, of those `named` so, oldest first. Projects often have
/// notes of the same title, such as `Status`, and one must not be written over for another:
///
/// - a new project is only ever a project, never a note turned into one;
/// - with a project, given or that of the folder the agent works in, the note of that title in it,
///   else one in no project; a note of another project is another note, so a new one is made;
/// - for no project, one in none, else a new one;
/// - when nothing says a project, the oldest.
///
/// Without `project`, the title of a project is that project.
fn same_note(
    backend: &dyn Backend,
    named: &[NodeSummary],
    kind: Option<&str>,
    filing: &Filing,
    here: Option<NodeId>,
) -> Result<Option<NodeId>, BackendError> {
    let here = here.as_ref();
    if kind == Some(kinds::PROJECT) || matches!(filing, Filing::AsIs) {
        let project = named.iter().find(|n| n.kind == kinds::PROJECT);
        if project.is_some() || kind == Some(kinds::PROJECT) {
            return Ok(project.map(|n| n.id));
        }
    }
    let wanted = match (filing, here) {
        (Filing::In(project), _) | (Filing::AsIs, Some(project)) => Some(project),
        (Filing::Nowhere, _) => None,
        (Filing::AsIs, None) => return Ok(named.first().map(|n| n.id)),
    };
    let mut loose = None;
    for node in named {
        let links = backend.links_from(&node.id)?;
        let mut parts = links
            .iter()
            .filter(|l| l.kind == link_kinds::PART_OF)
            .peekable();
        if parts.peek().is_none() {
            let is_note = is_filed(&node.kind) && node.kind != kinds::CONVERSATION;
            loose = loose.or(is_note.then_some(node.id));
        } else if parts.any(|l| wanted.is_some_and(|project| l.to == *project)) {
            return Ok(Some(node.id));
        }
    }
    Ok(loose)
}

/// Whether a node of this kind is a note that belongs in a project.
fn is_filed(kind: &str) -> bool {
    ![kinds::PROJECT, kinds::CANVAS, "person"].contains(&kind)
}

/// Whether `project` is `node` or inside it, so `node` cannot be part of it.
fn is_inside(projects: &[Project], project: NodeId, node: NodeId) -> bool {
    let mut at = Some(project);
    // A loop made elsewhere ends too: no path is longer than the list.
    for _ in 0..=projects.len() {
        match at {
            Some(id) if id == node => return true,
            Some(id) => {
                at = projects
                    .iter()
                    .find(|p| p.node.id == id)
                    .and_then(|p| p.parent)
            }
            None => return false,
        }
    }
    false
}

/// Puts `node` in the project asked for, out of the others it is part of, and returns whether
/// anything changed. The new place is written first: if the rest fails, the note is in both and not
/// in none.
fn file_node(
    backend: &dyn Backend,
    projects: &[Project],
    node: &NodeId,
    into: Option<NodeId>,
    by: &Provenance,
) -> Result<bool, BackendError> {
    let mut links = backend.links_from(node)?;
    links.retain(|l| l.kind == link_kinds::PART_OF);
    let mut changed = false;
    if let Some(project) = into
        && !links.iter().any(|l| l.to == project)
    {
        backend.link(node, &project, link_kinds::PART_OF, by)?;
        changed = true;
    }
    for link in links {
        if Some(link.to) != into && projects.iter().any(|p| p.node.id == link.to) {
            backend.unlink(node, &link.to, link_kinds::PART_OF, by)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// The project, of `projects`, a node is part of.
fn filed_in(
    backend: &dyn Backend,
    node: &NodeId,
    projects: &[Project],
) -> Result<Option<String>, BackendError> {
    let links = backend.links_from(node)?;
    Ok(links
        .into_iter()
        .find(|l| l.kind == link_kinds::PART_OF && projects.iter().any(|p| p.node.id == l.to))
        .map(|l| l.to_title))
}

fn write_node(reach: &Reach<'_>, args: WriteArgs, by: &Provenance) -> Outcome {
    let home = reach.home();
    let backend = home.backend;
    let title = non_empty(args.title.clone());
    let kind = non_empty(args.kind.clone());
    // Before anything is written, so a project that is not there leaves nothing half done.
    let projects = backend.projects()?;
    let mut filing = filing(reach, &projects, args.project.clone())?;
    let here = reach.working_project(&projects).map(|p| p.node.id);
    let existing = match non_empty(args.id.clone()) {
        Some(id) => {
            let id = parse_id(&id)?;
            let node = backend.get_node(&id)?.ok_or_else(|| {
                elsewhere(reach, &id.to_string()).unwrap_or_else(|| {
                    ToolOutput::error(format!(
                        "No node has the id {id}. Leave the id out to create a node."
                    ))
                })
            })?;
            Some((node, title.clone()))
        }
        None => {
            let Some(title) = title.clone() else {
                return Err(ToolOutput::error(
                    "Pass a title to create a node, or the id of the node to edit.",
                ));
            };
            let named = backend.find_by_title(&title)?;
            match same_note(backend, &named, kind.as_deref(), &filing, here)? {
                Some(id) => backend.get_node(&id)?.map(|node| (node, None)),
                None => None,
            }
        }
    };

    if let (Filing::In(project), Some((node, _))) = (&filing, &existing)
        && is_inside(&projects, *project, node.id)
    {
        return Err(ToolOutput::error(
            "Nothing was saved: a project cannot be part of itself or of a project inside it.",
        ));
    }
    let is_new = existing.is_none();
    // Projects, people and canvases are not notes of the project at hand.
    let is_note = match (&kind, &existing) {
        (Some(kind), _) => is_filed(kind),
        (None, Some((node, _))) => is_filed(&node.kind),
        (None, None) => true,
    };
    // Whether the folder the agent works in chose the project.
    let mut by_folder = false;
    if is_new
        && is_note
        && matches!(filing, Filing::AsIs)
        && let Some(project) = here
    {
        filing = Filing::In(project);
        by_folder = true;
    }

    let mut merged = false;
    let (result, node) = match existing {
        Some((current, new_title)) => {
            let (body, appended) = match (args.body, args.append) {
                (Some(extra), true) => (None, Some(extra)),
                (body, _) => (body, None),
            };
            let update = NodeUpdate {
                kind,
                title: new_title,
                body,
                tags: args.tags,
            };
            let before = current.updated_at;
            let written = backend.write_body(&current.id, update, args.version.as_deref(), by)?;
            merged = written.merged;
            let mut node = written.node;
            if let Some(extra) = appended {
                // Added at the end of the text as it is now, merged with edits made meanwhile.
                node = backend.append_body(&current.id, &extra, by)?.node;
            }
            let result = if node.updated_at == before && node == current {
                "unchanged"
            } else {
                "updated"
            };
            (result, node)
        }
        None => {
            let new = knode_format::NewNode {
                kind: kind.unwrap_or_default(),
                title: title.unwrap_or_default(),
                body: args.body.unwrap_or_default(),
                tags: args.tags.unwrap_or_default(),
            };
            let node = match &filing {
                Filing::In(project) => backend.create_node_in(new, project, by)?,
                _ => backend.create_node(new, by)?,
            };
            ("created", node)
        }
    };

    let filed = match &filing {
        Filing::AsIs => Ok(false),
        Filing::Nowhere => file_node(backend, &projects, &node.id, None, by),
        Filing::In(project) => file_node(backend, &projects, &node.id, Some(*project), by),
    };
    let project = filed_in(backend, &node.id, &projects)?;

    let result = match (result, &filed) {
        ("unchanged", Ok(true)) => "updated",
        (result, _) => result,
    };

    let verb = match result {
        "created" => "Created",
        "updated" => "Updated",
        _ => "No change to",
    };
    let mut text = format!(
        "{verb} {} [[{}]] (id `{}`){}.\n",
        node.kind,
        node.title,
        node.id,
        in_space(home)
    );
    if merged {
        text.push_str(
            "Someone else changed this node since you read it. Your edit was merged with \
             theirs, so nothing they wrote was overwritten. Read it again with read_node to see \
             the result before changing it further.\n",
        );
    }
    if let Err(error) = filed {
        // The node is written: say so, and what is left to do.
        let _ = writeln!(
            text,
            "It was saved, but not put in its project: {error}. Call write_node again with its id \
             and project."
        );
    } else {
        match (&project, by_folder) {
            (Some(project), true) => {
                let _ = writeln!(
                    text,
                    "It is in the project \"{project}\", the one of the folder you work in. If it is \
                     about another, call write_node again with this id and project."
                );
            }
            (Some(project), false) => {
                let _ = writeln!(text, "It is in the project \"{project}\".");
            }
            (None, _) if is_new && is_note && matches!(filing, Filing::AsIs) => {
                if projects.is_empty() {
                    text.push_str(
                        "It is in no project, and the space has none. If it is about one, make \
                         the project with write_node (kind project), then call write_node again \
                         with this id and project.\n",
                    );
                } else {
                    let _ = writeln!(
                        text,
                        "It is in no project. If it is about one, call write_node again now with \
                         this id and project: {}. If its project is missing, make it first (kind \
                         project). Leave it as it is only when it is about the user or about \
                         every project.",
                        project_names(&projects)
                    );
                }
            }
            (None, _) => {}
        }
    }
    let ambiguous = if result == "unchanged" {
        Vec::new()
    } else {
        ambiguous_links(backend, &node)?
    };
    for link in &ambiguous {
        let others: Vec<String> = link.others.iter().map(described).collect();
        text.push_str(&format!(
            "[[{}]] is the title of several nodes. It went to the {}, not to the {}. If you \
             meant another, write its id in the link: [[id|{}]].\n",
            link.written,
            described(&link.linked),
            others.join(", the "),
            link.written,
        ));
    }
    let similar = if is_new {
        similar::similar_notes(home, &node)
    } else {
        Vec::new()
    };
    if !similar.is_empty() {
        let named: Vec<String> = similar
            .iter()
            .map(|n| format!("[[{}]] (id `{}`)", n.title, n.id))
            .collect();
        let _ = writeln!(
            text,
            "Similar notes were already here: {}. If one is about the same topic, read it, add \
             to it what is new and delete this one.",
            named.join(", ")
        );
    }
    let mut structured = json!({
        "result": result,
        "node": with_space(summary_json(&summary_of(&node)), home),
        "merged": merged,
    });
    if !ambiguous.is_empty() {
        structured["ambiguous_links"] = ambiguous
            .iter()
            .map(|link| {
                json!({
                    "link": link.written,
                    "linked": summary_json(&link.linked),
                    "others": link.others.iter().map(summary_json).collect::<Vec<_>>(),
                })
            })
            .collect();
    }
    if !similar.is_empty() {
        structured["similar"] = similar.iter().map(summary_json).collect();
    }
    if let Some(project) = project {
        structured["project"] = json!(project);
    }
    if let Some(name) = home.name {
        structured["space"] = json!(name);
    }
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    from: String,
    to: String,
    kind: Option<String>,
    text: Option<String>,
}

/// A node of another space the agent reads, as the target of a reference.
struct Elsewhere {
    space_id: String,
    space: String,
    node: NodeId,
    title: String,
    /// The title as the agent wrote it, or `None` when it wrote an id.
    written: Option<String>,
}

/// The node `reference` names in another space the agent reads: by id, by title, or as
/// `Space name:Title`. `None` when it names none, or several.
fn find_elsewhere(reach: &Reach<'_>, reference: &str) -> Result<Option<Elsewhere>, ToolOutput> {
    let reference = reference.trim();
    let reference = reference
        .strip_prefix("[[")
        .and_then(|r| r.strip_suffix("]]"))
        .unwrap_or(reference)
        .trim();
    let id = NodeId::parse(reference).ok();
    let home = reach.home();
    let others = || reach.readable().filter(|s| !std::ptr::eq(*s, home));
    let mut found = Vec::new();
    for space in others() {
        let name = space.name.unwrap_or_default();
        if let Some(id) = &id {
            if let Ok(Some(node)) = space.backend.get_node(id) {
                found.push((space, node.id, node.title, None));
            }
            continue;
        }
        let in_it = reference.match_indices(':').filter_map(|(i, _)| {
            let same = knode_md::title_key(&reference[..i]) == knode_md::title_key(name);
            same.then(|| reference[i + 1..].trim())
        });
        for title in in_it.chain([reference]).filter(|t| !t.is_empty()) {
            for node in space.backend.find_by_title(title).unwrap_or_default() {
                if !found.iter().any(|(_, id, _, _)| *id == node.id) {
                    found.push((space, node.id, node.title, Some(title.to_owned())));
                }
            }
        }
    }
    if found.len() != 1 {
        return Ok(None);
    }
    let Some((space, node, title, written)) = found.pop() else {
        return Ok(None);
    };
    Ok(Some(Elsewhere {
        space_id: space.backend.space_id()?,
        space: space.name.unwrap_or_default().to_owned(),
        node,
        title,
        written,
    }))
}

/// The target of a link in the space the agent saves to, or in another it reads.
enum Target {
    Here(NodeId),
    Elsewhere(Elsewhere),
}

fn target(reach: &Reach<'_>, reference: &str) -> Result<Target, ToolOutput> {
    match resolve_ref(reach.home().backend, reference) {
        Ok(id) => Ok(Target::Here(id)),
        Err(missing) => match find_elsewhere(reach, reference)? {
            Some(found) => Ok(Target::Elsewhere(found)),
            None => Err(elsewhere(reach, reference).unwrap_or(missing)),
        },
    }
}

fn only_refers_to(kind: Option<String>) -> Result<(), ToolOutput> {
    match non_empty(kind) {
        Some(kind) if kind != link_kinds::REFERS_TO => Err(ToolOutput::error(format!(
            "The target is in another space, and a link to another space is always {}: leave the \
             kind out.",
            link_kinds::REFERS_TO
        ))),
        _ => Ok(()),
    }
}

/// `link_nodes` to a node of another space: a reference at the end of the source's text, where
/// all references are. Nothing is written in the other space.
fn refer(
    reach: &Reach<'_>,
    from: &NodeId,
    to: Elsewhere,
    text: Option<String>,
    by: &Provenance,
) -> Outcome {
    let home = reach.home();
    let node = home
        .backend
        .get_node(from)?
        .ok_or_else(|| ToolOutput::error(format!("No node has the id {from}.")))?;
    let Some(words) = non_empty(text).or(to.written) else {
        return Err(ToolOutput::error(
            "Pass text with the words the reference shows, or name the target as \
             \"Space name:Title\". Everyone who reads this node sees those words, so the title of \
             a node of another space is never added for you.",
        ));
    };
    let already = home
        .backend
        .references(from)?
        .iter()
        .any(|r| r.node == to.node && r.space_id == to.space_id);
    let node = if already {
        node
    } else {
        let link = knode_md::reference_to(&to.space_id, &to.node.to_string(), &words);
        home.backend.append_body(from, &link, by)?.node
    };
    let text = format!(
        "{} [[{}]] refers to \"{}\" in {} ({}){}.\n",
        if already {
            "Already linked:"
        } else {
            "Linked:"
        },
        node.title,
        to.title,
        to.space,
        link_kinds::REFERS_TO,
        in_space(home)
    );
    let mut structured = json!({ "link": {
        "from": from.to_string(),
        "from_title": node.title,
        "kind": link_kinds::REFERS_TO,
        "to": to.node.to_string(),
        "to_title": to.title,
        "to_space": to.space,
        "to_space_id": to.space_id,
        "created_at": node.updated_at.to_string(),
        "created_by": provenance_json(&node.updated_by),
    }});
    if let Some(name) = home.name {
        structured["space"] = json!(name);
    }
    Ok(ToolOutput::ok(text, structured))
}

/// `unlink_nodes` of a reference to another space: a line that is only the reference goes; within
/// a sentence, the author's words stay.
fn stop_referring(reach: &Reach<'_>, from: &NodeId, to: Elsewhere, by: &Provenance) -> Outcome {
    let home = reach.home();
    let node = home
        .backend
        .get_node(from)?
        .ok_or_else(|| ToolOutput::error(format!("No node has the id {from}.")))?;
    let open = home.backend.open_body(from)?;
    let body = open.as_ref().map_or(&node.body, |o| &o.text);
    let is_it = |r: &knode_md::Reference| r.space == to.space_id && r.node == to.node.to_string();
    let in_links = knode_md::body_references(body);
    let removed = in_links.iter().any(is_it);
    if removed {
        let mut lines: Vec<String> = Vec::new();
        for line in body.split('\n') {
            let alone = knode_md::hide_references(line.trim(), |_| true);
            let only = knode_md::all_references(line);
            if only.len() == 1 && is_it(&only[0]) && only[0].text == *alone {
                // With the empty line that set it apart.
                if lines.last().is_some_and(|l| l.trim().is_empty()) {
                    lines.pop();
                }
                continue;
            }
            lines.push(knode_md::hide_references(line, is_it).into_owned());
        }
        let update = NodeUpdate {
            body: Some(lines.join("\n")),
            ..Default::default()
        };
        let version = open.as_ref().map(|o| o.version.as_str());
        home.backend.write_body(from, update, version, by)?;
    }
    let text = if removed {
        format!(
            "Removed the {} link from [[{}]] to \"{}\" in {}{}.\n",
            link_kinds::REFERS_TO,
            node.title,
            to.title,
            to.space,
            in_space(home)
        )
    } else {
        format!(
            "[[{}]] does not refer to \"{}\" in {}{}; nothing changed.\n",
            node.title,
            to.title,
            to.space,
            in_space(home)
        )
    };
    let mut structured = json!({
        "removed": removed,
        "from": from.to_string(),
        "to": to.node.to_string(),
        "kind": link_kinds::REFERS_TO,
    });
    if let Some(name) = home.name {
        structured["space"] = json!(name);
    }
    Ok(ToolOutput::ok(text, structured))
}

fn link_nodes(reach: &Reach<'_>, args: LinkArgs, by: &Provenance) -> Outcome {
    let home = reach.home();
    let backend = home.backend;
    let resolve = |reference: &str| {
        resolve_ref(backend, reference)
            .map_err(|missing| elsewhere(reach, reference).unwrap_or(missing))
    };
    let from = resolve(&args.from)?;
    let to = match target(reach, &args.to)? {
        Target::Here(id) => id,
        Target::Elsewhere(to) => {
            only_refers_to(args.kind)?;
            return refer(reach, &from, to, args.text, by);
        }
    };
    let kind = non_empty(args.kind).unwrap_or_else(|| link_kinds::RELATED.to_string());
    if kind == link_kinds::MENTIONS {
        return Err(ToolOutput::error(
            "mentions links come only from [[links]] in a body. Use related, or edit the body with write_node.",
        ));
    }
    let kinds = backend.link_kinds()?;
    let Some(known) = kinds.iter().find(|k| k.kind == kind) else {
        let names: Vec<&str> = kinds
            .iter()
            .filter(|k| k.kind != link_kinds::MENTIONS)
            .map(|k| k.kind.as_str())
            .collect();
        return Err(ToolOutput::error(format!(
            "This space has no link kind \"{kind}\". Use one of {}; link_kinds says what each \
             means. Ask the user to define a new kind with `knode kinds add`.",
            names.join(", ")
        )));
    };
    let link = backend.link(&from, &to, &kind, by)?;
    let text = format!(
        "Linked [[{}]] {} [[{}]] ({}){}.\n",
        link.from_title,
        known.label,
        link.to_title,
        link.kind,
        in_space(home)
    );
    let mut structured = json!({ "link": link_json(&link) });
    if let Some(name) = home.name {
        structured["space"] = json!(name);
    }
    Ok(ToolOutput::ok(text, structured))
}

fn unlink_nodes(reach: &Reach<'_>, args: LinkArgs, by: &Provenance) -> Outcome {
    let home = reach.home();
    let backend = home.backend;
    let resolve = |reference: &str| {
        resolve_ref(backend, reference)
            .map_err(|missing| elsewhere(reach, reference).unwrap_or(missing))
    };
    let from = resolve(&args.from)?;
    let to = match target(reach, &args.to)? {
        Target::Here(id) => id,
        Target::Elsewhere(to) => {
            only_refers_to(args.kind)?;
            return stop_referring(reach, &from, to, by);
        }
    };
    let kind = non_empty(args.kind).unwrap_or_else(|| link_kinds::RELATED.to_string());
    if kind == link_kinds::MENTIONS {
        return Err(ToolOutput::error(
            "mentions links come only from [[links]] in a body. Remove the [[link]] from the body with write_node.",
        ));
    }
    let title = |id: &NodeId| -> Result<String, ToolOutput> {
        Ok(backend
            .get_node(id)?
            .map_or_else(|| id.to_string(), |node| node.title))
    };
    let (from_title, to_title) = (title(&from)?, title(&to)?);
    let removed = backend.unlink(&from, &to, &kind, by)?;
    let text = if removed {
        format!(
            "Removed the {kind} link from [[{from_title}]] to [[{to_title}]]{}.\n",
            in_space(home)
        )
    } else {
        format!(
            "There is no {kind} link between [[{from_title}]] and [[{to_title}]]{}; nothing \
             changed. read_node lists the links of a node.\n",
            in_space(home)
        )
    };
    let mut structured = json!({
        "removed": removed,
        "from": from.to_string(),
        "to": to.to_string(),
        "kind": kind,
    });
    if let Some(name) = home.name {
        structured["space"] = json!(name);
    }
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
struct SetupGuideArgs {
    topic: Option<String>,
    source: Option<String>,
}

/// The guide an agent follows to set Knode up. The first one has the folder of the user's notes
/// filled in, and the space the agent is connected to, which is the one to set up.
fn setup_guide<B: Backend + ?Sized>(backend: &B, args: SetupGuideArgs) -> Outcome {
    if let Some(topic) = non_empty(args.topic).filter(|topic| topic != "start") {
        let Some(guide) = knode_vault::onboarding::guide(&topic) else {
            return Err(ToolOutput::error(format!(
                "there is no guide about {topic:?}: use start, connectors, devices, remote or tidy"
            )));
        };
        let structured = json!({ "source": Value::Null, "guide": guide });
        return Ok(ToolOutput::ok(guide.to_owned(), structured));
    }
    let source = non_empty(args.source)
        .map(|s| crate::backend::resolve_folder(&s).unwrap_or_else(|| s.into()));
    let mut guide = knode_vault::onboarding::agent_guide(source.as_slice());
    if let Some(space) = backend.space_path() {
        guide = guide.replacen(
            "\nSource folder:",
            &format!(
                "\nConnected space: {} (the space you are connected to; set up this one rather than creating another)\nSource folder:",
                space.display()
            ),
            1,
        );
    }
    let structured = json!({
        "source": source.as_ref().map(|p| p.display().to_string()),
        "guide": guide,
    });
    Ok(ToolOutput::ok(guide, structured))
}

#[derive(Deserialize)]
struct RecentArgs {
    limit: Option<usize>,
}

fn recent(reach: &Reach<'_>, args: RecentArgs) -> Outcome {
    let limit = clamp_limit(args.limit);
    let several = reach.is_several();
    let mut nodes: Vec<(&Reached<'_>, NodeSummary)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for space in reach.readable() {
        match space.backend.recent(limit) {
            Ok(found) => nodes.extend(found.into_iter().map(|node| (space, node))),
            Err(error) if several => notes.push(format!(
                "\"{}\" could not be read: {error}",
                space.name.unwrap_or("A space")
            )),
            Err(error) => return Err(error.into()),
        }
    }
    // Newest first across spaces; ties keep the space the agent saves to first.
    nodes.sort_by_key(|n| std::cmp::Reverse(n.1.updated_at));
    nodes.truncate(limit);
    let mut text = String::new();
    for note in &notes {
        let _ = writeln!(text, "Note: {note}\n");
    }
    if nodes.is_empty() {
        text.push_str(if several {
            "Your spaces are empty. Save something with write_node.\n"
        } else {
            "The space is empty. Save something with write_node.\n"
        });
    } else {
        let _ = writeln!(
            text,
            "{} changed most recently:",
            count(nodes.len(), "node")
        );
        for (i, (space, node)) in nodes.iter().enumerate() {
            let _ = write!(text, "\n{}. ", i + 1);
            summary_line(&mut text, node);
            space_line(&mut text, space, several);
        }
        text.push('\n');
    }
    let structured = json!({
        "nodes": nodes
            .iter()
            .map(|(space, node)| with_space(summary_json(node), space))
            .collect::<Vec<_>>()
    });
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
struct ProjectsArgs {
    project: Option<String>,
    limit: Option<usize>,
}

fn projects(reach: &Reach<'_>, args: ProjectsArgs) -> Outcome {
    let several = reach.is_several();
    let mut per_space: Vec<(&Reached<'_>, Vec<Project>)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for space in reach.readable() {
        match space.backend.projects() {
            Ok(projects) => per_space.push((space, projects)),
            Err(error) if several => notes.push(format!(
                "\"{}\" could not be read: {error}",
                space.name.unwrap_or("A space")
            )),
            Err(error) => return Err(error.into()),
        }
    }
    // The projects inside `of` (the top ones for `None`) in one space.
    fn children(all: &[Project], of: Option<NodeId>) -> Vec<&Project> {
        let known: std::collections::BTreeSet<NodeId> = all.iter().map(|p| p.node.id).collect();
        all.iter()
            .filter(|p| p.parent.filter(|id| known.contains(id)) == of)
            .collect()
    }
    let mut text = String::new();
    for note in &notes {
        let _ = writeln!(text, "Note: {note}\n");
    }
    let wanted = non_empty(args.project);
    let asks_for_unfiled = wanted
        .as_ref()
        .is_some_and(|w| w.eq_ignore_ascii_case(NO_PROJECT));
    // How many notes are in no project, and the ones to show. Best effort: a Knode Service of
    // before this was added does not know.
    let limit = clamp_limit(args.limit);
    let show = if asks_for_unfiled { limit } else { 0 };
    // `None` when a space cannot say, rather than a count that leaves it out.
    let mut unfiled: Option<u64> = notes.is_empty().then_some(0);
    let mut loose = Vec::new();
    if wanted.is_none() || asks_for_unfiled {
        for (space, _) in &per_space {
            match space.backend.notes_without_project(show) {
                Ok(found) => {
                    unfiled = unfiled.map(|n| n + found.total);
                    loose.extend(found.notes.into_iter().map(|note| (*space, note)));
                }
                Err(error) if asks_for_unfiled && !several => return Err(error.into()),
                Err(error) => {
                    unfiled = None;
                    if asks_for_unfiled {
                        let _ = writeln!(
                            text,
                            "Note: \"{}\" could not be read: {error}\n",
                            space.name.unwrap_or("A space")
                        );
                    }
                }
            }
        }
    }
    if asks_for_unfiled {
        loose.sort_by_key(|(_, note)| std::cmp::Reverse(note.updated_at));
        loose.truncate(limit);
        let _ = writeln!(
            text,
            "{} in no project{}. Some may be right there, such as how the user likes to work. Put \
             the others in theirs with write_node, passing id and project; it changes the space you \
             save to only.",
            match unfiled {
                Some(n) => count(usize::try_from(n).unwrap_or(usize::MAX), "note"),
                None => "Notes".to_string(),
            },
            if loose.is_empty() {
                String::new()
            } else {
                format!(", the {} changed last", loose.len())
            }
        );
        for (i, (space, note)) in loose.iter().enumerate() {
            let _ = write!(text, "\n{}. ", i + 1);
            summary_line(&mut text, note);
            space_line(&mut text, space, several);
        }
        text.push('\n');
        let mut structured = json!({
            "projects": [],
            "notes": loose
                .iter()
                .map(|(space, note)| with_space(summary_json(note), space))
                .collect::<Vec<_>>(),
        });
        if let Some(unfiled) = unfiled {
            structured["without_project"] = json!(unfiled);
        }
        return Ok(ToolOutput::ok(text, structured));
    }
    let Some(wanted) = wanted else {
        let total: usize = per_space.iter().map(|(_, all)| all.len()).sum();
        if total == 0 {
            text.push_str(
                "No projects yet. A project is a node of kind project that notes link to with \
                 part-of; create one with write_node (kind project), then pass it as project when \
                 you write a note.\n",
            );
        } else {
            let _ = writeln!(
                text,
                "{}. Pass one as project to list its notes.\n",
                count(total, "project")
            );
            fn tree(text: &mut String, depth: usize, of: Option<NodeId>, all: &[Project]) {
                for p in children(all, of) {
                    let _ = writeln!(
                        text,
                        "{}- **{}** (id `{}`): {}{}",
                        "  ".repeat(depth),
                        p.node.title,
                        p.node.id,
                        count(usize::try_from(p.notes).unwrap_or(0), "note"),
                        if p.projects > 0 {
                            format!(
                                ", {}",
                                count(usize::try_from(p.projects).unwrap_or(0), "project")
                            )
                        } else {
                            String::new()
                        }
                    );
                    if depth < 8 {
                        tree(text, depth + 1, Some(p.node.id), all);
                    }
                }
            }
            for (space, all) in per_space.iter().filter(|(_, all)| !all.is_empty()) {
                if let Some(name) = space.name.filter(|_| several) {
                    let _ = writeln!(text, "In \"{name}\":");
                }
                tree(&mut text, 0, None, all);
            }
        }
        if let Some(unfiled) = unfiled.filter(|n| *n > 0) {
            let _ = writeln!(
                text,
                "\n{} in no project: pass \"none\" as project to list them.",
                count(usize::try_from(unfiled).unwrap_or(usize::MAX), "note")
            );
        }
        let mut structured = json!({
            "projects": per_space
                .iter()
                .flat_map(|(space, all)| all.iter().map(move |p| project_json(p, space)))
                .collect::<Vec<_>>()
        });
        if let Some(unfiled) = unfiled {
            structured["without_project"] = json!(unfiled);
        }
        return Ok(ToolOutput::ok(text, structured));
    };
    let key = knode_md::title_key(&wanted);
    let found = per_space
        .iter()
        .find_map(|(space, all)| {
            all.iter()
                .find(|p| p.node.id.to_string() == wanted)
                .map(|p| (*space, all, p))
        })
        .or_else(|| {
            per_space.iter().find_map(|(space, all)| {
                all.iter()
                    .find(|p| knode_md::title_key(&p.node.title) == key)
                    .map(|p| (*space, all, p))
            })
        });
    let Some((space, all, project)) = found else {
        return Err(ToolOutput::error(format!(
            "No project is called \"{wanted}\". Call projects without project to list them."
        )));
    };
    let notes = space
        .backend
        .project_notes(&project.node.id, clamp_limit(args.limit))?;
    let inside = children(all, Some(project.node.id));
    summary_line(&mut text, &project.node);
    space_line(&mut text, space, several);
    text.push('\n');
    if let Some(parent) = project
        .parent
        .and_then(|id| all.iter().find(|p| p.node.id == id))
    {
        let _ = writeln!(
            text,
            "Part of **{}** (id `{}`).",
            parent.node.title, parent.node.id
        );
    }
    if !inside.is_empty() {
        let names: Vec<_> = inside
            .iter()
            .map(|p| format!("**{}**", p.node.title))
            .collect();
        let _ = writeln!(text, "Projects inside: {}.", names.join(", "));
    }
    if notes.is_empty() {
        text.push_str("No notes are part of it yet.\n");
    } else {
        let _ = writeln!(
            text,
            "\n{} of {}, most recently changed first (read_node reads one):",
            count(notes.len(), "note"),
            project.notes
        );
        for (i, node) in notes.iter().enumerate() {
            let _ = write!(text, "\n{}. ", i + 1);
            summary_line(&mut text, node);
        }
        text.push('\n');
    }
    let structured = json!({
        "project": project_json(project, space),
        "projects": inside.iter().map(|p| project_json(p, space)).collect::<Vec<_>>(),
        "notes": notes.iter().map(|n| with_space(summary_json(n), space)).collect::<Vec<_>>(),
    });
    Ok(ToolOutput::ok(text, structured))
}

fn project_json(project: &Project, space: &Reached<'_>) -> Value {
    let mut json = json!({
        "node": with_space(summary_json(&project.node), space),
        "notes": project.notes,
        "projects": project.projects,
    });
    if let Some(parent) = project.parent {
        json["parent"] = json!(parent.to_string());
    }
    json
}

#[derive(Deserialize)]
struct HistoryArgs {
    node: Option<String>,
    limit: Option<usize>,
}

fn history(reach: &Reach<'_>, space: &Reached<'_>, args: HistoryArgs) -> Outcome {
    let backend = space.backend;
    // Change ids are numbers of one space: undo needs to know which.
    let label = reach.is_several().then(|| reach.label(space)).flatten();
    let limit = clamp_limit(args.limit);
    let node = match non_empty(args.node) {
        // A deleted node has no title any more, but its id still has a history.
        Some(node) => Some(match NodeId::parse(&node) {
            Ok(id) => id,
            Err(_) => resolve_ref(backend, &node)?,
        }),
        None => None,
    };
    let changes = match &node {
        Some(id) => backend.changes_of(&id.to_string(), limit)?,
        None => backend.changes(limit, None)?,
    };
    let mut titles = std::collections::HashMap::new();
    for change in &changes {
        if let Ok(id) = NodeId::parse(&change.subject)
            && let std::collections::hash_map::Entry::Vacant(entry) = titles.entry(id)
        {
            entry.insert(backend.get_node(&id)?.map(|n| n.title));
        }
    }
    let title_of = |change: &Change| -> Option<String> {
        NodeId::parse(&change.subject)
            .ok()
            .and_then(|id| titles.get(&id).cloned().flatten())
    };
    let mut text = String::new();
    if changes.is_empty() {
        text.push_str("No changes yet.\n");
    } else {
        let what = match &node {
            Some(id) => match titles.get(id).cloned().flatten() {
                Some(title) => format!("to [[{title}]]"),
                None => format!("to node `{id}`"),
            },
            None => "to the space".to_string(),
        };
        let _ = writeln!(
            text,
            "The latest {} {what}{}, newest first:\n",
            count(changes.len(), "change"),
            label
                .as_ref()
                .map(|l| format!(" in \"{l}\""))
                .unwrap_or_default()
        );
        for change in &changes {
            let subject = match title_of(change) {
                Some(title) => format!(" [[{title}]]"),
                None if change.subject.is_empty() => String::new(),
                None => format!(" `{}`", change.subject),
            };
            let undoes = change
                .undoes
                .map(|u| format!(" (undoes change {u})"))
                .unwrap_or_default();
            let _ = writeln!(
                text,
                "- change {}: {}{subject}{undoes}, {} by {}",
                change.id,
                change.action,
                change.changed_at,
                who(&change.changed_by)
            );
        }
    }
    let structured = json!({
        "node": node.map(|id| id.to_string()),
        "space": label,
        "changes": changes.iter().map(|c| change_json(c, title_of(c))).collect::<Vec<_>>(),
    });
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoArgs {
    change: ChangeId,
    space: Option<String>,
}

fn undo(reach: &Reach<'_>, args: UndoArgs, by: &Provenance) -> Outcome {
    let home = reach.home();
    let backend = home.backend;
    // Every space numbers its own changes, so the same id is another change in another space.
    if reach.is_several()
        && let Some(label) = reach.label(home)
    {
        match non_empty(args.space) {
            Some(space) if space == label => {}
            Some(space) => {
                return Err(ToolOutput::error(format!(
                    "Change {} of \"{space}\" cannot be undone from here: you save to \
                     \"{label}\" only. Nothing was changed. Ask the user, who can undo it in the \
                     history of \"{space}\".",
                    args.change
                )));
            }
            None => {
                return Err(ToolOutput::error(format!(
                    "Pass space with the change: you read several spaces, and change {} is \
                     another change in each. history says which space its changes are in. \
                     Nothing was changed.",
                    args.change
                )));
            }
        }
    }
    let Some(detail) = backend.change(args.change)? else {
        return Err(ToolOutput::error(format!(
            "There is no change {}. Use history to find the id of your change.",
            args.change
        )));
    };
    let original = &detail.change;
    // Knode Service checks the name of the agent's key itself; the name the client gives is
    // only trusted for a space opened directly.
    let mine = original.changed_by.kind == ActorKind::Agent
        && (backend.knows_the_agent() || original.changed_by.actor == by.actor);
    if !mine {
        return Err(ToolOutput::error(format!(
            "Change {} was made by {}, not by you. You can only undo your own changes; \
             ask the user, who can run `knode undo {}` if they want it undone.",
            original.id,
            who(&original.changed_by),
            original.id
        )));
    }
    let undo = backend.undo(original.id, false, by).map_err(|e| match e {
        BackendError::Invalid(message) => ToolOutput::error(format!(
            "{message}. Nothing was changed. If it is still worth undoing, tell the user: they \
             can check the history and run `knode undo {} --force`.",
            original.id
        )),
        other => other.into(),
    })?;
    let title = match NodeId::parse(&undo.subject) {
        Ok(id) => backend.get_node(&id)?.map(|n| n.title),
        Err(_) => None,
    };
    let what = match (&title, original.action.as_str()) {
        (_, actions::NODE_CREATE) => "the node it created was deleted".to_string(),
        (Some(title), _) => format!("[[{title}]] is back to how it was before"),
        (None, _) => "what it changed is back to how it was before".to_string(),
    };
    let text = format!(
        "Undid change {} ({}): {what}. The undo is change {}; undo it to redo yours.\n",
        original.id, original.action, undo.id
    );
    let structured = json!({ "undone": original.id, "change": change_json(&undo, title) });
    Ok(ToolOutput::ok(text, structured))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    node: String,
}

fn delete_node<B: Backend + ?Sized>(backend: &B, args: DeleteArgs, by: &Provenance) -> Outcome {
    let reference = args.node.trim();
    if reference.is_empty() {
        return Err(ToolOutput::error(
            "Pass the id or title of the node to delete.",
        ));
    }
    if NodeId::parse(reference).is_err() {
        let same = backend.find_by_title(reference)?;
        if same.len() > 1 {
            let ids: Vec<String> = same.iter().map(|n| format!("`{}`", n.id)).collect();
            return Err(ToolOutput::error(format!(
                "{} nodes have the title \"{reference}\": {}. Read them and pass the id of the \
                 one to delete.",
                same.len(),
                ids.join(", ")
            )));
        }
    }
    let id = resolve_ref(backend, reference)?;
    let Some(node) = backend.get_node(&id)? else {
        return Err(ToolOutput::error(format!("There is no node {id}.")));
    };
    backend.delete_node(&id, by)?;
    let change = backend
        .changes_of(&id.to_string(), 1)?
        .into_iter()
        .next()
        .filter(|c| c.action == actions::NODE_DELETE)
        .map(|c| c.id);
    let undo = match change {
        Some(change) => format!(" The delete is change {change}; undo it to bring the node back."),
        None => String::new(),
    };
    let text = format!("Deleted [[{}]] (`{id}`).{undo}\n", node.title);
    let structured = json!({ "deleted": id.to_string(), "title": node.title, "change": change });
    Ok(ToolOutput::ok(text, structured))
}

fn change_json(change: &Change, subject_title: Option<String>) -> Value {
    json!({
        "id": change.id,
        "action": change.action,
        "subject": change.subject,
        "subject_title": subject_title,
        "changed_at": change.changed_at.to_string(),
        "changed_by": provenance_json(&change.changed_by),
        "undoes": change.undoes,
    })
}

fn resolve_ref<B: Backend + ?Sized>(backend: &B, reference: &str) -> Result<NodeId, ToolOutput> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err(ToolOutput::error(
            "Pass a node id or title for from and to.",
        ));
    }
    if let Ok(id) = NodeId::parse(reference)
        && backend.get_node(&id)?.is_some()
    {
        return Ok(id);
    }
    match backend.find_by_title(reference)?.first() {
        Some(found) => Ok(found.id),
        None => Err(ToolOutput::error(format!(
            "No node has the id or title \"{reference}\". Use search to find it, or write_node to create it."
        ))),
    }
}

fn parse_id(text: &str) -> Result<NodeId, ToolOutput> {
    NodeId::parse(text).map_err(|_| {
        ToolOutput::error(format!(
            "\"{text}\" is not a node id. Ids look like 01K83N6V4W5D2XQJ0Y7RZ9T1AB; pass a title instead if you have one."
        ))
    })
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn count(n: usize, noun: &str) -> String {
    count_as(n, noun, &format!("{noun}s"))
}

fn count_as(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn who(by: &Provenance) -> String {
    format!("{} ({})", by.actor, by.kind.as_str())
}

fn summary_line(text: &mut String, node: &NodeSummary) {
    let _ = write!(text, "**{}** ({}, id `{}`", node.title, node.kind, node.id);
    // The imported file tells apart notes of the same name, such as many `README`.
    if let Some(path) = &node.path {
        let _ = write!(text, ", from `{path}`");
    }
    let _ = write!(
        text,
        "), updated {} by {}",
        node.updated_at,
        who(&node.updated_by)
    );
}

/// Links as a node shows them, such as `- links:` then `  - part of [[Plan]] (part-of, id ..)`.
fn labeled_lines<'a>(text: &mut String, heading: &str, links: impl Iterator<Item = &'a NodeLink>) {
    let mut links = links.peekable();
    if links.peek().is_none() {
        return;
    }
    let _ = writeln!(text, "- {heading}:");
    for link in links {
        let _ = writeln!(
            text,
            "  - {} [[{}]] ({}, id `{}`)",
            link.label, link.title, link.link.kind, link.node
        );
    }
}

fn summary_of(node: &Node) -> NodeSummary {
    NodeSummary {
        id: node.id,
        kind: node.kind.clone(),
        title: node.title.clone(),
        created_at: node.created_at,
        updated_at: node.updated_at,
        updated_by: node.updated_by.clone(),
        path: None,
    }
}

fn provenance_json(by: &Provenance) -> Value {
    json!({ "kind": by.kind.as_str(), "actor": by.actor })
}

fn summary_json(node: &NodeSummary) -> Value {
    let mut json = json!({
        "id": node.id.to_string(),
        "title": node.title,
        "kind": node.kind,
        "created_at": node.created_at.to_string(),
        "updated_at": node.updated_at.to_string(),
        "updated_by": provenance_json(&node.updated_by),
    });
    if let Some(path) = &node.path {
        json["path"] = json!(path);
    }
    json
}

fn hit_json(hit: &HybridHit, space: &Reached<'_>) -> Value {
    json!({
        "node": with_space(summary_json(&hit.node), space),
        "snippet": hit.snippet,
        "score": hit.score,
        "word_rank": hit.word_rank,
        "meaning_rank": hit.meaning_rank,
    })
}

/// `value` with the name of the space it comes from, when known.
fn with_space(mut value: Value, space: &Reached<'_>) -> Value {
    if let Some(name) = space.name {
        value["space"] = json!(name);
    }
    value
}

/// Which space a result line comes from, when the agent reads several.
fn space_line(text: &mut String, space: &Reached<'_>, several: bool) {
    if let Some(name) = space.name.filter(|_| several) {
        let _ = write!(text, ", in \"{name}\"");
    }
}

/// ` in "Work"`: the space a change was made in, when known.
fn in_space(space: &Reached<'_>) -> String {
    space
        .name
        .map(|name| format!(" in \"{name}\""))
        .unwrap_or_default()
}

/// The error for a node the agent asked to change in the space it saves to, when it is in
/// another space it reads: changes go to one space only (decision 0017).
fn elsewhere(reach: &Reach<'_>, reference: &str) -> Option<ToolOutput> {
    let space = reach.space_of(reference);
    if std::ptr::eq(space, reach.home()) {
        return None;
    }
    Some(ToolOutput::error(format!(
        "\"{}\" is in the space \"{}\", which you read but do not save to here: you save to \
         \"{}\" only, and links join nodes of one space. Save what you need to the space you \
         save to with write_node, or ask the user to make the change in \"{}\".",
        reference.trim(),
        space.name.unwrap_or("another space"),
        reach
            .home()
            .name
            .unwrap_or("the space you were started with"),
        space.name.unwrap_or("that space"),
    )))
}

fn node_json(node: &Node) -> Value {
    json!({
        "id": node.id.to_string(),
        "title": node.title,
        "kind": node.kind,
        "body": node.body,
        "tags": node.tags,
        "created_at": node.created_at.to_string(),
        "created_by": provenance_json(&node.created_by),
        "updated_at": node.updated_at.to_string(),
        "updated_by": provenance_json(&node.updated_by),
    })
}

fn link_json(link: &Link) -> Value {
    json!({
        "from": link.from.to_string(),
        "from_title": link.from_title,
        "to": link.to.to_string(),
        "to_title": link.to_title,
        "kind": link.kind,
        "created_at": link.created_at.to_string(),
        "created_by": provenance_json(&link.created_by),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{DirectBackend, Reachable, SearchResults};
    use knode_format::{ActorKind, Space};

    fn backend() -> (tempfile::TempDir, DirectBackend) {
        let dir = tempfile::tempdir().unwrap();
        let space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        (dir, DirectBackend::from_space(space))
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn run(backend: &DirectBackend, name: &str, value: Value) -> ToolOutput {
        call(backend, "test-agent", name, args(value)).expect("a known tool")
    }

    /// Checks that every required key of the schema is in the value, recursively.
    pub(super) fn conforms(schema: &Value, value: &Value) -> bool {
        match schema.get("type").and_then(Value::as_str) {
            Some("object") => {
                let Some(object) = value.as_object() else {
                    return false;
                };
                let required = schema["required"].as_array().cloned().unwrap_or_default();
                let props = schema["properties"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                required
                    .iter()
                    .all(|key| object.contains_key(key.as_str().unwrap()))
                    && object
                        .iter()
                        .all(|(key, v)| props.get(key).is_none_or(|s| conforms(s, v)))
            }
            Some("array") => value
                .as_array()
                .is_some_and(|items| items.iter().all(|v| conforms(&schema["items"], v))),
            Some("string") => value.is_string(),
            Some("number") => value.is_number(),
            Some("integer") => value.is_i64() || value.is_u64(),
            Some("boolean") => value.is_boolean(),
            _ => true,
        }
    }

    fn check_schema(name: &str, output: &ToolOutput) {
        let def = definitions().into_iter().find(|d| d.name == name).unwrap();
        let structured = output.structured.as_ref().expect("structured content");
        assert!(
            conforms(&def.output_schema, structured),
            "{name} output does not follow its schema: {structured:#}"
        );
    }

    /// Makes the next search of `backend` find the notes with these titles by meaning, at these
    /// distances, ranked as one space ranks its own.
    fn finds_by_meaning(backend: &DirectBackend, near: &[(String, f64)]) {
        let hits = near.iter().enumerate().map(|(index, (title, distance))| {
            let rank = Some(index as u32 + 1);
            HybridHit {
                node: backend.find_by_title(title).unwrap().remove(0),
                snippet: String::new(),
                score: knode_format::rrf_score(None, rank),
                word_rank: None,
                meaning_rank: rank,
                distance: Some(*distance),
            }
        });
        *backend.next_search.lock().unwrap() = Some(Ok(SearchResults {
            mode: SearchMode::Hybrid,
            hits: hits.collect(),
            note: None,
        }));
    }

    #[test]
    fn search_ranks_the_notes_of_several_spaces_by_how_near_they_are() {
        let (dir, tiny) = backend();
        let path = dir.path().join("Large.knode");
        let large = DirectBackend::from_space(Space::create(&path, "Large").unwrap());
        let fill = |backend: &DirectBackend, name: &str, notes: u32, from: f64| {
            let near: Vec<(String, f64)> = (1..=notes)
                .map(|i| (format!("{name} {i}"), from + f64::from(i) / 100.0))
                .collect();
            for (title, _) in &near {
                run(backend, "write_node", json!({ "title": title }));
            }
            finds_by_meaning(backend, &near);
        };
        fill(&tiny, "Recipe", 3, 0.6);
        fill(&large, "Search", 20, 0.1);
        let own = Reachable {
            path: tiny.space_path().unwrap(),
            name: "Tiny".into(),
            writable: true,
            folders: Ok(Vec::new()),
            backend: Box::new(DirectBackend::unavailable("the space it is started on")),
        };
        let other = Reachable {
            path,
            name: "Large".into(),
            writable: true,
            folders: Ok(Vec::new()),
            backend: Box::new(large),
        };
        let spaces = [own, other];
        let reach = Reach::new(&tiny, &spaces, false, None);
        let out = call_in(
            &reach,
            "test-agent",
            "search",
            args(json!({ "query": "how results are ranked", "limit": 5 })),
        )
        .unwrap();
        check_schema("search", &out);
        let hits = out.structured.unwrap()["hits"].clone();
        let found: Vec<&str> = hits
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["node"]["title"].as_str().unwrap())
            .collect();
        assert_eq!(
            found,
            ["Search 1", "Search 2", "Search 3", "Search 4", "Search 5"]
        );
        assert_eq!(hits[0]["node"]["space"], "Large");
    }

    fn similar_titles(out: &ToolOutput) -> Vec<String> {
        assert!(!out.is_error, "{}", out.text);
        check_schema("write_node", out);
        out.structured.as_ref().unwrap()["similar"]
            .as_array()
            .map(|notes| {
                notes
                    .iter()
                    .map(|n| n["title"].as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn creating_a_note_names_the_ones_on_the_same_topic() {
        let (_dir, backend) = backend();
        let write = |value| run(&backend, "write_node", value);
        write(json!({ "title": "Postgres backup plan" }));
        write(json!({ "title": "Postgres backup plan talk", "kind": "conversation" }));
        write(json!({ "title": "Postgres backup plan day", "kind": "event" }));
        write(json!({ "title": "Postgres backups", "kind": "project" }));
        write(json!({ "title": "Tomato soup recipe" }));

        // Found by meaning, close by its title. The nearest note is about something else.
        let near = [
            "Tomato soup recipe",
            "Postgres backup plan talk",
            "Postgres backup plan day",
            "Postgres backups",
            "Postgres backup plan",
        ];
        finds_by_meaning(&backend, &near.map(|title| (title.to_string(), 0.1)));
        let out = write(json!({ "title": "Backup plan for Postgres" }));
        assert_eq!(out.structured.as_ref().unwrap()["result"], "created");
        assert_eq!(similar_titles(&out), ["Postgres backup plan"]);
        assert!(
            out.text
                .contains("Similar notes were already here: [[Postgres backup plan]]"),
            "{}",
            out.text
        );

        // By words alone, and never the note itself.
        let out = write(json!({ "title": "Tomato soup" }));
        assert_eq!(similar_titles(&out), ["Tomato soup recipe"]);
    }

    #[test]
    fn at_most_three_similar_notes_are_named() {
        let (_dir, backend) = backend();
        for word in ["draft", "ideas", "costs", "dates"] {
            let title = format!("Office move plan {word}");
            run(&backend, "write_node", json!({ "title": title }));
        }
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "Office move plan" }),
        );
        assert_eq!(similar_titles(&out).len(), 3);
    }

    #[test]
    fn a_note_near_nothing_is_created_quietly() {
        let (_dir, backend) = backend();
        let write = |value| run(&backend, "write_node", value);
        write(json!({ "title": "Tomato soup recipe", "body": "The postgres backup plan." }));
        finds_by_meaning(&backend, &[("Tomato soup recipe".to_string(), 0.01)]);
        let out = write(json!({ "title": "Postgres backup plan" }));
        assert!(similar_titles(&out).is_empty());
        assert!(!out.text.contains("Similar"), "{}", out.text);
        // Not even when the words are in its body.
        let out = write(json!({ "title": "Postgres backup" }));
        assert_eq!(similar_titles(&out), ["Postgres backup plan"]);
    }

    #[test]
    fn notes_of_the_same_name_in_two_projects_are_not_similar() {
        let (_dir, backend) = backend();
        let write = |value| run(&backend, "write_node", value);
        write(json!({ "title": "web", "kind": "project" }));
        write(json!({ "title": "mac", "kind": "project" }));
        write(json!({ "title": "Release checklist", "project": "web" }));
        let out = write(json!({ "title": "Release checklist", "project": "mac" }));
        assert_eq!(out.structured.as_ref().unwrap()["result"], "created");
        assert!(similar_titles(&out).is_empty());
        finds_by_meaning(&backend, &[("Release checklist".to_string(), 0.1)]);
        let out = write(json!({ "title": "The release checklist", "project": "web" }));
        assert_eq!(similar_titles(&out), ["Release checklist"]);
    }

    #[test]
    fn updating_a_note_does_not_look_for_similar_ones() {
        let (_dir, backend) = backend();
        let write = |value| run(&backend, "write_node", value);
        write(json!({ "title": "Office move plan" }));
        write(json!({ "title": "Plan of the office move" }));
        finds_by_meaning(&backend, &[("Office move plan".to_string(), 0.1)]);
        let out = write(json!({ "title": "Plan of the office move", "body": "In May." }));
        assert_eq!(out.structured.as_ref().unwrap()["result"], "updated");
        assert!(similar_titles(&out).is_empty());
        assert!(backend.next_search.lock().unwrap().is_some(), "no search");
    }

    #[test]
    fn a_failed_search_for_similar_notes_does_not_fail_the_write() {
        let (_dir, backend) = backend();
        run(
            &backend,
            "write_node",
            json!({ "title": "Office move plan" }),
        );
        *backend.next_search.lock().unwrap() = Some(Err(BackendError::Failed("broken".into())));
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "The office move plan" }),
        );
        assert!(similar_titles(&out).is_empty());
        assert!(!out.text.contains("broken"), "{}", out.text);
        assert_eq!(
            backend.find_by_title("The office move plan").unwrap().len(),
            1
        );
        assert!(backend.next_search.lock().unwrap().is_none(), "it searched");
    }

    #[test]
    fn every_tool_is_defined_once() {
        let names: Vec<&str> = definitions().iter().map(|d| d.name).collect();
        assert_eq!(names, TOOL_NAMES);
        for def in definitions() {
            assert_eq!(def.input_schema["type"], "object");
            assert_eq!(def.output_schema["type"], "object");
            assert!(
                def.description.len() > 80,
                "{} needs a description",
                def.name
            );
        }
    }

    #[test]
    fn unknown_tools_are_none() {
        let (_dir, backend) = backend();
        assert!(call(&backend, "a", "delete_everything", Map::new()).is_none());
    }

    #[test]
    fn a_rewrite_based_on_the_version_read_keeps_later_edits() {
        let (_dir, backend) = backend();
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "Plan", "body": "Ship the format." }),
        );
        let id = out.structured.unwrap()["node"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let read = run(&backend, "read_node", json!({ "id": id }));
        check_schema("read_node", &read);
        let version = read.structured.unwrap()["version"]
            .as_str()
            .unwrap()
            .to_string();

        // Another agent adds a line meanwhile.
        let other = call(
            &backend,
            "other-agent",
            "write_node",
            args(json!({ "id": id, "body": "Their line.", "append": true })),
        )
        .unwrap();
        assert!(!other.is_error, "{}", other.text);

        let out = run(
            &backend,
            "write_node",
            json!({ "id": id, "body": "Ship the format first.", "version": version }),
        );
        assert!(!out.is_error, "{}", out.text);
        check_schema("write_node", &out);
        assert!(out.text.contains("merged"), "{}", out.text);
        let node = backend
            .get_node(&NodeId::parse(&id).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(node.body, "Ship the format first.\n\nTheir line.");

        let bad = run(
            &backend,
            "write_node",
            json!({ "id": id, "body": "x", "version": "v1" }),
        );
        assert!(bad.is_error);
        assert!(bad.text.contains("read_node"), "{}", bad.text);
    }

    #[test]
    fn write_creates_then_updates_by_title() {
        let (_dir, backend) = backend();
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "Pricing", "body": "Per seat.", "tags": ["Biz"] }),
        );
        assert!(!out.is_error, "{}", out.text);
        check_schema("write_node", &out);
        let structured = out.structured.unwrap();
        assert_eq!(structured["result"], "created");
        assert_eq!(structured["node"]["updated_by"]["actor"], "test-agent");
        assert_eq!(structured["node"]["updated_by"]["kind"], "agent");
        let id = structured["node"]["id"].as_str().unwrap().to_string();

        let out = run(
            &backend,
            "write_node",
            json!({ "title": "pricing", "body": "Flat fee.", "append": true }),
        );
        assert_eq!(out.structured.unwrap()["result"], "updated");
        let node = backend
            .get_node(&NodeId::parse(&id).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(node.body, "Per seat.\n\nFlat fee.");
        assert_eq!(node.tags, ["biz"]);
        assert_eq!(node.updated_by.kind, ActorKind::Agent);

        let out = run(
            &backend,
            "write_node",
            json!({ "id": id, "body": "Flat fee." }),
        );
        assert_eq!(out.structured.unwrap()["result"], "updated");
        let out = run(
            &backend,
            "write_node",
            json!({ "id": id, "body": "Flat fee." }),
        );
        assert_eq!(out.structured.unwrap()["result"], "unchanged");
        assert!(out.text.starts_with("No change to note [[Pricing]]"));
    }

    #[test]
    fn write_explains_what_is_missing() {
        let (_dir, backend) = backend();
        let out = run(&backend, "write_node", json!({ "body": "No title" }));
        assert!(out.is_error);
        assert!(out.text.contains("Pass a title"));
        let out = run(&backend, "write_node", json!({ "id": "nope" }));
        assert!(out.is_error);
        assert!(out.text.contains("not a node id"));
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "x", "kind": "Bad Kind" }),
        );
        assert!(out.is_error, "{}", out.text);
        let out = run(&backend, "write_node", json!({ "title": 3 }));
        assert!(out.is_error);
        assert!(out.text.starts_with("Invalid arguments"));
    }

    #[test]
    fn results_say_which_file_a_note_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        let by = Provenance::person("Tester");
        let node = space
            .create_node(
                knode_format::NewNode::note("README", "The app readme."),
                &by,
            )
            .unwrap();
        space
            .set_property(
                &node.id,
                knode_format::property_keys::MARKDOWN_PATH,
                "app/README.md",
                &by,
            )
            .unwrap();
        let backend = DirectBackend::from_space(space);
        let out = run(&backend, "search", json!({ "query": "app" }));
        check_schema("search", &out);
        assert!(out.text.contains("from `app/README.md`"), "{}", out.text);
        assert_eq!(
            out.structured.as_ref().unwrap()["hits"][0]["node"]["path"],
            "app/README.md"
        );
        let out = run(&backend, "recent", json!({}));
        check_schema("recent", &out);
        assert!(out.text.contains("from `app/README.md`"), "{}", out.text);
    }

    /// Writes with `write_node` and returns its text and structured result.
    fn write(backend: &DirectBackend, value: Value) -> (String, Value) {
        let out = run(backend, "write_node", value);
        assert!(!out.is_error, "{}", out.text);
        check_schema("write_node", &out);
        (out.text, out.structured.unwrap())
    }

    #[test]
    fn write_puts_a_node_in_a_project_moves_it_and_takes_it_out() {
        let (_dir, backend) = backend();
        write(&backend, json!({ "title": "web", "kind": "project" }));
        write(&backend, json!({ "title": "app", "kind": "project" }));
        let (text, saved) = write(&backend, json!({ "title": "Plan", "project": "WEB" }));
        assert_eq!(saved["project"], "web");
        assert!(text.contains("in the project \"web\""), "{text}");
        let id = saved["node"]["id"].as_str().unwrap().to_string();

        // An edit leaves it where it is; another project moves it out of the first.
        let (_, saved) = write(&backend, json!({ "id": id, "body": "Ship." }));
        assert_eq!(saved["project"], "web");
        let (_, saved) = write(&backend, json!({ "id": id, "project": "[[app]]" }));
        assert_eq!(saved["project"], "app");
        assert_eq!(saved["node"]["id"], id.as_str());
        let parts = |backend: &DirectBackend| {
            let links = backend.links_from(&NodeId::parse(&id).unwrap()).unwrap();
            links
                .iter()
                .filter(|l| l.kind == link_kinds::PART_OF)
                .count()
        };
        assert_eq!(parts(&backend), 1);
        let (text, saved) = write(&backend, json!({ "id": id, "project": "none" }));
        assert!(saved.get("project").is_none());
        assert!(!text.contains("no project"), "{text}");
        assert_eq!(parts(&backend), 0);
    }

    #[test]
    fn a_new_node_in_no_project_says_so_and_a_wrong_project_saves_nothing() {
        let (_dir, backend) = backend();
        let (text, _) = write(&backend, json!({ "title": "First" }));
        assert!(text.contains("the space has none"), "{text}");
        let (text, _) = write(&backend, json!({ "title": "web", "kind": "project" }));
        assert!(!text.contains("no project"), "{text}");
        let (text, _) = write(&backend, json!({ "title": "Second" }));
        assert!(
            text.contains("no project") && text.contains("\"web\""),
            "{text}"
        );
        let (text, _) = write(
            &backend,
            json!({ "title": "How I work", "project": "none" }),
        );
        assert!(!text.contains("no project"), "{text}");

        let out = run(
            &backend,
            "write_node",
            json!({ "title": "Third", "project": "wbe" }),
        );
        assert!(out.is_error);
        assert!(out.text.contains("\"web\""), "{}", out.text);
        assert!(backend.find_by_title("Third").unwrap().is_empty());
    }

    #[test]
    fn a_project_is_found_however_its_accent_is_written() {
        let (_dir, backend) = backend();
        write(
            &backend,
            json!({ "title": "Cafe\u{301}", "kind": "project" }),
        );
        let args = json!({ "title": "Beans", "project": "CAF\u{c9}" });
        let out = run(&backend, "write_node", args);
        assert!(!out.is_error, "{}", out.text);
        let out = run(&backend, "projects", json!({ "project": "caf\u{e9}" }));
        assert!(out.text.contains("Beans"), "{}", out.text);
    }

    #[test]
    fn a_title_two_projects_share_is_two_notes() {
        let (_dir, backend) = backend();
        for project in ["web", "app"] {
            write(&backend, json!({ "title": project, "kind": "project" }));
        }
        let status = |project: &str, body: &str| {
            let value = json!({ "title": "Status", "project": project, "body": body });
            write(&backend, value).1
        };
        let web = status("web", "Web text.");
        let app = status("app", "App text.");
        assert_eq!(app["result"], "created");
        assert_ne!(web["node"]["id"], app["node"]["id"]);
        // Written again, each project's own.
        let again = status("web", "New web text.");
        assert_eq!(again["result"], "updated");
        assert_eq!(again["node"]["id"], web["node"]["id"]);
        let id = NodeId::parse(app["node"]["id"].as_str().unwrap()).unwrap();
        assert_eq!(backend.get_node(&id).unwrap().unwrap().body, "App text.");

        // For no project it is another note too, and a project is not written over by its title.
        let (_, none) = write(&backend, json!({ "title": "Status", "project": "none" }));
        assert_eq!(none["result"], "created");
        let (_, note) = write(&backend, json!({ "title": "app", "project": "web" }));
        assert_eq!(note["result"], "created");
        let (_, page) = write(&backend, json!({ "title": "app", "body": "About it." }));
        assert_eq!(page["node"]["kind"], "project");

        // One in no project is the one meant, and a project is never made out of a note.
        let (_, loose) = write(&backend, json!({ "title": "Ideas", "project": "none" }));
        let (_, filed) = write(&backend, json!({ "title": "Ideas", "project": "web" }));
        assert_eq!(filed["node"]["id"], loose["node"]["id"]);
        assert_eq!(filed["result"], "updated");
        let (_, project) = write(&backend, json!({ "title": "Ideas", "kind": "project" }));
        assert_eq!(project["result"], "created");
    }

    #[test]
    fn a_project_cannot_be_inside_itself() {
        let (_dir, backend) = backend();
        write(&backend, json!({ "title": "org", "kind": "project" }));
        write(
            &backend,
            json!({ "title": "app", "kind": "project", "project": "org" }),
        );
        for inside in ["org", "app"] {
            let out = run(
                &backend,
                "write_node",
                json!({ "title": "org", "kind": "project", "project": inside }),
            );
            assert!(out.is_error, "{}", out.text);
        }
    }

    #[test]
    fn projects_lists_the_notes_in_none() {
        let (_dir, backend) = backend();
        write(&backend, json!({ "title": "web", "kind": "project" }));
        write(&backend, json!({ "title": "Status", "project": "web" }));
        write(&backend, json!({ "title": "Loose" }));
        let out = run(&backend, "projects", json!({}));
        check_schema("projects", &out);
        assert!(out.text.contains("1 note in no project"), "{}", out.text);
        assert_eq!(out.structured.unwrap()["without_project"], 1);
        let out = run(&backend, "projects", json!({ "project": "none" }));
        check_schema("projects", &out);
        assert!(out.text.contains("Loose"), "{}", out.text);
        assert!(!out.text.contains("Status"), "{}", out.text);
    }

    #[test]
    fn projects_list_a_tree_and_the_notes_of_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut space = Space::create(dir.path().join("Test.knode"), "Test").unwrap();
        let by = Provenance::person("Tester");
        let project = |space: &mut Space, title: &str| {
            space
                .create_node(
                    knode_format::NewNode {
                        kind: knode_format::kinds::PROJECT.into(),
                        title: title.into(),
                        ..Default::default()
                    },
                    &by,
                )
                .unwrap()
                .id
        };
        let org = project(&mut space, "acme");
        let app = project(&mut space, "harbor");
        space.link(&app, &org, link_kinds::PART_OF, &by).unwrap();
        let note = space
            .create_node(knode_format::NewNode::note("Status", "Phase 0."), &by)
            .unwrap()
            .id;
        space.link(&note, &app, link_kinds::PART_OF, &by).unwrap();
        let backend = DirectBackend::from_space(space);

        let out = run(&backend, "projects", json!({}));
        check_schema("projects", &out);
        assert!(out.text.contains("- **acme**"), "{}", out.text);
        assert!(out.text.contains("\n  - **harbor**"), "{}", out.text);
        assert!(out.text.contains("1 note"), "{}", out.text);

        let out = run(&backend, "projects", json!({ "project": "HARBOR" }));
        check_schema("projects", &out);
        assert!(out.text.contains("Part of **acme**"), "{}", out.text);
        assert!(out.text.contains("**Status**"), "{}", out.text);
        let structured = out.structured.unwrap();
        assert_eq!(structured["notes"][0]["title"], "Status");
        assert_eq!(structured["project"]["parent"], org.to_string());

        let out = run(&backend, "projects", json!({ "project": "nothing" }));
        assert!(out.is_error, "{}", out.text);
    }

    #[test]
    fn search_read_link_and_recent() {
        let (_dir, backend) = backend();
        run(
            &backend,
            "write_node",
            json!({ "title": "Roadmap", "body": "Ship v0.1 this week." }),
        );
        run(
            &backend,
            "write_node",
            json!({ "title": "Plan", "body": "Follow the [[Roadmap]].", "kind": "decision" }),
        );

        let out = run(&backend, "search", json!({ "query": "ship" }));
        check_schema("search", &out);
        assert!(out.text.contains("**Roadmap**"), "{}", out.text);
        assert!(out.text.contains("**Ship**"), "{}", out.text);
        assert_eq!(
            out.structured.as_ref().unwrap()["hits"][0]["node"]["title"],
            "Roadmap"
        );

        // Opened directly, the space is searched by words, and the agent is told why.
        let structured = out.structured.unwrap();
        assert_eq!(structured["mode"], "words");
        assert!(
            structured["note"]
                .as_str()
                .unwrap()
                .contains("Knode Service is not running"),
            "{structured}"
        );
        assert_eq!(structured["hits"][0]["word_rank"], 1);
        assert!(out.text.starts_with("Note: "), "{}", out.text);
        let out = run(
            &backend,
            "search",
            json!({ "query": "ship", "mode": "words" }),
        );
        check_schema("search", &out);
        assert!(out.text.contains("(by words)"), "{}", out.text);
        assert!(out.structured.unwrap().get("note").is_none());
        let out = run(
            &backend,
            "search",
            json!({ "query": "ship", "mode": "colour" }),
        );
        assert!(out.is_error);

        let out = run(
            &backend,
            "search",
            json!({ "query": "zebra", "mode": "words" }),
        );
        assert!(out.text.starts_with("No nodes match"));
        assert!(run(&backend, "search", json!({ "query": " " })).is_error);

        let out = run(&backend, "read_node", json!({ "title": "roadmap" }));
        check_schema("read_node", &out);
        assert!(out.text.starts_with("# Roadmap\n\nShip v0.1 this week.\n"));
        assert!(
            out.text
                .contains("- backlinks:\n  - mentioned in [[Plan]] (mentions"),
            "{}",
            out.text
        );
        let roadmap = out.structured.unwrap()["node"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let out = run(&backend, "read_node", json!({ "id": roadmap }));
        assert_eq!(
            out.structured.unwrap()["node"]["body"],
            "Ship v0.1 this week."
        );
        assert!(run(&backend, "read_node", json!({})).is_error);
        assert!(run(&backend, "read_node", json!({ "title": "None" })).is_error);

        let out = run(
            &backend,
            "link_nodes",
            json!({ "from": roadmap, "to": "Plan", "kind": "part-of" }),
        );
        assert!(!out.is_error, "{}", out.text);
        check_schema("link_nodes", &out);
        assert_eq!(out.text, "Linked [[Roadmap]] part of [[Plan]] (part-of).\n");
        assert!(
            run(
                &backend,
                "link_nodes",
                json!({ "from": "Roadmap", "to": "Plan", "kind": "mentions" })
            )
            .is_error
        );
        assert!(
            run(
                &backend,
                "link_nodes",
                json!({ "from": "Roadmap", "to": "Nowhere" })
            )
            .is_error
        );

        // Re-parenting: remove the part-of link, which removing again leaves as it is.
        let out = run(
            &backend,
            "unlink_nodes",
            json!({ "from": "Roadmap", "to": "Plan", "kind": "part-of" }),
        );
        assert!(!out.is_error, "{}", out.text);
        check_schema("unlink_nodes", &out);
        assert_eq!(
            out.text,
            "Removed the part-of link from [[Roadmap]] to [[Plan]].\n"
        );
        let out = run(
            &backend,
            "unlink_nodes",
            json!({ "from": "Roadmap", "to": "Plan", "kind": "part-of" }),
        );
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(out.structured.unwrap()["removed"], false);
        assert!(
            run(
                &backend,
                "unlink_nodes",
                json!({ "from": "Plan", "to": "Roadmap", "kind": "mentions" })
            )
            .is_error
        );

        let out = run(&backend, "recent", json!({ "limit": 1 }));
        check_schema("recent", &out);
        let nodes = out.structured.unwrap()["nodes"].as_array().unwrap().len();
        assert_eq!(nodes, 1);
        assert!(out.text.starts_with("1 node changed most recently"));
    }

    #[test]
    fn history_lists_changes_and_undo_takes_back_only_your_own() {
        let (_dir, backend) = backend();
        let out = run(&backend, "history", json!({}));
        check_schema("history", &out);
        assert_eq!(out.text, "No changes yet.\n");

        let created = run(
            &backend,
            "write_node",
            json!({ "title": "Plan", "body": "One." }),
        );
        let id = created.structured.unwrap()["node"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        run(&backend, "write_node", json!({ "id": id, "body": "Two." }));
        let person = Provenance::person("Ada");
        let other = backend
            .create_node(knode_format::NewNode::note("Hers", "Mine."), &person)
            .unwrap();

        let out = run(&backend, "history", json!({ "node": "plan" }));
        check_schema("history", &out);
        assert!(
            out.text
                .starts_with("The latest 2 changes to [[Plan]], newest first:"),
            "{}",
            out.text
        );
        assert!(out.text.contains("node.update [[Plan]], "), "{}", out.text);
        assert!(out.text.contains("by test-agent (agent)"), "{}", out.text);
        let changes = out.structured.unwrap()["changes"].clone();
        let update = changes[0]["id"].as_i64().unwrap();
        assert_eq!(changes[0]["subject_title"], "Plan");

        let out = run(&backend, "history", json!({ "limit": 1 }));
        assert!(out.text.contains("[[Hers]]"), "{}", out.text);
        let hers = out.structured.unwrap()["changes"][0]["id"]
            .as_i64()
            .unwrap();

        // Someone else's change: refused, and nothing changes.
        let out = run(&backend, "undo", json!({ "change": hers }));
        assert!(out.is_error);
        assert!(
            out.text.contains("by Ada (person), not by you"),
            "{}",
            out.text
        );
        assert!(backend.get_node(&other.id).unwrap().is_some());
        assert!(run(&backend, "undo", json!({ "change": 999 })).is_error);

        // A field that does not exist is an error, not an empty note.
        let out = run(
            &backend,
            "write_node",
            json!({ "title": "Prices", "text": "We charge 12 EUR" }),
        );
        assert!(
            out.is_error && out.text.contains("unknown field `text`"),
            "{}",
            out.text
        );
        assert!(backend.find_by_title("Prices").unwrap().is_empty());

        // Its own change: undone.
        let out = run(&backend, "undo", json!({ "change": update }));
        assert!(!out.is_error, "{}", out.text);
        check_schema("undo", &out);
        assert!(
            out.text.starts_with(&format!(
                "Undid change {update} (node.update): [[Plan]] is back"
            )),
            "{}",
            out.text
        );
        let node = backend
            .get_node(&NodeId::parse(&id).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(node.body, "One.");
        let again = run(&backend, "undo", json!({ "change": update }));
        assert!(again.is_error);
        assert!(again.text.contains("already undone"), "{}", again.text);

        // A change of its own with later changes by someone else is not forced.
        let create = changes[1]["id"].as_i64().unwrap();
        backend
            .update_node(
                &node.id,
                NodeUpdate {
                    body: Some("Ada's edit.".into()),
                    ..Default::default()
                },
                &person,
            )
            .unwrap();
        let out = run(&backend, "undo", json!({ "change": create }));
        assert!(out.is_error);
        assert!(out.text.contains("knode undo"), "{}", out.text);
        assert_eq!(
            backend.get_node(&node.id).unwrap().unwrap().body,
            "Ada's edit."
        );

        // A deleted node's history is still there by id.
        let deleted = run(
            &backend,
            "write_node",
            json!({ "title": "Gone", "body": "x" }),
        );
        let gone = deleted.structured.unwrap()["node"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let gone_id = NodeId::parse(&gone).unwrap();
        let undo_create = backend.changes_of(&gone, 1).unwrap()[0].id;
        run(&backend, "undo", json!({ "change": undo_create }));
        assert!(backend.get_node(&gone_id).unwrap().is_none());
        let out = run(&backend, "history", json!({ "node": gone }));
        assert!(
            out.text.contains(&format!("to node `{gone}`")),
            "{}",
            out.text
        );
    }

    #[test]
    fn an_unavailable_space_says_what_to_do() {
        let backend = DirectBackend::unavailable("no space: run `knode init <name>`");
        let out = call(&backend, "a", "recent", Map::new()).unwrap();
        assert!(out.is_error);
        assert_eq!(out.text, "no space: run `knode init <name>`");

        let backend = DirectBackend::new("/does/not/exist.knode");
        let out = call(&backend, "a", "recent", Map::new()).unwrap();
        assert!(out.is_error);
        assert!(
            out.text.contains("cannot open the Knode space"),
            "{}",
            out.text
        );
    }

    #[test]
    fn setup_guide_fills_in_the_folder_of_the_notes() {
        let (_dir, backend) = backend();
        let out = run(
            &backend,
            "setup_guide",
            json!({"source": "/Users/ada/Notes"}),
        );
        assert!(!out.is_error, "{}", out.text);
        check_schema("setup_guide", &out);
        assert!(
            out.text.contains("Source folder: /Users/ada/Notes"),
            "{}",
            out.text
        );
        assert!(!out.text.contains("{source}"));
        // It names the space the agent is connected to, the one to set up.
        let space = backend.space_path().unwrap();
        assert!(
            out.text
                .contains(&format!("Connected space: {}", space.display())),
            "{}",
            out.text
        );
        let structured = out.structured.unwrap();
        assert_eq!(structured["source"], "/Users/ada/Notes");
        assert_eq!(structured["guide"], out.text.as_str());

        // Without a folder, the guide says to ask for it.
        let out = run(&backend, "setup_guide", json!({}));
        check_schema("setup_guide", &out);
        assert!(
            out.text.contains("Ask the person which folder"),
            "{}",
            out.text
        );
        assert_eq!(out.structured.unwrap()["source"], Value::Null);

        // The other parts have a guide of their own, the ones the tool offers and no more.
        for (topic, text) in knode_vault::onboarding::GUIDES {
            let out = run(&backend, "setup_guide", json!({ "topic": topic }));
            check_schema("setup_guide", &out);
            assert_eq!(out.text, text);
        }
        assert!(run(&backend, "setup_guide", json!({ "topic": "other" })).is_error);
        let tools = definitions();
        let tool = tools.iter().find(|t| t.name == "setup_guide").unwrap();
        let offered = tool.input_schema["properties"]["topic"]["enum"].clone();
        let mut all = vec!["start"];
        all.extend(knode_vault::onboarding::GUIDES.map(|(topic, _)| topic));
        assert_eq!(offered, json!(all));
    }

    #[test]
    fn delete_node_deletes_and_undo_brings_it_back() {
        let (_dir, backend) = backend();
        let person = Provenance::person("Ada");
        let plan = backend
            .create_node(
                knode_format::NewNode::note("Plan", "See [[Goal]]."),
                &person,
            )
            .unwrap();
        let goal = backend
            .create_node(knode_format::NewNode::note("Goal", "Ship."), &person)
            .unwrap();
        backend
            .link(&goal.id, &plan.id, "related", &person)
            .unwrap();

        let out = run(&backend, "delete_node", json!({ "node": "goal" }));
        assert!(!out.is_error, "{}", out.text);
        check_schema("delete_node", &out);
        let change = out.structured.as_ref().unwrap()["change"].as_i64().unwrap();
        assert!(
            out.text.starts_with(&format!(
                "Deleted [[Goal]] (`{}`). The delete is change {change}",
                goal.id
            )),
            "{}",
            out.text
        );
        assert!(backend.get_node(&goal.id).unwrap().is_none());
        assert!(backend.backlinks(&plan.id).unwrap().is_empty());
        let deleted = backend.change(change).unwrap().unwrap().change;
        assert_eq!(deleted.changed_by.kind, ActorKind::Agent);

        // Its own delete can be undone: the node comes back with its links.
        let out = run(&backend, "undo", json!({ "change": change }));
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(backend.get_node(&goal.id).unwrap().unwrap().body, "Ship.");
        assert_eq!(backend.links_from(&goal.id).unwrap().len(), 1);
        assert_eq!(backend.backlinks(&goal.id).unwrap().len(), 1);

        // Unknown and ambiguous titles delete nothing.
        let out = run(&backend, "delete_node", json!({ "node": "Nothing" }));
        assert!(out.is_error);
        backend
            .create_node(knode_format::NewNode::note("Goal", "Again."), &person)
            .unwrap();
        let out = run(&backend, "delete_node", json!({ "node": "Goal" }));
        assert!(out.is_error);
        assert!(out.text.contains("2 nodes have the title"), "{}", out.text);
        assert!(backend.get_node(&goal.id).unwrap().is_some());
    }
}

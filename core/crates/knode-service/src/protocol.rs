//! The wire protocol: JSON-RPC 2.0 over a Unix socket, one JSON message per line.
//!
//! See `PROTOCOL.md` in this crate for the full description.

use std::fmt;
use std::path::PathBuf;

use knode_format::{ChangeId, NodeId, NodeUpdate, Provenance, SearchMode, Space};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::search::IndexStatus;
use crate::spaces::{FolderInput, SpaceEvent};

/// The method names.
pub mod methods {
    /// Creates a space.
    pub const SPACE_CREATE: &str = "space.create";
    /// Opens a space.
    pub const SPACE_OPEN: &str = "space.open";
    /// Renames a space. People only.
    pub const SPACE_RENAME: &str = "space.rename";
    /// The settings of a space.
    pub const SETTINGS_GET: &str = "settings.get";
    /// Changes a setting of a space. People only.
    pub const SETTINGS_SET: &str = "settings.set";
    /// The folders that feed a space.
    pub const FOLDERS_LIST: &str = "folders.list";
    /// Adds or changes a folder of a space. People only.
    pub const FOLDERS_SET: &str = "folders.set";
    /// Removes a folder of a space. People only.
    pub const FOLDERS_REMOVE: &str = "folders.remove";
    /// The project folders of several spaces that overlap: the same folder in two spaces, or one
    /// inside another. People only.
    pub const FOLDERS_OVERLAPS: &str = "folders.overlaps";
    /// Creates a node.
    pub const NODE_CREATE: &str = "node.create";
    /// Reads a node.
    pub const NODE_GET: &str = "node.get";
    /// Finds the nodes with a title.
    pub const NODE_FIND_BY_TITLE: &str = "node.find_by_title";
    /// Changes a node.
    pub const NODE_UPDATE: &str = "node.update";
    /// Deletes a node.
    pub const NODE_DELETE: &str = "node.delete";
    /// Links two nodes.
    pub const LINK_CREATE: &str = "link.create";
    /// Removes a link.
    pub const LINK_DELETE: &str = "link.delete";
    /// The links from a node.
    pub const LINKS_FROM: &str = "links.from";
    /// The links to a node.
    pub const LINKS_BACK: &str = "links.back";
    /// The `[[links]]` of a node that name no node yet.
    pub const LINKS_UNRESOLVED: &str = "links.unresolved";
    /// The references in a node's text to other spaces that the caller can follow.
    pub const LINKS_REFERENCES: &str = "links.references";
    /// Search by words, by meaning or both.
    pub const SEARCH: &str = "search";
    /// How far the open spaces are indexed for search by meaning. People only.
    pub const INDEX_STATUS: &str = "index.status";
    /// Indexes the open spaces for search by meaning now. People only.
    pub const INDEX_RUN: &str = "index.run";
    /// The nodes changed most recently.
    pub const RECENT: &str = "recent";
    /// The projects of a space, with their parent and how much is in each.
    pub const PROJECTS: &str = "projects";
    /// Whether a space has been set up: an onboarding receipt, a project or a few notes of a
    /// person.
    pub const SPACE_SET_UP: &str = "space.set_up";
    /// Applies a reviewed onboarding plan into a space that is not set up yet. People only.
    pub const ONBOARDING_APPLY_INTO: &str = "onboarding.apply_into";
    /// The nodes that are part of a project, most recently changed first.
    pub const PROJECT_NOTES: &str = "project.notes";
    /// The notes that are part of nothing.
    pub const PROJECTS_UNFILED: &str = "projects.unfiled";
    /// Every version of a node.
    pub const HISTORY: &str = "history";
    /// The changes of a space, or of one subject such as a node, newest first.
    pub const CHANGES: &str = "changes";
    /// One change with the versions and links it wrote.
    pub const CHANGE: &str = "change";
    /// Undoes a change.
    pub const UNDO: &str = "undo";
    /// Puts a node back to one of its versions, or recovers a deleted node.
    pub const RESTORE: &str = "restore";
    /// The nodes in Recently Deleted. People only.
    pub const DELETED_LIST: &str = "deleted.list";
    /// Erases a node and every version of it, for good. People only.
    pub const PURGE: &str = "purge";
    /// Moves a project, the projects inside it and their nodes, with their history, to another
    /// space, or previews the move. People only.
    pub const PROJECT_MOVE: &str = "project.move";
    /// Undoes a move between two spaces, in both. People only.
    pub const PROJECT_MOVE_UNDO: &str = "project.move.undo";
    /// Writes a space to a folder of Markdown files.
    pub const VAULT_EXPORT: &str = "vault.export";
    /// Reads a folder of Markdown files, or an Obsidian vault, into a space.
    pub const VAULT_IMPORT: &str = "vault.import";
    /// The live Markdown folder of a space.
    pub const MARKDOWN_FOLDER_GET: &str = "markdown.folder.get";
    /// Turns the live Markdown folder of a space on, moves it, or turns it off. People only.
    pub const MARKDOWN_FOLDER_SET: &str = "markdown.folder.set";
    /// The notes whose file was deleted from the live Markdown folder, waiting for a person.
    pub const MARKDOWN_DELETED_LIST: &str = "markdown.deleted.list";
    /// Keeps a note whose file was deleted from the live Markdown folder: its file is written
    /// again.
    pub const MARKDOWN_DELETED_KEEP: &str = "markdown.deleted.keep";
    /// Starts `changed` notifications on this connection.
    pub const SUBSCRIBE: &str = "subscribe";
    /// Stops `changed` notifications on this connection.
    pub const UNSUBSCRIBE: &str = "unsubscribe";
    /// What the service is doing.
    pub const SERVICE_STATUS: &str = "service.status";
    /// Authenticates the connection, as the person or as an agent.
    pub const AUTH: &str = "auth";
    /// The agents of this machine. People only.
    pub const AGENTS_LIST: &str = "agents.list";
    /// Adds an agent, or gives it a new key. People only.
    pub const AGENTS_ADD: &str = "agents.add";
    /// Revokes every key of an agent. People only.
    pub const AGENTS_REVOKE: &str = "agents.revoke";
    /// Sets what an agent may do in a space. People only.
    pub const GRANTS_SET: &str = "grants.set";
    /// The spaces the agent of the connection may read, with its level in each. Agents only.
    pub const GRANTS_MINE: &str = "grants.mine";
    /// Opens a node's body for editing together: its text and the version of its document.
    pub const DOC_OPEN: &str = "doc.open";
    /// Edits a node's body with splices or a new text, based on the version the editor has.
    pub const DOC_EDIT: &str = "doc.edit";
    /// Records a new Loro peer for an editor that keeps its own copy of a document. People only.
    pub const DOC_PEER: &str = "doc.peer";
    /// Merges Loro updates made by an editor that keeps its own copy of a document. People only.
    pub const DOC_MERGE: &str = "doc.merge";
    /// The Loro updates of a node's document made since a version.
    pub const DOC_UPDATES: &str = "doc.updates";
    /// Notification: a node changed.
    pub const CHANGED: &str = "changed";
    /// Notification: a space was renamed, or its settings or folders changed.
    pub const SPACE: &str = "space";
    /// Notification: this connection fell behind and missed changes.
    pub const LAGGED: &str = "lagged";
    /// Notification: an agent read nodes. Only sent to the person, never kept.
    pub const ACTIVITY: &str = "activity";

    // Link kinds, labelled links, views, canvases and attachments (schema version 4), and
    // data exports.

    /// Every kind of link the space knows.
    pub const LINK_KINDS_LIST: &str = "link_kinds.list";
    /// Defines a kind of link, or changes its labels.
    pub const LINK_KIND_SET: &str = "link_kind.set";
    /// Removes a kind of link the space defined.
    pub const LINK_KIND_REMOVE: &str = "link_kind.remove";
    /// The links of a node, going out and coming in, with their labels.
    pub const LINKS_OF: &str = "links.of";
    /// The backlinks of a node with their labels.
    pub const LINKS_BACK_LABELED: &str = "links.back_labeled";
    /// The graph views and canvases of a space.
    pub const VIEWS_LIST: &str = "views.list";
    /// One view.
    pub const VIEW_GET: &str = "view.get";
    /// Creates, renames or filters a graph view.
    pub const VIEW_SET: &str = "view.set";
    /// Removes a graph view.
    pub const VIEW_REMOVE: &str = "view.remove";
    /// Saves the part of a view on screen.
    pub const VIEW_VIEWPORT_SET: &str = "view.viewport.set";
    /// The nodes and links a filter keeps, with the positions of a view.
    pub const GRAPH: &str = "graph";
    /// Creates a canvas.
    pub const CANVAS_CREATE: &str = "canvas.create";
    /// A canvas with its nodes, groups and links.
    pub const CANVAS_BOARD: &str = "canvas.board";
    /// The positions of the nodes of a view.
    pub const POSITIONS_LIST: &str = "positions.list";
    /// Places nodes in a view.
    pub const POSITIONS_SET: &str = "positions.set";
    /// Takes nodes out of a view.
    pub const POSITIONS_REMOVE: &str = "positions.remove";
    /// The groups of a canvas.
    pub const GROUPS_LIST: &str = "groups.list";
    /// Adds or changes a group of a canvas.
    pub const GROUP_SET: &str = "group.set";
    /// Removes a group of a canvas.
    pub const GROUP_REMOVE: &str = "group.remove";
    /// The attachments of a node.
    pub const ATTACHMENTS_LIST: &str = "attachments.list";
    /// The content of an attachment.
    pub const ATTACHMENT_READ: &str = "attachment.read";
    /// Attaches bytes to a node.
    pub const ATTACHMENT_ADD: &str = "attachment.add";
    /// Attaches a file on this machine to a node. People only.
    pub const ATTACHMENT_ADD_FILE: &str = "attachment.add_file";
    /// Removes an attachment from a node.
    pub const ATTACHMENT_REMOVE: &str = "attachment.remove";
    /// Where the file of an attachment is on this machine. People only.
    pub const ATTACHMENT_PATH: &str = "attachment.path";
    /// Imports a Claude, ChatGPT or Gemini data export. People only.
    pub const CONVERSATIONS_IMPORT: &str = "conversations.import";
    /// Imports what is at a path on this machine, or a web page at an `http(s)` URL: a data
    /// export, Markdown, a session, reading or another app's notes. People only.
    pub const IMPORT_RUN: &str = "import.run";

    // Recordings: meetings, voice memos and audio files, with their transcript and summary.

    /// What every `recordings.*` method starts with.
    pub const RECORDINGS_PREFIX: &str = "recordings.";
    /// Stores a recording, copying its audio files into the space. People only.
    pub const RECORDINGS_CREATE: &str = "recordings.create";
    /// The recordings whose transcript or summary is still to be made.
    pub const RECORDINGS_PENDING: &str = "recordings.pending";
    /// The recordings whose transcript failed, or whose summary failed or is unavailable.
    pub const RECORDINGS_FAILED: &str = "recordings.failed";
    /// A recording.
    pub const RECORDINGS_GET: &str = "recordings.get";
    /// The recording of a space whose file has a hash, if any.
    pub const RECORDINGS_FIND: &str = "recordings.find";
    /// Writes the transcript of a recording. People only.
    pub const RECORDINGS_TRANSCRIPT: &str = "recordings.transcript";
    /// Writes the summary of a recording. People only.
    pub const RECORDINGS_SUMMARY: &str = "recordings.summary";
    /// Marks the transcript or the summary of a recording as failed or unavailable. People only.
    pub const RECORDINGS_FAIL: &str = "recordings.fail";
    /// Puts the transcript or the summary of a recording back to pending. People only.
    pub const RECORDINGS_RETRY: &str = "recordings.retry";

    // Calendar: events the Knode app reads through EventKit, people only.

    /// What every `calendar.*` method starts with.
    pub const CALENDAR_PREFIX: &str = "calendar.";
    /// The days and calendars a space wants from the calendar source now.
    pub const CALENDAR_PLAN: &str = "calendar.plan";
    /// The calendars this machine has, reported by the app.
    pub const CALENDAR_CALENDARS: &str = "calendar.calendars";
    /// Writes the events the app read into a space.
    pub const CALENDAR_SYNC: &str = "calendar.sync";
    /// Marks the events the app found gone from their calendar removed.
    pub const CALENDAR_REMOVE: &str = "calendar.remove";
    /// Says why the app could not read the calendars, such as a missing permission.
    pub const CALENDAR_FAIL: &str = "calendar.fail";
    /// The event happening at a time, that a meeting recorded then belongs to.
    pub const CALENDAR_CURRENT: &str = "calendar.current";
    /// Links a recording to the event it was made at.
    pub const CALENDAR_LINK: &str = "calendar.link";
    /// The calendar options of a space: days back and ahead, attendees' addresses.
    pub const CALENDAR_OPTIONS: &str = "calendar.options";
    /// Changes the calendar options of a space.
    pub const CALENDAR_CONFIGURE: &str = "calendar.configure";

    // Photos: photos added to a space, with what the device reads in them.

    /// What every `photos.*` method starts with.
    pub const PHOTOS_PREFIX: &str = "photos.";
    /// Adds a photo, copying its file into the space. People only.
    pub const PHOTOS_CREATE: &str = "photos.create";
    /// The photos still to read.
    pub const PHOTOS_PENDING: &str = "photos.pending";
    /// The photos whose reading failed.
    pub const PHOTOS_FAILED: &str = "photos.failed";
    /// A photo.
    pub const PHOTOS_GET: &str = "photos.get";
    /// Writes what the device read in a photo. People only.
    pub const PHOTOS_READING: &str = "photos.reading";
    /// Marks the reading of a photo as failed. People only.
    pub const PHOTOS_FAIL: &str = "photos.fail";
    /// Puts the reading of a photo back to pending. People only.
    pub const PHOTOS_RETRY: &str = "photos.retry";

    // Photos library: the albums the Knode app reads through PhotoKit, people only.

    /// What every `photos_library.*` method starts with.
    pub const PHOTOS_LIBRARY_PREFIX: &str = "photos_library.";
    /// What a space wants from the Photos library now: the albums picked, the history, iCloud.
    pub const PHOTOS_LIBRARY_PLAN: &str = "photos_library.plan";
    /// The albums this machine has, reported by the app.
    pub const PHOTOS_LIBRARY_ALBUMS: &str = "photos_library.albums";
    /// Which assets of a list a space holds already.
    pub const PHOTOS_LIBRARY_KNOWN: &str = "photos_library.known";
    /// Adds one asset the app exported.
    pub const PHOTOS_LIBRARY_ADD: &str = "photos_library.add";
    /// Ends a run: marks the assets that left the albums and records the run.
    pub const PHOTOS_LIBRARY_SYNC: &str = "photos_library.sync";
    /// Says why the app could not read the library, such as a missing permission.
    pub const PHOTOS_LIBRARY_FAIL: &str = "photos_library.fail";
    /// The Photos library options of a space.
    pub const PHOTOS_LIBRARY_OPTIONS: &str = "photos_library.options";
    /// Changes the Photos library options of a space.
    pub const PHOTOS_LIBRARY_CONFIGURE: &str = "photos_library.configure";

    /// What every `remote.*` method starts with: remote access, people only, answered by
    /// [`RemoteAccess`](crate::RemoteAccess).
    pub const REMOTE_PREFIX: &str = "remote.";

    // Storage: how much room a space takes and its limits, people only.

    /// What every `storage.*` method starts with.
    pub const STORAGE_PREFIX: &str = "storage.";
    /// How much room a space takes, by kind and by source, and its largest files.
    pub const STORAGE_SUMMARY: &str = "storage.summary";
    /// What a space would take after adding some bytes, and whether to ask first.
    pub const STORAGE_CHECK: &str = "storage.check";
    /// How much a space takes on the server it syncs through, and the limit there.
    pub const STORAGE_CLOUD: &str = "storage.cloud";
    /// Changes the limits of a space.
    pub const STORAGE_CONFIGURE: &str = "storage.configure";
    /// The photos, videos and audio of a space, or those a source added, and what can be done.
    pub const STORAGE_FILES: &str = "storage.files";
    /// Keeps a smaller copy of a media file, or only its text.
    pub const STORAGE_KEEP: &str = "storage.keep";
    /// Puts back a file that was not kept, while it is still in the space.
    pub const STORAGE_RESTORE: &str = "storage.restore";
    /// The files that can still be put back.
    pub const STORAGE_DISCARDED: &str = "storage.discarded";
    /// Frees at once every file that was discarded or removed.
    pub const STORAGE_FREE: &str = "storage.free";

    // Sync between a person's devices, people only.

    /// What every `sync.*` method starts with.
    pub const SYNC_PREFIX: &str = "sync.";
    /// How sync is set up on this device, and how each space is doing.
    pub const SYNC_STATUS: &str = "sync.status";
    /// Adds a carrier with a new account. The first one gives the recovery phrase.
    pub const SYNC_SET_UP: &str = "sync.set_up";
    /// Adds a carrier that knows the account of the recovery phrase.
    pub const SYNC_JOIN: &str = "sync.join";
    /// The recovery phrase.
    pub const SYNC_PHRASE: &str = "sync.phrase";
    /// The spaces of the person that the carrier has.
    pub const SYNC_SPACES: &str = "sync.spaces";
    /// Starts syncing a space of this device.
    pub const SYNC_ADD: &str = "sync.add";
    /// Makes a package for a space the carrier has, and starts syncing it.
    pub const SYNC_BRING: &str = "sync.bring";
    /// Stops syncing a space on this device.
    pub const SYNC_REMOVE: &str = "sync.remove";
    /// Tries every space now.
    pub const SYNC_NOW: &str = "sync.now";
    /// Brings the file of an attachment that is not on this device yet.
    pub const SYNC_FETCH: &str = "sync.fetch";
    /// Notes that the person was told of the copies in Recently Deleted of notes erased elsewhere.
    pub const SYNC_KEPT_SEEN: &str = "sync.kept_seen";
    /// Stops one carrier on this device. Its spaces stay.
    pub const SYNC_REMOVE_CARRIER: &str = "sync.remove_carrier";
    /// Deletes a space from its server, for everyone. Its copies stay.
    pub const SYNC_DELETE_SPACE: &str = "sync.delete_space";
    /// Deletes the account of the person from a server, and stops that carrier.
    pub const SYNC_DELETE_ACCOUNT: &str = "sync.delete_account";
    /// Stops sync on this device, with every carrier, and forgets its secret.
    pub const SYNC_STOP: &str = "sync.stop";
    /// The devices of the person on the server.
    pub const SYNC_DEVICES: &str = "sync.devices";
    /// Signs another device of the person out of the server.
    pub const SYNC_SIGN_OUT: &str = "sync.sign_out";
    /// The name the others see, after changing it if there is a new one.
    pub const SYNC_NAME: &str = "sync.name";

    // The devices of the person, people only.

    /// What every `devices.*` method starts with.
    pub const DEVICES_PREFIX: &str = "devices.";
    /// What this computer would do to be where the devices meet ([`DevicesHost`](crate::DevicesHost)).
    pub const DEVICES_HOST: &str = "devices.host";
    /// Has a server for the devices, running one here when there is none.
    pub const DEVICES_HOST_START: &str = "devices.host_start";
    /// Stops the server of this computer.
    pub const DEVICES_HOST_STOP: &str = "devices.host_stop";
    /// Stops the server of this computer and deletes all it holds.
    pub const DEVICES_HOST_CLEAR: &str = "devices.host_clear";
    /// Makes a QR to connect a device ([`Connecting`](crate::Connecting)).
    pub const DEVICES_CONNECT: &str = "devices.connect";
    /// How connecting a device goes.
    pub const DEVICES_CONNECTING: &str = "devices.connecting";
    /// Lets the device that asks in.
    pub const DEVICES_APPROVE: &str = "devices.approve";
    /// Says no, or closes the QR.
    pub const DEVICES_REFUSE: &str = "devices.refuse";
    /// Asks to come in with the QR of another device.
    pub const DEVICES_JOIN: &str = "devices.join";
    /// Says yes on the device that joins, once it is known whose notes come.
    pub const DEVICES_ACCEPT: &str = "devices.accept";
    /// The devices of the person, on all their servers.
    pub const DEVICES_LIST: &str = "devices.list";
    /// Signs a device out everywhere.
    pub const DEVICES_REMOVE: &str = "devices.remove";
    /// Gives a device another name.
    pub const DEVICES_RENAME: &str = "devices.rename";

    // The people of a space that syncs through a server, people only.

    /// What every `team.*` method starts with.
    pub const TEAM_PREFIX: &str = "team.";
    /// Who is in a space, and who waits to be let in.
    pub const TEAM_PEOPLE: &str = "team.people";
    /// Makes an invitation for one person, and gives its link.
    pub const TEAM_INVITE: &str = "team.invite";
    /// The invitations nobody has used yet.
    pub const TEAM_INVITES: &str = "team.invites";
    /// Ends an invitation.
    pub const TEAM_CANCEL_INVITE: &str = "team.cancel_invite";
    /// What the link of an invitation is for.
    pub const TEAM_LOOK: &str = "team.look";
    /// Accepts an invitation, adding its server first when it is not a carrier.
    pub const TEAM_ACCEPT: &str = "team.accept";
    /// Lets in someone who waits.
    pub const TEAM_LET_IN: &str = "team.let_in";
    /// Says no to someone who waits.
    pub const TEAM_REFUSE: &str = "team.refuse";
    /// Changes what someone may do.
    pub const TEAM_SET_ROLE: &str = "team.set_role";
    /// Takes someone out, and locks what comes next with a new key.
    pub const TEAM_REMOVE: &str = "team.remove";
    /// Locks what comes next in a space with a new key, for when the one in use is missing.
    pub const TEAM_CHANGE_KEY: &str = "team.change_key";
    /// Leaves a space and stops syncing it here. Its content stays.
    pub const TEAM_LEAVE: &str = "team.leave";
    /// Makes someone else the owner; who asks stays as an admin.
    pub const TEAM_PASS_OWNERSHIP: &str = "team.pass_ownership";
    /// Who made some changes, by the signature that brought them.
    pub const TEAM_AUTHORS: &str = "team.authors";

    // Read-only links to a note or a space, people only.

    /// What every `share.*` method starts with.
    pub const SHARE_PREFIX: &str = "share.";
    /// Makes a link that shows one note as it is now.
    pub const SHARE_CREATE: &str = "share.create";
    /// What the link of a space would show.
    pub const SHARE_PREVIEW: &str = "share.preview";
    /// Makes a link that shows the notes of a space, or of a project, as they are now.
    pub const SHARE_CREATE_SPACE: &str = "share.create_space";
    /// The links made here that show a note.
    pub const SHARE_SHOWING: &str = "share.showing";
    /// The links that work.
    pub const SHARE_LIST: &str = "share.list";
    /// Ends a link.
    pub const SHARE_REVOKE: &str = "share.revoke";

    // Sources: importers and connectors, people only.

    /// What every `sources.*` method starts with.
    pub const SOURCES_PREFIX: &str = "sources.";
    /// Every source of a space, importers and connectors, with its status.
    pub const SOURCES_LIST: &str = "sources.list";
    /// The connectors connected to one space, or to every space the service knows.
    pub const SOURCES_STATUS: &str = "sources.status";
    /// Connects a connector to a space, with the history chosen.
    pub const SOURCES_CONNECT: &str = "sources.connect";
    /// Pauses a connector in a space.
    pub const SOURCES_PAUSE: &str = "sources.pause";
    /// Resumes a paused connector.
    pub const SOURCES_RESUME: &str = "sources.resume";
    /// Excludes a chat, channel or folder of a connector.
    pub const SOURCES_EXCLUDE: &str = "sources.exclude";
    /// Includes again a chat, channel or folder excluded before.
    pub const SOURCES_INCLUDE: &str = "sources.include";
    /// Sets the largest photo or file a connector downloads.
    pub const SOURCES_MEDIA: &str = "sources.media";
    /// The chats, channels or folders of a connector, the excluded ones marked.
    pub const SOURCES_CONTAINERS: &str = "sources.containers";
    /// Runs a connector now.
    pub const SOURCES_RUN: &str = "sources.run";
    /// Disconnects a connector from a space; what it brought in stays.
    pub const SOURCES_DISCONNECT: &str = "sources.disconnect";
    /// Whether a connector is signed in to the account it reads, on this machine.
    pub const SOURCES_ACCOUNT: &str = "sources.account";
    /// Takes one step of signing a connector in: the account, the code, the password.
    pub const SOURCES_SIGN_IN: &str = "sources.sign_in";
    /// Signs a connector out and forgets its session.
    pub const SOURCES_SIGN_OUT: &str = "sources.sign_out";
    /// Replaces the names from Contacts that connectors show people with.
    pub const SOURCES_CONTACT_NAMES: &str = "sources.contact_names";
}

/// The JSON-RPC error codes the service answers with.
pub mod codes {
    /// The line is not valid JSON.
    pub const PARSE_ERROR: i64 = -32700;
    /// The message is not a valid JSON-RPC 2.0 request.
    pub const INVALID_REQUEST: i64 = -32600;
    /// No method has this name.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// The params are missing, of the wrong type or out of range.
    pub const INVALID_PARAMS: i64 = -32602;
    /// Something went wrong inside the service.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// No node has this id.
    pub const NOT_FOUND: i64 = -32001;
    /// The path is not a `.knode` package.
    pub const NOT_A_SPACE: i64 = -32002;
    /// A space already exists at this path.
    pub const ALREADY_EXISTS: i64 = -32003;
    /// A value breaks a rule of the format, such as an empty title.
    pub const INVALID: i64 = -32004;
    /// The space was written by a newer version of Knode, or its files do not agree.
    pub const UNSUPPORTED: i64 = -32005;
    /// The files of the space could not be read or written.
    pub const STORAGE: i64 = -32006;
    /// The connection has not authenticated, or its key is unknown or revoked.
    pub const UNAUTHENTICATED: i64 = -32010;
    /// The connection may not make this call: an agent writing where it may only read, or
    /// doing what only a person can.
    pub const FORBIDDEN: i64 = -32011;
    /// The change cannot be undone: its kind of change is not undone, or the versions it
    /// needs were purged.
    pub const CANNOT_UNDO: i64 = -32020;
    /// The change was already undone.
    pub const ALREADY_UNDONE: i64 = -32021;
    /// Undoing the change would overwrite later changes; `data.later` lists them.
    pub const UNDO_CONFLICT: i64 = -32022;
    /// A folder of Markdown files could not be read or written.
    pub const FOLDER: i64 = -32024;
    /// macOS keeps Knode from reading another app's files: the message says how to give Knode
    /// Full Disk Access.
    pub const NO_ACCESS: i64 = -32025;
    /// An edit was based on a version of a document that the service does not have: open the
    /// document again with `doc.open`.
    pub const UNKNOWN_VERSION: i64 = -32030;
    /// Loro updates depend on edits the document does not have yet: send them from an earlier
    /// version.
    pub const MISSING_HISTORY: i64 = -32031;
    /// Sync is not set up, or the folder or the server that carries it said no; `data.kind`
    /// says which.
    pub const SYNC: i64 = -32040;
}

/// An error answered by the service: a JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// The error code, one of [`codes`].
    pub code: i64,
    /// What went wrong, for people.
    pub message: String,
    /// More detail: `{"kind": "..."}` with a stable name for the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// An error with a code and a message.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub(crate) fn with_kind(mut self, kind: &str) -> Self {
        self.data = Some(serde_json::json!({ "kind": kind }));
        self
    }

    /// The stable name of the error from `data.kind`, such as `not_found`.
    pub fn kind(&self) -> Option<&str> {
        self.data.as_ref()?.get("kind")?.as_str()
    }

    pub(crate) fn invalid_params(message: impl Into<String>) -> Self {
        RpcError::new(codes::INVALID_PARAMS, message).with_kind("invalid_params")
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RpcError {}

impl From<knode_vault::Error> for RpcError {
    fn from(e: knode_vault::Error) -> Self {
        match e {
            knode_vault::Error::Space(e) => e.into(),
            other => RpcError::new(codes::FOLDER, other.to_string()).with_kind("folder"),
        }
    }
}

impl From<crate::import::ImportError> for RpcError {
    fn from(e: crate::import::ImportError) -> Self {
        use crate::import::ImportError as E;
        let message = e.to_string();
        let (code, kind) = match e {
            E::Space(e) => return e.into(),
            E::NotFound(_) | E::Unknown(_) => (codes::INVALID, "invalid"),
            E::NoAccess(_) => (codes::NO_ACCESS, "no_access"),
            _ => (codes::FOLDER, "folder"),
        };
        RpcError::new(code, message).with_kind(kind)
    }
}

impl From<knode_sync::Error> for RpcError {
    fn from(e: knode_sync::Error) -> Self {
        use knode_sync::Error as E;
        let message = e.to_string();
        let (code, kind) = match e {
            E::Format(e) => return e.into(),
            E::NotFound(_) => (codes::NOT_FOUND, "not_found"),
            E::Invalid(_) | E::UnknownPeer(_) => (codes::INVALID, "invalid"),
            E::UnknownVersion(_) => (codes::UNKNOWN_VERSION, "unknown_version"),
            E::MissingHistory => (codes::MISSING_HISTORY, "missing_history"),
            E::Io(_) => (codes::STORAGE, "storage"),
            E::Loro(_) => (codes::INTERNAL_ERROR, "internal"),
        };
        RpcError::new(code, message).with_kind(kind)
    }
}

impl From<knode_format::Error> for RpcError {
    fn from(e: knode_format::Error) -> Self {
        use knode_format::Error as E;
        let message = e.to_string();
        let (code, kind) = match e {
            E::NotFound(_) | E::ChangeNotFound(_) => (codes::NOT_FOUND, "not_found"),
            E::CannotUndo { .. } => (codes::CANNOT_UNDO, "cannot_undo"),
            E::AlreadyUndone { undone_by, .. } => {
                let mut error = RpcError::new(codes::ALREADY_UNDONE, message);
                error.data = Some(serde_json::json!({
                    "kind": "already_undone",
                    "undone_by": undone_by,
                }));
                return error;
            }
            E::UndoConflict { later, .. } => {
                let mut error = RpcError::new(codes::UNDO_CONFLICT, message);
                error.data = Some(serde_json::json!({ "kind": "undo_conflict", "later": later }));
                return error;
            }
            E::NotASpace(_) => (codes::NOT_A_SPACE, "not_a_space"),
            E::AlreadyExists(_) => (codes::ALREADY_EXISTS, "already_exists"),
            E::Invalid(_) | E::LinkKindInUse { .. } => (codes::INVALID, "invalid"),
            E::UnsupportedFormat { .. } | E::NewerSchema { .. } | E::MismatchedSpace { .. } => {
                (codes::UNSUPPORTED, "unsupported")
            }
            E::Io(_) | E::Sqlite(_) | E::Manifest(_) => (codes::STORAGE, "storage"),
            E::PersonOnly(_) => (codes::FORBIDDEN, "forbidden"),
            E::ReadOnly => (codes::FORBIDDEN, "read_only_space"),
            _ => (codes::INTERNAL_ERROR, "internal"),
        };
        RpcError::new(code, message).with_kind(kind)
    }
}

/// What happened to a node, in a [`Change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    /// The node was created.
    Create,
    /// The node was changed, directly or because a node it links to was renamed.
    Update,
    /// The node was deleted.
    Delete,
    /// A link from the node was made.
    Link,
    /// A link from the node was removed.
    Unlink,
}

/// The params of an `activity` notification: an agent just read these nodes of a space, so the
/// person can watch what it looks at. Sent to the person's connections only and never kept; the
/// access log keeps the calls themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// The space, as the service opened it (an absolute, canonical path).
    pub space: PathBuf,
    /// The name of the agent, as its key says.
    pub agent: String,
    /// What it called, such as `node.get` or `search`.
    pub method: String,
    /// The nodes it read or found, at most [`MAX_ACTIVITY_NODES`].
    pub nodes: Vec<NodeId>,
}

/// The most nodes an `activity` notification names.
pub const MAX_ACTIVITY_NODES: usize = 25;

/// The params of a `changed` notification: one node changed in one space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The space, as the service opened it (an absolute, canonical path).
    pub space: PathBuf,
    /// The node that changed.
    pub node_id: NodeId,
    /// What happened to it.
    pub op: ChangeKind,
    /// For a body written through its Loro document (section 21 of the specification): the
    /// version of the document the body holds now. An open editor whose version differs catches
    /// up with `doc.edit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Who made the change, for a body written through its Loro document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Provenance>,
    /// The Loro updates of the write, in base64, for an editor that keeps its own copy of the
    /// document and imports them. Only sent to connections that subscribed with `updates`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<String>,
}

impl Change {
    /// A change with no document version: every write that does not go through Loro.
    pub fn new(space: PathBuf, node_id: NodeId, op: ChangeKind) -> Self {
        Change {
            space,
            node_id,
            op,
            version: None,
            by: None,
            update: None,
        }
    }
}

/// A node's body as `doc.open` returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocText {
    /// The body, equal to the node's `body`.
    pub text: String,
    /// The version of the body's document: pass it back with the next edit.
    pub version: String,
}

/// One splice of a body in `doc.edit`: at `at`, delete `delete` characters and insert `insert`.
/// Positions and lengths count Unicode scalar values, not bytes or UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSplice {
    /// Where, in characters from the start.
    pub at: usize,
    /// How many characters to delete there.
    #[serde(default)]
    pub delete: usize,
    /// What to insert there.
    #[serde(default)]
    pub insert: String,
}

/// What `doc.edit` did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocEdited {
    /// The version of the document the body holds now.
    pub version: String,
    /// The version holding what the editor had and its edit, without what others wrote since its
    /// base: the text the editor has now. Base the next edit on it.
    pub seen: String,
    /// The body now, when others wrote since the editor's base (`version` differs from `seen`):
    /// the editor shows it once it has no edit waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A notification received by a subscribed [`Client`](crate::Client).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A node changed.
    Changed(Change),
    /// A space was renamed, or its settings or folders changed.
    Space(SpaceEvent),
    /// An agent read nodes: only the person's connections hear it.
    Activity(Activity),
    /// The connection fell behind and missed this many changes; reload what is shown.
    Lagged {
        /// How many changes were missed.
        missed: u64,
    },
}

/// A space as the service has it open: the result of `space.create` and `space.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceInfo {
    /// The package folder, absolute and canonical. Use it as `space` in later calls.
    pub path: PathBuf,
    /// The id of the space from `manifest.json`.
    pub id: String,
    /// The name of the space.
    pub name: String,
    /// The format version.
    pub format: u64,
    /// When the space was created, in RFC 3339.
    pub created_at: String,
    /// How many nodes it holds.
    pub nodes: u64,
    /// Whether it is a new space nobody has set up yet, which takes no captured conversations
    /// until it is, although its `capture.enabled` is not off.
    #[serde(default)]
    pub waits_for_setup: bool,
    /// Whether other people have the space and capture is off on this device until its person
    /// turns it on (`settings.set`, `capture.enabled` `on`).
    #[serde(default)]
    pub capture_asks: bool,
}

impl SpaceInfo {
    pub(crate) fn of(space: &Space) -> knode_format::Result<Self> {
        let manifest = space.manifest();
        Ok(SpaceInfo {
            path: space.path().to_path_buf(),
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            format: manifest.format,
            created_at: manifest.created_at.clone(),
            nodes: space.node_count()?,
            waits_for_setup: crate::spaces::capture_waits_for_setup(space)?,
            capture_asks: crate::spaces::capture_enabled(space)?
                && space.capture_among_others()? == Some(false),
        })
    }
}

/// An authenticated connection and the last space it successfully used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectedClient {
    /// The connection's id, unique until the service restarts.
    pub id: u64,
    /// The identity established by authentication, never supplied as request metadata.
    pub identity: crate::Identity,
    /// The last space successfully used on this connection, if any.
    pub space: Option<PathBuf>,
}

/// What the service is doing: the result of `service.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// The version of Knode Service.
    pub version: String,
    /// The process id of the service.
    pub pid: u32,
    /// The spaces the service has open.
    pub spaces: Vec<PathBuf>,
    /// How many clients are connected, this one included.
    pub clients: u64,
    /// Authenticated connections and their last-used spaces. Only returned to the person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<ConnectedClient>,
    /// The default space while capture runs, where conversations of no folder go, or `None`.
    #[serde(default)]
    pub capture: Option<PathBuf>,
    /// Whether that space takes nothing yet, because it is new and nobody has set it up.
    #[serde(default)]
    pub capture_waits: bool,
    /// Search by meaning: the model and how far each open space is indexed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<IndexStatus>,
}

// Params of each method, shared by the client and the server.

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SpaceParams {
    pub space: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SpaceRenameParams {
    pub space: PathBuf,
    pub name: String,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SettingsSetParams {
    pub space: PathBuf,
    pub key: String,
    pub value: Option<String>,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct FolderSetParams {
    pub space: PathBuf,
    #[serde(flatten)]
    pub folder: FolderInput,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct FolderOverlapsParams {
    pub spaces: Vec<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct FolderRemoveParams {
    pub space: PathBuf,
    pub id: String,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SpaceCreateParams {
    pub space: PathBuf,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NodeCreateParams {
    pub space: PathBuf,
    #[serde(default)]
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<NodeId>,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NodeParams {
    pub space: PathBuf,
    pub id: NodeId,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct TitleParams {
    pub space: PathBuf,
    pub title: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NodeUpdateParams {
    pub space: PathBuf,
    pub id: NodeId,
    #[serde(flatten)]
    pub update: NodeUpdate,
    /// The version of the body's document the caller read: a new body is merged with what
    /// others wrote since, instead of replacing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Without a `version`: the body the new one was written over. What others wrote since is
    /// kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NodeDeleteParams {
    pub space: PathBuf,
    pub id: NodeId,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PurgeParams {
    pub space: PathBuf,
    pub id: NodeId,
    /// Erase it only if it is still in Recently Deleted with this version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LinkCreateParams {
    pub space: PathBuf,
    pub from: NodeId,
    pub to: NodeId,
    #[serde(default = "default_link_kind")]
    pub kind: String,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LinkDeleteParams {
    pub space: PathBuf,
    pub from: NodeId,
    pub to: NodeId,
    #[serde(default = "default_link_kind")]
    pub kind: String,
    /// Left out by clients older than v0.2: the change is then recorded as Knode's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Provenance>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ChangesParams {
    pub space: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ChangeId>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ChangeParams {
    pub space: PathBuf,
    pub id: ChangeId,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct UndoParams {
    pub space: PathBuf,
    pub change: ChangeId,
    #[serde(default)]
    pub force: bool,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ProjectMoveParams {
    /// The space the project is in.
    pub space: PathBuf,
    /// The space it moves to.
    pub to: PathBuf,
    pub project: NodeId,
    /// Only work out what the move would do.
    #[serde(default)]
    pub dry_run: bool,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ProjectMoveUndoParams {
    /// A space of the move: the one the project left or the one it went to.
    pub space: PathBuf,
    /// The `project.move` change in `space`.
    pub change: ChangeId,
    /// The other space of the move.
    pub other: PathBuf,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RestoreParams {
    pub space: PathBuf,
    pub id: NodeId,
    pub version: i64,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct VaultExportParams {
    pub space: PathBuf,
    pub dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct OnboardingApplyIntoParams {
    pub space: PathBuf,
    pub plan: knode_vault::onboarding::Plan,
    pub by: Provenance,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct VaultImportParams {
    pub space: PathBuf,
    pub dir: PathBuf,
    pub by: Provenance,
}

/// A note whose file was deleted from the live Markdown folder: an item of the result of
/// `markdown.deleted.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedNote {
    /// The note.
    pub id: NodeId,
    /// Its title.
    pub title: String,
    /// The path the file had in the folder.
    pub path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MarkdownFolderSetParams {
    pub space: PathBuf,
    pub folder: Option<PathBuf>,
    pub by: Provenance,
}

/// The live Markdown folder of a space: the result of `markdown.folder.get` and
/// `markdown.folder.set`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MarkdownFolder {
    /// The folder as the space records it (`~/...` or absolute), or `None` when it is off.
    pub folder: Option<String>,
    /// The folder on this machine, or `None` when it is off.
    pub path: Option<PathBuf>,
    /// A warning for a folder inside iCloud Drive, Dropbox, OneDrive or Google Drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SearchParams {
    pub space: PathBuf,
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SearchMode>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RecentParams {
    pub space: PathBuf,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ProjectsParams {
    pub space: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct DeletedListParams {
    pub space: PathBuf,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ProjectNotesParams {
    pub space: PathBuf,
    pub id: NodeId,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct SubscribeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<PathBuf>,
    /// Whether `changed` notifications carry the Loro updates of body writes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub updates: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct LaggedParams {
    pub missed: u64,
}

fn default_link_kind() -> String {
    knode_format::link_kinds::RELATED.to_string()
}

/// The `limit` of `search` and `recent` when none is given.
pub const DEFAULT_LIMIT: usize = 20;
/// The largest `limit` the service accepts.
pub const MAX_LIMIT: usize = 1000;
/// The longest line, in bytes, the service reads. Longer lines close the connection.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

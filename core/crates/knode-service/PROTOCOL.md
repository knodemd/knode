# Knode Service protocol

Knode Service is the one process that opens `.knode` spaces. The Knode app, the `knode` CLI, the
MCP server and capture all talk to it, so a person and several agents can write to the same space
at the same time and everyone sees each change as it happens.

This document describes the protocol version that ships with Knode v0.2. Rust programs can use
`knode_service::Client` instead of speaking it by hand.

## Transport

- **Socket:** a Unix domain socket at `$KNODE_HOME/service.sock`, readable and writable only by its
  owner (mode `0600`).
- **Knode home:** the `KNODE_HOME` environment variable; else `~/Library/Application Support/Knode`
  on macOS; else `$XDG_DATA_HOME/knode` (by default `~/.local/share/knode`).
- **Framing:** [JSON-RPC 2.0](https://www.jsonrpc.org/specification), one JSON message per line,
  UTF-8, each line ended by `\n`. Blank lines are ignored. A line may be at most 16 MiB; a longer
  one closes the connection.
- **Order:** the requests of one connection run one after another, in the order they arrive, and
  their answers come back in the same order. Open more connections to run requests side by side.
- **Batches** (JSON arrays) are not supported: send one request per line.
- **Notifications from the client** (requests without an `id`) run, but get no answer.

## Authentication

Every connection authenticates first, with `auth`, and only once. Until it does, every other
method fails with `unauthenticated`. A connection acts either for the person who owns the Knode
home or for one agent:

- **The person** (the Knode app, the `knode` CLI) sends the owner token: the text of
  `$KNODE_HOME/owner.token`, a file of mode `0600` that the service makes the first time it
  starts. The person is not limited by grants.
- **An agent** (such as `knode mcp`, run by Claude Code) sends its key, `knk_` and 64 lower case
  hexadecimal digits. `knode connect <agent>` makes the key and keeps it in the machine's
  credential store; the service only knows its fingerprint. An unknown or revoked key is
  refused.

```json
→ {"jsonrpc":"2.0","id":1,"method":"auth","params":{"owner":"5f0c…"}}
← {"jsonrpc":"2.0","id":1,"result":{"as":"person"}}
→ {"jsonrpc":"2.0","id":1,"method":"auth","params":{"key":"knk_…"}}
← {"jsonrpc":"2.0","id":1,"result":{"as":"agent","id":"01K83N6V4W5D2XQJ0Y7RZ9T1AB","name":"claude-code","kind":"claude-code"}}
```

For an agent, every call is checked, not just the connection, so revoking a key or lowering a
grant takes effect on the next call:

- Its key must still be valid on this machine, and listed for the agent and not revoked in the
  space the call names. Otherwise its level in that space is `none`.
- Its level in the space is `none`, `read` or `write` (section 16 of the
  [.knode specification](https://github.com/knodemd/format)).
- With `none` the space is **invisible**: a call that names it fails exactly as for a space that
  does not exist (`not_a_space`, with the same message), it is left out of `service.status`, and
  its changes are not sent to the agent.
- `grants.mine` lists the spaces it may read, with its level in each, so it can search them all
  without knowing their paths beforehand.
- With `read`, `space.open`, `space.set_up`, `settings.get`, `folders.list`, `node.get`, `node.find_by_title`, `links.from`, `links.back`,
  `links.unresolved`, `links.references`, `search`, `recent`, `projects.unfiled`, `history`, `changes`, `change`, `vault.export`,
  `markdown.folder.get`, `doc.open` and `subscribe` are allowed; writes fail with
  `forbidden`.
- With `write`, `node.create`, `node.update`, `node.delete`, `link.create`, `link.delete`,
  `undo`, `restore`, `vault.import` and `doc.edit` are allowed too. An agent may only `undo` a change made by
  the agent its key belongs to, and never with `force`; any other undo fails with `forbidden`.
- The methods for link kinds, views, canvases and attachments follow the same levels: with
  `read`, `link_kinds.list`, `links.of`, `links.back_labeled`, `views.list`, `view.get`, `graph`,
  `canvas.board`, `positions.list`, `groups.list`, `attachments.list` and `attachment.read`; with
  `write`, `link_kind.set`, `link_kind.remove`, `view.set`, `view.remove`, `view.viewport.set`,
  `canvas.create`, `positions.set`, `positions.remove`, `group.set`, `group.remove`,
  `attachment.add` and `attachment.remove`. `attachment.add_file`, `attachment.path`,
  `conversations.import` and `import.run` name files on this machine (or fetch a web page) and
  are for people only.
- With `read`, `recordings.get`, `recordings.pending` and `recordings.failed` are allowed; the
  other `recordings.*`
  methods store files of this machine and what the app made on the device, and are for people
  only. The same goes for `photos.*`: `photos.get`, `photos.pending` and `photos.failed` with
  `read`, the others for people only.
- Creating and renaming spaces, changing settings and folders, managing agents, keys and grants,
  `deleted.list`, `purge`, `markdown.folder.set`, `doc.peer`, `doc.merge` and every other method are for people
  only and fail with `forbidden`. (The authorship of merged Loro updates comes from their peers,
  not from the key, so agents edit with `doc.edit` and `node.update` instead.)
- An agent's changes are recorded with `kind` `agent` and, as `actor`, the name of the agent its
  key belongs to, whatever `by` says. `session` and `source` are kept.

Each call an agent makes is written to the access log of the machine, `$KNODE_HOME/access.log`:
one JSON line with the time (`at`, ms), the agent's id, the space's id, the method and the
outcome (`allowed`, `denied` or `invisible`). It never holds keys, node content or search
queries.

## One writer

Only Knode Service opens a space. Inside it, each open space is used by one request at a time:
writes to a space never interleave, and every write is one SQLite transaction. Reads see every
write that answered before them.

Only one service runs per Knode home. The running service holds an exclusive lock on
`$KNODE_HOME/service.lock`, which also holds its process id. A second service fails to start
with "Knode Service is already running". The lock is released when the process ends, however it
ends, and a socket file left by a service that crashed is removed by the next one.

The service stops cleanly on `SIGTERM` or `SIGINT`: it stops accepting connections, removes the
socket, lets writes in progress finish, closes the spaces and releases the lock.

## Requests

Every method that works on a space takes `space`: the **absolute** path of the `.knode` package.
The service opens a space the first time it is named and keeps it open. Paths are compared after
resolving symbolic links; the path the service uses is returned by `space.open` and appears in
`changed` notifications.

Every write takes `by`, the provenance of the change:

```json
{ "kind": "person", "actor": "Ada" }
{ "kind": "agent", "actor": "claude-code", "session": "8f14e45f", "source": "~/code/app" }
```

`kind` is `person`, `agent` or `system`; `session` and `source` are optional.

Node ids are [ULIDs](https://github.com/ulid/spec). Timestamps are milliseconds since the Unix
epoch, in UTC. The shapes of nodes, links, history entries and search hits are those of the
[.knode specification](https://github.com/knodemd/format).

### Text for people

Text for people is in English. Where an app may want to say it in the person's language, the same
text also comes as a *notice*: `{ "key", "args"?, "message" }`. `key` is stable
(`move.stays.canvas`), `args` are the names, paths and numbers that fill it, in order, and
`message` is the English text. An app that does not know the key shows `message`. A key keeps its
meaning and the order of its `args`; a text that needs others gets a new key. Notices are in
`search` (`notice`, beside `note`), `index.status` (`paused_notice`, beside `paused`), `folders.overlaps` (`notice`, beside `message`: the
paths of the inner and the outer folder, then the names of their spaces) and `project.move`
(`conflict_notices`, beside `conflicts`, and `notice` in each of `stays`). `knode onboard analyze`
has `notices` beside `warnings`. A service older than this answers without them.

### Example

```json
→ {"jsonrpc":"2.0","id":1,"method":"node.create","params":{"space":"/Users/ada/Knode/Personal.knode","title":"Plan","body":"Ship v0.1.","by":{"kind":"person","actor":"Ada"}}}
← {"jsonrpc":"2.0","id":1,"result":{"id":"01K83N6V4W5D2XQJ0Y7RZ9T1AB","kind":"note","title":"Plan","body":"Ship v0.1.","tags":[],"created_at":1792489800123,"updated_at":1792489800123,"created_by":{"kind":"person","actor":"Ada"},"updated_by":{"kind":"person","actor":"Ada"}}}
```

### Methods

| Method | Params | Result |
| --- | --- | --- |
| `space.create` | `space`, `name` | Space info. `space` must end in `.knode` and must not exist. |
| `space.open` | `space` | Space info. |
| `space.set_up` | `space` | `{ "set_up" }`: whether the space has been set up, so an agent should not offer to set Knode up on its own. `false` only when the space has no onboarding receipt (`onboarding.json`), no `project` node and fewer than 3 nodes created by a person, not counting `conversation` nodes and titles starting with `Example:`, and nobody has chosen `capture.enabled`. |
| `onboarding.apply_into` | `space`, `plan` (a reviewed `knode onboard analyze` plan), `by` | The onboarding receipt. Applies the plan into this space instead of a new one, only while the space has no receipt, no project and fewer than 3 nodes of a person, whatever `capture.enabled` says: the source is checked against the plan, the plan is rehearsed in a throwaway space, then its documents, a `project` node per project with the documents `part-of` it and `onboarding.json` are written into the space, and `capture.enabled` is set to `off`. What the space held stays. Fails with `invalid` when the space is set up, the source changed or a note of the source has the id of a node already in the space, and then writes nothing. People only. |
| `space.rename` | `space`, `name`, `by` | Space info, with the new name. Changes `name` in `manifest.json`; the package keeps its folder name. People only. |
| `settings.get` | `space` | Every setting of the space, by key: `{ "space.id": "01K8…", "space.icon": "🌱" }`. A key left out has its default. Agents never get the settings of sources (`source.<id>`), whose exclusions name chats and mailboxes; `changes` and `change` give agents those changes without their values. |
| `settings.set` | `space`, `key`, `value` (`null` for the default), `by` | Every setting, as `settings.get`. `space.icon` is one emoji; `capture.enabled`, `recordings.summaries` and `photos.location` are `on` or `off`, all stored as the person's choice (`null` puts back the default, stored as no value); `photos.location` set to `off` removes the location of every photo of the space (see Photos); turning capture on for a space whose capture was off, waiting for setup or waiting for a yes among other people also records the time in `capture.since` (below). Other keys fail with `invalid`; the live Markdown folder is changed with `markdown.folder.set`. People only. |
| `folders.list` | `space` | The folders that feed the space, oldest first. See below. |
| `folders.set` | `space`, `kind`, `path`, `capture`? (default `true`), `rules`? (default `{}`), `id`?, `by` | The folder. Adds it, or changes the folder with this `id`, or with the same kind and path. `kind` is `project`, `notes` or `agent`; `path` is absolute or starts with `~/`, and may not be inside the space. People only. |
| `folders.remove` | `space`, `id`, `by` | `true` if there was such a folder. Nothing captured or imported from it is removed. People only. |
| `folders.overlaps` | `spaces` (paths) | The project folders of these spaces that overlap, each pair once: `{ "kind": "same" or "nested", "outer": f, "inner": f, "message": "..." }`, where `f` is `{ "space", "space_name", "folder" (id), "path", "project"?, "capture", "space_capture" }` (`project`: the title of the project the folder holds the files of, when it has one) (`capture`: the folder's own switch; `space_capture`: the space's `capture.enabled`; a folder's conversations are captured only when both are on). `same`: one folder is a project folder of two spaces, so its conversations are captured into each of them where capture is on (`outer` is the first space). `nested`: `inner` is inside `outer`, so conversations held in it go to `inner`'s space only, and nowhere when capture is off there. `message` says so in a sentence, naming the space or folder whose capture is off. People only. |
| `node.create` | `space`, `title`, `body`?, `kind`? (default `note`), `tags`?, `project`? (a node id), `by` | The node. With `project`, it is also `part-of` that node, in the same `node.create` change, so one undo takes both back. |
| `node.get` | `space`, `id` | The node, or `null` when no node has this id. |
| `node.find_by_title` | `space`, `title` | Node summaries with this title, oldest first. Titles are compared without regard to case or extra spaces; a `[[link]]` with this title points at the first project among them, else at the first one. |
| `node.update` | `space`, `id`, `title`?, `body`?, `kind`?, `tags`?, `version`?, `base`?, `by` | The node as it is now. Fields left out stay as they are. With `version` (from `doc.open`), the new `body` is merged with what others wrote since; see Editing together. Without it, `base` is the body the new one was written over: the two are merged line by line, and where both changed the same lines both are kept. When the body was written through its document, the node also has `version` and `seen`. |
| `node.delete` | `space`, `id`, `by` | `null`. |
| `link.create` | `space`, `from`, `to`, `kind`? (default `related`), `by` | The link. |
| `link.delete` | `space`, `from`, `to`, `kind`? (default `related`), `by`? | `true` if there was such a link. `by` is recorded as who removed it; left out (by clients older than v0.2), the change is recorded as Knode's own, `system`. |
| `links.from` | `space`, `id` | The links that start from the node. |
| `links.back` | `space`, `id` | The links that point at the node. |
| `links.unresolved` | `space`, `id` | The `[[links]]` in the node's text that name no node yet, as written. |
| `links.references` | `space`, `id` | The references in the node's text to nodes of other spaces that the caller can follow now, each `{ "kind": "refers-to", "text", "space", "space_id", "space_name", "node", "title", "node_kind" }`. Those it cannot follow are not in it, and nothing says that there are any. See [References to other spaces](#references-to-other-spaces). |
| `search` | `space`, `query`, `limit`? (default 20, at most 1000), `mode`? (`words`, `meaning` or `hybrid`) | With `mode`: `{ "mode", "hits", "note"? }`, where `mode` is the mode that ran. Without it: the bare list of hits, ranked as `hybrid`, as clients before `mode` expect. See Search. |
| `recent` | `space`, `limit`? (default 20, at most 1000) | Node summaries, newest change first. |
| `projects.unfiled` | `space`, `limit`? (default 20, at most 1000) | `{ "total", "notes" }`: how many notes are `part-of` nothing, and the ones changed last, as node summaries. Projects, canvases, people, transcripts and what comes in by itself (conversations, mail, chats, events, photos, voice memos) are not counted. |
| `history` | `space`, `id` | Every version of the node, oldest first. |
| `changes` | `space`, `subject`?, `limit`? (default 20, at most 1000), `before`? | Changes, newest first: of the whole space, or of one `subject` (a node id, a setting key). With `before` (a change id), only older changes, to read a long history page by page; `before` and `subject` do not go together. |
| `change` | `space`, `id` (a change id) | `{ "change", "versions", "links" }`: the change, the versions of nodes it wrote and the links it made or removed, or `null`. |
| `undo` | `space`, `change`, `force`? (default `false`), `by` | The new change that undoes it. Fails with `undo_conflict` when later changes touched the same nodes or links, unless `force` is set; confirm with the person before forcing. |
| `restore` | `space`, `id`, `version` (the `seq` of a row of its history), `by` | The node as it is now. Also recovers a deleted node: restore it to its `delete` version. |
| `deleted.list` | `space`, `limit`? (default 20, at most 1000) | Recently Deleted, the last deleted first: `[{ "id", "title", "kind", "deleted_at", "change", "version", "until"?, "may_erase" }]`. `restore` with the `version` brings one back. `until` is when it goes by itself, only for the copy of a note erased for good on another device: any other stays until a person purges it, and `may_erase` says whether this person can. Nodes moved to another space are not here. For people only. |
| `purge` | `space`, `id`, `by` | The change that records it. Erases the node and every version of it for good. Only a person can purge, and in a space with other people only its owner and admins: anyone else deletes the node instead. If the space syncs, the other devices move what they have of it to Recently Deleted, where each keeps it for 30 days; anyone may purge such a copy. |
| `project.move` | `space`, `to` (the space it moves to), `project`, `dry_run`? (default `false`), `by` | With `dry_run`, the preview and nothing written: `{ "project", "from", "to", "projects", "notes", "versions", "attachments", "attachment_bytes", "links_kept", "crossing", "folders", "stays", "conflicts" }`. Otherwise `{ "preview", "from_change", "to_change", "renamed"? }` (`renamed` has, by its old id, the new id of each node that `to` had erased for good, and is absent when there is none): the project, every project `part-of` it at any depth and every node `part-of` any of them move to `to` with their ids, history (who made each version, and when), tags, properties, attachments, Loro documents, the links among them and the project folders that hold them, in one `project.move` change in each space. Links to nodes that stay do not cross spaces (`crossing` lists them): typed links are removed, `[[links]]` stay as their text. Canvases stay. Fails with `invalid` when `conflicts` is not empty, and with `invalid_params` when `to` is `space`. Sends `changed` for every node in both spaces and `space` (`folders`) for both. People only. |
| `project.move.undo` | `space`, `change` (the `project.move` change in `space`), `other` (the other space of the move), `by` | `{ "project", "from", "to", "from_change", "to_change", "nodes" }`, with both `undo` changes. Puts the nodes, links, properties and folders back in the space they left and removes them, with what they brought, from the space they went to. Fails with `undo_conflict` when they changed since in either space (move the project back instead) and with `already_undone`. `undo` refuses a `project.move` change, which must be undone in both spaces at once. People only. |
| `vault.export` | `space`, `dir` (absolute) | `{ "written", "unchanged", "removed", "files" }`. Writes the space to `dir` as Markdown files; see below. |
| `vault.import` | `space`, `dir` (absolute), `by` | `{ "created", "updated", "unchanged", "skipped", "attachments", "links" }`. Reads every `.md` file under `dir`, written by `vault.export` or from an Obsidian vault. `skipped` lists `{ "path", "reason" }`. |
| `markdown.folder.get` | `space` | The live Markdown folder: `{ "folder", "path", "warning"? }`. |
| `markdown.folder.set` | `space`, `folder` (absolute, or `null` to turn it off), `by` | The live Markdown folder as it is now. Only a person can change it. |
| `markdown.deleted.list` | `space` | The notes whose file was deleted from the live Markdown folder, newest first: `[{ "id", "title", "path" }]`, where `path` is the path the file had. People only. |
| `markdown.deleted.keep` | `space`, `id` | `true` if the note was marked. Removes its `markdown.deleted` property, so the folder writes its file again. To delete the note instead, use `node.delete`. People only. |
| `doc.open` | `space`, `id` | `{ "text", "version" }`: the body and the version of its document, made from the body the first time. See Editing together. |
| `doc.edit` | `space`, `id`, `version`?, `splices` or `text`, `by` | `{ "version", "seen", "text"? }`. Edits the body at `version`, merged with what others wrote since. |
| `doc.peer` | `space`, `by` | `{ "peer" }`: a new Loro peer id, in decimal, for an editor that keeps its own copy of documents. People only. |
| `doc.merge` | `space`, `id`, `update` (base64) | `{ "version" }`. Merges Loro updates made as recorded peers. People only. |
| `doc.updates` | `space`, `id`, `since`? | `{ "update", "version" }`: the Loro updates made since the version `since` (the whole document without it), in base64. People only: they hold the text as it is stored, with the ids of references an agent may not follow. |
| `subscribe` | `space`?, `updates`? (default `false`) | `true`. Starts `changed` notifications; see below. With `updates`, those of body writes carry the Loro updates, for people only. |
| `unsubscribe` | none | `true`. Stops them. |
| `service.status` | none | `{ "version", "pid", "spaces", "clients", "connections"?, "capture", "capture_waits", "index" }`. `capture` is the default space while capture runs (where conversations of no folder go), or `null`; `capture_waits` is true while that space is new and takes nothing until it is set up. `index` is as `index.status` answers it, from what the index last saw. An agent only sees the spaces it may read. `connections` is returned to the person only: authenticated connections as `{ "id", "identity", "space" }`, with the identity from `auth` and the last space successfully used, or `null` before using one. A successful request updates its space; a refused request does not. Entries disappear on disconnect; ids are unique until restart. Older clients may ignore the field and older servers omit it. |
| `index.status` | none | How far the open spaces are indexed for search by meaning, and the model. See Search. People only. |
| `index.run` | `space`? | As `index.status`. Opens `space` when given, then indexes every open space now, even on battery, and tries a failed download again. People only. |
| `auth` | `owner` or `key` | `{ "as": "person" }`, or `{ "as": "agent", "id", "name", "kind" }`. See Authentication. |
| `agents.list` | none | The agents of this machine. People only. |
| `agents.add` | `name`, `kind`, `fingerprint`, `by` | The agent. Adds it with the fingerprint of its new key, or gives an agent of that name the new key and revokes its old ones, in every space it was given. People only. Names that start with `remote-` and the kind `remote` are refused: they are for [remote access](#remote-access). |
| `agents.revoke` | `agent` (its name), `by` | The agent. Revokes all its keys and sets its level to `none` in every space it was given. People only. |
| `grants.set` | `agent` (its name), `space`, `level` (`none`, `read` or `write`), `by` | `{ "space", "level" }`. Writes the agent and its key fingerprints into the space, then its level. People only. |
| `grants.mine` | none | `[{ "space", "name", "level" }]`: the spaces the agent of the connection was given `read` or `write` in, as the service opened them. A space where its level is `none` is never listed. Agents only: `knode mcp` reads every space listed and saves to one of them. |

An agent, as `agents.list`, `agents.add` and `agents.revoke` return it, is:

```json
{ "id": "01K83N6V4W5D2XQJ0Y7RZ9T1AB", "name": "claude-code", "kind": "claude-code",
  "created_at": 1792489800123,
  "keys": [ { "fingerprint": "sha256:2d8e…", "created_at": 1792489800123, "revoked_at": null } ],
  "spaces": [ { "space": "/Users/ada/Knode/Work.knode", "level": "write" } ] }
```

`level` is `null` for a space that cannot be opened now. `refused`, left out when empty, lists
the spaces the agent's access was taken away from as `{ "space", "id" }`: where each was and its id,
which is left out when it is not known. The agent sees nothing in the space with that id, wherever it
is and whatever it says itself, until `grants.set` gives it a level there again. The agents of a
machine, with the fingerprints of their keys, are kept in `$KNODE_HOME/agents.json`.

A folder, as `folders.list` and `folders.set` return it, is the row of the `folders` table of the
[.knode specification](https://github.com/knodemd/format) (section 15.2), with where it is on this
machine:

```json
{ "id": "01K83N6V4W5D2XQJ0Y7RZ9T1AB", "kind": "project", "path": "~/Developer/site",
  "capture": true, "rules": { "exclude": ["node_modules/**"] },
  "created_at": 1792489800123, "created_by": { "kind": "person", "actor": "Ada" },
  "updated_at": 1792489800123, "updated_by": { "kind": "person", "actor": "Ada" },
  "local": "/Users/ada/Developer/site", "missing": false }
```

`path` is recorded as the specification says (section 15.3): relative to the home folder as `~/...`
when it is inside it, so the same space finds the same folders on another machine. `local` is
`null` when the path cannot be resolved here; `missing` is `true` when the folder does not exist
on this machine, where it is kept and skipped. `rules` holds `exclude` (patterns of folders left
out, for `project` and `notes`), `include` (for `notes`) and `agent` (required for `agent`
folders: the agent whose sessions it holds, such as `claude-code`).

Space info is:

```json
{ "path": "/Users/ada/Knode/Personal.knode", "id": "01K83N6V4W5D2XQJ0Y7RZ9T1AB", "name": "Personal",
  "format": 0, "created_at": "2026-10-20T09:30:00.000Z", "nodes": 42, "waits_for_setup": false }
```

`waits_for_setup` is true while the space is new and takes no captured conversations until it is
set up, although its `capture.enabled` is not off. `capture_asks` is true when other people have the
space and capture is off on this device until its person turns it on (`settings.set`
`capture.enabled` `on`), whatever the setting says elsewhere.

### Link kinds, views, canvases and attachments

These methods read and write what schema version 4 of the
[.knode specification](https://github.com/knodemd/format) adds: kinds of link with labels (section
18.1), graph views and canvases with the positions and groups of their nodes (section 18.2), and
files attached to nodes (section 20). Their shapes are those of the specification.

| Method | Params | Result |
| --- | --- | --- |
| `link_kinds.list` | `space` | Every kind of link a link can be made with: the built-in kinds, then the space's own, by name. Each is `{ "kind", "label", "inverse_label", "direction", "description", "built_in" }`, with `created_at`, `created_by`, `updated_at` and `updated_by` for a kind the space defines. `direction` is `directed` or `symmetric`. |
| `link_kind.set` | `space`, `kind`, `label`, `inverse_label`?, `direction`? (default `directed`), `description`?, `by` | The kind. Defines it or changes its labels. Built-in kinds cannot be changed, and the direction of a kind cannot change while links have it (`invalid`). `link.create` takes only built-in and defined kinds. |
| `link_kind.remove` | `space`, `kind`, `by` | `true` if the space defined such a kind. Fails with `invalid` while links have it. |
| `links.of` | `space`, `id` | The links of the node as a reader shows them: going out, then coming in, each `{ "link", "outgoing", "node", "title", "label", "direction" }`, where `node` and `title` are the other end and `label` is how the link reads from this node (the kind's label going out, its inverse label coming in). A symmetric link between two nodes is shown once. |
| `links.back_labeled` | `space`, `id` | The backlinks of the node, of every kind, in the shape of `links.of`. |
| `views.list` | `space` | The graph views and the canvases whose node exists, oldest first: `{ "id", "kind", "name", "node_id"?, "settings", "created_at", "created_by", "updated_at", "updated_by" }`. `kind` is `graph` or `canvas`; a canvas has the `node_id` of its node and is named by its title. `settings` holds `viewport` (`{ "x", "y", "zoom" }`) and, for a graph view, `filter`. |
| `view.get` | `space`, `id` | The view, or `null`. |
| `view.set` | `space`, `id`?, `name`, `filter`?, `by` | The graph view: created without `id`, renamed or filtered with it. `filter` is an object with any of `node_kinds`, `tags`, `actors` (lists of text), `since`, `until` (RFC 3339) and `link_kinds`; a node is shown when it passes every key given. Left out, the view shows the whole space. |
| `view.remove` | `space`, `id`, `by` | `true` if there was such a graph view. A canvas is removed by deleting its node. |
| `view.viewport.set` | `space`, `id`, `x`, `y`, `zoom`, `by` | `null`. Saves the part of the view on screen. Adds no change and is not announced. |
| `graph` | `space`, `view`?, `filter`? | `{ "nodes", "edges", "positions", "link_kinds" }`: the nodes `filter` keeps (`{ "id", "kind", "title", "tags", "created_at", "updated_at", "created_by", "updated_by" }`, newest change first), the links between them (`{ "from", "to", "kind" }`), the positions saved in `view` for the nodes shown, and every kind of link. Without `filter` the view's own applies; with neither, the whole space. |
| `canvas.create` | `space`, `title`, `body`?, `tags`?, `by` | The canvas view. Creates a node of kind `canvas` (its title names the canvas, its body says what it is for) and its view, as one `node.create` change. |
| `canvas.board` | `space`, `id` (the canvas node) | `{ "view", "title", "body", "items", "groups", "edges", "link_kinds" }`, or `null` when the node is not a canvas. `items` are the nodes on it, back to front: `{ "position", "kind", "title", "excerpt" }`; `edges` the links between them. |
| `positions.list` | `space`, `view` | The positions of the nodes of the view that exist, back to front: `{ "view_id", "node_id", "x", "y", "width"?, "height"?, "z", "display", "group_id"?, "updated_at", "updated_by" }`. `x` and `y` are the centre, in points, `y` growing down; `display` is `open` or `collapsed`. |
| `positions.set` | `space`, `view`, `positions` (a list of `{ "node_id", "x", "y", "width"?, "height"?, "z"?, "display"?, "group_id"? }`), `by` | `null`. Places the nodes in one write. `width` and `height` go together. Groups are only on a canvas. |
| `positions.remove` | `space`, `view`, `nodes` (node ids) | How many of the nodes were in the view. The nodes are not deleted. |
| `groups.list` | `space`, `view` | The groups of a canvas: `{ "id", "view_id", "label", "x", "y", "width", "height", "display", "updated_at", "updated_by" }`. |
| `group.set` | `space`, `view`, `id`?, `label`?, `x`, `y`, `width`, `height`, `display`?, `by` | The group: added without `id`, changed with it. |
| `group.remove` | `space`, `view`, `id` | `true` if the canvas had such a group. Its nodes stay on the canvas, outside any group. |
| `attachments.list` | `space`, `id` | The files attached to the node, oldest first: `{ "node_id", "name", "hash", "size", "media_type", "created_at", "created_by" }`. `![[name]]` in the node's body shows the file. |
| `attachment.read` | `space`, `id`, `name` | `{ "attachment", "content" }` with the bytes in base64, or `null` when the node has no attachment with this name. Files larger than 10 MiB fail with `invalid`: a person opens them from `attachment.path`. |
| `attachment.add` | `space`, `id`, `name`, `content` (base64, at most 10 MiB of bytes), `by` | The attachment. Stores the bytes once, by their SHA-256, and attaches them under `name`; a name the node already uses for other content gets ` 2`, ` 3`... Attaching the same content under the same name again changes nothing. |
| `attachment.add_file` | `space`, `id`, `path` (absolute), `by` | The attachment of the file at `path`, under its file name, up to 100 MB. People only. |
| `attachment.remove` | `space`, `id`, `name`, `by` | `true` if there was such an attachment. The file stays in the space until a person purges unused files. |
| `attachment.path` | `space`, `id`, `name` | Where the attachment's file is on this machine, or `null`. Never write to it. People only. |

Link kinds, attachments added and removed, and graph views created, renamed, filtered or removed
are changes in the history (`link_kind.set`, `link_kind.remove`, `attachment.add`,
`attachment.remove`, `view.set`, `view.remove`). Viewports, positions and groups carry their own
provenance and add no change.

### Recordings

Meetings recorded on the device, voice memos and audio files added by hand, with their transcript
and their summary. Transcribing and summarising happen in the app, on the device; these methods
store what it produces and say what is still to do. A recording is a node of kind `meeting`,
`voice-memo` or `recording` with its audio files attached, its properties under `recording.`
(`started_at`, `ended_at`, `duration_ms`, `source`, `key`, `language`, `transcript`, `summary`,
`error`, `app`, `tracks`, `original`) and a `part-of` link to its project. Its transcript is a node of kind
`transcript`, `derived-from` it.

Every method returns a recording, or a list of them:

```json
{
  "id": "01J…", "kind": "meeting", "title": "Weekly sync",
  "started_at": 1795343400000, "ended_at": 1795345200000, "duration_ms": 1800000,
  "source": "recorder", "key": null, "language": "es-ES",
  "transcript": "done", "summary": "pending", "error": null, "app": "zoom.us",
  "project": "01J…", "transcript_id": "01J…", "original": null,
  "tracks": [{ "name": "microphone.m4a", "track": "microphone" }, { "name": "system.m4a", "track": "system" }]
}
```

`kind` is `meeting`, `voice-memo` or `recording`; `source` follows it: `recorder`, `voice-memos`
or `file`. `track` is `microphone` (the person), `system` (the others in an online meeting) or
`mixed` (everyone in one file). `transcript` is `pending`, `done` or `failed`; `summary` is
`pending`, `done`, `off`, `unavailable` or `failed`; `error` says why a stage failed or is
unavailable. Times are Unix milliseconds. An audio file or a video added by hand is a
`recording` with source `file`, the file attached as its one `mixed` track (a video's audio track
is what the app transcribes) and `key` `sha256:<hex>` of the file, so the same file added again is
the same recording. `original` names the file the audio was taken from when that file is not
attached: a video larger than 100 MB, whose audio the app extracts and attaches instead.

| Method | Params | Result |
| --- | --- | --- |
| `recordings.create` | `space`, `kind`, `title`, `started_at`, `ended_at`, `project`?, `audio` (`[{ "path" (absolute), "track" }]`), `key`?, `app`?, `summaries`? (bool, `true` when omitted), `original`?, `by` | The recording. Every file is checked first (it must exist, up to 100 MB), then the node is created with a header saying when and for how long (when `ended_at` is `started_at`, only when it was recorded) and, with `original`, a line saying the audio was taken from it and it is not in the space, an `![[name]]` embed per file, the files attached (copied) and a `part-of` link to `project`; `recording.key` is written last, and a node left half made by a failed step is deleted, so a key the space has always names a whole recording. `transcript` is `pending`; `summary` is `pending` with `summaries`, else `off`. A `key` the space already has returns that recording, after attaching (and embedding) each file of `audio` whose `track` it has no attached file for and adding the `part-of` link to `project` if missing; its `tracks` list only what is attached. People only. |
| `recordings.pending` | `space` | The recordings whose transcript is `pending`, or whose summary is `pending` while the transcript is `done`, oldest first (by `started_at`). A recording that cannot be read is left out (and logged) rather than failing the list. |
| `recordings.failed` | `space` | The recordings whose transcript is `failed`, or whose summary is `failed` or `unavailable`, newest first (by `started_at`): those the app offers to try again with `recordings.retry`. A recording that cannot be read is left out (and logged). |
| `recordings.get` | `space`, `id` | The recording. Fails with `not_found` without such a node and `invalid` for a node that is not a recording. |
| `recordings.find` | `space`, `key` | The recording whose `recording.key` is `key` (`sha256:<hex>` of its file), or `null`. The app asks before taking the audio out of a file too large to attach, so a file added again is not extracted again. People only. |
| `recordings.transcript` | `space`, `id`, `transcript` (`{ "language"?, "engine", "segments": [{ "start_ms", "end_ms", "speaker", "text" }] }`), `by` | The recording. Creates its transcript node, `Transcript: <title> (<YYYY-MM-DD HH:MM>)` with the local time the recording started (followed by ` 2`, ` 3`... when another node already has that title, so the link finds this transcript), or replaces the one written before (keeping its title while no other node takes it): a line naming the engine, then one paragraph per turn (a run of segments by the same speaker), `**Speaker** (HH:MM:SS): text`. Sets `transcript` to `done` and `language`, removes `error` (unless the summary failed) and adds a `[[Transcript: …]]` line to the recording's body, after its embeds. People only. |
| `recordings.summary` | `space`, `id`, `summary` (`{ "model", "overview", "key_points", "decisions", "action_items": [{ "task", "owner"? }], "open_questions" }`), `by` | The recording. Writes the minutes into its body between a `<!-- knode:minutes -->` line and a `<!-- /knode:minutes -->` line (HTML comments: hidden in Markdown, kept as they are in Markdown files): `## Summary`, `## Key points`, `## Decisions`, `## Action items` (`- [ ] task — owner`) and `## Open questions`, leaving out empty ones, and a line saying `model` wrote them on this Mac from the transcript. When the body has the two lines once, in order, only what is between them is replaced; otherwise the block is added after the header, embeds and transcript link. Text outside the markers is never changed. Sets `summary` to `done`. People only. |
| `recordings.fail` | `space`, `id`, `stage` (`transcript` or `summary`), `state` (`failed`, or `unavailable` for a summary), `error`, `by` | The recording, with the stage in that state and `error` set. People only. |
| `recordings.retry` | `space`, `id`, `stage`, `by` | The recording, with the stage back to `pending` and `error` removed. A transcript done again also loses its `language`, so the app listens for the language spoken again, and minutes already `done` go back to `pending`. A summary fails with `invalid` until the transcript is `done`. People only. |

The writes announce the recording and its transcript as changes. Whether the app summarises
recordings is the space setting `recordings.summaries` (`on`, the default also when it is not
set, or `off`; only `off` turns it off), read and
changed with `settings.get` and `settings.set`; the app passes it as `summaries` when it stores a
recording. Agents with `read` may call `recordings.get`, `recordings.pending` and
`recordings.failed`; the other
methods are for people only.

### Photos

Photos added to a space, with what the device reads in them. Reading happens in the app, on the
device (Vision on the Mac: the text in the photo and labels for what it shows); these methods
store what it finds and say what is still to read. A photo is a node of kind `photo` with its
original file attached unchanged, its properties under `photo.` (`taken_at`, `latitude`,
`longitude`, `place`, `camera`, `width`, `height`, `key`, `file`, `reading`, `error`) and a
`part-of` link to its project. Where the space setting `photos.location` is `off`, no
`latitude`, `longitude` or `place` is stored (`on`, the default also when it is not set; read and
changed with `settings.get` and `settings.set`). Setting it to `off` also removes them from every
photo of the space, and the place from each first line still as Knode wrote it; a reading never
brings them back. The attached original is never changed, so its own EXIF data, location
included, stays in the file. Coordinates out of range (a bad GPS reading) are dropped, not
refused.

Every method returns a photo, or a list of them:

```json
{
  "id": "01J…", "title": "IMG_0001", "file": "IMG_0001.HEIC", "key": "sha256:…",
  "metadata": { "taken_at": 1795343400000, "latitude": 40.416775, "longitude": -3.70379,
                "place": "Madrid", "camera": "Apple iPhone 16 Pro", "width": 4032, "height": 3024 },
  "reading": "done", "error": null, "project": "01J…"
}
```

Every part of `metadata` may be missing. `place` is there only when the device named the place
without the network. `reading` is `pending`, `done` or `failed`; `error` says why it failed.

| Method | Params | Result |
| --- | --- | --- |
| `photos.create` | `space`, `path` (absolute), `title`? (the file's name without its extension when empty), `project`?, `metadata`?, `by` | The photo. The file is checked first (it must exist, up to 100 MB), then the node is created with a first line saying when and where it was taken (`Taken on Sunday 22 November 2026 at 10:30, in Madrid, with Apple iPhone 16 Pro.`, or `A photo.`), an `![[name]]` embed, the file attached (copied, unchanged) and a `part-of` link to `project`; `photo.key`, the `sha256:<hex>` of the file, is written last, and a node left half made by a failed step is deleted. `reading` is `pending`. The same file (by hash) the space already holds returns that photo, with the `part-of` link to `project` added. A latitude outside -90..90 or a longitude outside -180..180 is dropped, both coordinates, not refused. People only. |
| `photos.pending` | `space` | The photos whose `reading` is `pending`, oldest first. A photo that cannot be read is left out (and logged). |
| `photos.failed` | `space` | The photos whose `reading` is `failed`, newest first. |
| `photos.get` | `space`, `id` | The photo. Fails with `not_found` without such a node and `invalid` for a node that is not a photo. |
| `photos.reading` | `space`, `id`, `reading` (`{ "engine", "text", "labels": [..], "description"?, "metadata"? }`), `by` | The photo. Writes what was read into its body between a `<!-- knode:photo-reading -->` line and a `<!-- /knode:photo-reading -->` line: `## Text in the photo` (the lines found, each kept on its own line; a line starting with `#` or `>` is kept as text), `## What it shows` (the labels, once each, comma separated), `## Description`, leaving out empty ones (`Nothing to read in this photo.` when all are), and a line saying `engine` read it on this Mac. When the body has the two lines once, in order, only what is between them is replaced; otherwise the block is added after the embed. `metadata` adds to the photo's properties (no location where `photos.location` is `off`), and the first line is said again when it is still the one Knode wrote. Sets `reading` to `done` and removes `error`. People only. |
| `photos.fail` | `space`, `id`, `error`, `by` | The photo, with `reading` `failed` and `error` set. People only. |
| `photos.retry` | `space`, `id`, `by` | The photo, with `reading` back to `pending` and `error` removed. People only. |

The writes announce the photo as a change. The app writes readings as `{ "kind": "system",
"actor": "photos", "source": "apple-vision" }`.

### Data exports

| Method | Params | Result |
| --- | --- | --- |
| `conversations.import` | `space`, `path` (absolute: a `.zip` as downloaded, or the folder it was extracted to), `by` | `{ "format", "agent", "created", "updated", "projects", "unchanged", "empty", "skipped" }`. Imports a Claude, ChatGPT or Google Takeout (Gemini Apps) data export: one `conversation` node per conversation, found again by its agent and session, so importing the same export twice writes nothing new. `agent` is `claude-ai`, `chatgpt` or `gemini-web`; `skipped` lists `{ "item", "reason" }`. A path that is not such an export fails with `invalid`. People only. |

### Importing

| Method | Params | Result |
| --- | --- | --- |
| `import.run` | `space`, `path` (absolute) or `url` (`http` or `https`), `from`?, `include_deleted`?, `by` | The report below. Imports what is at `path`, or the web page at `url`, which is fetched then and only then. People only. |

`from` names what it is; without it, the service tells it from the path and the start of the
file. With `from` `apple-notes` or `bear` and no `path`, the app's own notes on this Mac are read.

| `from` | What `path` is |
| --- | --- |
| `export` | A Claude, ChatGPT or Google Takeout (Gemini Apps) data export: the `.zip` or its folder, as in `conversations.import` |
| `markdown` | A folder of `.md` files (an export or an Obsidian vault, as in `vault.import`), or one `.md` file: a note titled by its first heading |
| `session` | A Claude Code or Codex session file (`.jsonl`): a `conversation` node written by that agent |
| `pdf` | A PDF: one `source` node with its text, page by page, and the PDF attached |
| `web` | A saved web page (`.html`), or the page at `url`: one `source` node with the readable article |
| `kindle` | `My Clippings.txt`, or a notebook a Kindle app exported (`.html` with `bookTitle` and `noteText`): one `source` node per book |
| `readwise` | A Readwise CSV export (`Highlight` and `Book Title` columns), or its Markdown export (a `.md` file or the unzipped folder) |
| `apple-notes` | The Apple Notes group container or its `NoteStore.sqlite`, read only, or notes it exported as Markdown |
| `bear` | A Bear backup (`.bear2bk`, `.bearbk`), TextBundles (`.textbundle`, `.textpack`), its database, or notes it exported as Markdown |
| `notion` | Notion's "Markdown & CSV" export, zipped or extracted |
| `evernote` | An `.enex` file, or a folder of them |
| `whatsapp` | A WhatsApp chat export: the `.zip`, its folder, or the chat's `.txt` (`_chat.txt` on iOS, `WhatsApp Chat with <name>.txt` on Android) with the media beside it. One `chat` node per chat, its messages grouped by day; the media attached to it. Importing it again adds only the new messages |
| `telegram` | A Telegram Desktop export in JSON: the folder with `result.json` (one chat, or the whole account), a `.zip` of it, or the `result.json`. One `chat` node per chat, as for `whatsapp`; formatted text becomes Markdown and replies name the message they answer |
| `slack` | A Slack workspace export: the `.zip` or its folder (`users.json`, `channels.json`, and a folder of day files per conversation). One `chat` node per channel, group or direct message; each thread its own `chat` node, `part-of` its channel; the members who wrote or were mentioned `person` nodes, found again by `slack.user`, mentions `[[links]]` to them and chats `related` to who wrote in them. Files are links, or attached when the export has them in `__uploads/` |
| `claude-code-memory` | Claude Code's `.claude` folder or its `projects` folder; without `path`, `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`, of the service. Each `<folder>/memory/*.md` but `MEMORY.md` becomes a note (`markdown.path` `claude-code-memory/<folder>/<file>`), `part-of` the project its folder belongs to; folders that are symbolic links are left out |
| `media` | A photo (`.heic`, `.heif`, `.jpg`, `.jpeg`, `.png`), an audio file (`.m4a`, `.mp3`, `.wav`, `.aac`, `.aif`, `.aiff`, `.caf`, `.flac`, `.qta`) or a video (`.mov`, `.mp4`, `.m4v`), found by its extension; or, named with `from`, a folder, read three folders deep. Each file becomes a `photo` (`photos.create`, without metadata: the app reads it) or a `recording` with source `file` (`recordings.create`, titled after the file, started when it was last changed, of unknown length), its original attached; `key` `sha256:<hex>` finds the same file again, `unchanged`. A file larger than 100 MB is refused (the Mac app takes larger videos and keeps their audio); in a folder it is `skipped`. `attached` counts the new files |

```json
{ "source": "kindle", "format": "Kindle clippings", "from": "/Users/ada/Downloads/My Clippings.txt",
  "created": 1, "updated": 1, "unchanged": 0, "edited": 0, "highlights": 3, "attached": 0,
  "nodes": [ { "id": "01K83N6V4W5D2XQJ0Y7RZ9T1AB", "title": "Walden", "outcome": "created", "highlights": 2 },
             { "id": "01K83N6V4W5D2XQJ0Y7RZ9T1AC", "title": "On Liberty", "outcome": "updated", "highlights": 1 } ],
  "skipped": [], "notes": [] }
```

- `source` is the `from` it was read as, and `format` what it was, for people.
- `nodes` lists the nodes created or changed, in order (for reading, every document read), each
  with `outcome` `created`, `updated`, `unchanged` or `edited` (the source changed, but so did the
  node, in Knode, since the last import, so it was left as it is), and `highlights` added. The
  nodes of a Markdown folder are named by their path.
- `report`, for a folder of Markdown files only, is the migration report
  (`knode_vault::migration::MigrationReport`, `version` 1): every file of the folder with its
  `status` (`created`, `updated`, `unchanged`, `edited`, `attached`, `skipped` or `failed`), its
  `node` and a `reason`; `counts`; `unresolved_links`, `ambiguous_links`, `missing_attachments`
  and `failed_links`; and `limits`, what it does not check. A note imported before whose node
  was deleted in Knode is not imported again: it is `skipped`, with the deleted `node` and a
  reason saying so, and counted in `counts.deleted`. `include_deleted: true`, only for a folder
  of Markdown files, imports such notes again as new nodes.
- `skipped` lists `{ "item", "reason" }` for what could not be imported; the rest was. `notes`
  lists what else is worth knowing, such as files left out or parts of a note read only in part.
- `linked` (`{ "<project title>": <count> }`) and `unmatched` (a list), only when not empty, say
  how many nodes were linked `part-of` each project and what matched no project, for
  `claude-code-memory`, where `unmatched` lists the encoded folders whose notes have no project.
- Importing the same thing again finds the same nodes: it writes only what changed.
- Every node written is announced with `changed`, as for any write, even when the import fails
  part way.
- A path that is not something Knode imports, or not the kind `from` names, fails with
  `invalid`; files that cannot be read fail with `folder`; another app's notes that macOS keeps
  from Knode Service fail with `no_access`.

## Changes

After `subscribe`, the connection receives a `changed` notification after each write, in the
order the writes were made:

```json
{"jsonrpc":"2.0","method":"changed","params":{"space":"/Users/ada/Knode/Personal.knode","node_id":"01K83N6V4W5D2XQJ0Y7RZ9T1AB","op":"update"}}
```

- `subscribe` with `space` adds that space; without `space`, the connection hears about every
  space. Every change made after the answer to `subscribe` is delivered.
- When a space is renamed, or its settings or folders change, the connection receives a `space`
  notification instead, with `what` set to `renamed` (and the new `name`), `settings` (and the
  `key`) or `folders` (and the `folder` id). When a kind of link is defined, changed or removed,
  `what` is `link_kinds` (and the `link_kind`); when a graph view or a canvas is created, changed
  or removed, or nodes or groups are placed on it, `what` is `views` (and the `view` id). Saving
  a viewport is not announced:

  ```json
  {"jsonrpc":"2.0","method":"space","params":{"space":"/Users/ada/Knode/Personal.knode","what":"settings","key":"space.icon"}}
  ```
- `op` is `create`, `update`, `delete`, `link` (a link from `node_id` was made) or `unlink` (one
  was removed). Attaching a file to a node or removing one sends `update` for the node; creating
  a canvas sends `create` for its node. Renaming a node also sends `update` for each node whose `[[links]]` were rewritten
  to the new title.
- A body written through its document (see Editing together) sends `changed` with `op`
  `update` and also `version`, the version of the document now, and `by`, who wrote it; with
  `updates` set in `subscribe`, also `update`, the Loro updates of the write in base64:

  ```json
  {"jsonrpc":"2.0","method":"changed","params":{"space":"/Users/ada/Knode/Personal.knode","node_id":"01K83N6V4W5D2XQJ0Y7RZ9T1AB","op":"update","version":"{\"7318201936571142\":52}","by":{"kind":"agent","actor":"claude-code"}}}
  ```
- A write that changes nothing sends nothing.
- A connection that falls more than 1024 changes behind receives
  `{"jsonrpc":"2.0","method":"lagged","params":{"missed":12}}` and should reload what it shows.
- When an agent reads a space the connection subscribed to, a person's connection receives an
  `activity` notification, so the app can show what the agent looks at. It follows a successful
  read call made with an agent key (`node.get`, a list, `search` and the like) and names the
  node asked for by `id` and the nodes the answer listed, at most 25:

  ```json
  {"jsonrpc":"2.0","method":"activity","params":{"space":"/Users/ada/Knode/Personal.knode","agent":"codex","method":"search","nodes":["01K83N6V4W5D2XQJ0Y7RZ9T1AB"]}}
  ```

  Only the name of the agent, the method and node ids are sent: never a title, a body or a
  query. Nothing is stored (the access log keeps the calls themselves, see Authentication).
  Agents' connections never receive `activity`, and the person's own reads are not announced.
  A node the same agent read less than a second ago is left out, and a notice with no node left
  is not sent. `activity` has a feed of its own: a connection that falls behind on it, or whose
  outgoing messages are full, misses some of these notices, never a `changed` one, and is
  never sent `lagged` for them.

Changes have the shape of the `changes` table of the [.knode specification](https://github.com/knodemd/format)
(section 17): `{ "id", "changed_at", "changed_by", "action", "subject", "undoes"?, "detail" }`.
A write that touches many nodes, such as an undo or an import, sends a `changed` notification for
each node it wrote.

## Editing together

A person and agents can edit the same body at once. Their edits merge with
[Loro](https://loro.dev), as section 21 of the [.knode specification](https://github.com/knodemd/format)
describes, instead of one overwriting the other. Titles, kinds and tags are short values written
whole, as before.

- **Versions.** `doc.open` returns the body and the `version` of its document, a string to pass
  back unchanged (a JSON object from Loro peer ids to counts, such as `{"7318201936571142":52}`).
  An edit says which version it was made on, and what others wrote since is kept.
- **An editor** opens the body with `doc.open` and sends what the person types as `doc.edit`
  `splices`, `[{ "at", "delete", "insert" }]`, applied in order to the text at `version`.
  Positions and lengths count Unicode scalar values (Rust `char`s), not bytes or UTF-16 units.
  The answer has `version`, the version of the document now, and `seen`, the version of the text
  the editor has: what it had, with its edit, without what others wrote since. The editor bases
  its next edit on `seen`. When others wrote meanwhile, `version` differs from `seen` and `text`
  is the body now: an editor with no edit waiting shows it and goes on from `version`; one with
  edits waiting sends them first, based on `seen`, and catches up from that answer. A `doc.edit`
  with no splices only catches up.
- **An agent** that rewrites the whole text sends `node.update` with the `body` and the `version`
  it read, or `doc.edit` with `text`: the new text is diffed from the text at `version`, so edits
  made since are kept.
- **Old clients.** `node.update` without `version` writes the body as before. When the node already
  has a document, the body is written through it, replacing the current text, and open editors
  follow.
- **Typing.** Every `doc.edit` is one change, with its own history row. Editors gather keystrokes
  for a moment (the Knode app sends them 300 ms after the last one, at most every second while
  typing goes on) and send them before showing anyone else's edit.
- **Editors with their own copy** of a document, such as one made with the Loro library, ask for
  a peer with `doc.peer`, load the document with `doc.updates`, make their edits as that peer and
  send them with `doc.merge`; `subscribe` with `updates` gives them everyone else's.
- **Errors.** An edit based on a version the document does not have fails with
  `unknown_version`: open it again. Undo and restore write the body without Loro, and the
  document is brought in step before the next edit (section 21.5). `purge` removes the node's
  document; `node.delete` keeps it, for an undo.

### References to other spaces

The text of a node may refer to a node of another space: `[[knode:<space id>/<node id>|text]]`
(section 7.6 of the [.knode specification](https://github.com/knodemd/format)). It has the words the
author wrote, never the title of the node or the name of its space.

- **Writing.** In `node.create`, `node.update` and `doc.edit`, a `[[Space name:Title]]` that the
  writer adds becomes a reference when it names exactly one node of a space the writer can read, and
  the space it is written in has nothing of that name. Otherwise it stays as typed, and nothing says
  why. `doc.edit` stores it as a second edit, so the answer has the new `text`.
- **Reading, a person.** Texts come as they are stored; `links.references` says which references lead
  to a node of a space of this device. Show the others as their words, with no link.
- **Reading, an agent.** Every answer and error has only the words of the references the agent cannot
  follow, and no ids. No access, a deleted node and a space that is not on this device look the same.
- **An agent that writes back** what it read does not lose them: where the words of a hidden reference
  are still in its new text, with the same text around them, the reference stays.
- **`vault.export`** writes the references its caller can follow as they are stored, and the words of
  the rest. A live Markdown folder has them all, since it is read back.

## Markdown

`vault.export` writes one `.md` file per node, with YAML frontmatter for its id, kind, tags,
dates, provenance, links and properties. Exporting again to the same folder rewrites only the files
that changed, and never touches files Knode did not write. `vault.import` reads such a folder, or an
Obsidian vault, into a space: a file whose id is already in the space updates that node; any other
file becomes a new node that keeps the id, dates and provenance of its frontmatter. Importing again
never makes duplicates.

**The live Markdown folder** of a space is a folder the service keeps in step with it, one way,
from the space to the folder. It is off by default; `markdown.folder.set` turns it on and stores
the folder in the space setting `markdown.folder` (relative to the home folder as `~/...` when it
is inside it). While it is on, the service writes the whole space to it when it opens the space,
writes each change within a few seconds, and writes what is left when it stops. A folder inside
iCloud Drive, Dropbox, OneDrive or Google Drive gets a `warning`: two programs syncing the same
files can make conflicted copies. A write that fails is logged and tried again a second later.

A file deleted from the folder never deletes its note. The note is marked with the property
`markdown.deleted` (the path the file had), is no longer written to the folder, and waits for a
person: `markdown.deleted.list` lists those notes, `markdown.deleted.keep` keeps one and writes
its file again, and `node.delete` deletes it, which can be undone.

## Capture

Knode Service captures agent conversations (Claude Code, Codex and the other agents Knode reads)
into spaces: one `conversation` node per session, kept current while the agent writes it. Where
each conversation goes follows section 15.5 of the
[.knode specification](https://github.com/knodemd/format):

1. The `project` folders of every space the service knows are matched against the folder the
   conversation was held in. The most specific folder wins, and the same folder may feed more
   than one space.
2. The conversation is written to each of those spaces where the folder's `capture` is on, its
   `exclude` rules do not leave the conversation's folder out, and the space's
   `capture.enabled` is `on`. If none qualifies, it is **not stored anywhere**: capture off for a
   project means nothing of it is kept, not that it goes somewhere else.
3. A conversation of no project goes to the space of the `agent` folder it was read from, or
   else to the default space, if that space's `capture.enabled` is `on`.

A new space nobody has set up yet receives nothing, so a space that `knode init` or the app has
just created, and that `knode connect` starts the service for, does not fill with every earlier
agent conversation of the machine before the person was asked. Such a space has no
`capture.enabled` value, no `onboarding.json` receipt, no folders and no nodes. Capture into it
starts as soon as the person turns capture on (`settings.set` `capture.enabled` `on`,
`knode spaces capture <space> on`), onboarding sets it up, a folder is added, or anything is
written into it. A space capture has already written to has nodes, so it never waits.

When the person turns capture on for a space whose capture was off or waiting for setup, the
service records the time in the setting `capture.since` (RFC 3339, UTC), and that space receives
only conversations started at or after it: "from now on" does not bring every earlier one. When
the wait ends any other way (onboarding, a folder, a note), earlier sessions are caught up as
before.

In a space other people have, a person is asked first, on each device: it takes nothing until they turn
capture on, and then only conversations started since. A folder of it takes nothing until they add it
or change it themselves, on this device. A folder that has not been agreed to, or whose space can only
be read, is left out of the matching above, so what is done there goes where it would without it.
Bringing a space never sends anything. The first invitation stops capture and pauses the connectors of
the space until the person turns them on again. If one space refuses a conversation, the others still
get theirs.

The service knows the spaces named in `$KNODE_HOME/config.toml` (`default_space` and `spaces`,
which `knode init` and the app keep) and every space it has open. It reads the file and the
folders of those spaces when it starts, again every few seconds, and at once when a client
changes folders or settings: a change applies to conversations written after the call answers.

- `default_space` is the space conversations of no folder go to. With none, only conversations
  of the spaces' folders are captured.
- `spaces = ["/path/to/Work.knode"]` lists the other spaces Knode knows.
- `capture = false` turns capture off everywhere. It is on when left out.
- `capture_exclude = ["/path/to/project"]` leaves out the conversations held in these projects
  and in every folder inside them, whatever the folders of the spaces say.

Capture follows the agents' own session folders (such as `~/.claude/projects`, or
`$CLAUDE_CONFIG_DIR/projects`, and `~/.codex/sessions`, or `$CODEX_HOME/sessions`) and the
`agent` folders of the spaces. What it has read is saved in `$KNODE_HOME/capture/state.json`, so
after a restart it only reads what is new; the text of a conversation that goes nowhere is not
kept there either. Its writes are made with the provenance
`{ "kind": "agent", "actor": "claude-code" | "codex" | ..., "session": "<session id>" }`, go
through the same space as every client's, one at a time, and are announced with `changed` like
any other write. A conversation held in a project folder of its space is then linked `part-of` the
project of the nearest one, by `{ "kind": "system" }`, also when the folder is added later. One that
is part of something else, or was taken out of its project, is left as it is. `service.status` gives the default space as `capture` while capture runs.

## Sources

A *source* brings things into a space: an *importer* runs once on what the person gives it
(`import.run`), a *connector* keeps running in Knode Service and brings in what is new (a chat
app, a mail store, a messaging API). Every connector is off until the person connects it to a
space. All `sources.*` methods are for people only; `space` is the space's path and `source` the
source's id (`whatsapp`, `apple-mail`...).

| Method | Params | Result |
| --- | --- | --- |
| `sources.list` | `space` | Every source of the space, connectors then importers, as below |
| `sources.status` | `space`?, `source`? | `[{ "space", "name", "sources": [...] }]`: the connectors connected to the space, or with no `space` to every space the service knows that has one |
| `sources.connect` | `space`, `source`, `history`?, `on`?, `by` | The source. Connects it with `history` `from-today` (the default) or `everything`, and turns it on. With `on` `false` it is connected paused: its history and the day it was connected are fixed and `sources.containers` and `sources.exclude` work, but nothing is read until `sources.resume`, so what to leave out can be chosen first (connecting paused a source already connected pauses it). The history is chosen once: asking for another one for a connected source fails with `invalid` |
| `sources.pause` / `sources.resume` | `space`, `source`, `by` | The source, off or on again |
| `sources.exclude` | `space`, `source`, `id`, `name`?, `by` | The source. The chat, channel or folder `id` is never read again; what came from it stays |
| `sources.include` | `space`, `source`, `id`, `by` | The source, reading `id` again from now on |
| `sources.media` | `space`, `source`, `max_mb`?, `by` | The source. The largest photo or file it downloads in this space from its next run, in megabytes (`0` for none), kept as `setting.media_max_mb`; without `max_mb`, the connector's default (Telegram: 20 MB). Larger ones are named in the text as not downloaded. Only sources whose `media` is `true` read it |
| `sources.containers` | `space`, `source` | `[{ "id", "name", "excluded" }]`: the chats, channels or folders the connector has now, to choose what to exclude |

| `sources.run` | `space`, `source` | The source. Runs it now, without waiting for it to finish; for a connector the app runs (`calendar`), sets its `next_run` to now so the app runs it |
| `sources.disconnect` | `space`, `source`, `by` | `true`. Removes its settings and forgets its state on this machine; what it brought in stays. A connector signed in to an account is signed out, and its session forgotten, once no space the service knows has it connected (a space it cannot read counts as having it) |
| `sources.account` | `source` | Whether the connector is signed in to the account it reads, on this machine: `{ "state": "signed-out" }`, `{ "state": "code-sent", "via"? }`, `{ "state": "password-needed", "hint"? }`, `{ "state": "open-browser", "url" }` or `{ "state": "signed-in", "account" }`. `unavailable` for a connector with no account |
| `sources.sign_in` | `source`, `step` | The state after one step of signing in. `step` is `{ "step": "start", "account" }` (a phone number), then `{ "step": "code", "code" }`, then, when the account has one, `{ "step": "password", "password" }`; for `imap` the account (and the server, `you@example.com imap.example.com`) then its app password; for `gmail`, `start` (with the address or `""`) answers `open-browser` and `{ "step": "browser" }` is sent once the person signed in on that page. A wrong step fails with `sign-in`; the session is kept only in the system keychain |
| `sources.sign_out` | `source` | Whether it was signed in. Ends the session with the service and forgets it |
| `sources.contact_names` | `names` | How many it kept. `names` is `{ "<phone number or email address>": "<name>" }`, the names from Contacts that connectors showing people by phone number or email address (`imessage`) use from now on, instead of the ones given before; `{}` forgets them all. Phone numbers are compared in E.164 (`+15550100123`); one without a country code matches the end of one with it (7 digits or more) |

A connector whose status has `"picks": true` (`photos-library`) reads only the containers the
person picks, none until they pick one: its containers show `excluded` `true` unless picked;
`sources.include` (with `name`?) picks one and `sources.exclude` drops it, and its setting keeps
them as `include`. The Photos library names its albums `<library id>/<album id>`, so each
Mac picks its own; picks of another Mac are not listed.

```json
{ "id": "whatsapp", "name": "WhatsApp", "kind": "connector", "reads": "The chats of WhatsApp for Mac",
  "permissions": ["full-disk-access"], "container": "chat", "state": "idle",
  "setting": { "on": true, "history": "from-today", "connected_at": 1763372400000,
               "since": 1763337600000, "exclude": [{ "id": "123@g.us", "name": "Family" }] },
  "last_run": 1763380000000, "last_success": 1763380000000, "last_items": 4, "items": 120,
  "next_run": 1763380300000 }
```

- `kind` is `importer` or `connector`. `permissions` are among `full-disk-access`, `sign-in`,
  `network`, `calendar`, `contacts`, `microphone` and `photos`.
  `media`, when `true`, says the connector downloads photos and files up to a size
  `sources.media` sets (a client shows that choice when connecting it).
- `state` is `importer`, `off` (not connected), `paused`, `unavailable` (connected, but this
  machine has no such connector), `stopped` (`sources` or `capture` is off in `config.toml`),
  `running`, `idle`, `failing` (its last run failed; it tries again later, waiting twice as long
  after each error in a row, up to an hour), `needs-update` (the other app's database changed:
  nothing is written until Knode is updated) or `needs-attention` (a permission or a sign-in is
  missing). `last_error` is `{ "kind", "message", "at" }`, with
  `program` too without Full Disk Access: the app or program macOS wants it for, which started the service. `notice`, when there is one, is
  what the connector said after its last run that went well, such as what it could not bring
  in yet.
- `readiness`, when the connector can tell cheaply (a folder listed or a file opened, never a
  database read, the network or a system prompt), says whether it could read on this machine
  now, connected or not: `{ "state": "ready" }` (it may still need to be signed in),
  `{ "state": "unsupported", "message" }` (this build of Knode cannot use it, such as one built
  without the Google, Slack or Telegram app id) or `{ "state": "blocked", "kind", "message" }`,
  with `kind` as in `last_error`: `permission` without Full Disk Access, `unavailable` when there
  is nothing to read yet (Apple Mail with no account). It is read again at every list, so a
  permission granted shows at the next one. Apps use it to guide the person before connecting.
- Times are milliseconds since 1970. With `from-today`, nothing older than `since`, the start of
  the day it was connected, is brought in.

The settings of a connector are the person's and belong to the space: they are kept in its
`source.<id>` setting, as the JSON of `setting`, and changing them is announced with a `space`
notification (`settings`, `key` `source.<id>`). What a connector did on this machine (where it
stopped, when it ran, its errors) is kept in `$KNODE_HOME/sources/state.json`, which only its
owner can read; it never holds what was read. The cursor is saved only after what was read is
written, and the importers find what they wrote by the service's own ids, so a restart, a lost
state file or a second device running the same connector writes nothing twice.

A connector runs when the files it watches change (a local database and its `-wal`), at its
interval, and when `sources.run` asks. A file event runs it only when the size or modification
time of the files or their `-wal` changed since its last run, so its own reads of them (which
macOS reports as events) do not run it again. macOS reports writes to a file another app keeps
open late, so a connector that watches files is also looked at once a minute, and runs then
when those files changed, or when its last run did not read everything (it ran long enough, it
failed, or it waits for a file the app has not written yet). A pause, an exclusion or a
disconnect made while a connector runs counts from its next batch: a batch read before it is
not written, and nothing of a source disconnected meanwhile is saved. Connectors that read
another app's database read a copy of it, never the live file: a copy made while the app wrote
the database or its `-wal` is made again, and that copy is checked with SQLite's `quick_check`
and not read when it fails (the run fails and is tried again later). Only a file that is not a
database this SQLite reads is reported as `needs-update`; other errors opening the copy fail
the run, which is tried again. They check its tables and columns first. Their writes are made with
the provenance `{ "kind": "system", "actor": "<source id>" }`. Secrets connectors need are kept
in the system credential store (the Keychain on macOS, the Secret Service on Linux), never in a
space, a settings file or a log. Where Linux has no Secret Service, a connector that needs a
secret cannot sign in and says to install one (GNOME Keyring or KeePassXC), unless
`source_secrets_in_files = true` in `config.toml` lets it keep them in a file only its owner can
read in `$KNODE_HOME/agent-keys/`. `sources.containers` does not keep the space locked while the
connector lists its chats, which may take long over the network. `sources = false` in `config.toml` stops every connector; so does `capture = false`, which
stops everything Knode Service brings in by itself.

The `telegram` connector reads Telegram through its official API, as Knode's own client. It is
signed in once with `sources.sign_in`; while the service runs it keeps a connection open and
brings in new messages as they arrive, and when the service starts it catches up from the last
message it brought in of each chat. Messages go through the Telegram Desktop export importer
and find the same `chat` nodes by Telegram's chat id. Chats are excluded by that id (as
`sources.containers` lists them); secret chats never reach the API and are not read. Photos and
files up to 20 MB are attached; larger ones are named in the text. When Telegram asks to wait
(a flood wait), the connector waits up to 10 seconds within a run, and otherwise asks nothing
until the wait is over. A build of Knode without a Telegram app id lists the connector with `readiness`
`unsupported`; signing in fails with `unavailable`.

Knode Service never reads Contacts. The Mac app asks for access when the person wants names in
Messages and gives them with `sources.contact_names`, again when they change. The service keeps
them in memory and in `$KNODE_HOME/sources/contact-names.json`, which only its owner can read, so
they are there after a restart before the app opens; they are never written to a space, except
as the names of people in what a connector brings in. Nodes already brought in keep the names
they had.

The `imap` connector reads any mail account over IMAP with TLS (port 993; never plain text or
`STARTTLS`), signed in with the address and an app password, checked by signing in once. Every
minute it asks each mailbox for its `UIDVALIDITY` and `UIDNEXT` and reads only what is new, from
the last UID read, without marking anything read; a changed `UIDVALIDITY` reads the mailbox
again. On Gmail (`X-GM-EXT-1`) it reads only `All Mail`, with each message's labels as its
folders. Mailboxes are excluded by their name on the server; spam and trash are never read.

The `gmail` connector reads Gmail through the Gmail API after Sign in with Google (OAuth with
PKCE and a loopback redirect to `http://127.0.0.1:<port>`, scope `gmail.readonly`). The first
run lists the messages (from the day it was connected with `from-today`), later runs follow
`users.history.list`; when Google no longer has the history it lists again what arrived from a
day before the last good run, at most 2000 messages. Labels are excluded by their id (`INBOX`,
`Label_12`); spam and trash are never read. A build of Knode without a Google client id
(`KNODE_GOOGLE_CLIENT_ID` when it is built, or at run time) lists the connector with
`readiness` `unsupported`; signing in or running it fails with `unavailable`.

Both write through the mail importer: one `email` node per thread, and a message already in the
space from a Google Takeout `.mbox`, Apple Mail or the other connector is found by its
`Message-ID` and not added again. Their secrets (the app password, the refresh token) are kept
only in the system keychain, and are forgotten when the connector signs out or is disconnected
from the last space that had it.

The `calendar` and `photos-library` connectors are run by the Knode app, not by the service
(see Calendar and Photos library, below).

## Calendar

The calendars of a Mac are reached only through EventKit, which only the app can use. So the
`calendar` connector is *app-driven*: Knode Service lists it with the other connectors
(`permissions` `["calendar"]`, `container` `calendar`), keeps its settings in each space
(`source.calendar`: on, the history, the calendars excluded) and its state on this machine, and
never runs it itself. Instead it asks the app to run it by setting its `next_run` (after a good
run, 15 minutes later; at once after `sources.run` or `calendar.configure`). The app asks each
space what it wants (`calendar.plan`), reads those calendars and days with EventKit, and hands the
events to `calendar.sync`, which writes them with the provenance
`{ "kind": "system", "actor": "calendar" }`. Without calendar access the app says so with
`calendar.fail`, and the source shows `needs-attention`. `sources.containers` lists the calendars
the app last reported with `calendar.calendars`. All `calendar.*` methods are for people only.

| Method | Params | Result |
| --- | --- | --- |
| `calendar.plan` | `space` | `{ "on", "start", "end", "exclude", "attendee_emails", "next_run"? }`: whether to read anything for the space (off when paused or when `sources` or `capture` is off in `config.toml`), the days to read (Unix milliseconds), the ids of the calendars excluded (never read), whether attendees' addresses are written, and when the service asks for the next run. Fails with `invalid` when the source is not connected. |
| `calendar.calendars` | `calendars` (`[{ "id", "name" }]`) | `true`. The calendars this Mac has, for `sources.containers`. Kept in memory. |
| `calendar.sync` | `space`, `calendars`, `start`?, `end`?, `events` | `{ "written": { "created", "updated", "unchanged", "skipped" }, "missing", "source" }`, `source` as `sources.list` shows it. `calendars` are the calendars read for this request (`[{ "id", "name" }]`, never the excluded ones): only their events can be missing. Writes nothing when the source is paused or sources are off. The window is the plan's, narrowed to `start`/`end` when given. `missing` lists the events the space has, of a calendar read and in the window, that are not among `events` (`[{ "key", "external_id", "occurrence"?, "calendar_id" }]`); nothing is marked for them (see below). Records the run (`last_run`, `items`, the cursor `{ "start", "end" }`) and asks for the next one in 15 minutes. |
| `calendar.remove` | `space`, `keys` | `{ "removed", "source" }`. Marks the events with these keys `removed`: those of `missing` the app found gone from their calendar. Events of excluded calendars, events already removed and unknown keys are left alone; nothing is marked when the source is paused or sources are off. Adds the events marked to the run's `items`. |
| `calendar.fail` | `space`, `kind` (`permission`, `unavailable` or `failed`), `message` | The source, with the run failed: `permission` and `unavailable` show `needs-attention`. |
| `calendar.current` | `space`, `at`? (now) | The event happening at `at`, or `null`: a timed event (not all-day, cancelled or removed) that starts at most 10 minutes after `at` and has not ended; one with a call link first, then the one that started closest. `{ "id", "title", "start", "end", "all_day", "calendar"?, "call_link"?, "status", "project"? }`. |
| `calendar.link` | `space`, `id` (a recording or any node), `event`, `project`?, `by` | The event. Links `id` to it `related` and, when `project` is given and the event is part of no project, the event `part-of` it. Fails with `invalid` for a node that is not an event. |
| `calendar.options` | `space` | `{ "days_back", "days_ahead", "attendee_emails" }`: 30, 14 and `false` unless changed. Kept in the space setting `calendar.options` (JSON; absent for the defaults). |
| `calendar.configure` | `space`, `days_back`?, `days_ahead`?, `attendee_emails`?, `by` | The options, after the change. `days_back` is at most 3650, `days_ahead` at most 365. |

An event in `calendar.sync`:

```json
{ "external_id": "040000008200E00074C5B7101A82E008…", "occurrence": 1795510800000,
  "calendar_id": "8F2C…", "calendar": "Work", "title": "Weekly sync",
  "start": 1795510800000, "end": 1795514400000, "all_day": false,
  "location": "Room 3", "url": "https://zoom.us/j/123", "notes": "Agenda…",
  "attendees": [{ "name": "Grace Hopper", "email": "grace@example.com" }], "status": "confirmed" }
```

`external_id` is EventKit's `calendarItemExternalIdentifier`, the same on every device;
`occurrence`, only for an occurrence of a recurring event, is when it was planned to start (it
does not move when that occurrence is moved). `status` is `confirmed`, `tentative` or
`cancelled`.

Each event is one node of kind `event`, found again by its key, `event.key`: `external_id`, then
`@<occurrence>` for an occurrence. Its title is the event's title and the local day it starts,
`Weekly sync (2026-11-24)`; its body says when, where, the call link, who and the calendar, then
the notes, cut at 1500 characters. Its properties: `event.key`, `event.external_id`,
`event.title`, `event.calendar_id`, `event.calendar`, `event.start`, `event.end`, `event.day`
(`YYYY-MM-DD`), `event.all_day`, `event.recurring`, `event.status` (`confirmed`, `tentative`,
`cancelled` or `removed`), `event.location`, `event.call_link` (a Zoom, Google Meet, Teams,
Webex, Whereby, Jitsi, FaceTime or similar link found in the event's link, place or notes),
`event.attendees` and, only when the space asks, `event.attendee_emails` (JSON lists). Attendees
are named; one known only by address is left out unless the space asks for addresses, and one
named like a `person` node of the space is written as a `[[link]]` to it.

Writing the same events again changes nothing; an event that changed is brought in step. Events
outside the window, of excluded calendars, or cancelled before they were ever written are left
out. A cancelled event is marked (`**Cancelled.**` and its status), never deleted. When two events
would have the same title (same title, same day), the later gets `Weekly sync (2026-11-24) 2`,
then ` 3`, so a `[[link]]` finds one node. Events of a calendar excluded or not read are never
changed.

An event the space has, of a calendar read and inside the window, that is no longer among the
events read is either gone from its calendar or was moved outside the window (the window is
checked against where the space last saw it). So `calendar.sync` does not mark it: it lists it in
`missing`, and the app asks EventKit (`calendarItems(withExternalIdentifier:)`, among the
calendars read) whether the event is still there: an event that does not repeat is gone when
there is no such item; an occurrence is gone when its series is gone, or when the series is
there but no occurrence planned at `occurrence` is (neither at its planned time nor detached and
moved elsewhere). The app sends the keys found gone to `calendar.remove`, which marks them
`removed` (`**Removed from the calendar.**`); one that comes back is restored. An event that only
moved is left as it was, and brought in step when the window reaches it again.

The app hands a window over in batches of at most 31 days, each a `calendar.sync` with its own
`start` and `end`, so a request stays well below the 16 MB a line may have; it sends at most the
first 1600 characters of an event's notes (the body keeps 1500).

The window: from `days_back` days before the start of today (with the history `from-today`,
never before the day the source was connected) to `days_ahead` days after the end of today.

## Photos library

The Photos library of a Mac is reached only through PhotoKit, which only the app can use. So the
`photos-library` connector is *app-driven*, like the calendar: Knode Service lists it with the
other connectors (`permissions` `["photos"]`, `container` `album`, `picks` `true`), keeps its
settings in each space (on, the history, the albums picked) and its state on this machine, and
never runs it itself; it asks the app to run it by setting its `next_run` (15 minutes after a run;
at once after `sources.run` or a change of `photos_library.configure`). Only the albums the person
picks are read, none until they pick one. A run of the app, for each space: `photos_library.plan`;
list the identifiers of every asset in the albums picked; ask `photos_library.known` which the
space has; export each new one and hand it to `photos_library.add`; end with
`photos_library.sync`. Everything is written with the provenance
`{ "kind": "system", "actor": "photos-library" }`. All `photos_library.*` methods are for people
only.

Asset and album identifiers mean something only in the library of one Mac, while a space (and the
albums picked in it) can be read on several. So the Knode home of each Mac has a *library id*,
made once (a ULID in `sources/photos-library/library`): every node the library adds keeps it,
albums are reported to `sources.containers` as `<library id>/<album id>` so each Mac picks its
own, and `photos_library.plan` gives only this Mac's picks, by their own identifiers. Only nodes
of this library are found, known and marked. Next to it, `sources/photos-library/<space id>.json`
keeps what the library did in each space on this Mac: the node each asset became, the assets whose
node the person deleted (never added again: tombstones), and the assets that can never be added
(not exported again). Losing it only means those may be tried again.

| Method | Params | Result |
| --- | --- | --- |
| `photos_library.plan` | `space` | `{ "on", "library", "albums", "elsewhere", "since"?, "icloud", "room", "token"?, "next_run"? }`: whether to read anything (off when paused or when `sources` or `capture` is off in `config.toml`), this Mac's library id, the albums picked on this Mac (`[{ "id", "name" }]`, by their PhotoKit identifiers), whether albums are picked only on other Macs (this one reads nothing until the person picks some here), with the history `from-today` the start of the day it was connected (Unix milliseconds; older assets are left out), whether assets kept only in iCloud are downloaded, whether the space is under its soft limit (`storage.check`; when not, nothing new is added), the change token saved by the last run, and when the next run is asked for. Fails with `invalid` when the source is not connected. |
| `photos_library.albums` | `albums` (`[{ "id", "name" }]`) | `true`. The albums this Mac has, for `sources.containers`, named there with the library id. Kept in memory. |
| `photos_library.known` | `space`, `ids` | The identifiers of `ids` not to export, in order: the ones the space holds for this library, the ones whose node the person deleted, and the ones that failed for good. Nodes deleted since the last run become tombstones first. |
| `photos_library.add` | `space`, `asset` | `{ "node", "created", "room" }`: the node (`{ "type": "photo", ... }` as `photos.get`, or `{ "type": "recording", ... }` as `recordings.get`), whether it is new, and whether the space is still under its soft limit. An asset the space holds is returned unchanged. Fails with `invalid` when the source is paused, for an asset taken before the day a `from-today` source was connected, or for an asset whose node the person deleted. A file that is there but cannot be added (`invalid`: too large, not supported) is remembered as failed for good. |
| `photos_library.sync` | `space`, `albums`?, `present`?, `failed`? (`[{ "id", "reason" }]`), `token`?, `added`?, `waiting`?, `held`? | `{ "marked": { "removed", "restored" }, "source" }`. Brings the tombstones up to date and remembers the `failed` assets (exported but never addable: audio still over 100 MB, not supported). With `present` (every identifier in the albums picked now; the app leaves it out unless every album picked was found), marks this library's nodes whose assets are not among them and restores those back. Records the run (`last_items` = `added`, the cursor = `token`) with a notice when assets `waiting` for iCloud, `held` by the soft limit, or failed for good, and asks for the next run in 15 minutes. Marks nothing when the source is paused. |
| `photos_library.fail` | `space`, `kind` (`permission`, `unavailable` or `failed`), `message` | The source, with the run failed: `permission` and `unavailable` show `needs-attention`. |
| `photos_library.options` | `space` | `{ "icloud", "elsewhere" }`: `icloud` is `false` unless changed; `elsewhere` as in the plan. Kept in the space setting `photos_library.icloud` (`on`, else absent). |
| `photos_library.configure` | `space`, `icloud`?, `by` | The options, after the change. |

An asset in `photos_library.add`:

```json
{ "id": "9F983DBA-EC35-42B8-8773-B597CF782EDD/L0/001", "kind": "photo",
  "path": "/private/var/folders/…/IMG_0042.HEIC", "title": "IMG_0042",
  "created_at": 1795510800000, "metadata": { "width": 4032, "height": 3024, "latitude": 40.4, "longitude": -3.7 } }
```

`id` is the asset's PhotoKit `localIdentifier`, stable for a library on one Mac. `kind` is `photo`
(`path` is the original, unchanged, with the photo's `metadata` as in `photos.create`) or `video`
(`path` is the original or, for a video larger than 100 MB, the audio taken from it, with
`original` naming the original, which stays in the library; `duration_ms` is its length, and
`content` (`sha256:<hex>`) the hash of the original, computed by the app while exporting). Paths
are absolute; the app deletes its exports after the call.

A photo becomes a `photo` node (`photos.create`), a video a `recording` node with source `file`
(`recordings.create` with `key` `photos-library:<library id>/<id>`, and `photos_library.content`);
both are read or transcribed on the device like any other. Each keeps `photos_library.id` (the
identifier), `photos_library.library` (the library id) and `photos_library.state` (`present` or
`removed`). Adding the same asset again finds it by its identifier, so nothing is duplicated; an
asset with the same content as a node the library made (a photo by its file's hash, a video by
`content`) is that node, and its identifier is kept as an alias
(`photos_library.alias.<hash>` = `<library id>/<id>`), so a rebuilt library or the same photo on
another Mac adds nothing twice. A photo someone else added is never taken over: the library makes
its own node (the file is stored once). An asset that left the albums read (deleted, taken out of
the album, or an album no longer picked) is marked `removed` in `photos_library.state` only, so
the body, which readings and transcripts rewrite, is never changed for it; it is never deleted,
and one that comes back is restored.

## Sync

Keeps spaces the same on every device of a person, through a carrier that can read nothing. The
service does it in the background: when something changes here, when the carrier has something new,
and again after an error, further apart each time (5 seconds to 5 minutes). Nothing syncs until the
person sets it up, and then only the spaces they add. All `sync.*` methods are for people only.

`sync.json` in the Knode home says the carriers and the spaces of each. The person's secret is only in the
system's credential store, like the keys of [sources](#sources). A carrier is
`{ "kind": "folder", "path" }`, an existing folder all the devices reach, or
`{ "kind": "cloud", "url" }`, a Knode Cloud server. Its address must be `https`, except on this
computer.

A device can have several carriers, such as a folder for the person's own spaces and the server of
a team. Each has an `id`, a worker of its own and its own errors: one that is slow or does not
answer delays no other. A space goes through one of them. All use one recovery phrase, so the person
is the same `account` on every carrier. Where a method takes `carrier`? it is the id of one: with only one
that can do it, it can be left out, and with several it is the error `sync_which_carrier`. `sync.devices`,
`sync.sign_out`, `sync.name` and links to notes count only servers.

| Method | Params | Result |
|---|---|---|
| `sync.status` | none | `{ "account"?, "code"?, "error"?, "carriers", "spaces", "phrase_kept"? }`. `carriers` is empty when sync is not set up; `error` is only for a `sync.json` that cannot be read. `phrase_kept` is true when sync is off and the recovery phrase is still on this device. Each carrier is `{ "id", "kind", "path" or "url", "account", "device", "error"?, "error_kind"?, "links"? }`; its `error` says what keeps all its spaces from syncing, and `links` how many read-only links made on this device work there, as far as it knows. Each space is `{ "id", "space", "carrier", "state", "error"?, "error_kind"?, "role"?, "synced_at"?, "to_send", "waiting", "missing", "lost", "missing_files", "refused"?, "people_waiting", "kept_here", "kept_notes"?, "left_out", "snapshot_refused"? }`, with `state` `waiting`, `syncing`, `up_to_date`, `incomplete` (the round went well, but `missing` updates of other devices have not arrived, `waiting` ones need them, `lost` ones of this device are gone from the carrier and are sent again in a while, or some were refused), `offline` (tried again; changes wait here), `failed`, or `gone` (it does not sync any more: an owner deleted it on the server, `sync_space_deleted`, or the person was taken out, `sync_gone`; `sync.remove` takes it off the list). `refused` says why updates were not applied: a wrong signature, an author who may not write, entries of the log of the space that are being kept back. They are asked for again at once, after an hour, 6 hours and a day, and then only when something new is refused or who is in the space changes. It also names a note that is too large for the carrier. `role` is what the person may do: the copy of a `reader` refuses changes with the kind `read_only_space`. `people_waiting` counts who accepted an invitation and waits to be let in; `kept_here`, updates that nobody else gets because the person may only read the space now. `kept_notes` are `{ "id", "title" }` of notes that someone erased for good on another device and the person had written in: what this device had of each is in Recently Deleted under that id, on this device only, for 30 days. They are listed until `sync.kept_seen`. `left_out` counts things that do not travel because another program wrote something Knode never would, such as a tag with a space. `snapshot_refused` says why the carrier does not take a snapshot; everything else is sent and received anyway. `error_kind` is as `data.kind` of an error, below. |
| `sync.set_up` | `carrier`, `name`?, `invite`? | `{ "phrase"?, "status" }`. Adds a carrier. The first time it makes the account and gives its recovery phrase, 24 words: show it once and never keep it in a file. After that there is no `phrase`, as the carrier uses the same one. When sync is off and a phrase is still on this device (`phrase_kept`), it uses that one and gives it again. Here `carrier` is what to add, not an id. |
| `sync.join` | `carrier`, `phrase`? | The status. Adds a carrier that already knows the person. Without `phrase` it uses the one this device has; another one is refused with `sync_other_phrase` or, when sync is off, `sync_phrase_kept`. |
| `sync.phrase` | none | The recovery phrase, also when sync is off and it is still here. |
| `sync.spaces` | `carrier`? | `[{ "id", "carrier", "name", "role", "waiting"?, "refused"?, "space"?, "error"? }]`: what the carrier has, and where it is on this device. With `waiting`, the person accepted an invitation and nobody has let them in yet: it has no name and no role. With `refused`, they were told no; it is said for 30 days. |
| `sync.add` | `space`, `carrier`? | The status. When the carrier has the space, both are merged. A space that syncs through another carrier is refused with `sync_other_carrier`. |
| `sync.bring` | `id`, `space`, `carrier`? | The status, after making a package at the path `space`. Its content comes after. |
| `sync.remove` | `space` | The status. The content stays here and on the carrier. |
| `sync.now` | none | The status. Tries every space without waiting. |
| `sync.fetch` | `space`, `hash` | Whether the file of an attachment is here now. Files come when they are asked for: until then `attachment.read` fails and `missing_files` counts them. |
| `sync.kept_seen` | `space`, `ids` | The status, without these notes in `kept_notes`: the person was told. They stay in Recently Deleted. |
| `sync.remove_carrier` | `id` | The status, after stopping its spaces and signing this device out of it. The others go on. Content stays here and there. After the last one sync is off and the recovery phrase stays: `phrase_kept`. Links that wait to end are ended first, if the server answers. `links_left`?, only in this answer, is how many links made on this device go on working: nothing here can end them any more, so say it before too, with `links` of the carrier, and offer `share.revoke` for each. |
| `sync.stop` | none | The status, after stopping every carrier, forgetting the recovery phrase, which nothing else does, and signing this device out of the servers. `links_left`? as in `sync.remove_carrier`. |
| `sync.delete_space` | `space`, `name`, `anyway`? | The status, after deleting the space from the server for everyone and for good. Owners only, and `name` must be its name, or it is `team_wrong_name`. Every copy stays on its device. First it brings what this device lacks, which may take long: while something could not come nothing is deleted, `team_files_missing`, unless `anyway` is true. Files the other people never downloaded are lost for them. |
| `sync.delete_account` | `carrier`, `anyway`? | The status, after deleting the account from that server with the spaces only the person is in, leaving those of others, and removing the carrier. Refused with `team_owns_shared`, which names them, while they own a space with other people: pass each on and leave it, or delete it. Copies stay here. First it brings what the spaces here lack: while something could not come it is `team_files_missing`, and while the server has a space of the person that does not sync here, `team_spaces_missing`, which names them. With `anyway` true it goes on. One that failed half way can be called again until it ends. |
| `sync.devices` | `carrier`? | `[{ "id", "name", "created_at", "last_seen_at", "current" }]`: the devices of the person on the server. Times are in seconds since 1970. |
| `sync.sign_out` | `id`, `carrier`? | The devices left. Not for this one, which is `sync.remove_carrier`. A device that is signed out keeps what it has. |
| `sync.name` | `name`?, `carrier`? | The name the others see, after changing it if there is a new one. |

A long round, as the first one, leaves the space free every 300 ms for others to write. `sync.add`,
`sync.remove`, `sync.remove_carrier` and `sync.stop` end the round of that carrier. If one that does not
answer keeps it for 10 seconds, `sync.add` fails and can be tried again; the others do not wait for it.
A `sync.bring` that
ended before anything arrived can be asked for again: it goes on in the same empty package.

There is no call to move a space to another carrier, because its other devices would go on through
the old one without knowing. By hand: wait until every device is up to date with every file here,
`sync.remove` it on all of them, and then `sync.add` it on each through the new carrier.

`sync-copies` in the Knode home tells the packages of
this device from their copies: without it they go on as new devices, and nothing is lost.

An error of these methods has code -32040 and one of these in `data.kind`. For any other code of the
server, `sync_` and the code.

| `data.kind` | What it means, and what to offer |
|---|---|
| `sync_unreachable`, `sync_wait` | The carrier does not answer, or asks to wait. It is tried again. |
| `sync_signed_out` | This device was signed out. Stop sync and join again with the phrase. |
| `sync_unknown_account` | The server has no account for this phrase. |
| `sync_invite_required` | The server only takes people with a code. |
| `sync_wrong_host` | The server goes by another address. |
| `sync_disk_full`, `sync_limit_reached` | The server has no room, or the person used up theirs. |
| `sync_gone` | The space is not there any more, or the person was taken out. Their copy stays: `sync.remove`. |
| `sync_space_deleted` | An owner deleted the space on the server. Copies stay, and it cannot be added there again. |
| `sync_no_carrier` | There is no carrier with that id. |
| `sync_which_carrier` | There are several: say which. |
| `sync_carrier_exists` | This device already uses that carrier. |
| `sync_other_phrase` | This device has another recovery phrase, and all its carriers use one. |
| `sync_phrase_kept` | Sync is off, and this device still has another recovery phrase, maybe the only copy. Leave the phrase out to use it, or write it down and call `sync.stop`. |
| `team_files_missing`, `team_spaces_missing` | Deleting would lose files, changes or whole spaces that are only on the server. Nothing was deleted; `anyway` goes on. |
| `sync_other_carrier` | The space syncs through another carrier. |
| `sync_not_let_in` | The person accepted an invitation, and nobody has let them in. |
| `sync_log` | The server shows a log that breaks the rules or is not the one this device saw. Nothing is taken from it. |
| `sync_update_needed` | A newer Knode made an entry of the log of the space. It waits until Knode is updated here. |
| `sync_key` | A phrase or a key is wrong. |
| `sync` | Anything else; the message says it. |

What arrives is told like any other change: `changed` for nodes and `space` for the name, settings,
folders, kinds of link and views, with the author who made it on the other device.

### Devices

What a person sees of sync between their own devices: one QR to connect another, one list, and a server to
meet at when they have none. `sync.*` goes on as it was and both see the same carriers. All `devices.*`
methods are for people only, and need a service that runs sync. Error kinds are `sync_…` for what sync says and `devices_…` for
the rest.

| Method | Params | Result |
| --- | --- | --- |
| `devices.host` | none | A **host**. Changes nothing. It asks Tailscale, so it may take a second or two |
| `devices.host_start` | `name`? (what others see the person with, the first time), `phrase`? (after `devices_phrase_needed`) | `{ "phrase"?, "host" }`. `phrase` is the recovery phrase when this set sync up for the first time, to show once as that of `sync.set_up`. Runs Knode Cloud here if there is no server, and does nothing when `ready`. **It may take up to two minutes the first time**, while Tailscale gets its certificate, and other requests on the same connection wait: use one of its own. When the server here has accounts and this device has no recovery phrase, as after `sync.stop`, nothing starts and it fails with `devices_phrase_needed`: ask for the 24 words and call it again with `phrase`, which joins as `sync.join` does, or offer `devices.host_clear` |
| `devices.host_stop` | none | The **host**. Takes the address away and stops the one of this computer, also for the next start of the service. What it holds stays, and `devices.host_start` brings it back at the same address |
| `devices.host_clear` | none | The **host**. For who lost the phrase: stops the server of this computer and **deletes all it holds**, for everyone who uses it. The notes of this device stay, and so does the address. Say before that the other devices have to stop sync and be connected again. Only one that Knode runs (`ours`), else `devices_host_external`, and not while this device syncs through it: `devices_host_in_use` |
| `devices.connect` | `spaces` (`[path]`, may be empty), `carrier`? | A **connecting** with `link`, the text of the QR. Adds the spaces to sync first if they are not. Closes the QR that was open before. Without a server, `devices_no_host` |
| `devices.connecting` | `id` | A **connecting**. For either side: ask about once a second, it costs nothing |
| `devices.approve` | `id`, `number`? | A **connecting**. Lets the device in: it gets the person's secret. Only after a person said that both numbers are the same. Give the `number` they saw: with another, `devices_wrong_number` and nothing happens |
| `devices.refuse` | `id` | A **connecting**. Says no, closes the QR, or stops asking on the device that joins. After approving it does nothing |
| `devices.accept` | `id` | A **connecting**. On the device that joins, in `confirming`: these are the person's notes, so set it up. Else `devices_not_confirming` |
| `devices.join` | `link`, `device_name`?, `folder`? | A **connecting**, `asking` from the start. Takes the whole text of the QR or what goes after its `#`. The spaces come to `folder`, or where new spaces go, and into the settings |
| `devices.list` | none | A **list** |
| `devices.remove` | `id` | The **list** left. Signs the device out of the servers that know it by that id. What it has stays on it, and it does not keep out who has the recovery phrase. Not for this one: `devices_this_one` |
| `devices.rename` | `id`, `name` | The **list**. The name stays when the device signs in again |

A **host** is where the devices meet, or would:

```json
{ "kind": "here", "ready": false, "readiness": "tailscale_off", "advice": "Open Tailscale, sign in and …",
  "url": "https://mac.example.ts.net:8443", "carrier": "01K…", "running": false, "ours": true, "error": "…" }
```

- `kind`: `server` is one that sync uses already, and `here` is Knode Cloud on this computer.
- `ready`: a device can be connected now. If not and `readiness` is `ready`, offer `devices.host_start`.
- `readiness`: `ready`, `tailscale_missing`, `tailscale_off`, `tailscale_old`, `no_certificates` (HTTPS is off in the
  tailnet, or Headscale runs it), `no_program` (`knode-cloud` is not here), `no_free_port`, `stopped` (someone
  set Knode Cloud up here by hand and it does not run) or `local_only` (one runs, with an address the other
  devices do not reach) or `server_old` (the server that is used, here or elsewhere, cannot connect devices until it is
  updated; what it does already goes on). `advice`? is one or two sentences for a person. `devices.host_start` fails with
  `devices_` and the same word.
- `url`?, `carrier`?: the address, and the id of the carrier once there is one. `running`: Knode Cloud runs on
  this computer, by Knode or by something else. `ours`: Knode set it up and runs it, on or not. `error`?: what is wrong with it now; it is tried again by itself.

A **connecting** is one device on its way in, from either side:

```json
{ "id": "01K…", "state": "asking", "expires_at": 1798000000, "name": "Ada's phone", "number": "042917",
  "person": "Ada", "person_code": "abcd-efgh-ijkl-mnop", "connected": false }
```

| `state` | With the QR | On the device that joins |
| --- | --- | --- |
| `waiting` | Nobody scanned it yet | |
| `asking` | Show `number` and `name`, what the device calls itself, and ask the person | Show `number`; `name` is the server |
| `confirming` | | The other one said yes, and nothing changed here yet. Show `person`, whose notes come, and `person_code`, the `code` that `sync.status` says on their devices, and ask: anyone can show a QR of their own. Then `devices.accept`, or `devices.refuse`. It waits ten minutes. A device that syncs with that account already skips it |
| `approved` | The person said yes. `connected` when the other one has the answer | `connected` when everything is set up |
| `refused` | The person said no, or it was closed | The other one said no |
| `expired` | Ten minutes went by | The same |
| `failed` | `error` and `error_kind` say why | The same |

On the device that joins, `spaces`? is `[{ "id", "space"?, "error"? }]`: each has its path once it is there, or why it
did not come, and then `sync.bring` tries again. A space that was on this device before, in the settings or a folder of
spaces, is not made again: both are merged where it is. Its content goes on coming, as `sync.status` says. `link` is only
in the answer of `devices.connect`. Whoever has it can ask to come in: show it, and keep it nowhere.

A **list** is `{ "devices": [{ "id", "name", "current", "created_at", "last_seen_at", "servers": [{ "carrier", "id" }] }],
"silent"?: [{ "carrier", "url", "error" }] }`, of every server the person uses. This one is first, then the last seen.
Times are in seconds since 1970. A device has another id on each server, so only this one is known to be the
same on several. `silent` are the servers that did not answer, whose devices are missing.

| `data.kind` | |
| --- | --- |
| `devices_not_a_link`, `devices_newer` | The text is not that of a QR, or is of a newer Knode: update this one |
| `devices_other_account` | This device syncs as someone else already |
| `devices_contested` | Two devices used the same QR, so neither came in |
| `devices_forged`, `devices_bad_answer` | Something in between tried to change what goes through it |
| `devices_expired`, `devices_refused` | As the states |
| `devices_too_many_spaces` | More than 300 at once |
| `devices_old_server` | The server cannot do this yet |
| `devices_not_confirming` | There is nothing to accept |
| `devices_not_connecting`, `devices_not_asking` | No such `id`, or no device waits for an answer there |
| `devices_no_device` | No device has that id |
| `devices_host_failed`, `devices_host_external` | The server of this computer did not start or stop, or something else runs it |
| `devices_phrase_needed` | The server of this computer has the account of the person, and this device forgot its phrase |
| `devices_host_in_use` | This device still syncs through the server that would be emptied |

**The server of this computer.** The service runs the `knode-cloud` program: `KNODE_CLOUD_BIN`, the one next to
`knode`, the one in `Contents/Helpers` of the app, or on `PATH`. It listens on 127.0.0.1, at the first free port from
4747, with its data in the `Knode Cloud` folder next to the Knode home, or inside `KNODE_HOME` when that is
set. `tailscale serve` lets the devices of the tailnet, and nobody else, reach it at the first free port of 8443,
10000 and 443. **Never Funnel**: a port that is open to the internet is not used. Every time the service stops it takes
that port away and ends the program, and both come back when it starts. `devices-host.json` in the Knode
home keeps the ports and the address. Devices sign that address, so it never changes by itself: when it cannot
be had back, `error` says why. If another program, such as launchd, runs a Knode Cloud on that folder, that one
is used with its `public_url`, and the service neither starts nor stops it, nor touches what Tailscale serves, also
when it was Knode who ran it before. `knode-cloud.pid` in the Knode home says which server was the last that Knode started, so that
its own is never taken for one of another program, however long Tailscale or an earlier service takes to end. About once a minute the service looks whether Tailscale still leads to its
own server: it puts that back if it is gone, and takes it away if someone opened it to the internet, which
`error` says.

To try it without Tailscale, give the service `KNODE_CLOUD_LOCAL=1`: the address is then `http://127.0.0.1:<port>`, and
Tailscale is only called if `KNODE_TAILSCALE` names a program.

How the QR works, byte by byte, is in the protocol of Knode Cloud.

### Other people

A space that syncs through a server can have several people. An `owner` does everything, an `admin`
invites and removes editors and readers, an `editor` writes and a `reader` reads. Each device checks
every change of the log that says who is in, and refuses what its author could not do, whatever the
server says. People only, and an agent never does more than its person: in the space of a reader its
grant counts as `read`.

| Method | Params | Result |
|---|---|---|
| `team.people` | `space` | The team: `{ "id", "role", "people": [{ "account", "name", "role"?, "waiting", "you" }] }`. `role` is the person's. Names come from the server and two may be the same; an account is unique. |
| `team.invite` | `space`, `role`, `expires_in`? (seconds; a week) | `{ "link", "invite": { "id", "role", "created_by", "expires_at" }, "capture", "paused_sources"? }`. The link lets one person in, once, and is not kept: it cannot be shown again. `capture` is `off`, `stopped` (conversations were captured into the space, and this first invitation stopped that until the person turns it on again) or `on` (they said yes, and others read what is captured). `paused_sources` are the connectors it paused. |
| `team.invites` | `space` | The invitations nobody has used. |
| `team.cancel_invite` | `space`, `id` | The invitations left. |
| `team.look` | `link` | `{ "server", "invited"? }`, where `invited` is `{ "space", "role", "account", "name", "expires_at" }` with who invites. Without it, this device does not use that server yet: asking it takes an account. |
| `team.accept` | `link`, `name`? | `{ "invited", "phrase"? }`. When this device does not use the server of the link, it needs `name`, opens an account there and adds the carrier. `phrase` is there only if the person had none. The space comes to `sync.spaces`, `waiting` until a device of an owner or an admin lets the guest in. |
| `team.let_in` | `space`, `account`, `role` | The team. For who is still `waiting`: they could not prove that they had the link, so a person decides. |
| `team.refuse` | `space`, `account` | The team. For who is still `waiting`, by an owner or an admin: they see `refused` in `sync.spaces`. They can come back with another invitation. |
| `team.set_role` | `space`, `account`, `role` | The team. |
| `team.remove` | `space`, `account` | The team. What comes next has a new key; what they had, they keep. |
| `team.change_key` | `space` | The team, after making a new key, as when one is missing. Owners and admins. |
| `team.leave` | `space` | The status of sync. The copy stays, does not sync any more and can be changed. |
| `team.pass_ownership` | `space`, `account` | The team. The person stays as an admin. |
| `team.authors` | `space`, `changes` | `[{ "change", "account", "name", "you" }]`: whose signature brought each change. One made here and never sent is not in it. |
| `share.create` | `space`, `id`, `expires_in`? (seconds), `carrier`? | `{ "id", "link" }`: a link that shows the title and the text of one note, as it is now, to whoever has it. The key is after the `#`, which a browser does not send. It is not kept. |
| `share.preview` | `space`, `project`?, `everything`? | `{ "name", "notes", "documents", "document_titles", "others", "left_out", "too_large", "too_long"?, "digest" }`: what `share.create_space` would show now. `notes` counts all of it; `documents` are the imported ones among them, claude.ai projects included, with the titles of the first five, and `others` the conversations, messages and the rest. `too_long` is the title of a note of more than 1,000,000 characters, and no link is made then. `digest` stands for the name and for the id, kind, title and text of all it shows. It asks no server. |
| `share.create_space` | `space`, `project`?, `everything`?, `digest`, `expires_in`?, `carrier`? | `{ "id", "link", "contents" }`: a link that lists the notes of the space, or of a project with the projects inside it, and shows the title and the text of each **as they are now**. What changes later does not show. `digest` is the one `share.preview` answered: if the link would show anything else by now, also another text of the same notes, none is made (`team_contents_changed`). Without `everything` it only has notes, decisions, ideas and projects; `left_out` counts the rest: imported documents, web pages and books (`source`), the projects imported from claude.ai, which have the text of their files (the property `claude-ai.project`), conversations, messages, events, people, photos, recordings and kinds Knode does not know. Canvases never go. Up to 5000 notes and 8 MiB; a note that is too long for its page is `team_note_too_long`, which names it. |
| `share.showing` | `space`, `id` | The links made on this device that show a note now, as items of `share.list`. It asks no server, and knows of no link made elsewhere. |
| `share.list` | `carrier`? | `[{ "id", "carrier", "shows"?, "title"?, "space"?, "node"?, "deleted"?, "over"?, "created_at", "expires_at"?, "unchecked"? }]`. `shows` is `note`, `space` or `project`, and `title` the name of what it shows. Only the device that made a link knows that. `deleted`: something it shows is not in the space any more, nor in one of this device where it was moved, or the space is not where it was, and the link still shows it. `over`: a note it shows was erased for good, here or on another device, so the link is `ending` until the server answers and `ended` after. One that ended stays in the list for 30 days, or until `share.revoke`. `unchecked` says why the server could not be asked: then the list has only the links made on this device, as it knows them, and one may have ended since. With none, it is an error. |
| `share.revoke` | `id`, `carrier`? | The links left. The server deletes its copy. Whoever had opened the link may have kept the text. One leaves the list only when the server says that it has no such link, also one that ended. |

No link carries files, history, properties, dates or who wrote what, nor anything of another space: a
reference to one is only the words of the author. The text is as written, so it may name notes that are not
shared. The server has the size of a link, when it was made and ends, whose it is and which addresses open
it, and cannot tell a note from a space.

Anyone in a space, whatever their role, can make a link that shows all of it. The others in the space are
not told and cannot list or end it. Erasing a note for good ends the links made on this device that show it, also when it had moved to another space of this device and also if the service stopped meanwhile. A link is `ended` only when the server itself says so (`not_found`), not with any other 404;
the other devices of the person end theirs when the erasure reaches them. Those made by other people go on.

Their errors have in `data.kind`: `team_no_teams` (the carrier is a folder), `team_bad_link`,
`team_wrong_space` (the server shows
another space than the link says), `team_already_member`, `team_not_member`, `team_not_waiting`,
`team_not_allowed`, `team_owners_only`, `team_bad_role`, `team_last_owner`, `team_already_owner`,
`team_too_large`, `team_note_too_long`, `team_contents_changed`, `team_nothing_to_share`, `team_wrong_name`, `team_owns_shared`, and `sync_no_invitation` for one that was used, cancelled or has expired.

## Storage

How much room a space takes and what fills it, and its limits. Sizes are computed on the device;
blobs are counted once. All `storage.*` methods are for people only.

| Method | Params | Result |
| --- | --- | --- |
| `storage.summary` | `space`, `top`? (20, at most 200) | `{ "total", "kinds": { "notes", "photos", "videos", "audio", "other", "deleted" }, "nodes", "files", "photos", "recordings", "sources": [{ "actor", "kind", "size", "files" }], "largest": [{ "node", "title", "kind", "name", "size", "media_type", "added_by" }], "limits", "over" }`. `total` is the whole package on disk; `notes` the database (text, history, index) and `sync/`; `photos`, `videos`, `audio` and `other` the attached files by media type; `deleted` the files only deleted nodes use (a purge frees them). `sources` says who attached how much, largest first; `largest` lists the largest files of nodes that are not deleted. `over` is whether `total` is past the soft limit. |
| `storage.check` | `space`, `size` | `{ "total", "after", "warn_at", "warn", "cloud"?, "past_cloud" }`: what the space would take after adding `size` bytes, and whether to ask the person first (`after` is past the soft limit). Cheap, as it runs before every add: `total` here is the blobs (summed from their rows) and the database files, without walking the package. `cloud` is what `storage.cloud` says, as the server last said it (it is asked every 10 minutes): this method waits for no server. `past_cloud` is whether the bytes would not fit there. |
| `storage.cloud` | `space` | `null` when the space goes through no server, or the server is from before it could say. Else `{ "server", "space", "yours", "counts_for_you", "used", "limit"?, "almost_full" }`: `space` is what it takes there, encrypted; `yours`, what this person sent. `used` is what counts against `limit`: all the spaces and links of the account if the space counts for it, `yours` if someone else made the space. No `limit`: whoever runs the server set none. `almost_full` from nine tenths. It asks the server now, and fails as the `sync.*` methods do. |
| `storage.configure` | `space`, `warn_at`?, `by` | The limits after the change. |
| `storage.files` | `space`, `source`? | `[{ "node", "title", "name", "hash", "size", "media_type", "added_by", "has_text", "is_smaller" }]`: the photos, videos and audio of the space's photos and recordings, largest first; with `source`, only those it added. `has_text`: it was read or transcribed. |
| `storage.keep` | `space`, `node`, `name`, `hash`?, `keep` (`smaller` or `text`), `copy`?, `by` | The bytes that will be freed. Keeps `copy` (a smaller file the caller made) in place of the file, or only the text read in it. Fails with `invalid`, changing nothing, when its text was not read yet, the copy is not smaller or the file is not the one with `hash` any more. The file stays in the space for 30 days, listed by `storage.discarded`; no import, agent or property of the node changes that. |
| `storage.restore` | `space`, `node`, `name`, `hash`?, `by` | `true`: the file is back, in place of its smaller copy. `hash` says which when several had that name. Fails with `invalid` once it was freed. |
| `storage.discarded` | `space` | `[{ "node", "title", "name", "hash", "size", "at", "smaller"?, "until" }]`: the files that can still be put back, the last discarded first; `until` is when each is freed. The service counts the days while it runs, one at most each time it looks, so a wrong clock never shortens them; `storage.summary` counts too. |
| `storage.free` | `space`, `by` (a person) | The bytes freed. Every discarded or removed file no node uses goes at once and cannot be put back. |

The limits: `{ "max_file", "warn_at" }`. One file is at most `max_file` (100 MB). A video larger
than that keeps only the audio taken from it, with the original left where it was. `warn_at` is the soft
limit in bytes (the space setting `storage.warn_at`; 10 GB when absent, `0` never warns): past
it, imports ask first and the Photos library adds nothing new. Removing an attachment to make
room is `attachment.remove`, which can be undone.

### Media between devices

- The device that has a file sends it as it is, encrypted, once. A smaller copy is only what a person chose
  with `storage.keep`; nothing is made smaller to send it.
- The other devices get the name, the type and the size of every file with the notes, and its bytes when
  someone opens it (`sync.fetch`). `missing_files` of `sync.status` counts those that are not here. A device
  that lacks a file cannot make it smaller.
- What a person keeps of a file, a smaller copy or only the text, is so on every device.
- Every file counts for the account of whoever made the space, by its encrypted size. An original that was
  replaced or removed still counts on the server: keeping a smaller copy makes room on the devices, not there.
- A file the server does not take, because it is too large or there is no room, stays on its device and is
  tried again. The notes and the other files go on, and `sync.status` says `incomplete` and why in `refused`.

## Remote access

Agents that do not run on this computer (claude.ai, Claude on a phone, ChatGPT, any remote MCP
client) reach the service over HTTP. It is off until the person sets it up. `knode service run`
has it; a service started without it answers `method_not_found` to `remote.*`.

### Over HTTP

The service listens on `127.0.0.1` only (port 47821 unless changed). The person publishes that
port with Tailscale Funnel or another `https` proxy, which must keep the `Host` header and set
`X-Forwarded-For` to the address of the caller. Without that one, all callers share one limit.

| Path | What it is |
| --- | --- |
| `POST /mcp` | The tools of `knode mcp`, over Streamable HTTP. Protocol 2026-07-28, and earlier ones that start with `initialize`. No sessions and no streams for either: `GET` and `DELETE` answer 405. |
| `GET /.well-known/oauth-protected-resource` (also with `/mcp`) | Protected resource metadata (RFC 9728). |
| `GET /.well-known/oauth-authorization-server` | Authorization server metadata (RFC 8414). |
| `GET /authorize`, `GET /authorize/wait` | The page with the code. No scripts, no forms; it cannot be framed. |
| `POST /register` | Dynamic client registration (RFC 7591), for programs without a metadata document. |
| `POST /token` | `authorization_code` and `refresh_token`. |
| `POST /revoke` | Revocation (RFC 7009). A refresh token ends the connection. |

- **Who may ask.** `Host` must be the public address. `Origin`, when sent, must be it too, or
  `https://claude.ai`, `https://claude.com` or `https://chatgpt.com`; no CORS header is ever sent.
  Without a valid token `/mcp` answers 401 before it reads the body.
- **Programs.** `client_id` is the `https` address of a client metadata document, or an id from
  `/register`. Documents are read from public addresses only, over `https`, without following
  redirects, up to 32 KB and 5 seconds, 8 at once, and are kept between 1 minute and 1 hour. One
  without `client_name`, with a shared secret, or that does not take the sign-in `none` is refused.
  `token_endpoint_auth_methods_supported` counts before `token_endpoint_auth_method`, so ChatGPT,
  which prefers `private_key_jwt` and also takes `none`, signs in with `none`. Redirect
  addresses match exactly; only the port of an `http` address on `localhost`, `127.0.0.1` or
  `[::1]` may differ.
- **Sign-in.** PKCE with S256 and public clients only. `resource`, when sent, must be the address
  of `/mcp`. Every answer to the program has `iss`. The scope is `knode`: what an agent may do is
  chosen by the person, space by space.
- **Approval.** The page shows a code of six characters for ten minutes, to the browser that
  started the request and no other. The person types it in Knode. Knode never shows the code, so
  a request the person did not start cannot be approved by accident.
- **Tokens.** An authorization code lasts 1 minute, an access token 30 minutes, a refresh token 60
  days without use. A refresh token works once. A code or refresh token used twice ends the
  connection. Only the SHA-256 of each is kept, in `remote-connections.json` (mode `0600`).
- **Each connection is a new agent**, of kind `remote`, with its own key in the credential store,
  grants and name in the history. The name is `remote-` and the one the program claims, such as
  `remote-claude`, with a number when an agent has or had it. It is chosen and taken in one step,
  and no agent of this computer can have such a name. A key is deleted only when its fingerprint
  is the one of the connection. Its requests go through this protocol with that key, so they are
  checked like those of any agent, and `agents.revoke` puts it out at once.
- **Not for an agent elsewhere:** `attach_file` with `path`, and `setup_guide`, answer with an
  error, because they use the files and the terminal of this computer.
- **The public port** exists only while the service listens behind it. It listens, writes in
  `remote.json` that the port may be public, and then publishes; it takes the port away before it
  stops listening, when it is turned off, when it stops, and when it cannot listen. If Tailscale is
  not there yet, it tries again, waiting up to a minute each time. After a crash the port stays
  public until the next start, or `knode service stop` or `uninstall`, takes it away or listens
  again.
- **Limits.** 64 open connections with requests of approved agents, and 64 others: when one more of
  those comes, the one quiet for longest is closed. 16 agent requests at once, 4 for each connection; 240 a minute
  for each connection; 8 MB for a request to `/mcp` and 16 KB for the others; 10 seconds for the
  headers, 2 for the body of a sign-in request, 9 for all of it and 120 for a tool. Sign-in
  requests are limited by the last address in `X-Forwarded-For` (the /56 of an IPv6 one), except
  those with a token or code Knode gave; 40 may wait at once, 5 from one address, and one that is
  denied or expires leaves its place.
- **Logs.** Nothing about requests, programs, tokens or notes is logged. Reads and refused calls
  are in the access log, as for any agent.

### Methods

All `remote.*` methods are for people only.

| Method | Params | Result |
| --- | --- | --- |
| `remote.status` | | `{ "enabled", "listening", "port", "address", "tailscale", "problem", "waiting" }`. `address` is what an agent is given, or `null` before it is set up. |
| `remote.plan` | `port`? | What Tailscale would do, changing nothing: `{ "readiness", "advice", "program", "public_url", "https_port", "command" }`. `readiness` is `ready`, `not_installed`, `not_running`, `too_old` (before 1.98.9) or `no_free_port`; `advice` says what to do when it is not `ready`. |
| `remote.turn_on` | `port`?, and `tailscale` (the `public_url` of the plan the person agreed to) or `public_url` (of their own proxy) or neither (as before) | The status. Listens first, then runs `tailscale funnel --bg --https=<port>`. Goes back to how it was if any of it fails. Fails, changing nothing, when Tailscale would publish another address. |
| `remote.turn_off` | | The status, only after `tailscale funnel status` showed that nothing public leads to the port. Every request is refused from the start; then it takes away the public ports that lead only to Knode, and stops listening. If Tailscale does not answer, or something else still leads there, it is an error: the service keeps the port, answers 404 on it and tries again. Connections are kept. |
| `remote.requests` | | The requests waiting, newest first: `[{ "id", "name", "site", "returns_to", "returns_to_this_computer", "created_at", "expires_at" }]`. `site` is the host of the metadata document, or `null` when nothing backs the name. The code is never here. |
| `remote.find` | `code` | The request that shows the code, as above. An error when none does. |
| `remote.approve` | `code`, `spaces` (`[{ "space", "level" }]`, `read` or `write`, at least one), `by` | The connection. Makes the agent, its key and its grants, or nothing if any of it fails. |
| `remote.deny` | `request` | `{}` |
| `remote.deny_all` | | `{ "denied" }`: how many requests were waiting and are refused now. |
| `remote.connections` | | `[{ "id", "agent", "name", "site", "returns_to", "created_at", "last_used_at", "finished", "spaces" }]`, newest first. |
| `remote.revoke` | `connection` (its id or agent), `by` | `{}`. Its tokens and key stop working at once. |

The settings are in `remote.json`: `enabled`, `port`, `public_url` and what was set up in Tailscale,
with `active` while the port may be public. When that file or `remote-connections.json` cannot be
read, nothing listens and the methods say so, but the public port is still taken away; the file is
not written over.

## Search

`search` finds nodes by words (full-text search), by meaning, or both ranked together with
reciprocal rank fusion, as section 19 of the
[.knode specification](https://github.com/knodemd/format) describes. `mode` picks one: `words`,
`meaning` or `hybrid`, the default. Each hit is
`{ "node", "snippet", "score", "word_rank", "meaning_rank" }`: the node summary, the text around
the words found (matches in `**bold**`) or the start of its nearest passage, the fusion score
(higher is better) and its place in the words and meaning lists, from 1, or `null` when it is
not in one. A hit in the meaning list also has `distance`, the cosine distance of its nearest
passage to the query (0 to 2, lower is closer). Scores come from the ranks in one space: to merge
the results of several, rank their hits by `distance` first (`knode_format::merge_spaces`), as
the MCP server does. In `hybrid`, the score of a transcript (a node of kind `conversation`, `chat` or
`email`) is halved, so a long transcript that matches in passing comes after the short note that
answers the query.

Search by meaning runs on this machine, with a small embedding model
(`multilingual-e5-small`, about 490 MB, around 100 languages). Nothing is sent anywhere:

- **The model** is downloaded once, in the background, into `$KNODE_HOME/models`, the first time
  there is something to index, and each file is checked against its SHA-256. It is loaded when
  there is work or a search, and let go after ten minutes without either.
- **Indexing** runs in the background for each open space: after it opens, and a couple of
  seconds after each change. The model runs without holding the space, so writes never wait
  for it; a node that changed meanwhile is indexed again. It pauses while the machine runs on
  battery, unless `index.run` asks for it.
- **`embeddings = "off"`** in `config.toml` (or the environment variable `KNODE_EMBEDDINGS=off`)
  turns it off: nothing is downloaded or indexed, and `search` is by words. Vectors already
  stored stay in the space. It is on when left out.
- **Fallback.** When meaning cannot be used yet (the model is downloading, the space is not
  indexed yet, it is off, or this build has no search by meaning), `meaning` and `hybrid` run as
  `words`, the result's `mode` says `words` and `note` says why. When some nodes are not indexed
  yet, `hybrid` finds them by words only and `note` says how many.
- **Builds.** Search by meaning is the `semantic` feature of `knode-service`, on by default. Without
  it, search is by words.

`index.status` answers:

```json
{ "available": true, "enabled": true, "running": true,
  "model": { "name": "multilingual-e5-small", "state": "downloading",
             "downloaded": 120000000, "size": 487724985 },
  "paused": "on battery",
  "spaces": [ { "space": "/Users/ada/Knode/Work.knode", "nodes": 1200, "waiting": 300,
                "indexing": true } ] }
```

- `available`: whether this build can search by meaning. `enabled`: `embeddings` in
  `config.toml`. `running`: whether this service indexes at all.
- `model.state`: `unavailable`, `missing`, `downloading`, `downloaded`, `loading`, `ready` or
  `failed` (with `error`; it is tried again ten minutes later, or at once with `index.run`).
- `paused`, when indexing waits, says why.
- Each open space: its `nodes`, how many are `waiting` to be indexed, whether it is `indexing`
  now or soon, and the `error` of its last run, if any.

## Errors

Errors are JSON-RPC error objects. `message` is written for people; `data.kind` is a stable name to
match on.

| Code | `data.kind` | Meaning |
| --- | --- | --- |
| -32700 | | The line is not valid JSON. The answer has `"id": null`. |
| -32600 | | Not a valid JSON-RPC 2.0 request, or a batch. |
| -32601 | | No method has this name. |
| -32602 | `invalid_params` | Params missing or of the wrong type, a bad node id, or a relative `space` path. |
| -32603 | | Something went wrong inside the service, or it is stopping. |
| -32001 | `not_found` | No node, or no change, has this id. |
| -32002 | `not_a_space` | The path is not a `.knode` package. |
| -32003 | `already_exists` | A space already exists at this path. |
| -32004 | `invalid` | A value breaks a rule of the format, such as an empty title or a bad kind. |
| -32005 | `unsupported` | The space was written by a newer version of Knode, or its files do not agree. |
| -32006 | `storage` | The files of the space could not be read or written. |
| -32010 | `unauthenticated` | The connection has not authenticated, or its key is unknown or was revoked. |
| -32011 | `forbidden` | An agent wrote where it may only read, or called a method for people only. |
| -32020 | `cannot_undo` | The change is not one that is undone (settings, folders, agents and grants are changed again instead), or the versions it needs were purged. |
| -32021 | `already_undone` | The change was already undone; `data.undone_by` is the undo. Undo that change to redo it. |
| -32022 | `undo_conflict` | Later changes touched what the change touched; `data.later` lists their ids. Send `force` to overwrite them, only after the person confirms. |
| -32024 | `folder` | A folder of Markdown files, a data export or a file to import could not be read or written, or a web page could not be fetched. |
| -32025 | `no_access` | macOS keeps Knode Service from reading another app's notes (Apple Notes, Bear). The message says how to turn on Full Disk Access for the app that runs Knode, or to import an export instead. |
| -32030 | `unknown_version` | An edit was based on a version of a document the service does not have. Open it again with `doc.open`. |
| -32031 | `missing_history` | Loro updates depend on edits the document does not have yet. Send them from an earlier version. |
| -32040 | `sync`, `sync_unreachable`, `sync_unknown_account`, `sync_key`, `sync_log`, `sync_update_needed` | Sync is not set up, or its carrier cannot be reached or said no; the recovery phrase or a key is wrong; or the log that says who is in the space cannot be believed. |

```json
{"jsonrpc":"2.0","id":7,"error":{"code":-32001,"message":"node 01K83N6V4W5D2XQJ0Y7RZ9T1AB not found","data":{"kind":"not_found"}}}
```

## Starting the service

- `knode service run` runs it in the foreground. If a service is already running in the same
  Knode home it says so and exits successfully.
- `knode service start` starts it in the background, and every `knode` command that uses a space
  (including `knode mcp`) does the same when it is not running. A service started this way writes
  its messages to `$KNODE_HOME/service.log`.
- `knode service stop` stops it, however it was started; `knode service status` shows its
  version, process id, open spaces, clients and capture.
- `knode service install` starts it at login and now: on macOS with a launch agent,
  `~/Library/LaunchAgents/md.knode.service.plist`, loaded with `launchctl bootstrap`; on Linux
  with a systemd user unit, `knode.service`, enabled with `systemctl --user enable --now`. The
  service is started again if it crashes, but not after `knode service stop`.
  `knode service uninstall` undoes it.

-- Schema version 6: what a device keeps to sync a space with the person's other devices.
-- Empty until sync is set up for the space; the triggers do nothing before that.

-- Small values: `device` (this device's id, present only when sync is set up), `clock`, `seq`...
CREATE TABLE sync_state (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- Every device that ever wrote, and the last of its updates applied here.
CREATE TABLE sync_devices (
    id      INTEGER PRIMARY KEY,
    device  TEXT NOT NULL UNIQUE,
    applied INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Last-writer-wins values. A NULL value is a removal.
CREATE TABLE sync_fields (
    entity TEXT NOT NULL,
    id     TEXT NOT NULL,
    field  TEXT NOT NULL,
    value  TEXT,
    clock  INTEGER NOT NULL,
    device INTEGER NOT NULL REFERENCES sync_devices (id),
    PRIMARY KEY (entity, id, field)
) STRICT, WITHOUT ROWID;

-- Sets. A member is present while some device's last add is newer than the add of that device
-- the removals had seen.
CREATE TABLE sync_members (
    entity  TEXT NOT NULL,
    id      TEXT NOT NULL,
    member  TEXT NOT NULL,
    device  INTEGER NOT NULL REFERENCES sync_devices (id),
    added   INTEGER NOT NULL DEFAULT 0,
    removed INTEGER NOT NULL DEFAULT 0,
    value   TEXT,
    PRIMARY KEY (entity, id, member, device)
) STRICT, WITHOUT ROWID;

CREATE INDEX sync_members_target ON sync_members (substr(member, -26)) WHERE entity = 'link';

-- The Loro document of each node's body, kept after the node is deleted. `clock` and `device`
-- name the document: two devices that start one each for the same node keep the newest.
CREATE TABLE sync_docs (
    node_id TEXT PRIMARY KEY NOT NULL,
    clock   INTEGER NOT NULL,
    device  INTEGER NOT NULL REFERENCES sync_devices (id),
    doc     BLOB NOT NULL
) STRICT;

-- What changed here since the last capture.
CREATE TABLE sync_dirty (
    entity TEXT NOT NULL,
    id     TEXT NOT NULL,
    PRIMARY KEY (entity, id)
) STRICT, WITHOUT ROWID;

-- The name every device knows a change by.
CREATE TABLE sync_changes (
    uid       TEXT PRIMARY KEY NOT NULL,
    change_id INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

-- Sealed updates of this device no carrier has taken yet.
CREATE TABLE sync_outbox (
    seq       INTEGER PRIMARY KEY,
    epoch     INTEGER NOT NULL,
    ct        BLOB NOT NULL,
    signature BLOB NOT NULL
) STRICT;

-- Verified updates waiting for another one that has not arrived.
CREATE TABLE sync_inbox (
    device  TEXT NOT NULL,
    seq     INTEGER NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (device, seq)
) STRICT;

-- Blobs a carrier is known to have.
CREATE TABLE sync_blobs (
    hash TEXT PRIMARY KEY NOT NULL
) STRICT, WITHOUT ROWID;

-- The conflict clause of the statement that fires a trigger replaces the one inside it, so these
-- look before they insert instead of using OR IGNORE.
CREATE TRIGGER sync_nodes_insert AFTER INSERT ON nodes
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', new.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = new.title_key);
END;

CREATE TRIGGER sync_nodes_update AFTER UPDATE ON nodes
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.id);
END;

CREATE TRIGGER sync_nodes_rename AFTER UPDATE OF title_key, kind, created_at ON nodes
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', old.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = old.title_key);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', new.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = new.title_key);
END;

CREATE TRIGGER sync_nodes_delete AFTER DELETE ON nodes
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', old.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = old.title_key);
END;

CREATE TRIGGER sync_tags_insert AFTER INSERT ON tags
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_tags_update AFTER UPDATE ON tags
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_tags_delete AFTER DELETE ON tags
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_attachments_insert AFTER INSERT ON attachments
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_attachments_update AFTER UPDATE ON attachments
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_attachments_delete AFTER DELETE ON attachments
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_folders_insert AFTER INSERT ON folders
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = new.id);
END;

CREATE TRIGGER sync_folders_update AFTER UPDATE ON folders
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = new.id);
END;

CREATE TRIGGER sync_folders_delete AFTER DELETE ON folders
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = old.id);
END;

CREATE TRIGGER sync_settings_insert AFTER INSERT ON settings
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', new.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = new.key);
END;

CREATE TRIGGER sync_settings_update AFTER UPDATE ON settings
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', old.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = old.key);
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', new.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = new.key);
END;

CREATE TRIGGER sync_settings_delete AFTER DELETE ON settings
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', old.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = old.key);
END;

CREATE TRIGGER sync_link_kinds_insert AFTER INSERT ON link_kinds
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', new.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = new.kind);
END;

CREATE TRIGGER sync_link_kinds_update AFTER UPDATE ON link_kinds
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', old.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = old.kind);
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', new.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = new.kind);
END;

CREATE TRIGGER sync_link_kinds_delete AFTER DELETE ON link_kinds
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', old.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = old.kind);
END;

CREATE TRIGGER sync_views_insert AFTER INSERT ON views
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.id);
END;

CREATE TRIGGER sync_views_update AFTER UPDATE ON views
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.id);
END;

CREATE TRIGGER sync_views_delete AFTER DELETE ON views
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.id);
END;

CREATE TRIGGER sync_positions_insert AFTER INSERT ON positions
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_positions_update AFTER UPDATE ON positions
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_positions_delete AFTER DELETE ON positions
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
END;

CREATE TRIGGER sync_view_groups_insert AFTER INSERT ON view_groups
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_view_groups_update AFTER UPDATE ON view_groups
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_view_groups_delete AFTER DELETE ON view_groups
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
END;

CREATE TRIGGER sync_properties_insert AFTER INSERT ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_properties_update AFTER UPDATE ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_properties_delete AFTER DELETE ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_paths_insert AFTER INSERT ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND new.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', new.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = new.value);
END;

CREATE TRIGGER sync_paths_update AFTER UPDATE ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND new.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', old.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = old.value);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', new.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = new.value);
END;

CREATE TRIGGER sync_paths_delete AFTER DELETE ON properties
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND old.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', old.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = old.value);
END;

CREATE TRIGGER sync_links_insert AFTER INSERT ON links
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND new.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', new.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = new.source_id);
END;

CREATE TRIGGER sync_links_update AFTER UPDATE ON links
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND new.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', old.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = old.source_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'link', new.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = new.source_id);
END;

CREATE TRIGGER sync_links_delete AFTER DELETE ON links
WHEN EXISTS (SELECT 1 FROM sync_state WHERE key = 'device') AND old.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', old.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = old.source_id);
END;

CREATE INDEX sync_changes_change ON sync_changes (change_id);

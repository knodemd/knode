-- Note every row that changes, whoever writes it. Made when sync is set up for a space and dropped
-- when it stops, so a space that does not sync does no extra work.
--
-- The conflict clause of the statement that fires a trigger replaces the one inside it, so these
-- look before they insert instead of using OR IGNORE.
CREATE TRIGGER sync_nodes_insert AFTER INSERT ON nodes BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', new.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = new.title_key);
END;

CREATE TRIGGER sync_nodes_update AFTER UPDATE ON nodes BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.id);
END;

CREATE TRIGGER sync_nodes_rename AFTER UPDATE OF title_key, kind, created_at ON nodes BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', old.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = old.title_key);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', new.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = new.title_key);
END;

CREATE TRIGGER sync_nodes_delete AFTER DELETE ON nodes BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'key', old.title_key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'key' AND id = old.title_key);
END;

CREATE TRIGGER sync_tags_insert AFTER INSERT ON tags BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_tags_update AFTER UPDATE ON tags BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_tags_delete AFTER DELETE ON tags BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_attachments_insert AFTER INSERT ON attachments BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_attachments_update AFTER UPDATE ON attachments BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_attachments_delete AFTER DELETE ON attachments BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_folders_insert AFTER INSERT ON folders BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = new.id);
END;

CREATE TRIGGER sync_folders_update AFTER UPDATE ON folders BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = new.id);
END;

CREATE TRIGGER sync_folders_delete AFTER DELETE ON folders BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'folder', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'folder' AND id = old.id);
END;

CREATE TRIGGER sync_settings_insert AFTER INSERT ON settings BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', new.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = new.key);
END;

CREATE TRIGGER sync_settings_update AFTER UPDATE ON settings BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', old.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = old.key);
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', new.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = new.key);
END;

CREATE TRIGGER sync_settings_delete AFTER DELETE ON settings BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'setting', old.key
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'setting' AND id = old.key);
END;

CREATE TRIGGER sync_link_kinds_insert AFTER INSERT ON link_kinds BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', new.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = new.kind);
END;

CREATE TRIGGER sync_link_kinds_update AFTER UPDATE ON link_kinds BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', old.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = old.kind);
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', new.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = new.kind);
END;

CREATE TRIGGER sync_link_kinds_delete AFTER DELETE ON link_kinds BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link_kind', old.kind
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link_kind' AND id = old.kind);
END;

CREATE TRIGGER sync_views_insert AFTER INSERT ON views BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.id);
END;

CREATE TRIGGER sync_views_update AFTER UPDATE ON views BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.id);
END;

CREATE TRIGGER sync_views_delete AFTER DELETE ON views BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.id);
END;

CREATE TRIGGER sync_positions_insert AFTER INSERT ON positions BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_positions_update AFTER UPDATE ON positions BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_positions_delete AFTER DELETE ON positions BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
END;

CREATE TRIGGER sync_view_groups_insert AFTER INSERT ON view_groups BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_view_groups_update AFTER UPDATE ON view_groups BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'view', new.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = new.view_id);
END;

CREATE TRIGGER sync_view_groups_delete AFTER DELETE ON view_groups BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'view', old.view_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'view' AND id = old.view_id);
END;

CREATE TRIGGER sync_properties_insert AFTER INSERT ON properties BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_properties_update AFTER UPDATE ON properties BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'node', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = new.node_id);
END;

CREATE TRIGGER sync_properties_delete AFTER DELETE ON properties BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'node', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'node' AND id = old.node_id);
END;

CREATE TRIGGER sync_paths_insert AFTER INSERT ON properties
WHEN new.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', new.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = new.value);
END;

CREATE TRIGGER sync_paths_update AFTER UPDATE ON properties
WHEN new.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', new.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = new.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', old.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = old.value);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', new.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = new.value);
END;

CREATE TRIGGER sync_paths_delete AFTER DELETE ON properties
WHEN old.key = 'markdown.path' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'name', old.node_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'name' AND id = old.node_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'path', old.value
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'path' AND id = old.value);
END;

CREATE TRIGGER sync_links_insert AFTER INSERT ON links
WHEN new.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', new.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = new.source_id);
END;

CREATE TRIGGER sync_links_update AFTER UPDATE ON links
WHEN new.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', old.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = old.source_id);
    INSERT INTO sync_dirty (entity, id) SELECT 'link', new.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = new.source_id);
END;

CREATE TRIGGER sync_links_delete AFTER DELETE ON links
WHEN old.kind <> 'mentions' BEGIN
    INSERT INTO sync_dirty (entity, id) SELECT 'link', old.source_id
    WHERE NOT EXISTS (SELECT 1 FROM sync_dirty WHERE entity = 'link' AND id = old.source_id);
END;

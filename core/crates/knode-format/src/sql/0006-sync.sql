-- Schema version 6: what a device keeps to sync a space with the person's other devices.
-- Empty until sync is set up for the space, which also makes the triggers of sync-triggers.sql.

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

-- The Loro documents of each node's body, kept after the node is deleted. `clock` and `device`
-- name a document. A node has more than one only when two copies of it were written apart before
-- they met: its text is that of the one edited last.
CREATE TABLE sync_docs (
    node_id TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    device  INTEGER NOT NULL REFERENCES sync_devices (id),
    edited  INTEGER NOT NULL,
    doc     BLOB NOT NULL,
    -- What proves that someone saw what this device wrote in it, as a JSON list of versions of
    -- documents, `[clock, device, version]`: any of them does. NULL when it wrote nothing.
    own     TEXT,
    PRIMARY KEY (node_id, clock, device)
) STRICT;

-- The version of each document this device last put on screen, and in which order. It stays when
-- sync stops: a document has the same name when it starts again.
CREATE TABLE sync_shown (
    node_id TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    device  INTEGER NOT NULL REFERENCES sync_devices (id),
    version TEXT NOT NULL,
    n       INTEGER NOT NULL,
    PRIMARY KEY (node_id, clock, device)
) STRICT, WITHOUT ROWID;

-- Texts this device wrote in a note that may be in no document here, from when it stopped syncing
-- or from before it began. A purge that had not seen one leaves it as a note of its author.
CREATE TABLE sync_texts (
    n       INTEGER PRIMARY KEY,
    node_id TEXT NOT NULL,
    title   TEXT NOT NULL,
    -- One of the two: the text, or the document that has it.
    body    TEXT,
    doc     BLOB,
    by      INTEGER NOT NULL REFERENCES provenance (id),
    -- As in sync_docs.
    own     TEXT NOT NULL
) STRICT;

CREATE INDEX sync_texts_node ON sync_texts (node_id);

-- What the space had before sync and is not in the replicated state yet.
CREATE TABLE sync_base (
    n      INTEGER PRIMARY KEY,
    entity TEXT NOT NULL,
    id     TEXT NOT NULL,
    UNIQUE (entity, id)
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

CREATE INDEX sync_changes_change ON sync_changes (change_id);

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

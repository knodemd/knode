-- Schema version 6: what a device keeps to sync a space with the person's other devices.
-- Empty until sync is set up for the space, which also makes the triggers of sync-triggers.sql.

-- Small values: `device` (this device's id, present only when sync is set up), `clock`, `seq`...
CREATE TABLE sync_state (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- A space of before this version did not write over what it deleted: the first note erased for good
-- compacts the database, which leaves nothing of it.
INSERT INTO sync_state (key, value) SELECT 'residue', '1' WHERE EXISTS (SELECT 1 FROM changes);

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
    PRIMARY KEY (node_id, clock, device)
) STRICT;

-- The documents of each note as they were when sync stopped, until the note goes in again: what
-- was written since is an edit of them.
CREATE TABLE sync_left (
    node_id TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    device  INTEGER NOT NULL REFERENCES sync_devices (id),
    edited  INTEGER NOT NULL,
    doc     BLOB NOT NULL,
    PRIMARY KEY (node_id, clock, device)
) STRICT;

-- The documents as they were before they got other names for what a server lost: if it has it all
-- after all, from a newer backup, those names go away. `ends` is how far each peer went in the
-- document with the new names.
CREATE TABLE sync_unnamed (
    node_id TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    device  TEXT NOT NULL,
    ends    BLOB NOT NULL,
    doc     BLOB NOT NULL,
    PRIMARY KEY (node_id, clock, device)
) STRICT;

-- The deleted notes that are the copy this device had of one erased for good on another. They are
-- of this device only, whether it syncs or not. `at` is when the news came, and `unseen` whether
-- the person wrote in it and has still to be told.
CREATE TABLE sync_aside (
    node_id TEXT PRIMARY KEY NOT NULL,
    at      INTEGER NOT NULL,
    unseen  INTEGER NOT NULL,
    waited  INTEGER NOT NULL,
    counted INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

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

-- Changes of texts that build on others that are not here, taken out of an update so the rest of it
-- could be applied. `clock` and `device` name the document, `signer` is the device that sent them,
-- `seq` is the number of its update and `at` is when they came. `due` says that the document changed
-- since they were tried.
CREATE TABLE sync_held (
    n       INTEGER PRIMARY KEY,
    signer  TEXT NOT NULL,
    seq     INTEGER NOT NULL DEFAULT 0,
    node_id TEXT NOT NULL,
    clock   INTEGER NOT NULL,
    device  TEXT NOT NULL,
    edited  INTEGER NOT NULL,
    data    BLOB NOT NULL,
    at      INTEGER NOT NULL,
    due     INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE INDEX sync_held_node ON sync_held (node_id);
CREATE INDEX sync_held_signer ON sync_held (signer);
CREATE INDEX sync_held_at ON sync_held (at);
CREATE INDEX sync_held_due ON sync_held (n) WHERE due = 1;

-- Blobs a carrier is known to have.
CREATE TABLE sync_blobs (
    hash TEXT PRIMARY KEY NOT NULL
) STRICT, WITHOUT ROWID;

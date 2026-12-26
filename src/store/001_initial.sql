-- Embedded migration. Store::open runs this only on an empty database, inside
-- BEGIN IMMEDIATE. An interrupted initialization rolls back as one unit.
CREATE TABLE requests (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    collection   TEXT NOT NULL,
    method       TEXT NOT NULL,
    url          TEXT NOT NULL,
    request_json TEXT NOT NULL
) STRICT;

CREATE INDEX requests_by_collection ON requests (collection, id);

CREATE TABLE environments (
    name           TEXT PRIMARY KEY,
    variables_json TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- History is a snapshot. Editing or deleting a saved request or environment
-- must not change an earlier run. IDs are never reused, even after clearing.
CREATE TABLE runs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    request_id    INTEGER,
    started_ms    INTEGER NOT NULL,
    environment   TEXT,
    name          TEXT NOT NULL,
    method        TEXT NOT NULL,
    url           TEXT NOT NULL,
    status        INTEGER,
    passed        INTEGER NOT NULL CHECK (passed IN (0, 1)),
    elapsed_ms    INTEGER NOT NULL CHECK (elapsed_ms >= 0),
    request_json  TEXT NOT NULL,
    sent_json     TEXT NOT NULL,
    response_json TEXT NOT NULL
) STRICT;

PRAGMA application_id = 0x41505459; -- APTY
PRAGMA user_version = 1;

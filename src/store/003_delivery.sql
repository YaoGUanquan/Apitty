-- Upgrade from 002 within Store::open's immediate transaction. Existing history stays intact.
CREATE TABLE revisions (
    kind TEXT NOT NULL, item_key TEXT NOT NULL, version INTEGER NOT NULL CHECK(version>0),
    created_ms INTEGER NOT NULL, name TEXT NOT NULL, data_json TEXT NOT NULL,
    PRIMARY KEY(kind,item_key,version)
) STRICT, WITHOUT ROWID;

-- Keep a small receipt even if the user expires evidence: a retry must never resend writes.
CREATE TABLE deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT, execution TEXT UNIQUE NOT NULL, stamp TEXT NOT NULL,
    created_ms INTEGER NOT NULL, build TEXT NOT NULL, environment TEXT NOT NULL, plan TEXT NOT NULL,
    state TEXT NOT NULL, cancelled INTEGER NOT NULL DEFAULT 0, pinned INTEGER NOT NULL DEFAULT 0,
    meta TEXT NOT NULL, bytes INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX deliveries_retention ON deliveries(pinned,created_ms) WHERE state <> 'expired';
CREATE TABLE evidence (
    delivery_id INTEGER NOT NULL REFERENCES deliveries(id), ordinal INTEGER NOT NULL,
    case_id TEXT NOT NULL, endpoint TEXT NOT NULL, status TEXT NOT NULL, data_json TEXT NOT NULL,
    PRIMARY KEY(delivery_id,ordinal), UNIQUE(delivery_id,case_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX evidence_lookup ON evidence(case_id,delivery_id);
PRAGMA user_version = 3;

-- Applied atomically by Store::open after 001. No changes to user requests or runs.
CREATE TABLE settings (
    name TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE test_reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK(kind IN ('load','cases','coverage','whitebox')),
    created_ms INTEGER NOT NULL,
    title TEXT NOT NULL,
    passed INTEGER NOT NULL CHECK(passed IN (0,1)),
    result_json TEXT NOT NULL
) STRICT;
PRAGMA user_version = 2;

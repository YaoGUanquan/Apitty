//! All runtime statements. Summary queries deliberately omit the JSON payloads.

pub const APPLICATION_ID: &str = "PRAGMA application_id";
pub const VERSION: &str = "PRAGMA user_version";
pub const EMPTY: &str = "SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)";
pub const INITIALIZE: &str = include_str!("001_initial.sql");

pub const INSERT_REQUEST: &str = "
    INSERT INTO requests (name, collection, method, url, request_json)
    VALUES (?1, ?2, ?3, ?4, ?5)";
pub const UPDATE_REQUEST: &str = "
    UPDATE requests
       SET name = ?1, collection = ?2, method = ?3, url = ?4, request_json = ?5
     WHERE id = ?6";
pub const GET_REQUEST: &str = "SELECT request_json FROM requests WHERE id = ?1";
pub const REQUESTS: &str = "
    SELECT id, name, collection, method, url
      FROM requests WHERE id <= ?1 ORDER BY id DESC LIMIT ?2";
// Fetch one beyond the 50-request limit so an oversized batch is rejected in full.
pub const COLLECTION: &str =
    "SELECT id, request_json FROM requests WHERE collection = ?1 ORDER BY id ASC LIMIT 51";
pub const DELETE_REQUEST: &str = "DELETE FROM requests WHERE id = ?1";

pub const SAVE_ENV: &str = "
    INSERT INTO environments (name, variables_json) VALUES (?1, ?2)
    ON CONFLICT (name) DO UPDATE SET variables_json = excluded.variables_json";
pub const GET_ENV: &str = "SELECT name, variables_json FROM environments WHERE name = ?1";
pub const ENVS: &str =
    "SELECT name, variables_json FROM environments WHERE name > ?1 ORDER BY name LIMIT ?2";
pub const DELETE_ENV: &str = "DELETE FROM environments WHERE name = ?1";

pub const INSERT_RUN: &str = "
    INSERT INTO runs (request_id, started_ms, environment, name, method, url, status,
                      passed, elapsed_ms, request_json, sent_json, response_json)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
pub const TRIM_RUNS: &str = "
    DELETE FROM runs WHERE id <= (SELECT id FROM runs ORDER BY id DESC LIMIT 1 OFFSET ?1)";
pub const GET_RUN: &str = "
    SELECT request_id, started_ms, environment, request_json, sent_json, response_json
      FROM runs WHERE id = ?1";
pub const HISTORY: &str = "
    SELECT id, request_id, started_ms, name, method, url, status, passed, elapsed_ms
      FROM runs WHERE id <= ?1 ORDER BY id DESC LIMIT ?2";
pub const CLEAR_HISTORY: &str = "DELETE FROM runs";

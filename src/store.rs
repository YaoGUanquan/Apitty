//! File-backed storage shared by the desktop, HTTP and stdio processes.
//! Each operation borrows a connection, never a cached result or transaction.

mod deletion;
pub mod library;
mod reports;
mod revisions;
mod sql;
#[cfg(test)]
mod tests;

use crate::model::{Environment, Request, RequestSummary, Run, RunSummary, SavedRequest};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, Row, Statement, Transaction, TransactionBehavior, params};
use std::fs::{File, TryLockError};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HISTORY_CAP: usize = 500;
const MAX_IDLE_CONNECTIONS: usize = 4;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

fn max_id_before(before: Option<i64>) -> i64 {
    before.map_or(i64::MAX, |id| id.saturating_sub(1))
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    idle: Arc<Mutex<Vec<Connection>>>,
}

// Cache idle handles only. A nested lookup or concurrent job can always open
// another handle, and no mutex is held while SQLite waits for a writer.
pub(crate) struct Db<'a> {
    store: &'a Store,
    connection: Option<Connection>,
}

impl Deref for Db<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection.as_ref().unwrap()
    }
}

impl DerefMut for Db<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().unwrap()
    }
}

impl Drop for Db<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && self.is_autocommit()
            && let Ok(mut idle) = self.store.idle.lock()
            && idle.len() < MAX_IDLE_CONNECTIONS
        {
            idle.push(self.connection.take().unwrap());
        }
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let store = Self {
            path: std::path::absolute(path)?,
            idle: Default::default(),
        };
        let mut db = store.connect(OpenFlags::SQLITE_OPEN_CREATE)?;
        // Lock before inspecting the schema: the UI and MCP can both be the
        // first client to start. Never initialize an unrelated SQLite file.
        let tx = store.begin_write(&mut db, BUSY_TIMEOUT)?;
        let app: i32 = tx.query_row(sql::APPLICATION_ID, [], |row| row.get(0))?;
        let mut version: i32 = tx.query_row(sql::VERSION, [], |row| row.get(0))?;
        if app == 0 && version == 0 && tx.query_row(sql::EMPTY, [], |row| row.get::<_, bool>(0))? {
            tx.execute_batch(sql::INITIALIZE)?;
            version = 1;
        } else {
            ensure!(app == 0x41505459, "所选文件不是 Apitty 数据库");
        }
        if version == 1 {
            tx.execute_batch(include_str!("store/002_testing.sql"))?;
            version = tx.query_row(sql::VERSION, [], |row| row.get(0))?;
        }
        if version == 2 {
            tx.execute_batch(include_str!("store/003_delivery.sql"))?;
            version = tx.query_row(sql::VERSION, [], |row| row.get(0))?;
        }
        ensure!(version == 3, "不支持的 Apitty 数据库版本：{version}");
        tx.commit()?;
        store.idle.lock().unwrap().push(db);
        Ok(store)
    }

    fn connect(&self, extra: OpenFlags) -> Result<Connection> {
        let db =
            Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE | extra)?;
        db.busy_timeout(BUSY_TIMEOUT)?;
        Ok(db)
    }

    // A client saving runs in a loop can repeatedly beat SQLite's sleeping
    // busy handler. Admit one waiter per database, releasing the gate as
    // soon as BEGIN succeeds so the next client can queue during the write.
    fn begin_write<'a>(
        &self,
        db: &'a mut Connection,
        timeout: Duration,
    ) -> Result<Transaction<'a>> {
        let start = Instant::now();
        let mut path = self.path().as_os_str().to_owned();
        path.push("-writer.lock");
        let gate = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .context("无法打开工作区写入锁")?;
        loop {
            match gate.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => {
                    let left = timeout.saturating_sub(start.elapsed());
                    ensure!(!left.is_zero(), "等待工作区写入锁超时");
                    std::thread::sleep(left.min(Duration::from_millis(2)));
                }
                Err(TryLockError::Error(e)) => return Err(e).context("无法取得工作区写入锁"),
            }
        }
        db.busy_timeout(timeout.saturating_sub(start.elapsed()))?;
        // The caller lends us &mut Connection. Reborrow it immutably here
        // to restore the connection timeout even when BEGIN fails.
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate);
        let released = gate.unlock();
        db.busy_timeout(BUSY_TIMEOUT)?;
        released.context("无法释放工作区写入锁")?;
        Ok(tx?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn db(&self) -> Result<Db<'_>> {
        let cached = self.idle.lock().unwrap().pop();
        let connection = match cached {
            Some(db) => db,
            None => self.connect(OpenFlags::empty())?,
        };
        Ok(Db {
            store: self,
            connection: Some(connection),
        })
    }

    pub fn save_request(&self, id: Option<i64>, request: &Request) -> Result<SavedRequest> {
        let db = self.db()?;
        let json = serde_json::to_string(request)?;
        let Request {
            name,
            collection,
            method,
            url,
            ..
        } = request;
        let id = if let Some(id) = id {
            let rows = db.execute(
                sql::UPDATE_REQUEST,
                params![name, collection, method, url, json, id],
            )?;
            ensure!(rows == 1, "请求 {id} 不存在");
            id
        } else {
            db.execute(
                sql::INSERT_REQUEST,
                params![name, collection, method, url, json],
            )?;
            db.last_insert_rowid()
        };
        Ok(SavedRequest {
            id,
            request: request.clone(),
        })
    }

    pub fn get_request(&self, id: i64) -> Result<SavedRequest> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::GET_REQUEST)?;
        Self::read_request(&mut stmt, id)
    }

    pub fn import_requests(&self, requests: &[Request]) -> Result<Vec<i64>> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = Vec::with_capacity(requests.len());
        {
            let mut insert = tx.prepare(sql::INSERT_REQUEST)?;
            for request in requests {
                insert.execute(params![
                    request.name,
                    request.collection,
                    request.method,
                    request.url,
                    serde_json::to_string(request)?,
                ])?;
                ids.push(tx.last_insert_rowid());
            }
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn get_requests(&self, ids: &[i64]) -> Result<Vec<SavedRequest>> {
        // One consistent snapshot, preserving order and duplicate IDs without
        // sorting potentially large bodies or generating a variable IN list.
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let requests = {
            let mut stmt = tx.prepare(sql::GET_REQUEST)?;
            ids.iter()
                .map(|&id| Self::read_request(&mut stmt, id))
                .collect::<Result<Vec<_>>>()?
        };
        tx.commit()?;
        Ok(requests)
    }

    fn read_request(stmt: &mut Statement<'_>, id: i64) -> Result<SavedRequest> {
        let mut rows = stmt.query([id])?;
        let row = rows.next()?.with_context(|| format!("请求 {id} 不存在"))?;
        Ok(SavedRequest {
            id,
            request: serde_json::from_str(row.get_ref(0)?.as_str()?)?,
        })
    }

    pub fn collection(&self, name: &str) -> Result<Vec<SavedRequest>> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::COLLECTION)?;
        stmt.query_and_then([name], |row| {
            Ok(SavedRequest {
                id: row.get(0)?,
                request: serde_json::from_str(row.get_ref(1)?.as_str()?)?,
            })
        })?
        .collect()
    }

    pub fn list_requests_page(
        &self,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<RequestSummary>> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::REQUESTS)?;
        let rows = stmt.query_map(params![max_id_before(before), limit], |row| {
            Ok(RequestSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                collection: row.get(2)?,
                method: row.get(3)?,
                url: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_request(&self, id: i64) -> Result<()> {
        ensure!(
            self.db()?.execute(sql::DELETE_REQUEST, [id])? == 1,
            "请求 {id} 不存在"
        );
        Ok(())
    }

    pub fn save_env(&self, env: &Environment) -> Result<Environment> {
        self.db()?.execute(
            sql::SAVE_ENV,
            params![env.name, serde_json::to_string(&env.variables)?],
        )?;
        Ok(env.clone())
    }

    pub fn edit_env(&self, original: &str, env: &Environment, order: Vec<String>) -> Result<()> {
        let mut db = self.db()?;
        let tx = self.begin_write(&mut db, BUSY_TIMEOUT)?;
        if !original.is_empty() {
            ensure!(
                tx.execute(sql::DELETE_ENV, [original])? == 1,
                "原环境不存在，请刷新"
            );
        }
        ensure!(tx.execute(
            "INSERT INTO environments(name, variables_json) VALUES (?1, ?2) ON CONFLICT(name) DO NOTHING",
            params![env.name, serde_json::to_string(&env.variables)?],
        )? == 1, "此环境已存在");
        let text = serde_json::to_string(&order)?;
        ensure!(text.len() <= 65536, "环境排序设置过大");
        tx.execute(
            "INSERT INTO settings(name,value_json) VALUES ('environment.order',?1)
             ON CONFLICT(name) DO UPDATE SET value_json=excluded.value_json",
            [text],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn initialize_workbench(&self) -> Result<()> {
        if !self.list_envs_page(1, None)?.is_empty() {
            return Ok(());
        }
        let mut db = self.db()?;
        let tx = self.begin_write(&mut db, BUSY_TIMEOUT)?;
        tx.execute_batch(include_str!("store/workbench.sql"))?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_envs_page(&self, limit: usize, after: Option<&str>) -> Result<Vec<Environment>> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::ENVS)?;
        stmt.query_and_then(params![after.unwrap_or_default(), limit], Self::read_env)?
            .collect()
    }

    pub fn get_env(&self, name: &str) -> Result<Environment> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::GET_ENV)?;
        let mut rows = stmt.query([name])?;
        Self::read_env(rows.next()?.context("环境不存在")?)
    }

    fn read_env(row: &Row<'_>) -> Result<Environment> {
        Ok(Environment {
            name: row.get(0)?,
            variables: serde_json::from_str(row.get_ref(1)?.as_str()?)?,
        })
    }

    pub fn delete_env(&self, name: &str) -> Result<()> {
        ensure!(
            self.db()?.execute(sql::DELETE_ENV, [name])? == 1,
            "环境不存在"
        );
        Ok(())
    }

    pub fn record(&self, run: &Run) -> Result<i64> {
        // Serialize before acquiring the writer lock. The insert and eviction
        // commit together, so readers never see a partially updated history.
        let request = serde_json::to_string(&run.request)?;
        let sent = serde_json::to_string(&run.sent)?;
        let response = serde_json::to_string(&run.response)?;
        let mut db = self.db()?;
        let tx = self.begin_write(&mut db, BUSY_TIMEOUT)?;
        tx.execute(
            sql::INSERT_RUN,
            params![
                run.request_id,
                run.timestamp,
                run.environment,
                run.request.name,
                run.request.method,
                run.request.url,
                run.response.status,
                run.response.passed,
                run.response.elapsed_ms,
                request,
                sent,
                response,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(sql::TRIM_RUNS, [HISTORY_CAP])?;
        tx.commit()?;
        Ok(id)
    }

    pub fn get_run(&self, id: i64) -> Result<Run> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::GET_RUN)?;
        let mut rows = stmt.query([id])?;
        let row = rows
            .next()?
            .with_context(|| format!("历史记录 {id} 不存在"))?;
        Ok(Run {
            id,
            request_id: row.get(0)?,
            timestamp: row.get(1)?,
            environment: row.get(2)?,
            request: serde_json::from_str(row.get_ref(3)?.as_str()?)?,
            sent: serde_json::from_str(row.get_ref(4)?.as_str()?)?,
            response: serde_json::from_str(row.get_ref(5)?.as_str()?)?,
        })
    }

    pub fn history(&self, limit: usize, before: Option<i64>) -> Result<Vec<RunSummary>> {
        let db = self.db()?;
        let mut stmt = db.prepare(sql::HISTORY)?;
        let max_id = max_id_before(before);
        let rows = stmt.query_map(params![max_id, limit.min(HISTORY_CAP)], |row| {
            Ok(RunSummary {
                id: row.get(0)?,
                request_id: row.get(1)?,
                timestamp: row.get(2)?,
                name: row.get(3)?,
                method: row.get(4)?,
                url: row.get(5)?,
                status: row.get(6)?,
                passed: row.get(7)?,
                elapsed_ms: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn clear_history(&self) -> Result<usize> {
        Ok(self.db()?.execute(sql::CLEAR_HISTORY, [])?)
    }
}

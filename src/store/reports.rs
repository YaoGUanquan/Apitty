use super::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::SystemTime;

impl Store {
    pub fn setting<T: DeserializeOwned + Default>(&self, key: &str) -> Result<T> {
        let raw: Option<String> = self
            .db()?
            .query_row(
                "SELECT value_json FROM settings WHERE name=?1",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(s) => serde_json::from_str(&s).context("设置格式不正确"),
            None => Ok(T::default()),
        }
    }

    pub fn set_setting(&self, key: &str, value: &impl Serialize) -> Result<()> {
        let text = serde_json::to_string(value)?;
        ensure!(text.len() <= 65536, "设置过大");
        self.db()?.execute(
            "INSERT INTO settings(name,value_json) VALUES (?1,?2)
             ON CONFLICT(name) DO UPDATE SET value_json=excluded.value_json",
            [key, &text],
        )?;
        Ok(())
    }

    pub fn report(&self, kind: &str, title: &str, mut result: Value) -> Result<Value> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis() as i64;
        result["kind"] = json!(kind);
        result["title"] = json!(title);
        result["timestamp"] = json!(now);
        let passed = result["passed"].as_bool().context("缺少测试判定")?;
        let text = serde_json::to_string(&result)?;
        ensure!(
            text.len() <= 2 * 1024 * 1024,
            "报告超过 2 MiB，请缩小测试范围"
        );
        let mut db = self.db()?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO test_reports(kind,created_ms,title,passed,result_json) VALUES(?1,?2,?3,?4,?5)",
            params![kind, now, title, passed, text],
        )?;
        result["report_id"] = json!(tx.last_insert_rowid());
        tx.execute(
            "DELETE FROM test_reports WHERE id <=
            (SELECT id FROM test_reports ORDER BY id DESC LIMIT 1 OFFSET 100)",
            [],
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub fn get_report(&self, id: i64) -> Result<Value> {
        let raw: String = self
            .db()?
            .query_row(
                "SELECT result_json FROM test_reports WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .context("报告不存在或已过期")?;
        let mut report: Value = serde_json::from_str(&raw)?;
        report["report_id"] = json!(id);
        Ok(report)
    }

    pub fn reports(&self) -> Result<Value> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT id,kind,title,created_ms,passed FROM test_reports ORDER BY id DESC LIMIT 100",
        )?;
        let rows = stmt.query_map([], |r| Ok(json!({
            "report_id":r.get::<_,i64>(0)?, "kind":r.get::<_,String>(1)?,
            "title":r.get::<_,String>(2)?, "timestamp":r.get::<_,i64>(3)?, "passed":r.get::<_,bool>(4)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"reports":rows}))
    }
}

use super::*;
use rusqlite::OptionalExtension;
use serde_json::{Value, json};

impl Store {
    pub fn put_revision(&self, kind: &str, key: &str, base: i64, data: &Value) -> Result<i64> {
        ensure!(
            !key.trim().is_empty()
                && key.chars().count() <= 160
                && !key.chars().any(char::is_control),
            "编号不能为空或超过 160 个字符"
        );
        let encoded = serde_json::to_string(data)?;
        ensure!(
            encoded.len() <= 4 * 1024 * 1024,
            "版本快照超过 4 MiB，请拆分"
        );
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let last: i64 = tx.query_row(
            "SELECT COALESCE(MAX(version),0) FROM revisions WHERE kind=?1 AND item_key=?2",
            (kind, key),
            |r| r.get(0),
        )?;
        ensure!(last == base, "版本冲突，请重新加载最新版本后再保存");
        let name: String = data["name"]
            .as_str()
            .unwrap_or(key)
            .chars()
            .take(160)
            .collect();
        tx.execute("INSERT INTO revisions(kind,item_key,version,created_ms,name,data_json) VALUES(?1,?2,?3,CAST(unixepoch('subsec')*1000 AS INTEGER),?4,?5)",params![kind,key,last+1,name,encoded])?;
        tx.commit()?;
        Ok(last + 1)
    }
    pub fn revision(&self, kind: &str, key: &str, version: Option<i64>) -> Result<(i64, Value)> {
        let db = self.db()?;
        let row:Option<(i64,String)>=db.query_row("SELECT version,data_json FROM revisions WHERE kind=?1 AND item_key=?2 AND (?3 IS NULL OR version=?3) ORDER BY version DESC LIMIT 1",params![kind,key,version],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (v, text) = row.ok_or_else(|| anyhow::anyhow!("指定版本不存在"))?;
        Ok((v, serde_json::from_str(&text)?))
    }
    pub fn revisions(&self, kind: &str, key: Option<&str>) -> Result<Vec<Value>> {
        let db = self.db()?;
        let mut st=db.prepare("SELECT item_key,version,created_ms,name FROM revisions r WHERE kind=?1 AND (item_key=?2 OR (?2 IS NULL AND version=(SELECT MAX(version) FROM revisions v WHERE v.kind=r.kind AND v.item_key=r.item_key))) ORDER BY created_ms DESC,version DESC LIMIT 500")?;
        let rows=st.query_map(params![kind,key],|r|Ok(json!({"key":r.get::<_,String>(0)?,"version":r.get::<_,i64>(1)?,"created_ms":r.get::<_,i64>(2)?,"name":r.get::<_,String>(3)?})))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

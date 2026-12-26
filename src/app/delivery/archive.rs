use super::*;
use rusqlite::{Connection, TransactionBehavior};

#[derive(serde::Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Policy {
    pub days: i64,
    pub mib: i64,
    pub mask: Vec<String>,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            days: 90,
            mib: 256,
            mask: vec![],
        }
    }
}
pub(super) fn policy(app: &App) -> Result<Policy> {
    app.store.setting("qa.retention")
}
fn bytes_used(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT COALESCE(sum(bytes),0) FROM deliveries WHERE state<>'expired'",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn retention(app: &App, a: &Value) -> Result<Value> {
    let p = match a.get("policy") {
        Some(val) => parse(val.clone())?,
        None => policy(app)?,
    };
    ensure!(
        (1..=3650).contains(&p.days)
            && (1..=8192).contains(&p.mib)
            && p.mask.len() <= 50
            && p.mask
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 100),
        "期限 1–3650 天，容量 1–8192 MiB，自定义脱敏字段不超过 50 个"
    );
    let mut db = app.store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let used = bytes_used(&tx)?;
    let mut free = 0;
    let mut expired = Vec::new();
    let cutoff = now() - p.days * 86_400_000;
    {
        let mut st=tx.prepare("SELECT id,created_ms,bytes FROM deliveries WHERE state NOT IN ('expired','running') AND pinned=0 ORDER BY created_ms,id")?;
        let mut rs = st.query([])?;
        while let Some(row) = rs.next()? {
            if row.get::<_, i64>(1)? >= cutoff && used - free <= p.mib * 1_048_576 {
                break;
            }
            expired.push(row.get::<_, i64>(0)?);
            free += row.get::<_, i64>(2)?;
            if expired.len() == 500 {
                break;
            }
        }
    }
    let stamp = fingerprint(&(&p, &expired, used, free));
    if flag(a, "save") {
        tx.execute("INSERT INTO settings(name,value_json) VALUES('qa.retention',?1) ON CONFLICT(name) DO UPDATE SET value_json=excluded.value_json",[serde_json::to_string(&p)?])?;
    }
    let mut cleaned = 0;
    if let Some(confirm) = a.get("cleanup") {
        ensure!(
            confirm == &stamp && a.get("policy").is_none(),
            "清理范围变化，请重新预览"
        );
        for id in &expired {
            tx.execute("DELETE FROM evidence WHERE delivery_id=?1", [id])?;
            cleaned+=tx.execute("UPDATE deliveries SET state='expired',meta='{}',bytes=0 WHERE id=?1 AND pinned=0 AND state<>'running'",[id])?;
        }
    }
    tx.commit()?;
    Ok(
        json!({"policy":p,"bytes":used,"expired":expired,"reclaimable":free,"cleaned":cleaned,"confirm":stamp}),
    )
}

pub(super) fn pin(app: &App, a: &Value) -> Result<Value> {
    let id = id(app, a)?;
    let pinned = a["pinned"].as_bool().context("请选择保留状态")?;
    ensure!(
        app.store.db()?.execute(
            "UPDATE deliveries SET pinned=?1 WHERE id=?2 AND state<>'expired'",
            (pinned, id)
        )? == 1,
        "记录不存在或已过期"
    );
    Ok(json!({"pinned":pinned}))
}

pub(super) fn id(app: &App, a: &Value) -> Result<i64> {
    if a.get("report_id").is_some() {
        return number(a, "report_id");
    }
    app.store
        .db()?
        .query_row(
            "SELECT id FROM deliveries WHERE execution=?1",
            [required(a, "execution")?],
            |r| r.get(0),
        )
        .context("找不到执行记录")
}

pub(super) fn lease(app: &App) -> Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(app.store.path().with_extension("delivery.lock"))
        .context("无法打开工作区执行锁")?;
    f.try_lock()
        .context("工作区正在执行提测或保存报告，请稍后重试")?;
    // All live jobs own this file lock, including jobs in other processes.
    app.store.db()?.execute(
        "UPDATE deliveries SET state='interrupted' WHERE state='running'",
        [],
    )?;
    Ok(f)
}

pub(super) fn load(app: &App, id: i64) -> Result<(Value, Vec<Value>)> {
    // A manual review updates both tables atomically. Read both from the
    // same snapshot so a report never pairs an old verdict with new evidence.
    let mut db = app.store.db()?;
    let tx = db.transaction()?;
    let mut meta = read_meta(&tx, id)?;
    let rows = read_rows(&tx, id)?;
    tx.commit()?;
    if meta["state"] == "running"
        && let Ok(_guard) = lease(app)
    {
        // A job may have finished just before the lock became available.
        meta = read_meta(&db, id)?;
        return Ok((meta, read_rows(&db, id)?));
    }
    Ok((meta, rows))
}

pub(super) fn snapshot(app: &App, id: i64) -> Result<Value> {
    let db = app.store.db()?;
    read_meta(&db, id)
}

fn read_meta(db: &Connection, id: i64) -> Result<Value> {
    let (state, meta, execution, pinned, cancelled): (String, String, String, bool, bool) = db
        .query_row(
            "SELECT state,meta,execution,pinned,cancelled FROM deliveries WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .context("提测报告不存在")?;
    let mut m: Value = serde_json::from_str(&meta)?;
    m["report_id"] = json!(id);
    m["execution"] = json!(execution);
    m["state"] = json!(state);
    m["pinned"] = json!(pinned);
    m["cancel_requested"] = json!(cancelled);
    Ok(m)
}

pub(super) fn rows(app: &App, id: i64) -> Result<Vec<Value>> {
    let db = app.store.db()?;
    read_rows(&db, id)
}

fn read_rows(db: &Connection, id: i64) -> Result<Vec<Value>> {
    let mut st =
        db.prepare("SELECT data_json FROM evidence WHERE delivery_id=?1 ORDER BY ordinal")?;
    let mut rs = st.query([id])?;
    let mut out = vec![];
    while let Some(row) = rs.next()? {
        out.push(serde_json::from_str(row.get_ref(0)?.as_str()?)?);
    }
    Ok(out)
}

// The rolling debugging history is bounded (500 IDs). Do not fetch bodies or
// issue a query per case/step. Archived snapshots are never rewritten here.
pub(super) fn mark_history(app: &App, rows: &mut [Value]) -> Result<()> {
    let db = app.store.db()?;
    let mut st = db.prepare("SELECT id FROM runs")?;
    let present = st
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    for row in rows {
        if let Some(id) = row["run_id"].as_i64() {
            row["history_available"] = json!(present.contains(&id));
        }
        if let Some(steps) = row.get_mut("steps").and_then(Value::as_array_mut) {
            for step in steps {
                if let Some(id) = step["run_id"].as_i64() {
                    step["history_available"] = json!(present.contains(&id));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn insert(app: &App, m: &Value, stamp: &str) -> Result<i64> {
    let raw = serde_json::to_string(m)?;
    ensure!(raw.len() <= 1024 * 1024, "计划摘要太大，请拆分");
    let quota = policy(app)?.mib * 1_048_576;
    let mut db = app.store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let reservation = raw.len() as i64 + (number(m, "planned")? + 1) * 65536;
    ensure!(
        bytes_used(&tx)? + reservation <= quota,
        "证据空间不足，请在设置中预览清理范围或增加容量；尚未发送请求"
    );
    tx.execute("INSERT INTO deliveries(execution,stamp,created_ms,build,environment,plan,state,meta,bytes) VALUES (?1,?2,?3,?4,?5,?6,'running',?7,?8)",params![text(m,"execution"),stamp,m["created_ms"].as_i64(),text(m,"build"),text(m,"environment"),text(m,"plan"),raw,raw.len()])?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

pub(super) fn update(app: &App, id: i64, state: &str, meta: &Value) -> Result<()> {
    let encoded = serde_json::to_string(meta)?;
    ensure!(app.store.db()?.execute("UPDATE deliveries SET state=?1,bytes=bytes-length(CAST(meta AS BLOB))+?2,meta=?3 WHERE id=?4 AND state<>'expired'",params![state,encoded.len(),encoded,id])?==1,"记录已过期");
    Ok(())
}

pub(super) fn add(app: &App, id: i64, i: usize, row: &mut Value) -> Result<()> {
    if serde_json::to_vec(row)?.len() > 60 * 1024 {
        for field in [
            "input",
            "response",
            "steps",
            "checks",
            "description",
            "precondition",
            "instructions",
            "expected",
        ] {
            row.as_object_mut().unwrap().remove(field);
        }
        row["incomplete"] = json!(true);
        row["reason"] = json!("证据超过单条上限，已保留结论和编号，明细不完整");
    }
    let raw = serde_json::to_string(&row)?;
    ensure!(raw.len() <= 64 * 1024, "单条证据超过 64 KiB");
    let mut db = app.store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO evidence(delivery_id,ordinal,case_id,endpoint,status,data_json) VALUES(?1,?2,?3,?4,?5,?6)",params![id,i,text(row,"id"),text(row,"endpoint"),text(row,"status"),raw])?;
    tx.execute(
        "UPDATE deliveries SET bytes=bytes+?1 WHERE id=?2",
        (raw.len(), id),
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn cancel(app: &App, a: &Value) -> Result<Value> {
    let id = id(app, a)?;
    // Cancellation can be the first call after a crash. An idle workspace
    // marks abandoned runs interrupted before we try to signal a live one.
    drop(lease(app));
    let active = app.store.db()?.execute(
        "UPDATE deliveries SET cancelled=1 WHERE id=?1 AND state='running'",
        [id],
    )? > 0;
    Ok(json!({"report_id":id,"stop_requested":active}))
}
pub(super) fn cancelled(app: &App, id: i64) -> bool {
    app.store
        .db()
        .and_then(|db| {
            Ok(
                db.query_row("SELECT cancelled FROM deliveries WHERE id=?1", [id], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap_or(true)
}

pub(super) fn search(app: &App, a: &Value) -> Result<Value> {
    let limit = a["limit"].as_i64().unwrap_or(30).clamp(1, 100);
    let db = app.store.db()?;
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM deliveries WHERE state='running')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        // Only an unowned lock can mark abandoned jobs interrupted.
        drop(lease(app));
    }
    let mut st=db.prepare("SELECT id,execution,created_ms,build,environment,plan,state,pinned,bytes FROM deliveries d
        WHERE id<?1 AND (?2='' OR environment=?2) AND (?3='' OR build=?3) AND (?4='' OR plan=?4)
        AND created_ms BETWEEN ?5 AND ?6 AND ((?7='' AND ?8='' AND (?9='' OR state=?9)) OR EXISTS (
        SELECT 1 FROM evidence e WHERE e.delivery_id=d.id AND (?7='' OR case_id=?7) AND (?8='' OR instr(endpoint,?8)>0) AND (?9='' OR status=?9)))
        ORDER BY id DESC LIMIT ?10")?;
    let mut rs = st.query(params![
        a["before"].as_i64().unwrap_or(i64::MAX),
        text(a, "environment"),
        text(a, "build"),
        text(a, "plan"),
        a["since"].as_i64().unwrap_or(0),
        a["until"].as_i64().unwrap_or(i64::MAX),
        text(a, "case_id"),
        text(a, "endpoint"),
        text(a, "status"),
        limit + 1
    ])?;
    let mut items = vec![];
    while let Some(r) = rs.next()? {
        items.push(json!({"report_id":r.get::<_,i64>(0)?,"execution":r.get::<_,String>(1)?,"created_ms":r.get::<_,i64>(2)?,"build":r.get::<_,String>(3)?,"environment":r.get::<_,String>(4)?,"plan":r.get::<_,String>(5)?,"state":r.get::<_,String>(6)?,"pinned":r.get::<_,bool>(7)?,"bytes":r.get::<_,i64>(8)?}));
    }
    let next = if items.len() > limit as usize {
        items.pop();
        Some(items.last().unwrap()["report_id"].clone())
    } else {
        None
    };
    Ok(json!({"reports":items,"next_before":next}))
}

pub(super) fn review(app: &App, a: &Value) -> Result<Value> {
    let _guard = lease(app)?;
    let id = id(app, a)?;
    let key = required(a, "case_id")?;
    let (mut meta, mut rows) = load(app, id)?;
    ensure!(
        matches!(
            text(&meta, "state"),
            "pending" | "passed" | "failed" | "incomplete"
        ),
        "此批次不可修改"
    );
    let row = rows
        .iter_mut()
        .find(|r| r["id"] == key)
        .context("未找到用例")?;
    let mut note = json!({"by":required(a,"by")?,"comment":text(a,"comment"),"defect":text(a,"defect"),"evidence":text(a,"evidence"),"time":now()});
    if let Some(verdict) = a.get("verdict") {
        ensure!(
            row["kind"] == "manual" && row["manual_ready"] == true,
            "自动结果或未满足前置的用例不能人工改判"
        );
        ensure!(
            matches!(
                verdict.as_str(),
                Some("passed" | "failed" | "blocked" | "skipped")
            ) && !text(a, "comment").is_empty(),
            "请填写实际结果和判定"
        );
        note["verdict"] = verdict.clone();
        row["status"] = verdict.clone();
    }
    report::redact(&mut note, &policy(app)?.mask);
    let mut history = list(row, "reviews").to_vec();
    history.push(note.clone());
    row["reviews"] = json!(history);
    row["review"] = note;
    let row_status = text(row, "status").to_owned();
    let raw = serde_json::to_string(row)?;
    ensure!(raw.len() <= 65536, "超出单条证据上限");
    let state = report::verdict(&meta, &rows);
    meta["export_stale"] = json!(true);
    let mut db = app.store.db()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let old: i64 = tx.query_row(
        "SELECT length(CAST(data_json AS BLOB)) FROM evidence WHERE delivery_id=?1 AND case_id=?2",
        (id, key),
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE evidence SET data_json=?1,status=?2 WHERE delivery_id=?3 AND case_id=?4",
        params![raw, row_status, id, key],
    )?;
    let summary = serde_json::to_string(&meta)?;
    tx.execute("UPDATE deliveries SET bytes=bytes+?1-length(CAST(meta AS BLOB)),meta=?2,state=?3 WHERE id=?4",params![(raw.len()+summary.len()) as i64-old,summary,state,id])?;
    ensure!(
        bytes_used(&tx)? <= policy(app)?.mib * 1_048_576,
        "证据空间不足，请先调整留存设置"
    );
    tx.commit()?;
    report::view(app, a)
}

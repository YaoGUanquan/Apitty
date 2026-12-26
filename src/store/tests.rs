use super::*;
use crate::model::Outcome;
use std::sync::Barrier;
use tempfile::tempdir;

#[test]
fn history_keeps_the_original_exchange_after_edits_and_deletion() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("workspace.db");
    let store = Store::open(&path)?;
    let request = Request {
        name: "查找 O'Reilly".into(),
        method: "POST".into(),
        url: "{{base}}/search".into(),
        query: [("page".into(), "{{page}}".into())].into(),
        body: Some(r#"{"q":"编程"}"#.into()),
        ..Default::default()
    };
    let id = store.save_request(None, &request)?.id;
    let mut run = Run {
        id: -1,
        request_id: Some(id),
        timestamp: 1_700_000_000_000,
        environment: Some("测试".into()),
        request: request.clone(),
        sent: Request {
            url: "https://example.test/search".into(),
            query: [("page".into(), "2".into())].into(),
            ..request.clone()
        },
        response: Outcome {
            status: Some(201),
            headers: [("content-type".into(), "text/plain".into())].into(),
            body: "xyz\n".repeat(65_536),
            passed: true,
            elapsed_ms: 41,
            ..Default::default()
        },
    };
    run.id = store.record(&run)?;
    let reopened = Store::open(&path)?;
    assert_eq!(reopened.get_request(id)?.request.body, request.body);
    let renamed = Request {
        name: "新名称".into(),
        ..request
    };
    reopened.save_request(Some(id), &renamed)?;
    assert_eq!(store.list_requests_page(1, None)?[0].name, renamed.name);
    store.delete_request(id)?;
    let new_id = store.save_request(None, &renamed)?.id;
    assert_ne!(new_id, id);
    assert!(reopened.save_request(Some(id), &renamed).is_err());
    assert!(store.get_request(id).is_err());
    let snapshot = reopened.get_run(run.id)?;
    assert_eq!(serde_json::to_value(snapshot)?, serde_json::to_value(&run)?);
    let summary = reopened.history(1, None)?.remove(0);
    assert_eq!(
        serde_json::to_value(summary)?,
        serde_json::to_value(RunSummary::from(run))?
    );
    Ok(())
}

#[test]
fn batch_preflight_keeps_duplicates_and_rejects_missing_requests() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::open(&dir.path().join("workspace.db"))?;
    let first = store.save_request(None, &Request::default())?.id;
    let second = store.save_request(None, &Request::default())?.id;
    let order = [second, first, second];
    let batch = store.get_requests(&order)?;
    assert_eq!(batch.iter().map(|item| item.id).collect::<Vec<_>>(), order);
    store.delete_request(first)?;
    assert!(store.get_requests(&order).is_err());
    Ok(())
}

#[test]
fn collection_uses_creation_order_and_checks_for_an_oversized_batch() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::open(&dir.path().join("workspace.db"))?;
    let request = Request {
        collection: "业务".into(),
        ..Default::default()
    };
    let mut ids = Vec::new();
    for _ in 0..52 {
        ids.push(store.save_request(None, &request)?.id);
    }
    let other = store.save_request(None, &Request::default())?.id;
    let batch = store.collection("业务")?;
    assert_eq!(batch.iter().map(|r| r.id).collect::<Vec<_>>(), &ids[..51]);
    let latest = store.list_requests_page(2, None)?;
    assert_eq!(latest.len(), 2);
    assert_eq!((latest[0].id, latest[1].id), (other, ids[51]));
    let older = store.list_requests_page(1, Some(latest[1].id))?;
    assert_eq!(older[0].id, ids[50]);
    Ok(())
}

#[test]
fn saving_an_existing_environment_replaces_removed_variables() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::open(&dir.path().join("workspace.db"))?;
    let mut env = Environment {
        name: "local".into(),
        variables: [("base".into(), "http://localhost".into())].into(),
    };
    store.save_env(&env)?;
    assert_eq!(store.get_env("local")?.variables, env.variables);
    env.variables.clear();
    store.save_env(&env)?;
    let saved = store.list_envs_page(2, None)?;
    assert_eq!(saved.len(), 1);
    assert!(saved[0].variables.is_empty());
    store.delete_env(&env.name)?;
    assert!(store.list_envs_page(2, None)?.is_empty());
    assert!(store.get_env("local").is_err());
    for name in ["测试", "dev", "local"] {
        env.name = name.into();
        store.save_env(&env)?;
    }
    let first = store.list_envs_page(2, None)?;
    assert_eq!(first.len(), 2);
    assert_eq!(first[1].name, "local");
    let next = store.list_envs_page(2, Some(&first[1].name))?;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].name, "测试");
    Ok(())
}

#[test]
fn unfinished_transactions_cannot_leak_into_another_operation() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("workspace.db");
    let store = Store::open(&path)?;
    let other = Store::open(&path)?;
    let id = store.save_request(None, &Request::default())?.id;
    {
        let mut db = store.db()?;
        let mut tx = db.transaction()?;
        tx.execute(sql::DELETE_REQUEST, [id])?;
        // Simulate a caller leaving a transaction open at release.
        tx.set_drop_behavior(rusqlite::DropBehavior::Ignore);
    }
    assert_eq!(store.get_request(id)?.id, id);
    other.delete_request(id)?;
    assert!(store.get_request(id).is_err());
    Ok(())
}

#[test]
fn writer_gate_is_bounded_and_released_before_commit_and_on_error() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::open(&dir.path().join("workspace.db"))?;
    let gate = File::options()
        .read(true)
        .write(true)
        .open(dir.path().join("workspace.db-writer.lock"))?;
    let mut first = store.db()?;
    let mut second = store.db()?;
    let timeout = Duration::from_millis(30);
    gate.try_lock()?;
    let error = store.begin_write(&mut first, timeout).unwrap_err();
    assert!(error.to_string().contains("写入锁超时"));
    gate.unlock()?;

    let tx = store.begin_write(&mut first, BUSY_TIMEOUT)?;
    gate.try_lock()?;
    gate.unlock()?;
    let error = store.begin_write(&mut second, timeout).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<rusqlite::Error>()
            .unwrap()
            .sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    let restored: u64 = second.pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
    assert_eq!(u128::from(restored), BUSY_TIMEOUT.as_millis());
    gate.try_lock()?;
    gate.unlock()?;
    tx.commit()?;
    assert_eq!(store.record(&Run::default())?, 1);
    Ok(())
}

#[test]
fn simultaneous_clients_share_one_bounded_cursor_history() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("workspace.db");
    let barrier = Barrier::new(2);
    let write = || -> Result<()> {
        barrier.wait();
        let store = Store::open(&path)?;
        for _ in 0..251 {
            store.record(&Run::default())?;
        }
        Ok(())
    };
    std::thread::scope(|scope| -> Result<()> {
        let other = scope.spawn(write);
        write()?;
        other.join().unwrap()
    })?;
    let store = Store::open(&path)?;
    let latest = store.history(2, None)?;
    assert_eq!((latest[0].id, latest[1].id), (502, 501));
    let earlier = store.history(usize::MAX, Some(latest[1].id))?;
    assert_eq!(earlier.len(), 498);
    assert_eq!(earlier[0].id, 500);
    assert_eq!(earlier.last().unwrap().id, 3);
    assert!(store.get_run(2).is_err());
    assert_eq!(store.clear_history()?, 500);
    assert!(store.history(1, None)?.is_empty());
    assert!(store.record(&Run::default())? > latest[0].id);
    Ok(())
}

#[test]
fn initialization_rejects_other_databases_and_newer_schemas() -> Result<()> {
    let dir = tempdir()?;
    let other = dir.path().join("other.db");
    let db = Connection::open(&other)?;
    db.execute("CREATE TABLE other_data (n INTEGER)", [])?;
    assert!(Store::open(&other).is_err());
    assert!(!db.table_exists(None, "requests")?);

    let path = dir.path().join("future.db");
    let store = Store::open(&path)?;
    store.db()?.pragma_update(None, "user_version", 4)?;
    assert!(Store::open(&path).is_err());
    Ok(())
}

#[test]
fn upgrade_preserves_existing_templates_and_is_not_repeated() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("v1.db");
    let old = Connection::open(&path)?;
    old.execute_batch(sql::INITIALIZE)?;
    old.execute(
        sql::INSERT_REQUEST,
        [
            "legacy",
            "v1",
            "GET",
            "https://example.test",
            r#"{"name":"legacy"}"#,
        ],
    )?;
    drop(old);
    Store::open(&path)?;
    let store = Store::open(&path)?;
    assert_eq!(
        store
            .db()?
            .query_row(sql::VERSION, [], |row| row.get::<_, i32>(0))?,
        3
    );
    assert_eq!(store.get_request(1)?.request.name, "legacy");
    Ok(())
}

#[test]
fn upgrade_from_v2_keeps_reports_settings_and_rejects_stale_plan_writes() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("v2.db");
    let old = Connection::open(&path)?;
    old.execute_batch(sql::INITIALIZE)?;
    old.execute_batch(include_str!("002_testing.sql"))?;
    old.execute("INSERT INTO settings VALUES ('test', '42')", [])?;
    old.execute("INSERT INTO test_reports(kind,created_ms,title,passed,result_json) VALUES('load',1,'load',1,'{}')", [])?;
    drop(old);
    let store = Store::open(&path)?;
    assert_eq!(store.setting::<i64>("test")?, 42);
    assert_eq!(
        store
            .db()?
            .query_row("SELECT COUNT(*) FROM test_reports", [], |r| r
                .get::<_, i64>(0))?,
        1
    );
    let first = serde_json::json!({"name":"v1"});
    assert_eq!(store.put_revision("qa", "orders", 0, &first)?, 1);
    let second = Store::open(&path)?;
    assert!(
        second
            .put_revision("qa", "orders", 0, &serde_json::json!({"name":"stale"}))
            .is_err()
    );
    assert_eq!(second.revision("qa", "orders", None)?, (1, first));
    Ok(())
}

#[test]
fn failed_import_never_leaves_a_partial_collection() -> Result<()> {
    let dir = tempdir()?;
    let store = Store::open(&dir.path().join("workspace.db"))?;
    store.db()?.execute_batch(
        "CREATE TRIGGER fail_second BEFORE INSERT ON requests WHEN new.name='second'
         BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
    )?;
    let second = Request {
        name: "second".into(),
        ..Default::default()
    };
    assert!(
        store
            .import_requests(&[Request::default(), second])
            .is_err()
    );
    assert!(store.list_requests_page(2, None)?.is_empty());
    Ok(())
}

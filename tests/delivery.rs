//! End-to-end checks over real MCP and authenticated loopback HTTP processes.
#[path = "common/workspace.rs"]
mod workspace;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use workspace::{Web, mcp};

fn tool(dir: &Path, name: &str, args: Value) -> Value {
    let mut reply = mcp(dir, name, args);
    assert_eq!(reply["isError"], false, "{name}: {}", reply["content"]);
    reply["structuredContent"].take()
}
fn workspace(dir: &Path) -> Web {
    let web = Web::start(dir);
    let env = web.call("save_environment", json!({"name":"qa","variables":{}}));
    assert_eq!(env["name"], "qa", "{env}");
    web
}
fn prepared(web: &Web, mut args: Value) -> Value {
    args["environment"] = json!("qa");
    args["build"] = json!("v1");
    let plan = web.call("qa_preview", args.clone());
    assert_eq!(plan["can_run"], true, "{}", plan["error"]);
    args["confirm"] = plan["confirm"].clone();
    args["wait"] = json!(true);
    args
}
fn server() -> TcpListener {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    socket
}
fn receive(listener: &TcpListener) -> TcpStream {
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                assert!(request.starts_with("GET /business "));
                for row in reader.lines() {
                    if row.unwrap().is_empty() {
                        break;
                    }
                }
                return socket;
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_secs(10) =>
            {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("missing business request: {e}"),
        }
    }
}
fn reply(mut connection: TcpStream, code: u8) {
    let body = json!({"code":code,"customer":"only-for-fixture"}).to_string();
    write!(connection,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}
fn save_request(web: &Web, url: &str) -> Value {
    let saved=web.call("save_request",json!({"request":{"name":"查询","method":"GET","url":url,"expect":{"status":200,"json_equals":{"/code":0}}}}));
    assert!(saved["id"].is_number(), "{saved}");
    saved["id"].clone()
}

fn exported(report: &Value, format: &str) -> String {
    let entry = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["format"] == format)
        .unwrap();
    fs::read_to_string(entry["path"].as_str().unwrap()).unwrap()
}

#[test]
fn stale_previews_and_unconfirmed_dependencies_do_not_send_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let request = json!({"method":"GET","url":format!("{}/echo",web.origin)});
    let mut draft = json!({"plan":"approval","base_version":0,"cases":[
        {"id":"draft","name":"待审核","kind":"request","request":request},
        {"id":"next","name":"依赖项","kind":"request","request":request,"depends_on":["draft"],"smoke":true}
    ]});
    assert_eq!(web.call("qa_save_plan", draft.clone())["version"], 1);
    let selection = json!({"execution":"review","plan":"approval","scope":"smoke"});
    let old = prepared(&web, selection.clone());
    draft["base_version"] = json!(1);
    draft["cases"][0]["confirmed"] = json!(false);
    assert_eq!(web.call("qa_save_plan", draft)["version"], 2);
    assert!(
        web.call("qa_run", old)["error"]
            .as_str()
            .unwrap()
            .contains("重新预览")
    );
    let stale = prepared(&web, selection.clone());
    let updated = web.call(
        "save_environment",
        json!({"name":"qa","variables":{"version":"v2"}}),
    );
    assert_eq!(updated["name"], "qa");
    assert_eq!(mcp(dir, "qa_run", stale)["isError"], true);
    let before_move = prepared(&web, selection.clone());
    let moved = dir.join("other-reports");
    let config = web.call(
        "output_configure",
        json!({"folders":{"reports":moved},"create_missing":true}),
    );
    assert!(config["folders"].is_object());
    assert!(
        web.call("qa_run", before_move)["error"]
            .as_str()
            .unwrap()
            .contains("重新预览")
    );
    for (environment, scope) in [("missing", "all"), ("qa", "changed")] {
        let mut args = json!({"execution":"review","build":"v1","plan":"approval","environment":environment,"scope":scope});
        let blocked = web.call("qa_preview", args.clone());
        assert_eq!(blocked["can_run"], false);
        assert!(!blocked["blocked"].as_array().unwrap().is_empty());
        args["confirm"] = blocked["confirm"].clone();
        assert!(web.call("qa_run", args)["error"].is_string());
    }
    assert_eq!(web.call("qa_list", json!({}))["reports"], json!([]));
    assert!(!dir.join("exports").exists());
    assert!(fs::read_dir(moved).unwrap().next().is_none());

    let args = prepared(&web, selection);
    let preview = web.call("qa_preview", args.clone());
    assert_eq!(preview["planned"], 2);
    assert_eq!(preview["selection"][0]["reason"], "必要前置");
    assert_eq!(preview["blocked"][0]["id"], "draft");
    let report = tool(dir, "qa_run", args);
    assert_eq!(report["state"], "incomplete");
    assert_eq!(report["passed"], false);
    assert_eq!(report["counts"]["blocked"], 2);
    assert_eq!(report["counts"]["passed"], 0);
    assert!(
        report["results"][0]["reason"]
            .to_string()
            .contains("待确认")
    );
    assert!(report["results"][1]["reason"].to_string().contains("draft"));
    assert_eq!(web.call("list_history", json!({}))["history"], json!([]));
}

#[test]
fn comparison_uses_case_ids_and_never_counts_relaxed_checks_as_fixes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let listener = server();
    let id = save_request(
        &web,
        &format!("http://{}/business", listener.local_addr().unwrap()),
    );
    let case = |name: &str| json!({"id":name,"kind":"request","name":name,"request_id":id});
    let first = json!({"plan":"compare","base_version":0,"cases":[
        case("fixed"),case("still"),case("regression"),case("omitted"),case("relaxed")
    ]});
    assert_eq!(web.call("qa_save_plan", first)["version"], 1);
    let execute = |mut params: Value, responses: [u8; 5]| {
        let preview = web.call("qa_preview", params.clone());
        assert_eq!(preview["requests"], 5);
        params["confirm"] = preview["confirm"].clone();
        params["wait"] = json!(true);
        thread::scope(|scope| {
            let task = scope.spawn(|| tool(dir, "qa_run", params));
            for code in responses {
                reply(receive(&listener), code);
            }
            task.join().unwrap()
        })
    };
    let baseline = execute(
        json!({"execution":"before","environment":"qa","build":"v1","plan":"compare"}),
        [7, 7, 0, 7, 7],
    );
    assert_eq!(baseline["counts"]["failed"], 4);
    // A subset can leave several failures uncovered. The workbench and
    // independent MCP process must agree on their order and confirmation.
    let mut selected = json!({"execution":"subset","environment":"qa","build":"v2",
        "scope":"failed","baseline":baseline["report_id"],"include":["fixed"],"wait":true});
    let preview = web.call("qa_preview", selected.clone());
    assert_eq!(preview["uncovered"], json!(["omitted", "relaxed", "still"]));
    selected["confirm"] = preview["confirm"].clone();
    let subset = thread::scope(|scope| {
        let task = scope.spawn(|| tool(dir, "qa_run", selected));
        reply(receive(&listener), 0);
        task.join().unwrap()
    });
    assert_eq!(subset["completed"], 1);
    assert_eq!(subset["results"][0]["id"], "fixed");
    assert_eq!(subset["state"], "incomplete");
    assert_eq!(subset["uncovered"], preview["uncovered"]);
    let mut relaxed = case("relaxed");
    relaxed["expect"] = json!({"status":200});
    let second = json!({"plan":"compare","base_version":1,"cases":[
        case("regression"),case("fixed"),relaxed,case("new"),case("still")
    ]});
    assert_eq!(web.call("qa_save_plan", second)["version"], 2);
    let current = execute(
        json!({"execution":"after","environment":"qa","build":"v2","plan":"compare","baseline":baseline["report_id"]}),
        [7, 0, 7, 0, 7],
    );
    assert_eq!(current["counts"]["failed"], 2);
    assert_eq!(current["counts"]["passed"], 3);
    let details = web.call(
        "qa_report",
        json!({"report_id":current["report_id"],"markdown":true}),
    );
    let saved: Value = serde_json::from_str(&exported(&current, "json")).unwrap();
    let markdown = exported(&current, "md");
    for key in ["counts", "comparison", "report_id"] {
        assert_eq!(current[key], details[key]);
        assert_eq!(current[key], saved[key]);
    }
    let changes = current["comparison"]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 6);
    for (case, kind) in [
        ("fixed", "已修复"),
        ("still", "持续失败"),
        ("regression", "新增失败"),
        ("omitted", "未复测"),
        ("relaxed", "不可比较"),
        ("new", "新增用例"),
    ] {
        let item = changes.iter().find(|row| row["id"] == case).unwrap();
        assert_eq!(item["change"], kind, "{item}");
        let label = format!("{case}：{kind}");
        assert!(markdown.contains(&label));
        assert!(details["markdown"].as_str().unwrap().contains(&label));
    }
    let original = tool(dir, "qa_report", json!({"report_id":baseline["report_id"]}));
    assert_eq!(original["results"], baseline["results"]);
    assert_eq!(original["version"], 1);
    assert!(listener.accept().is_err());
}

#[test]
fn business_assertion_is_retested_without_replaying_successes_or_duplicate_executions() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let listener = server();
    let request_id = save_request(
        &web,
        &format!("http://{}/business", listener.local_addr().unwrap()),
    );
    let draft = json!({"plan":"orders","base_version":0,"cases":[
        {"id":"read","name":"业务断言","kind":"request","request_id":request_id,"smoke":true},
        {"id":"other","name":"独立用例","kind":"request","request":{"url":format!("{}/echo",web.origin),"method":"GET"}},
        {"id":"manual","name":"对账","kind":"manual","expected":"金额一致","depends_on":["read"]}
    ]});
    let plan = tool(dir, "qa_save_plan", draft.clone());
    assert_eq!(plan["version"], 1);
    assert!(web.call("qa_save_plan", draft)["error"].is_string());
    let args = json!({"plan":"orders","environment":"qa","build":"v1","execution":"orders-1"});
    let preview = tool(dir, "qa_preview", args.clone());
    assert_eq!(preview["requests"], 2);
    assert!(listener.accept().is_err());
    let mut start = args;
    start["wait"] = json!(true);
    start["confirm"] = preview["confirm"].clone();
    let run = |params: Value, code: u8| {
        thread::scope(|scope| {
            let task = scope.spawn(|| tool(dir, "qa_run", params));
            reply(receive(&listener), code);
            task.join().unwrap()
        })
    };
    let baseline = run(start.clone(), 7);
    assert_eq!(baseline["state"], "failed", "{baseline}");
    assert_eq!(baseline["counts"]["failed"], 1);
    assert_eq!(baseline["counts"]["blocked"], 1);
    assert_eq!(baseline["counts"]["passed"], 1);
    let failed = &baseline["results"][0];
    assert_eq!(failed["http_status"], 200);
    assert_eq!(failed["checks"][1]["expected"], 0);
    assert_eq!(failed["checks"][1]["actual"], 7);
    assert_eq!(failed["checks"][1]["passed"], false);
    let id = &baseline["report_id"];
    assert_eq!(baseline["files"].as_array().unwrap().len(), 3);
    for item in baseline["files"].as_array().unwrap() {
        let text = fs::read_to_string(item["path"].as_str().unwrap()).unwrap();
        assert!(!text.contains("only-for-fixture"));
        assert!(!text.contains("exports") && !text.contains("apitty.sqlite3"));
        if item["format"] == "md" {
            assert!(text.contains("期望 0，实际 7"));
        }
    }
    let replay = web.call("qa_run", start);
    assert_eq!(replay["replayed"], true);
    assert_eq!(&replay["report_id"], id);
    assert!(listener.accept().is_err());
    web.call("clear_history", json!({}));
    drop(web);
    let web = Web::start(dir);
    let stored = tool(dir, "qa_report", json!({"execution":"orders-1","limit":1}));
    assert_eq!(stored["next_offset"], 1);
    let mut archived = failed.clone();
    assert_eq!(archived["history_available"], true);
    archived["history_available"] = json!(false);
    assert_eq!(stored["results"][0], archived);
    let list=web.call("qa_list",json!({"environment":"qa","plan":"orders","case_id":"read","status":"failed","endpoint":"business"}));
    assert_eq!(&list["reports"][0]["report_id"], id);
    let mut retry = json!({"baseline":id,"scope":"failed","environment":"qa","build":"v2","execution":"orders-2"});
    let preview = web.call("qa_preview", retry.clone());
    assert_eq!(preview["planned"], 1);
    assert_eq!(preview["selection"][0]["id"], "read");
    retry["wait"] = json!(true);
    retry["confirm"] = preview["confirm"].clone();
    let result = run(retry, 0);
    assert_eq!(result["state"], "passed", "{result}");
    let diff = result["comparison"]["changes"].as_array().unwrap();
    assert_eq!(diff.iter().filter(|r| r["change"] == "已修复").count(), 1);
    assert_eq!(diff.iter().filter(|r| r["change"] == "未复测").count(), 2);
    assert!(!result.to_string().contains("only-for-fixture"));
}

#[test]
fn masked_evidence_survives_template_edits_history_rotation_and_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let mask = json!(["id", "status", "key"]);
    let config = web.call("qa_retention", json!({"save":true,"policy":{"mask":mask}}));
    assert_eq!(config["policy"]["mask"], mask);
    let url = format!("{}/echo", web.origin);
    let payload = json!({"id":"private-id","status":"private-status","key":"{{token}}"});
    let saved = web.call("save_request",json!({"request":{
        "name":"原模板","method":"POST","url":url,"body_type":"json","body":payload.to_string(),
        "query":{"version":"old"},"expect":{"status":200,"json_equals":{"/query/version":"expected"}}
    }}));
    let id = &saved["id"];
    assert!(id.is_number(), "{saved}");
    let plan = json!({"plan":"snapshot","base_version":0,"cases":[
        {"id":"first","name":"原断言","kind":"request","request_id":id},
        {"id":"second","name":"预期相符","kind":"request","request_id":id,
            "expect":{"status":200,"json_equals":{"/query/version":"old"}}}
    ]});
    assert_eq!(web.call("qa_save_plan", plan)["version"], 1);
    let mut params = prepared(
        &web,
        json!({"execution":"archive","plan":"snapshot","variables":{"token":"fixture-secret"}}),
    );
    let denied = web.call("qa_run", params.clone());
    assert!(denied["error"].as_str().unwrap().contains("写操作"));
    assert_eq!(web.call("list_history", json!({}))["history"], json!([]));
    params["allow_writes"] = json!(true);
    let report = tool(dir, "qa_run", params);
    assert_eq!(report["counts"]["passed"], 1);
    assert_eq!(report["counts"]["failed"], 1);
    let mut expected = report["results"].clone();
    for row in expected.as_array_mut().unwrap() {
        assert_eq!(row["history_available"], true);
        assert_eq!(
            row["input"]["body"],
            json!({"id":"[redacted]","status":"[redacted]","key":"[redacted]"})
        );
        assert_eq!(row["input"]["query"]["version"], "old");
        assert_eq!(row["checks"][1]["actual"], "old");
        row["history_available"] = json!(false);
    }
    assert_eq!(expected[0]["id"], "first");
    assert_eq!(expected[0]["status"], "failed");
    assert_eq!(expected[0]["checks"][1]["expected"], "expected");
    assert_eq!(expected[1]["id"], "second");
    assert_eq!(expected[1]["status"], "passed");
    let changed = web.call("save_request",json!({"id":id,"request":{
        "name":"新模板","method":"GET","url":url,"query":{"version":"new"},"expect":{"status":404}
    }}));
    assert_eq!(&changed["id"], id);
    // The ordinary history holds 500 requests. Force both original runs out.
    let batch = vec![json!({"method":"GET","url":url}); 50];
    for _ in 0..10 {
        let result = web.call("run_batch", json!({"requests":batch}));
        assert_eq!(result["passed"], 50, "{}", result["error"]);
    }
    drop(web);
    let restarted = Web::start(dir);
    for row in expected.as_array().unwrap() {
        let history = restarted.call("get_run", json!({"id":row["run_id"]}));
        assert!(history["error"].as_str().unwrap().contains("不存在"));
    }
    let report_id = &report["report_id"];
    let archived = tool(dir, "qa_report", json!({"report_id":report_id}));
    assert_eq!(archived["results"], expected);
    let preview = tool(
        dir,
        "qa_export",
        json!({"report_id":report_id,"formats":["evidence"],"preview":true}),
    );
    let stale = restarted.call(
        "qa_export",
        json!({"report_id":report_id,"formats":["evidence"],"confirm":"obsolete"}),
    );
    assert!(stale["error"].is_string());
    let exported_report = tool(
        dir,
        "qa_export",
        json!({"report_id":report_id,"formats":["evidence"],"confirm":preview["confirm"]}),
    );
    let file = exported(&exported_report, "evidence");
    let evidence: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(evidence, preview["evidence"]);
    // Availability of the local history is a live lookup, not archived data.
    for row in expected.as_array_mut().unwrap() {
        row.as_object_mut().unwrap().remove("history_available");
    }
    assert_eq!(evidence["results"], expected);
    for private in ["fixture-secret", "private-id", "private-status"] {
        assert!(!archived.to_string().contains(private));
        assert!(!file.contains(private));
    }
}

#[test]
fn human_verdict_is_local_audited_and_requires_fresh_exports() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let plan = json!({"plan":"manual","base_version":0,"cases":[{"kind":"manual","id":"total","name":"核对","expected":"明细相符","instructions":"核对本次结果"}]});
    assert_eq!(web.call("qa_save_plan", plan)["version"], 1);
    let execution = prepared(&web, json!({"plan":"manual","execution":"manual-1"}));
    let report = web.call("qa_run", execution);
    assert_eq!(report["state"], "pending");
    assert_eq!(report["passed"], false);
    let id = &report["report_id"];
    let review = json!({"report_id":id,"case_id":"total","by":"QA","verdict":"passed","comment":"核对一致","evidence":"C:\\private\\test.png"});
    assert_eq!(mcp(dir, "qa_review", review.clone())["isError"], true);
    let reviewed = web.call("qa_review", review);
    assert_eq!(reviewed["state"], "passed", "{reviewed}");
    assert_eq!(reviewed["export_stale"], true);
    assert_eq!(reviewed["delivery_complete"], false);
    assert_eq!(reviewed["results"][0]["reviews"][0]["verdict"], "passed");
    assert!(!reviewed["results"].to_string().contains("test.png"));
    let delivered = tool(dir, "qa_export", json!({"report_id":id}));
    assert_eq!(delivered["passed"], true, "{delivered}");
    assert_eq!(
        delivered["results"][0]["reviews"].as_array().unwrap().len(),
        1
    );
    let new_file = delivered["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["format"] == "md")
        .unwrap();
    assert!(
        fs::read_to_string(new_file["path"].as_str().unwrap())
            .unwrap()
            .contains("核对一致")
    );
}

#[test]
fn save_failure_is_recoverable_without_reissuing_the_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let broken = dir.join("removed");
    let config = web.call(
        "output_configure",
        json!({"folders":{"reports":broken},"create_missing":true}),
    );
    assert!(config["folders"].is_object());
    let req = web.call(
        "save_request",
        json!({"request":{"name":"回声","method":"GET","url":format!("{}/echo",web.origin)}}),
    );
    let execution = prepared(&web, json!({"request_id":req["id"],"execution":"recover"}));
    fs::remove_dir(&broken).unwrap();
    let result = tool(dir, "qa_run", execution);
    assert_eq!(result["counts"]["passed"], 1, "{result}");
    assert_eq!(result["delivery_complete"], false);
    assert_eq!(result["passed"], false);
    assert_eq!(result["export_errors"].as_array().unwrap().len(), 2);
    assert_eq!(result["files"][0]["format"], "docs");
    let before = web.call("list_history", json!({}));
    assert_eq!(before["history"].as_array().unwrap().len(), 1);
    web.call("output_configure", json!({"folders":{}}));
    let id = &result["report_id"];
    let mut retry = json!({"report_id":id,"formats":["json","md"]});
    assert_eq!(mcp(dir, "qa_export", retry.clone())["isError"], true);
    let preview = tool(
        dir,
        "qa_export",
        json!({"report_id":id,"formats":retry["formats"],"preview":true}),
    );
    assert_eq!(preview["changed"], true);
    retry["confirm"] = preview["confirm"].clone();
    let fixed = tool(dir, "qa_export", retry);
    assert_eq!(fixed["passed"], true, "{fixed}");
    assert_eq!(fixed["export_errors"], json!([]));
    assert_eq!(fixed["files"].as_array().unwrap().len(), 3);
    assert_eq!(web.call("list_history", json!({})), before);
}

#[test]
fn quota_blocks_execution_before_http_and_cleanup_rechecks_pinned_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let listener = server();
    let request = save_request(
        &web,
        &format!("http://{}/business", listener.local_addr().unwrap()),
    );
    let payload = "x".repeat(35 * 1024);
    let cases:Vec<_>=(0..16).map(|i|json!({
        "id":format!("note-{i}"),"kind":"manual","name":"QA","expected":"OK","instructions":payload
    })).collect();
    let draft = json!({"plan":"large","base_version":0,"cases":cases});
    assert_eq!(web.call("qa_save_plan", draft)["version"], 1);
    let create = |key: &str| {
        let params = prepared(
            &web,
            json!({"plan":"large","execution":key,"reports":false}),
        );
        let report = web.call("qa_run", params);
        assert_eq!(report["state"], "pending", "{}", report["error"]);
        report["report_id"].clone()
    };
    let first = create("large-1");
    let second = create("large-2");
    let small = web.call(
        "qa_retention",
        json!({"policy":{"days":90,"mib":1},"save":true}),
    );
    assert_eq!(small["expired"], json!([first]));
    assert_eq!(small["cleaned"], 0);
    assert!(small["bytes"].as_i64().unwrap() > 1_048_576);
    let params = prepared(&web, json!({"request_id":request,"execution":"quota-test"}));
    let denied = web.call("qa_run", params);
    assert!(denied["error"].as_str().unwrap().contains("证据空间"));
    assert!(listener.accept().is_err());
    assert_eq!(
        web.call("qa_pin", json!({"report_id":first,"pinned":true}))["pinned"],
        true
    );
    assert!(web.call("qa_retention", json!({"cleanup":small["confirm"]}))["error"].is_string());
    let current = web.call("qa_retention", json!({}));
    assert_eq!(current["expired"], json!([second]));
    assert_eq!(
        web.call("qa_retention", json!({"cleanup":current["confirm"]}))["cleaned"],
        1
    );
    let expired = web.call("qa_report", json!({"report_id":second}));
    assert_eq!(expired["state"], "expired");
    assert_eq!(expired["results"], json!([]));
    assert_eq!(expired["passed"], false);
    let kept = web.call("qa_report", json!({"report_id":first,"limit":1}));
    assert_eq!(kept["pinned"], true);
    assert_eq!(
        kept["results"][0]["instructions"].as_str().unwrap().len(),
        payload.len()
    );
    assert!(
        web.call("qa_retention", json!({}))["bytes"]
            .as_i64()
            .unwrap()
            < 1_048_576
    );
}

#[test]
fn cancellation_and_interruption_never_repeat_inflight_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let web = workspace(dir);
    let listener = server();
    let request = save_request(
        &web,
        &format!("http://{}/business", listener.local_addr().unwrap()),
    );
    let draft = json!({"plan":"slow","base_version":0,"cases":[
        {"id":"a","kind":"request","name":"first","request_id":request},
        {"id":"b","kind":"request","name":"second","request_id":request}
    ]});
    assert_eq!(web.call("qa_save_plan", draft)["version"], 1);
    let start = |web: &Web, key: &str| {
        let mut args = prepared(
            web,
            json!({"plan":"slow","execution":key,"documents":false,"reports":false}),
        );
        args["wait"] = json!(false);
        let running = web.call("qa_run", args.clone());
        assert_eq!(running["state"], "running", "{running}");
        (args, receive(&listener))
    };
    let (cancel, connection) = start(&web, "cancel");
    let replay = tool(dir, "qa_run", cancel);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["state"], "running");
    assert_eq!(
        tool(dir, "qa_cancel", json!({"execution":"cancel"}))["stop_requested"],
        true
    );
    reply(connection, 0);
    let before = Instant::now();
    let stopped = loop {
        let report = web.call("qa_report", json!({"execution":"cancel"}));
        if report["state"] != "running" {
            break report;
        }
        assert!(
            before.elapsed() < Duration::from_secs(5),
            "cancel timed out"
        );
        thread::sleep(Duration::from_millis(15));
    };
    assert_eq!(stopped["state"], "cancelled", "{stopped}");
    assert_eq!(stopped["passed"], false);
    assert_eq!(stopped["counts"]["cancelled"], 1);
    assert_eq!(stopped["results"][0]["status"], "passed");
    assert!(listener.accept().is_err());
    let (crash, connection) = start(&web, "crash");
    drop(web);
    drop(connection);
    let reopened = Web::start(dir);
    let abandoned = reopened.call("qa_cancel", json!({"execution":"crash"}));
    assert_eq!(abandoned["stop_requested"], false);
    let restored = reopened.call("qa_report", json!({"execution":"crash"}));
    assert_eq!(restored["state"], "interrupted", "{restored}");
    assert_eq!(restored["cancel_requested"], false);
    assert_eq!(restored["passed"], false);
    assert_eq!(restored["counts"]["unexecuted"], 2);
    let missing = reopened.call(
        "qa_report",
        json!({"execution":"crash","status":"unexecuted","limit":1}),
    );
    assert_eq!(missing["results"][0]["status"], "unexecuted");
    assert_eq!(missing["results"][0]["id"], restored["unexecuted"][0]["id"]);
    assert_eq!(missing["next_offset"], 1);
    assert_eq!(missing["completed"], 0);
    let replay = tool(dir, "qa_run", crash);
    assert_eq!(replay["replayed"], true);
    assert_eq!(replay["report_id"], restored["report_id"]);
    assert!(listener.accept().is_err());
}

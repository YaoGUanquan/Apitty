//! Exercise contract lifecycle via stdio with a fresh process and isolated DB
//! for each call. Generation and validation never require a remote API.
#[path = "common/workspace.rs"]
mod workspace;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;

fn rpc(dir: &Path, name: &str, args: Value) -> Result<Value, String> {
    let mut reply = workspace::mcp(dir, name, args);
    assert!(
        !reply.to_string().contains("do-not-share"),
        "private value escaped"
    );
    if reply["isError"] == true {
        return Err(reply["content"][0]["text"].to_string());
    }
    Ok(reply["structuredContent"].take())
}
fn fixture() -> Value {
    json!({"openapi":"3.0.3","info":{"title":"Test","version":"1"},"servers":[{"url":"https://invalid.example"}],
        "components":{"schemas":{"Order":{"type":"object","required":["id"],"properties":{"id":{"type":"integer"},"amount":{"type":"number"}}}}},
        "paths":{"/orders":{"get":{"summary":"查询订单","operationId":"orders", "description":"<script>untrusted</script>",
        "parameters":[{"name":"quantity","in":"query","required":true,"schema":{"type":"integer","minimum":1,"maximum":10,"example":5}},
            {"name":"Authorization","in":"header","schema":{"type":"string","example":"do-not-share"}}],
        "responses":{"200":{"description":"ok","content":{"application/json":{"schema":{"type":"object","required":["data"],"properties":{"data":{"$ref":"#/components/schemas/Order"}}},"example":{"data":{"id":5},"token":"do-not-share"}}}},
        "404":{"description":"missing","content":{"application/json":{"schema":{"type":"object","required":["code"],"properties":{"code":{"type":"string","enum":["absent"]}}}}}}}}}}})
}
#[test]
fn review_updates_are_versioned_idempotent_and_preserve_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let call = |name: &str, params: Value| rpc(root, name, params).unwrap();
    let mut args = json!({"source":"订单","document":fixture()});
    let preview = call("contract_preview", args.clone());
    assert_eq!(preview["base_version"], 0);
    assert_eq!(preview["items"][0]["state"], "added");
    assert_eq!(call("contract_list", json!({}))["revisions"], json!([]));
    args["base_version"] = json!(0);
    args["selections"] = json!([{"index":0,"notes":"人工说明","business_codes":"0 成功","fields":{"query.quantity":"件数"}}]);
    assert_eq!(call("contract_apply", args.clone())["version"], 1);
    let selector = json!({"source":"订单","operation_id":"op1"});
    let more = call("contract_generate", selector.clone());
    let drafts = more["cases"].as_array().unwrap();
    for expected in [
        "missing",
        "minimum",
        "maximum",
        "below_min",
        "above_max",
        "null",
    ] {
        assert!(drafts.iter().any(|row| row["rule"] == expected));
    }
    assert_eq!(call("list_history", json!({}))["history"], json!([]));
    let mut normal = drafts[0].clone();
    normal["name"] = json!("人工正常样例");
    normal["confirmed"] = json!(true);
    normal["request"]["query"]["quantity"] = json!("7");
    normal["request"]["expect"]["json_equals"]["/code"] = json!(0);
    let saved = call(
        "contract_save_cases",
        json!({"source":"订单","operation_id":"op1","base_version":1,"cases":[normal,drafts[1]]}),
    );
    assert_eq!(saved["version"], 2);
    assert!(
        rpc(root, "contract_apply", args.clone())
            .unwrap_err()
            .contains("版本冲突")
    );
    args["base_version"] = json!(2);
    args.as_object_mut().unwrap().remove("selections");
    args["document"]["components"]["schemas"]["Order"]["properties"]["amount"]["type"] =
        json!("string");
    args["document"]["components"]["schemas"]["Order"]["properties"]["discount"] =
        json!({"type":"number"});
    let staged = call(
        "contract_plan",
        json!({"source":"订单","version":2,"update":args}),
    );
    assert_eq!(staged["version"], 3);
    assert_eq!(call("contract_get", json!({"source":"订单"}))["version"], 2);
    let changed = call("contract_apply", args.clone());
    assert_eq!(
        changed["items"][0]["affected_cases"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        changed["items"][0]["diff"]
            .to_string()
            .contains("amount/type")
    );
    args["base_version"] = json!(3);
    assert_eq!(call("contract_apply", args.clone())["changes"], json!([]));
    let operations = call("contract_get", json!({"source":"订单"}));
    assert_eq!(operations["operations"].as_array().unwrap().len(), 1);
    assert_eq!(operations["operations"][0]["notes"], "人工说明");
    assert_eq!(call("contract_plan", json!({"source":"订单"})), staged);
    assert_eq!(
        call("contract_generate", selector.clone())["cases"][0]["request"]["query"]["quantity"],
        "7"
    );
    let doc = call(
        "contract_export",
        json!({"source":"订单","format":"markdown","save":true}),
    );
    let markdown = std::fs::read_to_string(doc["file"]["path"].as_str().unwrap()).unwrap();
    assert_eq!(doc["content"], markdown);
    for part in ["200", "404", "人工说明", "件数", "0 成功", "discount"] {
        assert!(markdown.contains(part));
    }
    assert!(!markdown.contains("<script>"));
    let old = call(
        "contract_export",
        json!({"source":"订单","format":"openapi","version":1}),
    );
    assert!(!old["content"].as_str().unwrap().contains("discount"));
    let diff = call(
        "contract_diff",
        json!({"source":"订单","base_version":1,"version":3}),
    );
    assert_eq!(diff["items"][0]["state"], "modified");
    let route = args["document"]["paths"]
        .as_object_mut()
        .unwrap()
        .remove("/orders")
        .unwrap();
    args["document"]["paths"]["/orders-v2"] = route;
    assert_eq!(
        call("contract_preview", args.clone())["items"][0]["state"],
        "conflict"
    );
    assert!(rpc(root, "contract_apply", args.clone()).is_err());
    args["selections"] = json!([{"index":0,"target_id":"op1"}]);
    assert_eq!(call("contract_apply", args)["version"], 4);
}
#[test]
fn historical_contract_checks_distinguish_business_http_and_schema() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let call = |name: &str, params: Value| rpc(root, name, params).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let mock = std::thread::spawn(move || {
        for (code, body) in [
            (200, r#"{"data":{"id":"bad"},"code":0}"#),
            (200, r#"{"data":{"id":4},"code":1}"#),
            (404, r#"{"code":"absent"}"#),
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            let mut received = [0u8; 4096];
            let n = socket.read(&mut received).unwrap();
            assert!(n > 0);
            write!(socket,"HTTP/1.1 {code} Test\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    call(
        "contract_apply",
        json!({"source":"A","base_version":0,"document":fixture()}),
    );
    let mut draft = call(
        "contract_generate",
        json!({"source":"A","operation_id":"op1","limit":1}),
    )["cases"][0]
        .clone();
    draft["confirmed"] = json!(true);
    draft["request"]["expect"]["json_equals"]["/code"] = json!(0);
    for index in 0..3 {
        if index == 2 {
            draft["request"]["expect"]["status"] = json!(404);
            draft["request"]["expect"]["json_equals"] = json!({"/code":"absent"});
        }
        if index != 1 {
            call(
                "contract_save_cases",
                json!({"source":"A","operation_id":"op1","base_version":if index==0{1}else{2},"cases":[draft]}),
            );
        }
        let run = call(
            "send_request",
            json!({"request":draft["request"],"variables":{"base_url":base,"token":"do-not-share"}}),
        );
        let result = call(
            "contract_check",
            json!({"source":"A","operation_id":"op1","run_id":run["id"],"case_id":draft["id"]}),
        );
        assert_eq!(result["passed"], index == 2);
        assert_eq!(result["schema_checks"][0]["passed"], index != 0);
        if index == 0 {
            let issue = &result["schema_checks"][0];
            assert_eq!(issue["path"], "/data/id");
            assert_eq!(issue["expected"], "integer");
            assert_eq!(issue["actual"], "string");
        }
    }
    mock.join().unwrap();
}

#[test]
fn a_template_and_run_add_examples_without_inventing_a_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let call = |name: &str, params: Value| rpc(root, name, params).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/demo", listener.local_addr().unwrap());
    let mock = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut bytes = [0u8; 2048];
        assert!(socket.read(&mut bytes).unwrap() > 0);
        let body = r#"{"data":{"value":42,"token":"do-not-share"}}"#;
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let saved = call(
        "save_request",
        json!({"request":{"name":"模板","method":"GET","url":url,"query":{"size":"2"},"parameter_docs":{"query.size":"分页数量"}}}),
    );
    let run = call("send_request", json!({"id":saved["id"]}));
    let args =
        json!({"source":"demo","request_id":saved["id"],"run_ids":[run["id"]],"base_version":0});
    let draft = call("contract_preview", args.clone());
    for text in ["分页数量", "待补充", "42"] {
        assert!(draft["draft"].as_str().unwrap().contains(text));
    }
    call("contract_apply", args);
    let result = call(
        "contract_export",
        json!({"source":"demo","format":"openapi"}),
    );
    let openapi: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    let media =
        &openapi["paths"]["/demo"]["get"]["responses"]["200"]["content"]["application/json"];
    assert!(media.get("schema").is_none());
    assert_eq!(media["example"]["data"]["value"], 42);
    assert_eq!(
        call("contract_plan", json!({"source":"demo"}))["uncovered"],
        json!(["GET /demo"])
    );
    mock.join().unwrap();
}

#[test]
fn rejected_external_references_and_malformed_media_do_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut data = json!({"source":"orders","document":fixture(),"base_version":0});
    let schema = &mut data["document"]["paths"]["/orders"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"];
    *schema = json!({"$ref":"https://example.invalid/do-not-share"});
    let preview = rpc(root, "contract_preview", data.clone()).unwrap();
    assert!(preview["warnings"].to_string().contains("外部"));
    data["document"]["paths"]["/orders"]["get"]["responses"]["404"]["content"] = json!("malformed");
    assert!(
        rpc(root, "contract_apply", data)
            .unwrap_err()
            .contains("content")
    );
    assert_eq!(
        rpc(root, "contract_list", json!({})).unwrap()["revisions"],
        json!([])
    );
}

#[test]
fn qa_preview_rejects_relabeling_bound_cases_with_another_contract_or_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let web = workspace::Web::start(root);
    web.call(
        "save_environment",
        json!({"name":"qa","variables":{"base_url":web.origin}}),
    );
    let doc = json!({"openapi":"3.0.3","paths":{"/echo":{"get":{
        "operationId":"echo","responses":{"200":{"description":"OK"}}
    }}}});
    for source in ["A", "B"] {
        let saved = web.call(
            "contract_apply",
            json!({"source":source,"base_version":0,"document":doc}),
        );
        assert_eq!(saved["version"], 1);
        let generated = web.call(
            "contract_generate",
            json!({"source":source,"operation_id":"op1","rules":["normal"]}),
        );
        let id = &generated["cases"][0]["id"];
        let approved = web.call(
            "contract_save_cases",
            json!({"source":source,"base_version":1,"operation_id":"op1","cases":[{"id":id,"confirmed":true}]}),
        );
        assert_eq!(approved["version"], 2);
    }
    let cases = web.call("contract_plan", json!({"source":"A","version":2}));
    let saved = web.call(
        "qa_save_plan",
        json!({"plan":"pinned","base_version":0,"contract":{"source":"A","version":2},"cases":cases["cases"]}),
    );
    assert_eq!(saved["version"], 1);
    let mut input =
        json!({"plan":"pinned","environment":"qa","build":"test","execution":"pinned-1"});
    let preview = rpc(root, "qa_preview", input.clone()).unwrap();
    assert_eq!(preview["contract"], json!({"source":"A","version":2}));
    assert_eq!(preview["requests"], 1);
    for (binding, reason) in [
        (json!({"source":"A","version":1}), "契约版本"),
        (json!({"source":"B","version":2}), "契约来源"),
        (
            json!({"source":"B","version":2,"update":{"base_version":2,"document":doc,
                "selections":[{"index":0,"notes":"other"}]}}),
            "契约来源",
        ),
    ] {
        input["contract"] = binding;
        let err = rpc(root, "qa_preview", input.clone()).unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    assert_eq!(
        web.call("contract_get", json!({"source":"B"}))["version"],
        2
    );
    assert_eq!(web.call("list_history", json!({}))["history"], json!([]));
    assert_eq!(web.call("qa_list", json!({}))["reports"], json!([]));
}

#[test]
fn qa_staged_contract_is_read_only_until_confirmed_then_tests_and_exports_that_revision() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let web = workspace::Web::start(root);
    let call = |name: &str, args: Value| rpc(root, name, args).unwrap();
    let saved = web.call(
        "save_environment",
        json!({"name":"qa","variables":{"base_url":web.origin}}),
    );
    assert_eq!(saved["name"], "qa");
    // A run using the old schema would fail the enum check.
    let mut doc = json!({"openapi":"3.0.3","paths":{"/echo":{"get":{
        "operationId":"echo","responses":{"200":{"description":"OK","content":{"application/json":{
            "schema":{"type":"object","required":["method"],"properties":{"method":{"type":"string","enum":["POST"]}}}
        }}}}
    }}}});
    let imported = call(
        "contract_apply",
        json!({"source":"Echo","base_version":0,"document":doc}),
    );
    assert_eq!(imported["version"], 1);
    let generated = call(
        "contract_generate",
        json!({"source":"Echo","version":1,"operation_id":"op1","rules":["normal"]}),
    );
    let id = &generated["cases"][0]["id"];
    let approved = call(
        "contract_save_cases",
        json!({"source":"Echo","base_version":1,"operation_id":"op1","cases":[{"id":id,"confirmed":true}]}),
    );
    assert_eq!(approved["version"], 2);
    doc["paths"]["/echo"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]
        ["method"]["enum"] = json!(["GET"]);
    let mut args = json!({"environment":"qa","build":"echo3","execution":"echo3-1","contract":{
        "source":"Echo","version":2,"update":{"source":"Echo","base_version":2,"document":doc,
            "selections":[{"index":0,"notes":"更新后的响应方法"}]}
    }});
    assert_eq!(call("qa_preview", args.clone())["requests"], 1);
    // A pinned plan must refresh its schema when the same source is explicitly updated.
    let old_plan = call("contract_plan", json!({"source":"Echo","version":2}));
    let saved = call(
        "qa_save_plan",
        json!({"plan":"echo","base_version":0,"contract":{"source":"Echo","version":2},"cases":old_plan["cases"]}),
    );
    assert_eq!(saved["version"], 1);
    args["plan"] = json!("echo");
    let preview = call("qa_preview", args.clone());
    assert_eq!(preview["can_run"], true);
    assert_eq!(preview["blocked"], json!([]));
    assert_eq!(preview["requests"], 1);
    assert_eq!(preview["contract"]["version"], 3);
    assert_eq!(preview["changes"]["changes"][0]["affected_cases"][0], *id);
    assert_eq!(call("contract_get", json!({"source":"Echo"}))["version"], 2);
    assert_eq!(call("list_history", json!({}))["history"], json!([]));
    assert_eq!(call("qa_list", json!({}))["reports"], json!([]));
    assert!(!root.join("exports").exists());

    args["confirm"] = preview["confirm"].clone();
    args["wait"] = json!(true);
    let report = call("qa_run", args.clone());
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(report["results"][0]["id"], *id);
    assert_eq!(report["results"][0]["contract"]["version"], 3);
    assert!(
        report["results"][0]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["rule"] == "schema" && c["passed"] == true)
    );
    assert_eq!(report["contract"]["version"], 3);
    assert_eq!(call("contract_get", json!({"source":"Echo"}))["version"], 3);
    let export = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["format"] == "docs")
        .unwrap();
    let md = std::fs::read_to_string(export["path"].as_str().unwrap()).unwrap();
    assert!(md.contains("Echo · v3") && md.contains("更新后的响应方法") && !md.contains("POST"));
    let old = call("contract_export", json!({"source":"Echo","version":2}));
    assert!(old["content"].as_str().unwrap().contains("POST"));
    assert_eq!(call("qa_run", args)["replayed"], true);
    assert_eq!(
        call("list_history", json!({}))["history"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // The saved plan still points to v2. A failed run with a staged update
    // must retry the actual v4 checks without creating yet another revision.
    doc["paths"]["/echo"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]
        ["method"]["enum"] = json!(["PUT"]);
    let mut changed = json!({"plan":"echo","environment":"qa","build":"v4","execution":"echo4",
        "wait":true,"contract":{"source":"Echo","version":3,"update":{"base_version":3,"document":doc,
        "selections":[{"index":0}]}}});
    changed["confirm"] = call("qa_preview", changed.clone())["confirm"].clone();
    let failed = call("qa_run", changed);
    assert_eq!(failed["state"], "failed", "{failed}");
    assert_eq!(failed["contract"]["version"], 4);
    let mut retry = json!({"environment":"qa","build":"v4-retry","execution":"echo4-retry",
        "scope":"failed","baseline":failed["report_id"],"wait":true});
    let preview = call("qa_preview", retry.clone());
    assert_eq!(preview["contract"]["version"], 4);
    retry["confirm"] = preview["confirm"].clone();
    let retried = call("qa_run", retry);
    assert_eq!(retried["results"][0]["contract"]["version"], 4);
    assert_eq!(retried["comparison"]["changes"][0]["change"], "持续失败");
    assert_eq!(call("contract_get", json!({"source":"Echo"}))["version"], 4);
}

#[test]
fn samples_are_payloads_and_keep_the_openapi_dialect() {
    let dir = tempfile::tempdir().unwrap();
    let mut doc = fixture();
    let sample = json!({"links":"kept","x-note":"data","$ref":"#/components/schemas/Order","email":"do-not-share"});
    doc["paths"]["/orders"]["get"]["responses"]["200"]["content"]["application/json"]["example"] =
        sample.clone();
    doc["paths"]["/orders"]["get"]["parameters"].as_array_mut().unwrap().push(json!({"in":"query","name":"email","schema":{"type":"string","example":"do-not-share"}}));
    rpc(
        dir.path(),
        "contract_apply",
        json!({"source":"sample","document":doc,"base_version":0}),
    )
    .unwrap();
    let api = rpc(
        dir.path(),
        "contract_export",
        json!({"source":"sample","format":"openapi"}),
    )
    .unwrap();
    let api: Value = serde_json::from_str(api["content"].as_str().unwrap()).unwrap();
    assert_eq!(api["openapi"], "3.0.3");
    let example = &api["paths"]["/orders"]["get"]["responses"]["200"]["content"]["application/json"]
        ["example"];
    for key in ["links", "x-note", "$ref"] {
        assert_eq!(example[key], sample[key]);
    }
    assert!(example["email"].is_null());
    let data = rpc(
        dir.path(),
        "contract_generate",
        json!({"source":"sample","operation_id":"op1","limit":1}),
    )
    .unwrap();
    assert_eq!(
        data["cases"][0]["request"]["query"]["email"],
        "sample@example.invalid"
    );
}

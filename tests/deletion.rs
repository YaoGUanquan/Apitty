#[path = "common/workspace.rs"]
mod workspace;
use serde_json::json;
use workspace::{Web, mcp};

fn save_and_run(web: &Web) -> (i64, i64) {
    let saved = web.call(
        "save_request",
        json!({"request":{
            "collection":"本地示例", "name":"查询参数", "url":format!("{}/echo", web.origin)
        }}),
    );
    let request = saved["id"].as_i64().unwrap();
    let run = web.call("send_request", json!({"id":request}));
    assert_eq!(run["response"]["passed"], true);
    (request, run["id"].as_i64().unwrap())
}

#[test]
fn mixed_selection_deletes_only_the_named_ids_across_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let web = Web::start(tmp.path());
    let (first, run1) = save_and_run(&web);
    let (second, run2) = save_and_run(&web);
    let (third, run3) = save_and_run(&web);
    let selection = json!({
        "request_ids":[first,third], "collection":"本地示例", "run_ids":[run1,run2], "samples":["GET","POST"]
    });
    let reply = mcp(tmp.path(), "delete_items", selection);
    assert_eq!(reply["structuredContent"]["deleted"], 6);
    let requests = web.call("list_requests", json!({}));
    let history = web.call("list_history", json!({}));
    assert_eq!(requests["requests"].as_array().unwrap().len(), 1);
    assert_eq!(requests["requests"][0]["id"], second);
    assert_eq!(history["history"].as_array().unwrap().len(), 1);
    assert_eq!(history["history"][0]["id"], run3);
    drop(web);

    let web = Web::start(tmp.path());
    assert_eq!(web.call("list_samples", json!({}))["samples"], json!([]));
    assert_eq!(web.call("get_run", json!({"id":run3}))["request_id"], third);
    let saved = web.call("get_request", json!({"id":second}));
    assert_eq!(saved["request"]["collection"], "本地示例");
    assert_eq!(
        web.call("delete_items", json!({"run_ids":[run3]}))["deleted"],
        1
    );
    assert_eq!(web.call("list_history", json!({}))["history"], json!([]));
    assert_eq!(web.call("get_request", json!({"id":second})), saved);
}

#[test]
fn invalid_or_stale_selections_leave_every_remaining_item_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let web = Web::start(tmp.path());
    let (request, run) = save_and_run(&web);
    assert_eq!(
        web.call("delete_items", json!({"samples":["GET"]}))["deleted"],
        1
    );
    let remaining = json!(["POST"]);
    assert_eq!(
        mcp(tmp.path(), "list_samples", json!({}))["structuredContent"]["samples"],
        remaining
    );
    for input in [
        json!({}),
        json!({"run_ids":[]}),
        json!({"request_ids":[0]}),
        json!({"run_ids":[-1]}),
        json!({"request_ids":[request,request]}),
        json!({"request_ids":[request], "collection":"其他分组"}),
        json!({"collection":"本地示例", "run_ids":[run]}),
        json!({"run_ids":[run,run]}),
        json!({"samples":["POST","POST"]}),
        json!({"samples":["PUT"]}),
        json!({"request_ids":[request], "all":true}),
        json!({"request_ids":[request], "run_ids":[run,run+1], "samples":["POST"]}),
        json!({"request_ids":[request], "run_ids":[run], "samples":["POST","GET"]}),
    ] {
        let result = web.call("delete_items", input);
        assert!(result["error"].is_string(), "{result}");
    }
    assert_eq!(web.call("list_samples", json!({}))["samples"], remaining);
    assert_eq!(
        web.call("get_request", json!({"id":request}))["id"],
        request
    );
    assert_eq!(
        web.call("delete_items", json!({"request_ids":[request]}))["deleted"],
        1
    );
    assert_eq!(web.call("list_requests", json!({}))["requests"], json!([]));
    assert_eq!(
        web.call("get_run", json!({"id":run}))["request_id"],
        request
    );
}

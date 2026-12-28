#[path = "common/workspace.rs"]
mod workspace;
use serde_json::json;
use workspace::{Web, mcp};

#[test]
fn design_assets_are_local_versioned_and_validate_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let id = "a".repeat(32);
    let mut asset =
        json!({"id":id,"version":0,"kind":"auth","name":"登录","content":"Bearer literal"});
    assert!(web.call("design_save", asset.clone())["error"].is_string());
    asset["content"] = json!("Bearer {{token}}");
    let mut saved = web.call("design_save", asset.clone());
    assert_eq!(saved["version"], 1, "{saved}");
    assert!(web.call("design_save", asset)["error"].is_string());
    drop(web);
    let web = Web::start(dir.path());
    assert_eq!(web.call("design_get", json!({"id":id})), saved);
    assert_eq!(
        Web::start(other.path()).call("design_list", json!({}))["items"],
        json!([])
    );
    assert_ne!(
        mcp(dir.path(), "design_get", json!({"id":id}))["isError"],
        false
    );
    saved["name"] = json!("更新");
    assert_eq!(web.call("design_save", saved.clone())["version"], 2);
    assert!(web.call("design_delete", json!({"id":id,"version":1}))["error"].is_string());
    assert_eq!(
        web.call("design_delete", json!({"id":id,"version":2}))["deleted"],
        true
    );
    assert!(web.call("design_save", saved)["error"].is_string());
    assert_eq!(web.call("design_list", json!({}))["items"], json!([]));
    for content in ["true", "{", r#"{"password":"literal"}"#] {
        assert!(
            web.call(
                "design_save",
                json!({"id":id,"version":0,"kind":"model","name":"model","content":content})
            )["error"]
                .is_string()
        );
    }
}

#[test]
fn catalog_only_associates_results_with_the_executed_suite_version() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let request = web.call(
        "save_request",
        json!({"request":{"name":"echo","url":format!("{}/echo",web.origin)}}),
    );
    let mut plan = json!({"plan":"alpha","name":"A","base_version":0,"cases":[
        {"id":"same","name":"echo","kind":"request","request_id":request["id"],"tags":["smoke"]}
    ]});
    assert_eq!(web.call("qa_save_plan", plan.clone())["version"], 1);
    let mut args =
        json!({"plan":"alpha","execution":"first","environment":"本地环境","build":"v1"});
    args["confirm"] = web.call("qa_preview", args.clone())["confirm"].clone();
    args["wait"] = json!(true);
    let run = web.call("qa_run", args);
    assert_eq!(run["passed"], true, "{run}");
    let mut other = plan.clone();
    other["plan"] = json!("beta");
    assert_eq!(web.call("qa_save_plan", other)["version"], 1);
    let rows = web.call("case_catalog", json!({"request_id":request["id"]}));
    assert_eq!(rows["items"][0]["status"], "passed", "{rows}");
    assert_eq!(rows["items"][0]["report"], run["report_id"]);
    assert!(rows["items"][1]["status"].is_null());
    assert_eq!(
        web.call("case_catalog", json!({"kind":"scenario"}))["items"],
        json!([])
    );
    plan["base_version"] = json!(1);
    assert_eq!(web.call("qa_save_plan", plan)["version"], 2);
    let rows = web.call("case_catalog", json!({}));
    assert_eq!(rows["items"][0]["version"], 2);
    assert!(rows["items"][0]["status"].is_null());
}

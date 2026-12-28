#[path = "common/workspace.rs"]
mod workspace;
use serde_json::json;
use workspace::{Web, mcp};

#[test]
fn local_default_fills_empty_workspaces_and_preserves_existing_environments() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let env = web.call("list_environments", json!({}));
    assert_eq!(
        env["environments"],
        json!([{"name":"本地环境","variables":{"base_url":"http://127.0.0.1:8080"}}])
    );
    web.call("delete_environment", json!({"name":"本地环境"}));
    drop(web);
    let web = Web::start(dir.path());
    assert_eq!(
        web.call("list_environments", json!({}))["environments"],
        env["environments"]
    );

    let old = tempfile::tempdir().unwrap();
    let custom =
        json!({"name":"本地环境","variables":{"base_url":"http://127.0.0.1:8081","id":"7"}});
    mcp(old.path(), "save_environment", custom.clone());
    let upgraded = Web::start(old.path());
    assert_eq!(
        upgraded.call("list_environments", json!({}))["environments"],
        json!([custom])
    );
}

#[test]
fn environment_edits_preserve_order_and_roll_back_on_collision() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let edit = |original: &str, name: &str| {
        web.call("edit_environment", json!({"original":original,"environment":{"name":name,"variables":{"id":"7"}},"order":["本地环境",name]}))
    };
    assert_eq!(edit("", "qa")["name"], "qa");
    assert!(edit("qa", "本地环境")["error"].is_string());
    assert_eq!(edit("qa", "test")["name"], "test");
    web.call(
        "save_environment_order",
        json!({"order":["test","本地环境"]}),
    );
    drop(web);
    let web = Web::start(dir.path());
    assert_eq!(
        web.call("environment_order", json!({})),
        json!(["test", "本地环境"])
    );
    let list = web.call("list_environments", json!({}));
    assert_eq!(list["environments"][0]["variables"]["id"], "7");
    assert_eq!(
        list["environments"][1]["variables"]["base_url"],
        "http://127.0.0.1:8080"
    );
}

#[test]
fn moves_are_atomic_preserve_edits_and_reject_stale_folders() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let save = |name| {
        web.call(
            "save_request",
            json!({"request":{"collection":"A","name":name,"url":"https://example.test/"}}),
        )["id"]
            .as_i64()
            .unwrap()
    };
    let a = save("one");
    let b = save("two");
    let edit =
        |revision, change| web.call("library_edit", json!({"revision":revision,"change":change}));
    assert_eq!(
        edit(0, json!({"action":"create","name":"B"}))["saved"],
        true
    );
    assert!(edit(0, json!({"action":"create","name":"C"}))["error"].is_string());
    assert_eq!(
        edit(
            1,
            json!({"action":"folder","name":"B","target":"A","after":true})
        )["saved"],
        true
    );
    assert_eq!(
        edit(
            2,
            json!({"action":"move","id":a,"from":"A","target":"A","anchor":b,"after":false})
        )["saved"],
        true
    );
    assert_eq!(
        web.call("library_layout", json!({}))["order"]["A"],
        json!([a, b])
    );
    mcp(
        dir.path(),
        "save_request",
        json!({"id":a,"request":{"collection":"A","name":"edited","url":"https://example.test/new"}}),
    );
    let change = json!({"action":"move","id":a,"from":"A","target":"B","after":false});
    let mut stale = change.clone();
    stale["anchor"] = json!(b);
    assert!(edit(3, stale)["error"].is_string());
    assert_eq!(edit(3, change.clone())["saved"], true);
    assert!(edit(4, change)["error"].is_string());
    assert!(edit(4, json!({"action":"delete","name":"A","ids":[]}))["error"].is_string());
    assert_eq!(
        edit(4, json!({"action":"delete","name":"A","ids":[b]}))["saved"],
        true
    );
    drop(web);
    let web = Web::start(dir.path());
    let state = web.call("library_layout", json!({}));
    assert_eq!(state["folders"], json!(["B"]));
    assert_eq!(state["order"]["B"], json!([a]));
    let request = web.call("get_request", json!({"id":a}));
    assert_eq!(request["request"]["name"], "edited");
    assert_eq!(request["request"]["collection"], "B");
    assert_eq!(
        web.call("list_requests", json!({}))["requests"][0]["collection"],
        "B"
    );
}

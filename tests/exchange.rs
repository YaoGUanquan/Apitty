//! Export from a real workspace via stdio, then import through the authenticated
//! workbench. No requests are sent to the endpoints in these fixtures.
#[path = "common/workspace.rs"]
mod workspace;
use serde_json::{Value, json};
use std::{fs, path::Path};
use workspace::{Web, mcp};

fn preview(dir: &Path, args: Value) -> Value {
    let mut result = mcp(dir, "export_collection", args);
    assert_eq!(result["isError"], false, "{}", result["content"]);
    result["structuredContent"].take()
}

fn save(web: &Web, request: Value) -> Value {
    let saved = web.call("save_request", json!({"request":request}));
    assert!(saved["id"].is_number(), "{saved}");
    saved
}

#[test]
fn both_targets_roundtrip_variables_examples_and_mapped_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let group = "订单 / 维护";
    let first = save(
        &web,
        json!({
            "name":"更新状态","method":"PATCH","collection":group,
            "url":"{{order_api}}/api/v2/orders/{{id}}?view=short%20list",
            "query":{"lang":"{{lang}}","sort":"a+b & c"},"headers":{"X-Mode":"preview"},
            "body_type":"json","body":"{\"state\":\"open\",\"num\":9007199254740993}",
            "description":"订单状态变更","parameter_docs":{"path.id":"订单编号","query.view":"显示模式","header.X-Mode":"模式","query.sort":"排序"},
            "response_example":"{\"ok\":true,\"seq\":9007199254740993}","expect":{"status":200}
        }),
    );
    let second = save(
        &web,
        json!({"name":"提交","method":"POST","collection":group,
        "url":"https://example.invalid:8443/prefix/submit/","body_type":"form",
        "body":"name=blue+sky&ref={{id}}","parameter_docs":{"field.name":"名称"}}),
    );
    let dest = dir.path().join("其他导出");
    let settings = web.call(
        "output_configure",
        json!({"folders":{"other":dest},"create_missing":true}),
    );
    assert_eq!(settings["effective"]["other"], json!(dest));
    let args = json!({"format":"postman","collection":group});
    let result = preview(dir.path(), args.clone());
    assert_eq!(result["format"], "postman");
    assert!(result.get("file").is_none());
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    let doc = &result["document"];
    assert_eq!(doc["info"]["name"], group);
    assert!(doc["info"]["schema"].as_str().unwrap().contains("v2.1.0"));
    assert_eq!(doc["item"].as_array().unwrap().len(), 2);
    let url = &doc["item"][0]["request"]["url"];
    assert_eq!(url["host"], json!(["{{order_api}}"]));
    assert_eq!(url["path"], json!(["api", "v2", "orders", "{{id}}"]));
    assert_eq!(url["variable"][0]["description"], "订单编号");
    assert!(url["raw"].as_str().unwrap().contains("lang={{lang}}"));
    assert_eq!(doc["item"][1]["request"]["url"]["port"], "8443");
    let saved = preview(
        dir.path(),
        json!({"format":"apifox","collection":group,"save":true,"raw":true}),
    );
    assert!(saved["warnings"].to_string().contains("导入 Postman"));
    assert!(saved.get("document").is_none());
    let path = Path::new(saved["file"]["path"].as_str().unwrap());
    assert_eq!(path.parent(), Some(dest.as_path()));
    let file = fs::read_to_string(path).unwrap();
    assert_eq!(file, saved["content"]);
    assert_eq!(serde_json::from_str::<Value>(&file).unwrap(), *doc);
    let other = dir.path().join("仅本次保存");
    let mut manual = json!({"category":"other","stem":"orders","ext":"json","directory":other,
        "content":file,"exchange":args,"create_missing":true});
    let copied = web.call("output_save_as", manual.clone());
    assert_eq!(copied["path"], json!(other.join("orders.json")));
    assert_eq!(fs::read_to_string(other.join("orders.json")).unwrap(), file);
    manual["content"] = json!("{\"event\":[{\"script\":{\"exec\":[\"untrusted\"]}}]}");
    assert!(web.call("output_save_as", manual)["error"].is_string());
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    assert_eq!(
        web.call("output_settings", json!({}))["effective"]["other"],
        json!(dest)
    );
    let imported = web.call("import_collection", json!({"document":file}));
    assert_eq!(imported["imported"], 2, "{imported}");
    for (i, old) in [&first, &second].into_iter().enumerate() {
        let imported = web.call("get_request", json!({"id":imported["ids"][i]}));
        let req = &imported["request"];
        for key in [
            "name",
            "method",
            "collection",
            "body",
            "body_type",
            "headers",
            "description",
            "response_example",
            "parameter_docs",
        ] {
            assert_eq!(req[key], old["request"][key], "{i} / {key}");
        }
        if i == 0 {
            assert_eq!(
                req["query"],
                json!({"view":"short list","lang":"{{lang}}","sort":"a+b & c"})
            );
            assert_eq!(req["url"], "{{order_api}}/api/v2/orders/{{id}}");
        } else {
            assert_eq!(req["url"], old["request"]["url"]);
        }
    }
    let one = preview(
        dir.path(),
        json!({"format":"apifox","request_id":second["id"]}),
    );
    let reusable = web.call(
        "preview_import",
        json!({"document":one["document"],"use_base_url":true}),
    );
    assert_eq!(reusable["items"][0]["url"], "{{base_url}}/prefix/submit/");
    assert_eq!(web.call("get_request", json!({"id":first["id"]})), first);
}

#[test]
fn mixed_origins_and_http_routes_survive_reimport_while_local_paths_are_masked() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    for (name, url) in [
        ("feed", "{{base_url}}/home/feed"),
        ("user", "https://other.example/api/Users/42"),
    ] {
        save(
            &web,
            json!({"name":name,"collection":"mixed","url":url,
            "description":"/home/private-marker/notes.txt",
            "response_example":"{\"path\":\"/Users/private-marker/local.json\"}"}),
        );
    }
    let exported = preview(dir.path(), json!({"format":"postman","collection":"mixed"}));
    assert!(!exported.to_string().contains("private-marker"));
    let doc = &exported["document"];
    let imported = web.call(
        "import_collection",
        json!({
            "document":doc,"use_base_url":true,"collection":"copied"
        }),
    );
    assert_eq!(imported["imported"], 2, "{imported}");
    assert_eq!(imported["base_urls"], json!([]));
    assert_eq!(imported["items"][0]["url"], "{{base_url}}/home/feed");
    assert_eq!(
        imported["items"][1]["url"],
        "https://other.example/api/Users/42"
    );
    let copy = preview(dir.path(), json!({"format":"apifox","collection":"copied"}));
    assert_eq!(copy["document"]["item"], doc["item"]);
}

#[test]
fn credentials_scripts_custom_fields_and_files_do_not_escape_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let policy = web.call(
        "qa_retention",
        json!({"policy":{"mask":["clientRef"]},"save":true}),
    );
    assert_eq!(policy["policy"]["mask"], json!(["clientRef"]));
    let file = web.call(
        "upload_attachment",
        json!({"data_base64":"bWFya2Vy","offset":0}),
    );
    let file_id = file["id"].as_str().unwrap();
    let group = "脱敏";
    save(
        &web,
        json!({"name":"上传","collection":group,"method":"POST","url":"{{base_url}}/upload?clientRef=marker&show=yes",
        "headers":{"Authorization":"Bearer {{token}}","Cookie":"{{cookie}}","X-Info":"Bearer marker"},
        "fields":{"clientREF":"marker","message":"ok"},"body_type":"multipart",
        "files":[{"field":"photo","filename":"marker.png","id":file_id}],
        "parameter_docs":{"field.message":"D:\\private\\marker.txt"}}),
    );
    save(
        &web,
        json!({"name":"保存","collection":group,"method":"POST","url":"{{base_url}}/save",
        "description":"<script>marker()</script>","body_type":"json",
        "body":"{\"data\":[{\"clientRef\":\"marker\",\"count\":2}],\"script\":\"marker()\"}",
        "response_example":"{\"clientRef\":\"marker\",\"path\":\"/home/marker/a\",\"notes\":\"Bearer marker\"}"}),
    );
    let result = preview(
        dir.path(),
        json!({"format":"postman","collection":group,"save":true}),
    );
    let text = fs::read_to_string(result["file"]["path"].as_str().unwrap()).unwrap();
    for private in [
        file_id,
        "marker",
        "bWFya2Vy",
        "Authorization",
        "Cookie",
        "<script>",
        "D:\\\\",
        "/home/",
    ] {
        assert!(!text.contains(private));
        assert!(!result.to_string().contains(private));
    }
    let items = &result["document"]["item"];
    assert_eq!(
        items[0]["request"]["url"]["raw"],
        "{{base_url}}/upload?show=yes"
    );
    assert!(
        items[1]["request"]["body"]["raw"]
            .as_str()
            .unwrap()
            .contains("\"count\":2")
    );
    let import = web.call("preview_import", json!({"document":text}));
    assert_eq!(import["items"][0]["missing_files"], json!(["photo"]));
    assert_eq!(import["items"][0]["needs_input"], true);
}

#[test]
fn rejected_selection_never_writes_a_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let web = Web::start(dir.path());
    let saved = save(
        &web,
        json!({"name":"示例","collection":"demo","url":"{{base_url}}/test"}),
    );
    for mut args in [
        json!({"format":"postman","request_id":saved["id"],"collection":"demo"}),
        json!({"format":"other","collection":"demo"}),
        json!({"format":"postman","collection":"unknown"}),
        json!({"format":"postman","request_id":saved["id"],"directory":"untrusted"}),
    ] {
        args["save"] = json!(true);
        assert_eq!(mcp(dir.path(), "export_collection", args)["isError"], true);
    }
    assert!(!dir.path().join("exports").exists());
}

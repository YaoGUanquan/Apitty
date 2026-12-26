//! Run import tools over the actual MCP boundary; each call reopens the same
//! isolated file, exercising persistence as well as conversion.
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn call(dir: &Path, name: &str, args: Value) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_apitty"))
        .arg("mcp")
        .env("APITTY_DATA_DIR", dir)
        .env_remove("APITTY_ALLOWED_ORIGINS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"import-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let data = String::from_utf8(output.stdout).unwrap();
    assert!(
        !data.contains("do-not-persist"),
        "an imported credential escaped"
    );
    let mut reply: Value = serde_json::from_str(data.lines().last().unwrap()).unwrap();
    assert_eq!(reply["id"], 2);
    if reply["result"]["isError"] == true {
        return Err(reply["result"]["content"][0]["text"].to_string());
    }
    let result = reply["result"]["structuredContent"].take();
    assert!(result.is_object());
    Ok(result)
}

#[test]
fn postman_preview_and_import_omit_file_paths_scripts_and_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let input = json!({"document":{
        "info":{"name":"Demo","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item":[{"name":"Cases","item":[
            {"name":"Search","request":{
                "method":"POST","description":{"content":"Use name"},
                "url":{"raw":"{{host}}/user/:id?q=a&off=b","query":[
                    {"key":"q","value":"a","description":"keyword"},
                    {"key":"off","value":"b","disabled":true}]},
                "header":[{"key":"Authorization","value":"Bearer do-not-persist"}],
                "body":{"mode":"raw","raw":"{\"password\":\"do-not-persist\"}","options":{"raw":{"language":"json"}}}
            },"event":[{"listen":"test","script":{"exec":["throw 'do-not-persist'"]}}],
            "response":[{"body":"{\"ok\":true,\"token\":\"do-not-persist\"}"}]},
            {"name":"Upload","request":{"method":"PUT","url":"https://example.test","body":{"mode":"file","file":{"src":"do-not-persist"}}},
            "response":[{"body":"<data><token>do-not-persist</token></data>"}]},
            {"name":"GraphQL","request":{"method":"POST","url":"https://example.test","body":{"mode":"graphql"}}}
        ]}]
    }});
    let preview = call(root, "preview_import", input.clone()).unwrap();
    assert_eq!(preview["format"], "Postman");
    assert_eq!(preview["count"], 2);
    assert_eq!(preview["skipped"], 1);
    assert_eq!(preview["skipped_items"][0]["index"], 3);
    assert_eq!(preview["items"][1]["missing_files"], json!(["file"]));
    assert_eq!(preview["items"][1]["needs_input"], true);
    assert_eq!(
        call(root, "list_requests", json!({})).unwrap()["requests"],
        json!([])
    );
    let imported = call(root, "import_collection", input).unwrap();
    assert_eq!(preview["items"], imported["items"]);
    let saved = call(root, "get_request", json!({"id":imported["ids"][0]})).unwrap();
    let request = &saved["request"];
    assert_eq!(request["url"], "{{host}}/user/{{id}}");
    assert_eq!(request["collection"], "Cases");
    assert_eq!(request["query"], json!({"q":"a"}));
    assert_eq!(request["parameter_docs"]["query.q"], "keyword");
    assert_eq!(request["body_type"], "json");
    assert_eq!(request["headers"]["Authorization"], "Bearer {{token}}");
    assert_eq!(request["body"], "{\"password\":\"{{password}}\"}");
    assert_eq!(request["response_example"], "{\"ok\":true,\"token\":null}");
    let upload = json!({"id":imported["ids"][1]});
    let saved = call(root, "get_request", upload.clone()).unwrap();
    assert_eq!(saved["request"]["body_type"], "binary");
    assert!(saved["request"].get("response_example").is_none());
    assert!(
        call(root, "send_request", upload)
            .unwrap_err()
            .contains("补充附件")
    );
}

#[test]
fn xml_content_type_without_postman_language_checks_secrets_and_keeps_valid_xml() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let postman = |mime: &str, xml: &str| {
        json!({"request":{
            "method":"POST","url":"https://example.test/xml",
            "header":[{"key":"content-Type","value":mime}],
            "body":{"mode":"raw","raw":xml}
        }})
    };
    let args = json!({"document":{"item":[
        postman("Application/XML; charset=UTF-8", "<token>do-not-persist</token>"),
        postman("text/xml", "<data password='do-not-persist'/>"),
        postman("application/soap+xml; charset=utf-8", "<data><token>{{token}}</token></data>")
    ]}});
    let imported = call(root, "import_collection", args).unwrap();
    assert_eq!(imported["skipped"], 2);
    assert_eq!(imported["count"], 1);
    let saved = call(root, "get_request", json!({"id":imported["ids"][0]})).unwrap();
    assert_eq!(saved["request"]["body_type"], "xml");
    assert_eq!(
        saved["request"]["body"],
        "<data><token>{{token}}</token></data>"
    );
    let mut request = json!({"url":"https://example.test/xml", "response_example":"<ok/>"});
    call(root, "export_markdown", json!({"request":request})).unwrap();
    request["response_example"] = json!("<data><token>do-not-persist</token></data>");
    for tool in ["save_request", "export_markdown"] {
        assert!(call(root, tool, json!({"request":request})).is_err());
    }
}

#[test]
fn multipart_templates_are_saved_but_require_input_before_sending() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let args = json!({"base_url":"https://example.test","document":{"apiCollection":[
        {"name":"Form","api":{"method":"post","path":"/form",
            "requestBody":{"type":"multipart/form-data","parameters":[
                {"name":"avatar","type":"file","description":"JPEG","value":"do-not-persist"},
                {"name":"ignored","type":"file","enable":false},
                {"name":"color","type":"text","value":"red"}
            ]}}},
        {"name":"Empty","api":{"method":"post","path":"/empty",
            "requestBody":{"type":"multipart/form-data","parameters":[]}}}
    ]}});
    let data = call(root, "import_collection", args).unwrap();
    assert_eq!(data["count"], 2);
    assert_eq!(data["items"][0]["needs_input"], true);
    assert_eq!(data["items"][1]["needs_input"], true);
    let form = json!({"id":data["ids"][0]});
    let empty = json!({"id":data["ids"][1]});
    let saved = call(root, "get_request", form.clone()).unwrap();
    assert_eq!(saved["request"]["fields"], json!({"color":"red"}));
    assert_eq!(saved["request"]["missing_files"], json!(["avatar"]));
    let doc = call(root, "export_markdown", form.clone()).unwrap();
    assert!(
        doc["markdown"]
            .as_str()
            .unwrap()
            .contains("文件字段 · JPEG")
    );
    assert!(
        call(root, "send_request", form)
            .unwrap_err()
            .contains("补充附件")
    );
    assert!(
        call(root, "send_request", empty)
            .unwrap_err()
            .contains("multipart")
    );
}

#[test]
fn openapi_multipart_file_examples_cannot_turn_into_text_fields() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = call(
        root,
        "import_collection",
        json!({"document":{
            "openapi":"3.1.0","paths":{"/upload":{"post":{"requestBody":{"content":{
                "multipart/form-data":{
                    "schema":{"type":"object","properties":{
                        "image":{"type":"string","format":"binary"},"title":{"type":"string"}
                    }},
                    "example":{"image":"do-not-persist","title":"note"}
                }
            }}}}}
        }}),
    )
    .unwrap();
    assert_eq!(data["count"], 1);
    let saved = call(root, "get_request", json!({"id":data["ids"][0]})).unwrap();
    assert_eq!(saved["request"]["fields"], json!({"title":"note"}));
    assert_eq!(saved["request"]["missing_files"], json!(["image"]));
}

#[test]
fn apifox_folders_parameters_and_examples_survive_markdown_export() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let args = json!({"base_url":"https://example.test/api","document":{
        "apifoxProject":"1.0.0","info":{"name":"Work"},
        "apiCollection":[{"name":"Teacher","items":[{"name":"Exam","items":[
            {"name":"Create","api":{
                "method":"post","path":"/classes/{id}","description":"Create <b>exam</b>",
                "parameters":{"path":[{"name":"id","description":"class ID","required":true}],
                    "query":[{"name":"sort","sampleValue":"asc","description":"order"}],
                    "header":[{"name":"X-Region","example":"A"}]},
                "requestBody":{"type":"application/json","examples":[{"value":"{\"name\":\"term\"}"}]},
                "responseExamples":[{"name":"OK","data":"{\"code\":0}"}]
            }}
        ]}]}]
    }});
    let data = call(root, "import_collection", args).unwrap();
    assert_eq!(data["format"], "Apifox");
    let saved = call(root, "get_request", json!({"id":data["ids"][0]})).unwrap();
    let r = &saved["request"];
    assert_eq!(r["collection"], "Teacher / Exam");
    assert_eq!(r["url"], "https://example.test/api/classes/{{id}}");
    assert_eq!(r["query"]["sort"], "asc");
    assert_eq!(r["headers"]["X-Region"], "A");
    assert_eq!(r["body"], "{\"name\":\"term\"}");
    let result = call(
        root,
        "export_markdown",
        json!({"collection":"Teacher / Exam"}),
    )
    .unwrap();
    let md = result["markdown"].as_str().unwrap();
    assert!(md.contains("class ID") && md.contains("order") && md.contains("{\"code\":0}"));
    assert!(!md.contains("<b>"));
}

#[test]
fn openapi_yaml_resolves_local_refs_and_skips_external_bodies() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = r#"
openapi: 3.0.3
info: {title: Workspace, version: "1"}
servers:
  - url: https://example.test/v1
paths:
  /notes/{id}:
    parameters:
      - {name: id, in: path, required: true, description: Record}
    put:
      tags: [Notes]
      summary: Edit
      parameters:
        - {name: page, in: query, schema: {type: integer, default: 1}}
      requestBody:
        content:
          application/json:
            schema: {$ref: '#/components/schemas/Note'}
      responses:
        '200':
          description: OK
          content:
            application/json:
              example: {done: true}
  /external:
    post:
      requestBody: {$ref: 'https://example.invalid/ignore.json'}
components:
  schemas:
    Note:
      type: object
      properties:
        title: {type: string, description: Topic, example: Test}
"#;
    let data = call(root, "import_collection", json!({"document":source})).unwrap();
    assert_eq!(data["count"], 1);
    assert_eq!(data["skipped"], 1);
    let saved = call(root, "get_request", json!({"id":data["ids"][0]})).unwrap();
    let r = &saved["request"];
    assert_eq!(r["url"], "https://example.test/v1/notes/{{id}}");
    assert_eq!(r["collection"], "Notes");
    assert_eq!(r["query"]["page"], "1");
    assert_eq!(r["parameter_docs"]["body.title"], "Topic");
    assert_eq!(r["body"], r#"{"title":"Test"}"#);
    assert_eq!(r["response_example"], r#"{"done":true}"#);
}

#[test]
fn invalid_input_and_overflow_do_not_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let items = vec![json!({"request":"https://example.test/api"}); 501];
    for doc in [
        json!({}),
        json!({"item":items}),
        json!("{bad do-not-persist"),
        json!("openapi: 3.0.0\npaths: &a {}\ncopy: *a"),
    ] {
        assert!(call(root, "import_collection", json!({"document":doc})).is_err());
    }
    assert_eq!(
        call(root, "list_requests", json!({})).unwrap()["requests"],
        json!([])
    );
}

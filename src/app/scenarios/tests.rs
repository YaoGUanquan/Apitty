use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::Mutex,
    thread,
};

fn sandbox(root: &std::path::Path) -> App {
    let app = App {
        store: crate::store::Store::open(&root.join("apitty.sqlite3")).unwrap(),
        data: root.into(),
        allowed: vec![],
        load: Default::default(),
        assistant: Default::default(),
        client: Default::default(),
    };
    app.store
        .save_env(&Environment {
            name: "qa".into(),
            ..Environment::default()
        })
        .unwrap();
    app
}

fn template(app: &App, raw: Value) -> Value {
    app.call("save_request", json!({"request":raw})).unwrap()["id"].clone()
}

fn fixture(
    listener: TcpListener,
    replies: Vec<(u16, &'static str)>,
) -> thread::JoinHandle<Vec<(String, String)>> {
    thread::spawn(move || {
        let mut calls = Vec::new();
        for (status, body) in replies {
            let (stream, _) = listener.accept().unwrap();
            let mut input = BufReader::new(stream);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            let mut size = 0;
            for header in input.by_ref().lines() {
                let h = header.unwrap();
                if h.is_empty() {
                    break;
                }
                if let Some(value) = h.to_ascii_lowercase().strip_prefix("content-length: ") {
                    size = value.parse().unwrap();
                }
            }
            let mut bytes = vec![0; size];
            input.read_exact(&mut bytes).unwrap();
            calls.push((line.trim().to_owned(), String::from_utf8(bytes).unwrap()));
            write!(input.get_mut(),"HTTP/1.1 {status} Fixture\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
        calls
    })
}

fn approved(app: &App, mut case: Value) -> Value {
    let info = preview(app, &case, "qa").unwrap();
    assert_eq!(info["blocked"], json!([]));
    case["approved_preview"] = info;
    case
}

fn make_scene(app: &App, base: &str) -> Value {
    let create = template(app, json!({"method":"POST","url":format!("{base}/items")}));
    let read = template(
        app,
        json!({"url":format!("{base}/items/{}","{{id}}"),"expect":{"json_equals":{"/state":"ready"}}}),
    );
    let cleanup = template(
        app,
        json!({"method":"DELETE","url":format!("{base}/items/{}","{{id}}"),"expect":{"status":204}}),
    );
    let binding =
        json!({"from":"create","pointer":"/id","type":"integer","target":"path","key":"id"});
    approved(
        app,
        json!({"kind":"scenario","origin":base,"steps":[{"id":"create","phase":"setup","request_id":create},{"id":"read","request_id":read,"bindings":[binding]},{"id":"close","phase":"cleanup","request_id":cleanup,"bindings":[binding]}]}),
    )
}

#[test]
fn scenario_cannot_expand_its_authority_or_use_missing_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let app = sandbox(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let scene = make_scene(&app, &base);
    assert_eq!(
        scene["approved_preview"]["writes"],
        json!(["create", "close"])
    );
    for (path, value) in [
        ("/steps/0/depends_on", json!(["read"])),
        ("/steps/1/request_id", json!(9999)),
        ("/origin", json!("https://example.invalid")),
        ("/steps/2/bindings/0/pointer", json!("/unrelated")),
    ] {
        let mut bad = scene.clone();
        if path == "/steps/0/depends_on" {
            bad["steps"][0]["depends_on"] = value;
        } else {
            *bad.pointer_mut(path).unwrap() = value;
        }
        assert_eq!(preview(&app, &bad, "qa").unwrap()["count"], 0);
        assert!(execute(&app, &bad, "qa", &|| false).is_err());
    }
    // Even a legitimate change within the origin invalidates an older write approval.
    app.call("save_request",json!({"id":scene["steps"][1]["request_id"],"request":{"url":format!("{base}/other/{}","{{id}}")}})).unwrap();
    assert!(execute(&app, &scene, "qa", &|| false).is_err());
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
}

#[test]
fn scenario_records_business_failure_missing_extract_and_cleanup_separately() {
    let dir = tempfile::tempdir().unwrap();
    let app = sandbox(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let scene = make_scene(&app, &base);
    let server = fixture(
        listener,
        vec![
            (201, r#"{"id":37}"#),
            (200, r#"{"state":"pending"}"#),
            (500, "{}"),
            (201, "{}"),
        ],
    );
    let first = execute(&app, &scene, "qa", &|| false).unwrap();
    assert_eq!(first["status"], "failed");
    assert_eq!(first["steps"][1]["reason"], "assertion");
    assert_eq!(first["cleanup"][0]["status"], "failed");
    let second = execute(&app, &scene, "qa", &|| false).unwrap();
    assert_eq!(second["status"], "blocked");
    assert_eq!(second["steps"][1]["status"], "blocked");
    assert_eq!(second["cleanup"][0]["status"], "blocked");
    let calls = server.join().unwrap();
    assert_eq!(calls[1].0, "GET /items/37 HTTP/1.1");
    assert_eq!(calls[2].0, "DELETE /items/37 HTTP/1.1");
    assert!(app.store.get_env("qa").unwrap().variables.is_empty());
}

#[test]
fn scenario_concurrent_typed_values_do_not_escape_or_cross_runs() {
    let dir = tempfile::tempdir().unwrap();
    let app = sandbox(dir.path());
    let captures = Mutex::new(Vec::new());
    thread::scope(|pool| {
        for (tag, body) in [
            (21, r#"{"id":21,"label":"a/b?c#d%"}"#),
            (46, r#"{"id":46,"label":"a/b?c#d%"}"#),
        ] {
            let app = &app;
            let captures = &captures;
            pool.spawn(move||{
                let listener=TcpListener::bind("127.0.0.1:0").unwrap();let base=format!("http://{}",listener.local_addr().unwrap());
                let one=template(app,json!({"url":format!("{base}/current")}));
                let two=template(app,json!({"method":"POST","url":format!("{base}/item/{}","{{path}}"),"body_type":"json","body":"{\"n\":null}"}));
                let scene=approved(app,json!({"kind":"scenario","origin":base,"steps":[{"id":"a","request_id":one},{"id":"b","request_id":two,"bindings":[
                    {"from":"a","pointer":"/label","type":"string","target":"path","key":"path"},
                    {"from":"a","pointer":"/label","type":"string","target":"query","key":"q"},
                    {"from":"a","pointer":"/id","type":"integer","target":"body","key":"/n"}
                ]}]}));
                let server=fixture(listener,vec![(200,body),(200,"{}")]);
                let report=execute(app,&scene,"qa",&||false).unwrap();
                assert_eq!(report["status"],"passed");
                let calls=server.join().unwrap();
                assert_eq!(calls[1].0,"POST /item/a%2Fb%3Fc%23d%25?q=a%2Fb%3Fc%23d%25 HTTP/1.1");
                assert_eq!(serde_json::from_str::<Value>(&calls[1].1).unwrap(),json!({"n":tag}));
                captures.lock().unwrap().push(tag);
            });
        }
    });
    assert_eq!(captures.into_inner().unwrap().len(), 2);
}

#[test]
fn scenario_stop_skips_ordinary_requests_but_attempts_explicit_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let app = sandbox(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let scene = make_scene(&app, &base);
    let server = fixture(listener, vec![(201, r#"{"id":72}"#), (204, "")]);
    let report = execute(&app, &scene, "qa", &|| {
        !app.store.history(1, None).unwrap().is_empty()
    })
    .unwrap();
    assert_eq!(report["status"], "cancelled");
    assert_eq!(report["steps"][1]["status"], "cancelled");
    assert_eq!(report["cleanup"][0]["status"], "passed");
    assert_eq!(server.join().unwrap()[1].0, "DELETE /items/72 HTTP/1.1");
}

#[test]
fn policy_rejects_unapproved_targets_changed_samples_and_missing_test_roles() {
    let dir = tempfile::tempdir().unwrap();
    let app = sandbox(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let request = template(&app, json!({"url":format!("{base}/fixtures/alpha")}));
    let mut args = json!({"environment":"qa","origin":base,"rules":[{"id":"eligible","role":"public","sample":"alpha","request_id":request,"allow":true,"status":200,"business":"/code","expected":0,"visible":["/code"]}]});
    let case = json!({"kind":"security","rules":["eligible"]});
    assert_eq!(preview(&app, &case, "qa").unwrap()["count"], 0);
    let mut wrong = args.clone();
    wrong["origin"] = json!("https://example.invalid");
    assert!(call(&app, "scenario_review", wrong, true).is_err());
    args["authorized"] = json!(true);
    args["review"] = call(&app, "scenario_review", args.clone(), true).unwrap();
    assert!(call(&app, "scenario_grant", args.clone(), false).is_err());
    call(&app, "scenario_grant", args.clone(), true).unwrap();
    let prior = approved(&app, case.clone());
    app.call(
        "save_request",
        json!({"id":request,"request":{"url":format!("{base}/fixtures/beta")}}),
    )
    .unwrap();
    assert!(execute(&app, &prior, "qa", &|| false).is_err());
    assert!(call(&app, "scenario_grant", args.clone(), true).is_err());
    args["rules"][0]["role"] = json!("qa");
    args["rules"][0]["credential"] = json!("MISSING_10435_FIXTURE");
    args["review"] = call(&app, "scenario_review", args.clone(), true).unwrap();
    call(&app, "scenario_grant", args, true).unwrap();
    assert!(
        preview(&app, &case, "qa").unwrap()["blocked"][0]
            .as_str()
            .unwrap()
            .contains("身份")
    );
    call(&app, "scenario_revoke", json!({"environment":"qa"}), true).unwrap();
    assert_eq!(
        call(&app, "scenario_catalog", json!({"environment":"qa"}), false).unwrap()["enabled"],
        false
    );
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
}

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

/// Return the actual wire request alongside its outcome, with no external network dependency.
fn exchange(request: Request, reply: String) -> (Outcome, String) {
    let (outcome, head, body) = wire_request(request, reply, Path::new("."));
    (outcome, head + &String::from_utf8(body).unwrap())
}

fn wire_request(mut request: Request, reply: String, data: &Path) -> (Outcome, String, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    request.url = format!("http://{}/test?keep=1", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let mut wire = String::new();
        while !wire.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut wire).unwrap() > 0);
        }
        let len = wire
            .lines()
            .find_map(|line| {
                let (key, val) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| val.trim().parse::<u64>().unwrap())
            })
            .unwrap_or(0);
        let mut body = vec![0; len as usize];
        reader.read_exact(&mut body).unwrap();
        reader.get_mut().write_all(reply.as_bytes()).unwrap();
        (wire, body)
    });
    let outcome = execute(&api_client().unwrap(), &request, data);
    assert!(outcome.status.is_some(), "{:?}", outcome.error);
    let (head, body) = worker.join().unwrap();
    (outcome, head, body)
}

#[test]
fn default_headers_match_wire_and_snapshot_without_changing_templates() {
    let reply = "HTTP/1.1 204 No Content\r\n\r\n";
    let mut request = Request {
        method: "POST".into(),
        body_type: "json".into(),
        body: Some("{}".into()),
        ..Default::default()
    };
    let verify = |request: &Request, expected: &[(&str, &str)]| {
        let sent = crate::privacy::snapshot(request, &Default::default());
        let (_, head, _) = wire_request(request.clone(), reply.into(), Path::new("."));
        for (key, expected) in expected {
            let actual: Vec<_> = head
                .lines()
                .filter_map(|line| line.split_once(": "))
                .filter(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| value)
                .collect();
            let recorded: Vec<_> = sent
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| value.as_str())
                .collect();
            assert_eq!(actual, recorded, "{key}");
            if expected.is_empty() {
                assert!(actual.is_empty(), "{key}");
            } else {
                assert_eq!(actual, [*expected], "{key}");
            }
        }
    };
    verify(
        &request,
        &[
            ("Accept", "*/*"),
            ("User-Agent", AGENT),
            ("Cache-Control", "no-cache"),
            ("Accept-Encoding", "gzip"),
            ("Content-Type", "application/json"),
        ],
    );
    assert!(request.headers.is_empty());
    assert!(json!(request).get("disabled_default_headers").is_none());
    request.disabled_default_headers = vec![
        "user-AGENT".into(),
        "Cache-Control".into(),
        "CONTENT-type".into(),
    ];
    request.headers.insert("rAnGe".into(), "bytes=0-3".into());
    verify(
        &request,
        &[
            ("Accept", "*/*"),
            ("User-Agent", ""),
            ("Cache-Control", ""),
            ("Accept-Encoding", "identity"),
            ("Content-Type", ""),
        ],
    );
    let custom = [
        ("ACCEPT", "application/json"),
        ("user-agent", "custom/1"),
        ("cache-CONTROL", "max-age=15"),
        ("Accept-encoding", "gzip"),
        ("content-type", "application/problem+json"),
    ];
    request
        .headers
        .extend(custom.map(|(key, value)| (key.to_owned(), value.to_owned())));
    verify(&request, &custom);
}

#[test]
fn rejects_unsupported_and_duplicate_default_header_switches() {
    let mut request = Request {
        url: "https://example.org".into(),
        ..Default::default()
    };
    for name in ["Host", "Accept", "Accept-Encoding", "X-Other"] {
        request.disabled_default_headers = vec![name.into()];
        assert!(validate_template(&request).is_err());
    }
    request.disabled_default_headers = vec!["User-Agent".into(), "user-agent".into()];
    assert!(validate(&request).is_err());
    request.body_type = "multipart".into();
    request.disabled_default_headers = vec!["content-type".into()];
    assert!(validate_template(&request).is_err());
}

#[test]
fn streams_zip_bytes_and_multipart_without_serializing_attachment_contents() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let zip = b"PK\x03\x04\x00\xff\x80opaque-file-content";
    let first = upload_attachment(
        data,
        json!({"data_base64": STANDARD.encode(&zip[..4]), "complete":false}),
    )
    .unwrap();
    let id = &first["id"];
    let mut request:Request = serde_json::from_value(json!({
        "method":"POST", "body_type":"binary",
        "files":[{"id":id,"filename":"archive.zip","mime":"application/zip","field":"document","size":1}]
    })).unwrap();
    assert!(resolve_files(data, &mut request).is_err());
    assert!(upload_attachment(data, json!({"id":id,"offset":1,"data_base64":"AAAA"})).is_err());
    let complete = upload_attachment(
        data,
        json!({"id":id, "offset":first["size"], "data_base64":STANDARD.encode(&zip[4..])}),
    )
    .unwrap();
    assert_eq!(complete["size"], zip.len());
    assert!(
        upload_attachment(
            data,
            json!({"id":id, "offset":zip.len(),"data_base64":"AAAA"})
        )
        .is_err()
    );
    resolve_files(data, &mut request).unwrap();
    assert_eq!(request.files[0].size, zip.len() as u64);
    let serialized = serde_json::to_string(&request).unwrap();
    assert!(!serialized.contains("opaque-file-content"));
    assert!(!serialized.contains("data_base64"));
    let reply = "HTTP/1.1 204 No Content\r\n\r\n";
    let (_, head, body) = wire_request(request.clone(), reply.into(), data);
    assert!(head.contains("content-type: application/zip\r\n"));
    assert_eq!(body, zip);
    assert_eq!(
        crate::privacy::snapshot(&request, &Default::default()).headers["Content-Type"],
        "application/zip"
    );
    request.disabled_default_headers.push("Content-Type".into());
    let (_, head, body) = wire_request(request.clone(), reply.into(), data);
    assert!(!head.contains("content-type:"));
    assert_eq!(body, zip);
    request.disabled_default_headers.clear();

    request.body_type = "multipart".into();
    request.fields.insert("purpose".into(), "示例".into());
    let (_, head, body) = wire_request(request.clone(), reply.into(), data);
    assert_eq!(head.matches("content-type:").count(), 1);
    assert_eq!(
        crate::privacy::snapshot(&request, &Default::default()).headers["Content-Type"],
        "multipart/form-data"
    );
    let boundary = head
        .lines()
        .find_map(|line| line.strip_prefix("content-type: multipart/form-data; boundary="))
        .unwrap();
    let mut expected = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\n示例\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"archive.zip\"\r\n\
         Content-Type: application/zip\r\n\r\n").into_bytes();
    expected.extend_from_slice(zip);
    expected.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    assert_eq!(body, expected);
    delete_attachment(data, json!({"id":id})).unwrap();
    assert!(resolve_files(data, &mut request).is_err());
}

#[test]
fn rejects_paths_malformed_chunks_conflicting_modes_and_untrusted_multipart_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    for args in [
        json!({"path":"test.zip","data_base64":"AA=="}),
        json!({"id":"../test.zip","data_base64":"AA=="}),
        json!({"data_base64":"!bad!"}),
        json!({"data_base64":STANDARD.encode(vec![1;512*1024+1])}),
        json!({"data_base64":"AA==","offset":u64::MAX}),
    ] {
        assert!(upload_attachment(data, args).is_err());
    }
    let base = json!({
        "url":"http://localhost/test", "body_type":"multipart",
        "headers":{}, "body":null,
        "files":[{"id":"a".repeat(32),"filename":"a.bin","field":"file","mime":"application/zip","size":0}]
    });
    for (pointer, value) in [
        ("/files/0/filename", json!("../test.zip")),
        ("/files/0/filename", json!("x\r\nBad: 1")),
        ("/files/0/field", json!("x\"; filename=\"other")),
        ("/files/0/mime", json!("invalid")),
        ("/files/0/size", json!(64 * 1024 * 1024 + 1)),
        ("/headers", json!({"Content-Type":"multipart/form-data"})),
        ("/body_type", json!("none")),
        ("/body", json!("text")),
    ] {
        let mut raw = base.clone();
        *raw.pointer_mut(pointer).unwrap() = value;
        let request = serde_json::from_value(raw).unwrap();
        assert!(validate(&request).is_err(), "{pointer}");
    }
}

#[test]
fn upload_echoes_in_response_headers_are_masked_even_without_a_body() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    for content in ["opaque-file-content", "short"] {
        let encoded = STANDARD.encode(content);
        let file = upload_attachment(data, json!({"data_base64":encoded})).unwrap();
        let mut request: Request = serde_json::from_value(json!({
            "method":"POST", "body_type":"binary",
            "files":[{"id":file["id"], "filename":"sample.bin"}]
        }))
        .unwrap();
        resolve_files(data, &mut request).unwrap();
        let reply = format!(
            "HTTP/1.1 204 No Content\r\nX-Upload-Data: {content}\r\n\
             X-Blobs: other\r\nX-Blobs: {encoded}\r\nX-Trace: ok\r\n\r\n"
        );
        let (response, _, _) = wire_request(request, reply, data);
        assert!(response.passed);
        assert!(response.body.is_empty());
        assert_eq!(response.headers["x-upload-data"], "[redacted]");
        assert_eq!(response.headers["x-blobs"], "[redacted]");
        assert_eq!(response.headers["x-trace"], "ok");
    }
}

#[test]
fn attachments_reopen_by_reference_and_stay_out_of_lists_and_database() {
    use crate::{model::Run, store::Store};
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let path = data.join("work.sqlite3");
    let content = "opaque-file-content";
    let encoded = STANDARD.encode(content);
    let file = upload_attachment(data, json!({"data_base64": encoded})).unwrap();
    let mut template: Request = serde_json::from_value(json!({
        "url":"http://localhost/upload", "method":"POST", "body_type":"multipart",
        "files":[{"id":file["id"], "filename":"document.txt"}]
    }))
    .unwrap();
    resolve_files(data, &mut template).unwrap();
    template.expect.contains = Some("echo".into());
    let reply = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\nX-Upload: {encoded}\r\n\r\n{{\"echo\":\"{content}\"}}"
    );
    let (response, _, _) = wire_request(template.clone(), reply, data);
    assert!(response.passed);
    assert_eq!(response.body, "[redacted]");
    assert_eq!(response.headers["x-upload"], "[redacted]");
    let mut echo = Outcome {
        body: encoded.clone(),
        ..Default::default()
    };
    payload::scrub_echo(data, &template, &mut echo);
    assert_eq!(echo.body, "[redacted]");
    echo.body = r#"{"ok":true}"#.into();
    payload::scrub_echo(data, &template, &mut echo);
    assert_eq!(echo.body, r#"{"ok":true}"#);
    let db = Store::open(&path).unwrap();
    let saved = db.save_request(None, &template).unwrap();
    let id = db
        .record(&Run {
            request_id: Some(saved.id),
            request: template.clone(),
            sent: template,
            response,
            ..Default::default()
        })
        .unwrap();
    drop(db);
    let db = Store::open(&path).unwrap();
    let run = db.get_run(id).unwrap();
    for mut request in [
        db.get_request(saved.id).unwrap().request,
        run.request,
        run.sent,
    ] {
        resolve_files(data, &mut request).unwrap();
        assert_eq!(request.files[0].id, file["id"]);
        assert_eq!(request.files[0].size, content.len() as u64);
    }
    let lists = json!([
        db.list_requests_page(20, None).unwrap(),
        db.history(20, None).unwrap()
    ])
    .to_string();
    assert!(!lists.contains(file["id"].as_str().unwrap()));
    let bytes = std::fs::read(path).unwrap();
    for text in [content, &encoded] {
        assert!(
            !bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        );
    }
}

#[test]
fn missing_imported_file_fields_allow_saving_but_block_execution() {
    let mut request = Request {
        url: "http://localhost/upload".into(),
        body_type: "binary".into(),
        missing_files: vec!["file".into()],
        ..Default::default()
    };
    validate_template(&request).unwrap();
    assert!(validate(&request).is_err());
    request.body_type = "multipart".into();
    request.fields.insert("purpose".into(), "example".into());
    validate_template(&request).unwrap();
    assert!(validate(&request).is_err());
    request.missing_files.clear();
    validate(&request).unwrap();
    request.fields.clear();
    validate_template(&request).unwrap();
    assert!(validate(&request).is_err());
    request.missing_files.push("bad\r\nfield".into());
    assert!(validate_template(&request).is_err());
}

#[test]
fn legacy_text_new_xml_and_explicitly_empty_requests_preserve_the_wire_contract() {
    let reply = "HTTP/1.1 204 No Content\r\n\r\n";
    let legacy: Request = serde_json::from_value(json!({"method":"POST", "body":"plain"})).unwrap();
    let (_, head, body) = wire_request(legacy, reply.into(), Path::new("."));
    assert!(head.contains("content-type: text/plain; charset=utf-8\r\n"));
    assert_eq!(body, b"plain");
    let xml = Request {
        method: "POST".into(),
        body_type: "xml".into(),
        body: Some("<item/>".into()),
        ..Default::default()
    };
    let (_, head, body) = wire_request(xml, reply.into(), Path::new("."));
    assert!(head.contains("content-type: application/xml; charset=utf-8\r\n"));
    assert_eq!(body, b"<item/>");
    let empty = Request {
        body_type: "none".into(),
        ..Default::default()
    };
    let (_, head, body) = wire_request(empty, reply.into(), Path::new("."));
    assert!(!head.contains("content-type:"));
    assert!(body.is_empty());
}

#[test]
fn sends_query_json_and_headers_and_checks_response() {
    let body = r#"{"name":"示例"}"#;
    let request = Request {
        method: "POST".into(),
        query: [("q".into(), "a+b &c".into())].into(),
        headers: [("X-Trace".into(), "test".into())].into(),
        body_type: "json".into(),
        body: Some(body.into()),
        expect: Expectations {
            status: Some(201),
            json_equals: [("/items/0/a~1b".into(), json!(true))].into(),
            contains: Some("items".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let reply = "HTTP/1.1 201 Created\r\nConnection: close\r\nX-Trace: one\r\nX-Trace: two\r\n\r\n{\"items\":[{\"a/b\":true}]}";
    let (outcome, wire) = exchange(request, reply.into());
    assert!(wire.starts_with("POST /test?keep=1&q=a%2Bb+%26c HTTP/1.1\r\n"));
    assert!(wire.contains("content-type: application/json\r\n"));
    assert!(wire.contains("x-trace: test\r\n"));
    assert!(wire.ends_with(body));
    assert!(outcome.passed, "{:?}", outcome.error);
    assert_eq!(outcome.checks.len(), 3);
    assert_eq!(outcome.headers["x-trace"], "one, two");
}

#[test]
fn sends_encoded_form_once_and_does_not_follow_redirects() {
    let form = "name=b%2Bc&text=hello+world";
    let request = Request {
        method: "POST".into(),
        body_type: "form".into(),
        body: Some(form.into()),
        ..Default::default()
    };
    let reply = "HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n";
    let (outcome, wire) = exchange(request, reply.into());
    assert!(wire.contains("content-type: application/x-www-form-urlencoded\r\n"));
    assert!(wire.ends_with(form));
    assert_eq!(outcome.status, Some(302));
    assert!(!outcome.passed);
    assert!(outcome.error.is_none());
}

#[test]
fn caps_response_even_without_content_length_and_rejects_partial_json() {
    let request = Request {
        expect: Expectations {
            json_equals: [("/id".into(), json!(1))].into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let reply = format!(
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{{\"id\":1}}{}",
        " ".repeat(BODY_LIMIT)
    );
    let (outcome, _) = exchange(request, reply);
    assert_eq!(outcome.body.len(), BODY_LIMIT);
    assert_eq!(outcome.bytes, BODY_LIMIT);
    assert!(outcome.truncated);
    assert!(outcome.error.is_none());
    assert!(!outcome.passed);
}

#[test]
fn reports_partial_read_failure_even_with_success_status() {
    let reply = "HTTP/1.1 200 OK\r\nContent-Length: 16\r\n\r\nshort";
    let (outcome, _) = exchange(Request::default(), reply.into());
    assert_eq!(outcome.status, Some(200));
    assert!(outcome.truncated);
    assert!(outcome.error.is_some());
    assert!(!outcome.passed);
}

#[test]
fn times_out_without_echoing_the_url() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let request = Request {
        url: format!("http://{}/?key=private", listener.local_addr().unwrap()),
        timeout_ms: 80,
        ..Default::default()
    };
    let outcome = execute(&api_client().unwrap(), &request, Path::new("."));
    assert_eq!(outcome.error.as_deref(), Some("请求超时"));
    assert!(!outcome.passed);
}

#[test]
fn rejects_invalid_or_ambiguous_input_before_sending() {
    let mut request = Request::default();
    for url in [
        "file:///tmp",
        "https:///path",
        "https://user:pw@example.org",
        "http://@localhost",
        "http://local\nhost/",
    ] {
        request.url = url.into();
        assert!(validate(&request).is_err());
    }
    request.url = "http://localhost/api".into();
    for (key, value) in [
        ("HOST", "example.org"),
        ("X-Apitty-Token", "reserved"),
        ("Content-Length", "5"),
        ("Transfer-Encoding", "chunked"),
        ("X-Test", "one\r\nTwo: 2"),
    ] {
        request.headers = [(key.into(), value.into())].into();
        assert!(validate(&request).is_err());
    }
    request.headers.clear();
    request.body_type = "json".into();
    request.body = Some("{broken".into());
    assert!(validate(&request).is_err());
    request.body = Some("{}".into());
    request
        .expect
        .json_equals
        .insert("invalid".into(), json!(1));
    assert!(validate(&request).is_err());
}

#[test]
fn saving_a_template_only_defers_dynamic_url_parts() {
    let mut request = Request {
        headers: [("Authorization".into(), "Bearer {{token}}".into())].into(),
        ..Default::default()
    };
    for url in [
        "{{base}}/api?callback=https://example.org",
        "{{scheme}}://localhost/api",
        "http://{{host}}:{{port}}/api",
        "https://example.org/{{id}}",
    ] {
        request.url = url.into();
        validate_template(&request).unwrap();
    }
    for url in [
        "ftp://example.org",
        "file://{{host}}/path",
        "https://user@{{host}}",
        "https://localhost:bad/{{id}}",
        "{{scheme}}://localhost:bad/api",
        "https:///path/{{id}}",
        "{{base}}/path#fragment",
    ] {
        request.url = url.into();
        assert!(validate_template(&request).is_err());
    }
    request.url = "http://localhost:{{port}}".into();
    assert!(validate(&request).is_err());
    request.url = "http://localhost/p#ignored".into();
    assert!(validate(&request).is_err());
    request.url = "http://localhost/p%23encoded".into();
    validate(&request).unwrap();
}

#[test]
fn a_base_variable_never_bypasses_static_checks() {
    let mut request = Request {
        url: "{{base}}/items".into(),
        method: "CONNECT".into(),
        ..Default::default()
    };
    assert!(validate_template(&request).is_err());
    request.method = "POST".into();
    request.timeout_ms = 0;
    assert!(validate_template(&request).is_err());
    request.timeout_ms = 500;
    request.headers.insert("Host".into(), "{{target}}".into());
    assert!(validate_template(&request).is_err());
    request.headers.clear();
    request.body_type = "json".into();
    request.body = Some("{bad".into());
    assert!(validate_template(&request).is_err());
    request.body = Some(r#"{"id":"{{id}}"}"#.into());
    request.expect.status = Some(600);
    assert!(validate_template(&request).is_err());
    request.expect.status = Some(201);
    validate_template(&request).unwrap();
}

#[test]
fn distinguishes_missing_json_from_null_and_enforces_time_budget() {
    let mut outcome = Outcome {
        status: Some(200),
        body: r#"{"value":null}"#.into(),
        elapsed_ms: 101,
        ..Default::default()
    };
    let expect = Expectations {
        json_equals: [
            ("/value".into(), Value::Null),
            ("/missing".into(), Value::Null),
        ]
        .into(),
        max_ms: Some(100),
        ..Default::default()
    };
    evaluate(&expect, &mut outcome);
    assert!(!outcome.passed);
    assert_eq!(
        outcome.checks.iter().filter(|check| !check.passed).count(),
        2
    );
}

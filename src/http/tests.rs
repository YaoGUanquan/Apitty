use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;

/// Return the actual wire request alongside its outcome, with no external network dependency.
fn exchange(mut request: Request, reply: String) -> (Outcome, String) {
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
        reader.by_ref().take(len).read_to_string(&mut wire).unwrap();
        reader.get_mut().write_all(reply.as_bytes()).unwrap();
        wire
    });
    let outcome = execute(&client().unwrap(), &request);
    assert!(outcome.status.is_some(), "{:?}", outcome.error);
    (outcome, worker.join().unwrap())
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
    let outcome = execute(&client().unwrap(), &request);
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

//! The browser must not turn an unrelated web page into a local HTTP client.
use reqwest::{StatusCode, blocking::Client};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn workbench_rejects_cross_origin_and_replays_its_own_echo() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_apitty"))
            .arg("serve")
            .env("APITTY_DATA_DIR", dir.path())
            .env_remove("APITTY_ALLOWED_ORIGINS")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let line = BufReader::new(server.0.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let base = line.strip_prefix("Apitty: ").unwrap().trim_end_matches('/');
    assert!(base.starts_with("http://127.0.0.1:"));
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let page = client.get(base).send().unwrap();
    assert_eq!(page.headers()["cache-control"], "no-store");
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let html = page.text().unwrap();
    let token = html
        .split_once("name=\"apitty-token\" content=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert_eq!(token.len(), 64);
    let workbench = |name: &str, args: Value| {
        client
            .post(format!("{base}/api/{name}"))
            .header("origin", base)
            .header("x-apitty-token", token)
            .json(&args)
            .send()
            .unwrap()
    };
    let info: Value = workbench("info", json!({})).json().unwrap();
    assert_eq!(info["auto_update_check"], false);
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    let progress: Value = workbench("update_progress", json!({})).json().unwrap();
    assert_eq!(progress, json!({"downloaded":0,"total":0}));
    assert!(
        workbench("update_skip", json!({"version":"1.2.3"}))
            .status()
            .is_success()
    );
    let skipped: Value = workbench("update_skipped", json!({})).json().unwrap();
    assert_eq!(skipped["skipped"], "1.2.3");
    for (name, args) in [
        ("update_check", json!({"manual":false})),
        ("update_check", json!({"manual":true,"url":base})),
        ("update_download", json!({"version":"1.2.3"})),
        ("update_skip", json!({"version":"bad"})),
        ("update_install", json!({"version":"1.2.3"})),
    ] {
        assert_eq!(workbench(name, args).status(), StatusCode::BAD_REQUEST);
    }
    let endpoint = format!("{base}/api/send_request");
    let body = json!({"request":{
        "url":format!("{base}/echo"),"method":"POST","body_type":"json",
        "body":"{\"value\":\"{{name}}\"}", "expect":{"json_equals":{"/body/value":"示例"}}
    },"variables":{"name":"示例"}});
    let post = || client.post(&endpoint).json(&body);
    let authenticated = || post().header("x-apitty-token", token);
    for invalid in [
        post().header("origin", base),
        authenticated().header("origin", "https://example.org"),
        authenticated()
            .header("origin", base)
            .header("host", "example.org"),
        authenticated()
            .header("origin", base)
            .header("sec-fetch-site", "cross-site"),
    ] {
        assert_eq!(invalid.send().unwrap().status(), StatusCode::FORBIDDEN);
    }
    let run: Value = authenticated()
        .header("origin", base)
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(run["id"], 1);
    assert_eq!(run["response"]["passed"], true);
    assert_eq!(run["sent"]["body"], r#"{"value":"示例"}"#);
}

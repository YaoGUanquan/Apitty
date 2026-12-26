//! Exercise the installed command boundary: real stdio, loopback HTTP and an isolated workspace.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

const MARKER: &str = "temporary-echo-marker";

#[test]
fn portable_workspace_follows_the_executable_unless_overridden() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let exe = bin.join(format!("apitty{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_apitty"), &exe).unwrap();
    std::fs::write(bin.join("apitty.portable"), []).unwrap();
    let mut command = Command::new(exe);
    command
        .current_dir(dir.path())
        .env_remove("APITTY_DATA_DIR")
        .env_remove("APITTY_TEST_PROFILES")
        .env_remove("APITTY_ALLOWED_ORIGINS")
        .env("LOCALAPPDATA", dir.path())
        .env("XDG_DATA_HOME", dir.path())
        .env("HOME", dir.path())
        .arg("mcp")
        .stdin(Stdio::null());
    assert!(command.status().unwrap().success());
    assert!(bin.join("data/apitty.sqlite3").is_file());
    assert!(!dir.path().join("data/apitty.sqlite3").exists());
    let other = dir.path().join("override");
    assert!(
        command
            .env("APITTY_DATA_DIR", &other)
            .status()
            .unwrap()
            .success()
    );
    assert!(other.join("apitty.sqlite3").is_file());
}

struct Mcp {
    process: Child,
    replies: Receiver<String>,
    id: u32,
}

impl Mcp {
    fn start(dir: &Path, origin: &str) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_apitty"))
            .arg("mcp")
            .env("APITTY_DATA_DIR", dir)
            .env("APITTY_ALLOWED_ORIGINS", origin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = process.stdout.take().unwrap();
        let (sender, replies) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            process,
            replies,
            id: 0,
        };
        let init = client.rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "integration-test", "version": "1"}
            }),
        );
        assert_eq!(init["protocolVersion"], "2025-11-25");
        assert!(init["capabilities"]["tools"].is_object());
        client.write(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn write(&mut self, message: Value) {
        writeln!(self.process.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.write(json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}));
        let line = self.replies.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(
            !line.contains(MARKER),
            "a temporary value was exposed via MCP"
        );
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.rpc("tools/call", json!({"name": name, "arguments": arguments}));
        assert_ne!(result["isError"], true, "{name}: {result}");
        let text = result["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            result["structuredContent"]
        );
        result["structuredContent"].clone()
    }

    fn rejected(&mut self, name: &str, arguments: Value) {
        let result = self.rpc("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(result["isError"], true, "{name}: {result}");
        assert!(
            result["content"][0]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
    }

    fn close(mut self) {
        drop(self.process.stdin.take());
        assert_eq!(
            self.replies.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(self.process.wait().unwrap().success());
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        // Also stop the server when an assertion fails.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn echo_service(requests: usize) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (sender, hits) = mpsc::channel();
    thread::spawn(move || {
        for socket in listener.incoming().take(requests) {
            let mut socket = socket.unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let first = lines.next().unwrap().unwrap();
            let headers: Vec<_> = lines
                .map_while(Result::ok)
                .take_while(|s| !s.is_empty())
                .collect();
            let auth = format!("authorization: Bearer {MARKER}");
            let authenticated = headers.iter().any(|s| s.eq_ignore_ascii_case(&auth));
            let page = first.starts_with("GET /page ");
            let status = if first.starts_with("GET /fail ") {
                "409 Conflict"
            } else if authenticated || page {
                "200 OK"
            } else {
                "401 Unauthorized"
            };
            sender.send(first).unwrap();
            if page {
                write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/plain\r\n\r\n接口🌳 OK").unwrap();
            } else {
                let body = json!({"ok": authenticated, "echo": MARKER});
                write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nX-Echo: {MARKER}\r\n\r\n{body}").unwrap();
            }
        }
    });
    (origin, hits)
}

#[test]
fn mcp_checks_the_full_response_before_paging_by_unicode_character() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, hits) = echo_service(1);
    let mut mcp = Mcp::start(dir.path(), &origin);
    let run = mcp.call(
        "send_request",
        json!({
            "request": {"url": format!("{origin}/page"), "expect": {"contains": "OK"}},
            "body_limit": 3
        }),
    );
    assert_eq!(hits.try_recv().unwrap(), "GET /page HTTP/1.1");
    assert_eq!(run["response"]["passed"], true);
    assert_eq!(run["response"]["body"], "接口🌳");
    assert_eq!(run["response"]["next_offset"], 3);
    let tail = mcp.call("get_run", json!({"id": run["id"], "offset": 3}));
    assert_eq!(tail["response"]["offset"], 3);
    assert_eq!(tail["response"]["body"], " OK");
    assert!(tail["response"]["next_offset"].is_null());
    mcp.close();
}

#[test]
fn mcp_persists_templates_and_runs_but_never_the_transient_token() {
    let dir = tempfile::tempdir().unwrap();
    // One replay, then the two cases before the batch stops.
    let (origin, hits) = echo_service(3);
    let mut mcp = Mcp::start(dir.path(), &origin);
    let list = mcp.rpc("tools/list", json!({}));
    let tools = list["tools"].as_array().unwrap();
    for name in ["update_check", "update_install", "update_progress"] {
        assert!(tools.iter().all(|t| t["name"] != name));
        mcp.rejected(name, json!({}));
    }
    for name in [
        "save_request",
        "save_environment",
        "send_request",
        "run_batch",
        "list_history",
        "get_run",
    ] {
        assert!(
            tools
                .iter()
                .any(|t| t["name"] == name && t["inputSchema"]["type"] == "object")
        );
    }
    mcp.call(
        "save_environment",
        json!({"name": "local", "variables": {"base": origin}}),
    );
    let saved = mcp.call(
        "save_request",
        json!({"request": {
            "name": "回显", "url": "{{base}}/echo", "query": {"q": "a b"},
            "headers": {"Authorization": "Bearer {{token}}"},
            "expect": {"json_equals": {"/ok": true}}
        }}),
    );
    let id = saved["id"].as_i64().unwrap();
    let failed = mcp.call(
        "save_request",
        json!({"request": {"name": "冲突", "url": "{{base}}/fail"}}),
    );
    let failed_id = failed["id"].as_i64().unwrap();
    mcp.close();

    let mut mcp = Mcp::start(dir.path(), &origin);
    assert_eq!(mcp.call("get_request", json!({"id": id})), saved);
    mcp.rejected("send_request", json!({"id": id, "environment": "local"}));
    let run = mcp.call(
        "send_request",
        json!({"id": id, "environment": "local", "variables": {"token": MARKER}}),
    );
    assert_eq!(hits.try_recv().unwrap(), "GET /echo?q=a+b HTTP/1.1");
    assert_eq!(run["request_id"], id);
    assert_eq!(run["sent"]["url"], format!("{origin}/echo"));
    assert_eq!(run["sent"]["headers"]["Authorization"], "Bearer [redacted]");
    assert_eq!(
        run["request"]["headers"]["Authorization"],
        "Bearer {{token}}"
    );
    assert_eq!(run["response"]["status"], 200);
    assert_eq!(run["response"]["passed"], true);
    assert_eq!(run["response"]["headers"]["x-echo"], "[redacted]");
    let body: Value = serde_json::from_str(run["response"]["body"].as_str().unwrap()).unwrap();
    assert_eq!(body, json!({"ok": true, "echo": "[redacted]"}));
    let batch = mcp.call(
        "run_batch",
        json!({
            "ids": [id, failed_id, id], "environment": "local",
            "variables": {"token": MARKER}, "stop_on_failure": true
        }),
    );
    assert_eq!(hits.try_recv().unwrap(), "GET /echo?q=a+b HTTP/1.1");
    assert_eq!(hits.try_recv().unwrap(), "GET /fail HTTP/1.1");
    assert_eq!(batch["planned"], 3);
    assert_eq!(batch["total"], 2);
    assert_eq!(batch["skipped"], 1);
    assert_eq!(batch["passed"], 1);
    assert_eq!(batch["failed"], 1);
    assert_eq!(batch["results"].as_array().unwrap().len(), 2);
    assert_eq!(batch["results"][1]["status"], 409);
    mcp.close();

    let mut mcp = Mcp::start(dir.path(), &origin);
    assert_eq!(mcp.call("get_run", json!({"id": run["id"]})), run);
    let log = mcp.call("list_history", json!({"limit": 2}));
    assert_eq!(log["history"][0], batch["results"][1]);
    assert_eq!(log["history"][1], batch["results"][0]);
    let older = mcp.call("list_history", json!({"before": log["history"][1]["id"]}));
    assert_eq!(older["history"].as_array().unwrap().len(), 1);
    assert_eq!(older["history"][0]["id"], run["id"]);
    mcp.close();
    for file in std::fs::read_dir(dir.path()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(path).unwrap();
            assert!(!bytes.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()));
        }
    }
}

#[test]
fn mcp_rejects_the_entire_batch_before_any_network_io() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = TcpListener::bind("127.0.0.1:0").unwrap();
    let denied = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", allowed.local_addr().unwrap());
    let other = format!("http://{}", denied.local_addr().unwrap());
    let mut mcp = Mcp::start(dir.path(), &origin);
    let first = mcp.call(
        "save_request",
        json!({"request": {"method": "POST", "url": origin, "timeout_ms": 200}}),
    );
    let invalid = mcp.call(
        "save_request",
        json!({"request": {"url": "{{missing}}/api", "timeout_ms": 200}}),
    );
    mcp.rejected("run_batch", json!({"ids": [first["id"], invalid["id"]]}));
    mcp.rejected(
        "run_batch",
        json!({"requests": [
            {"url": origin, "timeout_ms": 200}, {"url": other, "timeout_ms": 200}
        ]}),
    );
    mcp.rejected(
        "send_request",
        json!({"request": {"url": other, "timeout_ms": 200}}),
    );
    assert_eq!(mcp.call("list_history", json!({}))["history"], json!([]));
    mcp.close();
    for listener in [allowed, denied] {
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn load_test_respects_scope_and_rate_and_persists_only_summary() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, hits) = echo_service(20);
    let mut mcp = Mcp::start(dir.path(), &origin);
    mcp.rejected(
        "start_load_test",
        json!({"request":{"url":"http://127.0.0.1:1"}}),
    );
    mcp.rejected("save_test_settings", json!({"rate":0}));
    mcp.call(
        "save_test_settings",
        json!({"rate":10,"concurrency":3,"total":5}),
    );
    let req = json!({"url":format!("{origin}/page"),"expect":{"status":201}});
    let started = mcp.call("start_load_test", json!({"request":req}));
    let id = &started["job_id"];
    assert_eq!(started["planned"], 5);
    mcp.rejected("start_load_test", json!({"request":req}));
    mcp.rejected("stop_load_test", json!({"job_id":"wrong"}));
    for _ in 0..5 {
        assert!(
            hits.recv_timeout(Duration::from_secs(3))
                .unwrap()
                .contains("/page")
        );
    }
    let report = wait_report(&mut mcp, id);
    assert_eq!(report["phase"], "completed");
    assert_eq!(report["failed"], 5);
    assert_eq!(report["statuses"]["200"], 5);
    assert!(report["elapsed_ms"].as_u64().unwrap() >= 390);
    assert!(report["p99_ms"].as_f64().unwrap() >= report["p50_ms"].as_f64().unwrap());
    assert_eq!(mcp.call("list_history", json!({}))["history"], json!([]));
    let second = mcp.call(
        "start_load_test",
        json!({"request":req,"total":10,"rate":1}),
    );
    hits.recv_timeout(Duration::from_secs(3)).unwrap();
    mcp.call("stop_load_test", json!({"job_id":second["job_id"]}));
    let stopped = wait_report(&mut mcp, &second["job_id"]);
    assert_eq!(stopped["phase"], "stopped");
    assert!(stopped["total"].as_u64().unwrap() < 10);
    mcp.close();
    let mut reopened = Mcp::start(dir.path(), &origin);
    assert_eq!(
        reopened.call("get_report", json!({"id":report["report_id"]})),
        report
    );
    assert_eq!(
        reopened.call("list_reports", json!({}))["reports"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(reopened.call("get_test_settings", json!({}))["total"], 5);
}

fn wait_report(client: &mut Mcp, id: &Value) -> Value {
    for _ in 0..100 {
        let status = client.call("get_load_test", json!({"job_id":id}));
        if status["report_id"].is_number() {
            return status;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("load job did not finish")
}

#[test]
fn case_matrix_preflights_all_rows_and_links_coverage_without_sharing_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, hits) = echo_service(2);
    let mut client = Mcp::start(dir.path(), &origin);
    let saved = client.call(
        "save_request",
        json!({"request":{
            "url":format!("{origin}/{{{{path}}}}"),"name":"matrix",
            "headers":{"Authorization":"Bearer {{token}}","X-Mode":"base"}
        }}),
    );
    let mut suite = json!({"id":saved["id"],"variables":{"token":MARKER},"cases":[
        {"name":"normal","variables":{"path":"page"},"headers":{"x-mode":"override"},"expect":{"status":200,"contains":"OK"}},
        {"name":"conflict","variables":{"path":"fail"},"expect":{"status":404}},
        {"name":"skip"}],"stop_on_failure":true});
    client.rejected("run_cases", suite.clone());
    assert!(hits.try_recv().is_err());
    suite["cases"][2]["variables"] = json!({"path":"page"});
    let mut duplicate = suite.clone();
    duplicate["cases"][1]["headers"] = json!({"X-Test":"1","x-test":"2"});
    client.rejected("run_cases", duplicate);
    assert!(hits.try_recv().is_err());
    let results = client.call("run_cases", suite);
    assert_eq!(results["success"], 1);
    assert_eq!(results["failed"], 1);
    assert_eq!(results["skipped"], 1);
    let first = client.call("get_run", json!({"id":results["results"][0]["run_id"]}));
    assert_eq!(first["sent"]["headers"]["x-mode"], "override");
    assert!(first["sent"]["headers"].get("X-Mode").is_none());
    assert!(
        !results["results"][1]["failed_checks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let run_id = &results["results"][1]["run_id"];
    let coverage = client.call(
        "check_coverage",
        json!({"run_id":run_id,"report":
        "SF:a.rs\nDA:1,1\nDA:2,0\nend_of_record\nSF:b.rs\nDA:1,0\nend_of_record\n",
        "file_filter":"a.rs","min_coverage":50}),
    );
    assert_eq!(coverage["run_id"], *run_id);
    assert_eq!(coverage["passed"], true);
    assert_eq!(coverage["total"], 2);
    assert!(hits.recv().unwrap().contains("/page"));
    assert!(hits.recv().unwrap().contains("/fail"));
    client.rejected("assistant_chat", json!({}));
    client.rejected("assistant_save", json!({}));
}

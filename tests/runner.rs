//! The integration-test executable itself is a real, isolated native runner.
//! Only the fixed test selected below executes in a registered child process.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    thread,
    time::Duration,
};

const PRIVATE: &str = "private-runner-marker";
const TEST: &str = "registered_native_runner";

fn fixture(mode: &str) {
    let args: Vec<_> = env::args().collect();
    assert!(env::var_os("APITTY_TEST_PROFILES").is_none());
    assert!(env::var_os("PRIVATE_RUNNER_ENV").is_none());
    println!("{PRIVATE}");
    eprintln!("{PRIVATE}");
    match mode {
        "ok" | "below" | "invalid" | "missing" => {
            let path = Path::new(args.last().unwrap());
            assert!(path.is_absolute());
            assert_eq!(fs::metadata(path).unwrap().len(), 0);
            if mode == "missing" {
                return;
            }
            let data = match mode {
                "ok" => format!("SF:/local/{PRIVATE}.rs\nDA:1,3\nend_of_record\n"),
                "below" => format!("SF:/local/{PRIVATE}.rs\nDA:1,0\nend_of_record\n"),
                _ => PRIVATE.into(),
            };
            fs::write(path, data).unwrap();
        }
        "failure" => panic!("{PRIVATE}"),
        "large" => println!("{}", PRIVATE.repeat(60_000)),
        "timeout" => {
            Command::new(env::current_exe().unwrap())
                .args(["--exact", TEST, "fixture:grandchild"])
                .status()
                .unwrap();
        }
        "grandchild" => {
            fs::write("started", b"").unwrap();
            thread::sleep(Duration::from_millis(1600));
            fs::write("escaped", b"").unwrap();
        }
        _ => panic!("unknown fixture"),
    }
}

fn profile(dir: &Path, name: &str, evidence: bool) -> Value {
    let mut args = vec![
        "--exact".into(),
        TEST.into(),
        "--nocapture".into(),
        format!("fixture:{name}"),
    ];
    if evidence {
        args.push("{coverage_file}".into());
    }
    json!({"name":name,"program":env::current_exe().unwrap(),"args":args,
        "cwd":dir,"timeout_ms":if name=="timeout" {1000} else {5000}})
}

struct Client(Child, BufReader<ChildStdout>);

impl Client {
    fn start(dir: &Path, config: Option<&Path>) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_apitty"));
        cmd.arg("mcp")
            .env("APITTY_DATA_DIR", dir)
            .env("PRIVATE_RUNNER_ENV", PRIVATE)
            .env_remove("APITTY_TEST_PROFILES")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(path) = config {
            cmd.env("APITTY_TEST_PROFILES", path);
        }
        let mut child = cmd.spawn().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self(child, stdout);
        let init = client.rpc(
            "initialize",
            json!({"protocolVersion":"2025-11-25",
            "capabilities":{},"clientInfo":{"name":"runner-test","version":"1"}}),
        );
        assert!(init["capabilities"]["tools"].is_object());
        writeln!(
            client.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        client
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        writeln!(
            self.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"id":1,"jsonrpc":"2.0","method":method,"params":params})
        )
        .unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        assert!(
            !line.contains(PRIVATE) && !line.contains("fixture:"),
            "runner details leaked"
        );
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply.get("error").is_none());
        reply["result"].clone()
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        let result = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_ne!(result["isError"], true, "{result}");
        result["structuredContent"].clone()
    }

    fn reject(&mut self, args: Value) {
        let result = self.rpc(
            "tools/call",
            json!({"name":"run_whitebox","arguments":args}),
        );
        assert_eq!(result["isError"], true);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

#[test]
fn registered_native_runner() {
    if let Some(mode) = env::args().find_map(|arg| arg.strip_prefix("fixture:").map(str::to_owned))
    {
        return fixture(&mode);
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(PRIVATE);
    fs::create_dir(&dir).unwrap();
    let config = dir.join("profiles.json");
    let profiles = ["ok", "below", "invalid", "missing", "failure", "large"]
        .map(|name| profile(&dir, name, !matches!(name, "failure" | "large")));
    fs::write(&config, json!({"profiles":profiles}).to_string()).unwrap();
    let mut mcp = Client::start(&dir, Some(&config));
    let list = mcp.call("list_test_profiles", json!({}));
    assert_eq!(list["configured"], true);
    assert_eq!(list["profiles"].as_array().unwrap().len(), 6);
    // Runtime edits and caller-supplied commands must never alter this process.
    fs::write(&config, PRIVATE).unwrap();
    for args in [
        json!({"profile":"ok","args":[]}),
        json!({"profile":"ok","program":"other"}),
        json!({"profile":"ok","cwd":"other"}),
        json!({"profile":"ok","timeout_ms":1}),
        json!({"profile":"ok","coverage_file":"other"}),
        json!({"profile":"unregistered"}),
    ] {
        mcp.reject(args);
    }
    assert_eq!(mcp.call("list_reports", json!({}))["reports"], json!([]));
    let ok = mcp.call("run_whitebox", json!({"profile":"ok"}));
    assert_eq!(ok["passed"], true, "{ok}");
    assert_eq!(ok["kind"], "whitebox");
    assert_eq!(ok["summary"], json!({"passed":1,"failed":0,"ignored":0}));
    assert_eq!(ok["coverage_status"], "collected");
    let coverage = mcp.call("get_report", json!({"id":ok["coverage_report_id"]}));
    assert_eq!(coverage["coverage"], 100.0);
    assert_eq!(coverage["files"][0]["path"], "file-1");
    let stale = dir.join("old.lcov");
    fs::write(&stale, "SF:old.rs\nDA:1,2\nend_of_record").unwrap();
    for (name, status, coverage) in [
        ("below", "passed", "collected"),
        ("missing", "passed", "missing"),
        ("invalid", "passed", "invalid"),
        ("failure", "failed", "not_configured"),
        ("large", "runner_error", "not_configured"),
    ] {
        let result = mcp.call("run_whitebox", json!({"profile":name}));
        assert_eq!(result["passed"], false, "{result}");
        assert_eq!(result["status"], status, "{result}");
        assert_eq!(result["coverage_status"], coverage);
        if name == "failure" {
            assert_eq!(result["summary"]["failed"], 1);
        }
    }
    assert!(stale.is_file());
    assert!(!dir.read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".coverage")
    }));
    drop(mcp);
    let mut restarted = Client::start(&dir, Some(&config));
    restarted.reject(json!({"profile":"ok"}));
    assert_eq!(
        restarted.call("get_report", json!({"id":ok["report_id"]})),
        ok
    );
}

#[test]
fn no_configuration_disables_the_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let mut client = Client::start(tmp.path(), None);
    assert_eq!(
        client.call("list_test_profiles", json!({})),
        json!({"configured":false,"profiles":[]})
    );
    client.reject(json!({"profile":"anything"}));
}

#[test]
fn timeout_reaps_descendants_and_releases_the_shared_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(PRIVATE);
    fs::create_dir(&dir).unwrap();
    let config = dir.join("profiles.json");
    fs::write(
        &config,
        json!({"profiles":[profile(&dir,"timeout",false),profile(&dir,"ok",true)]}).to_string(),
    )
    .unwrap();
    let mut other = Client::start(&dir, Some(&config));
    let mut client = Client::start(&dir, Some(&config));
    let run = thread::spawn(move || client.call("run_whitebox", json!({"profile":"timeout"})));
    for _ in 0..100 {
        if dir.join("started").is_file() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(dir.join("started").is_file());
    other.reject(json!({"profile":"ok"}));
    let result = run.join().unwrap();
    assert_eq!(result["status"], "timed_out");
    assert_eq!(result["passed"], false);
    assert_eq!(
        other.call("run_whitebox", json!({"profile":"ok"}))["passed"],
        true
    );
    thread::sleep(Duration::from_millis(1700));
    assert!(!dir.join("escaped").exists());
}

//! Local UI authorization and independent MCP callers must see exactly the same fixed fixtures.
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn process(mode: &str, dir: &Path, base: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apitty"));
    cmd.arg(mode)
        .env("APITTY_DATA_DIR", dir)
        .env("APITTY_ALLOWED_ORIGINS", base)
        .env("APITTY_TEST_ROLE_FIXTURE_A", "fixture-session-do-not-save")
        .stdout(Stdio::piped());
    cmd
}

fn mcp(dir: &Path, base: &str, name: &str, args: Value) -> Value {
    let mut child = process("mcp", dir, base)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-11-25"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}}),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("do-not-save"));
    let data: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    data["result"].clone()
}

#[test]
fn policy_matrix_uses_only_approved_samples_and_keeps_evidence_private() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let fixture = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", fixture.local_addr().unwrap());
    let mut server = Server(process("serve", dir, &origin).spawn().unwrap());
    let line = BufReader::new(server.0.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let base = line.strip_prefix("Apitty: ").unwrap().trim_end_matches('/');
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap();
    let page = client.get(base).send().unwrap().text().unwrap();
    let token = page
        .split_once("name=\"apitty-token\" content=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let ui = |name: &str, args: Value| -> Value {
        client
            .post(format!("{base}/api/{name}"))
            .header("x-apitty-token", token)
            .header("origin", base)
            .json(&args)
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap()
    };
    ui("save_environment", json!({"name":"qa","variables":{}}));
    let request = ui(
        "save_request",
        json!({"request":{"url":format!("{origin}/sample")}}),
    );
    let mut grant = json!({"environment":"qa","origin":origin,"rules":[
        {"id":"visitor","role":"public","request_id":request["id"],"sample":"sample","allow":false,"status":403,"business":"/code","expected":"DENIED","visible":["/code"]},
        {"id":"member","role":"reader","credential":"FIXTURE_A","request_id":request["id"],"sample":"sample","allow":true,"status":200,"business":"/code","expected":"OK","visible":["/code","/items/*/name"],"forbidden":["/items/*/private"],"internal_keys":["detail"],"required_headers":["X-Content-Type-Options"]}
    ]});
    grant["review"] = ui("scenario_review", grant.clone());
    grant["authorized"] = json!(true);
    assert_eq!(
        mcp(dir, &origin, "scenario_grant", grant.clone())["isError"],
        true
    );
    assert_eq!(ui("scenario_grant", grant)["enabled"], true);
    let rules = mcp(
        dir,
        &origin,
        "scenario_catalog",
        json!({"environment":"qa"}),
    );
    assert!(!rules.to_string().contains("FIXTURE_A"));
    let cases =
        json!([{"id":"matrix","kind":"security","name":"Access","rules":["visitor","member"]}]);
    ui(
        "qa_save_plan",
        json!({"plan":"access","base_version":0,"cases":cases}),
    );
    let mut args = json!({"environment":"qa","build":"test","execution":"first","plan":"access","reports":false,"wait":true});
    assert_eq!(ui("qa_preview", args.clone())["requests"], 0);
    args["security"] = json!(true);
    let info = ui("qa_preview", args.clone());
    assert_eq!(info["requests"], 2);
    args["confirm"] = info["confirm"].clone();
    let service = thread::spawn(move || {
        for (i,body) in [r#"{"code":"DENIED"}"#,r#"{"code":"OK","items":[{"name":"a","private":"data-do-not-save"}],"detail":"internal-do-not-save"}"#,r#"{"code":"DENIED"}"#,r#"{"code":"OK","items":[{"name":"a"}]}"#].into_iter().enumerate(){
            let (mut stream,_)=fixture.accept().unwrap();
            let headers:Vec<_>=BufReader::new(&stream).lines().map(Result::unwrap).take_while(|v|!v.is_empty()).collect();
            assert_eq!(headers[0],"GET /sample HTTP/1.1");
            assert_eq!(headers.iter().any(|s|s.eq_ignore_ascii_case("Authorization: Bearer fixture-session-do-not-save")),i%2!=0);
            let status=if i%2==0 {403} else {200};
            let header=if i==3{"X-Content-Type-Options: nosniff\r\n"}else{""};
            write!(stream,"HTTP/1.1 {status} Fixture\r\n{header}Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let first = mcp(dir, &origin, "qa_run", args.clone());
    let report = &first["structuredContent"];
    assert_eq!(report["state"], "failed", "{first}");
    let row = &report["results"][0];
    assert_eq!(row["steps"][0]["status"], "passed");
    assert_eq!(row["steps"][1]["reason"], "policy_mismatch");
    assert_eq!(
        row["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["passed"] == false)
            .count(),
        4
    );
    let id = row["steps"][1]["run_id"].clone();
    let history = ui("get_run", json!({"id":id}));
    assert!(!history.to_string().contains("do-not-save"));
    assert_eq!(history["response"]["body"], "[redacted]");
    args["execution"] = json!("fixed");
    args["scope"] = json!("failed");
    args["baseline"] = report["report_id"].clone();
    args["confirm"] = ui("qa_preview", args.clone())["confirm"].clone();
    let fixed = ui("qa_run", args);
    assert_eq!(fixed["state"], "passed");
    let comparison = &fixed["comparison"];
    assert_eq!(comparison["scope_changed"], true);
    let changes = &comparison["changes"][0]["rules"];
    assert_eq!(changes[0]["id"], "visitor");
    assert_eq!(changes[0]["change"], "本次通过");
    assert_eq!(changes[1]["id"], "member");
    assert_eq!(changes[1]["change"], "已修复");
    let detail = ui(
        "qa_report",
        json!({"report_id":fixed["report_id"],"markdown":true}),
    );
    assert!(
        detail["markdown"]
            .as_str()
            .unwrap()
            .contains("规则 member：已修复")
    );
    assert_eq!(
        ui("qa_report", json!({"report_id":report["report_id"]}))["state"],
        "failed"
    );
    service.join().unwrap();
}

use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

pub struct Web {
    child: Child,
    client: Client,
    pub origin: String,
    token: String,
}

impl Drop for Web {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn process(dir: &Path, mode: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_apitty"));
    cmd.arg(mode)
        .env("APITTY_DATA_DIR", dir)
        .env_remove("APITTY_ALLOWED_ORIGINS")
        .stdout(Stdio::piped());
    cmd
}

impl Web {
    pub fn start(dir: &Path) -> Self {
        let mut child = process(dir, "serve").spawn().unwrap();
        let line = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap();
        let origin = line
            .strip_prefix("Apitty: ")
            .unwrap()
            .trim_end_matches('/')
            .to_owned();
        assert!(origin.starts_with("http://127.0.0.1:"));
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let html = client.get(&origin).send().unwrap().text().unwrap();
        let token = html
            .split_once("name=\"apitty-token\" content=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap()
            .to_owned();
        Self {
            child,
            client,
            origin,
            token,
        }
    }
    pub fn call(&self, name: &str, args: Value) -> Value {
        self.client
            .post(format!("{}/api/{name}", self.origin))
            .header("origin", &self.origin)
            .header("x-apitty-token", &self.token)
            .json(&args)
            .send()
            .unwrap()
            .json()
            .unwrap()
    }
}

pub fn mcp(dir: &Path, name: &str, args: Value) -> Value {
    let mut child = process(dir, "mcp").stdin(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for msg in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"workspace-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}}),
    ] {
        writeln!(input, "{msg}").unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let data = String::from_utf8(out.stdout).unwrap();
    let mut reply: Value = serde_json::from_str(data.lines().last().unwrap()).unwrap();
    assert_eq!(reply["id"], 2);
    reply["result"].take()
}

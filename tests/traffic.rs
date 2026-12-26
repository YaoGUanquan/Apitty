//! The only network endpoints used here are synthetic, loopback-only peers.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use url::Url;

const MARKER: &str = "synthetic-private-value";
const WAIT: Duration = Duration::from_secs(6);

struct Client {
    child: Child,
    replies: Receiver<String>,
    _data: tempfile::TempDir,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn new(origins: &str) -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_apitty"))
            .arg("mcp")
            .env("APITTY_DATA_DIR", data.path())
            .env("APITTY_ALLOWED_ORIGINS", origins)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (sender, replies) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            child,
            replies,
            _data: data,
        };
        this.rpc("initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"loopback","version":"1"}}));
        this
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").unwrap();
        let line = self.replies.recv_timeout(WAIT).unwrap();
        assert!(
            !line.contains(MARKER),
            "sensitive data crossed the MCP boundary"
        );
        let response: Value = serde_json::from_str(&line).unwrap();
        assert!(response["error"].is_null());
        response["result"].clone()
    }
    fn call(&mut self, name: &str, args: Value) -> Value {
        let result = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_ne!(
            result["isError"], true,
            "{name} failed: {}",
            result["content"][0]["text"]
        );
        result["structuredContent"].clone()
    }
    fn reject(&mut self, name: &str, args: Value) {
        let result = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(result["isError"], true);
    }
    fn wait_flow(&mut self) -> Value {
        for _ in 0..50 {
            let list = self.call("traffic_list", json!({}));
            if let Some(id) = list["flows"][0]["id"].as_u64() {
                return self.call("traffic_get", json!({"id":id}));
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("flow was not recorded");
    }
}

#[test]
fn har_is_sanitized_reusable_and_exportable_across_processes() {
    let mut api = Client::new("http://127.0.0.1:8000");
    let entry = json!({
        "startedDateTime":"2020-01-01T00:00:00Z","time":91,
        "request":{"url":format!("http://127.0.0.1:8000/api?token={MARKER}&a=123"),"method":"POST",
            "headers":[{"name":"Authorization","value":format!("Bearer {MARKER}")}],
            "postData":{"mimeType":"application/json","text":json!({"password":MARKER,"n":1}).to_string()}},
        "response":{"status":409,"headers":[{"name":"Set-Cookie","value":MARKER}],
            "content":{"mimeType":"application/json","text":json!({"echo":MARKER,"ok":false}).to_string()}}
    });
    let load = |entries: Value| json!({"format":"har","data":STANDARD.encode(json!({"log":{"entries":entries}}).to_string())});
    api.reject("traffic_import", load(json!([entry, {}])));
    assert_eq!(api.call("traffic_list", json!({}))["stats"]["stored"], 0);
    api.call("traffic_import", load(json!([entry])));
    let rows = api.call(
        "traffic_list",
        json!({"source":"har","query":"post","status":409,"min_ms":90}),
    );
    assert_eq!(rows["stats"]["http_errors"], 1);
    assert_eq!(rows["stats"]["p95_ms"], 91);
    assert_eq!(rows["flows"][0]["timestamp"], 1577836800000_u64);
    let id = &rows["flows"][0]["id"];
    let flow = api.call("traffic_get", json!({"id":id}));
    assert!(
        flow["response"]["body"]
            .as_str()
            .unwrap()
            .contains("[redacted]")
    );
    let draft = api.call("traffic_to_request", json!({"id":id}));
    assert_eq!(
        draft["request"]["headers"]["authorization"],
        "Bearer {{token}}"
    );
    assert_eq!(draft["request"]["url"], "http://127.0.0.1:8000/api");
    assert_eq!(
        draft["request"]["query"],
        json!({"token":"{{query_token}}","a":"123"})
    );
    let body: Value = serde_json::from_str(draft["request"]["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["password"], "{{body_password}}");
    api.call("save_request", draft);
    let har = api.call("traffic_export", json!({"ids":[id]}));
    let mut other = Client::new("http://127.0.0.1:8001");
    assert_eq!(other.call("traffic_list", json!({}))["stats"]["stored"], 0);
    other.call(
        "traffic_import",
        json!({"format":"har","data":STANDARD.encode(har["har"].to_string())}),
    );
    let restored = other.wait_flow();
    assert_eq!(restored["request"]["method"], "POST");
    other.reject("traffic_to_request", json!({"id":restored["id"]}));
    assert_eq!(api.call("traffic_clear", json!({}))["cleared"], 1);
    api.reject("traffic_get", json!({"id":id}));
}

#[test]
fn har_scrubs_credentials_repeated_in_other_fields_before_listing_or_export() {
    let mut api = Client::new("http://127.0.0.1:8000");
    let encoded = MARKER.replace('-', "%2D");
    let cases = [
        (
            "application/json",
            json!({"confirm":[{"value":format!("repeat {MARKER}")}],"password":MARKER}).to_string(),
            vec![],
            r#"{"confirm":[{"value":"{{body_echo_secret}}"}],"password":"{{body_password}}"}"#,
        ),
        (
            "application/x-www-form-urlencoded",
            format!("confirm={encoded}&password={MARKER}"),
            vec![],
            "confirm={{body_confirm_secret}}&password={{body_password}}",
        ),
        (
            "application/json",
            json!({"note":MARKER}).to_string(),
            vec![json!({"name":"Authorization","value":format!("bearer   {MARKER}")})],
            r#"{"note":"{{body_echo_secret}}"}"#,
        ),
    ];
    for (mime, text, mut headers, expected) in cases {
        let has_authorization = !headers.is_empty();
        headers.push(json!({"name":"Accept-Language","value":MARKER}));
        let entry = json!({
            "request":{"url":format!("http://127.0.0.1:8000/api?debug={encoded}&ok=yes"),
                "method":"POST","headers":headers,"postData":{"mimeType":mime,"text":text}},
            "response":{"status":200,"content":{"mimeType":"application/json",
                "text":json!({"echo":MARKER,"ok":true}).to_string()}}
        });
        let data = STANDARD.encode(json!({"log":{"entries":[entry]}}).to_string());
        api.call("traffic_import", json!({"format":"har","data":data}));
        // Every call, including traffic_list inside wait_flow, rejects MARKER in its reply.
        let flow = api.wait_flow();
        let id = &flow["id"];
        let draft = api.call("traffic_to_request", json!({"id":id}));
        let request = &draft["request"];
        assert_eq!(
            request["query"],
            json!({"debug":"{{query_debug_secret}}","ok":"yes"})
        );
        assert_eq!(request["body"], expected);
        assert!(request["headers"]["accept-language"].is_null());
        if has_authorization {
            assert_eq!(request["headers"]["authorization"], "Bearer {{token}}");
        }
        assert_eq!(
            flow["response"]["body"],
            r#"{"echo":"[redacted]","ok":true}"#
        );
        api.call("save_request", draft);
        let exported = api.call("traffic_export", json!({"ids":[id]}));
        assert!(!exported.to_string().contains(&encoded));
    }
}

#[test]
fn har_does_not_keep_flows_when_secrets_cannot_be_safely_replaced() {
    let mut api = Client::new("http://127.0.0.1:8000");
    let many = (0..128)
        .map(|i| format!("token=synthetic{i}"))
        .collect::<Vec<_>>()
        .join("&");
    for target in [
        format!("/{}?token={MARKER}", MARKER.replace('-', "%2D")),
        format!("/api?{many}&token={MARKER}&debug={MARKER}"),
    ] {
        let entry =
            json!({"request":{"url":format!("http://127.0.0.1:8000{target}"),"method":"GET"}});
        let data = STANDARD.encode(json!({"log":{"entries":[entry]}}).to_string());
        api.reject("traffic_import", json!({"format":"har","data":data}));
    }
    assert_eq!(api.call("traffic_list", json!({}))["stats"]["stored"], 0);
}

fn frame(reply: bool, seq: u32, bytes: &[u8]) -> Vec<u8> {
    let mut frame = vec![0u8; 54];
    frame[12..14].copy_from_slice(&[0x08, 0x00]);
    frame[14] = 0x45;
    frame[16..18].copy_from_slice(&((bytes.len() + 40) as u16).to_be_bytes());
    frame[23] = 6;
    frame[26..30].copy_from_slice(&[127, 0, 0, 1]);
    frame[30..34].copy_from_slice(&[127, 0, 0, 1]);
    let ports = if reply {
        [0, 80, 0x89, 0x10]
    } else {
        [0x89, 0x10, 0, 80]
    };
    frame[34..38].copy_from_slice(&ports);
    frame[38..42].copy_from_slice(&seq.to_be_bytes());
    frame[46] = 0x50;
    frame.extend(bytes);
    frame
}

fn words(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend(v.to_le_bytes());
    }
}

fn packet_file(ng: bool) -> Vec<u8> {
    let mut buf = Vec::new();
    if ng {
        words(
            &mut buf,
            &[
                0x0a0d0d0a,
                28,
                0x1a2b3c4d,
                1,
                u32::MAX,
                u32::MAX,
                28,
                1,
                20,
                1,
                65535,
                20,
            ],
        );
    } else {
        words(&mut buf, &[0xa1b2c3d4, 0x40002, 0, 0, 65535, 1]);
    }
    let first = b"GET /split?foo=2 HTTP/1.1\r\n";
    let packets = [
        frame(false, 0, first),
        frame(
            false,
            first.len() as u32,
            format!("Host: 127.0.0.1\r\nCookie: sid={MARKER}\r\n\r\n").as_bytes(),
        ),
        frame(
            true,
            0,
            b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\n{}",
        ),
    ];
    for (i, packet) in packets.iter().enumerate() {
        let n = packet.len() as u32;
        let micros = 1000 * i as u32;
        if ng {
            let length = 32 + n.next_multiple_of(4);
            words(&mut buf, &[6, length, 0, 0, 1_000_000 + micros, n, n]);
            buf.extend(packet);
            buf.resize(buf.len().next_multiple_of(4), 0);
            words(&mut buf, &[length]);
        } else {
            words(&mut buf, &[1, micros, n, n]);
            buf.extend(packet);
        }
    }
    buf
}

#[test]
fn packet_formats_group_both_directions_and_reject_truncated_input() {
    let mut api = Client::new("http://127.0.0.1");
    for ng in [false, true] {
        let data = packet_file(ng);
        let format = if ng { "pcapng" } else { "pcap" };
        api.reject(
            "traffic_import",
            json!({"format":format,"data":STANDARD.encode(&data[..data.len()-2])}),
        );
        api.call(
            "traffic_import",
            json!({"format":format,"data":STANDARD.encode(data)}),
        );
        let flow = api.wait_flow();
        assert_eq!(flow["source"], format);
        assert_eq!(flow["packets"], 3);
        assert_eq!(flow["elapsed_ms"], 2);
        assert_eq!(flow["request"]["url"], "http://127.0.0.1/split?foo=2");
        assert_eq!(flow["response"]["body"], "{}");
        assert_eq!(flow["status"], 201);
        let timeline = api.call("traffic_timeline", json!({"id":flow["id"]}));
        assert_eq!(timeline["events"][0]["direction"], "→");
        assert_eq!(timeline["events"][2]["direction"], "←");
        assert_eq!(timeline["events"][2]["offset_ms"], 2.0);
    }
    let one = api.call("traffic_list", json!({"limit":1}));
    let two = api.call(
        "traffic_list",
        json!({"limit":1,"before":one["next_before"]}),
    );
    assert_eq!(two["flows"][0]["source"], "pcap");
    assert!(two["next_before"].is_null());
}

fn exchange(address: &str, request: &str) -> String {
    let mut client = TcpStream::connect(address).unwrap();
    client.set_read_timeout(Some(WAIT)).unwrap();
    client.write_all(request.as_bytes()).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    response
}

fn auth_header(start: &Value) -> String {
    let url = Url::parse(start["proxy_url"].as_str().unwrap()).unwrap();
    let encoded = STANDARD.encode(format!("{}:{}", url.username(), url.password().unwrap()));
    format!("Proxy-Authorization: Basic {encoded}\r\n")
}

#[test]
fn proxy_requires_local_auth_and_one_origin_without_leaking_forwarded_credentials() {
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = service.local_addr().unwrap();
    let origin = format!("http://{host}");
    let mut api = Client::new(&origin);
    assert!(api.call("traffic_list", json!({}))["proxy"].is_null());
    api.reject(
        "traffic_proxy_start",
        json!({"origin":"http://127.0.0.1:1"}),
    );
    let start = api.call("traffic_proxy_start", json!({"origin":origin}));
    let address = start["proxy"]["address"].as_str().unwrap();
    let authorization = auth_header(&start);
    let blocked = exchange(
        address,
        &format!("GET {origin}/ HTTP/1.1\r\nHost: {host}\r\n\r\n"),
    );
    assert!(blocked.starts_with("HTTP/1.1 407"));
    let denied = exchange(
        address,
        &format!("GET http://127.0.0.1:1 HTTP/1.1\r\n{authorization}\r\n"),
    );
    assert!(denied.starts_with("HTTP/1.1 403"));
    let upstream = thread::spawn(move || {
        let (mut stream, _) = service.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let headers = BufReader::new(&stream)
            .lines()
            .map_while(Result::ok)
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase();
        assert!(headers.starts_with("get /health"));
        assert!(headers.contains(MARKER));
        assert!(!headers.contains("proxy-authorization"));
        let body = json!({"ok":true,"echo":MARKER}).to_string();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let reply = exchange(
        address,
        &format!(
            "GET {origin}/health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {MARKER}\r\n{authorization}\r\n"
        ),
    );
    assert!(reply.starts_with("HTTP/1.1 200") && reply.contains(MARKER));
    upstream.join().unwrap();
    let flow = api.wait_flow();
    assert_eq!(flow["status"], 200);
    assert_eq!(flow["target"], format!("{origin}/health"));
    assert_eq!(api.call("traffic_proxy_stop", json!({}))["stopped"], true);
    assert!(api.call("traffic_list", json!({}))["proxy"].is_null());
    assert!(TcpStream::connect(address).is_err());
}

#[test]
fn connect_records_only_metadata() {
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = service.local_addr().unwrap();
    let origin = format!("https://{host}");
    let mut api = Client::new(&origin);
    let start = api.call("traffic_proxy_start", json!({"origin":origin}));
    let mut client = TcpStream::connect(start["proxy"]["address"].as_str().unwrap()).unwrap();
    client.set_read_timeout(Some(WAIT)).unwrap();
    write!(
        client,
        "CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n{}\r\n",
        auth_header(&start)
    )
    .unwrap();
    let mut response = [0u8; 39];
    client.read_exact(&mut response).unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"));
    let (mut upstream, _) = service.accept().unwrap();
    upstream.set_read_timeout(Some(WAIT)).unwrap();
    client.write_all(MARKER.as_bytes()).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let mut bytes = String::new();
    upstream.read_to_string(&mut bytes).unwrap();
    assert_eq!(bytes, MARKER);
    upstream.shutdown(Shutdown::Write).unwrap();
    let flow = api.wait_flow();
    assert_eq!(flow["protocol"], "CONNECT");
    assert!(flow["request"].is_null() && flow["response"].is_null());
    api.reject("traffic_to_request", json!({"id":flow["id"]}));
    api.call("traffic_proxy_stop", json!({}));
}

#[test]
fn wirefin_only_reads_existing_metadata_from_loopback() {
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = service.local_addr().unwrap();
    let mut api = Client::new(&format!("http://{host}"));
    api.reject("traffic_wirefin", json!({"port":1}));
    let bridge = thread::spawn(move || {
        for name in ["list_flows", "list_flows", "get_flow_timeline"] {
            let (mut stream, _) = service.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let mut reader = BufReader::new(&stream);
            let headers = reader
                .by_ref()
                .lines()
                .map_while(Result::ok)
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
                .to_ascii_lowercase();
            assert!(headers.starts_with("post /mcp "));
            assert!(headers.contains(&format!("authorization: bearer {MARKER}")));
            let length = headers
                .lines()
                .find_map(|h| h.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut data = vec![0; length];
            reader.read_exact(&mut data).unwrap();
            let request: Value = serde_json::from_slice(&data).unwrap();
            assert_eq!(request["params"]["name"], name);
            let text = if name == "list_flows" {
                format!(
                    "#10 [TLS] {MARKER} {MARKER} | 127.0.0.1:443 | 5.0ms | 6 pkts | flag=- | proc={MARKER}"
                )
            } else {
                assert_eq!(request["params"]["arguments"]["flow_id"], 10);
                format!(
                    "summary: {MARKER}\n  #1 +   0.0ms → {MARKER} (77B)\n  #2 +   4.5ms ← {MARKER} (110B) pair=1\n"
                )
            };
            let body=json!({"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":text}],"isError":false}}).to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    for _ in 0..2 {
        api.call(
            "traffic_wirefin",
            json!({"port":host.port(),"token":MARKER}),
        );
    }
    let stats = api.call("traffic_list", json!({"source":"wirefin"}));
    assert_eq!(stats["stats"]["matched"], 1);
    assert_eq!(stats["stats"]["protocols"]["TLS"], 1);
    let flow = api.wait_flow();
    let result = api.call("traffic_timeline", json!({"id":flow["id"],"token":MARKER}));
    assert_eq!(result["events"][1]["offset_ms"], 4.5);
    assert_eq!(result["events"][1]["direction"], "←");
    assert_eq!(result["events"][0]["bytes"], 77);
    assert_eq!(result["truncated"], true);
    bridge.join().unwrap();
    assert_eq!(flow["protocol"], "TLS");
    assert_eq!(flow["packets"], 6);
    assert!(flow["request"].is_null());
}

//! Real workbench process and SQLite workspace, with a loopback Chat Completions provider.
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    net::TcpListener,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use tempfile::TempDir;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Workbench<'a> {
    _server: Server,
    client: Client,
    origin: String,
    token: String,
    key: &'a str,
}

impl<'a> Workbench<'a> {
    fn start(dir: &TempDir, key: &'a str) -> Self {
        let mut server = Server(
            Command::new(env!("CARGO_BIN_EXE_apitty"))
                .arg("serve")
                .env("APITTY_DATA_DIR", dir.path())
                .env_remove("APITTY_ALLOWED_ORIGINS")
                .env_remove("APITTY_TEST_PROFILES")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let line = BufReader::new(server.0.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap();
        let origin = line.strip_prefix("Apitty: ").unwrap().trim_end_matches('/');
        assert!(origin.starts_with("http://127.0.0.1:"));
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        let html = client.get(origin).send().unwrap().text().unwrap();
        let token = html
            .split_once("name=\"apitty-token\" content=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        Self {
            _server: server,
            client,
            origin: origin.into(),
            token: token.into(),
            key,
        }
    }

    fn call(&self, name: &str, args: Value, expected: StatusCode) -> Value {
        let response = self
            .client
            .post(format!("{}/api/{name}", self.origin))
            .header("origin", &self.origin)
            .header("x-apitty-token", &self.token)
            .json(&args)
            .send()
            .unwrap();
        assert_eq!(response.status(), expected, "{name}");
        let text = response.text().unwrap();
        assert!(!text.contains(self.key), "provider key exposed by {name}");
        serde_json::from_str(&text).unwrap()
    }

    fn ok(&self, name: &str, args: Value) -> Value {
        self.call(name, args, StatusCode::OK)
    }

    fn configure(&self, base: &str, remember: bool) -> Value {
        let config = self.ok(
            "assistant_save",
            json!({
                "endpoint":format!("{base}/v1"), "model":"test",
                "api_key":self.key, "remember":remember
            }),
        );
        assert_eq!(config["has_key"], true);
        assert_eq!(config["remembered"], remember);
        assert_eq!(config["remember_available"], cfg!(windows));
        config
    }

    fn switch_provider(&self, base: &str) {
        let config = self.ok(
            "assistant_save",
            json!({
                "endpoint":format!("{base}/v2/chat/completions"), "model":"test"
            }),
        );
        assert_eq!(config["has_key"], false);
        assert_eq!(config["remembered"], false);
        // The replacement provider rejects any Authorization header.
        assert_eq!(
            self.ok("assistant_chat", chat(&config, false, "ask"))["content"],
            "ok"
        );
    }
}

fn chat(config: &Value, agent: bool, prompt: &str) -> Value {
    json!({
        "endpoint":config["endpoint"], "model":config["model"],
        "agent":agent, "messages":[{"role":"user","content":prompt}]
    })
}

async fn provider(
    State(key): State<String>,
    Path(version): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let auth = headers.get("authorization");
    let authenticated = match version.as_str() {
        "v1" => auth.is_some_and(|header| header.as_bytes() == format!("Bearer {key}").as_bytes()),
        "v2" => auth.is_none(),
        _ => false,
    };
    if !authenticated || body["model"] != "test" || body["messages"][0]["role"] != "system" {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let prompt = body["messages"][1]["content"].as_str().unwrap_or_default();
    let message = match prompt {
        "ask" if body.get("tools").is_none() => json!({"content":"ok"}),
        "echo" => json!({"content":key}),
        "propose" | "unknown" | "unsolicited" => {
            if prompt == "propose"
                && !body["tools"].as_array().is_some_and(|tools| {
                    tools
                        .iter()
                        .any(|t| t["function"]["name"] == "save_request")
                })
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            let name = if prompt == "unknown" {
                "unknown_tool"
            } else {
                "save_request"
            };
            let args = json!({"request":{"name":"proposal", "url":"http://127.0.0.1/example"}});
            json!({"tool_calls":[{"type":"function","function":{"name":name,"arguments":args.to_string()}}]})
        }
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    Ok(Json(json!({"choices":[{"message":message}]})))
}

fn with_provider(test: impl FnOnce(&str, &str, &TempDir, &AtomicUsize)) {
    let dir = tempfile::tempdir().unwrap();
    let key = format!("{:016x}", getrandom::u64().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let observed = hits.clone();
    let router = Router::new()
        .route("/{version}/chat/completions", post(provider))
        .with_state(key.clone())
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                observed.fetch_add(1, Ordering::SeqCst);
                async move { next.run(request).await }
            },
        ));
    thread::scope(|scope| {
        let (_stop, closed) = tokio::sync::oneshot::channel::<()>();
        scope.spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    axum::serve(listener, router)
                        .with_graceful_shutdown(async {
                            let _ = closed.await;
                        })
                        .await
                        .unwrap();
                });
        });
        test(&base, &key, &dir, &hits);
    });
}

fn check_storage(dir: &TempDir, key: &str) {
    let bytes = fs::read(dir.path().join("apitty.sqlite3")).unwrap();
    let array = serde_json::to_vec(key.as_bytes()).unwrap();
    for plain in [key.as_bytes(), &array] {
        assert!(!bytes.windows(plain.len()).any(|chunk| chunk == plain));
    }
}

#[test]
fn proposals_require_separate_approval_and_reject_unknown_tools() {
    with_provider(|base, key, dir, _| {
        let app = Workbench::start(dir, key);
        let unauthenticated = app
            .client
            .post(format!("{}/api/assistant_config", app.origin))
            .header("origin", &app.origin)
            .json(&json!({}))
            .send()
            .unwrap();
        assert_eq!(unauthenticated.status(), StatusCode::FORBIDDEN);
        let config = app.configure(base, false);
        let answer = app.ok("assistant_chat", chat(&config, false, "ask"));
        assert_eq!(answer, json!({"content":"ok","proposals":[]}));
        for args in [
            chat(&config, false, "unsolicited"),
            chat(&config, true, "unknown"),
            chat(&config, false, "echo"),
        ] {
            app.call("assistant_chat", args, StatusCode::BAD_REQUEST);
        }
        app.call(
            "assistant_execute",
            json!({"name":"unknown_tool","arguments":{}}),
            StatusCode::BAD_REQUEST,
        );

        let answer = app.ok("assistant_chat", chat(&config, true, "propose"));
        let proposal = &answer["proposals"][0];
        assert_eq!(proposal["name"], "save_request");
        assert_eq!(app.ok("list_requests", json!({}))["requests"], json!([]));
        let saved = app.ok("assistant_execute", proposal.clone());
        let requests = app.ok("list_requests", json!({}));
        assert_eq!(requests["requests"].as_array().unwrap().len(), 1);
        assert_eq!(requests["requests"][0]["id"], saved["id"]);
        assert_eq!(requests["requests"][0]["name"], "proposal");
        check_storage(dir, key);
        app.switch_provider(base);
    });
}

#[test]
fn another_window_cannot_redirect_an_existing_conversation() {
    with_provider(|base, key, dir, hits| {
        let original = Workbench::start(dir, key);
        let config = original.configure(base, false);
        let conversation = chat(&config, false, "ask");
        original.ok("assistant_chat", conversation.clone());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        for field in ["model", "endpoint"] {
            let mut unbound = conversation.clone();
            unbound.as_object_mut().unwrap().remove(field);
            original.call("assistant_chat", unbound, StatusCode::BAD_REQUEST);
        }

        // A second process changes the shared workspace, not the old tab's cached settings.
        let other = Workbench::start(dir, key);
        for changed in [
            json!({"endpoint": config["endpoint"], "model":"different"}),
            json!({"endpoint": format!("{base}/v2"), "model": config["model"]}),
        ] {
            other.ok("assistant_save", changed);
            original.call(
                "assistant_chat",
                conversation.clone(),
                StatusCode::BAD_REQUEST,
            );
            // A provider error would also return HTTP 400, but the conversation would have leaked.
            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }

        let current = original.ok("assistant_config", json!({}));
        original.ok("assistant_chat", chat(&current, false, "ask"));
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn context_keeps_names_but_removes_credentials_parameters_body_and_examples() {
    with_provider(|base, key, dir, hits| {
        let app = Workbench::start(dir, key);
        app.configure(base, false);
        let context = app.ok(
            "assistant_context",
            json!({"request":{
                "name":"Order", "method":"POST", "description":"Create an order",
                "url":"https://example.org/orders?source=hidden-query#hidden-fragment",
                "body_type":"json", "body":"{\"id\":\"hidden-body\"}",
                "response_example":"hidden-example",
                "parameter_docs":{"id":"hidden-doc"},
                "headers":{"X-Trace":"hidden-header", "Authorization":format!("Bearer {key}")},
                "query":{"region":"hidden-region"}
            }}),
        );
        assert!(!context.to_string().contains("hidden-"));
        assert_eq!(context["name"], "Order");
        assert_eq!(context["description"], "Create an order");
        assert_eq!(context["method"], "POST");
        assert_eq!(context["url"], "https://example.org/orders");
        assert_eq!(context["body_type"], "json");
        assert_eq!(context["headers"], json!(["Authorization", "X-Trace"]));
        assert_eq!(context["query"], json!(["region"]));
        assert_eq!(context.as_object().unwrap().len(), 7);
        let masked = app.ok(
            "assistant_context",
            json!({"request":{
                "url":"https://hidden-user:hidden-pass@example.org/orders",
                "name":"https://hidden-user:hidden-pass@example.org/orders"
            }}),
        );
        assert_eq!(masked["url"], "[隐藏]");
        assert!(!masked.to_string().contains("hidden-"));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn restart_forgets_session_keys_and_recovers_only_windows_protected_keys() {
    with_provider(|base, key, dir, _| {
        let app = Workbench::start(dir, key);
        app.configure(base, false);
        drop(app);
        let app = Workbench::start(dir, key);
        assert_eq!(app.ok("assistant_config", json!({}))["has_key"], false);
        #[cfg(windows)]
        {
            app.configure(base, true);
            drop(app);
            check_storage(dir, key);
            let restored = Workbench::start(dir, key);
            let config = restored.ok("assistant_config", json!({}));
            assert_eq!(config["has_key"], true);
            assert_eq!(config["remembered"], true);
            // A successful answer proves that the restarted process recovered the actual key.
            assert_eq!(
                restored.ok("assistant_chat", chat(&config, false, "ask"))["content"],
                "ok"
            );
            restored.switch_provider(base);
        }
    });
}

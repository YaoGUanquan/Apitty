use crate::{app::App, model::Variables, update::Updater};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{net::TcpListener, path::PathBuf, sync::Arc};
use tokio::sync::Semaphore;

struct Server {
    app: App,
    host: String,
    token: String,
    slots: Arc<Semaphore>,
    updater: Arc<Updater>,
}

pub fn launch(app: App, port: u16, desktop: bool, data: PathBuf) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port)).context("无法绑定本机端口")?;
    listener.set_nonblocking(true)?;
    let host = listener.local_addr()?.to_string();
    let url = format!("http://{host}/");
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("无法创建会话"))?;
    let updater = Arc::new(Updater::new(desktop && cfg!(windows)));
    let state = Arc::new(Server {
        app,
        host,
        token: random.iter().map(|b| format!("{b:02x}")).collect(),
        slots: Arc::new(Semaphore::new(4)),
        updater: updater.clone(),
    });
    let serve = move || -> Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            axum::serve(listener, router(state)).await
        })?;
        Ok(())
    };
    #[cfg(windows)]
    if desktop {
        std::thread::Builder::new()
            .name("apitty-ui".into())
            .spawn(move || {
                if let Err(err) = serve() {
                    eprintln!("{err}");
                }
            })?;
        return window(url, data, updater);
    }
    #[cfg(not(windows))]
    let _ = (desktop, data);
    println!("Apitty: {url}");
    serve()
}

#[cfg(windows)]
fn window(url: String, data: PathBuf, updater: Arc<Updater>) -> Result<()> {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoop},
        platform::windows::{IconExtWindows, WindowBuilderExtWindows},
        window::{Icon, WindowBuilder},
    };
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    use wry::{MemoryUsageLevel, WebViewBuilderExtWindows, WebViewExtWindows};
    // Explorer gives a double-clicked console application its own empty console.
    // SAFETY: pass a writable one-element buffer, and never detach a shared shell.
    let mut pid = 0;
    unsafe {
        if GetConsoleProcessList(&mut pid, 1) == 1 {
            FreeConsole();
        }
    }
    let event_loop = EventLoop::new();
    let proxy = event_loop.create_proxy();
    let icon = Icon::from_resource(1, None).ok();
    let window = WindowBuilder::new()
        .with_title("Apitty · API 工作台")
        .with_window_icon(icon.clone())
        .with_taskbar_icon(icon)
        .with_inner_size(LogicalSize::new(1260.0, 840.0))
        .with_min_inner_size(LogicalSize::new(540.0, 520.0))
        .build(&event_loop)?;
    let mut context = wry::WebContext::new(Some(data.join("webview")));
    let view = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_additional_browser_args("--disable-gpu")
        .with_url(&url)
        .with_ipc_handler(move |message| {
            if message.body() == "finish-update" {
                let _ = proxy.send_event(());
            }
        })
        .with_navigation_handler(move |location| location == url)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_devtools(false)
        .build(&window)
        .context("请检查 WebView2 运行时，或用 apitty serve 启动浏览器模式")?;
    event_loop.run(move |event, _, control| {
        *control = ControlFlow::Wait;
        if matches!(event, Event::UserEvent(())) && updater.restarted() {
            *control = ControlFlow::Exit;
        } else if let Event::WindowEvent { event, .. } = event {
            match event {
                WindowEvent::CloseRequested => {
                    updater.closing();
                    *control = ControlFlow::Exit;
                }
                WindowEvent::Focused(active) => {
                    // Older WebView2 versions may not expose the memory target.
                    let _ = view.set_memory_usage_level(if active {
                        MemoryUsageLevel::Normal
                    } else {
                        MemoryUsageLevel::Low
                    });
                }
                _ => {}
            }
        }
    })
}

fn router(state: Arc<Server>) -> Router {
    Router::new()
        .route("/", get(index))
        .route(
            "/style.css",
            get(|| async {
                asset(
                    "text/css",
                    concat!(
                        include_str!("../ui/style.css"),
                        "\n",
                        include_str!("../ui/payload.css"),
                        "\n",
                        include_str!("../ui/imports.css"),
                        "\n",
                        include_str!("../ui/traffic.css"),
                        "\n",
                        include_str!("../ui/studio.css"),
                        "\n",
                        include_str!("../ui/headers.css"),
                        "\n",
                        include_str!("../ui/update.css"),
                        "\n",
                        include_str!("../ui/base-url.css"),
                        "\n",
                        include_str!("../ui/delivery.css"),
                        "\n",
                        include_str!("../ui/contracts.css"),
                        "\n",
                        include_str!("../ui/scenarios.css"),
                        "\n",
                        include_str!("../ui/outputs.css"),
                        "\n",
                        include_str!("../ui/design.css")
                    ),
                )
            }),
        )
        .route(
            "/app.js",
            get(|| async {
                asset(
                    "text/javascript",
                    concat!(
                        include_str!("../ui/app.js"),
                        "\n;",
                        include_str!("../ui/library.js"),
                        "\n;",
                        include_str!("../ui/organize.js"),
                        "\n;",
                        include_str!("../ui/base-url.js"),
                        "\n;",
                        include_str!("../ui/payload.js"),
                        "\n;",
                        include_str!("../ui/imports.js"),
                        "\n;",
                        include_str!("../ui/traffic.js"),
                        "\n;",
                        include_str!("../ui/testing.js"),
                        "\n;",
                        include_str!("../ui/assistant.js"),
                        "\n;",
                        include_str!("../ui/headers.js"),
                        "\n;",
                        include_str!("../ui/update.js"),
                        "\n;",
                        include_str!("../ui/delivery.js"),
                        "\n;",
                        include_str!("../ui/contracts.js"),
                        "\n;",
                        include_str!("../ui/scenarios.js"),
                        "\n;",
                        include_str!("../ui/outputs.js"),
                        "\n;",
                        include_str!("../ui/design.js")
                    ),
                )
            }),
        )
        .route(
            "/logo.svg",
            get(|| async { asset("image/svg+xml", include_str!("../ui/logo.svg")) }),
        )
        .route("/echo", get(echo).post(echo))
        .route("/api/{name}", post(api))
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), protect))
        .with_state(state)
}

fn asset(mime: &'static str, text: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime)], text)
}

async fn index(State(server): State<Arc<Server>>) -> Html<String> {
    Html(
        include_str!("../ui/index.html")
            .replace("__APITTY_TOKEN__", &server.token)
            .replace("__APITTY_VERSION__", env!("CARGO_PKG_VERSION")),
    )
}

async fn protect(State(server): State<Arc<Server>>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if host != Some(&server.host)
        || headers
            .get(header::ORIGIN)
            .is_some_and(|origin| origin != &format!("http://{}", server.host))
        || headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin" && v != "none")
        || (request.uri().path().starts_with("/api/")
            && headers.get("x-apitty-token").and_then(|v| v.to_str().ok()) != Some(&server.token))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(request).await;
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static(
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    res
}

async fn echo(method: Method, Query(query): Query<Variables>, body: Bytes) -> Json<Value> {
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::from(String::from_utf8_lossy(&body)))
    };
    Json(json!({"method":method.as_str(),"query":query,"body":body}))
}

async fn api(
    State(server): State<Arc<Server>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Response {
    if !headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(permit) = server.slots.clone().try_acquire_owned() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"运行中任务较多，请稍后重试"})),
        )
            .into_response();
    };
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match name.as_str() {
            "info" => Ok(json!({
                "command": std::env::current_exe()?, "args": ["mcp"],
                "version": env!("CARGO_PKG_VERSION"), "auto_update_check": server.updater.desktop,
            })),
            "update_check" => server.updater.check(args),
            "update_skip" => server.app.workbench(&name, args).inspect(|result| {
                server.updater.discard(&result["skipped"]);
            }),
            "update_download" => server.updater.prepare(args),
            "update_install" => server.updater.install(args),
            "update_progress" => Ok(server.updater.progress()),
            _ => server.app.workbench(&name, args),
        }
    });
    match task.await {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":e.to_string()})),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

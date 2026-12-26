use crate::model::{Check, Expectations, Outcome, Request};
use anyhow::{Result, anyhow, ensure};
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

mod payload;
pub use payload::{delete_attachment, resolve_files, upload_attachment};

const BODY_LIMIT: usize = 1024 * 1024;
const AGENT: &str = concat!("Apitty/", env!("CARGO_PKG_VERSION"));

pub fn client() -> Result<Client> {
    build_client(Client::builder().user_agent(AGENT))
}

// API requests choose User-Agent per template. Client defaults would restore
// it even after an explicit opt-out.
pub fn api_client() -> Result<Client> {
    build_client(Client::builder())
}

fn build_client(builder: reqwest::blocking::ClientBuilder) -> Result<Client> {
    builder
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| anyhow!("无法初始化 HTTP 客户端，请检查系统证书"))
}

/// Only application defaults belong in the snapshot. Multipart's boundary,
/// Host and Content-Length are generated later by the HTTP transport.
pub(crate) fn default_headers(request: &Request) -> impl Iterator<Item = (&'static str, &str)> {
    let mut accept = Some("*/*");
    let mut agent = Some(AGENT);
    let mut cache = Some("no-cache");
    let mut encoding = Some("gzip");
    let mut mime = payload::content_type(request);
    for key in request
        .headers
        .keys()
        .chain(&request.disabled_default_headers)
    {
        if key.eq_ignore_ascii_case("Accept") {
            accept = None;
        } else if key.eq_ignore_ascii_case("User-Agent") {
            agent = None;
        } else if key.eq_ignore_ascii_case("Cache-Control") {
            cache = None;
        } else if key.eq_ignore_ascii_case("Range") {
            // Explicit identity prevents the gzip decoder from negotiating a compressed range.
            encoding = encoding.map(|_| "identity");
        } else if key.eq_ignore_ascii_case("Accept-Encoding") {
            encoding = None;
        } else if key.eq_ignore_ascii_case("Content-Type") {
            mime = None;
        }
    }
    [
        ("Accept", accept),
        ("User-Agent", agent),
        ("Cache-Control", cache),
        ("Accept-Encoding", encoding),
        ("Content-Type", mime),
    ]
    .into_iter()
    .filter_map(|(key, value)| value.map(|v| (key, v)))
}

pub fn validate(request: &Request) -> Result<()> {
    validate_url(&request.url, false)?;
    validate_fields(request, false)
}

pub fn validate_template(request: &Request) -> Result<()> {
    validate_url(&request.url, true)?;
    validate_fields(request, true)
}

fn validate_url(raw: &str, template: bool) -> Result<()> {
    ensure!(
        !raw.contains('#'),
        "请求 URL 不允许片段，字符 # 请编码为 %23"
    );
    ensure!(
        !raw.contains(char::is_control) && !raw.contains('\\'),
        "URL 包含无效字符"
    );
    // A base variable may provide the entire origin. Ignore :// in a path or query.
    let Some((scheme, rest)) = raw
        .split_once("://")
        .filter(|(s, _)| !s.contains(['/', '?']))
    else {
        ensure!(
            template && raw.starts_with("{{"),
            "URL 必须以 http:// 或 https:// 开头"
        );
        let base = raw.split(['/', '?']).next().unwrap_or_default();
        ensure!(!base.contains('@'), "URL 不能包含用户名或密码");
        return Ok(());
    };
    let dynamic_scheme = template && scheme.contains("{{");
    ensure!(
        scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || dynamic_scheme,
        "只支持 HTTP(S) URL"
    );
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    ensure!(!authority.is_empty(), "URL 缺少主机名");
    ensure!(!authority.contains('@'), "URL 不能包含用户名或密码");
    if template && authority.contains("{{") {
        return Ok(());
    }
    let url = if dynamic_scheme {
        Url::parse(&format!("https://{rest}"))
    } else {
        Url::parse(raw)
    }
    .map_err(|_| anyhow!("URL 无效"))?;
    ensure!(url.has_host(), "URL 缺少主机名");
    Ok(())
}

fn validate_fields(request: &Request, template: bool) -> Result<()> {
    ensure!(
        matches!(
            request.method.as_str(),
            "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" | "OPTIONS"
        ),
        "不支持的 HTTP 方法"
    );
    ensure!(
        (1..=120_000).contains(&request.timeout_ms),
        "请求超时必须在 1 到 120000 毫秒之间"
    );
    ensure!(request.headers.len() <= 128, "请求头最多 128 项");
    let mut seen = std::collections::HashSet::new();
    for key in &request.disabled_default_headers {
        let key =
            HeaderName::from_bytes(key.as_bytes()).map_err(|_| anyhow!("默认请求头名称无效"))?;
        ensure!(
            matches!(
                key.as_str(),
                "user-agent" | "cache-control" | "content-type"
            ),
            "仅可关闭 User-Agent、Cache-Control 或 Content-Type"
        );
        ensure!(
            key != "content-type" || request.body_type != "multipart",
            "multipart 必须自动设置 Content-Type 和边界"
        );
        ensure!(seen.insert(key), "关闭的默认请求头重复（忽略大小写）");
    }
    // An explicit value always wins, even when its automatic default is off.
    seen.clear();
    for (key, value) in &request.headers {
        let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| anyhow!("请求头名称无效"))?;
        ensure!(
            !matches!(
                name.as_str(),
                "host"
                    | "x-apitty-token"
                    | "content-length"
                    | "connection"
                    | "transfer-encoding"
                    | "te"
                    | "trailer"
                    | "upgrade"
                    | "proxy-connection"
                    | "proxy-authorization"
                    | "keep-alive"
            ),
            "禁止手动设置 {name} 请求头"
        );
        ensure!(seen.insert(name), "请求头名称重复（忽略大小写）");
        ensure!(HeaderValue::from_str(value).is_ok(), "请求头值无效");
    }
    payload::validate(request, template)?;
    if let Some(body) = &request.body {
        ensure!(body.len() <= BODY_LIMIT, "请求体不能超过 1 MiB");
        if request.body_type == "json" {
            serde_json::from_str::<serde::de::IgnoredAny>(body)
                .map_err(|e| anyhow!("JSON 请求体无效（行 {}，列 {}）", e.line(), e.column()))?;
        } else if request.body_type == "xml" {
            crate::privacy::check_xml(body, false)?;
        }
    }
    if let Some(status) = request.expect.status {
        ensure!(
            (100..=599).contains(&status),
            "预期状态码必须在 100 到 599 之间"
        );
    }
    for pointer in request.expect.json_equals.keys() {
        ensure!(
            (pointer.is_empty() || pointer.starts_with('/'))
                && pointer
                    .split('~')
                    .skip(1)
                    .all(|suffix| suffix.starts_with(['0', '1'])),
            "JSON Pointer 应以 / 开头，使用 ~0 和 ~1 转义 ~ 和 /"
        );
    }
    Ok(())
}

pub fn execute(client: &Client, request: &Request, data: &Path) -> Outcome {
    let mut outcome = Outcome::default();
    let start = Instant::now();
    let result = validate(request).and_then(|()| send(client, request, data, &mut outcome));
    outcome.elapsed_ms = start.elapsed().as_millis() as u64;
    match result {
        Ok(()) => evaluate(&request.expect, &mut outcome),
        Err(error) => outcome.error = Some(error.to_string()),
    }
    payload::scrub_echo(data, request, &mut outcome);
    outcome
}

fn send(client: &Client, request: &Request, data: &Path, outcome: &mut Outcome) -> Result<()> {
    let method = Method::from_bytes(request.method.as_bytes())?;
    let mut builder = client
        .request(method, &request.url)
        .query(&request.query)
        .timeout(Duration::from_millis(request.timeout_ms));
    for (key, value) in &request.headers {
        builder = builder.header(key, value);
    }
    for (key, value) in default_headers(request) {
        if key != "Content-Type" || request.body_type != "multipart" {
            builder = builder.header(key, value);
        }
    }
    let builder = payload::attach(builder, data, request)?;
    // reqwest errors may include the full URL, query parameters or credentials.
    let response = builder.send().map_err(|e| {
        if e.is_timeout() {
            anyhow!("请求超时")
        } else if e.is_connect() {
            anyhow!("连接失败，请检查地址、网络和 TLS 证书")
        } else {
            anyhow!("无法发送 HTTP 请求，请检查地址和请求参数")
        }
    })?;
    outcome.status = Some(response.status().as_u16());
    copy_headers(response.headers(), outcome);

    // Read one byte beyond the limit, including for chunked and gzip responses.
    let mut bytes = Vec::new();
    let read = response
        .take((BODY_LIMIT + 1) as u64)
        .read_to_end(&mut bytes);
    outcome.truncated = bytes.len() > BODY_LIMIT || read.is_err();
    bytes.truncate(BODY_LIMIT);
    outcome.bytes = bytes.len();
    outcome.body = String::from_utf8(bytes).unwrap_or_else(|e| {
        let mut text = String::from_utf8_lossy(e.as_bytes()).into_owned();
        if text.len() > BODY_LIMIT {
            outcome.truncated = true;
            text.truncate(text.floor_char_boundary(BODY_LIMIT));
        }
        text
    });
    read.map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut
            || e.get_ref()
                .and_then(|e| e.downcast_ref::<reqwest::Error>())
                .is_some_and(reqwest::Error::is_timeout)
        {
            anyhow!("读取响应超时")
        } else {
            anyhow!("响应读取失败，数据可能不完整")
        }
    })?;
    Ok(())
}

fn copy_headers(headers: &HeaderMap, outcome: &mut Outcome) {
    for (name, value) in headers {
        let entry = outcome.headers.entry(name.to_string()).or_default();
        if !entry.is_empty() {
            entry.push_str(", ");
        }
        entry.push_str(&String::from_utf8_lossy(value.as_bytes()));
    }
}

fn evaluate(expect: &Expectations, outcome: &mut Outcome) {
    let mut check = |label, passed| outcome.checks.push(Check { label, passed });
    if let Some(status) = expect.status {
        check(format!("状态码 = {status}"), outcome.status == Some(status));
    } else {
        check(
            "状态码为 2xx".into(),
            matches!(outcome.status, Some(200..=299)),
        );
    }
    if let Some(max) = expect.max_ms {
        check(format!("耗时 ≤ {max} ms"), outcome.elapsed_ms <= max);
    }
    if let Some(needle) = &expect.contains {
        check("响应包含指定文本".into(), outcome.body.contains(needle));
    }
    if !expect.json_equals.is_empty() {
        let json = if outcome.truncated {
            None
        } else {
            serde_json::from_str::<Value>(&outcome.body).ok()
        };
        for (pointer, expected) in &expect.json_equals {
            let actual = json.as_ref().and_then(|json| json.pointer(pointer));
            check(format!("JSON {pointer} 值匹配"), actual == Some(expected));
        }
    }
    outcome.passed = outcome.checks.iter().all(|check| check.passed);
}

#[cfg(test)]
mod tests;

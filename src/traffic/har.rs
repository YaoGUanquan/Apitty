//! Common sanitization boundary for proxy, offline HTTP and HAR records.
use super::{Flow, MAX_BODY, MAX_INPUT, MAX_ROWS, Request, STANDARD, now, privacy, state, web_url};
use crate::model::{Outcome, Variables};
use anyhow::{Context, Result, ensure};
use base64::Engine;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use url::form_urlencoded;

#[derive(Default)]
pub(super) struct Message {
    pub headers: Variables,
    pub body: Vec<u8>,
    pub incomplete: bool,
}

fn secret(key: &str) -> bool {
    privacy::sensitive(key)
        || matches!(
            key.to_ascii_lowercase().as_str(),
            "pwd" | "auth" | "sid" | "session" | "jwt" | "bearer" | "passphrase"
        )
}

fn remember(secrets: &mut Variables, value: &str) {
    // One extra entry signals overflow. Never publish a partially scrubbed flow.
    if !value.is_empty() && secrets.len() <= 128 {
        secrets.insert(format!("{}_token", secrets.len()), value.into());
    }
}

fn echoes(text: &str, secrets: &Variables) -> bool {
    secrets.values().any(|value| text.contains(value))
}

fn path_echoes(path: &str, secrets: &Variables) -> bool {
    if echoes(path, secrets) {
        return true;
    }
    if secrets.is_empty() || !path.contains('%') {
        return false;
    }
    // Decode as one form value, preserving '+' and '&' as literal path data.
    let field = format!("p={}", path.replace('+', "%2B").replace('&', "%26"));
    form_urlencoded::parse(field.as_bytes()).any(|(_, value)| echoes(&value, secrets))
}

fn placeholder(group: &str, key: &str) -> String {
    if group == "header" && key == "authorization" {
        return "{{token}}".into();
    }
    let mut name = format!("{group}_");
    for ch in key.chars().take(55) {
        name.push(if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        });
    }
    if !privacy::sensitive(&name) {
        name.push_str("_secret");
    }
    format!("{{{{{name}}}}}")
}

fn sanitize_json(value: &mut Value, secrets: &mut Variables, request: bool) {
    match value {
        Value::Object(obj) => {
            for (key, item) in obj {
                if secret(key) {
                    if let Some(raw) = item.as_str() {
                        remember(secrets, raw);
                    } else if item.is_number() {
                        remember(secrets, &item.to_string());
                    }
                    *item = Value::from(if request {
                        placeholder("body", key)
                    } else {
                        "[redacted]".into()
                    });
                } else {
                    sanitize_json(item, secrets, request);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                sanitize_json(item, secrets, request);
            }
        }
        _ => {}
    }
}

// Only run after both messages have contributed their secrets. An ordinary
// field such as `confirm` may repeat a password appearing later in the object.
fn scrub_json_echoes(value: &mut Value, secrets: &Variables) {
    match value {
        Value::Object(obj) => {
            if obj.keys().any(|key| echoes(key, secrets)) {
                *value = Value::from("{{body_echo_secret}}");
                return;
            }
            for (key, item) in obj {
                if !secret(key) {
                    scrub_json_echoes(item, secrets);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_echoes(item, secrets);
            }
        }
        Value::String(text) if echoes(text, secrets) => *text = "{{body_echo_secret}}".into(),
        Value::Number(n) if echoes(&n.to_string(), secrets) => {
            *value = Value::from("{{body_echo_secret}}");
        }
        _ => {}
    }
}

fn remember_params(input: &[u8], secrets: &mut Variables) {
    for (key, value) in form_urlencoded::parse(input) {
        if secret(&key) || key.eq_ignore_ascii_case("code") {
            remember(secrets, &value);
        }
    }
}

fn params(input: &[u8], secrets: &Variables, group: &str) -> Result<String> {
    let mut out = String::new();
    for (key, value) in form_urlencoded::parse(input) {
        ensure!(!echoes(&key, secrets), "参数名包含敏感值");
        if !out.is_empty() {
            out.push('&');
        }
        let encode = |v: &str| form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        out.push_str(&encode(&key));
        out.push('=');
        if secret(&key) || key.eq_ignore_ascii_case("code") || echoes(&value, secrets) {
            out.push_str(&placeholder(group, &key));
        } else {
            out.push_str(&encode(&value));
        }
    }
    Ok(out)
}

fn clean_headers(headers: Variables, secrets: &mut Variables, request: bool) -> Variables {
    let mut result = Variables::new();
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        if secret(&name) {
            remember(secrets, &value);
            let prefix = match value.trim().split_once(char::is_whitespace) {
                Some((scheme, key)) if scheme.eq_ignore_ascii_case("bearer") => {
                    remember(secrets, key.trim());
                    "Bearer "
                }
                Some((scheme, key)) if scheme.eq_ignore_ascii_case("basic") => {
                    remember(secrets, key.trim());
                    "Basic "
                }
                _ => "",
            };
            if matches!(name.as_str(), "cookie" | "set-cookie") {
                // Set-Cookie's trailing fields describe attributes (e.g. Path=/).
                for cookie in value.split(';') {
                    if let Some((_, key)) = cookie.split_once('=') {
                        remember(secrets, key.trim());
                    }
                    if name == "set-cookie" {
                        break;
                    }
                }
            }
            if name != "proxy-authorization" && name.len() <= 80 {
                let marker = if request {
                    format!("{prefix}{}", placeholder("header", &name))
                } else {
                    "[redacted]".into()
                };
                result.insert(name, marker);
            }
        } else if matches!(
            name.as_str(),
            "content-type"
                | "accept"
                | "accept-language"
                | "cache-control"
                | "content-length"
                | "content-encoding"
        ) && !(request && name == "content-length")
            && value.len() < 512
            && !value.contains(char::is_control)
        {
            result.insert(name, value);
        }
    }
    result
}

fn body(
    message: &Message,
    headers: &Variables,
    secrets: &mut Variables,
    request: bool,
) -> Result<(Option<String>, &'static str, bool)> {
    if message.incomplete
        || message.body.len() > MAX_BODY
        || headers.contains_key("content-encoding")
    {
        return Ok((None, "text", true));
    }
    if message.body.is_empty() {
        return Ok((None, "text", false));
    }
    let mime = headers
        .get("content-type")
        .map_or("", String::as_str)
        .to_ascii_lowercase();
    if let Ok(mut json) = serde_json::from_slice::<Value>(&message.body) {
        sanitize_json(&mut json, secrets, request);
        if request {
            scrub_json_echoes(&mut json, secrets);
        }
        return Ok((Some(json.to_string()), "json", false));
    }
    if request && mime.starts_with("application/x-www-form-urlencoded") {
        remember_params(&message.body, secrets);
        return Ok((Some(params(&message.body, secrets, "body")?), "form", false));
    }
    // Unknown text, compressed and binary payloads can contain unrecognizable credentials.
    Ok((None, "text", true))
}

pub(super) fn http(
    mut flow: Flow,
    method: &str,
    url: &str,
    mut input: Message,
    mut output: Message,
) -> Result<Flow> {
    let mut url = web_url(url)?;
    let mut secrets = Variables::new();
    if let Some(query) = url.query() {
        remember_params(query.as_bytes(), &mut secrets);
    }
    let mut headers = clean_headers(std::mem::take(&mut input.headers), &mut secrets, true);
    let response_headers = clean_headers(std::mem::take(&mut output.headers), &mut secrets, false);
    // Collect response secrets first so even values issued by the server are
    // scrubbed from the captured request, not just the other way around.
    let (response_body, _, omitted) = body(&output, &response_headers, &mut secrets, false)?;
    let (request_body, kind, skipped) = body(&input, &headers, &mut secrets, true)?;
    ensure!(secrets.len() <= 128, "敏感值过多，无法安全保留此会话");
    let query = url
        .query()
        .map(|q| params(q.as_bytes(), &secrets, "query"))
        .transpose()?;
    url.set_query(None);
    let path = url.path();
    ensure!(!path_echoes(path, &secrets), "地址路径包含敏感值");
    let mut target = url.to_string();
    if let Some(query) = query {
        target.push('?');
        target.push_str(&query);
    }
    headers.remove("content-encoding");
    headers
        .retain(|key, value| !echoes(key, &secrets) && (secret(key) || !echoes(value, &secrets)));
    let mut request = Request {
        name: format!("{method} {path}").chars().take(100).collect(),
        collection: "流量导入".into(),
        url: target,
        method: method.into(),
        headers,
        body: request_body,
        body_type: kind.into(),
        ..Default::default()
    };
    if let Some(status) = flow.status.filter(|code| (100..=599).contains(code)) {
        request.expect.status = Some(status);
    }
    privacy::normalize(&mut request)?;
    crate::http::validate_template(&request)?;
    let mut response = Outcome {
        headers: response_headers,
        body: response_body.unwrap_or_default(),
        ..Default::default()
    };
    privacy::scrub(&mut response, &secrets);
    if skipped {
        flow.request_omitted = true;
        request.description = "流量记录未保留请求体，发送前请检查并补全。".into();
        flow.note.push_str("请求体未保留，请补全后再发送。");
    }
    if omitted {
        flow.note.push_str("响应体已省略。");
    }
    flow.target = request.url.clone();
    flow.protocol = url.scheme().to_ascii_uppercase();
    flow.request = Some(request);
    flow.response =
        Some(json!({"headers":response.headers,"body":response.body,"omitted":omitted}));
    Ok(flow)
}

fn message(value: &Value, field: &str) -> Message {
    let mut headers = Variables::new();
    for header in value["headers"].as_array().into_iter().flatten().take(128) {
        if let (Some(key), Some(value)) = (header["name"].as_str(), header["value"].as_str()) {
            headers.insert(key.to_ascii_lowercase(), value.to_owned());
        }
    }
    let data = &value[field];
    if let Some(mime) = data["mimeType"].as_str().filter(|m| !m.is_empty()) {
        headers
            .entry("content-type".into())
            .or_insert_with(|| mime.into());
    }
    // HAR stores decoded content independent of the original HTTP Content-Encoding.
    if field == "content" {
        headers.remove("content-encoding");
    }
    let encoded = if field == "postData" && data["params"].is_array() && data["text"].is_null() {
        data["params"]
            .as_array()
            .and_then(|params| form_pairs(params))
    } else {
        None
    };
    let text = data["text"].as_str().or(encoded.as_deref()).unwrap_or("");
    let body = if data["encoding"] == "base64" {
        STANDARD.decode(text).ok()
    } else {
        Some(text.as_bytes().to_vec())
    };
    let incomplete = body.is_none()
        || (field == "postData" && data["params"].is_array() && text.is_empty())
        || data["_omitted"] == true
        || (text.is_empty() && value["bodySize"].as_i64().is_some_and(|n| n > 0));
    Message {
        headers,
        body: body.unwrap_or_default(),
        incomplete,
    }
}

fn form_pairs(pairs: &[Value]) -> Option<String> {
    let mut fields = form_urlencoded::Serializer::new(String::new());
    for field in pairs {
        fields.append_pair(field["name"].as_str()?, field["value"].as_str()?);
    }
    Some(fields.finish())
}

pub(super) fn parse(data: &[u8]) -> Result<Vec<Flow>> {
    let root: Value = serde_json::from_slice(data).context("HAR JSON 无效")?;
    let entries = root["log"]["entries"]
        .as_array()
        .context("HAR 缺少 log.entries")?;
    ensure!(entries.len() <= MAX_ROWS, "每次最多导入 250 个 HAR 条目");
    let mut rows = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let request = &entry["request"];
        let response = &entry["response"];
        let timestamp = entry["startedDateTime"]
            .as_str()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .and_then(|t| u64::try_from(t.unix_timestamp_nanos() / 1_000_000).ok())
            .unwrap_or_else(now);
        let input = message(request, "postData");
        let output = message(response, "content");
        let flow = Flow {
            source: "har",
            timestamp,
            elapsed_ms: entry["time"].as_f64().unwrap_or(0.0).round() as u64,
            bytes: (input.body.len() + output.body.len()) as u64,
            status: response["status"]
                .as_u64()
                .filter(|n| (100..=599).contains(n))
                .map(|n| n as u16),
            ..Flow::default()
        };
        let mut target = request["url"].as_str().unwrap_or("").to_string();
        if !target.contains('?')
            && let Some(items) = request["queryString"].as_array()
            && !items.is_empty()
            && let Some(query) = form_pairs(items)
        {
            target.push('?');
            target.push_str(&query);
        }
        rows.push(
            http(
                flow,
                request["method"].as_str().unwrap_or(""),
                &target,
                input,
                output,
            )
            .with_context(|| {
                format!(
                    "HAR 第 {} 条请求无法转换，请检查 URL、方法和字段",
                    index + 1
                )
            })?,
        );
    }
    Ok(rows)
}

fn pairs(headers: &Value) -> Vec<Value> {
    headers
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| json!({"name":key,"value":value}))
        .collect()
}

pub(super) fn export(ids: Vec<u64>) -> Result<Value> {
    ensure!(
        (1..=50).contains(&ids.len()) && ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
        "请选择 1–50 条不同的 HTTP 会话"
    );
    let log = state()?;
    let mut entries = Vec::new();
    for id in ids {
        let flow = log.get(id)?;
        let request = flow.request.as_ref().context("HAR 导出仅支持 HTTP 请求")?;
        let response = flow.response.as_ref().context("缺少响应")?;
        let started =
            OffsetDateTime::from_unix_timestamp_nanos(i128::from(flow.timestamp) * 1_000_000)?
                .format(&Rfc3339)?;
        let text = response["body"].as_str().unwrap_or("");
        let query: Vec<_> = web_url(&request.url)?
            .query_pairs()
            .map(|(key, value)| json!({"name":key,"value":value}))
            .collect();
        let mut req = json!({"method":request.method,"url":request.url,"httpVersion":"HTTP/1.1","cookies":[],
            "headers":pairs(&serde_json::to_value(&request.headers)?),"queryString":query,"headersSize":-1,
            "bodySize":request.body.as_ref().map_or(0,String::len)});
        if let Some(body) = &request.body {
            req["postData"] = json!({"mimeType":request.headers.get("content-type").map_or("application/json",String::as_str),"text":body});
        } else if flow.request_omitted {
            req["postData"] = json!({"mimeType":"","_omitted":true});
        }
        entries.push(json!({"startedDateTime":started,"time":flow.elapsed_ms,"request":req,
            "response":{"status":flow.status.unwrap_or(0),"statusText":"","httpVersion":"HTTP/1.1","cookies":[],
                "headers":pairs(&response["headers"]),"redirectURL":"","headersSize":-1,"bodySize":text.len(),
                "content":{"size":text.len(),"mimeType":response["headers"]["content-type"].as_str().unwrap_or(""),
                    "text":text,"_omitted":response["omitted"]}},
            "cache":{},"timings":{"send":0,"wait":flow.elapsed_ms,"receive":0}}));
    }
    let har = json!({"log":{"version":"1.2","creator":{"name":"Apitty","version":env!("CARGO_PKG_VERSION")},"entries":entries}});
    ensure!(
        serde_json::to_vec(&har)?.len() <= MAX_INPUT,
        "导出超过 1 MiB，请减少选择数量"
    );
    Ok(json!({"har":har}))
}

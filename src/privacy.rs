use crate::model::{Outcome, Request, Variables};
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use url::form_urlencoded;

const MASK: &str = "[redacted]";
const LIMIT: usize = 256 * 1024;

fn sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace(['-', '_', '.', ' '], "");
    name == "key"
        || [
            "authorization",
            "cookie",
            "password",
            "passwd",
            "token",
            "secret",
            "apikey",
            "privatekey",
            "sessionid",
            "signature",
            "accesskey",
            "credential",
            "authkey",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

pub fn validate_variables(vars: &Variables, persistent: bool) -> Result<()> {
    ensure!(vars.len() <= 100, "变量最多 100 项");
    let mut bytes = 0;
    for (name, value) in vars {
        ensure!(
            !name.is_empty()
                && name.len() <= 100
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "变量名只支持 1–100 个英文字母、数字或下划线"
        );
        ensure!(
            !persistent || !sensitive(name),
            "密钥请通过临时变量传入，不可保存在环境中"
        );
        bytes += value.len();
    }
    ensure!(bytes <= 64 * 1024, "变量值合计不得超过 64 KiB");
    Ok(())
}

fn check_field(key: &str, value: &str) -> Result<()> {
    if !sensitive(key) || value.is_empty() {
        return Ok(());
    }
    let value = value.trim();
    let placeholder = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("Basic "))
        .unwrap_or(value)
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"));
    ensure!(
        placeholder
            .is_some_and(|name| sensitive(name)
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
        "敏感字段须使用临时变量，例如 {{{{token}}}} 或 Bearer {{{{token}}}}"
    );
    Ok(())
}

fn check_query(query: &str) -> Result<()> {
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        check_field(&key, &value)?;
    }
    Ok(())
}

fn check_json(value: &Value) -> Result<()> {
    match value {
        Value::Array(items) => items.iter().try_for_each(check_json),
        Value::Object(map) => {
            for (key, v) in map {
                if sensitive(key) && !v.is_null() {
                    check_field(key, v.as_str().unwrap_or("literal"))?;
                }
                check_json(v)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn placeholder(input: &str) -> Result<(&str, &str)> {
    let (key, tail) = input
        .split_once("}}")
        .ok_or_else(|| anyhow!("变量缺少结束标记"))?;
    ensure!(
        !key.is_empty()
            && key.len() <= 100
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "变量名格式错误"
    );
    Ok((key, tail))
}

fn mime_type(request: &Request) -> String {
    request
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, value)| value.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn is_json(request: &Request) -> bool {
    let mime = mime_type(request);
    request.body_type == "json" || mime == "application/json" || mime.ends_with("+json")
}

/// Check the template before storing or replaying it.
pub fn normalize(request: &mut Request) -> Result<()> {
    request.url = request.url.trim().to_owned();
    request.method = request.method.trim().to_ascii_uppercase();
    ensure!(
        !request.url.is_empty() && request.url.len() <= 8192,
        "请输入有效的 URL（最多 8192 字节）"
    );
    let (path, query) = request.url.split_once('?').unwrap_or((&request.url, ""));
    check_query(query)?;
    if request.name.trim().is_empty() {
        request.name = path.chars().take(100).collect();
    }
    if request.collection.trim().is_empty() {
        request.collection = "默认分组".into();
    }
    ensure!(
        request.name.chars().count() <= 100 && request.collection.chars().count() <= 100,
        "名称和分组均不得超过 100 字符"
    );
    ensure!(
        request.expect.json_equals.len() <= 100,
        "JSON 断言最多 100 项"
    );
    ensure!(
        serde_json::to_vec(request)?.len() <= LIMIT,
        "单个请求不得超过 256 KiB"
    );
    for (k, v) in request.headers.iter().chain(&request.query) {
        check_field(k, v)?;
    }
    for value in std::iter::once(&request.url)
        .chain(request.query.values())
        .chain(request.headers.values())
        .chain(request.body.iter())
    {
        let mut rest = value.as_str();
        while let Some((_, after)) = rest.split_once("{{") {
            rest = placeholder(after)?.1;
        }
    }
    for (pointer, expected) in &request.expect.json_equals {
        ensure!(!pointer.split('/').any(sensitive), "请勿在断言中填写密钥");
        check_json(expected)?;
    }
    if let Some(body) = &request.body {
        if request.body_type == "form" || mime_type(request) == "application/x-www-form-urlencoded"
        {
            check_query(body)?;
        }
        if let Ok(json) = serde_json::from_str::<Value>(body) {
            check_json(&json)?;
        } else if is_json(request) {
            anyhow::bail!("JSON 请求体无效，变量应放在双引号内");
        }
    }
    Ok(())
}

/// Single pass: an inserted value cannot expand another variable. Bound cumulative expansion.
pub fn render(template: &Request, vars: &Variables) -> Result<Request> {
    let mut budget = LIMIT;
    let mut expand = |text: &mut String, json: bool| -> Result<()> {
        let mut rest = text.as_str();
        let mut result = String::new();
        while let Some((before, after)) = rest.split_once("{{") {
            let (key, tail) = placeholder(after)?;
            let value = vars.get(key).ok_or_else(|| anyhow!("缺少变量：{key}"))?;
            result.push_str(before);
            budget = budget
                .checked_sub(value.len())
                .ok_or_else(|| anyhow!("变量展开过大"))?;
            if json {
                let quoted = serde_json::to_string(value)?;
                result.push_str(&quoted[1..quoted.len() - 1]);
            } else {
                result.push_str(value);
            }
            rest = tail;
        }
        result.push_str(rest);
        *text = result;
        Ok(())
    };
    let mut request = template.clone();
    expand(&mut request.url, false)?;
    for value in request
        .query
        .values_mut()
        .chain(request.headers.values_mut())
    {
        expand(value, false)?;
    }
    if let Some(body) = &mut request.body {
        expand(body, is_json(template))?;
    }
    ensure!(
        serde_json::to_vec(&request)?.len() <= LIMIT,
        "展开后的请求不得超过 256 KiB"
    );
    Ok(request)
}

/// Reconstruct from the template rather than searching for encoded secrets on the wire.
pub fn snapshot(template: &Request, vars: &Variables) -> Request {
    let masked = vars
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                if sensitive(key) {
                    MASK.into()
                } else {
                    value.clone()
                },
            )
        })
        .collect();
    // Repeated short secrets can exceed the expansion limit when masked.
    render(template, &masked).unwrap_or_else(|_| template.clone())
}

fn scrub_json(value: &mut Value, secrets: &[&str]) -> bool {
    let mut changed = false;
    match value {
        Value::Object(map) => {
            if map
                .keys()
                .any(|key| secrets.iter().any(|s| key.contains(s)))
            {
                *value = Value::from(MASK);
                return true;
            }
            for (key, item) in map {
                if sensitive(key) {
                    *item = Value::from(MASK);
                    changed = true;
                } else {
                    changed |= scrub_json(item, secrets);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                changed |= scrub_json(item, secrets);
            }
        }
        Value::String(text) if secrets.iter().any(|s| text.contains(s)) => {
            *text = MASK.into();
            changed = true;
        }
        _ => {}
    }
    changed
}

pub fn scrub(outcome: &mut Outcome, vars: &Variables) {
    let secrets: Vec<_> = vars
        .iter()
        .filter(|(key, value)| sensitive(key) && !value.is_empty())
        .map(|(_, value)| value.as_str())
        .collect();
    let json_type = outcome
        .headers
        .get("content-type")
        .is_some_and(|value| value.to_ascii_lowercase().contains("json"));
    for (key, value) in &mut outcome.headers {
        let redirect = matches!(key.as_str(), "location" | "content-location" | "link")
            && value.contains(['?', '#', '@']);
        if sensitive(key) || redirect || secrets.iter().any(|s| value.contains(s)) {
            *value = MASK.into();
        }
    }
    if outcome.body.is_empty() {
        return;
    }
    if json_type || outcome.body.trim_start().starts_with(['{', '[']) {
        match serde_json::from_str::<Value>(&outcome.body) {
            Ok(mut json) => {
                if scrub_json(&mut json, &secrets) {
                    outcome.body = json.to_string();
                }
            }
            Err(_) => outcome.body = MASK.into(),
        }
    }
    if secrets.iter().any(|s| outcome.body.contains(s)) {
        outcome.body = MASK.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_form_and_assertion_cannot_store_literal_secrets() {
        let mut r = Request {
            url: "https://example.org".into(),
            headers: Variables::from([(
                "Content-Type".into(),
                "application/x-www-form-urlencoded; charset=utf-8".into(),
            )]),
            body: Some("password=example".into()),
            ..Default::default()
        };
        assert!(normalize(&mut r).is_err());
        r.body = None;
        r.expect
            .json_equals
            .insert("/data/access_token".into(), Value::from("example"));
        assert!(normalize(&mut r).is_err());
    }

    #[test]
    fn incomplete_json_and_redirect_queries_do_not_expose_server_secrets() {
        let mut outcome = Outcome {
            body: r#"{"token":"issued","nested":["#.into(),
            headers: Variables::from([(
                "location".into(),
                "https://example.org?code=issued".into(),
            )]),
            truncated: true,
            ..Default::default()
        };
        scrub(&mut outcome, &Variables::new());
        assert_eq!(outcome.body, MASK);
        assert_eq!(outcome.headers["location"], MASK);
    }

    #[test]
    fn blocks_common_literals_before_persistence() {
        let mut r = Request {
            url: "https://example.org/?api%5Fkey=example".into(),
            ..Default::default()
        };
        assert!(normalize(&mut r).is_err());
        r.url = "https://example.org/".into();
        r.body = Some(r#"{"data":[{"password":"example"}]}"#.into());
        assert!(normalize(&mut r).is_err());
        r.body = None;
        r.headers
            .insert("Authorization".into(), "Bearer {{token}}suffix".into());
        assert!(normalize(&mut r).is_err());
        r.headers
            .insert("Authorization".into(), "Bearer {{token}}".into());
        normalize(&mut r).unwrap();
        assert!(render(&r, &Variables::new()).is_err());
    }

    #[test]
    fn escapes_json_and_expands_only_once() {
        let r = Request {
            body_type: "json".into(),
            body: Some(r#"{"x":"{{name}}"}"#.into()),
            ..Default::default()
        };
        let vars = Variables::from([("name".into(), "\"{{other}}\n".into())]);
        let rendered = render(&r, &vars).unwrap().body.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&rendered).unwrap()["x"],
            vars["name"]
        );
    }

    #[test]
    fn masks_cookies_sensitive_json_and_echoed_secrets() {
        let mut outcome = Outcome {
            headers: Variables::from([("set-cookie".into(), "example".into())]),
            body: r#"{"data":[{"access_token":"example","echo":"Bearer sample","ok":true}]}"#
                .into(),
            ..Default::default()
        };
        scrub(
            &mut outcome,
            &Variables::from([("token".into(), "sample".into())]),
        );
        assert_eq!(outcome.headers["set-cookie"], MASK);
        assert_eq!(
            outcome.body,
            r#"{"data":[{"access_token":"[redacted]","echo":"[redacted]","ok":true}]}"#
        );
    }
}

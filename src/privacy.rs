use crate::model::{Outcome, Request, Variables};
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use url::form_urlencoded;

const MASK: &str = "[redacted]";
const LIMIT: usize = 256 * 1024;

pub(crate) fn sensitive(name: &str) -> bool {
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

pub(crate) fn is_xml(request: &Request) -> bool {
    let mime = mime_type(request);
    request.body_type == "xml"
        || matches!(mime.as_str(), "application/xml" | "text/xml")
        || mime.ends_with("+xml")
}

/// Validate structure without loading external documents or expanding a DTD.
/// The template may contain secret placeholders; only the rendered request has values.
pub(crate) fn check_xml(body: &str, template: bool) -> Result<()> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(body);
    reader.config_mut().expand_empty_elements = true;
    reader.config_mut().check_comments = true;
    let mut depth = 0usize;
    let mut root = false;
    let mut secret = false;
    loop {
        let event = reader
            .read_event()
            .map_err(|_| anyhow!("XML 请求体格式无效"))?;
        match event {
            Event::Start(tag) => {
                ensure!(!secret, "XML 敏感字段必须使用临时变量");
                ensure!(!root || depth > 0, "XML 只能有一个根节点");
                root = true;
                depth += 1;
                ensure!(depth <= 128, "XML 嵌套不得超过 128 层");
                for attr in tag.attributes() {
                    let attr = attr.map_err(|_| anyhow!("XML 属性格式无效"))?;
                    let value = attr
                        .unescape_value()
                        .map_err(|_| anyhow!("XML 属性值无效"))?;
                    if template {
                        check_field(
                            &String::from_utf8_lossy(attr.key.local_name().as_ref()),
                            &value,
                        )?;
                    }
                }
                secret = template && sensitive(&String::from_utf8_lossy(tag.local_name().as_ref()));
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| anyhow!("XML 结束标签无效"))?;
                secret = false;
            }
            Event::Text(text) => {
                let value = text.decode().map_err(|_| anyhow!("XML 文本无效"))?;
                ensure!(depth > 0 || value.trim().is_empty(), "XML 存在根节点外文本");
                if secret {
                    check_field("secret", &value)?;
                }
            }
            Event::DocType(_) => anyhow::bail!("XML 请求体不支持 DTD"),
            Event::GeneralRef(reference) => {
                ensure!(depth > 0 && !secret, "XML 字段内容无效");
                ensure!(
                    reference.resolve_char_ref().is_ok_and(|c| c.is_some())
                        || quick_xml::escape::resolve_xml_entity(
                            &reference.decode().map_err(|_| anyhow!("XML 实体无效"))?
                        )
                        .is_some(),
                    "XML 实体无效"
                );
            }
            Event::CData(_) => {
                ensure!(depth > 0 && !secret, "XML 字段内容无效");
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(root && depth == 0, "XML 请求体为空或未闭合");
    Ok(())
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
        request.description.len() <= 16 * 1024,
        "接口说明最多 16 KiB"
    );
    ensure!(
        request.parameter_docs.len() <= 256
            && request
                .parameter_docs
                .iter()
                .all(|(key, value)| !key.trim().is_empty()
                    && key.len() <= 256
                    && value.len() <= 4096),
        "参数说明最多 256 项，名称限 1–256 字节，说明限 4 KiB"
    );
    ensure!(
        request.response_example.len() <= 64 * 1024,
        "响应示例最多 64 KiB"
    );
    if let Ok(json) = serde_json::from_str::<Value>(&request.response_example) {
        check_json(&json)?;
    } else if request
        .response_example
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
        && request.response_example.contains('>')
    {
        check_xml(&request.response_example, true)
            .map_err(|_| anyhow!("XML 响应示例格式无效或含敏感字段"))?;
    }
    ensure!(
        serde_json::to_vec(request)?.len() <= LIMIT,
        "单个请求不得超过 256 KiB"
    );
    for (k, v) in request
        .headers
        .iter()
        .chain(&request.query)
        .chain(&request.fields)
    {
        check_field(k, v)?;
    }
    for value in std::iter::once(&request.url)
        .chain(request.query.values())
        .chain(request.headers.values())
        .chain(request.fields.values())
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
        if is_xml(request) {
            check_xml(body, true)?;
        }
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
    let json = is_json(template);
    let xml = is_xml(template);
    let mut expand = |text: &mut String, body: bool| -> Result<()> {
        let mut rest = text.as_str();
        let mut result = String::new();
        while let Some((before, after)) = rest.split_once("{{") {
            let (key, tail) = placeholder(after)?;
            let value = vars.get(key).ok_or_else(|| anyhow!("缺少变量：{key}"))?;
            result.push_str(before);
            budget = budget
                .checked_sub(value.len())
                .ok_or_else(|| anyhow!("变量展开过大"))?;
            if body && xml {
                result.push_str(&quick_xml::escape::escape(value.as_str()));
            } else if body && json {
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
    // A base URL contains an origin and an optional path prefix, never a
    // query, credentials or a fragment. Join at the placeholder boundary only.
    if let Some(tail) = template.url.strip_prefix("{{base_url}}")
        && (tail.is_empty() || tail.starts_with(['/', '?']))
    {
        let base = vars
            .get("base_url")
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| anyhow!("缺少变量：base_url，请在当前环境设置前置 URL"))?;
        let invalid = "前置 URL 需要 HTTP(S) 地址，可含路径前缀，不能含凭据、查询或片段";
        let url = url::Url::parse(base).map_err(|_| anyhow!(invalid))?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && base.trim() == base
                && !base.contains(['\\', '{', '}'])
                && !base.contains(char::is_control)
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            invalid
        );
        let mut suffix = tail.to_owned();
        expand(&mut suffix, false)?;
        let prefix = if tail.starts_with('/') {
            base.trim_end_matches('/')
        } else {
            base.as_str()
        };
        request.url = format!("{prefix}{suffix}");
    } else {
        expand(&mut request.url, false)?;
    }
    for value in request
        .query
        .values_mut()
        .chain(request.headers.values_mut())
        .chain(request.fields.values_mut())
    {
        expand(value, false)?;
    }
    if let Some(body) = &mut request.body {
        expand(body, true)?;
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
    let mut sent = render(template, &masked).unwrap_or_else(|_| template.clone());
    let defaults: Vec<_> = crate::http::default_headers(&sent)
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    sent.headers.extend(defaults);
    sent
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
    let mut secrets: Vec<_> = vars
        .iter()
        .filter(|(key, value)| sensitive(key) && !value.is_empty())
        .map(|(_, value)| value.as_str())
        .collect();
    let escaped: Vec<_> = secrets
        .iter()
        .filter_map(|&s| match quick_xml::escape::escape(s) {
            std::borrow::Cow::Owned(value) => Some(value),
            _ => None,
        })
        .collect();
    secrets.extend(escaped.iter().map(String::as_str));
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
    if outcome
        .headers
        .get("content-type")
        .is_some_and(|value| value.to_ascii_lowercase().contains("xml"))
        && check_xml(&outcome.body, true).is_err()
    {
        outcome.body = MASK.into();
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
    fn environment_prefix_is_joined_once_and_never_rewrites_an_absolute_url() {
        let mut req = Request {
            url: "{{base_url}}/v1/{{id}}?next=https://example.org/x".into(),
            ..Default::default()
        };
        let mut vars = Variables::from([
            (
                "base_url".into(),
                "https://example.org:8443/service/".into(),
            ),
            ("id".into(), "42".into()),
        ]);
        assert_eq!(
            render(&req, &vars).unwrap().url,
            "https://example.org:8443/service/v1/42?next=https://example.org/x"
        );
        for value in [
            "",
            "ftp://example.org",
            "https://example.org/?a=1",
            "https://user@example.org",
            "https://example.org/#x",
        ] {
            vars.insert("base_url".into(), value.into());
            assert!(render(&req, &vars).is_err());
        }
        req.url = "https://example.org/a//b".into();
        assert_eq!(render(&req, &vars).unwrap().url, req.url);
    }

    #[test]
    fn multipart_uses_temporary_values_but_docs_and_filenames_are_not_templates() {
        let mut template: Request = serde_json::from_value(serde_json::json!({
            "url":"http://localhost", "body_type":"multipart",
            "fields":{"token":"{{token}}","title":"{{name}}"},
            "files":[{"id":"b".repeat(32),"filename":"{{name}}.zip"}],
            "description":"{{unused}}", "parameter_docs":{"a":"{{unused}}"},
            "response_example":"{{unused}}"
        }))
        .unwrap();
        normalize(&mut template).unwrap();
        let vars = Variables::from([
            ("name".into(), "中文".into()),
            ("token".into(), "example".into()),
        ]);
        let rendered = render(&template, &vars).unwrap();
        assert_eq!(rendered.fields["title"], "中文");
        assert_eq!(rendered.files[0].filename, "{{name}}.zip");
        assert_eq!(rendered.response_example, "{{unused}}");
        assert_eq!(snapshot(&template, &vars).fields["token"], MASK);
        template.fields.insert("token".into(), "example".into());
        assert!(normalize(&mut template).is_err());
        template.fields.clear();
        template.response_example = "a".repeat(64 * 1024 + 1);
        assert!(normalize(&mut template).is_err());
    }

    #[test]
    fn xml_escapes_variables_and_blocks_literal_secrets_and_malformed_documents() {
        let mut request = Request {
            url: "http://localhost".into(),
            body_type: "xml".into(),
            body: Some("<item name=\"{{name}}\"><token>{{token}}</token></item>".into()),
            ..Default::default()
        };
        normalize(&mut request).unwrap();
        let vars = Variables::from([
            ("name".into(), "<\"".into()),
            ("token".into(), "a&b".into()),
        ]);
        let body = render(&request, &vars).unwrap().body.unwrap();
        assert_eq!(
            body,
            "<item name=\"&lt;&quot;\"><token>a&amp;b</token></item>"
        );
        let mut response = Outcome {
            body,
            ..Default::default()
        };
        scrub(&mut response, &vars);
        assert_eq!(response.body, MASK);
        for xml in [
            "<a>",
            "<a/><b/>",
            "<a>&unknown;</a>",
            "<a>&#x110000;</a>",
            "<a password='literal'/>",
            "<token>literal</token>",
            "<!DOCTYPE item><item/>",
        ] {
            request.body = Some(xml.into());
            assert!(normalize(&mut request).is_err());
        }
    }

    #[test]
    fn explicit_xml_header_protects_text_templates_and_escapes_variables() {
        let mut request = Request {
            url: "http://localhost".into(),
            headers: Variables::from([(
                "Content-Type".into(),
                "Application/SOAP+XML; charset=utf-8".into(),
            )]),
            body: Some("<token>literal</token>".into()),
            ..Default::default()
        };
        assert!(normalize(&mut request).is_err());
        request.body = Some("<token>{{token}}</token>".into());
        normalize(&mut request).unwrap();
        let vars = Variables::from([("token".into(), "<&".into())]);
        assert_eq!(
            render(&request, &vars).unwrap().body.as_deref(),
            Some("<token>&lt;&amp;</token>")
        );
    }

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

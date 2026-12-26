use super::clean::Filter;
use crate::model::Request;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use url::form_urlencoded;

fn parameter(
    r: &Request,
    filter: &mut Filter,
    location: &str,
    key: &str,
    value: &str,
) -> Option<Value> {
    if filter.hidden(key) {
        return None;
    }
    let mut item = json!({"key":key,"value":filter.payload(value)});
    if let Some(description) = r.parameter_docs.get(&format!("{location}.{key}")) {
        item["description"] = Value::String(filter.label(description));
    }
    Some(item)
}

fn url(r: &Request, filter: &mut Filter) -> Result<Value> {
    let (base, inline) = r.url.split_once('?').unwrap_or((&r.url, ""));
    let (protocol, rest) = base
        .split_once("://")
        .filter(|(s, _)| !s.contains('/'))
        .unwrap_or(("", base));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    ensure!(
        !authority.contains('@') && filter.safe_path(base),
        "地址疑似包含凭据或本地路径，请替换为环境前置变量后再导出"
    );
    let mut result = json!({});
    if !protocol.is_empty() {
        result["protocol"] = json!(protocol);
    }
    let host = if let Some((host, port)) = authority
        .rsplit_once(':')
        .filter(|(_, port)| !port.contains(']'))
    {
        result["port"] = json!(port);
        host
    } else {
        authority
    };
    result["host"] = json!(host.split('.').collect::<Vec<_>>());
    let segments: Vec<_> = if rest.contains('/') {
        path.split('/').collect()
    } else {
        vec![]
    };
    let mut variables = vec![];
    let mut names = BTreeSet::new();
    for segment in &segments {
        for part in segment.split("{{").skip(1) {
            if let Some((key, _)) = part.split_once("}}")
                && names.insert(key)
                && let Some(v) = parameter(r, filter, "path", key, "")
            {
                variables.push(v);
            }
        }
    }
    result["path"] = json!(segments);
    if !variables.is_empty() {
        result["variable"] = Value::Array(variables);
    }
    let mut query = vec![];
    let mut encoder = form_urlencoded::Serializer::new(String::new());
    let mut found = BTreeSet::new();
    for (key, value) in form_urlencoded::parse(inline.as_bytes()).chain(
        r.query
            .iter()
            .map(|(k, v)| (k.as_str().into(), v.as_str().into())),
    ) {
        if let Some(pair) = parameter(r, filter, "query", &key, &value) {
            if !found.insert(key.clone()) {
                filter
                    .warnings
                    .insert("同名查询参数按原顺序导出，重新导入 Apitty 时只保留最后一项。");
            }
            encoder.append_pair(&key, pair["value"].as_str().unwrap_or_default());
            query.push(pair);
        }
    }
    let mut raw = base.to_owned();
    if !query.is_empty() {
        raw.push('?');
        raw.push_str(
            &encoder
                .finish()
                .replace("%7B%7B", "{{")
                .replace("%7D%7D", "}}"),
        );
        result["query"] = Value::Array(query);
    }
    result["raw"] = Value::String(raw);
    Ok(result)
}

fn body(r: &Request, filter: &mut Filter) -> Option<Value> {
    if !r.files.is_empty() || !r.missing_files.is_empty() || r.body_type == "binary" {
        filter.warnings.insert(
            "附件只保留空文件字段。文件名、内容、路径和工作区编号均不导出，导入后须重新选取。",
        );
    }
    match r.body_type.as_str() {
        "none" => None,
        "binary" => Some(json!({"mode":"file","file":{}})),
        "multipart" => {
            let mut fields: Vec<_> = r
                .fields
                .iter()
                .filter_map(|(k, v)| parameter(r, filter, "field", k, v))
                .map(|mut v| {
                    v["type"] = json!("text");
                    v
                })
                .collect();
            for key in r.files.iter().map(|f| &f.field).chain(&r.missing_files) {
                if let Some(mut field) = parameter(r, filter, "field", key, "") {
                    field["type"] = json!("file");
                    field.as_object_mut()?.remove("value");
                    fields.push(field);
                }
            }
            Some(json!({"mode":"formdata","formdata":fields}))
        }
        "form" => {
            let raw = r.body.as_deref().unwrap_or_default();
            let fields: Vec<_> = form_urlencoded::parse(raw.as_bytes())
                .filter_map(|(k, v)| parameter(r, filter, "field", &k, &v))
                .collect();
            Some(json!({"mode":"urlencoded","urlencoded":fields}))
        }
        language => r.body.as_deref().map(|body| {
            let raw = filter.payload(body);
            json!({"mode":"raw","raw":raw,"options":{"raw":{"language":language}}})
        }),
    }
}

pub(super) fn item(r: &Request, filter: &mut Filter) -> Result<Value> {
    let url = url(r, filter)?;
    let headers: Vec<_> = r
        .headers
        .iter()
        .filter_map(|(k, v)| parameter(r, filter, "header", k, v))
        .collect();
    let mut request = json!({"method":r.method,"url":url,"header":headers,"description":filter.label(&r.description)});
    if let Some(value) = body(r, filter) {
        request["body"] = value;
    }
    if r.parameter_docs.keys().any(|k| {
        !["query.", "field.", "path.", "header."]
            .iter()
            .any(|prefix| k.starts_with(prefix))
    }) {
        filter
            .warnings
            .insert("正文内部字段及其他未关联的参数说明无法映射到 Postman 参数表。");
    }
    let mut item = json!({"name":filter.label(&r.name),"request":request});
    if !r.response_example.is_empty() {
        let mut response = json!({"name":"响应示例","body":filter.payload(&r.response_example)});
        if let Some(status) = r.expect.status {
            response["code"] = json!(status);
        }
        item["response"] = json!([response]);
    }
    Ok(item)
}

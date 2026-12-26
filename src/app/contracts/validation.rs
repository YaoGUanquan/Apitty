//! Validate the response selected by status and media type. Fail closed for
//! unsupported constraints: a partial validation must not look like a pass.
use crate::{model::Outcome, privacy};
use serde_json::{Value, json};

const LIMIT: usize = 48;
const NODES: usize = 12_000;

pub(super) fn pointer(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::String(_) => "string",
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::Number(v) if v.is_i64() || v.is_u64() => "integer",
        Value::Number(_) => "number",
    }
}

fn check(rule: &str, path: &str, expected: &str, actual: &str, passed: bool) -> Value {
    let hide = path.split('/').any(privacy::sensitive);
    json!({"rule":rule,"label":format!("响应契约 · {rule} {}",if path.is_empty(){"/"}else{path}),"path":path,
        "passed":passed,"expected":if hide {"[redacted]"}else{expected},"actual":if hide {"[redacted]"}else{actual}})
}

#[derive(Default)]
struct Validation {
    checks: Vec<Value>,
    nodes: usize,
    overflow: bool,
}
impl Validation {
    fn fail(&mut self, rule: &str, path: &str, expected: &str, actual: &str) {
        if self.checks.len() >= LIMIT {
            self.overflow = true;
            return;
        }
        self.checks.push(check(rule, path, expected, actual, false));
    }
    fn inspect(&mut self, schema: &Value, value: &Value, path: &str, depth: usize) {
        self.nodes += 1;
        if self.nodes > NODES || depth > 48 || path.len() > 1024 || self.checks.len() >= LIMIT {
            self.overflow = true;
            return;
        }
        if let Some(allow) = schema.as_bool() {
            if !allow {
                self.fail("false", path, "应无此值", "存在")
            }
            return;
        }
        let Some(object) = schema.as_object() else {
            self.fail("invalid_schema", path, "对象或布尔规则", "规则缺失或错误");
            return;
        };
        if object.is_empty() {
            self.fail("missing_schema", path, "明确的约束", "空规则");
            return;
        }
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "type"
                    | "enum"
                    | "properties"
                    | "required"
                    | "items"
                    | "nullable"
                    | "additionalProperties"
                    | "minimum"
                    | "maximum"
                    | "maxLength"
                    | "minLength"
                    | "minItems"
                    | "maxItems"
                    | "const"
                    | "title"
                    | "description"
                    | "example"
                    | "examples"
                    | "default"
                    | "deprecated"
                    | "readOnly"
                    | "writeOnly"
                    | "xml"
                    | "externalDocs"
                    | "$comment"
                    | "$schema"
            ) && !key.starts_with("x-")
            {
                self.fail("unsupported", path, key, "不支持此规则，需人工核验");
            }
        }
        if value == "[redacted]" {
            self.fail("redacted", path, "可核验的值", "已脱敏，无法校验");
            return;
        }
        let inferred = if schema.get("properties").is_some() || schema.get("required").is_some() {
            "object"
        } else if schema.get("items").is_some() {
            "array"
        } else {
            ""
        };
        let types: Vec<&str> = match schema.get("type") {
            Some(Value::Array(a)) => a.iter().map(|v| v.as_str().unwrap_or("?")).collect(),
            Some(t) => vec![t.as_str().unwrap_or("?")],
            None if !inferred.is_empty() => vec![inferred],
            _ => vec![],
        };
        if types.iter().any(|s| {
            !matches!(
                *s,
                "object" | "array" | "integer" | "number" | "boolean" | "string" | "null"
            )
        }) || (types.is_empty()
            && ![
                "enum",
                "const",
                "minimum",
                "maximum",
                "maxLength",
                "minLength",
                "minItems",
                "maxItems",
                "additionalProperties",
            ]
            .iter()
            .any(|s| schema.get(*s).is_some()))
        {
            self.fail("unknown_type", path, "明确的字段约束", "未知或未声明类型");
            return;
        }
        if value.is_null() && schema["nullable"] == true {
            return;
        }
        let actual = kind(value);
        if !types.is_empty()
            && !types.contains(&actual)
            && !(actual == "integer" && types.contains(&"number"))
        {
            self.fail("type", path, &types.join(" | "), actual);
            return;
        }
        if let Some(items) = schema.get("enum")
            && !items.as_array().is_some_and(|a| a.contains(value))
        {
            self.fail("enum", path, "契约内枚举值", "枚举范围外");
        }
        if let Some(expected) = schema.get("const")
            && value != expected
        {
            self.fail("const", path, "约定的常量", "数值或内容不符");
        }
        let bound = match value {
            Value::Number(n) => n.as_f64().map(|v| (v, "minimum", "maximum")),
            Value::String(s) => Some((s.chars().count() as f64, "minLength", "maxLength")),
            Value::Array(a) => Some((a.len() as f64, "minItems", "maxItems")),
            _ => None,
        };
        if let Some((n, min, max)) = bound {
            for key in [min, max] {
                if let Some(v) = schema.get(key)
                    && !v
                        .as_f64()
                        .is_some_and(|b| if key == min { n >= b } else { n <= b })
                {
                    self.fail(
                        key,
                        path,
                        &v.as_f64()
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "约束无效".to_owned()),
                        &n.to_string(),
                    );
                }
            }
        }
        if let Some(data) = value.as_object() {
            if let Some(v) = schema.get("required") {
                if let Some(required) = v.as_array() {
                    for name in required {
                        if self.overflow {
                            return;
                        }
                        if let Some(key) = name.as_str() {
                            if !data.contains_key(key)
                                && schema["properties"][key]["writeOnly"] != true
                            {
                                self.fail(
                                    "required",
                                    &format!("{path}/{}", pointer(key)),
                                    "必填字段",
                                    "缺失",
                                );
                            }
                        } else {
                            self.fail("invalid_required", path, "必填字段名", "规则无效");
                        }
                    }
                } else {
                    self.fail("invalid_required", path, "必填字段列表", "规则无效");
                }
            }
            if schema.get("properties").is_some_and(|v| !v.is_object()) {
                self.fail("invalid_properties", path, "字段定义对象", "规则无效");
            }
            for (k, item) in data {
                if self.overflow {
                    return;
                }
                if let Some(child) = schema["properties"].get(k) {
                    self.inspect(child, item, &format!("{path}/{}", pointer(k)), depth + 1);
                } else if let Some(extra) = schema.get("additionalProperties") {
                    self.inspect(extra, item, &format!("{path}/*"), depth + 1);
                }
            }
        }
        if let Some(items) = value.as_array()
            && let Some(child) = schema.get("items")
        {
            for (index, item) in items.iter().enumerate() {
                if self.overflow {
                    return;
                }
                self.inspect(child, item, &format!("{path}/{index}"), depth + 1);
            }
        }
    }
}

pub(super) fn evaluate(responses: &Value, out: &Outcome) -> Vec<Value> {
    let problem =
        |rule: &str, expected: &str, actual: &str| vec![check(rule, "", expected, actual, false)];
    let Some(status) = out.status else {
        return problem("transport", "HTTP 响应", "没有收到响应");
    };
    if out.truncated {
        return problem("truncated", "完整响应", "正文截断");
    }
    if out.error.is_some() {
        return problem("transport", "完整响应", "请求异常");
    }
    let Some(response) = responses
        .get(status.to_string())
        .or_else(|| responses.get(format!("{}XX", status / 100)))
        .or_else(|| responses.get("default"))
    else {
        return problem("missing_status", "已定义状态码的契约", &status.to_string());
    };
    let Some(content) = response
        .get("content")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
    else {
        if matches!(status, 204 | 205 | 304)
            && out.body.is_empty()
            && response.is_object()
            && response.get("$ref").is_none()
        {
            return vec![check("no_content", "", "无正文", "无正文", true)];
        }
        return problem("missing_schema", "已定义响应结构", "缺失响应内容契约");
    };
    let mime = out
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, v)| v.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let wildcard = format!("{}/*", mime.split('/').next().unwrap_or_default());
    let selected = [mime.as_str(), &wildcard, "*/*"].iter().find_map(|wanted| {
        content
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(wanted))
            .map(|(_, v)| v)
    });
    let Some(media) = selected.filter(|_| !mime.is_empty()) else {
        return problem(
            "media_type",
            "匹配的 Content-Type",
            "缺失或未定义的媒体类型",
        );
    };
    let Some(schema) = media.get("schema") else {
        return problem("missing_schema", "响应结构", "未定义 schema");
    };
    let value = if mime == "application/json" || mime.ends_with("+json") {
        match serde_json::from_str::<Value>(&out.body) {
            Ok(v) => v,
            Err(_) => return problem("parse", "可解析的 JSON", "正文无效或已遮盖"),
        }
    } else if mime.starts_with("text/") {
        Value::String(out.body.clone())
    } else {
        return problem("unsupported_media", "JSON 或文本", "暂不支持此媒体类型");
    };
    let mut validation = Validation::default();
    validation.inspect(schema, &value, "", 0);
    if validation.overflow {
        validation.checks.push(check(
            "limit",
            "",
            "完整校验",
            "超出校验预算，结果不完整",
            false,
        ));
    }
    if validation.checks.is_empty() {
        validation
            .checks
            .push(check("schema", "", "响应结构匹配", "符合契约", true));
    }
    validation.checks
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(body: &str) -> Outcome {
        Outcome {
            status: Some(200),
            body: body.into(),
            headers: [(
                "content-type".into(),
                "application/fixture+json; charset=utf-8".into(),
            )]
            .into(),
            ..Default::default()
        }
    }
    fn contract(schema: Value) -> Value {
        json!({"2XX":{"content":{"application/fixture+json":{"schema":schema}}}})
    }
    #[test]
    fn array_path_nullable_enum_and_required_fields() {
        let schema = contract(
            json!({"type":"array","items":{"type":"object","required":["a/b","state"],"properties":{
                "a/b":{"type":"integer","nullable":true},"state":{"type":"string","enum":["open","closed"]}
            }}}),
        );
        let pass = response(r#"[{"a/b":null,"state":"closed"},{"a/b":123,"state":"open"}]"#);
        assert!(
            evaluate(&schema, &pass)
                .iter()
                .all(|item| item["passed"] == true)
        );
        let bad = response(r#"[{"a/b":true},{"state":"do-not-record"}]"#);
        let checks = evaluate(&schema, &bad);
        assert_eq!(checks.len(), 4);
        assert!(
            checks
                .iter()
                .any(|c| c["path"] == "/0/a~1b" && c["rule"] == "type")
        );
        assert!(
            checks
                .iter()
                .any(|c| c["path"] == "/1/state" && c["rule"] == "enum")
        );
        assert!(!json!(checks).to_string().contains("do-not-record"));
    }
    #[test]
    fn incomplete_and_unsupported_evidence_never_passes() {
        let schema = contract(json!({"type":"object"}));
        let mut out = response("{}");
        out.truncated = true;
        assert_eq!(evaluate(&schema, &out)[0]["rule"], "truncated");
        out.truncated = false;
        out.body = "{".into();
        assert_eq!(evaluate(&schema, &out)[0]["rule"], "parse");
        out.body = "{}".into();
        assert_eq!(
            evaluate(&contract(json!({"type":"object","oneOf":[{}]})), &out)[0]["rule"],
            "unsupported"
        );
        assert_eq!(
            evaluate(&json!({"200":{"description":"only an example"}}), &out)[0]["rule"],
            "missing_schema"
        );
        assert_eq!(evaluate(&json!({}), &out)[0]["rule"], "missing_status");
        out.headers.clear();
        assert_eq!(evaluate(&schema, &out)[0]["rule"], "media_type");
    }
}

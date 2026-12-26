//! Produce inert Markdown and a standalone OpenAPI snapshot; never export
//! executable data, request credentials, request URLs or attachment paths.
use super::*;
use std::fmt::Write;

fn literal(s: &str) -> String {
    if source::unsafe_text(s) {
        return "[redacted]".into();
    }
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '&' => out.push_str("&amp;"),
            '>' => out.push_str("&gt;"),
            '\r' | '\n' => out.push(' '),
            '\\' | '`' | '[' | ']' | '*' | '_' | '#' | '!' | '|' | '~' | '-' | '+' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}
fn note(s: &str) -> String {
    if s.trim().is_empty() {
        "待补充".into()
    } else {
        literal(s)
    }
}
fn example(out: &mut String, v: &Value) -> Result<()> {
    let raw = serde_json::to_string_pretty(v)?.replace('`', "\\u0060");
    writeln!(out, "\n```json\n{raw}\n```\n")?;
    Ok(())
}
fn table(out: &mut String) -> Result<()> {
    writeln!(
        out,
        "\n| 位置与字段 | 类型 | 必填 | 约束 | 说明 |\n|---|---|---|---|---|"
    )?;
    Ok(())
}
fn field(
    out: &mut String,
    key: &str,
    schema: &Value,
    required: &str,
    description: &str,
) -> Result<()> {
    let mut constraints = vec![];
    for k in [
        "minimum",
        "maximum",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
        "enum",
        "nullable",
        "pattern",
        "format",
        "const",
    ] {
        if let Some(val) = schema.get(k) {
            constraints.push(format!("{k}: {}", literal(&short(&val.to_string()))));
        }
    }
    let typ = schema.get("type").map_or_else(
        || "待补充".into(),
        |s| {
            if s.is_string() {
                literal(text(s))
            } else {
                literal(&s.to_string())
            }
        },
    );
    writeln!(
        out,
        "| {} | {typ} | {required} | {} | {} |",
        literal(key),
        constraints.join("；"),
        note(description)
    )?;
    if let Some(fields) = schema["properties"].as_object() {
        for (name, sub) in fields {
            let flag = if array(&schema["required"]).iter().any(|v| v == name) {
                "是"
            } else {
                "否"
            };
            field(
                out,
                &format!("{key}/{}", validation::pointer(name)),
                sub,
                flag,
                text(&sub["description"]),
            )?;
        }
    }
    if let Some(items) = schema.get("items") {
        field(
            out,
            &format!("{key}[]"),
            items,
            "—",
            text(&items["description"]),
        )?;
    }
    ensure!(out.len() <= MAX_BYTES, "文档过大，请拆分契约来源");
    Ok(())
}
fn content(out: &mut String, v: &Value, name: &str) -> Result<()> {
    let Some(body) = v["content"].as_object().filter(|m| !m.is_empty()) else {
        writeln!(out, "\n结构与示例：待补充\n")?;
        return Ok(());
    };
    for (mime, media) in body {
        writeln!(out, "\n**{}**", literal(mime))?;
        if let Some(schema) = media.get("schema") {
            table(out)?;
            field(out, name, schema, "—", text(&schema["description"]))?;
        } else {
            writeln!(out, "\n字段约束：待补充")?;
        }
        if let Some(value) = media
            .get("example")
            .or_else(|| media["schema"].get("example"))
        {
            example(out, value)?;
        } else if let Some(named) = media["examples"].as_object() {
            for (key, item) in named {
                if let Some(value) = item.get("value") {
                    writeln!(out, "\n示例：{}", literal(key))?;
                    example(out, value)?;
                }
            }
        } else {
            writeln!(out, "\n示例：待补充\n")?;
        }
    }
    Ok(())
}
pub(super) fn markdown(book: &Book, version: i64) -> Result<String> {
    let mut out = format!("# {} · v{version}\n\n", literal(&book.name));
    for item in book.operations.values() {
        let op = &item.operation;
        writeln!(
            out,
            "## {} {} · {}\n\n用途：{}\n\n人工说明：{}\n\n业务码：{}\n",
            item.method,
            literal(&item.path),
            literal(&item.request.name),
            note(text(&op["description"])),
            note(&item.notes),
            note(&item.business_codes)
        )?;
        let auth = if !item.auth.is_empty() {
            literal(&item.auth)
        } else if op.get("security").is_some() {
            literal(&op["security"].to_string())
        } else {
            "待补充".into()
        };
        writeln!(out, "认证要求：{auth}\n")?;
        if !item.fields.is_empty() {
            writeln!(out, "### 字段备注\n")?;
            for (k, v) in &item.fields {
                writeln!(out, "- {}：{}", literal(k), literal(v))?;
            }
        }
        if !array(&op["parameters"]).is_empty() {
            writeln!(out, "\n### 请求参数")?;
            table(&mut out)?;
            let mut examples = BTreeMap::new();
            for p in array(&op["parameters"]) {
                let key = format!("{}.{}", text(&p["in"]), text(&p["name"]));
                let required = if p["required"] == true {
                    "是"
                } else if p.get("x-review").is_some() {
                    "待补充"
                } else {
                    "否"
                };
                field(
                    &mut out,
                    &key,
                    &p["schema"],
                    required,
                    text(&p["description"]),
                )?;
                if let Some(ex) = p.get("example").or_else(|| p["schema"].get("example")) {
                    examples.insert(key, ex);
                }
            }
            if !examples.is_empty() {
                example(&mut out, &to_value(examples)?)?;
            }
        }
        if let Some(req) = op.get("requestBody") {
            writeln!(
                out,
                "\n### 请求体 · {}\n\n{}",
                if req["required"] == true {
                    "必填"
                } else {
                    "可选或待补充"
                },
                note(text(&req["description"]))
            )?;
            content(&mut out, req, "body")?;
        }
        if let Some(responses) = op["responses"].as_object().filter(|m| !m.is_empty()) {
            for (status, res) in responses {
                writeln!(
                    out,
                    "\n### 响应 {} · {}",
                    literal(status),
                    note(text(&res["description"]))
                )?;
                content(&mut out, res, "response")?;
            }
        } else {
            writeln!(out, "\n### 响应\n\n状态码、字段与示例待补充\n")?;
        }
        ensure!(out.len() <= MAX_BYTES, "文档过大，请拆分契约来源");
    }
    Ok(out)
}
fn openapi(book: &Book, version: i64, warnings: &mut BTreeSet<String>) -> Result<String> {
    let dialects: BTreeSet<&str> = book
        .operations
        .values()
        .map(|op| op.dialect.as_str())
        .filter(|v| !v.is_empty())
        .collect();
    let dialect = dialects.last().copied().unwrap_or("3.1.0");
    if dialects.len() > 1 {
        warnings.insert("来源含多个 OpenAPI 版本，请核对 nullable 等版本差异再使用导出文件".into());
    }
    let mut doc = json!({"openapi":dialect,"info":{"title":book.name,"version":version.to_string()},"paths":{},"components":{"securitySchemes":{}}});
    let mut seen = BTreeSet::new();
    for item in book.operations.values() {
        let mut op = item.operation.clone();
        if let Some(id) = op["operationId"].as_str()
            && !seen.insert(id.to_owned())
        {
            warnings.insert("重复的 operationId 已省略，保留方法和路径".into());
            op.as_object_mut()
                .context("操作格式错误")?
                .remove("operationId");
        }
        if op["responses"].as_object().is_none_or(|m| m.is_empty()) {
            op["responses"] = json!({"default":{"description":"待补充"}});
            warnings.insert("缺失的响应定义已标为待补充".into());
        }
        if let Some(responses) = op["responses"].as_object_mut() {
            for r in responses.values_mut() {
                if r.is_object() && r.get("description").is_none() {
                    r["description"] = json!("待补充");
                }
            }
        }
        if let Some(schemes) = item.schemes.as_object() {
            for (key, value) in schemes {
                let slot = &mut doc["components"]["securitySchemes"][key];
                ensure!(
                    slot.is_null() || slot == value,
                    "不同接口的认证方案名称冲突"
                );
                *slot = value.clone();
            }
        }
        for (name, value) in [
            ("x-apitty-notes", &item.notes),
            ("x-apitty-business-codes", &item.business_codes),
            ("x-apitty-auth", &item.auth),
        ] {
            if !value.is_empty() {
                op[name] = json!(value);
            }
        }
        if !item.fields.is_empty() {
            op["x-apitty-fields"] = json!(item.fields);
        }
        if !item.cases.is_empty() {
            warnings.insert("OpenAPI 仅包含文档；用例与业务断言请从测试计划导出".into());
        }
        doc["paths"][&item.path][item.method.to_lowercase()] = op;
    }
    let output = serde_json::to_string_pretty(&doc)?;
    ensure!(output.len() <= MAX_BYTES, "文档过大，请拆分契约来源");
    Ok(output)
}
pub(super) fn deliver(app: &App, book: &Book, v: i64, args: &Value) -> Result<Value> {
    let mut warnings = BTreeSet::new();
    let (ext, content) = match text(&args["format"]) {
        "" | "markdown" => ("md", markdown(book, v)?),
        "openapi" => ("json", openapi(book, v, &mut warnings)?),
        _ => bail!("仅支持 markdown 和 openapi"),
    };
    let file = if args["save"] == true {
        super::super::outputs::save(
            app,
            "docs",
            &format!("contract-v{v}"),
            ext,
            content.as_bytes(),
        )?
    } else {
        Value::Null
    };
    Ok(json!({"source":book.name,"version":v,"content":content,"warnings":warnings,"file":file}))
}

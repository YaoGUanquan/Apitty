use super::*;
use std::fmt::Write;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    id: Option<i64>,
    collection: Option<String>,
    request: Option<Request>,
}

pub(super) fn export(store: &Store, args: Value) -> Result<Value> {
    let input: Export = serde_json::from_value(args).map_err(|_| anyhow!("导出参数格式错误"))?;
    let mut output = String::new();
    let mut count = 0;
    let mut append = |mut request: Request| -> Result<()> {
        privacy::normalize(&mut request)?;
        http::validate_template(&request)?;
        render(&request, &mut output)?;
        ensure!(
            output.len() <= 1024 * 1024,
            "Markdown 超过 1 MiB，请分开导出"
        );
        count += 1;
        Ok(())
    };
    match (input.id, input.request, input.collection) {
        (Some(id), None, None) => append(store.get_request(id)?.request)?,
        (None, Some(request), None) => append(request)?,
        (None, None, Some(group)) => {
            let entries = store.collection(&group)?;
            ensure!(
                (1..=50).contains(&entries.len()),
                "分组导出支持 1–50 个接口"
            );
            for entry in entries {
                append(entry.request)?;
            }
        }
        _ => bail!("请选择 id、request 或 collection 其中一项"),
    }
    Ok(json!({"markdown":output,"count":count}))
}

// Treat third-party descriptions as text. Do not emit active links, images,
// embedded HTML or allow triple backticks in examples to end a block early.
fn literal(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' | '`' | '[' | ']' | '*' | '_' | '#' | '!' | '|' | '~' | '>' | '-' | '+' => {
                out.push('\\');
                out.push(ch);
            }
            '<' => out.push_str("&lt;"),
            '&' => out.push_str("&amp;"),
            '\n' | '\r' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn block(out: &mut String, label: &str, language: &str, body: &str) -> std::fmt::Result {
    let longest = body
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat((longest + 1).max(3));
    writeln!(out, "### {label}\n\n{fence}{language}\n{body}\n{fence}\n")
}

fn render(r: &Request, out: &mut String) -> std::fmt::Result {
    writeln!(
        out,
        "## {}\n\n分组：{}\n",
        literal(&r.name),
        literal(&r.collection)
    )?;
    block(out, "请求", "http", &format!("{} {}", r.method, r.url))?;
    for line in r.description.lines() {
        writeln!(out, "{}  ", literal(line))?;
    }
    let mut parameters = std::collections::BTreeMap::new();
    for (prefix, map) in [
        ("query", &r.query),
        ("header", &r.headers),
        ("field", &r.fields),
    ] {
        for (k, v) in map {
            parameters.insert(format!("{prefix}.{k}"), v.as_str());
        }
    }
    for key in r.parameter_docs.keys() {
        parameters.entry(key.clone()).or_insert("");
    }
    if !parameters.is_empty() {
        writeln!(
            out,
            "\n### 参数\n\n| 名称 | 示例值 | 说明 |\n| --- | --- | --- |"
        )?;
        for (key, value) in parameters {
            let doc = r
                .parameter_docs
                .get(&key)
                .map(String::as_str)
                .unwrap_or_default();
            writeln!(
                out,
                "| {} | {} | {} |",
                literal(&key),
                literal(value),
                literal(doc)
            )?;
        }
        writeln!(out)?;
    }
    if !r.files.is_empty() {
        writeln!(out, "附件：{} 个（不含文件内容和引用）\n", r.files.len())?;
    }
    if needs_input(r) {
        if r.missing_files.is_empty() {
            writeln!(out, "待补全：multipart 表单字段或附件。\n")?;
        } else {
            writeln!(
                out,
                "待补全附件：{}\n",
                literal(&r.missing_files.join("、"))
            )?;
        }
    }
    if let Some(body) = &r.body {
        block(out, "请求正文", &r.body_type, body)?;
    }
    if !r.response_example.is_empty() {
        let kind = if serde_json::from_str::<Value>(&r.response_example).is_ok() {
            "json"
        } else {
            "text"
        };
        block(out, "响应示例", kind, &r.response_example)?;
    }
    writeln!(out)
}

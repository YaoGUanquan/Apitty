//! Both clients can import Postman 2.1. Build the document from an allowlist:
//! no environment lookup, attachment reads, scripts or transport history.
mod clean;
mod postman;

use super::{App, outputs};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    format: String,
    request_id: Option<i64>,
    collection: Option<String>,
    #[serde(default)]
    save: bool,
    #[serde(default)]
    raw: bool,
}

pub(super) fn tools() -> Vec<Value> {
    vec![json!({
        "name":"export_collection",
        "description":"Preview one saved request or exact collection as sanitized Postman Collection 2.1 JSON. For Apifox choose Import Postman. No environment credentials, scripts or file contents. Set save:true to write to the configured other folder. raw:true returns content text instead of document.",
        "inputSchema":{"type":"object","required":["format"],"additionalProperties":false,
          "properties":{"format":{"enum":["postman","apifox"],"type":"string"},"request_id":{"type":"integer","minimum":1},
            "collection":{"type":"string","minLength":1},"save":{"type":"boolean"},"raw":{"type":"boolean"}}},
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"openWorldHint":false,"idempotentHint":false}
    })]
}

pub(super) fn call(app: &App, name: &str, args: Value) -> Result<Value> {
    ensure!(name == "export_collection", "未知集合导出操作");
    let input: Export = serde_json::from_value(args)
        .context("请指定目标格式及单个请求或集合，保存位置使用设置中的其他导出目录")?;
    let help = match input.format.as_str() {
        "postman" => "Postman Collection v2.1 JSON：在 Postman 使用 Import 导入。",
        "apifox" => {
            "Postman Collection v2.1 JSON：在 Apifox 选择「导入 Postman」，不包含 Apifox 项目设置。"
        }
        _ => bail!("目标格式应为 postman 或 apifox"),
    };
    let entries = match (input.request_id, input.collection) {
        (Some(id), None) if id > 0 => vec![app.store.get_request(id)?],
        (None, Some(group)) if !group.trim().is_empty() => app.store.collection(&group)?,
        _ => bail!("请选择一个已保存的 request_id 或 collection，不能同时指定"),
    };
    ensure!(!entries.is_empty(), "集合内没有请求");
    ensure!(entries.len() <= 50, "一次最多导出 50 个请求，请拆分集合");
    let policy: Value = app.store.setting("qa.retention")?;
    let mut clean = clean::Filter::new(&policy);
    let group = clean.label(&entries[0].request.collection);
    let mut items = Vec::with_capacity(entries.len());
    let mut bytes = 0;
    for saved in entries {
        let item = postman::item(&saved.request, &mut clean)?;
        bytes += serde_json::to_vec(&item)?.len();
        ensure!(bytes <= 2 * 1024 * 1024, "集合超过 2 MiB，请分批导出");
        items.push(item);
    }
    let document = json!({"info":{"name":group,"schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":items});
    let content = serde_json::to_string(&document)?;
    ensure!(
        content.len() <= 2 * 1024 * 1024,
        "集合超过 2 MiB，请分批导出"
    );
    let stem = format!("apitty-{}.postman_collection", input.format);
    let mut warnings = vec![
        help,
        "仅包含请求模板和响应示例。环境值、身份凭据、脚本、断言和超时设置不导出；导入后请配置变量和鉴权。",
    ];
    warnings.extend(clean.warnings);
    let mut result =
        json!({"format":input.format,"filename":format!("{stem}.json"),"warnings":warnings});
    if input.save {
        result["file"] = outputs::save(app, "other", &stem, "json", content.as_bytes())?;
    }
    if input.raw {
        result["content"] = Value::String(content);
    } else {
        result["document"] = document;
    }
    Ok(result)
}

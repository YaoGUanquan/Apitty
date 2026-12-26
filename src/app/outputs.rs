//! Only the authenticated workbench may change paths or browse local folders.
//! Model tools select a saved resource, never a path, extension or raw payload.
mod files;
mod share;

use super::{App, parse};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::SystemTime};

const SETTINGS: &str = "outputs.folders";
const HISTORY: &str = "outputs.history";
const CATEGORIES: [&str; 4] = ["reports", "docs", "cases", "other"];
type Folders = BTreeMap<String, String>;

pub(super) fn private_path(text: &str) -> bool {
    text.contains("file:///")
        || text.contains("\\\\")
        || text.as_bytes().windows(3).enumerate().any(|(i, v)| {
            v[0].is_ascii_alphabetic()
                && v[1] == b':'
                && (v[2] == b'\\' || v[2] == b'/' && text.as_bytes().get(i + 3) != Some(&b'/'))
        })
        || [
            "/home/",
            "/Users/",
            "/private/",
            "/tmp/",
            "/var/",
            "/root/",
            "/mnt/",
            "/Volumes/",
            "/opt/",
            "/srv/",
            "/etc/",
            "/usr/local/",
        ]
        .iter()
        .any(|s| text.contains(s))
}

fn original(app: &App) -> Result<String> {
    let dir = app
        .store
        .path()
        .parent()
        .context("未找到工作区")?
        .join("exports");
    Ok(dir.to_str().context("工作区目录不是有效文字")?.to_owned())
}

fn effective(app: &App, folders: &Folders) -> Result<Value> {
    let default = folders.get("default").cloned().unwrap_or(original(app)?);
    let mut result = json!({"default":default});
    for key in CATEGORIES {
        result[key] = json!(folders.get(key).unwrap_or(&default));
    }
    Ok(result)
}

pub(super) fn preview(app: &App) -> Result<Value> {
    effective(app, &app.store.setting(SETTINGS)?)
}

fn settings(app: &App) -> Result<Value> {
    let folders: Folders = app.store.setting(SETTINGS)?;
    Ok(
        json!({"folders":folders,"original":original(app)?,"effective":effective(app,&folders)?,
              "separator":std::path::MAIN_SEPARATOR_STR}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configure {
    folders: Folders,
    #[serde(default)]
    create_missing: bool,
}

fn configure(app: &App, mut input: Configure) -> Result<Value> {
    input.folders.retain(|_, v| !v.trim().is_empty());
    for (key, value) in &mut input.folders {
        ensure!(
            key == "default" || CATEGORIES.contains(&key.as_str()),
            "未知文件类别"
        );
        *value = value.trim().to_owned();
        files::validate(Path::new(value))?;
    }
    for path in input
        .folders
        .values()
        .collect::<std::collections::BTreeSet<_>>()
    {
        files::directory(Path::new(path), input.create_missing)
            .map_err(|err| anyhow::anyhow!("{path}：{err}"))?;
    }
    app.store.set_setting(SETTINGS, &input.folders)?;
    settings(app)
}

fn record(app: &App, entry: &Value) -> Result<()> {
    // A single SQLite UPSERT keeps UI and independent MCP writers from losing
    // each other's entries. Only paths and metadata, never the file contents.
    app.store.db()?.execute(
        include_str!("outputs/history.sql"),
        [HISTORY, &serde_json::to_string(entry)?],
    )?;
    Ok(())
}

fn history(app: &App) -> Result<Value> {
    let mut rows: Vec<Value> = app.store.setting(HISTORY)?;
    rows.reverse();
    for row in &mut rows {
        row["exists"] = json!(row["path"].as_str().is_some_and(|p| Path::new(p).is_file()));
    }
    Ok(json!({"items":rows}))
}

fn publish(
    app: &App,
    directory: &Path,
    category: &str,
    stem: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<Value> {
    ensure!(CATEGORIES.contains(&category), "未知文件类别");
    let path = files::write(directory, stem, ext, bytes)?;
    let mut entry = json!({"category":category,"filename":path.file_name().and_then(|n| n.to_str()),"path":path,
        "directory":directory,"bytes":bytes.len(),"timestamp":SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis()});
    if record(app, &entry).is_err() {
        entry["warning"] = json!("文件已保存，无法写入保存记录。请记下本次路径。");
    }
    Ok(entry)
}

pub(super) fn save_at(
    app: &App,
    snapshot: &Value,
    category: &str,
    stem: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<Value> {
    ensure!(CATEGORIES.contains(&category), "未知文件类别");
    let folders: Folders = app.store.setting(SETTINGS)?;
    let current = effective(app, &folders)?;
    let target = current[category].as_str().context("保存目录不可用")?;
    ensure!(
        snapshot[category] == current[category],
        "保存位置已更改，请重新预览后再保存"
    );
    let implicit = !folders.contains_key(category) && !folders.contains_key("default");
    let dir = Path::new(target);
    files::directory(dir, implicit)?;
    publish(app, dir, category, stem, ext, bytes)
}

pub(super) fn save(
    app: &App,
    category: &str,
    stem: &str,
    ext: &str,
    bytes: &[u8],
) -> Result<Value> {
    save_at(app, &preview(app)?, category, stem, ext, bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manual {
    category: String,
    stem: String,
    ext: String,
    content: String,
    exchange: Option<Value>,
    directory: Option<String>,
    expected_directory: Option<String>,
    #[serde(default)]
    create_missing: bool,
}

fn manual(app: &App, input: Manual, download: bool) -> Result<Value> {
    let Manual {
        category,
        stem,
        ext,
        content,
        exchange,
        directory,
        expected_directory,
        create_missing,
    } = input;
    ensure!(CATEGORIES.contains(&category.as_str()), "未知文件类别");
    let filename = files::name(&stem, &ext)?;
    let content = if let Some(mut args) = exchange {
        // Postman uses "key" for a parameter name. Recreate the sanitized
        // document from local requests instead of accepting arbitrary JSON.
        ensure!(
            category == "other" && ext == "json" && args.is_object(),
            "接口集合只能导出为 JSON"
        );
        args["save"] = json!(false);
        args["raw"] = json!(true);
        let generated = super::exchange::call(app, "export_collection", args)?;
        ensure!(
            generated["content"] == content,
            "接口或遮盖规则已变更，请重新预览"
        );
        content
    } else {
        share::prepare(app, &ext, &content)?
    };
    if download {
        return Ok(json!({"content":content,"filename":filename}));
    }
    if let Some(directory) = directory {
        let path = Path::new(&directory);
        files::directory(path, create_missing)?;
        publish(app, path, &category, &stem, &ext, content.as_bytes())
    } else if let Some(expected) = expected_directory {
        let snapshot = json!({(category.clone()):expected});
        save_at(app, &snapshot, &category, &stem, &ext, content.as_bytes())
    } else {
        save(app, &category, &stem, &ext, content.as_bytes())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    report_id: Option<i64>,
    request_id: Option<i64>,
    collection: Option<String>,
    flow_ids: Option<Vec<u64>>,
}

fn export(app: &App, input: Export) -> Result<Value> {
    let (category, stem, ext, data) = match (
        input.report_id,
        input.request_id,
        &input.collection,
        input.flow_ids,
    ) {
        (Some(id), None, None, None) => (
            "reports",
            format!("apitty-report-{id}"),
            "json",
            serde_json::to_string(&app.store.get_report(id)?)?,
        ),
        (None, Some(_), None, None) | (None, None, Some(_), None) => {
            let doc = app.call(
                "export_markdown",
                json!({"id":input.request_id,"collection":input.collection}),
            )?;
            (
                "docs",
                "apitty-api".to_owned(),
                "md",
                doc["markdown"]
                    .as_str()
                    .context("未生成接口文档")?
                    .to_owned(),
            )
        }
        (None, None, None, Some(ids)) => {
            let export = app.call("traffic_export", json!({"ids":ids}))?;
            (
                "other",
                "apitty-flows".to_owned(),
                "har",
                serde_json::to_string(&export["har"])?,
            )
        }
        _ => bail!("请仅指定 report_id、request_id、collection 或 flow_ids 中的一项"),
    };
    save(
        app,
        category,
        &stem,
        ext,
        share::prepare(app, ext, &data)?.as_bytes(),
    )
}

pub(super) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    vec![json!({
        "name":"output_export",
        "description":"Save one existing test report (JSON), API request or collection (Markdown), or selected local traffic (HAR) in the user's configured folder. Supply exactly one source. Returns the actual local path; keep it out of shared reports. Creates a new file on repeat.",
        "inputSchema":{"type":"object","additionalProperties":false,"minProperties":1,"maxProperties":1,
            "properties":{"report_id":id,"request_id":id,"collection":{"type":"string","minLength":1},
            "flow_ids":{"type":"array","items":id,"minItems":1,"maxItems":50,"uniqueItems":true}}},
        "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":false}
    })]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Directory {
    directory: String,
}

pub(super) fn call(app: &App, name: &str, args: Value, local: bool) -> Result<Value> {
    if name == "output_export" {
        return export(app, parse(args)?);
    }
    ensure!(local, "只能在工作台中管理本地保存位置和文件");
    match name {
        "output_settings" if args == json!({}) => settings(app),
        "output_configure" => configure(app, parse(args)?),
        "output_history" if args == json!({}) => history(app),
        "output_save_as" | "output_download" => {
            manual(app, parse(args)?, name == "output_download")
        }
        "output_browse" => files::browse(&parse::<Directory>(args)?.directory),
        "output_open" => files::open(Path::new(&parse::<Directory>(args)?.directory)),
        _ => bail!("未知保存操作或参数不正确"),
    }
}

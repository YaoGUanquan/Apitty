//! Local-only collection conversion. Importers build fresh requests from known
//! fields; they cannot access the network, read files or run embedded scripts.
mod bases;
mod collections;
mod markdown;
mod openapi;

use crate::{http, model::Request, privacy, store::Store};
use anyhow::{Result, anyhow, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub fn tools() -> Vec<Value> {
    let input = json!({
        "type":"object","additionalProperties":false,"required":["document"],
        "properties":{
            "document":{"description":"Postman Collection 2.x, Apifox project, or OpenAPI 3 / Swagger 2. Send a parsed object or JSON/YAML text, never a file path.","type":["object","string"]},
            "base_url":{"type":"string","description":"Base URL for relative paths; defaults to the source server or {{base_url}}."},
            "use_base_url":{"type":"boolean","default":false,"description":"Use {{base_url}} for a single HTTP(S) origin, keeping path prefixes. Review base_urls and warnings; multiple origins stay distinct. Does not save environment values."},
            "collection":{"type":"string","description":"Optional exact destination collection, overriding source folders."}
        }
    });
    let export = json!({"type":"object","additionalProperties":false,
        "properties":{"id":{"type":"integer","minimum":1},"collection":{"type":"string"},"request":{"type":"object"}}});
    [
        ("preview_import", "Preview conversion and warnings without writing. No scripts, files or external references are executed or fetched.", &input),
        ("import_collection", "Append supported requests in one transaction. Preview first. Returns new IDs and warnings; repeating creates copies.", &input),
        ("export_markdown", "Return Markdown docs for exactly one saved id, inline request or collection (up to 50 requests).", &export)
    ].into_iter().map(|(name, description, input)| {
        let read = name != "import_collection";
        json!({"name":name, "description":description, "inputSchema":input,
            "annotations":{"readOnlyHint":read,"destructiveHint":false,"idempotentHint":read,"openWorldHint":false}})
    }).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    document: Value,
    base_url: Option<String>,
    #[serde(default)]
    use_base_url: bool,
    collection: Option<String>,
}

pub(crate) fn parse(document: Value) -> Result<Value> {
    let Value::String(text) = document else {
        ensure!(
            serde_json::to_vec(&document)?.len() <= 2 * 1024 * 1024,
            "导入文档超过 2 MiB"
        );
        return Ok(document);
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    ensure!(text.len() <= 2 * 1024 * 1024, "导入文档超过 2 MiB");
    if text.starts_with(['{', '[']) {
        return serde_json::from_str(text)
            .map_err(|e| anyhow!("JSON 格式错误（行 {}，列 {}）", e.line(), e.column()));
    }
    let mut budget = serde_saphyr::Budget::default();
    budget.max_depth = 48;
    budget.max_aliases = 0;
    budget.max_nodes = 100_000;
    budget.max_total_scalar_bytes = 2 * 1024 * 1024;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    serde_saphyr::from_str_with_options(text, options)
        .map_err(|_| anyhow!("YAML 格式无效、文档过大或使用了别名；可改用 JSON"))
}

pub fn call(store: &Store, name: &str, args: Value) -> Result<Value> {
    if name == "export_markdown" {
        return markdown::export(store, args);
    }
    ensure!(
        matches!(name, "preview_import" | "import_collection"),
        "未知导入操作"
    );
    let input: Input = serde_json::from_value(args)
        .map_err(|_| anyhow!("请提供 document 及可选的 base_url、use_base_url、collection"))?;
    let doc = parse(input.document)?;
    let mut plan = Plan {
        base: input
            .base_url
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/')
            .into(),
        group: input.collection.unwrap_or_default().trim().into(),
        use_base_url: input.use_base_url,
        ..Default::default()
    };
    ensure!(
        plan.base.len() <= 8192
            && !plan.base.contains(['?', '#'])
            && plan.group.chars().count() <= 100,
        "基础地址不能包含查询或片段，分组最多 100 字符"
    );
    let format = if doc["apiCollection"].is_array() {
        collections::load(&doc, true, &mut plan)?;
        "Apifox"
    } else if doc["item"].is_array() {
        collections::load(&doc, false, &mut plan)?;
        "Postman"
    } else if doc["paths"].is_object()
        && (text(&doc["openapi"]).starts_with("3.") || doc["swagger"] == "2.0")
    {
        openapi::load(&doc, &mut plan)?;
        "OpenAPI"
    } else {
        bail!("无法识别文档，请使用 Postman Collection 2.x、Apifox 项目、OpenAPI 3 或 Swagger 2");
    };
    let base_urls = bases::apply(&mut plan, &doc, format == "Postman")?;
    let ids = if name == "import_collection" {
        ensure!(
            !plan.items.is_empty(),
            "没有可导入的接口，请先查看预览中的提示"
        );
        store.import_requests(&plan.items)?
    } else {
        vec![]
    };
    let items: Vec<_> = plan
        .items
        .iter()
        .map(|r| {
            json!({
                "name":r.name, "collection":r.collection, "method":r.method,
                "url":r.url.chars().take(256).collect::<String>(),
                "missing_files":r.missing_files, "needs_input":needs_input(r),
                "parameters": r.parameter_docs.len(), "has_example": !r.response_example.is_empty()
            })
        })
        .collect();
    Ok(
        json!({"format":format,"count":items.len(),"skipped":plan.skipped,"warnings":plan.warnings,"base_urls":base_urls,
        "skipped_items":plan.skipped_items,"items":items,"ids":ids,"imported":ids.len()}),
    )
}

fn needs_input(r: &Request) -> bool {
    !r.missing_files.is_empty()
        || r.body_type == "multipart" && r.fields.is_empty() && r.files.is_empty()
}

fn file(r: &mut Request, key: &str, description: &str) {
    let key = if key.is_empty() { "file" } else { key };
    r.missing_files.push(key.into());
    let note = if description.is_empty() {
        "文件字段".into()
    } else {
        format!("文件字段 · {description}")
    };
    r.parameter_docs.insert(format!("file.{key}"), note);
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("").trim()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}
fn description(v: &Value) -> String {
    let d = &v["description"];
    let s = if d.is_object() {
        text(&d["content"])
    } else {
        text(d)
    };
    s.into()
}

#[derive(Default)]
struct Plan {
    items: Vec<Request>,
    warnings: BTreeSet<&'static str>,
    skipped: usize,
    skipped_items: Vec<Value>,
    bytes: usize,
    base: String,
    use_base_url: bool,
    group: String,
}

impl Plan {
    fn warn(&mut self, warning: &'static str) {
        self.warnings.insert(warning);
    }
    fn skip(&mut self, warning: &'static str) {
        self.skipped += 1;
        if self.skipped_items.len() < 50 {
            self.skipped_items
                .push(json!({"index":self.items.len()+self.skipped,"reason":warning}));
        }
        self.warn(warning);
    }

    fn add(&mut self, mut r: Request) -> Result<()> {
        ensure!(
            self.items.len() < 500,
            "一次最多导入 500 个接口，请拆分文档"
        );
        if !self.group.is_empty() {
            r.collection.clone_from(&self.group);
        }
        if r.url.trim().is_empty() || !r.files.is_empty() {
            self.skip("已跳过无地址或引用本地文件的接口");
            return Ok(());
        }
        if r.body_type == "multipart" {
            r.headers
                .retain(|name, _| !name.eq_ignore_ascii_case("content-type"));
        }
        if needs_input(&r) {
            self.warn("文件只导入字段说明。标记为「待补全」的请求需要补充附件或填写表单，才能发送");
        }
        if !r.url.starts_with("{{") && !r.url.contains("://") {
            if self.base.is_empty() {
                self.warn("相对路径使用 {{base_url}}，请在环境中设置该变量");
            }
            let base = if self.base.is_empty() {
                "{{base_url}}"
            } else {
                &self.base
            };
            r.url = format!("{base}/{}", r.url.trim_start_matches('/'));
        }
        if r.response_example.len() > 64 * 1024 {
            r.response_example.clear();
            self.warn("超过 64 KiB 的响应示例已忽略");
        }
        // Convert literal credentials to placeholders before preview or storage.
        for (key, val) in r
            .headers
            .iter_mut()
            .chain(&mut r.query)
            .chain(&mut r.fields)
        {
            *val = self.safe_value(key, val);
        }
        if let Some(body) = &mut r.body {
            if let Ok(mut data) = serde_json::from_str::<Value>(body) {
                if self.clean_json(&mut data, false) {
                    *body = data.to_string();
                }
            } else if r.body_type == "form" {
                *body = self.form(
                    url::form_urlencoded::parse(body.as_bytes())
                        .map(|(k, v)| (k.into_owned(), v.into_owned())),
                );
            }
        }
        if !r.response_example.is_empty() {
            if let Ok(mut data) = serde_json::from_str::<Value>(&r.response_example) {
                if self.clean_json(&mut data, true) {
                    r.response_example = data.to_string();
                }
            } else if r.response_example.trim_start().starts_with(['{', '[']) {
                self.warn("已忽略格式不完整的 JSON 响应示例");
                r.response_example.clear();
            } else if r.response_example.trim_start().starts_with('<')
                && privacy::check_xml(&r.response_example, true).is_err()
            {
                self.warn("已忽略包含敏感字段或格式不完整的 XML 响应示例");
                r.response_example.clear();
            }
        }
        if privacy::normalize(&mut r).is_err() {
            self.skip("已跳过包含敏感字面量、变量格式错误或超过大小上限的接口");
            return Ok(());
        }
        if http::validate_template(&r).is_err() {
            self.skip("已跳过地址、请求头、正文或 HTTP 方法不受支持的接口");
            return Ok(());
        }
        self.bytes += serde_json::to_vec(&r)?.len();
        ensure!(
            self.bytes <= 4 * 1024 * 1024,
            "转换后请求合计超过 4 MiB，请拆分文档"
        );
        self.items.push(r);
        Ok(())
    }

    fn safe_value(&mut self, key: &str, value: &str) -> String {
        if !privacy::sensitive(key) {
            return value.to_owned();
        }
        self.warn("敏感字段改用临时变量，响应示例中的敏感值已置空");
        let var = key.to_ascii_lowercase().replace('-', "_");
        let var = if var.len() <= 100 && var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            &var
        } else {
            "secret"
        };
        if key.eq_ignore_ascii_case("authorization")
            && value.to_ascii_lowercase().starts_with("bearer ")
        {
            "Bearer {{token}}".into()
        } else {
            format!("{{{{{var}}}}}")
        }
    }

    fn clean_json(&mut self, data: &mut Value, example: bool) -> bool {
        let mut changed = false;
        match data {
            Value::Object(map) => {
                for (k, v) in map {
                    if privacy::sensitive(k) {
                        let replacement = self.safe_value(k, "");
                        *v = if example {
                            Value::Null
                        } else {
                            Value::String(replacement)
                        };
                        changed = true;
                    } else {
                        changed |= self.clean_json(v, example);
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    changed |= self.clean_json(item, example);
                }
            }
            _ => {}
        }
        changed
    }

    fn form(&mut self, fields: impl IntoIterator<Item = (String, String)>) -> String {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in fields {
            form.append_pair(&k, &self.safe_value(&k, &v));
        }
        form.finish()
            .replace("%7B%7B", "{{")
            .replace("%7D%7D", "}}")
    }

    fn param(&mut self, r: &mut Request, location: &str, key: &str, value: String, doc: String) {
        if key.is_empty() {
            return;
        }
        if !doc.is_empty() {
            r.parameter_docs.insert(format!("{location}.{key}"), doc);
        }
        if location == "path" {
            if !r.url.contains(&format!("{{{{{key}}}}}")) {
                r.url = r
                    .url
                    .replace(&format!("{{{key}}}"), &format!("{{{{{key}}}}}"));
            }
            return;
        }
        let map = match location {
            "header" => &mut r.headers,
            "query" => &mut r.query,
            "field" => &mut r.fields,
            _ => return,
        };
        if map.insert(key.into(), value).is_some() {
            self.warn("同名参数只保留最后一项");
        }
    }
}

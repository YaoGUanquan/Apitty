//! Contract documents and reviewed test cases live in the same immutable
//! revision. An import never mutates the user's original request templates.
mod cases;
mod export;
mod source;
mod sync;
mod validation;

use super::{App, Outcome, Request, http, privacy};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, to_value};
use std::collections::{BTreeMap, BTreeSet};

const KIND: &str = "contract";
const MAX_OPERATIONS: usize = 100;
const MAX_CASES: usize = 50;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Serialize, Deserialize, Clone)]
struct Book {
    name: String,
    next: u64,
    operations: BTreeMap<String, Operation>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Operation {
    method: String,
    path: String,
    #[serde(default)]
    dialect: String,
    operation: Value,
    request: Request,
    #[serde(default)]
    request_id: Option<i64>,
    #[serde(default)]
    schemes: Value,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    business_codes: String,
    #[serde(default)]
    auth: String,
    #[serde(default)]
    fields: BTreeMap<String, String>,
    #[serde(default)]
    cases: BTreeMap<String, Reviewed>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Reviewed {
    id: String,
    name: String,
    rule: String,
    origin: String,
    confirmed: bool,
    request: Request,
    generated: Request,
}

fn source_name(args: &Value) -> Result<&str> {
    let name = args["source"].as_str().context("请选择契约来源")?.trim();
    ensure!(
        !name.is_empty()
            && name.chars().count() <= 100
            && !name.chars().any(char::is_control)
            && !source::unsafe_text(name),
        "来源名称应为 1–100 个可见字符"
    );
    Ok(name)
}
fn base(args: &Value) -> Result<i64> {
    args["base_version"]
        .as_i64()
        .filter(|v| *v >= 0)
        .context("请传入预览时的 base_version")
}
fn version(args: &Value) -> Result<Option<i64>> {
    args.get("version")
        .filter(|v| !v.is_null())
        .map(|v| v.as_i64().filter(|v| *v > 0).context("版本号应为正整数"))
        .transpose()
}
fn load(app: &App, source: &str, version: Option<i64>) -> Result<(i64, Book)> {
    let (v, raw) = app.store.revision(KIND, source, version)?;
    Ok((v, serde_json::from_value(raw)?))
}
fn latest(app: &App, source: &str) -> Result<(i64, Book)> {
    if app.store.revisions(KIND, Some(source))?.is_empty() {
        return Ok((
            0,
            Book {
                name: source.into(),
                ..Default::default()
            },
        ));
    }
    load(app, source, None)
}
fn short(v: &str) -> String {
    v.chars().take(160).collect()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn bound(v: &impl Serialize) -> Result<()> {
    ensure!(
        serde_json::to_vec(v)?.len() <= MAX_BYTES,
        "契约数据超过 4 MiB，请减少接口或用例数量"
    );
    Ok(())
}
fn entry<'a>(book: &'a Book, args: &Value) -> Result<(&'a str, &'a Operation)> {
    let (id, op) = book
        .operations
        .get_key_value(text(&args["operation_id"]))
        .context("请选择该版本中的一个接口编号")?;
    Ok((id, op))
}

pub(super) fn document(app: &App, source: &str, version: i64) -> Result<String> {
    let (_, book) = load(app, source, Some(version))?;
    export::markdown(&book, version)
}
pub(super) fn evaluate(schema: &Value, response: &Outcome) -> Vec<Value> {
    validation::evaluate(schema, response)
}

pub(super) fn call(app: &App, name: &str, args: Value) -> Result<Value> {
    if name == "contract_list" {
        let key = args.get("source").map(|_| source_name(&args)).transpose()?;
        return Ok(json!({"revisions":app.store.revisions(KIND,key)?}));
    }
    let source = source_name(&args)?;
    match name {
        "contract_preview" | "contract_apply" => Ok(sync::prepare(
            app,
            &args,
            name == "contract_apply",
            name == "contract_preview",
        )?
        .2),
        "contract_plan" if args.get("update").is_some() => {
            let mut update = args["update"].clone();
            ensure!(update.is_object(), "update 应为待应用的对象");
            if update.get("source").is_none() {
                update["source"] = json!(source);
            }
            ensure!(source_name(&update)? == source, "来源名称与变更不匹配");
            if let Some(v) = args.get("version") {
                ensure!(v.as_i64() == Some(base(&update)?), "契约基准版本不匹配");
            }
            let (ver, book, _) = sync::prepare(app, &update, false, false)?;
            cases::plan(&book, ver, &args)
        }
        "contract_save_cases" => cases::save(app, &args),
        _ => {
            let (v, book) = load(app, source, version(&args)?)?;
            match name {
                "contract_get" => {
                    if args.get("operation_id").is_some() {
                        let (id, op) = entry(&book, &args)?;
                        Ok(json!({"source":source,"version":v,"operation_id":id,"detail":op}))
                    } else {
                        let ops:Vec<_>=book.operations.iter().map(|(id,op)|json!({"operation_id":id,"method":op.method,"path":op.path,"summary":op.request.name,"cases":op.cases.len(),"notes":op.notes,"business_codes":op.business_codes,"auth":op.auth,"fields":op.fields})).collect();
                        Ok(json!({"source":source,"version":v,"operations":ops}))
                    }
                }
                "contract_diff" => {
                    let (prev, old) = load(app, source, Some(base(&args)?))?;
                    Ok(
                        json!({"source":source,"version":v,"base_version":prev,"items":sync::compare(&old,&book)}),
                    )
                }
                "contract_generate" => cases::generate(&book, v, &args),
                "contract_plan" => cases::plan(&book, v, &args),
                "contract_check" => cases::history(app, &book, v, &args),
                "contract_export" => export::deliver(app, &book, v, &args),
                _ => bail!("未知契约操作"),
            }
        }
    }
}

pub(super) fn tools() -> Vec<Value> {
    let text = json!({"type":"string"});
    let id = json!({"type":"integer","minimum":1});
    let definitions = json!({
        "source":{"type":"string","description":"Stable contract source name; isolates API projects."},
        "version":id,"base_version":{"type":"integer","minimum":0},"operation_id":text,
        "document":{"type":["object","string"],"description":"OpenAPI 3 JSON object, JSON or YAML text; no URLs/files."},
        "request_id":id,"run_ids":{"type":"array","items":id,"maxItems":10},
        "selections":{"type":"array","maxItems":200,"items":{"type":"object","additionalProperties":false,"required":["index"],"properties":{
            "index":{"type":"integer","minimum":0},"target_id":text,"create":{"type":"boolean"},"retire":{"type":"boolean"},"notes":text,"business_codes":text,"auth":text,"fields":{"type":"object","additionalProperties":text},"request":{"type":"object"}}}},
        "format":{"enum":["markdown","openapi"]},"save":{"type":"boolean"},"update":{"type":"object","description":"Preview selected contract_apply arguments for this source without modifying it."},
        "cases":{"type":"array","items":{"type":"object","required":["id"],"properties":{"id":text,"name":text,"request":{"type":"object"},"confirmed":{"type":"boolean"},"remove":{"type":"boolean"}}},"maxItems":MAX_CASES},
        "limit":{"type":"integer","minimum":1,"maximum":MAX_CASES},"rules":{"type":"array","items":text},"case_id":text,"run_id":id
    });
    let input = "document request_id run_ids operation_id";
    let tools = [
        (
            "contract_list",
            "List latest contract sources, or version history for one source.",
            "",
            "source".into(),
        ),
        (
            "contract_preview",
            "Preview safe OpenAPI field changes from a document, saved request, run IDs or existing operation. Returns base_version and selection indexes. No writes.",
            "source",
            input.into(),
        ),
        (
            "contract_apply",
            "Apply reviewed contract changes with optimistic version checks. Repeat original input, specify selected indexes and resolve conflicts with target_id or create. Retire only explicitly.",
            "source base_version",
            format!("{input} selections"),
        ),
        (
            "contract_get",
            "Read operations in one version or details for one internal operation_id.",
            "source",
            "version operation_id".into(),
        ),
        (
            "contract_diff",
            "Compare two saved versions, listing field differences and affected case IDs.",
            "source base_version",
            "version".into(),
        ),
        (
            "contract_export",
            "Preview sanitized Markdown or OpenAPI. save:true writes to the configured docs folder.",
            "source",
            "version format save".into(),
        ),
        (
            "contract_generate",
            "Generate bounded, deduplicated candidate inputs for review. Filter by rules. Never sends requests.",
            "source operation_id",
            "version limit rules".into(),
        ),
        (
            "contract_save_cases",
            "Save selections from generated candidates by stable id. Supply optional edited request and confirmed:true only after reviewing expected status and business assertions.",
            "source base_version operation_id cases",
            "rules".into(),
        ),
        (
            "contract_plan",
            "Get saved case inputs, schema and confirmation flags for QA delivery. Optional staged update is read only. Do not execute unconfirmed cases.",
            "source",
            "version operation_id update".into(),
        ),
        (
            "contract_check",
            "Check an existing run against a reviewed case without sending traffic.",
            "source operation_id case_id run_id",
            "version".into(),
        ),
    ];
    tools.into_iter().map(|(name,desc,req,opt)|{
        let props:serde_json::Map<_,_>=req.split_whitespace().chain(opt.split_whitespace()).map(|k|(k.to_string(),definitions[k].clone())).collect();
        let read=!matches!(name,"contract_apply"|"contract_export"|"contract_save_cases");
        json!({"name":name,"description":desc,"inputSchema":{"type":"object","required":req.split_whitespace().collect::<Vec<_>>(),"properties":props,"additionalProperties":false},"annotations":{"readOnlyHint":read,"openWorldHint":false,"destructiveHint":!read,"idempotentHint":read}})
    }).collect()
}

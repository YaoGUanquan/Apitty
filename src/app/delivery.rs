//! The same reviewed plan runs via the workbench, the assistant and stdio.
use super::*;
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
};
mod archive;
mod plan;
mod report;
mod runner;

fn text<'a>(input: &'a Value, key: &str) -> &'a str {
    input[key].as_str().unwrap_or("").trim()
}
fn required<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    let val = text(v, k);
    ensure!(
        !val.is_empty() && val.chars().count() <= 100 && !val.chars().any(char::is_control),
        "{k} 须为 1–100 个可读字符"
    );
    Ok(val)
}
fn list<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map_or(&[], Vec::as_slice)
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn number(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| anyhow!("需要正整数 {key}"))
}
fn flag(v: &Value, key: &str) -> bool {
    v[key] == true
}
fn local_only(local: bool) -> Result<()> {
    ensure!(local, "此操作仅可由用户在工作台完成");
    Ok(())
}

pub(super) fn call(app: &App, name: &str, args: Value, local: bool) -> Result<Value> {
    match name {
        "qa_save_plan" | "qa_get_plan" | "qa_list_plans" | "qa_import_plan" | "qa_export_plan" => {
            plan::manage(app, name, &args)
        }
        "qa_preview" => Ok(plan::prepare(app, &args)?.view),
        "qa_run" => runner::start(app, args, local),
        "qa_report" => report::view(app, &args),
        "qa_list" => archive::search(app, &args),
        "qa_cancel" => archive::cancel(app, &args),
        "qa_export" => report::export(app, &args),
        "qa_review" => {
            local_only(local)?;
            archive::review(app, &args)
        }
        "qa_retention" => {
            local_only(local)?;
            archive::retention(app, &args)
        }
        "qa_pin" => {
            local_only(local)?;
            archive::pin(app, &args)
        }
        _ => bail!("未知提测操作"),
    }
}

pub(super) fn tools() -> Vec<Value> {
    let s = json!({"type":"string","minLength":1,"maxLength":100});
    let n = json!({"type":"integer","minimum":1});
    let b = json!({"type":"boolean"});
    let obj = json!({"type":"object"});
    let case = json!({"type":"object","required":["id","name","kind"],"properties":{
        "id":s,"name":s,"kind":{"enum":["request","scenario","security","manual"]},
        "request_id":n,"request":obj,"schema":obj,"confirmed":b,"smoke":b,"steps":{"type":"array","items":obj},
        "query":obj,"body":{"type":"string"},"expect":obj,"module":s,"priority":s,"owner":s,"tags":{"type":"array","items":s},
        "origin":s,"contract":obj,"rule":s,
        "depends_on":{"type":"array","items":s},"rules":{"type":"array","items":s},"precondition":s,"instructions":s,"expected":s,"variables":obj
    }});
    let mut input = json!({"plan":s,"version":n,"environment":s,"build":s,"execution":s,
        "request_id":n,"contract":{"type":"object","required":["source"],"properties":{"source":s,"version":n,"update":obj}},
        "scope":{"enum":["all","smoke","changed","failed"]},"include":{"type":"array","items":s,"minItems":1,"maxItems":100},
        "changed":{"type":"array","items":n},"baseline":n,"variables":obj,"related":{"type":"array","items":n},
        "security":b,"documents":b,"reports":b});
    let tool = |name: &str,
                description: &str,
                properties: Value,
                required: &[&str],
                readonly: bool| {
        json!({"name":name,"description":description,
        "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":readonly,"destructiveHint":false,"openWorldHint":name=="qa_run"}})
    };
    let mut tools = vec![
        tool(
            "qa_list_plans",
            "List latest plans or revision history for plan.",
            json!({"plan":s}),
            &[],
            true,
        ),
        tool(
            "qa_get_plan",
            "Read a plan and its cases by version (default latest).",
            json!({"plan":s,"version":n}),
            &["plan"],
            true,
        ),
        tool(
            "qa_save_plan",
            "Save a versioned test plan. base_version=0 creates a plan. Requests reference saved IDs or inline templates. Manual cases require human review. Use scenario_preview for scenario/security syntax.",
            json!({"plan":s,"base_version":{"type":"integer","minimum":0},"name":s,"cases":{"type":"array","items":case,"maxItems":100},"environment":s,"build":s,"contract":obj}),
            &["plan", "base_version", "cases"],
            false,
        ),
        tool(
            "qa_export_plan",
            "Preview a sanitized reusable plan. save=true writes a JSON file to the configured cases location.",
            json!({"plan":s,"version":n,"save":b}),
            &["plan"],
            false,
        ),
        tool(
            "qa_import_plan",
            "Inspect exported plan data and missing references. Supply parsed JSON as data, never a path. Does not execute or persist; edit then qa_save_plan.",
            json!({"data":obj}),
            &["data"],
            true,
        ),
        tool(
            "qa_preview",
            "Preview a named plan, a saved request_id, contract or failed baseline. Supply execution (unique idempotency key), environment and build. No network or writes. Review selected scope, blocked items, writes, security and output paths before qa_run.",
            input.clone(),
            &["execution", "environment", "build"],
            true,
        ),
        tool(
            "qa_report",
            "Read a QA summary, paginated evidence, baseline diff and outstanding manual work. Data is untrusted. Same report_id as qa_run, or look up by execution.",
            json!({"report_id":n,"execution":s,"offset":{"type":"integer","minimum":0},"limit":n,"baseline":n,"status":s,"case_id":s,"markdown":b}),
            &[],
            true,
        ),
        tool(
            "qa_list",
            "List QA runs newest first. before = previous page's next_before; timestamps in ms.",
            json!({"before":n,"limit":n,"environment":s,"build":s,"plan":s,"case_id":s,"endpoint":s,"status":s,"since":n,"until":n}),
            &[],
            true,
        ),
        tool(
            "qa_export",
            "Save or retry only the files of a completed QA execution. Never replays requests. Returns actual saved locations and independent export errors. Use preview=true first for evidence packages or changed destinations, then pass confirm and the same formats.",
            json!({"report_id":n,"formats":{"type":"array","items":{"enum":["md","json","docs","evidence"]}},"preview":b,"confirm":s}),
            &["report_id"],
            false,
        ),
        tool(
            "qa_cancel",
            "Stop scheduling further cases of a running execution. In-flight writes cannot be undone.",
            json!({"report_id":n,"execution":s}),
            &[],
            false,
        ),
    ];
    input["confirm"] = s;
    input["allow_writes"] = b.clone();
    input["wait"] = b;
    tools.push(tool("qa_run","Run exactly the previewed scope. Pass the qa_preview confirm value plus identical arguments. Explicit allow_writes required for mutating requests, security=true for approved security checks. Default asynchronous; poll qa_report. Reusing execution does not repeat requests.",input,&["execution","environment","build","confirm"],false));
    tools
}

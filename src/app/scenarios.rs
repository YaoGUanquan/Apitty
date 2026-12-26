//! Ordered, run-local scenarios and locally approved read-only policy fixtures.
use super::{App, fingerprint, parse};
use crate::{http, model::*, privacy};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::SystemTime,
};
use url::Url;

mod flow;
mod policy;

const MAX_STEPS: usize = 20;

pub(super) fn tools() -> Vec<Value> {
    let environment = json!({"type":"string","description":"Name of an existing test environment"});
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        })
    };
    vec![
        tool(
            "scenario_catalog",
            "List aliases of the fixed read-only test policies approved in the local workbench. No requests or credentials returned.",
            json!({"environment":environment}),
            &["environment"],
        ),
        tool(
            "scenario_preview",
            "Offline preflight only. For a scenario pass {kind:'scenario',origin,steps:[{id,request_id,phase:'setup'|'step'|'cleanup',depends_on:[],bindings:[{from,pointer,type:'integer'|'string'|'boolean'|'number',target:'path'|'query'|'body',key}]}]}. Use /{{key}} for one path segment, a query name, or a JSON Pointer for body. For fixed read-only checks pass {kind:'security',rules:[approved rule IDs]}. Execute through the delivery plan only.",
            json!({"environment":environment,"case":{"type":"object"}}),
            &["environment", "case"],
        ),
    ]
}

pub(super) fn call(app: &App, name: &str, args: Value, local: bool) -> Result<Value> {
    let env = args["environment"].as_str().context("请选择测试环境")?;
    ensure!(
        !env.trim().is_empty() && env.chars().count() <= 100,
        "环境名称无效"
    );
    match name {
        "scenario_preview" => preview(app, &args["case"], env),
        "scenario_catalog" => policy::catalog(app, env),
        "scenario_scope" | "scenario_grant" | "scenario_revoke" | "scenario_review" if local => {
            policy::configure(app, name, env, &args)
        }
        _ => bail!("权限矩阵只能在本机工作台登记或撤销"),
    }
}

pub(super) fn preview(app: &App, case: &Value, environment: &str) -> Result<Value> {
    let result = match case["kind"].as_str() {
        Some("scenario") => flow::Plan::build(app, case, environment).map(|p| p.summary()),
        Some("security") => policy::Plan::build(app, case, environment).map(|p| p.summary()),
        _ => bail!("场景类型错误"),
    };
    Ok(result
        .unwrap_or_else(|e| json!({"targets":[],"writes":[],"count":0,"blocked":[e.to_string()]})))
}

pub(super) fn execute(
    app: &App,
    case: &Value,
    environment: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<Value> {
    match case["kind"].as_str() {
        Some("scenario") => {
            let plan = flow::Plan::build(app, case, environment)?;
            ensure!(
                plan.summary() == case["approved_preview"],
                "执行范围已改变，请重新预览"
            );
            plan.run(app, environment, cancel)
        }
        Some("security") => {
            let plan = policy::Plan::build(app, case, environment)?;
            ensure!(
                plan.summary() == case["approved_preview"],
                "执行范围已改变，请重新预览"
            );
            plan.run(app, environment, cancel)
        }
        _ => bail!("场景类型错误"),
    }
}

fn origin(raw: &str) -> Result<String> {
    let url = Url::parse(raw).map_err(|_| anyhow!("请指定固定测试源，含协议、主机和端口"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "测试源只能含协议、主机和端口"
    );
    Ok(url.origin().ascii_serialization())
}

fn in_scope(req: &Request, origin: &str) -> Result<Url> {
    http::validate(req)?;
    let url = Url::parse(&req.url).map_err(|_| anyhow!("请求地址无效"))?;
    ensure!(
        url.origin().ascii_serialization() == origin,
        "请求超出已选测试源"
    );
    Ok(url)
}

fn alias(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn pointer(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 160
        && s.split('~').skip(1).all(|t| t.starts_with(['0', '1']))
        && !s.contains(char::is_control)
}

// Keep response values, dynamic URLs, credentials and arbitrary server messages out of history.
fn record(
    app: &App,
    env: &str,
    id: i64,
    req: &Request,
    response: &Outcome,
    passed: bool,
) -> Result<i64> {
    let entry = Request {
        name: format!("提测 · 请求 #{id}"),
        method: req.method.clone(),
        url: "[redacted]".into(),
        ..Request::default()
    };
    let run = Run {
        request_id: Some(id),
        timestamp: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis() as i64,
        environment: Some(env.to_owned()),
        request: entry.clone(),
        sent: entry,
        response: Outcome {
            status: response.status,
            elapsed_ms: response.elapsed_ms,
            bytes: response.bytes,
            truncated: response.truncated,
            passed,
            error: response.error.as_ref().map(|_| "测试请求异常".to_owned()),
            body: "[redacted]".into(),
            ..Outcome::default()
        },
        ..Run::default()
    };
    app.store
        .record(&run)
        .context("请求已发送但历史写入失败，请先核对测试资源，勿自动重试")
}

fn result(steps: Vec<Value>, checks: Vec<Value>) -> Value {
    let status = ["cancelled", "failed", "blocked", "skipped"]
        .into_iter()
        .find(|s| steps.iter().any(|row| row["status"] == *s))
        .unwrap_or("passed");
    json!({"status":status,"passed":status=="passed","steps":steps,"checks":checks})
}

#[cfg(test)]
mod tests;

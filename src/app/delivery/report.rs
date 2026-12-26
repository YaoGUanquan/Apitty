use super::*;
use std::fmt::Write;

// Sharing is opt-in for fields, not raw transport bodies. Mask custom fields
// both in nested JSON and in flattened per-pointer assertion details.
fn masked(k: &str, mask: &[String]) -> bool {
    let key = k.to_ascii_lowercase();
    privacy::sensitive(&key)
        || matches!(
            key.as_str(),
            "email"
                | "phone"
                | "mobile"
                | "address"
                | "idcard"
                | "ssn"
                | "fullname"
                | "realname"
                | "身份证"
                | "手机号"
                | "姓名"
        )
        || mask.iter().any(|s| s.eq_ignore_ascii_case(k))
}
pub(super) fn redact(v: &mut Value, mask: &[String]) {
    redact_fields(v, mask, false);
}

// Metadata (case id, status, binding key) must remain addressable even if the
// payload has a field of the same name. Masks apply to values on the wire.
fn redact_fields(v: &mut Value, mask: &[String], payload: bool) {
    match v {
        Value::Object(map) => {
            let sensitive_path = map
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|s| s.split('/').any(|k| masked(k, mask)));
            for (k, field) in map {
                if payload && k.split('/').any(|p| masked(p, mask))
                    || !payload && privacy::sensitive(k) && k != "key"
                    || (sensitive_path && matches!(k.as_str(), "expected" | "actual"))
                {
                    *field = json!("[redacted]");
                } else if k == "body" && field.is_string() {
                    if let Ok(mut parsed) =
                        serde_json::from_str::<Value>(field.as_str().unwrap_or_default())
                    {
                        redact_fields(&mut parsed, mask, true);
                        *field = Value::String(parsed.to_string());
                    } else {
                        *field = json!("[redacted]");
                    }
                } else {
                    let data = payload
                        || matches!(
                            k.as_str(),
                            "query"
                                | "variables"
                                | "headers"
                                | "fields"
                                | "json_equals"
                                | "body"
                                | "actual"
                                | "expected"
                                | "examples"
                                | "example"
                                | "data"
                        );
                    redact_fields(field, mask, data);
                }
            }
        }
        Value::Array(arr) => arr.iter_mut().for_each(|x| redact_fields(x, mask, payload)),
        Value::String(s) => {
            let t = s.to_lowercase();
            if outputs::private_path(s)
                || [
                    "/users/",
                    "/home/",
                    "/private/",
                    "/tmp/",
                    "bearer ",
                    "password=",
                    "token=",
                    "api_key=",
                    "authorization:",
                    "set-cookie:",
                    "-----begin ",
                ]
                .iter()
                .any(|p| t.contains(p))
                || t.contains('@') && t.contains('.')
            {
                *s = "[redacted]".into();
            }
        }
        _ => {}
    }
}

pub(super) fn verdict(meta: &Value, rows: &[Value]) -> &'static str {
    if rows.iter().any(|v| v["status"] == "failed") {
        return "failed";
    }
    if rows.iter().any(|v| v["status"] == "pending") {
        return "pending";
    }
    if rows.is_empty()
        || rows.len() as i64 != meta["planned"].as_i64().unwrap_or_default()
        || rows
            .iter()
            .any(|v| v["status"] != "passed" || flag(v, "incomplete"))
        || !list(meta, "uncovered").is_empty()
    {
        return "incomplete";
    }
    "passed"
}

fn compare_rows(prior: &[Value], rows: &[Value], same_env: bool, rules: bool) -> Vec<Value> {
    let mut lookup: HashMap<_, _> = prior.iter().map(|r| (text(r, "id"), r)).collect();
    let mut changes = vec![];
    for r in rows {
        let id = text(r, "id");
        let before = lookup.remove(id);
        let (item, reason) = match before {
            None if rules => ("新增规则", ""),
            None => ("新增用例", ""),
            Some(_) if !same_env => ("不可比较", "测试环境不同"),
            Some(v) if flag(v, "incomplete") || flag(r, "incomplete") => ("未复测", "证据不完整"),
            Some(_) if !matches!(text(r, "status"), "failed" | "passed") => {
                ("未复测", "本次未完成")
            }
            Some(v) if !matches!(text(v, "status"), "failed" | "passed") => {
                ("不可比较", "基线未完成")
            }
            Some(v) if v["revision"].is_null() || v["revision"] != r["revision"] => {
                ("不可比较", "输入、模板或检查规则不同")
            }
            Some(v) if v["status"] == "failed" && r["status"] == "passed" => ("已修复", ""),
            Some(v) if v["status"] == "failed" => ("持续失败", ""),
            Some(_) if r["status"] == "failed" => ("新增失败", ""),
            _ => ("本次通过", ""),
        };
        let mut change =
            json!({"id":id,"before":before.map(|v|&v["status"]),"after":r["status"],"change":item});
        if !reason.is_empty() {
            change["reason"] = json!(reason);
        }
        if !rules && (r["kind"] == "security" || before.is_some_and(|v| v["kind"] == "security")) {
            let old = before
                .filter(|v| v["kind"] == "security")
                .map_or(&[][..], |v| list(v, "steps"));
            let new = if r["kind"] == "security" {
                list(r, "steps")
            } else {
                &[]
            };
            change["rules"] = json!(compare_rows(old, new, same_env, true));
        }
        changes.push(change);
    }
    for v in prior.iter().filter(|v| lookup.contains_key(text(v, "id"))) {
        let mut change = json!({"id":v["id"],"before":v["status"],"change":"未复测","reason":"本次没有对应结果"});
        if !rules && v["kind"] == "security" {
            change["rules"] = json!(compare_rows(list(v, "steps"), &[], same_env, true));
        }
        changes.push(change);
    }
    changes
}

fn diff(app: &App, m: &Value, rows: &[Value], baseline: i64) -> Result<Value> {
    let old = archive::load(app, baseline)?;
    if old["state"] == "expired" {
        return Ok(json!({"baseline":baseline,"expired":true}));
    }
    let prior = archive::rows(app, baseline)?;
    let changes = compare_rows(&prior, rows, m["environment"] == old["environment"], false);
    let scope_changed = m["scope"] != old["scope"]
        || changes
            .iter()
            .any(|c| c["before"].is_null() || c["after"].is_null());
    Ok(
        json!({"baseline":baseline,"build":old["build"],"environment":old["environment"],
              "scope":old["scope"],"scope_changed":scope_changed,"changes":changes}),
    )
}

fn summary(app: &App, m: &Value, rows: &[Value], baseline: Option<i64>) -> Result<Value> {
    let mut data = m.clone();
    data.as_object_mut().unwrap().remove("manifest");
    let mut counts =
        json!({"passed":0,"failed":0,"pending":0,"cancelled":0,"skipped":0,"blocked":0});
    let mut issues = vec![];
    for row in rows {
        let k = text(row, "status");
        counts[k] = json!(counts[k].as_i64().unwrap_or(0) + 1);
        if k != "passed" || flag(row, "incomplete") {
            issues.push(json!({"id":row["id"],"status":k,"run_id":row["run_id"],"steps":list(row,"steps").iter().filter_map(|s|s["run_id"].as_i64()).collect::<Vec<_>>() }));
        }
    }
    counts["unexecuted"] =
        json!((m["planned"].as_i64().unwrap_or_default() - rows.len() as i64).max(0));
    if counts["unexecuted"] != 0 {
        let recorded: HashSet<_> = rows.iter().map(|r| text(r, "id")).collect();
        data["unexecuted"] = json!(
            list(m, "manifest")
                .iter()
                .filter(|r| !recorded.contains(text(r, "id")))
                .collect::<Vec<_>>()
        );
    }
    data["counts"] = counts;
    data["completed"] = json!(rows.len());
    data["attention"] = json!(issues);
    data["evidence_complete"] = json!(
        rows.len() as i64 == m["planned"].as_i64().unwrap_or(-1)
            && !rows.iter().any(|r| flag(r, "incomplete"))
    );
    data["delivery_complete"] = json!(
        matches!(
            text(m, "state"),
            "passed" | "failed" | "pending" | "incomplete"
        ) && !flag(m, "export_stale")
            && list(m, "export_errors").is_empty()
            && flag(&data, "evidence_complete")
    );
    data["passed"] = json!(data["state"] == "passed" && flag(&data, "delivery_complete"));
    if let Some(id) = baseline.or(m["baseline"].as_i64()) {
        data["comparison"] = diff(app, m, rows, id)?;
    }
    Ok(data)
}

pub(super) fn view(app: &App, a: &Value) -> Result<Value> {
    let id = archive::id(app, a)?;
    let m = archive::load(app, id)?;
    let mut rows = archive::rows(app, id)?;
    archive::mark_history(app, &mut rows)?;
    let mut data = summary(app, &m, &rows, a["baseline"].as_i64())?;
    if text(a, "status") == "unexecuted" {
        rows = list(&data, "unexecuted").to_vec();
        for row in &mut rows {
            row["status"] = json!("unexecuted");
        }
    }
    let offset = a["offset"].as_u64().unwrap_or_default() as usize;
    let limit = a["limit"].as_u64().unwrap_or(20).clamp(1, 50) as usize;
    let filtered: Vec<&Value> = rows
        .iter()
        .filter(|row| {
            [("case_id", "id"), ("status", "status")]
                .iter()
                .all(|(k, j)| text(a, k).is_empty() || text(a, k) == text(row, j))
        })
        .collect();
    let items: Vec<_> = filtered.iter().skip(offset).take(limit).collect();
    data["next_offset"] =
        json!((offset + items.len() < filtered.len()).then_some(offset + items.len()));
    data["results"] = json!(items);
    if flag(a, "markdown") {
        data["markdown"] = json!(markdown(&data, false));
    }
    Ok(data)
}

fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_punctuation() && !matches!(c, '/' | '.' | ':' | '-' | '_' | ' ') {
            out.push('\\');
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}
fn pretty(v: &Value) -> String {
    escape(
        &v.as_str()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| v.to_string()),
    )
}
fn markdown(data: &Value, doc: bool) -> String {
    let mut out = String::new();
    let title = if doc { "接口说明" } else { "提测报告" };
    let _ = writeln!(
        out,
        "# {title} · {}\n\n版本：{} · 环境：{} · 执行：{} · 报告 #{}\n",
        pretty(if data["plan_name"].is_string() {
            &data["plan_name"]
        } else {
            data.get("plan")
                .filter(|p| p.as_str().is_some_and(|s| !s.is_empty()))
                .unwrap_or(&data["execution"])
        }),
        pretty(&data["build"]),
        pretty(&data["environment"]),
        pretty(&data["execution"]),
        data["report_id"]
    );
    if !doc {
        let _ = writeln!(
            out,
            "## QA 摘要\n\n测试结论：{} · 范围：{} · 计划 {} 项\n",
            pretty(&data["state"]),
            pretty(&data["scope"]),
            data["planned"]
        );
        for (k, label) in [
            ("passed", "通过"),
            ("failed", "失败"),
            ("pending", "待人工"),
            ("skipped", "跳过"),
            ("blocked", "阻塞"),
            ("cancelled", "取消"),
            ("unexecuted", "未执行"),
        ] {
            let _ = write!(out, "{label} {}　", data["counts"][k]);
        }
        let _ = writeln!(
            out,
            "\n\n证据完整：{} · 未覆盖：{}\n",
            data["evidence_complete"],
            pretty(&data["uncovered"])
        );
        for case in list(data, "unexecuted") {
            let _ = writeln!(
                out,
                "- 未执行：{} · {}",
                pretty(&case["id"]),
                pretty(&case["name"])
            );
        }
        if let Some(diff) = data.get("comparison") {
            let _ = writeln!(out, "## 基线对比 · #{}\n", diff["baseline"]);
            if flag(diff, "expired") {
                out.push_str("基线证据过期，无法比较。\n");
            }
            if flag(diff, "scope_changed") {
                let _ = writeln!(
                    out,
                    "执行范围有变化：{} → {}，请核对增减项。\n",
                    pretty(&diff["scope"]),
                    pretty(&data["scope"])
                );
            }
            for change in list(diff, "changes") {
                for (prefix, item) in std::iter::once(("-", change))
                    .chain(list(change, "rules").iter().map(|r| ("  - 规则", r)))
                {
                    let _ = write!(
                        out,
                        "{prefix} {}：{}",
                        pretty(&item["id"]),
                        pretty(&item["change"])
                    );
                    if let Some(reason) = item.get("reason") {
                        let _ = write!(out, "（{}）", pretty(reason));
                    }
                    out.push('\n');
                }
            }
        }
        if !list(data, "related").is_empty() {
            out.push_str("\n## 关联的独立测试结果（不计入功能通过数）\n\n");
        }
        for item in list(data, "related") {
            let _ = writeln!(out, "- {}：{}", pretty(&item["kind"]), pretty(item));
        }
        out.push_str("\n## 开发复核与复测\n\n仅验证所列样例；建议需人工核实。用本次报告编号作为基线，选择失败复测。\n");
    }
    for r in list(data, "results") {
        if doc && r["kind"] != "request" {
            continue;
        }
        let _ = writeln!(out, "\n### {} · {}\n", pretty(&r["id"]), pretty(&r["name"]));
        for (k, label) in [
            ("method", "方法"),
            ("endpoint", "接口"),
            ("description", "说明"),
            ("parameter_docs", "参数"),
            ("input", "输入"),
            ("http_status", "状态码"),
            ("response", "返回摘要"),
            ("expected", "预期"),
            ("contract", "接口契约"),
        ] {
            if !r[k].is_null() && r[k] != "" {
                let _ = writeln!(out, "- {label}：{}", pretty(&r[k]));
            }
        }
        if doc {
            if list(r, "checks").is_empty() {
                out.push_str("- 响应契约：待补充\n");
            }
            for check in list(r, "checks") {
                let _ = writeln!(
                    out,
                    "- {} {}：预期 {}，本次样例 {}",
                    pretty(&check["label"]),
                    pretty(&check["path"]),
                    pretty(&check["expected"]),
                    pretty(&check["actual"])
                );
            }
            continue;
        }
        for (k, label) in [
            ("kind", "类别"),
            ("status", "结果"),
            ("run_id", "运行编号"),
            ("elapsed_ms", "耗时 ms"),
            ("precondition", "前置条件"),
            ("instructions", "复现步骤"),
            ("steps", "场景步骤"),
            ("reason", "原因"),
            ("reviews", "人工记录"),
            ("limitation", "验证边界"),
            ("unverified", "未验证项"),
            ("suggestion", "处理建议（待验证）"),
        ] {
            if !r[k].is_null() {
                let _ = writeln!(out, "- {label}：{}", pretty(&r[k]));
            }
        }
        for check in list(r, "checks") {
            let _ = writeln!(
                out,
                "- {} {} {}：期望 {}，实际 {}",
                if flag(check, "passed") {
                    "通过"
                } else {
                    "未通过"
                },
                pretty(&check["label"]),
                pretty(&check["path"]),
                pretty(&check["expected"]),
                pretty(&check["actual"])
            );
        }
    }
    out
}

fn shared(app: &App, m: &Value, rows: &[Value]) -> Result<Value> {
    let mut data = summary(app, m, rows, None)?;
    for k in [
        "paths",
        "files",
        "export_errors",
        "export_stale",
        "delivery_complete",
        "passed",
        "pinned",
        "cancel_requested",
    ] {
        data.as_object_mut().unwrap().remove(k);
    }
    data["results"] = json!(rows);
    redact(&mut data, &archive::policy(app)?.mask);
    Ok(data)
}

pub(super) fn write_files(
    app: &App,
    m: &mut Value,
    rows: &[Value],
    formats: &[&str],
    paths: &Value,
) -> Result<()> {
    let data = shared(app, m, rows)?;
    publish_files(app, m, &data, formats, paths)
}

fn publish_files(
    app: &App,
    m: &mut Value,
    data: &Value,
    formats: &[&str],
    paths: &Value,
) -> Result<()> {
    let id = number(m, "report_id")?;
    let mut files = list(m, "files").to_vec();
    let mut errors = list(m, "export_errors").to_vec();
    for &fmt in formats {
        errors.retain(|v| v["format"] != fmt);
        let saved = (|| -> Result<Value> {
            let bytes = match fmt {
                "json" | "evidence" => serde_json::to_vec_pretty(data)?,
                "md" => markdown(data, false).into_bytes(),
                "docs" if m["contract"].is_object() => contracts::document(
                    app,
                    text(&m["contract"], "source"),
                    number(&m["contract"], "version")?,
                )?
                .into_bytes(),
                "docs" => markdown(data, true).into_bytes(),
                _ => bail!("不支持的导出格式"),
            };
            let (category, ext) = match fmt {
                "docs" => ("docs", "md"),
                "md" => ("reports", "md"),
                _ => ("reports", "json"),
            };
            let mut file =
                outputs::save_at(app, paths, category, &format!("qa-{id}-{fmt}"), ext, &bytes)?;
            file["format"] = json!(fmt);
            Ok(file)
        })();
        match saved {
            Ok(file) => {
                files.retain(|v| v["format"] != fmt);
                files.push(file)
            }
            Err(e) => errors.push(json!({"format":fmt,"error":e.to_string()})),
        }
    }
    m["files"] = json!(files);
    m["export_errors"] = json!(errors);
    if formats.contains(&"md") && formats.contains(&"json") {
        m["export_stale"] = json!(false);
    }
    Ok(())
}

pub(super) fn export(app: &App, a: &Value) -> Result<Value> {
    let _guard = archive::lease(app)?;
    let id = number(a, "report_id")?;
    let mut m = archive::load(app, id)?;
    ensure!(
        !matches!(text(&m, "state"), "running" | "expired"),
        "执行未结束或证据已过期"
    );
    let paths = outputs::preview(app)?;
    let rows = archive::rows(app, id)?;
    let evidence = list(a, "formats").iter().any(|f| f == "evidence");
    let data = shared(app, &m, &rows)?;
    let confirm = fingerprint(&(id, &paths, &a["formats"], &data));
    if flag(a, "preview") {
        let mut preview = json!({"paths":paths,"confirm":confirm,"changed":paths!=m["paths"]});
        if evidence {
            preview["evidence"] = data;
        }
        return Ok(preview);
    }
    ensure!(
        (!evidence && paths == m["paths"] && a.get("confirm").is_none()) || a["confirm"] == confirm,
        "请先预览并确认，保存位置或报告内容可能已变化"
    );
    let mut formats = vec![];
    for item in list(a, "formats") {
        let f = item.as_str().context("请选择格式")?;
        ensure!(
            matches!(f, "md" | "json" | "docs" | "evidence") && !formats.contains(&f),
            "未知或重复的格式"
        );
        formats.push(f);
    }
    if formats.is_empty() {
        formats.extend(["md", "json"]);
        if flag(&m, "documents") {
            formats.push("docs");
        }
    }
    publish_files(app, &mut m, &data, &formats, &paths)?;
    m["paths"] = paths;
    archive::update(app, id, text(&m, "state"), &m)?;
    view(app, a)
}

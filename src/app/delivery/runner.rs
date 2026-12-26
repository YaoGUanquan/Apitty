use super::*;

fn replay(app: &App, key: &str, stamp: &str) -> Result<Option<Value>> {
    let found: Option<(i64, String)> = app
        .store
        .db()?
        .query_row(
            "SELECT id,stamp FROM deliveries WHERE execution=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((id, prior)) = found {
        ensure!(stamp == prior, "该执行编号已用于其他预览，请使用新编号");
        let mut reply = report::view(app, &json!({"report_id":id}))?;
        reply["replayed"] = json!(true);
        return Ok(Some(reply));
    }
    Ok(None)
}

pub(super) fn start(app: &App, a: Value, local: bool) -> Result<Value> {
    let key = required(&a, "execution")?;
    let stamp = required(&a, "confirm")?;
    if let Some(reply) = replay(app, key, stamp)? {
        return Ok(reply);
    }
    let guard = archive::lease(app)?;
    if let Some(reply) = replay(app, key, stamp)? {
        return Ok(reply);
    }
    let plan = plan::prepare(app, &a)?;
    ensure!(
        plan.view["confirm"] == stamp,
        "计划、环境、契约或保存设置有变化，请重新预览"
    );
    ensure!(
        flag(&plan.view, "can_run"),
        "测试环境未配置或没有选中的用例"
    );
    ensure!(
        list(&plan.view, "writes").is_empty() || flag(&a, "allow_writes"),
        "计划包含写操作，需要明确允许"
    );
    let mut meta = plan.view.clone();
    for k in [
        "selection",
        "changes",
        "confirm",
        "can_run",
        "writes",
        "blocked",
    ] {
        meta.as_object_mut().unwrap().remove(k);
    }
    meta["created_ms"] = json!(now());
    // A crash can leave no evidence row for the remaining cases. Retain their
    // labels without storing the full preview or any transport inputs.
    meta["manifest"] = json!(
        plan.cases
            .iter()
            .map(|c| { json!({"id":c["id"],"kind":c["kind"],"name":c["name"]}) })
            .collect::<Vec<_>>()
    );
    meta["origin"] = json!(if local { "工作台" } else { "MCP / 助手" });
    meta["related"] = json!(plan.related);
    let id = archive::insert(app, &meta, stamp)?;
    let worker = App {
        store: app.store.clone(),
        data: app.data.clone(),
        load: Default::default(),
        assistant: Default::default(),
        allowed: app.allowed.clone(),
        client: app.client.clone(),
    };
    let wait = flag(&a, "wait");
    let task = move || {
        let _lease = guard;
        if let Err(e) = run(&worker, id, &mut meta, plan, &a) {
            meta["error"] = json!(e.to_string().chars().take(300).collect::<String>());
            meta["incomplete"] = json!(true);
            archive::update(&worker, id, "interrupted", &meta)?;
        }
        Ok::<(), anyhow::Error>(())
    };
    if wait {
        task()?;
    } else {
        std::thread::Builder::new()
            .name("qa-delivery".into())
            .spawn(task)
            .context("无法启动提测，请查阅执行记录")?;
    }
    report::view(app, &json!({"report_id":id}))
}

fn run(app: &App, id: i64, meta: &mut Value, plan: plan::Plan, a: &Value) -> Result<()> {
    let env = required(a, "environment")?;
    if let Some(update) = plan.docs.get("update") {
        let applied = contracts::call(app, "contract_apply", update.clone())?;
        ensure!(
            applied["version"] == meta["contract"]["version"],
            "契约版本变化，请核对文档"
        );
    }
    let cancelled = || archive::cancelled(app, id);
    let rules = archive::policy(app)?;
    let mut results = vec![];
    let mut status = HashMap::new();
    let mut stopped = false;
    for (index, case) in plan.cases.iter().enumerate() {
        let info = &case["approved_preview"];
        let dependency = list(case, "depends_on")
            .iter()
            .find(|k| status.get(k.as_str().unwrap_or_default()) != Some(&"passed"));
        stopped |= cancelled();
        let outcome = if stopped {
            Ok(json!({"status":"cancelled","reason":"用户取消，未执行"}))
        } else if let Some(dep) = dependency {
            Ok(json!({"status":"blocked","reason":format!("前置用例 {dep} 未通过")}))
        } else if !list(info, "blocked").is_empty() {
            Ok(json!({"status":"blocked","reason":info["blocked"]}))
        } else {
            match text(case, "kind") {
                "manual" => Ok(json!({"status":"pending","manual_ready":true})),
                "scenario" | "security" => scenarios::execute(app, case, env, &cancelled),
                _ => execute_request(app, case, env, a),
            }
        };
        let mut row = outcome.unwrap_or_else(
            |e| json!({"status":"blocked","reason":e.to_string(),"incomplete":true}),
        );
        for k in [
            "id",
            "name",
            "kind",
            "module",
            "priority",
            "precondition",
            "instructions",
            "expected",
            "owner",
            "tags",
            "depends_on",
            "request_id",
            "rule",
            "contract",
        ] {
            if let Some(v) = case.get(k) {
                row[k] = v.clone();
            }
        }
        row["selected_by"] = plan.view["selection"][index]["reason"].clone();
        row["revision"] = json!(fingerprint(&(case, &plan.inputs)));
        row["template_version"] = info
            .get("template")
            .or_else(|| info.get("versions"))
            .cloned()
            .unwrap_or_default();
        if row["endpoint"].is_null() {
            row["endpoint"] = json!(
                list(info, "targets")
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        if row["status"] == "failed" && row["suggestion"].is_null() {
            row["suggestion"] = json!(match text(case, "kind") {
                "manual" => "按复现步骤核对实际值与手工验收要求。",
                "scenario" => "查看首个失败步骤的断言与取值，核对后续依赖和清理结果。",
                _ if row["http_status"].is_null() => "先核对测试环境可用性、连接与超时设置。",
                _ if list(&row, "checks")
                    .first()
                    .is_some_and(|c| c["passed"] == false) =>
                    "核对路由、鉴权和约定的 HTTP 状态。",
                _ => "按失败字段路径核对响应类型、业务返回值和契约版本。",
            });
        }
        report::redact(&mut row, &rules.mask);
        archive::add(app, id, index, &mut row)?;
        status.insert(
            text(case, "id").to_string(),
            if row["status"] == "passed" && !flag(&row, "incomplete") {
                "passed"
            } else {
                "other"
            },
        );
        results.push(row);
    }
    meta["finished_ms"] = json!(now());
    let end = if stopped || cancelled() {
        "cancelled"
    } else {
        report::verdict(meta, &results)
    };
    meta["state"] = json!(end);
    meta["report_id"] = json!(id);
    if end != "cancelled" {
        let mut formats = vec![];
        if flag(meta, "reports") {
            formats.extend(["json", "md"]);
        }
        if flag(meta, "documents") {
            formats.push("docs");
        }
        let paths = meta["paths"].clone();
        report::write_files(app, meta, &results, &formats, &paths)?;
    }
    archive::update(app, id, end, meta)
}

fn execute_request(app: &App, c: &Value, env: &str, a: &Value) -> Result<Value> {
    let (job, vars) = plan::request(app, c, env, &a["variables"])?;
    let info = &c["approved_preview"];
    ensure!(
        info["template"] == fingerprint(&job.template)
            && info["inputs"] == fingerprint(&privacy::snapshot(&job.template, &vars))
            && info["targets"][0]
                == Url::parse(&job.rendered.url)?
                    .origin()
                    .ascii_serialization(),
        "请求发生变化，未执行"
    );
    let run = app.execute(job, &Some(env.into()), &vars)?;
    let r = &run.response;
    let sent = &run.sent;
    let url = Url::parse(&sent.url)?;
    let exp = &sent.expect;
    let mut checks = Vec::new();
    let mut pairs = vec![(
        "http",
        "",
        exp.status.map_or_else(|| json!("2xx"), |v| json!(v)),
        json!(r.status),
    )];
    if let Some(t) = exp.max_ms {
        pairs.push(("duration", "", json!(t), json!(r.elapsed_ms)));
    }
    if let Some(s) = &exp.contains {
        pairs.push(("contains", "", json!(s), json!(r.body.contains(s))));
    }
    let data = if exp.json_equals.is_empty() {
        None
    } else {
        serde_json::from_str::<Value>(&r.body).ok()
    };
    for (pointer, v) in &exp.json_equals {
        let actual = data
            .as_ref()
            .and_then(|d| d.pointer(pointer))
            .cloned()
            .unwrap_or(json!("[缺失]"));
        pairs.push(("business", pointer, v.clone(), actual));
    }
    for (idx, (rule, path, expected, actual)) in pairs.into_iter().enumerate() {
        let check = r.checks.get(idx);
        checks.push(json!({"rule":rule,"label":check.map(|c|&c.label),"passed":check.is_some_and(|c|c.passed),"path":path,"expected":expected,"actual":actual}));
    }
    if let Some(schema) = c.get("schema").filter(|s| !s.is_null()) {
        checks.extend(contracts::evaluate(schema, r));
    }
    let passed = r.passed && checks.iter().all(|check| check["passed"] == true);
    let body = sent
        .body
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let files = sent
        .files
        .iter()
        .map(|f| json!({"mime":f.mime,"size":f.size}))
        .collect::<Vec<_>>();
    let mut row = json!({"status":if passed{"passed"}else{"failed"},"run_id":run.id,"http_status":r.status,"elapsed_ms":r.elapsed_ms,
        "method":sent.method,"endpoint":url.path(),"reason":r.error,"checks":checks,"input":{"query":sent.query,"fields":sent.fields,"body":body,"files":files},
        "response":{"bytes":r.bytes,"media_type":r.headers.get("content-type"),"truncated":r.truncated,"masked":r.body.contains("[redacted]")},
        "incomplete":r.truncated || r.error.is_some(),"description":sent.description,"parameter_docs":sent.parameter_docs});
    if let Some(override_data) = c.get("variables") {
        row["input"]["variables"] = override_data.clone();
    }
    Ok(row)
}

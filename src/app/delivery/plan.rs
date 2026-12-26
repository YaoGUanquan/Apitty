use super::*;
use std::collections::BTreeSet;

pub(super) struct Plan {
    pub view: Value,
    pub cases: Vec<Value>,
    pub docs: Value,
    pub related: Vec<Value>,
    pub inputs: String,
}

fn validate(cases: &[Value]) -> Result<()> {
    ensure!(
        !cases.is_empty() && cases.len() <= 100,
        "每个计划需有 1–100 条用例"
    );
    let mut prior = HashSet::new();
    for case in cases {
        let id = required(case, "id")?;
        required(case, "name")?;
        ensure!(
            case.as_object()
                .is_some_and(|obj| obj.keys().all(|k| matches!(
                    k.as_str(),
                    "id" | "name"
                        | "kind"
                        | "module"
                        | "priority"
                        | "owner"
                        | "tags"
                        | "smoke"
                        | "confirmed"
                        | "depends_on"
                        | "precondition"
                        | "instructions"
                        | "expected"
                        | "request_id"
                        | "request"
                        | "query"
                        | "body"
                        | "expect"
                        | "variables"
                        | "steps"
                        | "rules"
                        | "origin"
                        | "schema"
                        | "contract"
                        | "rule"
                ))),
            "用例包含未声明的字段"
        );
        for key in [
            "id",
            "name",
            "module",
            "priority",
            "owner",
            "precondition",
            "instructions",
            "expected",
            "origin",
            "rule",
        ] {
            if let Some(val) = case.get(key) {
                ensure!(val.is_string(), "用例 {key} 应为文本");
                let mut safe = val.clone();
                report::redact(&mut safe, &[]);
                ensure!(safe == *val, "用例 {key} 中不能填写凭据、私有路径或邮箱");
            }
        }
        for key in ["tags", "rules"] {
            ensure!(
                case.get(key).is_none_or(|v| v
                    .as_array()
                    .is_some_and(|arr| arr.len() <= 100 && arr.iter().all(Value::is_string))),
                "{key} 应为字符串数组"
            );
        }
        ensure!(
            case.get("smoke").is_none_or(Value::is_boolean),
            "冒烟标记须为布尔值"
        );
        ensure!(case["id"] == id, "用例编号不能带首尾空格");
        if let Some(deps) = case.get("depends_on") {
            ensure!(
                deps.is_array()
                    && list(case, "depends_on")
                        .iter()
                        .all(|k| k.as_str().is_some_and(|k| prior.contains(k))),
                "{id} 的依赖必须引用排在前面的用例"
            );
        }
        ensure!(prior.insert(id), "用例编号重复：{id}");
        if let Some(vars) = case.get("variables") {
            privacy::validate_variables(&parse(vars.clone())?, true)?;
        }
        ensure!(
            case.get("confirmed").is_none_or(Value::is_boolean),
            "用例确认状态无效"
        );
        match text(case, "kind") {
            "request" => {
                ensure!(
                    case["request_id"].as_i64().is_some_and(|id| id > 0)
                        ^ case["request"].is_object(),
                    "请为 {id} 选择一个请求或内联模板"
                );
                if case["request"].is_object() {
                    let mut req: Request = parse(case["request"].clone())?;
                    privacy::normalize(&mut req)?;
                }
                if case.get("expect").is_some() {
                    let _: Expectations = parse(case["expect"].clone())?;
                }
            }
            "manual" => ensure!(
                !text(case, "expected").is_empty(),
                "手工用例 {id} 需要预期结果"
            ),
            "scenario" => ensure!(!list(case, "steps").is_empty(), "请配置场景步骤"),
            "security" => ensure!(
                !list(case, "rules").is_empty(),
                "请选择本机已登记的安全规则"
            ),
            _ => bail!("未知用例类型"),
        }
    }
    Ok(())
}

pub(super) fn manage(app: &App, name: &str, a: &Value) -> Result<Value> {
    if name == "qa_list_plans" {
        return Ok(json!({"plans":app.store.revisions("qa",a["plan"].as_str())?}));
    }
    if name == "qa_import_plan" {
        let p = &a["data"];
        validate(list(p, "cases"))?;
        let mut missing = Vec::new();
        for c in list(p, "cases") {
            for item in std::iter::once(c).chain(list(c, "steps")) {
                if let Some(id) = item["request_id"].as_i64()
                    && app.store.get_request(id).is_err()
                {
                    missing.push(format!("请求 #{id}"))
                }
            }
            if text(c, "kind") == "security" {
                missing.push("安全规则需在本机重新核对授权".into());
            }
        }
        if let Some(env) = p["environment"].as_str()
            && !env.is_empty()
            && app.store.get_env(env).is_err()
        {
            missing.push(format!("环境 {env}"));
        }
        if let Some(source) = p["contract"]["source"].as_str()
            && app
                .store
                .revision("contract", source, p["contract"]["version"].as_i64())
                .is_err()
        {
            missing.push("契约版本缺失".into());
        }
        return Ok(
            json!({"plan":p,"missing":missing,"warning":"保存前核对本机编号、目标和已遮盖字段"}),
        );
    }
    let key = required(a, "plan")?;
    if name == "qa_save_plan" {
        let cases = list(a, "cases");
        validate(cases)?;
        let saved = templates(app, cases, false)?;
        // Validate the effective request before persisting overrides. Missing references
        // in imported plans can be inspected but must be resolved before saving.
        for case in cases.iter().filter(|c| c["kind"] == "request") {
            let mut template = template(app, case, Some(&saved))?;
            privacy::normalize(&mut template)?;
            http::validate_template(&template)?;
        }
        ensure!(
            a.as_object().is_some_and(|obj| obj.keys().all(|k| matches!(
                k.as_str(),
                "name" | "plan" | "base_version" | "cases" | "environment" | "build" | "contract"
            ))),
            "请勿将运行参数保存到计划"
        );
        ensure!(a["contract"]["update"].is_null(), "计划只绑定已保存的契约");
        let version = app.store.put_revision(
            "qa",
            key,
            a["base_version"].as_i64().context("需要 base_version")?,
            a,
        )?;
        return Ok(json!({"plan":key,"version":version}));
    }
    let (v, mut plan) = app.store.revision("qa", key, a["version"].as_i64())?;
    plan["version"] = json!(v);
    if name == "qa_get_plan" {
        return Ok(plan);
    }
    let rules = archive::policy(app)?;
    report::redact(&mut plan, &rules.mask);
    let file = if flag(a, "save") {
        outputs::save(
            app,
            "cases",
            &format!("plan-{}-v{v}", fingerprint(&key)),
            "json",
            &serde_json::to_vec_pretty(&plan)?,
        )?
    } else {
        Value::Null
    };
    Ok(json!({"data":plan,"file":file}))
}

type Templates = HashMap<i64, Result<Request>>;

fn templates(app: &App, cases: &[Value], preview: bool) -> Result<Templates> {
    let mut seen = HashSet::new();
    let ids: Vec<_> = cases
        .iter()
        .filter(|c| c["kind"] == "request" && (!preview || c["confirmed"] != false))
        .filter_map(|c| c["request_id"].as_i64())
        .filter(|id| seen.insert(*id))
        .collect();
    if ids.is_empty() {
        return Ok(Templates::new());
    }
    match app.store.get_requests(&ids) {
        Ok(rows) => Ok(rows.into_iter().map(|r| (r.id, Ok(r.request))).collect()),
        // get_requests is all-or-nothing. A deleted template must block only
        // its own cases during preview, but still prevent saving the plan.
        Err(_) if preview => Ok(ids
            .into_iter()
            .map(|id| (id, app.store.get_request(id).map(|r| r.request)))
            .collect()),
        Err(e) => Err(e),
    }
}

fn template(app: &App, case: &Value, saved: Option<&Templates>) -> Result<Request> {
    let id = case["request_id"].as_i64();
    let inline = case
        .get("request")
        .filter(|x| x.is_object())
        .cloned()
        .map(parse)
        .transpose()?;
    let mut req = if let (Some(saved), Some(id), None) = (saved, id, &inline) {
        saved
            .get(&id)
            .context("缺少请求模板")?
            .as_ref()
            .map_err(|e| anyhow!("{e}"))?
            .clone()
    } else {
        app.resolve(id, inline)?
    };
    if let Some(expect) = case.get("expect") {
        req.expect = parse(expect.clone())?;
    }
    if let Some(q) = case.get("query") {
        req.query.extend(parse::<Variables>(q.clone())?);
    }
    if let Some(body) = case.get("body") {
        req.body = Some(body.as_str().context("请求体需要字符串")?.to_owned());
    }
    Ok(req)
}

pub(super) fn request(
    app: &App,
    case: &Value,
    env: &str,
    vars: &Value,
) -> Result<(Prepared, Variables)> {
    // Execution always rechecks the current template and environment.
    let req = template(app, case, None)?;
    let variables = if vars.is_null() {
        Variables::new()
    } else {
        parse(vars.clone())?
    };
    let vars = app.variables(&Some(env.into()), overrides(case, variables)?)?;
    Ok((app.prepare(case["request_id"].as_i64(), req, &vars)?, vars))
}

fn overrides(case: &Value, mut variables: Variables) -> Result<Variables> {
    if let Some(v) = case.get("variables") {
        variables.extend(parse::<Variables>(v.clone())?);
    }
    Ok(variables)
}

fn inspect(
    app: &App,
    c: &Value,
    env: &str,
    a: &Value,
    saved: &Templates,
    environment: Option<&Environment>,
    runtime: &Variables,
) -> Result<Value> {
    if c["confirmed"] == false {
        bail!("用例预期待确认")
    }
    match text(c, "kind") {
        "manual" => Ok(json!({"count":0})),
        "security" if !flag(a, "security") => bail!("未显式启用安全回归"),
        "scenario" | "security" => scenarios::preview(app, c, env),
        _ => {
            let req = template(app, c, Some(saved))?;
            let overrides = overrides(c, runtime.clone())?;
            privacy::validate_variables(&overrides, false)?;
            let mut vars = environment.context("环境不存在")?.variables.clone();
            vars.extend(overrides);
            let job = app.prepare(c["request_id"].as_i64(), req, &vars)?;
            let method = job.rendered.method.as_str();
            let target = Url::parse(&job.rendered.url)?
                .origin()
                .ascii_serialization();
            let writes = if matches!(method, "GET" | "HEAD" | "OPTIONS") {
                vec![]
            } else {
                vec![method]
            };
            Ok(
                json!({"targets":[target],"count":1,"method":method,"writes":writes,"template":fingerprint(&job.template),"inputs":fingerprint(&privacy::snapshot(&job.template,&vars))}),
            )
        }
    }
}

pub(super) fn prepare(app: &App, a: &Value) -> Result<Plan> {
    ensure!(
        a.as_object().is_some_and(|obj| obj.keys().all(|k| matches!(
            k.as_str(),
            "plan"
                | "version"
                | "environment"
                | "build"
                | "execution"
                | "request_id"
                | "contract"
                | "scope"
                | "include"
                | "changed"
                | "baseline"
                | "variables"
                | "related"
                | "security"
                | "documents"
                | "reports"
                | "confirm"
                | "allow_writes"
                | "wait"
        ))),
        "存在未识别的提测参数"
    );
    for key in ["include", "changed", "related"] {
        ensure!(
            a.get(key)
                .is_none_or(|v| v.as_array().is_some_and(|arr| arr.len() <= 100)),
            "{key} 须为数组，最多 100 项"
        );
    }
    ensure!(
        a.get("include")
            .is_none_or(|v| v.as_array().is_some_and(|arr| !arr.is_empty())),
        "请至少选择一个用例"
    );
    for key in ["security", "documents", "reports", "allow_writes", "wait"] {
        ensure!(a.get(key).is_none_or(Value::is_boolean), "{key} 须为布尔值");
    }
    for key in ["version", "baseline", "request_id"] {
        if a.get(key).is_some() {
            number(a, key)?;
        }
    }
    for key in ["plan", "scope"] {
        if a.get(key).is_some() {
            required(a, key)?;
        }
    }
    ensure!(
        a.get("contract").is_none_or(Value::is_object),
        "contract 必须是对象"
    );
    let env = required(a, "environment")?;
    let execution = required(a, "execution")?;
    let build = required(a, "build")?;
    let scope = a["scope"].as_str().unwrap_or("all");
    ensure!(
        matches!(scope, "all" | "smoke" | "changed" | "failed"),
        "测试范围无效"
    );
    let previous = if a["baseline"].is_null() {
        Value::Null
    } else {
        archive::snapshot(app, number(a, "baseline")?)?
    };
    ensure!(
        !matches!(text(&previous, "state"), "running" | "expired"),
        "基线尚未结束或证据已过期"
    );
    if scope == "failed" {
        ensure!(
            !previous.is_null() && previous["state"] != "running",
            "复测需要已结束的基线"
        );
    }
    let key = a["plan"]
        .as_str()
        .or_else(|| {
            (scope == "failed" && a["request_id"].is_null())
                .then(|| previous["plan"].as_str())
                .flatten()
        })
        .unwrap_or("");
    let (version, p) = if key.is_empty() {
        (0, Value::Null)
    } else {
        let ver = a["version"].as_i64().or_else(|| {
            (scope == "failed" && key == text(&previous, "plan"))
                .then(|| previous["version"].as_i64())
                .flatten()
        });
        app.store.revision("qa", key, ver)?
    };
    let mut cases = list(&p, "cases").to_vec();
    let req = a["request_id"].as_i64().or_else(|| {
        (scope == "failed" && key.is_empty())
            .then(|| previous["request_id"].as_i64())
            .flatten()
    });
    let mut saved = Templates::new();
    if let Some(id) = req {
        ensure!(key.is_empty(), "单接口和计划只能选一项");
        let r = app.store.get_request(id)?;
        cases.push(json!({"kind":"request","request_id":id,"id":format!("request-{id}"),"name":if r.request.name.is_empty(){format!("请求 {id}")}else{r.request.name.clone()}}));
        saved.insert(id, Ok(r.request));
    }
    // A staged update can advance the contract without rewriting the saved plan.
    // Reuse the revision actually tested, never replay the update on a retry.
    let reuse_contract = scope == "failed"
        && a.get("contract").is_none()
        && key == text(&previous, "plan")
        && previous["version"] == version
        && previous["request_id"].as_i64() == req
        && previous["contract"].is_object();
    let mut contract = a
        .get("contract")
        .or_else(|| reuse_contract.then_some(&previous["contract"]))
        .or_else(|| p.get("contract"))
        .cloned()
        .unwrap_or_default();
    if contract["update"].is_object() && contract["update"].get("source").is_none() {
        contract["update"]["source"] = contract["source"].clone();
    }
    let mut doc = Value::Null;
    let mut uncovered = Vec::new();
    let mut changes = Value::Null;
    if contract.is_object() {
        let source = required(&contract, "source")?;
        let data = contracts::call(app, "contract_plan", contract.clone())?;
        doc = json!({"source":source,"version":data["version"]});
        if let Some(update) = contract.get("update") {
            ensure!(text(update, "source") == source, "更新来源和契约不符");
            let preview = contracts::call(app, "contract_preview", update.clone())?;
            ensure!(
                preview["version"] == data["version"],
                "契约已变化，请重新预览"
            );
            changes = json!({"changes":preview["changes"],"warnings":preview["warnings"],"base_version":preview["base_version"]});
        }
        uncovered.extend_from_slice(list(&data, "uncovered"));
        let refresh = contract.get("update").is_some() || reuse_contract;
        for binding in cases
            .iter()
            .map(|case| &case["contract"])
            .filter(|v| !v.is_null())
        {
            ensure!(
                binding["source"] == source,
                "用例契约来源不一致，请重新核对计划"
            );
            ensure!(
                refresh || binding["version"] == data["version"],
                "用例契约版本不一致，请重新核对计划"
            );
        }
        if !key.is_empty() && refresh {
            let refreshed: HashMap<_, _> = list(&data, "cases")
                .iter()
                .map(|c| (text(c, "id"), c))
                .collect();
            for case in &mut cases {
                if case["contract"]["source"] == source
                    && case["contract"]["version"] != data["version"]
                {
                    let current = refreshed
                        .get(text(case, "id"))
                        .context("新契约中找不到原计划用例，请先核对计划")?;
                    case["schema"] = current["schema"].clone();
                    case["contract"] = current["contract"].clone();
                    if current["confirmed"] != true {
                        case["confirmed"] = json!(false);
                    }
                }
            }
        }
        if key.is_empty() && req.is_none() {
            cases.extend_from_slice(list(&data, "cases"));
        }
    }
    if !cases.is_empty() {
        validate(&cases)?;
    }
    ensure!(
        !cases.is_empty() || !doc.is_null(),
        "需要计划、已保存的请求或契约"
    );
    // Unselected failures appear in `uncovered`, part of the preview fingerprint.
    // Their order must be identical when another process confirms the run.
    let failed: BTreeSet<String> = if scope == "failed" {
        archive::rows(app, number(a, "baseline")?)?
            .into_iter()
            .filter(|c| c["status"] == "failed")
            .map(|c| text(&c, "id").to_owned())
            .collect()
    } else {
        BTreeSet::new()
    };
    let changed = list(a, "changed");
    let catalog = if !changed.is_empty() && cases.iter().any(|c| c["kind"] == "security") {
        scenarios::call(app, "scenario_catalog", json!({"environment":env}), false)?
    } else {
        Value::Null
    };
    let policies: HashMap<_, _> = list(&catalog, "rules")
        .iter()
        .map(|r| (text(r, "id"), &r["request_id"]))
        .collect();
    let affected = |c: &Value, id: &Value| {
        std::iter::once(c)
            .chain(list(c, "steps"))
            .any(|t| t["request_id"] == *id)
            || list(c, "rules").iter().any(|rule| {
                rule.as_str()
                    .and_then(|k| policies.get(k))
                    .is_some_and(|req| *req == id)
            })
    };
    let include = list(a, "include");
    let include_keys = include
        .iter()
        .map(|k| k.as_str().context("用例编号无效"))
        .collect::<Result<HashSet<_>>>()?;
    let available: HashSet<_> = cases.iter().map(|c| text(c, "id")).collect();
    for k in &include_keys {
        ensure!(available.contains(k), "选中的用例不存在");
    }
    let mut chosen = HashMap::new();
    for c in &cases {
        if !include_keys.is_empty() && !include_keys.contains(text(c, "id")) {
            continue;
        }
        let reason = match scope {
            "all" => "计划范围",
            "smoke" if flag(c, "smoke") => "冒烟标记",
            "failed" if failed.contains(text(c, "id")) => "基线失败",
            "changed" if changed.iter().any(|id| affected(c, id)) => "关联变更接口",
            _ => continue,
        };
        chosen.insert(text(c, "id").to_owned(), reason);
    }
    for c in cases.iter().rev() {
        if chosen.contains_key(text(c, "id")) {
            for dep in list(c, "depends_on") {
                chosen
                    .entry(dep.as_str().context("依赖编号无效")?.to_owned())
                    .or_insert("必要前置");
            }
        }
    }
    cases.retain(|c| chosen.contains_key(text(c, "id")));
    for id in changed {
        ensure!(id.as_i64().is_some_and(|id| id > 0), "变更接口编号无效");
        if !cases.iter().any(|c| affected(c, id)) {
            uncovered.push(id.clone());
        }
    }
    for id in &failed {
        if !chosen.contains_key(id) {
            uncovered.push(json!(id));
        }
    }
    if req.is_none() {
        saved = templates(app, &cases, true)?;
    }
    let env_data = app.store.get_env(env);
    let vars: Variables = a
        .get("variables")
        .cloned()
        .map(parse)
        .transpose()?
        .unwrap_or_default();
    privacy::validate_variables(&vars, false)?;
    let mut selection = Vec::new();
    let mut blocked = Vec::new();
    let mut writes = Vec::new();
    let mut count = 0;
    if env_data.is_err() {
        blocked.push(json!({"reason":"测试环境未配置"}));
    }
    if cases.is_empty() {
        blocked.push(json!({"reason":"没有符合条件的用例"}));
    }
    for c in &mut cases {
        let id = text(c, "id").to_owned();
        let info = inspect(app, c, env, a, &saved, env_data.as_ref().ok(), &vars)
            .unwrap_or_else(|e| json!({"blocked":[e.to_string()]}));
        count += info["count"].as_u64().unwrap_or_default();
        if !list(&info, "writes").is_empty() {
            writes.push(json!({"id":id,"operations":info["writes"]}));
        }
        if !list(&info, "blocked").is_empty() {
            blocked.push(json!({"id":id,"reason":info["blocked"]}));
        }
        selection.push(json!({"id":id,"name":c["name"],"kind":c["kind"],"reason":chosen.get(&id),"details":info}));
        c["approved_preview"] = info;
    }
    ensure!(count <= 250, "本次计划超过 250 个请求，请拆分");
    let mut related = Vec::new();
    ensure!(list(a, "related").len() <= 10, "最多关联 10 份外部测试结果");
    for id in list(a, "related") {
        let mut r = app.store.get_report(id.as_i64().context("报告编号无效")?)?;
        for k in ["results", "files", "lines", "samples"] {
            if let Some(obj) = r.as_object_mut() {
                obj.remove(k);
            }
        }
        if r.to_string().len() > 16384 {
            r = json!({"kind":r["kind"],"report_id":id,"passed":r["passed"],"truncated":true});
        }
        related.push(r);
    }
    let mut view = json!({"execution":execution,"environment":env,"build":build,"plan":key,"plan_name":p["name"],"version":version,"request_id":req,
        "scope":scope,"baseline":a["baseline"],"planned":cases.len(),"requests":count,"selection":selection,"blocked":blocked,
        "writes":writes,"contract":doc,"changes":changes,"uncovered":uncovered,"related":related,"paths":outputs::preview(app)?,
        "documents":a["documents"]!=false && (doc.is_object()||req.is_some()||cases.iter().any(|c|c["kind"]=="request")),"reports":a["reports"]!=false,
        "can_run":env_data.is_ok() && !cases.is_empty()});
    let mut signed = a.clone();
    for field in ["confirm", "allow_writes", "wait", "variables"] {
        signed.as_object_mut().context("参数无效")?.remove(field);
    }
    let public: Variables = vars
        .into_iter()
        .filter(|(n, _)| !privacy::sensitive(n))
        .collect();
    let inputs = fingerprint(&(env_data.ok(), public));
    view["confirm"] = json!(fingerprint(&(&view, signed, &inputs, &cases)));
    Ok(Plan {
        view,
        cases,
        docs: contract,
        inputs,
        related,
    })
}

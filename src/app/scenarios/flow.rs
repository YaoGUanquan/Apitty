use super::*;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    from: String,
    pointer: String,
    #[serde(rename = "type")]
    kind: String,
    target: String,
    key: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    id: String,
    request_id: i64,
    #[serde(default = "ordinary")]
    phase: String,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    bindings: Vec<Binding>,
}
fn ordinary() -> String {
    "step".into()
}

struct Action {
    step: Step,
    request: Request,
    write: bool,
    paths: BTreeSet<String>,
}

pub(super) struct Plan {
    origin: String,
    actions: Vec<Action>,
}

impl Plan {
    pub(super) fn build(app: &App, case: &Value, environment: &str) -> Result<Self> {
        let origin = origin(case["origin"].as_str().context("缺少场景测试源 origin")?)?;
        let steps: Vec<Step> = parse(case["steps"].clone())?;
        ensure!((1..=MAX_STEPS).contains(&steps.len()), "场景限定 1–20 步");
        let vars = app.store.get_env(environment)?.variables;
        let ids: Vec<_> = steps.iter().map(|s| s.request_id).collect();
        let saved = app.store.get_requests(&ids)?;
        let mut actions: Vec<Action> = Vec::new();
        let mut seen = BTreeMap::<String, usize>::new();
        let mut closing = false;
        let mut size = 0;
        let mut binding_bytes = 0;
        let mut cleanup_sources = BTreeSet::new();
        for (mut step, saved) in steps.into_iter().zip(saved) {
            ensure!(
                alias(&step.id) && !seen.contains_key(&step.id),
                "步骤 ID 应唯一且只含文字、数字、点、横线或下划线"
            );
            ensure!(
                matches!(step.phase.as_str(), "step" | "setup" | "cleanup"),
                "步骤阶段无效"
            );
            ensure!(!closing || step.phase == "cleanup", "收尾只能放在场景末尾");
            closing = step.phase == "cleanup";
            ensure!(
                step.bindings.len() <= 16 && step.depends_on.len() <= MAX_STEPS,
                "依赖或取值过多"
            );
            binding_bytes += serde_json::to_vec(&step.bindings)?.len();
            ensure!(
                binding_bytes <= 12 * 1024,
                "场景绑定说明合计不能超过 12 KiB，请拆分用例"
            );
            let mut template = saved.request;
            let mut targets = BTreeSet::new();
            for (i, b) in step.bindings.iter().enumerate() {
                ensure!(
                    pointer(&b.pointer)
                        && !b.pointer.split('/').any(privacy::sensitive)
                        && matches!(b.kind.as_str(), "string" | "integer" | "number" | "boolean"),
                    "请使用非敏感 JSON Pointer 和明确的值类型"
                );
                ensure!(targets.insert((&b.target, &b.key)), "不能重复指定同一目标");
                if !step.depends_on.contains(&b.from) {
                    step.depends_on.push(b.from.clone());
                }
                b.prepare(&mut template, i)?;
            }
            // Steps are ordered: accepting only earlier references also rejects all cycles.
            for dep in &step.depends_on {
                let index = *seen
                    .get(dep)
                    .context("步骤依赖不存在、形成循环或引用了后续步骤")?;
                ensure!(
                    actions[index].step.phase != "cleanup",
                    "收尾步骤不能作为前置条件"
                );
            }
            let request = app
                .prepare(Some(step.request_id), template, &vars)?
                .rendered;
            let url = in_scope(&request, &origin)?;
            let write = !matches!(request.method.as_str(), "GET" | "OPTIONS" | "HEAD");
            for (i, b) in step.bindings.iter().enumerate() {
                if b.target == "path" {
                    let marker = marker(i);
                    ensure!(
                        url.path().split('/').filter(|s| *s == marker).count() == 1
                            && request.url.matches(&marker).count() == 1,
                        "路径变量必须独占一个路径段"
                    );
                }
                let source = *seen.get(&b.from).context("取值来源不存在")?;
                actions[source].paths.insert(b.pointer.clone());
            }
            if closing {
                ensure!(
                    request.method == "DELETE"
                        && step.bindings.len() == 1
                        && step.depends_on.len() == 1
                        && request.query.is_empty()
                        && url.query().is_none()
                        && request.body.is_none()
                        && request.files.is_empty()
                        && request.fields.is_empty(),
                    "收尾仅允许删除本轮创建的单个样例"
                );
                let b = &step.bindings[0];
                let source = &actions[seen[&b.from]];
                let created = in_scope(&source.request, &origin)?;
                ensure!(
                    source.step.phase == "setup"
                        && source.request.method == "POST"
                        && !source
                            .step
                            .bindings
                            .iter()
                            .any(|item| item.target == "path")
                        && cleanup_sources.insert(b.from.clone())
                        && b.target == "path"
                        && matches!(b.pointer.as_str(), "/id" | "/data/id")
                        && matches!(b.kind.as_str(), "string" | "integer")
                        && url.path()
                            == format!("{}/{}", created.path().trim_end_matches('/'), marker(0)),
                    "收尾路径必须为前置 POST 创建路径加本轮返回的 id"
                );
            }
            size += serde_json::to_vec(&request)?.len();
            ensure!(size <= 4 * 1024 * 1024, "场景展开后不能超过 4 MiB");
            seen.insert(step.id.clone(), actions.len());
            actions.push(Action {
                step,
                request,
                write,
                paths: BTreeSet::new(),
            });
        }
        Ok(Self { origin, actions })
    }

    pub(super) fn summary(&self) -> Value {
        let steps:Vec<_>=self.actions.iter().map(|a|json!({"id":a.step.id,"request_id":a.step.request_id,"phase":a.step.phase,"depends_on":a.step.depends_on,"method":a.request.method,"write":a.write})).collect();
        let writes: Vec<_> = self
            .actions
            .iter()
            .filter(|a| a.write)
            .map(|a| &a.step.id)
            .collect();
        let versions: Vec<_> = self
            .actions
            .iter()
            .map(|a| fingerprint(&(&a.request, &a.step)))
            .collect();
        json!({"targets":[self.origin],"writes":writes,"count":steps.len(),"steps":steps,"blocked":[],"versions":versions})
    }
    pub(super) fn run(
        self,
        app: &App,
        environment: &str,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let mut outputs = BTreeMap::<String, Output>::new();
        let mut steps = Vec::new();
        let mut checks = Vec::new();
        let mut cleanup = Vec::new();
        let mut stopped = false;
        for action in self.actions {
            let s = &action.step;
            stopped |= cancel();
            let mut row = json!({"id":s.id,"request_id":s.request_id,"phase":s.phase,"method":action.request.method,"write":action.write,"inputs":s.bindings});
            let next = action.bind(&outputs, &self.origin);
            if (stopped || cancel()) && s.phase != "cleanup" {
                stopped = true;
                row["status"] = json!("cancelled");
                row["reason"] = json!("已停止调度");
            } else if let Err(e) = next.as_ref() {
                row["status"] = json!("blocked");
                row["reason"] = json!(e.to_string());
            } else {
                let request = next?;
                let response = http::execute(app.client()?, &request, &app.data);
                let complete = !response.truncated && response.error.is_none();
                let passed = complete && response.passed;
                let run_id = record(app, environment, s.request_id, &request, &response, passed)?;
                let detail = if response.error.as_ref().is_some_and(|e| e.contains("超时")) {
                    "timeout"
                } else if response.error.is_some() {
                    "transport"
                } else if response.truncated {
                    "truncated"
                } else if !passed {
                    "assertion"
                } else {
                    "ok"
                };
                // Keep the failure paths and counts bounded so large assertion sets do not
                // cause the shared evidence archive to drop the entire scenario.
                let mismatches: Vec<_> = response.checks.iter().filter(|c| !c.passed).collect();
                let assertions: Vec<_> = mismatches
                    .iter()
                    .take(3)
                    .map(|c| {
                        json!({
                            "label":c.label.chars().take(64).collect::<String>(),
                            "passed":false,"expected":"符合断言","actual":"不匹配"
                        })
                    })
                    .collect();
                row["run_id"] = json!(run_id);
                row["status"] = json!(if passed { "passed" } else { "failed" });
                row["reason"] = json!(detail);
                row["http_status"] = json!(response.status);
                row["elapsed_ms"] = json!(response.elapsed_ms);
                row["checks"] = json!(assertions);
                row["assertions"] = json!(response.checks.len());
                row["mismatches"] = json!(mismatches.len());
                row["other_mismatches"] = json!(mismatches.len().saturating_sub(3));
                if passed {
                    let mut values = BTreeMap::new();
                    if !action.paths.is_empty()
                        && let Ok(body) = serde_json::from_str::<Value>(&response.body)
                    {
                        for path in &action.paths {
                            if let Some(v) = body.pointer(path)
                                && (v.is_boolean()
                                    || v.is_number()
                                    || v.as_str().is_some_and(|s| s.len() <= 1024))
                            {
                                values.insert(path.clone(), v.clone());
                            }
                        }
                    }
                    outputs.insert(
                        s.id.clone(),
                        Output {
                            created: response.status == Some(201),
                            values,
                        },
                    );
                }
            }
            if s.phase == "cleanup" {
                cleanup.push(json!({"step":s.id,"status":row["status"],"reason":row["reason"]}));
            }
            checks.push(json!({
                "path":s.id,"label":format!("请求 #{}",s.request_id),
                "passed":row["status"]=="passed",
                "expected":{"http":action.request.expect.status.map_or_else(||"2xx".to_owned(),|s|s.to_string()),"mismatches":0},
                "actual":{"http":row["http_status"],"mismatches":row["mismatches"],"reason":row["reason"]},
                "status":row["status"],"run_id":row["run_id"]
            }));
            steps.push(row);
        }
        let mut report = result(steps, checks);
        report["cleanup"] = json!(cleanup);
        if stopped {
            report["status"] = json!("cancelled");
            report["passed"] = json!(false);
        }
        Ok(report)
    }
}

struct Output {
    created: bool,
    values: BTreeMap<String, Value>,
}

fn marker(i: usize) -> String {
    format!("__apitty_segment_{i}__")
}

impl Binding {
    fn prepare(&self, t: &mut Request, i: usize) -> Result<()> {
        let key = &self.key;
        ensure!(!privacy::sensitive(key), "不允许向敏感参数写入提取值");
        match self.target.as_str() {
            "path" => {
                ensure!(alias(key), "路径占位符无效");
                let token = format!("{{{{{key}}}}}");
                let placeholder = marker(i);
                ensure!(
                    t.url.matches(&token).count() == 1 && !t.url.contains(&placeholder),
                    "路径必须包含唯一的 {{变量}} 段"
                );
                t.url = t.url.replace(&token, &placeholder);
            }
            "query" => {
                ensure!(alias(key), "查询参数名无效");
                t.query.insert(key.clone(), String::new());
            }
            "body" => {
                ensure!(
                    pointer(key)
                        && t.body_type == "json"
                        && !key.split('/').any(privacy::sensitive),
                    "请求体目标必须是非敏感 JSON Pointer"
                );
                set_json(t, key, Value::Null)?;
            }
            _ => bail!("仅能绑定路径、查询或 JSON 请求体"),
        }
        Ok(())
    }
    fn accepts(&self, v: &Value) -> bool {
        match self.kind.as_str() {
            "string" => v.is_string(),
            "boolean" => v.is_boolean(),
            "number" => v.is_number(),
            "integer" => v.is_i64() || v.is_u64(),
            _ => false,
        }
    }
}

fn set_json(request: &mut Request, key: &str, value: Value) -> Result<()> {
    let mut body: Value = serde_json::from_str(request.body.as_deref().context("缺少请求体")?)
        .context("JSON 请求体无效")?;
    *body.pointer_mut(key).context("请求体目标字段不存在")? = value;
    request.body = Some(body.to_string());
    Ok(())
}

impl Action {
    fn bind(&self, outputs: &BTreeMap<String, Output>, origin: &str) -> Result<Request> {
        for dep in &self.step.depends_on {
            ensure!(
                outputs.contains_key(dep),
                "依赖步骤 {dep} 未通过或证据不完整"
            );
        }
        let mut req = self.request.clone();
        let mut segments = BTreeMap::new();
        for (i, b) in self.step.bindings.iter().enumerate() {
            let source = &outputs[&b.from];
            let v = source
                .values
                .get(&b.pointer)
                .with_context(|| format!("步骤 {} 的 {} 缺失或不是短标量", b.from, b.pointer))?;
            ensure!(b.accepts(v), "步骤 {} 的 {} 类型不符", b.from, b.pointer);
            let raw = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            if self.step.phase == "cleanup" {
                ensure!(
                    source.created && alias(&raw) && !raw.contains('.'),
                    "未确认 201 创建结果或资源 ID 无效，未执行收尾"
                );
            }
            match b.target.as_str() {
                "body" => set_json(&mut req, &b.key, v.clone())?,
                "query" => {
                    req.query.insert(b.key.clone(), raw);
                }
                _ => {
                    ensure!(
                        !matches!(raw.as_str(), "" | "." | "..") && !raw.contains(char::is_control),
                        "路径值无效"
                    );
                    let mut scratch = Url::parse(origin)?;
                    scratch
                        .path_segments_mut()
                        .map_err(|_| anyhow!("测试源无效"))?
                        .push(&raw);
                    segments.insert(marker(i), scratch.path()[1..].to_owned());
                }
            }
        }
        if !segments.is_empty() {
            // Replace exactly one segment at a time, without reinterpreting inserted values.
            let mut url = Url::parse(&req.url)?;
            let path = url
                .path()
                .split('/')
                .map(|s| segments.get(s).map(String::as_str).unwrap_or(s))
                .collect::<Vec<_>>()
                .join("/");
            url.set_path(&path);
            req.url = url.to_string();
        }
        ensure!(
            serde_json::to_vec(&req)?.len() <= 256 * 1024,
            "绑定后的请求过大"
        );
        in_scope(&req, origin)?;
        Ok(req)
    }
}

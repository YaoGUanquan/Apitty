use super::*;
use std::{
    env,
    fs::File,
    thread,
    time::{Duration, Instant},
};

mod evidence;

const BUDGET: Duration = Duration::from_secs(30);
const INTERVAL: Duration = Duration::from_millis(500);

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    id: String,
    role: String,
    sample: String,
    request_id: i64,
    credential: Option<String>,
    allow: bool,
    status: u16,
    business: String,
    expected: Value,
    visible: Vec<String>,
    #[serde(default)]
    forbidden: Vec<String>,
    #[serde(default)]
    internal_keys: Vec<String>,
    #[serde(default)]
    required_headers: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone, Default)]
struct Scope {
    origin: String,
    rules: Vec<Rule>,
    targets: Vec<String>,
}

fn key(env: &str) -> String {
    format!("qa.authorized.fixtures:{env}")
}

impl Rule {
    fn validate(&self) -> Result<()> {
        ensure!(
            alias(&self.id) && alias(&self.role) && alias(&self.sample) && self.request_id > 0,
            "规则、角色、固定资源均需明确的短别名和已保存的请求 ID"
        );
        if self.role == "public" {
            ensure!(self.credential.is_none(), "公开样例不能指定凭据");
        } else {
            ensure!(
                self.credential.as_ref().is_some_and(|s| !s.is_empty()
                    && s.len() <= 48
                    && s.bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')),
                "非 public 身份须引用本机预设的测试凭据名称（大写字母、数字、下划线）"
            );
        }
        ensure!(
            (200..=299).contains(&self.status)
                || (!self.allow && (400..=499).contains(&self.status)),
            "请指定明确的成功或拒绝状态码"
        );
        ensure!(
            pointer(&self.business)
                && !self.business.split('/').any(privacy::sensitive)
                && (self.expected.is_boolean()
                    || self.expected.is_number()
                    || self.expected.as_str().is_some_and(alias)),
            "请填写业务结果的 JSON Pointer 和非敏感预期代码"
        );
        ensure!(
            self.visible.contains(&self.business)
                && self.visible.len() <= 80
                && self.forbidden.len() <= 80
                && self
                    .visible
                    .iter()
                    .chain(&self.forbidden)
                    .all(|p| pointer(p))
                && !self.visible.iter().any(|p| self.forbidden.contains(p)),
            "可见字段须含业务结果；仅填写 JSON Pointer，且不与禁用字段重复"
        );
        ensure!(
            self.internal_keys.len() <= 32
                && self.internal_keys.iter().all(|s| alias(s))
                && self.required_headers.len() <= 16
                && self.required_headers.iter().all(|s| s.len() <= 64
                    && reqwest::header::HeaderName::from_bytes(s.as_bytes()).is_ok()),
            "请检查内部错误字段名与要求的响应头名"
        );
        Ok(())
    }

    fn identity(&self) -> Result<Option<String>> {
        let Some(name) = &self.credential else {
            return Ok(None);
        };
        let token = env::var(format!("APITTY_TEST_ROLE_{name}"))
            .ok()
            .filter(|v| !v.is_empty() && v.len() <= 4096 && v.bytes().all(|c| c.is_ascii_graphic()))
            .with_context(|| format!("规则 {} 缺少本机测试身份，已阻塞", self.id))?;
        Ok(Some(format!("Bearer {token}")))
    }
}

impl Scope {
    fn prepare(&self, app: &App, env: &str) -> Result<Vec<Request>> {
        ensure!(
            (1..=MAX_STEPS).contains(&self.rules.len()),
            "请在工作台启用并登记 1–20 条权限规则"
        );
        let vars = app.store.get_env(env)?.variables;
        let ids: Vec<_> = self.rules.iter().map(|r| r.request_id).collect();
        let mut names = BTreeSet::new();
        let mut layouts = BTreeSet::new();
        let mut roles = BTreeMap::new();
        let saved = app.store.get_requests(&ids)?;
        let mut requests = Vec::new();
        for (rule, source) in self.rules.iter().zip(saved) {
            rule.validate()?;
            ensure!(names.insert(&rule.id), "规则 ID 重复");
            ensure!(
                roles
                    .insert(&rule.role, &rule.credential)
                    .is_none_or(|old| old == &rule.credential),
                "同一角色不能切换凭据引用"
            );
            let raw = source.request;
            ensure!(
                raw.method == "GET"
                    && raw.body.is_none()
                    && raw.fields.is_empty()
                    && raw.files.is_empty()
                    && raw.headers.keys().all(|k| k.eq_ignore_ascii_case("accept")),
                "权限规则只允许固定 GET 样例；请移除请求体、附件和除 Accept 以外的请求头"
            );
            let req = app.prepare(Some(rule.request_id), raw, &vars)?.rendered;
            let mut url = in_scope(&req, &self.origin)?;
            ensure!(
                url.scheme() == "https"
                    || url
                        .host_str()
                        .is_some_and(|h| matches!(h, "127.0.0.1" | "[::1]" | "localhost")),
                "权限回归仅支持 HTTPS 或本机回环服务"
            );
            ensure!(
                !url.query_pairs().any(|(k, _)| privacy::sensitive(&k))
                    && !req.query.keys().any(|k| privacy::sensitive(k)),
                "凭据只能由本地测试身份提供"
            );
            if !req.query.is_empty() {
                url.query_pairs_mut().extend_pairs(&req.query);
            }
            ensure!(
                layouts.insert((rule.credential.as_deref(), url.clone())),
                "同一测试身份与操作仅登记一次，请合并本行规则"
            );
            // Rebuild a minimal request so imported headers, cookies and ordinary assertions
            // cannot affect the approved identity or leak into the policy verdict.
            requests.push(Request {
                url: url.to_string(),
                timeout_ms: req.timeout_ms.min(5_000),
                headers: Variables::from([("Accept".into(), "application/json".into())]),
                ..Request::default()
            });
        }
        Ok(requests)
    }
}

pub(super) fn catalog(app: &App, env: &str) -> Result<Value> {
    let grant: Scope = app.store.setting(&key(env))?;
    let rules:Vec<_>=grant.rules.iter().map(|r|json!({"id":r.id,"role":r.role,"sample":r.sample,"request_id":r.request_id,"method":"GET","allow":r.allow,"status":r.status})).collect();
    Ok(
        json!({"enabled":!rules.is_empty(),"rules":rules,"max_requests":MAX_STEPS,"concurrency":1,"rate":2,"seconds":30}),
    )
}

pub(super) fn configure(app: &App, name: &str, env: &str, args: &Value) -> Result<Value> {
    let label = key(env);
    if name == "scenario_revoke" {
        app.store.set_setting(&label, &Scope::default())?;
        return catalog(app, env);
    }
    if name == "scenario_scope" {
        let grant: Scope = app.store.setting(&label)?;
        return Ok(serde_json::to_value(grant)?);
    }
    let mut grant = Scope {
        origin: origin(args["origin"].as_str().context("缺少已授权的测试源")?)?,
        rules: parse(args["rules"].clone())?,
        targets: Vec::new(),
    };
    grant.targets = grant
        .prepare(app, env)?
        .into_iter()
        .map(|r| r.url)
        .collect();
    let review = json!({"environment":env,"scope":grant});
    if name == "scenario_review" {
        return Ok(review);
    }
    ensure!(
        args["review"] == review && args["authorized"] == true,
        "请逐项核对固定 GET 请求并确认授权"
    );
    app.store.set_setting(&label, &grant)?;
    catalog(app, env)
}

pub(super) struct Plan {
    scope: Scope,
    order: Vec<usize>,
    requests: Vec<Request>,
}
impl Plan {
    pub(super) fn build(app: &App, case: &Value, env: &str) -> Result<Self> {
        let selected: Vec<String> = parse(case["rules"].clone())?;
        ensure!(
            (1..=MAX_STEPS).contains(&selected.len()),
            "请选择 1–20 条已登记的权限规则"
        );
        let scope: Scope = app.store.setting(&key(env))?;
        let requests = scope.prepare(app, env)?;
        ensure!(
            requests.iter().map(|r| &r.url).eq(scope.targets.iter()),
            "授权样例已变化，请在工作台重新确认范围"
        );
        let index: BTreeMap<_, _> = scope
            .rules
            .iter()
            .enumerate()
            .map(|(i, r)| (&r.id, i))
            .collect();
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        for id in selected {
            let k = *index.get(&id).context("规则未在当前测试环境获授权")?;
            ensure!(seen.insert(k), "不能重复执行同一规则");
            scope.rules[k].identity()?;
            order.push(k);
        }
        Ok(Self {
            scope,
            order,
            requests,
        })
    }

    pub(super) fn summary(&self) -> Value {
        let rules:Vec<_>=self.order.iter().map(|&k|{
            let r=&self.scope.rules[k];
            json!({"id":r.id,"request_id":r.request_id,"method":"GET","role":r.role,"sample":r.sample,"allow":r.allow,"status":r.status})
        }).collect();
        json!({"targets":[self.scope.origin],"versions":[fingerprint(&self.scope),fingerprint(&self.requests)],"writes":[],"blocked":[],"count":rules.len(),"rules":rules,"concurrency":1,"rate":2,"seconds":30})
    }

    pub(super) fn run(mut self, app: &App, env: &str, cancel: &dyn Fn() -> bool) -> Result<Value> {
        // One read-only policy runner per shared data directory, even across UI and stdio processes.
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(app.data.join("policy-run.lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow!("同一工作区已有权限回归正在运行"))?;
        let start = Instant::now();
        let mut next = start + INTERVAL;
        let mut checks = Vec::new();
        let mut steps = Vec::new();
        let mut covered = Vec::new();
        let mut pending = Vec::new();
        let mut stopped = false;
        let approved = serde_json::to_value(&self.scope)?;
        for k in self.order {
            let rule = &self.scope.rules[k];
            let request = &mut self.requests[k];
            while !stopped && Instant::now() < next && start.elapsed() < BUDGET {
                if cancel() {
                    stopped = true;
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            let mut row = json!({"id":rule.id,"role":rule.role,"sample":rule.sample,"request_id":rule.request_id,"method":"GET","expected_access":if rule.allow{"allow"}else{"deny"},"retry_rule":rule.id});
            // Compare a fixed sample independently of other rules or their order.
            // Take the snapshot before applying credentials and the remaining timeout.
            row["revision"] = json!(fingerprint(&(rule, &*request)));
            let current: Value = app.store.setting(&key(env))?;
            let identity = rule.identity();
            stopped |= cancel();
            let remaining = BUDGET.saturating_sub(start.elapsed()).as_millis() as u64;
            if stopped || remaining == 0 || current != approved || identity.is_err() {
                row["status"] = json!(if stopped { "cancelled" } else { "blocked" });
                row["reason"] = json!(if stopped {
                    "已取消"
                } else if remaining == 0 {
                    "已达到 30 秒上限"
                } else if current != approved {
                    "授权已撤销或更新"
                } else {
                    "缺少指定身份"
                });
                pending.push(rule.id.clone());
            } else {
                in_scope(request, &self.scope.origin)?;
                request.timeout_ms = request.timeout_ms.min(remaining);
                if let Some(header) = identity? {
                    request.headers.insert("Authorization".into(), header);
                }
                next = Instant::now() + INTERVAL;
                let outcome = http::execute(app.client()?, request, &app.data);
                request.headers.remove("Authorization");
                let (status, category, mut verdicts) = rule.evaluate(&outcome);
                let run = record(
                    app,
                    env,
                    rule.request_id,
                    request,
                    &outcome,
                    status == "passed",
                )?;
                if status == "blocked" {
                    pending.push(rule.id.clone());
                } else {
                    covered.push(rule.id.clone());
                }
                row["run_id"] = json!(run);
                row["elapsed_ms"] = json!(outcome.elapsed_ms);
                row["http_status"] = json!(outcome.status);
                row["status"] = json!(status);
                row["reason"] = json!(category);
                for c in &mut verdicts {
                    c["run_id"] = json!(run);
                }
                checks.extend(verdicts);
            }
            steps.push(row);
        }
        let mut report = result(steps, checks);
        report["verified"] = json!(covered);
        report["unverified"] = json!(pending);
        report["limitation"] =
            json!("结论仅覆盖已登记的身份、固定样例及规则；未执行的操作和其他风险未评估。");
        let guidance: BTreeSet<_> = report["checks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                Some(format!(
                    "{}：{}",
                    v["priority"].as_str()?,
                    v["remedy"].as_str()?
                ))
            })
            .collect();
        if !guidance.is_empty() {
            report["suggestion"] = json!(guidance);
        }
        Ok(report)
    }
}

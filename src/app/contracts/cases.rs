use super::*;
use std::hash::{Hash, Hasher};
use validation::pointer;

fn stable_id(parts: &[&str]) -> String {
    // The identifier is saved with each selection. It never depends on the
    // generation order or the current values of min/max constraints.
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    format!("case-{:016x}", h.finish())
}
fn stringify(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}
fn variants(schema: &Value, required: bool) -> Vec<(&'static str, Option<Value>)> {
    let mut result = vec![];
    if required {
        result.push(("missing", None));
    }
    result.push(("null", Some(Value::Null)));
    if text(&schema["type"]) == "string" {
        result.push(("empty", Some(json!(""))));
    }
    for (key, exact, outside, delta) in [
        ("minimum", "minimum", "below_min", -1),
        ("maximum", "maximum", "above_max", 1),
    ] {
        if let Some(n) = schema.get(key).filter(|v| v.is_number()) {
            result.push((exact, Some(n.clone())));
            if let Some(value) = n
                .as_i64()
                .and_then(|x| x.checked_add(delta))
                .map(Value::from)
                .or_else(|| {
                    n.as_f64()
                        .filter(|v| v.is_finite() && v.abs() < 1e15)
                        .map(|x| json!(x + delta as f64))
                })
            {
                result.push((outside, Some(value)));
            }
        }
    }
    for (key, exact, outside, delta) in [
        ("minLength", "minLength", "too_short", -1),
        ("maxLength", "maxLength", "too_long", 1),
    ] {
        if let Some(n) = schema[key].as_i64().filter(|x| (0..=1024).contains(x)) {
            result.push((exact, Some(json!("a".repeat(n as usize)))));
            if n + delta >= 0 {
                result.push((outside, Some(json!("a".repeat((n + delta) as usize)))));
            }
        }
    }
    let enums = array(&schema["enum"]);
    if let Some(item) = enums.last() {
        result.push(("enum", Some(item.clone())));
        let out = if item.is_number() {
            let used: BTreeSet<_> = enums.iter().filter_map(Value::as_u64).collect();
            (0..=enums.len())
                .find(|n| !used.contains(&(*n as u64)))
                .map(Value::from)
        } else {
            ["other", "invalid", "not_in_enum"]
                .into_iter()
                .map(Value::from)
                .find(|n| !enums.contains(n))
        };
        if let Some(out) = out {
            result.push(("outside_enum", Some(out)));
        }
    }
    result
}

struct Generator<'a> {
    book: &'a Book,
    key: &'a str,
    op: &'a Operation,
    candidates: Vec<Reviewed>,
    used: BTreeSet<String>,
    known: BTreeMap<(&'a str, &'a str), &'a str>,
    filters: BTreeSet<&'a str>,
    limit: usize,
    capped: bool,
    bytes: usize,
}
impl Generator<'_> {
    fn push(&mut self, origin: &str, rule: &str, mut req: Request) -> Result<()> {
        if !self.filters.is_empty() && !self.filters.contains(rule) {
            return Ok(());
        }
        if self.candidates.len() >= self.limit {
            self.capped = true;
            return Ok(());
        }
        let id = self.known.get(&(origin, rule)).map_or_else(
            || stable_id(&[&self.book.name, self.key, origin, rule]),
            |saved| (*saved).to_owned(),
        );
        if rule == "normal" {
            if req.expect.status.is_none()
                && let Some(responses) = self.op.operation["responses"].as_object()
            {
                let mut success = responses
                    .keys()
                    .filter_map(|s| s.parse::<u16>().ok())
                    .filter(|s| (200..300).contains(s));
                if let Some(first) = success.next()
                    && success.next().is_none()
                {
                    req.expect.status = Some(first);
                }
            }
        } else {
            req.expect.status = None;
            req.expect.json_equals.clear();
            req.expect.contains = None;
        }
        let fingerprint = serde_json::to_string(&(&req.url, &req.headers, &req.query, &req.body))?;
        if !self.used.insert(fingerprint) {
            return Ok(());
        }
        self.bytes += serde_json::to_vec(&req)?.len();
        if self.bytes > 1024 * 1024 {
            self.capped = true;
            return Ok(());
        }
        let name = format!("{} · {} {origin}", self.op.request.name, rule)
            .chars()
            .take(100)
            .collect();
        self.candidates.push(Reviewed {
            id,
            name,
            origin: origin.into(),
            rule: rule.into(),
            confirmed: false,
            request: req.clone(),
            generated: req,
        });
        Ok(())
    }
    fn fields(&mut self, schema: &Value, path: &str, body: &Value) -> Result<()> {
        if let Some(props) = schema["properties"].as_object() {
            for (key, s) in props {
                if self.capped {
                    return Ok(());
                }
                if source::secret(key) || s["readOnly"] == true {
                    continue;
                }
                let sub = format!("{path}/{}", pointer(key));
                let required = array(&schema["required"]).iter().any(|v| v == key);
                for (rule, item) in variants(s, required) {
                    let mut data = body.clone();
                    let Some(target) = data.pointer_mut(path).and_then(Value::as_object_mut) else {
                        continue;
                    };
                    match item {
                        Some(v) => {
                            target.insert(key.to_string(), v);
                        }
                        None => {
                            target.remove(key);
                        }
                    }
                    let mut req = self.op.request.clone();
                    req.body = Some(data.to_string());
                    self.push(&format!("body{sub}"), rule, req)?;
                    if self.capped {
                        return Ok(());
                    }
                }
                self.fields(s, &sub, body)?;
            }
        }
        if let Some(s) = schema.get("items")
            && body.pointer(path).is_some_and(Value::is_array)
        {
            self.fields(s, &format!("{path}/0"), body)?;
        }
        Ok(())
    }
    fn build(mut self) -> Result<(Vec<Reviewed>, bool)> {
        self.push("request", "normal", self.op.request.clone())?;
        for p in array(&self.op.operation["parameters"]) {
            if self.capped {
                break;
            }
            let name = text(&p["name"]);
            let location = text(&p["in"]);
            if name.is_empty()
                || source::secret(name)
                || !matches!(location, "query" | "header" | "path")
            {
                continue;
            }
            for (rule, item) in variants(&p["schema"], p["required"] == true) {
                if self.capped {
                    break;
                }
                let mut req = self.op.request.clone();
                if location == "path" {
                    let Some(item) = item else {
                        continue;
                    };
                    let raw = stringify(&item);
                    if matches!(raw.as_str(), "." | ".." | "") {
                        continue;
                    }
                    let encoded: String = url::form_urlencoded::byte_serialize(raw.as_bytes())
                        .collect::<String>()
                        .replace('+', "%20");
                    req.url = req.url.replace(&format!("{{{{{name}}}}}"), &encoded);
                } else {
                    let map = if location == "query" {
                        &mut req.query
                    } else {
                        &mut req.headers
                    };
                    if let Some(v) = item {
                        map.insert(name.to_owned(), stringify(&v));
                    } else {
                        map.remove(name);
                    }
                }
                self.push(&format!("{location}.{name}"), rule, req)?;
            }
        }
        if let Some(body) = self
            .op
            .request
            .body
            .as_deref()
            .and_then(|b| serde_json::from_str::<Value>(b).ok())
        {
            let media = &self.op.operation["requestBody"]["content"]["application/json"];
            self.fields(&media["schema"], "", &body)?;
        }
        Ok((self.candidates, self.capped))
    }
}
fn create<'a>(
    book: &'a Book,
    key: &'a str,
    op: &'a Operation,
    args: &'a Value,
) -> Result<(Vec<Reviewed>, bool)> {
    let filters = array(&args["rules"]).iter().map(text).collect();
    let limit = args.get("limit").map_or(Ok(MAX_CASES), |v| {
        v.as_u64()
            .filter(|v| (1..=MAX_CASES as u64).contains(v))
            .map(|v| v as usize)
            .context("生成数量应为 1–50")
    })?;
    Generator {
        book,
        key,
        op,
        filters,
        limit,
        candidates: vec![],
        used: BTreeSet::new(),
        known: op
            .cases
            .values()
            .map(|c| ((c.origin.as_str(), c.rule.as_str()), c.id.as_str()))
            .collect(),
        capped: false,
        bytes: 0,
    }
    .build()
}
fn view(c: &Reviewed) -> Value {
    json!({"id":c.id,"name":c.name,"rule":c.rule,"origin":c.origin,"request":c.request,"confirmed":c.confirmed})
}

pub(super) fn generate(book: &Book, v: i64, args: &Value) -> Result<Value> {
    let (key, op) = entry(book, args)?;
    let (generated, capped) = create(book, key, op, args)?;
    let mut seen = BTreeSet::new();
    let mut cases = vec![];
    for new in generated {
        seen.insert(new.id.clone());
        let mut item = view(&new);
        item["state"] = json!("new");
        if let Some(old) = op.cases.get(&new.id) {
            let changed = to_value(&old.generated)? != to_value(&new.request)?;
            item = view(old);
            item["state"] = json!(if changed { "modified" } else { "unchanged" });
            if changed {
                item["suggested"] = to_value(&new.request)?;
            }
        }
        cases.push(item);
    }
    let mut missing = vec![];
    if !capped && array(&args["rules"]).is_empty() {
        for old in op.cases.values().filter(|c| !seen.contains(&c.id)) {
            let mut item = view(old);
            item["state"] = json!("not_generated");
            missing.push(item);
        }
    }
    let diff: Vec<_> = cases
        .iter()
        .chain(missing.iter())
        .filter(|c| c["state"] != "unchanged")
        .map(|c| json!({"id":c["id"],"state":c["state"]}))
        .collect();
    let result = json!({"source":book.name,"operation_id":key,"version":v,"cases":cases,"missing":missing,"changes":diff,"capped":capped,"warning":"仅生成候选输入；未约定的状态、业务规则和边界预期请在执行前确认。"});
    bound(&result)?;
    Ok(result)
}

pub(super) fn save(app: &App, args: &Value) -> Result<Value> {
    let source = source_name(args)?;
    let (v, mut book) = load(app, source, None)?;
    ensure!(base(args)? == v, "版本冲突，请重新加载原用例");
    let (key, op) = entry(&book, args)?;
    let mut reviewed = op.cases.clone();
    let mut added = BTreeSet::new();
    let selected = array(&args["cases"]);
    ensure!(
        !selected.is_empty() && selected.len() <= MAX_CASES,
        "请选取 1–50 条候选用例"
    );
    let mut generated: BTreeMap<_, _> = create(&book, key, op, args)?
        .0
        .into_iter()
        .map(|c| (c.id.clone(), c))
        .collect();
    for edit in selected {
        let id = text(&edit["id"]);
        ensure!(added.insert(id), "不可重复选择用例");
        if edit["remove"] == true {
            ensure!(reviewed.remove(id).is_some(), "待移除用例不存在");
            continue;
        }
        let fresh = generated.remove(id);
        let mut case = reviewed
            .get(id)
            .cloned()
            .or_else(|| fresh.clone())
            .context("候选编号无效，请重新生成并沿用同样的 rules 筛选条件")?;
        if let Some(new) = fresh {
            case.generated = new.request;
        }
        if let Some(name) = edit.get("name") {
            let name = text(name).trim();
            ensure!(
                !name.is_empty() && name.chars().count() <= 100 && !source::unsafe_text(name),
                "用例名称无效"
            );
            case.name = name.into();
        }
        if let Some(req) = edit.get("request") {
            case.request = serde_json::from_value(req.clone()).context("用例请求格式错误")?;
        }
        privacy::normalize(&mut case.request)?;
        http::validate_template(&case.request)?;
        ensure!(case.request.method == op.method, "用例方法与契约不匹配");
        ensure!(
            source::path_matches(&case.request, &op.path),
            "用例路径必须匹配契约，请核对建议输入和路径参数"
        );
        case.confirmed = edit["confirmed"] == true;
        ensure!(
            !case.confirmed || case.request.expect.status.is_some(),
            "确认前请填写预期状态码"
        );
        reviewed.insert(case.id.clone(), case);
    }
    ensure!(reviewed.len() <= MAX_CASES, "每个接口最多保存 50 条用例");
    let count = reviewed.len();
    let key = key.to_owned();
    let new = if to_value(&reviewed)? == to_value(&op.cases)? {
        v
    } else {
        book.operations.get_mut(&key).context("接口不存在")?.cases = reviewed;
        app.store.put_revision(KIND, source, v, &to_value(&book)?)?
    };
    Ok(json!({"source":source,"version":new,"operation_id":key,"count":count}))
}

pub(super) fn plan(book: &Book, v: i64, args: &Value) -> Result<Value> {
    if args.get("operation_id").is_some() {
        entry(book, args)?;
    }
    let mut cases = vec![];
    let mut uncovered = vec![];
    let mut bytes = 0;
    for (key, op) in &book.operations {
        if args.get("operation_id").is_some_and(|k| k != key) {
            continue;
        }
        if op.cases.is_empty() {
            uncovered.push(format!("{} {}", op.method, op.path));
        }
        for c in op.cases.values() {
            let mut item = view(c);
            item["kind"] = json!("request");
            item["schema"] = op
                .operation
                .get("responses")
                .cloned()
                .unwrap_or_else(|| json!({}));
            item["contract"] = json!({"source":book.name,"version":v,"operation_id":key});
            bytes += serde_json::to_vec(&item)?.len();
            ensure!(
                bytes <= MAX_BYTES && cases.len() < 100,
                "计划过大，请按接口读取"
            );
            cases.push(item);
        }
    }
    Ok(json!({"source":book.name,"version":v,"cases":cases,"uncovered":uncovered}))
}

pub(super) fn history(app: &App, book: &Book, v: i64, args: &Value) -> Result<Value> {
    let (_, op) = entry(book, args)?;
    let c = op
        .cases
        .get(text(&args["case_id"]))
        .context("没有找到已保存的用例")?;
    let run = app
        .store
        .get_run(args["run_id"].as_i64().context("请输入运行编号")?)?;
    ensure!(
        to_value(&run.request)? == to_value(&c.request)?,
        "历史请求模板或断言与该版本用例不一致"
    );
    let checks = evaluate(&op.operation["responses"], &run.response);
    let passed = c.confirmed && run.response.passed && checks.iter().all(|v| v["passed"] == true);
    Ok(
        json!({"source":book.name,"version":v,"case_id":c.id,"confirmed":c.confirmed,"run_id":run.id,"passed":passed,"status":run.response.status,"elapsed_ms":run.response.elapsed_ms,"checks":run.response.checks,"schema_checks":checks}),
    )
}

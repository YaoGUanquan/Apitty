use super::*;
use validation::pointer;

fn leaves(path: &str, old: &Value, new: &Value, rows: &mut Vec<Value>) {
    if old == new || rows.len() > 100 {
        return;
    }
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
                leaves(
                    &format!("{path}/{}", pointer(key)),
                    &old[key],
                    &new[key],
                    rows,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for i in 0..a.len().max(b.len()) {
                leaves(&format!("{path}/{i}"), &old[i], &new[i], rows);
            }
        }
        _ => rows.push(
            json!({"path":path,"before":short(&old.to_string()),"after":short(&new.to_string())}),
        ),
    }
}
fn changes(old: &Operation, new: &Operation) -> Vec<Value> {
    let view = |op: &Operation| json!({"method":op.method,"path":op.path,"openapi":op.dialect,"operation":op.operation,"schemes":op.schemes,"notes":op.notes,"auth":op.auth,"business_codes":op.business_codes,"fields":op.fields,"request":op.request,"request_id":op.request_id});
    let mut result = vec![];
    leaves("", &view(old), &view(new), &mut result);
    if result.len() > 100 {
        result[100] = json!({"path":"更多变更请查看完整版本"});
    }
    result
}
pub(super) fn compare(old: &Book, new: &Book) -> Vec<Value> {
    old.operations.keys().chain(new.operations.keys()).collect::<BTreeSet<_>>().into_iter().filter_map(|id|{
        let before=old.operations.get(id);let after=new.operations.get(id);
        let (state,diff)=match (before,after){
            (Some(a),Some(b))=>{
                let mut fields=changes(a,b);
                if to_value(&a.cases).ok()!=to_value(&b.cases).ok(){fields.push(json!({"path":"/cases","before":a.cases.len(),"after":b.cases.len()}));}
                if fields.is_empty(){return None;} ("modified",fields)
            },(None,Some(_))=>("added",vec![]),_=>("removed",vec![])
        };
        let op=after.or(before)?;
        Some(json!({"operation_id":id,"method":op.method,"path":op.path,"state":state,"diff":diff,"affected_cases":op.cases.keys().collect::<Vec<_>>()}))
    }).collect()
}

fn inherit(old: &Operation, next: &mut Operation, augment: bool) {
    next.cases = old.cases.clone();
    if old.path != next.path || old.method != next.method {
        // Keep the user's inputs as a reviewable draft. Changing the route
        // must not silently authorize replay against the old endpoint.
        for case in next.cases.values_mut() {
            case.confirmed = false;
        }
    }
    next.notes = old.notes.clone();
    next.fields = old.fields.clone();
    next.auth = old.auth.clone();
    next.business_codes = old.business_codes.clone();
    if augment && old.operation["responses"].is_object() {
        let samples = next.operation["responses"].take();
        next.dialect = old.dialect.clone();
        next.operation = old.operation.clone();
        next.schemes = old.schemes.clone();
        if let Some(m) = samples.as_object() {
            for (code, r) in m {
                let slot = &mut next.operation["responses"][code];
                if slot.is_null() {
                    *slot = r.clone();
                    continue;
                }
                if let Some(content) = r["content"].as_object() {
                    for (media, sample) in content {
                        if let Some(ex) = sample.get("example") {
                            slot["content"][media]["example"] = ex.clone();
                        }
                    }
                }
            }
        }
    }
    if old.request_id.is_some()
        && next.request_id.is_none()
        && next.method == old.method
        && next.path == old.path
    {
        next.request_id = old.request_id;
        next.request = old.request.clone();
    }
    next.request.expect = old.request.expect.clone();
}
fn manual(next: &mut Operation, choice: &Value) -> Result<()> {
    for (key, slot) in [
        ("notes", &mut next.notes),
        ("business_codes", &mut next.business_codes),
        ("auth", &mut next.auth),
    ] {
        if let Some(raw) = choice.get(key) {
            let value = raw.as_str().context("说明必须为文本")?.trim();
            ensure!(
                !source::unsafe_text(value) && value.len() <= 16 * 1024,
                "说明含私密信息或过长"
            );
            *slot = value.to_owned();
        }
    }
    if let Some(fields) = choice.get("fields") {
        let edits: BTreeMap<String, String> =
            serde_json::from_value(fields.clone()).context("字段说明应为名称与文字的映射")?;
        for (k, v) in edits {
            ensure!(
                k.len() <= 512
                    && v.len() <= 4096
                    && !source::unsafe_text(&v)
                    && !source::unsafe_text(&k),
                "字段说明无效"
            );
            if v.is_empty() {
                next.fields.remove(&k);
            } else {
                next.fields.insert(k, v);
            }
        }
    }
    if let Some(req) = choice.get("request") {
        let mut template: Request =
            serde_json::from_value(req.clone()).context("请求模板格式错误")?;
        privacy::normalize(&mut template)?;
        http::validate_template(&template)?;
        ensure!(template.method == next.method, "请求方法必须与契约一致");
        ensure!(
            source::path_matches(&template, &next.path),
            "请求路径必须与契约一致"
        );
        next.request = template;
    }
    Ok(())
}
fn route(op: &Operation) -> String {
    let p = op
        .path
        .trim_end_matches('/')
        .split('/')
        .map(|s| {
            if s.starts_with('{') && s.ends_with('}') {
                "{}"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    format!("{} {p}", op.method)
}
#[derive(Default)]
struct Index {
    identifiers: BTreeMap<String, Vec<String>>,
    routes: BTreeMap<String, Vec<String>>,
    titles: BTreeMap<String, Vec<String>>,
}
impl Index {
    fn add(&mut self, id: &str, op: &Operation) {
        let key = text(&op.operation["operationId"]);
        if !key.is_empty() {
            self.identifiers
                .entry(key.to_owned())
                .or_default()
                .push(id.into());
        }
        self.routes.entry(route(op)).or_default().push(id.into());
        self.titles
            .entry(op.request.name.clone())
            .or_default()
            .push(id.into());
    }
}
struct Candidate {
    op: Operation,
    target: Option<String>,
    conflict: bool,
    options: BTreeSet<String>,
}
fn matches(book: &Book, incoming: Vec<Operation>, full: bool) -> Vec<Candidate> {
    let (mut old, mut fresh) = (Index::default(), Index::default());
    for (id, op) in &book.operations {
        old.add(id, op);
    }
    for (n, op) in incoming.iter().enumerate() {
        fresh.add(&n.to_string(), op);
    }
    let mut removed = book.operations.keys().cloned().collect::<BTreeSet<_>>();
    let mut list: Vec<Candidate> = incoming
        .into_iter()
        .map(|op| {
            let key = text(&op.operation["operationId"]);
            let identifiers = old.identifiers.get(key);
            let path = route(&op);
            let routes = old.routes.get(&path);
            let titles = old.titles.get(&op.request.name);
            let options: BTreeSet<String> = identifiers
                .into_iter()
                .chain(routes)
                .chain(titles)
                .flatten()
                .cloned()
                .collect();
            let target = identifiers.or(routes).and_then(|a| a.first()).cloned();
            let mut conflict = options.len() > 1
                || fresh.identifiers.get(key).is_some_and(|a| a.len() > 1)
                || fresh.titles[&op.request.name].len() > 1
                || fresh.routes[&path].len() > 1;
            if let Some(id) = target.as_ref() {
                let prev = &book.operations[id];
                let prev_key = text(&prev.operation["operationId"]);
                conflict |= op.path != prev.path
                    || op.method != prev.method
                    || (!prev_key.is_empty() && !key.is_empty() && key != prev_key);
                removed.remove(id);
            } else {
                conflict |= titles.is_some();
            }
            Candidate {
                op,
                target,
                conflict,
                options,
            }
        })
        .collect();
    if full && !removed.is_empty() {
        for candidate in &mut list {
            if candidate.target.is_none() && candidate.op.operation.get("operationId").is_none() {
                candidate.conflict = true;
                candidate.options.extend(removed.iter().cloned());
            }
        }
    }
    list
}

pub(super) fn prepare(
    app: &App,
    args: &Value,
    apply: bool,
    preview: bool,
) -> Result<(i64, Book, Value)> {
    let source = source_name(args)?;
    let (v, book) = latest(app, source)?;
    if !preview {
        ensure!(base(args)? == v, "版本冲突，请重新预览契约");
    }
    let mut warnings = BTreeSet::new();
    let incoming = source::read(app, &book, args, &mut warnings)?;
    let full = args.get("document").is_some();
    let incoming = matches(&book, incoming, full);
    let explicit = args.get("selections").is_some();
    ensure!(
        !explicit || args["selections"].is_array(),
        "selections 应为数组"
    );
    let mut choices = BTreeMap::new();
    for item in array(&args["selections"]) {
        let index = item["index"].as_u64().context("缺少预览的 index")? as usize;
        ensure!(choices.insert(index, item).is_none(), "不能重复选择同一项");
    }
    let mut result = book.clone();
    let mut rows = vec![];
    let mut used = BTreeSet::new();
    let mut missing = book.operations.keys().cloned().collect::<BTreeSet<_>>();
    for (n, candidate) in incoming.into_iter().enumerate() {
        let choice = choices.remove(&n);
        let pick = choice.unwrap_or(&Value::Null);
        let selected = choice.is_some() || !explicit;
        let create = pick["create"] == true;
        let chosen = pick["target_id"].as_str();
        ensure!(
            chosen.is_none() || !create,
            "新建和匹配已有接口不能同时选择"
        );
        let resolved = !candidate.conflict || chosen.is_some() || create;
        ensure!(
            preview || !selected || resolved,
            "第 {} 项匹配有冲突，请明确指定 target_id 或 create",
            n + 1
        );
        if let Some(id) = &candidate.target {
            missing.remove(id);
        }
        let id = if create {
            None
        } else {
            chosen.or(candidate.target.as_deref())
        };
        if let Some(k) = id {
            ensure!(book.operations.contains_key(k), "匹配的接口编号不存在");
        }
        let mut op = candidate.op;
        let previous = id.and_then(|k| book.operations.get(k));
        if let Some(old) = previous {
            inherit(old, &mut op, !full);
        }
        manual(&mut op, pick)?;
        let diff = previous.map_or_else(Vec::new, |old| changes(old, &op));
        let state = if !resolved {
            "conflict"
        } else if previous.is_none() {
            "added"
        } else if diff.is_empty() {
            "unchanged"
        } else {
            "modified"
        };
        rows.push(json!({"index":n,"state":state,"operation_id":id,"candidates":candidate.options,"method":op.method,"path":op.path,"summary":op.request.name,"notes":op.notes,"fields":op.fields,"business_codes":op.business_codes,"auth":op.auth,
            "diff":diff,"affected_cases":op.cases.keys().collect::<Vec<_>>()}));
        if selected && resolved {
            let key = if let Some(id) = id {
                id.into()
            } else {
                result.next += 1;
                format!("op{}", result.next)
            };
            ensure!(
                used.insert(key.clone()),
                "同一个接口不能重复匹配，请调整选择"
            );
            result.operations.insert(key, op);
        }
    }
    if full {
        for id in missing {
            let index = rows.len();
            let op = &book.operations[&id];
            rows.push(json!({"index":index,"state":"retire_candidate","operation_id":id,"method":op.method,"path":op.path,"summary":op.request.name,"affected_cases":op.cases.keys().collect::<Vec<_>>()}));
            if let Some(choice) = choices.remove(&index) {
                ensure!(
                    choice["retire"] == true && !used.contains(&id),
                    "移除需显式指定 retire，并且不能重复匹配"
                );
                result.operations.remove(&id);
            }
        }
    }
    ensure!(choices.is_empty(), "选择项不在预览中，请重新预览");
    ensure!(
        result.operations.len() <= MAX_OPERATIONS,
        "每个来源最多 100 个接口"
    );
    if !preview {
        let mut names = BTreeSet::new();
        for op in result.operations.values() {
            ensure!(
                names.insert(route(op)),
                "不能重复保存相同方法和规范化路径，请重新选择匹配关系"
            );
        }
    }
    let accepted = compare(&book, &result);
    let next = v + i64::from(!accepted.is_empty());
    let mut out = json!({"source":source,"base_version":v,"version":next,"items":rows,"changes":accepted,"warnings":warnings});
    bound(&result)?;
    if preview {
        out["draft"] = json!(export::markdown(&result, next)?);
    }
    bound(&out)?;
    if apply && next > v {
        app.store
            .put_revision(KIND, source, v, &to_value(&result)?)?;
    }
    Ok((next, result, out))
}

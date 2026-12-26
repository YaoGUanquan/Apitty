//! Build a local, bounded representation of OpenAPI. Only local pointers are
//! followed. Server URLs never override the user's chosen test environment.
use super::*;
use url::form_urlencoded;

pub(super) fn secret(k: &str) -> bool {
    privacy::sensitive(k)
        || matches!(
            k.to_lowercase().as_str(),
            "手机号" | "身份证" | "email" | "phone" | "mobile" | "stacktrace" | "idcard"
        )
}
fn placeholder(k: &str) -> &'static str {
    if privacy::sensitive(k) {
        "{{token}}"
    } else if k.eq_ignore_ascii_case("email") {
        "sample@example.invalid"
    } else {
        "sample"
    }
}
fn redact(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, v) in m {
                if secret(k) {
                    *v = Value::Null;
                } else {
                    redact(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        Value::String(s) if unsafe_text(s) || s.contains("{{") || s.contains("[redacted]") => {
            *v = Value::Null;
        }
        _ => (),
    }
}
pub(super) fn unsafe_text(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    [
        "bearer ",
        "basic ",
        "-----begin ",
        "password=",
        "authorization:",
        "token=",
        "apikey=",
        "api_key=",
        "set-cookie:",
    ]
    .iter()
    .any(|s| t.contains(s))
        || t.contains(":\\")
        || t.starts_with("/home/")
        || t.starts_with("/users/")
}
fn expand(
    doc: &Value,
    v: &Value,
    budget: &mut usize,
    depth: usize,
    warnings: &mut BTreeSet<String>,
    parent: &str,
) -> Result<Value> {
    ensure!(depth < 48, "契约引用过深或循环引用，请展开后重试");
    *budget = budget.checked_sub(8).context("契约展开超过限制")?;
    let literal = parent == "@literal";
    if !literal && let Some(reference) = v["$ref"].as_str() {
        let Some(target) = reference
            .strip_prefix('#')
            .filter(|p| p.starts_with('/'))
            .and_then(|p| doc.pointer(p))
        else {
            warnings.insert("外部或无效引用未读取，被引用的规则需要人工补充".into());
            return Ok(json!({"$ref":"unresolved"}));
        };
        let mut resolved = expand(doc, target, budget, depth + 1, warnings, parent)?;
        if v.as_object().is_some_and(|obj| obj.len() > 1) {
            warnings.insert("含 $ref 并列属性的规则需要人工检查".into());
            if resolved.is_object() {
                resolved["$refSiblings"] = json!(true);
            }
        }
        return Ok(resolved);
    }
    match v {
        Value::Array(a) => Ok(Value::Array(
            a.iter()
                .map(|v| {
                    expand(
                        doc,
                        v,
                        budget,
                        depth + 1,
                        warnings,
                        if literal { parent } else { "" },
                    )
                })
                .collect::<Result<_>>()?,
        )),
        Value::Object(obj) => {
            let mut out = serde_json::Map::new();
            // In a field dictionary, "links", "example" or "x-flag" are
            // business keys rather than OpenAPI keywords.
            let dictionary = literal
                || matches!(
                    parent,
                    "properties"
                        | "headers"
                        | "responses"
                        | "content"
                        | "securitySchemes"
                        | "examples"
                );
            let sensitive = !dictionary && secret(text(&v["name"]));
            for (k, value) in obj {
                ensure!(
                    k.len() <= 512 && !k.chars().any(char::is_control),
                    "契约字段名无效或过长"
                );
                *budget = budget.checked_sub(k.len()).context("契约展开超过限制")?;
                if !dictionary
                    && (matches!(
                        k.as_str(),
                        "externalDocs" | "callbacks" | "servers" | "links" | "externalValue"
                    ) || k.starts_with("x-"))
                {
                    warnings.insert("扩展、外部链接、回调和原服务地址不会执行或导出".into());
                    continue;
                }
                // A sample payload is data even when it has keys such as
                // "$ref", "links", "servers" or "x-...".
                let sample = !dictionary
                    && (matches!(k.as_str(), "example" | "default" | "enum" | "const")
                        || (k == "examples" && value.is_array())
                        || (parent == "@example" && k == "value"));
                let child = if literal || sample {
                    "@literal"
                } else if parent == "examples" {
                    "@example"
                } else if dictionary {
                    ""
                } else {
                    k
                };
                let mut item = expand(doc, value, budget, depth + 1, warnings, child)?;
                if sample || (!dictionary && k == "examples") {
                    if sensitive {
                        continue;
                    }
                    redact(&mut item);
                }
                if !literal && secret(k) {
                    if let Some(fields) = item.as_object_mut() {
                        for name in ["example", "examples", "default", "enum", "const"] {
                            fields.remove(name);
                        }
                    } else if !item.is_array() {
                        item = Value::Null;
                    }
                }
                if !dictionary
                    && k == "schema"
                    && sensitive
                    && let Some(m) = item.as_object_mut()
                {
                    for key in ["example", "examples", "default", "enum", "const"] {
                        m.remove(key);
                    }
                }
                out.insert(k.clone(), item);
            }
            Ok(Value::Object(out))
        }
        Value::String(s) => {
            *budget = budget.checked_sub(s.len()).context("契约展开超过限制")?;
            ensure!(s.len() <= 65536, "契约单个值超过 64 KiB");
            if unsafe_text(s) {
                warnings.insert("疑似私密文本已遮盖".into());
                return Ok(json!("[redacted]"));
            }
            Ok(v.clone())
        }
        _ => Ok(v.clone()),
    }
}
fn example(v: &Value) -> Option<Value> {
    v.get("example")
        .or_else(|| v.get("default"))
        .or_else(|| v["examples"].as_object()?.values().next()?.get("value"))
        .or_else(|| array(&v["examples"]).first())
        .or_else(|| array(&v["enum"]).first())
        .cloned()
}
fn sample(v: &Value) -> Value {
    if let Some(ex) = example(v) {
        return ex;
    }
    if let Some(fields) = v["properties"].as_object() {
        return Value::Object(
            fields
                .iter()
                .filter(|(_, v)| v["readOnly"] != true)
                .map(|(k, v)| {
                    let value = if secret(k) {
                        json!(placeholder(k))
                    } else {
                        sample(v)
                    };
                    (k.clone(), value)
                })
                .collect(),
        );
    }
    match text(&v["type"]) {
        "number" | "integer" => match (v["minimum"].as_i64(), v["maximum"].as_i64()) {
            (Some(lo), Some(hi)) => json!(lo.midpoint(hi)),
            (Some(lo), None) => json!(lo.saturating_add(1)),
            (None, Some(hi)) => json!(hi.saturating_sub(1)),
            _ => v
                .get("minimum")
                .or_else(|| v.get("maximum"))
                .cloned()
                .unwrap_or_else(|| json!(1)),
        },
        "array" => json!([sample(&v["items"])]),
        "object" => json!({}),
        "boolean" => json!(true),
        _ => json!("sample"),
    }
}
fn path_of(request: &Request) -> String {
    let raw = request
        .url
        .split_once('?')
        .map_or(request.url.as_str(), |(url, _)| url);
    let raw = raw.split_once("://").map_or(raw, |(_, tail)| tail);
    let path = raw.find('/').map_or("/", |i| &raw[i..]);
    path.replace("{{", "{").replace("}}", "}")
}
pub(super) fn path_matches(req: &Request, template: &str) -> bool {
    let path = path_of(req);
    let mut segments = path.split('/');
    for expected in template.split('/') {
        let Some(data) = segments.next() else {
            return false;
        };
        let dynamic = expected.starts_with('{') && expected.ends_with('}');
        if (dynamic && matches!(data, "" | "." | "..")) || (!dynamic && expected != data) {
            return false;
        }
    }
    segments.next().is_none()
}
fn template(
    method: &str,
    path: &str,
    op: &Value,
    warnings: &mut BTreeSet<String>,
) -> Result<Request> {
    let title = [text(&op["summary"]), text(&op["operationId"]), path]
        .into_iter()
        .find(|s| !s.trim().is_empty())
        .unwrap_or(path);
    let mut request = Request {
        method: method.into(),
        name: title.chars().take(100).collect(),
        url: format!(
            "{{{{base_url}}}}{}",
            path.replace('{', "{{").replace('}', "}}")
        ),
        body_type: "none".into(),
        ..Default::default()
    };
    for p in array(&op["parameters"]) {
        let key = text(&p["name"]);
        if key.is_empty() {
            warnings.insert("参数缺少名称，未生成请求值".into());
            continue;
        }
        let val = example(p).unwrap_or_else(|| sample(&p["schema"]));
        let value = if secret(key) {
            placeholder(key).into()
        } else if let Some(s) = val.as_str() {
            s.to_owned()
        } else {
            val.to_string()
        };
        match text(&p["in"]) {
            "header" => {
                request.headers.insert(key.into(), value);
            }
            "query" => {
                request.query.insert(key.into(), value);
            }
            "path" => {}
            _ => {
                warnings.insert("Cookie 或未知位置的参数仅用于文档".into());
            }
        }
    }
    if let Some(content) = op["requestBody"]["content"].as_object() {
        if let Some(media) = content.get("application/json") {
            let body = example(media).unwrap_or_else(|| sample(&media["schema"]));
            request.body_type = "json".into();
            request.body = Some(body.to_string());
        } else {
            warnings.insert("非 JSON 请求体仅保留文档，须在执行前补充用例输入".into());
        }
    }
    privacy::normalize(&mut request)?;
    http::validate_template(&request)?;
    Ok(request)
}

fn openapi(raw: &Value, warnings: &mut BTreeSet<String>) -> Result<Vec<Operation>> {
    let doc = crate::imports::parse(raw.clone())?;
    ensure!(
        text(&doc["openapi"]).starts_with("3."),
        "契约同步需要 OpenAPI 3.x 文档"
    );
    let paths = doc["paths"].as_object().context("缺少 paths 对象")?;
    let mut items = vec![];
    let mut budget = MAX_BYTES;
    for (path, route) in paths {
        ensure!(
            path.starts_with('/')
                && !path.starts_with("//")
                && !path.contains(['?', '#', '\\'])
                && path.len() <= 2048,
            "仅允许相对的 OpenAPI 路径，不能包含查询或主机"
        );
        let route = expand(&doc, route, &mut budget, 0, warnings, "")?;
        if route.get("$ref").is_some() {
            warnings.insert("无法解析的接口路径没有同步".into());
            continue;
        }
        for method in ["get", "post", "put", "delete", "patch", "head", "options"] {
            let Some(mut op) = route.get(method).cloned() else {
                continue;
            };
            ensure!(op.is_object(), "接口定义必须为对象");
            ensure!(items.len() < MAX_OPERATIONS, "每次同步最多 100 个接口");
            let mut parameters = BTreeMap::new();
            for p in array(&route["parameters"])
                .iter()
                .chain(array(&op["parameters"]))
            {
                parameters.insert((text(&p["in"]), text(&p["name"])), p.clone());
            }
            if !parameters.is_empty() {
                op["parameters"] = Value::Array(parameters.into_values().collect());
            }
            if op.get("security").is_none() && doc.get("security").is_some() {
                op["security"] =
                    expand(&doc, &doc["security"], &mut budget, 0, warnings, "security")?;
            }
            let mut schemes = json!({});
            for name in array(&op["security"])
                .iter()
                .filter_map(Value::as_object)
                .flat_map(|it| it.keys())
            {
                if let Some(scheme) = doc["components"]["securitySchemes"].get(name) {
                    schemes[name] = expand(&doc, scheme, &mut budget, 0, warnings, "")?;
                } else {
                    warnings.insert("存在未定义的认证方案，请补充认证要求".into());
                }
            }
            let method = method.to_ascii_uppercase();
            if op.get("responses").is_none() {
                warnings.insert("部分接口未声明响应结构，执行时不能判定契约通过".into());
                op["responses"] = json!({});
            }
            let responses = op["responses"]
                .as_object()
                .context("responses 应为状态码映射")?;
            for response in responses.values() {
                ensure!(response.is_object(), "响应定义应为对象");
                if let Some(media) = response.get("content") {
                    ensure!(
                        media
                            .as_object()
                            .is_some_and(|map| map.values().all(Value::is_object)),
                        "响应 content 必须为媒体类型与定义的映射"
                    );
                }
            }
            let request = template(&method, path, &op, warnings)?;
            items.push(Operation {
                method,
                path: path.clone(),
                dialect: text(&doc["openapi"]).to_owned(),
                operation: op,
                request,
                schemes,
                ..Default::default()
            });
        }
        if route.get("trace").is_some() {
            warnings.insert("TRACE 操作暂不支持".into());
        }
    }
    Ok(items)
}
fn from_template(id: Option<i64>, mut request: Request) -> Operation {
    let path = path_of(&request);
    let mut parameters = vec![];
    let mut query = request.query.clone();
    if let Some((_, q)) = request.url.split_once('?') {
        query.extend(form_urlencoded::parse(q.as_bytes()).into_owned());
    }
    for (location, map) in [("query", &query), ("header", &request.headers)] {
        for (key, value) in map {
            let comment = request.parameter_docs.get(&format!("{location}.{key}"));
            let mut item = json!({"in":location,"name":key,"description":comment.map_or("待补充",String::as_str),"schema":{},"x-review":"类型与必填性待补充"});
            if !secret(key) && !unsafe_text(value) {
                item["example"] = json!(value);
            }
            parameters.push(item);
        }
    }
    for key in path
        .split('/')
        .filter_map(|k| k.strip_prefix('{')?.strip_suffix('}'))
    {
        parameters.push(
            json!({"in":"path","name":key,"required":true,"schema":{},"description":"类型待补充"}),
        );
    }
    let summary = if unsafe_text(&request.name) {
        "[redacted]"
    } else {
        &request.name
    };
    let description = if unsafe_text(&request.description) {
        "[redacted]"
    } else {
        &request.description
    };
    let mut op =
        json!({"summary":summary,"description":description,"parameters":parameters,"responses":{}});
    if let Some(body) = request.body.as_deref()
        && let Ok(mut json) = serde_json::from_str::<Value>(body)
    {
        redact(&mut json);
        op["requestBody"] = json!({"description":"仅为示例，字段约束待补充","content":{"application/json":{"example":json}}});
    }
    if let Ok(mut value) = serde_json::from_str::<Value>(&request.response_example) {
        redact(&mut value);
        let code = request
            .expect
            .status
            .map_or_else(|| "default".into(), |n| n.to_string());
        op["responses"][code] = json!({"description":"模板示例，实际契约待补充","content":{"application/json":{"example":value}}});
    }
    let auth = if request.headers.keys().any(|k| privacy::sensitive(k)) {
        "使用临时身份变量，具体角色待补充"
    } else {
        ""
    };
    request.response_example.clear();
    Operation {
        method: request.method.clone(),
        path,
        request_id: id,
        request,
        operation: op,
        auth: auth.into(),
        ..Default::default()
    }
}

pub(super) fn read(
    app: &App,
    book: &Book,
    args: &Value,
    warnings: &mut BTreeSet<String>,
) -> Result<Vec<Operation>> {
    let run_ids = array(&args["run_ids"]);
    ensure!(run_ids.len() <= 10, "一次最多选取 10 次运行");
    let mut selected = run_ids
        .iter()
        .map(|v| app.store.get_run(v.as_i64().context("运行编号无效")?))
        .collect::<Result<Vec<_>>>()?;
    let mut items = if let Some(raw) = args.get("document") {
        openapi(raw, warnings)?
    } else if let Some(id) = args.get("operation_id") {
        vec![book.operations.get(text(id)).context("接口不存在")?.clone()]
    } else if let Some(id) = args.get("request_id") {
        let id = id.as_i64().context("请求编号无效")?;
        vec![from_template(Some(id), app.store.get_request(id)?.request)]
    } else if let Some(run) = selected.first() {
        vec![from_template(run.request_id, run.request.clone())]
    } else {
        bail!("请选择 OpenAPI、已存请求、已有接口或历史运行");
    };
    if args.get("document").is_some()
        && let Some(id) = args.get("request_id")
    {
        let id = id.as_i64().context("请求编号无效")?;
        let req = app.store.get_request(id)?.request;
        let path = path_of(&req);
        let mut matching = items
            .iter_mut()
            .filter(|op| op.method == req.method && op.path == path);
        let target = matching.next().context("模板方法与路径在契约中找不到")?;
        ensure!(matching.next().is_none(), "存在多个匹配模板");
        target.request_id = Some(id);
        target.request = req;
    }
    let index: BTreeMap<_, _> = items
        .iter()
        .enumerate()
        .map(|(i, o)| ((o.method.clone(), o.path.clone()), i))
        .collect();
    for run in selected.drain(..) {
        let key = (run.request.method.clone(), path_of(&run.request));
        let op = &mut items[*index
            .get(&key)
            .context("所选运行与契约的方法或路径不匹配")?];
        let Some(status) = run
            .response
            .status
            .filter(|_| !run.response.truncated && run.response.error.is_none())
        else {
            warnings.insert("不完整的运行记录未用于文档".into());
            continue;
        };
        let Ok(mut value) = serde_json::from_str::<Value>(&run.response.body) else {
            warnings.insert("非 JSON 正文未用作示例".into());
            continue;
        };
        redact(&mut value);
        if value.to_string().len() > 65536 {
            warnings.insert("超过 64 KiB 的历史示例已跳过".into());
            continue;
        }
        let mime = run
            .response
            .headers
            .get("content-type")
            .and_then(|v| v.split(';').next())
            .filter(|m| m.ends_with("json"))
            .unwrap_or("application/json");
        let response = &mut op.operation["responses"][status.to_string()];
        if response.get("description").is_none() {
            response["description"] = json!("历史示例，响应约束待补充");
        }
        response["content"][mime]["example"] = value;
    }
    Ok(items)
}

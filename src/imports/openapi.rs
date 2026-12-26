use super::*;

// Follow local JSON pointers only. Limit chains (including cycles) and never
// fetch a URL or resolve a filesystem path supplied by an imported document.
fn resolve<'a>(doc: &'a Value, mut v: &'a Value, plan: &mut Plan) -> &'a Value {
    for _ in 0..8 {
        let Some(reference) = v["$ref"].as_str() else {
            return v;
        };
        let Some(target) = reference
            .strip_prefix('#')
            .filter(|s| s.starts_with('/'))
            .and_then(|p| doc.pointer(p))
        else {
            break;
        };
        v = target;
    }
    plan.warn("外部、循环或无效的引用未展开，仅支持本地 $ref");
    &Value::Null
}

fn sample(v: &Value) -> Option<&Value> {
    v.get("example")
        .or_else(|| v.get("default"))
        .or_else(|| v["examples"].as_object()?.values().next()?.get("value"))
        .or_else(|| list(&v["examples"]).first())
        .or_else(|| list(&v["enum"]).first())
}

fn mime(v: &Value) -> Option<(&str, &Value)> {
    let content = v["content"].as_object()?;
    content
        .get_key_value("application/json")
        .or_else(|| content.iter().next())
        .map(|(k, v)| (k.as_str(), v))
}

fn base(doc: &Value, route: &Value, op: &Value) -> String {
    if let Some(server) = [op, route, doc]
        .into_iter()
        .map(|v| &v["servers"][0])
        .find(|s| s["url"].is_string())
    {
        let mut url = string(&server["url"]);
        if let Some(vars) = server["variables"].as_object() {
            for (k, v) in vars.iter().take(100) {
                let value = text(&v["default"]);
                if !value.is_empty()
                    && !privacy::sensitive(k)
                    && url.len() <= 8192
                    && value.len() <= 1024
                {
                    url = url.replace(&format!("{{{k}}}"), value);
                }
            }
        }
        return url;
    }
    let host = text(&doc["host"]);
    let path = text(&doc["basePath"]);
    if host.is_empty() {
        path.into()
    } else {
        format!(
            "{}://{host}{path}",
            doc["schemes"][0].as_str().unwrap_or("https")
        )
    }
}

pub(super) fn load(doc: &Value, plan: &mut Plan) -> Result<()> {
    let paths = doc["paths"]
        .as_object()
        .ok_or_else(|| anyhow!("缺少 paths"))?;
    let title = doc["info"]["title"].as_str().unwrap_or("OpenAPI");
    if doc.get("security").is_some() {
        plan.warn("未导入鉴权配置，请通过请求头和临时变量设置鉴权");
    }
    for (path, route) in paths {
        let route = resolve(doc, route, plan);
        let Some(operations) = route.as_object() else {
            plan.skip("路径定义无效");
            continue;
        };
        for (method, op) in operations {
            if method == "trace" {
                plan.skip("不支持 TRACE 方法");
                continue;
            }
            if !matches!(
                method.as_str(),
                "get" | "post" | "put" | "patch" | "delete" | "options" | "head"
            ) {
                continue;
            }
            if !op.is_object() {
                plan.skip("操作定义无效");
                continue;
            }
            if list(&op["parameters"]).len() + list(&route["parameters"]).len() > 256 {
                plan.skip("已跳过参数超过 256 项的接口");
                continue;
            }
            if op.get("security").is_some() {
                plan.warn("未导入鉴权配置，请通过请求头和临时变量设置鉴权");
            }
            // With origin conversion enabled, keep per-operation origins and
            // path prefixes until the whole collection has been inspected.
            let server = if plan.base.is_empty() || plan.use_base_url {
                base(doc, route, op)
            } else {
                plan.base.clone()
            };
            let mut url = format!(
                "{}/{}",
                server.trim_end_matches('/'),
                path.trim_start_matches('/')
            );
            if url.len() > 8192 {
                plan.skip("已跳过地址超过 8192 字节的接口");
                continue;
            }
            // Convert path placeholders even when the author omitted parameters.
            for key in path
                .split('/')
                .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
                .filter(|key| !key.is_empty() && !key.contains(['{', '}']))
            {
                if !url.contains(&format!("{{{{{key}}}}}")) {
                    url = url.replace(&format!("{{{key}}}"), &format!("{{{{{key}}}}}"));
                }
            }
            let mut r = Request {
                name: op["summary"]
                    .as_str()
                    .or_else(|| op["operationId"].as_str())
                    .unwrap_or(path)
                    .into(),
                collection: op["tags"][0].as_str().unwrap_or(title).into(),
                method: method.to_ascii_uppercase(),
                url,
                description: description(op),
                ..Default::default()
            };
            let mut supported = true;
            let mut parameter_bytes = 0;
            for entry in list(&route["parameters"])
                .iter()
                .chain(list(&op["parameters"]))
            {
                let p = resolve(doc, entry, plan);
                let location = text(&p["in"]);
                if location == "body" {
                    supported &= body(doc, p, "application/json", &mut r, plan);
                    continue;
                }
                if !matches!(location, "path" | "header" | "query" | "formData") {
                    plan.warn("未导入 Cookie 或未知类型的参数");
                    continue;
                }
                let key = text(&p["name"]);
                let schema = resolve(doc, &p["schema"], plan);
                let mut note = description(p);
                if p["required"] == true {
                    note = format!("必填 · {note}");
                }
                if p["type"] == "file" || schema["format"] == "binary" {
                    if location != "formData" || key.len() > 250 || note.len() > 4096 {
                        supported = false;
                        break;
                    }
                    file(&mut r, key, &note);
                    continue;
                }
                let value = sample(p)
                    .or_else(|| sample(schema))
                    .map(string)
                    .unwrap_or_default();
                if location == "path" && !value.is_empty() && !privacy::sensitive(key) {
                    note.push_str(&format!(" 示例：{value}"));
                }
                parameter_bytes += key.len() + value.len() + note.len();
                ensure!(
                    parameter_bytes <= 256 * 1024,
                    "引用展开后的参数超过 256 KiB"
                );
                let location = if location == "formData" {
                    "field"
                } else {
                    location
                };
                plan.param(&mut r, location, key, value, note);
            }
            if !r.fields.is_empty() || !r.missing_files.is_empty() {
                r.body_type = "multipart".into();
            }
            if let Some(input) = op.get("requestBody") {
                let input = resolve(doc, input, plan);
                if let Some((kind, media)) = mime(input) {
                    supported &= body(doc, media, kind, &mut r, plan);
                } else {
                    supported = false;
                }
            }
            if !supported {
                plan.skip("已跳过不支持的文件或请求体类型");
                continue;
            }
            if let Some(responses) = op["responses"].as_object() {
                let preferred = responses
                    .iter()
                    .find(|(code, _)| code.starts_with('2'))
                    .or_else(|| responses.iter().next());
                if let Some((_, response)) = preferred {
                    let res = resolve(doc, response, plan);
                    let example = if let Some((_, media)) = mime(res) {
                        let schema = resolve(doc, &media["schema"], plan);
                        sample(media).or_else(|| sample(schema))
                    } else {
                        res["examples"]
                            .as_object()
                            .and_then(|v| v.values().next())
                            .or_else(|| sample(res))
                    };
                    if let Some(example) = example {
                        r.response_example = string(example);
                    }
                }
            }
            plan.add(r)?;
        }
    }
    Ok(())
}

fn body(doc: &Value, media: &Value, kind: &str, r: &mut Request, plan: &mut Plan) -> bool {
    let schema = resolve(doc, &media["schema"], plan);
    if schema.is_null() && media["schema"].get("$ref").is_some() {
        return false;
    }
    if kind == "application/octet-stream" || schema["format"] == "binary" {
        r.body_type = "binary".into();
        r.headers.insert("Content-Type".into(), kind.into());
        file(r, "file", &description(schema));
        return true;
    }
    let mut examples = serde_json::Map::new();
    let mut bytes = 0;
    let explicit = sample(media).or_else(|| sample(schema));
    if let Some(props) = schema["properties"].as_object() {
        if props.len() > 256 {
            return false;
        }
        let required: BTreeSet<_> = list(&schema["required"])
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for (key, p) in props {
            let field = resolve(doc, p, plan);
            let mut note = description(field);
            if required.contains(key.as_str()) {
                note = format!("必填 · {note}");
            }
            if note.len() > 4096 || key.len() > 250 {
                return false;
            }
            let item = resolve(doc, &field["items"], plan);
            if field["format"] == "binary" || field["type"] == "file" || item["format"] == "binary"
            {
                if kind != "multipart/form-data" {
                    return false;
                }
                file(r, key, &note);
                continue;
            }
            let prefix = if kind == "multipart/form-data" {
                "field"
            } else {
                "body"
            };
            r.parameter_docs.insert(format!("{prefix}.{key}"), note);
            if explicit.is_none()
                && let Some(value) = sample(field)
            {
                bytes += value.to_string().len();
                if bytes > 256 * 1024 {
                    return false;
                }
                examples.insert(key.clone(), value.clone());
            }
        }
    }
    let has_examples = !examples.is_empty();
    let fallback = Value::Object(examples);
    let example = explicit.unwrap_or(&fallback);
    if kind == "multipart/form-data" || kind == "application/x-www-form-urlencoded" {
        let Some(values) = example.as_object() else {
            return false;
        };
        let fields = values.iter().map(|(k, v)| (k.clone(), string(v)));
        if kind == "multipart/form-data" {
            r.body_type = "multipart".into();
            r.fields = fields.collect();
            for key in &r.missing_files {
                r.fields.remove(key);
            }
        } else {
            r.body_type = "form".into();
            r.body = Some(plan.form(fields));
        }
    } else {
        r.body_type = if kind == "application/json" || kind.ends_with("+json") {
            "json"
        } else if kind.contains("xml") {
            "xml"
        } else if kind.starts_with("text/") {
            "text"
        } else {
            return false;
        }
        .into();
        if explicit.is_some() || has_examples {
            r.body = Some(if r.body_type == "json" {
                example.to_string()
            } else {
                string(example)
            });
        } else {
            plan.warn("部分请求只有结构定义，未填充请求正文");
        }
        if kind != "application/json" {
            r.headers.insert("Content-Type".into(), kind.into());
        }
    }
    true
}

use super::*;

pub(super) fn load(doc: &Value, apifox: bool, plan: &mut Plan) -> Result<()> {
    let label = text(&doc["info"]["name"]);
    let root = if label.is_empty() {
        "导入的接口"
    } else {
        label
    };
    if !apifox && let Some(schema) = doc["info"]["schema"].as_str() {
        ensure!(schema.contains("v2."), "仅支持 Postman Collection 2.x");
    }
    for key in [
        "commonScripts",
        "variable",
        "environments",
        "globalVariables",
        "requestCollection",
    ] {
        if !list(&doc[key]).is_empty() {
            plan.warn("仅导入接口定义，环境、变量、脚本和独立测试用例未导入");
        }
    }
    warnings(doc, plan);
    walk(
        list(&doc[if apifox { "apiCollection" } else { "item" }]),
        apifox,
        root,
        0,
        plan,
    )
}

fn warnings(v: &Value, plan: &mut Plan) {
    if [
        "event",
        "preProcessors",
        "postProcessors",
        "mockScript",
        "cases",
    ]
    .iter()
    .any(|&key| !list(&v[key]).is_empty() || !text(&v[key]).is_empty())
    {
        plan.warn("已跳过脚本、前后置处理和测试用例，未执行任何脚本");
    }
    if !matches!(text(&v["auth"]["type"]), "" | "noauth" | "inherit") {
        plan.warn("未导入独立鉴权配置，请通过请求头和临时变量设置鉴权");
    }
}

fn walk(nodes: &[Value], apifox: bool, parent: &str, depth: usize, plan: &mut Plan) -> Result<()> {
    ensure!(depth < 32, "集合嵌套超过 32 层");
    for node in nodes {
        warnings(node, plan);
        let label = text(&node["name"]);
        let children = &node[if apifox { "items" } else { "item" }];
        if children.is_array() {
            let folder = if label.is_empty() || label == parent {
                parent.to_string()
            } else if depth == 0 {
                label.to_string()
            } else {
                format!("{parent} / {label}")
            };
            walk(list(children), apifox, &folder, depth + 1, plan)?;
            continue;
        }
        let api = &node[if apifox { "api" } else { "request" }];
        if !api.is_object() && !api.is_string() {
            plan.skip("已跳过非 HTTP 或无请求定义的项目");
            continue;
        }
        warnings(api, plan);
        let mut r = Request {
            name: label.into(),
            collection: parent.into(),
            description: description(api),
            method: api["method"].as_str().unwrap_or("GET").into(),
            ..Default::default()
        };
        if r.description.is_empty() {
            r.description = description(node);
        }
        if apifox {
            r.url = text(&api["path"]).into();
            for key in ["path", "query", "header", "cookie"] {
                params(list(&api["parameters"][key]), key, &mut r, plan);
            }
            if !body(&api["requestBody"], true, &mut r, plan) {
                continue;
            }
            r.response_example = string(&api["responseExamples"][0]["data"]);
            if r.response_example.is_empty() {
                r.response_example = string(&api["responses"][0]["example"]);
            }
        } else {
            postman_url(api, &mut r, plan);
            params(list(&api["header"]), "header", &mut r, plan);
            if let Some(raw) = api["header"].as_str() {
                for line in raw.lines() {
                    if let Some((key, value)) = line.split_once(':') {
                        plan.param(
                            &mut r,
                            "header",
                            key.trim(),
                            value.trim().into(),
                            String::new(),
                        );
                    }
                }
            }
            if !body(&api["body"], false, &mut r, plan) {
                continue;
            }
            r.response_example = string(&node["response"][0]["body"]);
        }
        if list(&api["responseExamples"]).len() > 1 || list(&node["response"]).len() > 1 {
            plan.warn("多个响应示例只保留首个");
        }
        if r.missing_files.is_empty()
            && (!list(&api["files"]).is_empty() || !list(&api["body"]["files"]).is_empty())
        {
            plan.skip("已跳过无法识别附件类型的接口");
            continue;
        }
        plan.add(r)?;
    }
    Ok(())
}

fn postman_url(api: &Value, r: &mut Request, plan: &mut Plan) {
    let url = &api["url"];
    let mut raw = if api.is_string() {
        text(api)
    } else if url.is_string() {
        text(url)
    } else {
        text(&url["raw"])
    }
    .to_owned();
    if raw.is_empty() {
        let join = |v: &Value, sep: &str| {
            if v.is_string() {
                string(v)
            } else {
                list(v).iter().map(string).collect::<Vec<_>>().join(sep)
            }
        };
        let host = join(&url["host"], ".");
        let mut base = if host.is_empty() || host.starts_with("{{") {
            host
        } else {
            format!("{}://{host}", url["protocol"].as_str().unwrap_or("https"))
        };
        if !text(&url["port"]).is_empty() {
            base.push(':');
            base.push_str(text(&url["port"]));
        }
        let path = join(&url["path"], "/");
        if !base.is_empty() || !path.is_empty() {
            raw = format!("{base}/{path}");
        }
    }
    let (path, query) = raw.split_once('?').unwrap_or((&raw, ""));
    let mut segments = Vec::new();
    for s in path.split('/') {
        segments.push(if let Some(key) = s.strip_prefix(':') {
            format!("{{{{{key}}}}}")
        } else {
            s.to_owned()
        });
    }
    r.url = segments.join("/");
    if !list(&url["query"]).is_empty() {
        params(list(&url["query"]), "query", r, plan);
    } else {
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            plan.param(r, "query", &key, value.into_owned(), String::new());
        }
    }
    params(list(&url["variable"]), "path", r, plan);
}

fn params(items: &[Value], location: &str, r: &mut Request, plan: &mut Plan) {
    for v in items {
        if v["disabled"] == true || v["enable"] == false {
            continue;
        }
        let key = v["name"]
            .as_str()
            .or_else(|| v["key"].as_str())
            .unwrap_or_default()
            .trim();
        if location == "cookie" {
            plan.warn("未导入 Cookie，请通过临时变量设置");
            continue;
        }
        let mut doc = description(v);
        if v["required"] == true {
            doc = format!("必填 · {doc}");
        }
        if location == "field" && (v["type"] == "file" || v["format"] == "binary") {
            // Keep only field names, never imported paths, IDs or file contents.
            for _ in 0..list(&v["src"]).len().clamp(1, 9) {
                file(r, key, &doc);
            }
            continue;
        }
        let value = ["value", "sampleValue", "example", "default"]
            .iter()
            .find_map(|k| v.get(k).filter(|v| !v.is_null()))
            .map(string)
            .unwrap_or_default();
        if location == "path" && !value.is_empty() && !privacy::sensitive(key) {
            doc = format!("{doc} 示例：{value}").trim().into();
        }
        plan.param(r, location, key, value, doc);
    }
}

fn body(b: &Value, apifox: bool, r: &mut Request, plan: &mut Plan) -> bool {
    if b["disabled"] == true {
        return true;
    }
    let kind = text(&b[if apifox { "type" } else { "mode" }]);
    match kind {
        "" | "none" => {}
        "file" | "binary" | "application/octet-stream" => {
            r.body_type = "binary".into();
            file(r, "file", &description(b));
        }
        "formdata" | "multipart/form-data" | "urlencoded" | "application/x-www-form-urlencoded" => {
            let fields = list(&b[if apifox { "parameters" } else { kind }]);
            params(fields, "field", r, plan);
            if matches!(kind, "urlencoded" | "application/x-www-form-urlencoded") {
                r.body_type = "form".into();
                r.body = Some(plan.form(std::mem::take(&mut r.fields)));
            } else {
                r.body_type = "multipart".into();
            }
        }
        "raw" | "json" | "application/json" | "text/plain" | "text" | "application/xml" | "xml"
        | "text/xml" => {
            let example = if apifox {
                [
                    &b["examples"][0]["value"],
                    &b["example"],
                    &b["data"],
                    &b["raw"],
                    &b["jsonSchema"]["example"],
                ]
                .into_iter()
                .find(|v| !v.is_null())
                .map(string)
            } else {
                Some(string(&b["raw"]))
            };
            let lang = text(&b["options"]["raw"]["language"]);
            r.body_type = if kind.contains("json") || lang == "json" {
                "json"
            } else if kind.contains("xml") || lang == "xml" || privacy::is_xml(r) {
                "xml"
            } else {
                "text"
            }
            .into();
            r.body = example.filter(|v| !v.is_empty());
            if apifox && let Some(props) = b["jsonSchema"]["properties"].as_object() {
                for (k, v) in props {
                    r.parameter_docs.insert(format!("body.{k}"), description(v));
                }
                if r.body.is_none() {
                    plan.warn("部分请求只有结构定义，未填充请求正文");
                }
            }
        }
        _ => {
            plan.skip("已跳过不支持的正文类型（如 GraphQL）");
            return false;
        }
    }
    true
}

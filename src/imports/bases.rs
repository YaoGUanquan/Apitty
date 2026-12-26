use super::*;
use std::collections::BTreeMap;
use url::Url;

// Only consider collection variables used as a complete URL prefix. Never
// interpolate arbitrary values (including credentials) from the source.
fn variables(doc: &Value) -> BTreeMap<&str, Option<&str>> {
    let mut values = BTreeMap::new();
    for entry in list(&doc["variable"]) {
        let key = text(&entry["key"]);
        if key.is_empty() || key.len() > 100 || entry["disabled"] == true {
            continue;
        }
        let value = text(&entry["value"]);
        let safe = (!privacy::sensitive(key)
            && !text(&entry["type"]).eq_ignore_ascii_case("secret")
            && value.len() <= 8192
            && !value.contains(['?', '#', '{', '}']))
        .then_some(value);
        values
            .entry(key)
            .and_modify(|prior| {
                if *prior != safe {
                    *prior = None;
                }
            })
            .or_insert(safe);
    }
    values
}

// Parse just the origin. URL serialization of the path would percent-encode
// {{id}} or change the spelling of already encoded path segments.
fn split(raw: &str) -> Option<(String, &str)> {
    let (scheme, rest) = raw.split_once("://")?;
    let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    if authority.is_empty()
        || authority.contains(['@', '{', '}'])
        || raw.contains(['\\', '#'])
        || raw.contains(char::is_control)
    {
        return None;
    }
    let url = Url::parse(&format!("{scheme}://{authority}")).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return None;
    }
    Some((url.origin().ascii_serialization(), path))
}

pub(super) fn apply(plan: &mut Plan, doc: &Value, postman: bool) -> Result<BTreeSet<String>> {
    let mut origins = BTreeSet::new();
    if !plan.use_base_url {
        return Ok(origins);
    }
    let vars = if postman {
        variables(doc)
    } else {
        BTreeMap::new()
    };
    let mut rewrites = Vec::new();
    let mut unresolved = false;
    let mut conflicting_base = false;
    for (index, request) in plan.items.iter().enumerate() {
        let raw = &request.url;
        let (origin, path) =
            if let Some((name, suffix)) = raw.strip_prefix("{{").and_then(|s| s.split_once("}}")) {
                let Some((origin, prefix)) = vars
                    .get(name)
                    .copied()
                    .flatten()
                    .and_then(split)
                    .filter(|_| suffix.is_empty() || suffix.starts_with(['/', '?']))
                else {
                    unresolved |= name != "base_url" || vars.contains_key(name);
                    // An exported {{base_url}} deliberately has no environment
                    // value. A literal origin elsewhere cannot define it.
                    conflicting_base |= name == "base_url";
                    continue;
                };
                (origin, format!("{}{suffix}", prefix.trim_end_matches('/')))
            } else if let Some((origin, path)) = split(raw) {
                (origin, path.to_owned())
            } else {
                unresolved = true;
                continue;
            };
        origins.insert(origin);
        rewrites.push((
            index,
            format!("{{{{base_url}}}}/{}", path.trim_start_matches('/')),
        ));
    }
    if unresolved {
        plan.warn("部分前置变量未定义、存在冲突或无法安全识别，已保留原模板，请核对环境变量");
    }
    if origins.len() > 1 {
        plan.warn("存在多个前置地址，已保留原地址和变量，未合并到 {{base_url}}。请按来源分别导入");
        return Ok(origins);
    }
    if conflicting_base && !rewrites.is_empty() {
        plan.warn("集合中已有接口使用来源不明的 {{base_url}}，未替换其他接口的前置地址");
        return Ok(BTreeSet::new());
    }
    if !rewrites.is_empty() {
        plan.warn("已使用 {{base_url}}，请在环境中设置前置地址，接口路径已保留原路径前缀");
    }
    for (index, url) in rewrites {
        let request = &mut plan.items[index];
        plan.bytes -= serde_json::to_vec(&request.url)?.len();
        request.url = url;
        privacy::normalize(request)?;
        http::validate_template(request)?;
        plan.bytes += serde_json::to_vec(&request.url)?.len();
    }
    ensure!(
        plan.bytes <= 4 * 1024 * 1024,
        "转换后请求合计超过 4 MiB，请拆分文档"
    );
    Ok(origins)
}

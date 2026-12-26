//! Secondary filtering for the legacy report, Markdown and HAR exporters.
//! Private metadata (including the output location) stays outside the payload.
use super::{App, private_path};
use crate::privacy::sensitive;
use anyhow::{Result, bail, ensure};
use serde_json::Value;

fn masked(key: &str, mask: &[&str]) -> bool {
    sensitive(key) || mask.iter().any(|k| key.eq_ignore_ascii_case(k))
}

fn secret(text: &str, mask: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("-----begin ") && lower.contains("private key") {
        return true;
    }
    let allowed = |value: &str| {
        let value = value.trim_start_matches([' ', '\t', '"', '\'']);
        let value = value
            .strip_prefix("bearer ")
            .or_else(|| value.strip_prefix("basic "))
            .unwrap_or(value);
        value.is_empty()
            || value.starts_with("{{")
            || value.starts_with("[redacted]")
            || value.starts_with("\\[redacted\\]")
            || value.trim_end_matches([' ', '}']) == "null"
    };
    for key in ["bearer ", "basic "] {
        if lower
            .match_indices(key)
            .any(|(i, _)| !allowed(&lower[i + key.len()..]))
        {
            return true;
        }
    }
    // The legacy Markdown renderer emits parameter names as `query.field`,
    // `header.field` or `field.field` in the first column.
    if lower
        .lines()
        .filter_map(|line| line.strip_prefix('|'))
        .any(|line| {
            let mut columns = line.split('|').map(str::trim);
            let Some((_, key)) = columns.next().and_then(|v| v.split_once('.')) else {
                return false;
            };
            masked(&key.replace('\\', ""), mask) && !allowed(columns.next().unwrap_or_default())
        })
    {
        return true;
    }
    lower.split(['?', '&', ',', '{', '\n', ';']).any(|pair| {
        pair.split_once(['=', ':']).is_some_and(|(key, value)| {
            let key = key.trim_matches([' ', '\t', '"', '\'', '\\']);
            masked(key, mask) && !allowed(value)
        })
    })
}

fn scrub(value: &mut Value, mask: &[&str]) {
    match value {
        Value::Object(map) => {
            let private_pair = map
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|key| masked(key, mask));
            for (key, item) in map {
                if masked(key, mask) || (key == "value" && private_pair) {
                    *item = Value::from("[redacted]");
                } else if matches!(key.as_str(), "path" | "file_filter")
                    && let Some(path) = item.as_str()
                    && (path.starts_with('/') || private_path(path))
                {
                    *item = Value::from(path.rsplit(['/', '\\']).next().unwrap_or_default());
                } else {
                    scrub(item, mask);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| scrub(item, mask)),
        Value::String(text) if private_path(text) || secret(text, mask) => {
            *text = "[redacted]".into()
        }
        _ => (),
    }
}

pub(super) fn prepare(app: &App, ext: &str, input: &str) -> Result<String> {
    ensure!(input.len() <= 10 * 1024 * 1024, "文件过大，请分批导出");
    let settings: Value = app.store.setting("qa.retention")?;
    let mask: Vec<_> = settings["mask"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    match ext {
        "json" | "har" => {
            let mut data: Value =
                serde_json::from_str(input).map_err(|_| anyhow::anyhow!("导出的 JSON 无效"))?;
            scrub(&mut data, &mask);
            Ok(serde_json::to_string_pretty(&data)?)
        }
        "md" | "txt" | "csv" => {
            ensure!(
                !private_path(input) && !secret(input, &mask),
                "可能含有本地路径或凭据，请移除或替换为变量后重试"
            );
            Ok(input.to_owned())
        }
        _ => bail!("仅支持导出 Markdown、JSON、HAR、CSV 和纯文本"),
    }
}

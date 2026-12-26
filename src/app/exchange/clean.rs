use super::outputs;
use crate::privacy;
use serde_json::Value;
use std::collections::BTreeSet;

const MASKED: &str = "敏感字段、脚本片段和本地路径已移除或遮盖。";

pub(super) struct Filter {
    mask: BTreeSet<String>,
    pub warnings: BTreeSet<&'static str>,
}

impl Filter {
    pub fn new(policy: &Value) -> Self {
        let mask = policy["mask"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|k| k.trim().to_ascii_lowercase())
            .collect();
        Self {
            mask,
            warnings: BTreeSet::new(),
        }
    }
    fn masked(&self, key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        privacy::sensitive(&key)
            || self.mask.contains(&key)
            || matches!(
                key.as_str(),
                "email"
                    | "phone"
                    | "mobile"
                    | "address"
                    | "ssn"
                    | "idcard"
                    | "fullname"
                    | "realname"
                    | "手机号"
                    | "身份证"
                    | "姓名"
                    | "pwd"
                    | "authorization"
                    | "cookie"
                    | "set-cookie"
                    | "script"
                    | "scripts"
                    | "prescript"
                    | "postscript"
                    | "prerequestscript"
                    | "mockscript"
            )
    }
    fn risky(&self, text: &str) -> bool {
        outputs::private_path(text) || self.unsafe_content(text)
    }
    fn unsafe_content(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.contains("file://")
            || lower.contains("-----begin ")
            || [
                "bearer ",
                "basic ",
                "<script",
                "javascript:",
                "pm.sendrequest(",
                "pm.environment.",
                "pm.test(",
            ]
            .iter()
            .any(|s| lower.contains(s))
            || lower
                .split(['&', '?', '\n', '{', ',', ';', '<', ' '])
                .any(|pair| {
                    pair.split_once(['=', ':', '>']).is_some_and(|(k, _)| {
                        self.masked(k.trim_matches(['\t', '"', '\'', '\\', '/']))
                    })
                })
    }
    pub fn hidden(&mut self, key: &str) -> bool {
        let hide = self.masked(key) || self.risky(key);
        if hide {
            self.warnings.insert(MASKED);
        }
        hide
    }
    pub fn label(&mut self, text: &str) -> String {
        if self.risky(text) {
            self.warnings.insert(MASKED);
            "[redacted]".into()
        } else {
            text.to_owned()
        }
    }
    pub fn safe_path(&self, path: &str) -> bool {
        // A saved HTTP template can legitimately contain /home/ or /Users/.
        // Keep filesystem heuristics on free text, never on a route segment.
        let http = path.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
        });
        (http || path.starts_with("{{"))
            && !path.contains('\\')
            && !self.unsafe_content(path)
            && !path.split('/').any(|s| {
                (s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.ends_with(':'))
                    || (s.starts_with("{{") && self.masked(s.trim_matches(['{', '}'])))
            })
    }
    fn scrub(&mut self, v: &mut Value) {
        match v {
            Value::Object(fields) => {
                let pair = ["name", "key"].iter().any(|k| {
                    fields
                        .get(*k)
                        .and_then(Value::as_str)
                        .is_some_and(|s| self.masked(s))
                });
                fields.retain(|k, _| {
                    if self.risky(k) {
                        self.warnings.insert(MASKED);
                        false
                    } else {
                        true
                    }
                });
                for (k, item) in fields {
                    if self.masked(k) || pair && k == "value" {
                        *item = Value::Null;
                        self.warnings.insert(MASKED);
                    } else {
                        self.scrub(item);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| self.scrub(i)),
            Value::String(s) => *s = self.label(s),
            _ => (),
        }
    }
    // Preserve exact JSON text (including integer precision) if no field changed.
    pub fn payload(&mut self, text: &str) -> String {
        if let Ok(mut data) = serde_json::from_str::<Value>(text) {
            let before = data.clone();
            self.scrub(&mut data);
            if before == data {
                text.to_owned()
            } else {
                data.to_string()
            }
        } else if text.trim_start().starts_with(['{', '[']) && !text.trim_start().starts_with("{{")
        {
            self.warnings
                .insert("无法解析的 JSON 已遮盖，请补全请求或示例。");
            "[redacted]".into()
        } else {
            self.label(text)
        }
    }
}

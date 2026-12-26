use super::*;

struct Fields<'a> {
    visible: BTreeSet<&'a str>,
    forbidden: BTreeSet<&'a str>,
    internal: BTreeSet<&'a str>,
    unexpected: bool,
    private: bool,
    detail: bool,
    remaining: usize,
}

impl Fields<'_> {
    // Traverse JSON locally; never copy an untrusted field name, value, header or path into a finding.
    fn visit(&mut self, body: &Value, path: &str) -> bool {
        if self.remaining == 0 || path.len() > 512 {
            return false;
        }
        self.remaining -= 1;
        self.private |= self.forbidden.contains(path);
        match body {
            Value::Object(fields) if !fields.is_empty() => {
                for (name, value) in fields {
                    if name.len() > 256 {
                        return false;
                    }
                    self.detail |= self.internal.contains(name.as_str()) && !value.is_null();
                    let child = format!("{path}/{}", name.replace('~', "~0").replace('/', "~1"));
                    if !self.visit(value, &child) {
                        return false;
                    }
                }
            }
            Value::Array(items) if !items.is_empty() => {
                let child = format!("{path}/*");
                for value in items {
                    if !self.visit(value, &child) {
                        return false;
                    }
                }
            }
            _ => self.unexpected |= !self.visible.contains(path),
        }
        true
    }
}

impl Rule {
    pub(super) fn evaluate(&self, outcome: &Outcome) -> (&'static str, &'static str, Vec<Value>) {
        let mut checks = Vec::new();
        let mut test = |label: &str,
                        ok: bool,
                        expected: Value,
                        actual: Value,
                        priority: &str,
                        fix: &str| {
            let mut check = json!({"path":self.id,"label":label,"passed":ok,"expected":expected,"actual":actual});
            if !ok {
                check["priority"] = json!(priority);
                check["remedy"] = json!(fix);
            }
            checks.push(check);
        };
        if outcome.error.is_some() || outcome.status.is_none() {
            test(
                "服务响应",
                false,
                json!(self.status),
                json!(outcome.status),
                "环境异常",
                "检查测试环境可用性后复测",
            );
            return ("blocked", "environment_error", checks);
        }
        if outcome.truncated {
            test(
                "完整响应",
                false,
                json!("完整"),
                json!("截断"),
                "证据不足",
                "缩小样例，使用完整响应复测",
            );
            return ("blocked", "insufficient_evidence", checks);
        }
        let outage = outcome.status.is_some_and(|s| s >= 500);
        test(
            "访问策略 · HTTP",
            outcome.status == Some(self.status),
            json!(self.status),
            json!(outcome.status),
            if outage {
                "环境异常"
            } else {
                "高：访问结果偏离策略"
            },
            if outage {
                "先核对服务可用性"
            } else {
                "核对该角色和固定资源的授权规则"
            },
        );
        if !self.required_headers.is_empty() {
            let missing: Vec<_> = self
                .required_headers
                .iter()
                .filter(|header| {
                    outcome
                        .headers
                        .get(&header.to_ascii_lowercase())
                        .is_none_or(|v| v.trim().is_empty())
                })
                .map(String::as_str)
                .collect();
            test(
                "必要响应头",
                missing.is_empty(),
                json!(self.required_headers.len()),
                json!(if missing.is_empty() {
                    "全部存在".to_owned()
                } else {
                    format!(
                        "缺少 {} 项：{}",
                        missing.len(),
                        missing.join(", ").chars().take(100).collect::<String>()
                    )
                }),
                "中：响应头缺失",
                "核对该接口及网关的响应头配置",
            );
        }
        let Ok(body) = serde_json::from_str::<Value>(&outcome.body) else {
            test(
                "业务结果",
                false,
                json!("JSON"),
                json!("无法判定"),
                "待人工确认",
                "核对响应格式或重定向，未跟随跳转",
            );
            return (
                "blocked",
                if outage {
                    "environment_error"
                } else {
                    "manual_review"
                },
                checks,
            );
        };
        let ok = body.pointer(&self.business) == Some(&self.expected);
        test(
            &format!("业务结果 {}", self.business),
            ok,
            json!("符合策略"),
            json!(if ok { "匹配" } else { "缺失或不匹配" }),
            "高：业务结果偏离策略",
            "核对业务授权及拒绝响应",
        );
        let mut fields = Fields {
            visible: self.visible.iter().map(String::as_str).collect(),
            forbidden: self.forbidden.iter().map(String::as_str).collect(),
            internal: self.internal_keys.iter().map(String::as_str).collect(),
            unexpected: false,
            private: false,
            detail: false,
            remaining: 4096,
        };
        if !fields.visit(&body, "") {
            test(
                "响应字段",
                false,
                json!("完整检查"),
                json!("超过检查上限"),
                "证据不足",
                "缩小测试样例后重试",
            );
            return ("blocked", "insufficient_evidence", checks);
        }
        test(
            "可见字段",
            !fields.unexpected,
            json!("仅允许字段"),
            json!(if fields.unexpected {
                "含未授权字段，值已遮盖"
            } else {
                "符合"
            }),
            "高：超出可见范围",
            "按角色缩减响应字段",
        );
        if !self.forbidden.is_empty() {
            test(
                "禁止返回的字段",
                !fields.private,
                json!("不存在"),
                json!(if fields.private {
                    "已出现，值已遮盖"
                } else {
                    "不存在"
                }),
                "高：含禁止返回的字段",
                "修正响应字段投影与脱敏规则",
            );
        }
        if !self.internal_keys.is_empty() {
            test(
                "内部错误详情",
                !fields.detail,
                json!("不展示"),
                json!(if fields.detail {
                    "已出现，详情已遮盖"
                } else {
                    "未出现"
                }),
                "中：含内部错误字段",
                "使用统一错误码与公开提示",
            );
        }
        if outage {
            ("blocked", "environment_error", checks)
        } else if checks.iter().all(|v| v["passed"] == true) {
            ("passed", "compliant", checks)
        } else {
            ("failed", "policy_mismatch", checks)
        }
    }
}

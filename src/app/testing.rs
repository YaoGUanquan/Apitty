use super::*;
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

mod coverage;
mod load;
mod runner;
pub(super) use load::Load;
pub(super) use runner::init_profiles;

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    total: usize,
    concurrency: usize,
    rate: usize,
    min_coverage: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            total: 20,
            concurrency: 2,
            rate: 10,
            min_coverage: 80.0,
        }
    }
}

impl Settings {
    fn validate(&self) -> Result<()> {
        ensure!((1..=10000).contains(&self.total), "请求总数范围 1–10000");
        ensure!((1..=32).contains(&self.concurrency), "并发数范围 1–32");
        ensure!((1..=200).contains(&self.rate), "每秒最多 1–200 次请求");
        ensure!(
            (0.0..=100.0).contains(&self.min_coverage),
            "行覆盖率阈值范围 0–100"
        );
        Ok(())
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Case {
    name: String,
    variables: Variables,
    query: Variables,
    headers: Variables,
    body: Option<String>,
    expect: Option<Expectations>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    id: Option<i64>,
    request: Option<Request>,
    environment: Option<String>,
    #[serde(default)]
    variables: Variables,
    cases: Vec<Case>,
    #[serde(default)]
    stop_on_failure: bool,
}

impl App {
    pub(super) fn testing(&self, name: &str, args: Value) -> Result<Value> {
        match name {
            "list_test_profiles" => {
                ensure!(args == json!({}), "该操作不接受参数");
                runner::list()
            }
            "run_whitebox" => runner::run(&self.store, args),
            "list_reports" | "get_test_settings" => {
                ensure!(args == json!({}), "该操作不接受参数");
                if name == "list_reports" {
                    self.store.reports()
                } else {
                    Ok(to_value(self.store.setting::<Settings>("tests")?)?)
                }
            }
            "get_report" => self.store.get_report(parse::<Id>(args)?.id),
            "save_test_settings" => {
                let mut settings = to_value(self.store.setting::<Settings>("tests")?)?;
                for (key, value) in args.as_object().context("设置格式不正确")? {
                    settings[key] = value.clone();
                }
                let settings: Settings = parse(settings)?;
                settings.validate()?;
                self.store.set_setting("tests", &settings)?;
                Ok(to_value(settings)?)
            }
            "check_coverage" => coverage::check(&self.store, parse(args)?),
            "run_cases" => self.cases(parse(args)?),
            "start_load_test" => self.start_load(parse(args)?),
            "get_load_test" | "stop_load_test" => {
                self.load.status(parse(args)?, name == "stop_load_test")
            }
            _ => bail!("未知测试工具"),
        }
    }

    fn cases(&self, suite: Suite) -> Result<Value> {
        let planned = suite.cases.len();
        ensure!((1..=50).contains(&planned), "每组 1–50 条用例");
        let base = self.resolve(suite.id, suite.request)?;
        let common = self.variables(&suite.environment, suite.variables)?;
        let mut work = Vec::with_capacity(planned);
        let mut size = 0;
        for (i, case) in suite.cases.into_iter().enumerate() {
            let title = if case.name.is_empty() {
                format!("用例 {}", i + 1)
            } else {
                case.name
            };
            ensure!(title.chars().count() <= 100, "用例名称过长");
            let mut request = base.clone();
            request.query.extend(case.query);
            let overrides: std::collections::HashSet<_> = case
                .headers
                .keys()
                .map(|k| k.to_ascii_lowercase())
                .collect();
            ensure!(
                overrides.len() == case.headers.len(),
                "用例 {} 请求头名称重复（忽略大小写）",
                i + 1
            );
            request
                .headers
                .retain(|key, _| !overrides.contains(&key.to_ascii_lowercase()));
            request.headers.extend(case.headers);
            if let Some(body) = case.body {
                request.body = Some(body)
            }
            if let Some(expect) = case.expect {
                request.expect = expect
            }
            let mut vars = common.clone();
            vars.extend(case.variables);
            privacy::validate_variables(&vars, false)?;
            let job = self
                .prepare(suite.id, request, &vars)
                .map_err(|e| anyhow!("用例 {} 预检失败：{e}", i + 1))?;
            size += serde_json::to_vec(&(&job.rendered, &job.template, &vars))?.len();
            ensure!(size <= 8 * 1024 * 1024, "用例展开后合计不能超过 8 MiB");
            work.push((title, job, vars));
        }
        let mut rows = Vec::with_capacity(planned);
        let mut success = 0;
        for (title, job, vars) in work {
            let run = self
                .execute(job, &suite.environment, &vars)
                .map_err(|e| anyhow!("已完成 {} 条用例：{e}", rows.len()))?;
            let r = run.response;
            success += usize::from(r.passed);
            let failed_checks: Vec<_> = r
                .checks
                .iter()
                .filter(|c| !c.passed)
                .take(10)
                .map(|c| c.label.chars().take(160).collect::<String>())
                .collect();
            rows.push(
                json!({"name":title,"run_id":run.id,"passed":r.passed,"status":r.status,
                "elapsed_ms":r.elapsed_ms,"error":r.error,"failed_checks":failed_checks}),
            );
            if !r.passed && suite.stop_on_failure {
                break;
            }
        }
        let total = rows.len();
        self.store.report(
            "cases",
            &base.name,
            json!({"planned":planned,"total":total,"passed":success==planned,
            "success":success,"failed":total-success,"skipped":planned-total,"results":rows}),
        )
    }
}

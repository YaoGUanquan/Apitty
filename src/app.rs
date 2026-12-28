use crate::{http, mcp, model::*, privacy, server, store::Store};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json, to_value};
use std::{
    env,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::SystemTime,
};
use url::Url;
mod contracts;
mod delivery;
mod design;
mod exchange;
mod outputs;
mod scenarios;
mod testing;

pub(crate) fn delivery_tools() -> Vec<Value> {
    let mut tools = delivery::tools();
    tools.extend(contracts::tools());
    tools.extend(exchange::tools());
    tools.extend(scenarios::tools());
    tools.extend(outputs::tools());
    tools
}

// Change detection only. Never use in place of authorization or input validation.
fn fingerprint(value: &impl serde::Serialize) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    serde_json::to_vec(value)
        .expect("JSON data")
        .hash(&mut hash);
    format!("{:016x}", hash.finish())
}

const HELP: &str = "Apitty — 本地 API 工作台
  apitty               启动桌面窗口（非 Windows 使用浏览器模式）
  apitty serve [PORT]  仅在 127.0.0.1 提供工作台，默认随机端口
  apitty mcp           通过标准输入输出提供 MCP 工具
  apitty --version     输出版本
环境变量：APITTY_DATA_DIR、APITTY_ALLOWED_ORIGINS、APITTY_TEST_PROFILES";

pub fn start() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("desktop");
    match cmd {
        "--help" | "-h" | "help" => {
            println!("{HELP}");
            return Ok(());
        }
        "--version" | "-V" => {
            println!("Apitty {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        "mcp" | "desktop" if args.len() <= 1 => {}
        "serve" if args.len() <= 2 => {}
        _ => bail!("{HELP}"),
    }
    let data = workspace()?;
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&data)?;
    testing::init_profiles();
    let app = App {
        store: Store::open(&data.join("apitty.sqlite3"))?,
        data: data.clone(),
        load: Default::default(),
        assistant: Default::default(),
        allowed: origins(
            env::var_os("APITTY_ALLOWED_ORIGINS")
                .map(|v| {
                    v.into_string()
                        .map_err(|_| anyhow!("APITTY_ALLOWED_ORIGINS 编码无效"))
                })
                .transpose()?,
        )?,
        client: Default::default(),
    };
    if cmd == "mcp" {
        return mcp::serve(&app);
    }
    app.store.initialize_workbench()?;
    let port = args
        .get(1)
        .map(|v| v.parse())
        .transpose()
        .context("端口无效")?
        .unwrap_or(0);
    server::launch(app, port, cmd == "desktop", data)
}

fn workspace() -> Result<PathBuf> {
    if let Some(dir) = env::var_os("APITTY_DATA_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    // Resolve relative to the executable, never the MCP client's working
    // directory. Do not fall back to a shared database on marker I/O errors.
    let exe = env::current_exe()?;
    let folder = exe.parent().context("找不到程序所在目录")?;
    if folder.join("apitty.portable").try_exists()? {
        return Ok(folder.join("data"));
    }
    Ok(dirs::data_local_dir()
        .context("找不到本地数据目录")?
        .join("Apitty"))
}

fn origins(setting: Option<String>) -> Result<Vec<String>> {
    let Some(setting) = setting else {
        return Ok(vec![]);
    };
    setting
        .split(',')
        .map(|raw| {
            let url =
                Url::parse(raw.trim()).map_err(|_| anyhow!("APITTY_ALLOWED_ORIGINS 格式无效"))?;
            ensure!(
                matches!(url.scheme(), "https" | "http")
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "只可指定协议、主机和端口"
            );
            Ok(url.origin().ascii_serialization())
        })
        .collect()
}

pub struct App {
    store: Store,
    data: PathBuf,
    load: testing::Load,
    assistant: crate::assistant::Assistant,
    allowed: Vec<String>,
    client: Arc<OnceLock<reqwest::blocking::Client>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    id: Option<i64>,
    request: Request,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvName {
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Send {
    id: Option<i64>,
    request: Option<Request>,
    environment: Option<String>,
    #[serde(default)]
    variables: Variables,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    ids: Option<Vec<i64>>,
    requests: Option<Vec<Request>>,
    collection: Option<String>,
    environment: Option<String>,
    #[serde(default)]
    variables: Variables,
    #[serde(default)]
    stop_on_failure: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    limit: Option<usize>,
    before: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvPage {
    limit: Option<usize>,
    after: Option<String>,
}

fn page_size(requested: Option<usize>, default: usize) -> Result<usize> {
    let limit = requested.unwrap_or(default);
    ensure!((1..=100).contains(&limit), "limit 应为 1–100");
    Ok(limit)
}

struct Prepared {
    id: Option<i64>,
    template: Request,
    rendered: Request,
}

fn validated_environment(args: Value) -> Result<Environment> {
    let mut env: Environment = parse(args)?;
    env.name = env.name.trim().to_owned();
    ensure!(
        !env.name.is_empty() && env.name.chars().count() <= 100,
        "环境名称长度为 1–100 字符"
    );
    privacy::validate_variables(&env.variables, true)?;
    Ok(env)
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
    // serde diagnostics can include a field's original value. Do not echo those to clients.
    serde_json::from_value(args).map_err(|_| anyhow!("参数缺失或类型错误，请按工具声明填写"))
}

impl App {
    pub fn workbench(&self, name: &str, args: Value) -> Result<Value> {
        if name.starts_with("design_") {
            return design::handle(&self.store, name, args);
        }
        if name == "case_catalog" {
            return design::catalog(&self.store, args);
        }
        if name == "environment_order" {
            return Ok(to_value(
                self.store.setting::<Vec<String>>("environment.order")?,
            )?);
        }
        if name == "save_environment_order" {
            let order: Vec<String> = parse(args["order"].clone())?;
            self.store.set_setting("environment.order", &order)?;
            return Ok(json!({"saved":true}));
        }
        if name == "library_layout" {
            return Ok(to_value(
                self.store
                    .setting::<crate::store::library::Layout>("library.layout")?,
            )?);
        }
        if name == "library_edit" {
            self.store.organize(parse(args)?)?;
            return Ok(json!({"saved":true}));
        }
        if name == "update_skip" {
            let version = args["version"].as_str().context("缺少版本号")?;
            let version = semver::Version::parse(version)?.to_string();
            self.store.set_setting("update.skipped", &version)?;
            return Ok(json!({"skipped":version}));
        }
        if name == "update_skipped" {
            return Ok(json!({"skipped":self.store.setting::<String>("update.skipped")?}));
        }
        if name.starts_with("assistant_") {
            if name == "assistant_execute" {
                return crate::assistant::execute(self, args);
            }
            return self.assistant.call(&self.store, name, args);
        }
        self.dispatch(name, args, true)
    }

    pub fn call(&self, name: &str, args: Value) -> Result<Value> {
        self.dispatch(name, args, false)
    }

    fn dispatch(&self, name: &str, args: Value, local: bool) -> Result<Value> {
        ensure!(args.is_object(), "参数必须为 JSON 对象");
        match name {
            "export_collection" => exchange::call(self, name, args),
            n if n.starts_with("contract_") => contracts::call(self, n, args),
            n if n.starts_with("scenario_") => scenarios::call(self, n, args, local),
            n if n.starts_with("output_") => outputs::call(self, n, args, local),
            n if n.starts_with("qa_") => delivery::call(self, n, args, local),
            "upload_attachment" => http::upload_attachment(&self.data, args),
            "delete_attachment" => http::delete_attachment(&self.data, args),
            "preview_import" | "import_collection" | "export_markdown" => {
                crate::imports::call(&self.store, name, args)
            }
            n if n.starts_with("traffic_") => crate::traffic::call(name, args, &self.allowed),
            "get_test_settings" | "save_test_settings" | "start_load_test" | "get_load_test"
            | "stop_load_test" | "run_cases" | "check_coverage" | "list_reports" | "get_report"
            | "list_test_profiles" | "run_whitebox" => self.testing(name, args),
            "save_request" => {
                let Save { id, mut request } = parse(args)?;
                privacy::normalize(&mut request)?;
                http::resolve_files(&self.data, &mut request)?;
                http::validate_template(&request)?;
                Ok(to_value(self.store.save_request(id, &request)?)?)
            }
            "get_request" => Ok(to_value(self.store.get_request(parse::<Id>(args)?.id)?)?),
            "list_requests" => {
                let Page { limit, before } = parse(args)?;
                let limit = page_size(limit, 100)?;
                let mut requests = self.store.list_requests_page(limit + 1, before)?;
                let next = (requests.len() > limit).then(|| requests[limit - 1].id);
                requests.truncate(limit);
                Ok(json!({"requests":requests,"next_before":next}))
            }
            "delete_request" => {
                self.store.delete_request(parse::<Id>(args)?.id)?;
                Ok(json!({"deleted":true}))
            }
            "list_samples" => {
                ensure!(args == json!({}), "列出本地示例不接受参数");
                Ok(json!({"samples":self.store.list_samples()?}))
            }
            "delete_items" => Ok(json!({"deleted":self.store.delete_items(parse(args)?)?})),
            "edit_environment" if local => {
                let original = args["original"].as_str().context("缺少原环境名称")?;
                let env = validated_environment(args["environment"].clone())?;
                self.store
                    .edit_env(original, &env, parse(args["order"].clone())?)?;
                Ok(to_value(env)?)
            }
            "save_environment" => {
                let env = validated_environment(args)?;
                Ok(to_value(self.store.save_env(&env)?)?)
            }
            "list_environments" => {
                let EnvPage { limit, after } = parse(args)?;
                let limit = page_size(limit, 100)?;
                let mut envs = self.store.list_envs_page(limit + 1, after.as_deref())?;
                let next = (envs.len() > limit).then(|| envs[limit - 1].name.clone());
                envs.truncate(limit);
                Ok(json!({"environments":envs,"next_after":next}))
            }
            "delete_environment" => {
                self.store.delete_env(&parse::<EnvName>(args)?.name)?;
                Ok(json!({"deleted":true}))
            }
            "send_request" => {
                let input: Send = parse(args)?;
                let request = self.resolve(input.id, input.request)?;
                let vars = self.variables(&input.environment, input.variables)?;
                let job = self.prepare(input.id, request, &vars)?;
                Ok(to_value(self.execute(job, &input.environment, &vars)?)?)
            }
            "run_batch" => self.batch(parse(args)?),
            "list_history" => {
                let Page { limit, before } = parse(args)?;
                let limit = page_size(limit, 50)?;
                Ok(json!({"history":self.store.history(limit,before)?}))
            }
            "get_run" => Ok(to_value(self.store.get_run(parse::<Id>(args)?.id)?)?),
            "clear_history" => {
                ensure!(args == json!({}), "清空历史不接受筛选条件");
                Ok(json!({"deleted":self.store.clear_history()?}))
            }
            _ => bail!("未知工具"),
        }
    }

    fn resolve(&self, id: Option<i64>, request: Option<Request>) -> Result<Request> {
        match (id, request) {
            (Some(id), None) => Ok(self.store.get_request(id)?.request),
            (None, Some(request)) => Ok(request),
            _ => bail!("请选择 id 或 request 其中之一"),
        }
    }

    fn variables(&self, env: &Option<String>, overrides: Variables) -> Result<Variables> {
        privacy::validate_variables(&overrides, false)?;
        let mut vars = match env {
            Some(name) => self.store.get_env(name)?.variables,
            None => Variables::new(),
        };
        vars.extend(overrides);
        Ok(vars)
    }

    fn prepare(
        &self,
        id: Option<i64>,
        mut template: Request,
        vars: &Variables,
    ) -> Result<Prepared> {
        privacy::normalize(&mut template)?;
        http::resolve_files(&self.data, &mut template)?;
        let rendered = privacy::render(&template, vars)?;
        http::validate(&rendered)?;
        if !self.allowed.is_empty() {
            let origin = Url::parse(&rendered.url)?.origin().ascii_serialization();
            ensure!(
                self.allowed.contains(&origin),
                "目标不在 APITTY_ALLOWED_ORIGINS 许可范围"
            );
        }
        Ok(Prepared {
            id,
            template,
            rendered,
        })
    }

    fn client(&self) -> Result<&reqwest::blocking::Client> {
        if self.client.get().is_none() {
            let _ = self.client.set(http::api_client()?);
        }
        self.client.get().context("客户端未初始化")
    }

    fn execute(&self, job: Prepared, env: &Option<String>, vars: &Variables) -> Result<Run> {
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis() as i64;
        let mut response = http::execute(self.client()?, &job.rendered, &self.data);
        privacy::scrub(&mut response, vars);
        let mut run = Run {
            id: 0,
            request_id: job.id,
            timestamp,
            environment: env.clone(),
            sent: privacy::snapshot(&job.template, vars),
            request: job.template,
            response,
        };
        run.id = self
            .store
            .record(&run)
            .context("请求已尝试发送，历史记录写入失败，请核实后再重试")?;
        Ok(run)
    }

    fn batch(&self, input: Batch) -> Result<Value> {
        let vars = self.variables(&input.environment, input.variables)?;
        let items: Vec<_> = match (input.ids, input.requests, input.collection) {
            (Some(ids), None, None) => {
                ensure!(ids.len() <= 50, "每批最多 50 个请求");
                saved_items(self.store.get_requests(&ids)?)
            }
            (None, None, Some(name)) => saved_items(self.store.collection(&name)?),
            (None, Some(requests), None) => requests.into_iter().map(|r| (None, r)).collect(),
            _ => bail!("请指定 ids、requests 或 collection 中的一项"),
        };
        ensure!((1..=50).contains(&items.len()), "每批应有 1–50 个请求");
        // Complete validation before the first side effect. Never hold SQLite locks during I/O.
        let planned = items.len();
        let mut jobs = Vec::with_capacity(planned);
        let mut size = 0;
        for (index, (id, request)) in items.into_iter().enumerate() {
            let job = self
                .prepare(id, request, &vars)
                .map_err(|e| anyhow!("第 {} 项检查失败：{e}", index + 1))?;
            size += serde_json::to_vec(&job.rendered)?.len();
            ensure!(size <= 4 * 1024 * 1024, "批量请求合计不得超过 4 MiB");
            jobs.push(job);
        }
        let mut results = Vec::with_capacity(planned);
        for job in jobs {
            let run = self
                .execute(job, &input.environment, &vars)
                .map_err(|e| anyhow!("本批已完成 {} 项；{e}", results.len()))?;
            let stop = input.stop_on_failure && !run.response.passed;
            results.push(RunSummary::from(run));
            if stop {
                break;
            }
        }
        let total = results.len();
        let passed = results.iter().filter(|r| r.passed).count();
        Ok(
            json!({"planned":planned,"total":total,"skipped":planned-total,"passed":passed,
            "failed":total-passed,"results":results}),
        )
    }
}

fn saved_items(saved: Vec<SavedRequest>) -> Vec<(Option<i64>, Request)> {
    saved.into_iter().map(|r| (Some(r.id), r.request)).collect()
}

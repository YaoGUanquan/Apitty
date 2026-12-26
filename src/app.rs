use crate::{http, mcp, model::*, privacy, server, store::Store};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json, to_value};
use std::{env, path::PathBuf, sync::OnceLock, time::SystemTime};
use url::Url;

const HELP: &str = "Apitty — 本地 API 工作台
  apitty               启动桌面窗口（非 Windows 使用浏览器模式）
  apitty serve [PORT]  仅在 127.0.0.1 提供工作台，默认随机端口
  apitty mcp           通过标准输入输出提供 MCP 工具
  apitty --version     输出版本
环境变量：APITTY_DATA_DIR、APITTY_ALLOWED_ORIGINS";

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
    let data = match env::var_os("APITTY_DATA_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => dirs::data_local_dir()
            .context("找不到本地数据目录")?
            .join("Apitty"),
    };
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&data)?;
    let app = App {
        store: Store::open(&data.join("apitty.sqlite3"))?,
        allowed: origins(
            env::var_os("APITTY_ALLOWED_ORIGINS")
                .map(|v| {
                    v.into_string()
                        .map_err(|_| anyhow!("APITTY_ALLOWED_ORIGINS 编码无效"))
                })
                .transpose()?,
        )?,
        client: OnceLock::new(),
    };
    if cmd == "mcp" {
        return mcp::serve(&app);
    }
    let port = args
        .get(1)
        .map(|v| v.parse())
        .transpose()
        .context("端口无效")?
        .unwrap_or(0);
    server::launch(app, port, cmd == "desktop", data)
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
    allowed: Vec<String>,
    client: OnceLock<reqwest::blocking::Client>,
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

#[derive(Deserialize)]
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

fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
    // serde diagnostics can include a field's original value. Do not echo those to clients.
    serde_json::from_value(args).map_err(|_| anyhow!("参数缺失或类型错误，请按工具声明填写"))
}

impl App {
    pub fn call(&self, name: &str, args: Value) -> Result<Value> {
        ensure!(args.is_object(), "参数必须为 JSON 对象");
        match name {
            "save_request" => {
                let Save { id, mut request } = parse(args)?;
                privacy::normalize(&mut request)?;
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
            "save_environment" => {
                let mut env: Environment = parse(args)?;
                env.name = env.name.trim().to_owned();
                ensure!(
                    !env.name.is_empty() && env.name.chars().count() <= 100,
                    "环境名称长度为 1–100 字符"
                );
                privacy::validate_variables(&env.variables, true)?;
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
                let request = match (input.id, input.request) {
                    (Some(id), None) => self.store.get_request(id)?.request,
                    (None, Some(request)) => request,
                    _ => bail!("请选择 id 或 request 其中之一"),
                };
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

    fn execute(&self, job: Prepared, env: &Option<String>, vars: &Variables) -> Result<Run> {
        if self.client.get().is_none() {
            let _ = self.client.set(http::client()?);
        }
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_millis() as i64;
        let mut response =
            http::execute(self.client.get().context("客户端未初始化")?, &job.rendered);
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

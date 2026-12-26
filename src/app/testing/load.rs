use super::*;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    id: Option<i64>,
    request: Option<Request>,
    environment: Option<String>,
    #[serde(default)]
    variables: Variables,
    total: Option<usize>,
    concurrency: Option<usize>,
    rate: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lookup {
    job_id: Option<String>,
}

#[derive(Default)]
pub(in crate::app) struct Load(Mutex<Option<Arc<Mutex<Progress>>>>);

struct Progress {
    job_id: String,
    title: String,
    plan: Settings,
    started: Instant,
    next: Instant,
    issued: usize,
    stopping: bool,
    micros: Vec<u64>,
    statuses: BTreeMap<String, usize>,
    success: usize,
    report: Option<Value>,
}

impl Progress {
    fn snapshot(&self, phase: &str) -> Value {
        let elapsed = self.started.elapsed();
        let n = self.micros.len();
        let mut sorted = self.micros.clone();
        sorted.sort_unstable();
        let ms = |us: u64| us as f64 / 1000.0;
        let percentile = |p: usize| {
            if n == 0 {
                0.0
            } else {
                ms(sorted[(p * n).div_ceil(100) - 1])
            }
        };
        let rps = n as f64 / elapsed.as_secs_f64().max(0.001);
        json!({
            "job_id":self.job_id,"title":self.title,"phase":phase,"planned":self.plan.total,
            "total":n,"issued":self.issued,"concurrency":self.plan.concurrency,"rate":self.plan.rate,
            "elapsed_ms":elapsed.as_millis() as u64,"rps":(rps*100.0).round()/100.0,
            "min_ms":sorted.first().copied().map(ms),"max_ms":sorted.last().copied().map(ms),
            "mean_ms":ms(sorted.iter().sum::<u64>()/n.max(1) as u64),
            "p50_ms":percentile(50),"p95_ms":percentile(95),"p99_ms":percentile(99),
            "success":self.success,"failed":n-self.success,"statuses":self.statuses,
            "passed":phase=="completed" && self.success==self.plan.total
        })
    }

    // All workers share one clock. A delayed worker never spends missed slots in a burst.
    fn claim(&mut self) -> Option<Duration> {
        if self.stopping || self.issued >= self.plan.total {
            return None;
        }
        let now = Instant::now();
        if self.next > now {
            return Some((self.next - now).min(Duration::from_millis(50)));
        }
        self.issued += 1;
        self.next = now + Duration::from_secs(1) / self.plan.rate as u32;
        Some(Duration::ZERO)
    }
}

impl Load {
    pub(super) fn status(&self, lookup: Lookup, stop: bool) -> Result<Value> {
        let slot = self.0.lock().map_err(|_| anyhow!("压测状态不可用"))?;
        if slot.is_none() && !stop && lookup.job_id.is_none() {
            return Ok(json!({"phase":"idle"}));
        }
        let mut state = slot
            .as_ref()
            .context("当前进程还没有压测任务")?
            .lock()
            .map_err(|_| anyhow!("压测任务不可用"))?;
        ensure!(!stop || lookup.job_id.is_some(), "停止压测需提供 job_id");
        ensure!(
            lookup.job_id.is_none_or(|id| id == state.job_id),
            "不是当前任务，请查询已保存报告"
        );
        if let Some(report) = &state.report {
            return Ok(report.clone());
        }
        if stop {
            state.stopping = true
        }
        Ok(state.snapshot(if state.stopping {
            "stopping"
        } else {
            "running"
        }))
    }
}

impl App {
    pub(super) fn start_load(&self, input: Plan) -> Result<Value> {
        let defaults: Settings = self.store.setting("tests")?;
        let plan = Settings {
            total: input.total.unwrap_or(defaults.total),
            concurrency: input.concurrency.unwrap_or(defaults.concurrency),
            rate: input.rate.unwrap_or(defaults.rate),
            ..defaults
        };
        plan.validate()?;
        let template = self.resolve(input.id, input.request)?;
        let vars = self.variables(&input.environment, input.variables)?;
        let request = self.prepare(input.id, template, &vars)?.rendered;
        ensure!(
            request.files.iter().map(|f| f.size).sum::<u64>() * plan.total as u64
                <= 512 * 1024 * 1024,
            "本次压测累计文件大小不能超过 512 MiB"
        );
        let mut slot = self.load.0.lock().map_err(|_| anyhow!("压测状态不可用"))?;
        if let Some(job) = slot.as_ref() {
            ensure!(
                job.lock()
                    .map_err(|_| anyhow!("压测状态不可用"))?
                    .report
                    .is_some(),
                "已有压测运行中，请等待或停止"
            );
        }
        let client = self.client()?.clone();
        let data = self.data.clone();
        let store = self.store.clone();
        let mut bytes = [0; 12];
        getrandom::fill(&mut bytes).map_err(|_| anyhow!("无法分配任务编号"))?;
        let state = Progress {
            job_id: bytes.iter().map(|b| format!("{b:02x}")).collect(),
            title: if request.name.is_empty() {
                request.method.clone()
            } else {
                request.name.clone()
            },
            plan,
            started: Instant::now(),
            next: Instant::now(),
            issued: 0,
            stopping: false,
            micros: Vec::with_capacity(plan.total),
            statuses: BTreeMap::new(),
            success: 0,
            report: None,
        };
        let initial = state.snapshot("running");
        let shared = Arc::new(Mutex::new(state));
        let job = shared.clone();
        thread::Builder::new()
            .name("apitty-load".into())
            .spawn(move || {
                let worker = || {
                    loop {
                        let wait = job.lock().unwrap().claim();
                        match wait {
                            None => break,
                            Some(d) if !d.is_zero() => {
                                thread::sleep(d);
                                continue;
                            }
                            _ => {}
                        }
                        let start = Instant::now();
                        let outcome = http::execute(&client, &request, &data);
                        let us = start.elapsed().as_micros() as u64;
                        let key = outcome
                            .status
                            .map_or_else(|| "error".to_string(), |s| s.to_string());
                        let mut s = job.lock().unwrap();
                        s.success += usize::from(outcome.passed);
                        *s.statuses.entry(key).or_default() += 1;
                        s.micros.push(us);
                    }
                };
                let succeeded = thread::scope(|scope| {
                    let mut threads = Vec::new();
                    let mut ok = true;
                    for _ in 0..plan.concurrency.min(plan.total) {
                        match thread::Builder::new().spawn_scoped(scope, worker) {
                            Ok(handle) => threads.push(handle),
                            Err(_) => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    for handle in threads {
                        ok &= handle.join().is_ok()
                    }
                    ok
                });
                let mut state = job.lock().unwrap();
                let phase = if !succeeded {
                    "failed"
                } else if state.issued < plan.total {
                    "stopped"
                } else {
                    "completed"
                };
                let mut summary = state.snapshot(phase);
                match store.report("load", &state.title, summary.clone()) {
                    Ok(saved) => summary = saved,
                    Err(_) => summary["warning"] = json!("报告未能写入本地数据库"),
                }
                state.report = Some(summary);
            })?;
        *slot = Some(shared);
        Ok(initial)
    }
}

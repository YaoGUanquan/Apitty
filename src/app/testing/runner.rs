//! Only local, startup-registered profiles may launch tests. No path, argument,
//! environment variable or log text crosses the UI/MCP boundary.
mod process;

use super::{Store, coverage, parse};
use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Instant,
};

const COVERAGE_ARG: &str = "{coverage_file}";
const MAX_CONFIG: u64 = 64 * 1024;
const MAX_COVERAGE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: String,
    program: PathBuf,
    cwd: PathBuf,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
}

fn default_timeout() -> u64 {
    120_000
}

impl Profile {
    fn coverage(&self) -> bool {
        self.args.iter().any(|arg| arg == COVERAGE_ARG)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.name.len())
                && self
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "测试配置名称无效"
        );
        ensure!(
            local(&self.program) && local(&self.cwd) && self.program.is_file() && self.cwd.is_dir(),
            "测试命令和工作目录必须为本地绝对路径"
        );
        #[cfg(windows)]
        ensure!(
            self.program
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
            "Windows 仅支持 exe 程序"
        );
        let stem = self
            .program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        ensure!(
            !matches!(
                stem.to_ascii_lowercase().as_str(),
                "cmd" | "powershell" | "pwsh" | "sh" | "bash" | "zsh" | "dash" | "fish"
            ),
            "请直接配置测试程序"
        );
        ensure!(
            (100..=600_000).contains(&self.timeout_ms)
                && self.args.len() <= 64
                && self
                    .args
                    .iter()
                    .all(|arg| arg.len() <= 4096 && !arg.contains('\0'))
                && self
                    .args
                    .iter()
                    .filter(|arg| arg.as_str() == COVERAGE_ARG)
                    .count()
                    <= 1,
            "测试参数或超时时间无效"
        );
        Ok(())
    }

    fn command(&self, evidence: Option<&Evidence>) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(&self.cwd).env_clear();
        // Only the host toolchain and OS defaults are needed for local test runners.
        for name in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "TMPDIR",
            "SystemRoot",
            "SystemDrive",
            "APPDATA",
            "LOCALAPPDATA",
            "LANG",
            "LC_ALL",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "JAVA_HOME",
        ] {
            if let Some(v) = env::var_os(name) {
                cmd.env(name, v);
            }
        }
        cmd.env("NO_COLOR", "1");
        for arg in &self.args {
            if let Some(file) = evidence.filter(|_| arg == COVERAGE_ARG) {
                cmd.arg(&file.path);
            } else {
                cmd.arg(arg);
            }
        }
        cmd
    }
}

fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    path.is_absolute()
}

struct Registry {
    lock: PathBuf,
    profiles: BTreeMap<String, Profile>,
}

impl Registry {
    fn load() -> Result<Option<Self>> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Config {
            profiles: Vec<Profile>,
        }
        let Some(path) = env::var_os("APITTY_TEST_PROFILES").filter(|p| !p.is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        ensure!(
            local(&path) && path.symlink_metadata()?.is_file(),
            "配置文件无效"
        );
        let mut bytes = Vec::new();
        File::open(&path)?
            .take(MAX_CONFIG + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_CONFIG, "测试配置文件过大");
        let config: Config =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
        ensure!(
            (1..=32).contains(&config.profiles.len()),
            "测试配置数量无效"
        );
        let mut profiles = BTreeMap::new();
        for profile in config.profiles {
            profile.validate()?;
            ensure!(
                profiles.insert(profile.name.clone(), profile).is_none(),
                "测试配置名称重复"
            );
        }
        let mut lock = path.into_os_string();
        lock.push(".lock");
        Ok(Some(Self {
            lock: lock.into(),
            profiles,
        }))
    }

    fn acquire(&self) -> Result<File> {
        if let Ok(meta) = self.lock.symlink_metadata() {
            ensure!(meta.is_file(), "测试锁文件无效");
        }
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&self.lock)
            .map_err(|_| anyhow!("无法创建测试锁文件"))?;
        file.try_lock()
            .map_err(|_| anyhow!("该配置已有白盒测试在运行，或无法锁定"))?;
        Ok(file)
    }
}

// Invalid profiles disable only the runner. Do not retain parser errors: they
// can include the local path, command, arguments or portions of the file.
static PROFILES: OnceLock<Result<Option<Registry>, ()>> = OnceLock::new();

pub(in crate::app) fn init_profiles() {
    PROFILES.get_or_init(|| Registry::load().map_err(|_| ()));
}

fn profiles() -> Result<Option<&'static Registry>> {
    match PROFILES.get() {
        Some(Ok(registry)) => Ok(registry.as_ref()),
        _ => Err(anyhow!(
            "APITTY_TEST_PROFILES 配置无效，请检查本地文件后重启"
        )),
    }
}

pub(super) fn list() -> Result<Value> {
    let registry = profiles()?;
    let entries: Vec<_> = registry
        .into_iter()
        .flat_map(|r| r.profiles.values())
        .map(|p| json!({"name":p.name,"timeout_ms":p.timeout_ms,"coverage":p.coverage()}))
        .collect();
    Ok(json!({"configured":registry.is_some(),"profiles":entries}))
}

// Hold the original empty file open. Read only that handle after the command,
// never an arbitrary configured path, stale result, replacement or symlink.
struct Evidence {
    path: PathBuf,
    file: File,
}

impl Evidence {
    fn create(cwd: &Path) -> Result<Self> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| anyhow!("无法生成临时文件名"))?;
        let path = cwd.join(format!(
            ".apitty-{:032x}.coverage",
            u128::from_be_bytes(bytes)
        ));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)?;
        Ok(Self { path, file })
    }

    fn collect(&mut self, store: &Store) -> Result<Option<Value>> {
        let len = self.file.metadata()?.len();
        if len == 0 {
            return Ok(None);
        }
        ensure!(len <= MAX_COVERAGE, "覆盖文件过大");
        self.file.rewind()?;
        let mut text = String::new();
        (&self.file)
            .take(MAX_COVERAGE + 1)
            .read_to_string(&mut text)?;
        ensure!(len == text.len() as u64, "覆盖文件未写完");
        Ok(Some(coverage::check_private(store, text)?))
    }
}

impl Drop for Evidence {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(super) fn run(store: &Store, args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        profile: String,
    }
    let input: Input = parse(args)?;
    let registry = profiles()?.context("尚未启用 APITTY_TEST_PROFILES")?;
    let profile = registry
        .profiles
        .get(&input.profile)
        .context("未注册该测试配置")?;
    let _lock = registry.acquire()?;
    let mut evidence = profile
        .coverage()
        .then(|| Evidence::create(&profile.cwd))
        .transpose()
        .map_err(|_| anyhow!("无法创建本次测试的覆盖文件"))?;
    let started = Instant::now();
    let result = process::run(profile.command(evidence.as_ref()), profile.timeout_ms);
    let mut passed = result.status == "passed";
    let mut coverage_id = Value::Null;
    let coverage_status = match evidence.as_mut() {
        None => "not_configured",
        Some(_) if !matches!(result.status, "passed" | "failed") => "missing",
        Some(file) => match file.collect(store) {
            Ok(Some(report)) => {
                coverage_id = report["report_id"].clone();
                passed &= report["passed"] == true;
                "collected"
            }
            Ok(None) => "missing",
            Err(_) => "invalid",
        },
    };
    passed &= matches!(coverage_status, "not_configured" | "collected");
    store.report("whitebox", &profile.name, json!({
        "profile":profile.name, "passed":passed, "status":result.status, "exit_code":result.exit_code,
        "elapsed_ms":started.elapsed().as_millis(), "summary":result.summary,
        "coverage_status":coverage_status, "coverage_report_id":coverage_id,
    }))
}

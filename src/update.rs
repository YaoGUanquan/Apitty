//! Only the authenticated workbench can reach these operations. Never accept
//! a download location or a destination path from the frontend.
use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::{StatusCode, blocking::Client};
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::Read,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(all(windows, target_arch = "x86_64"))]
mod download;
#[cfg(all(windows, target_arch = "x86_64"))]
mod install;
#[cfg(test)]
mod tests;

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/YaoGUanquan/Apitty/releases/latest";
const ASSET: &str = "apitty-windows-x86_64.exe";
const MAX_METADATA: u64 = 1024 * 1024;
const MAX_SIZE: usize = 128 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: usize,
    state: String,
}

#[derive(Debug, PartialEq)]
struct Package {
    version: Version,
    url: String,
    sha256: String,
    size: usize,
}

impl Release {
    fn package(&self, version: &Version) -> Result<Package> {
        let mut candidates = self.assets.iter().filter(|a| a.name == ASSET);
        let asset = candidates
            .next()
            .context("此版本暂未提供 Windows x64 更新包")?;
        ensure!(
            candidates.next().is_none() && asset.state == "uploaded",
            "更新包尚未就绪"
        );
        ensure!((1..=MAX_SIZE).contains(&asset.size), "更新包大小无效");
        let url =
            format!("https://github.com/YaoGUanquan/Apitty/releases/download/v{version}/{ASSET}");
        ensure!(
            url == asset.browser_download_url,
            "更新包地址与官方仓库不符"
        );
        let digest = asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("此版本缺少有效的 SHA-256 校验值")?;
        Ok(Package {
            version: version.clone(),
            url,
            sha256: digest.to_ascii_lowercase(),
            size: asset.size,
        })
    }
}

struct Check {
    at: Instant,
    result: Value,
    package: Option<Package>,
    #[cfg(all(windows, target_arch = "x86_64"))]
    staged: Option<download::Staged>,
}

fn evaluate(release: Option<Release>, desktop: bool) -> Result<Check> {
    let mut result = json!({
        "status":"empty", "current":CURRENT, "latest":null, "notes":"",
        "can_install":false, "reason":"", "size":0
    });
    let mut package = None;
    if let Some(release) = release {
        let version = release
            .tag_name
            .strip_prefix('v')
            .and_then(|s| Version::parse(s).ok())
            .filter(|v| {
                !release.draft && !release.prerelease && v.pre.is_empty() && v.build.is_empty()
            })
            .context("GitHub 返回的版本不是有效的正式版")?;
        result["latest"] = json!(version.to_string());
        result["notes"] = json!(
            release
                .body
                .as_deref()
                .unwrap_or_default()
                .chars()
                .take(16000)
                .collect::<String>()
        );
        if version.cmp_precedence(&Version::parse(CURRENT)?).is_gt() {
            result["status"] = json!("available");
            match release.package(&version) {
                Ok(candidate) => {
                    result["size"] = json!(candidate.size);
                    if desktop && cfg!(all(windows, target_arch = "x86_64")) {
                        result["can_install"] = json!(true);
                        package = Some(candidate);
                    } else {
                        result["reason"] = json!("请在 Windows x64 桌面端安装更新");
                    }
                }
                Err(error) => result["reason"] = json!(error.to_string()),
            }
        } else {
            result["status"] = json!("current");
        }
    }
    Ok(Check {
        at: Instant::now(),
        result,
        package,
        #[cfg(all(windows, target_arch = "x86_64"))]
        staged: None,
    })
}

fn fetch(client: &Client) -> Result<Option<Release>> {
    let response = client
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(15))
        .send()
        .context("无法连接 GitHub，请检查网络后重试")?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(None),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            bail!("GitHub 限制了访问，请稍后重试")
        }
        StatusCode::OK => {}
        status => bail!("GitHub 检查更新失败（HTTP {}）", status.as_u16()),
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_METADATA + 1)
        .read_to_end(&mut bytes)
        .context("读取发布信息失败")?;
    ensure!(bytes.len() as u64 <= MAX_METADATA, "发布信息过大");
    Ok(Some(
        serde_json::from_slice(&bytes).context("GitHub 发布信息格式无效")?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckRequest {
    #[serde(default)]
    manual: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRequest {
    version: String,
}

pub struct Updater {
    pub desktop: bool,
    last: Mutex<Option<Check>>,
    downloaded: AtomicUsize,
    total: AtomicUsize,
    #[cfg(windows)]
    closing: Mutex<bool>,
    #[cfg(all(windows, target_arch = "x86_64"))]
    original: Option<(u32, u64)>,
}

impl Updater {
    pub fn new(desktop: bool) -> Self {
        Self {
            desktop,
            last: Mutex::new(None),
            downloaded: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
            #[cfg(windows)]
            closing: Mutex::new(false),
            #[cfg(all(windows, target_arch = "x86_64"))]
            original: std::env::current_exe()
                .and_then(std::fs::File::open)
                .and_then(|file| install::identity(&file))
                .ok(),
        }
    }

    #[cfg(windows)]
    pub fn closing(&self) {
        // Only wait for the two local renames, never for network I/O.
        *self.closing.lock().unwrap_or_else(|e| e.into_inner()) = true;
        if let Ok(mut last) = self.last.try_lock() {
            *last = None;
        }
    }

    pub fn check(&self, args: Value) -> Result<Value> {
        let CheckRequest { manual } = serde_json::from_value(args)?;
        ensure!(manual || self.desktop, "浏览器模式请手动检查更新");
        let mut last = self
            .last
            .try_lock()
            .map_err(|_| anyhow!("正在检查或安装更新"))?;
        if let Some(cached) = last.as_ref()
            && (cached.result["status"] == "installed"
                || cached.result["status"] == "ready"
                || (!manual && cached.at.elapsed() < Duration::from_secs(3600)))
        {
            return Ok(cached.result.clone());
        }
        let check = evaluate(fetch(&crate::http::client()?)?, self.desktop)?;
        let result = check.result.clone();
        *last = Some(check);
        Ok(result)
    }

    pub fn progress(&self) -> Value {
        json!({"downloaded":self.downloaded.load(Ordering::Relaxed),"total":self.total.load(Ordering::Relaxed)})
    }

    pub fn discard(&self, version: &Value) {
        if let Ok(mut last) = self.last.try_lock()
            && last.as_ref().is_some_and(|c| {
                c.result["latest"] == *version && c.result["status"] != "installed"
            })
        {
            *last = None;
        }
    }

    pub fn prepare(&self, args: Value) -> Result<Value> {
        let InstallRequest { version } = serde_json::from_value(args)?;
        ensure!(self.desktop, "请在桌面端安装更新");
        let mut last = self
            .last
            .try_lock()
            .map_err(|_| anyhow!("正在检查或安装更新"))?;
        let check = last.as_mut().context("请先检查更新")?;
        ensure!(check.result["status"] == "available", "请先检查更新");
        let package = check
            .package
            .as_ref()
            .filter(|p| p.version.to_string() == version)
            .context("请重新检查更新并选择可用版本")?;
        self.downloaded.store(0, Ordering::Relaxed);
        self.total.store(package.size, Ordering::Relaxed);
        let client = crate::http::client()?;
        let latest = evaluate(fetch(&client)?, self.desktop)?;
        ensure!(
            latest.package.as_ref() == Some(package),
            "发布信息已变更，请重新检查更新"
        );
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            check.staged = Some(self.download(&client, package)?);
        }
        check.result["status"] = json!("ready");
        Ok(check.result.clone())
    }

    pub fn install(&self, args: Value) -> Result<Value> {
        let InstallRequest { version } = serde_json::from_value(args)?;
        ensure!(self.desktop, "请在桌面端安装更新");
        let mut last = self.last.try_lock().map_err(|_| anyhow!("正在处理更新"))?;
        let check = last.as_mut().context("请先检查更新")?;
        ensure!(
            check.result["status"] == "ready" && check.result["latest"] == version,
            "请先下载并校验对应版本"
        );
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            let staged = check.staged.as_ref().context("请重新下载更新")?;
            let exe = std::env::current_exe()?;
            self.publish(&exe, staged)?;
            check.result["restarted"] = json!(staged.restart(&exe).is_ok());
            check.staged = None;
        }
        check.package = None;
        check.result["status"] = json!("installed");
        check.result["can_install"] = json!(false);
        Ok(check.result.clone())
    }

    #[cfg(windows)]
    pub fn restarted(&self) -> bool {
        self.last
            .try_lock()
            .is_ok_and(|last| last.as_ref().is_some_and(|c| c.result["restarted"] == true))
    }
}

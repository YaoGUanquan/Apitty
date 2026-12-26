use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) fn validate(dir: &Path) -> Result<()> {
    let raw = dir.to_str().context("目录名无法识别")?;
    ensure!(
        dir.is_absolute()
            && raw.len() <= 4096
            && !raw.contains(char::is_control)
            && !dir.components().any(|c| c == Component::ParentDir),
        "请填写不含 .. 的本地绝对目录"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        ensure!(
            matches!(dir.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
                && !raw[2..].contains([':', '"', '*', '?', '<', '>', '|'])
                && !raw[2..].split(['/', '\\']).any(|c| c.ends_with([' ', '.'])),
            "请选择本地盘符下的普通目录，不支持网络或设备路径"
        );
    }
    Ok(())
}

fn plain_folder(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false; // Reparse points include junctions as well as symbolic links.
        }
    }
    meta.is_dir() && !meta.is_symlink()
}

pub(super) fn directory(dir: &Path, create: bool) -> Result<()> {
    validate(dir)?;
    for part in dir.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = match fs::symlink_metadata(part) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                ensure!(
                    create,
                    "目录不存在，请在工作台勾选「创建缺失目录」或重新选择目录"
                );
                #[cfg(not(unix))]
                let created = fs::create_dir(part);
                #[cfg(unix)]
                let created = {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(part)
                };
                match created {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => bail!("无法创建目录：{e}"),
                }
                fs::symlink_metadata(part)?
            }
            Err(e) => bail!("无法访问目录：{e}"),
        };
        ensure!(
            plain_folder(&meta),
            "目标不是普通文件夹，不能包含符号链接或目录联接"
        );
    }
    Ok(())
}

pub(super) fn browse(raw: &str) -> Result<Value> {
    let mut dir = if raw.is_empty() {
        dirs::home_dir().context("请选择本地绝对目录")?
    } else {
        PathBuf::from(raw)
    };
    validate(&dir)?;
    while !dir.try_exists()? && dir.pop() {}
    directory(&dir, false)?;
    let mut children = Vec::new();
    let mut truncated = false;
    for item in fs::read_dir(&dir)?.take(4097).flatten() {
        let path = item.path();
        if path.to_str().is_some()
            && fs::symlink_metadata(&path).is_ok_and(|meta| plain_folder(&meta))
        {
            children.push(path);
        }
        if children.len() >= 256 {
            truncated = true;
            break;
        }
    }
    children.sort();
    Ok(json!({"directory":dir,"parent":dir.parent(),"children":children,"truncated":truncated}))
}

pub(super) fn open(dir: &Path) -> Result<Value> {
    directory(dir, false)?;
    #[cfg(windows)]
    let launcher = PathBuf::from(std::env::var_os("SystemRoot").context("找不到资源管理器")?)
        .join("explorer.exe");
    #[cfg(target_os = "macos")]
    let launcher = "/usr/bin/open";
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let launcher = "/usr/bin/xdg-open";
    let mut child = Command::new(launcher)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("无法打开文件管理器，可复制目录手动打开")?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(json!({"requested":true}))
}

pub(super) fn name(stem: &str, ext: &str) -> Result<String> {
    ensure!(
        matches!(ext, "json" | "md" | "har" | "csv" | "txt" | "html" | "xml"),
        "不支持的导出格式"
    );
    let stem = stem.trim();
    ensure!(
        !stem.is_empty()
            && stem.chars().count() <= 160
            && stem.len() <= 215
            && !stem.starts_with('.')
            && !stem.ends_with('.')
            && !stem.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            && !stem.contains(|ch: char| ch.is_control()
                || matches!(ch, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
        "请使用简短文件名，不要包含路径、控制字符、开头或结尾的点"
    );
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|x| {
            x.chars().count() == 1
                && x.contains(|ch: char| ch.is_ascii_digit() || matches!(ch, '¹' | '²' | '³'))
        })
    });
    ensure!(!reserved, "请更换文件名，系统设备名不能用于导出");
    Ok(format!("{stem}.{ext}"))
}

pub(super) fn write(dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf> {
    let filename = name(stem, ext)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= 32 * 1024 * 1024,
        "保存内容必须在 1 字节至 32 MiB 之间"
    );
    #[cfg(unix)]
    ensure!(
        !dir.metadata()?.permissions().readonly(),
        "保存目录只读，请重新选择"
    );
    let nonce = getrandom::u64().map_err(|_| anyhow!("无法生成临时文件名"))?;
    let partial = dir.join(format!(".apitty-{nonce:016x}.part"));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&partial)
        .map_err(|e| anyhow!("无法创建临时文件，请检查目录权限或重选：{e}"))?;
    let result = (|| {
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| anyhow!("写入失败，请检查磁盘空间和权限：{e}"))?;
        drop(file);
        // Linking, unlike rename(), never overwrites a racing writer's target.
        // The complete file is visible in one step or the operation fails.
        for i in 1..=10000 {
            let path = if i == 1 {
                dir.join(&filename)
            } else {
                dir.join(format!("{} ({i}).{ext}", stem.trim()))
            };
            match fs::hard_link(&partial, &path) {
                Ok(()) => return Ok(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => bail!("无法发布文件，请检查权限和硬链接支持，或重新选择目录：{e}"),
            }
        }
        bail!("同名文件过多，请更换文件名")
    })();
    let _ = fs::remove_file(&partial);
    result
}

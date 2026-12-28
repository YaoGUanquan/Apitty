use super::{Package, Updater};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
};
use ring::digest;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

pub(super) struct Staged {
    path: tempfile::TempPath,
    // Deny writes until installation or cancellation. The pathname alone isn't trusted.
    file: File,
    id: (u32, u64),
}

fn verify_binary(file: &mut File, path: &Path, expected: &semver::Version) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let mut dos = [0; 64];
    file.read_exact(&mut dos).context("更新包文件头不完整")?;
    ensure!(&dos[..2] == b"MZ", "更新包不是 Windows 程序");
    let offset = u32::from_le_bytes(dos[60..64].try_into()?);
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe).context("无法读取更新包架构")?;
    ensure!(
        &pe[..6] == b"PE\0\0\x64\x86"
            && &pe[24..] == b"\x0b\x02"
            && u16::from_le_bytes([pe[22], pe[23]]) & 0x2002 == 2,
        "更新包不是 Windows x64 可执行程序"
    );

    // Read the version resource as data; never run a download to obtain its version.
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: name is nul-terminated, and the optional handle is unused.
    let len = unsafe { GetFileVersionInfoSizeW(name.as_ptr(), ptr::null_mut()) };
    ensure!(
        (1..=1024 * 1024).contains(&len),
        "缺少有效的 Windows 文件版本"
    );
    let mut block = vec![0u8; len as usize];
    let mut info = ptr::null_mut();
    let mut size = 0;
    // SAFETY: block has len writable bytes and remains alive while the borrowed
    // fixed information is accessed. Check the returned span before reading.
    let ok = unsafe {
        GetFileVersionInfoW(name.as_ptr(), 0, len, block.as_mut_ptr().cast()) != 0
            && VerQueryValueW(
                block.as_ptr().cast(),
                windows_sys::w!("\\"),
                &mut info,
                &mut size,
            ) != 0
    };
    let offset = (info as usize).wrapping_sub(block.as_ptr() as usize);
    ensure!(
        ok && size as usize >= size_of::<VS_FIXEDFILEINFO>()
            && offset.saturating_add(size as usize) <= block.len(),
        "无法确认更新包版本"
    );
    // SAFETY: verified the complete structure lies in block, which is still live.
    let version = unsafe { info.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    let ms = version.dwFileVersionMS;
    let ls = version.dwFileVersionLS;
    ensure!(
        version.dwSignature == 0xfeef04bd
            && ls & 0xffff == 0
            && semver::Version::new((ms >> 16).into(), (ms & 0xffff).into(), (ls >> 16).into())
                == *expected,
        "程序文件版本与发布版本不符"
    );
    Ok(())
}

fn redirect(location: &str) -> Result<Url> {
    let url = Url::parse(location).context("下载跳转地址无效")?;
    ensure!(
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && matches!(
                url.host_str(),
                Some(
                    "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                        | "github-releases.githubusercontent.com"
                )
            ),
        "拒绝非 GitHub 发布服务的下载跳转"
    );
    Ok(url)
}

fn request(client: &Client, package: &Package) -> Result<Response> {
    let mut url = Url::parse(&package.url)?;
    let start = Instant::now();
    for _ in 0..4 {
        let remaining = Duration::from_secs(180)
            .checked_sub(start.elapsed())
            .context("下载超时")?;
        let response = client
            .get(url)
            .timeout(remaining)
            .header("Accept-Encoding", "identity")
            .send()
            .context("无法下载更新，请检查网络后重试")?;
        if response.status() == StatusCode::OK {
            ensure!(
                response
                    .content_length()
                    .is_none_or(|n| n == package.size as u64),
                "更新包长度与发布信息不符"
            );
            return Ok(response);
        }
        ensure!(
            matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308),
            "下载失败（HTTP {}）",
            response.status().as_u16()
        );
        url = redirect(
            response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .context("缺少下载跳转地址")?,
        )?;
    }
    bail!("下载跳转次数过多")
}

impl Updater {
    fn transfer(&self, mut input: impl Read, file: &mut File, package: &Package) -> Result<()> {
        let mut buf = [0_u8; 32 * 1024];
        let mut count = 0;
        loop {
            let n = input.read(&mut buf).context("下载中断，请重试")?;
            if n == 0 {
                break;
            }
            count += n;
            ensure!(count <= package.size, "下载内容超过发布大小");
            file.write_all(&buf[..n])
                .context("写入更新包失败，请检查磁盘空间")?;
            self.downloaded.store(count, Ordering::Relaxed);
        }
        ensure!(count == package.size, "更新包下载不完整");
        file.sync_all().context("保存更新包失败")?;
        Ok(())
    }

    pub(super) fn download(&self, client: &Client, package: &Package) -> Result<Staged> {
        let exe = std::env::current_exe()?;
        self.stage(&exe, package, || request(client, package))
    }

    fn lock_directory(&self, exe: &Path) -> Result<File> {
        let dir = exe.parent().context("找不到安装目录")?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".apitty-update.lock"))
            .context("无法写入安装目录，请检查目录权限")?;
        lock.try_lock()
            .context("另一个窗口正在安装更新，请稍后重试")?;
        let original = self.original.context("未能识别当前程序，请重启后重试")?;
        ensure!(
            super::install::identity(&File::open(exe)?)? == original,
            "程序已被替换，请重启 Apitty"
        );
        Ok(lock)
    }

    fn stage<R: Read>(
        &self,
        exe: &Path,
        package: &Package,
        source: impl FnOnce() -> Result<R>,
    ) -> Result<Staged> {
        let _lock = self.lock_directory(exe)?;
        let dir = exe.parent().context("找不到安装目录")?;
        let mut staged = tempfile::Builder::new()
            .prefix(".apitty-")
            .suffix(".part")
            .make_in(dir, |path| {
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    // tempfile removes the path before closing this handle on error.
                    .share_mode(FILE_SHARE_DELETE)
                    .open(path)
            })
            .context("无法在安装目录创建临时文件")?;
        self.transfer(source()?, staged.as_file_mut(), package)?;
        let staged_id = super::install::identity(staged.as_file())?;
        let path = staged.into_temp_path();
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&path)?;
        ensure!(
            super::install::identity(&file)? == staged_id,
            "更新文件已被替换"
        );
        verify_hash(&mut file, package)?;
        verify_binary(&mut file, &path, &package.version)?;
        Ok(Staged {
            path,
            file,
            id: staged_id,
        })
    }

    pub(super) fn publish(&self, exe: &Path, staged: &Staged) -> Result<()> {
        let _lock = self.lock_directory(exe)?;
        let closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!*closing, "窗口即将关闭，已取消更新");
        super::install::replace(exe, &staged.path, self.original.unwrap(), staged.id)
    }
}

impl Staged {
    pub(super) fn restart(&self, exe: &Path) -> Result<()> {
        // Keep the installed image pinned against deletion through CreateProcess.
        let installed = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(exe)?;
        ensure!(
            super::install::identity(&installed)? == super::install::identity(&self.file)?,
            "安装文件已变更，未重启"
        );
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        std::process::Command::new(exe)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        Ok(())
    }
}

fn verify_hash(file: &mut File, package: &Package) -> Result<()> {
    let mut hash = digest::Context::new(&digest::SHA256);
    ensure!(
        file.metadata()?.len() == package.size as u64,
        "更新包大小发生变化"
    );
    let mut buf = [0; 32 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ensure!(
        actual == package.sha256,
        "更新包 SHA-256 校验失败，请重新检查更新"
    );
    file.rewind()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use semver::Version;

    #[test]
    fn redirects_require_https_and_a_known_asset_host() {
        assert!(redirect("https://release-assets.githubusercontent.com/path?sig=test").is_ok());
        for bad in [
            "http://release-assets.githubusercontent.com/file",
            "https://user@objects.githubusercontent.com/file",
            "https://objects.githubusercontent.com.example.org/file",
            "https://objects.githubusercontent.com:8443/file",
            "https://127.0.0.1/file",
            "file:///file",
        ] {
            assert!(redirect(bad).is_err());
        }
    }

    #[test]
    fn verifies_exact_bytes_before_using_a_download() {
        let pkg = Package {
            version: Version::new(1, 0, 0),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            url: String::new(),
        };
        let updater = Updater::new(true);
        for body in [&b"ab"[..], b"abcd"] {
            assert!(
                updater
                    .transfer(body, &mut tempfile::tempfile().unwrap(), &pkg)
                    .is_err()
            );
        }
        let mut file = tempfile::tempfile().unwrap();
        updater.transfer(&b"abc"[..], &mut file, &pkg).unwrap();
        assert_eq!(updater.progress()["downloaded"], 3);
        file.rewind().unwrap();
        verify_hash(&mut file, &pkg).unwrap();
        file.write_all(b"abd").unwrap();
        file.rewind().unwrap();
        assert!(verify_hash(&mut file, &pkg).is_err());
    }

    #[test]
    fn verifies_real_windows_resources_at_the_staging_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".apitty-测试.part");
        std::fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        let current = Version::parse(super::super::CURRENT).unwrap();
        let verify =
            |expected: &Version| verify_binary(&mut File::open(&path).unwrap(), &path, expected);
        verify(&current).unwrap();
        assert!(verify(&Version::new(current.major + 1, 0, 0)).is_err());
        std::fs::write(&path, [0; 128]).unwrap();
        assert!(verify(&current).is_err());
    }

    #[test]
    fn stages_the_real_image_with_a_lock_and_preserves_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("apitty.exe");
        let marker = dir.path().join("apitty.portable");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(&marker, b"unchanged").unwrap();
        let mut updater = Updater::new(true);
        updater.original =
            Some(super::super::install::identity(&File::open(&exe).unwrap()).unwrap());
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let package = Package {
            version: Version::parse(super::super::CURRENT).unwrap(),
            url: String::new(),
            size: bytes.len(),
            sha256: digest::digest(&digest::SHA256, &bytes)
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        };
        let attempt = || updater.stage(&exe, &package, || Ok(bytes.as_slice()));
        let lock = File::create(dir.path().join(".apitty-update.lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(attempt().is_err());
        drop(lock);
        assert!(updater.stage(&exe, &package, || Ok(&bytes[..10])).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
        let cancelled = attempt().unwrap();
        let path = cancelled.path.to_path_buf();
        drop(cancelled);
        assert!(!path.exists());
        let staged = attempt().unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert!(File::create(&staged.path).is_err());
        updater.publish(&exe, &staged).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), bytes);
        assert_eq!(std::fs::read(&marker).unwrap(), b"unchanged");
        assert!(attempt().is_err());
    }
}

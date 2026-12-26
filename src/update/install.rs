//! Windows executable replacement. The caller owns the update lock and has
//! verified both the current image and the private, same-directory download.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FileDispositionInfo, GetFileInformationByHandle,
    MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileInformationByHandle,
};

pub(super) fn identity(file: &File) -> io::Result<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file stays alive and info is writable for the duration of the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "无法识别程序文件",
        ));
    }
    Ok((info.dwVolumeSerialNumber, index))
}

fn backup_path(exe: &Path, (volume, index): (u32, u64)) -> PathBuf {
    exe.with_added_extension(format!("apitty-{volume:08x}{index:016x}.previous"))
}

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut text: Vec<_> = path.as_os_str().encode_wide().collect();
    ensure!(!text.contains(&0), "程序路径无效");
    text.push(0);
    Ok(text)
}

fn move_new(from: &[u16], to: &[u16]) -> io::Result<()> {
    if from.last() != Some(&0) || to.last() != Some(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: both paths are live UTF-16 buffers with a terminating NUL.
    // Deliberately omit REPLACE_EXISTING and COPY_ALLOWED, even on rollback.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn swap_mapped(exe: &Path, staged: &Path, backup: &Path) -> Result<()> {
    // Prepare every fallible conversion before moving the installed image.
    let original = wide(exe)?;
    let incoming = wide(staged)?;
    let previous = wide(backup)?;
    move_new(&original, &previous).context("无法保留旧版本，原程序未更改")?;
    if let Err(install) = move_new(&incoming, &original) {
        if let Err(restore) = move_new(&previous, &original) {
            bail!(
                "更新失败（{install}），无法恢复原文件名（{restore}）。旧程序保留为 {}，请手动恢复",
                backup.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        return Err(install).context("更新失败，已恢复旧程序");
    }
    Ok(())
}

fn reap_previous(exe: &Path, keep: &Path) {
    let Some(dir) = exe.parent() else { return };
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = exe.with_added_extension("apitty-");
    let Some(prefix) = prefix.file_name() else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if !bytes.starts_with(prefix.as_encoded_bytes()) || !bytes.ends_with(b".previous") {
            continue;
        }
        let path = entry.path();
        if path == keep {
            continue;
        }
        // Never unlink by name after checking an identity: another process
        // could replace the path between the check and the delete.
        let Ok(file) = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | DELETE)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
        else {
            continue;
        };
        if !file.metadata().is_ok_and(|m| m.is_file())
            || !identity(&file).is_ok_and(|id| backup_path(exe, id) == path)
        {
            continue;
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the handle and correctly sized input live through this call.
        // Older desktop/MCP processes may still map this image. Leave those
        // backups intact and try again on the next successful upgrade.
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            );
        }
    }
}

pub(super) fn replace(
    exe: &Path,
    staged: &Path,
    original: (u32, u64),
    staged_id: (u32, u64),
) -> Result<()> {
    ensure!(
        exe.parent() == staged.parent() && original != staged_id,
        "更新文件必须与程序位于同一目录且不能是同一个文件"
    );
    let check_files = || -> Result<()> {
        for (path, expected) in [(exe, original), (staged, staged_id)] {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            ensure!(
                file.metadata()?.is_file() && identity(&file)? == expected,
                "程序或更新文件已被替换，请重新检查更新"
            );
        }
        Ok(())
    };
    let backup = backup_path(exe, original);
    // Prefer an atomic rename. Windows commonly refuses to replace a mapped
    // image, but allows moving that image to a fresh name while it runs.
    check_files()?;
    if let Err(error) = fs::rename(staged, exe) {
        if error.kind() != io::ErrorKind::PermissionDenied {
            return Err(error).context("无法替换程序，原程序未更改");
        }
        check_files()?;
        swap_mapped(exe, staged, &backup)?;
    }
    reap_previous(exe, &backup);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        io::{BufRead, BufReader, Read, Write},
        process::{Child, Command, Stdio},
    };
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;

    struct Running(Child);

    impl Running {
        fn start(path: &Path) -> Self {
            let mut fixture = Self(
                Command::new(path)
                    .arg("replace_while_two_copies_are_running")
                    .arg("--nocapture")
                    .env("APITTY_INSTALL_FIXTURE", "hold")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            let mut lines = BufReader::new(fixture.0.stdout.as_mut().unwrap()).lines();
            assert!(lines.any(|line| line.unwrap().contains("fixture ready")));
            fixture
        }

        fn assert_running(&mut self) {
            assert!(self.0.try_wait().unwrap().is_none());
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            // wait closes our end of stdin. The fixture exits normally.
            let _ = self.0.wait();
        }
    }

    fn copy_fixture(to: &Path, version: u8) -> (u32, u64) {
        // Only the test binary is read. All launch and replace targets live
        // in the disposable workspace, never in a user's installation.
        fs::copy(env::current_exe().unwrap(), to).unwrap();
        let mut file = OpenOptions::new().append(true).open(to).unwrap();
        file.write_all(&[version]).unwrap();
        identity(&file).unwrap()
    }

    #[test]
    fn replace_while_two_copies_are_running() {
        if env::var("APITTY_INSTALL_FIXTURE").as_deref() == Ok("hold") {
            println!("fixture ready");
            let _ = io::stdin().read(&mut [0]).unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("程序 测试.exe");
        let staged = dir.path().join("verified.part");
        let unrelated = backup_path(&exe, (0, 1));
        fs::write(&unrelated, b"unrelated").unwrap();
        let first = copy_fixture(&exe, 1);
        let mut desktop = Running::start(&exe);
        let mut mcp = Running::start(&exe);
        let second = copy_fixture(&staged, 2);
        let verified = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&staged)
            .unwrap();
        replace(&exe, &staged, first, second).unwrap();
        drop(verified);
        assert_eq!(identity(&File::open(&exe).unwrap()).unwrap(), second);
        assert!(!staged.exists());
        let mut new_desktop = Running::start(&exe);
        let third = copy_fixture(&staged, 3);
        replace(&exe, &staged, second, third).unwrap();
        assert_eq!(identity(&File::open(&exe).unwrap()).unwrap(), third);
        desktop.assert_running();
        mcp.assert_running();
        new_desktop.assert_running();
        drop((desktop, mcp, new_desktop));

        let fourth = copy_fixture(&staged, 4);
        replace(&exe, &staged, third, fourth).unwrap();
        assert!(!backup_path(&exe, first).exists());
        assert!(!backup_path(&exe, second).exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
    }

    #[test]
    fn changed_paths_after_verification_cancel_the_install() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sample.exe");
        let staged = dir.path().join("verified.part");
        fs::write(&exe, b"installed").unwrap();
        fs::write(&staged, b"verified").unwrap();
        let original = identity(&File::open(&exe).unwrap()).unwrap();
        let verified = identity(&File::open(&staged).unwrap()).unwrap();
        fs::rename(&staged, dir.path().join("moved")).unwrap();
        fs::write(&staged, b"changed").unwrap();
        assert!(replace(&exe, &staged, original, verified).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"installed");
        let changed = identity(&File::open(&staged).unwrap()).unwrap();
        fs::rename(&exe, dir.path().join("old")).unwrap();
        fs::write(&exe, b"other version").unwrap();
        assert!(replace(&exe, &staged, original, changed).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"other version");
        assert_eq!(fs::read(&staged).unwrap(), b"changed");
    }

    #[test]
    fn failed_publish_rolls_back_and_never_overwrites_an_existing_backup() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("sample.exe");
        let staged = dir.path().join("verified.part");
        fs::write(&exe, b"installed").unwrap();
        fs::write(&staged, b"verified").unwrap();
        let backup = backup_path(&exe, identity(&File::open(&exe).unwrap()).unwrap());
        let hold = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&staged)
            .unwrap();
        assert!(swap_mapped(&exe, &staged, &backup).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"installed");
        assert!(!backup.exists());
        drop(hold);
        fs::write(&backup, b"unrelated").unwrap();
        assert!(swap_mapped(&exe, &staged, &backup).is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"unrelated");
        assert_eq!(fs::read(&exe).unwrap(), b"installed");
        assert_eq!(fs::read(&staged).unwrap(), b"verified");
    }
}

use std::{
    io::{self, Read},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: u64 = 1024 * 1024;

#[derive(Default, serde::Serialize)]
pub(super) struct Summary {
    passed: u64,
    failed: u64,
    ignored: u64,
}

pub(super) struct Outcome {
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub summary: Option<Summary>,
}

fn error(status: &'static str) -> Outcome {
    Outcome {
        status,
        exit_code: None,
        summary: None,
    }
}

// Aggregate Rust libtest summaries across binaries. Never extract test names,
// stack traces, paths or any text supplied by the child process.
fn count(line: &str) -> Option<Summary> {
    let line = line.strip_prefix("test result: ")?;
    let mut items = line
        .strip_prefix("ok. ")
        .or_else(|| line.strip_prefix("FAILED. "))?
        .split(';');
    let mut next = |suffix: &str| {
        items
            .next()?
            .trim()
            .strip_suffix(suffix)?
            .parse::<u32>()
            .ok()
            .map(u64::from)
    };
    Some(Summary {
        passed: next(" passed")?,
        failed: next(" failed")?,
        ignored: next(" ignored")?,
    })
}

fn read(stdout: impl Read) -> io::Result<Option<Summary>> {
    let mut bytes = Vec::new();
    stdout.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > OUTPUT_LIMIT {
        return Err(io::Error::other("output limit"));
    }
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(count)
        .reduce(|a, b| Summary {
            passed: a.passed + b.passed,
            failed: a.failed + b.failed,
            ignored: a.ignored + b.ignored,
        }))
}

struct Tree {
    child: Child,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.job.take());
        #[cfg(unix)]
        {
            // SAFETY: this command leads a dedicated process group.
            unsafe {
                libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(command: &mut Command) -> io::Result<Tree> {
    command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    let tree = Tree {
        child: command.spawn()?,
        #[cfg(windows)]
        job: None,
    };
    #[cfg(windows)]
    let tree = bind_job(tree)?;
    Ok(tree)
}

#[cfg(windows)]
fn bind_job(mut tree: Tree) -> io::Result<Tree> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
    };
    // SAFETY: new handles are checked before conversion and owned once. The
    // suspended child cannot spawn descendants before its job is configured.
    unsafe {
        let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        tree.job = Some(OwnedHandle::from_raw_handle(handle));
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(handle, tree.child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        // Stable std::process::Child does not expose the suspended main thread.
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut found = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while found != 0 {
            if entry.th32OwnerProcessID == tree.child.id() {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if thread.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let thread = OwnedHandle::from_raw_handle(thread);
                if ResumeThread(thread.as_raw_handle()) != 1 {
                    return Err(io::Error::other("resume failed"));
                }
                return Ok(tree);
            }
            found = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        Err(io::Error::other("missing child thread"))
    }
}

pub(super) fn run(mut command: Command, timeout_ms: u64) -> Outcome {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let Ok(mut tree) = spawn(&mut command) else {
        return error("start_error");
    };
    let Some(stdout) = tree.child.stdout.take() else {
        return error("runner_error");
    };
    let (tx, rx) = mpsc::channel();
    if thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(read(stdout));
        })
        .is_err()
    {
        return error("runner_error");
    }
    let mut output = None;
    let exit = loop {
        if Instant::now() >= deadline {
            return error("timed_out");
        }
        match tree.child.try_wait() {
            Err(_) => return error("runner_error"),
            Ok(Some(status)) => break status,
            Ok(None) => {}
        }
        if output.is_none()
            && let Ok(result) = rx.try_recv()
        {
            let Ok(summary) = result else {
                return error("runner_error");
            };
            output = Some(summary);
        }
        thread::sleep(Duration::from_millis(10));
    };
    // Close any remaining descendant writers before waiting for the read end.
    drop(tree);
    let summary = match output {
        Some(summary) => summary,
        None => match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Ok(summary)) => summary,
            _ => return error("runner_error"),
        },
    };
    let passed = exit.success()
        && summary
            .as_ref()
            .is_none_or(|s| s.failed == 0 && s.passed > 0);
    Outcome {
        status: if passed { "passed" } else { "failed" },
        exit_code: exit.code(),
        summary,
    }
}

//! Supervise native Windows commands in a private, non-inheritable job.

use super::{End, Look, Output};
use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::ptr;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_NO_DATA, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessIdOfThread, OpenThread, ResumeThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

/// All that runs in it gets no more memory than `most` bytes. Most programs end then.
fn new_job(most: Option<u64>) -> io::Result<OwnedHandle> {
    // SAFETY: null arguments create an unnamed job with a non-inheritable handle.
    let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a fresh handle, owned here exactly once.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if let Some(most) = most.and_then(|most| usize::try_from(most).ok()) {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
        limits.JobMemoryLimit = most;
    }
    // SAFETY: the job and the typed limits buffer remain live throughout the call.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

// Rust 1.89's Child does not expose its primary thread handle. The new process
// is still suspended and must have exactly one thread. Verify ownership again
// using the opened handle before resuming, in case a thread ID was recycled.
fn resume(child: &Child) -> Result<()> {
    // SAFETY: TH32CS_SNAPTHREAD takes no pointer arguments and ignores the PID.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context("read command thread list");
    }
    // SAFETY: the successful snapshot creates a fresh CloseHandle-compatible handle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut id = None;
    // SAFETY: entry is initialized with its required size and the snapshot is live.
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == child.id() {
            ensure!(id.is_none(), "ambiguous command thread");
            id = Some(entry.th32ThreadID);
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        // SAFETY: the same snapshot and writable entry are still live.
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    let last = io::Error::last_os_error();
    if last.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(last).context("read command thread list");
    }
    let id = id.context("missing command thread")?;
    // SAFETY: open a non-inheritable handle with only query and resume access.
    let raw = unsafe {
        OpenThread(
            THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            id,
        )
    };
    if raw.is_null() {
        return Err(io::Error::last_os_error()).context("open command thread");
    }
    // SAFETY: OpenThread returned a fresh handle. Keep it alive through both calls.
    let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: thread has THREAD_QUERY_LIMITED_INFORMATION.
    ensure!(
        unsafe { GetProcessIdOfThread(thread.as_raw_handle()) } == child.id(),
        "command thread changed"
    );
    // SAFETY: thread belongs to the child and has THREAD_SUSPEND_RESUME.
    ensure!(
        unsafe { ResumeThread(thread.as_raw_handle()) } == 1,
        "could not resume command"
    );
    Ok(())
}

struct Group {
    child: Child,
    job: Option<OwnedHandle>,
}

impl Group {
    fn spawn(mut command: Command, most: Option<u64>) -> Result<Self> {
        // Rust may run batch files through cmd.exe even for a literal argv.
        let program = command.get_program().to_string_lossy();
        let name = program.trim_end_matches([' ', '.']).to_ascii_lowercase();
        ensure!(
            !name.ends_with(".cmd") && !name.ends_with(".bat"),
            "Windows commands require a native executable"
        );
        let job = new_job(most).context("create command job")?;
        let child = command
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .spawn()
            .map_err(|e| {
                let what = super::NotStarted("could not start command".into());
                anyhow::Error::new(e).context(what)
            })?;
        let mut group = Self { child, job: None };
        // SAFETY: both handles are live. A suspended leader cannot spawn a
        // descendant before job assignment. Fail closed if nesting is denied.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), group.child.as_raw_handle()) }
            == 0
        {
            return Err(io::Error::last_os_error()).context("assign command job");
        }
        group.job = Some(job);
        resume(&group.child)?;
        Ok(group)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // On assignment failure even the suspended child is outside the job.
        let _ = self.child.kill();
        drop(self.job.take());
        let _ = self.child.wait();
    }
}

/// A job object ends with the Spool that made it, so whatever was noted there
/// has ended if that Spool has.
pub(crate) fn ended(note: &Path) -> bool {
    note.exists()
}

/// The job is already gone with the Spool that made it.
pub(crate) fn end(note: &Path) -> bool {
    ended(note)
}

/// So nothing goes on beyond its time.
pub(crate) fn overdue(_: &Path) -> bool {
    true
}

fn read_output(mut stdout: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buf = [0; 16384];
    loop {
        match stdout.read(&mut buf) {
            Ok(0) => return Ok(output),
            Ok(n) => {
                ensure!(n <= limit - output.len(), "command output exceeds limit");
                output.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e).context("read command output"),
        }
    }
}

fn write_input(mut stdin: impl Write, input: &[u8]) -> Result<()> {
    match stdin.write_all(input) {
        Ok(()) => Ok(()),
        // A verifier may close stdin early and still return a useful status.
        Err(e)
            if e.kind() == io::ErrorKind::BrokenPipe
                || e.raw_os_error() == Some(ERROR_NO_DATA as i32) =>
        {
            Ok(())
        }
        Err(e) => Err(e).context("write command input"),
    }
}

/// A stdio server lives until the client closes its input or terminates
/// the launcher. Use the same private job for the server and its children.
pub(crate) fn wait_stdio(command: Command) -> Result<()> {
    let mut group = Group::spawn(command, None)?;
    let status = group.child.wait().context("wait for stdio server")?;
    ensure!(status.success(), "stdio server exited unsuccessfully");
    Ok(())
}

pub(super) fn run(
    command: Command,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
    started: impl FnOnce(u32),
    end: Option<End>,
    look: Option<Look>,
) -> Result<Output> {
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    thread::scope(|scope| {
        // Own the job INSIDE the scope. On every early return, closing its
        // handle tears down the pipe peers before scope joins blocked I/O.
        let most = match look {
            Some(Look::Memory(most)) => Some(most),
            // An agent is none of those that have to leave something.
            _ if end.is_some() => None,
            _ => crate::cores::total().map(|all| all / 4 * 3),
        };
        let mut group = Group::spawn(command, most)?;
        started(group.child.id());
        let stdin = group.child.stdin.take().context("missing stdin pipe")?;
        // None when it goes to a file.
        let stdout = group.child.stdout.take();
        let (writer, results) = mpsc::channel();
        let reader = writer.clone();
        thread::Builder::new().spawn_scoped(scope, move || {
            let read = stdout.map_or(Ok(vec![]), |pipe| read_output(pipe, limit));
            let _ = reader.send(read.map(Some));
        })?;
        thread::Builder::new().spawn_scoped(scope, move || {
            let _ = writer.send(write_input(stdin, input).map(|()| None));
        })?;
        let (mut output, mut looked) = (None, start);
        let status = loop {
            let status = group.child.try_wait().context("observe command status")?;
            if let Some(status) = status {
                break status;
            }
            // Spool itself may have been paused past the limit. A command that
            // finished meanwhile has a result, so only a running one is too late.
            ensure!(start.elapsed() < timeout, "command timed out");
            if looked.elapsed() >= End::EVERY {
                looked = Instant::now();
                ensure!(!end.as_ref().is_some_and(End::wanted), End::TOLD);
            }
            ensure!(!super::stopped(), "stopped");
            if let Some(look) = &look {
                look.check(start.elapsed(), end.as_ref())?;
            }
            let delay = Duration::from_millis(10);
            match results.recv_timeout(delay) {
                Ok(result) => output = result?.or(output),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => thread::sleep(delay),
            }
        };
        // Stop descendants even when they inherited a pipe and the leader
        // succeeded. Drain any buffered bytes after closing.
        drop(group.job.take());
        for result in results {
            output = result?.or(output);
        }
        Ok(Output {
            success: status.success(),
            code: status.code(),
            signal: None,
            stdout: output.context("missing command output")?,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{PYTHON, command, invoke};

    fn python(program: &str, input: &[u8], timeout: u64, limit: usize) -> Result<Output> {
        let dir = tempfile::tempdir()?;
        invoke(
            &[
                PYTHON.into(),
                "-I".into(),
                "-S".into(),
                "-c".into(),
                program.into(),
            ],
            dir.path(),
            input,
            timeout,
            limit,
            &[],
        )
    }

    #[test]
    fn native_commands_receive_literal_argv_and_minimal_environment() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let literal = r#"a " b %SystemRoot% & (*!?^)\"#;
        let result = invoke(
            &[
                PYTHON.into(), "-I".into(), "-S".into(), "-c".into(),
                "import os,sys; assert os.environ['SystemRoot'] and os.environ['PATH']; assert 'HOME' not in os.environ and 'USERPROFILE' not in os.environ; sys.stdout.buffer.write(sys.argv[1].encode())".into(),
                literal.into(),
            ],
            dir.path(), b"", 10_000, 128, &[],
        )?;
        assert!(result.success);
        assert_eq!(result.stdout, literal.as_bytes());
        for name in ["worker.CMD", "worker.bat.", "worker.cmd "] {
            let rejected = invoke(&[name.into()], dir.path(), b"", 100, 8, &[])
                .err()
                .unwrap();
            assert_eq!(
                rejected.to_string(),
                "Windows commands require a native executable"
            );
        }
        Ok(())
    }

    #[test]
    fn interleaves_full_pipes_and_preserves_nonzero_exit() -> Result<()> {
        let input = vec![b'x'; 1024 * 1024];
        let result = python(
            "import sys; sys.stdout.buffer.write(b'z'*131072); sys.stdout.buffer.write(sys.stdin.buffer.read()); sys.exit(7)",
            &input,
            10_000,
            1152 * 1024,
        )?;
        assert!(!result.success);
        assert_eq!(result.code, Some(7));
        assert_eq!(result.stdout.len(), 1152 * 1024);
        assert_eq!(result.stdout[128 * 1024..], input);
        Ok(())
    }

    #[test]
    fn bounded_errors_stop_blocked_pipe_io() {
        let start = Instant::now();
        let error = python("import time; time.sleep(60)", &vec![0; 1024 * 1024], 250, 0)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "command timed out");
        assert!(start.elapsed() < Duration::from_secs(10));
        let error = python(
            "import time; print('private', flush=True); time.sleep(60)",
            b"",
            10_000,
            3,
        )
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "command output exceeds limit");
    }

    #[test]
    fn a_command_that_finished_while_spool_was_paused_keeps_its_result() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let program = "print('ok', end='', flush=True); open('done', 'w')";
        let argv = [PYTHON, "-I", "-S", "-c", program].map(String::from);
        let command = command(&argv, dir.path(), &[])?;
        let result = run(
            command,
            b"",
            1,
            2,
            |_| {
                while !dir.path().join("done").exists() {
                    thread::sleep(Duration::from_millis(10));
                }
                thread::sleep(Duration::from_secs(1));
            },
            None,
            None,
        )?;
        assert!(result.success);
        assert_eq!(result.stdout, b"ok");
        Ok(())
    }

    #[test]
    fn a_command_gets_no_more_memory_than_it_may_take() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (program, ends_well) in [
            ("a = b'x' * 10**7", true),
            ("a = []\nwhile True: a.append(b'x' * 10**6)", false),
        ] {
            let argv = [PYTHON, "-I", "-S", "-c", program].map(String::from);
            let command = command(&argv, dir.path(), &[])?;
            let log = std::fs::File::options().write(true).open("NUL")?;
            let passed = crate::transport::run_small(command, 60_000, log, 200 << 20)?;
            assert_eq!(passed, ends_well, "{program}");
        }
        Ok(())
    }

    #[test]
    fn direct_exit_terminates_descendants_holding_the_pipe() -> Result<()> {
        let result = python(
            "import subprocess,sys; subprocess.Popen([sys.executable, '-I', '-S', '-c', 'import time; time.sleep(60)'], stdout=sys.stdout); sys.stdout.buffer.write(b'ok')",
            b"",
            10_000,
            2,
        )?;
        assert!(result.success);
        assert_eq!(result.stdout, b"ok");
        Ok(())
    }
}

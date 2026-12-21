//! Supervision for trusted, operator-configured commands. A process group
//! handles ordinary descendants, but does not sandbox code or cancel remote jobs.

use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Serde also accepts positional arrays for structs. Wire replies must
// always name their fields, even if the array would decode successfully.
pub(crate) fn object<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Option<T> {
    if !raw.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    serde_json::from_slice(raw).ok()
}

pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
}

struct Group {
    child: Child,
    stopped: bool,
}

impl Group {
    fn exited(&self) -> io::Result<bool> {
        // Observe without reaping. The leader's PID must remain reserved until
        // the last group signal, even if a background process holds stdout.
        // SAFETY: waitid gets writable, zeroed storage for one siginfo_t.
        // With WNOHANG, si_pid remains zero when there is no status to read.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            if libc::waitid(
                libc::P_PID,
                self.child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            ) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(info.si_pid() != 0)
        }
    }

    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        // SAFETY: process_group(0) created this dedicated group at spawn.
        // The child has not been reaped, so the ID cannot be reused yet.
        unsafe { libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL) };
        self.stopped = true;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
        let _ = self.child.wait();
    }
}

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the borrowed pipe keeps its descriptor live for both calls.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A probe shares the exact route with dispatch. No mission bytes are
/// accessible through this variant and its output limit is independent.
pub fn worker(r: &crate::spec::Resource, request: Option<(&[u8], u64)>) -> Result<Output> {
    let mut argv = vec![];
    let mut env = r.env.clone();
    if let Some(alias) = &r.host {
        argv = vec![
            "ssh".into(),
            "-T".into(),
            "-oBatchMode=yes".into(),
            "-oStrictHostKeyChecking=yes".into(),
            "-oConnectTimeout=10".into(),
            "-oForwardAgent=no".into(),
            "--".into(),
            alias.clone(),
        ];
        env = vec!["HOME".into(), "SSH_AUTH_SOCK".into()];
    }
    argv.extend(r.command.clone());
    let (input, timeout_ms, limit) = match request {
        Some((input, timeout)) => (input, timeout, crate::spec::MAX),
        None => {
            ensure!(r.probe, "worker has no probe protocol");
            argv.push("--probe".into());
            (&[][..], 5000, 4096)
        }
    };
    let work = tempfile::tempdir()?;
    invoke(&argv, work.path(), input, timeout_ms, limit, &env)
}

pub fn invoke(
    argv: &[String],
    cwd: &Path,
    mut input: &[u8],
    timeout_ms: u64,
    limit: usize,
    pass_env: &[String],
) -> Result<Output> {
    let program = argv
        .first()
        .filter(|s| !s.is_empty())
        .context("empty command")?;
    ensure!(timeout_ms > 0, "command timeout must be positive");
    let mut command = Command::new(program);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    for key in pass_env {
        ensure!(
            !key.is_empty() && !key.contains(['=', '\0']),
            "invalid environment name"
        );
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }

    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let mut group = Group {
        child: command.spawn().context("could not start command")?,
        stopped: false,
    };
    let mut stdin = group.child.stdin.take();
    let mut stdout = group.child.stdout.take().context("missing stdout pipe")?;
    nonblocking(&stdout).context("configure stdout")?;
    if let Some(writer) = &stdin {
        nonblocking(writer).context("configure stdin")?;
    }
    let mut output = Vec::new();
    let mut buffer = [0; 16384];
    let mut eof = false;
    loop {
        ensure!(start.elapsed() < timeout, "command timed out");
        let exited = match group.exited() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.context("observe command status")?,
        };
        if exited {
            group.stop();
        }
        // Interleave both pipe directions so a worker can start emitting
        // output before it finishes reading a large request.
        let mut progress = false;
        if input.is_empty() || exited {
            stdin = None;
        }
        if let Some(writer) = &mut stdin {
            match writer.write(input) {
                Ok(0) => stdin = None,
                Ok(n) => {
                    input = &input[n..];
                    progress = true;
                }
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => stdin = None,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("write command input"),
            }
        }
        if !eof {
            match stdout.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) => {
                    ensure!(n <= limit - output.len(), "command output exceeds limit");
                    output.extend_from_slice(&buffer[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e).context("read command output"),
            }
        }
        if exited {
            break;
        }
        if !progress {
            // Poll in short intervals to observe leader exit even if a
            // descendant inherits a pipe and keeps it open indefinitely.
            let mut fds = [
                libc::pollfd {
                    fd: stdin.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLOUT,
                    revents: 0,
                },
                libc::pollfd {
                    fd: if eof { -1 } else { stdout.as_raw_fd() },
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let ms = timeout.saturating_sub(start.elapsed()).as_millis().min(10) as i32;
            // SAFETY: both entries in fds remain live throughout poll.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e).context("poll command pipes");
                }
            }
        }
    }

    let status = group.child.wait().context("reap command")?;
    Ok(Output {
        success: status.success(),
        code: status.code(),
        stdout: output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str, input: &[u8], timeout: u64, limit: usize) -> Result<Output> {
        invoke(
            &["/bin/sh".into(), "-c".into(), script.into()],
            Path::new("/"),
            input,
            timeout,
            limit,
            &[],
        )
    }

    #[test]
    fn passes_literal_arguments_and_only_requested_environment() {
        let literal = "$(echo unexpected) *";
        let output = invoke(
            &["/usr/bin/printf".into(), "%s".into(), literal.into()],
            Path::new("/"),
            b"",
            3000,
            128,
            &[],
        )
        .unwrap();
        assert_eq!(output.stdout, literal.as_bytes());
        let env = |pass: &[String]| {
            invoke(
                &["/usr/bin/env".into()],
                Path::new("/"),
                b"",
                3000,
                16384,
                pass,
            )
            .unwrap()
            .stdout
        };
        let default = env(&[]);
        assert!(default.starts_with(b"PATH="));
        assert_eq!(default.iter().filter(|&&b| b == b'\n').count(), 1);
        if std::env::var_os("HOME").is_some() {
            assert!(
                env(&["HOME".into()])
                    .split(|&b| b == b'\n')
                    .any(|v| v.starts_with(b"HOME="))
            );
        }
    }

    #[test]
    fn interleaves_large_reads_and_writes() {
        let input = vec![b'x'; 1024 * 1024];
        let result = run(
            "dd if=/dev/zero bs=1024 count=128; cat",
            &input,
            3000,
            1152 * 1024,
        )
        .unwrap();
        assert!(result.success);
        assert_eq!(result.code, Some(0));
        assert_eq!(result.stdout.len(), 1152 * 1024);
        assert!(result.stdout[128 * 1024..] == input);
    }

    #[test]
    fn verifier_can_ignore_input_and_report_a_nonzero_exit() {
        let result = run(
            "printf no; echo ignored >&2; exit 7",
            &vec![0; 1024 * 1024],
            3000,
            2,
        )
        .unwrap();
        assert_eq!(result.code, Some(7));
        assert!(!result.success);
        assert_eq!(result.stdout, b"no");
    }

    #[test]
    fn errors_do_not_include_command_output() {
        let error = run("printf private; sleep 10", b"", 3000, 6).err().unwrap();
        assert_eq!(error.to_string(), "command output exceeds limit");
    }

    #[test]
    fn times_out_while_input_is_blocked() {
        let before = Instant::now();
        let error = run("sleep 10", &vec![0; 1024 * 1024], 100, 0)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "command timed out");
        assert!(before.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn terminates_background_descendants_holding_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let result = invoke(
            &[
                "/bin/sh".into(),
                "-c".into(),
                "(sleep 0.25; touch leaked) & printf ok".into(),
            ],
            dir.path(),
            b"",
            2000,
            2,
            &[],
        )
        .unwrap();
        assert!(result.success);
        assert_eq!(result.stdout, b"ok");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!dir.path().join("leaked").exists());
    }
}

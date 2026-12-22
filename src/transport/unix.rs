use super::Output;
use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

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

fn spawn(command: &mut Command) -> io::Result<Child> {
    // Darwin creates pipes and sets close-on-exec in separate steps. A
    // simultaneous spawn can inherit the other reader's stdin writer. Both
    // readers then wait forever for EOF or for their peer to finish. Only
    // serialize pipe setup and spawning. All I/O and child work stay parallel.
    #[cfg(target_os = "macos")]
    let _guard = {
        static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        SPAWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    command.spawn()
}

pub(super) fn run(
    mut command: Command,
    mut input: &[u8],
    timeout_ms: u64,
    limit: usize,
) -> Result<Output> {
    command.process_group(0);
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let mut group = Group {
        child: spawn(&mut command).context("could not start command")?,
        stopped: false,
    };
    let mut stdin = group.child.stdin.take();
    // None when it goes to a file.
    let mut stdout = group.child.stdout.take();
    if let Some(reader) = &stdout {
        nonblocking(reader).context("configure stdout")?;
    }
    if let Some(writer) = &stdin {
        nonblocking(writer).context("configure stdin")?;
    }
    let mut output = Vec::new();
    let mut buffer = [0; 16384];
    let mut idle = 1;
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
        if let Some(reader) = &mut stdout {
            match reader.read(&mut buffer) {
                // It closes this as it leaves, so look again right away.
                Ok(0) => (stdout, idle) = (None, 1),
                Ok(n) => {
                    ensure!(n <= limit - output.len(), "command output exceeds limit");
                    output.extend_from_slice(&buffer[..n]);
                    idle = 1;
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
        if progress {
            idle = 1;
        } else {
            // Poll in short intervals to observe leader exit even if a
            // descendant inherits a pipe and keeps it open indefinitely. A
            // quick command is noticed at once. An agent that thinks for an
            // hour costs almost nothing.
            let mut fds = [
                libc::pollfd {
                    fd: stdin.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLOUT,
                    revents: 0,
                },
                libc::pollfd {
                    fd: stdout.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let ms = timeout
                .saturating_sub(start.elapsed())
                .as_millis()
                .min(idle) as i32;
            idle = (idle * 2).min(100);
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

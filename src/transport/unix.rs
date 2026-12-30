use super::{End, Output, Silence};
use anyhow::{Context, Result, ensure};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// Running command groups. A signal handler may only read this and kill.
const SLOTS: usize = 512;
static GROUPS: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];
static SIGNAL: AtomicI32 = AtomicI32::new(0);
static WATCHING: AtomicBool = AtomicBool::new(false);

fn remember(id: u32) {
    let id = id as i32;
    for slot in &GROUPS {
        if slot
            .compare_exchange(0, id, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            if interrupted() {
                stop_running();
            }
            return;
        }
    }
}

fn forget(id: u32) {
    let id = id as i32;
    for slot in &GROUPS {
        let _ = slot.compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// End every command that still runs. Same signal as a timeout: they cannot ignore it.
pub(super) fn stop_running() {
    for slot in &GROUPS {
        let id = slot.load(Ordering::SeqCst);
        if id > 1 {
            // SAFETY: the group was started with process_group(0), and its
            // leader is not forgotten until after wait.
            unsafe { libc::killpg(id, libc::SIGKILL) };
        }
    }
}

pub(super) fn interrupted() -> bool {
    SIGNAL.load(Ordering::SeqCst) != 0
}

pub(super) fn interrupt_code() -> Option<i32> {
    let signal = SIGNAL.load(Ordering::SeqCst);
    (signal != 0).then_some(128 + signal)
}

extern "C" fn on_signal(signal: libc::c_int) {
    // SAFETY: killpg, atomics and _exit are async-signal-safe.
    if SIGNAL.swap(signal, Ordering::SeqCst) != 0 {
        unsafe { libc::_exit(128 + signal) };
    }
    stop_running();
}

pub(super) fn watch() {
    SIGNAL.store(0, Ordering::SeqCst);
    WATCHING.store(true, Ordering::SeqCst);
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only uses async-signal-safe calls.
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
    }
    std::thread::spawn(|| {
        while WATCHING.load(Ordering::SeqCst) {
            if let Some(code) = interrupt_code() {
                std::process::exit(code);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
}

pub(super) fn unwatch() {
    WATCHING.store(false, Ordering::SeqCst);
    SIGNAL.store(0, Ordering::SeqCst);
    // SAFETY: this restores the default handlers.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
    }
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
        forget(self.child.id());
    }
}

/// Whether the group that was noted there has ended. Its number can belong to
/// another program by now, and then the answer is no.
pub(crate) fn ended(note: &Path) -> bool {
    let group = std::fs::read_to_string(note).ok();
    let group = group.and_then(|id| id.parse().ok()).filter(|id| *id > 1);
    let Some(id) = group else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the group is there.
    if unsafe { libc::killpg(id, 0) } < 0 {
        return io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    // Whoever started another one and ended during the first look is seen in the second.
    cfg!(target_os = "linux") && (0..2).all(|_| only_ended(id).unwrap_or(false))
}

/// Whether nothing in this group works any more. A program that has ended stays in the
/// group until whoever started it takes note, and in a container nobody may ever do so.
fn only_ended(group: i32) -> io::Result<bool> {
    let group = group.to_string();
    let mut seen = false;
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        if !entry.file_name().as_encoded_bytes()[0].is_ascii_digit() {
            continue;
        }
        let stat = match std::fs::read(entry.path().join("stat")) {
            Ok(stat) => stat,
            // It is gone since.
            Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => continue,
            Err(err) => return Err(err),
        };
        // Its name stands in brackets and can hold anything. After it come its state, who
        // started it and its group, and much later how many threads it has.
        let stat = String::from_utf8_lossy(&stat);
        let fields: Vec<_> = stat.rsplit(')').next().unwrap_or("").split(' ').collect();
        if fields.get(3) != Some(&group.as_str()) {
            continue;
        }
        // The first thread can end before the others do.
        if !matches!(fields[1], "Z" | "X") || fields.get(18) != Some(&"1") {
            return Ok(false);
        }
        seen = true;
    }
    Ok(seen)
}

/// End the group that was noted there, if it still runs.
pub(crate) fn end(note: &Path) {
    if ended(note) {
        return;
    }
    let group = std::fs::read_to_string(note).ok();
    let group = group.and_then(|id| id.parse().ok()).filter(|id| *id > 1);
    if let Some(id) = group {
        // SAFETY: the note is the group this Spool started for that call.
        unsafe { libc::killpg(id, libc::SIGKILL) };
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

pub(super) fn run(
    mut command: Command,
    mut input: &[u8],
    timeout_ms: u64,
    limit: usize,
    started: impl FnOnce(u32),
    end: Option<End>,
    silence: Option<Silence>,
) -> Result<Output> {
    command.process_group(0);
    let start = Instant::now();
    let timeout = Duration::from_millis(timeout_ms);
    let mut group = Group {
        child: super::spawn(&mut command).map_err(|e| {
            let program = Path::new(command.get_program());
            let hint = if e.kind() == io::ErrorKind::NotFound
                && !(program.is_absolute() && program.exists())
            {
                ". Check that it is installed and on PATH"
            } else {
                ""
            };
            let what = format!("could not start command {}{hint}", program.display());
            anyhow::Error::new(e).context(what)
        })?,
        stopped: false,
    };
    started(group.child.id());
    remember(group.child.id());
    if interrupted() {
        group.stop();
    }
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
    let (mut looked, mut asked) = (start, None);
    loop {
        let exited = match group.exited() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.context("observe command status")?,
        };
        // Spool itself may have been paused past the limit. A command that
        // finished meanwhile has a result, so only a running one is too late.
        ensure!(exited || start.elapsed() < timeout, "command timed out");
        if !exited && looked.elapsed() >= End::EVERY {
            looked = Instant::now();
            if asked.is_none() && end.as_ref().is_some_and(End::wanted) {
                // Without the connection a worker elsewhere ends by itself. One here
                // takes this signal for its deadline, and says that it has ended.
                ensure!(end.as_ref().is_some_and(|end| end.here), End::TOLD);
                // SAFETY: the child is not reaped yet, so the ID is still its own.
                unsafe { libc::kill(group.child.id() as i32, libc::SIGALRM) };
                asked = Some(looked);
            }
            ensure!(
                asked.is_none_or(|at| at.elapsed() < End::PATIENCE),
                End::TOLD
            );
        }
        ensure!(!super::stopped(), "stopped");
        if !exited && let Some(silence) = &silence {
            silence.check(start.elapsed(), end.as_ref())?;
        }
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
        if interrupted() {
            group.stop();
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
        signal: std::os::unix::process::ExitStatusExt::signal(&status),
        stdout: output,
    })
}

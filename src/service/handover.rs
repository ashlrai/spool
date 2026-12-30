//! After an update the kept commands go on as the new program. Each finishes
//! the step it began, then the supervisor starts it again. A job that already
//! runs stays with its worker.
use crate::{
    queue::Queue,
    store::{now, save},
};
use anyhow::Result;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "service.handover";

/// Whether kept commands should leave the program that started them.
pub(crate) fn wanted(state: &Path) -> bool {
    state.join(FILE).try_exists().unwrap_or(false)
}

/// Asks the queue to let a new shift start, and remembers that this is an update.
pub(crate) fn ask(state: &Path) -> Result<()> {
    save(
        &state.join(FILE),
        &json!({"version":1,"at":now(),"to":env!("CARGO_PKG_VERSION")}),
    )?;
    let queue = Queue::new(state);
    if queue.consumer_active()? {
        let _edit = queue.edit()?;
        queue.drain(false, true)?;
    }
    Ok(())
}

pub(crate) fn clear(state: &Path) {
    let _ = fs::remove_file(state.join(FILE));
}

/// A process that still runs the program from before the update.
pub(crate) struct Older {
    pub pid: u32,
    pub version: String,
}

impl Older {
    pub(crate) fn text(&self) -> String {
        format!(
            "waits on Spool {} (pid {}), then starts on this version",
            self.version, self.pid
        )
    }
}

/// The live process of this command, if it still runs the previous program.
pub(crate) fn older(pid: u32, started: Option<u64>, program: &Path) -> Option<Older> {
    if !alive(pid) || !before_update(pid, started, program) {
        return None;
    }
    Some(Older {
        pid,
        version: version_of(pid).unwrap_or_else(|| "an older version".into()),
    })
}

pub(crate) fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        pid > 0 && unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn before_update(pid: u32, started: Option<u64>, program: &Path) -> bool {
    let Ok(meta) = fs::metadata(program) else {
        return true;
    };
    let Ok(changed) = meta.modified() else {
        return false;
    };
    if let Some(began) = process_began(pid) {
        return began < changed;
    }
    started.is_some_and(|at| {
        changed
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .is_some_and(|changed| at < changed.as_secs())
    })
}

fn process_began(pid: u32) -> Option<SystemTime> {
    #[cfg(target_os = "linux")]
    {
        fs::metadata(format!("/proc/{pid}")).ok()?.modified().ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

fn version_of(pid: u32) -> Option<String> {
    let exe = exe_of(pid)?;
    let mut child = Command::new(&exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let end = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    if !status.success() {
        return None;
    }
    let mut said = String::new();
    std::io::Read::read_to_string(&mut child.stdout?, &mut said).ok()?;
    let version = said.split_whitespace().nth(1)?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

fn exe_of(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// The last process the log started under this name.
pub(crate) fn last_pid(state: &Path, name: &str) -> Option<u32> {
    let text = fs::read_to_string(state.join("service.log")).ok()?;
    text.lines().rev().find_map(|line| {
        let row: serde_json::Value = serde_json::from_str(line).ok()?;
        (row["event"] == "started" && row["name"] == name)
            .then(|| row["pid"].as_u64())
            .flatten()
            .and_then(|pid| u32::try_from(pid).ok())
    })
}

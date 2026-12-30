//! After an update the kept commands go on as the new program. Each finishes
//! the step it began, then the supervisor starts it again. A job that already
//! runs stays with its worker.
use crate::store::{now, save};
use anyhow::Result;
use serde_json::json;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FILE: &str = "service.handover";

/// Whether kept commands should leave the program that started them.
pub(crate) fn wanted(state: &Path) -> bool {
    state.join(FILE).try_exists().unwrap_or(false)
}

/// Remembers that a kept shift which ends now lets the next one start at once.
pub(crate) fn note(state: &Path) -> Result<()> {
    let note = json!({"version":1,"at":now(),"to":env!("CARGO_PKG_VERSION")});
    save(&state.join(FILE), &note)
}

pub(crate) fn clear(state: &Path) {
    let _ = fs::remove_file(state.join(FILE));
}

/// A process that still runs the program from before the update.
pub(crate) struct Older {
    pub pid: u32,
    /// Only Linux can still run a program that was replaced, so only there it can say it.
    pub version: Option<String>,
}

impl Older {
    pub(crate) fn text(&self) -> String {
        let older = match &self.version {
            Some(version) => format!("Spool {version}"),
            None => "an older Spool".into(),
        };
        let pid = self.pid;
        format!("waits on {older} (pid {pid}), then starts on this version")
    }
}

/// This process, if it still lives.
pub(crate) fn older(pid: u32) -> Option<Older> {
    alive(pid).then(|| Older {
        pid,
        version: version_of(pid),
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

fn version_of(pid: u32) -> Option<String> {
    // The link leads to the program itself, also after its file is gone.
    let exe = cfg!(target_os = "linux").then(|| format!("/proc/{pid}/exe"))?;
    let mut child = Command::new(exe)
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

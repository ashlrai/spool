//! A pool can name a command that every check and guard runs inside. Spool only
//! starts it. What it keeps out is up to that command.
use crate::{
    spec::{MAX, Pool},
    transport::{Output, invoke},
};
use anyhow::{Context, Result, bail};
use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Starting a container can take a few seconds.
const START_MS: u64 = 30_000;

/// Jobs that follow each other share one trial. A worker that goes on for longer
/// tries again, because the sandbox can break in the meantime.
const PROVED_FOR: Duration = Duration::from_secs(60);

/// The last sandbox trial, when it ran, and any error it gave.
static PROVED: Mutex<Option<(Vec<String>, Instant, Option<String>)>> = Mutex::new(None);

const WITH_CACHES: &[&str] = &[
    "sh",
    "-c",
    r#"
cache=$(mktemp -d "$TMPDIR/.spool-cache.XXXXXXXXXX") || exit 125
mkdir "$cache/go-build" || exit 125
export GOCACHE="$cache/go-build" XDG_CACHE_HOME="$cache"
exec "$@"
"#,
    "spool-cache",
];

pub(crate) fn default_fence() -> Option<Vec<String>> {
    let (tool, args): (&str, &[&str]) = match std::env::consts::OS {
        "linux" => (
            "bwrap",
            &[
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/run",
                "--tmpfs",
                "/tmp",
                "--bind",
                "{dir}",
                "{dir}",
                "--chdir",
                "{dir}",
                "--unshare-all",
                "--die-with-parent",
                "--new-session",
                "--",
                "env",
                "TMPDIR=/tmp",
            ],
        ),
        "macos" => (
            "sandbox-exec",
            &[
                "-D",
                "DIR={dir}",
                "-p",
                r#"(version 1) (allow default) (deny network*) (deny mach-lookup) (allow mach-lookup (global-name "com.apple.system.opendirectoryd.libinfo")) (deny file-write*) (allow file-write* (subpath (param "DIR")) (literal "/dev/null"))"#,
                "env",
                "TMPDIR={dir}",
            ],
        ),
        _ => return None,
    };
    let path = std::env::var_os("PATH")?;
    let bin = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(tool))
        .find(|bin| crate::transport::runs(bin))?;
    Some(
        std::iter::once(bin.to_str()?.to_owned())
            .chain(args.iter().chain(WITH_CACHES).map(|&s| s.to_owned()))
            .collect(),
    )
}

/// Each ends with code 7, which no check may end with, if it can see the file
/// that `prove` puts in its folder. With sh it also needs that folder and a
/// temp folder that it can write in, or checks would fail for the lack of them.
/// It writes a file, because test -w can tell root yes where no write works. It
/// opens the probe first, so that it leaves nothing in another folder.
/// Unix and nearly every container image have sh. Windows has cmd, but its
/// container may run Linux.
const PROBE: &[u8] = b"spool-probe\n";

const HARMLESS: &[&[&str]] = &[
    #[cfg(windows)]
    &[
        "cmd",
        "/d",
        "/c",
        "if exist probe (copy /y probe made >nul && exit 7)",
    ],
    &[
        "sh",
        "-c",
        r#"set -C || exit 71; test -r probe || exit 72; IFS= read -r v <probe || exit 72; printf '%s\n' "$v" >made || exit 73; p="${TMPDIR:-/tmp}/spool-probe-$$"; printf '%s\n' "$v" >"$p" || exit 74; rm -f -- "$p" 2>/dev/null; exit 7"#,
    ],
];

/// Run one check in its fresh folder, inside the sandbox if the pool names one.
pub(crate) fn run(pool: &Pool, check: &[String], dir: &Path, timeout_ms: u64) -> Result<Output> {
    let Some(inside) = &pool.check_inside else {
        return invoke(check, dir, &[], timeout_ms, MAX, &[]);
    };
    // The sandbox would take it for an option of its own, and could open up. The
    // env at the end of one would take it for a variable, and could run nothing.
    if check
        .first()
        .is_some_and(|program| program.starts_with('-') || program.contains('='))
    {
        bail!("the program of a check in a sandbox cannot start with - or contain =");
    }
    // The sandbox of macOS goes by real paths, and its temporary folder is behind
    // a link. On Windows a real path has a prefix that many programs refuse.
    let real = if cfg!(windows) {
        dir.to_owned()
    } else {
        dir.canonicalize()?
    };
    let folder = real.to_str().context("check_inside needs UTF-8 paths")?;
    let seconds = timeout_ms.div_ceil(1000).to_string();
    let command: Vec<_> = inside
        .iter()
        .map(|arg| arg.replace("{seconds}", &seconds).replace("{dir}", folder))
        .chain(check.iter().cloned())
        .collect();
    invoke(&command, dir, &[], timeout_ms, MAX, &[])
}

/// Try the sandbox before anything depends on it. Some end with code 1 when they
/// cannot start, and that would read as a wrong answer. So would one that hides
/// the folder. Only our own file is in it, so a sandbox that would come out of a
/// check's own files fails here too.
pub(crate) fn prove(pool: &Pool) -> Result<()> {
    let Some(inside) = &pool.check_inside else {
        return Ok(());
    };
    // Held during the trial, so that jobs which start together share it.
    let mut proved = PROVED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((last, at, err)) = proved.as_ref() {
        if last == inside && at.elapsed() < PROVED_FOR {
            return match err {
                Some(msg) => bail!("{msg}"),
                None => Ok(()),
            };
        }
    }
    let mut ended = String::new();
    for program in HARMLESS {
        let program: Vec<_> = program.iter().map(|&s| s.to_owned()).collect();
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("probe"), PROBE)?;
        ended = match run(pool, &program, dir.path(), START_MS) {
            Ok(out)
                if out.code == Some(7)
                    && dir
                        .path()
                        .join("made")
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == PROBE.len() as u64)
                    && std::fs::read(dir.path().join("made")).is_ok_and(|b| b == PROBE) =>
            {
                *proved = Some((inside.clone(), Instant::now(), None));
                return Ok(());
            }
            Ok(out) if out.code == Some(7) => {
                "it ended with code 7 without writing in the folder".into()
            }
            Ok(out) => match out.code {
                Some(71) => "it could not prepare a safe temp-file probe".into(),
                Some(72) => "it could not read the file in the check's folder".into(),
                Some(73) => "it could not write in the check's folder".into(),
                Some(74) => "it could not write in its temp folder".into(),
                Some(126) => "it could not run sh inside the sandbox (code 126)".into(),
                Some(127) => "it could not find sh inside the sandbox (code 127)".into(),
                Some(n) => format!("it ended with code {n}"),
                None => "it ended with a signal".into(),
            },
            Err(err) => format!("it could not start: {err:#}"),
        };
        ended += &format!(" from {program:?}");
    }
    let msg = format!(
        "the sandbox in check_inside does not work, so nothing was checked: \
         a test program should read a file in the check's folder, \
         write in that folder, \
         have a temp folder it can write in and \
         end with code 7, but {ended}. \
         Repair check_inside, then retry the operation; use spool resume for a run \
         or spool queue retry for a held job."
    );
    *proved = Some((inside.clone(), Instant::now(), Some(msg.clone())));
    bail!("{msg}")
}

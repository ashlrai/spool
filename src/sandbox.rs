//! A pool can name a command that every check and guard runs inside. Spool only
//! starts it. What it keeps out is up to that command.
use crate::{
    spec::{MAX, Pool},
    transport::{self, Output, ends_with_spool, runs},
};
use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Starting a container can take a few seconds.
const START_MS: u64 = 30_000;

/// Jobs that follow each other share one trial. A worker that goes on for longer
/// tries again, because the sandbox can break or be repaired in the meantime.
const PROVED_FOR: Duration = Duration::from_secs(60);

enum Proof {
    Works(Instant),
    Failed(String, Instant),
}

/// The last sandbox trial, what it found, and when.
static PROVED: Mutex<Option<(Vec<String>, Proof)>> = Mutex::new(None);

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
    let fence: &[&str] = match std::env::consts::OS {
        "linux" => &[
            "bwrap",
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
            // Root could mount all of it again and write.
            "--cap-drop",
            "ALL",
            "--",
            "env",
            "TMPDIR=/tmp",
        ],
        "macos" => &[
            "sandbox-exec",
            "-D",
            "DIR={dir}",
            "-p",
            r#"(version 1) (allow default) (deny network*) (deny mach-lookup) (allow mach-lookup (global-name "com.apple.system.opendirectoryd.libinfo")) (deny file-write*) (allow file-write* (subpath (param "DIR")) (literal "/dev/null"))"#,
            "env",
            "TMPDIR={dir}",
        ],
        _ => return None,
    };
    let bin = std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(fence[0]))
        .find(|bin| runs(bin))?;
    let mut words: Vec<_> = std::iter::once(bin.to_str()?)
        .chain(fence[1..].iter().chain(WITH_CACHES).copied())
        .map(str::to_owned)
        .collect();
    // The rules of macOS close all sockets already.
    if cfg!(target_os = "linux") {
        let at = words.iter().position(|word| word == "--tmpfs")?;
        for folder in hosts(Path::new("/"), std::env::home_dir().as_deref()) {
            words.splice(at..at, ["--tmpfs".into(), folder.to_str()?.to_owned()]);
        }
    }
    Some(words)
}

/// Where a program listens that starts containers or virtual computers. It does outside
/// what it is asked, so whoever may ask it can write anywhere. All of /run is empty in the
/// fence, and Docker Desktop has its sockets in the home folder.
fn hosts(root: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let own = [".docker/desktop", ".docker/run"];
    let own = home
        .into_iter()
        .flat_map(|home| own.map(|at| home.join(at)));
    let all = [
        "var/lib/lxd",
        "var/snap/lxd/common",
        "var/lib/incus",
        "var/lib/incus-user",
    ];
    own.chain(all.map(|at| root.join(at)))
        .filter_map(|folder| folder.canonicalize().ok())
        .filter(|folder| folder.is_dir())
        .collect()
}

/// Each ends with code 7, which no check may end with, if it can see the file
/// that `prove` puts in its folder. With sh it also needs that folder and a
/// temp folder that it can write in, or checks would fail for the lack of them.
/// It writes a file, because test -w can tell root yes where no write works. It
/// opens the probe first, so that it leaves nothing in another folder.
/// Unix and nearly every container image have sh. Windows has cmd, but its
/// container may run Linux.
/// How the reason begins if it did not start. The inbox knows it by this.
pub(crate) const BROKEN: &str = "the sandbox in check_inside does not work";

const HARMLESS: &[&[&str]] = &[
    #[cfg(windows)]
    &["cmd", "/d", "/c", "if exist probe exit 7"],
    &[
        "sh",
        "-c",
        r#"set -C && echo <probe >made && p="${TMPDIR:-/tmp}/spool-probe-$$" && echo <probe >"$p" && rm -f -- "$p" && test -r probe && exit 7"#,
    ],
];

/// Run one check in its fresh folder, inside the sandbox if the pool names one.
pub(crate) fn run(pool: &Pool, check: &[String], dir: &Path, timeout_ms: u64) -> Result<Output> {
    let check = &*crate::upkeep::renewed(check);
    let Some(inside) = &pool.check_inside else {
        return ends_with_spool(|| checked(check, dir, timeout_ms));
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
    ends_with_spool(|| checked(&command, dir, timeout_ms))
}

fn checked(argv: &[String], dir: &Path, timeout_ms: u64) -> Result<Output> {
    let mut command = transport::command(argv, dir, &[])?;
    command.envs(transport::own_python(dir));
    transport::run(command, &[], timeout_ms, MAX)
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
    if let Some((last, proof)) = proved.as_ref()
        && last == inside
    {
        match proof {
            Proof::Works(at) if at.elapsed() < PROVED_FOR => return Ok(()),
            Proof::Failed(message, at) if at.elapsed() < PROVED_FOR => {
                bail!("{message}");
            }
            _ => {}
        }
    }
    let mut ended = String::new();
    for program in HARMLESS {
        let program: Vec<_> = program.iter().map(|&s| s.to_owned()).collect();
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("probe"), "")?;
        ended = match run(pool, &program, dir.path(), START_MS) {
            Ok(out) if out.code == Some(7) => {
                *proved = Some((inside.clone(), Proof::Works(Instant::now())));
                return Ok(());
            }
            Ok(out) => out.code.map_or("a signal".into(), |n| format!("code {n}")),
            Err(err) => format!("{err:#}"),
        };
        ended += &format!(" from {program:?}");
    }
    let message = format!(
        "{BROKEN}, so nothing was checked: \
         a test program should read a file in the check's folder, \
         write in that folder, \
         have a temp folder it can write in and \
         end with code 7, but got: {ended}"
    );
    *proved = Some((
        inside.clone(),
        Proof::Failed(message.clone(), Instant::now()),
    ));
    bail!("{message}")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_starts_containers_is_out_of_reach_wherever_it_listens() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home/me");
        assert_eq!(hosts(&root, Some(&home)), Vec::<PathBuf>::new());
        let there = [
            "home/me/.docker/run",
            "var/lib/lxd",
            "var/snap/lxd/common",
            "data/incus",
        ];
        for folder in there {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        // The fence needs the folder itself, not a link to it.
        std::os::unix::fs::symlink(root.join("data/incus"), root.join("var/lib/incus")).unwrap();
        let found = hosts(&root, Some(&home));
        assert_eq!(found, there.map(|folder| root.join(folder)));
        assert_eq!(hosts(&root, None).len(), 3);
    }

    #[test]
    fn the_docs_show_the_program_that_a_sandbox_has_to_run() {
        let shown = HARMLESS.last().unwrap()[2];
        let page = include_str!("../docs/sandbox.md");
        assert!(page.contains(&format!("\nsh -c '{shown}'\n")));
    }
}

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

/// Where a program listens that does outside what it is asked, so whoever may ask it gets out
/// of the fence: one that starts containers can write anywhere, and `ssh` runs commands on each
/// server that it keeps a connection to. All of /run is empty in the fence. Those of an account
/// are in its home folder, some also in one that a program made for itself.
fn hosts(root: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let own = [".docker/desktop", ".docker/run", ".ssh", ".gnupg"];
    // What is below / has its own rules.
    let home = home.filter(|home| home.parent().is_some());
    let own = home
        .into_iter()
        .flat_map(|home| own.map(|at| home.join(at)));
    let all = [
        "var/lib/lxd",
        "var/snap/lxd/common",
        "var/lib/incus",
        "var/lib/incus-user",
    ];
    let mut found: Vec<PathBuf> = vec![];
    for folder in own
        .chain(all.map(|at| root.join(at)))
        .chain(home.into_iter().flat_map(listening))
    {
        if let Ok(folder) = folder.canonicalize()
            && folder.is_dir()
            && !found.iter().any(|known| folder.starts_with(known))
        {
            found.push(folder);
        }
    }
    found
}

/// The folders one or two levels below this one that hold a socket now.
fn listening(home: &Path) -> Vec<PathBuf> {
    #[cfg(unix)]
    fn look(folder: &Path, levels: u8, found: &mut Vec<PathBuf>) {
        use std::os::unix::fs::FileTypeExt;
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_socket() {
                found.push(folder.into());
            } else if kind.is_dir() && levels > 0 {
                look(&entry.path(), levels - 1, found);
            }
        }
    }
    #[cfg(not(unix))]
    fn look(_: &Path, _: u8, _: &mut Vec<PathBuf>) {}
    let mut found = vec![];
    look(home, 2, &mut found);
    // Nothing would run without the home folder itself.
    found.retain(|folder| folder != home);
    found.sort();
    found.dedup();
    found
}

/// What the fence of this pool leaves in reach although a program can listen there. A folder
/// that somebody lets a check use on purpose has its name in the fence.
pub(crate) fn in_reach(pool: &Pool) -> Vec<PathBuf> {
    let Some(inside) = pool
        .check_inside
        .as_ref()
        .filter(|_| cfg!(target_os = "linux"))
    else {
        return vec![];
    };
    left_open(
        inside,
        hosts(Path::new("/"), std::env::home_dir().as_deref()),
    )
}

fn left_open(inside: &[String], hosts: Vec<PathBuf>) -> Vec<PathBuf> {
    let bwrap = |word: &String| Path::new(word).file_name().is_some_and(|n| n == "bwrap");
    let all = |words: &[String]| words == ["/", "/"];
    if !inside.iter().any(bwrap) || !inside.windows(2).any(all) {
        return vec![];
    }
    let named = inside
        .iter()
        .filter(|word| word.len() > 1 && word.starts_with('/'));
    let named: Vec<_> = named
        .filter_map(|word| Path::new(word).canonicalize().ok())
        .collect();
    let open = |host: &PathBuf| !named.iter().any(|at| host.starts_with(at));
    hosts.into_iter().filter(open).collect()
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

/// What a check gets that runs in no sandbox. Behind a proxy it can install nothing without the
/// way to the internet, and would refuse what is right. It has the rights of the person in any
/// case. The address of a proxy can hold a password, so a sandbox does not get it.
pub(crate) fn variables(named: impl IntoIterator<Item = String>) -> Vec<String> {
    named.into_iter().chain(transport::network()).collect()
}

/// Run one check in its fresh folder, inside the sandbox if the pool names one.
pub(crate) fn run(
    pool: &Pool,
    check: &[String],
    dir: &Path,
    timeout_ms: u64,
    env: &[String],
) -> Result<Output> {
    let check = &*crate::upkeep::renewed(check);
    let Some(inside) = &pool.check_inside else {
        let env = variables(env.iter().cloned());
        return ends_with_spool(|| checked(check, dir, timeout_ms, &env));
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
    ends_with_spool(|| checked(&command, dir, timeout_ms, env))
}

fn checked(argv: &[String], dir: &Path, timeout_ms: u64, env: &[String]) -> Result<Output> {
    let mut command = transport::command(argv, dir, env)?;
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
        ended = match run(pool, &program, dir.path(), START_MS, &[]) {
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
    fn whatever_listens_in_the_home_folder_is_out_of_reach() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("me");
        for folder in [
            ".ssh",
            ".cargo/bin",
            ".tool/run/deep",
            ".agent/a",
            "src/app",
        ] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let listens = [
            "s",
            ".tool/run/s",
            ".tool/run/deep/s",
            ".agent/s",
            ".agent/a/s",
        ];
        let _open =
            listens.map(|at| std::os::unix::net::UnixListener::bind(home.join(at)).unwrap());
        std::fs::write(home.join("src/app/file"), "").unwrap();
        let hidden = [".ssh", ".agent", ".tool/run"].map(|at| home.join(at));
        assert_eq!(hosts(&root, Some(&home)), hidden);

        // The older example says nothing of them. One that names a folder means it.
        let words = |more: &[&str]| -> Vec<String> {
            let fence = ["bwrap", "--ro-bind", "/", "/", "--tmpfs", "/run"];
            fence.iter().chain(more).map(|&s| s.into()).collect()
        };
        assert_eq!(left_open(&words(&[]), hidden.to_vec()), hidden);
        let [ssh, agent, run] = hidden.each_ref().map(|at| at.to_str().unwrap());
        let some = words(&["--tmpfs", ssh, "--ro-bind", agent, agent]);
        assert_eq!(left_open(&some, hidden.to_vec()), [Path::new(run)]);
        let other = ["box", "/"].map(String::from);
        assert_eq!(left_open(&other, hidden.to_vec()), Vec::<PathBuf>::new());
    }

    #[test]
    fn the_docs_show_the_program_that_a_sandbox_has_to_run() {
        let shown = HARMLESS.last().unwrap()[2];
        let page = include_str!("../docs/sandbox.md");
        assert!(page.contains(&format!("\nsh -c '{shown}'\n")));
    }
}

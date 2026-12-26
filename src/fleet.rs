//! Shared transport for built-in, non-interactive machine inventory.
//! Only operator-enabled SSH aliases can be addressed. No URLs, commands,
//! adapter paths or environment variables come from the dashboard or a job.
use crate::{
    spec::{Map, Pool, digest, hash, read},
    store::{lock, now, save},
    transport::{PYTHON, invoke, object},
};
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    thread,
};

pub const LOCAL: &str = "local";
pub fn hosts(pool: &Pool) -> BTreeSet<String> {
    pool.resources
        .values()
        .filter(|r| !r.disabled)
        .filter_map(|r| r.host.clone())
        .filter(|h| h != LOCAL)
        .collect()
}

/// The enabled peers that may run checks.
pub(crate) fn checkers(pool: &Pool) -> Vec<String> {
    let enabled = hosts(pool);
    let mut named = pool.checks.clone();
    named.retain(|host| enabled.contains(host));
    named
}

/// The coordinator and every enabled peer.
pub fn machines(pool: &Pool) -> Vec<String> {
    std::iter::once(LOCAL.to_owned())
        .chain(hosts(pool))
        .collect()
}

#[derive(clap::Args, Default)]
pub struct Scope {
    /// Include all enabled SSH peers and the coordinator.
    #[arg(long, conflicts_with = "host")]
    fleet: bool,
    /// Select the coordinator (local) or a single enabled SSH alias.
    #[arg(long)]
    host: Option<String>,
}

impl Scope {
    pub fn select(&self, pool: &Pool) -> Result<Vec<String>> {
        if self.fleet {
            let hosts = machines(pool);
            ensure!(hosts.len() <= 65, "select one of at most 64 peers");
            Ok(hosts)
        } else {
            let host = self.host.as_deref().unwrap_or(LOCAL);
            allowed(pool, host)?;
            Ok(vec![host.to_owned()])
        }
    }
}

pub fn allowed(pool: &Pool, host: &str) -> Result<()> {
    ensure!(
        host == LOCAL
            || pool
                .resources
                .values()
                .any(|r| !r.disabled && r.host.as_deref() == Some(host)),
        "{host} is not local or an enabled SSH alias; use one of: {}",
        std::iter::once(LOCAL.to_owned())
            .chain(hosts(pool))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

pub fn parallel<T: Send>(hosts: &[String], f: impl Fn(&str) -> T + Sync) -> Map<T> {
    let mut output = Map::new();
    for batch in hosts.chunks(4) {
        thread::scope(|s| {
            let handles: Vec<_> = batch.iter().map(|id| (id, s.spawn(|| f(id)))).collect();
            for (id, h) in handles {
                output.insert(id.clone(), h.join().expect("machine task"));
            }
        })
    }
    output
}

// The embedded script is stdin, not a command-line argument (including on
// Windows). A remote shell sees only fixed words and restricted version IDs.
pub fn invoke_script<T: DeserializeOwned>(
    pool: &Pool,
    host: &str,
    body: &[u8],
    args: &[String],
    timeout: u64,
) -> Result<T> {
    deliver(pool, host, body, &[], args, timeout)
}

/// The same with files, which the script then reads from its input.
pub fn deliver<T: DeserializeOwned>(
    pool: &Pool,
    host: &str,
    body: &[u8],
    files: &[u8],
    args: &[String],
    timeout: u64,
) -> Result<T> {
    allowed(pool, host)?;
    ensure!(
        args.iter().all(|s| !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(&b))),
        "invalid inventory argument"
    );
    let body = crate::transport::with_runtime_bytes(body);
    let loader = || format!("import sys;exec(sys.stdin.buffer.read({}))", body.len());
    let (argv, env) = if host == LOCAL {
        let mut cmd = vec![PYTHON.into(), "-I".into(), "-S".into()];
        if files.is_empty() {
            cmd.push("-".into());
        } else {
            cmd.push("-c".into());
            cmd.push(loader());
        }
        cmd.extend_from_slice(args);
        (
            cmd,
            Vec::from(
                [
                    "HOME",
                    "USERPROFILE",
                    "XDG_CACHE_HOME",
                    // Where somebody keeps local models, for storage.py.
                    "OLLAMA_MODELS",
                    "HF_HOME",
                    "HF_HUB_CACHE",
                    "LOCALAPPDATA",
                    "APPDATA",
                    "TEMP",
                    "TMP",
                    "DISABLE_UPDATES",
                ]
                .map(String::from),
            ),
        )
    } else {
        // Python reads a script from its input to the end. With files behind the
        // script, it has to be told where that is.
        let script = match files.len() {
            0 => "-".into(),
            _ => format!("-c '{}'", loader()),
        };
        let cmd = format!(
            r#"export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$HOME/.lmstudio/bin:/usr/bin:/bin:/usr/sbin:/sbin"; exec python3 -I -S {script} {}"#,
            args.join(" ")
        );
        (
            vec![
                "ssh".into(),
                "-T".into(),
                "-oBatchMode=yes".into(),
                "-oForwardAgent=no".into(),
                "-oClearAllForwardings=yes".into(),
                "-oPermitLocalCommand=no".into(),
                "-oStrictHostKeyChecking=yes".into(),
                "-oConnectTimeout=8".into(),
                "--".into(),
                host.to_owned(),
                cmd,
            ],
            vec!["HOME".into(), "SSH_AUTH_SOCK".into()],
        )
    };
    // Not in a folder made for it. On a full disk there is no room for one, and
    // the script may be the one that makes room.
    let out = invoke(
        &argv,
        &std::env::temp_dir(),
        &[&body, files].concat(),
        timeout,
        512 * 1024,
        &env,
    )?;
    ensure!(
        out.success,
        "{}",
        if host == LOCAL {
            format!(
                "machine inventory unavailable: {PYTHON} failed on local; check {PYTHON} --version"
            )
        } else {
            format!(
                "machine inventory unavailable: SSH or python3 failed on {host}; check ssh -oBatchMode=yes {host} python3 --version"
            )
        }
    );
    object(&out.stdout).context("invalid inventory response")
}

fn path_kind(meta: &fs::Metadata) -> &'static str {
    let kind = meta.file_type();
    if kind.is_symlink() {
        "symlink"
    } else if kind.is_dir() {
        "directory"
    } else if kind.is_file() {
        "regular file"
    } else {
        "special file"
    }
}

fn path_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "path".to_owned())
}

pub(crate) fn check_dir(path: &Path) -> Result<bool> {
    let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Ok(true);
    };
    if let Some(state) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(state) {
            Ok(meta) => ensure!(
                meta.file_type().is_dir(),
                "invalid inventory directory: {} is a {}, expected a directory; remove or replace it",
                path_name(state),
                path_kind(&meta)
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_dir(),
                "invalid inventory directory: {} is a {}, expected a directory; remove or replace it",
                path_name(dir),
                path_kind(&meta)
            );
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn ensure_dir(path: &Path) -> Result<()> {
    if !check_dir(path)? {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let meta = fs::symlink_metadata(dir)?;
        ensure!(
            meta.file_type().is_dir(),
            "invalid inventory directory: {} is a {}, expected a directory; remove or replace it",
            path_name(dir),
            path_kind(&meta)
        );
    }
    Ok(())
}

pub(crate) fn check_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.file_type().is_file(),
            "invalid inventory file: {} is a {}, expected a regular file; remove or replace it",
            path_name(path),
            path_kind(&meta)
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub trait Snapshot: Serialize + DeserializeOwned {
    const NAME: &'static str;
    fn observed_at(&self) -> u64;
    fn validate(&self) -> Result<()>;
    fn path(state: &Path, pool: &Pool, host: &str) -> Result<PathBuf> {
        allowed(pool, host)?;
        Ok(Self::place(state, &hash(pool)?, host))
    }
    /// The same for a computer of this pool, whose hash takes a while with many agents.
    fn place(state: &Path, pool_sha256: &str, host: &str) -> PathBuf {
        let host = digest(host.as_bytes());
        let name = format!("{}-{pool_sha256}-{host}.json", Self::NAME);
        state.join("inventory").join(name)
    }
    fn cached(state: &Path, pool: &Pool, host: &str) -> Result<Option<Self>> {
        Self::open(&Self::path(state, pool, host)?)
    }
    fn open(path: &Path) -> Result<Option<Self>> {
        if !check_dir(path)? {
            return Ok(None);
        }
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            meta.file_type().is_file(),
            "invalid inventory file: {} is a {}, expected a regular file; remove or replace it",
            path_name(path),
            path_kind(&meta)
        );
        ensure!(meta.len() <= 1024 * 1024, "invalid inventory size");
        let row: Self = read(path)?;
        row.validate()?;
        Ok(Some(row))
    }
    fn store_at(&self, path: &Path) -> Result<()> {
        self.validate()?;
        ensure!(
            now().abs_diff(self.observed_at()) <= 300,
            "machine clock mismatch"
        );
        ensure_dir(path)?;
        let lock_path = path.with_extension("lock");
        check_file(&lock_path)?;
        let _lock = lock(&lock_path)?;
        check_file(path)?;
        if let Ok(Some(prev)) = Self::open(path)
            && prev.observed_at() > self.observed_at()
            && prev.observed_at().saturating_sub(now()) <= 300
        {
            return Ok(());
        }
        save(path, self)
    }
    fn store(&self, state: &Path, pool: &Pool, host: &str) -> Result<()> {
        let path = Self::path(state, pool, host)?;
        self.store_at(&path)
    }
}

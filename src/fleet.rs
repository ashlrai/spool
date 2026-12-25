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
        host == LOCAL || hosts(pool).contains(host),
        "expected local or an enabled SSH alias"
    );
    Ok(())
}

pub fn parallel<T: Send>(hosts: &[String], f: impl Fn(&str) -> T + Sync) -> Map<T> {
    thread::scope(|s| {
        let f = &f;
        let (send, receive) = std::sync::mpsc::channel();
        let mut output = Map::new();
        let mut next = 0;
        let mut active = 0;
        while next < hosts.len() || active > 0 {
            while next < hosts.len() && active < 4 {
                let id = &hosts[next];
                let tell = send.clone();
                s.spawn(move || {
                    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(id)));
                    let _ = tell.send((id.clone(), value));
                });
                next += 1;
                active += 1;
            }
            let (id, value) = receive.recv().expect("machine task");
            active -= 1;
            let value = match value {
                Ok(value) => value,
                Err(error) => std::panic::resume_unwind(error),
            };
            output.insert(id, value);
        }
        output
    })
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
    let (argv, env) = if host == LOCAL {
        let mut cmd = vec![PYTHON.into(), "-I".into(), "-S".into()];
        if files.is_empty() {
            cmd.push("-".into());
        } else {
            cmd.push("-c".into());
            cmd.push(format!(
                "import sys;exec(sys.stdin.buffer.read({}))",
                body.len()
            ));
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
            _ => format!(
                "-c 'import sys;exec(sys.stdin.buffer.read({}))'",
                body.len()
            ),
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
    ensure!(out.success, "machine inventory unavailable");
    object(&out.stdout).context("invalid inventory response")
}

pub trait Snapshot: Serialize + DeserializeOwned {
    const NAME: &'static str;
    fn observed_at(&self) -> u64;
    fn validate(&self) -> Result<()>;
    fn path(state: &Path, pool: &Pool, host: &str) -> Result<PathBuf> {
        let pool_hash = hash(pool)?;
        Self::path_with_hash(state, pool, &pool_hash, host)
    }
    fn path_with_hash(state: &Path, pool: &Pool, pool_hash: &str, host: &str) -> Result<PathBuf> {
        allowed(pool, host)?;
        Ok(state.join("inventory").join(format!(
            "{}-{}-{}.json",
            Self::NAME,
            pool_hash,
            digest(host.as_bytes())
        )))
    }
    fn read_path(path: &Path) -> Result<Option<Self>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        ensure!(meta.file_type().is_file(), "invalid inventory file");
        ensure!(meta.len() <= 1024 * 1024, "invalid inventory size");
        let row: Self = read(path)?;
        row.validate()?;
        Ok(Some(row))
    }
    fn cached(state: &Path, pool: &Pool, host: &str) -> Result<Option<Self>> {
        let path = Self::path(state, pool, host)?;
        Self::read_path(&path)
    }
    fn store(&self, state: &Path, pool: &Pool, host: &str) -> Result<()> {
        let pool_hash = hash(pool)?;
        self.store_with_hash(state, pool, &pool_hash, host)
    }
    fn store_with_hash(
        &self,
        state: &Path,
        pool: &Pool,
        pool_hash: &str,
        host: &str,
    ) -> Result<()> {
        self.validate()?;
        ensure!(
            now().abs_diff(self.observed_at()) <= 300,
            "machine clock mismatch"
        );
        let path = Self::path_with_hash(state, pool, pool_hash, host)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let _lock = lock(&path.with_extension("lock"))?;
        if let Ok(Some(prev)) = Self::read_path(&path)
            && prev.observed_at() > self.observed_at()
            && prev.observed_at().saturating_sub(now()) <= 300
        {
            return Ok(());
        }
        save(&path, self)
    }
}

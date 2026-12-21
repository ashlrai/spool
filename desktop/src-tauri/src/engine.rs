//! Only the packaged engine runs. Keep OS commands, paths and prompt bytes out
//! of the webview's control. Worker isolation and dispatch live in the CLI.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone)]
pub struct Engine(pub PathBuf);

fn command(executable: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(executable);
    // Only the pinned read command may inherit the dedicated Slack grant.
    // Queue workers, other providers and offline status checks never need it.
    if !matches!(
        args,
        ["bus", "--expect-pool", _, "slack", "--id", _, "replies"]
            | [
                "bus",
                "--expect-pool",
                _,
                "slack",
                "--id",
                _,
                "replies",
                "--after",
                _
            ]
    ) {
        cmd.env_remove("SPOOL_SLACK_TOKEN");
    }
    cmd
}

// Discard excess bytes while draining the pipe to EOF. Closing a full
// pipe early could interrupt a worker after its dispatch was charged.
fn capture(mut pipe: impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let mut buf = [0; 16 * 1024];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(Some(bytes)),
            Ok(n) if n > limit - bytes.len() => {
                drop(bytes);
                io::copy(&mut pipe, &mut io::sink())?;
                return Ok(None);
            }
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

impl Engine {
    pub fn bundled() -> Result<Self> {
        let exe = env::current_exe()?;
        let path = exe
            .parent()
            .context("Missing Spool install folder")?
            .join(format!("spool{}", env::consts::EXE_SUFFIX));
        ensure!(
            fs::symlink_metadata(&path)?.is_file(),
            "Install the bundled Spool engine"
        );
        Ok(Self(path))
    }

    pub fn json(&self, pool: Option<&Path>, args: &[&str], input: Option<Value>) -> Result<Value> {
        let bytes = self.bytes(pool, args, input)?;
        serde_json::from_slice(&bytes).context("Spool did not return a JSON receipt")
    }

    pub fn bytes(
        &self,
        pool: Option<&Path>,
        args: &[&str],
        input: Option<Value>,
    ) -> Result<Vec<u8>> {
        let mut cmd = command(&self.0, args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        // A Finder launch lacks user-installed CLIs. Add known bin locations
        // without loading shell profiles or looking for tools in a repository.
        #[cfg(unix)]
        {
            let mut paths = vec![];
            if let Some(home) = env::var_os("HOME") {
                paths.push(PathBuf::from(&home).join(".local/bin"));
                paths.push(PathBuf::from(home).join(".lmstudio/bin"));
            }
            paths.extend([
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
            ]);
            for path in
                env::split_paths(&env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into()))
            {
                if path.is_absolute() && !paths.contains(&path) {
                    paths.push(path);
                }
            }
            cmd.env("PATH", env::join_paths(paths)?);
        }
        if let Some(p) = pool {
            cmd.arg("--pool").arg(p);
        }
        let data = input.as_ref().map(serde_json::to_vec).transpose()?;
        ensure!(
            data.as_ref().is_none_or(|s| s.len() <= 65_536),
            "Shorten the message or clear the conversation context"
        );
        let mut child = cmd
            .args(args)
            .stdin(if data.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Could not start the bundled engine")?;
        // Read and write simultaneously. Always reap the child, even if the
        // engine rejects input early. Never infer failed dispatch from a pipe.
        let stdin = child
            .stdin
            .take()
            .zip(data)
            .map(|(mut pipe, data)| std::thread::spawn(move || pipe.write_all(&data)));
        let stderr = child.stderr.take().expect("piped stderr");
        let diagnostics = std::thread::spawn(move || capture(stderr, 64 * 1024));
        let output = capture(child.stdout.take().expect("piped stdout"), 32 * 1024 * 1024);
        // Defer all pipe errors until after reaping and joining both threads.
        let status = child.wait();
        if let Some(handle) = stdin {
            let _ = handle.join();
        }
        let diagnostics = diagnostics.join().ok().and_then(Result::ok).flatten();
        let status = status?;
        let stdout = output?.context("Result too large to display. Use the CLI to inspect it.")?;
        let has_receipt = status.code() == Some(1) && !stdout.is_empty();
        if !status.success() && !has_receipt {
            let error = diagnostics
                .as_deref()
                .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
                .and_then(|v| v["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| {
                    "The engine stopped without a receipt. Check the queue before retrying.".into()
                });
            bail!("{}", error.chars().take(700).collect::<String>());
        }
        Ok(stdout)
    }

    pub fn trace(&self, pool: &Path, run: &str) -> Result<Value> {
        let output = self.bytes(Some(pool), &["trace", run], None)?;
        let mut events = vec![];
        for line in output.split(|b| *b == b'\n').filter(|b| !b.is_empty()) {
            let event: Value = serde_json::from_slice(line)?;
            ensure!(event["run"] == run, "Trace belongs to a different run");
            events.push(event);
        }
        Ok(json!(events))
    }
}

pub fn read_limited(path: &Path) -> Result<Vec<u8>> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Expected a regular file"
    );
    let mut data = vec![];
    fs::File::open(path)?
        .take(2_097_153)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 2_097_152, "Choose a file smaller than 2 MiB");
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_grant_is_removed_from_other_engine_commands() {
        // Inspect command construction only, without accessing the process
        // environment or starting the placeholder binary.
        let removed = |args: &[&str]| {
            command(Path::new("fixture"), args)
                .get_envs()
                .any(|(k, v)| k == "SPOOL_SLACK_TOKEN" && v.is_none())
        };
        assert!(removed(&["bus", "status"]));
        assert!(removed(&["queue", "work", "--live"]));
        let mut args = vec![
            "bus",
            "--expect-pool",
            "pool",
            "slack",
            "--id",
            "one",
            "replies",
        ];
        assert!(!removed(&args));
        args.extend(["--after", "1800000000.000001"]);
        assert!(!removed(&args));
        args[6] = "post";
        assert!(removed(&args));
        args[6] = "replies";
        args.push("--extra");
        assert!(removed(&args));
    }

    #[test]
    fn oversized_pipes_are_fully_drained_and_never_parsed_as_receipts() -> Result<()> {
        let mut source = io::repeat(1).take(1024 * 1024);
        assert!(capture(&mut source, 30_000)?.is_none());
        assert_eq!(source.limit(), 0);
        assert_eq!(capture(&b"okay"[..], 4)?, Some(b"okay".to_vec()));
        assert_eq!(capture(&b""[..], 0)?, Some(vec![]));
        Ok(())
    }
}

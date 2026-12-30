//! Only the packaged engine runs. Keep OS commands, paths and prompt bytes out
//! of the webview's control. Worker isolation and dispatch live in the CLI.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Mutex, MutexGuard, PoisonError},
};

#[derive(Clone)]
pub struct Engine(pub PathBuf);

pub(crate) fn hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn digest(s: &str) -> bool {
    hex(s, 64)
}

pub(crate) mod slack {
    use super::digest;

    pub fn local(s: &str) -> bool {
        s.len() <= 64
            && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }

    pub fn service(s: &str, prefixes: &[u8]) -> bool {
        (8..=24).contains(&s.len())
            && prefixes.contains(&s.as_bytes()[0])
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    }

    pub fn timestamp(s: &str) -> bool {
        s.split_once('.').is_some_and(|(seconds, micros)| {
            (10..=12).contains(&seconds.len())
                && !seconds.starts_with('0')
                && micros.len() == 6
                && seconds
                    .bytes()
                    .chain(micros.bytes())
                    .all(|b| b.is_ascii_digit())
        })
    }

    pub(super) fn authorized(args: &[&str]) -> bool {
        let [
            "bus",
            "--expect-pool",
            pool,
            "slack",
            "--id",
            id,
            action @ ..,
        ] = args
        else {
            return false;
        };
        if !digest(pool) || !local(id) {
            return false;
        }
        match action {
            ["check", "--labels"] | ["check", "--pending", "--labels"] | ["replies"] => true,
            ["replies", "--after", ts] => timestamp(ts),
            ["post", "--sender", sender, "--expect", expect] => {
                service(sender, b"UW") && digest(expect)
            }
            [
                "reconcile",
                "--sender",
                sender,
                "--expect",
                expect,
                "--timestamp",
                ts,
            ] => service(sender, b"UW") && digest(expect) && timestamp(ts),
            _ => false,
        }
    }
}

fn command(executable: &Path, args: &[&str], pinned: bool) -> Command {
    let mut cmd = Command::new(executable);
    // Offline status, private preview and every unrelated operation must
    // stay outside the dedicated grant, even for a trusted workspace.
    if !pinned || !slack::authorized(args) {
        cmd.env_remove("SPOOL_SLACK_TOKEN");
    }
    cmd
}

/// A Mac makes a pipe and hides it from other programs in two steps. A program
/// that starts in between holds that pipe too, and whoever reads it then waits
/// for both: the window for the end of a shift. So starting takes turns.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}
fn start(cmd: &mut Command, input: Stdio) -> Result<Child> {
    let _turn = turn();
    cmd.stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start the bundled engine")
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

    /// A long-running engine that ends when its input closes.
    pub fn attach(&self, pool: &Path, args: &[String]) -> Result<Child> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        start(&mut self.prepare(Some(pool), &args, false)?, Stdio::piped())
    }

    /// Start what goes on after this app has ended.
    #[allow(dead_code)] // The desktop_test harness never opens again.
    pub fn outlive(&self, pool: Option<&Path>, args: &[&str]) -> Result<()> {
        let mut cmd = self.prepare(pool, args, false)?;
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }

    fn prepare(&self, pool: Option<&Path>, args: &[&str], bare: bool) -> Result<Command> {
        let mut cmd = command(&self.0, args, pool.is_some_and(Path::is_absolute) && bare);
        // The app decides when to look for updates, and for which factory.
        cmd.env("SPOOL_FROM_APP", "1");
        // A test may not find the keys of the person who runs it. A factory in
        // the folder of another one belongs to the same made-up person, whom an
        // agent that runs the test stands for.
        #[cfg(test)]
        if let Some(dir) = pool.and_then(Path::parent) {
            let above = dir.parent().filter(|up| up.join("pool.json").is_file());
            cmd.env("XDG_CONFIG_HOME", above.unwrap_or(dir).join("config"));
            cmd.env_remove("SPOOL_WORKER");
        }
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
        cmd.args(args);
        Ok(cmd)
    }

    pub fn bytes(
        &self,
        pool: Option<&Path>,
        args: &[&str],
        input: Option<Value>,
    ) -> Result<Vec<u8>> {
        let mut cmd = self.prepare(pool, args, input.is_none())?;
        let data = input.as_ref().map(serde_json::to_vec).transpose()?;
        ensure!(
            data.as_ref().is_none_or(|s| s.len() <= 65_536),
            "Shorten the message or clear the conversation context"
        );
        let stdin = data.as_ref().map_or_else(Stdio::null, |_| Stdio::piped());
        let mut child = start(&mut cmd, stdin)?;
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
        let error = diagnostics
            .as_deref()
            .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
            .and_then(|v| v["error"].as_str().map(str::to_string));
        // Work that is held ends with 1, and a report that says "error" with 2. So does
        // an error, and what came before that one is only a part.
        let has_receipt = !stdout.is_empty()
            && (status.code() == Some(1) || status.code() == Some(2) && error.is_none());
        if !status.success() && !has_receipt {
            let error = error.unwrap_or_else(|| {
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
        let removed = |args: &[&str], pinned| {
            command(Path::new("fixture"), args, pinned)
                .get_envs()
                .any(|(k, v)| k == "SPOOL_SLACK_TOKEN" && v.is_none())
        };
        let hash = "a".repeat(64);
        for args in [
            vec!["bus", "status"],
            vec!["queue", "work", "--live"],
            vec!["bus", "--expect-pool", &hash, "preview", "--id", "one"],
            vec!["bus", "--expect-pool", &hash, "pending", "--id", "one"],
        ] {
            assert!(removed(&args, true));
        }
        let base = ["bus", "--expect-pool", &hash, "slack", "--id", "one"];
        for op in [
            vec!["replies"],
            vec!["check", "--labels"],
            vec!["check", "--pending", "--labels"],
            vec!["replies", "--after", "1800000000.000001"],
            vec!["post", "--sender", "U12345678", "--expect", &hash],
            vec![
                "reconcile",
                "--sender",
                "W12345678",
                "--expect",
                &hash,
                "--timestamp",
                "1800000000.000001",
            ],
        ] {
            let args = [base.as_slice(), op.as_slice()].concat();
            assert!(!removed(&args, true));
            assert!(removed(&args, false));
            let mut extra = args.clone();
            extra.push("--extra");
            assert!(removed(&extra, true));
            for i in 0..args.len() {
                let mut invalid = args.clone();
                invalid[i] = "--bad";
                assert!(removed(&invalid, true));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_quick_question_and_the_phone_server_never_start_at_the_same_moment() {
        let (done, all) = std::sync::mpsc::channel();
        let (quick, server) = (Engine("/bin/echo".into()), done.clone());
        let slow = quick.clone();
        let turn = turn();
        std::thread::spawn(move || done.send(quick.bytes(None, &["{}"], None).is_ok()));
        std::thread::spawn(move || server.send(slow.attach(Path::new("/pool.json"), &[]).is_ok()));
        let early = all.recv_timeout(std::time::Duration::from_millis(100));
        assert!(early.is_err());
        drop(turn);
        assert_eq!(all.iter().collect::<Vec<_>>(), [true, true]);
    }

    #[cfg(unix)]
    #[test]
    fn a_report_that_failed_is_read_and_a_part_of_one_is_not() -> Result<()> {
        let sh = |script: &str| Engine("/bin/sh".into()).bytes(None, &["-c", script], None);
        let report = b"{\"status\":\"error\"}\n";
        for code in [1, 2] {
            let failed = format!("echo '{{\"status\":\"error\"}}'; exit {code}");
            assert_eq!(sh(&failed)?, report);
        }
        let broken = r#"echo '{"event":1}'; echo '{"error":"The disk is full"}' >&2; exit 2"#;
        assert_eq!(sh(broken).unwrap_err().to_string(), "The disk is full");
        for lost in ["exit 2", "echo '{}'; exit 101"] {
            assert!(
                sh(lost)
                    .unwrap_err()
                    .to_string()
                    .contains("without a receipt")
            );
        }
        Ok(())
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

//! Phone access for the open factory. The bundled engine serves the page and
//! owns every check. This starts and stops it with the access reviewed here,
//! and remembers that choice for exactly this pool.
use super::{Bridge, path_str};
use crate::{
    engine::read_limited,
    requests::PhonePolicy,
    session::{Workspace, identifier, keep, names},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::Path,
    process::Child,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const START: Duration = Duration::from_secs(10);

/// Saved apart from the workspace file, so turning phone access on or off
/// never waits for a shift to finish.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    token: String,
    policy: PhonePolicy,
}

struct Running {
    /// The version of the pool that was allowed when it started.
    token: String,
    args: Vec<String>,
    child: Child,
}

impl Drop for Running {
    fn drop(&mut self) {
        // The server ends when its input closes. Never leave one behind.
        drop(self.child.stdin.take());
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub(super) struct Phone {
    server: Option<Running>,
    error: Option<String>,
}
pub(super) type Gate = Mutex<Phone>;

fn arguments(ws: &Workspace, policy: &PhonePolicy, allowed: &Path) -> Result<Vec<String>> {
    let mut args: Vec<&str> = vec!["remote", "serve", "--attached"];
    // Whatever it acts on has to be what this person allowed last.
    args.extend(["--allowed-pool", path_str(allowed)?]);
    let leaders;
    if policy.start || !policy.leaders.is_empty() {
        args.push("--live");
        ws.flags(&mut args);
    }
    if policy.start {
        args.push("--start");
    }
    if !policy.leaders.is_empty() {
        leaders = names(&policy.leaders, 16)?;
        args.extend(["--leader", &leaders]);
    }
    Ok(args.into_iter().map(str::to_owned).collect())
}

fn listen(child: &mut Child) -> Result<()> {
    let stdout = child.stdout.take().context("missing server output")?;
    let (send, first) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout.take(4096)).read_line(&mut line);
        let _ = send.send(line);
    });
    let line = first.recv_timeout(START).unwrap_or_default();
    let hello: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
    if hello["event"] == "listening" {
        return Ok(());
    }
    let _ = child.kill();
    let _ = child.wait();
    let mut said = String::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(16 * 1024).read_to_string(&mut said);
    }
    let reason = serde_json::from_str::<Value>(&said)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned));
    anyhow::bail!(reason.unwrap_or_else(|| "Phone access could not start".into()))
}

impl Bridge {
    fn consent(&self) -> Option<Consent> {
        serde_json::from_slice(&read_limited(&self.data.join("phone.json")).ok()?).ok()
    }

    /// What this person let a phone do with this version of the pool or, while that one
    /// waits for their answer, with the one before it. Until then its server lets a phone
    /// watch and pause, and starts nothing from a pool that changed.
    fn phone_choice(&self, ws: &Workspace) -> Option<(Workspace, PhonePolicy)> {
        let of = match ws.access.trusted {
            true => ws.clone(),
            false => self.allowed(&ws.file)?.workspace,
        };
        let saved = self.consent()?;
        (of.token == saved.token).then_some((of, saved.policy))
    }
    fn phone_policy(&self, ws: &Workspace) -> Option<PhonePolicy> {
        self.phone_choice(ws).map(|(_, policy)| policy)
    }

    /// Let a phone do with a new version of the pool what it could with an old one.
    pub(super) fn phone_follow(&self, old: &str, new: &str) {
        if let Some(mut saved) = self.consent().filter(|saved| saved.token == old) {
            saved.token = new.into();
            let _ = keep(&self.data, "phone.json", &saved);
        }
    }

    /// Make the running server match the saved choice.
    pub(super) fn phone_sync(&self, ws: &Workspace) {
        let Ok(mut phone) = self.phone.lock() else {
            return;
        };
        let wanted = self.phone_choice(ws).and_then(|(of, policy)| {
            let args = arguments(&of, &policy, &self.access(&ws.file)).ok()?;
            Some((of.token, args))
        });
        if let (Some(server), Some((token, args))) = (&mut phone.server, &wanted)
            && matches!(server.child.try_wait(), Ok(None))
            && (&server.token, &server.args) == (token, args)
        {
            return;
        }
        phone.server = None;
        phone.error = None;
        let Some((token, args)) = wanted else { return };
        let started = self.engine.attach(&ws.file, &args).and_then(|child| {
            let mut server = Running { token, args, child };
            listen(&mut server.child)?;
            ws.validate(&ws.token)?;
            Ok(server)
        });
        match started {
            Ok(server) => phone.server = Some(server),
            Err(err) => phone.error = Some(err.to_string()),
        }
    }

    /// Its server can end while the app is open, or find its port taken as the app
    /// starts. Nobody opens the page about phones only for that.
    #[allow(dead_code)] // The desktop_test harness has no supervisor.
    pub fn phone_again(&self) {
        // Whoever opens a factory starts its server, so never bring back the last one.
        let Ok(_active) = self.session.try_read() else {
            return;
        };
        let _turn = self.known.turn.lock().unwrap();
        if let Ok(Some(ws)) = self.selected() {
            self.phone_sync(&ws);
        }
    }

    pub(super) fn phone_status(&self, ws: &Workspace) -> Result<Value> {
        self.phone_sync(ws);
        let mut report = self
            .engine
            .json(Some(&ws.file), &["remote", "devices"], None)?;
        let phone = self
            .phone
            .lock()
            .map_err(|_| anyhow::anyhow!("Reopen Spool to manage phones"))?;
        report["policy"] = json!(self.phone_policy(ws));
        report["running"] = json!(phone.server.is_some());
        report["error"] = json!(phone.error);
        Ok(report)
    }

    pub(super) fn phone_access(
        &self,
        ws: &Workspace,
        policy: Option<PhonePolicy>,
    ) -> Result<Value> {
        let path = self.data.join("phone.json");
        match policy {
            Some(policy) => {
                arguments(ws, &policy, &self.access(&ws.file))?;
                let saved = Consent {
                    token: ws.token.clone(),
                    policy,
                };
                keep(&self.data, "phone.json", &saved)?;
            }
            None if path.try_exists()? => fs::remove_file(path)?,
            None => {}
        }
        self.phone_status(ws)
    }

    pub(super) fn phone_pair(&self, ws: &Workspace) -> Result<Value> {
        ensure!(
            self.phone_policy(ws).is_some(),
            "Turn on phone access before pairing"
        );
        path_str(&ws.file)?;
        self.engine.json(Some(&ws.file), &["remote", "pair"], None)
    }

    /// Only ever runs from the button that says what it changes.
    pub(super) fn phone_connect(&self, ws: &Workspace, on: bool) -> Result<Value> {
        ensure!(
            !on || self.phone_policy(ws).is_some(),
            "Turn on phone access before connecting"
        );
        let mut args = vec!["remote", "connect"];
        if !on {
            args.push("--off");
        }
        self.engine.json(Some(&ws.file), &args, None)
    }

    /// The token goes straight to the engine's stdin. It is never an argument,
    /// never kept here and never sent back.
    pub(super) fn chat_add(
        &self,
        ws: &Workspace,
        service: &str,
        secret: String,
        person: Option<String>,
        servers: Option<(String, String)>,
    ) -> Result<Value> {
        let plain = |s: &str| {
            s.len() <= 254
                && !s.starts_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@._%-".contains(&b))
        };
        ensure!(
            person.iter().all(|p| plain(p)) && servers.iter().all(|(a, b)| plain(a) && plain(b)),
            "Check the ID or address"
        );
        let mut args = vec!["remote", "chat", "add", identifier(service)?];
        if let Some(person) = &person {
            args.extend(["--person", person]);
        }
        if let Some((imap, smtp)) = &servers {
            args.extend(["--imap", imap, "--smtp", smtp]);
        }
        self.engine.json(Some(&ws.file), &args, Some(json!(secret)))
    }

    pub(super) fn phone_revoke(&self, ws: &Workspace, id: &str) -> Result<Value> {
        self.engine
            .json(Some(&ws.file), &["remote", "revoke", identifier(id)?], None)?;
        self.phone_status(ws)
    }
}

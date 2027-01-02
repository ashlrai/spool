//! The webview never supplies a file path or arbitrary command. Native choices
//! become pool-scoped handles. The engine owns all locks and job state.
use crate::{
    dialog,
    engine::{Engine, digest, read_limited},
    notify,
    requests::{Artifact, Control, Factory, Request},
    session::{Access, CHANGED, Draft, Workspace, alias, identifier, names},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock, RwLock, TryLockResult,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "bridge/client.rs"]
mod client;
#[path = "bridge/contribution.rs"]
mod contribution;
#[path = "bridge/device.rs"]
mod device;
#[path = "bridge/factories.rs"]
mod factories;
#[path = "bridge/glance.rs"]
pub mod glance;
#[path = "bridge/grok.rs"]
mod grok;
use grok::Meter;
#[path = "bridge/inbox.rs"]
mod inbox;
#[path = "bridge/keys.rs"]
mod keys;
#[path = "bridge/mission.rs"]
mod mission;
#[path = "bridge/peer.rs"]
mod peer;
#[path = "bridge/phone.rs"]
mod phone;
#[path = "bridge/proposal.rs"]
mod proposal;
#[path = "bridge/reach.rs"]
mod reach;
#[path = "bridge/relay.rs"]
mod relay;
#[path = "bridge/restart.rs"]
mod restart;
#[path = "bridge/slack.rs"]
mod slack;
#[path = "bridge/usage_access.rs"]
mod usage_access;

/// What one operation leaves for the next, such as the review that a yes belongs to. Only
/// one is at work at a time.
#[derive(Default)]
struct Gate<T> {
    held: Mutex<T>,
    old: AtomicBool,
}
impl<T: Default> Gate<T> {
    fn try_lock(&self) -> TryLockResult<MutexGuard<'_, T>> {
        let mut held = self.held.try_lock()?;
        if self.old.swap(false, Ordering::Relaxed) {
            *held = T::default();
        }
        Ok(held)
    }
    /// It belongs to another version or access than the present one. So does what an
    /// operation still leaves that is at work now, and nobody has to wait for its end.
    fn clear(&self) {
        self.old.store(true, Ordering::Relaxed);
    }
}

struct Current {
    pool: Option<Workspace>,
    /// What the window called it before its file changed.
    before: Vec<String>,
    /// The disk had no room for what `record` says of it.
    unwritten: bool,
    /// The engine could not read its file, see `hold`.
    held: bool,
    draft: Option<Draft>,
    checked_case: Option<Value>,
}

/// A map ID is one kind and one name, such as `job:ID` or `account:ID`.
fn map_id(id: &str) -> Result<&str> {
    let Some((kind, own)) = id.split_once(':') else {
        bail!("Invalid map ID");
    };
    ensure!(
        matches!(
            kind,
            "job"
                | "account"
                | "agent"
                | "computer"
                | "change"
                | "limit"
                | "model"
                | "tool"
                | "maker"
                | "decision"
                | "fault"
        ),
        "Invalid map ID"
    );
    identifier(own)?;
    Ok(id)
}
pub struct Bridge {
    pub engine: Engine,
    data: PathBuf,
    default_pool: PathBuf,
    session: RwLock<()>,
    current: Mutex<Current>,
    /// Held while a shift of this app runs.
    pub worker: Mutex<()>,
    leader: Mutex<()>,
    refresh: Mutex<()>,
    team_wait: Mutex<()>,
    browser_reader: Mutex<()>,
    usage_access: Mutex<()>,
    maintenance: Mutex<()>,
    /// The factory that a pass of maintenance began in. Another one can be open.
    maintained: Mutex<Option<PathBuf>>,
    compute: Mutex<()>,
    answers: inbox::Answers,
    /// How long the page waits for an answer that somebody gave.
    patience: Duration,
    peer: peer::Gate,
    proposal: proposal::Gate,
    slack: slack::Gate,
    phone: phone::Gate,
    known: factories::Known,
    asked: reach::Asked,
    look: Mutex<glance::Look>,
    /// The thread that draws the item in the menu bar.
    pub item: OnceLock<thread::Thread>,
    /// The app ends only to come back.
    pub leaving: AtomicBool,
    #[cfg(test)]
    case_save_dir: Option<PathBuf>,
}

fn path_str(path: &Path) -> Result<&str> {
    path.to_str().context("Expected a UTF-8 path")
}
/// Automatic parallelism leaves the flag absent: the engine reads pool capacity.
fn queue_work_args<'a>(jobs: Option<&'a str>, duration: &'a str, allowed: &'a str) -> Vec<&'a str> {
    let mut args = vec!["queue", "work"];
    if let Some(count) = jobs {
        args.extend(["--jobs", count]);
    }
    args.extend([
        "--for-seconds",
        duration,
        "--live",
        "--learn",
        "--allowed-pool",
        allowed,
    ]);
    args
}
/// A look for a new Spool that failed says why. The engine writes down most of the
/// reasons, but not that another look is at work.
fn tell_why(report: &mut Value, done: &Value) {
    let told = |why: &str| {
        let answer = report["spool"]["answer"].as_str();
        answer.is_some_and(|answer| answer.contains(why))
    };
    if done["status"] == "error"
        && let Some(why) = done["reason"].as_str()
        && !told(why)
    {
        report["spool"]["answer"] = json!(format!("{why}."));
    }
}
fn stamp() -> Result<u128> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos())
}

impl Bridge {
    pub fn new(engine: Engine, data: PathBuf, default_pool: PathBuf) -> Self {
        Self {
            engine,
            data,
            default_pool,
            session: RwLock::new(()),
            current: Mutex::new(Current {
                pool: None,
                before: vec![],
                unwritten: false,
                held: false,
                draft: None,
                checked_case: None,
            }),
            worker: Mutex::new(()),
            leader: Mutex::new(()),
            refresh: Mutex::new(()),
            team_wait: Mutex::new(()),
            browser_reader: Mutex::new(()),
            usage_access: Mutex::new(()),
            maintenance: Mutex::new(()),
            maintained: Mutex::default(),
            compute: Mutex::new(()),
            answers: inbox::Answers::default(),
            patience: Duration::from_secs(20),
            peer: peer::Gate::default(),
            proposal: proposal::Gate::default(),
            slack: slack::Gate::default(),
            phone: Mutex::default(),
            known: factories::Known::default(),
            asked: Mutex::default(),
            look: Mutex::default(),
            item: OnceLock::new(),
            leaving: AtomicBool::new(false),
            #[cfg(test)]
            case_save_dir: None,
        }
    }
    fn current(&self) -> Result<MutexGuard<'_, Current>> {
        self.current
            .lock()
            .map_err(|_| anyhow::anyhow!("Reopen Spool to restore the session"))
    }

    fn select(&self, ws: Workspace) -> Result<Value> {
        self.select_checked(ws, None, true)
    }

    /// Open it as it is. Nobody said anything new about its access, so a full disk is no
    /// reason to keep it closed.
    fn show(&self, ws: Workspace) -> Result<Value> {
        self.select_checked(ws, None, false)
    }

    fn select_checked(
        &self,
        ws: Workspace,
        expected_pool: Option<&str>,
        said: bool,
    ) -> Result<Value> {
        let status = self.engine.json(Some(&ws.file), &["status"], None)?;
        ensure!(
            expected_pool.is_none_or(|pin| digest(pin) && status["pool_sha256"] == pin),
            "Review the selected pool again"
        );
        ws.validate(&ws.token)?;
        if ws.access.trusted
            && ws
                .file
                .parent()
                .is_some_and(|dir| dir.join(".spool/team").is_dir())
        {
            // Recovery reads settled engine receipts only. A provider may
            // be offline when a desktop session is restored.
            if self
                .engine
                .json(Some(&ws.file), &["team", "recover"], None)
                .is_err()
            {
                eprintln!("Team recovery unavailable. Review the local inbox.");
            }
        }
        let mut state = self.current()?;
        // The file still names an older version if there was no room for this one.
        let open = state.pool.as_ref().filter(|open| open.token == ws.token);
        let taken = !ws.access.trusted && open.is_some_and(|open| open.access.trusted);
        let written = self.record(&ws, taken);
        state.unwritten = written.is_err();
        if said {
            written?;
        }
        state.held = false;
        state.draft = None;
        state.checked_case = None;
        let before = state.pool.replace(ws.clone());
        match &before {
            Some(before) if before.file == ws.file => state.before.push(before.token.clone()),
            _ => state.before.clear(),
        }
        self.peer.clear();
        self.proposal.clear();
        self.slack.clear();
        drop(state);
        if before.is_some_and(|before| before.file != ws.file) {
            // The button of a notification answers the open factory, so none of
            // the one before stays on the screen.
            let mut look = self.look.lock().unwrap();
            (look.waits, look.shown) = (None, Some(vec![]));
            notify::clear();
        }
        self.look_again();
        // Phone access follows the factory and access it was allowed for.
        self.phone_sync(&ws);
        Ok(self.view(&ws))
    }

    pub fn selected(&self) -> Result<Option<Workspace>> {
        let selected = self.current()?.pool.clone();
        if let Some(ws) = &selected {
            ws.validate(&ws.token)?;
        }
        Ok(selected)
    }

    fn workspace(&self, token: &str) -> Result<Workspace> {
        let ws = self.current()?.pool.clone().context("Open a pool first")?;
        ws.validate(token)?;
        let mut state = self.current()?;
        // There can be room again.
        if state.unwritten && state.pool.as_ref().is_some_and(|open| open.token == token) {
            state.unwritten = self.record(&ws, false).is_err();
        }
        drop(state);
        Ok(ws)
    }

    /// The open factory for whoever stops what runs in it, whatever its file says now.
    fn stopping(&self, token: &str) -> Result<Workspace> {
        let state = self.current()?;
        let ws = state.pool.clone().context("Open a pool first")?;
        ensure!(
            ws.token == token || state.before.iter().any(|before| before == token),
            CHANGED
        );
        Ok(ws)
    }

    #[allow(dead_code)] // The desktop_test harness does not start monitors.
    pub fn check_sign_ins(&self, token: &str) -> Result<Value> {
        let ws = self.workspace(token)?;
        ws.trusted()?;
        if !ws.access.auto_refresh {
            return Ok(Value::Null);
        }
        let mut args = vec!["access", "--if-idle"];
        if ws.access.all_in {
            args.push("--fleet");
        }
        self.engine.json(Some(&ws.file), &args, None)
    }

    fn draft(&self, ws: &Workspace, path: PathBuf, id: &str) -> Result<Value> {
        ws.trusted()?;
        let path = path.canonicalize()?;
        let raw = read_limited(&path)?;
        let identity = self.engine.json(
            Some(&ws.file),
            &["queue", "inspect", path_str(&path)?],
            None,
        )?;
        let draft = Draft::from(path, &raw, identity, id)?;
        self.store_draft(ws, draft)
    }

    fn store_draft(&self, ws: &Workspace, draft: Draft) -> Result<Value> {
        let view = draft.preview.clone();
        let mut state = self.current()?;
        ensure!(
            state.pool.as_ref().is_some_and(|p| p.token == ws.token),
            "The pool changed"
        );
        state.draft = Some(draft);
        Ok(view)
    }

    fn submit(&self, ws: &Workspace, draft: &str, id: &str, priority: u8) -> Result<Value> {
        ws.trusted()?;
        identifier(id)?;
        ensure!(
            id.len() <= 94 && id == id.to_lowercase(),
            "Use a lowercase job ID up to 94 characters"
        );
        let mut state = self.current()?;
        ensure!(state.draft.is_some(), "Choose the mission again");
        let valid = state.pool.as_ref().is_some_and(|p| p.token == ws.token);
        let d = state.draft.take_if(|d| valid && d.token == draft);
        let d = d.context("Preview expired. Reopen the mission.")?;
        // Everything else the window asks for needs this lock too.
        drop(state);
        let out = self.publish(ws, &d, id, priority);
        if out.is_err() {
            self.current()?.draft.get_or_insert(d);
        }
        out
    }

    fn publish(&self, ws: &Workspace, d: &Draft, id: &str, priority: u8) -> Result<Value> {
        let hash = |key: &str| {
            d.identity[key]
                .as_str()
                .context("Missing mission fingerprint")
        };
        if let Some(handoff) = &d.handoff {
            ensure!(
                id == handoff.job && priority == 0,
                "The reviewed queue job changed"
            );
            return mission::submit(&self.engine, ws, hash("pool_sha256")?, &d.path, handoff);
        }
        self.engine.json(
            Some(&ws.file),
            &[
                "queue",
                "add",
                path_str(&d.path)?,
                "--id",
                id,
                "--priority",
                &priority.to_string(),
                "--expect-input",
                hash("input_sha256")?,
                "--expect-definition",
                hash("definition_sha256")?,
                "--expect-pool",
                hash("pool_sha256")?,
            ],
            None,
        )
    }

    fn create_factory(
        &self,
        factory: Factory,
        parent: &Path,
        workspace: Option<&Path>,
    ) -> Result<Value> {
        let all_in = factory.all_in;
        let result = factory.create(&self.engine, parent, workspace)?;
        // Use the engine's applied configuration, since tracking a provider
        // alone does not enable a writer, and a local model can enable one.
        let enabled: Vec<String> =
            serde_json::from_value(result["enabled"].clone()).context("Missing enabled workers")?;
        let tracked = result["track"]
            .as_array()
            .context("Missing usage profiles")?;
        let mut ws = Workspace::open(Path::new(
            result["pool"].as_str().context("Missing pool path")?,
        ))?;
        ws.configure(Access {
            trusted: true,
            all_in,
            ..Access::default()
        })?;
        Ok(json!({
            "workspace": self.select(ws)?, "steps": result["steps"],
            "enabled": enabled, "tracking": !tracked.is_empty()
        }))
    }

    fn practice(&self, challenge: &str) -> Result<Value> {
        identifier(challenge)?;
        let root = self
            .data
            .join("practice")
            .join(format!("{challenge}-{}", stamp()?));
        let prepared = self.engine.json(
            None,
            &[
                "community",
                "prepare",
                challenge,
                path_str(&root)?,
                "--practice",
            ],
            None,
        )?;
        let mut ws = Workspace::open(&root.join("pool.json"))?;
        ws.access.trusted = true;
        let job = prepared["job"].as_str().context("Missing practice job")?;
        self.engine.json(
            Some(&ws.file),
            &[
                "queue",
                "add",
                path_str(&root.join("mission.json"))?,
                "--id",
                job,
            ],
            None,
        )?;
        let result = self.engine.json(
            Some(&ws.file),
            &["queue", "work", "--jobs", "1", "--live", "--learn"],
            None,
        )?;
        ensure!(
            result["counts"]["verified"] == 1,
            "Practice worker did not verify the case"
        );
        self.engine
            .json(Some(&ws.file), &["community", "export", job], None)?;
        self.select(ws)
    }

    pub fn handle(&self, token: &str, request: Request) -> Result<Value> {
        // A window that reloads during work asks for the factory it already
        // had, or for the new version of its file. Neither that nor access for
        // the new version changes what already runs, so they need not wait.
        if matches!(request, Request::Bootstrap {} | Request::Allow {})
            && let Ok(_active) = self.session.try_read()
            && self.current()?.pool.is_some()
        {
            let _turn = self.known.turn.lock().unwrap();
            return self.dispatch(token, request);
        }
        // Pin the selected factory and its permissions *before* reading
        // either. Work, controls and replies may run together. Changing
        // factories also covers setup so a busy session creates no files.
        match request {
            Request::Bootstrap {}
            | Request::Choose {}
            | Request::OpenFactory { .. }
            | Request::Create { .. }
            | Request::Practice { .. }
            | Request::Maintenance { .. }
            | Request::GrokMonitor { .. }
            | Request::GrantMonitor { .. }
            | Request::PrepareConsole { .. }
            | Request::Settings { .. } => {
                // Nobody sees the reads in the background, and one of a computer
                // that is off takes many seconds. A person's change waits for
                // those, and is refused only while work is running.
                let asked = Instant::now();
                let _change = loop {
                    if let Ok(guard) = self.session.try_write() {
                        break guard;
                    }
                    let work = [&self.worker, &self.leader];
                    let work = work.iter().any(|busy| busy.try_lock().is_err());
                    ensure!(
                        asked.elapsed() < Duration::from_millis(if work { 1_500 } else { 40_000 }),
                        "Finish the active operation before changing factories or access"
                    );
                    thread::sleep(Duration::from_millis(20));
                };
                self.dispatch(token, request)
            }
            // Polling a cached snapshot never launches a worker. Keep it
            // available while a native folder choice is open.
            Request::Snapshot { refresh: false, .. }
            // A local event wait must not hold up a factory or access change.
            | Request::TeamWait { .. }
            | Request::Catalog {}
            | Request::Demo { .. }
            | Request::CheckCase {}
            | Request::Factories {}
            | Request::NameFactory { .. }
            | Request::DismissFactory { .. }
            | Request::MenuBar { .. }
            | Request::Companion { .. }
            | Request::PrivacySettings {}
            | Request::OpenPage { .. }
            | Request::TextSize { .. }
            | Request::Restart { .. }
            | Request::Resumed {}
            | Request::UpdateItself { .. }
            | Request::Outside { .. }
            | Request::SaveCheckedCase { .. }
            // A pass can wait a quarter of an hour for the agents. It goes on in the
            // factory and with the access that it began with, whatever changes here.
            | Request::Maintain { .. }
            // Spool can take minutes to load on a slow line.
            | Request::Upkeep { refresh: true } => self.dispatch(token, request),
            _ => {
                let _active = self.session.try_read().map_err(|_| {
                    anyhow::anyhow!("Wait for the factory or access change to finish")
                })?;
                self.dispatch(token, request)
            }
        }
    }

    fn dispatch(&self, token: &str, request: Request) -> Result<Value> {
        // These operations are available before a workspace has been opened.
        let op = match request {
            Request::Bootstrap {} => return self.or_barred(self.restore()),
            Request::PrivacySettings {} => {
                ensure!(dialog::privacy(), "Open System Settings yourself");
                return Ok(Value::Null);
            }
            Request::OpenPage { page } => {
                let url = page.url();
                ensure!(dialog::page(url), "Open {url} yourself");
                return Ok(Value::Null);
            }
            // The window does it, see main.rs. Without one there is nothing to enlarge.
            Request::TextSize { .. } => return Ok(Value::Null),
            Request::MenuBar { on } => return self.switch_menu_bar(on),
            Request::Companion { on } => return self.switch_companion(on),
            Request::Factories {}
            | Request::OpenFactory { .. }
            | Request::NameFactory { .. }
            | Request::DismissFactory { .. } => return self.factory(request),
            // The window adds where it stands, and ends the app.
            Request::Restart { page, .. } => {
                return self.leave(&json!({"page":page})).map(|()| Value::Null);
            }
            Request::Resumed {} => return self.resumed(),
            Request::Outside { on } => {
                let turn = on.map(|on| if on { "--on" } else { "--off" });
                let args: Vec<_> = ["outside"].into_iter().chain(turn).collect();
                return self.engine.json(None, &args, None);
            }
            Request::UpdateItself { on } => {
                let turn = on.map_or("update", |on| if on { "on" } else { "off" });
                let done = self.engine.json(None, &["upkeep", "self", turn], None)?;
                let mut report = self.engine.json(None, &["upkeep", "status"], None)?;
                tell_why(&mut report, &done);
                return Ok(report["spool"].take());
            }
            Request::Catalog {} => {
                return self
                    .engine
                    .json(None, &["community", "list", "--all"], None);
            }
            Request::Demo { challenge } => {
                return self.public_case(&["community", "demo", identifier(&challenge)?]);
            }
            Request::CheckCase {} => {
                let Some(path) = dialog::file("Choose a contribution", "Contribution") else {
                    return Ok(Value::Null);
                };
                return self.public_case(&["community", "check", path_str(&path)?]);
            }
            Request::SaveCheckedCase {
                case_sha256,
                format,
            } => {
                #[cfg(not(test))]
                let choose = contribution::destination;
                #[cfg(test)]
                let choose = |name: &str| self.case_save_dir.as_ref().map(|dir| dir.join(name));
                return self.save_case(&case_sha256, format, choose);
            }
            Request::Choose {} => {
                let Some(path) = dialog::file("Choose a trusted Spool pool", "Pool") else {
                    return Ok(Value::Null);
                };
                return self.or_barred(self.open(&path).and_then(|ws| self.show(ws)));
            }
            Request::Create { factory } => {
                factory.validate_connections()?;
                let Some(parent) = dialog::folder("Choose where to create your factory") else {
                    return Ok(Value::Null);
                };
                // Keep this path native. Cancelling either picker leaves both
                // the factory and the trusted workspace untouched.
                let workspace = if factory.connects("devin") {
                    let Some(path) =
                        dialog::folder("Choose an empty folder already trusted by Devin")
                    else {
                        return Ok(Value::Null);
                    };
                    Some(path)
                } else {
                    None
                };
                return self.create_factory(factory, &parent, workspace.as_deref());
            }
            Request::Practice { challenge } => return self.practice(&challenge),
            other => other,
        };
        let stops = matches!(
            op,
            Request::Control {
                action: Control::Pause | Control::Checkpoint | Control::Drain | Control::HandsStop,
                ..
            }
        );
        let mut ws = match self.workspace(token) {
            Err(_) if stops => self.stopping(token)?,
            open => open?,
        };
        let pool = Some(ws.file.as_path());
        let call = |args: &[&str]| self.engine.json(pool, args, None);
        let checked_call = |args: &[&str]| {
            // Validate again after a native dialog or a slow service call.
            ws.validate(token)?;
            call(args)
        };
        match op {
            proposal @ (Request::ProposalList { .. }
            | Request::ChooseProposal { .. }
            | Request::ShareProposal { .. }
            | Request::ProposalPacket { .. }
            | Request::SaveProposalPacket { .. }
            | Request::ImportProposal { .. }
            | Request::ReviewProposal { .. }
            | Request::VerifyProposal { .. }
            | Request::ProposalPatch { .. }
            | Request::SaveProposalPatch { .. }
            | Request::CloseProposal { .. }) => {
                ws.trusted()?;
                let saving = matches!(
                    proposal,
                    Request::SaveProposalPatch { .. } | Request::SaveProposalPacket { .. }
                );
                self.proposal.handle(proposal, checked_call, |title| {
                    if saving {
                        return dialog::save("Save proposal to a new file", title);
                    }
                    dialog::file(title, "JSON")
                })
            }
            Request::PeerSetup {
                pool_sha256,
                host,
                expect,
            } => {
                ws.trusted()?;
                ensure!(ws.access.all_in, "Peer setup needs all-in access");
                peer::setup(&self.peer, &pool_sha256, &host, expect.as_deref(), |args| {
                    let row = checked_call(args)?;
                    // An external edit during SSH also invalidates the
                    // check. Do not prompt against the previous pool.
                    ws.validate(token)?;
                    Ok(row)
                })
            }
            Request::Bus {} => {
                ws.trusted()?;
                call(&["bus", "status"])
            }
            Request::BusDevice {
                pool_sha256,
                head,
                link,
            } => {
                ws.trusted()?;
                device::record(&pool_sha256, head, link, call)
            }
            Request::SlackReplies { pool_sha256, id } => {
                ws.trusted()?;
                slack::replies(&self.slack, &pool_sha256, &id, checked_call)
            }
            Request::SlackReview { pool_sha256, id } => {
                ws.trusted()?;
                slack::review(&self.slack, &pool_sha256, &id, checked_call)
            }
            Request::SlackConfirm {
                pool_sha256,
                id,
                expect,
                sender,
                timestamp,
            } => {
                ws.trusted()?;
                slack::confirm(
                    &self.slack,
                    &pool_sha256,
                    &id,
                    slack::Approval {
                        expect: &expect,
                        sender: &sender,
                        timestamp: timestamp.as_deref(),
                    },
                    checked_call,
                )
            }
            Request::BusRelay {
                pool_sha256,
                source,
                agent,
                expect,
            } => {
                ws.trusted()?;
                relay::local_copy(&pool_sha256, &source, &agent, expect.as_deref(), call)
            }
            Request::Team {} => {
                ws.trusted()?;
                call(&["team", "status"])
            }
            Request::TeamWait { pool_sha256, after } => {
                ws.trusted()?;
                ensure!(digest(&pool_sha256), "Invalid team pool");
                let _reading = self
                    .team_wait
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("Already waiting for team activity"))?;
                let page = call(&[
                    "bus",
                    "--expect-pool",
                    &pool_sha256,
                    "events",
                    "--after",
                    &after.to_string(),
                    "--limit",
                    "1",
                    "--wait",
                    "30",
                ])?;
                // A wake carries no event data. Read the current mailbox separately
                // through the ordinary trusted request, even after a cursor gap.
                self.workspace(token)?.trusted()?;
                ensure!(page["pool_sha256"] == pool_sha256, CHANGED);
                let head = page["head"].as_u64().context("Missing event cursor")?;
                Ok(json!(head))
            }
            Request::AddClient {
                pool_sha256,
                revision,
                agent,
                provider,
            } => {
                ws.trusted()?;
                client::add(&pool_sha256, revision, &agent, &provider, call)
            }
            Request::ClientConfig {
                pool_sha256,
                agent,
                contribute,
            } => {
                ws.trusted()?;
                client::config(
                    &self.engine.0,
                    &ws.file,
                    &pool_sha256,
                    &agent,
                    contribute,
                    call,
                )
            }
            Request::TeamInit { share_all } => {
                ws.trusted()?;
                if share_all {
                    call(&["team", "init", "--share-all"])
                } else {
                    call(&["team", "init"])
                }
            }
            Request::TeamSharing {
                share_all,
                revision,
            } => {
                ws.trusted()?;
                call(&[
                    "team",
                    "sharing",
                    if share_all { "all" } else { "local" },
                    "--revision",
                    &revision.to_string(),
                ])
            }
            Request::TeamSync {} => {
                ws.trusted()?;
                call(&["team", "sync", "--grok-bot"])
            }
            Request::TeamRemember {
                id,
                text,
                expect,
                share_all,
            } => {
                ws.trusted()?;
                let mut args = vec![
                    "team",
                    "remember",
                    "--agent",
                    "operator",
                    "--id",
                    identifier(&id)?,
                    "--audience",
                    if share_all { "all" } else { "local" },
                ];
                if let Some(expect) = &expect {
                    ensure!(digest(expect), "Invalid memory revision");
                    args.extend(["--expect", expect]);
                }
                self.engine.json(pool, &args, Some(json!({"text":text})))
            }
            Request::TeamForget { id, expect } => {
                ws.trusted()?;
                ensure!(digest(&expect), "Invalid memory revision");
                call(&[
                    "team",
                    "forget",
                    "--id",
                    identifier(&id)?,
                    "--expect",
                    &expect,
                ])
            }
            Request::Note { id, text } => {
                ws.trusted()?;
                // Private text goes through stdin, never the process list.
                self.engine.json(
                    pool,
                    &["queue", "note", identifier(&id)?],
                    Some(json!({"text":text})),
                )
            }
            Request::Notes { id } => {
                ws.trusted()?;
                call(&["queue", "notes", identifier(&id)?])
            }
            Request::Talk { name } => {
                ws.trusted()?;
                call(&["teammates", "--talk", identifier(&name)?])
            }
            Request::TalkWrite { name, text } => {
                ws.trusted()?;
                // The engine writes it down before it goes out, and never sends the same twice.
                self.engine.json(
                    pool,
                    &["teammates", "--write", identifier(&name)?],
                    Some(json!({"text":text})),
                )
            }
            Request::Answer { ids, answer, text } => self.answer(ws, ids, answer, text),
            Request::PrepareConsole { model } => {
                ws.trusted()?;
                ensure!(cfg!(unix), "Claude Console sign-in needs macOS or Linux");
                checked_call(&[
                    "pool",
                    "--connect",
                    "claude-console",
                    &format!("--anthropic-model={model}"),
                ])
            }
            Request::SignInConsole {} => {
                ws.trusted()?;
                ensure!(cfg!(unix), "Claude Console sign-in needs macOS or Linux");
                checked_call(&["access", "--sign-in", "claude-console", "--host", "local"])
            }
            Request::Credit {
                window,
                left,
                of,
                ends,
                monthly,
                next,
                blocked_until,
                because,
            } => {
                ws.trusted()?;
                // One word each, so that no value can become an option.
                let mut args = vec![
                    "credit".into(),
                    identifier(&window)?.into(),
                    format!("--left={left}"),
                    format!("--of={of}"),
                ];
                args.extend(ends.map(|day| format!("--ends={day}")));
                args.extend(monthly.then(|| "--monthly".into()));
                args.extend(next.map(|dollars| format!("--next={dollars}")));
                args.extend(blocked_until.map(|day| format!("--blocked-until={day}")));
                args.extend(because.map(|why| format!("--because={why}")));
                call(&args.iter().map(String::as_str).collect::<Vec<_>>())
            }
            Request::Always { kind, on } => {
                ws.trusted()?;
                let args = ["inbox", "always", identifier(&kind)?, "--off"];
                call(&args[..if on { 3 } else { 4 }])
            }
            Request::Tell { about, quiet, app } => {
                self.tell_me(&ws, about.as_deref(), quiet.as_deref(), app)
            }
            Request::Revise {
                id,
                new_id,
                text,
                notes,
            } => {
                ws.trusted()?;
                let (id, new_id) = (identifier(&id)?, identifier(&new_id)?);
                self.engine.json(
                    pool,
                    &["queue", "revise", id, "--id", new_id],
                    Some(json!({"text":text,"notes":notes})),
                )
            }
            Request::TeamSend {
                id,
                to,
                text,
                reply_to,
            } => {
                ws.trusted()?;
                let mut args = vec![
                    "team",
                    "send",
                    "--from",
                    "operator",
                    "--id",
                    identifier(&id)?,
                    "--to",
                    identifier(&to)?,
                ];
                if let Some(parent) = &reply_to {
                    args.extend(["--reply-to", identifier(parent)?])
                }
                self.engine.json(pool, &args, Some(json!({"text":text})))
            }
            Request::TeamRespond { id } => {
                ws.trusted()?;
                let mut args = vec!["team", "respond", "--id", identifier(&id)?, "--live"];
                ws.flags(&mut args);
                call(&args)
            }
            Request::TeamWork {
                pool_sha256,
                revision,
                agents,
                messages,
            } => {
                ws.trusted()?;
                ensure!(digest(&pool_sha256), "Invalid team pool");
                ensure!(
                    revision > 0 && agents.len() <= messages.len(),
                    "Select messages from this team revision"
                );
                let workers = names(&agents, 8)?;
                let selected = names(&messages, 8)?;
                let stamp = revision.to_string();
                let limit = messages.len().to_string();
                let jobs = messages.len().min(4).to_string();
                let mut args = vec![
                    "team",
                    "--expect-pool",
                    &pool_sha256,
                    "work",
                    "--revision",
                    &stamp,
                    "--agent",
                    &workers,
                    "--message",
                    &selected,
                    "--jobs",
                    &jobs,
                    "--limit",
                    &limit,
                    "--live",
                ];
                ws.flags(&mut args);
                call(&args)
            }
            Request::TeamAck { id, leader } => {
                ws.trusted()?;
                call(&[
                    "team",
                    "ack",
                    "--agent",
                    if leader { "leader" } else { "operator" },
                    "--id",
                    identifier(&id)?,
                ])
            }
            Request::TeamRead { id, kind } => {
                ws.trusted()?;
                ensure!(
                    matches!(kind.as_str(), "memory" | "message"),
                    "Invalid record type"
                );
                call(&["team", "read", "--kind", &kind, "--id", identifier(&id)?])
            }
            Request::OutsideBrief { id } => {
                ws.trusted()?;
                self.engine
                    .json(None, &["outside", "--brief", identifier(&id)?], None)
            }
            Request::Analytics { days } => {
                ensure!((1..=365).contains(&days), "Choose 1–365 days");
                call(&["analytics", "--all", "--days", &days.to_string()])
            }
            Request::TraceSummary { days } => {
                ensure!((1..=365).contains(&days), "Choose 1–365 days");
                call(&["trace", "--summary", "--days", &days.to_string()])
            }
            Request::Activity { minutes } => {
                ensure!(
                    (1..=10_080).contains(&minutes),
                    "Choose a range of up to 7 days"
                );
                call(&["activity", "--all", "--minutes", &minutes.to_string()])
            }
            // To see it and to take it away needs no yes to a new version of the pool.
            Request::Phone {} => self.phone_status(&ws),
            Request::PhoneAccess { policy } => {
                if policy.is_some() {
                    ws.trusted()?;
                }
                self.phone_access(&ws, policy)
            }
            Request::PhonePair {} => {
                ws.trusted()?;
                self.phone_pair(&ws)
            }
            Request::PhoneConnect { on } => {
                if on {
                    ws.trusted()?;
                }
                self.phone_connect(&ws, on)
            }
            Request::News {} => call(&["news", "status"]),
            Request::NewsCheck { all } => {
                ws.trusted()?;
                call(if all {
                    &["news", "check", "--all"]
                } else {
                    &["news", "check"]
                })
            }
            Request::NewsRead { resources } => {
                ws.trusted()?;
                let by = names(&resources, 16)?;
                let mut args = vec!["news", "read", "--resource", &by, "--live"];
                ws.flags(&mut args);
                call(&args)
            }
            Request::NewsDismiss { id } => call(&["news", "dismiss", identifier(&id)?]),
            Request::ChatApps {} => call(&["remote", "chat", "list"]),
            Request::ChatAdd {
                service,
                secret,
                person,
                servers,
            } => {
                ws.trusted()?;
                self.chat_add(&ws, &service, secret, person, servers)
            }
            Request::ChatLink { service } => {
                ws.trusted()?;
                call(&["remote", "chat", "link", identifier(&service)?])
            }
            Request::ChatRemove { service } => {
                call(&["remote", "chat", "remove", identifier(&service)?])
            }
            Request::PhoneRevoke { id } => self.phone_revoke(&ws, &id),
            keys @ (Request::Keys {}
            | Request::KeyAdd { .. }
            | Request::KeyImport { .. }
            | Request::KeyForget { .. }
            | Request::AccountAdd { .. }
            | Request::AccountForget { .. }) => {
                ws.trusted()?;
                self.keys(&ws, keys)
            }
            Request::Compute { refresh, cores } => {
                ws.trusted()?;
                let mut args = vec!["compute", "--all"];
                let cores = cores.map(|n| n.to_string());
                if let Some(cores) = &cores {
                    args.extend(["--cores", if cores == "0" { "auto" } else { cores }]);
                }
                if ws.access.all_in {
                    args.push("--fleet")
                }
                let _guard;
                if refresh {
                    _guard = self
                        .compute
                        .try_lock()
                        .map_err(|_| anyhow::anyhow!("Sampling machines"))?;
                    args.push("--refresh")
                }
                call(&args)
            }
            Request::Storage { host, free } => {
                ws.trusted()?;
                let mut args = vec!["storage"];
                if let Some(h) = host.as_deref() {
                    ensure!(
                        ws.access.all_in || h == "local",
                        "Remote cleanup needs all-in access"
                    );
                    ensure!(alias(h), "Invalid host");
                    args.extend(["--host", h]);
                } else if ws.access.all_in {
                    args.push("--fleet");
                }
                if free {
                    ensure!(host.is_some(), "Select one computer to free space on");
                    args.push("--free");
                }
                call(&args)
            }
            ref request @ (Request::Integrations { refresh }
            | Request::Topology { refresh }
            | Request::AccessReport { refresh }) => {
                ws.trusted()?;
                let mut args = vec![match request {
                    Request::Topology { .. } => "topology",
                    Request::AccessReport { .. } => "access",
                    _ => "integrations",
                }];
                if ws.access.all_in {
                    args.push("--fleet")
                }
                if refresh {
                    args.push("--refresh")
                }
                call(&args)
            }
            Request::Providers { refresh, cloud } => {
                ws.trusted()?;
                let mut args = vec!["providers"];
                if ws.access.all_in {
                    args.push("--fleet")
                }
                if refresh {
                    args.push("--refresh")
                }
                if cloud {
                    ensure!(
                        refresh && ws.access.all_in,
                        "Cloud catalog requires all-in access and refresh"
                    );
                    args.push("--cloud")
                }
                call(&args)
            }
            Request::GrokUsage {
                pool_sha256,
                binding_sha256,
                open_usage,
            } => Meter::Grok.usage(
                &ws,
                &self.browser_reader,
                &pool_sha256,
                binding_sha256.as_deref(),
                open_usage,
                checked_call,
            ),
            Request::GrantUsage {
                source,
                pool_sha256,
                binding_sha256,
                open_usage,
            } => Meter::Grant(source).usage(
                &ws,
                &self.browser_reader,
                &pool_sha256,
                binding_sha256.as_deref(),
                open_usage,
                checked_call,
            ),
            Request::GrokMonitor {
                pool_sha256,
                binding_sha256,
            } => {
                grok::require_host(&ws)?;
                if let Some(pin) = &binding_sha256 {
                    Meter::Grok.inspect(&pool_sha256, Some(pin), checked_call)?;
                }
                ws.grok_binding = binding_sha256;
                self.select(ws)
            }
            Request::GrantMonitor {
                source,
                pool_sha256,
                binding_sha256,
            } => {
                grok::require_host(&ws)?;
                ensure!(digest(&pool_sha256), "Invalid grant pool");
                if let Some(pin) = binding_sha256 {
                    Meter::Grant(source).inspect(&pool_sha256, Some(&pin), checked_call)?;
                    ws.grant_bindings.insert(source, pin);
                    ws.grant_pools.insert(source, pool_sha256.clone());
                } else {
                    // A removed browser mapping must never prevent revocation.
                    ws.grant_bindings.remove(&source);
                    ws.grant_pools.remove(&source);
                }
                self.select_checked(ws, Some(&pool_sha256), true)
                    .map_err(|_| {
                        anyhow::anyhow!("Review this factory before saving grant monitoring")
                    })
            }
            Request::GrokDue {} => {
                grok::require_host(&ws)?;
                let pin = ws
                    .grok_binding
                    .as_deref()
                    .context("Grok monitoring is off")?;
                Meter::Grok.refresh(&self.browser_reader, pin, grok::Mode::Due, checked_call)
            }
            Request::GrantDue { source } => {
                grok::require_host(&ws)?;
                let pin = ws
                    .grant_bindings
                    .get(&source)
                    .context("Grant monitoring is off")?;
                Meter::Grant(source).refresh(
                    &self.browser_reader,
                    pin,
                    grok::Mode::Due,
                    checked_call,
                )
            }
            Request::UsageAccess {
                pool_sha256,
                request,
            } => {
                ws.trusted()?;
                ensure!(
                    cfg!(target_os = "macos"),
                    "Usage access checks require macOS"
                );
                let _guard = self
                    .usage_access
                    .try_lock()
                    .ok()
                    .context("Already checking usage access")?;
                usage_access::check(&pool_sha256, request.as_deref(), call)
            }
            Request::OpenOffer { name } => {
                ws.trusted()?;
                let known = call(&["offers"])?;
                let mut offers = known["more"].as_array().into_iter().flatten();
                let page = offers.find(|offer| offer["name"] == *name);
                let url = page.and_then(|offer| offer["page"].as_str());
                let url = url.context("This offer has ended, or does not fit your accounts")?;
                ensure!(dialog::page(url), "Open {url} yourself");
                Ok(Value::Null)
            }
            Request::Offers {
                refresh,
                open_usage,
            } => {
                ws.trusted()?;
                let mut args = vec!["offers"];
                if refresh {
                    args.push("--refresh");
                    if open_usage {
                        args.push("--open-usage")
                    }
                    if ws.access.monitor_offers && ws.access.redeem_free && ws.access.all_in {
                        args.extend(["--all-in", "--redeem-free"]);
                    }
                }
                call(&args)
            }
            Request::Models => call(&["models"]),
            Request::Upkeep { refresh } => {
                ws.trusted()?;
                let with = |what: &str, access: &Access| {
                    let fleet = access.all_in.then_some("--fleet");
                    let args: Vec<_> = ["upkeep", what].into_iter().chain(fleet).collect();
                    call(&args)
                };
                let mut access = ws.access.clone();
                let checked = if refresh {
                    // Spool itself is made ready at once. Of the others it only
                    // reads the versions.
                    let done = call(&["upkeep", "self", "update", "--unasked"])?;
                    // Its access can be gone by now, or another factory is open.
                    let now = self.workspace(token)?;
                    now.trusted()?;
                    access = now.access;
                    Some((done, with("check", &access)?))
                } else {
                    None
                };
                let mut status = with("status", &access)?;
                let maintained = self.maintained.lock().unwrap().clone();
                status["maintaining"] = json!(maintained.as_ref() == Some(&ws.file));
                status["authorized"] = json!(
                    ws.maintenance.is_some()
                        && status["policy_sha256"].as_str() == ws.maintenance.as_deref()
                );
                if let Some((done, check)) = checked {
                    tell_why(&mut status, &done);
                    status["checked"] = check;
                }
                Ok(status)
            }
            Request::Maintenance { policy } => {
                ws.trusted()?;
                if let Some(p) = policy {
                    ensure!((1..=24).contains(&p.interval_hours), "Choose 1–24 hours");
                    ensure!(
                        ws.access.all_in || !p.fleet,
                        "Updates on other computers need all-in access"
                    );
                    let interval = p.interval_hours.to_string();
                    let mut args = vec!["upkeep", "configure", "--interval-hours", &interval];
                    let tools;
                    if !p.tools.is_empty() {
                        tools = names(&p.tools, 64)?;
                        args.extend(["--tool", &tools]);
                    }
                    let readers;
                    if p.news && !p.news_readers.is_empty() {
                        readers = names(&p.news_readers, 16)?;
                        args.extend(["--news-reader", &readers]);
                        if p.keep_improve {
                            args.push("--keep-improve");
                        }
                    }
                    for (enabled, flag) in [
                        (p.fleet, "--fleet"),
                        (p.news, "--news"),
                        (p.integrations, "--integrations"),
                        (p.cleanup, "--cleanup"),
                        (p.spool_cli, "--spool-cli"),
                        (p.spool_desktop, "--spool-desktop"),
                        (p.source, "--source"),
                    ] {
                        if enabled {
                            args.push(flag);
                        }
                    }
                    let receipt = call(&args)?;
                    ws.maintenance = Some(
                        receipt["policy_sha256"]
                            .as_str()
                            .context("Missing upkeep policy")?
                            .to_owned(),
                    );
                } else {
                    // The engine refuses while a pass runs. None may follow that one.
                    let disabled = call(&["upkeep", "disable"]);
                    ws.maintenance = None;
                    let off = self.select(ws)?;
                    return disabled.map(|_| off);
                }
                self.select(ws)
            }
            Request::Maintain { if_due } => {
                ws.trusted()?;
                let approved = ws
                    .maintenance
                    .as_ref()
                    .context("Review maintenance settings first")?;
                let _guard = self.maintenance.try_lock().map_err(|_| {
                    let maintained = self.maintained.lock().unwrap();
                    let elsewhere = maintained.as_ref().is_some_and(|file| *file != ws.file);
                    anyhow::anyhow!(if elsewhere {
                        "Maintenance of another factory is still running"
                    } else {
                        "Maintenance is already running"
                    })
                })?;
                let mut args = vec![
                    "upkeep",
                    "maintain",
                    "--expect-policy",
                    identifier(approved)?,
                    "--live",
                ];
                ws.flags(&mut args);
                if if_due {
                    args.push("--if-due")
                }
                *self.maintained.lock().unwrap() = Some(ws.file.clone());
                let done = call(&args);
                *self.maintained.lock().unwrap() = None;
                done
            }
            Request::Settings { access } => {
                ws.answer(access)?;
                self.select(ws)
            }
            Request::Allow {} => self.allow(ws),
            Request::Snapshot { refresh, since } => {
                let since = since.to_string();
                let mut args = vec!["status", "--jobs", "--since", &since];
                ws.flags(&mut args);
                let _lock;
                if refresh {
                    ws.trusted()?;
                    _lock = self
                        .refresh
                        .try_lock()
                        .map_err(|_| anyhow::anyhow!("Already checking usage"))?;
                    args.extend(["--refresh", "--live"]);
                }
                {
                    let mut look = self.look.lock().unwrap();
                    (look.asked, look.alone) = (Instant::now(), false);
                }
                let mut report = call(&args);
                if let Ok(report) = &mut report {
                    if report["queue"]["consumer_active"] != true {
                        report["elsewhere"] = self.elsewhere();
                    }
                    self.goes(&ws, report);
                }
                self.tell(&report, refresh, &ws);
                report
            }
            Request::Switch { worker, on } => {
                ws.trusted()?;
                let turn = if on { "--on" } else { "--off" };
                call(&["pool", turn, identifier(&worker)?])
            }
            Request::Leftovers { yes: None } => {
                ws.trusted()?;
                call(&["contribute", "--stop"])
            }
            Request::Leftovers { yes: Some(yes) } => {
                ws.trusted()?;
                ensure!(!yes.projects.is_empty(), "Name a project");
                for project in &yes.projects {
                    // The engine checks the rest. This only keeps it from being an option.
                    ensure!(!project.starts_with('-'), "Name a project like OWNER/REPO");
                }
                for id in &yes.accounts {
                    identifier(id)?;
                }
                let (accounts, most) = (yes.accounts.join(","), yes.most.to_string());
                let open = yes.open.to_string();
                let mut args = vec!["contribute", "--weekly", "--yes", "--accounts", &accounts];
                args.extend(["--most", &most, "--max-open-prs", &open]);
                args.extend(yes.projects.iter().map(String::as_str));
                call(&args)
            }
            Request::MayUse { accounts, how } => {
                ws.trusted()?;
                identifier(&how)?;
                let all = accounts
                    .iter()
                    .map(|id| Ok(format!("{}={how}", identifier(id)?)));
                let all = all.collect::<Result<Vec<_>>>()?.join(",");
                call(&["pool", "--use", if all.is_empty() { &how } else { &all }])
            }
            Request::History {} => {
                ws.trusted()?;
                call(&["lead", "--history", "--include-text", "--limit", "40"])
            }
            Request::Lead {
                id,
                message,
                history,
                resources,
                pick,
                focus,
                map,
            } => {
                ws.trusted()?;
                let _lock = self
                    .leader
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("Already waiting for a reply"))?;
                ensure!(
                    id.starts_with("lead-") && history.len() <= 16,
                    "Invalid leader request"
                );
                let writers = names(&resources, 16)?;
                let mut args = vec![
                    "lead",
                    "--id",
                    identifier(&id)?,
                    "--resource",
                    writers.as_str(),
                    "--live",
                ];
                ws.leads(&mut args);
                // One word each, so none of them can be read as an option.
                let model = pick.as_ref().map(|p| format!("--model={}", p.model));
                let effort = pick.as_ref().and_then(|p| p.effort.as_ref());
                let effort = effort.map(|effort| format!("--effort={effort}"));
                args.extend(model.iter().chain(&effort).map(String::as_str));
                if pick.as_ref().is_some_and(|p| p.fast) {
                    args.push("--fast");
                }
                let history: Vec<_> = history
                    .into_iter()
                    .map(|h| json!({"role":h.role,"text":h.text,"quoted":h.quoted}))
                    .collect();
                let mut body = json!({"version":1,"message":message,"history":history});
                if let Some(map) = map {
                    body["map"] = json!(map_id(&map)?);
                }
                if let Some(item) = focus {
                    // The engine retrieves the single reviewed body, checks audience and
                    // revision, and keeps the private binding out of provider context.
                    ensure!(
                        item.revision > 0
                            && item.id.len() <= 64
                            && digest(&item.sha256)
                            && digest(&item.pool_sha256)
                            && history.is_empty(),
                        "Reopen the message to review it for the leader"
                    );
                    body["focus"] = json!({"id": identifier(&item.id)?, "revision": item.revision,
                        "pool_sha256": item.pool_sha256, "sha256": item.sha256});
                }
                self.engine.json(pool, &args, Some(body))
            }
            Request::ResumeLead { id } => {
                ws.trusted()?;
                let _lock = self
                    .leader
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("Already waiting for a reply"))?;
                // The CLI checks the original pool, input, leader binding
                // and grants, including turns created outside the desktop.
                let mut args = vec!["lead", "--id", identifier(&id)?, "--resume", "--live"];
                ws.leads(&mut args);
                call(&args)
            }
            Request::LeadStep { id, n, undo } => {
                ws.trusted()?;
                let how = if undo { "--undo" } else { "--do" };
                call(&["lead", "--id", identifier(&id)?, how, &n.to_string()])
            }
            Request::Work {
                jobs,
                seconds,
                keep,
            } => {
                ws.trusted()?;
                let _lock = self
                    .worker
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("Queue is already running"))?;
                ensure!(
                    jobs.is_none_or(|n| (1..=16).contains(&n)) && seconds <= 86_400,
                    "Invalid parallelism or duration"
                );
                let count = jobs.map(|n| n.to_string());
                let duration = seconds.to_string();
                let allowed = self.access(&ws.file);
                let mut args = queue_work_args(count.as_deref(), &duration, path_str(&allowed)?);
                ws.flags(&mut args);
                if keep {
                    args.splice(..0, ["service", "start"]);
                } else {
                    // This app can end before the shift does.
                    args.extend(["--background", "--wait"]);
                }
                let report = call(&args)?;
                if keep && let Some(error) = report["error"].as_str() {
                    bail!("The queue could not start, and Spool keeps trying: {error}");
                }
                Ok(json!({"counts":report["counts"],"finished":report["finished"]}))
            }
            Request::Control { action, id } => {
                // To stop what runs needs no yes to a new version of the pool.
                if !(stops && self.waits(&ws)) {
                    ws.trusted()?;
                }
                let job = || identifier(id.as_deref().context("Choose a job")?);
                match action {
                    Control::Pause => call(&["queue", "pause"]),
                    Control::Resume => call(&["queue", "resume"]),
                    Control::Again => call(&["queue", "again"]),
                    Control::Checkpoint => call(&["queue", "stop", "--checkpoint"]),
                    Control::Drain => call(&["queue", "stop"]),
                    Control::Cancel => call(&["queue", "cancel", job()?]),
                    Control::Retry => call(&["queue", "retry", job()?]),
                    Control::HandsStop => call(&["hands", "stop"]),
                    Control::HandsResume => call(&["hands", "resume"]),
                }
            }
            Request::Trace { run } => {
                ws.trusted()?;
                self.engine.trace(&ws.file, identifier(&run)?)
            }
            Request::Describe { id } => {
                ws.trusted()?;
                call(&["queue", "describe", identifier(&id)?])
            }
            Request::Patch { id } => {
                ws.trusted()?;
                let bytes = self
                    .engine
                    .bytes(pool, &["queue", "patch", identifier(&id)?], None)?;
                Ok(json!({"patch":String::from_utf8(bytes)?}))
            }
            Request::Save { id, kind } => {
                ws.trusted()?;
                self.artifact(&ws, &id, kind, contribution::destination)
            }
            Request::Export { id } => {
                ws.trusted()?;
                call(&["community", "export", identifier(&id)?])
            }
            Request::ChooseTeamMission {
                pool_sha256,
                revision,
                message_id,
            } => {
                ws.trusted()?;
                let Some(path) =
                    dialog::file("Choose a trusted mission for this request", "Mission")
                else {
                    return Ok(Value::Null);
                };
                let draft =
                    mission::review(&self.engine, &ws, path, &pool_sha256, revision, &message_id)?;
                self.store_draft(&ws, draft)
            }
            Request::ChooseMission {} => {
                ws.trusted()?;
                let Some(path) = dialog::file("Choose a trusted mission", "Mission") else {
                    return Ok(Value::Null);
                };
                let id = format!("job-{}", stamp()?);
                self.draft(&ws, path, &id)
            }
            Request::FirstMission {} => {
                let path = ws
                    .file
                    .parent()
                    .context("Missing pool folder")?
                    .join("mission.json");
                self.draft(&ws, path, "first-repair")
            }
            Request::Prepare {
                challenge,
                resources,
                budget,
            } => {
                ws.trusted()?;
                let writers = names(&resources, 64)?;
                ensure!(budget > 0, "Choose a positive budget");
                let path = self.data.join("challenges").join(format!(
                    "{}-{}",
                    identifier(&challenge)?,
                    stamp()?
                ));
                let prepared = call(&[
                    "community",
                    "prepare",
                    &challenge,
                    path_str(&path)?,
                    "--resource",
                    &writers,
                    "--budget",
                    &budget.to_string(),
                ])?;
                self.draft(
                    &ws,
                    path.join("mission.json"),
                    prepared["job"].as_str().context("Missing challenge ID")?,
                )
            }
            Request::Submit {
                draft,
                id,
                priority,
            } => self.submit(&ws, &draft, &id, priority),
            Request::Improve {} => call(&["improve", "status", "--all"]),
            Request::ImproveIdea { area, text } => {
                ws.trusted()?;
                ensure!(
                    (4..=2000).contains(&text.trim().chars().count()),
                    "Describe the idea in 4 to 2000 characters"
                );
                // The text is one argument. "--" keeps a leading dash from
                // looking like a flag.
                let mut idea = vec!["improve", "idea", "--"];
                if area.is_empty() {
                    // An agent finds it. A single word would be taken for its name.
                    ensure!(
                        text.split_whitespace().count() > 1,
                        "Describe the idea in more than one word"
                    );
                } else {
                    idea.push(identifier(&area)?);
                }
                idea.push(text.trim());
                let said = call(&idea)?;
                let mut report = call(&["improve", "status", "--all"])?;
                report["noted"] = said["noted"].clone();
                Ok(report)
            }
            Request::ImproveHold { paused } => {
                ws.trusted()?;
                call(&["improve", if paused { "pause" } else { "continue" }])?;
                call(&["improve", "status", "--all"])
            }
            Request::ImproveDraft { aim } => {
                ws.trusted()?;
                ensure!(aim.len() <= 4096, "Say what matters in fewer words");
                let Some(project) = dialog::folder("Choose the project to improve") else {
                    return Ok(Value::Null);
                };
                // A leading dash in it would look like a flag.
                let aim = format!("--aim={}", aim.trim());
                let said = call(&["improve", "draft", path_str(&project)?, &aim])?;
                let mut report = call(&["improve", "status", "--all"])?;
                report["drafted"] = said;
                Ok(report)
            }
            Request::ImproveStart { seconds, keep } => {
                ws.trusted()?;
                ensure!(keep || (1..=86_400).contains(&seconds), "Invalid duration");
                let folder = ws.file.parent().context("Missing pool folder")?;
                let program = folder.join("improve.json");
                let seconds = seconds.to_string();
                let allowed = self.access(&ws.file);
                let improve = ["improve", "run", path_str(&program)?];
                let mut work = queue_work_args(None, &seconds, path_str(&allowed)?);
                ws.flags(&mut work);
                // This app can end before they do.
                let start = |args: &[&str], timed: &[&str]| -> Result<()> {
                    let args = match keep {
                        true => [&["service", "start"], args].concat(),
                        false => [args, timed].concat(),
                    };
                    let said = call(&args)?;
                    let error = said["error"].as_str();
                    ensure!(
                        error.is_none(),
                        "It could not start: {}",
                        error.unwrap_or_default()
                    );
                    Ok(())
                };
                start(&improve, &["--for-seconds", &seconds, "--background"])?;
                let queue = call(&["queue", "status"])?;
                if queue["consumer_active"] != true {
                    start(&work, &["--background"])?;
                }
                call(&["improve", "status", "--all"])
            }
            _ => bail!("Unknown operation"),
        }
    }
}

#[cfg(test)]
#[path = "bridge/tests.rs"]
mod tests;

//! A local handoff has one deterministic engine run. A verified response and
//! its acknowledgment are committed together. No outbound messaging transport
//! participates in this transaction.
use super::*;
use crate::{
    Permissions, lead,
    store::{BUSY, Ledger, lock, run_dir, save, sync_directory},
};
use std::{collections::BTreeSet, fs, sync::Mutex};

#[derive(clap::Args)]
pub(super) struct Options {
    /// Existing operator-authored message to an enabled worker.
    #[arg(long)]
    pub(super) id: String,
    /// Other approved solo writers for this request, in order, if capacity is lost.
    #[arg(long, value_delimiter = ',', requires = "all_in")]
    pub(super) fallback: Vec<String>,
    /// Resume the exact frozen turn after a pause or interrupted local commit.
    #[arg(long)]
    pub(super) resume: bool,
    #[command(flatten)]
    pub(super) permissions: Permissions,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    run: String,
    writer: String,
    units: u64,
    handoffs: u64,
}

impl Receipt {
    // A mailbox receipt describes a result. Before passing the text to a
    // different model, recheck the actual completed turn and its candidate.
    pub(super) fn confirm(
        &self,
        pool: &Pool,
        state: &Path,
        request: &Message,
        worker: &str,
        reply: &Message,
    ) -> Result<()> {
        let parent = reply
            .reply_to
            .as_deref()
            .context("missing original handoff")?;
        let (run, _) = names(&hash(pool)?, parent)?;
        ensure!(
            self.run == run && request.is_operator_request() && request.acknowledged_at.is_some(),
            "unbound worker reply"
        );
        let checked = lead::settled_answer(pool, state, &run, worker, &request.text)?;
        ensure!(
            checked["answer"] == reply.text
                && checked["writer"] == self.writer
                && checked["units"] == self.units
                && checked["handoffs"] == self.handoffs,
            "worker reply changed"
        );
        Ok(())
    }

    pub fn valid(&self, id: &str, m: &Message, pool: &Pool) -> bool {
        self.run.strip_prefix("answer-").is_some_and(|hex| {
            hex.len() == 48
                && hex.bytes().all(|c| c.is_ascii_hexdigit())
                && id.strip_prefix("reply-") == Some(hex)
        }) && self.units > 0
            && pool.resources.contains_key(&self.writer)
            && m.reply_to.is_some()
            && m.to == OPERATOR
            && !m.text.trim().is_empty()
            && m.text.len() <= 8192
            && m.text
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    }
    fn result(&self, reply: &str) -> Value {
        json!({"version":1,"status":"verified","reply_id":reply,"id":self.run,
            "units":self.units,"writer":self.writer,"handoffs":self.handoffs})
    }
}

pub(super) fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    ensure!(opts.permissions.live, "team responses require --live");
    dispatch(pool, state, opts, None)
}

fn found(path: &Path, valid: fn(&fs::Metadata) -> bool, problem: &str) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(md) => {
            ensure!(valid(&md), "{problem}");
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn exists(path: &Path) -> Result<bool> {
    found(path, |md| !md.is_symlink(), "invalid response state")
}

// A child lookup beneath a regular file can report NotFound on Windows.
// Check the checkpoint itself first so a damaged turn is held on every OS.
pub(super) fn turn_exists(path: &Path) -> Result<bool> {
    found(path, |md| md.is_dir(), "invalid response directory")
}

// The engine's record and the local reply are two different commits. A
// separate, durable marker also covers a process lost before the record or a
// run directory that later disappears. The original text stays in the mailbox.
// Until the turn is saved it says so, because nobody was asked before that.
fn marker(scope: &str, run: &str, msg: &Message, asks: bool) -> Result<Value> {
    let mut marker = json!({"version":1,"binding":hash(&("team-response-v1",scope,run,
        &msg.from,&msg.to,msg.at,&msg.reply_to,&msg.text))?});
    if !asks {
        marker["starting"] = json!(true);
    }
    Ok(marker)
}

/// What helps after an answer that failed, since its name is used up.
const AGAIN: &str = "Nobody is asked twice for one request. To ask again, send it under a new --id";

/// Whether this turn is over without an answer. To resume it would only say so again.
pub(super) fn failed(turn: &Path) -> bool {
    let record: Option<Value> = crate::spec::read(&turn.join("record.json")).ok();
    record.is_some_and(|record| record["status"] == "failed")
}

pub(super) fn claimed(dir: &Path, run: &str) -> PathBuf {
    dir.join(format!("{run}.claim.json"))
}

/// Whether an agent can have been asked for this, if somebody began with it.
fn verify_claim(path: &Path, scope: &str, run: &str, msg: &Message) -> Result<Option<bool>> {
    if !exists(path)? {
        // Turns created before separate claims are bound by the engine's
        // completion proof and the original private team snapshot.
        return Ok(None);
    }
    let meta = path.symlink_metadata()?;
    let whole = meta.is_file() && meta.len() <= 512;
    let saved = whole.then(|| fs::read(path)).transpose()?;
    for asks in [true, false] {
        if saved == Some(serde_json::to_vec_pretty(&marker(scope, run, msg, asks)?)?) {
            return Ok(Some(asks));
        }
    }
    anyhow::bail!("team response claim changed")
}

/// Whether the plan of this turn is on disk, which comes before its first call. A folder
/// without one was left by a crash and holds no work.
pub(super) fn planned(turn: &Path) -> Result<bool> {
    Ok(turn_exists(turn)? && exists(&turn.join("record.json"))?)
}

/// Whether this one only says that somebody began, and nobody was asked before they ended.
pub(super) fn starting(claim: &Path) -> bool {
    let claim: Option<Value> = crate::spec::read(claim).ok();
    claim.is_some_and(|claim| claim["starting"] == true)
}

// Automatic work is either a fresh request or a local receipt recovery.
// A changed or missing receipt can never turn recovery into a new dispatch.
pub(super) enum Mode<'a> {
    New(&'a Message),
    Restore(&'a Message),
}

pub(super) fn dispatch(
    pool: &Pool,
    state: &Path,
    opts: Options,
    mode: Option<Mode<'_>>,
) -> Result<Value> {
    let scope = hash(pool)?;
    let (run, reply) = names(&scope, &opts.id)?;
    let dir = state::directory(state, pool, false)?;
    let lockfile = dir.join(format!("{run}.lock"));
    exists(&lockfile)?;
    // After an edit of the pool there is no team yet, so nothing is in progress either.
    get(pool, state)?;
    let _lock = lock(&lockfile).map_err(|err| match err.to_string() == BUSY {
        true => err.context("team response already in progress"),
        false => err,
    })?;
    let team = get(pool, state)?;
    let msg = team.messages.get(&opts.id).context("unknown handoff")?;
    ensure!(
        msg.from == OPERATOR && msg.receipt.is_none() && msg.relay.is_none(),
        "only operator requests may start a worker"
    );
    if let Some(Mode::New(selected) | Mode::Restore(selected)) = &mode {
        ensure!(
            !opts.resume
                && opts.fallback.is_empty()
                && opts.permissions.live
                && msg.reply_to.is_none()
                && msg.to == selected.to
                && msg.at == selected.at
                && msg.text == selected.text
                && !team.messages.contains_key(&reply),
            "selected handoff changed"
        );
    }
    if let Some(original) = team.messages.get(&reply) {
        ensure!(
            original.reply_to.as_ref() == Some(&opts.id),
            "reply binding changed"
        );
        return Ok(original
            .receipt
            .as_ref()
            .context("missing reply receipt")?
            .result(&reply));
    }
    ensure!(
        msg.is_operator_request() && !opts.id.starts_with("inbound-"),
        "only top-level operator requests may start a worker"
    );
    ensure!(
        msg.acknowledged_at.is_none() && team.messages.len() < state::MAX_MESSAGES,
        "message already handled or mailbox full"
    );
    // A fast consumer can finish between queue publication and the mailbox
    // acknowledgment. Both launch paths hold this same per-message lock.
    ensure!(
        !crate::queue::Queue::new(state).has_job(&promote::job_id(&scope, &opts.id))?,
        "message already submitted to the queue"
    );
    let recipient = team.agent(&msg.to)?;
    let primary = recipient
        .worker
        .as_ref()
        .context("recipient has no bound worker")?;
    let path = claimed(&dir, &run);
    let checkpoint = run_dir(state, &run)?;
    exists(checkpoint.parent().unwrap())?;
    let has_turn = planned(&checkpoint)?;
    ensure!(
        !(has_turn && failed(&checkpoint)),
        "the answer to this request failed. `spool trace {run}` says why. {AGAIN}"
    );
    let empty = !has_turn && turn_exists(&checkpoint)?;
    if verify_claim(&path, &scope, &run, msg)? == Some(true) && !empty {
        ensure!(
            (opts.resume && has_turn) || matches!(mode, Some(Mode::Restore(_))),
            "team response already claimed; {}",
            if has_turn {
                "repeat the command with --resume to continue its original turn"
            } else {
                "its saved turn is missing, so check whether its worker ran, then send the request again under a new --id"
            }
        );
    }
    if matches!(mode, Some(Mode::Restore(_))) {
        let output = lead::settled_answer(pool, state, &run, primary, &msg.text)?;
        let mut result = deliver(pool, state, &opts.id, msg, run, reply, &output)?;
        result["status"] = json!("restored");
        return Ok(result);
    }
    let resources: Vec<String> = std::iter::once(primary.clone())
        .chain(opts.fallback)
        .collect();
    ensure!(
        resources.len() <= 16 && resources.iter().collect::<BTreeSet<_>>().len() == resources.len(),
        "select up to 16 distinct workers"
    );
    for id in &resources {
        ensure!(
            team.agents.values().any(|a| a.worker.as_ref() == Some(id)),
            "worker outside project team"
        );
    }
    ensure!(
        opts.resume == has_turn,
        "{}",
        if opts.resume {
            "no saved team response to resume; omit --resume to start it"
        } else {
            "review the existing response and use --resume only for its original turn"
        }
    );
    let _lease = crate::upkeep::using_tools(state)?;
    if !opts.resume {
        ensure!(
            !Ledger::load(state)?.pending.contains_key(&run),
            "unsettled response reservation"
        );
        if empty {
            fs::remove_dir_all(&checkpoint)?;
        }
        save(&path, &marker(&scope, &run, msg, false)?)?;
    }
    let output = lead::respond(
        pool,
        state,
        lead::Assignment {
            id: run.clone(),
            resources,
            resume: opts.resume,
            message: msg.text.clone(),
            permissions: opts.permissions,
        },
        &|| save(&path, &marker(&scope, &run, msg, true)?),
    );
    // Nobody was asked, so others can have it.
    if output.is_err()
        && !exists(&checkpoint)?
        && verify_claim(&path, &scope, &run, msg)? == Some(false)
    {
        fs::remove_file(&path)?;
        sync_directory(&dir)?;
    }
    let output = output?;
    if output["status"] != "verified" {
        // Only its log says what went wrong.
        let failed = output["status"] == "failed";
        let more = failed.then(|| format!("spool trace {run}"));
        return Ok(
            json!({"version":1,"id":run,"status":output["status"],"writer":output["writer"],
            "units":output["units"],"handoffs":output["handoffs"],"more":more,
            "why":failed.then_some(AGAIN)}),
        );
    }
    match deliver(pool, state, &opts.id, msg, run, reply, &output) {
        // A verified engine receipt has already spent its units even if a
        // concurrent mailbox edit prevents immediate local delivery.
        Err(_) if mode.is_some() => Ok(json!({"status":"held","reason":"delivery_pending",
            "writer":output["writer"],"units":output["units"],"handoffs":output["handoffs"]})),
        result => result.context("verified reply saved; deliver it with spool team recover"),
    }
}

pub(super) fn names(scope: &str, id: &str) -> Result<(String, String)> {
    let label = hash(&("answer-v1", scope, id))?;
    let stem = &label[..48];
    Ok((format!("answer-{stem}"), format!("reply-{stem}")))
}
fn deliver(
    pool: &Pool,
    state: &Path,
    id: &str,
    msg: &Message,
    run: String,
    reply: String,
    output: &Value,
) -> Result<Value> {
    // The team writer gives up on its lock after some seconds. Queue sibling commits
    // here, without holding the writer lock across probes or model calls.
    static COMMIT: Mutex<()> = Mutex::new(());
    let _commit = COMMIT
        .lock()
        .map_err(|_| anyhow::anyhow!("mailbox writer interrupted"))?;
    let receipt = Receipt {
        run,
        writer: output["writer"]
            .as_str()
            .context("missing verified writer")?
            .into(),
        units: output["units"].as_u64().context("missing charge")?,
        handoffs: output["handoffs"]
            .as_u64()
            .context("missing handoff count")?,
    };
    let result = receipt.result(&reply);
    let text = output["answer"]
        .as_str()
        .context("missing checked reply")?
        .to_owned();
    edit(pool, state, None, |t| {
        let request = t.messages.get(id).context("missing original message")?;
        ensure!(
            request.from == OPERATOR
                && request.relay.is_none()
                && request.to == msg.to
                && request.text == msg.text
                && request.at == msg.at
                && !t.messages.contains_key(&reply),
            "message changed during worker response"
        );
        // The clock may have moved back since it was sent, and this answer is paid.
        let at = now().max(msg.at);
        let request = t.messages.get_mut(id).unwrap();
        request.acknowledged_at.get_or_insert(at);
        t.messages.insert(
            reply,
            Message {
                from: msg.to.clone(),
                to: OPERATOR.into(),
                at,
                acknowledged_at: None,
                reply_to: Some(id.into()),
                receipt: Some(receipt),
                relay: None,
                text,
            },
        );
        Ok(true)
    })?;
    Ok(result)
}

pub(super) fn recover(pool: &Pool, state: &Path) -> Result<Value> {
    let mut restored = 0;
    let mut linked = 0;
    let mut held = 0;
    if let Some(team) = load(pool, state)? {
        let dir = state::directory(state, pool, false)?;
        exists(&state.join("runs"))?;
        for (id, msg) in &team.messages {
            if msg.from != OPERATOR || msg.relay.is_some() || team.promoted.contains_key(id) {
                continue;
            }
            let Some(worker) = team.agents[&msg.to].worker.as_deref() else {
                continue;
            };
            let (run, reply) = names(&team.pool_sha256, id)?;
            if team.messages.contains_key(&reply) {
                continue;
            }
            // Repair interrupted queue acknowledgments before looking for
            // ordinary reply checkpoints. This path cannot publish a job.
            if msg.is_operator_request() {
                let job = promote::job_id(&team.pool_sha256, id);
                match crate::queue::Queue::new(state).has_job(&job) {
                    Ok(true) => {
                        match promote::recover_one(pool, state, id) {
                            Ok(_) => linked += 1,
                            Err(_) => held += 1,
                        }
                        continue;
                    }
                    Err(_) => {
                        held += 1;
                        continue;
                    }
                    Ok(false) => {}
                }
            }
            // One damaged checkpoint cannot prevent an independent verified
            // reply from reaching the local inbox.
            let attempt = || -> Result<bool> {
                let turn = run_dir(state, &run)?;
                if !turn_exists(&turn)? || !exists(&turn.join("lead-completion.json"))? {
                    return Ok(false);
                }
                let lockfile = dir.join(format!("{run}.lock"));
                exists(&lockfile)?;
                let Ok(_lock) = lock(&lockfile) else {
                    // A busy lock still opens. Hold a turn whose lock cannot.
                    fs::File::options().read(true).write(true).open(&lockfile)?;
                    return Ok(false);
                };
                verify_claim(&claimed(&dir, &run), &team.pool_sha256, &run, msg)?;
                let output = lead::settled_answer(pool, state, &run, worker, &msg.text)?;
                deliver(pool, state, id, msg, run, reply, &output)?;
                Ok(true)
            };
            match attempt() {
                Ok(true) => restored += 1,
                Ok(false) => {}
                Err(_) => held += 1,
            }
        }
    }
    Ok(
        json!({"version":1,"pool_sha256":hash(pool)?,"restored":restored,"linked":linked,"held":held,"dispatched":false}),
    )
}

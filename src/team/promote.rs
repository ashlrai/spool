//! Connect a reviewed handoff to a trusted mission. The mailbox never supplies
//! a command, a file, a goal or an implicit audience for engineering work.
use super::*;
use crate::{
    queue::{Identity, Queue, Snapshot},
    spec::InputSizes,
    store::{Ledger, lock, run_dir},
};
use std::collections::BTreeSet;

#[derive(clap::Args)]
pub(super) struct Options {
    /// Pending top-level operator message.
    #[arg(long)]
    id: String,
    /// Team revision reviewed alongside the request.
    #[arg(long, required_unless_present="recover", value_parser=clap::value_parser!(u64).range(1..))]
    revision: Option<u64>,
    /// Trusted mission with an explicit, nonempty resource allowlist.
    #[arg(long, required_unless_present = "recover")]
    mission: Option<PathBuf>,
    /// Accept the exact preview. A running queue consumer may begin immediately.
    #[arg(long, value_name = "PREVIEW_SHA256")]
    submit: Option<String>,
    /// Restore a previously published job's mailbox acknowledgment without submitting work.
    #[arg(long, conflicts_with_all = ["mission", "revision", "submit"])]
    recover: bool,
}

pub(super) fn job_id(scope: &str, id: &str) -> String {
    format!(
        "team-{}",
        digest(format!("team-job-v1:{scope}:{id}").as_bytes())
    )
}

fn request<'a>(team: &'a Team, id: &str, existing: bool) -> Result<(&'a Message, &'a String)> {
    ensure!(existing || team.share_all, "team sharing is disabled");
    let message = team.messages.get(id).context("unknown request")?;
    ensure!(
        message.is_operator_request() && !id.starts_with("inbound-"),
        "select a top-level operator request"
    );
    let worker = team
        .agents
        .get(&message.to)
        .context("unknown recipient")?
        .worker
        .as_ref()
        .context("recipient has no worker")?;
    Ok((message, worker))
}

fn audience(pool: &Pool, team: &Team, worker: &str, snapshot: &Snapshot) -> Result<()> {
    let m = &snapshot.mission;
    let mut allowed = BTreeSet::new();
    for name in &m.allow_resources {
        ensure!(
            allowed.insert(name)
                && pool.resources.get(name).is_some_and(|r| !r.disabled)
                && team
                    .agents
                    .values()
                    .any(|a| a.worker.as_ref() == Some(name)),
            "list distinct enabled team resources"
        );
    }
    let sizes = InputSizes::minimum(m, &snapshot.files)?;
    let fits = |name: &String, bytes| {
        let r = &pool.resources[name];
        allowed.contains(name)
            && r.input_limit() >= bytes
            && m.requires.iter().all(|need| r.capabilities.contains(need))
    };
    ensure!(
        pool.actions.values().any(|a| a.writer == worker
            && a.units(pool) <= u64::from(m.budget)
            && fits(&a.writer, sizes.writer)
            && a.readers.iter().all(|r| fits(r, sizes.reader))),
        "allow_resources and budget must cover a complete action for the recipient"
    );
    Ok(())
}

pub(super) fn run(pool: &Pool, state: &Path, opts: Options) -> Result<Value> {
    if opts.recover {
        return recover_one(pool, state, &opts.id);
    }
    process(pool, state, &opts.id, Some(&opts))
}

pub(super) fn recover_one(pool: &Pool, state: &Path, id: &str) -> Result<Value> {
    process(pool, state, id, None)
}

fn process(pool: &Pool, state: &Path, id: &str, opts: Option<&Options>) -> Result<Value> {
    let scope = hash(pool)?;
    ensure!(key(id), "invalid request ID");
    let job = job_id(&scope, id);
    let queue = Queue::new(state);
    let submit = opts.and_then(|o| o.submit.as_deref());
    let preview = opts.is_some() && submit.is_none();
    ensure!(
        opts.is_some() || queue.has_job(&job)?,
        "no published team job"
    );
    let dir = state::directory(state, pool, false)?;
    let (run, reply) = respond::names(&scope, id)?;
    let _guard = if !preview {
        let path = dir.join(format!("{run}.lock"));
        respond::exists(&path)?;
        Some(lock(&path).context("request already in progress")?)
    } else {
        None
    };
    let team = get(pool, state)?;
    let existing = queue.has_job(&job)?;
    let (msg, worker) = request(&team, id, existing)?;
    ensure!(
        !team.messages.contains_key(&reply)
            && !respond::exists(&respond::claimed(&dir, &run))?
            && !respond::turn_exists(&run_dir(state, &run)?)?
            && !Ledger::load(state)?.pending.contains_key(&run),
        "this request already has a response or claim"
    );
    let bind = |identity: &Identity, revision: u64| {
        hash(&(
            "team-promote-v1",
            &scope,
            revision,
            id,
            &msg.from,
            &msg.to,
            msg.at,
            &msg.text,
            worker,
            identity,
        ))
    };
    let (snapshot, revision, proof) = if existing {
        ensure!(!preview, "job already exists, inspect queue status");
        queue.reviewed(&job, bind)?
    } else {
        let opts = opts.context("no published team job")?;
        let revision = opts.revision.context("missing team revision")?;
        ensure!(
            team.revision == revision && msg.acknowledged_at.is_none(),
            "team changed or request already handled"
        );
        let snapshot = Snapshot::capture(opts.mission.as_deref().context("missing mission")?, pool)
            .map_err(|_| anyhow::anyhow!("cannot inspect mission, source or verifier inputs"))?;
        let proof = bind(&snapshot.identity, revision)?;
        (snapshot, revision, proof)
    };
    audience(pool, &team, worker, &snapshot)?;
    ensure!(
        opts.is_none_or(|o| o.revision == Some(revision)) && submit.is_none_or(|p| p == proof),
        "reviewed request or mission changed"
    );
    let m = &snapshot.mission;
    let mut report = json!({
        "version":1, "preview":true, "preview_sha256":proof,
        "pool_sha256":scope, "revision":revision, "message_id":id, "agent":msg.to,
        "worker":worker, "resources":m.allow_resources, "budget":m.budget,
        "attempts":m.attempts, "files":m.files.len(), "writable":m.writable.len(),
        "guards":m.guards.len(), "input_sha256":snapshot.identity.input_sha256,
        "definition_sha256":snapshot.identity.definition_sha256, "job":job,
        "accepted":false, "duplicate":false, "status":"preview", "job_status":null,
    });
    if preview {
        return Ok(report);
    }

    // The per-message lock excludes direct replies. The short team edit blocks
    // revocation between the final authority check and atomic publication.
    // A crash after the rename can only adopt that same reviewed queue identity.
    state::edit_checked(
        pool,
        state,
        None,
        |current| {
            let (selected, recipient) = request(current, id, existing)?;
            ensure!(
                current.revision - 1 == team.revision
                    && recipient == worker
                    && selected.to == msg.to
                    && selected.at == msg.at
                    && selected.text == msg.text,
                "team changed during review"
            );
            let linked = current.promoted.get(id);
            ensure!(
                linked.is_none_or(|prior| existing && prior == &job)
                    && (existing || selected.acknowledged_at.is_none()),
                "request already handled"
            );
            if linked.is_some() {
                return Ok(false);
            }
            if existing {
                // Local operator recovery only. It never acts as the recipient
                // or restores permission to read that recipient's inbox.
                let at = now();
                ensure!(at >= selected.at, "clock predates request");
                current
                    .messages
                    .get_mut(id)
                    .unwrap()
                    .acknowledged_at
                    .get_or_insert(at);
            } else {
                current.ack(&msg.to, id, now())?;
            }
            current.promoted.insert(id.to_owned(), job.clone());
            Ok(true)
        },
        || {
            let receipt = queue.publish_reviewed(&job, snapshot, &proof, revision, existing)?;
            report["preview"] = json!(false);
            report["accepted"] = receipt["accepted"].clone();
            report["duplicate"] = receipt["duplicate"].clone();
            report["status"] = json!(if receipt["duplicate"] == true {
                "duplicate"
            } else {
                "queued"
            });
            report["job_status"] = receipt["status"].clone();
            Ok(())
        },
    )?;
    Ok(report)
}

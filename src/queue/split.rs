//! Split a queued job whose request is too large for every allowed route.
//! Children keep a bounded part of the files. A last job runs the original
//! checks on the combined result. The parent stays until that result passes.
use super::*;
use crate::{
    Permissions,
    engine::Engine,
    health, patch,
    spec::InputSizes,
    store::{Record, keep_candidate, lock_run},
};
const PLAN: &str = "split.json";

impl Queue<'_> {
    pub(super) fn note_split(&self, id: &str) {
        self.splits
            .lock()
            .expect("split parents")
            .insert(id.to_owned());
    }

    pub(super) fn split_busy(&self) -> bool {
        let ids: Vec<_> = self
            .splits
            .lock()
            .expect("split parents")
            .iter()
            .cloned()
            .collect();
        !self.unrouted().is_empty() || ids.iter().any(|id| busy(self, id).unwrap_or(false))
    }

    /// Last jobs that no route can hold, and whose checks nobody ran yet.
    pub(super) fn unrouted(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.unrouted.lock().expect("last jobs without a route")
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    children: Vec<String>,
    join: String,
}

struct Cx<'a> {
    queue: &'a Queue<'a>,
    pool: &'a Pool,
    permissions: &'a Permissions,
    live: bool,
}

const MARK: &str = " smaller jobs with the same checks.";
const NOTHING: &str = "the smaller jobs changed nothing together";
const UNPAID: &str = "The smaller jobs have used the budget. Only the original checks still run.";
const SPENT: &str = "the original checks did not pass, and the smaller jobs have used the budget";
const STUCK: &str = "They are done, but the original checks do not pass yet, and all files together \
                     are too large for every allowed route.";

/// A split parent says so on its receipt, so a drain need not open every job.
pub(super) fn marked(entry: &Entry) -> bool {
    entry.why.as_deref().is_some_and(|why| why.contains(MARK))
}

/// Whether a part of a split job can still go on in this shift. One that waits for a limit,
/// a person or a larger route holds no shift open, like any other job.
pub(super) fn busy(queue: &Queue, id: &str) -> Result<bool> {
    let path = queue.path(id).join(PLAN);
    if !path.is_file() || queue.get(id)?.status != Status::Blocked {
        return Ok(false);
    }
    let plan: Plan = read(&path)?;
    let mut waits = false;
    for part in &plan.children {
        match queue.get(part)?.status {
            Status::Queued | Status::Running => return Ok(true),
            status => waits |= !status.finished(),
        }
    }
    if waits || !queue.has_job(&plan.join)? {
        return Ok(!waits);
    }
    // Once that has ended, the next look finishes the whole.
    let join = queue.get(&plan.join)?.status;
    Ok(matches!(join, Status::Queued | Status::Running) || join.finished())
}

/// The job that was split, if this is its last one. That has all the files again, so a split of
/// it would end with such a job too, and so on for as long as somebody pays for it.
fn parent(queue: &Queue, last: &str) -> Option<String> {
    let splits = queue.splits.lock().expect("split parents");
    let own = splits.iter().find(|id| {
        let plan = read::<Plan>(&queue.path(id).join(PLAN));
        plan.is_ok_and(|plan| plan.join == last)
    });
    own.cloned()
}

/// The smaller jobs are only for the job they came from. So they are cancelled and tried again
/// together with it. Says for each what became of it. Somebody has to hold the edit lock.
pub(super) fn control(queue: &Queue, id: &str, retry: bool) -> Result<Map<Value>> {
    let mut told = Map::new();
    let Ok(plan) = read::<Plan>(&queue.path(id).join(PLAN)) else {
        return Ok(told);
    };
    for part in plan.children.into_iter().chain([plan.join]) {
        if !queue.has_job(&part)? {
            continue;
        }
        let now = queue.get(&part)?;
        let meant = if retry {
            now.status == Status::Cancelled && can_return(queue.state, &part)
        } else {
            now.open()
        };
        if meant {
            let now = match queue.control_one(&part, retry) {
                Ok(mut now) if now["cancels"].is_string() => now["cancels"].take(),
                Ok(mut now) => now["status"].take(),
                Err(why) => json!(why.to_string()),
            };
            told.insert(part, now);
        }
    }
    Ok(told)
}

/// The smaller jobs that there are now of a split one.
pub(super) fn known(queue: &Queue, id: &str) -> Result<Vec<String>> {
    let path = queue.path(id).join(PLAN);
    if !path.is_file() {
        return Ok(vec![]);
    }
    let plan: Plan = read(&path)?;
    let all = plan.children.into_iter().chain([plan.join]);
    all.filter_map(|part| match queue.has_job(&part) {
        Ok(true) => Some(Ok(part)),
        Ok(false) => None,
        Err(why) => Some(Err(why)),
    })
    .collect()
}

/// The split job that this name belongs to, also while its last job is still to come.
pub(super) fn owner<'a>(queue: &Queue, id: &'a str) -> Option<&'a str> {
    let mut jobs = id.match_indices('-').map(|(at, _)| &id[..at]);
    jobs.find(|job| {
        let plan = read::<Plan>(&queue.path(job).join(PLAN));
        plan.is_ok_and(|plan| {
            plan.children
                .iter()
                .chain([&plan.join])
                .any(|part| part == id)
        })
    })
}

/// The job that this one is a piece of. An older Spool did not write that beside the piece, only
/// into the plan of the whole job.
pub(super) fn whole_of<'a>(queue: &Queue, entry: &'a Entry) -> Option<&'a str> {
    entry.piece_of().or_else(|| owner(queue, &entry.id))
}

/// What a person said about a job holds for its smaller ones too: its place in line and the
/// notes for its agents. Only `said`, the note that comes right now, can answer what one of them
/// asked. The older ones were there before the question. Somebody has to hold the edit lock.
pub(super) fn pass_on(queue: &Queue, id: &str, said: Option<&str>) -> Result<()> {
    let parts = known(queue, id)?;
    if parts.is_empty() {
        return Ok(());
    }
    let first = queue.get(id)?.first;
    let notes = queue.notes(id)?;
    for part in parts {
        let old = queue.get(&part)?;
        if old.first != first && old.waits() {
            let mut next = old.clone();
            next.first = first;
            queue.save_receipt(&old, &next)?;
        }
        let there = queue.notes(&part).unwrap_or_default();
        for note in &notes {
            let known = there.iter().any(|old| old.text == note.text);
            if !known || said == Some(&*note.text) {
                // One that has ended needs none, and one that has too many keeps those.
                let _ = queue.put_note(&part, note.text.clone());
            }
        }
    }
    Ok(())
}

/// What became of the smaller jobs of a split one, and what each has used.
pub(super) fn parts(queue: &Queue, id: &str) -> Result<Option<Map<Value>>> {
    let mut rows = Map::new();
    for part in known(queue, id)? {
        let now = queue.get(&part)?;
        rows.insert(part, json!({"status":now.status,"units":now.units}));
    }
    Ok((!rows.is_empty()).then_some(rows))
}

/// Keep a split parent off the dispatch path. Finish it when the last job has
/// run the original checks.
pub(super) fn watch(
    queue: &Queue,
    pool: &Pool,
    (permissions, learn): (&Permissions, bool),
    entry: &Entry,
) -> Result<bool> {
    if !marked(entry) || !queue.path(&entry.id).join(PLAN).is_file() {
        return Ok(false);
    }
    let binding = work::job_binding(entry, permissions, learn)?;
    let cx = Cx {
        queue,
        pool,
        permissions,
        live: permissions.live,
    };
    if let Err(error) = advance(&cx, entry, &binding) {
        // It concerns only this job. The others go on.
        hold(queue, entry, &error)?;
    }
    Ok(true)
}

fn hold(queue: &Queue, entry: &Entry, error: &anyhow::Error) -> Result<()> {
    let why = improve::line(&format!("{error:#}"), 600);
    queue.defer(entry, Status::Held, "execution_error", Some(why))?;
    Ok(())
}

/// A split job that was cancelled or tried again goes on with the smaller jobs that it has,
/// whoever has room for all of it by now. Otherwise both would do the work.
pub(super) fn goes_on(queue: &Queue, entry: &Entry) -> Result<bool> {
    if !queue.path(&entry.id).join(PLAN).is_file() {
        return Ok(false);
    }
    let why = format!("Split into{MARK}");
    queue.defer(entry, Status::Blocked, "no_eligible_route", Some(why))?;
    queue.note_split(&entry.id);
    Ok(true)
}

/// Runs the original checks for a last job that no route can hold, or that no call can be paid
/// for any more. If they pass, nobody has to write anything any more. This takes as long as the checks do, so it needs a thread of its own.
pub(super) fn check_without_route(
    queue: &Queue,
    pool: &Pool,
    permissions: &Permissions,
    id: &str,
) -> Result<()> {
    let join = queue.get(id)?;
    if join.status.finished() {
        return Ok(());
    }
    let passed = || -> Result<bool> {
        let snapshot = queue.frozen(&join)?;
        let engine = Engine {
            state: queue.state,
            pool,
            permissions,
            mission: &snapshot.mission,
            files: Default::default(),
            verifier: snapshot.mission.verifier(&queue.path(id))?,
            plans: Default::default(),
        };
        Ok(engine.assess(&snapshot.files)?.passed)
    };
    match passed() {
        Ok(true) => {
            let mut next = join.clone();
            next.set(Status::AlreadyPassing, None);
            next.why = None;
            queue.replace(&join, &next, None, None)?;
        }
        Ok(false) => {
            let Some(split) = parent(queue, id) else {
                return Ok(());
            };
            let split = queue.get(&split)?;
            if join.why.as_deref() == Some(UNPAID) {
                return fail(queue, &split, SPENT);
            }
            let mut next = split.clone();
            let why = split.why.as_deref().unwrap_or_default();
            next.why = Some(format!("{why}\n{STUCK}"));
            queue.replace(&split, &next, None, None)?;
        }
        Err(error) => hold(queue, &join, &error)?,
    }
    Ok(())
}

/// Split only the typed size block. Indivisible input stays blocked.
pub(super) fn begin(
    queue: &Queue,
    pool: &Pool,
    permissions: &Permissions,
    job: (&Mission, &Map<String>, &Entry),
    why: &str,
) -> Result<bool> {
    let (mission, files, entry) = job;
    let cx = Cx {
        queue,
        pool,
        permissions,
        live: permissions.live,
    };
    if crate::engine::compact_input_size(why).is_none() {
        return Ok(false);
    }
    if entry.binding.is_some() || entry.pinned() || queue.path(&entry.id).join(PLAN).is_file() {
        if queue.path(&entry.id).join(PLAN).is_file() {
            if !marked(entry) {
                let mut next = entry.clone();
                next.why = Some(format!(
                    "{why}\nSplit into smaller jobs with the same checks."
                ));
                queue.replace(entry, &next, None, None)?;
                told_before(queue, &next)?;
            }
            queue.note_split(&entry.id);
            return Ok(true);
        }
        return Ok(false);
    }
    if let Some(id) = parent(queue, &entry.id) {
        let split = queue.get(&id)?;
        let why = split.why.as_deref().unwrap_or_default();
        if !split.status.finished() && !why.ends_with(STUCK) {
            queue.unrouted().insert(entry.id.clone());
        }
        return Ok(false);
    }
    let Some(parts) = partition(mission, files, cx.pool, cx.permissions, cx.live)? else {
        return Ok(false);
    };
    let Some(share) = share(&cx, mission, files, &parts)? else {
        return Ok(false);
    };
    let plan = Plan {
        children: (1..=parts.len())
            .map(|n| free_name(queue, &entry.id, &format!("s{n}")))
            .collect::<Result<_>>()?,
        join: free_name(queue, &entry.id, "join")?,
    };
    let root = read::<PathBuf>(&queue.path(&entry.id).join("root.json"))
        .ok()
        .filter(|root| root.is_dir())
        .unwrap_or_else(|| PathBuf::from("."));
    for (id, part) in plan.children.iter().zip(&parts) {
        publish_child(&cx, (mission, files, entry), id, part, share, &root)?;
    }
    save(&queue.path(&entry.id).join(PLAN), &plan)?;
    let mut next = entry.clone();
    next.set(Status::Blocked, Some("no_eligible_route"));
    next.why = Some(format!(
        "{why}\nSplit into {} smaller jobs with the same checks.",
        parts.len()
    ));
    queue.replace(entry, &next, None, None)?;
    queue.note_split(&entry.id);
    told_before(queue, &next)?;
    Ok(true)
}

/// Tells the smaller jobs what a person said before there were any.
fn told_before(queue: &Queue, entry: &Entry) -> Result<()> {
    let told = {
        let _lock = queue.edit()?;
        pass_on(queue, &entry.id, None)
    };
    // It concerns only this job. The others go on.
    told.or_else(|error| hold(queue, entry, &error))
}

fn advance(cx: &Cx, parent: &Entry, binding: &str) -> Result<()> {
    let queue = cx.queue;
    let plan: Plan = read(&queue.path(&parent.id).join(PLAN))?;
    let mut changed = false;
    for id in &plan.children {
        let child = queue.get(id)?;
        if child.status == Status::Verified || child.status == Status::AlreadyPassing {
            changed |= child.status == Status::Verified;
            continue;
        }
        if child.status == Status::Failed && unchanged(queue, &child) {
            // Not every file of a job needs a change. The checks of the whole decide.
            let mut next = child.clone();
            next.set(Status::AlreadyPassing, None);
            next.why = Some(format!(
                "Its agent changed nothing here. The checks of {} say whether that is right.",
                parent.id
            ));
            queue.replace(&child, &next, None, None)?;
            continue;
        }
        if child.status.finished() {
            fail(queue, parent, "a smaller job did not finish")?;
        }
        return Ok(());
    }
    if !changed {
        return fail(queue, parent, NOTHING);
    }
    if !queue.has_job(&plan.join)? {
        publish_join(queue, cx.pool, parent, &plan)?;
        return Ok(());
    }
    match queue.get(&plan.join)?.status {
        Status::Verified | Status::AlreadyPassing => finish(cx, parent, &plan, binding),
        status if status.finished() => fail(queue, parent, "the original checks did not pass"),
        _ => Ok(()),
    }
}

/// Whether its agent answered, and with nothing that changes a file. That can have been the last
/// call that its budget paid for, although another agent could have tried too.
fn unchanged(queue: &Queue, child: &Entry) -> bool {
    let last = |rec: &Record| {
        let events = rec.events.iter().rev();
        let mut ends = events.filter_map(|e| e["event"].as_str().filter(|e| *e != "joined"));
        match ends.next()? {
            "no_valid_edit" => Some(()),
            "budget_exhausted" => ends
                .next()
                .filter(|e| matches!(*e, "edit_rejected" | "proposal_rejected"))
                .map(|_| ()),
            _ => None,
        }
    };
    queue.record(child).as_ref().and_then(last).is_some()
}

fn fail(queue: &Queue, parent: &Entry, why: &str) -> Result<()> {
    if parent.status.finished() {
        return Ok(());
    }
    queue.defer(parent, Status::Failed, "split_failed", Some(why.into()))?;
    let _lock = queue.edit()?;
    control(queue, &parent.id, false)?;
    Ok(())
}

fn finish(cx: &Cx, parent: &Entry, plan: &Plan, binding: &str) -> Result<()> {
    let queue = cx.queue;
    if parent.status == Status::Verified {
        return Ok(());
    }
    let snapshot = queue.frozen(parent)?;
    let after = combined(queue, parent, plan)?;
    if after == snapshot.files {
        return fail(queue, parent, NOTHING);
    }
    // The last job has run the original checks on these very files, so they are not run again.
    let sha = hash(&after)?;
    let dir = run_dir(queue.state, &parent.run)?;
    fs::create_dir_all(&dir)?;
    let _guard = lock_run(&dir)?;
    // One that ends early, as a shift that was killed leaves it, is written again.
    let whole = |rec: Record| rec.events.last().is_some_and(|e| e["event"] == "check");
    if !read(&dir.join("record.json")).is_ok_and(whole) {
        let mut rec = Record {
            batch_sha256: Some(binding.into()),
            id: parent.run.clone(),
            input_sha256: parent.identity.input_sha256.clone(),
            pool_sha256: parent.identity.pool_sha256.clone(),
            policy_sha256: hash(&"split-v1")?,
            action: "split".into(),
            live: cx.permissions.live,
            status: "verified".into(),
            // Its smaller jobs have what they used. Nobody was asked in this run.
            units: 0,
            events: vec![],
            candidate_sha256: Some(sha.clone()),
            replies: Map::new(),
            hint_ids: Default::default(),
            looked: Default::default(),
        };
        // Saved with the last event alone, so nobody finds it without the files.
        rec.note(
            "plan",
            json!({"action":"split","why":"smaller jobs with the same checks",
                "family":snapshot.mission.family,
                "pool_sha256":rec.pool_sha256,"input_sha256":rec.input_sha256}),
        );
        rec.note(
            "baseline",
            json!({"passed":false,"snapshot_sha256":hash(&snapshot.files)?}),
        );
        let mut edits = Map::new();
        for name in &snapshot.mission.writable {
            if snapshot.files.get(name) != after.get(name) {
                edits.insert(name.clone(), after[name].clone());
            }
        }
        rec.replies.insert(
            "1-writer-split".into(),
            Reply {
                brief: "combined result of the smaller jobs".into(),
                edits,
                tokens: None,
            },
        );
        keep_candidate(&dir, &snapshot.mission, &after)?;
        let (added, removed) = crate::engine::lines(&snapshot.files, &after);
        rec.event(
            &dir,
            "check",
            json!({"step":1,"passed":true,"changed":true,"snapshot_sha256":sha,
                "added":added,"removed":removed}),
        )?;
    }
    let join = queue.get(&plan.join)?;
    let mut next = parent.clone();
    next.set(Status::Verified, None);
    next.binding = Some(binding.into());
    next.candidate_sha256 = Some(sha);
    next.units = 0;
    next.action = join.action.or(Some("split".into()));
    next.writer = join.writer;
    next.why = None;
    queue.replace(parent, &next, None, None)?;
    Ok(())
}

fn combined(queue: &Queue, parent: &Entry, plan: &Plan) -> Result<Map<String>> {
    let mut files = queue.frozen(parent)?.files;
    for id in &plan.children {
        let child = queue.get(id)?;
        if child.status == Status::Verified {
            let (_, after) = patch::verified(
                queue.state,
                &queue.path(id).join("mission.json"),
                &child.run,
            )?;
            files.extend(after);
        } else {
            files.extend(queue.frozen(&child)?.files);
        }
    }
    let join = queue.get(&plan.join)?;
    if join.status == Status::Verified {
        let (_, after) = patch::verified(
            queue.state,
            &queue.path(&plan.join).join("mission.json"),
            &join.run,
        )?;
        Ok(after)
    } else {
        Ok(queue.frozen(&join)?.files)
    }
}

fn publish_child(
    cx: &Cx,
    (mission, files, entry): (&Mission, &Map<String>, &Entry),
    id: &str,
    part: &Part,
    share: u32,
    root: &Path,
) -> Result<()> {
    let queue = cx.queue;
    if queue.has_job(id)? {
        return Ok(());
    }
    let mut child = mission.clone();
    child.root = ".".into();
    child.files = part.files.clone();
    child.writable = part.writable.clone();
    child.budget = share;
    child.verify = changed_verify(&part.writable, files)?;
    child.verify_files.clear();
    child.guards.clear();
    child.verify_hints.clear();
    child.verify_failure_line = None;
    let stage = tempfile::tempdir()?;
    let mut body = Map::new();
    for name in &part.files {
        body.insert(name.clone(), files[name].clone());
    }
    materialize(stage.path(), &body)?;
    let mut snapshot = Snapshot::frozen(child, stage.path(), cx.pool)?;
    snapshot.root = root.to_path_buf();
    be_piece(queue, &mut snapshot, entry, false)?;
    queue.publish(id.into(), entry.priority, snapshot)?;
    Ok(())
}

fn publish_join(queue: &Queue, pool: &Pool, parent: &Entry, plan: &Plan) -> Result<()> {
    let snapshot = queue.frozen(parent)?;
    let files = {
        let mut files = snapshot.files.clone();
        for id in &plan.children {
            let child = queue.get(id)?;
            if child.status == Status::Verified {
                let (_, after) = patch::verified(
                    queue.state,
                    &queue.path(id).join("mission.json"),
                    &child.run,
                )?;
                files.extend(after);
            }
        }
        files
    };
    let mut mission = snapshot.mission.clone();
    mission.root = ".".into();
    // Nothing at all is no budget. `unpaid` sees to it that no agent is asked then.
    mission.budget = left(queue, &parent.id, mission.budget)?.max(1);
    let stage = tempfile::tempdir()?;
    materialize(stage.path(), &files)?;
    // Keep the original checks and the original capability requirements.
    let mut frozen = Snapshot::frozen(mission, stage.path(), pool)?;
    frozen.root = snapshot.root;
    be_piece(queue, &mut frozen, parent, true)?;
    queue.publish(plan.join.clone(), parent.priority, frozen)?;
    let _lock = queue.edit()?;
    pass_on(queue, &parent.id, None)
}

/// Says of what it is a piece, and what its agent should do differently than an earlier job.
fn be_piece(queue: &Queue, snapshot: &mut Snapshot, whole: &Entry, last: bool) -> Result<()> {
    snapshot.identity.piece = Some(Piece {
        of: whole.id.clone(),
        last,
    });
    if let Some(sha) = &whole.identity.revision_sha256 {
        let revision = read(&queue.path(&whole.id).join("revision.json"))?;
        ensure!(hash(&revision)? == *sha, "changed revision");
        snapshot.identity.revision_sha256 = Some(sha.clone());
        snapshot.mission.revision = Some(revision);
    }
    Ok(())
}

fn changed_verify(writable: &[String], files: &Map<String>) -> Result<Vec<String>> {
    let mut checks = Vec::new();
    for name in writable {
        checks.push(format!(
            "hashlib.sha256(pathlib.Path({}).read_bytes()).hexdigest()!={}",
            serde_json::to_string(name)?,
            serde_json::to_string(&digest(files[name].as_bytes()))?
        ));
    }
    Ok(vec![
        "python3".into(),
        "-c".into(),
        format!(
            "import hashlib,pathlib,sys; sys.exit(0 if ({}) else 1)",
            checks.join(" or ")
        ),
    ])
}

/// What each smaller job may spend, so that all of them together stay within the budget of the
/// whole. The last job gets what they leave. None if it does not pay for one call each.
fn share(cx: &Cx, mission: &Mission, files: &Map<String>, parts: &[Part]) -> Result<Option<u32>> {
    let mut mission = mission.clone();
    mission.budget /= u32::try_from(parts.len())?;
    for part in parts {
        if !part_fits(
            &mission,
            files,
            &part.files,
            cx.pool,
            cx.permissions,
            cx.live,
        )? {
            return Ok(None);
        }
    }
    Ok(Some(mission.budget))
}

/// Why a job that could be split is not.
pub(super) fn too_poor(
    pool: &Pool,
    permissions: &Permissions,
    queue: &Queue,
    (mission, files): (&Mission, &Map<String>),
    entry: &Entry,
) -> Result<Option<String>> {
    if entry.piece_of().is_some() || queue.path(&entry.id).join(PLAN).is_file() {
        return Ok(None);
    }
    let live = permissions.live;
    let Some(parts) = partition(mission, files, pool, permissions, live)? else {
        return Ok(None);
    };
    let cx = Cx {
        queue,
        pool,
        permissions,
        live,
    };
    let enough = share(&cx, mission, files, &parts)?.is_some();
    Ok((!enough).then(|| {
        format!(
            "Its budget of {} does not pay for {} smaller jobs.",
            mission.budget,
            parts.len()
        )
    }))
}

/// What the smaller jobs left of the budget of the whole.
fn left(queue: &Queue, parent: &str, budget: u32) -> Result<u32> {
    let plan: Plan = read(&queue.path(parent).join(PLAN))?;
    let mut spent = 0;
    for id in &plan.children {
        spent += queue.get(id)?.counted();
    }
    Ok(budget.saturating_sub(spent.try_into()?))
}

/// Whether this is a last job that no call can be paid for any more. Its checks can still pass.
pub(super) fn unpaid(
    queue: &Queue,
    pool: &Pool,
    permissions: &Permissions,
    (mission, files): (&Mission, &Map<String>),
    entry: &Entry,
) -> Result<bool> {
    let Some(piece) = entry.identity.piece.as_ref().filter(|piece| piece.last) else {
        return Ok(false);
    };
    let whole: Mission = read(&queue.path(&piece.of).join("mission.json"))?;
    let fits = |budget| {
        let mut mission = mission.clone();
        mission.budget = budget;
        fits(&mission, files, pool, permissions, permissions.live)
    };
    if !fits(whole.budget)? || fits(left(queue, &piece.of, whole.budget)?)? {
        return Ok(false);
    }
    queue.defer(
        entry,
        Status::Blocked,
        "no_eligible_route",
        Some(UNPAID.into()),
    )?;
    queue.unrouted().insert(entry.id.clone());
    Ok(true)
}

struct Part {
    files: Vec<String>,
    writable: Vec<String>,
}

fn partition(
    mission: &Mission,
    files: &Map<String>,
    pool: &Pool,
    permissions: &Permissions,
    live: bool,
) -> Result<Option<Vec<Part>>> {
    if mission.files.len() < 2 || fits(mission, files, pool, permissions, live)? {
        return Ok(None);
    }
    let reads: Vec<String> = mission
        .files
        .iter()
        .filter(|name| !mission.writable.contains(name))
        .cloned()
        .collect();
    let writes: Vec<String> = mission
        .files
        .iter()
        .filter(|name| mission.writable.contains(name))
        .cloned()
        .collect();
    if writes.is_empty() {
        return Ok(None);
    }
    let with_reads = |writable: &[String]| {
        let mut names = writable.to_vec();
        names.extend(reads.iter().cloned());
        names.sort_by_key(|name| {
            mission
                .files
                .iter()
                .position(|file| file == name)
                .unwrap_or(usize::MAX)
        });
        names
    };
    let fits_part = |writable: &[String]| {
        part_fits(
            mission,
            files,
            &with_reads(writable),
            pool,
            permissions,
            live,
        )
    };
    let mut parts = Vec::new();
    let mut current = Vec::new();
    for name in &writes {
        let mut trial = current.clone();
        trial.push(name.clone());
        if current.is_empty() || fits_part(&trial)? {
            current = trial;
            continue;
        }
        if current.is_empty() || !fits_part(&current)? {
            return Ok(None);
        }
        parts.push(Part {
            files: with_reads(&current),
            writable: current,
        });
        current = vec![name.clone()];
        if !fits_part(&current)? {
            return Ok(None);
        }
    }
    if current.is_empty() || !fits_part(&current)? {
        return Ok(None);
    }
    parts.push(Part {
        files: with_reads(&current),
        writable: current,
    });
    if parts.len() < 2 {
        return Ok(None);
    }
    Ok(Some(parts))
}

fn part_fits(
    mission: &Mission,
    files: &Map<String>,
    names: &[String],
    pool: &Pool,
    permissions: &Permissions,
    live: bool,
) -> Result<bool> {
    let mut part = mission.clone();
    part.files = names.to_vec();
    part.writable = names
        .iter()
        .filter(|name| mission.writable.contains(name))
        .cloned()
        .collect();
    if part.writable.is_empty() {
        // Size the slice even before a writable file joins it.
        part.writable = names.to_vec();
    }
    let mut body = Map::new();
    for name in names {
        body.insert(name.clone(), files[name].clone());
    }
    fits(&part, &body, pool, permissions, live)
}

fn fits(
    mission: &Mission,
    files: &Map<String>,
    pool: &Pool,
    permissions: &Permissions,
    live: bool,
) -> Result<bool> {
    let sizes = InputSizes::minimum(mission, files)?;
    let budget = u64::from(mission.budget);
    for action in pool.actions.values() {
        if action.units(pool) > budget
            || !mission.permits(&action.writer, &pool.resources[&action.writer])
        {
            continue;
        }
        if action
            .readers
            .iter()
            .any(|key| !mission.permits(key, &pool.resources[key]))
        {
            continue;
        }
        let allowed = |key: &String, bytes| {
            let r = &pool.resources[key];
            r.input_limit() >= bytes
                && health::authorize(pool, permissions, key).is_ok()
                && (!live || r.probe)
        };
        if allowed(&action.writer, sizes.writer)
            && action.readers.iter().all(|key| allowed(key, sizes.reader))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A name for a piece that no other job has. A shift that was killed here goes on with the
/// pieces that it made.
fn free_name(queue: &Queue, parent: &str, tag: &str) -> Result<String> {
    for n in 1.. {
        let id = match n {
            1 => name(parent, tag),
            n => name(parent, &format!("{tag}-{n}")),
        };
        if !queue.has_job(&id)? || queue.get(&id)?.piece_of() == Some(parent) {
            return Ok(id);
        }
    }
    unreachable!("there is always one more number")
}

fn name(parent: &str, tag: &str) -> String {
    let id = format!("{parent}-{tag}");
    if validate_id(&id).is_ok() {
        id
    } else {
        format!("{}-{tag}", &digest(parent.as_bytes())[..16])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mission(files: &[&str]) -> Mission {
        serde_json::from_value(json!({
            "version":1,"family":"repair","goal":"Fix both files.","root":".",
            "files":files,"writable":files,"verify":["true"],"budget":2,"timeout_ms":2000
        }))
        .unwrap()
    }

    fn pool(limit: usize) -> Pool {
        serde_json::from_value(json!({
            "version":1,"default":"a",
            "resources":{"a":{"group":"g","command":["unused"],"units":1,"context_bytes":limit}},
            "groups":{"g":{"slots":1,"limit":10,"billing":"local"}},
            "actions":{"a":{"writer":"a"}}
        }))
        .unwrap()
    }

    fn pad(mission: &Mission, names: &[&str], target: usize) -> Map<String> {
        let mut files = Map::new();
        for name in names {
            files.insert((*name).into(), "x".into());
        }
        let mut n = 0usize;
        loop {
            let size = InputSizes::minimum(mission, &files).unwrap().writer;
            if size == target {
                return files;
            }
            assert!(size < target, "overhead {size} already exceeds {target}");
            let room = target - size;
            let key = names[n % names.len()];
            let add = (room / names.len()).max(1);
            files.get_mut(key).unwrap().push_str(&"x".repeat(add));
            n += 1;
        }
    }

    #[test]
    fn oversized_request_of_426911_bytes_splits_under_393216() {
        let m = mission(&["a", "b"]);
        let files = pad(&m, &["a", "b"], 426_911);
        assert_eq!(InputSizes::minimum(&m, &files).unwrap().writer, 426_911);
        let pool = pool(393_216);
        let parts = partition(&m, &files, &pool, &Permissions::default(), false)
            .unwrap()
            .expect("two files can split");
        assert!(parts.len() >= 2);
        for part in &parts {
            let mut body = Map::new();
            for name in &part.files {
                body.insert(name.clone(), files[name].clone());
            }
            let mut child = m.clone();
            child.files = part.files.clone();
            child.writable = part.writable.clone();
            let size = InputSizes::minimum(&child, &body).unwrap();
            assert!(size.writer <= 393_216, "{}", size.writer);
        }
        assert_eq!(m.verify, vec!["true".to_string()]);
    }

    #[test]
    fn one_indivisible_file_does_not_split() {
        let m = mission(&["a"]);
        let files = pad(&m, &["a"], 426_911);
        let pool = pool(393_216);
        assert!(
            partition(&m, &files, &pool, &Permissions::default(), false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_read_only_tail_still_splits_under_the_limit() {
        let mut m = mission(&[
            "src/queue/improve/ship.rs",
            "tests/improve.rs",
            "src/queue/improve.rs",
        ]);
        m.writable = vec![
            "src/queue/improve/ship.rs".into(),
            "tests/improve.rs".into(),
        ];
        let files = pad(
            &m,
            &[
                "src/queue/improve/ship.rs",
                "tests/improve.rs",
                "src/queue/improve.rs",
            ],
            426_911,
        );
        let pool = pool(393_216);
        let parts = partition(&m, &files, &pool, &Permissions::default(), false)
            .unwrap()
            .expect("writable files can split while the read-only file rides along");
        assert!(parts.len() >= 2);
        for part in &parts {
            assert!(!part.writable.is_empty());
            assert!(part.files.contains(&"src/queue/improve.rs".into()));
            let mut body = Map::new();
            for name in &part.files {
                body.insert(name.clone(), files[name].clone());
            }
            let mut child = m.clone();
            child.files = part.files.clone();
            child.writable = part.writable.clone();
            let size = InputSizes::minimum(&child, &body).unwrap();
            assert!(size.writer <= 393_216, "{}", size.writer);
        }
        assert_eq!(m.verify, vec!["true".to_string()]);
    }
}

//! Only the current child of a pinned plan can run. Promotion history is
//! authoritative after a crash between publication and a progress update.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
enum State {
    #[default]
    Queued,
    Waiting,
    Verified,
    AlreadyPassing,
    BudgetExhausted,
    NoMatchingAction,
    Stopped,
    Cancelled,
    Invalid,
}

/// Why a step that nobody had begun was taken back.
const CLOSED: &str = "plan_closed";

/// How long a plan waits after a check or a file that could not be read, in seconds. The
/// last one holds for all that come after it.
const PAUSES: [u64; 3] = [60, 600, 3600];

#[derive(Serialize, Deserialize, Default)]
struct Progress {
    status: State,
    passed: Option<usize>,
    promotions: Vec<String>,
    units: u64,
    promoted_units: Option<u64>,
    job: Option<String>,
    /// It ended because of what a job made, and not because a file changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    broken: bool,
    /// The job that somebody made in place of that one after it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instead: Option<String>,
    /// How often in a row it could not go on, and when it is tried again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<(usize, u64)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    id: String,
    plan: PathBuf,
    plan_sha256: String,
    pool_sha256: String,
    budget: u32,
    checks: usize,
    progress: Progress,
}

fn registered_dir(q: &Queue) -> Result<PathBuf> {
    let dir = q.dir.join("registered");
    match dir.symlink_metadata() {
        Ok(meta) => ensure!(meta.is_dir(), "invalid plan registration directory"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(dir)
}

fn path(q: &Queue, id: &str) -> Result<PathBuf> {
    validate_id(id)?;
    ensure!(id.len() <= 80, "plan ID exceeds 80 characters");
    Ok(registered_dir(q)?.join(format!("{id}.json")))
}
fn ticket(q: &Queue, id: &str) -> Result<Ticket> {
    let file = path(q, id)?;
    ensure!(
        file.symlink_metadata()?.is_file(),
        "invalid plan registration"
    );
    let item: Ticket = read(&file)?;
    // The file names a job to look up. Never follow it to another plan's work.
    let owned = |job: &String| (0..item.checks.min(32)).any(|n| *job == key(&item.id, n));
    ensure!(
        item.id == id && item.progress.job.as_ref().is_none_or(owned),
        "plan registration changed"
    );
    Ok(item)
}

impl Ticket {
    fn active(&self) -> bool {
        matches!(self.progress.status, State::Queued | State::Waiting)
    }

    fn closed(&self) -> bool {
        matches!(self.progress.status, State::Cancelled | State::Invalid)
    }

    /// The job that decides whether it goes on.
    fn waits_for(&self) -> Option<&String> {
        self.progress
            .instead
            .as_ref()
            .or(self.progress.job.as_ref())
    }

    /// Whether nothing can happen to it any more. A plan that stopped goes on when its job
    /// does, and a held job can be tried again or get its answer at any time.
    fn over(&self, q: &Queue) -> bool {
        let job = || q.get(self.waits_for()?).ok();
        let goes_on =
            |e: Entry| matches!(e.status, Status::Held | Status::Verified) || e.resumable();
        let stopped = self.progress.status == State::Stopped;
        !self.active() && !self.closed() && !(stopped && job().is_some_and(goes_on))
    }

    fn report(&self) -> Value {
        let p = &self.progress;
        let mut report = json!({
            "version":1,"id":self.id,"plan_sha256":self.plan_sha256,
            "checks":self.checks,"budget":self.budget,"status":p.status,
            "passed":p.passed,"promotions":p.promotions,"units":p.units,"job":p.job,
        });
        if let Some(instead) = &p.instead {
            report["instead"] = json!(instead);
        }
        if let Some((failed, again_at)) = p.failed.filter(|_| !self.closed()) {
            report["failed"] = json!(failed);
            report["again_at"] = json!(again_at);
        }
        report
    }

    /// What changed since it began, if it waits until that is as it was. `pool` is the
    /// fingerprint of the one that is there now.
    fn changed(&self, q: &Queue, pool: Option<&str>) -> Option<Vec<String>> {
        if self.progress.status == State::Invalid {
            return read(&changed_path(q, &self.id)).ok();
        }
        // No shift begins a step of it with another pool, and nobody writes that down.
        let other = pool.is_some_and(|pool| pool != self.pool_sha256);
        (other && !self.closed() && !self.over(q)).then(|| vec![POOL.into()])
    }

    /// The same, with why it waits if something changed.
    fn told(&self, q: &Queue, pool: Option<&str>) -> Value {
        let mut row = self.report();
        if let Some(changed) = self.changed(q, pool) {
            row["why"] = json!(why_changed(&changed));
            row["changed"] = json!(changed);
        }
        row
    }

    /// It could not go on now. That says nothing about the plan, so it is tried again.
    fn postpone(&mut self) {
        let failed = self.progress.failed.map_or(0, |(failed, _)| failed);
        let pause = PAUSES[failed.min(PAUSES.len() - 1)];
        self.progress.failed = Some((failed + 1, now() + pause));
    }

    /// Whether it could not go on a moment ago, and is not tried again yet.
    fn rests(&self) -> bool {
        let again_at = self.progress.failed.map(|(_, again_at)| again_at);
        again_at.is_some_and(|at| at > now())
    }

    fn ready(&self, q: &Queue) -> bool {
        let p = &self.progress;
        if self.rests() {
            return false;
        }
        match p.status {
            State::Queued => true,
            State::Waiting | State::Stopped => {
                // Infrastructure holds can be explicitly retried. Never spin on a
                // blocked or uncertain child, or repeat a failed generation.
                let Some(job) = self.waits_for() else {
                    return true;
                };
                match q.get(job) {
                    Ok(e) => {
                        e.status == Status::Verified
                            || (p.status == State::Waiting && !e.resumable())
                    }
                    Err(_) => true,
                }
            }
            _ => false,
        }
    }
}

/// Folders of their own, since what stands beside the history of a plan goes to a standby. That
/// can go on without these.
const INPUTS: &str = "plan-inputs";
const CHANGED: &str = "plan-changed";

/// How a person knows the pool among the names of what changed.
const POOL: &str = "the pool";

/// What a plan was approved with.
fn inputs_path(q: &Queue, id: &str) -> PathBuf {
    q.dir.join(INPUTS).join(id)
}

/// The names of what is different now, for a plan that waits until it is as it was. A plan that
/// is over for another reason has none.
fn changed_path(q: &Queue, id: &str) -> PathBuf {
    q.dir.join(CHANGED).join(id)
}

fn keep_changed(q: &Queue, t: &Ticket, suite: Result<Suite>) -> Result<()> {
    let file = changed_path(q, &t.id);
    let known: Option<Vec<String>> = read(&file).ok();
    // Without all of its files, or from an older Spool, nobody knows which one it is.
    let old: Map<String> = read(&inputs_path(q, &t.id)).unwrap_or_default();
    let pool = suite.as_ref().ok().map(|suite| suite.pool_sha256.clone());
    let now = suite.and_then(|suite| suite.inputs()).unwrap_or_default();
    let mut names: Vec<_> = if now.is_empty() || old.is_empty() {
        known.clone().unwrap_or_default()
    } else {
        let names = old.keys().chain(now.keys()).collect::<BTreeSet<_>>();
        let other = names
            .into_iter()
            .filter(|name| old.get(*name) != now.get(*name));
        other.cloned().collect()
    };
    if let Some(pool) = pool {
        names.retain(|name| name != POOL);
        names.extend((pool != t.pool_sha256).then(|| POOL.to_owned()));
    }
    if known.as_ref() != Some(&names) {
        fs::create_dir_all(file.parent().expect("a file in a folder"))?;
        save(&file, &names)?;
    }
    Ok(())
}

/// Why a plan waits, if a file of it or the pool changed.
pub(super) fn waits(q: &Queue, id: &str, pool: &str) -> Option<String> {
    let changed = ticket(q, id).ok()?.changed(q, Some(pool))?;
    Some(why_changed(&changed))
}

fn why_changed(names: &[String]) -> String {
    let what = match names {
        [] => "One of its files".to_owned(),
        [one] => one.clone(),
        [some @ .., last] => format!("{} and {last}", some.join(", ")),
    };
    // Only the name of a file begins as somebody wrote it.
    let what = match what.strip_prefix("the ") {
        Some(rest) => format!("The {rest}"),
        None => what,
    };
    format!(
        "{what} changed since the plan began. It goes on once that is as it was, and no agent \
         works for it before. To keep the change, land the steps that passed and give the rest \
         to a new plan"
    )
}

/// Goes on with a plan whose files are as they were again. The caller holds no lock.
fn go_on(q: &Queue, pool: &Pool, id: &str) -> Result<bool> {
    let file = changed_path(q, id);
    let waits = |t: &Ticket| t.progress.status == State::Invalid && file.exists();
    let Some(t) = ticket(q, id).ok().filter(waits) else {
        let _ = fs::remove_file(file);
        return Ok(false);
    };
    let suite = Suite::load(&t.plan, pool);
    if !matches!(&suite, Ok(suite) if suite.fingerprint == t.plan_sha256) {
        // By now it can be another file.
        keep_changed(q, &t, suite)?;
        return Ok(false);
    }
    let _edit = q.edit()?;
    let Some(mut t) = ticket(q, id).ok().filter(waits) else {
        return Ok(false);
    };
    for n in 0..t.checks.min(32) {
        let job = key(id, n);
        let back = |e: Entry| {
            e.plan.as_deref() == Some(id)
                && e.status == Status::Cancelled
                && e.reason.as_deref() == Some(CLOSED)
                && can_return(q.state, &e.id)
        };
        if q.get(&job).is_ok_and(back) {
            q.control_one(&job, true)?;
        }
    }
    // The last step has to stand again before the plan does.
    t.progress.status = match t.progress.job {
        Some(_) => State::Waiting,
        None => State::Queued,
    };
    save(&path(q, id)?, &t)?;
    expect(q, [id].into_iter())?;
    fs::remove_file(file)?;
    Ok(true)
}

/// A job that somebody made of one that failed takes the place of that one in its plan.
pub(in crate::queue) fn instead(q: &Queue, made: &Entry) -> Result<()> {
    let step = super::land::replaced(q, made).find(|old| old.plan.is_some());
    let Some(step) = step else { return Ok(()) };
    let id = step.plan.as_deref().expect("a step of a plan");
    let _edit = q.edit()?;
    let Ok(mut t) = ticket(q, id) else {
        return Ok(());
    };
    // It can have failed just now, so that the plan has not heard of it yet.
    if matches!(t.progress.status, State::Waiting | State::Stopped)
        && t.progress.job.as_ref() == Some(&step.id)
    {
        t.progress.instead = Some(made.id.clone());
        save(&path(q, id)?, &t)?;
        expect(q, [id].into_iter())?;
    }
    Ok(())
}

pub(super) fn authorized(p: &Producer) -> Result<bool> {
    // Only an absent registration leaves the work unowned. An unreadable one fails below.
    if !p.opts.enqueue
        && path(p.queue, &p.opts.id)?
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(true);
    }
    let t = ticket(p.queue, &p.opts.id)?;
    Ok(t.plan_sha256 == p.suite.fingerprint
        && (if p.opts.enqueue {
            t.progress.status != State::Cancelled
        } else {
            p.opts.patch && t.progress.status == State::Verified
        }))
}

/// Whether the queue brought this plan to its end, with whatever files it had then.
pub(super) fn passed(p: &Producer) -> bool {
    ticket(p.queue, &p.opts.id).is_ok_and(|t| t.progress.status == State::Verified)
}

pub(super) fn register(p: &Producer) -> Result<Value> {
    let q = p.queue;
    let id = &p.opts.id;
    let dest = path(q, id)?;
    let reply = |t: &Ticket, duplicate| -> Result<Value> {
        ensure!(
            t.plan_sha256 == p.suite.fingerprint,
            "plan ID belongs to different inputs; restore them or choose a different --id"
        );
        let mut result = t.report();
        result["duplicate"] = json!(duplicate);
        Ok(result)
    };
    if dest.symlink_metadata().is_ok() {
        go_on(q, p.pool, id)?;
        return reply(&ticket(q, id)?, true);
    }
    // Serialize the transition from manual production to automatic work.
    let _plan = lock(&p.checkpoint.with_extension("lock"))?;
    let mut promoted = 0;
    if p.checkpoint.try_exists()? {
        let history: History = read(&p.checkpoint)?;
        promoted = history.promotions.len();
        ensure!(
            history.pending.is_none(),
            "finish pending manual work first"
        );
        ensure!(
            history.fingerprint == p.suite.fingerprint,
            "plan ID already used"
        );
    }
    let item = Ticket {
        id: id.clone(),
        plan: p.opts.plan.canonicalize()?,
        plan_sha256: p.suite.fingerprint.clone(),
        pool_sha256: p.suite.pool_sha256.clone(),
        budget: p.suite.plan.budget,
        checks: p.suite.missions.len(),
        progress: Progress::default(),
    };
    p.unchanged()?;
    let inputs = p.suite.inputs()?;
    let _edit = q.edit()?;
    if dest.symlink_metadata().is_ok() {
        return reply(&ticket(q, id)?, true);
    }
    // A manual producer may have crashed after publishing its next job
    // but before recording it. Never adopt a job without a plan binding.
    for index in promoted..item.checks {
        let job = key(id, index);
        ensure!(
            entry_missing(&q.path(&job))?,
            "unrecorded job {} blocks registration; register again with a different --id",
            job
        );
    }
    if !is_real_dir(&open_dir(q)?)? {
        rebuild_open(q)?;
    }
    let marker = open_path(q, id)?;
    if let Ok(meta) = marker.symlink_metadata() {
        ensure!(meta.is_file(), "plan registration changed");
    }
    fs::write(&marker, b"")?;
    fs::create_dir_all(q.dir.join(INPUTS))?;
    save(&inputs_path(q, id), &inputs)?;
    save(&dest, &item)?;
    reply(&item, false)
}

pub(in crate::queue) fn cancel(q: &Queue, id: &str) -> Result<Value> {
    let _edit = q.edit()?;
    ensure!(
        path(q, id)?.symlink_metadata().is_ok(),
        "there is no plan called {id}. `spool queue status` lists them"
    );
    let mut t = match ticket(q, id) {
        Ok(t) => t,
        // A damaged registration publishes nothing, but a begun child could go on.
        Err(_) if path(q, id)?.symlink_metadata().is_ok() => {
            if cancel_children(q, id, 32)? {
                close_open(q, id)?;
            }
            return Ok(json!({"version":1,"id":id,"status":State::Invalid}));
        }
        Err(e) => return Err(e),
    };
    ensure!(
        !t.over(q),
        "{id} has ended already. `spool queue status` says how"
    );
    // One that waits for a file does not go on either once that is as it was.
    let waits = changed_path(q, id);
    if !t.closed() || t.progress.status == State::Invalid && waits.exists() {
        t.progress.status = State::Cancelled;
        save(&path(q, id)?, &t)?;
        let _ = fs::remove_file(waits);
    }
    // A crash after that save can leave children, so always finish them.
    if cancel_children(q, id, t.checks)? {
        close_open(q, id)?;
    }
    // A job that somebody made in place of a step that failed has a name of its own. Nobody
    // needs what it would make once the plan is gone.
    if t.progress.status == State::Cancelled && t.progress.instead.is_some() {
        for made in q.entries()?.0.iter().filter(|made| made.open()) {
            if super::land::replaced(q, made).any(|old| t.progress.job.as_ref() == Some(&old.id)) {
                cancel_child(q, made)?;
            }
        }
    }
    Ok(t.report())
}

fn cancel_children(q: &Queue, id: &str, checks: usize) -> Result<bool> {
    let mut all_closed = true;
    // Publication can precede a progress update. Bound the search by the plan length.
    for n in 0..checks.min(32) {
        let job = key(id, n);
        if entry_missing(&q.path(&job))? {
            break;
        }
        match q.get(&job) {
            Ok(e) if e.plan.as_deref() == Some(id) => {
                all_closed &= cancel_child(q, &e)?;
            }
            Ok(_) => {}
            Err(_) => all_closed = false,
        }
    }
    Ok(all_closed)
}

fn rebuild_open(q: &Queue) -> Result<()> {
    // Index every earlier plan too, and publish the index only once it is whole.
    // A symlink here points at another directory; replace the link, not its target.
    let open = open_dir(q)?;
    let next = open.with_extension("next");
    if let Ok(meta) = next.symlink_metadata() {
        if meta.is_dir() {
            fs::remove_dir_all(&next)?;
        } else {
            fs::remove_file(&next)?;
        }
    }
    fs::create_dir_all(&next)?;
    for earlier in ids(q)? {
        if ticket(q, &earlier).map_or(true, |t| !t.over(q)) {
            fs::write(next.join(earlier), b"")?;
        }
    }
    if open.symlink_metadata().is_ok() {
        fs::remove_file(&open)?;
    }
    fs::rename(next, &open)?;
    Ok(())
}

fn ids(q: &Queue) -> Result<BTreeSet<String>> {
    let dir = registered_dir(q)?;
    let mut names = BTreeSet::new();
    if is_real_dir(&dir)? {
        for item in fs::read_dir(dir)? {
            let name = item?.file_name();
            if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json"))
                && validate_id(id).is_ok()
                && id.len() <= 80
            {
                names.insert(id.to_owned());
            }
        }
    }
    Ok(names)
}

fn is_real_dir(path: &Path) -> Result<bool> {
    // Only a directory inode counts. A symlink names some other place.
    match path.symlink_metadata() {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn entry_missing(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

fn open_dir(q: &Queue) -> Result<PathBuf> {
    // An `open` directory may be partial. Never trust one; this index replaces it.
    Ok(registered_dir(q)?.join("open-v2"))
}

fn open_path(q: &Queue, id: &str) -> Result<PathBuf> {
    validate_id(id)?;
    ensure!(id.len() <= 80, "plan ID exceeds 80 characters");
    Ok(open_dir(q)?.join(id))
}

/// Opens the way for plans whose registration is about to come from another computer, or
/// whose job is back.
pub(in crate::queue) fn expect<'a>(q: &Queue, ids: impl Iterator<Item = &'a str>) -> Result<()> {
    if is_real_dir(&open_dir(q)?)? {
        for id in ids {
            fs::write(open_path(q, id)?, b"")?;
        }
    }
    Ok(())
}

fn close_open(q: &Queue, id: &str) -> Result<()> {
    // Removing through a symlink would delete another directory's file.
    if !is_real_dir(&open_dir(q)?)? {
        return Ok(());
    }
    match fs::remove_file(open_path(q, id)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn open_ids(q: &Queue) -> Result<BTreeSet<String>> {
    let dir = open_dir(q)?;
    // A symlink would list another directory and hide plans that are still open.
    if !is_real_dir(&dir)? {
        return ids(q);
    }
    let mut names = BTreeSet::new();
    for item in fs::read_dir(dir)? {
        let name = item?.file_name();
        if let Some(id) = name.to_str()
            && validate_id(id).is_ok()
            && id.len() <= 80
        {
            names.insert(id.to_owned());
        }
    }
    Ok(names)
}

pub(in crate::queue) fn summarize(
    q: &Queue,
    pool: Option<&str>,
    summary: &mut Value,
    omitted: impl Fn(&str) -> Result<Option<Value>>,
) -> Result<()> {
    let mut plans = Map::new();
    let jobs: Map<_> = summary["jobs"]
        .as_array()
        .context("missing jobs")?
        .iter()
        .filter_map(|j| Some((j["id"].as_str()?.to_owned(), j)))
        .collect();
    for id in ids(q)? {
        let Ok(t) = ticket(q, &id) else {
            plans.insert(id, json!({"status":"invalid"}));
            continue;
        };
        let mut row = t.told(q, pool);
        if let Some(name) = t.progress.job.as_ref() {
            let extra;
            let job = match jobs.get(name) {
                Some(job) => Some(*job),
                None => {
                    extra = omitted(name)?;
                    extra.as_ref()
                }
            };
            if let Some(job) = job {
                row["job_status"] = job["status"].clone();
                if let (Some(spent), Some(units)) =
                    (t.progress.promoted_units, job["units"].as_u64())
                {
                    row["units"] = json!(spent.saturating_add(units));
                }
            }
        }
        plans.insert(id, row);
    }
    if !plans.is_empty() {
        summary["plans"] = json!(plans);
    }
    Ok(())
}

/// The plans that came to a stand in the last week and do not go on by themselves.
pub(in crate::queue) fn stopped(q: &Queue, pool: Option<&str>) -> Result<Map<Value>> {
    let lately = now().saturating_sub(crate::inbox::WEEK);
    let mut all = Map::new();
    for id in ids(q)? {
        let changed = path(q, &id)?.metadata().and_then(|meta| meta.modified());
        let changed = changed
            .ok()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let stands = |t: &Ticket| {
            use State::{BudgetExhausted, Invalid, NoMatchingAction, Stopped};
            let p = &t.progress;
            matches!(
                p.status,
                BudgetExhausted | Invalid | NoMatchingAction | Stopped
            )
        };
        if changed.is_some_and(|at| at.as_secs() >= lately)
            && let Ok(t) = ticket(q, &id)
            && (stands(&t) || t.changed(q, pool).is_some())
        {
            all.insert(id, t.told(q, pool));
        }
    }
    Ok(all)
}

#[derive(Default)]
pub(in crate::queue) struct Inbox {
    // Plans that are closed, damaged or made for another pool. A long shift looks at
    // each of them only once.
    done: BTreeSet<String>,
    // Those that could go on when this shift looked last.
    active: BTreeSet<String>,
    // When it looks next whether the files of a plan are as they were.
    look: Option<Instant>,
}

impl Inbox {
    /// Goes on with the plans whose files are as they were. That reads all of these files, so a
    /// long shift does it every few seconds only.
    pub(in crate::queue) fn restore(&mut self, q: &Queue, pool: &Pool) {
        // The claim of a step can have found that a file changed.
        for id in &self.active {
            let closed = ticket(q, id).ok();
            let changed = |t: &Ticket| t.progress.status == State::Invalid && !t.progress.broken;
            let closed = closed.filter(changed);
            if let Some(t) = closed.filter(|_| !changed_path(q, id).exists()) {
                let _ = keep_changed(q, &t, Suite::load(&t.plan, pool));
            }
        }
        self.active.clear();
        if self.look.is_some_and(|at| Instant::now() < at) {
            return;
        }
        self.look = Some(Instant::now() + Duration::from_secs(5));
        let Ok(waits) = fs::read_dir(q.dir.join(CHANGED)) else {
            return;
        };
        for item in waits.flatten() {
            // One that cannot go on is no reason to end a shift. It is looked at again.
            if let Some(id) = item.file_name().to_str()
                && go_on(q, pool, id).unwrap_or(false)
            {
                self.done.remove(id);
            }
        }
    }

    /// For a shift. Plans from before the index get one here, so that no later scan
    /// reads what is over. Somebody who only looks changes nothing.
    pub(in crate::queue) fn for_shift(q: &Queue) -> Result<Self> {
        if !is_real_dir(&open_dir(q)?)? && !ids(q)?.is_empty() {
            let _edit = q.edit()?;
            if !is_real_dir(&open_dir(q)?)? {
                rebuild_open(q)?;
            }
        }
        Ok(Self::default())
    }

    pub(in crate::queue) fn ready(
        &mut self,
        q: &Queue,
        pool_hash: &str,
        skipped: &mut Map<String>,
    ) -> Result<Vec<String>> {
        let mut ready = vec![];
        for id in open_ids(q)? {
            if self.done.contains(&id) {
                continue;
            }
            let Ok(t) = ticket(q, &id) else {
                if path(q, &id)?.symlink_metadata().is_ok() {
                    ready.push(id.clone());
                    self.done.insert(id);
                } else {
                    let _edit = q.edit()?;
                    if path(q, &id)?.symlink_metadata().is_err() {
                        close_open(q, &id)?;
                    }
                }
                continue;
            };
            if t.closed() {
                // A crash can close a plan before its children. Finish that once.
                ready.push(id.clone());
                self.done.insert(id);
            } else if t.over(q) {
                // Its job can come back meanwhile. Whoever brings it back holds this lock.
                let _edit = q.edit()?;
                if ticket(q, &id).is_ok_and(|t| t.over(q)) {
                    close_open(q, &id)?;
                }
            } else if t.pool_sha256 != pool_hash {
                skipped.insert(format!("plan:{id}"), "pool_changed".into());
                self.done.insert(id);
            } else {
                if t.ready(q) {
                    ready.push(id.clone());
                }
                self.active.insert(id);
            }
        }
        Ok(ready)
    }
}

pub(in crate::queue) fn step(
    q: &Queue,
    pool: &Pool,
    pool_path: &Path,
    id: &str,
    deadline: Option<Instant>,
    cancelled: &AtomicBool,
) -> Result<()> {
    let mut t = match ticket(q, id) {
        Ok(t) => t,
        Err(_) if path(q, id)?.symlink_metadata().is_ok() => {
            let _edit = q.edit()?;
            if cancel_children(q, id, 32)? {
                close_open(q, id)?;
            }
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if t.closed() {
        let _edit = q.edit()?;
        if cancel_children(q, id, t.checks)? {
            close_open(q, id)?;
        }
        return Ok(());
    }
    if !t.ready(q) {
        return Ok(());
    }
    let opts = Options {
        plan: t.plan.clone(),
        id: id.to_owned(),
        wait_seconds: 0,
        patch: false,
        enqueue: true,
    };
    let generation = q.stop_generation()?;
    let advance = || -> Result<Option<Progress>> {
        let suite = Suite::load(&t.plan, pool);
        let suite = suite.context(Later("the plan or a file of it cannot be read".into()))?;
        ensure!(suite.fingerprint == t.plan_sha256, Changed("plan changed"));
        let p = Producer {
            queue: q,
            pool,
            pool_path,
            opts: &opts,
            generation,
            cancelled,
            suite,
            checkpoint: q.dir.join("plans").join(format!("{id}.json")),
        };
        if !p.admission(deadline)? {
            return Ok(None);
        }
        let result = p.advance(deadline)?;
        if result["status"] == "ready" {
            return Ok(None);
        }
        Ok(Some(serde_json::from_value(result)?))
    };
    // One bad plan must neither prevent other work nor repeatedly run a
    // failed check. Keep private verifier output out of the queue summary.
    match advance() {
        Ok(Some(progress)) => t.progress = progress,
        Ok(None) => return Ok(()),
        Err(e) if e.is::<Later>() => t.postpone(),
        Err(e) => {
            t.progress.status = State::Invalid;
            t.progress.broken = !e.is::<Changed>();
            if !t.progress.broken {
                // The pool can be what changed, and this shift still has the one before.
                let now = read::<Pool>(pool_path);
                let now = Suite::load(&t.plan, now.as_ref().unwrap_or(pool));
                let _ = keep_changed(q, &t, now);
            }
        }
    }
    let _edit = q.edit()?;
    let prior = ticket(q, id)?;
    ensure!(
        prior.plan_sha256 == t.plan_sha256,
        "plan registration changed"
    );
    if t.progress.job == prior.progress.job {
        // Somebody can have sent its job back meanwhile.
        t.progress.instead = prior.progress.instead;
    }
    if prior.progress.status != State::Cancelled {
        // Retract first, so a crash here leaves the plan open for another step.
        let all_closed = if t.progress.status == State::Invalid {
            cancel_children(q, id, t.checks)?
        } else {
            true
        };
        save(&path(q, id)?, &t)?;
        if all_closed && (t.closed() || t.over(q)) {
            close_open(q, id)?;
        }
    }
    Ok(())
}

// Called with the admission lock immediately before each claim.
pub(in crate::queue) fn claimable(q: &Queue, e: &Entry, pool: &Pool) -> Result<bool> {
    let Some(id) = &e.plan else {
        // One whose agent may still have worked when its plan was dropped is cancelled now.
        let dropped = |t: Ticket| {
            t.progress.status == State::Cancelled && t.progress.instead.as_ref() == Some(&e.id)
        };
        let gone = e.identity.revises.is_some()
            && super::land::replaced(q, e)
                .find_map(|old| old.plan)
                .is_some_and(|id| ticket(q, &id).is_ok_and(dropped));
        if gone {
            cancel_child(q, e)?;
        }
        return Ok(!gone);
    };
    let begun = e.binding.is_some();
    let Ok(mut t) = ticket(q, id) else {
        if path(q, id)?.symlink_metadata().is_ok() {
            cancel_child(q, e)?;
            return Ok(false);
        }
        return Ok(begun);
    };
    if t.closed() {
        cancel_child(q, e)?;
        return Ok(false);
    }
    if begun {
        return Ok(true);
    }
    // Publication precedes progress persistence. A crash in that interval
    // is recovered by step() before this child is eligible.
    if !matches!(t.progress.status, State::Waiting | State::Stopped)
        || t.progress.job.as_ref() != Some(&e.id)
    {
        return Ok(false);
    }
    let suite = match Suite::load(&t.plan, pool) {
        Ok(suite) => suite,
        Err(error) => {
            // Half of a file can be there, or none of it. Nobody gets the job before all of it
            // is, and the job says which file that is. Each round looks, so it goes on as soon
            // as the file is back, but a round that comes a moment later is no other try.
            if !t.rests() {
                t.postpone();
                save(&path(q, id)?, &t)?;
            }
            let mut next = e.clone();
            next.set(Status::Blocked, Some("plan_unreadable"));
            let why = format!("It goes on once its plan can be read again. {error:#}");
            next.why = Some(improve::line(&why, 600));
            if (e.status, &e.reason, &e.why) != (next.status, &next.reason, &next.why) {
                q.save_receipt(e, &next)?;
            }
            return Ok(false);
        }
    };
    if suite.fingerprint != t.plan_sha256 {
        t.progress.status = State::Invalid;
        save(&path(q, id)?, &t)?;
        if cancel_child(q, e)? {
            close_open(q, id)?;
        }
        return Ok(false);
    }
    if t.progress.failed.take().is_some() {
        save(&path(q, id)?, &t)?;
    }
    Ok(true)
}

/// One that an agent may still work on ends first. No shift goes on with it.
fn cancel_child(q: &Queue, e: &Entry) -> Result<bool> {
    if !e.open() {
        return Ok(true);
    }
    if q.idle(e)? {
        q.give_up(e, Some(CLOSED))?;
        return Ok(true);
    }
    Ok(false)
}

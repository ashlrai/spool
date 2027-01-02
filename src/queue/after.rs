//! A job that waits for others. It lies beside all others, so it has its place in line and can
//! be cancelled like them. Only its files are not yet the ones that it will work on: once all
//! that it waits for has passed, their changes come into those that it came with. Until then
//! its `version` is 2, and a shift of an older Spool leaves it alone.
//!
//! Its receipt decides which files count, so a shift can be killed at any moment.
use super::{
    land::{both_add, replaced},
    *,
};
use crate::spec::MAX;

/// It waits for others, and it cannot start from what they made.
const WAITS: &str = "waits_for_jobs";
pub(crate) const CLASH: &str = "changes_do_not_fit";
/// Where the files that a job came with lie while the ones it will work on take their place, and
/// its mission with the names of all of them.
pub(crate) const GIVEN: &str = ".given";
pub(crate) const ASKED: &str = ".given.json";
const NEXT: &str = ".next";
/// So many jobs one of them can wait for, and so many get their files in one look of a shift.
const MOST: usize = 32;
/// One that could not start is tried again after this long, or at once with other jobs.
const AGAIN: Duration = Duration::from_secs(60);

/// Whether a job with this reason needs no agent yet, but others to pass.
pub(crate) fn explains(reason: &str) -> bool {
    [WAITS, CLASH].contains(&reason)
}

#[derive(Clone, Default, Serialize, Deserialize, Eq, PartialEq)]
pub(crate) struct After {
    /// As somebody named them.
    named: Vec<String>,
    /// The ones that count for these. Of a job that was sent back, that is the new one.
    jobs: Vec<String>,
    /// The mission with the files that it came with.
    input_sha256: String,
}

impl Identity {
    /// Whether the job still waits for others.
    pub(crate) fn behind(&self) -> bool {
        self.version == 2 && self.after.is_some()
    }

    /// The same as when it came, also of one that has begun.
    pub(crate) fn as_added(&self) -> Self {
        let mut first = self.clone();
        if let Some(after) = &mut first.after {
            first.version = 2;
            first.input_sha256.clone_from(&after.input_sha256);
            after.jobs.clone_from(&after.named);
        }
        first
    }
}

impl Entry {
    pub(crate) fn behind(&self) -> bool {
        self.identity.behind()
    }

    fn ahead(&self) -> &[String] {
        self.identity
            .after
            .as_ref()
            .map_or(&[], |after| &after.jobs)
    }

    /// Where a job starts and where it goes back to.
    pub(super) fn begin(&mut self) {
        match self.behind() {
            true => self.set(Status::Blocked, Some(WAITS)),
            false => self.set(Status::Queued, None),
        }
    }
}

fn passed(e: &Entry) -> bool {
    matches!(e.status, Status::Verified | Status::AlreadyPassing)
}

/// The job whose result counts for this one. If a second try failed, that is the first one, as
/// long as that had passed.
fn result(q: &Queue, e: Entry) -> Option<Entry> {
    if e.open() {
        return None;
    }
    match passed(&e) {
        true => Some(e),
        false => replaced(q, &e).find(passed),
    }
}

/// The files that a job began with, if other jobs made some of them. The last piece of a job that
/// was split has more, but what counts for it is the whole.
pub(super) fn began(q: &Queue, e: &Entry, files: &Map<String>) -> Option<Map<String>> {
    if e.identity.after.is_some() {
        return Some(files.clone());
    }
    let whole = q.get(e.piece_of()?).ok()?;
    q.stored_snapshot(&whole).ok()?.mission.began
}

/// The first of all tries of a job.
fn first_try(q: &Queue, e: &Entry) -> String {
    replaced(q, e)
        .last()
        .map_or_else(|| e.id.clone(), |old| old.id)
}

fn list(names: &[&str]) -> String {
    match names {
        [some @ .., last] if !some.is_empty() => format!("{} and {last}", some.join(", ")),
        names => names.concat(),
    }
}

/// Whether the check of a job that waits can tell its change from those that it began with.
pub(super) fn tells_apart(id: &str, snapshot: &Snapshot, pool: &Pool) -> Result<()> {
    let verify = &snapshot.mission.verify;
    let proves = crate::upkeep::ours(&verify[0]) && verify.get(1).is_some_and(|w| w == "prove");
    ensure!(
        !proves || pool.check_inside.is_none(),
        "in a sandbox `spool prove` cannot tell the change of {id} from the ones it waits for. \
         Write a check that fails until {id} is done, or use a pool without `check_inside`"
    );
    Ok(())
}

/// Lets a new job wait for these.
pub(super) fn wait_for(
    q: &Queue,
    id: &str,
    named: &[String],
    snapshot: &mut Snapshot,
    pool: &Pool,
) -> Result<()> {
    if named.is_empty() {
        return Ok(());
    }
    tells_apart(id, snapshot, pool)?;
    ensure!(
        named.len() <= MOST,
        "a job can wait for up to {MOST} others"
    );
    let mut jobs = vec![];
    for name in named {
        ensure!(name != id, "{id} cannot wait for itself");
        let job = q
            .get(name)
            .context("--after names jobs that are in the queue already")?;
        if let Some(whole) = split::whole_of(q, &job) {
            bail!("{name} is one piece of {whole}. Wait for {whole}");
        }
        meets(q, name, id, &snapshot.root)?;
        jobs.push(job);
    }
    let ahead = line(q, named)?;
    if let Some(job) = ahead
        .iter()
        .find(|job| job.ahead().iter().any(|on| on == id))
    {
        bail!(
            "{} waits for {id} already, so both would wait forever",
            job.id
        );
    }
    // One of them can have been sent back before.
    let all = q.entries()?.0;
    let last = |job: &Entry| {
        let first = first_try(q, job);
        let tries = all.iter().filter(|e| e.identity.revises.is_some());
        let tries = tries.filter(|e| e.submitted_ns > job.submitted_ns && first_try(q, e) == first);
        tries
            .max_by_key(|e| e.submitted_ns)
            .unwrap_or(job)
            .id
            .clone()
    };
    snapshot.identity.version = 2;
    snapshot.identity.after = Some(After {
        named: named.to_vec(),
        jobs: jobs.iter().map(last).collect(),
        input_sha256: snapshot.identity.input_sha256.clone(),
    });
    Ok(())
}

/// The folder that the files of a job came from, also if that is not on this computer.
pub(super) fn folder(q: &Queue, id: &str) -> Result<PathBuf> {
    let root = read(&q.path(id).join("root.json"));
    root.with_context(|| format!("nobody knows which folder the files of {id} came from"))
}

/// Whether the files of a job can be among those in the folder of another one.
fn meets(q: &Queue, name: &str, id: &str, here: &Path) -> Result<()> {
    let there = folder(q, name)?;
    ensure!(
        there.starts_with(here) || here.starts_with(&there),
        "{name} works on the files in {}, and {id} on those in {}, so it cannot start from that \
         change",
        there.display(),
        here.display()
    );
    Ok(())
}

/// These jobs with all that they began after themselves, each after those.
fn line(q: &Queue, jobs: &[String]) -> Result<Vec<Entry>> {
    fn add(q: &Queue, id: &str, seen: &mut BTreeSet<String>, out: &mut Vec<Entry>) -> Result<()> {
        // A damaged queue must not go round in a circle.
        if seen.insert(id.into()) {
            let job = q.get(id)?;
            for id in job.ahead() {
                add(q, id, seen, out)?;
            }
            out.push(job);
        }
        Ok(())
    }
    let (mut seen, mut out) = Default::default();
    for id in jobs {
        add(q, id, &mut seen, &mut out)?;
    }
    Ok(out)
}

/// The same line with the last try that passed in place of each job. Two tries of one job both
/// make the whole change.
fn last_tries(q: &Queue, line: Vec<Entry>, all: &[Entry]) -> Vec<Entry> {
    let tries = all
        .iter()
        .filter(|e| e.identity.revises.is_some() && passed(e));
    let tries: Vec<_> = tries.map(|e| (first_try(q, e), e)).collect();
    let mut out: Vec<Entry> = vec![];
    for job in line {
        let first = first_try(q, &job);
        let same = tries.iter().filter(|(of, _)| *of == first).map(|(_, e)| *e);
        let last = same.max_by_key(|e| e.submitted_ns).unwrap_or(&job);
        if out.iter().all(|e| e.id != last.id) {
            out.push(last.clone());
        }
    }
    out
}

/// A job for a branch, after the ones whose changes it began with. Its own would not fit there
/// without those.
pub(super) fn landing(q: &Queue, job: Entry) -> Result<Vec<Entry>> {
    if job.behind() || job.ahead().is_empty() {
        return Ok(vec![job]);
    }
    // One that is gone cannot land. The job itself still can, if the change came another way.
    let before = line(q, job.ahead()).unwrap_or_default();
    let mut jobs = last_tries(q, before, &q.entries()?.0);
    jobs.retain(|e| e.status == Status::Verified && e.id != job.id);
    jobs.push(job);
    Ok(jobs)
}

/// The jobs whose changes this one began with, as far as they count now, and those of them that
/// are gone.
pub(super) fn needs(q: &Queue, job: &Entry) -> Vec<String> {
    let all = landing(q, job.clone()).unwrap_or_default().into_iter();
    let all = all.map(|e| e.id).filter(|id| *id != job.id);
    let gone = job.ahead().iter().filter(|id| q.get(id).is_err());
    all.chain(gone.cloned()).collect()
}

/// All open jobs that wait for others.
fn waiting(q: &Queue) -> Result<Vec<Entry>> {
    let all: Vec<_> = match q.has_active_dir()? {
        true => q
            .active_ids(false)?
            .iter()
            .filter_map(|id| q.get(id).ok())
            .collect(),
        false => q.entries()?.0,
    };
    let mut all: Vec<_> = all.into_iter().filter(|e| e.behind() && e.open()).collect();
    Queue::order(&mut all);
    Ok(all)
}

/// The jobs that wait for this one.
pub(super) fn behind(q: &Queue, id: &str) -> Result<Vec<String>> {
    let all = waiting(q)?.into_iter();
    let those = all.filter(|e| e.ahead().iter().any(|ahead| ahead == id));
    Ok(those.map(|e| e.id).collect())
}

/// A job that was sent back takes the place of the first one wherever another job still waits
/// for that. The caller holds the edit lock.
pub(super) fn instead(q: &Queue, made: &Entry) -> Result<()> {
    if made.identity.revises.is_none() {
        return Ok(());
    }
    let first = first_try(q, made);
    let older = |id: &String| {
        let old = q.get(id);
        old.is_ok_and(|old| old.submitted_ns < made.submitted_ns && first_try(q, &old) == first)
    };
    for old in waiting(q)? {
        let mut new = old.clone();
        let jobs = new
            .identity
            .after
            .iter_mut()
            .flat_map(|after| &mut after.jobs);
        for id in jobs.filter(|id| older(id)) {
            id.clone_from(&made.id);
        }
        if new.identity != old.identity {
            if new.status == Status::Blocked {
                new.begin();
                new.why = None;
            }
            q.save_receipt(&old, &new)?;
        }
    }
    Ok(())
}

/// Puts what a job waits for before all others with it, or back.
pub(super) fn pass_on(q: &Queue, job: &Entry, was: Option<u64>) -> Result<()> {
    if !job.behind() {
        return Ok(());
    }
    for old in line(q, job.ahead())? {
        if old.waits() && (job.first.is_some() || old.first == was) {
            let new = Entry {
                first: job.first,
                ..old.clone()
            };
            q.save_receipt(&old, &new)?;
            split::pass_on(q, &old.id, None)?;
        }
    }
    Ok(())
}

/// What a report says of such a job in place of what its receipt holds.
pub(super) fn tell(q: &Queue, e: &Entry, view: &mut Value, ledger: Option<&Ledger>) {
    let Some(row) = view.as_object_mut().filter(|_| e.identity.after.is_some()) else {
        return;
    };
    row.remove("after");
    if !e.behind() {
        view["started_from"] = json!(e.ahead());
        return;
    }
    if e.status.finished() {
        return;
    }
    let (mut left, mut over) = (vec![], vec![]);
    for id in e.ahead() {
        let job = q.get_at(id, ledger).ok();
        let open = job.as_ref().is_some_and(Entry::open);
        if job.clone().and_then(|job| result(q, job)).is_none() {
            left.push(id.as_str());
            if !open {
                over.push((id, job));
            }
        }
    }
    if !left.is_empty() {
        view["after"] = json!(left);
    }
    if e.reason.as_deref() != Some(WAITS) {
        return;
    }
    let why = match &over[..] {
        // Its turn comes with the next look of a shift.
        [] if left.is_empty() => {
            view["status"] = json!(Status::Queued);
            view["reason"] = Value::Null;
            return;
        }
        [] => {
            let have = if left.len() == 1 { "has" } else { "have" };
            format!("It starts once {} {have} passed.", list(&left))
        }
        [(id, job), ..] => format!("It waits for {id}, which {}", ended(q, id, job.as_ref())),
    };
    view["why"] = json!(why);
}

/// What to say of a job that ended without a result.
pub(super) fn over(q: &Queue, id: &str) -> Option<String> {
    let job = q.get(id).ok();
    let hope = job
        .clone()
        .is_some_and(|job| job.open() || result(q, job).is_some());
    (!hope).then(|| format!("{id} {}", ended(q, id, job.as_ref())))
}

/// How a job ended without a result, and what helps those that wait for it.
fn ended(q: &Queue, id: &str, job: Option<&Entry>) -> String {
    let Some(job) = job else {
        return "cannot be read.".into();
    };
    let new = "Add a new one with its mission, and then again those that wait for it.";
    match job.status {
        Status::Failed => {
            let first = job.identity.revises.as_deref().unwrap_or(id);
            let next = next_name(q.state, id);
            format!(
                "failed. It goes on once another try has passed: `spool queue revise {first} --id \
                 {next}` and what to do differently."
            )
        }
        Status::Cancelled if can_return(q.state, id) => {
            format!("was cancelled. `spool queue retry {id}` puts that back in line.")
        }
        Status::Cancelled => format!("was cancelled. {new}"),
        _ => format!("ended without a result. {new}"),
    }
}

/// What a shift knows of the jobs that wait for others.
#[derive(Default)]
pub(super) struct Look {
    passed: BTreeSet<String>,
    /// Those that ended without a result, after a look for another try of them.
    over: BTreeSet<String>,
    /// What a job was to start from when it was tried last.
    tried: Map<(Vec<String>, Instant)>,
}

impl Look {
    /// Brings on the jobs whose turn it is, and says whether there were any. Without one that
    /// waits this reads nothing.
    pub(super) fn go_on(&mut self, q: &Queue, pool: &Pool, open: &[Entry]) -> Result<bool> {
        let ready = self.ready(q, open);
        if ready.is_empty() {
            return Ok(false);
        }
        let all = q.entries()?.0;
        for id in &ready {
            step(q, pool, id, &all)?;
        }
        Ok(true)
    }

    fn ready(&mut self, q: &Queue, open: &[Entry]) -> Vec<String> {
        let mut found = Map::<bool>::new();
        let mut ready = vec![];
        for e in open.iter().filter(|e| waits(e)) {
            if ready.len() == MOST {
                break;
            }
            let ahead = e.ahead();
            let tried = self.tried.get(&e.id);
            if tried.is_some_and(|(jobs, at)| jobs == ahead && at.elapsed() < AGAIN) {
                continue;
            }
            let works = |id: &String| open.iter().any(|job| job.id == *id);
            if ahead.iter().any(works) {
                continue;
            }
            let over = ahead.iter().find(|id| {
                !self.passed.contains(*id)
                    && !*found.entry((*id).clone()).or_insert_with(|| {
                        let job = q.get(id).ok();
                        job.and_then(|job| result(q, job)).is_some()
                    })
            });
            match over {
                Some(id) if !self.over.insert(id.clone()) => continue,
                Some(_) => {}
                None => {
                    self.passed.extend(ahead.iter().cloned());
                    let tried = (ahead.to_vec(), Instant::now());
                    self.tried.insert(e.id.clone(), tried);
                }
            }
            ready.push(e.id.clone());
        }
        ready
    }
}

fn waits(e: &Entry) -> bool {
    e.behind() && e.status == Status::Blocked
}

/// Gives a job the files that it works on, if all that it waits for has passed. No other shift
/// does this at the same time.
fn step(q: &Queue, pool: &Pool, id: &str, all: &[Entry]) -> Result<()> {
    let Some(e) = q.get(id).ok().filter(waits) else {
        return Ok(());
    };
    let mut jobs = vec![];
    for id in e.ahead() {
        match q.get(id).ok().and_then(|job| result(q, job)) {
            Some(job) => jobs.push(job.id),
            None => return look_for_another(q, &e, all),
        }
    }
    let (given, verifier) = match q.with_verifier(&e) {
        Ok(given) => given,
        Err(error) => return work::not_as_added(q, &e, &error).map(drop),
    };
    let made = || {
        let line = last_tries(q, line(q, &jobs)?, all);
        if let Some(made) = open_try(q, &line, all) {
            return wait_too(q, &e, made);
        }
        let files = changed(q, (&e, &given), &line)?;
        start(q, pool, &e, jobs, (&given.mission, &files, &verifier))
    };
    if let Err(error) = made() {
        let why = improve::line(&format!("{error:#}"), 600);
        q.defer(&e, Status::Blocked, CLASH, Some(why))?;
    }
    Ok(())
}

/// Another try of one of these jobs that has not ended yet.
fn open_try<'a>(q: &Queue, line: &[Entry], all: &'a [Entry]) -> Option<&'a Entry> {
    let first = |job: &Entry| (first_try(q, job), job.submitted_ns);
    let line: Vec<_> = line.iter().map(first).collect();
    let mut open = all
        .iter()
        .filter(|e| e.identity.revises.is_some() && e.open());
    open.find(|made| {
        let (this, at) = first(made);
        line.iter().any(|(job, then)| *job == this && at > *then)
    })
}

/// A person sent back what this job waits for only through others. Those are done with the first
/// version, and this one would be too, though it could not land with that.
fn wait_too(q: &Queue, e: &Entry, made: &Entry) -> Result<()> {
    let _edit = q.edit()?;
    let old = q.get(&e.id)?;
    let mut new = old.clone();
    if old.identity == e.identity
        && let Some(after) = &mut new.identity.after
    {
        after.jobs.push(made.id.clone());
        q.save_receipt(&old, &new)?;
    }
    Ok(())
}

/// Whoever sent a job back can have been cut off before it took the place of the first one, or
/// had an older Spool.
fn look_for_another(q: &Queue, e: &Entry, all: &[Entry]) -> Result<()> {
    let ahead = e.ahead().iter().filter_map(|id| q.get(id).ok());
    let first: BTreeSet<_> = ahead.map(|job| first_try(q, &job)).collect();
    for made in all {
        if made.identity.revises.is_some() && first.contains(&first_try(q, made)) {
            let _edit = q.edit()?;
            instead(q, made)?;
        }
    }
    Ok(())
}

/// The files that a job came with, and in them the changes of these jobs, one after the other.
fn changed(q: &Queue, (e, given): (&Entry, &Snapshot), line: &[Entry]) -> Result<Map<String>> {
    // Where it was when they came. It can be gone by now, and a standby never had it.
    let here = folder(q, &e.id)?;
    for id in e.ahead() {
        meets(q, id, &e.id, &here)?;
    }
    let mut files = given.files.clone();
    let mut by = Map::<&str>::new();
    for job in line.iter().filter(|job| job.status == Status::Verified) {
        let of = || format!("the change of {} cannot be read", job.id);
        let (before, after, _) = q.verified(job).with_context(of)?;
        let there = folder(q, &job.id)?;
        for (name, text) in &edits_between(&before, &after) {
            // The folder of one job can be inside of that of the other.
            let path = there.join(name);
            let Some(own) = path.strip_prefix(&here).ok().and_then(slashed) else {
                continue;
            };
            let Some(now) = files.get_mut(&own) else {
                continue;
            };
            ensure!(
                text.is_some() || !given.mission.writable.contains(&own),
                "{} deleted {own}, and this job works on it. Cancel this job and add it again \
                 without that file, under a new ID",
                job.id
            );
            if *now == before[name] {
                match text {
                    Some(text) => now.clone_from(text),
                    // It only reads that one, so it goes on without it.
                    None => drop(files.remove(&own)),
                }
            } else if text.as_ref() != Some(now) {
                let both = text.as_ref().map(|text| both_add(&before[name], now, text));
                let Some((both, _)) = both.transpose()?.flatten() else {
                    let id = &job.id;
                    bail!(match by.get(&own) {
                        Some(other) => format!(
                            "The changes of {other} and {id} do not go together in {own}. Send \
                             one of the two back, and this goes on once that has passed"
                        ),
                        None => format!(
                            "{id} changed {own}, and that was another text when this job came, \
                             so the change does not fit. Cancel this job and add it again under \
                             a new ID"
                        ),
                    });
                };
                *now = both;
            }
            by.insert(own, &job.id);
        }
    }
    let bytes = files.values().map(String::len).sum::<usize>();
    ensure!(
        bytes <= MAX,
        "With the changes its files have more than 2 MiB"
    );
    Ok(files)
}

fn slashed(path: &Path) -> Option<String> {
    let parts = path.iter().map(|part| part.to_str());
    Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
}

/// Puts these files in the place of the ones that it came with, and the job in line. Whatever
/// is there after a kill, the next step begins with the ones that it came with.
fn start(
    q: &Queue,
    pool: &Pool,
    e: &Entry,
    jobs: Vec<String>,
    input: (&Mission, &Map<String>, &Map<String>),
) -> Result<()> {
    let (came, files, verifier) = input;
    let mut mission = came.clone();
    mission.files.retain(|name| files.contains_key(name));
    let dir = q.path(&e.id);
    let [source, given, next, asked] = ["source", GIVEN, NEXT, ASKED].map(|name| dir.join(name));
    let clear = |dir: &Path| match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    clear(&next)?;
    mission.place(&next, files)?;
    sync_tree(&next, files, sync_file)?;
    sync_directory(&next)?;
    let mut new = e.clone();
    new.identity.version = 1;
    new.identity.pool_sha256 = hash(pool)?;
    new.identity.input_sha256 = hash(&(&mission, files, verifier))?;
    if let Some(after) = &mut new.identity.after {
        after.jobs = jobs;
    }
    new.begin();
    new.why = None;
    let _edit = q.edit()?;
    let now = q.get(&e.id)?;
    if now.status != e.status || now.identity != e.identity {
        // Somebody cancelled it, or sent back what it waits for.
        return Ok(());
    }
    new.first = now.first;
    if given.is_dir() {
        clear(&source)?;
    } else {
        rename(&source, &given)?;
    }
    rename(&next, &source)?;
    save(&asked, came)?;
    save(&dir.join("mission.json"), &mission)?;
    sync_directory(&dir)?;
    q.save_receipt(&now, &new)?;
    let _ = clear(&given);
    let _ = fs::remove_file(asked);
    Ok(())
}

/// The mission of a job.
pub(super) fn mission(e: &Entry, dir: &Path) -> &'static str {
    match e.behind() && dir.join(ASKED).is_file() {
        true => ASKED,
        false => "mission.json",
    }
}

/// The folder with the files of a job.
pub(super) fn source(e: &Entry, dir: &Path) -> &'static str {
    match e.behind() && dir.join(GIVEN).is_dir() {
        true => GIVEN,
        false => "source",
    }
}

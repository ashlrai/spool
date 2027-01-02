//! Turn finished jobs into commits on one branch, in the order you give. They
//! are checked together. What does not go with the others is left out, and the
//! answer says why.
use super::{
    improve::{below, title, unlinked},
    tree::{Landing, Tree, Trial, as_kept, kept_as},
    *,
};
use crate::{Permissions, checks, engine::Engine, init::cd, transport};
use std::collections::{BTreeMap, BTreeSet};

mod both;
pub(super) use both::{back, both_add, both_fit, off};

#[derive(clap::Args)]
pub struct Options {
    /// Verified jobs of one repository, in the order they should land. The name of a plan or a
    /// campaign stands for all of its jobs.
    #[arg(required = true, value_name = "JOB", value_delimiter = ',')]
    jobs: Vec<String>,
    /// The branch that gets a commit for each job. Never the one you work on.
    #[arg(long, default_value = "spool/ready")]
    branch: String,
    /// Build on this branch or commit instead of the one you have checked out.
    #[arg(long, value_name = "COMMIT")]
    onto: Option<String>,
    /// Show which jobs share files and how their changes compare with the base.
    #[arg(long)]
    plan: bool,
}

const BUSY: &str = "jobs are landing on this branch already";
const OWN: &str = "its own check";

/// A verified change, with its files named from the top of the repository.
#[derive(Clone)]
struct Job {
    entry: Entry,
    mission: Mission,
    /// Where the mission's file names start, on disk and in the repository.
    root: PathBuf,
    prefix: String,
    /// The same for every worktree of one repository.
    home: PathBuf,
    before: Map<String>,
    after: Map<String>,
    brief: String,
    /// The files where its lines stand after those of another one that came first.
    together: Vec<String>,
}

impl Queue<'_> {
    /// The files of a verified job before and after it, and what its writer
    /// said about the change.
    pub(super) fn verified(&self, entry: &Entry) -> Result<(Map<String>, Map<String>, String)> {
        self.check_verified(entry)?;
        let mission = self.path(&entry.id).join("mission.json");
        let (before, after) = patch::verified(self.state, &mission, &entry.run)?;
        let record: Record = read(&run_dir(self.state, &entry.run)?.join("record.json"))?;
        let step = record
            .events
            .last()
            .and_then(|e| e["detail"]["step"].as_u64());
        let step = format!("{}-writer-", step.context("missing attempt")?);
        let brief = record
            .replies
            .iter()
            .find(|(key, _)| key.starts_with(&step))
            .map(|(_, reply)| reply.brief.clone())
            .unwrap_or_default();
        Ok((before, after, brief))
    }

    /// The jobs that a name stands for: itself after all whose changes it began with, or those of
    /// the plan or the campaign with it, in the order they came. One that was sent back stands
    /// for the last one that passed.
    fn meant(&self, name: &str) -> Result<Vec<Entry>> {
        if self.has_job(name).unwrap_or(false) {
            return after::landing(self, self.get(name)?);
        }
        let (all, _) = self.entries()?;
        let step = format!("seq-{name}-");
        let of = |entry: &&Entry| {
            let number = entry.id.strip_prefix(&step);
            let grant = || read::<Value>(&self.path(&entry.id).join("grant.json"));
            entry.plan.as_deref() == Some(name)
                || number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
                || entry.grant_sha256.is_some() && grant().is_ok_and(|grant| grant["id"] == name)
        };
        let mut jobs: Vec<_> = all.iter().filter(of).collect();
        jobs.sort_by_key(|entry| (entry.submitted_ns, &entry.id));
        if jobs.is_empty() {
            // It says that there is no job with this name.
            return Ok(vec![self.get(name)?]);
        }
        let last = |job: &Entry| {
            let made = |entry: &&Entry| {
                entry.status == Status::Verified
                    && replaced(self, entry).any(|old| old.id == job.id)
            };
            let newest = all
                .iter()
                .filter(made)
                .max_by_key(|entry| entry.submitted_ns);
            newest.unwrap_or(job).clone()
        };
        Ok(jobs.into_iter().map(last).collect())
    }
}

impl Job {
    fn load(queue: &Queue, entry: Entry) -> Result<Self> {
        if let Some(whole) = split::whole_of(queue, &entry) {
            bail!(
                "it is one piece of {whole}, and only the checks of {whole} say whether it is right. Land {whole}"
            );
        }
        let (before, after, brief) = queue.verified(&entry)?;
        // They have just been compared with what was checked.
        let Snapshot { mission, root, .. } = queue.stored_snapshot(&entry)?;
        let mut root = find(&root)?;
        let mut prefix = transport::project_git(&root, &["rev-parse", "--show-prefix"], &[], None)?;
        // A job can have a folder of its own, as one of a graph of jobs has. Then it lands in the
        // project that you are in, if that has all of its files.
        let here = Path::new(".");
        let has = |name: &String| here.join(name).is_file();
        if !prefix.success && root.is_dir() && mission.files.iter().all(has) {
            let there = transport::project_git(here, &["rev-parse", "--show-prefix"], &[], None)?;
            if there.success {
                (root, prefix) = (here.canonicalize()?, there);
            }
        }
        if !prefix.success {
            let kept: Option<PathBuf> = read(&queue.path(&entry.id).join("root.json")).ok();
            if let Some(gone) = kept.filter(|kept| !kept.is_dir()) {
                bail!(
                    "{} is gone. If the project was moved, run this in its new folder and name the pool with `--pool`",
                    gone.display()
                );
            }
            if let Some(why) = checks::unreadable(&root)? {
                bail!(why);
            }
            bail!(
                "run this in the project that the job is for, since {} is not in a Git repository",
                root.display()
            );
        }
        let prefix = String::from_utf8(prefix.stdout)?;
        let prefix = prefix.trim_end_matches('\n').to_owned();
        // Git makes only an empty folder of it in a worktree.
        let other = |name: &&String| {
            let above = Path::new(name).ancestors().skip(1);
            let mut above = above.filter(|dir| *dir != Path::new(""));
            above.any(|dir| root.join(dir).join(".git").exists())
        };
        if let Some(name) = before.keys().find(other) {
            bail!(
                "{name} is in a submodule or another Git repository, so it cannot land here. `spool queue patch {}` gives you the change",
                entry.id
            );
        }
        let changed = |files: &Map<String>| {
            let new = files
                .iter()
                .filter(|(name, _)| before.get(*name) != after.get(*name));
            new.map(|(name, text)| (format!("{prefix}{name}"), text.clone()))
                .collect()
        };
        Ok(Self {
            home: checks::home(&root)?,
            before: changed(&before),
            after: changed(&after),
            entry,
            mission,
            root,
            prefix,
            brief,
            together: vec![],
        })
    }

    /// The same job, for a branch that has the change it was made instead of. What is
    /// there then is that change, and not the files that both started from.
    fn instead_of(&self, old: Self) -> Self {
        // A file that only the old one changed goes back to how it was.
        let before = with_edits(&self.before, &edits_between(&old.before, &old.after));
        let after = with_edits(&old.before, &edits_between(&self.before, &self.after));
        let changed = edits_between(&before, &after);
        let changed = |files: Map<String>| {
            let files = files.into_iter();
            files.filter(|(name, _)| changed.contains_key(name))
        };
        let (before, after) = (changed(before).collect(), changed(after).collect());
        Self {
            before,
            after,
            ..self.clone()
        }
    }

    /// The files that it changes, also those that are gone or new with it.
    fn names(&self) -> BTreeSet<&String> {
        self.before.keys().chain(self.after.keys()).collect()
    }

    /// A file that it began with and that it keeps. A commit has to have that.
    fn uncommitted(&self, tree: &Tree) -> Option<&String> {
        let mut kept = self.after.keys().filter(|n| self.before.contains_key(*n));
        kept.find(|name| !tree.dir.join(name).is_file())
    }

    fn base_check(&self, base: &BTreeMap<&str, Vec<u8>>) -> Value {
        let (mut present, mut review) = (vec![], vec![]);
        let names = self.names();
        for name in &names {
            let content = base.get(name.as_str()).map(Vec::as_slice);
            let text = |files: &Map<String>| files.get(*name).cloned();
            let (before, after) = kept_as(content, text(&self.before), text(&self.after));
            let is = |text: &Option<String>| content == text.as_ref().map(String::as_bytes);
            if is(&after) {
                present.push(name);
            } else if !is(&before) {
                review.push(name);
            }
        }
        let id = &self.entry.id;
        if present.len() == names.len() {
            return json!({"id":id,"status":"already_present"});
        }
        if present.is_empty() && review.is_empty() {
            return json!({"id":id,"status":"matches_base"});
        }
        // When only part of the job is already there, name that part.
        let files = if review.is_empty() { present } else { review };
        json!({"id":id,"status":"review","files":files})
    }

    /// What the answer says of it once it landed.
    fn row(&self, commit: &str) -> Value {
        let mut row = json!({"id":self.entry.id,"change":title(&self.brief),"commit":commit});
        if !self.together.is_empty() {
            row["put_together"] = json!(self.together);
        }
        row
    }

    /// Tells it from a job of the same name in another queue.
    fn mark(&self) -> Result<String> {
        let entry = &self.entry;
        let mark = hash(&(entry.submitted_ns, &entry.candidate_sha256))?;
        Ok(mark[..16].into())
    }

    fn message(&self) -> Result<String> {
        let (id, writer) = (&self.entry.id, self.entry.writer.as_deref());
        let title = title(&self.brief);
        let said = match below(&title, &self.brief) {
            _ if title.is_empty() => format!("Land {id}"),
            more => unlinked(format!("{title}\n\n{more}").trim_end()),
        };
        let (writer, mark) = (writer.unwrap_or("unknown"), self.mark()?);
        Ok(format!(
            "{said}\n\nSpool-Job: {id}\nSpool-Change: {mark}\nWritten-By: {writer}\n"
        ))
    }

    /// The same change for what a commit has, where both this job and those before it only add
    /// lines at one place of a file, such as a list of changes. Git takes that for a conflict.
    fn beside(&self, all: (&Queue, &Pool, &Tree), commit: &str) -> Result<Option<Self>> {
        let mut new = self.clone();
        let mut any = false;
        // There is no beside for a file that is gone.
        if self.before.len() != self.after.len() {
            return Ok(None);
        }
        for name in self.after.keys() {
            let file = format!("{commit}:{name}");
            let there = all.2.git(&["cat-file", "blob", &file], &[])?;
            let Ok(there) = String::from_utf8(there.stdout) else {
                return Ok(None);
            };
            let (before, after) = as_kept(there.as_bytes(), &self.before[name], &self.after[name]);
            if there == before {
                continue;
            }
            let Some((both, clash)) = both_add(&before, &there, &after)? else {
                return Ok(None);
            };
            any = true;
            new.together.extend(clash.then(|| name.clone()));
            new.before.insert(name.clone(), there);
            new.after.insert(name.clone(), both);
        }
        // No check passes before a job begins. If its own does now, another one has done what
        // this one was asked for, and both answers would stand there. One that was sent back
        // comes after a try that passed.
        let twice = !new.together.is_empty()
            && self.entry.identity.revises.is_none()
            && self.passes_at(all, commit)? == Some(true);
        Ok((any && !twice).then_some(new))
    }

    /// One commit with this change on another one, and the job as it is there. None if it does
    /// not fit there, or is there already, since an empty commit would only claim that it
    /// landed twice.
    fn on(&self, all: (&Queue, &Pool, &Tree), commit: &str) -> Result<Option<(String, Self)>> {
        let tree = all.2;
        let put = |job: Self| {
            let change = tree.change(commit, &job.before, &job.after)?;
            let made = tree.stack(commit, &[(change, self.message()?)], true)?;
            let made = made.into_iter().next().flatten();
            Ok::<_, anyhow::Error>(made.map(|made| (made, job)))
        };
        let made = match put(self.clone())? {
            Some(made) => Some(made),
            None => self.beside(all, commit)?.map_or(Ok(None), put)?,
        };
        let new = |(made, _): &(String, Self)| {
            let same = tree.git(&["diff-tree", "--quiet", commit, made], &[]);
            same.is_ok_and(|same| !same.success)
        };
        Ok(made.filter(new))
    }

    /// Whether this job changes or reads this file of the repository.
    fn reads(&self, name: &str) -> bool {
        let own = name.strip_prefix(&self.prefix);
        own.is_some_and(|name| self.mission.files.iter().any(|file| file == name))
    }

    /// Whether another change is in a file that this job changes or reads.
    fn meets(&self, other: &Self) -> bool {
        other.names().into_iter().any(|name| self.reads(name))
    }

    /// Its own check on another commit. None if it cannot run there.
    fn passes_at(
        &self,
        (queue, pool, tree): (&Queue, &Pool, &Tree),
        commit: &str,
    ) -> Result<Option<bool>> {
        tree.text(&["read-tree", "--reset", "-u", commit])?;
        let passes = self.passes(queue, pool, tree).ok();
        tree.text(&["reset", "--hard", "HEAD"])?;
        Ok(passes)
    }

    /// The job's own check, on its files as they are in the worktree now.
    fn passes(&self, queue: &Queue, pool: &Pool, tree: &Tree) -> Result<bool> {
        let mut mission = self.mission.clone();
        mission.root = tree.dir.join(&self.prefix);
        // What Spool itself gave the job to read is in no project. Its check has a copy.
        let own = queue.state.canonicalize()?;
        let given = |name: &String| {
            let mut pinned = self.mission.verify_files.iter();
            !mission.writable.contains(name)
                && pinned.any(|file| file.starts_with(&own) && file.ends_with(name))
        };
        mission.files.retain(|name| !given(name));
        let (root, prefix) = (mission.root.clone(), &self.prefix);
        let there = |name: &String| root.join(name).is_file();
        mission.gone = mission
            .files
            .iter()
            .filter(|n| !there(n))
            .cloned()
            .collect();
        for name in &mission.gone {
            // This change or another one took it away, and the check says whether it can go.
            let was = tree.committed(&format!("{prefix}{name}"))?;
            ensure!(was, "{prefix}{name} is not committed");
        }
        mission.files.retain(there);
        // Nobody writes here, and a mission has to name a file for that.
        let writable = std::mem::replace(&mut mission.writable, mission.files.clone());
        let files = match mission.files.is_empty() {
            true => Map::new(),
            false => mission.snapshot(&tree.dir)?,
        };
        mission.writable = writable;
        let engine = Engine {
            pool,
            state: queue.state,
            permissions: &Permissions::default(),
            verifier: mission.verifier(&tree.dir)?,
            mission: &mission,
            files: Map::new(),
            plans: Default::default(),
        };
        engine.check(&files)
    }

    /// The list of the answer this job belongs to, and what it says there.
    /// `gone` names the commits whose changes are not on the branch any more, and `lacks` a job
    /// that this one began with and that is not there.
    fn land(
        &self,
        queue: &Queue,
        pool: &Pool,
        tree: &Tree,
        (base, gone, lacks): (&str, &str, Option<&String>),
        beside: bool,
    ) -> Result<(&'static str, Value)> {
        let id = &self.entry.id;
        // A job can start from a file that nobody committed.
        if let Some(name) = self.uncommitted(tree) {
            // One that was there has gone with a job that landed before this one.
            let was = tree.git(&["cat-file", "-e", &format!("{base}:{name}")], &[])?;
            ensure!(was.success, "{name} is not committed");
        }
        let (mut there, mut tried) = (false, String::new());
        let patch = tree.change("HEAD", &self.before, &self.after)?;
        if patch.is_empty() {
            return Ok(("already_there", json!(id)));
        }
        let landing = tree.land((patch.clone(), self.message()?), |commit| {
            tried = commit.to_owned();
            // The same change can have come another way. An empty commit would
            // only claim that it landed twice.
            let same = tree.git(&["diff-tree", "--quiet", "HEAD", commit], &[])?;
            there = same.success;
            let own = lacks.is_some() || !tree.planned(commit)?;
            if there || own && !self.passes(queue, pool, tree)? {
                return Ok(vec![OWN.into()]);
            }
            tree.broken(commit, "HEAD")
        })?;
        Ok(match landing {
            Landing::Landed(commit) => ("landed", self.row(&commit)),
            Landing::Broke(_) if there => ("already_there", json!(id)),
            Landing::Broke(checks) => {
                let mut row = json!({"id":id,"checks":checks,"tried":tried});
                if let Some(other) = lacks.filter(|_| checks == [OWN]) {
                    row["with"] = json!(other);
                }
                ("left_out_by_checks", row)
            }
            Landing::Overtaken => {
                if !beside && let Some(job) = self.beside((queue, pool, tree), "HEAD")? {
                    return job.land(queue, pool, tree, (base, gone, lacks), true);
                }
                let mut files = vec![];
                for name in self.names() {
                    let one = |all: &Map<String>| {
                        let text = all.get(name).map(|text| (name.clone(), text.clone()));
                        text.into_iter().collect()
                    };
                    let part = tree.change("HEAD", &one(&self.before), &one(&self.after))?;
                    if !part.is_empty() && !tree.fits(&part, "HEAD")? {
                        files.push(name);
                    }
                }
                // It fits before the job that is in its way, and not after.
                let mut with = None;
                for (commit, job, _) in landed(tree, &format!("{base}..HEAD"))? {
                    if !gone.contains(&commit)
                        && tree.fits(&patch, &format!("{commit}^"))?
                        && !tree.fits(&patch, &commit)?
                    {
                        with = Some(job);
                        break;
                    }
                }
                let row = json!({"id":id,"files":files,"with":with});
                ("left_out_by_conflict", row)
            }
        })
    }
}

/// Lands those that go together with one run of the checks. Each of the others gets a try of
/// its own after that, and so does one that `lacks` a job among or before those that are left.
/// Returns what the answer says of those that landed.
fn together(
    all: (&Queue, &Pool, &Tree),
    jobs: &[&Job],
    lacks: impl Fn(&str, &BTreeSet<&str>) -> bool,
) -> Result<Map<Value>> {
    let tree = all.2;
    let head = tree.head()?;
    if jobs.len() < 2 || !tree.planned(&head)? {
        return Ok(Map::new());
    }
    let known = |job: &&&Job| job.uncommitted(tree).is_none();
    let mut jobs: Vec<_> = jobs.iter().filter(known).copied().collect();
    let (last, rows) = loop {
        let (made, rows) = pile(all, &head, &jobs)?;
        let on = jobs.iter().zip(&made).filter(|(_, made)| made.is_some());
        let on: BTreeSet<_> = on.map(|(job, _)| job.entry.id.as_str()).collect();
        let before = jobs.len();
        jobs.retain(|job| !lacks(&job.entry.id, &on));
        if jobs.len() < before {
            continue;
        }
        let Some(last) = made.iter().flatten().next_back() else {
            return Ok(rows);
        };
        match tree.trial(&head, &made)? {
            // A check failed before too. One job can have repaired it and the next one broken it
            // again, and that shows only one after the other.
            Trial::Passed if !tree.failing(last, &[])?.is_empty() => return Ok(Map::new()),
            Trial::Passed => break (last.clone(), rows),
            Trial::Broke(n, _) => drop(jobs.remove(n)),
            Trial::Unsound(_) => return Ok(Map::new()),
        }
    };
    tree.advance(&head, &last)?;
    Ok(rows)
}

/// A commit for each job, one on top of the other, and what the answer says of it. One that
/// does not fit gets none.
fn pile(
    all: (&Queue, &Pool, &Tree),
    on: &str,
    jobs: &[&Job],
) -> Result<(Vec<Option<String>>, Map<Value>)> {
    let mut last = on.to_owned();
    let (mut made, mut rows) = (vec![], Map::new());
    for job in jobs {
        let commit = job.on(all, &last)?.map(|(commit, job)| {
            rows.insert(job.entry.id.clone(), job.row(&commit));
            commit
        });
        last = commit.clone().unwrap_or(last);
        made.push(commit);
    }
    Ok((made, rows))
}

/// The jobs on the branch that this queue knows, with their commits, the oldest first.
fn on_branch(
    (queue, tree): (&Queue, &Tree),
    (base, gone): (&str, &str),
    jobs: &[Job],
) -> Result<Vec<(String, Job)>> {
    let mut there = vec![];
    for (commit, id, mark) in landed(tree, &format!("{base}..HEAD"))? {
        let this = |job: &Job| job.entry.id == id && job.mark().is_ok_and(|own| own == mark);
        let job = match jobs.iter().find(|job| this(job)) {
            Some(job) => Some(job.clone()),
            None => queue.get(&id).and_then(|job| Job::load(queue, job)).ok(),
        };
        if let Some(job) = job.filter(|job| this(job) && !gone.contains(&commit)) {
            there.push((commit, job));
        }
    }
    Ok(there)
}

/// Which of these jobs fail their own check on what the worktree has now. One that cannot run
/// here says nothing.
fn failing_now((queue, pool, tree): (&Queue, &Pool, &Tree), jobs: &[&Job]) -> BTreeSet<usize> {
    if !jobs.is_empty() {
        let jobs = crate::trace::many(jobs.len() as u64, "job");
        eprintln!("Running the own check of {jobs} once more");
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let fails = std::sync::Mutex::new(BTreeSet::new());
    std::thread::scope(|scope| {
        for _ in 0..crate::cores::jobs().min(jobs.len()) {
            crate::transport::beside(scope, || {
                let turn = || next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                loop {
                    let n = turn();
                    let Some(job) = jobs.get(n) else { break };
                    if !job.passes(queue, pool, tree).unwrap_or(true) {
                        fails.lock().expect("checks").insert(n);
                    }
                }
            });
        }
    });
    fails.into_inner().expect("checks")
}

/// Whether one job was made instead of the other.
fn instead(queue: &Queue, a: &Job, b: &Job) -> bool {
    replaced(queue, &a.entry).any(|old| old.id == b.entry.id)
}

/// Commits that are not on the branch any more, each with the job that it lacks.
type Lost = Vec<(String, Option<String>)>;

/// Takes your newest commits into the worktree. They, and what they push out, can take away what
/// another job on the branch relies on, and no check of the project need see that. So each of
/// those runs its own check once more. One that began with a job that is gone goes too if it
/// fails. Any other stays, since its change fits. Returns what is gone and the jobs that stay and
/// fail.
fn newest(
    all: (&Queue, &Pool, &Tree),
    base: &str,
    jobs: &[Job],
) -> Result<(Lost, BTreeSet<String>)> {
    let (queue, _, tree) = all;
    let first = tree.head()?;
    let names: BTreeMap<_, _> = landed(tree, "HEAD")?
        .into_iter()
        .map(|(commit, id, _)| (commit, id))
        .collect();
    let (mut at, mut told) = (first.clone(), BTreeSet::new());
    let mut lost: Vec<_> = tree.take(base)?.into_iter().map(|c| (c, None)).collect();
    loop {
        let now = tree.head()?;
        if now == at {
            return Ok((lost, told));
        }
        let changed = tree.between(&at, &now)?;
        let there = on_branch((queue, tree), (base, &tree.left_out("HEAD")?), jobs)?;
        let gone: BTreeSet<_> = lost.iter().filter_map(|(c, _)| names.get(c)).collect();
        // Of a job that was sent back, the first one can be what was there.
        let missing = |id: &String| {
            let old = |entry: Entry| replaced(queue, &entry).any(|old| gone.contains(&old.id));
            gone.contains(id) || queue.get(id).is_ok_and(old)
        };
        let lacks = |job: &Job| {
            let needs = after::needs(queue, &job.entry);
            // The last of them is the nearest.
            needs.into_iter().rfind(missing)
        };
        let mut asked = vec![];
        for (commit, job) in &there {
            let lacks = lacks(job);
            let meets = || changed.iter().any(|name| job.reads(name));
            if (lacks.is_some() || !told.contains(&job.entry.id) && meets())
                && !there.iter().any(|(_, other)| instead(queue, other, job))
            {
                asked.push((commit, job, lacks));
            }
        }
        let those: Vec<_> = asked.iter().map(|(_, job, _)| *job).collect();
        let mut out = BTreeMap::new();
        for n in failing_now(all, &those) {
            let (commit, job, lacks) = &asked[n];
            // If it failed before too, this is not why.
            if job.passes_at(all, &first)? != Some(true) {
                continue;
            }
            match lacks {
                Some(other) => {
                    told.remove(&job.entry.id);
                    out.insert((*commit).clone(), other.clone());
                }
                None => drop(told.insert(job.entry.id.clone())),
            }
        }
        at = now;
        if !out.is_empty() {
            let those: Vec<_> = out.keys().cloned().collect();
            let all = tree.leave_out(base, &those)?.into_iter();
            lost.extend(all.map(|commit| {
                let lacks = out.remove(&commit);
                (commit, lacks)
            }));
        }
    }
}

/// A later job can take away what an earlier one relies on, and a check of the project need not
/// see that. The own check of each job does, so it runs once more on all that landed. Of two that
/// do not go together, the later one is left out, if that helps. Otherwise the answer says it.
fn own_checks(
    all: (&Queue, &Pool, &Tree),
    (base, before, gone): (&str, &str, &str),
    jobs: &[Job],
    mut told: BTreeSet<String>,
    out: &mut Value,
) -> Result<()> {
    let (queue, _, tree) = all;
    loop {
        let head = tree.head()?;
        let new = |id: &str| {
            let rows = out["landed"].as_array().into_iter().flatten();
            rows.filter_map(|row| row["id"].as_str())
                .any(|now| now == id)
        };
        // Those that landed another time count too, as far as this queue knows them.
        let there = on_branch((queue, tree), (base, gone), jobs)?.into_iter();
        let there: Vec<_> = there
            .map(|(commit, job)| (commit, new(&job.entry.id), job))
            .collect();
        let instead = |a: &Job, b: &Job| instead(queue, a, b);
        // Without a list of checks, each has passed its own on all that was there before it.
        let planned = tree.planned(&head)?;
        let clash = |n: usize, m: usize| {
            let ((_, one_new, one), (_, other_new, other)) = (&there[n], &there[m]);
            n != m
                && (if m > n {
                    *other_new
                } else {
                    *one_new && planned
                })
                && one.meets(other)
                && !instead(one, other)
                && !instead(other, one)
        };
        let asked = |n: &usize| {
            let (_, _, job) = &there[*n];
            !told.contains(&job.entry.id)
                && !there.iter().any(|(_, _, other)| instead(other, job))
                && (0..there.len()).any(|m| clash(*n, m))
        };
        let asked: Vec<_> = (0..there.len()).filter(asked).collect();
        let those: Vec<_> = asked.iter().map(|n| &there[*n].2).collect();
        let mut again = false;
        for n in failing_now(all, &those).into_iter().map(|n| asked[n]) {
            let (commit, _, job) = &there[n];
            let fails =
                |commit: &str| Ok::<_, anyhow::Error>(job.passes_at(all, commit)? == Some(false));
            // The first one after it with which it fails, or the one before it that it does not
            // go with. If it fails alone too, nobody is to blame.
            let mut pair = None;
            if !fails(commit)? {
                for m in (n + 1..there.len()).filter(|m| clash(n, *m)) {
                    if fails(&there[m].0)? {
                        pair = Some((m, n));
                        break;
                    }
                }
            } else if job
                .on(all, base)?
                .map_or(Ok(true), |(alone, _)| fails(&alone))?
            {
                continue;
            } else {
                for m in (0..n).filter(|m| clash(n, *m)) {
                    let (both, _) = pile(all, base, &[&there[m].2, job])?;
                    if let [Some(_), Some(both)] = &both[..]
                        && fails(both)?
                    {
                        pair = Some((n, m));
                        break;
                    }
                }
            }
            told.insert(job.entry.id.clone());
            let Some((later, earlier)) = pair else {
                continue;
            };
            let (tried, late_new, late) = &there[later];
            let earlier = &there[earlier].2.entry.id;
            let rest = there
                .iter()
                .filter(|(_, new, other)| *new && other.entry.id != late.entry.id);
            let rest: Vec<_> = rest.map(|(_, _, job)| job).collect();
            // One that takes the place of another one there fits only where that is.
            let takes = |job: &&Job| there.iter().any(|(_, _, other)| instead(job, other));
            let (made, rows) = if *late_new && !rest.iter().any(takes) {
                pile(all, before, &rest)?
            } else {
                (vec![None], Map::new())
            };
            let whole = made.iter().all(Option::is_some);
            let last = made
                .iter()
                .flatten()
                .next_back()
                .map_or(before, |commit| commit);
            // Neither the other one nor any that came with it may need it.
            let mut helps = whole && tree.broken(last, before)?.is_empty();
            let near = there.iter().filter(|(_, _, other)| {
                let (id, late) = (&other.entry.id, &late.entry.id);
                id == earlier || id != late && other.meets(&there[later].2)
            });
            for (_, _, other) in near {
                helps = helps && other.passes_at(all, last)? != Some(false);
            }
            if helps {
                let check = match later == n {
                    true => OWN.to_owned(),
                    false => format!("the own check of {earlier}"),
                };
                let id = &late.entry.id;
                let row = json!({"id":id,"checks":[check],"tried":tried,"with":earlier});
                let rows = rest.iter().filter_map(|job| rows.get(&job.entry.id));
                out["landed"] = rows.cloned().collect();
                out["left_out_by_checks"]
                    .as_array_mut()
                    .expect("a list")
                    .push(row);
                tree.advance(&head, last)?;
                again = true;
                break;
            }
            if out["no_longer_passes"].is_null() {
                out["no_longer_passes"] = json!([]);
            }
            let row =
                json!({"id":job.entry.id,"with":if later == n { earlier } else { &late.entry.id }});
            out["no_longer_passes"]
                .as_array_mut()
                .expect("a list")
                .push(row);
        }
        if !again {
            return Ok(());
        }
    }
}

/// What the jobs on the branch took out of the list of checks. Nobody else would say so, since
/// each change is checked with the list as it is then.
fn checks_changed(tree: &Tree, base: &str) -> Result<Option<Value>> {
    let who = "--format=%(trailers:key=Spool-Job,valueonly,separator=%x2C)";
    let range = format!("{base}..HEAD");
    let by = tree.text(&["log", "--reverse", who, &range, "--", checks::FILE])?;
    let by: Vec<_> = by.lines().filter(|id| !id.is_empty()).collect();
    if by.is_empty() {
        return Ok(None);
    }
    let list = |commit: &str| {
        tree.git(
            &["cat-file", "blob", &format!("{commit}:{}", checks::FILE)],
            &[],
        )
    };
    let names = tree.git(&["ls-tree", "-r", "-z", "--name-only", "HEAD"], &[]);
    let names = names.map_or(vec![], |out| out.stdout);
    let names = String::from_utf8_lossy(&names);
    let names: Vec<_> = names.split_terminator('\0').collect();
    let (gone, other) = checks::compared(&list(base)?.stdout, &list("HEAD")?.stdout, &names);
    Ok(Some(
        json!({"changed_by":by,"no_longer_run":gone,"run_differently":other}),
    ))
}

/// The commits of this range that came from jobs, oldest first, with their job and its
/// mark. Those of an older version have none.
fn landed(tree: &Tree, range: &str) -> Result<Vec<(String, String, String)>> {
    let who = "--format=%H %(trailers:key=Spool-Job,valueonly,separator=%x2C) \
               %(trailers:key=Spool-Change,valueonly,separator=%x2C)";
    // Not `log`, whose answer Spool reads only up to the size of a message.
    let log = tree.text(&["rev-list", "--reverse", "--grep=^Spool-Job: ", who, range])?;
    let rows = log.lines().filter(|row| !row.starts_with("commit "));
    let rows = rows.filter_map(|row| {
        let (commit, rest) = row.split_once(' ')?;
        let (id, mark) = rest.split_once(' ').unwrap_or((rest, ""));
        Some((commit.to_owned(), id.to_owned(), mark.to_owned()))
    });
    Ok(rows.collect())
}

fn plan(repo: &Path, base: &str, jobs: &[Job], left_out: Vec<Value>) -> Result<Value> {
    let mut files = BTreeMap::<_, Vec<_>>::new();
    for job in jobs {
        for name in job.names() {
            files.entry(name).or_default().push(&job.entry.id);
        }
    }
    // Read shared files once. A missing blob differs from an empty file.
    let mut contents = BTreeMap::new();
    for name in files.keys() {
        let args = ["cat-file", "blob", &format!("{base}:{name}")];
        let blob = transport::project_git(repo, &args, &[], None)?;
        if blob.success {
            contents.insert(name.as_str(), blob.stdout);
        }
    }
    let base_check: Vec<_> = jobs.iter().map(|job| job.base_check(&contents)).collect();
    files.retain(|_, ids| ids.len() > 1);
    let alone = jobs.iter().map(|job| &job.entry.id);
    let alone: Vec<_> = alone
        .filter(|id| !files.values().flatten().any(|other| other == id))
        .collect();
    let shared: Vec<_> = files
        .iter()
        .map(|(file, jobs)| json!({"file":file,"jobs":jobs}))
        .collect();
    Ok(json!({
        "version":1, "status":"plan", "base":base, "base_check":base_check,
        "alone":alone, "shared":shared, "left_out":left_out
    }))
}

pub(super) fn run(queue: &Queue, pool: &Pool, opts: Options) -> Result<Value> {
    let (mut jobs, mut left_out, mut named) = (vec![], vec![], BTreeSet::new());
    for name in &opts.jobs {
        for entry in queue.meant(name)? {
            let id = entry.id.clone();
            if !named.insert(id.clone()) {
                continue;
            }
            match Job::load(queue, entry) {
                Ok(job) => jobs.push(job),
                Err(error) => left_out.push(json!({"id":id,"reason":format!("{error:#}")})),
            }
        }
    }
    let Some(first) = jobs.first() else {
        return Ok(json!({"version":1,"landed":[],"left_out":left_out}));
    };
    if let Some(other) = jobs.iter().find(|job| job.home != first.home) {
        bail!(
            "{} and {} belong to different repositories. Land them apart",
            first.entry.id,
            other.entry.id
        );
    }
    // What is checked out here counts, also for a job from another worktree.
    // Outside of the repository it is what the first job came from.
    let here = Path::new(".");
    let near = checks::home(here).is_ok_and(|home| home == first.home);
    let repo = if near { here } else { &first.root };
    let name = opts.onto.as_deref().unwrap_or("HEAD");
    let args = ["rev-parse", "--verify", &format!("{name}^{{commit}}")];
    let base = transport::project_git(repo, &args, &[], None)?;
    ensure!(
        base.success,
        match name {
            "HEAD" => "commit your project first".to_owned(),
            name => format!("there is no commit called {name}"),
        }
    );
    let base = String::from_utf8(base.stdout)?.trim().to_owned();
    improve::complete(repo, &base)?;
    if opts.plan {
        return plan(repo, &base, &jobs, left_out);
    }

    let place = hash(&(&first.home, &opts.branch))?;
    let dir = queue.state.join("land").join(&place[..16]);
    fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let _guard = lock(&dir.join("lock")).context(BUSY)?;
    // Git does not keep two factories apart, because neither is on the branch.
    let place = first.home.join(format!("land-{}.lock", &place[..16]));
    let _only = lock(&place).context(BUSY)?;
    let mut tree = Tree::open(dir.join("tree"), repo, &opts.branch, &base, false)?;
    tree.hosts = crate::fleet::checkers(pool);
    let answer = land(queue, pool, &tree, &base, &jobs, left_out);
    let dir = tree.dir.to_str().context("expected a UTF-8 path")?;
    let args = ["worktree", "remove", "--force", dir];
    transport::project_git(repo, &args, &[], None)?;
    let mut answer = answer?;
    if answer["commit"] != answer["onto"] {
        let go = if near {
            String::new()
        } else {
            cd(&first.root) + "; "
        };
        answer["next"] = json!(format!("{go}git log -p {name}..{}", opts.branch));
    }
    Ok(answer)
}

/// The jobs that this one was made instead of, the last one first.
pub(super) fn replaced<'a>(queue: &'a Queue, entry: &Entry) -> impl Iterator<Item = Entry> + 'a {
    let before = |entry: &Entry| queue.get(entry.identity.revises.as_deref()?).ok();
    // A damaged queue must not go round in a circle.
    std::iter::successors(before(entry), before).take(100)
}

/// The change on the branch that this job was made instead of.
fn older(queue: &Queue, there: &BTreeSet<(String, String)>, entry: &Entry) -> Option<Job> {
    replaced(queue, entry).find_map(|old| {
        there.iter().any(|(id, _)| *id == old.id).then_some(())?;
        let job = Job::load(queue, old).ok()?;
        let this = (job.entry.id.clone(), job.mark().ok()?);
        there.contains(&this).then_some(job)
    })
}

/// The job on the branch that was made instead of this one.
fn newer<'a>(queue: &Queue, there: &'a BTreeSet<(String, String)>, id: &str) -> Option<&'a String> {
    let made = |other: &&(String, String)| {
        let entry = queue.get(&other.0);
        entry.is_ok_and(|entry| replaced(queue, &entry).any(|old| old.id == id))
    };
    there.iter().find(made).map(|(id, _)| id)
}

fn land(
    queue: &Queue,
    pool: &Pool,
    tree: &Tree,
    base: &str,
    jobs: &[Job],
    mut left_out: Vec<Value>,
) -> Result<Value> {
    let head = tree.head()?;
    let (lost, told) = newest((queue, pool, tree), base, jobs)?;
    // That moved the worktree alone.
    tree.advance(&head, &tree.head()?)?;
    let gone = tree.left_out("HEAD")?;
    let known = landed(tree, "HEAD")?.into_iter();
    let mut known: BTreeMap<_, _> = known
        .map(|(commit, id, mark)| (commit, (id, mark)))
        .collect();
    for (commit, lacks) in lost {
        let id = known.remove(&commit).map_or(commit, |(id, _)| id);
        if jobs.iter().all(|job| job.entry.id != id) {
            let reason = match lacks {
                Some(other) => format!("its own check fails without {other}"),
                None => "does not fit your newest commits any more".into(),
            };
            left_out.push(json!({"id":id,"reason":reason}));
        }
    }
    known.retain(|commit, _| !gone.contains(commit));
    let mut there: BTreeSet<_> = known.into_values().collect();
    let mut out = json!({"version":1,"branch":tree.branch,"onto":base,"landed":[],
        "already_there":[],"left_out":left_out,"left_out_by_checks":[],"left_out_by_conflict":[]});
    if !told.is_empty() {
        let rows = told.iter().map(|id| json!({"id":id,"with":null}));
        out["no_longer_passes"] = rows.collect();
    }
    let before = tree.head()?;
    // One that was sent back depends on what became of the other one.
    let mut fresh = vec![];
    for job in jobs {
        let id = &job.entry.id;
        let again = |a: &Job, b: &Job| replaced(queue, &a.entry).any(|old| old.id == b.entry.id);
        let old = |old: Entry| there.iter().any(|(id, _)| *id == old.id);
        if !there.contains(&(id.clone(), job.mark()?))
            && newer(queue, &there, id).is_none()
            && !replaced(queue, &job.entry).any(old)
            && !jobs
                .iter()
                .any(|other| again(job, other) || again(other, job))
        {
            fresh.push(job);
        }
    }
    if fresh.len() > 1 {
        eprintln!("Landing {} jobs together", fresh.len());
    }
    // What each began with, and whether that is there, as it was made or another way.
    let needs = jobs.iter().filter(|job| job.entry.identity.after.is_some());
    let needs = needs.map(|job| (&*job.entry.id, after::needs(queue, &job.entry)));
    let needs: BTreeMap<_, _> = needs.collect();
    let lacks = |id: &str, on: &dyn Fn(&str) -> bool| {
        let mut all = needs.get(id).into_iter().flatten();
        all.find(|other| !on(other))
    };
    let has = |there: &BTreeSet<(String, String)>, id: &str| there.iter().any(|(on, _)| on == id);
    let mut rows = together((queue, pool, tree), &fresh, |id, on| {
        lacks(id, &|other| on.contains(other) || has(&there, other)).is_some()
    })
    .or_else(|_| {
        // Then the turn of each says what is in its way.
        tree.text(&["reset", "--hard", "HEAD"])?;
        Ok::<_, anyhow::Error>(Map::new())
    })?;
    for (n, job) in jobs.iter().enumerate() {
        let id = &job.entry.id;
        // Without a mark only a try can tell whether it was this job.
        let this = (id.clone(), job.mark()?);
        let (list, row) = if let Some(row) = rows.remove(id) {
            ("landed", row)
        } else if there.contains(&this) {
            ("already_there", json!(id))
        } else if let Some(newer) = newer(queue, &there, id) {
            let reason = format!("{newer} was made instead of it and is on the branch");
            ("left_out", json!({"id":id,"reason":reason}))
        } else {
            eprintln!("Landing {id}, {} of {}", n + 1, jobs.len());
            let same = out["already_there"].as_array().into_iter().flatten();
            let same: BTreeSet<_> = same.filter_map(Value::as_str).collect();
            let lacks = lacks(id, &|other| same.contains(other) || has(&there, other));
            let at = (base, &*gone, lacks);
            // One that cannot be tried says nothing about the others.
            let row = match older(queue, &there, &job.entry) {
                Some(old) => {
                    let job = job.instead_of(old);
                    job.land(queue, pool, tree, at, false)
                }
                None => job.land(queue, pool, tree, at, false),
            };
            row.unwrap_or_else(|error| {
                let reason = format!("{error:#}");
                ("left_out", json!({"id":id,"reason":reason}))
            })
        };
        if list == "landed" {
            there.insert(this);
        }
        out[list].as_array_mut().expect("a list").push(row);
    }
    if out["landed"] != json!([]) {
        let at = (base, &*before, &*gone);
        own_checks((queue, pool, tree), at, jobs, told, &mut out)?;
    }
    let moved = before != head && before != base;
    let head = tree.head()?;
    if moved || out["landed"] != json!([]) {
        out["failing"] = json!(tree.failing(&head, &[])?);
    }
    if let Some(changed) = checks_changed(tree, base)? {
        out["list_of_checks"] = changed;
    }
    out["commit"] = json!(head);
    Ok(out)
}

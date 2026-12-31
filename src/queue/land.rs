//! Turn finished jobs into commits on one branch, in the order you give. Each
//! is checked together with all that landed before it. What does not go with
//! the others is left out, and the answer says why.
use super::{
    improve::{line, title, unlinked},
    tree::{Landing, Tree, as_kept},
    *,
};
use crate::{Permissions, checks, engine::Engine, init::cd, transport};
use std::collections::{BTreeMap, BTreeSet};

#[derive(clap::Args)]
pub struct Options {
    /// Verified jobs of one repository, in the order they should land.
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
        if let Some(name) = after.keys().find(other) {
            bail!(
                "{name} is in a submodule or another Git repository, so it cannot land here. `spool queue patch {}` gives you the change",
                entry.id
            );
        }
        let changed = |files: &Map<String>| {
            let new = files
                .iter()
                .filter(|(name, _)| before[*name] != after[*name]);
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
        })
    }

    /// The same job, for a branch that has the change it was made instead of. What is
    /// there then is that change, and not the files that both started from.
    fn instead_of(&self, old: Self) -> Self {
        let (mut before, mut after) = (self.before.clone(), old.before);
        // A file that only the old one changed goes back to how it was.
        before.extend(old.after);
        after.extend(self.after.clone());
        after.retain(|name, text| before[name] != *text);
        before.retain(|name, _| after.contains_key(name));
        Self {
            before,
            after,
            ..self.clone()
        }
    }

    fn base_check(&self, base: &BTreeMap<&str, Vec<u8>>) -> Value {
        let (mut present, mut review) = (vec![], vec![]);
        for (name, after) in &self.after {
            let content = base.get(name.as_str()).map(Vec::as_slice);
            let there = content.unwrap_or_default();
            let (before, after) = as_kept(there, &self.before[name], after);
            if content == Some(after.as_bytes()) {
                present.push(name);
            } else if content != Some(before.as_bytes()) {
                review.push(name);
            }
        }
        let id = &self.entry.id;
        if present.len() == self.after.len() {
            return json!({"id":id,"status":"already_present"});
        }
        if present.is_empty() && review.is_empty() {
            return json!({"id":id,"status":"matches_base"});
        }
        // When only part of the job is already there, name that part.
        let files = if review.is_empty() { present } else { review };
        json!({"id":id,"status":"review","files":files})
    }

    /// Tells it from a job of the same name in another queue.
    fn mark(&self) -> Result<String> {
        let entry = &self.entry;
        let mark = hash(&(entry.submitted_ns, &entry.candidate_sha256))?;
        Ok(mark[..16].into())
    }

    fn message(&self) -> Result<String> {
        let (id, writer) = (&self.entry.id, self.entry.writer.as_deref());
        let said = match line(&self.brief, 1200) {
            brief if brief.is_empty() => format!("Land {id}"),
            brief => unlinked(&format!("{}\n\n{brief}", title(&self.brief))),
        };
        let (writer, mark) = (writer.unwrap_or("unknown"), self.mark()?);
        Ok(format!(
            "{said}\n\nSpool-Job: {id}\nSpool-Change: {mark}\nWritten-By: {writer}\n"
        ))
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
        for name in &mission.files {
            let there = mission.root.join(name).is_file();
            ensure!(there, "{}{name} is not committed", self.prefix);
        }
        let files = mission.snapshot(&tree.dir)?;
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
    /// `gone` names the commits whose changes are not on the branch any more.
    fn land(
        &self,
        queue: &Queue,
        pool: &Pool,
        tree: &Tree,
        base: &str,
        gone: &str,
    ) -> Result<(&'static str, Value)> {
        let id = &self.entry.id;
        // A job can start from a file that nobody committed.
        for name in self.after.keys() {
            let there = tree.dir.join(name).is_file();
            ensure!(there, "{name} is not committed");
        }
        let (mut there, mut tried) = (false, String::new());
        let patch = tree.change(&self.before, &self.after)?;
        if patch.is_empty() {
            return Ok(("already_there", json!(id)));
        }
        let landing = tree.land((patch.clone(), self.message()?), |commit| {
            tried = commit.to_owned();
            // The same change can have come another way. An empty commit would
            // only claim that it landed twice.
            let same = tree.git(&["diff-tree", "--quiet", "HEAD", commit], &[])?;
            there = same.success;
            if there || !tree.planned(commit)? && !self.passes(queue, pool, tree)? {
                return Ok(vec!["its own check".into()]);
            }
            tree.broken(commit, "HEAD")
        })?;
        Ok(match landing {
            Landing::Landed(commit) => {
                let change = title(&self.brief);
                ("landed", json!({"id":id,"change":change,"commit":commit}))
            }
            Landing::Broke(_) if there => ("already_there", json!(id)),
            Landing::Broke(checks) => {
                let row = json!({"id":id,"checks":checks,"tried":tried});
                ("left_out_by_checks", row)
            }
            Landing::Overtaken => {
                let mut files = vec![];
                for name in self.after.keys() {
                    let one = |all: &Map<String>| Map::from([(name.clone(), all[name].clone())]);
                    let part = tree.change(&one(&self.before), &one(&self.after))?;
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

/// The commits of this range that came from jobs, oldest first, with their job and its
/// mark. Those of an older version have none.
fn landed(tree: &Tree, range: &str) -> Result<Vec<(String, String, String)>> {
    let who = "--format=%H %(trailers:key=Spool-Job,valueonly,separator=%x2C) \
               %(trailers:key=Spool-Change,valueonly,separator=%x2C)";
    let log = tree.text(&["log", "--reverse", "--grep=^Spool-Job: ", who, range])?;
    let rows = log.lines().filter_map(|row| {
        let (commit, rest) = row.split_once(' ')?;
        let (id, mark) = rest.split_once(' ').unwrap_or((rest, ""));
        Some((commit.to_owned(), id.to_owned(), mark.to_owned()))
    });
    Ok(rows.collect())
}

fn plan(repo: &Path, base: &str, jobs: &[Job], left_out: Vec<Value>) -> Result<Value> {
    let mut files = BTreeMap::<_, Vec<_>>::new();
    for job in jobs {
        for name in job.after.keys() {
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
    for id in opts.jobs.iter().filter(|id| named.insert(*id)) {
        match Job::load(queue, queue.get(id)?) {
            Ok(job) => jobs.push(job),
            Err(error) => left_out.push(json!({"id":id,"reason":format!("{error:#}")})),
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
    ensure!(base.success, "there is no commit called {name}");
    let base = String::from_utf8(base.stdout)?.trim().to_owned();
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
fn replaced<'a>(queue: &'a Queue, entry: &Entry) -> impl Iterator<Item = Entry> + 'a {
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
    let lost = tree.take(base)?;
    // That moved the worktree alone.
    tree.advance(&head, &tree.head()?)?;
    let gone = tree.left_out("HEAD")?;
    let known = landed(tree, "HEAD")?.into_iter();
    let mut known: BTreeMap<_, _> = known
        .map(|(commit, id, mark)| (commit, (id, mark)))
        .collect();
    for commit in lost {
        let id = known.remove(&commit).map_or(commit, |(id, _)| id);
        if jobs.iter().all(|job| job.entry.id != id) {
            left_out.push(json!({"id":id,"reason":"does not fit your newest commits any more"}));
        }
    }
    known.retain(|commit, _| !gone.contains(commit));
    let mut there: BTreeSet<_> = known.into_values().collect();
    let mut out = json!({"version":1,"branch":tree.branch,"onto":base,"landed":[],
        "already_there":[],"left_out":left_out,"left_out_by_checks":[],"left_out_by_conflict":[]});
    for (n, job) in jobs.iter().enumerate() {
        let id = &job.entry.id;
        // Without a mark only a try can tell whether it was this job.
        let this = (id.clone(), job.mark()?);
        let (list, row) = if there.contains(&this) {
            ("already_there", json!(id))
        } else if let Some(newer) = newer(queue, &there, id) {
            let reason = format!("{newer} was made instead of it and is on the branch");
            ("left_out", json!({"id":id,"reason":reason}))
        } else {
            eprintln!("Landing {id}, {} of {}", n + 1, jobs.len());
            // One that cannot be tried says nothing about the others.
            let row = match older(queue, &there, &job.entry) {
                Some(old) => job.instead_of(old).land(queue, pool, tree, base, &gone),
                None => job.land(queue, pool, tree, base, &gone),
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
    let head = tree.head()?;
    if out["landed"] != json!([]) {
        out["failing"] = json!(tree.failing(&head, &[])?);
    }
    out["commit"] = json!(head);
    Ok(out)
}

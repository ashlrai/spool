//! Train on complete panels, freeze the challenger, then run matched controls.
//! No inference from assignment counts or worker-reported success.
use crate::{engine::*, spec::*, store::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

const DEMO_TASKS: [&str; 6] = [
    include_str!("../bench/tasks/slot-packs.json"),
    include_str!("../bench/tasks/context-tail.json"),
    include_str!("../bench/tasks/relay-reach.json"),
    include_str!("../bench/tasks/fair-limit.json"),
    include_str!("../bench/tasks/stitch-handoff.json"),
    include_str!("../bench/tasks/finish-time.json"),
];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Experiment {
    #[schemars(length(min = 1))]
    train: Vec<PathBuf>,
    #[schemars(length(min = 1))]
    test: Vec<PathBuf>,
    #[schemars(range(min = 1))]
    minimum_per_family: usize,
}

struct Task {
    path: PathBuf,
    mission: Mission,
    files: Map<String>,
    verifier: Map<String>,
    id: String,
}

#[derive(Default, Serialize)]
struct Score {
    verified: u64,
    units: u64,
    tasks: u64,
}

#[derive(Default, Serialize)]
struct Paired {
    control: Score,
    challenger: Score,
    wins: u64,
    losses: u64,
    ties: u64,
    /// Whether the new choice wins here. The sum of all kinds of jobs decides nothing.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    promoted: bool,
}

impl Paired {
    fn add(&mut self, control: &Record, challenger: &Record) -> Result<()> {
        ensure!(
            control.input_sha256 == challenger.input_sha256,
            "trial inputs differ"
        );
        self.control.add(control)?;
        self.challenger.add(challenger)?;
        match (
            control.status == "verified",
            challenger.status == "verified",
        ) {
            (true, false) => self.losses += 1,
            (false, true) => self.wins += 1,
            _ => self.ties += 1,
        }
        Ok(())
    }
}

impl Score {
    fn add(&mut self, r: &Record) -> Result<()> {
        ensure!(
            has_result(r),
            "trial is inconclusive, because the run {id} is {}. See why with spool trace {id}. \
             The same command goes on from there and pays for nothing again",
            r.status,
            id = r.id
        );
        self.tasks += 1;
        self.verified += u64::from(r.status == "verified");
        self.units += r.units;
        Ok(())
    }

    fn better(&self, other: &Self) -> bool {
        self.verified > other.verified
            || (self.verified == other.verified && self.verified > 0 && self.units < other.units)
    }
}

fn has_result(r: &Record) -> bool {
    matches!(r.status.as_str(), "verified" | "failed")
}

/// A name that only the runs of this experiment have. Its folder keeps it, so a new one in a
/// folder of the same name does not find the old runs.
const NAME: &str = "name";

/// A new folder for the results, and its name.
fn begin(out: &Path, what: &'static str) -> Result<()> {
    fs::create_dir(out).context(what)?;
    let at = std::time::UNIX_EPOCH.elapsed()?.as_nanos();
    let name = hash(&(out.canonicalize()?, at, std::process::id()))?;
    Ok(fs::write(out.join(NAME), &name[..12])?)
}

/// The runs of one experiment. The folder of its results gives them their names, so the
/// same command finds what it has paid for already.
struct Runs<'a> {
    state: &'a Path,
    prefix: Option<String>,
}

impl<'a> Runs<'a> {
    /// Before it has begun its folder is not there, and neither is a run.
    fn new(state: &'a Path, out: &Path) -> Result<Self> {
        let prefix = match out.symlink_metadata() {
            Ok(_) => Some(match fs::read_to_string(out.join(NAME)) {
                Ok(name) => name.trim().to_owned(),
                // An older Spool made it.
                Err(_) => hash(&out.canonicalize()?)?[..12].to_string(),
            }),
            Err(_) => None,
        };
        Ok(Self { state, prefix })
    }

    fn record(&self, name: &str) -> Result<Option<Record>> {
        let Some(prefix) = &self.prefix else {
            return Ok(None);
        };
        let path = run_dir(self.state, &format!("{prefix}-{name}"))?.join("record.json");
        path.try_exists()?.then(|| read(&path)).transpose()
    }

    /// A run without a result goes on with the choice that it began with.
    fn take(
        &self,
        engine: &Engine,
        name: &str,
        choose: impl FnOnce() -> Result<Choice>,
    ) -> Result<Record> {
        let prefix = self.prefix.as_ref().context("missing output directory")?;
        let choice = match self.record(name)? {
            Some(_) => None,
            None => Some(choose()?),
        };
        engine.execute(&format!("{prefix}-{name}"), choice)
    }
}

/// What an experiment has not paid for yet.
#[derive(Default)]
struct Left<'a> {
    train: Vec<(&'a Task, &'a Action)>,
    control: Vec<&'a Task>,
    challenger: Vec<&'a Task>,
}

impl<'a> Left<'a> {
    fn new(
        pool: &'a Pool,
        state: &Path,
        out: &Path,
        base: &Policy,
        round: &'a Round,
    ) -> Result<Self> {
        let runs = Runs::new(state, out)?;
        let open = |name: String| -> Result<bool> {
            Ok(!runs.record(&name)?.is_some_and(|r| has_result(&r)))
        };
        // It is there once the training has ended.
        let chosen = out.join(CHALLENGER);
        let chosen: Option<Policy> = chosen.is_file().then(|| read(&chosen)).transpose()?;
        let same = |family: &str| {
            let new = chosen.as_ref().and_then(|c| c.routes.get(family));
            new == Some(base.routes.get(family).unwrap_or(&pool.default))
        };
        let mut left = Self::default();
        for (i, task) in round.train.iter().enumerate() {
            for (j, action) in pool.actions.values().enumerate() {
                if open(format!("train-{i}-{j}"))? {
                    left.train.push((task, action));
                }
            }
        }
        for (i, task) in round.test.iter().enumerate() {
            if open(format!("test-{i}-a"))? {
                left.control.push(task);
            }
            if !same(&task.mission.family) && open(format!("test-{i}-b"))? {
                left.challenger.push(task);
            }
        }
        Ok(left)
    }
}

fn contained(base: &Path, path: &Path) -> Result<PathBuf> {
    let joined = base.join(path);
    let resolved = joined
        .canonicalize()
        .with_context(|| format!("resolve {}", joined.display()))?;
    let root = base
        .join(".")
        .canonicalize()
        .with_context(|| format!("resolve {}", base.display()))?;
    ensure!(
        resolved.starts_with(root),
        "{} escapes its specification directory",
        path.display()
    );
    Ok(resolved)
}

fn load_task(path: &Path, label: PathBuf) -> Result<Task> {
    let mission: Mission = read(path)?;
    let dir = path.parent().unwrap();
    let files = mission.snapshot(dir)?;
    let verifier = mission.verifier(dir)?;
    let id = hash(&files)?;
    Ok(Task {
        path: label,
        mission,
        files,
        verifier,
        id,
    })
}

fn load(base: &Path, paths: &[PathBuf], seen: &mut BTreeSet<String>) -> Result<Vec<Task>> {
    paths
        .iter()
        .map(|p| {
            let task = load_task(&contained(base, p)?, p.clone())?;
            // Keep the path-sensitive ID for audit, but compare multisets of
            // contents to catch renames and reorderings between splits.
            let mut contents: Vec<_> = task.files.values().map(|v| digest(v.as_bytes())).collect();
            contents.sort_unstable();
            ensure!(
                seen.insert(hash(&contents)?),
                "repeated source snapshot across experiment: {}",
                p.display()
            );
            Ok(task)
        })
        .collect()
}

fn engine<'a>(
    pool: &'a Pool,
    state: &'a Path,
    permissions: &'a crate::Permissions,
    task: &'a Task,
) -> Engine<'a> {
    Engine {
        pool,
        state,
        permissions,
        mission: &task.mission,
        files: task.files.clone(),
        verifier: task.verifier.clone(),
        plans: Default::default(),
    }
}

// The challenger isn't selected until after training, and a matching control
// action is not run twice. For each test, sum the readers and writer sharing
// a cap before taking the maximum across the other actions.
// Two groups can debit the same window, and group and window IDs can coincide.
fn check_challenger(
    pool: &Pool,
    ledger: &Ledger,
    base: &Policy,
    test: &[&Task],
    at: u64,
) -> Result<()> {
    #[derive(Ord, PartialOrd, Eq, PartialEq)]
    enum Cap<'a> {
        Group(&'a str),
        Window(&'a str),
    }
    let mut required = BTreeMap::<Cap, u64>::new();
    for task in test {
        let control = base
            .routes
            .get(&task.mission.family)
            .unwrap_or(&pool.default);
        let mut maxima = BTreeMap::<Cap, u64>::new();
        for (name, action) in &pool.actions {
            if name == control {
                continue;
            }
            let attempts = action.funded_attempts(pool, &task.mission);
            let mut costs = BTreeMap::<Cap, u64>::new();
            for key in action.readers.iter().chain([&action.writer]) {
                let worker = &pool.resources[key];
                // An action's total funded cost is bounded by the u32 budget.
                let units = attempts * u64::from(worker.units);
                *costs.entry(Cap::Group(&worker.group)).or_default() += units;
                for id in ledger.usage.windows(pool, key)? {
                    *costs.entry(Cap::Window(id)).or_default() += units;
                }
            }
            for (cap, cost) in costs {
                let maximum = maxima.entry(cap).or_default();
                *maximum = (*maximum).max(cost);
            }
        }
        for (cap, units) in maxima {
            let total = required.entry(cap).or_default();
            *total = total.checked_add(units).context("panel cost overflow")?;
        }
    }
    for (cap, units) in required {
        match cap {
            Cap::Group(id) => {
                let spent = ledger.spent.get(id).copied().unwrap_or_default();
                ensure!(
                    pool.groups[id].limit.saturating_sub(spent) >= units,
                    "insufficient panel quota in group {id}"
                );
            }
            Cap::Window(id) => ensure!(
                !ledger.unavailable.contains(id) && ledger.usage.remaining(pool, id, at)? >= units,
                "insufficient panel quota in window {id}"
            ),
        }
    }
    Ok(())
}

// A passing source gives no evidence and would abort a paid panel.
// A cycle checks every round with this before its first round spends.
fn check_failing(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    task: &Task,
) -> Result<()> {
    ensure!(
        !engine(pool, state, permissions, task).check(&task.files)?,
        "task {} already passes",
        task.path.display()
    );
    Ok(())
}

// Every action must be able to take the task. This never contacts a worker.
// A cycle checks every round with this before its first round spends.
fn check_panel(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    task: &Task,
) -> Result<()> {
    let offline = crate::Permissions {
        all_in: false,
        live: false,
        allow: permissions.allow.clone(),
    };
    let (e, at) = (engine(pool, state, &offline, task), now());
    let choice = e.preview(
        Some(&pool.default),
        None,
        false,
        (&e.ledger(at)?, at),
        false,
    )?;
    ensure!(
        choice.excluded.is_empty(),
        "incomplete panel for {}: {:?}",
        task.path.display(),
        choice.excluded
    );
    Ok(())
}

// Some action must be able to take follow-up work, whichever route is learned.
// A cycle checks this before its first round spends. It contacts no worker.
fn check_work(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    task: &Task,
) -> Result<()> {
    let offline = crate::Permissions {
        all_in: false,
        live: false,
        allow: permissions.allow.clone(),
    };
    let (e, at) = (engine(pool, state, &offline, task), now());
    let ledger = e.ledger(at)?;
    let can = |name: &String| {
        e.preview(Some(name), None, false, (&ledger, at), false)
            .is_ok()
    };
    ensure!(
        pool.actions.keys().any(can),
        "no action can take work {}",
        task.path.display()
    );
    Ok(())
}

fn resolve_base(pool: &Pool, incumbent: Option<Policy>) -> Result<Policy> {
    let pool_sha256 = hash(pool)?;
    let base = incumbent.unwrap_or(Policy {
        version: 1,
        pool_sha256: pool_sha256.clone(),
        routes: Map::new(),
    });
    ensure!(
        base.version == 1 && base.pool_sha256 == pool_sha256,
        "wrong incumbent revision"
    );
    ensure!(
        base.routes.values().all(|a| pool.actions.contains_key(a)),
        "unknown incumbent action"
    );
    Ok(base)
}

fn check_quota(pool: &Pool, state: &Path, base: &Policy, left: &Left) -> Result<()> {
    let mut ledger = Ledger::load(state)?;
    // Use one instant throughout the projection. A rollover while calculating
    // costs must not erase debits from earlier arms of this same panel.
    let at = now();
    let mut project = |action: &Action, task: &Task| -> Result<()> {
        for _ in 0..action.funded_attempts(pool, &task.mission) {
            ledger.stage_at(pool, &action.readers, at)?;
            ledger.stage_at(pool, std::slice::from_ref(&action.writer), at)?;
        }
        Ok(())
    };
    for (task, action) in &left.train {
        project(action, task)?;
    }
    for task in &left.control {
        let name = base
            .routes
            .get(&task.mission.family)
            .unwrap_or(&pool.default);
        project(&pool.actions[name], task)?;
    }
    check_challenger(pool, &ledger, base, &left.challenger, at)
}

// A campaign must be able to start every arm. Check grants and context
// without launching workers. Project every permitted attempt on the panel.
// A snapshot cannot guarantee future capacity, health or brief sizes.
fn preflight(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    base: &Policy,
    round: &Round,
    out: &Path,
    checked: bool,
) -> Result<usize> {
    // Validate every panel member before contacting even one worker.
    let tasks = || round.train.iter().chain(&round.test);
    for task in tasks() {
        check_panel(pool, state, permissions, task)?;
    }
    let peak = pool
        .actions
        .values()
        .map(|a| a.readers.len().max(1))
        .max()
        .unwrap_or(1);
    let left = Left::new(pool, state, out, base, round)?;
    check_quota(pool, state, base, &left)?;
    check_health(pool, state, permissions)?;
    // Checks can be slow, so run them only once the whole panel fits.
    if !checked {
        for task in tasks() {
            check_failing(pool, state, permissions, task)?;
        }
    }
    Ok(peak)
}

fn check_health(pool: &Pool, state: &Path, permissions: &crate::Permissions) -> Result<()> {
    let panel = pool
        .actions
        .values()
        .flat_map(|a| a.readers.iter().chain([&a.writer]));
    let observations = crate::health::inspect(pool, state, permissions, panel);
    for a in pool.actions.values() {
        crate::health::require(
            &observations,
            permissions,
            a.readers.iter().chain([&a.writer]),
        )?;
    }
    Ok(())
}

// A cycle checks every round with this before its first round spends.
fn check_samples(pool: &Pool, floor: usize, train: &[Task], test: &[Task]) -> Result<()> {
    ensure!(
        floor > 0 && pool.actions.len() >= 2,
        "supply a sample floor and at least two actions"
    );
    ensure!(!train.is_empty(), "supply at least one training task");
    let families: BTreeSet<_> = train
        .iter()
        .chain(test)
        .map(|t| t.mission.family.clone())
        .collect();
    for family in families {
        for (name, split) in [("train", train), ("test", test)] {
            let count = split.iter().filter(|t| t.mission.family == family).count();
            ensure!(
                count >= floor,
                "insufficient samples for {family} in {name}: found {count}, need {floor}. Add tasks or lower minimum_per_family."
            );
        }
    }
    Ok(())
}

struct Round {
    train: Vec<Task>,
    test: Vec<Task>,
    floor: usize,
}

fn load_round(pool: &Pool, path: &Path, seen: &mut BTreeSet<String>) -> Result<Round> {
    let spec: Experiment = read(path)?;
    let parent = path.parent().unwrap();
    let train = load(parent, &spec.train, seen)?;
    let test = load(parent, &spec.test, seen)?;
    let floor = spec.minimum_per_family;
    check_samples(pool, floor, &train, &test)?;
    Ok(Round { train, test, floor })
}

/// What an experiment was asked. It is there from before its first call.
const INPUTS: &str = "inputs.json";
/// What the training chose.
const CHALLENGER: &str = "challenger.json";
/// The last file of an experiment or a cycle.
const REPORT: &str = "report.json";

// Checks and probes can be slow, so refuse a used directory before them. One where an
// experiment broke off has the inputs and no report, and the same command goes on with it.
fn check_unended(out: &Path, first: &Path) -> Result<()> {
    let on = |name: &Path| out.join(name).is_file();
    ensure!(
        out.symlink_metadata().is_err() || (on(first) && !on(REPORT.as_ref())),
        "{} is already there. Name another output directory.",
        out.display()
    );
    Ok(())
}

pub fn experiment(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    path: &Path,
    out: &Path,
    incumbent: Option<Policy>,
) -> Result<Value> {
    check_unended(out, INPUTS.as_ref())?;
    let round = load_round(pool, path, &mut BTreeSet::new())?;
    let base = resolve_base(pool, incumbent)?;
    trial(pool, state, permissions, round, out, base, false)
}

// A cycle has already seen these exact sources fail, so it sets `checked`.
fn trial(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    round: Round,
    out: &Path,
    base: Policy,
    checked: bool,
) -> Result<Value> {
    let start = Instant::now();
    let asked = |tasks: &[Task]| -> Result<Vec<_>> {
        let one = |t| engine(pool, state, permissions, t).input_hash();
        tasks.iter().map(one).collect()
    };
    let inputs = json!({"train":asked(&round.train)?,"test":asked(&round.test)?,
        "minimum_per_family":round.floor,"incumbent_sha256":hash(&base)?});
    let resumed = out.symlink_metadata().is_ok();
    if resumed {
        ensure!(
            read::<Value>(&out.join(INPUTS))? == inputs,
            "{} began with other jobs, another pool or another --incumbent. Go on with those, \
             or name another output directory",
            out.display()
        );
        if out.join(REPORT).is_file() {
            return read(&out.join(REPORT));
        }
    }
    let peak = preflight(pool, state, permissions, &base, &round, out, checked)?;
    if !resumed {
        begin(out, "use a fresh experiment output directory")?;
    }
    let _held = lock(&out.join("lock"))?;
    save(&out.join("incumbent.json"), &base)?;
    save(&out.join(INPUTS), &inputs)?;
    let Round { train, test, floor } = round;
    let runs = Runs::new(state, out)?;
    let mut data = fs::File::create(out.join("train.jsonl"))?;
    let mut scores: Map<Map<Score>> = Map::new();
    let mut training_units = 0u64;
    let mut training_runs = 0usize;
    for (i, t) in train.iter().enumerate() {
        let e = engine(pool, state, permissions, t);
        for (j, name) in pool.actions.keys().enumerate() {
            let r = runs.take(&e, &format!("train-{i}-{j}"), || {
                e.choose(Some(name), None, false)
            })?;
            scores
                .entry(t.mission.family.clone())
                .or_default()
                .entry(name.clone())
                .or_default()
                .add(&r)?;
            training_units += r.units;
            training_runs += 1;
            writeln!(
                data,
                "{}",
                json!({"task":t.id,"family":t.mission.family,"goal":t.mission.goal,
                "split":"train","action":name,"verified":r.status=="verified","units":r.units})
            )?;
        }
    }
    data.sync_all()?;
    let mut candidate = base.clone();
    for (family, arms) in &scores {
        let mut best = base.routes.get(family).unwrap_or(&pool.default);
        for (arm, score) in arms {
            if score.better(&arms[best]) {
                best = arm;
            }
        }
        candidate.routes.insert(family.clone(), best.clone());
    }
    save(&out.join(CHALLENGER), &candidate)?;
    let mut total = Paired::default();
    let mut by_family = Map::<Paired>::new();
    let mut pairs = Vec::new();
    for (i, t) in test.iter().enumerate() {
        let e = engine(pool, state, permissions, t);
        let run = |policy: &Policy, arm: &str| -> Result<Record> {
            runs.take(&e, &format!("test-{i}-{arm}"), || {
                e.choose(None, Some(policy), false)
            })
        };
        // Two runs of one action compare nothing, so one record serves both arms.
        let before = base.routes.get(&t.mission.family).unwrap_or(&pool.default);
        let (a, b) = if candidate.routes.get(&t.mission.family) == Some(before) {
            (run(&base, "a")?, None)
        } else if i % 2 == 0 {
            (run(&base, "a")?, Some(run(&candidate, "b")?))
        } else {
            let b = run(&candidate, "b")?;
            (run(&base, "a")?, Some(b))
        };
        let b = b.as_ref().unwrap_or(&a);
        total.add(&a, b)?;
        by_family
            .entry(t.mission.family.clone())
            .or_default()
            .add(&a, b)?;
        pairs.push(
            json!({"family":t.mission.family,"task":t.id,"input_sha256":a.input_sha256,
            "control":{"run":a.id,"action":a.action,"status":a.status,"units":a.units},
            "challenger":{"run":b.id,"action":b.action,"status":b.status,"units":b.units}}),
        );
    }
    // Each kind of job for itself. The gain of one pays for no other, and the loss of one takes
    // no gain from another.
    let mut chosen = base.clone();
    for (family, pair) in &mut by_family {
        pair.promoted = pair.losses == 0 && pair.challenger.better(&pair.control);
        if pair.promoted {
            let route = candidate.routes[family].clone();
            chosen.routes.insert(family.clone(), route);
        }
    }
    let promoted = by_family.values().any(|pair| pair.promoted);
    let report = json!({
        "control":total.control, "challenger":total.challenger, "regressions":total.losses,
        "wins":total.wins, "losses":total.losses, "ties":total.ties, "by_family":by_family,
        "coverage":{
            "train_tasks":train.len(), "training_runs":training_runs,
            "expected_training_runs":train.len() * pool.actions.len(),
            "test_tasks":test.len(), "completed_pairs":pairs.len()
        },
        "training_units":training_units, "peak_requested_parallelism":peak,
        // Nobody knows how long the part took that broke off.
        "elapsed_ms":(!resumed).then(|| start.elapsed().as_millis()), "promoted":promoted,
        "active_sha256":hash(&chosen)?, "training":scores, "pairs":pairs, "minimum_per_family":floor
    });
    save(&out.join("active.json"), &chosen)?;
    save(&out.join(REPORT), &report)?;
    Ok(report)
}

fn write_task(root: &Path, task: &Value, live: bool) -> Result<PathBuf> {
    let name = task["id"].as_str().context("missing id")?;
    let dir = root.join(name);
    fs::create_dir(&dir)?;
    fs::write(dir.join("solution.py"), task["source"].as_str().unwrap())?;
    let mut goal = task["goal"].as_str().context("missing goal")?.to_string();
    let fixture = if live {
        goal.push_str(" Make the smallest single operator or single value correction to the code. Preserve all remaining text including indentation, names and comments. Do not rewrite the function.");
        let reference = dir.join("expected");
        fs::write(
            &reference,
            task["reference"].as_str().context("missing reference")?,
        )?;
        reference
    } else {
        let cases = dir.join("cases.json");
        save(&cases, &task["cases"])?;
        cases
    };
    let path = dir.join("mission.json");
    save(
        &path,
        &json!({
            "version":1, "family":task["family"], "goal":goal, "root":".",
            "files":["solution.py"], "writable":["solution.py"],
            "verify":[crate::transport::PYTHON,"-I","-S",root.join("check.py"),fixture],
            "verify_files":[root.join("check.py"),fixture],
            "budget":3, "timeout_ms":if live {120000} else {10000}
        }),
    )?;
    Ok(path)
}

fn demo_pool(root: &Path, model: Option<&str>, port: Option<u16>) -> Result<Pool> {
    fs::write(root.join("worker.py"), include_str!("../bench/worker.py"))?;
    let rule = |name: &str| {
        json!({
            "group":"cpu","units":1,"context_bytes":32768,"probe":true,
            "command":[crate::transport::PYTHON,"-I","-S",root.join("worker.py"),name]
        })
    };
    let mut resources = Map::from([("quick".into(), rule("quick"))]);
    let mut actions = Map::from([("solo".into(), json!({"writer":"quick"}))]);
    if let Some(model) = model {
        // Never run a model's proposal through the Python execution harness.
        fs::write(root.join("check.py"), include_str!("../bench/exact.py"))?;
        fs::write(
            root.join("adapter.py"),
            include_str!("../adapters/worker.py"),
        )?;
        let provider = if port.is_some() { "local" } else { "ollama" };
        resources.insert(
            "model".into(),
            json!({
                "group":"cpu","units":3,"context_bytes":32768,"probe":true,
                "command":[crate::transport::PYTHON,"-I",root.join("adapter.py"),provider,"--model",model,
                           "--port",port.unwrap_or(11434).to_string()]
            }),
        );
        actions.insert("model".into(), json!({"writer":"model"}));
    } else {
        fs::write(root.join("check.py"), include_str!("../bench/check.py"))?;
        for key in ["boundary", "reduction", "editor"] {
            resources.insert(key.into(), rule(key));
        }
        actions.insert(
            "pair".into(),
            json!({"readers":["boundary","reduction"],"writer":"editor"}),
        );
    }
    Ok(serde_json::from_value(json!({
        "version":1, "resources":resources, "actions":actions, "default":"solo",
        "groups":{"cpu":{"slots":2,"limit":1000,"billing":"local"}}
    }))?)
}

pub fn up(dir: &Path, model: Option<&str>, port: Option<u16>, probe: bool) -> Result<Value> {
    let permissions = crate::Permissions {
        all_in: false,
        allow: vec![],
        live: probe,
    };
    if let Some(id) = model {
        ensure!(
            !id.trim().is_empty() && !id.starts_with('-') && !id.chars().any(char::is_control),
            "invalid local model ID"
        );
        ensure!(
            port.is_some()
                || !["-cloud", ":cloud"]
                    .iter()
                    .any(|s| id.to_ascii_lowercase().ends_with(s)),
            "choose a local Ollama model"
        );
    }
    ensure!(
        !dir.exists(),
        "{} is already there. Delete it or name another folder.",
        dir.display()
    );
    let python =
        crate::transport::isolated_python("import sys; sys.exit(sys.version_info < (3, 9))")
            .is_some_and(|mut command| command.status().is_ok_and(|status| status.success()));
    ensure!(python, "install Python 3.9 or newer to run the Spool demo");
    fs::create_dir(dir).context("choose a new demo directory")?;
    // Inside a project, none of the example belongs into its next commit.
    fs::write(dir.join(".gitignore"), "*\n")?;
    let root = dir.canonicalize()?;
    let state = root.join(".spool");
    let live = model.is_some();
    let pool = demo_pool(&root, model, port)?;
    pool.validate()?;
    save(&root.join("pool.json"), &pool)?;
    let mut spec = json!({"train":[],"test":[],"minimum_per_family":1});
    for text in DEMO_TASKS {
        let task: Value = serde_json::from_str(text)?;
        let path = write_task(&root, &task, live)?;
        spec[task["split"].as_str().unwrap()]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
    }
    let path = root.join("experiment.json");
    save(&path, &spec)?;
    let out = root.join("trial");
    let report = experiment(&pool, &state, &permissions, &path, &out, None)?;
    let active: Policy = read(&out.join("active.json"))?;
    let next = write_task(
        &root,
        &json!({"id":"next","family":"topology",
        "goal":"Return the earliest tick when all upstream workers have finished before the next stage. Ignore offline workers with a negative time. Return 0 for an empty stage.",
        "source":"def solve(times):\n    return min((t for t in times if t >= 0), default=0)\n",
        "reference":"def solve(times):\n    return max((t for t in times if t >= 0), default=0)\n",
        "cases":[{"args":[[]],"expected":0},{"args":[[3,8,5]],"expected":8},{"args":[[-1,5,9]],"expected":9}]}),
        live,
    )?;
    let loaded = load_task(&next, next.clone())?;
    let e = engine(&pool, &state, &permissions, &loaded);
    let r = e.execute("next", Some(e.choose(None, Some(&active), false)?))?;
    ensure!(
        report["active_sha256"] == r.policy_sha256,
        "follow-up policy changed"
    );
    if !live {
        ensure!(
            r.status == "verified" && report["promoted"] == true,
            "offline demo failed"
        );
    }
    let change = crate::patch::changed_lines(&state, &next, "next").ok();
    Ok(json!({
        "summary":story(&root, model, &report, r.status == "verified", change),
        "directory":root,"status":r.status,
        "check":if live {"reference_text"} else {"python_cases"},
        "control":report["control"],"challenger":report["challenger"],
        "promoted":report["promoted"],"report":out.join("report.json"),
        "next":r.summary(&run_dir(&state,"next")?)?
    }))
}

/// What happened, for a person.
fn story(
    root: &Path,
    model: Option<&str>,
    report: &Value,
    fixed: bool,
    change: Option<String>,
) -> String {
    let names = match model {
        None => ["One quick writer", "Two readers and a writer"],
        Some(model) => ["A small script", model],
    };
    // The second way goes only to the kinds of bug where it was better for practice. The
    // first one did the others, and what it did is no result of a model.
    let pairs = report["pairs"].as_array().map_or(&[][..], Vec::as_slice);
    let second = pairs
        .iter()
        .filter(|p| p["challenger"]["run"] != p["control"]["run"]);
    let asked = second.count();
    let practice = model.is_some() && asked == 0;
    let mut out = "Spool tried two ways to fix three small bugs".to_owned();
    out += if practice {
        " for practice.\n\n"
    } else {
        ".\n\n"
    };
    let sides = if practice {
        ["solo", "model"].map(|way| {
            let kinds = report["training"].as_object().into_iter().flatten();
            let sum = |what: &str| {
                kinds
                    .clone()
                    .filter_map(|(_, k)| k[way][what].as_u64())
                    .sum()
            };
            [sum("verified"), sum("tasks"), sum("units")]
        })
    } else {
        ["control", "challenger"].map(|side| {
            ["verified", "tasks", "units"].map(|what| report[side][what].as_u64().unwrap_or(0))
        })
    };
    for (i, (name, [done, tasks, units])) in names.iter().zip(sides).enumerate() {
        let name = match i == 1 && model.is_some() && !practice && asked < pairs.len() {
            true => format!("{name}, for {asked} of them"),
            false => (*name).to_owned(),
        };
        out += &format!("  {name:<26}  fixed {done} of {tasks} for {units} units\n");
    }
    out += if practice {
        "\nThe second was no better at any of them, so Spool did not use it again. \
         It used the first way"
    } else if report["promoted"] == true {
        "\nIt kept the second way and used it"
    } else {
        "\nThe second was no better, so it kept the first and used it"
    };
    out += " on a new bug. ";
    out += match (fixed, &change) {
        (true, Some(_)) => "The test passed:\n\n",
        (true, None) => "The test passed.\n",
        (false, _) => "That one is still broken.\n\n",
    };
    if fixed && change.is_none() && crate::transport::program("git").is_none() {
        let cd = crate::init::cd(root);
        return format!(
            "{out}\nGit is not installed here. Spool needs it to show a change and to work on a \
             project.\nInstall it, then print the change:\n  {cd}\n  \
             spool patch next/mission.json --id next\n\n{}",
            crate::help::make()
        );
    }
    for line in change.iter().flat_map(|c| c.lines()) {
        out += &format!("{line}\n");
    }
    out + &format!(
        "\nPrint it as a Git patch:\n  {}\n  spool patch next/mission.json --id next\n\n{}",
        crate::init::cd(root),
        crate::help::make()
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cycle {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    #[schemars(length(min = 1))]
    rounds: Vec<PathBuf>,
    #[schemars(length(min = 1))]
    work: Vec<PathBuf>,
}

// A finite, operator-supplied curriculum bounds autonomy. A task used for
// confirmation cannot become evidence again by moving it to another round.
pub fn cycle(
    pool: &Pool,
    state: &Path,
    permissions: &crate::Permissions,
    path: &Path,
    out: &Path,
    incumbent: Option<Policy>,
) -> Result<Value> {
    check_unended(out, &Path::new("round-1").join(INPUTS))?;
    let spec: Cycle = read(path)?;
    ensure!(
        spec.version == 1 && !spec.rounds.is_empty() && !spec.work.is_empty(),
        "cycle v1 needs experiments and follow-up work"
    );
    let parent = path.parent().unwrap();
    let mut rounds = Vec::new();
    let mut seen = BTreeSet::new();
    for name in &spec.rounds {
        let round = load_round(pool, &contained(parent, name)?, &mut seen)?;
        for task in round.train.iter().chain(&round.test) {
            check_panel(pool, state, permissions, task)?;
        }
        rounds.push(round);
    }
    let work = load(parent, &spec.work, &mut seen)?;
    for task in &work {
        check_work(pool, state, permissions, task)?;
    }
    let mut policy = resolve_base(pool, incumbent)?;
    let left = Left::new(pool, state, &out.join("round-1"), &policy, &rounds[0])?;
    check_quota(pool, state, &policy, &left)?;
    check_health(pool, state, permissions)?;
    for round in &rounds {
        for task in round.train.iter().chain(&round.test) {
            check_failing(pool, state, permissions, task)?;
        }
    }
    if out.symlink_metadata().is_err() {
        begin(out, "use a fresh cycle output directory")?;
    }
    let mut history = vec![];
    for (index, tasks) in rounds.into_iter().enumerate() {
        let round = out.join(format!("round-{}", index + 1));
        let report = match trial(pool, state, permissions, tasks, &round, policy, true) {
            Ok(report) => report,
            Err(err) => {
                if index == 0 && !round.exists() {
                    let _ = fs::remove_file(out.join(NAME)).and_then(|()| fs::remove_dir(out));
                }
                return Err(err);
            }
        };
        policy = read(&round.join("active.json"))?;
        ensure!(
            hash(&policy)? == report["active_sha256"],
            "active policy changed"
        );
        history.push(json!({"generation":index+1,"promoted":report["promoted"],
            "active_sha256":report["active_sha256"],"report":round.join(REPORT)}));
        save(&out.join("history.json"), &history)?;
        save(&out.join("active.json"), &policy)?;
    }
    let runs = Runs::new(state, out)?;
    let mut receipts = vec![];
    let mut status = "already_passing".to_owned();
    for (index, task) in work.iter().enumerate() {
        let engine = engine(pool, state, permissions, task);
        let record = runs.take(&engine, &format!("work-{index}"), || {
            engine.choose(None, Some(&policy), false)
        })?;
        receipts.push(record.summary(&run_dir(state, &record.id)?)?);
        save(&out.join("work.json"), &receipts)?;
        match record.status.as_str() {
            "already_passing" => {}
            "verified" => status = record.status,
            _ => {
                status = record.status;
                break;
            }
        }
    }
    let mut report = json!({"status":status,"history":history,"work":receipts});
    if matches!(status.as_str(), "verified" | "already_passing" | "failed") {
        save(&out.join(REPORT), &report)?;
    } else {
        report["next"] = json!("The same command goes on from there and pays for nothing again");
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_demo_examples_match_their_checkers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let pool = demo_pool(root, None, None)?;
        let state = root.join(".spool");
        fs::create_dir(&state)?;
        let permissions = crate::Permissions {
            all_in: false,
            allow: vec![],
            live: false,
        };
        for text in DEMO_TASKS {
            let task: Value = serde_json::from_str(text)?;
            let path = write_task(root, &task, false)?;
            let loaded = load_task(&path, path.clone())?;
            let e = engine(&pool, &state, &permissions, &loaded);
            for (field, expected) in [("reference", true), ("mutant", false), ("source", false)] {
                let files =
                    Map::from([("solution.py".into(), task[field].as_str().unwrap().into())]);
                assert_eq!(e.check(&files)?, expected, "{}: {field}", task["id"]);
            }
        }
        Ok(())
    }
}

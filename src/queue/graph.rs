//! A big task as jobs that wait for each other, added with one command. Whoever writes the plan,
//! mostly an agent, can only name what the limits allow, and those are written by a person.
use super::*;
use crate::spec::{self, unique_map};
use serde_json::from_value;

const MOST: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    version: u8,
    root: PathBuf,
    files: Vec<String>,
    writable: Vec<String>,
    #[serde(deserialize_with = "unique_map")]
    checks: Map<Vec<String>>,
    /// The one of these checks that judges the whole task.
    full_check: String,
    budget: u64,
    // These go into every mission as they are.
    #[serde(default)]
    verify_files: Option<Value>,
    #[serde(default)]
    timeout_ms: Option<Value>,
    #[serde(default)]
    allow_resources: Option<Value>,
    #[serde(default)]
    requires: Option<Value>,
    #[serde(default)]
    public: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    version: u8,
    jobs: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    id: String,
    family: String,
    goal: String,
    /// All that the limits allow, if it does not say.
    #[serde(default)]
    files: Option<Vec<String>>,
    writable: Vec<String>,
    check: String,
    budget: u32,
    #[serde(default)]
    after: Vec<String>,
    #[serde(default)]
    attempts: Option<u8>,
}

/// A part that is ready to be added, after all that it waits for.
struct Ready {
    part: Part,
    snapshot: Snapshot,
}

/// Each part after those that it waits for, or why there is no such order.
fn ordered(mut left: Vec<Part>) -> Result<(Vec<Part>, Map<BTreeSet<String>>)> {
    let names: BTreeSet<_> = left.iter().map(|part| part.id.clone()).collect();
    for part in &left {
        if let Some(name) = part.after.iter().find(|name| !names.contains(*name)) {
            bail!("{} waits for {name}, which the plan does not have", part.id);
        }
    }
    let (mut order, mut behind) = (vec![], Map::<BTreeSet<String>>::new());
    while !left.is_empty() {
        let free = |part: &Part| part.after.iter().all(|name| behind.contains_key(name));
        let Some(at) = left.iter().position(free) else {
            let names: Vec<_> = left.iter().map(|part| part.id.as_str()).collect();
            bail!("these jobs wait for each other: {}", names.join(", "));
        };
        let part = left.remove(at);
        let mut all: BTreeSet<_> = part.after.iter().cloned().collect();
        all.extend(part.after.iter().flat_map(|name| behind[name].clone()));
        behind.insert(part.id.clone(), all);
        order.push(part);
    }
    Ok((order, behind))
}

/// What one part may do, held against the limits.
fn allowed(part: &Part, limits: &Limits) -> Result<()> {
    let id = &part.id;
    for file in part.files.iter().flatten() {
        ensure!(
            limits.files.contains(file),
            "{id} reads {file}, which the limits do not allow"
        );
    }
    for file in &part.writable {
        ensure!(
            limits.writable.contains(file),
            "{id} writes {file}, which the limits do not allow"
        );
    }
    ensure!(
        limits.checks.contains_key(&part.check),
        "{id} asks for the check {}, which the limits do not have",
        part.check
    );
    Ok(())
}

/// Whether the plan as a whole makes sense: no two parts get in each other's way, and the last
/// one shows that all of it works.
fn together(parts: &[Part], behind: &Map<BTreeSet<String>>, last: &str, l: &Limits) -> Result<()> {
    for (at, one) in parts.iter().enumerate() {
        for two in parts[at + 1..]
            .iter()
            .filter(|two| !behind[&two.id].contains(&one.id))
        {
            if let Some(file) = one.writable.iter().find(|file| two.writable.contains(file)) {
                bail!(
                    "{} and {} both write {file}, and neither waits for the other",
                    one.id,
                    two.id
                );
            }
        }
    }
    let alone = |part: &&Part| part.id != last && !behind[last].contains(&part.id);
    if let Some(part) = parts.iter().find(alone) {
        bail!(
            "the last job has to put everything together, and {last} does not wait for {}",
            part.id
        );
    }
    let part = parts.iter().find(|part| part.id == last);
    let part = part.context("a plan has at least one job")?;
    let files = part.files.as_ref().unwrap_or(&l.files);
    if let Some(file) = l.files.iter().find(|file| !files.contains(file)) {
        bail!("the full check judges every file, and {last} does not get {file}");
    }
    let planned: u64 = parts.iter().map(|part| u64::from(part.budget)).sum();
    ensure!(
        planned <= l.budget,
        "the jobs may spend {planned} units together, and the limits allow {}",
        l.budget
    );
    Ok(())
}

fn mission(part: &Part, limits: &Limits, last: bool) -> Result<Mission> {
    let mut mission = json!({
        "version": 1,
        "family": part.family,
        "root": limits.root,
        "goal": part.goal,
        "files": part.files.as_ref().unwrap_or(&limits.files),
        "writable": part.writable,
        "verify": limits.checks[&part.check],
        "budget": part.budget,
    });
    if let Some(attempts) = part.attempts {
        mission["attempts"] = json!(attempts);
    }
    for (name, value) in [
        ("verify_files", &limits.verify_files),
        ("timeout_ms", &limits.timeout_ms),
        ("allow_resources", &limits.allow_resources),
        ("requires", &limits.requires),
        ("public", &limits.public),
    ] {
        if let Some(value) = value {
            mission[name] = value.clone();
        }
    }
    // A job that only takes something away has nothing that fails in the full check before. So it
    // can have a check of its own, and the full one has to pass beside that.
    if last && part.check != limits.full_check {
        let most = mission.get("timeout_ms").cloned();
        mission["guards"] = json!([{"verify":limits.checks[&limits.full_check],
            "timeout_ms":most.unwrap_or(json!(spec::ten_minutes()))}]);
    }
    from_value(mission).with_context(|| format!("{} is no job that Spool knows", part.id))
}

/// Reads the plan and every file that it is about, once.
fn load(plan: &Path, limits: &Path, pool: &Pool) -> Result<(Vec<Ready>, String, Limits)> {
    let (plan, at) = (find(plan)?, find(limits)?);
    let plan: Plan = read(&plan).context("cannot read the plan")?;
    let limits: Limits = read(&at).context("cannot read the limits")?;
    ensure!(
        plan.version == 1 && limits.version == 1,
        "expected a plan and limits with version 1"
    );
    ensure!(
        (1..=MOST).contains(&plan.jobs.len()),
        "a plan has 1 to {MOST} jobs"
    );
    let stray = |file: &&String| !limits.files.contains(file);
    if let Some(file) = limits.writable.iter().find(stray) {
        bail!("`writable` of the limits names {file}, which `files` does not have");
    }
    ensure!(
        limits.checks.contains_key(&limits.full_check),
        "`full_check` has to be the name of one of the `checks`"
    );
    let mut names = BTreeSet::new();
    for part in &plan.jobs {
        validate_id(&part.id)?;
        ensure!(
            names.insert(&part.id),
            "the plan has two jobs called {}",
            part.id
        );
        allowed(part, &limits)?;
    }
    let last = plan.jobs.last().map(|part| part.id.clone());
    let last = last.context("a plan has at least one job")?;
    let (order, behind) = ordered(plan.jobs)?;
    together(&order, &behind, &last, &limits)?;
    let parent = at.parent().context("missing parent")?;
    let mut seen = Map::<String>::new();
    let mut ready = vec![];
    for part in order {
        let mission = mission(&part, &limits, part.id == last)?;
        mission.check_public(parent)?;
        let of = || format!("{} cannot be added", part.id);
        let snapshot = Snapshot::frozen(mission, parent, pool).with_context(of)?;
        for (name, text) in &snapshot.files {
            // All of them begin from the same project.
            let first = seen.entry(name.clone()).or_insert_with(|| text.clone());
            ensure!(
                first == text,
                "{name} changed while the plan was read. Add it again"
            );
        }
        ready.push(Ready { part, snapshot });
    }
    Ok((ready, last, limits))
}

fn told(ready: &[Ready], limits: &Limits) -> Value {
    let planned: u64 = ready.iter().map(|r| u64::from(r.part.budget)).sum();
    let row = |r: &Ready| json!({"id":r.part.id, "after":r.part.after, "budget":r.part.budget});
    let jobs: Vec<_> = ready.iter().map(row).collect();
    json!({"version":1, "jobs":jobs, "planned":planned, "allowed":limits.budget})
}

/// Says what a plan would add. Adds nothing.
pub(super) fn inspect(plan: &Path, limits: &Path, pool: &Pool) -> Result<Value> {
    let (ready, _, limits) = load(plan, limits, pool)?;
    Ok(told(&ready, &limits))
}

/// Adds every job of a plan. The same command again adds only what is missing.
pub(super) fn add(q: &Queue, s: &Submission, limits: &Path, pool: &Pool) -> Result<Value> {
    let name = s.id.as_deref().context("missing ID")?;
    let plan = s.mission.as_deref().context("missing plan")?;
    let (mut ready, last, limits) = load(plan, limits, pool)?;
    let mut said = told(&ready, &limits);
    let own = |part: &str| format!("{name}-{part}");
    let all: BTreeSet<_> = ready.iter().map(|r| own(&r.part.id)).collect();
    for id in &all {
        q.free_name(id)?;
    }
    if let Some(id) = s.after.iter().find(|id| all.contains(*id)) {
        bail!("{id} is a job of this plan. Name what it waits for there");
    }
    let wait = |r: &mut Ready, id: &str| {
        let after: Vec<_> = match &r.part.after[..] {
            [] => s.after.clone(),
            after => after.iter().map(|part| own(part)).collect(),
        };
        after::wait_for(q, id, &after, &mut r.snapshot, pool)
    };
    // If one of the names is taken, or one of the checks cannot do its work, nothing is added.
    let mut known = BTreeSet::new();
    for r in &mut ready {
        let id = own(&r.part.id);
        if !r.part.after.is_empty() {
            after::tells_apart(&id, &r.snapshot, pool)?;
        }
        if q.has_job(&id)? {
            wait(r, &id)
                .and_then(|()| q.duplicate(&id, &r.snapshot.identity, s.priority))
                .with_context(|| {
                    format!(
                        "{id} is in the queue already, with another mission or from other files. \
                         Give this plan another --id"
                    )
                })?;
            known.insert(id);
        }
    }
    let mut added = vec![];
    for mut r in ready {
        let id = own(&r.part.id);
        if !known.contains(&id) {
            wait(&mut r, &id)?;
            q.publish(id.clone(), s.priority, r.snapshot)?;
            added.push(id);
        }
    }
    let jobs = crate::trace::many(added.len() as u64, "job");
    let land = format!("spool queue land {}", own(&last));
    let over = known.iter().filter_map(|id| after::over(q, id));
    let over: String = over.map(|ended| format!(" {ended}")).collect();
    let says = match (added.is_empty(), over.is_empty()) {
        (false, _) => format!("Added {jobs}. {}", q.next()?),
        (true, true) => format!("All of {name} is in the queue already."),
        (true, false) => format!("{name} was added already."),
    };
    said["summary"] = json!(format!("{says}{over} Once all have passed: `{land}`"));
    (said["id"], said["added"], said["land"]) = (json!(name), json!(added), json!(land));
    Ok(said)
}

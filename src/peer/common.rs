//! What two factories have in common. After one took a checkpoint of the other, both go on.
//! When they come together again, this tells what changed on which side since.
use super::checkpoint::{CAMPAIGNS, Checkpoint, Job};
use crate::{
    queue::{Entry, Status},
    quota::Usage,
    spec::hash,
    store::Ledger,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The mark that says whether the queue is paused, and the one for each agent that is off.
const PAUSED: &str = "paused";
const OFF: &str = "off/";
/// The marks of the plans begin with this.
const PLANS: &str = "plans/";
/// How often one of the two took a checkpoint of the other. Their clocks can differ.
const TIMES: &str = "times";

/// The marks of a checkpoint that was taken, by what they are of, such as `jobs/ID`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Common {
    /// By the clock of the computer that wrote it.
    pub made_at: u64,
    pub marks: BTreeMap<String, String>,
    /// What each account had spent.
    pub spent: BTreeMap<String, u64>,
    /// What was used of each limit.
    #[serde(default, skip_serializing_if = "Usage::is_empty")]
    pub usage: Usage,
}

impl Common {
    pub fn of(checkpoint: &Checkpoint) -> Result<Self> {
        let mut marks = BTreeMap::new();
        for job in &checkpoint.jobs {
            // The files it works on never change without its receipt.
            let own = job.files.iter().filter(|(name, _)| !name.contains('/'));
            let own: BTreeMap<_, _> = own.collect();
            marks.insert(format!("jobs/{}", job.id), hash(&own)?);
        }
        for (folder, named) in checkpoint.named() {
            for one in named {
                marks.insert(format!("{folder}/{}", one.id), hash(&one.body)?);
            }
        }
        let ledger = checkpoint.capacity.clone();
        let ledger: Ledger = ledger
            .map_or_else(|| Ok(<_>::default()), serde_json::from_value)
            .context("invalid checkpoint")?;
        marks.insert(PAUSED.into(), checkpoint.paused.to_string());
        let off = ledger.off.iter();
        marks.extend(off.map(|name| (format!("{OFF}{name}"), "true".into())));
        Ok(Self {
            made_at: checkpoint.made_at,
            marks,
            spent: ledger.spent,
            usage: ledger.usage,
        })
    }

    /// Whether it has a job.
    pub fn jobs(&self) -> bool {
        self.marks.keys().any(|key| key.starts_with("jobs/"))
    }

    fn on(&self, switch: &str) -> bool {
        self.marks.get(switch).is_some_and(|mark| mark == "true")
    }

    fn times(&self) -> u64 {
        let times = self.marks.get(TIMES).and_then(|mark| mark.parse().ok());
        times.unwrap_or_default()
    }

    /// Notes that this comes after all of these.
    pub fn follow(&mut self, known: &[&Common]) {
        let last = known.iter().map(|c| c.times()).max().unwrap_or_default();
        self.marks.insert(TIMES.into(), (last + 1).to_string());
    }

    /// Of a checkpoint that is taken only in part so far, what a person switched is already here.
    pub fn switches(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let all = self.marks.iter();
        let all = all.filter(|(key, _)| !key.contains('/') || key.starts_with(OFF));
        all.map(|(key, mark)| (key.clone(), mark.clone()))
    }
}

/// What comes from a checkpoint into a factory that goes on itself.
pub struct Choice {
    pub taken: BTreeSet<String>,
    /// Jobs that both have done something for.
    pub both: Vec<String>,
    /// Pieces here that nobody needs any more.
    pub vain: Vec<String>,
    /// What both had spent when they last had the same.
    pub spent: BTreeMap<String, u64>,
    /// What both had used of each limit then.
    pub usage: Usage,
    /// Whether the queue is paused from now on, and which agents are off.
    pub paused: bool,
    pub off: BTreeSet<String>,
}

#[cfg(test)]
thread_local! {
    static MARK_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `known` are the marks that both once had. What changed on one side only is taken from there.
/// `guests` are the jobs here that were added there.
pub fn choose(
    ours: &Checkpoint,
    theirs: &Checkpoint,
    known: &[&Common],
    guests: &BTreeSet<String>,
) -> Result<Choice> {
    let (here, there) = (Common::of(ours)?, Common::of(theirs)?);
    let mut marks = HashSet::new();
    for pair in known.iter().flat_map(|c| &c.marks) {
        #[cfg(test)]
        MARK_CHECKS.set(MARK_CHECKS.get() + 1);
        marks.insert(pair);
    }
    let old = |key: &String, mark: &String| {
        #[cfg(test)]
        MARK_CHECKS.set(MARK_CHECKS.get() + 1);
        marks.contains(&(key, mark))
    };
    let mut jobs = None;
    let index = || (by_id(&ours.jobs), by_id(&theirs.jobs));
    // The jobs there that are a piece of another one and not the same here, each with the whole.
    let mut pieces = HashMap::new();
    let mut wholes: HashMap<String, Pieces> = HashMap::new();
    for (key, new) in &there.marks {
        let own = here.marks.get(key);
        let Some(id) = key.strip_prefix("jobs/").filter(|_| own != Some(new)) else {
            continue;
        };
        let (ours, theirs) = jobs.get_or_insert_with(index);
        // A job that somebody added here can have the same name.
        if let Some(whole) = whole_of(id, theirs)
            && (own.is_none() || whole_of(id, ours).as_ref() == Some(&whole))
        {
            let all = wholes.entry(whole.clone()).or_default();
            all.torn |= own.is_some_and(|own| !old(key, own) && !old(key, new));
            all.ahead += far(id, theirs) - far(id, ours);
            pieces.insert(id, whole);
        }
    }
    let mut taken = BTreeSet::new();
    let mut both = Vec::new();
    // Each step of a plan builds on the words of the one before. So where a plan is not the same
    // on both, all of its jobs come from where the plan does.
    let mut plans = HashMap::new();
    // The last piece of a job that was split is made of what the others wrote. So where both went
    // on with them, all come from where the whole does. Once that has ended here, it needs no more.
    let mut sides = HashMap::new();
    let mut all: Vec<_> = there.marks.iter().collect();
    all.sort_by_key(|(key, _)| match key.strip_prefix("jobs/") {
        Some(id) => 1 + u8::from(pieces.contains_key(id)),
        None => u8::from(!key.starts_with(PLANS)),
    });
    for (key, new) in all {
        let own = here.marks.get(key);
        let job = key.strip_prefix("jobs/");
        let with = job.filter(|_| own != Some(new)).and_then(|id| {
            if let Some(whole) = pieces.get(id) {
                let (ours, theirs) = jobs.get_or_insert_with(index);
                // Once nothing here can use it any more, one that ended comes along as it is.
                let past = || own.is_none() && over(whole, ours) && over(id, theirs);
                return sides.get(&**whole).map(|side| *side || past());
            }
            if plans.is_empty() {
                return None;
            }
            let (_, theirs) = jobs.get_or_insert_with(index);
            let plan = receipt(theirs.get(id)?).ok()?.plan?;
            plans.get(&*plan).copied()
        });
        let mut twice = false;
        let better = match own {
            None => true,
            Some(own) if own == new => false,
            // Its jobs were approved for what it says, on either side.
            Some(_) if key.split('/').next() == Some(CAMPAIGNS) => {
                bail!("{key} is another campaign here")
            }
            Some(own) if old(key, own) => match job {
                Some(id) if !guests.contains(id) => {
                    let (ours, theirs) = jobs.get_or_insert_with(index);
                    !left_alone(id, ours, theirs)?
                }
                _ => true,
            },
            Some(_) => match job {
                // Only a job can be better there after it changed here.
                Some(id) if !old(key, new) => {
                    twice = true;
                    both.push(id.to_owned());
                    let (ours, theirs) = jobs.get_or_insert_with(index);
                    with.map_or_else(|| further(id, ours, theirs), Ok)?
                }
                _ => false,
            },
        };
        let better = with.unwrap_or(better);
        if let (Some(plan), Some(own)) = (key.strip_prefix(PLANS), own)
            && own != new
        {
            plans.insert(plan, better);
        }
        if let Some((id, all)) = job.and_then(|id| Some((id, wholes.get(id)?))) {
            let (ours, _) = jobs.get_or_insert_with(index);
            let ended = !better && over(id, ours);
            let side = match own == Some(new) {
                true if !ended => all.torn.then_some(all.ahead > 0),
                _ => (twice || all.torn || with.is_some() || ended).then_some(better),
            };
            sides.extend(side.map(|side| (id, side)));
        }
        if better {
            taken.insert(key.clone());
        }
    }
    both.sort();
    // What only this side still has to do for a job whose end comes from there.
    let vain = ours.jobs.iter().filter(|job| {
        let (ours, theirs) = jobs.get_or_insert_with(index);
        let ends = |whole: String| {
            let key = format!("jobs/{whole}");
            let same = taken.contains(&key) || here.marks.get(&key) == there.marks.get(&key);
            same && over(&whole, theirs)
        };
        !there.marks.contains_key(&format!("jobs/{}", job.id))
            && receipt(job).is_ok_and(|job| job.open())
            && whole_of(&job.id, ours).is_some_and(ends)
    });
    let vain = vain.map(|job| job.id.clone()).collect();
    let mut spent = BTreeMap::new();
    for (group, units) in known.iter().flat_map(|c| &c.spent) {
        let most: &mut u64 = spent.entry(group.clone()).or_default();
        *most = (*most).max(*units);
    }
    // Of what they had in common more than once the last one counts, and that has the most calls.
    let calls = |c: &&&Common| c.spent.values().sum::<u64>();
    let usage = known.iter().max_by_key(calls);
    let usage = usage.map_or_else(Usage::default, |c| c.usage.clone());
    // A switch has two sides only, so the last time that they had the same tells who used it since.
    let last = known.iter().filter(|c| c.marks.contains_key(PAUSED));
    let last = last.max_by_key(|c| c.times());
    let on = |switch: &String| {
        let (own, new) = (here.on(switch), there.on(switch));
        if own == last.is_some_and(|c| c.on(switch)) {
            new
        } else {
            own
        }
    };
    let mut off: BTreeSet<_> = here.switches().map(|(switch, _)| switch).collect();
    // An older program said nothing about the agents. Then the ones here stay as they are.
    if last.is_some() || ours.jobs.is_empty() {
        off.extend(there.switches().map(|(switch, _)| switch));
        off.retain(on);
    }
    let off = off.iter().filter_map(|switch| switch.strip_prefix(OFF));
    Ok(Choice {
        taken,
        both,
        vain,
        spent,
        usage,
        paused: on(&PAUSED.into()),
        off: off.map(str::to_owned).collect(),
    })
}

pub fn receipt(job: &Job) -> Result<Entry> {
    receipt_in(&job.files)
}

pub fn receipt_in(files: &BTreeMap<String, String>) -> Result<Entry> {
    let text = files.get("receipt.json").context("missing receipt")?;
    serde_json::from_str(text).context("invalid receipt")
}

type Jobs<'a> = HashMap<&'a str, &'a Job>;

fn by_id(jobs: &[Job]) -> Jobs<'_> {
    let mut index = Jobs::with_capacity(jobs.len());
    for job in jobs {
        // A search by name would find the first job.
        index.entry(&job.id).or_insert(job);
    }
    index
}

/// The pieces of a job that was split, as far as they are not the same on both.
#[derive(Default)]
struct Pieces {
    /// Both did something for one of them.
    torn: bool,
    /// How much further they are there than here.
    ahead: i64,
}

/// The job that this one is a piece of.
fn whole_of(id: &str, jobs: &Jobs<'_>) -> Option<String> {
    let of = |id: &str| Some(receipt(jobs.get(id)?).ok()?.piece_of()?.to_owned());
    let mut whole = of(id)?;
    // That one can be a piece itself. It has the longer name then, so this ends.
    while let Some(next) = of(&whole).filter(|next| next.len() < whole.len()) {
        whole = next;
    }
    Some(whole)
}

fn over(id: &str, jobs: &Jobs<'_>) -> bool {
    let job = jobs.get(id).and_then(|job| receipt(job).ok());
    job.is_some_and(|job| job.status.finished())
}

/// How far a piece is: not there yet, there, ended or done.
fn far(id: &str, jobs: &Jobs<'_>) -> i64 {
    let job = jobs.get(id).and_then(|job| receipt(job).ok());
    job.map_or(0, |job| 1 + end(&job))
}

/// How good the end of a job is, if it has one.
fn end(job: &Entry) -> i64 {
    match job.status {
        Status::Verified | Status::AlreadyPassing => 2,
        status if status.finished() => 1,
        _ => 0,
    }
}

/// Whether a job from here could only not begin there, where its files or programs are missing.
/// Then it goes on here as it was.
fn left_alone(id: &str, ours: &Jobs<'_>, theirs: &Jobs<'_>) -> Result<bool> {
    let job = |from: &Jobs<'_>| receipt(from.get(id).context("missing job")?);
    let (own, new) = (job(ours)?, job(theirs)?);
    let reason = new.reason.as_deref();
    let stuck = reason == Some("other_computer")
        || new.status == Status::Held
            && matches!(reason, Some("input_changed" | "execution_error"));
    Ok(stuck && own.open() && new.units == own.units)
}

/// Whether a job that both worked on has the better end there.
fn further(id: &str, ours: &Jobs<'_>, theirs: &Jobs<'_>) -> Result<bool> {
    let job = |from: &Jobs<'_>| receipt(from.get(id).context("missing job")?);
    let (own, new) = (job(ours)?, job(theirs)?);
    ensure!(
        own.identity.as_added().input_sha256 == new.identity.as_added().input_sha256,
        "both have a job called {id}, and they are not the same. Restore this checkpoint into a \
         new factory"
    );
    Ok(end(&new) > end(&own))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reconciles_many_changed_plans_with_one_index() -> Result<()> {
        let checkpoint = |step: fn(usize) -> u8| -> serde_json::Result<Checkpoint> {
            let plans: Vec<_> = (0..200)
                .map(|id| json!({"id": id.to_string(), "body": {"step": step(id)}}))
                .collect();
            serde_json::from_value(json!({
                "version": 1, "paused": false, "jobs": [], "active": [],
                "plans": plans, "registered": [], "runs": []
            }))
        };
        let ours = checkpoint(|_| 1)?;
        let theirs = checkpoint(|_| 2)?;
        let earlier = Common::of(&checkpoint(|id| if id < 100 { 1 } else { 2 })?)?;
        // Each earlier checkpoint remembers a different plan.
        let history: Vec<_> = earlier
            .marks
            .into_iter()
            .map(|pair| Common {
                marks: BTreeMap::from([pair]),
                ..Common::default()
            })
            .collect();
        let known: Vec<_> = history.iter().collect();

        MARK_CHECKS.set(0);
        let choice = choose(&ours, &theirs, &known, &BTreeSet::new())?;
        let expected = (0..100).map(|id| format!("plans/{id}")).collect();
        assert_eq!(choice.taken, expected);
        let checks = MARK_CHECKS.get();
        let limit = known.len() + theirs.plans.len();
        assert!(
            (1..=limit).contains(&checks),
            "{checks} mark checks, limit {limit}"
        );
        Ok(())
    }

    #[test]
    fn conflicts_check_the_first_job_here_before_the_one_there() -> Result<()> {
        let jobs: Vec<Job> = serde_json::from_value(json!([
            {"id": "same", "files": {}},
            {"id": "same", "files": {"receipt.json": "invalid"}}
        ]))?;
        let ours = by_id(&jobs);
        let theirs = by_id(&jobs[1..]);
        let error = |id, here, there| further(id, here, there).unwrap_err().to_string();
        assert_eq!(error("same", &ours, &theirs), "missing receipt");
        assert_eq!(error("same", &theirs, &ours), "invalid receipt");
        assert_eq!(error("absent", &ours, &theirs), "missing job");
        Ok(())
    }
}

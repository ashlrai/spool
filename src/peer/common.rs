//! What two factories have in common. After one took a checkpoint of the other, both go on.
//! When they come together again, this tells what changed on which side since.
use super::checkpoint::{CAMPAIGNS, Checkpoint};
use crate::{
    queue::{Entry, Status},
    spec::hash,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The marks of a checkpoint that was taken, by what they are of, such as `jobs/ID`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Common {
    /// By the clock of the computer that wrote it.
    pub made_at: u64,
    pub marks: BTreeMap<String, String>,
    /// What each account had spent.
    pub spent: BTreeMap<String, u64>,
}

impl Common {
    pub fn of(checkpoint: &Checkpoint) -> Result<Self> {
        let mut marks = BTreeMap::new();
        for job in &checkpoint.jobs {
            // The files it works on never change.
            let own = job.files.iter().filter(|(name, _)| !name.contains('/'));
            let own: BTreeMap<_, _> = own.collect();
            marks.insert(format!("jobs/{}", job.id), hash(&own)?);
        }
        for (folder, named) in checkpoint.named() {
            for one in named {
                marks.insert(format!("{folder}/{}", one.id), hash(&one.body)?);
            }
        }
        let spent = checkpoint.capacity.as_ref().map(|all| all["spent"].clone());
        Ok(Self {
            made_at: checkpoint.made_at,
            marks,
            spent: serde_json::from_value(spent.unwrap_or_else(|| Value::Object(<_>::default())))
                .context("invalid checkpoint")?,
        })
    }
}

/// What comes from a checkpoint into a factory that goes on itself.
pub struct Choice {
    pub taken: BTreeSet<String>,
    /// Jobs that both have done something for.
    pub both: Vec<String>,
    /// What both had spent when they last had the same.
    pub spent: BTreeMap<String, u64>,
}

/// `known` are the marks that both once had. What changed on one side only is taken from there.
pub fn choose(ours: &Checkpoint, theirs: &Checkpoint, known: &[&Common]) -> Result<Choice> {
    let (here, there) = (Common::of(ours)?, Common::of(theirs)?);
    let old = |key: &String, mark: &String| known.iter().any(|c| c.marks.get(key) == Some(mark));
    let mut taken = BTreeSet::new();
    let mut both = Vec::new();
    for (key, new) in &there.marks {
        let better = match here.marks.get(key) {
            None => true,
            Some(own) if own == new => false,
            // Its jobs were approved for what it says, on either side.
            Some(_) if key.starts_with(CAMPAIGNS) => bail!("{key} is another campaign here"),
            Some(own) if old(key, own) => true,
            Some(_) if old(key, new) => false,
            Some(_) => match key.strip_prefix("jobs/") {
                Some(id) => {
                    both.push(id.to_owned());
                    further(id, ours, theirs)?
                }
                // It says how far its jobs are, and the next step looks at them.
                None => false,
            },
        };
        if better {
            taken.insert(key.clone());
        }
    }
    let mut spent = BTreeMap::new();
    for (group, units) in known.iter().flat_map(|c| &c.spent) {
        let most: &mut u64 = spent.entry(group.clone()).or_default();
        *most = (*most).max(*units);
    }
    Ok(Choice { taken, both, spent })
}

/// Whether a job that both worked on has the better end there.
fn further(id: &str, ours: &Checkpoint, theirs: &Checkpoint) -> Result<bool> {
    let entry = |from: &Checkpoint| -> Result<Entry> {
        let job = from.jobs.iter().find(|job| job.id == id);
        let text = job.and_then(|job| job.files.get("receipt.json"));
        serde_json::from_str(text.context("missing receipt")?).context("invalid receipt")
    };
    let (own, new) = (entry(ours)?, entry(theirs)?);
    ensure!(
        own.identity.input_sha256 == new.identity.input_sha256,
        "both have a job called {id}, and they are not the same. Restore this checkpoint into a \
         new factory"
    );
    let end = |job: &Entry| match job.status {
        Status::Verified | Status::AlreadyPassing => 2,
        status if status.finished() => 1,
        _ => 0,
    };
    Ok(end(&new) > end(&own))
}

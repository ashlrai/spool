use super::*;
use crate::{
    lead::acts,
    spec::{Mission, identifier, read},
};
use std::collections::BTreeMap;

pub(in crate::map) fn decision_id(id: &str) -> Option<usize> {
    let (turn, n) = id.rsplit_once('.')?;
    identifier(turn).ok()?;
    n.parse::<usize>().ok().filter(|n| (1..=8).contains(n))
}

/// The milestone that a text says it belongs to, such as "Part of #12, milestone 3".
/// Only the numbers are taken, because anybody can have written the rest.
fn milestone(text: &str) -> Option<String> {
    let number = |text: &str| {
        let end = text.find(|c: char| !c.is_ascii_digit());
        let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
        Some((digits.parse::<u32>().ok()?, rest.to_owned()))
    };
    text.split("Part of #").skip(1).find_map(|rest| {
        let (whole, rest) = number(rest)?;
        let (part, _) = number(rest.strip_prefix(", milestone ")?)?;
        Some(format!("{part} of #{whole}"))
    })
}

impl World<'_> {
    /// What only the issue of a change says. The request of its job still quotes it.
    pub fn issue(&self, change: &mut Thing) {
        if !change.facts.contains_key("issue") || identifier(change.name()).is_err() {
            return;
        }
        let job = self.state.join("queue/jobs").join(change.name());
        let asked = read::<Mission>(&job.join("mission.json"));
        if let Some(milestone) = asked.ok().and_then(|asked| milestone(&asked.goal)) {
            change.facts.insert("milestone".into(), json!(milestone));
        }
    }

    /// What the log of each loop has. With `past` also what only the history has.
    pub fn changes(&mut self, past: bool) -> Result<()> {
        if self.changes_read && (self.past_read || !past) {
            return Ok(());
        }
        self.things.retain(|t| t.kind() != "change");
        let mut rows = BTreeMap::new();
        for (job, mut facts, repairs, undo) in improve::map_changes(self.state) {
            facts["from"] = json!("improvement loop's progress log");
            let at = facts["at"].as_u64();
            let row = (Thing::new("change", &job, facts), repairs, undo);
            let old = rows.entry(job).or_insert_with(|| row.clone());
            if old.0.facts.get("at").and_then(Value::as_u64) <= at {
                *old = row;
            }
        }
        if past {
            let (landed, back_to) = improve::map_past(self.state);
            self.back_to = back_to;
            self.past_read = true;
            // A repair names the commit, and the log names the job.
            let mut jobs: BTreeMap<_, _> = landed
                .iter()
                .filter_map(|l| Some((l.facts["commit"].as_str()?.to_owned(), l.name.clone())))
                .collect();
            for (job, (thing, ..)) in &rows {
                jobs.insert(thing.says("commit").into(), job.clone());
            }
            // The newest comes first, and it is the one that counts. The log knows more.
            for of in landed {
                let target = of.repairs.and_then(|commit| jobs.get(&commit).cloned());
                let row = || (Thing::new("change", &of.name, of.facts), target, of.undo);
                rows.entry(of.name.clone()).or_insert_with(row);
            }
        }
        if !rows.is_empty() {
            self.read_jobs()?;
        }
        let jobs: BTreeSet<_> = self
            .jobs
            .iter()
            .flatten()
            .map(|(j, _)| j.id.as_str())
            .collect();
        let repairs: Vec<_> = rows
            .iter()
            .filter(|(job, (thing, target, _))| {
                thing.says("state") == "landed"
                    && target
                        .as_ref()
                        .is_some_and(|t| t != *job && rows.contains_key(t))
            })
            .map(|(job, (_, target, undo))| (job.clone(), target.clone().unwrap(), *undo))
            .collect();
        let gone = repairs.iter().filter(|(_, _, undo)| *undo);
        let gone: BTreeSet<_> = gone.map(|(_, target, _)| target.clone()).collect();
        let known: BTreeSet<_> = self.things.iter().map(|t| t.id.clone()).collect();
        for (job, (thing, _, undo)) in &mut rows {
            if !*undo && jobs.contains(job.as_str()) {
                thing
                    .links
                    .push((Relation::Brought.words()[1], format!("job:{job}")));
            }
            for (field, relation) in [("writer", Relation::Wrote), ("reviewer", Relation::Judged)] {
                let agent = format!("agent:{}", thing.says(field));
                if known.contains(&agent) {
                    thing.links.push((relation.words()[1], agent));
                } else if let Some(name) = thing.facts.remove(field) {
                    thing.facts.insert(format!("outside_{field}"), name);
                }
            }
            if thing.says("state") == "landed" && thing.facts.contains_key("fault") {
                thing.facts.insert("outcome".into(), json!("faulty"));
            }
        }
        for (job, target, undo) in repairs {
            let (fix, _, _) = rows.get_mut(&job).expect("repair");
            let at = fix.facts["at"].clone();
            let relation = if undo {
                Relation::TookBack
            } else {
                Relation::Repaired
            };
            let [there, back] = relation.words();
            fix.links.push((there, format!("change:{target}")));
            let (original, _, _) = rows.get_mut(&target).expect("original");
            original.links.push((back, format!("change:{job}")));
            // A repair that was taken back itself left the fault where it was.
            if original.says("state") == "landed"
                && !gone.contains(&job)
                && original.facts.get("outcome_at").and_then(Value::as_u64) <= at.as_u64()
            {
                original.facts.insert(
                    "outcome".into(),
                    json!(if undo { "taken_back" } else { "repaired" }),
                );
                original.facts.insert("outcome_at".into(), at);
            }
        }
        self.things.extend(rows.into_values().map(|(t, _, _)| t));
        self.changes_read = true;
        Ok(())
    }

    pub fn decisions(&mut self) -> Result<()> {
        if self.decisions_read {
            return Ok(());
        }
        let rows = acts::rows(self.state);
        if rows
            .values()
            .any(|r| r.map_target().is_some_and(|(k, _)| k == "job"))
        {
            self.read_jobs()?;
        }
        let jobs: BTreeSet<_> = self
            .jobs
            .iter()
            .flatten()
            .map(|(j, _)| j.id.as_str())
            .collect();
        let mut things = vec![];
        for (id, row) in rows {
            if decision_id(&id) != Some(row.n) {
                continue;
            }
            let mut facts = row.map_facts();
            facts["from"] = json!("leader's decision log");
            let mut thing = Thing::new("decision", &id, facts);
            if let Some((kind, name)) = row.map_target() {
                let id = format!("{kind}:{name}");
                if self.find(&id).is_some() || kind == "job" && jobs.contains(name) {
                    thing.links.push((Relation::About.words()[0], id));
                }
            }
            things.push(thing);
        }
        self.things.extend(things);
        self.decisions_read = true;
        Ok(())
    }

    pub fn history_links(&mut self, id: &str) {
        if !id.starts_with("job:") {
            return;
        }
        let links: Vec<_> = self
            .things
            .iter()
            .filter(|t| matches!(t.kind(), "change" | "decision"))
            .flat_map(|t| {
                t.links.iter().filter_map(move |(word, target)| {
                    if target != id {
                        return None;
                    }
                    let relation = [Relation::Brought, Relation::About]
                        .into_iter()
                        .find(|r| r.words().contains(word))?;
                    Some((relation, t.id.clone()))
                })
            })
            .collect();
        for (relation, source) in links {
            if relation == Relation::Brought {
                self.link(id, relation, &source);
            } else {
                self.link(&source, relation, id);
            }
        }
    }

    pub fn path_links(&mut self, id: &str) {
        let Some(thing) = self.find(id) else { return };
        if !matches!(thing.kind(), "change" | "decision") {
            return;
        }
        for (word, other) in thing.links.clone() {
            if let Some(job) = other.strip_prefix("job:") {
                if self.find(&other).is_none()
                    && let Ok(mut job) = self.job(job)
                {
                    self.detail(&mut job, true);
                    self.enter(job);
                }
                self.history_links(&other);
            }
            for relation in [Relation::Wrote, Relation::Judged, Relation::About] {
                let [there, back] = relation.words();
                if other.starts_with("agent:") && word == back {
                    self.link(&other, relation, id);
                } else if other.starts_with("agent:") && word == there {
                    self.link(id, relation, &other);
                }
            }
        }
    }

    pub fn change_cost(&mut self, id: &str) -> Result<()> {
        let Some(job) = self.find(id).and_then(|change| {
            change
                .links
                .iter()
                .find(|(word, _)| *word == Relation::Brought.words()[1])
                .and_then(|(_, job)| job.strip_prefix("job:"))
                .map(str::to_owned)
        }) else {
            return Ok(());
        };
        self.read_jobs()?;
        let Some((entry, _)) = self
            .jobs
            .iter()
            .flatten()
            .find(|(entry, _)| entry.id == job)
        else {
            return Ok(());
        };
        let mut facts = json!({});
        costs(&mut facts, &entry.spent);
        let facts = Thing::new("change", "", facts).facts;
        if let Some(change) = self.things.iter_mut().find(|t| t.id == id) {
            change.facts.extend(facts);
        }
        Ok(())
    }
}

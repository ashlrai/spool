//! Makes the map from the records that exist. What a question does not need is not read.
mod changes;

pub(super) use changes::decision_id;

use super::{broken::broken, words::Relation};
use crate::{
    Permissions, activity, analytics, compute, fleet, health, holdings, integrations, leftover,
    meter,
    models::{name, pick},
    queue::{self, Entry, Status, improve},
    sign_ins,
    spec::{Map, Pool},
    store::{Ledger, Record, now, record_head, run_dir, spread},
    teammates, trace,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// The most of a record that is read.
const MOST: u64 = 8 * 1024 * 1024;
/// Jobs that ended with version 0.1.11 or older say nothing about what they took, so their records
/// are read. No more than so many, or a question would take seconds.
const OLDER: usize = 500;

#[derive(Clone, Default)]
pub struct Thing {
    /// Its kind and its name, such as `account:claude`. It stays the same.
    pub id: String,
    pub facts: Map<Value>,
    pub links: Vec<(&'static str, String)>,
    /// The folder of its run, if it is a job.
    run: Option<PathBuf>,
}

impl Thing {
    pub fn new(kind: &str, name: &str, facts: Value) -> Self {
        let Value::Object(facts) = facts else {
            unreachable!("facts have names")
        };
        Self {
            id: format!("{kind}:{name}"),
            facts: facts.into_iter().filter(|(_, v)| !v.is_null()).collect(),
            ..Self::default()
        }
    }

    pub fn kind(&self) -> &str {
        self.id.split_once(':').map_or("", |(kind, _)| kind)
    }

    pub fn name(&self) -> &str {
        self.id.split_once(':').map_or("", |(_, name)| name)
    }

    pub fn says(&self, fact: &str) -> &str {
        self.facts.get(fact).and_then(Value::as_str).unwrap_or("")
    }

    pub fn number(&self, fact: &str) -> Option<f64> {
        self.facts.get(fact).and_then(Value::as_f64)
    }
}

/// What happened in one stretch of time.
#[derive(Clone, Default)]
struct Sum {
    jobs: u64,
    good: u64,
    failed: u64,
    uncounted: u64,
    took: activity::Spent,
}

impl Sum {
    fn told(&self) -> Value {
        let mut row = json!({"jobs":self.jobs});
        for (name, n) in [
            ("good", self.good),
            ("failed", self.failed),
            ("calls", self.took.calls),
            ("tokens", self.took.tokens),
            ("cost_micro_usd", self.took.micro_usd),
            ("unpriced_calls", self.took.unpriced),
            ("uncounted_jobs", self.uncounted),
        ] {
            if n > 0 {
                row[name] = json!(n);
            }
        }
        row
    }
}

/// The last hour, day and week, and the day before.
const TIMES: [(&str, u64, u64); 4] = [
    ("hour", HOUR, 0),
    ("day", DAY, 0),
    ("day_before", 2 * DAY, DAY),
    ("week", 7 * DAY, 0),
];

pub struct World<'a> {
    pool: &'a Pool,
    state: &'a Path,
    ledger: Ledger,
    pub at: u64,
    pub things: Vec<Thing>,
    jobs: Option<Vec<(Entry, String)>>,
    loops: Option<Vec<Value>>,
    changes_read: bool,
    /// Whether the changes are also those that only the history of a project has.
    past_read: bool,
    /// How far back that goes, where older ones exist.
    pub back_to: Option<u64>,
    decisions_read: bool,
    /// By the ID of a thing. All jobs together have none.
    numbers: Option<Map<[Sum; 4]>>,
}

/// The limit of an account that runs out first. That is not always the one with the least
/// left, which can start over long before. A limit of one model says nothing about the rest.
fn first_out(limits: &[Value]) -> Option<&Value> {
    let tightest = limits.iter().find(|l| l["tightest"] == true);
    let gone = |l: &&Value| {
        ["used_up", "blocked"]
            .iter()
            .any(|state| l["state"] == *state)
    };
    let ends = |l: &&Value| l["only_for"].is_null() && l["runs_out_at"].is_u64();
    let soonest = limits.iter().filter(ends);
    let soonest = soonest.min_by_key(|l| l["runs_out_at"].as_u64());
    tightest.filter(gone).or(soonest).or(tightest)
}

/// A percentage with no more digits than anybody reads.
fn share(percent: &Value) -> Option<f64> {
    percent.as_f64().map(|n| (n * 100.0).round() / 100.0)
}

fn slug(name: &str) -> String {
    let words = name.to_lowercase();
    let words = words.split(|c: char| !c.is_alphanumeric() && c != '.');
    words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

impl<'a> World<'a> {
    /// All but the jobs. It takes a few small files.
    pub fn new(pool: &'a Pool, state: &'a Path) -> Result<Self> {
        let mut world = Self {
            pool,
            state,
            ledger: Ledger::load(state)?,
            at: now(),
            things: vec![],
            jobs: None,
            loops: None,
            changes_read: false,
            past_read: false,
            back_to: None,
            decisions_read: false,
            numbers: None,
        };
        world.computers()?;
        world.agents()?;
        world.teammates();
        world.faults();
        Ok(world)
    }

    pub fn find(&self, id: &str) -> Option<&Thing> {
        self.things.iter().find(|t| t.id == id)
    }

    /// A job that was asked for, and who did it.
    pub fn enter(&mut self, job: Thing) {
        let (id, links) = (job.id.clone(), job.links.clone());
        self.add(job);
        for (word, agent) in links {
            let mut both = [Relation::Did, Relation::WorksOn].into_iter();
            let relation = both.find(|r| r.words()[1] == word).expect("relation");
            self.link(&agent, relation, &id);
        }
    }

    fn add(&mut self, thing: Thing) {
        if self.find(&thing.id).is_none() {
            self.things.push(thing);
        }
    }

    /// Both ends know of it.
    fn link(&mut self, from: &str, relation: Relation, to: &str) {
        let [there, back] = relation.words();
        for (own, word, other) in [(from, there, to), (to, back, from)] {
            let thing = self.things.iter_mut().find(|t| t.id == own);
            let new = |t: &&mut Thing| !t.links.iter().any(|l| l.0 == word && l.1 == other);
            if let Some(thing) = thing.filter(new) {
                thing.links.push((word, other.into()));
            }
        }
    }

    fn maker(&mut self, name: &str, of: &str) {
        let maker = Thing::new("maker", &slug(name), json!({"name":name}));
        let id = maker.id.clone();
        self.add(maker);
        self.link(&id, Relation::Made, of);
    }

    fn tool(&mut self, id: &str) -> String {
        let name = crate::agents::get(id).map_or(id, |a| &a.name);
        self.add(Thing::new("tool", id, json!({"name":name})));
        format!("tool:{id}")
    }

    fn model(&mut self, id: &str, words: &Value) -> String {
        let facts = json!({"name":words["name"]});
        let model = Thing::new("model", without(id, words["effort"].as_str()), facts);
        let own = model.id.clone();
        self.add(model);
        if let Some(maker) = words["mark"].as_str().and_then(name::maker) {
            self.maker(maker, &own);
        }
        own
    }

    fn computers(&mut self) -> Result<()> {
        let hosts = fleet::machines(self.pool);
        let read = compute::report(self.pool, self.state, hosts.clone(), false)?;
        for host in hosts {
            let row = &read["machines"][&host];
            let s = &row["sample"];
            let percent = s["cpu_busy_bps"].as_f64().map(|n| (n / 100.0).round());
            // Whatever a computer once said, only a new reading says how it is.
            let state = match (row["fresh"] == true, row["scan_failed"] == true) {
                (true, _) => s["pressure"].as_str().unwrap_or("unknown"),
                (_, true) => "no_answer",
                _ if s.is_null() => "never_read",
                _ => "old_reading",
            };
            let name = match host.as_str() {
                fleet::LOCAL => "This computer",
                other => other,
            };
            self.add(Thing::new(
                "computer",
                &host,
                json!({
                    "name":name,"state":state,"at":s["observed_at"],"from":"reading of the computer",
                    "system":s["platform"],"cores":s["cpu_threads"],"busy_percent":percent,
                    "load":s["load_1m"],"memory_bytes":s["ram_total_bytes"],
                    "memory_free_bytes":s["ram_available_bytes"],
                    "disk_free_bytes":s["disk_available_bytes"].as_u64().or(s["disk_free_bytes"].as_u64()),
                    "disk_full_at":row["disk_forecast"]["full_at"],"on_battery":s["on_battery"],
                }),
            ));
        }
        Ok(())
    }

    /// Accounts and limits as every view shows them, and who draws from them.
    fn agents(&mut self) -> Result<()> {
        let (pool, at) = (self.pool, self.at);
        let mut usage = meter::snapshot(pool, &self.ledger, at, Default::default())?;
        leftover::add_report(pool, self.state, &mut usage);
        // Whether somebody may use an account is a question of the one who asks.
        let all_in = Permissions {
            all_in: true,
            ..Permissions::default()
        };
        let doctor = health::diagnose(pool, &all_in, &Default::default(), &self.ledger, at)?;
        let signed_out = sign_ins::needed(pool, &self.ledger);
        let accounts = holdings::list(
            pool,
            &self.ledger,
            &usage,
            &signed_out,
            &doctor["resources"],
            &crate::vault::has,
            &crate::teammates::view(pool, self.state, at),
        );
        let uses = name::fleet(pool, &self.ledger);
        for (id, r) in pool.resources.iter().filter(|(_, r)| !r.disabled) {
            let (row, uses) = (&doctor["resources"][id], &uses[id]);
            let group = &pool.groups[&r.group];
            let known = !uses["model"].is_null();
            let state = match () {
                () if self.ledger.off.contains(id) => "off",
                () if signed_out.contains(id) => "signed_out",
                () if row["blocked"].is_string() => "blocked",
                () => "free",
            };
            self.add(Thing::new(
                "agent",
                id,
                json!({
                    "name":if known { uses["words"].clone() } else { json!(id) },
                    "state":state,"blocked":row["blocked"],"at":at,"from":"ledger and pool file",
                    "effort":uses["effort"],"fast":(uses["fast"] == true).then_some(true),
                    "free_places":row["funding"]["free_slots"],
                    "can":(!r.capabilities.is_empty()).then_some(&r.capabilities),
                }),
            ));
            let own = format!("agent:{id}");
            if let Some(host) = r.computer() {
                self.link(&own, Relation::RunsOn, &format!("computer:{host}"));
            }
            if let Some(model) = uses["model"].as_str() {
                let model = self.model(model, uses);
                self.link(&own, Relation::Uses, &model);
            }
            if let Some(tool) = integrations::adapter(r, &group.billing).1 {
                let tool = self.tool(tool);
                self.link(&own, Relation::Uses, &tool);
            }
        }
        for row in accounts.as_array().into_iter().flatten() {
            self.account(row);
        }
        self.offers();
        Ok(())
    }

    fn account(&mut self, row: &Value) {
        let id = row["id"].as_str().unwrap_or_default();
        let own = format!("account:{id}");
        let limits = || row["limits"].as_array().into_iter().flatten();
        let tightest = first_out(row["limits"].as_array().map_or(&[], Vec::as_slice));
        let of = |fact: &str| tightest.map_or(Value::Null, |l| l[fact].clone());
        // What Spool counts itself is from now, and the rest from the last reading.
        let now = json!(self.at);
        let source = |limit: &Value| match limit["counted_by_spool"] == true {
            true => (now.clone(), "ledger"),
            false => (limit["read_at"].clone(), "reading of its usage"),
        };
        let (at, from) = tightest.map_or((now.clone(), "pool file"), source);
        self.add(Thing::new(
            "account",
            id,
            json!({
                "name":row["name"],"state":row["state"],"type":row["kind"],
                "percent_left":share(&of("percent_left")),"resets_at":of("resets_at"),
                "runs_out_at":of("runs_out_at"),"paused_until":row["paused_until"],
                "note":row["note"],"at":at,"from":from,
            }),
        ));
        if let Some(maker) = row["maker"].as_str() {
            self.maker(maker, &own);
        }
        let texts = |list: &Value| -> Vec<String> {
            let list = list.as_array().into_iter().flatten();
            list.filter_map(Value::as_str).map(str::to_owned).collect()
        };
        for agent in texts(&row["workers"]) {
            self.link(&own, Relation::PaysFor, &format!("agent:{agent}"));
        }
        for limit in limits() {
            // Each account can have one that Spool counts, and all of these have one name.
            let name = match limit["id"].as_str().unwrap_or_default() {
                "own" => format!("{id}-own"),
                other => other.to_owned(),
            };
            let (at, from) = source(limit);
            self.add(Thing::new(
                "limit",
                &name,
                json!({
                    "name":limit["name"],"state":limit["state"],"at":at,"from":from,
                    "percent_left":share(&limit["percent_left"]),"units_left":limit["units_left"],
                    "resets_at":limit["resets_at"],"ends_at":limit["ends_at"],
                    "runs_out_at":limit["runs_out_at"],"lasts_until_reset":limit["lasts_until_reset"],
                    "note":limit["note"],
                }),
            ));
            let limit_id = format!("limit:{name}");
            self.link(&limit_id, Relation::Limits, &own);
            for agent in texts(&limit["only_for"]) {
                self.link(&limit_id, Relation::Limits, &format!("agent:{agent}"));
            }
        }
    }

    /// What the tools list, also what nobody uses.
    fn offers(&mut self) {
        let listed = self.ledger.listed.clone();
        for (tool, list) in listed {
            let own = self.tool(&tool);
            for (alias, offer) in list.models {
                // Devin lists the models of everybody. Those that cost of the plan and
                // that no agent names would hide the others.
                if offer.price.is_some() && !pick::gives(self.pool, &tool, &alias, &offer) {
                    continue;
                }
                let id = offer.usual.model.as_deref().unwrap_or(&alias);
                let words = name::noted(&json!({"model":id})).unwrap_or_default();
                let model = self.model(id, &words);
                // Some tools have an ID for each effort of one model.
                let one = words["effort"]
                    .as_str()
                    .filter(|_| offer.efforts.is_empty());
                let efforts = offer.efforts.iter().map(String::as_str).chain(one);
                let thing = self.things.iter_mut().find(|t| t.id == model);
                if let Some(thing) = thing {
                    let known = thing.facts.remove("efforts").unwrap_or_default();
                    let known = known.as_array().into_iter().flatten();
                    let mut all: Vec<_> = known.filter_map(Value::as_str).collect();
                    for effort in efforts {
                        if !all.contains(&effort) {
                            all.push(effort);
                        }
                    }
                    if !all.is_empty() {
                        thing.facts.insert("efforts".into(), json!(all));
                    }
                    thing.facts.insert("at".into(), json!(list.at));
                    thing.facts.insert("from".into(), json!("list of its tool"));
                }
                self.link(&own, Relation::Offers, &model);
            }
        }
        // The same model can think harder for one agent than for another.
        for n in 0..self.things.len() {
            if self.things[n].kind() == "model" {
                let users = self.things[n].links.iter().filter(|l| l.0 == "used by");
                let efforts = users.filter_map(|l| self.find(&l.1)?.facts.get("effort"));
                let efforts: BTreeSet<_> = efforts.filter_map(Value::as_str).collect();
                if !efforts.is_empty() {
                    let efforts = json!(efforts);
                    self.things[n].facts.insert("in_use".into(), efforts);
                }
            }
        }
    }

    fn faults(&mut self) {
        for (n, fault) in broken(self.pool, &self.ledger).into_iter().enumerate() {
            // Who has it first changes when that one works again. Since when does not.
            let of = match fault.changed {
                true => "pool",
                false => &self.pool.resources[&fault.agents[0]].group,
            };
            let thing = Thing::new(
                "fault",
                &format!("{of}-{}", fault.since),
                json!({
                    "state":"open","at":fault.since,"from":"ledger","why":fault.why,
                    "calls":fault.calls,"pool_changed":fault.changed,"shares":fault.shares,
                }),
            );
            let id = thing.id.clone();
            // It goes before all that it explains.
            self.things.insert(n, thing);
            for agent in fault.agents {
                self.link(&id, Relation::Stops, &format!("agent:{agent}"));
            }
        }
    }

    fn teammates(&mut self) {
        let seen = teammates::view(self.pool, self.state, self.at);
        for (id, row) in seen.as_object().into_iter().flatten() {
            self.add(Thing::new(
                "agent",
                id,
                json!({
                    "name":id,"type":row["kind"],"state":row["state"],"seen_at":row["seen_at"],
                    "seen":row["seen"],"asks":row["asks"],"at":row["checked_at"],
                    "from":"what it did on GitHub or in its file",
                }),
            ));
        }
    }

    /// Who works on what at this moment, as the ledger and the open calls say.
    pub fn at_work(&mut self) {
        let runs: Vec<_> = self.ledger.pending.keys().cloned().collect();
        for run in runs {
            let Ok(mut job) = self.job(&run) else {
                continue;
            };
            let busy = self.detail(&mut job, true);
            let id = job.id.clone();
            self.add(job);
            for worker in busy {
                let own = format!("agent:{worker}");
                self.link(&own, Relation::WorksOn, &id);
                if let Some(agent) = self.things.iter_mut().find(|t| t.id == own) {
                    agent.facts.insert("state".into(), json!("working"));
                }
            }
        }
    }

    /// One job by its own name, or by that of its run. What no queue gave out is a
    /// run alone, such as a question to the leader.
    pub fn job(&mut self, name: &str) -> Result<Thing> {
        let id = name.strip_prefix("q-").unwrap_or(name);
        if let Ok(mut found) = queue::jobs(self.state, &self.ledger, Some(id)) {
            let (e, state) = found.pop().context("job")?;
            return Ok(self.entry(&e, &state));
        }
        let dir = run_dir(self.state, name)?;
        let rec: Record = record_head(&dir.join("record.json"), MOST)?;
        let (e, state) = Entry::alone(&rec, activity::alive(&dir));
        Ok(self.entry(&e, &state))
    }

    /// Every job, the open ones first and then what ended last.
    pub fn jobs(&mut self) -> Result<Vec<Thing>> {
        self.read_jobs()?;
        let jobs = self.jobs.take().unwrap_or_default();
        let mut order: Vec<_> = jobs.iter().collect();
        order.sort_by_key(|(e, state)| {
            // No shift goes on with a run that broke off, so it is as good as over.
            let over = e.status.finished() || e.id == e.run && state != "running";
            (over, std::cmp::Reverse(e.updated_at))
        });
        let things = order.into_iter().map(|(e, state)| self.entry(e, state));
        let things = things.collect();
        self.jobs = Some(jobs);
        Ok(things)
    }

    fn read_jobs(&mut self) -> Result<()> {
        if self.jobs.is_none() {
            let mut jobs = queue::jobs(self.state, &self.ledger, None)?;
            jobs.extend(self.alone()?);
            self.jobs = Some(jobs);
        }
        Ok(())
    }

    /// The jobs that no queue gave out. A turn of the leader is none.
    fn alone(&self) -> Result<Vec<(Entry, String)>> {
        let mut dirs = activity::run_dirs(self.state)?;
        dirs.retain(|dir| {
            let name = dir.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| !name.starts_with("q-"))
        });
        let read = spread(&dirs, |dir| {
            let rec: Record = record_head(&dir.join("record.json"), MOST).ok()?;
            let family = rec
                .events
                .iter()
                .find_map(|e| e["detail"]["family"].as_str());
            let leads = analytics::leads(dir, &rec.id, family).unwrap_or(false);
            (!leads).then(|| Entry::alone(&rec, activity::alive(dir)))
        });
        Ok(read.into_iter().flatten().collect())
    }

    fn entry(&mut self, e: &Entry, state: &str) -> Thing {
        let loops = self.loops.get_or_insert_with(|| improve::loops(self.state));
        let area = improve::origin(loops, &e.id).map(|(_, area)| area);
        let from = match e.id == e.run {
            true => "record of its run",
            false => "receipt of the job",
        };
        let mut facts = json!({
            "state":state,"at":e.updated_at,"from":from,"area":area,
            "why":e.why,"reason":e.reason,"added_at":e.submitted_ns / 1_000_000_000,
            "handoffs":(e.handoffs > 0).then_some(e.handoffs),"again_from":e.identity.revises,
        });
        costs(&mut facts, &e.spent);
        let relation = match e.status.finished() {
            true => Some(Relation::Did),
            // One that waits again names who had it before.
            false => (self.ledger.pending.contains_key(&e.run)).then_some(Relation::WorksOn),
        };
        let agent = relation.zip(self.who(e));
        let agent = agent.map(|(r, id)| (r.words()[1], format!("agent:{id}")));
        Thing {
            links: agent.into_iter().collect(),
            run: run_dir(self.state, &e.run).ok(),
            ..Thing::new("job", &e.id, facts)
        }
    }

    /// Who takes the credit or the blame: who answered, or else who was asked. Nobody was
    /// where the check passed before.
    fn who<'b>(&'b self, e: &'b Entry) -> Option<&'b str> {
        let action = e.action.as_ref();
        let action = action.filter(|_| e.status != Status::AlreadyPassing);
        let asked = || Some(self.pool.actions.get(action?)?.writer.as_str());
        e.writer.as_deref().or_else(asked)
    }

    /// What only the record of its run knows. Returns the agents that work on it now.
    pub fn detail(&self, job: &mut Thing, whole: bool) -> Vec<String> {
        let Some(dir) = &job.run else {
            return vec![];
        };
        let Ok(rec) = record_head::<Record>(&dir.join("record.json"), MOST) else {
            return vec![];
        };
        let (calls, _) = activity::calls(&rec, dir, rec.open() && activity::alive(dir));
        let mut more = json!({
            "type":rec.events.iter().find_map(|e| e["detail"]["family"].as_str()),
            "cause":cause(&rec, &calls),
        });
        if !job.facts.contains_key("took_ms") {
            costs(&mut more, &activity::spent(&calls));
        }
        if whole {
            let rows = calls.iter().map(|c| {
                let role = ["reader", "writer"].into_iter().find(|r| *r == c.role);
                let mut row = json!({
                    "agent":format!("agent:{}", c.worker),"model":c.uses,"role":role,
                    "at":c.start,"outcome":c.outcome,"why":c.why,"took_ms":c.elapsed_ms,
                    "tokens":c.bill.tokens,"cost_micro_usd":c.bill.micro_usd,
                });
                crate::show::trim(&mut row);
                row
            });
            more["calls"] = rows.collect();
        } else if !job.says("why").is_empty() && job.says("state") != "blocked" {
            // In a list only what still waits has to say it.
            job.facts.remove("why");
        }
        let more = Thing::new("job", "", more).facts;
        job.facts.extend(more);
        let busy = calls.into_iter().filter(|c| c.end.is_none());
        busy.map(|c| c.worker).collect()
    }

    /// How a thing did lately. All jobs together have no name.
    pub fn numbers(&mut self, id: &str) -> Result<Value> {
        self.count()?;
        let none = Default::default();
        let sums = self.numbers.as_ref().and_then(|all| all.get(id));
        let sums: &[Sum; 4] = sums.unwrap_or(&none);
        let rows = TIMES.iter().zip(sums);
        let rows = rows.map(|((name, ..), sum)| ((*name).to_owned(), sum.told()));
        Ok(Value::Object(rows.collect()))
    }

    fn count(&mut self) -> Result<()> {
        if self.numbers.is_some() {
            return Ok(());
        }
        self.read_jobs()?;
        let mut jobs = self.jobs.take().unwrap_or_default();
        let since = self.at.saturating_sub(7 * DAY);
        let mut old: Vec<_> = jobs
            .iter_mut()
            .map(|(e, _)| e)
            .filter(|e| e.status.finished() && e.spent.is_empty() && e.units > 0)
            .filter(|e| e.updated_at >= since)
            .collect();
        old.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        old.truncate(OLDER);
        let read = spread(&old, |e| {
            let dir = run_dir(self.state, &e.run).ok()?;
            let rec: Record = record_head(&dir.join("record.json"), MOST).ok()?;
            Some(activity::spent(&activity::calls(&rec, &dir, false).0))
        });
        for (e, spent) in old.into_iter().zip(read) {
            e.spent = spent.unwrap_or_default();
        }
        let mut all = Map::<[Sum; 4]>::new();
        for (e, state) in &jobs {
            let ended = matches!(
                state.as_str(),
                "verified" | "already_passing" | "failed" | "unanswered"
            );
            let age = self.at.saturating_sub(e.updated_at);
            // One that was given up brought nothing and still took what it took.
            if !e.status.finished() || age >= 7 * DAY {
                continue;
            }
            let mut add = |ids: &[String], change: &dyn Fn(&mut Sum)| {
                for id in ids {
                    let sums = all.entry(id.clone()).or_default();
                    for (sum, (_, from, to)) in sums.iter_mut().zip(TIMES) {
                        if (to..from).contains(&age) {
                            change(sum);
                        }
                    }
                }
            };
            let who = self.who(e).unwrap_or_default();
            let own = |way: &&String| way.split(' ').next() == Some(who);
            let way = e.spent.keys().find(own).map_or(who, String::as_str);
            // What came of a split job is counted once, for the whole. Its pieces have the calls.
            let whole = ended && e.piece_of().is_none();
            add(&self.behind(way), &|sum| {
                sum.uncounted += u64::from(e.units > 0 && e.spent.is_empty());
                if !whole {
                    return;
                }
                sum.jobs += 1;
                sum.good += u64::from(state == "verified");
                sum.failed += u64::from(state == "failed");
            });
            for (way, spent) in &e.spent {
                add(&self.behind(way), &|sum| {
                    sum.took.calls += spent.calls;
                    sum.took.tokens += spent.tokens;
                    sum.took.micro_usd += spent.micro_usd;
                    sum.took.unpriced += spent.unpriced;
                });
            }
        }
        self.jobs = Some(jobs);
        self.numbers = Some(all);
        Ok(())
    }

    /// Everything that a call of this agent with this model counts for.
    fn behind(&self, way: &str) -> Vec<String> {
        let mut words = way.split(' ');
        let agent = format!("agent:{}", words.next().unwrap_or_default());
        let links = self.find(&agent).map_or(&[][..], |a| &a.links);
        let there = links
            .iter()
            .filter(|l| ["paid by", "runs on"].contains(&l.0));
        let mut ids: Vec<_> = there.map(|l| l.1.clone()).collect();
        // The one that answered then, and not the one that the agent has now.
        let (model, effort) = (words.next(), words.next());
        ids.extend(model.map(|model| format!("model:{}", without(model, effort))));
        ids.extend([agent, String::new()]);
        ids
    }
}

/// The bare ID of a model, without the effort that some tools write behind it.
fn without<'a>(id: &'a str, effort: Option<&str>) -> &'a str {
    let id = name::bare(id);
    let short = effort.and_then(|effort| id.strip_suffix(effort)?.strip_suffix('-'));
    short.unwrap_or(id)
}

/// Sums over all agents of a job.
fn costs(facts: &mut Value, spent: &Map<activity::Spent>) {
    if spent.is_empty() {
        return;
    }
    let sum = |of: fn(&activity::Spent) -> u64| spent.values().map(of).sum::<u64>();
    facts["took_ms"] = json!(sum(|s| s.ms));
    facts["tokens"] = json!(Some(sum(|s| s.tokens)).filter(|n| *n > 0));
    facts["cost_micro_usd"] = json!(Some(sum(|s| s.micro_usd)).filter(|n| *n > 0));
    facts["unpriced_calls"] = json!(Some(sum(|s| s.unpriced)).filter(|n| *n > 0));
}

/// Why a job failed, in Spool's own words.
fn cause(rec: &Record, calls: &[activity::Call]) -> Option<String> {
    if rec.status != "failed" {
        return None;
    }
    // An attempt ends with a check, or without anything to check.
    let ends = |e: &&Value| matches!(e["event"].as_str(), Some("check" | "no_valid_edit"));
    let last = rec.events.iter().rfind(ends);
    if last.is_some_and(|e| e["event"] == "check") {
        let checks = rec.events.iter().filter(|e| e["event"] == "check");
        let tries = trace::many(checks.count() as u64, "attempt");
        return Some(format!("Its change did not pass the check, after {tries}."));
    }
    let Some(last) = calls.last() else {
        return Some("No agent was asked.".into());
    };
    let why = last.why.as_deref().unwrap_or(match last.outcome {
        "quota" => "its limit was used up",
        "declined" => "it was not free to start",
        "rejected" => "its answer could not be used",
        "stopped" => "it stopped before it was done",
        "lost" => "nobody knows how its call ended",
        _ => "nothing says why it was not enough",
    });
    Some(format!("{}: {}.", last.worker, why.trim_end_matches('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_names_the_limit_that_runs_out_first() -> Result<()> {
        let pool = serde_json::from_value(json!({"version":1,"default":"a","groups":{},
            "resources":{},"actions":{}}))?;
        let state = tempfile::tempdir()?;
        let told = |limits: Value| -> Result<_> {
            let mut world = World::new(&pool, state.path())?;
            world.account(&json!({"id":"claude","name":"Claude","limits":limits}));
            let account = world.find("account:claude").expect("account");
            Ok(["percent_left", "resets_at", "runs_out_at"].map(|fact| account.number(fact)))
        };
        let short = json!({"id":"short","state":"current","percent_left":60.0,"resets_at":2000,
            "lasts_until_reset":true,"tightest":true});
        let week = json!({"id":"week","state":"current","percent_left":86.0,"resets_at":9000,
            "lasts_until_reset":false,"runs_out_at":7000});
        let all = Some;
        assert_eq!(
            told(json!([short, week]))?,
            [all(86.0), all(9000.0), all(7000.0)]
        );
        // Nobody can use what is left of the week before the short one starts over.
        let mut empty = short.clone();
        (empty["state"], empty["percent_left"]) = (json!("used_up"), json!(0.0));
        assert_eq!(told(json!([empty, week]))?, [all(0.0), all(2000.0), None]);
        // One model alone can run out sooner than the account.
        let mut model = week.clone();
        model["only_for"] = json!(["opus"]);
        assert_eq!(told(json!([short, model]))?, [all(60.0), all(2000.0), None]);
        // Ten of twelve calls of a limit that Spool counts itself.
        let own = json!({"id":"own","state":"current","percent_left":250.0 / 3.0,"tightest":true});
        assert_eq!(told(json!([own]))?, [all(83.33), None, None]);
        Ok(())
    }
}

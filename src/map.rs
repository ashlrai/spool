//! One map of everything Spool knows: what there is, how it hangs together, where it
//! runs and how it goes. Each question makes it anew from the records that exist, so
//! nothing is kept twice. It changes nothing, starts no program and asks no network.
//! A person, an agent and the leader ask it in the same words.
pub(crate) mod broken;
mod read;
mod words;

pub use words::{schema, told as words};

use crate::{
    fleet, help,
    show::{pick, text as laid_out},
    spec::{Pool, digest},
    trace::many,
};
use anyhow::{Result, bail};
use clap::Parser;
use read::{Thing, World};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use words::{For, Kind};

const LISTED: usize = 20;

#[derive(clap::Args, Clone, Debug, Default)]
pub struct Options {
    /// A kind such as jobs, or the name of a thing. Two names show how they hang together.
    names: Vec<String>,
    /// List only what failed.
    #[arg(long, conflicts_with = "state")]
    failed: bool,
    /// List only what is in this state.
    #[arg(long)]
    state: Option<String>,
    /// List only what changed in this time, such as 30m, 6h or 2d.
    #[arg(long, value_name = "TIME", value_parser = seconds)]
    since: Option<u64>,
    /// List only what this agent did, or an agent of this account or model.
    #[arg(long, value_name = "NAME")]
    by: Option<String>,
    /// List only what runs on this computer.
    #[arg(long, value_name = "COMPUTER")]
    on: Option<String>,
    /// List only jobs or changes in this area.
    #[arg(long, value_name = "AREA")]
    area: Option<String>,
    /// How many a list shows.
    #[arg(long, value_name = "N")]
    limit: Option<usize>,
    /// Answer this question the way a model gets it, with only what it may see. Repeat for more.
    #[arg(long, value_name = "QUESTION", allow_hyphen_values = true, conflicts_with_all = ["names", "failed", "state", "since", "by", "on", "area", "limit"])]
    ask: Vec<String>,
    /// How many bytes these answers may take together.
    #[arg(long, value_name = "N", requires = "ask", default_value_t = 24_000)]
    bytes: usize,
}

impl Options {
    /// What narrows a list, in the words of the command.
    fn filters(&self) -> String {
        let since = self.since.map(|seconds| format!("{}m", seconds / 60));
        let limit = self.limit.map(|n| n.to_string());
        let named = [
            ("state", &self.state),
            ("since", &since),
            ("by", &self.by),
            ("on", &self.on),
            ("area", &self.area),
            ("limit", &limit),
        ];
        let named = named.into_iter();
        let named =
            named.filter_map(|(name, value)| Some(format!(" --{name} {}", value.as_ref()?)));
        let failed = self.failed.then(|| " --failed".to_owned());
        failed.into_iter().chain(named).collect()
    }
}

/// A question of a model is one line in the words of the command.
#[derive(Parser)]
struct Line {
    #[command(flatten)]
    options: Options,
}

pub(crate) fn seconds(text: &str) -> Result<u64, String> {
    let wrong = || "use a number with m, h, d or w, such as 6h".to_owned();
    let (at, unit) = text.char_indices().next_back().ok_or_else(wrong)?;
    let unit = match unit {
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        'w' => 604_800,
        _ => return Err(wrong()),
    };
    let n: u32 = text[..at].parse().map_err(|_| wrong())?;
    Ok(u64::from(n) * unit)
}

/// What nobody can answer, and the nearest question that has an answer.
struct Unknown {
    error: String,
    nearest: String,
}

/// What a question found, before it is cut to size.
struct Found {
    /// The question in words, for people.
    says: String,
    things: Vec<Thing>,
    numbers: Option<Value>,
    /// How the first and the last hang together, with the words between them.
    path: Vec<String>,
    /// The states that there are, where nothing is in the one that was asked for.
    states: BTreeSet<String>,
}

fn plain(says: String, things: Vec<Thing>) -> Found {
    Found {
        says,
        things,
        numbers: None,
        path: vec![],
        states: BTreeSet::new(),
    }
}

struct Asker<'a> {
    world: World<'a>,
    /// The names of other computers, and what a model reads instead.
    hosts: Vec<(String, String)>,
    whom: For,
}

pub fn run(pool: &Pool, state: &Path, options: &Options) -> Result<Value> {
    if !options.ask.is_empty() {
        return Ok(answer(pool, state, &options.ask, options.bytes));
    }
    let mut asker = Asker::new(pool, state, For::Person)?;
    let mut answer = asker.answer(options, usize::MAX)?;
    if let Some(error) = answer["error"].as_str() {
        let nearest = format!(
            "spool map {}",
            answer["nearest"].as_str().unwrap_or_default()
        );
        bail!("{error} The nearest question is `{}`", nearest.trim_end());
    }
    answer["version"] = json!(1);
    answer["as_of"] = json!(asker.world.at);
    Ok(answer)
}

/// The answers to several questions, each a line in the words of `spool map`, for a
/// model. Together they take no more than so many bytes. The first question goes
/// first, and none takes the room of those after it unless they need less.
pub(crate) fn answer(pool: &Pool, state: &Path, questions: &[String], most: usize) -> Value {
    let mut asker = match Asker::new(pool, state, For::Model) {
        Ok(asker) => asker,
        // Parts of a damaged record can be private, and the text would quote them.
        Err(_) => return json!({"error":"The records of this factory cannot be read."}),
    };
    let mut report = json!({"as_of":asker.world.at,"answers":[],"left_out":[]});
    for (n, asked) in questions.iter().enumerate() {
        let used = report.to_string().len();
        let room = most.saturating_sub(used) / (questions.len() - n);
        let mut row = match parse(asked) {
            Ok(options) => asker
                .answer(&options, room.saturating_sub(asked.len() + 40))
                .unwrap_or_else(|_| json!({"error":"The records for this cannot be read."})),
            Err(unknown) => json!({"error":unknown.error,"nearest":unknown.nearest}),
        };
        row["asked"] = json!(asked);
        let (list, row) = match row.to_string().len() < room {
            true => ("answers", row),
            false => ("left_out", json!(asked)),
        };
        if used + row.to_string().len() < most {
            report[list].as_array_mut().expect("list").push(row);
        }
    }
    report
}

pub(crate) fn local_reply(pool: &Pool, state: &Path, message: &str) -> String {
    let kind = message
        .split(|c: char| !c.is_ascii_alphabetic())
        .find_map(|word| words::kind(&word.to_ascii_lowercase()));
    let questions = kind.map_or_else(
        || {
            ["running", "queued", "blocked", "held", "failed"]
                .map(|state| format!("jobs --state {state} --limit 5"))
                .to_vec()
        },
        |kind| vec![format!("{} --limit 10", kind.many)],
    );
    let report = answer(pool, state, &questions, 12_000);
    let Some(rows) = report["answers"].as_array().filter(|rows| !rows.is_empty()) else {
        return "The map is unavailable.".into();
    };
    rows.iter()
        .map(|row| {
            let Some(things) = row["things"].as_array() else {
                return "The records for this cannot be read.".into();
            };
            let says = row["says"].as_str().unwrap_or_default();
            if things.is_empty() {
                return format!("{says}: none.");
            }
            let mut lines = vec![says.to_owned()];
            for thing in things {
                if let Some(id) = thing["id"].as_str() {
                    let state = thing["state"].as_str().unwrap_or_default();
                    lines.push(if state.is_empty() {
                        format!("• {id}")
                    } else {
                        format!("• {id} — {state}")
                    });
                }
            }
            if let Some(more) = row["more"].as_u64() {
                lines.push(format!("{more} more on the map."));
            }
            lines.join("\n")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn parse(asked: &str) -> Result<Options, Unknown> {
    let asked = asked.trim();
    let asked = asked.strip_prefix("spool map").unwrap_or(asked);
    let quotes = |c| matches!(c, '"' | '\'' | '`');
    let words = asked.split_whitespace().map(|w| w.trim_matches(quotes));
    let line = Line::try_parse_from(std::iter::once("map").chain(words));
    line.map(|line| line.options).map_err(|wrong| {
        let wrong = wrong.to_string();
        let first = wrong.lines().next().unwrap_or_default();
        let kind = asked.split_whitespace().find_map(words::kind);
        Unknown {
            error: format!("{}.", first.trim_start_matches("error: ")),
            nearest: kind.map_or("", |k| k.many).into(),
        }
    })
}

impl<'a> Asker<'a> {
    fn new(pool: &'a Pool, state: &'a Path, whom: For) -> Result<Self> {
        let hosts = fleet::hosts(pool).into_iter();
        let hosts = hosts.map(|host| {
            let other = format!("peer-{}", &digest(host.as_bytes())[..4]);
            (host, other)
        });
        Ok(Self {
            world: World::new(pool, state)?,
            hosts: hosts.collect(),
            whom,
        })
    }

    /// As many things as fit into so many bytes, the most useful first.
    fn answer(&mut self, options: &Options, most: usize) -> Result<Value> {
        let found = match self.ask(options)? {
            Ok(found) => found,
            Err(unknown) => {
                return Ok(self.shown(json!({"error":unknown.error,"nearest":unknown.nearest})));
            }
        };
        let mut answer = json!({"says":found.says,"things":[]});
        if let Some(numbers) = found.numbers {
            answer["numbers"] = numbers;
        }
        if !found.path.is_empty() {
            answer["path"] = json!(found.path);
        }
        if !found.states.is_empty() {
            answer["states"] = json!(found.states);
        }
        let mut answer = self.shown(answer);
        let mut left = most.saturating_sub(answer.to_string().len() + 20);
        let limit = options.limit.unwrap_or(LISTED);
        let list = options.names.iter().any(|name| words::kind(name).is_some());
        let limit = if list { limit } else { usize::MAX };
        let mut more = 0;
        let mut things = vec![];
        for (n, mut thing) in found.things.into_iter().enumerate() {
            if n >= limit || more > 0 {
                more += 1;
                continue;
            }
            // Only for what is shown, because a record takes a while.
            if list && thing.kind() == "job" {
                self.world.detail(&mut thing, false);
            }
            if thing.kind() == "change" {
                self.world.issue(&mut thing);
            }
            let row = self.row(&thing)?;
            match left.checked_sub(row.to_string().len() + 1) {
                Some(rest) => {
                    left = rest;
                    things.push(row);
                }
                None => more += 1,
            }
        }
        answer["things"] = json!(things);
        if let Some(at) = self.world.back_to.take() {
            answer["back_to"] = json!(at);
            let hours = self.world.at.saturating_sub(at) / 3600;
            let ago = match hours / 24 {
                0 => many(hours, "hour"),
                days => many(days, "day"),
            };
            let says = answer["says"].as_str().unwrap_or_default();
            answer["says"] = json!(format!("{says}, as far back as {ago} ago"));
        }
        if more > 0 {
            answer["more"] = json!(more);
        }
        Ok(answer)
    }

    /// A thing as the asker may see it.
    fn row(&mut self, thing: &Thing) -> Result<Value> {
        let mut row = json!({"id":thing.id,"kind":thing.kind()});
        let kind = words::kind(thing.kind()).expect("kind");
        for (name, whom, _) in words::facts(kind) {
            if let Some(value) = thing.facts.get(*name)
                && (self.whom == For::Person || *whom == For::Model)
            {
                row[*name] = value.clone();
            }
        }
        if !thing.links.is_empty() {
            row["links"] = json!(thing.links);
        }
        if ["account", "agent", "model", "computer"].contains(&thing.kind()) {
            row["numbers"] = self.world.numbers(&thing.id)?;
        }
        Ok(self.shown(row))
    }

    /// All that leaves goes through here, the words around the things too.
    fn shown(&self, mut value: Value) -> Value {
        if self.whom == For::Model {
            self.veil(&mut value);
        }
        value
    }

    /// Other computers keep their names to themselves, and so do folders and files.
    fn veil(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                for (host, other) in &self.hosts {
                    *text = replaced(text, host, other);
                }
                if text.contains(['/', '\\']) {
                    *value = Value::Null;
                }
            }
            Value::Array(list) => list.iter_mut().for_each(|v| self.veil(v)),
            Value::Object(map) => {
                map.values_mut().for_each(|v| self.veil(v));
                map.retain(|_, v| !v.is_null());
            }
            _ => {}
        }
    }

    fn ask(&mut self, options: &Options) -> Result<Result<Found, Unknown>> {
        // A list of jobs says nothing about the agents, so it can do without.
        let jobs = |name: &String| words::kind(name).is_some_and(|k| k.one == "job");
        if !options.names.first().is_some_and(jobs) {
            self.world.at_work();
        }
        // The name of a thing can have spaces.
        let whole = options.names.join(" ");
        let names = match self.resolve(&whole)? {
            Some(_) => vec![whole.clone()],
            None => options.names.clone(),
        };
        let list = matches!(&names[..], [name] if words::kind(name).is_some());
        let filters = options.filters();
        if !list && !filters.is_empty() {
            let kind = names.iter().find_map(|name| words::kind(name));
            let kind = kind.map_or("jobs", |kind| kind.many);
            return Ok(Err(Unknown {
                error: format!("Only a list, such as {kind}, can be narrowed with{filters}."),
                nearest: format!("{kind}{filters}"),
            }));
        }
        Ok(match &names[..] {
            [] => {
                let numbers = Some(self.world.numbers("")?);
                let shown = |t: &&Thing| match t.kind() {
                    "account" => !matches!(t.says("state"), "off" | "needs_key"),
                    "computer" | "fault" => true,
                    "agent" => t.says("state") == "working" || t.facts.contains_key("type"),
                    _ => false,
                };
                let ids: Vec<_> = self
                    .world
                    .things
                    .iter()
                    .filter(shown)
                    .map(|t| t.id.clone())
                    .collect();
                Ok(Found {
                    numbers,
                    ..plain("Everything in short".into(), self.take(&ids))
                })
            }
            [name] => match words::kind(name) {
                Some(kind) => self.list(kind, options)?,
                None => match self.resolve(name)? {
                    Some(ids) => {
                        let title = self.title(&ids[0]);
                        Ok(plain(
                            format!("{title} and what hangs on it"),
                            self.take(&ids),
                        ))
                    }
                    None => Err(self.unknown(name)),
                },
            },
            [one, two] => {
                let mut ends = vec![];
                for name in [one, two] {
                    match self.resolve(name)? {
                        Some(ids) => ends.push(ids),
                        None => return Ok(Err(self.unknown(name))),
                    }
                }
                let ids = ends.iter().flatten().cloned().collect::<Vec<_>>();
                for id in ids {
                    self.world.path_links(&id);
                }
                let says = format!(
                    "How {} and {} hang together",
                    self.title(&ends[0][0]),
                    self.title(&ends[1][0])
                );
                let path = self.path(&ends[0], &ends[1]);
                let ids: Vec<_> = match path.is_empty() {
                    true => ends.into_iter().map(|mut ids| ids.remove(0)).collect(),
                    false => path.iter().step_by(2).cloned().collect(),
                };
                let says = if path.is_empty() {
                    format!("{says}: nothing that Spool knows connects them")
                } else {
                    says
                };
                Ok(Found {
                    path,
                    ..plain(says, self.take(&ids))
                })
            }
            _ => Err(self.unknown(&whole)),
        })
    }

    /// These things, in this order.
    fn take(&self, ids: &[String]) -> Vec<Thing> {
        let found = ids.iter().filter_map(|id| self.world.find(id));
        found.cloned().collect()
    }

    fn title(&self, id: &str) -> String {
        let thing = self.world.find(id);
        let name = thing.map_or("", |t| t.says("name"));
        match name.is_empty() {
            true => id.to_owned(),
            false => name.to_owned(),
        }
    }

    /// Everything of this name. A job comes into the map only when it is asked for.
    fn resolve(&mut self, name: &str) -> Result<Option<Vec<String>>> {
        if name.is_empty() {
            return Ok(None);
        }
        let mut name = name.to_owned();
        for (host, other) in &self.hosts {
            name = replaced(&name, other, host);
        }
        let (kind, own) = match name
            .split_once(':')
            .and_then(|(k, n)| Some((words::kind(k)?, n)))
        {
            Some((kind, own)) => (Some(kind.one), own),
            None => (None, name.as_str()),
        };
        if own.is_empty() {
            return Ok(None);
        }
        let same = |text: &str| text.eq_ignore_ascii_case(own);
        let change = kind == Some("change")
            || matches!(own.len(), 40 | 64) && own.bytes().all(|b| b.is_ascii_hexdigit());
        if change {
            self.world.changes(false)?;
        } else if kind == Some("decision") || kind.is_none() && read::decision_id(own).is_some() {
            self.world.decisions()?;
        }
        let is = |t: &&Thing| {
            kind.is_none_or(|kind| t.kind() == kind)
                && (same(t.name())
                    || same(t.says("name"))
                    || t.kind() == "change" && same(t.says("commit")))
        };
        let find = |world: &World| -> Vec<_> {
            let found = world.things.iter().filter(is);
            found.map(|t| t.id.clone()).collect()
        };
        let mut found = find(&self.world);
        if found.is_empty() && change {
            self.world.changes(true)?;
            found = find(&self.world);
        }
        if !found.is_empty() {
            for id in &found {
                self.named(id)?;
            }
            return Ok(Some(found));
        }
        if kind.is_none_or(|kind| kind == "job")
            && let Ok(mut job) = self.world.job(own)
        {
            self.world.detail(&mut job, true);
            let id = job.id.clone();
            self.world.enter(job);
            self.named(&id)?;
            return Ok(Some(vec![id]));
        }
        Ok(None)
    }

    fn named(&mut self, id: &str) -> Result<()> {
        if id.starts_with("job:") {
            self.world.changes(false)?;
            self.world.decisions()?;
            self.world.history_links(id);
        } else if id.starts_with("change:") {
            self.world.change_cost(id)?;
        }
        Ok(())
    }

    fn unknown(&self, name: &str) -> Unknown {
        let (kind, own) = match name.split_once(':') {
            Some((kind, own)) => (words::kind(kind), own),
            None => (None, name),
        };
        let own = own.to_lowercase();
        let near = |text: &str| {
            let text = text.to_lowercase();
            !own.is_empty() && (help::typo(&text, &own) || own.len() > 2 && text.contains(&own))
        };
        let things = self.world.things.iter();
        let mut things = things.filter(|t| kind.is_none_or(|k| k.one == t.kind()));
        let thing = things.find(|t| near(t.name()) || near(t.says("name")));
        let kinds = words::KINDS.iter().find(|k| near(k.one) || near(k.many));
        let nearest = match (thing, kind.or(kinds)) {
            (Some(thing), _) => thing.id.clone(),
            (None, Some(kind)) => kind.many.into(),
            (None, None) => String::new(),
        };
        Unknown {
            error: format!("Nothing here is called {name}."),
            nearest,
        }
    }

    fn list(&mut self, kind: &Kind, options: &Options) -> Result<Result<Found, Unknown>> {
        let mut says = kind.many.to_owned();
        let state = match options.failed {
            true => Some("failed"),
            false => options.state.as_deref(),
        };
        match state {
            Some("failed") => says += " that failed",
            Some(state) => says += &format!(" in the state {state}"),
            None => {}
        }
        if let Some(area) = &options.area {
            says += &format!(" in {area}");
        }
        let mut sets = vec![];
        for (name, word) in [(&options.by, "by"), (&options.on, "on")] {
            let Some(name) = name else { continue };
            let Some(ids) = self.resolve(name)? else {
                return Ok(Err(self.unknown(name)));
            };
            says += &format!(" {word} {}", self.title(&ids[0]));
            sets.push(self.around(ids));
        }
        if let Some(since) = options.since {
            let units = [
                (604_800, "week"),
                (86_400, "day"),
                (3600, "hour"),
                (60, "minute"),
            ];
            let unit = units
                .into_iter()
                .find(|(unit, _)| since.is_multiple_of(*unit));
            let (unit, word) = unit.expect("a time has whole minutes");
            let time = match since / unit {
                1 => word.to_owned(),
                n => many(n, word),
            };
            let changed = if state.is_none() { " that changed" } else { "" };
            says += &format!("{changed} in the last {time}");
        }
        match kind.one {
            // Only what landed is in a history.
            "change" => self.world.changes(matches!(
                state,
                None | Some("landed" | "faulty" | "repaired" | "taken_back")
            ))?,
            "decision" => self.world.decisions()?,
            _ => {}
        }
        let things = match kind.one {
            "job" => self.world.jobs()?,
            _ => self
                .world
                .things
                .iter()
                .filter(|t| t.kind() == kind.one)
                .cloned()
                .collect(),
        };
        // Who asks for a state that nothing is in may only have another word for it.
        let is = |t: &Thing| ["state", "outcome"].map(|fact| t.says(fact).to_owned());
        let mut states: BTreeSet<_> = match state {
            Some(state) if !things.iter().any(|t| is(t).iter().any(|s| s == state)) => {
                things.iter().flat_map(is).collect()
            }
            _ => BTreeSet::new(),
        };
        states.remove("");
        let since = self
            .world
            .at
            .saturating_sub(options.since.unwrap_or(self.world.at));
        let fits = |t: &Thing| {
            let outcome = state.is_some_and(|state| t.says("outcome") == state);
            let at = outcome
                .then(|| t.number("outcome_at"))
                .flatten()
                .or(t.number("at"));
            state.is_none_or(|state| t.says("state") == state || outcome)
                && options
                    .area
                    .as_ref()
                    .is_none_or(|area| t.says("area") == area)
                && at.unwrap_or(0.0) as u64 >= since
                && sets.iter().all(|set| {
                    set.contains(&t.id)
                        || t.links.iter().any(|(word, other)| {
                            (t.kind() != "change" || *word == words::Relation::Wrote.words()[1])
                                && set.contains(other)
                        })
                })
        };
        let mut things: Vec<_> = things.into_iter().filter(fits).collect();
        if matches!(kind.one, "change" | "decision") {
            things.sort_by_key(|t| {
                let outcome_at = state
                    .filter(|s| t.says("outcome") == *s)
                    .and_then(|_| t.facts.get("outcome_at"));
                std::cmp::Reverse(outcome_at.or(t.facts.get("at")).and_then(Value::as_u64))
            });
        }
        // What is in use says more than what one could have.
        things.sort_by_key(|t| {
            let off = ["off", "needs_key", "blocked"].contains(&t.says("state"));
            !matches!(kind.one, "job" | "change" | "decision")
                && (off
                    || t.links
                        .iter()
                        .all(|l| ["made by", "offered by"].contains(&l.0)))
        });
        let mut first = says.chars();
        let says = first
            .next()
            .map(|c| c.to_uppercase().chain(first).collect());
        Ok(Ok(Found {
            states,
            ..plain(says.unwrap_or_default(), things)
        }))
    }

    /// These and the agents that belong to them.
    fn around(&self, ids: Vec<String>) -> BTreeSet<String> {
        let links = ids
            .iter()
            .filter_map(|id| self.world.find(id))
            .flat_map(|t| &t.links);
        let agents = links
            .map(|(_, other)| other)
            .filter(|id| id.starts_with("agent:"));
        let agents: Vec<_> = agents.cloned().collect();
        ids.into_iter().chain(agents).collect()
    }

    /// The shortest way from one to another: a thing, a word, the next thing and so on.
    fn path(&self, from: &[String], to: &[String]) -> Vec<String> {
        let all = |ids: &[String], prefix: &str| ids.iter().all(|id| id.starts_with(prefix));
        let no_agents = all(from, "change:") && all(to, "decision:")
            || all(from, "decision:") && all(to, "change:");
        let mut came = BTreeMap::<&str, (&str, &str)>::new();
        let mut next: Vec<&str> = from.iter().map(String::as_str).collect();
        let mut seen: BTreeSet<&str> = next.iter().copied().collect();
        while !next.is_empty() {
            if let Some(end) = next.iter().find(|id| to.iter().any(|other| other == *id)) {
                let mut path = vec![(*end).to_owned()];
                let mut at = *end;
                while let Some((word, before)) = came.get(at) {
                    path.extend([(*word).to_owned(), (*before).to_owned()]);
                    at = before;
                }
                path.reverse();
                return path;
            }
            let mut found = vec![];
            for id in next {
                for (word, other) in self.world.find(id).map_or(&[][..], |t| &t.links) {
                    if no_agents && other.starts_with("agent:") {
                        continue;
                    }
                    if seen.insert(other) {
                        came.insert(other, (word, id));
                        found.push(other.as_str());
                    }
                }
            }
            next = found;
        }
        vec![]
    }
}

/// A name where it stands alone, and not as part of a longer one.
fn replaced(text: &str, name: &str, other: &str) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(name) {
        let (before, after) = (&rest[..at], &rest[at + name.len()..]);
        let alone = !before.ends_with(part) && !after.starts_with(part);
        // What was cut off already belongs to the word too.
        let alone = alone && !(before.is_empty() && out.ends_with(part));
        out += before;
        out += if alone { other } else { name };
        rest = after;
    }
    out + rest
}

/// For a person: things of one kind as a table, and one thing with all there is.
pub fn text(answer: &Value) -> String {
    if answer["answers"].is_array() {
        return format!("{answer:#}");
    }
    let things = answer["things"].as_array().map_or(&[][..], Vec::as_slice);
    let mut page = json!({});
    if let [thing] = things {
        let mut row = thing.clone();
        for (word, other) in links(thing) {
            let list = &mut row[word];
            if list.is_null() {
                *list = json!([]);
            }
            list.as_array_mut().expect("list").push(json!(other));
        }
        row.as_object_mut()
            .map(|row| ["links", "kind"].map(|name| row.remove(name)));
        page = row;
    } else {
        for thing in things {
            let Some(kind) = thing["kind"].as_str().and_then(words::kind) else {
                continue;
            };
            let names: Vec<_> = words::facts(kind).map(|(name, ..)| *name).collect();
            let mut row = pick(thing, &names);
            // Which record says so is worth a look at one thing, not at each of many.
            row.as_object_mut()
                .map(|row| ["from", "calls"].map(|name| row.remove(name)));
            // These are the last 24 hours, also just after midnight.
            let day = &thing["numbers"]["day"];
            for (name, told) in [
                ("jobs", "jobs_last_day"),
                ("failed", "failed_last_day"),
                ("cost_micro_usd", "cost_last_day_micro_usd"),
            ] {
                if !day[name].is_null() {
                    row[told] = day[name].clone();
                }
            }
            for word in [
                "done by",
                "worked on by",
                "works on",
                "written by",
                "judged by",
                "repaired by",
                "taken back by",
                "about",
            ] {
                let names = links(thing).filter(|l| l.0 == word).map(|l| l.1);
                let names: Vec<_> = names
                    .map(|id| id.split_once(':').map_or(id, |l| l.1))
                    .collect();
                if !names.is_empty() {
                    row[word.replace(' ', "_")] = json!(names);
                }
            }
            let own = thing["id"].as_str().unwrap_or_default();
            let own = own.split_once(':').map_or(own, |(_, name)| name);
            page[kind.many][own] = row;
        }
        if !answer["numbers"].is_null() {
            page["jobs"] = answer["numbers"].clone();
        }
    }
    let says = answer["says"].as_str().unwrap_or_default();
    let shown = laid_out(&page);
    let mut out = format!("{says}\n");
    if let Some(path) = answer["path"].as_array() {
        let words = path.iter().filter_map(Value::as_str);
        out += &format!("\n{}\n", words.collect::<Vec<_>>().join(" "));
    }
    // A list of one kind has its name above it already.
    if shown.lines().next() == Some(says) {
        out = shown;
    } else {
        out += &format!("\n{shown}");
    }
    if let Some(more) = answer["more"].as_u64() {
        out += &format!("\n\n{more} more with --limit");
    }
    if let Some(states) = answer["states"].as_array() {
        let states: Vec<_> = states.iter().filter_map(Value::as_str).collect();
        out += &format!(" States there are: {}.", states.join(", "));
    }
    out
}

fn links(thing: &Value) -> impl Iterator<Item = (&str, &str)> {
    let all = thing["links"].as_array().into_iter().flatten();
    all.filter_map(|link| Some((link[0].as_str()?, link[1].as_str()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_a_table_and_one_thing_shows_all_it_has() {
        let job = |id: &str, by: &str| {
            json!({"id":format!("job:{id}"),"kind":"job","state":"failed","from":"receipt",
                "cause":"Its change did not pass the check.","links":[["done by",by]]})
        };
        let [one, two] = [job("one", "agent:good"), job("two", "agent:poor")];
        let list = text(&json!({"says":"Jobs that failed","things":[one, two],"more":3}));
        assert!(list.starts_with("Jobs that failed\n"), "{list}");
        for part in ["one", "two", "good", "poor", "3 more with --limit"] {
            assert!(list.contains(part), "{part} is missing in\n{list}");
        }
        assert!(!list.contains("receipt"), "{list}");
        let list = text(&json!({"says":"Jobs","things":[one, two],"more":3}));
        assert!(list.starts_with("Jobs\n") && list.ends_with("3 more with --limit"));
        assert_eq!(list.matches("Jobs").count(), 1, "{list}");
        let whole =
            text(&json!({"says":"One","things":[one],"path":["job:one","done by","agent:good"]}));
        assert!(whole.contains("job:one done by agent:good"), "{whole}");
        assert!(whole.contains("receipt"), "{whole}");
        println!("{list}\n\n{whole}");
    }

    #[test]
    fn the_last_24_hours_are_not_called_today() {
        let agent = |id: &str| {
            json!({"id":format!("agent:{id}"),"kind":"agent",
                "numbers":{"hour":{"jobs":0},"day":{"jobs":30,"failed":2,"cost_micro_usd":7_600_000}}})
        };
        let list = text(&json!({"says":"Agents","things":[agent("one"), agent("two")]}));
        for part in ["Jobs last day", "Failed last day", "Cost last day", "$7.60"] {
            assert!(list.contains(part), "{part} is missing in\n{list}");
        }
        assert!(!list.contains("today"), "{list}");
    }

    #[test]
    fn only_a_whole_name_is_replaced() {
        let other = |text| replaced(text, "air", "peer-1");
        assert_eq!(
            other("air is busy, computer:air"),
            "peer-1 is busy, computer:peer-1"
        );
        assert_eq!(other("devin-air airs fair"), "devin-air airs fair");
    }
}

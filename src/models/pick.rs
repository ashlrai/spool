//! What a person can choose for one call: each model of an account, how hard it
//! thinks and whether it hurries. The tools' own lists say what there is. Spool
//! takes only what it offers here, so a choice always counts on the right limit.
use super::{
    clean_id,
    name::{self, EFFORTS, Offer, Use, bare, level, read},
};
use crate::{
    holdings::pretty,
    show,
    spec::{Map, Pool, Resource},
    store::Ledger,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The choice for one call, in place of what the worker's command says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    /// What the worker is told, in the words of its tool. It always names a model.
    pub uses: Use,
    /// What that means: the model behind an alias, and how hard it thinks by itself.
    pub exact: Use,
    /// A limit that only this model has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
}

#[derive(clap::Args, Clone, Default)]
pub struct Wanted {
    /// Ask one model of this worker's account, by the name in its tool's list.
    #[arg(long)]
    model: Option<String>,
    /// How hard it should think, in the word of its tool, such as high.
    #[arg(long, requires = "model")]
    effort: Option<String>,
    /// Its fast mode, which uses more of the plan.
    #[arg(long, requires = "model")]
    fast: bool,
}

impl Wanted {
    pub fn uses(&self) -> Option<Use> {
        Some(Use {
            model: Some(self.model.clone()?),
            effort: self.effort.clone(),
            fast: self.fast.then_some(true),
        })
    }
}

/// One way to ask for a model. Without a pick it is the worker as the pool has it.
pub(crate) struct Way<'a> {
    pub(crate) worker: &'a String,
    pub(crate) pick: Option<Pick>,
    name: String,
    mark: Value,
    /// Its place in the tool's list. What only the pool names comes first, then what
    /// the tool takes by itself.
    place: u32,
    effort: Option<String>,
    fast: bool,
    /// What the pool or the tool does when nobody says more than the model.
    usual: bool,
    price: Option<String>,
}

/// Whether a worker may be asked for this model of its tool's list. One of Devin that
/// uses only what is included takes no other, and beyond SWE only what it was told to.
fn takes(r: &Resource, id: &str, offer: &Offer) -> bool {
    let told = |flag: &str| r.own().iter().any(|a| a == flag);
    if name::tool(r) != Some("devin") || !told("--devin-included") {
        return true;
    }
    if offer.price.as_deref() != Some("free") {
        return false;
    }
    let one = r.argument(|a| a == "--devin-preview");
    if id.split(['-', '_', '.']).next() != Some("swe") {
        return one.map_or_else(|| told("--devin-free"), |one| one == id);
    }
    one.is_none() && plain_swe(id)
}

/// Whether it is SWE of a version and an effort and nothing more, which is what
/// `SWE` in `adapters/devin_inventory.py` lets through. One with another word, such as
/// `priority`, is something else.
fn plain_swe(id: &str) -> bool {
    let number =
        |part: &&str| (1..=3).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    let Some(rest) = id.strip_prefix("swe-") else {
        return false;
    };
    let mut parts = rest.split('-').peekable();
    let version = parts.next_if(number).is_some();
    parts.next_if(number);
    parts.next_if_eq(&"flash");
    parts.next_if(|part| ["low", "medium", "high", "xhigh", "max"].contains(part));
    version && parts.next().is_none()
}

/// Whether somebody of this pool may be asked for it without using the plan.
pub(crate) fn gives(pool: &Pool, tool: &str, id: &str, offer: &Offer) -> bool {
    let all = &mut pool.resources.values();
    offer.price.as_deref() == Some("free")
        && all.any(|r| !r.disabled && name::tool(r) == Some(tool) && takes(r, id, offer))
}

fn ways<'a>(pool: &'a Pool, ledger: &Ledger) -> Vec<Way<'a>> {
    named(pool, ledger, &name::fleet(pool, ledger))
}

fn named<'a>(pool: &'a Pool, ledger: &Ledger, fleet: &Map<Value>) -> Vec<Way<'a>> {
    let model = |id: &str| fleet[id]["model"].as_str().map(bare);
    // Who can answer alone, by account and by the tool whose list holds.
    let mut teams = BTreeMap::<_, Vec<_>>::new();
    let alone = pool.actions.values().filter(|a| a.readers.is_empty());
    let alone: BTreeSet<_> = alone.map(|a| &a.writer).collect();
    for (id, r) in &pool.resources {
        if !r.disabled && alone.contains(id) {
            let team = teams.entry((&r.group, name::tool(r), name::list(r)));
            let team = team.or_default();
            team.push(id);
        }
    }
    let mut found = vec![];
    for ((group, tool, list), mut workers) in teams {
        // One that is on, if there is one.
        workers.sort_by_key(|id| ledger.off.contains(*id));
        let list = list.and_then(|list| ledger.listed.get(&list));
        let first = list.and_then(|list| list.models.get("default")?.usual.model.as_deref());
        let offers: Vec<_> = list
            .iter()
            .flat_map(|list| &list.models)
            .filter(|(key, _)| *key != "default" && clean_id(key))
            .filter_map(|(key, offer)| Some((key, offer, bare(offer.usual.model.as_deref()?))))
            .collect();
        for id in &workers {
            if offers.iter().any(|(.., listed)| model(id) == Some(*listed)) {
                continue; // It comes with the list, which knows its efforts.
            }
            let row = &fleet[*id];
            // Its own name says more than that nobody knows its model.
            let name = row["name"].as_str().filter(|_| model(id).is_some());
            found.push(Way {
                worker: id,
                pick: None,
                name: name.map_or_else(|| pretty(id), str::to_owned),
                mark: row["mark"].clone(),
                place: 0,
                effort: row["effort"].as_str().map(str::to_owned),
                fast: row["fast"] == true,
                usual: true,
                price: None,
            });
        }
        for (key, offer, id) in offers {
            let takes = |w: &&&String| takes(&pool.resources[**w], key, offer);
            let own = workers.iter().filter(takes).find(|w| model(w) == Some(id));
            // A worker with a limit of its own would count each call on that.
            let plain = || {
                workers
                    .iter()
                    .filter(takes)
                    .find(|w| pool.resources[**w].windows.is_empty())
            };
            // Only the plan of Claude has a limit for this model. Whoever pays for each use, or
            // has it in the plan of another tool, does not take from that.
            let plan = tool == Some("claude") && pool.groups[group].billing == "subscription";
            let own_limit = plan && id.starts_with("claude-fable-");
            let window = own_limit.then_some("fable");
            let Some(worker) = own.or_else(plain) else {
                continue;
            };
            if window.is_some_and(|window| !pool.windows.contains_key(window)) {
                continue;
            }
            let (name, known) = (read(id), own.map(|own| &fleet[*own]));
            // The name of a way is the one that its call gets, so what it did counts for it.
            let works = |uses: &Use| name::works(worker, uses, list, ledger);
            let alone = works(&Use {
                model: Some(key.clone()),
                ..Use::default()
            });
            let usual = known.unwrap_or(&alone);
            let (usual, quick) = (usual["effort"].as_str(), usual["fast"] == true);
            let mut efforts: Vec<_> = offer.efforts.iter().map(Some).collect();
            // A tool takes what the pool asks for even if its list has no efforts.
            let told = own.and_then(|own| name::asked(&pool.resources[*own]).effort);
            if usual.is_none_or(|usual| offer.efforts.iter().all(|effort| effort != usual)) {
                efforts.push(told.as_ref());
            }
            for faster in [false, true]
                .into_iter()
                .take(1 + usize::from(offer.faster))
            {
                for effort in &efforts {
                    let uses = Use {
                        model: Some(key.clone()),
                        effort: effort.cloned(),
                        fast: faster.then_some(true),
                    };
                    let row = works(&uses);
                    let (effort, fast) = (row["effort"].as_str(), row["fast"] == true);
                    let exact = Use {
                        model: row["model"].as_str().map(|id| bare(id).to_owned()),
                        effort: effort.map(str::to_owned),
                        fast: fast.then_some(true),
                    };
                    found.push(Way {
                        worker,
                        name: name.text.clone(),
                        mark: json!(name.mark),
                        place: match first {
                            Some(first) if bare(first) == id => 1,
                            _ => 2 + offer.place,
                        },
                        effort: exact.effort.clone(),
                        fast,
                        // Where each effort is a model of its own, the pool says which.
                        usual: effort == usual
                            && fast == quick
                            && (name.effort.is_none() || own.is_some()),
                        price: offer.price.clone(),
                        pick: Some(Pick {
                            uses,
                            exact,
                            window: window.map(str::to_owned),
                        }),
                    });
                }
            }
        }
    }
    found.sort_by_key(|way| way.place);
    found
}

/// The ways that workers leave open and that have room now. One that names no model
/// takes any of its tool, and one that names a family, such as `opus`, any of that. One
/// with an exact model stays as it is. So does whether it hurries, which can use more
/// of the plan. One of Devin with `--devin-free` is open to all that costs nothing.
pub(crate) fn open<'a>(pool: &'a Pool, ledger: &Ledger, at: u64) -> Vec<Way<'a>> {
    let fleet = name::fleet(pool, ledger);
    let mut found = named(pool, ledger, &fleet);
    found.retain(|way| {
        let Some(pick) = &way.pick else { return false };
        let r = &pool.resources[way.worker];
        let asked = name::asked(r);
        let free = way.price.is_some() && r.own().iter().any(|a| a == "--devin-free");
        let family = asked.model.as_deref().is_none_or(|id| {
            let family = read(id);
            if free {
                return !family.exact;
            }
            let mut words = family.text.split([' ', '-']);
            clean_id(id)
                && family.mark.is_some()
                && !family.exact
                && words.all(|word| way.name.split([' ', '-']).any(|part| part == word))
                && (family.effort.is_none() || family.effort == way.effort)
        });
        family
            && way.fast == (fleet[way.worker]["fast"] == true)
            && (asked.effort.is_none() || asked.effort == way.effort)
            && (pick.window.is_none() || {
                let mut picked = pool.clone();
                way.take(&mut picked);
                let mut usage = ledger.usage.clone();
                usage.charge(&picked, way.worker, at).is_ok()
            })
    });
    found
}

impl Way<'_> {
    /// Its name in the results of earlier jobs.
    pub(crate) fn id(&self) -> String {
        let exact = self.pick.as_ref().map(|pick| json!(pick.exact));
        name::way(self.worker, &exact.unwrap_or_default())
    }

    /// Let its worker work this way.
    pub(crate) fn take(&self, pool: &mut Pool) {
        if let Some(r) = pool.resources.get_mut(self.worker) {
            r.pick.clone_from(&self.pick);
        }
    }

    /// Whether its worker, which now works like this row, would only think less hard.
    pub(crate) fn eases(&self, now: &Value) -> bool {
        let level = |effort: Option<&str>| EFFORTS.iter().position(|step| Some(*step) == effort);
        now["name"] == *self.name && level(self.effort.as_deref()) < level(now["effort"].as_str())
    }

    /// Whether only one thing would be new for its worker, which now works like this row
    /// of `name::fleet`: another model, a step more or less effort, or what its tool
    /// would do by itself.
    pub(crate) fn near(&self, now: &Value, open: &[Self]) -> bool {
        if self.id() == name::way(self.worker, now) {
            return false;
        }
        if self.usual {
            return true;
        }
        let same = open.iter();
        let same = same.filter(|way| way.worker == self.worker && way.name == self.name);
        let effort = now["effort"].as_str();
        if now["name"] != *self.name {
            // One that costs nothing may have no such effort. Then the next one below it
            // is as good, or else the next one above.
            let far = |way: &Self| {
                let at = |effort| EFFORTS.iter().position(|step| Some(*step) == effort);
                let (to, from) = (at(way.effort.as_deref())?, at(effort)?);
                Some((to > from, to.abs_diff(from)))
            };
            let next = || {
                let own = far(self);
                own.is_some() && same.clone().filter_map(far).min() == own
            };
            let fits = self.effort.as_deref() == effort || self.price.is_some() && next();
            return fits && !same.clone().any(|way| way.usual);
        }
        let offered = |step: &&&str| {
            same.clone()
                .any(|way| way.effort.as_deref() == Some(**step))
        };
        let steps: Vec<_> = EFFORTS.iter().filter(offered).copied().map(Some).collect();
        let at = |effort| steps.iter().position(|step| *step == effort);
        // A tool that does not say how hard it thinks by itself passes for the middle.
        let from = at(effort).unwrap_or(steps.len() / 2);
        at(self.effort.as_deref()).is_some_and(|to| to.abs_diff(from) == 1)
    }
}

/// A model of an account's list, and how hard it can think.
#[derive(Serialize)]
struct Row<'a> {
    account: &'a str,
    model: String,
    efforts: Vec<String>,
    /// What it costs of the plan, and whether the account's workers may be asked for it.
    #[serde(flatten)]
    #[serde(skip_serializing_if = "Option::is_none")]
    price: Option<Price>,
}

#[derive(PartialEq, Serialize)]
struct Price {
    price: String,
    allowed: bool,
}

impl<'a> Row<'a> {
    fn add(rows: &mut Vec<Self>, new: Self, effort: Option<&str>) {
        let own =
            |r: &Self| (r.account, &r.model, &r.price) == (new.account, &new.model, &new.price);
        let at = rows.iter().position(own);
        let row = match at {
            Some(at) => &mut rows[at],
            None => {
                rows.push(new);
                rows.last_mut().unwrap()
            }
        };
        if let Some(effort) = effort
            .map(level)
            .filter(|e| !row.efforts.iter().any(|o| o == e))
        {
            row.efforts.push(effort.to_owned());
        }
    }
}

/// The models that the tool of each account lists now, a row for each. Where the tool
/// says what one costs, those that no worker may be asked for are there too.
pub(crate) fn offered(pool: &Pool, ledger: &Ledger) -> Vec<Value> {
    let mut rows = vec![];
    let price = |price: &Option<String>, allowed| {
        let price = price.clone()?;
        Some(Price { price, allowed })
    };
    for way in ways(pool, ledger) {
        let row = Row {
            account: &pool.resources[way.worker].group,
            model: way.name,
            efforts: vec![],
            price: price(&way.price, true),
        };
        Row::add(&mut rows, row, way.effort.as_deref());
    }
    let on = pool.resources.values().filter(|r| !r.disabled);
    let accounts: BTreeSet<_> = on
        .filter_map(|r| Some((&r.group, name::tool(r)?, name::list(r)?)))
        .collect();
    for (account, tool, list) in accounts {
        let list = ledger.listed.get(&list).into_iter();
        let mut list: Vec<_> = list.flat_map(|list| &list.models).collect();
        list.sort_by_key(|(_, offer)| offer.place);
        for (id, offer) in list {
            let team = pool.resources.values();
            let mut team = team.filter(|r| !r.disabled && r.group == *account);
            let priced = price(&offer.price, false);
            if priced.is_none() || team.any(|r| name::tool(r) == Some(tool) && takes(r, id, offer))
            {
                continue;
            }
            let name = read(id);
            let row = Row {
                account,
                model: name.text,
                efforts: vec![],
                price: priced,
            };
            Row::add(&mut rows, row, name.effort.as_deref());
        }
    }
    rows.into_iter().map(|row| json!(row)).collect()
}

/// Put beside each account what it offers: a row for each model, with every way to
/// ask for it.
pub fn offer(pool: &Pool, ledger: &Ledger, accounts: &mut Value) {
    let ways = ways(pool, ledger);
    let mut of: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (n, way) in ways.iter().enumerate() {
        let group = &pool.resources[way.worker].group;
        of.entry(group).or_default().push(n);
    }
    for account in accounts.as_array_mut().into_iter().flatten() {
        let groups = account["groups"].as_array().into_iter().flatten();
        let groups = groups.filter_map(|group| of.get(group.as_str()?));
        let own: BTreeSet<_> = groups.flatten().copied().collect();
        // One model on two computers is two rows.
        let mut rows: Vec<(&str, Option<&String>, Vec<&Way>)> = vec![];
        for way in own.into_iter().map(|n| &ways[n]) {
            let host = pool.resources[way.worker].host.as_ref();
            match rows
                .iter_mut()
                .find(|(name, on, _)| *name == way.name && *on == host)
            {
                Some((.., all)) => {
                    let same = |old: &&Way| (&old.effort, old.fast) == (&way.effort, way.fast);
                    if !all.iter().any(same) {
                        all.push(way);
                    }
                }
                None => rows.push((&way.name, host, vec![way])),
            }
        }
        if rows.is_empty() {
            continue;
        }
        let names: Vec<_> = rows.iter().map(|(name, ..)| *name).collect();
        let models = rows.into_iter().map(|(name, host, mut ways)| {
            let usual = ways.iter().position(|way| way.usual).unwrap_or(0);
            let (first, usual) = (ways[0], std::ptr::from_ref(ways[usual]));
            let place = |effort: &str| {
                let known = EFFORTS.iter().position(|known| *known == effort);
                known.unwrap_or(EFFORTS.len())
            };
            ways.sort_by_key(|way| (way.fast, way.effort.as_deref().map(place)));
            let ways = ways.into_iter().map(|way| {
                json!({
                    "worker":way.worker, "pick":way.pick.as_ref().map(|pick| &pick.uses),
                    "effort":way.effort.as_deref().map(level), "fast":way.fast.then_some(true),
                    "usual":std::ptr::eq(way, usual).then_some(true),
                })
            });
            let twice = names.iter().filter(|other| **other == name).count() > 1;
            let name = match host.filter(|_| twice) {
                Some(host) => format!("{name} on {host}"),
                None => name.to_owned(),
            };
            let window = first.pick.as_ref().and_then(|pick| pick.window.as_ref());
            json!({"name":name, "mark":first.mark, "window":window, "ways":ways.collect::<Vec<_>>()})
        });
        account["models"] = models.collect();
        show::trim(&mut account["models"]);
    }
}

/// The choice with these words for this worker, if Spool offers it.
pub fn choose(pool: &Pool, ledger: &Ledger, worker: &str, uses: &Use) -> Result<Pick> {
    ensure!(
        pool.resources.contains_key(worker),
        "unknown worker {worker}"
    );
    let ways = ways(pool, ledger);
    let picks: Vec<_> = ways
        .iter()
        .filter(|way| way.worker == worker)
        .filter_map(|way| way.pick.as_ref())
        .collect();
    if let Some(pick) = picks.iter().find(|pick| pick.uses == *uses) {
        return Ok((*pick).clone());
    }
    ensure!(
        !picks.is_empty(),
        "Spool offers no choice of models for {worker}. The lists of Claude Code, Codex, Grok and Antigravity on this computer come with spool status --all-in --live --refresh, that of Devin with spool providers --refresh"
    );
    let words = |all: Vec<Option<&String>>| {
        let mut all: Vec<_> = all.into_iter().flatten().map(String::as_str).collect();
        all.dedup();
        all.join(", ")
    };
    let of: Vec<_> = picks
        .iter()
        .filter(|pick| pick.uses.model == uses.model)
        .collect();
    let model = uses.model.as_deref().unwrap_or_default();
    ensure!(
        !of.is_empty(),
        "{worker} is not asked for {model}, only for {}",
        words(picks.iter().map(|pick| pick.uses.model.as_ref()).collect())
    );
    let efforts = words(of.iter().map(|pick| pick.uses.effort.as_ref()).collect());
    let fast = of.iter().any(|pick| pick.uses.fast.is_some());
    bail!(
        "{model} takes {} and has {} fast mode",
        if efforts.is_empty() {
            "no --effort".into()
        } else {
            format!("--effort {efforts}")
        },
        if fast { "a" } else { "no" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(workers: Value, listed: Value) -> (Pool, Ledger) {
        let mut pool =
            json!({"version":1,"default":"none","groups":{},"resources":{},"actions":{}});
        for (id, command) in workers.as_object().unwrap() {
            let (group, _) = id.split_once('-').unwrap_or((id, ""));
            let command: Vec<_> = command.as_str().unwrap().split(' ').collect();
            pool["groups"][group] = json!({"slots":1,"limit":9,"billing":"subscription"});
            pool["actions"][id] = json!({"writer":id});
            pool["resources"][id] =
                json!({"group":group,"command":command,"units":1,"context_bytes":9});
            if group == "studio" {
                pool["resources"][id]["host"] = json!("studio");
            }
        }
        let pool: Pool = serde_json::from_value(pool).unwrap();
        let mut ledger = Ledger::default();
        for (tool, models) in listed.as_object().unwrap() {
            let list = json!({"at":1,"models":models});
            ledger
                .listed
                .insert(tool.clone(), serde_json::from_value(list).unwrap());
        }
        (pool, ledger)
    }

    fn offered(workers: Value, listed: Value) -> Vec<String> {
        let (pool, ledger) = given(workers, listed);
        let groups = pool.groups.keys().map(|group| json!({"groups":[group]}));
        let mut accounts = groups.collect();
        offer(&pool, &ledger, &mut accounts);
        let mut out = vec![];
        for account in accounts.as_array().unwrap() {
            for model in account["models"].as_array().unwrap() {
                let ways = model["ways"].as_array().unwrap().iter().map(|way| {
                    let (worker, pick) = (way["worker"].as_str().unwrap(), &way["pick"]);
                    if !pick.is_null() {
                        // What is offered is taken.
                        let uses = serde_json::from_value(pick.clone()).unwrap();
                        assert_eq!(choose(&pool, &ledger, worker, &uses).unwrap().uses, uses);
                    }
                    let usual = if way["usual"] == true { "*" } else { "" };
                    let fast = if way["fast"] == true { " fast" } else { "" };
                    let effort = way["effort"].as_str().unwrap_or("-");
                    format!(
                        "{usual}{effort}{fast} {worker} {}",
                        pick["model"].as_str().unwrap_or("-")
                    )
                });
                let ways: Vec<_> = ways.collect();
                out.push(format!(
                    "{}: {}",
                    model["name"].as_str().unwrap(),
                    ways.join(", ")
                ));
            }
        }
        out
    }

    #[test]
    fn each_tool_offers_its_models_efforts_and_fast_modes() {
        // Codex says all of it, and one worker is enough for all its models. What
        // it takes by itself is the first.
        let sol = json!({"model":"gpt-6.2-sol","effort":"low","place":0,"efforts":["high","low"],"faster":true});
        let astra =
            json!({"model":"gpt-6.3-astra","effort":"medium","place":1,"efforts":["medium"]});
        assert_eq!(
            offered(
                json!({"codex":"python3 worker.py codex"}),
                json!({"codex":{"gpt-6.2-sol":sol,"gpt-6.3-astra":astra,"default":astra}})
            ),
            [
                "GPT-6.3-Astra: *medium codex gpt-6.3-astra",
                "GPT-6.2-Sol: *low codex gpt-6.2-sol, high codex gpt-6.2-sol, \
                 low fast codex gpt-6.2-sol, high fast codex gpt-6.2-sol",
            ]
        );
        // Grok's fast mode is a model of its own, and Antigravity's efforts are.
        let listed = json!({
            "grok":{"grok-4.7":{"model":"grok-4.7","place":0},"grok-4.7-build-fast":{"model":"grok-4.7-build-fast","place":1},
                "default":{"model":"grok-4.7","place":0}},
            "agy":{"gemini-4-neon-high":{"model":"gemini-4-neon-high","place":0},"gemini-4-neon-low":{"model":"gemini-4-neon-low","place":1}}
        });
        assert_eq!(
            offered(
                json!({"grok":"python3 worker.py grok","agy":"python3 worker.py agy --model gemini-4-neon-low"}),
                listed.clone()
            ),
            [
                "Gemini 4 Neon: *low agy gemini-4-neon-low, high agy gemini-4-neon-high",
                "Grok 4.7: *high grok grok-4.7, high fast grok grok-4.7-build-fast",
            ]
        );
        // Who has no list here offers what its pool names, on its own computer.
        assert_eq!(
            offered(
                json!({"devin-max":"python3 worker.py devin --model swe-2-1-max","devin-high":"python3 worker.py devin --model swe-2-1-high",
                    "studio-grok":"python3 worker.py grok","mine":"my-agent"}),
                listed
            ),
            [
                "SWE 2.1: *high devin-high -, max devin-max -",
                "Mine: *- mine -",
                "Studio grok: *- studio-grok -",
            ]
        );
    }

    #[test]
    fn a_worker_of_devin_is_asked_only_for_what_it_may_use() {
        let model = |id: &str, price: &str| json!({"model":id,"price":price});
        let listed = json!({"devin":{
            "swe-2-1-high":model("swe-2-1-high", "free"),"swe-2-1-max":model("swe-2-1-max", "free"),
            "swe-2-2-high":model("swe-2-2-high", "low"),"swe-2-3-priority-high":model("swe-2-3-priority-high", "free"),
            "swe-2-none":model("swe-2-none", "free"),"swe_2_high":model("swe_2_high", "free"),"swe.x-2-high":model("swe.x-2-high", "free"),"swe-1-2-3-high":model("swe-1-2-3-high", "free"),
            "glm-5.3":model("glm-5.3", "free"),"glm-5.4":model("glm-5.4", "free"),
            "gpt-6.2-sol-high":model("gpt-6.2-sol-high", "unknown"),"grok-4.7":model("grok-4.7", "high")}});
        let ids = |options: &str| -> Vec<String> {
            let command = format!("worker.py devin {options}");
            let (pool, ledger) = given(json!({"w":command}), listed.clone());
            let ways = ways(&pool, &ledger);
            let picks = ways.iter().filter_map(|way| way.pick.as_ref());
            let mut ids: Vec<_> = picks.filter_map(|pick| pick.uses.model.clone()).collect();
            ids.sort();
            ids
        };
        let swe = ["swe-2-1-high", "swe-2-1-max"];
        assert_eq!(ids("--model swe-high --devin-included"), swe);
        assert_eq!(
            ids("--model swe-high --devin-included --devin-free"),
            [&["glm-5.3", "glm-5.4"][..], &swe].concat()
        );
        let one = "--model glm-5.3 --devin-included --devin-preview glm-5.3";
        assert_eq!(ids(one), ["glm-5.3"]);
        // One that uses the plan has a reading of it, and all of them count there.
        assert_eq!(ids("--model grok-4.7").len(), 12);
        // Jobs try what is free by themselves, and what costs something only if asked.
        let new = |options: &str| new_for(&format!("worker.py devin {options}"), &listed, None);
        assert_eq!(
            new("--model swe-high --devin-included --devin-free"),
            ["glm-5.3", "glm-5.4 max", "swe-2-1-high high"]
        );
        assert_eq!(
            new("--model swe-high --devin-included"),
            ["swe-2-1-high high"]
        );
        assert_eq!(
            new("--model swe-2-1-high --devin-included --devin-free"),
            [""; 0]
        );
        assert_eq!(new("--model grok-4.7"), [""; 0]);
        // Of a model that has no such effort, the next one below is tried, or else above.
        let sol = |efforts: &[&str]| {
            let ids = efforts.iter().map(|effort| format!("gpt-6.2-sol-{effort}"));
            let mut all: BTreeMap<String, Value> =
                ids.map(|id| (id.clone(), model(&id, "free"))).collect();
            all.insert("swe-2-1-high".into(), model("swe-2-1-high", "free"));
            let command = "worker.py devin --model swe-high --devin-included --devin-free";
            let mut new = new_for(command, &json!({"devin":all}), None);
            new.retain(|id| id.starts_with("gpt-"));
            new
        };
        assert_eq!(
            sol(&["low", "medium", "max"]),
            ["gpt-6.2-sol-medium medium"]
        );
        assert_eq!(sol(&["xhigh", "max"]), ["gpt-6.2-sol-xhigh xhigh"]);
        assert_eq!(sol(&["low", "high", "max"]), ["gpt-6.2-sol-high high"]);
        // One that is off hides nothing: what costs something is there, and nobody may use it.
        let two = json!({"w":"worker.py devin --model swe-high --devin-included","x":"worker.py devin --model grok-4.7"});
        let (mut pool, ledger) = given(two, listed);
        let group = pool.resources["w"].group.clone();
        let off = pool.resources.get_mut("x").unwrap();
        (off.disabled, off.group) = (true, group);
        let rows = super::offered(&pool, &ledger);
        let grok = rows.iter().find(|row| row["model"] == "Grok 4.7");
        assert_eq!(grok.unwrap()["allowed"], false, "{rows:?}");
    }

    /// What a job may try of a worker with this command. With a pick it works that way.
    fn new_for(command: &str, listed: &Value, pick: Option<&str>) -> Vec<String> {
        let (mut pool, ledger) = given(json!({"w":command}), listed.clone());
        let original = pool.clone();
        let open = open(&original, &ledger, 0);
        if let Some(pick) = pick {
            let way = open.iter().find(|way| way.id() == pick).unwrap();
            way.take(&mut pool);
        }
        let now = &name::fleet(&pool, &ledger)["w"];
        let near = open.iter().filter(|way| way.near(now, &open));
        near.map(|way| way.id()[2..].to_owned()).collect()
    }

    #[test]
    fn a_worker_without_an_exact_model_can_try_one_new_thing() {
        let all = ["low", "medium", "high", "xhigh", "max"];
        let neon = |effort: &str| json!({"model":format!("gemini-4-neon-{effort}")});
        let sol = json!({"model":"gpt-6.2-sol","effort":"low","efforts":["low","medium","high"],"faster":true});
        let listed = json!({
            "claude":{"opus":{"model":"claude-opus-5-6","efforts":all},
                "sonnet":{"model":"claude-sonnet-5-6","efforts":["low","high"]}},
            "codex":{"gpt-6.2-sol":sol,"default":sol,
                "gpt-6.3-astra":{"model":"gpt-6.3-astra","effort":"high","efforts":["low","high"]}},
            "grok":{"grok-4.7":{"model":"grok-4.7"},"grok-4.7-build-fast":{"model":"grok-4.7-build-fast"},
                "default":{"model":"grok-4.7"}},
            "agy":{"gemini-4-neon-high":neon("high"),"gemini-4-neon-medium":neon("medium"),
                "gemini-4-neon-low":neon("low"),"gemini-4-carbon-low":{"model":"gemini-4-carbon-low"}}
        });
        let new = |command: &str, pick| new_for(command, &listed, pick);
        // A family stays one. The documented default of Opus 5.6 is medium.
        let opus = "worker.py claude --model opus";
        let steps = ["claude-opus-5-6 low", "claude-opus-5-6 high"];
        assert_eq!(new(opus, None), steps);
        // From there it goes on, or back to what the pool says.
        assert_eq!(
            new(opus, Some("w claude-opus-5-6 xhigh")),
            [
                "claude-opus-5-6 medium",
                "claude-opus-5-6 high",
                "claude-opus-5-6 max"
            ]
        );
        assert_eq!(
            new("worker.py claude --model opus --effort max", None),
            [""; 0]
        );
        for exact in ["claude-opus-5-6", "opus[1m]", "default"] {
            let pinned = format!("worker.py claude --model {exact}");
            assert_eq!(new(&pinned, None), [""; 0], "{exact}");
        }
        // Another model starts as its tool does, but nobody else asks for a fast mode.
        let codex = "worker.py codex";
        assert_eq!(
            new(codex, None),
            ["gpt-6.2-sol medium", "gpt-6.3-astra high"]
        );
        assert_eq!(
            new(codex, Some("w gpt-6.3-astra high")),
            ["gpt-6.2-sol low", "gpt-6.3-astra low"]
        );
        assert_eq!(
            new("worker.py codex --fast", None),
            ["gpt-6.2-sol medium fast"]
        );
        // With an effort in the pool, only the model is open.
        assert_eq!(
            new("worker.py codex --effort high", None),
            ["gpt-6.3-astra high"]
        );
        assert_eq!(new("worker.py codex --model gpt-6.2-sol", None), [""; 0]);
        assert_eq!(new("worker.py grok", None), [""; 0]);
        // Where each effort is a model of its own, another model keeps the effort.
        let low = Some("w gemini-4-neon-low low");
        assert_eq!(
            new("worker.py agy --model gemini", low),
            ["gemini-4-carbon-low low", "gemini-4-neon-medium medium"]
        );
        assert_eq!(
            new("worker.py agy --model gemini-neon", low),
            ["gemini-4-neon-medium medium"]
        );
        assert_eq!(
            new("worker.py agy --model gemini-4-neon-low", None),
            [""; 0]
        );
    }

    #[test]
    fn a_choice_has_the_name_that_its_call_gets() {
        let sol =
            json!({"model":"gpt-6.2-sol","effort":"low","efforts":["low","high"],"faster":true});
        let listed = json!({
            "claude":{"opus":{"model":"claude-opus-5-6[1m]","efforts":["low","high"]},
                "haiku":{"model":"claude-haiku-4-5-20251001"}},
            "codex":{"gpt-6.2-sol":sol,"default":sol},
            "grok":{"grok-4.7":{"model":"grok-4.7"},"grok-4.6":{"model":"grok-4.6"},
                "grok-4.7-build-fast":{"model":"grok-4.7-build-fast"},"default":{"model":"grok-4.7"}},
            "agy":{"gemini-4-neon-low":{"model":"gemini-4-neon-low"},"gemini-4-neon":{"model":"gemini-4-neon"}}
        });
        for command in [
            "worker.py claude",
            "worker.py claude --model opus --effort max",
            "worker.py codex --effort xhigh",
            "worker.py grok",
            "worker.py grok --effort low",
            "worker.py agy --model gemini",
        ] {
            let (pool, ledger) = given(json!({"w":command}), listed.clone());
            for way in ways(&pool, &ledger).iter().filter(|way| way.pick.is_some()) {
                let mut taken = pool.clone();
                way.take(&mut taken);
                let r = &taken.resources["w"];
                let mut call = json!({});
                name::note(&mut call, r, &[], &ledger);
                assert_eq!(way.id(), name::way("w", &call), "{command}");
                let row = &name::fleet(&taken, &ledger)["w"];
                assert_eq!(way.id(), name::way("w", row), "{command}");
            }
        }
        // What the pool asks for can be chosen too, where the tool lists no efforts.
        let (pool, ledger) = given(json!({"w":"worker.py grok --effort low"}), listed);
        let ways = ways(&pool, &ledger);
        let own = ways.iter().find(|way| way.usual).unwrap();
        assert_eq!(own.id(), "w grok-4.7 low");
        assert_eq!(
            own.pick.as_ref().unwrap().uses.effort.as_deref(),
            Some("low")
        );
    }

    #[test]
    fn a_model_with_a_limit_of_its_own_needs_room_there() {
        let model = |id: &str| json!({"model":id});
        let listed = json!({"claude":{"opus":model("claude-opus-5-6"),
            "fable":model("claude-fable-5-2"),"default":model("claude-opus-5-6")}});
        let (mut pool, ledger) = given(json!({"w":"worker.py claude --project"}), listed);
        let ways = |pool: &Pool, at| -> Vec<_> {
            let open = open(pool, &ledger, at);
            open.iter().map(Way::id).collect()
        };
        let opus = ["w claude-opus-5-6 medium"];
        assert_eq!(ways(&pool, 5), opus, "the pool does not know that limit");
        let window = json!({"kind":"expires","limit":1,"expires_at":10});
        let window = serde_json::from_value(window).unwrap();
        pool.windows.insert("fable".into(), window);
        assert_eq!(
            ways(&pool, 5),
            ["w claude-opus-5-6 medium", "w claude-fable-5-2 medium"]
        );
        assert_eq!(ways(&pool, 10), opus, "nothing is left of it");
        // An organization pays for each use, so that limit of the plan is not its own.
        for limit in [true, false] {
            if !limit {
                pool.windows.clear();
            }
            pool.groups.get_mut("w").unwrap().billing = "credit".into();
            assert_eq!(ways(&pool, 10).len(), 2, "{limit}");
        }
    }
}

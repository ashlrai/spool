//! What a person can choose for one call: each model of an account, how hard it
//! thinks and whether it hurries. The tools' own lists say what there is. Spool
//! takes only what it offers here, so a choice always counts on the right limit.
use super::{
    clean_id,
    name::{self, EFFORTS, Use, bare, level, read},
};
use crate::{holdings::pretty, show, spec::Pool, store::Ledger};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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
struct Way<'a> {
    worker: &'a String,
    pick: Option<Pick>,
    name: String,
    mark: Value,
    /// Its place in the tool's list. What only the pool names comes first, then what
    /// the tool takes by itself.
    place: u32,
    effort: Option<String>,
    fast: bool,
    /// What the pool or the tool does when nobody says more than the model.
    usual: bool,
}

fn ways<'a>(pool: &'a Pool, ledger: &Ledger) -> Vec<Way<'a>> {
    let fleet = name::fleet(pool, ledger);
    let model = |id: &str| fleet[id]["model"].as_str().map(bare);
    // Who can answer alone, by account and by the tool whose list holds.
    let mut teams = BTreeMap::<_, Vec<_>>::new();
    for (id, r) in &pool.resources {
        let mut actions = pool.actions.values();
        if !r.disabled && actions.any(|a| a.writer == *id && a.readers.is_empty()) {
            let team = teams.entry((&r.group, name::tool(r))).or_default();
            team.push(id);
        }
    }
    let mut found = vec![];
    for ((_, tool), mut workers) in teams {
        // One that is on, if there is one.
        workers.sort_by_key(|id| ledger.off.contains(*id));
        let list = tool.and_then(|tool| ledger.listed.get(tool));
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
            });
        }
        for (key, offer, id) in offers {
            let own = workers.iter().find(|w| model(w) == Some(id));
            // A worker with a limit of its own would count each call on that.
            let plain = || {
                workers
                    .iter()
                    .find(|w| pool.resources[**w].windows.is_empty())
            };
            let window = id.starts_with("claude-fable-").then_some("fable");
            let Some(worker) = own.or_else(plain) else {
                continue;
            };
            if window.is_some_and(|window| !pool.windows.contains_key(window)) {
                continue;
            }
            let (name, known) = (read(id), own.map(|own| &fleet[*own]));
            let usual = name.effort.as_deref();
            let usual = usual.or_else(|| known?["effort"].as_str());
            let usual = usual.or(offer.usual.effort.as_deref());
            let quick = known.is_some_and(|known| known["fast"] == true)
                || name.fast
                || offer.usual.fast == Some(true);
            let mut efforts: Vec<_> = offer.efforts.iter().map(Some).collect();
            if usual.is_none_or(|usual| offer.efforts.iter().all(|effort| effort != usual)) {
                efforts.push(None);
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
                    let effort = effort.map(String::as_str).or(usual);
                    let fast = faster || name.fast || offer.usual.fast == Some(true);
                    let exact = Use {
                        model: Some(id.to_owned()),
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

/// Put beside each account what it offers: a row for each model, with every way to
/// ask for it.
pub fn offer(pool: &Pool, ledger: &Ledger, accounts: &mut Value) {
    let ways = ways(pool, ledger);
    for account in accounts.as_array_mut().into_iter().flatten() {
        let groups = account["groups"].as_array().cloned().unwrap_or_default();
        // One model on two computers is two rows.
        let mut rows: Vec<(&str, Option<&String>, Vec<&Way>)> = vec![];
        for way in &ways {
            let r = &pool.resources[way.worker];
            if !groups.contains(&json!(r.group)) {
                continue;
            }
            let host = r.host.as_ref();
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
        "Spool offers no choice of models for {worker}. The lists of Claude Code, Codex, Grok and Antigravity on this computer come with spool status --all-in --live --refresh"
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

    fn offered(workers: Value, listed: Value) -> Vec<String> {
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
                "Grok 4.7: *- grok grok-4.7, - fast grok grok-4.7-build-fast",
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
}

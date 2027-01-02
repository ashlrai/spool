//! What a pool draws from, in words: each account that somebody pays for, was given
//! or owns, and what runs out on it. Every view shows this list. So a name stands in
//! one place, and nobody has to know what a window is called.
use crate::{
    agents,
    fleet::LOCAL,
    integrations, meter,
    quota::Window,
    show,
    spec::{Pool, Resource},
    store::Ledger,
};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

const HOUR: u64 = 3600;
const WEEK: u64 = 168 * HOUR;
/// The end of January 8, 2027, in California.
const DUET_OFFER: u64 = 1_799_481_600;
/// In this order they are listed.
const KINDS: [&str; 7] = [
    "Subscription",
    "Persistent agent",
    "Organization",
    "API credit",
    "API key",
    "Local model",
    "Computer",
];

/// An account Spool knows by name.
struct Known {
    /// What a group, a program or the first part of a window is called in a pool.
    /// The first one is the id of the account.
    ids: Vec<&'static str>,
    name: &'static str,
    maker: &'static str,
    /// Its mark in the catalog of the app.
    mark: &'static str,
    /// What the plan is used through.
    tool: Option<&'static str>,
    /// The key its workers cannot do without.
    key: Option<&'static str>,
}

#[rustfmt::skip]
static KNOWN: LazyLock<Vec<Known>> = LazyLock::new(|| {
    let mut all = vec![
        Known { ids: vec!["claude", "fable", "opus", "sonnet", "haiku"], name: "Claude subscription", maker: "Anthropic", mark: "claude-code", tool: Some("Claude Code"), key: None },
        Known { ids: vec!["codex", "chatgpt"], name: "Codex subscription", maker: "OpenAI", mark: "codex", tool: Some("Codex"), key: None },
        Known { ids: vec!["grok"], name: "Grok subscription", maker: "xAI", mark: "grok", tool: Some("Grok Build"), key: None },
        Known { ids: vec!["devin", "devin-pro", "devin-max", "devin-included"], name: "Devin", maker: "Cognition", mark: "devin", tool: Some("Devin"), key: None },
        Known { ids: vec!["antigravity", "agy", "google"], name: "Antigravity", maker: "Google", mark: "antigravity", tool: Some("Antigravity"), key: None },
        Known { ids: vec!["glm", "zai"], name: "GLM Lite", maker: "Z.ai", mark: "zai", tool: Some("Claude Code"), key: Some("ZAI_CODING_PLAN_KEY") },
        Known { ids: vec!["openai"], name: "OpenAI organization", maker: "OpenAI", mark: "openai", tool: None, key: Some("OPENAI_API_KEY") },
        Known { ids: vec!["anthropic", "claude-console"], name: "Anthropic organization", maker: "Anthropic", mark: "anthropic", tool: None, key: Some("ANTHROPIC_API_KEY") },
        Known { ids: vec!["xai"], name: "xAI organization", maker: "xAI", mark: "xai", tool: None, key: Some("XAI_API_KEY") },
        Known { ids: vec!["meta"], name: "Meta Model API", maker: "Meta", mark: "meta", tool: None, key: Some("META_API_KEY") },
        Known { ids: vec!["openrouter"], name: "OpenRouter", maker: "OpenRouter", mark: "openrouter", tool: None, key: Some("OPENROUTER_API_KEY") },
    ];
    all.extend(agents::ALL.iter().filter(|agent| agent.kind.is_some()).map(|agent| Known {
        ids: [Some(&agent.id), agent.program.as_ref()].into_iter().flatten().chain(&agent.also).map(String::as_str).collect(),
        name: &agent.name,
        maker: agent.maker.as_deref().unwrap_or(&agent.name),
        mark: &agent.mark,
        tool: (!agent.persistent()).then_some(&agent.name),
        key: None,
    }));
    all
});

/// The row for a name, and what else the name says: `claude-2` is a second Claude
/// subscription, and `studio-codex` one of Codex.
fn known(id: &str) -> Option<(usize, &str)> {
    let rest = |own: &str| {
        let after = id.strip_prefix(own);
        let after = after.and_then(|rest| rest.strip_prefix('-').or(rest.is_empty().then_some("")));
        after.or_else(|| id.strip_suffix(own)?.strip_suffix('-'))
    };
    let all = KNOWN.iter().enumerate();
    all.flat_map(|(n, k)| k.ids.iter().map(move |own| (n, *own)))
        .filter_map(|(n, own)| Some((own.len(), n, rest(own)?)))
        .max_by_key(|(length, ..)| *length)
        .map(|(_, n, rest)| (n, rest))
}

/// Who gave the key that this tool works with, if it needs one.
pub(crate) fn key_from(tool: &str) -> Option<(&'static str, &'static str)> {
    let (n, _) = known(tool)?;
    KNOWN[n].key.map(|key| (key, KNOWN[n].maker))
}

/// An agent with a computer of its own. Nobody here starts it.
fn persistent(n: usize) -> Option<&'static agents::Agent> {
    agents::get(KNOWN[n].ids[0]).filter(|agent| agent.persistent())
}

/// The row for a group. A plan that is called after its maker is not the organization
/// of that name. What runs out on it says which plan it is.
fn plan<'a>(pool: &'a Pool, id: &'a str) -> Option<(usize, &'a str)> {
    let found = known(id)?;
    let by_key = KNOWN[found.0].tool.is_none() && KNOWN[found.0].key.is_some();
    match pool.groups.get(id) {
        Some(group) if by_key && group.billing == "subscription" => {
            let mut windows = group.windows.iter();
            windows.find_map(|window| known(parts(window).0))
        }
        _ => Some(found),
    }
}

/// Who makes the accounts of a pool, and whether each is a plan. `spool init` also writes
/// down accounts that nobody has connected, with workers that are off.
pub(crate) fn makers(pool: &Pool) -> BTreeSet<(&'static str, bool)> {
    let connected = |id: &String| {
        let own = pool.resources.values().filter(|r| r.group == *id);
        let mut off = own.map(|r| r.disabled).peekable();
        off.peek().is_none() || !off.all(|off| off)
    };
    let groups = pool.groups.iter();
    let groups = groups.filter(|(id, g)| g.billing != "local" && connected(id));
    let row = |id: &String| {
        // Its name says nothing, so what its workers run does.
        let mut own = pool.resources.values().filter(|r| r.group == *id);
        let by_tool = || known(own.find_map(|r| integrations::adapter(r, "").1)?);
        Some(&KNOWN[plan(pool, id).or_else(by_tool)?.0])
    };
    groups
        .filter_map(|(id, g)| Some((row(id)?.maker, g.billing == "subscription")))
        .collect()
}

/// `claude` and `week` of `claude-week`.
pub(crate) fn parts(window: &str) -> (&str, &str) {
    if window == "fable" {
        // The week of one model of Claude, which its name does not say.
        return ("claude-fable", "week");
    }
    let (of, period) = window.rsplit_once('-').unwrap_or(("", window));
    match period {
        "short" | "session" | "day" | "week" | "month" | "primary" | "secondary" | "grant"
        | "credit" => (of, period),
        _ => (window, ""),
    }
}

/// Whether the time of a limit starts with its first use, and nobody has used it yet.
/// Until then it has no end, and its reading names one soon that only stands in. A report
/// that knows the readings before it says so itself.
pub(crate) fn waits(id: &str, row: &Value) -> bool {
    let at = |key: &str| row[key].as_u64();
    let soon = at("reset_at").zip(at("observed_at"));
    let soon = soon.and_then(|(end, read)| end.checked_sub(read));
    row["unbegun"] == true
        || row["observed_remaining_bps"] == 10_000
            && match id {
                "duet-day" | "glm-short" | "glm-week" => soon.is_some_and(|soon| soon < HOUR),
                // `adapters/claude-usage/read.mjs` says exactly that.
                _ => is(id, "claude-code") && soon == Some(300),
            }
}

fn is(window: &str, mark: &str) -> bool {
    known(parts(window).0).is_some_and(|(n, _)| KNOWN[n].mark == mark)
}

/// Whether it ends and does not start over.
pub(crate) fn is_credit(pool: &Pool, window: &str) -> bool {
    matches!(pool.windows[window], Window::Expires { .. })
        || matches!(parts(window).1, "grant" | "credit")
}

pub(crate) fn pretty(id: &str) -> String {
    let words = id.replace(['-', '_'], " ");
    let mut letters = words.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect()
}

fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// How long a limit runs, where its kind or its name tells.
pub(crate) fn length(pool: &Pool, id: &str) -> Option<u64> {
    match pool.windows[id] {
        Window::Periodic { seconds, .. } => return Some(seconds),
        Window::Expires { .. } => return None,
        _ => {}
    }
    match parts(id).1 {
        "short" | "session" => Some(5 * HOUR),
        "day" => Some(24 * HOUR),
        "week" | "secondary" => Some(WEEK),
        // Codex calls its week primary too, where a plan has no other limit.
        "primary" if is(id, "codex") => {
            let both = pool
                .windows
                .contains_key(&id.replace("primary", "secondary"));
            Some(if both { 5 * HOUR } else { WEEK })
        }
        _ => None,
    }
}

/// What people call a limit of these groups.
fn title(groups: &[&String], id: &str, length: Option<u64>) -> String {
    let (of, period) = parts(id);
    let after = groups
        .iter()
        .find_map(|group| match of.strip_prefix(group.as_str())? {
            "" => Some(""),
            rest => rest.strip_prefix('-'),
        });
    // What is left of its name says which part of the account it holds for.
    let part = match known(of) {
        Some((_, "")) => "",
        other => after.or(other.map(|(_, rest)| rest)).unwrap_or_default(),
    };
    let name = match period {
        "week" if is(id, "claude-duet") => "Weekly credit",
        "day" if is(id, "claude-duet") => "24-hour credit",
        "short" | "session" => "5 hours",
        "day" => "Daily",
        "week" | "secondary" => "Weekly",
        "month" => "Monthly",
        "grant" | "credit" => "Credit",
        "primary" if length == Some(WEEK) => "Weekly",
        "primary" if length.is_some() => "5 hours",
        "primary" => "Plan limit",
        _ => return pretty(if part.is_empty() { id } else { part }),
    };
    if part.is_empty() {
        name.into()
    } else {
        // What sets it apart comes first, so a narrow view does not cut that off.
        format!("{} {}", pretty(part), name.to_lowercase())
    }
}

/// The same in a sentence, such as `Claude's week`.
pub(crate) fn called(pool: &Pool, id: &str) -> String {
    let what = match length(pool, id).map(|seconds| seconds / HOUR) {
        _ if is_credit(pool, id) => "credit",
        Some(5) => "five-hour limit",
        Some(24) => "day",
        Some(168) => "week",
        _ if parts(id).1 == "month" => "month",
        _ => return id.into(),
    };
    let Some((n, part)) = known(parts(id).0) else {
        return id.into();
    };
    let name = KNOWN[n].name.trim_end_matches(" subscription");
    let name = name.trim_end_matches(" organization");
    match part {
        "" => format!("{name}'s {what}"),
        part => format!("{name} {}'s {what}", pretty(part)),
    }
}

struct View<'a> {
    pool: &'a Pool,
    ledger: &'a Ledger,
    /// What `meter::snapshot` said, with the forecasts of `leftover`, and when.
    usage: &'a Value,
    at: u64,
    has: &'a dyn Fn(&str) -> bool,
}

/// The row for what a teammate is.
fn kind(mate: &Value) -> Option<usize> {
    let (n, rest) = known(mate["kind"].as_str()?)?;
    (rest.is_empty() && persistent(n).is_some()).then_some(n)
}

/// Every account of a pool. `signed_out` are the workers whose program asks for a
/// sign-in, `seen` is what a probe said of each worker, `has` tells whether a
/// worker would get a key of that name, and `team` how each teammate is.
pub(crate) fn list(
    pool: &Pool,
    ledger: &Ledger,
    usage: &Value,
    signed_out: &BTreeSet<String>,
    seen: &Value,
    has: &dyn Fn(&str) -> bool,
    team: &Value,
) -> Value {
    let id = |n: usize| KNOWN[n].ids[0];
    let mut groups = BTreeMap::<&str, Vec<&String>>::new();
    // The account of each window.
    let mut home = BTreeMap::<&str, &str>::new();
    for (name, group) in &pool.groups {
        let same = plan(pool, name);
        let whole = same.filter(|(_, rest)| rest.is_empty());
        // Groups with a limit in common draw from one account.
        let shared = group.windows.iter().find_map(|w| home.get(w.as_str()));
        let key = shared
            .copied()
            .unwrap_or(whole.map_or(name.as_str(), |(n, _)| id(n)));
        let members = pool.resources.values().filter(|r| r.group == *name);
        for window in group.windows.iter().chain(members.flat_map(|r| &r.windows)) {
            // The credit of Duet stays its own, whoever may draw from it.
            let other = known(parts(window).0).filter(|(n, _)| same.is_some_and(|(m, _)| m != *n));
            home.entry(window)
                .or_insert(other.map_or(key, |(n, _)| id(n)));
        }
        groups.entry(key).or_default().push(name);
    }
    for window in pool.windows.keys() {
        // Nobody draws from it, so only its name tells.
        let of = match parts(window).0 {
            "" => window,
            of if groups.contains_key(of) => of,
            of => known(of).map_or(of, |(n, _)| id(n)),
        };
        home.entry(window).or_insert(of);
    }
    // A teammate is an account too, also where nothing here draws from it. One more of
    // the same kind has a row of its own.
    let team = team.as_object().into_iter().flatten();
    let team: Vec<_> = team
        .map(|(name, mate)| (format!("@{name}"), mate))
        .collect();
    let mut mates = BTreeMap::<&str, &Value>::new();
    for (name, mate) in &team {
        let own = kind(mate).map(id).filter(|id| !mates.contains_key(id));
        mates.insert(own.unwrap_or(name), mate);
    }
    let view = View {
        pool,
        ledger,
        usage,
        has,
        at: usage["as_of"].as_u64().unwrap_or(0),
    };
    let ids = groups.keys().chain(home.values()).chain(mates.keys());
    let ids: BTreeSet<_> = ids.copied().collect();
    let mut found: Vec<_> = ids
        .into_iter()
        .filter_map(|id| {
            let windows = home
                .iter()
                .filter(|(_, of)| **of == id)
                .map(|(window, _)| *window);
            view.account(
                id,
                groups.get(id).map_or(&[], Vec::as_slice),
                &windows.collect::<Vec<_>>(),
                mates.get(id).copied(),
            )
        })
        .collect();
    found.sort_by_key(|account| account.order);
    let names: Vec<_> = found.iter().map(|account| account.name.clone()).collect();
    let mut rows = Value::Array(vec![]);
    for Account {
        id,
        mut name,
        named,
        mut row,
        ..
    } in found
    {
        // Two accounts look the same. The pool says for one of them which it is.
        if !named && names.iter().filter(|other| **other == name).count() > 1 {
            name = format!("{name} ({})", pretty(id));
        }
        row["name"] = json!(name);
        let workers: Vec<_> = row["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let probe = |id: &str| &seen[id]["observation"];
        let any = |state: &str| workers.iter().any(|id| probe(id)["state"] == state);
        let out = |id: &&str| signed_out.contains(*id) || probe(id)["evidence"] == "signed_out";
        let new = |id: &&str| crate::rehearsal::outgrown(ledger, pool, id).is_some();
        let state = match row["state"].as_str() {
            Some("needs_key") => None,
            _ if !workers.is_empty() && workers.iter().all(out) => Some("signed_out"),
            _ if !workers.is_empty() && workers.iter().all(new) => Some("too_new"),
            Some("unchecked") if any("available") => Some("ready"),
            Some("unchecked") if any("unavailable") => Some("offline"),
            _ => None,
        };
        if let Some(state) = state {
            row["state"] = json!(state);
            if state == "signed_out" {
                row["fix"] = json!("sign_in");
            }
        }
        rows.as_array_mut().unwrap().push(row);
    }
    show::trim(&mut rows);
    rows
}

/// When a limit starts over, or when what is left of it ends.
fn turns(limit: &Value) -> Option<(&'static str, u64)> {
    let at = |key: &str| limit[key].as_u64();
    let ends = at("ends_at").map(|end| ("ends_at", end));
    // A block that ends gives nothing new.
    let reset = at("resets_at").filter(|_| limit["state"] != "blocked");
    ends.or(at("next_at").or(reset).map(|reset| ("resets_at", reset)))
}

/// The accounts of a report by what starts over or ends next on each, the soonest first,
/// with what is left of that. Where nothing is known to, they keep their order at the end
/// and say what is left of the limit to watch.
pub(crate) fn by_reset(usage: &Value) -> Value {
    let now = usage["as_of"].as_u64().unwrap_or(0);
    let row = |account: &Value| {
        let limits = || account["limits"].as_array().into_iter().flatten();
        let next = limits().filter_map(|limit| Some((limit, turns(limit)?)));
        let next = next
            .filter(|(_, (_, at))| *at > now)
            .min_by_key(|(_, (_, at))| *at);
        let watch = || limits().find(|limit| limit["tightest"] == true);
        let limit = next
            .map(|(limit, _)| limit)
            .or_else(watch)
            .unwrap_or(&Value::Null);
        let mut row = json!({"id":account["id"],"name":account["name"],"limit":limit["name"],
            "state":limit["state"],"percent_left":limit["percent_left"],
            "dollars_left":limit["dollars_left"]});
        let turn = next.map(|(_, turn)| turn);
        if let Some((key, at)) = turn {
            row[key] = json!(at);
        } else if limit["state"] == "ended" {
            row["ended_at"] = limit["ends_at"].clone();
        }
        (turn.map_or(u64::MAX, |(_, at)| at), row)
    };
    let accounts = usage["accounts"].as_array().into_iter().flatten();
    let mut rows: Vec<_> = accounts.map(row).collect();
    rows.sort_by_key(|(at, _)| *at);
    let mut rows = rows.into_iter().map(|(_, row)| row).collect();
    show::trim(&mut rows);
    rows
}

struct Account<'a> {
    id: &'a str,
    name: String,
    /// Whether the pool says what it is, and not only what draws from it.
    named: bool,
    /// By what it is, then as in the table, and this computer before others. What
    /// nobody read keeps its place.
    order: (usize, usize, bool),
    row: Value,
}

impl View<'_> {
    fn account<'a>(
        &self,
        id: &'a str,
        groups: &[&String],
        windows: &[&str],
        mate: Option<&Value>,
    ) -> Option<Account<'a>> {
        let pool = self.pool;
        let draws = |r: &Resource, window: &str| {
            let mut all = pool.groups[&r.group].windows.iter().chain(&r.windows);
            all.any(|id| id == window)
        };
        let members: Vec<_> = pool
            .resources
            .iter()
            .filter(|(_, r)| groups.contains(&&r.group) || windows.iter().any(|w| draws(r, w)))
            .collect();
        let on: Vec<_> = members
            .iter()
            .copied()
            .filter(|(_, r)| !r.disabled)
            .collect();
        let mut limits = vec![];
        for window in windows {
            if self.usage["windows"][*window]["absent"] == true {
                continue;
            }
            let mut row = self.limit(groups, window);
            let users = members.iter().filter(|(_, r)| draws(r, window));
            let (off, users): (Vec<_>, Vec<_>) = users.partition(|(_, r)| r.disabled);
            // Only workers that are off could use it, and it has no number.
            if users.is_empty() && !off.is_empty() && row["percent_left"].is_null() {
                continue;
            }
            // Keep known readings of disabled-only models, but do not say they limit the workers that are on.
            let only_off = users.is_empty() && !off.is_empty() && !on.is_empty();
            let part = only_off || !users.is_empty() && users.len() < on.len();
            if part {
                let scope = if only_off { &off } else { &users };
                row["only_for"] = scope.iter().map(|(id, _)| id.as_str()).collect();
            }
            limits.push((part, length(pool, window).unwrap_or(WEEK), row));
        }
        // The shorter name is the plain one: Weekly comes before Opus weekly.
        limits.sort_by_key(|(part, length, row)| {
            let name = row["name"].as_str().unwrap_or_default().to_owned();
            (*part, *length, name.len(), name)
        });
        let mut limits: Vec<_> = limits.into_iter().map(|(.., row)| row).collect();
        let billing = groups.first().map(|id| pool.groups[*id].billing.as_str());
        let local = billing == Some("local");
        let agent = match mate {
            Some(mate) => kind(mate),
            None => known(id).map(|(n, _)| n),
        };
        let agent = agent.and_then(|n| Some((n, persistent(n)?)));
        // Nothing says what is left of a dot, so there is nothing to wait for either.
        let dot = (mate.is_some() || agent.is_some())
            && agent.is_none_or(|(n, _)| KNOWN[n].mark != "claude-duet")
            && limits.is_empty();
        let nobody = members.is_empty();
        if on.is_empty() && limits.is_empty() && (local || nobody && !dot && mate.is_none()) {
            return None;
        }
        let applies = |row: &Value| {
            row["only_for"].as_array().is_none_or(|scope| {
                scope.iter().any(|id| {
                    on.iter()
                        .any(|(worker, _)| id.as_str() == Some(worker.as_str()))
                })
            })
        };
        let read = limits
            .iter()
            .any(|row| applies(row) && row["state"] != "unread");
        let never = !local && !read && (on.is_empty() && !(dot && nobody) || !limits.is_empty());
        // A number that a person set for Spool. It stands beside the limit of the maker only when
        // it holds all work back, since two limits for one plan read like a mistake. The largest
        // number a pool can hold stands for none. An agent in the cloud has a number of its own,
        // and the others of its account go on when that is used up.
        let working = groups
            .iter()
            .filter(|id| on.iter().any(|(_, r)| r.group == ***id));
        let counts: Option<Vec<_>> = working
            .map(|id| {
                let g = &self.usage["groups"][id.as_str()];
                let set = g["limit"].as_u64().is_some_and(|n| n < u32::MAX.into());
                (set || g["expires_at"].is_u64()).then_some(g)
            })
            .collect();
        let least = counts.into_iter().flatten().min_by_key(|g| {
            let left = g["remaining"].as_u64();
            (left == Some(0), left)
        });
        if let Some(least) = least
            && (!local && !read || least["remaining"] == 0)
        {
            limits.push(own(least));
        }
        // The one to watch: of those that hold for the whole account, what runs out first.
        let tightest = (0..limits.len())
            .filter(|n| applies(&limits[*n]))
            .min_by_key(|n| {
                let row = &limits[*n];
                let rank = match row["state"].as_str() {
                    // While it has room, it says nothing about what a plan still holds.
                    Some("current") if row["id"] == OWN => 4,
                    Some("current" | "used_up" | "blocked") => 0,
                    Some("ended") if row["id"] == OWN => 0,
                    Some("old") => 1,
                    Some("unread") => 3,
                    _ => 2,
                };
                let left = row["percent_left"]
                    .as_f64()
                    .map(|left| (left * 100.0) as u64);
                (
                    row["only_for"].is_array(),
                    rank,
                    left.unwrap_or(u64::MAX),
                    Reverse(row["resets_at"].as_u64()),
                )
            });
        if let Some(n) = tightest {
            limits[n]["tightest"] = json!(true);
        }
        let mut using = if on.is_empty() { &members } else { &on }.iter();
        let provider = using.find_map(|(_, r)| integrations::adapter(r, "").1);
        let by_name = agent.filter(|_| mate.is_some()).map(|(n, _)| (n, ""));
        let by_name = by_name
            .or_else(|| groups.iter().find_map(|id| plan(pool, id)))
            .or_else(|| plan(pool, id));
        let what = by_name.or_else(|| {
            let by_window = || windows.iter().find_map(|window| known(parts(window).0));
            Some((provider.and_then(known).or_else(by_window)?.0, ""))
        });
        let what = what.filter(|_| !local);
        let row = what.map(|(n, _)| &KNOWN[n]);
        let mark = row.map(|k| k.mark);
        // Somebody told of this credit, so it is there to be used.
        let entered = windows
            .iter()
            .any(|id| self.usage["windows"][*id]["credit"].is_object());
        let needs = |key: &str| {
            let mut all = members.iter();
            (!nobody || entered) && all.all(|(_, r)| r.env.iter().any(|name| name == key))
        };
        let now = tightest.and_then(|n| limits[n]["state"].as_str());
        // A key helps nothing while there is nothing to spend.
        let empty = entered && matches!(now, Some("used_up" | "blocked" | "ended"));
        let key = row
            .and_then(|k| k.key)
            .filter(|key| !empty && needs(key) && !(self.has)(key));
        let paused = groups
            .iter()
            .filter_map(|id| self.ledger.paused_until(id, self.at))
            .max();
        let state = match now {
            _ if key.is_some() => "needs_key",
            _ if never && on.is_empty() && !nobody => "off",
            Some("used_up") => "used_up",
            _ if paused.is_some() => "paused",
            Some("current") => "ready",
            Some(state) => state,
            None if local => "unchecked",
            None if dot => "no_limit",
            None => "no_reading",
        };

        let given = groups.iter().find_map(|id| pool.groups[*id].name.clone());
        let named = given.is_some() || what.is_some() && by_name.is_some() && !id.starts_with('@');
        let given = given.or_else(|| Some(mate?["name"].as_str()?.to_owned()));
        let mut place = members.iter().filter_map(|(_, r)| r.computer());
        let place = place
            .next()
            .filter(|first| local && place.all(|other| other == *first));
        let name = given.unwrap_or_else(|| match (what, place) {
            (Some((n, "")), _) => KNOWN[n].name.into(),
            (Some((n, rest)), _) => format!("{} ({})", KNOWN[n].name, pretty(rest)),
            (None, Some(LOCAL)) => "This computer".into(),
            (None, Some(host)) => host.into(),
            _ => pretty(id),
        });
        let model = |r: &Resource| r.argument(|a| a == "--model").is_some();
        let kind = match billing {
            _ if mate.is_some() || agent.is_some() => "Persistent agent",
            _ if row.is_some_and(|k| k.name.ends_with(" organization")) => "Organization",
            Some("credit") => "API credit",
            Some("api") => "API key",
            Some("local") if members.iter().any(|(_, r)| model(r)) => "Local model",
            Some("local") => "Computer",
            None if windows.iter().any(|id| is_credit(pool, id)) => "API credit",
            _ => "Subscription",
        };
        // With nothing to read either.
        let unseen = windows.is_empty() && !members.is_empty();
        let unseen = unseen && members.iter().all(|(_, r)| r.own_settings());
        let about = match (kind, mark) {
            ("Subscription" | "API key", _) if unseen => UNSEEN,
            (_, Some("chatgpt-dot")) => {
                "Talking to it takes nothing from the limits of ChatGPT. Tasks it starts in Codex or ChatGPT Work do. OpenAI also limits how much it can do in a day, and Spool has no number for that. It works on a computer of its own in the cloud, and OpenAI chooses its models."
            }
            (_, Some("claude-duet")) if self.at < DUET_OFFER => {
                "Its promotional credit is spent before the plan. When it or its 24-hour part is used up, Duet draws from the same Claude plan as chat and Claude Code. What is left at the weekly reset is lost. The offer ends on January 8, 2027."
            }
            (_, Some("claude-duet")) => {
                "When its credit is used up, Duet draws from the same Claude plan as chat and Claude Code. The offer was to end on January 8, 2027."
            }
            ("Organization", _) if billing == Some("api") => PAID,
            ("API key", _) => PAID,
            ("Organization" | "API credit", _) => {
                "It pays for calls with an API key and is not part of a subscription."
            }
            ("Subscription", Some("claude-code")) => {
                "Chat and Claude Code share this plan. Claude Duet draws from it too, once its own credit is used up."
            }
            ("Subscription", Some("codex")) => {
                "It is part of the ChatGPT plan. Tasks that a dot starts in Codex or ChatGPT Work draw from it too."
            }
            ("Subscription", Some("grok")) => {
                "Grok, Grok Build and Grok Bot share one week in the X subscription."
            }
            ("Subscription", Some("zai")) => {
                "It runs inside Claude Code, pointed at Z.ai. Its terms allow only supported tools such as that."
            }
            _ => "",
        };
        // Only something it left itself says that an agent is there.
        let away = match mate {
            Some(mate) => mate["state"] == "unseen" && mate["checked_at"].is_u64(),
            None => dot,
        };
        let needs = agent.and_then(|(_, agent)| agent.needs.as_deref());
        let note = match state {
            _ if mate.is_some() || state == "no_limit" => needs
                .filter(|_| away)
                .map_or(String::new(), |needs| format!("{needs}.")),
            "needs_key" => "It is not connected yet.".into(),
            "off" => "It is turned off in the pool file.".into(),
            _ if entered && nobody => "No agent of this pool uses it.".into(),
            "no_reading" => "Nothing in this pool reads what is left. When a call is refused for that, Spool pauses the account.".into(),
            _ => String::new(),
        };
        let fix = match state {
            // How it is stands in its row. What reads a limit of it stands with that.
            _ if mate.is_some() => mate
                .filter(|mate| mate["checked_at"].is_null())
                .map(|_| "refresh"),
            "needs_key" => Some("key"),
            "off" => Some("turn_on"),
            "no_limit" => away.then_some("agent"),
            "ended" | "used_up" if entered => Some("credit"),
            _ => windows.first().map(|id| self.source(id)).filter(|_| never),
        };
        let offer = self.ledger.claude_offer.as_ref().filter(|_| id == "claude");
        let sha = self.usage["pool_sha256"].as_str().unwrap_or_default();
        let first = groups.first().map(|id| id.as_str());
        Some(Account {
            id,
            name,
            named,
            order: (
                KINDS.iter().position(|k| *k == kind).unwrap_or(KINDS.len()),
                what.map_or(KNOWN.len(), |(n, _)| n),
                place != Some(LOCAL),
            ),
            row: json!({
                "id":id,"kind":kind,"maker":row.map(|k| k.maker),"mark":mate.and_then(|mate| mate["mark"].as_str()).or(mark).or(provider),
                "tool":row.and_then(|k| k.tool).filter(|_| kind == "Subscription"),
                "about":(!about.is_empty()).then_some(about),"state":state,
                "note":(!note.is_empty()).then_some(note),
                "may_use":first.map(|id| &self.usage["groups"][id]["may_use"]),
                "needs_key":key,"fix":fix,
                "teammate":mate,"uses":agent.and_then(|(_, agent)| agent.uses.as_ref()),
                "paused_until":paused.filter(|_| state == "paused"),
                "free_reset":offer.and_then(|offer| offer.free_reset(sha, self.at)),
                "groups":groups,"workers":on.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                "limits":limits,
            }),
        })
    }

    fn limit(&self, groups: &[&String], id: &str) -> Value {
        let (window, row) = (self.pool.windows[id], &self.usage["windows"][id]);
        let counted = !matches!(window, Window::Observed { .. });
        let error = row["error"].as_str().map(plain);
        let read = row["observed_at"].as_u64();
        let end = row["reset_at"].as_u64().or(row["expires_at"].as_u64());
        let credit = is_credit(self.pool, id);
        let units = row["remaining"]
            .as_u64()
            .filter(|_| counted && error.is_none());
        let bps = row["observed_remaining_bps"].as_f64();
        let left = units.map(|units| units as f64 * 100.0 / window.limit().max(1) as f64);
        let left = left.or(bps.map(|bps| bps / 100.0));
        let waits = waits(id, row);
        let over = !waits && end.is_some_and(|end| end <= self.at);
        // What a person read on the page, less what calls cost since.
        let said = &row["credit"];
        let blocked = said["blocked_until"].as_u64();
        let dollars = |key: &str| said[key].as_u64().map(|micro| micro as f64 / 1e6);
        let state = match left {
            _ if over && credit => "ended",
            _ if blocked.is_some() => "blocked",
            None => "unread",
            // What an old reading said ended with its period.
            Some(_) if over => "started_over",
            // It stays so until then, also when nothing could read it since.
            Some(0.0) => "used_up",
            Some(_) if error.is_none() => "current",
            Some(_) => "old",
        };
        let left = left.filter(|_| matches!(state, "used_up" | "current" | "old" | "blocked"));
        let dollars_left = dollars("left_micro_usd").map(|left| match state {
            // What was left is lost. `spool credit --ended` says how much that was.
            "ended" => 0.0,
            _ => left,
        });
        let why = said["blocked_by"].as_str().filter(|why| !why.is_empty());
        let why = why.map(|why| format!("What blocks it: {}.", plain(why)));
        let note = match error.as_deref().unwrap_or_default() {
            _ if state == "blocked" => why.as_deref().unwrap_or("Its provider refuses every call."),
            _ if state == "ended" && said["monthly"] == true => {
                "The next one has come. Look on its page and enter it."
            }
            _ if state == "used_up" && said["monthly"] == false => {
                "When the next credit comes, look on its page and enter it."
            }
            _ if said["counted"] == true => {
                "Spool took off what its own calls cost. It cannot see what else used it."
            }
            _ if waits => "It has not started. Its time begins with the first request.",
            _ if matches!(window, Window::Rolling { .. }) => "What is used comes back bit by bit.",
            "collector unavailable" => "The last try to read it failed.",
            "disabled by provider" => "It waits for another limit of this account.",
            "no eligible grant" => "There is no credit to use now.",
            // An operator has to act on this. The rest only says that a reading is old.
            error if error.contains("schedule changed") => error,
            _ if state == "unread" => "It was never read.",
            _ => "",
        };
        let forecast = Some(&row["forecast"]).filter(|f| state == "current" && f.is_object());
        let gone = forecast.map(|f| f["used_up_at"].as_u64());
        let end = end.filter(|_| !waits && !matches!(window, Window::Rolling { .. }));
        json!({
            "id":id,"name":title(groups, id, length(self.pool, id)),"state":state,"percent_left":left,
            "units_left":units,"units":counted.then(|| window.limit()),
            "resets_at":blocked.or(end.filter(|_| !credit)),"ends_at":end.filter(|_| credit && state != "used_up"),
            "dollars_left":dollars_left,"dollars":dollars("of_micro_usd"),
            "estimated":(said["counted"] == true).then_some(true),
            "monthly":(said["monthly"] == true).then_some(true),
            "next_dollars":dollars("next_micro_usd"),
            "next_at":end.filter(|_| said["monthly"] == true),
            "read_at":said["said_at"].as_u64().or(read),"tried_at":row["unavailable_at"],
            "lasts_until_reset":gone.map(|gone| gone.is_none()),"runs_out_at":gone.flatten(),
            "counted_by_spool":counted.then_some(true),"note":(!note.is_empty()).then_some(note),
            "help":matches!(state, "old" | "started_over" | "unread").then(|| plain(self.help(id))),
        })
    }

    /// Where the next number for a limit comes from.
    fn source(&self, id: &str) -> &'static str {
        match known(parts(id).0).map(|(n, _)| KNOWN[n].mark) {
            _ if meter::collected(self.pool, id) => "refresh",
            Some("claude-duet") => "offers",
            Some("grok") => "page",
            Some("openai" | "anthropic") => "credit",
            _ => "program",
        }
    }

    /// The same in a sentence, or what is in its way.
    fn help(&self, id: &str) -> &str {
        match self.source(id) {
            "refresh" => "Spool reads it again with the next refresh.",
            "offers" => self.ledger.claude_page.as_ref().map_or(
                "Spool reads it on Claude's usage page in Google Chrome when it checks for offers.",
                |missed| &missed.why,
            ),
            "credit" => "Its billing page shows it. Enter it once, and Spool counts on from there.",
            "page" => {
                "Spool reads it on its usage page in Google Chrome, once you connect that page in Usage."
            }
            _ => "Nothing in this pool reads it. Another program has to send the number.",
        }
    }
}

pub(crate) const OWN: &str = "own";
/// What an account is that only the settings of its agent know.
pub(crate) const UNSEEN: &str = "The settings of its agent decide who pays: a plan that stops by itself, a plan that goes on for money when it is used up, or a key that is paid by use. Spool cannot see which.";

const PAID: &str = "Each call costs money. It is not part of a subscription.";

/// The limit that a person set for a group.
fn own(group: &Value) -> Value {
    let left = group["remaining"].as_u64().unwrap_or(0);
    let limit = group["limit"].as_u64().filter(|n| *n < u32::MAX.into());
    let ended = group["expired"] == true;
    let state = match left {
        _ if ended => "ended",
        0 => "used_up",
        _ => "current",
    };
    let percent = limit.map(|n| left as f64 * 100.0 / n.max(1) as f64);
    json!({
        "id":OWN,"name":"Your limit for Spool","state":state,"counted_by_spool":true,
        "percent_left":percent.or(ended.then_some(0.0)),
        "units_left":limit.map(|_| left),"units":limit,"ends_at":group["expires_at"],
        "note":match state {
            "used_up" => Some("It does not start over. The pool file sets it."),
            "current" => Some("Spool stops there, since it cannot see what the account itself has left. The pool file sets it."),
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests;

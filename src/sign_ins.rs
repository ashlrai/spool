//! Which sign-ins and keys work no longer. Calls tell it first, and tools say it
//! for free. It is kept with the ledger, so that no more work goes where nobody
//! would answer, and goes on when somebody has signed in again.
use crate::{
    Permissions, access,
    fleet::LOCAL,
    health, hosted, inbox, integrations,
    queue::Queue,
    rehearsal,
    report::countdown,
    show,
    spec::{Map, Pool, Resource, unlimited},
    storage::trial,
    store::{Ledger, change, lock_file, now, went_by},
    topology, trace, transport,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::fd::OwnedFd as Owned;
#[cfg(windows)]
use std::os::windows::io::OwnedHandle as Owned;
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::Path,
    process::Command,
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant},
};

/// Those with a command that says whether somebody is signed in.
const TELL: [&str; 5] = ["codex", "claude", "devin", "grok", "agy"];
const CODE: &str = " --device-auth";
/// How a person signs in, and what that needs where no browser can open.
const HOW: [(&str, &str, &str); 6] = [
    ("codex", "codex login", CODE),
    ("claude", "claude auth login", ""),
    // It can end well without a sign-in, so the status has the last word.
    (
        "claude-console",
        "claude auth login --console && claude auth status",
        "",
    ),
    ("devin", "devin auth login", " --force-manual-token-flow"),
    ("grok", "grok login", CODE),
    ("agy", "agy login", " --no-browser"),
];
/// So begins the name under which the sign-in of a program is kept that Spool does not know.
pub(crate) const WORKER: &str = "worker:";
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
/// So long a person may take to sign in.
const PATIENCE: Duration = Duration::from_secs(10 * MINUTE);
/// So long the tools of one computer may take to answer, and a bit.
const ANSWER: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    pub since: u64,
    /// No call goes there before this. The next one then finds out by itself.
    pub again: u64,
    /// Its tool says so. Otherwise its provider refused a call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

/// By computer, then by tool or by the provider of a key. See `kept`.
pub type AllEnded = Map<Map<Ended>>;

/// Where a worker signs in.
pub(crate) fn place<'a>(pool: &'a Pool, id: &str) -> Option<(&'a str, &'a str)> {
    let worker = pool.resources.get(id)?;
    let (kind, name) = integrations::adapter(worker, &pool.groups[&worker.group].billing);
    let own = worker.target.is_none() && matches!(kind, "cli" | "api");
    let host = worker.host.as_deref().unwrap_or(LOCAL);
    Some((host, name.filter(|_| own)?))
}

/// The key that a worker of the OpenAI API names itself, as for a second project.
fn own_key<'a>(worker: &'a Resource, tool: &str) -> Option<&'a str> {
    let args = worker.own().iter();
    let joined = || args.clone().rev().find_map(|a| a.strip_prefix("--key="));
    (tool == "openai")
        .then(|| worker.argument(|a| a == "--key").or_else(joined))
        .flatten()
}

/// An organization, for which the program of a plan works as well.
const CONSOLE: &str = "claude-console";

type Settings = Vec<(&'static str, Option<String>)>;

/// What sets this worker's account apart from the first one of its tool. An organization
/// always has a folder of its own.
fn settings(worker: &Resource, tool: &str) -> Settings {
    if tool == CONSOLE {
        let folder = worker.argument(|a| a == "--console").map(str::to_owned);
        let names = ["CLAUDE_CONFIG_DIR", "ANTHROPIC_CONFIG_DIR"];
        return names.map(|name| (name, folder.clone())).into();
    }
    apart(&worker.command, &worker.env, tool)
}

/// The variables of the settings folder that this command gives its tool, each with the
/// folder, or without one where the pool only names it.
fn apart(command: &[String], env: &[String], tool: &str) -> Settings {
    let folder = match tool {
        "claude" => "CLAUDE_CONFIG_DIR",
        "codex" => "CODEX_HOME",
        "grok" => "GROK_HOME",
        "claude-console" => "CLAUDE_CONFIG_DIR",
        _ => "HOME",
    };
    let given = command.first().is_some_and(|program| {
        Path::new(program)
            .file_name()
            .is_some_and(|name| name == "env")
    });
    let words = command.iter().skip(1).take_while(|_| given);
    let mut own: Settings = Vec::new();
    for (name, value) in words.map_while(|word| word.split_once('=')) {
        let Some(known) = ["HOME", folder].into_iter().find(|known| *known == name) else {
            continue;
        };
        // The last assignment is the one the tool sees.
        match own.iter_mut().find(|(name, _)| *name == known) {
            Some(slot) => *slot = (known, Some(value.to_owned())),
            None => own.push((known, Some(value.to_owned()))),
        }
    }
    if folder != "HOME"
        && env.iter().any(|name| name == folder)
        && !own
            .iter()
            .any(|(name, given)| *name == folder && given.is_some())
    {
        own.push((folder, None));
    }
    // The same folder is the same account, whatever order the command names it in.
    own.sort_by_key(|(name, _)| *name);
    own
}

/// The name under which the ledger keeps what the tool of an account said of its models. A
/// worker and the source of its limits come to the same one.
pub(crate) fn list(command: &[String], env: &[String], tool: &str) -> String {
    let own = apart(command, env, tool);
    match own.is_empty() {
        true => tool.into(),
        false => format!(
            "{tool}:{}",
            &crate::spec::digest(json!(own).to_string().as_bytes())[..12]
        ),
    }
}

/// The worker that stands for a further account of its tool. The first account needs none.
fn further(pool: &Pool, id: &str, (host, tool): (&str, &str)) -> Option<String> {
    let own = settings(&pool.resources[id], tool);
    if own.is_empty() || !signs_in(tool) {
        return None;
    }
    let all = pool.resources.iter();
    let mut all = all.filter(|(id, _)| place(pool, id) == Some((host, tool)));
    let same = |(_, worker): &(&String, &Resource)| settings(worker, tool) == own;
    // An organization always has a folder of its own, and most people have one.
    if tool == CONSOLE && all.clone().all(|row| same(&row)) {
        return None;
    }
    all.find(same).map(|(id, _)| id.clone())
}

/// What `spool access --sign-in` calls it: the tool, or the worker of a further account. The
/// whole name if that worker is called like a tool, because a tool means its first account.
fn word(kept: &str) -> &str {
    let own = kept.split_once(':').map(|(_, own)| own);
    own.filter(|own| !signs_in(own)).unwrap_or(kept)
}

/// Whether a command says how this sign-in is.
fn tells(kept: &str) -> bool {
    let tool = tool_of(kept);
    TELL.contains(&tool) || tool == CONSOLE
}

/// A sign-in that is not the one of the first account of its tool.
pub(crate) struct Account {
    pub(crate) tool: String,
    /// The variables of its settings folder. None if nobody named that folder here, so that
    /// nobody can ask.
    pub(crate) env: Option<Map<String>>,
    pub(crate) workers: Vec<String>,
}

/// All of those on a computer, by the name of `kept`.
pub(crate) fn accounts(pool: &Pool, host: &str) -> Map<Account> {
    let mut all = Map::<Account>::new();
    for (id, worker) in pool.resources.iter().filter(|(_, worker)| !worker.disabled) {
        let Some((at, tool)) = place(pool, id).filter(|(at, _)| *at == host) else {
            continue;
        };
        let own = settings(worker, tool);
        let name = kept(pool, id).map(|(_, name)| name);
        let Some(name) = name.filter(|name| signs_in(tool) && (name != tool || tool == CONSOLE))
        else {
            continue;
        };
        let account = all.entry(name).or_insert_with(|| Account {
            tool: tool.to_owned(),
            env: values(own, at).ok(),
            workers: vec![],
        });
        account.workers.push(id.clone());
    }
    all
}

/// The folders behind these variables.
fn values(own: Vec<(&'static str, Option<String>)>, host: &str) -> Result<Map<String>> {
    let value = |(name, given): (&str, Option<String>)| {
        let here = || std::env::var(name).ok().filter(|_| host == LOCAL);
        let value = given.or_else(here).filter(|value| !value.is_empty());
        let value = value.with_context(|| transport::name_account(name))?;
        Ok((name.to_owned(), value))
    };
    own.into_iter().map(value).collect()
}

/// Under which name the ledger keeps how the sign-in of this worker is. One refused key says
/// nothing about another one of the same provider, and one account nothing about a second.
pub(crate) fn named(worker: &Resource, tool: &str) -> String {
    let usual = crate::holdings::key_from(tool).map(|(key, _)| key);
    let own = own_key(worker, tool).filter(|key| Some(*key) != usual);
    own.map_or_else(|| tool.into(), |own| format!("{tool}:{own}"))
}

/// The computer of a worker, and that name.
pub(crate) fn kept<'a>(pool: &'a Pool, id: &str) -> Option<(&'a str, String)> {
    let Some((host, tool)) = place(pool, id) else {
        // A program that Spool does not know. Its worker stands for it.
        let host = pool.resources.get(id)?.host.as_deref().unwrap_or(LOCAL);
        return Some((host, format!("{WORKER}{id}")));
    };
    let usual = crate::holdings::key_from(tool).map(|(key, _)| key);
    let own = own_key(&pool.resources[id], tool).filter(|key| Some(*key) != usual);
    let own = own.map(str::to_owned);
    let own = own.or_else(|| further(pool, id, (host, tool)));
    Some((
        host,
        own.map_or_else(
            || named(&pool.resources[id], tool),
            |own| format!("{tool}:{own}"),
        ),
    ))
}

/// What `spool access --sign-in` calls the further account of this worker. The command of the
/// tool alone would sign in the first one again.
pub(crate) fn own(pool: &Pool, id: &str) -> Option<String> {
    let (_, name) = kept(pool, id)?;
    let further = name.contains(':') && signs_in(&name);
    further.then(|| word(&name).to_owned())
}

/// Whether this call ended because nobody was signed in. Then nobody worked on it, just as
/// when a limit was used up.
pub(crate) fn refused(event: &Value) -> bool {
    event["event"] == "worker_stopped" && event["detail"]["stage"] == "signed_out"
}

pub(crate) fn ended<'a>(ledger: &'a Ledger, pool: &Pool, id: &str) -> Option<&'a Ended> {
    let (host, tool) = kept(pool, id)?;
    ledger.signed_out.get(host)?.get(&tool)
}

/// Whether a call of this worker may find out how it is.
pub(crate) fn may(ledger: &Ledger, pool: &Pool, id: &str, at: u64) -> bool {
    ended(ledger, pool, id).is_none_or(|ended| ended.again <= at)
}

/// The tool of a name of `kept`.
fn tool_of(name: &str) -> &str {
    name.split(':').next().unwrap_or(name)
}

/// What people call it, with what sets a second account apart.
pub(crate) fn title(name: &str) -> String {
    match name.split_once(':') {
        Some((tool, own)) => format!("{} ({own})", topology::title(tool)),
        None => topology::title(name).into(),
    }
}

/// This name in a report of `access.py`.
pub(crate) fn in_report(name: &str) -> String {
    name.replace(':', "+")
}

/// Whether a person signs in to this tool. Others need a key.
pub(crate) fn signs_in(name: &str) -> bool {
    HOW.iter().any(|(id, ..)| *id == tool_of(name))
}

/// The key of the vault behind this name of `kept`, unless the environment has one.
pub(crate) fn vault_key<'a>(pool: &'a Pool, host: &str, name: &str) -> Option<&'a str> {
    let tool = tool_of(name);
    let (key, _) = crate::holdings::key_from(tool)?;
    if host != LOCAL || signs_in(tool) {
        return None;
    }
    let mut workers = pool
        .resources
        .iter()
        .filter(|(id, worker)| {
            let here = kept(pool, id);
            !worker.disabled && here.is_some_and(|(at, tool)| at == host && tool == name)
        })
        .map(|(_, worker)| {
            let key = own_key(worker, tool).unwrap_or(key);
            worker.env.iter().any(|name| name == key).then_some(key)
        });
    let key = workers.next()??;
    (!crate::providers::present(key) && workers.all(|name| name == Some(key))).then_some(key)
}

pub(crate) fn key_replaced(pool: &Pool, state: &Path, key: &str) {
    edit(state, |all| {
        if let Some(tools) = all.get_mut(LOCAL) {
            tools.retain(|tool, _| vault_key(pool, LOCAL, tool) != Some(key));
        }
    });
}

/// Whether Spool can open the sign-in of this tool.
pub(crate) fn opens(tool: &str) -> bool {
    cfg!(unix) && signs_in(tool)
}

/// Whether a person can finish this sign-in on a phone, with a code that the tool shows.
pub(crate) fn by_code(name: &str) -> bool {
    let has = |(id, _, elsewhere): &(&str, &str, &str)| *id == tool_of(name) && *elsewhere == CODE;
    cfg!(unix) && HOW.iter().any(has)
}

/// Workers that need somebody to sign in.
pub(crate) fn needed(pool: &Pool, ledger: &Ledger) -> BTreeSet<String> {
    let sure = |ended: &Ended| ended.told || ended.again > ended.since + MINUTE;
    let out = |id: &&String| ended(ledger, pool, id).is_some_and(sure);
    pool.resources.keys().filter(out).cloned().collect()
}

/// What to do about it, for a person.
pub(crate) fn missing(pool: &Pool, id: &str) -> String {
    let how = match kept(pool, id) {
        Some((LOCAL, name)) if signs_in(&name) => {
            format!("`spool access --sign-in {}` opens the sign-in", word(&name))
        }
        _ => "Sign in to its program there, or renew its key".into(),
    };
    format!("nobody is signed in for {id}. {how}, and `spool access --refresh` tells Spool")
}

/// Keep what a call told about the sign-in of its worker. One refusal can pass,
/// because a tool renews what has run out when it starts the next time.
pub(crate) fn heard(ledger: &mut Ledger, pool: &Pool, id: &str, works: bool) {
    let Some((host, tool)) = kept(pool, id) else {
        return;
    };
    let at = now();
    let first = Ended {
        since: at,
        again: at,
        told: false,
    };
    let tools = ledger.signed_out.entry(host.into()).or_default();
    if works {
        tools.remove(&tool);
    } else {
        let new = !tools.contains_key(&tool);
        let ended = tools.entry(tool).or_insert(first);
        // A call that began before the first refusal is no new try.
        if ended.again <= at {
            ended.again = at + if new { MINUTE } else { HOUR };
        }
    }
    ledger.signed_out.retain(|_, tools| !tools.is_empty());
}

/// Why a worker in the cloud cannot start a session now, or nothing if it can as far as
/// Spool knows. It says variables by their names only, and asks nobody.
pub(crate) fn sessions(pool: &Pool, ledger: &Ledger, at: u64) -> Map<Option<String>> {
    let on = |worker: &Resource| !worker.disabled && hosted::is(worker);
    let all = pool.resources.iter().filter(|(_, worker)| on(worker));
    all.map(|(id, _)| (id.clone(), held_back(pool, ledger, at, id)))
        .collect()
}

/// The same for one of them.
pub(crate) fn held_back(pool: &Pool, ledger: &Ledger, at: u64, id: &String) -> Option<String> {
    let worker = &pool.resources[id];
    let missing = worker.env.iter().filter(|name| !crate::vault::has(name));
    let missing: Vec<_> = missing.collect();
    if !missing.is_empty() {
        let is = if missing.len() == 1 { "is" } else { "are" };
        let names: Vec<_> = missing.iter().map(|name| format!("`{name}`")).collect();
        let keep = missing.iter().filter_map(|name| hosted::keep(name));
        let keep: String = keep.map(|how| format!(" {how}")).collect();
        return Some(format!(
            "{} {is} not set here, and not in Spool's vault either.{keep}",
            names.join(" and ")
        ));
    }
    let group = &pool.groups[&worker.group];
    // The loop starts none then, because nobody said how much that may cost.
    if matches!(&*group.billing, "api" | "credit") && group.limit >= unlimited() {
        return Some(hosted::PAID.into());
    }
    // Nobody reads the plan of one that gets no work.
    if ledger.off.contains(id) {
        return Some(format!("It has to wait: {id} is turned off."));
    }
    let units = u64::from(worker.units);
    let spent = ledger.spent.get(&worker.group).copied().unwrap_or(0);
    if group.limit.saturating_sub(spent) < units {
        return Some(format!(
            "The `limit` of its group `{}` is used up.",
            worker.group
        ));
    }
    let window = |id: &String| match ledger.usage.remaining(pool, id, at) {
        Ok(left) if left >= units => None,
        Ok(_) => Some(format!("Nothing is left of `{id}` before it starts over.")),
        // Its source said why, and that comes below.
        Err(_) if ledger.unavailable.contains(id) => None,
        Err(_) => Some(format!(
            "Nobody read lately what is left of `{id}`. `spool usage --refresh` does."
        )),
    };
    pool.limits(worker).find_map(window).or_else(|| {
        let why = ledger.clone().stage_at(pool, std::slice::from_ref(id), at);
        let plain = |why: anyhow::Error| crate::meter::plain(pool, ledger, &why.to_string());
        why.err().map(|why| match plain(why) {
            why if why.ends_with('.') => format!("It has to wait: {why}"),
            why => format!("It has to wait: {why}."),
        })
    })
}

/// Write to the ledger only what is new. Whoever asks next says it again.
fn edit(state: &Path, update: impl Fn(&mut AllEnded)) {
    let update = |all: &mut AllEnded| {
        update(all);
        all.retain(|_, tools| !tools.is_empty());
    };
    let Ok(ledger) = Ledger::load(state) else {
        return;
    };
    let mut new = ledger.signed_out.clone();
    update(&mut new);
    if new != ledger.signed_out {
        let _ = change(state, |ledger| {
            update(&mut ledger.signed_out);
            Ok(())
        });
    }
}

/// Keep what a tool says about itself. Where nobody is signed in it still gets the
/// next call, because a tool can be wrong about that. See `look`.
fn told(all: &mut AllEnded, host: &str, tool: &str, works: bool) {
    let tools = all.entry(host.into()).or_default();
    if works {
        tools.retain(|name, ended| name != tool || !ended.told);
    } else {
        let at = now();
        let new = Ended {
            since: at,
            again: at,
            told: true,
        };
        tools.entry(tool.into()).or_insert(new).told = true;
    }
}

/// Keep that the tools of these workers say nobody is signed in.
pub(crate) fn none_for<'a>(pool: &Pool, state: &Path, ids: impl Iterator<Item = &'a String>) {
    let places: Vec<_> = ids.filter_map(|id| kept(pool, id)).collect();
    if !places.is_empty() {
        edit(state, |all| {
            for (host, tool) in &places {
                told(all, host, tool, false);
            }
        });
    }
}

/// Keep what the tools of these computers said, and try those with a new version.
fn keep<'a>(
    pool: &Pool,
    state: &Path,
    machines: impl Iterator<Item = (&'a String, &'a Value)> + Clone,
) {
    let machines = machines.filter(|(_, row)| row["scan_failed"] == false);
    edit(state, |all| {
        for (host, row) in machines.clone() {
            for (name, said) in row["providers"].as_object().into_iter().flatten() {
                let used = said["workers"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty());
                if tells(name) && used && said["state"] != "unknown" {
                    told(all, host, name, said["state"] != "signed_out");
                }
            }
        }
    });
    for (host, row) in machines {
        // Whoever asks next tries it again.
        let _ = rehearsal::run(pool, state, host, row);
    }
}

/// Ask the tools of these computers, and keep what they say.
pub(crate) fn ask(pool: &Pool, state: &Path, hosts: &[String]) -> Map<Value> {
    let machines = access::scan(pool, state, hosts, true);
    keep(pool, state, machines.iter());
    machines
}

/// What `spool access` answers.
pub fn run(pool: &Pool, state: &Path, opts: access::Options) -> Result<Value> {
    if opts.if_idle {
        let mut hosts = opts.scope.select(pool)?;
        hosts.retain(|host| monitors(pool, host));
        let checked = poll(pool, state, &hosts, true)?;
        return Ok(json!({"checked":checked}));
    }
    let refresh = opts.refresh;
    if let Some(word) = &opts.sign_in {
        let hosts = opts.scope.select(pool)?;
        ensure!(hosts.len() == 1, "choose one computer with --host");
        let open = if opts.code { sign_in_by_code } else { sign_in };
        return open(pool, state, &Meant::new(pool, word, &hosts[0])?);
    }
    if refresh {
        // A person asks after signing in, so what a provider refused may work now.
        edit(state, |all| {
            for tools in all.values_mut() {
                tools.retain(|name, ended| ended.told && tells(name));
            }
        });
    }
    let report = access::run(pool, state, opts)?;
    if refresh && let Some(machines) = report["machines"].as_object() {
        keep(pool, state, machines.iter());
    }
    Ok(report)
}

/// The sign-in that somebody asked for.
struct Meant<'a> {
    host: &'a str,
    tool: &'a str,
    /// Its name in `kept`.
    name: String,
    /// The folders of a further account.
    env: Map<String>,
}

impl<'a> Meant<'a> {
    /// `word` is a tool, a worker of the account that is meant, or its name in `kept`.
    fn new(pool: &'a Pool, word: &'a str, host: &'a str) -> Result<Self> {
        let is = |id: &String| kept(pool, id).is_some_and(|(at, name)| at == host && name == word);
        // A tool means its first account there, also if a worker elsewhere or of another
        // account is called like it. That worker is meant where nobody uses the first one.
        let called = place(pool, word).is_some_and(|(_, tool)| tool == word);
        let tool = HOW.iter().any(|(id, ..)| *id == word) && word != CONSOLE;
        if tool && (!called || pool.resources.keys().any(is)) {
            return Ok(Self {
                host,
                tool: word,
                name: word.into(),
                env: Map::new(),
            });
        }
        let ids = pool.resources.keys();
        let of = |id: &&String| place(pool, id) == Some((host, CONSOLE));
        let mut ids: Vec<_> = match word {
            CONSOLE => ids.filter(of).collect(),
            _ => ids.filter(|id| *id == word || is(id)).collect(),
        };
        ids.sort_by_key(|id| *id != word);
        let id = ids.first().with_context(|| match word {
            CONSOLE => "no worker there has --console".to_owned(),
            _ => {
                let known = HOW.map(|(id, ..)| id).join(", ");
                format!("Spool can open the sign-in of {known}, or of a worker that has one")
            }
        })?;
        // The worker of that name is meant before any other one.
        let several = ids.iter().filter(|_| *id != word);
        let several: BTreeSet<_> = several.filter_map(|id| kept(pool, id)).collect();
        if several.len() > 1 {
            let each = several.iter().map(|(_, name)| self::word(name));
            let each: Vec<_> = each.map(|id| format!("--sign-in {id}")).collect();
            bail!(
                "several organizations have a sign-in there. Say which one: {}",
                each.join(" or ")
            );
        }
        let (at, tool) = place(pool, id)
            .filter(|(_, tool)| signs_in(tool))
            .with_context(|| format!("{word} has no sign-in that Spool can open"))?;
        ensure!(at == host, "{word} works on {at}. Add --host {at}");
        let (_, name) = kept(pool, id).context("no sign-in")?;
        let env = match name == tool && tool != CONSOLE {
            true => Map::new(),
            false => values(settings(&pool.resources[*id], tool), host)?,
        };
        Ok(Self {
            host,
            tool,
            name,
            env,
        })
    }
}

/// The command for a terminal on this computer.
fn command(meant: &Meant, code: bool) -> Result<String> {
    let host = meant.host;
    let how = HOW.iter().find(|(id, ..)| *id == meant.tool);
    let (_, here, elsewhere) = how.context("no sign-in")?;
    let mut command = here.to_string();
    let mut names = vec![];
    for (name, folder) in &meant.env {
        let plain = |c: char| c.is_ascii_alphanumeric() || "/~._-".contains(c);
        let folder = if folder.chars().all(plain) {
            folder.to_owned()
        } else {
            ensure!(
                host == LOCAL && Path::new(folder).is_absolute(),
                "sign in to {folder} yourself"
            );
            format!("'{}'", folder.replace('\'', "'\\''"))
        };
        names.push(format!("{name}={folder}"));
    }
    if !names.is_empty() {
        let given: String = names.iter().map(|name| format!("{name}; ")).collect();
        let names: Vec<_> = meant.env.keys().map(String::as_str).collect();
        command = format!("{given}export {}; {command}", names.join(" "));
    }
    if code || host != LOCAL {
        command += elsewhere;
    }
    if host != LOCAL {
        // The shell of its owner finds the tool.
        let there = format!("exec \"$SHELL\" -lic \"{command}\"");
        command = format!("ssh -t -oForwardAgent=no -- {host} '{there}'");
    }
    Ok(command)
}

/// Open a terminal in which a person signs in, and wait until that is over. Spool sees
/// only how the command ended. Whether it helped, the tool says afterwards.
fn sign_in(pool: &Pool, state: &Path, meant: &Meant) -> Result<Value> {
    let command = command(meant, false)?;
    let name = title(&meant.name);
    let on = if meant.host == LOCAL {
        "this computer"
    } else {
        meant.host
    };
    let room = tempfile::tempdir()?;
    // A terminal shows the name of the file.
    let (file, over) = (
        room.path().join("Sign in.command"),
        room.path().join("over"),
    );
    let script = format!(
        "#!/bin/sh\ncd \"$(dirname \"$0\")\"\ntrap 'echo $? > over' EXIT\ntrap 'exit 1' HUP INT TERM\nclear\n\
         echo 'Sign in to {name} on {on}. Spool goes on when this is done.'\n{command}\n"
    );
    save_program(&file, &script)?;
    let open = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-terminal-exec"
    };
    let opened = Command::new(open).arg(&file).output();
    ensure!(
        opened.is_ok_and(|done| done.status.success()),
        "no terminal opened. Run this in one: {command}"
    );
    let until = Instant::now() + PATIENCE;
    let code = loop {
        match fs::read_to_string(&over) {
            Ok(code) if code.ends_with('\n') => break code,
            _ => ensure!(
                Instant::now() < until,
                "nobody signed in within ten minutes"
            ),
        }
        thread::sleep(Duration::from_millis(200));
    };
    signed_in(pool, state, meant, code.trim() == "0")
}

/// The same for somebody at a phone. The tool names a page and a code, the inbox shows
/// both, and the person enters the code there.
fn sign_in_by_code(pool: &Pool, state: &Path, meant: &Meant) -> Result<Value> {
    ensure!(
        by_code(meant.tool),
        "sign in at your computer, this needs a window there"
    );
    let command = command(meant, true)?;
    let name = meant.name.replace(':', "-");
    let (state_too, id) = (state.to_owned(), format!("signin-{name}-{}", meant.host));
    let done = show_code(&command, PATIENCE, move |page, code| {
        let says = format!("Enter {code} on {page} and Spool goes on when you are done.");
        inbox::says(&state_too, &id, &says).is_ok()
    })?;
    signed_in(pool, state, meant, done)
}

/// Run this command, tell the page and the code that it names, and say whether it ended
/// well. When it takes too long, all that it started ends with it. Otherwise a program
/// behind it could still sign in somebody long after.
fn show_code(
    command: &str,
    patience: Duration,
    tell: impl Fn(&str, &str) -> bool + Send + 'static,
) -> Result<bool> {
    let (mut out, tells) = {
        let _turn = transport::turn();
        std::io::pipe()?
    };
    crate::transport::apart(move || {
        // Kept here only. What it says is for the person and for no file.
        let (mut said, mut part, mut told) = (vec![], [0; 1024], false);
        while let Ok(some @ 1..) = out.read(&mut part) {
            if told || said.len() > 64 * 1024 {
                continue;
            }
            said.extend(&part[..some]);
            if let Some((page, code)) = page_and_code(&String::from_utf8_lossy(&said)) {
                told = tell(&page, &code);
            }
        }
    });
    let _watch = transport::Watch::begin();
    let (mut shell, began) = (Command::new("sh"), Instant::now());
    // The last program takes the place of the shell. What stands before it only sets variables.
    let (before, last) = command.rsplit_once("; ").unwrap_or(("", command));
    shell.args(["-c", &format!("{before}\nexec {last}")]);
    let done = transport::run_logged(
        shell,
        patience.as_millis() as u64,
        Owned::from(tells).into(),
    );
    transport::leave_if_interrupted();
    ensure!(
        done.is_ok() || began.elapsed() < patience,
        "nobody signed in within ten minutes"
    );
    done
}

/// The page and the code in what a tool says, however it words that.
fn page_and_code(said: &str) -> Option<(String, String)> {
    // Without colors. The last line can still be on its way.
    let parts = said[..said.rfind('\n')?].split('\x1b').enumerate();
    let bare: String = parts
        .map(
            |(at, part)| match part.find(|c: char| c.is_ascii_alphabetic()) {
                Some(end) if at > 0 => &part[end + 1..],
                _ => part,
            },
        )
        .collect();
    let page = bare
        .split_whitespace()
        .find(|word| word.starts_with("https://"))?;
    let after = bare.to_ascii_lowercase().find("code")?;
    let code = bare[after..].split_whitespace().find(|word| {
        let sign = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-';
        (6..=12).contains(&word.len()) && word.chars().all(sign)
    })?;
    Some((page.into(), code.into()))
}

/// The command is over. Whether that helped, the tool says.
fn signed_in(pool: &Pool, state: &Path, meant: &Meant, done: bool) -> Result<Value> {
    ensure!(done, "the sign-in was not finished");
    let (tool, host) = (meant.name.as_str(), meant.host);
    let name = title(tool);
    edit(state, |all| {
        if let Some(tools) = all.get_mut(host) {
            tools.retain(|id, ended| id != tool || ended.told && tells(tool));
        }
    });
    // A shift asks as well, now and then. What it heard is from before, and two cannot
    // ask at once.
    let until = Instant::now() + ANSWER;
    let _turn = loop {
        let turn = try_poll(state)?;
        let free = turn.is_some() && !access::asking(pool, state, host);
        if free || Instant::now() >= until {
            break turn;
        }
        drop(turn);
        thread::sleep(Duration::from_millis(100));
    };
    let machines = ask(pool, state, &[host.to_owned()]);
    let said = match machines[host]["scan_failed"] == true {
        // The report is then an old one, from before somebody signed in.
        true => json!("unknown"),
        false => machines[host]["providers"][tool]["state"].clone(),
    };
    ensure!(said != "signed_out", "{name} says that nobody is signed in");
    let tool = tool.split_once(':').map_or(tool, |(_, own)| own);
    Ok(json!({"version":1,"tool":tool,"host":host,"state":said}))
}

#[cfg(unix)]
fn save_program(file: &Path, script: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::write(file, script)?;
    Ok(fs::set_permissions(
        file,
        fs::Permissions::from_mode(0o700),
    )?)
}
#[cfg(not(unix))]
fn save_program(_: &Path, _: &str) -> Result<()> {
    anyhow::bail!("sign in in a terminal of your own")
}

/// Calls of these workers ended without a cause. Their tools say for free whether
/// somebody is signed in. If nobody is, the next call has to wait.
pub(crate) fn look<'a>(pool: &Pool, state: &Path, ids: impl Iterator<Item = &'a String>) {
    let places = ids.filter_map(|id| kept(pool, id));
    for (host, name) in places.filter(|(_, name)| tells(name)) {
        let due = || access::asked(pool, state, host).is_none_or(|at| went_by(at, MINUTE, now()));
        if due()
            && let Ok(Some(_guard)) = try_poll(state)
            && due()
        {
            ask(pool, state, &[host.to_owned()]);
        }
        edit(state, |all| {
            let ended = all.get_mut(host).and_then(|tools| tools.get_mut(&name));
            if let Some(ended) = ended.filter(|ended| ended.told) {
                ended.again = now() + HOUR;
            }
        });
    }
}

fn monitors(pool: &Pool, host: &str) -> bool {
    let on = pool.resources.iter().filter(|(_, worker)| !worker.disabled);
    let mut places = on.filter_map(|(id, _)| place(pool, id));
    places.any(|(at, tool)| at == host && tells(tool))
}

fn try_poll(state: &Path) -> Result<Option<fs::File>> {
    fs::create_dir_all(state)?;
    let file = lock_file(&state.join("sign-ins.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn poll(pool: &Pool, state: &Path, hosts: &[String], idle: bool) -> Result<Vec<String>> {
    if hosts.is_empty() {
        return Ok(vec![]);
    }
    let Some(_guard) = try_poll(state)? else {
        return Ok(vec![]);
    };
    // The shift can start without waiting for a scan already in flight.
    // Its own automatic checks use the same lock and skip that turn.
    if idle && Queue::new(state).consumer_active()? {
        return Ok(vec![]);
    }
    let ledger = Ledger::load(state).unwrap_or_default();
    let due: Vec<_> = hosts
        .iter()
        .filter(|host| {
            if idle {
                access::asked(pool, state, host).is_none_or(|at| went_by(at, HOUR, now()))
            } else {
                due(pool, state, &ledger, host)
            }
        })
        .cloned()
        .collect();
    if !due.is_empty() {
        ask(pool, state, &due);
    }
    Ok(due)
}

/// Whether to ask again. One that is signed out or not understood is asked often, so
/// that its work goes on soon after somebody signed in or updated it.
fn due(pool: &Pool, state: &Path, ledger: &Ledger, host: &str) -> bool {
    let tools = ledger.signed_out.get(host);
    let known = |tool: &String| tells(tool);
    let out = |(tool, ended): (&String, &Ended)| ended.told || known(tool);
    let out = tools.is_some_and(|tools| tools.iter().any(out));
    let out = out || rehearsal::waits(ledger, host);
    let pause = if out { 10 * MINUTE } else { HOUR };
    access::asked(pool, state, host).is_none_or(|at| went_by(at, pause, now()))
}

/// Ask the tools of every computer in use now and then, until the answer of this
/// is dropped. Work that runs tells more, so nothing waits for it.
pub(crate) fn follow(pool: &Pool, permissions: &Permissions, state: &Path) -> Sender<()> {
    let (stop, stopped) = channel();
    let mut hosts = health::peers(pool, permissions);
    hosts.insert(LOCAL.into());
    hosts.retain(|host| monitors(pool, host));
    if hosts.is_empty() || trial(state) {
        return stop;
    }
    let (pool, state) = (pool.clone(), state.to_owned());
    let hosts: Vec<_> = hosts.into_iter().collect();
    crate::transport::apart(move || {
        while stopped.recv_timeout(Duration::from_secs(MINUTE)) == Err(RecvTimeoutError::Timeout) {
            let _ = poll(&pool, &state, &hosts, false);
        }
    });
    stop
}

/// Who is signed in where, for a person. A tool that is not there and that nobody needs
/// is only counted.
pub(crate) fn text(out: &Value) -> String {
    let mut text = String::new();
    let mut steps = vec![];
    for (host, row) in out["machines"].as_object().into_iter().flatten() {
        let here = host == LOCAL;
        let place = if here { "This computer" } else { host };
        let to = match here {
            true => String::new(),
            false => format!(" --host {host}"),
        };
        let seen = row["observed_at"].as_u64();
        let ago = out["as_of"].as_u64().zip(seen);
        let ago = ago.map(|(at, seen)| match at.saturating_sub(seen) {
            0..5 => ", just now".into(),
            age => format!(", {} ago", countdown(age)),
        });
        text += &format!("{place}{}\n", ago.unwrap_or_default());
        if let Some(why) = row["scan_error"].as_str().or(row["cache_error"].as_str()) {
            text += &format!("  {why}\n");
        }
        if seen.is_none() {
            if row["scan_error"].is_null() {
                text += &format!("  Nobody asked yet. spool access --refresh{to} does.\n");
            }
            text.push('\n');
            continue;
        }
        let (mut rows, mut absent) = (vec![], 0);
        for (id, tool) in row["providers"].as_object().into_iter().flatten() {
            let workers = tool["workers"].as_array().into_iter().flatten();
            let workers: Vec<_> = workers.filter_map(Value::as_str).collect();
            let state = match (tool["state"].as_str(), tool["evidence"].as_str()) {
                (Some("signed_in"), _) => "signed in",
                (Some("signed_out"), _) => "signed out",
                (Some("missing"), _) => "not installed",
                (_, Some("unsupported")) => "does not say",
                _ => "gave no answer",
            };
            if state == "not installed" && workers.is_empty() {
                absent += 1;
                continue;
            }
            if state == "signed out" && !workers.is_empty() {
                steps.push(format!("spool access --sign-in {}{to}", word(id)));
            }
            let ends = tool["ends_at"].as_u64().zip(out["as_of"].as_u64());
            let ends =
                ends.map(|(end, at)| format!(", at least {}", countdown(end.saturating_sub(at))));
            let used = match workers.is_empty() {
                true => String::new(),
                false => format!("for {}", workers.join(", ")),
            };
            let state = format!("{state}{}", ends.unwrap_or_default());
            let name = title(id);
            rows.push((workers.is_empty(), name, state, used));
        }
        rows.sort();
        let wide = |of: fn(&(bool, String, String, String)) -> &String| {
            rows.iter()
                .map(|row| show::seen(of(row)))
                .max()
                .unwrap_or(0)
        };
        let (name, state) = (wide(|row| &row.1), wide(|row| &row.2));
        for (_, tool, says, used) in &rows {
            let line = format!("  {tool:name$}  {says:state$}  {used}");
            text += &format!("{}\n", line.trim_end());
        }
        text += &match (rows.len(), absent) {
            (_, 0) => String::new(),
            (0, n) => format!("  None of the {n} tools that Spool knows is installed.\n"),
            (_, n) => format!("  {} not installed.\n", trace::many(n, "other tool")),
        };
        text.push('\n');
    }
    if !steps.is_empty() {
        text += &format!("Sign in with\n  {}\n", steps.join("\n  "));
    }
    text.trim_end().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_reads_who_is_signed_in_and_no_list_of_what_is_missing() {
        let tool = |state: &str, evidence: &str, workers: &[&str]| json!({"state":state,"evidence":evidence,"workers":workers});
        let providers = json!({
            "claude":tool("signed_in", "status", &["opus", "sonnet"]),
            "codex":tool("signed_out", "status", &["codex"]),
            "grok":tool("missing", "missing", &["grok"]),
            "devin":tool("missing", "missing", &[]), "pi":tool("missing", "missing", &[]),
            "gemini":tool("signed_out", "status", &[]),
            "crush":tool("unknown", "unsupported", &["crush"]),
        });
        let said = text(&json!({"as_of":1000,"machines":{
            "local":{"observed_at":940,"providers":providers},
            "mini":{"providers":{},"scan_error":"sign-in scan failed: no answer"},
            "nas":{"observed_at":999,"providers":{}},
            "studio":{"providers":providers.clone()},
        }}));
        for line in [
            "This computer, 1m 0s ago",
            "nas, just now",
            "  Claude Code  signed in      for opus, sonnet",
            "  Crush        does not say   for crush",
            "  2 other tools not installed.",
            "mini",
            "  sign-in scan failed: no answer",
            "  Nobody asked yet. spool access --refresh --host studio does.",
            "  spool access --sign-in codex",
        ] {
            assert!(said.lines().any(|l| l == line), "{line:?} in\n{said}");
        }
        assert!(!said.contains("Devin"), "{said}");
        // What nobody needs is no reason to sign in.
        assert!(!said.contains("--sign-in gemini"), "{said}");
        assert_eq!(said.matches("--sign-in").count(), 1);
    }

    #[test]
    fn a_later_folder_is_the_one_the_account_uses() {
        let command = [
            "env",
            "CLAUDE_CONFIG_DIR=/first",
            "CLAUDE_CONFIG_DIR=/second",
            "claude",
        ]
        .map(str::to_owned);
        let own = apart(&command, &[], "claude");
        assert_eq!(own, [("CLAUDE_CONFIG_DIR", Some("/second".into()))]);
    }

    #[test]
    fn a_signed_out_second_plan_names_the_worker_to_sign_in() {
        let tool = json!({"state":"signed_out","evidence":"status","workers":["second"]});
        let said = text(&json!({"as_of":1000,"machines":{
            "local":{"observed_at":1000,"providers":{"claude:second":tool}},
        }}));
        assert!(
            said.lines()
                .any(|line| line == "  spool access --sign-in second"),
            "{said}"
        );
        assert!(!said.contains("--sign-in claude:second"), "{said}");
    }

    #[test]
    fn a_worker_in_the_cloud_says_what_keeps_it_from_starting_a_session() {
        let pool = |change: &dyn Fn(&mut Value)| -> Pool {
            let mut pool = json!({"version":1,"default":"here",
                "groups":{"here":{"billing":"local","slots":1,"limit":9},
                    "cloud":{"billing":"subscription","slots":1,"limit":10,"windows":["week"]}},
                "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":300}},
                "resources":{"here":{"group":"here","command":["true"],"units":1,"context_bytes":9},
                    "far":{"group":"cloud","command":["true"],"units":2,"context_bytes":9,"probe":true,
                        "env":["PATH"],"target":{"kind":"hosted_session","provider":"claude"}}},
                "actions":{"here":{"writer":"here"}}});
            change(&mut pool);
            serde_json::from_value(pool).unwrap()
        };
        let at = 1000;
        let says = |pool: &Pool, ledger: &Ledger, at: u64| {
            let mut all = sessions(pool, ledger, at);
            // The others start none, and one that is not in use is no route yet.
            assert_eq!(all.keys().collect::<Vec<_>>(), ["far"]);
            all.remove("far").unwrap().unwrap_or_default()
        };
        let plain = pool(&|_| {});
        let mut read = Ledger::default();
        assert_eq!(
            says(&plain, &read, at),
            "Nobody read lately what is left of `week`. `spool usage --refresh` does."
        );
        read.usage
            .observe(&plain, "week", 5000, 9000, at, at)
            .unwrap();
        assert_eq!(says(&plain, &read, at), "");
        assert_eq!(
            says(&plain, &read, at + 301),
            "Nobody read lately what is left of `week`. `spool usage --refresh` does."
        );
        let mut empty = Ledger::default();
        empty
            .usage
            .observe(&plain, "week", 100, 9000, at, at)
            .unwrap();
        assert_eq!(
            says(&plain, &empty, at),
            "Nothing is left of `week` before it starts over."
        );
        // Asking once more helps nobody before that is repaired.
        for mut failed in [Ledger::default(), read.clone()] {
            failed.unavailable.insert("week".into());
            assert_eq!(
                says(&plain, &failed, at),
                "It has to wait: how much is left of week could not be read."
            );
        }
        let mut spent = read.clone();
        spent.spent.insert("cloud".into(), 9);
        assert_eq!(
            says(&plain, &spent, at),
            "The `limit` of its group `cloud` is used up."
        );
        let mut off = read.clone();
        off.off.insert("far".into());
        assert_eq!(says(&plain, &off, at), "It has to wait: far is turned off.");

        let missing = pool(&|pool| {
            pool["resources"]["far"]["env"] = json!(["PATH", "NOBODY_SET_THIS", "NOR_THIS"]);
        });
        assert_eq!(
            says(&missing, &read, at),
            "`NOBODY_SET_THIS` and `NOR_THIS` are not set here, and not in Spool's vault either."
        );
        let credit = |limit: Value| {
            pool(&|pool| {
                pool["groups"]["cloud"] = json!({"billing":"credit","slots":1});
                if !limit.is_null() {
                    pool["groups"]["cloud"]["limit"] = limit.clone();
                }
            })
        };
        let nothing = Ledger::default();
        assert_eq!(
            says(&credit(Value::Null), &nothing, at),
            "It is paid for each use, so its group needs a `limit` in the pool."
        );
        assert_eq!(says(&credit(json!(5)), &nothing, at), "");
        let unused = pool(&|pool| pool["resources"]["far"]["disabled"] = json!(true));
        assert!(sessions(&unused, &read, at).is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn a_code_that_nobody_enters_leaves_no_program_behind() {
        let dir = tempfile::tempdir().unwrap();
        // As a tool that is started by a script of its own.
        let tool = dir.path().join("tool");
        let script = "#!/bin/sh\nsleep 60 &\necho $! > \"$0.pid\"\nwait\n";
        save_program(&tool, script).unwrap();
        let command = tool.to_str().unwrap();
        let error = show_code(command, Duration::from_secs(2), |_, _| true).unwrap_err();
        assert_eq!(error.to_string(), "nobody signed in within ten minutes");
        let pid = fs::read_to_string(tool.with_extension("pid")).unwrap();
        let alive = || {
            // SAFETY: signal 0 only asks whether the process is there.
            unsafe { libc::kill(pid.trim().parse().unwrap(), 0) == 0 }
        };
        let until = Instant::now() + Duration::from_secs(5);
        while alive() && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive());
    }

    #[test]
    fn a_page_and_a_code_are_found_however_a_tool_words_that() {
        let both = |said: &str| page_and_code(said).map(|(page, code)| page + " " + &code);
        let codex = "Welcome to Codex\nFollow these steps to sign in using device code authorization:\n\n\
            1. Open this link\n   \x1b[94mhttps://auth.example/codex/device\x1b[0m\n\n\
            2. Enter this one-time code \x1b[90m(expires in 15 minutes)\x1b[0m\n   \x1b[94mABCD-12345\x1b[0m\n";
        let expected = "https://auth.example/codex/device ABCD-12345";
        assert_eq!(both(codex).as_deref(), Some(expected));
        // Half of a code is none.
        assert_eq!(both(&codex[..codex.len() - 8]), None);
        assert_eq!(both("Open https://auth.example/device\n"), None);
        assert_eq!(both("Enter this code: ABCD1234\n"), None);
    }
}

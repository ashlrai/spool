//! Connect a session on the computers of its maker. This writes a worker for
//! `adapters/hosted.py` into the pool, with a group of its own, and asks nobody. It starts
//! nothing before a person names it in `cloud` of an improvement. See docs/hosted.md.
use crate::{
    agents::one_edit,
    integrations::adapter,
    kit,
    quota::estimates,
    sign_ins,
    spec::{Map, Pool, Resource, parse, unlimited, written},
    store::{self, Ledger, now},
    topology::Environment,
    trace::many,
    transport, vault,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

struct Maker {
    /// What its worker and its group are called.
    id: &'static str,
    provider: &'static str,
    name: &'static str,
    /// As `BILLING` in the adapter, which refuses any other.
    billing: &'static str,
    env: &'static str,
    /// The only host that this key may go to. Without it, `env` is no key.
    host: Option<&'static str>,
    /// Options it needs, how the value of each begins, and what that is.
    needs: &'static [(&'static str, &'static str, &'static str)],
}

const MAKERS: [Maker; 4] = [
    Maker {
        id: "claude-cloud",
        provider: "claude",
        name: "Claude",
        billing: "subscription",
        env: "CLAUDE_ROUTINE_TOKEN",
        host: Some("api.anthropic.com"),
        needs: &[(
            "--routine",
            "trig_",
            "the ID of a scheduled task with an API trigger",
        )],
    },
    Maker {
        id: "codex-cloud",
        provider: "codex",
        name: "Codex",
        billing: "subscription",
        env: "HOME",
        host: None,
        needs: &[(
            "--environment",
            "asenvcfg_",
            "the ID of a published cloud environment",
        )],
    },
    Maker {
        id: "devin-cloud",
        provider: "devin",
        name: "Devin",
        billing: "credit",
        env: "DEVIN_API_KEY",
        host: Some("api.devin.ai"),
        needs: &[
            ("--organization", "org-", "the ID of your organization"),
            ("--most-acus", "", "the most ACUs that one session may use"),
        ],
    },
    Maker {
        id: "grok-cloud",
        provider: "grok",
        name: "Grok",
        billing: "credit",
        env: "GROK_BUILD_API_KEY",
        host: Some("api.cursor.com"),
        needs: &[],
    },
];

/// The doctor, the loop and whoever connects one say the same.
pub(crate) const PAID: &str = "It is paid for each use, so its group needs a `limit` in the pool.";

pub(crate) fn ids() -> impl Iterator<Item = &'static str> {
    MAKERS.iter().map(|maker| maker.id)
}

/// How to keep a key that one of these needs.
pub(crate) fn keep(key: &str) -> Option<String> {
    let maker = MAKERS.iter().find(|maker| maker.env == key)?;
    let host = maker.host?;
    Some(format!(
        "Keep it with `spool vault set {key} --for {host}`."
    ))
}

pub(crate) fn is(worker: &Resource) -> bool {
    let target = worker.target.as_ref();
    target.is_some_and(|target| target.kind == Environment::HostedSession)
}

/// What only the person knows. None of it is a key.
#[derive(clap::Args)]
pub struct Settings {
    /// For --connect claude-cloud: the ID of a scheduled task with an API trigger, trig_ID.
    #[arg(long, requires = "connect", value_name = "ID")]
    routine: Option<String>,
    /// For --connect codex-cloud: the ID of a published environment, asenvcfg_ID.
    #[arg(long, requires = "connect", value_name = "ID")]
    environment: Option<String>,
    /// For --connect devin-cloud: the ID of your organization, org-ID.
    #[arg(long, requires = "connect", value_name = "ID")]
    organization: Option<String>,
    /// For --connect devin-cloud: end a session that has used this many ACUs.
    #[arg(long, requires = "connect", value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..))]
    most_acus: Option<u32>,
    /// The most sessions that a worker in the cloud may start in all.
    #[arg(long, requires = "connect", value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..unlimited()))]
    limit: Option<u64>,
    /// The account in the pool whose plan pays for the sessions, if its maker has more than one there.
    #[arg(long, requires = "connect", value_name = "GROUP")]
    account: Option<String>,
}

impl Settings {
    /// Whether this is about a session in the cloud.
    pub fn mean(&self, connect: &[String]) -> bool {
        let own = self.given().iter().any(|(_, value)| value.is_some());
        let cloud = connect.iter().any(|id| ids().any(|own| own == id));
        own || cloud || self.limit.is_some() || self.account.is_some()
    }

    fn given(&self) -> [(&'static str, Option<String>); 4] {
        [
            ("--routine", self.routine.clone()),
            ("--environment", self.environment.clone()),
            ("--organization", self.organization.clone()),
            ("--most-acus", self.most_acus.map(|n| n.to_string())),
        ]
    }

    /// The end of the command, once everything in it has the form that it has at its maker.
    fn words(&self, maker: &Maker) -> Result<Vec<String>> {
        let id = maker.id;
        let mut words = vec![];
        for (option, value) in self.given() {
            let need = maker.needs.iter().find(|(name, ..)| *name == option);
            let (start, what, value) = match (need, value) {
                (Some((_, start, what)), Some(value)) => (start, what, value),
                (Some((_, start, what)), None) => bail!(
                    "{id} needs {option} {start}{}, {what}. See `spool docs hosted`",
                    if start.is_empty() { "N" } else { "ID" }
                ),
                (None, Some(_)) => bail!("{option} is not for {id}"),
                (None, None) => continue,
            };
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"_-".contains(&b);
            let rest = value.strip_prefix(start).unwrap_or_default();
            // It can be a key that was meant for the vault, so it is not said again.
            ensure!(
                (1..=112).contains(&rest.len()) && rest.bytes().all(plain),
                "{option} takes {what}, which begins with {start}, and never a key"
            );
            words.extend([option.to_owned(), value]);
        }
        Ok(words)
    }
}

/// The plans of this maker that the pool reads, each with its limits.
fn plans<'a>(pool: &'a Pool, provider: &str) -> Map<&'a Vec<String>> {
    let own = |r: &Resource| r.target.is_none() && adapter(r, "").1 == Some(provider);
    let has = |id: &String| pool.resources.values().any(|r| r.group == *id && own(r));
    let groups = pool.groups.iter();
    groups
        .filter(|(id, g)| g.billing == "subscription" && !g.windows.is_empty() && has(id))
        .map(|(id, g)| (id.clone(), &g.windows))
        .collect()
}

/// The limits of the plan that pays for the sessions, as far as the pool has them.
fn windows(pool: &Pool, maker: &Maker, account: Option<&String>) -> Result<Vec<String>> {
    let (mut plans, name) = (plans(pool, maker.provider), maker.name);
    let names: Vec<_> = plans.keys().cloned().collect();
    let names = names.join(" or ");
    if let Some(id) = account {
        ensure!(
            !names.is_empty(),
            "--account names a plan of {name} that Spool reads, and the pool has none"
        );
        plans.retain(|plan, _| plan == id);
        ensure!(
            !plans.is_empty(),
            "--account names a plan of {name} that Spool reads: {names}"
        );
    }
    let all: BTreeSet<_> = plans.values().collect();
    ensure!(
        all.len() < 2,
        "the pool has more than one account of {name}. Say whose plan pays for the sessions with \
         --account: {names}"
    );
    let own = all.into_iter().flat_map(|own| own.iter());
    // Where money can go, an estimate of what is left is no limit, and the pool takes none.
    let sure = |id: &&String| maker.billing == "subscription" || !estimates(pool, id);
    Ok(own.filter(sure).cloned().collect())
}

/// Connect one to a pool that is already there. `local` says that somebody gave options of
/// an agent on this computer too.
pub fn add(
    path: &Path,
    state: &Path,
    connect: &[String],
    set: &Settings,
    local: bool,
) -> Result<Value> {
    let maker = match connect {
        [id] => MAKERS.iter().find(|maker| maker.id == id),
        _ => None,
    };
    let maker = maker.with_context(|| {
        let ids: Vec<_> = ids().collect();
        format!(
            "--limit, --account and the IDs are for --connect with one session in the cloud: {}",
            ids.join(", ")
        )
    })?;
    ensure!(
        !local,
        "{} takes no --project, --track, --may-cost-money or --anthropic-model. It works in the \
         repository of the improvement that names it",
        maker.id
    );
    let (id, provider) = (maker.id, maker.provider);
    let words = set.words(maker)?;
    ensure!(
        provider != "codex" || transport::program(provider).is_some(),
        "Codex is not installed: there is no codex on your PATH. It starts these sessions, so \
         install it and sign in with `codex login` first"
    );
    let _one = one_edit(state)?;
    let text = fs::read_to_string(path)?;
    let pool: Pool = parse(path, text.as_bytes())?;
    let folder = path.parent().context("missing folder")?;
    let script = folder.join("hosted.py");
    let script = script.to_str().context("expected a UTF-8 path")?;
    let start = [transport::PYTHON, "-I", "-S", script, provider];
    let command: Vec<_> = start.into_iter().map(String::from).chain(words).collect();

    let mut workers = pool.resources.iter();
    if let Some((id, worker)) = workers.find(|(_, worker)| worker.command == command) {
        let group = &pool.groups[&worker.group];
        let account = set.account.as_ref();
        let own = account.map(|account| windows(&pool, maker, Some(account)));
        ensure!(
            set.limit.is_none_or(|limit| limit == group.limit)
                && own.transpose()?.is_none_or(|own| own == group.windows),
            "{id} is in the pool with another limit or account, and stays as it is. To change \
             that, edit its group {} in the pool file",
            worker.group
        );
        return told(&pool, path, state, id, maker, false);
    }
    ensure!(
        !pool.resources.get(id).is_some_and(is),
        "{id} is in the pool with other settings, and stays as it is. To connect it anew, take it \
         out first with `spool pool --disconnect {id}`"
    );
    ensure!(
        !pool.resources.contains_key(id) && !pool.groups.contains_key(id),
        "your pool has something else with the name {id}, and that stays as it is. Give it another \
         name in the pool file first"
    );

    let windows = windows(&pool, maker, set.account.as_ref())?;
    let mut group = json!({"billing":maker.billing,"slots":1});
    match set.limit {
        Some(limit) => group["limit"] = json!(limit),
        None if maker.billing == "credit" => {
            bail!("{PAID} Say the most sessions that it may start in all, such as --limit 20")
        }
        // A plan that nobody reads can go on with credits once it is used up.
        None if windows.is_empty() => bail!(
            "nothing in the pool says what is left of this plan of {}, and some go on with \
             credits. Say the most sessions that it may start in all, such as --limit 20",
            maker.name
        ),
        None => {}
    }
    if !windows.is_empty() {
        group["windows"] = json!(windows);
    }
    let worker = json!({"group":id,"units":1,"context_bytes":65_536,"probe":true,"env":[maker.env],
        "target":{"kind":"hosted_session","provider":provider},"command":command});
    let text = written::add(&text, &json!({"groups":{id:group},"resources":{id:worker}}))?;
    let pool: Pool = parse(path, text.as_bytes())?;
    pool.validate()?;
    kit::bring(folder, &["runtime.py", "hosted.py"])?;
    store::write(path, text.as_bytes())?;
    told(&pool, path, state, id, maker, true)
}

/// What bounds it, what it still lacks in the words of the doctor, and the next step.
fn told(
    pool: &Pool,
    path: &Path,
    state: &Path,
    id: &str,
    maker: &Maker,
    new: bool,
) -> Result<Value> {
    let worker = &pool.resources[id];
    let group = &pool.groups[&worker.group];
    let why = match worker.disabled {
        true => Some("It has \"disabled\": true in the pool file.".into()),
        false => sign_ins::sessions(pool, &Ledger::load(state)?, now())
            .remove(id)
            .flatten(),
    };
    let mut text = match new {
        true => format!("{id} is in the pool. Nothing has started or left this computer."),
        false => format!("{id} was in the pool already, and nothing changed."),
    };
    text += &format!(
        "\nIt works on {} at a time",
        many(group.slots.into(), "job")
    );
    if !group.windows.is_empty() {
        let names: Vec<_> = group.windows.iter().map(|id| format!("`{id}`")).collect();
        text += &format!(", only while something is left of {}", names.join(" and "));
    }
    if group.limit < unlimited() {
        text += &format!(
            ", and starts at most {} in all",
            many(group.limit, "session")
        );
    }
    text += ".";
    if let Some(why) = &why {
        text += &format!("\nIt can start none yet. {why}");
    }
    let next = "spool improve run improve.json --plan";
    text += &format!(
        "\n\nNext, write this into improve.json, beside `offer`. It lets {} have that repository and \
         draw on this account:\n\n  \"cloud\": [\"{id}\"]\n\nThen look at the plan, which starts \
         nothing:\n\n  {next}\n\nWhat to set up at {} itself: spool docs hosted",
        maker.name, maker.name
    );
    Ok(
        json!({"connected":[id],"pool":path,"contacted":false,"can_start":why.is_none(),"why":why,
        "next":next,"summary":text}),
    )
}

/// Take one out of the pool again, with the group that only it has.
pub fn remove(path: &Path, state: &Path, id: &str) -> Result<Value> {
    let _one = one_edit(state)?;
    let text = fs::read_to_string(path)?;
    let pool: Pool = parse(path, text.as_bytes())?;
    let worker = pool.resources.get(id);
    let worker = worker.with_context(|| format!("unknown worker {id}"))?;
    ensure!(
        is(worker),
        "{id} is no session in the cloud, so it stays in the pool. `spool pool --off {id}` gives it \
         no new jobs"
    );
    let group = &worker.group;
    let ledger = Ledger::load(state)?;
    ensure!(
        !ledger.sessions.values().any(|(of, _)| of == group),
        "a session of {id} may still work, and only this worker can look at it or stop it. Until \
         that has ended, `spool pool --off {id}` lets it start no other"
    );
    let mut text = written::remove(&text, "resources", id)?;
    let mut others = pool.resources.iter().filter(|(other, _)| *other != id);
    if !others.any(|(_, r)| r.group == *group) {
        text = written::remove(&text, "groups", group)?;
    }
    let left: Pool = parse(path, text.as_bytes())?;
    left.validate()
        .with_context(|| format!("{id} stays, because something else in the pool needs it"))?;
    store::write(path, text.as_bytes())?;
    let kept = vault::names();
    let kept = worker.env.iter().filter(|key| kept.contains(key));
    let kept = kept.map(|key| {
        format!(" Its key is still in the vault. `spool vault remove {key}` forgets it.")
    });
    let kept: String = kept.collect();
    Ok(json!({"disconnected":[id],"pool":path,"summary":format!(
        "{id} is out of the pool. If `cloud` in improve.json names it, take it out there too.{kept}")}))
}

//! One table of agents, with a line for each. Those of the kind `acp` or `command`
//! need nothing else: `--connect NAME --project REPOSITORY` writes their worker from
//! it. A persistent one has a computer of its own, and nothing here starts it.
use crate::{
    spec::{Action, Group, Pool, Resource, find, unlimited},
    transport,
};
use anyhow::{Context, Result, bail, ensure};
use clap::builder::PossibleValuesParser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    fmt::Write,
    fs,
    io::{IsTerminal, stderr, stdin},
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Deserialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    /// Where it is not the name itself.
    pub maker: Option<String>,
    /// Its picture in the catalog of the app.
    pub mark: String,
    /// How the worker asks it: `acp` or `command`. None for the workers of our own.
    pub kind: Option<String>,
    /// What else people call it in a pool.
    #[serde(default)]
    pub also: Vec<String>,
    /// The account it draws from, by the id of its row in the pool.
    pub uses: Option<String>,
    /// Only one agent has it, so a program in a pool tells which agent it is.
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Folders with its sign-in, settings and sessions, on any system.
    #[serde(default)]
    pub keep: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    /// What a person has to do once before it can work.
    pub needs: Option<String>,
    pub docs: Option<String>,
    /// The version that did a job here.
    pub tried: Option<String>,
}

impl Agent {
    pub fn persistent(&self) -> bool {
        self.kind.as_deref() == Some("persistent")
    }
}

pub const TABLE: &str = include_str!("../adapters/agents.json");
pub static ALL: LazyLock<Vec<Agent>> = LazyLock::new(|| serde_json::from_str(TABLE).unwrap());

pub fn get(id: &str) -> Option<&'static Agent> {
    ALL.iter().find(|agent| agent.id == id)
}

/// Every agent with a program of its own, and the name of that.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    let each = |agent: &'static Agent| Some((agent.id.as_str(), agent.program.as_deref()?));
    ALL.iter().filter_map(each)
}

fn ids() -> impl Iterator<Item = &'static str> {
    let here = ALL.iter().filter(|agent| !agent.persistent());
    here.map(|agent| agent.id.as_str())
        .chain([crate::init::CONSOLE])
}

/// What `--connect` takes in a new factory.
pub fn names() -> PossibleValuesParser {
    PossibleValuesParser::new(ids())
}

/// What it takes in one that is there, which can also have sessions in the cloud.
pub fn names_there() -> PossibleValuesParser {
    PossibleValuesParser::new(ids().chain(crate::hosted::ids()))
}

/// The agents that the table alone describes.
pub fn described(ids: &[String]) -> Vec<&'static Agent> {
    let found = ids.iter().filter_map(|id| get(id));
    found.filter(|agent| agent.kind.is_some()).collect()
}

/// The top folder of the repository that a folder lies in. Every job begins with a copy
/// of its last commit.
fn repository(folder: &Path) -> Result<PathBuf> {
    ensure!(
        folder.is_dir(),
        "{} is no folder. Name the one of a Git repository",
        folder.display()
    );
    let ask = |args: &[&str]| transport::project_git(folder, args, &[], None);
    let up = ask(&["rev-parse", "--show-cdup"])?;
    ensure!(
        up.success,
        "{} is in no Git repository. An agent works in a copy that Git makes",
        folder.display()
    );
    let top = find(&folder.join(String::from_utf8(up.stdout)?.trim()))?;
    ensure!(
        ask(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?.success,
        "{} has no commit yet, and each job begins with a copy of the last one. Make one first",
        top.display()
    );
    Ok(top)
}

/// Those whose plan Spool reads, and those where nobody can see who pays.
fn read_or_not<'a>(pool: &Pool, agents: &'a [&Agent]) -> [Vec<&'a &'a Agent>; 2] {
    let read = |agent: &&&Agent| pool.collectors.contains_key(&agent.id);
    let (read, unread) = agents.iter().partition(read);
    [read, unread]
}

/// Whether these may work until their provider refuses. This can wait for a person.
pub fn may_work(pool: &Pool, agents: &[&Agent], may_cost_money: bool) -> Result<bool> {
    let [_, unread] = read_or_not(pool, agents);
    Ok(unread.is_empty() || may_cost_money || asked(&list(&unread))?)
}

/// Write a worker for each. Returns what a person has to know about them. `free` is
/// what `may_work` said.
pub fn connect(
    pool: &mut Pool,
    worker: [&str; 2],
    project: &Path,
    agents: &[&Agent],
    free: bool,
) -> Result<String> {
    ensure!(
        cfg!(unix),
        "--connect with --project needs macOS or Linux. Use WSL2 on Windows"
    );
    let project = repository(&find(project)?)?;
    let project = project.to_str().context("expected a UTF-8 project path")?;
    let home = PathBuf::from(env::var_os("HOME").context("HOME is not set")?);
    let [read, unread] = read_or_not(pool, agents);
    for agent in agents {
        let (id, name) = (&agent.id, &agent.name);
        let docs = agent.docs.as_deref().unwrap_or_default();
        let program = agent.program.as_deref().context("agents.json")?;
        ensure!(
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .any(|folder| folder.join(program).is_file()),
            "{name} is not installed: there is no {program} on your PATH. Get it at {docs}"
        );
        let there = |folder: &&String| home.join(folder.trim_start_matches("~/")).is_dir();
        let keep: Vec<_> = agent.keep.iter().filter(there).collect();
        ensure!(
            !keep.is_empty(),
            "{name} has no settings yet in {}. Start {program} once and sign in, then connect it",
            agent.keep.join(" or ")
        );
        let [python, script] = worker;
        let kind = agent.kind.as_deref().context("agents.json")?;
        let mut command = vec![python, "-I", script, kind, "--allow-remote"];
        command.extend(["--project", project]);
        command.extend(keep.iter().flat_map(|folder| ["--keep", folder]));
        command.extend(["--", program]);
        command.extend(agent.args.iter().map(String::as_str));
        let windows = pool.collectors.get(id).map(|c| c.windows.clone());
        // Nobody reads who pays for it. A plan ends by itself, but a key of its own never
        // does. So without a yes it only works where a person allows paid work.
        let billing = match windows.is_some() || free {
            true => "subscription",
            false => "api",
        };
        let group = Group {
            name: None,
            limit: unlimited(),
            windows: windows.unwrap_or_default(),
            slots: 1,
            billing: billing.into(),
            spare: None,
            shared: false,
            expires_at: None,
        };
        let resource = Resource {
            target: None,
            _follow: (),
            windows: vec![],
            group: id.clone(),
            command: command.into_iter().map(String::from).collect(),
            env: if agent.env.is_empty() {
                vec!["HOME".into()]
            } else {
                agent.env.clone()
            },
            units: 1,
            context_bytes: 65_536,
            host: None,
            capabilities: vec!["python".into()],
            apps: vec![],
            probe: true,
            disabled: false,
            pick: None,
        };
        let action = Action {
            max_attempts: None,
            readers: vec![],
            writer: id.clone(),
        };
        let later = match pool.groups.get(id) {
            Some(group) if group.billing == "api" => format!(
                ". `spool pool --connect {id} --may-cost-money` lets it work although that can \
                 cost money"
            ),
            _ => String::new(),
        };
        ensure!(
            !pool.resources.contains_key(id)
                && !pool.groups.contains_key(id)
                && !pool.actions.contains_key(id),
            "{id} is already in the pool{later}"
        );
        pool.groups.insert(id.clone(), group);
        pool.resources.insert(id.clone(), resource);
        pool.actions.insert(id.clone(), action);
    }
    pool.validate()?;
    let (free, paid) = match free {
        true => (unread, vec![]),
        false => (vec![], unread),
    };
    let new = agents
        .iter()
        .filter(|agent| agent.tried.is_none())
        .collect();
    let mut text = String::from("Their own settings decide who pays.");
    let ids: Vec<_> = paid.iter().map(|agent| agent.id.as_str()).collect();
    let later = format!(
        " only with --allow api, because Spool cannot see who pays for it. To let it work \
         although that can cost money: spool pool --connect {} --may-cost-money",
        ids.join(",")
    );
    for (some, before, after) in [
        (free, "Work goes to ", FREE),
        (paid, "Work goes to ", &later),
        (
            read,
            "Work goes to ",
            " only while Spool can read what is left of the plan.",
        ),
        (
            new,
            "From the documentation, not tried yet: ",
            ". If it works, please hand in the first run. See `spool docs providers`.",
        ),
    ] {
        if !some.is_empty() {
            write!(text, "\n{before}{}{after}", list(&some))?;
        }
    }
    Ok(text)
}

const FREE: &str = " until its provider refuses it. That can cost money.";

fn list(agents: &[&&Agent]) -> String {
    let names: Vec<_> = agents.iter().map(|agent| agent.name.as_str()).collect();
    names.join(", ")
}

/// Whether a person in front of a terminal lets them work. Nobody there is a no.
fn asked(names: &str) -> Result<bool> {
    if !(stdin().is_terminal() && stderr().is_terminal()) {
        return Ok(false);
    }
    eprint!(
        "Spool cannot see who pays for {names}. It can be a plan that stops by itself, a plan \
         that goes on for money when it is used up, or a key that is paid by use.\n\
         May Spool give it work until its provider refuses, although that can cost money? [y/N] "
    );
    let mut answer = String::new();
    stdin().read_line(&mut answer)?;
    Ok(["y", "yes"].contains(&answer.trim().to_ascii_lowercase().as_str()))
}

/// Held while something is written into the pool, so that two who do that at once do not
/// write over each other.
pub(crate) fn one_edit(state: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(state)?;
    crate::store::wait(&state.join("pool.lock"))
}

/// Whether `allow_cost` lets this worker of the pool work without a permission each time.
pub(crate) fn may_cost(pool: &Pool, id: &str) -> bool {
    let bill = |r: &Resource| pool.groups.get(&r.group).map(|g| g.billing.as_str());
    get(id).is_some_and(|agent| agent.kind.is_some())
        && pool.resources.get(id).and_then(bill) == Some("api")
}

/// Let agents that are there already work although that can cost money.
pub fn allow_cost(path: &Path, state: &Path, ids: &[String]) -> Result<Value> {
    let agents = described(ids);
    if let Some(own) = ids.iter().find(|id| !agents.iter().any(|a| a.id == **id)) {
        bail!("--may-cost-money is for agents whose bill nobody can see, not for {own}");
    }
    let _one = one_edit(state)?;
    let read =
        || fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()));
    let text = loop {
        let before = read()?;
        let pool: Pool = crate::spec::read(path)?;
        let mut text = before.clone();
        for id in ids {
            let worker = pool.resources.get(id).with_context(|| {
                format!("{id} is not in the pool yet, so name its --project too")
            })?;
            let group = &worker.group;
            let mut others = pool.resources.iter();
            let other = others.find(|(other, r)| r.group == *group && !ids.contains(other));
            if let Some((other, _)) = other {
                bail!(
                    "the account of {id} is that of {other} too, so this is for both: name {other}"
                );
            }
            if pool.groups[group].billing == "api" {
                let at = ["groups", group, "billing"];
                text = crate::spec::written::set(&text, at, &json!("subscription"))?;
            }
        }
        // An editor holds no lock. Whatever it saved meanwhile stays.
        if read()? == before {
            break text;
        }
    };
    crate::store::write(path, text.as_bytes())?;
    let agents: Vec<_> = agents.iter().collect();
    Ok(json!({
        "may_cost_money": ids,
        "pool": path,
        "contacted": false,
        "summary": format!("Work goes to {}{FREE}", list(&agents)),
    }))
}

/// Connect agents to a pool that is already there.
pub fn add(
    path: &Path,
    state: &Path,
    ids: &[String],
    project: &Path,
    track: &[String],
    may_cost_money: bool,
) -> Result<Value> {
    let agents = described(ids);
    if let Some(own) = ids.iter().find(|id| !agents.iter().any(|a| a.id == **id)) {
        let how = crate::init::later(&crate::spec::read(path)?, own);
        let how = how.map_or("a command of its own".into(), |run| format!("`{run}`"));
        bail!("{own} works without --project, so connect it with {how}");
    }
    let ready = || {
        let mut pool: Pool = crate::spec::read(path)?;
        let worker = crate::kit::worker(&pool)?;
        let usage = Path::new(&worker[1]).with_file_name("usage.py");
        crate::meter::configure(&mut pool, &usage, track)?;
        Ok::<_, anyhow::Error>((pool, worker))
    };
    let free = may_work(&ready()?.0, &agents, may_cost_money)?;
    // The person can take a while to answer, and the pool can be another one by then.
    let _one = one_edit(state)?;
    let read =
        || fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()));
    let (told, text) = loop {
        let before = read()?;
        let (mut pool, [python, script]) = ready()?;
        let told = connect(&mut pool, [&python, &script], project, &agents, free)?;
        // All that was there stays as a person wrote it. The fingerprint leaves some of it
        // out, so the pool in memory cannot give it back.
        let text = crate::spec::written::add(&before, &pool.file()?)?;
        // An editor holds no lock. Whatever it saved meanwhile stays.
        if read()? == before {
            break (told, text);
        }
    };
    crate::store::write(path, text.as_bytes())?;
    Ok(json!({
        "connected": ids,
        "pool": path,
        "contacted": false,
        "summary": format!("{told}\nA running `spool queue work` takes it up by itself."),
    }))
}

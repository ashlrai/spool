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

/// What `--connect` takes.
pub fn names() -> PossibleValuesParser {
    let here = ALL.iter().filter(|agent| !agent.persistent());
    PossibleValuesParser::new(
        here.map(|agent| agent.id.as_str())
            .chain([crate::init::CONSOLE]),
    )
}

/// The agents that the table alone describes.
pub fn described(ids: &[String]) -> Vec<&'static Agent> {
    let found = ids.iter().filter_map(|id| get(id));
    found.filter(|agent| agent.kind.is_some()).collect()
}

/// The top folder of the repository that a folder lies in. Every job begins with a copy
/// of its last commit.
fn repository(folder: &Path) -> Result<PathBuf> {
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
        ensure!(
            !pool.resources.contains_key(id)
                && !pool.groups.contains_key(id)
                && !pool.actions.contains_key(id),
            "{id} is already in the pool"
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
    for (some, before, after) in [
        (
            free,
            "Work goes to ",
            " until its provider refuses it. That can cost money.",
        ),
        (
            paid,
            "Work goes to ",
            " only with --allow api, because Spool cannot see who pays for it. If that may \
             cost money, write \"subscription\" as its billing in pool.json.",
        ),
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
        bail!("{own} is connected when you make a factory. See `spool docs providers`");
    }
    let ready = || {
        let mut pool: Pool = crate::spec::read(path)?;
        let commands = pool.resources.values().map(|r| &r.command);
        let worker = commands
            .filter(|words| words.len() > 2 && words[2].ends_with("worker.py"))
            .map(|words| [words[0].clone(), words[2].clone()])
            .find(|[_, script]| Path::new(script).is_absolute())
            .context("the pool has no worker.py of this computer")?;
        let usage = Path::new(&worker[1]).with_file_name("usage.py");
        crate::meter::configure(&mut pool, &usage, track)?;
        Ok::<_, anyhow::Error>((pool, worker))
    };
    let free = may_work(&ready()?.0, &agents, may_cost_money)?;
    // The person can take a while to answer, and the pool can be another one by then.
    let _one = one_edit(state)?;
    let bytes = || std::fs::read(path).with_context(|| format!("cannot read {}", path.display()));
    let (told, file) = loop {
        let before = bytes()?;
        let mut file: Value = crate::spec::read(path)?;
        let (mut pool, [python, script]) = ready()?;
        let told = connect(&mut pool, [&python, &script], project, &agents, free)?;
        // All that was there stays as a person wrote it. The fingerprint leaves some of it
        // out, so the pool in memory cannot give it back.
        for (part, new) in pool.file()?.as_object().context("expected a pool")? {
            let Some(new) = new.as_object() else { continue };
            let old = file.as_object_mut().context("expected a pool")?;
            let old = old.entry(part.clone()).or_insert_with(|| json!({}));
            for (id, entry) in new {
                let old = old.as_object_mut().context("expected a pool")?;
                old.entry(id.clone()).or_insert_with(|| entry.clone());
            }
        }
        // An editor holds no lock. Whatever it saved meanwhile stays.
        if bytes()? == before {
            break (told, file);
        }
    };
    crate::store::save(path, &file)?;
    Ok(json!({
        "connected": ids,
        "pool": path,
        "contacted": false,
        "summary": format!("{told}\nStart a running `spool queue work` again."),
    }))
}

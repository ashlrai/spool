//! One table of agents, with a line for each. Those of the kind `acp` or `command`
//! need nothing else: `--connect NAME --project REPOSITORY` writes their worker from
//! it. A persistent one has a computer of its own, and nothing here starts it.
use crate::spec::{Action, Group, Pool, Resource, find};
use anyhow::{Context, Result, bail, ensure};
use clap::builder::PossibleValuesParser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env,
    fmt::Write,
    path::{Path, PathBuf},
    sync::LazyLock,
};

/// Where nobody can read what is left of the plan, a person raises it.
const LIMIT: u64 = 20;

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
    PossibleValuesParser::new(here.map(|agent| agent.id.as_str()))
}

/// The agents that the table alone describes.
pub fn described(ids: &[String]) -> Vec<&'static Agent> {
    let found = ids.iter().filter_map(|id| get(id));
    found.filter(|agent| agent.kind.is_some()).collect()
}

/// Write a worker for each. Returns what a person has to know about them.
pub fn connect(
    pool: &mut Pool,
    worker: [&str; 2],
    project: &Path,
    agents: &[&Agent],
) -> Result<String> {
    ensure!(
        cfg!(unix),
        "--connect with --project needs macOS or Linux. Use WSL2 on Windows"
    );
    let project = find(project)?;
    let project = project.to_str().context("expected a UTF-8 project path")?;
    let home = PathBuf::from(env::var_os("HOME").context("HOME is not set")?);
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
        // What `--track` reads of a plan takes the place of a number of calls.
        let windows = pool.collectors.get(id).map(|c| c.windows.clone());
        let group = Group {
            name: None,
            limit: windows.as_ref().map_or(LIMIT, |_| u32::MAX.into()),
            windows: windows.unwrap_or_default(),
            slots: 1,
            billing: "subscription".into(),
            spare: None,
            shared: false,
            expires_at: None,
        };
        let resource = Resource {
            target: None,
            follow: None,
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
    let (read, unread): (Vec<_>, Vec<_>) =
        (agents.iter()).partition(|agent| pool.collectors.contains_key(&agent.id));
    let new = agents
        .iter()
        .filter(|agent| agent.tried.is_none())
        .collect();
    let mut text = String::from("Their own settings decide who pays.");
    for (some, before, after) in [
        (
            unread,
            "",
            " may make 20 calls each. Then raise the limit in pool.json.",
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

/// Connect agents to a pool that is already there.
pub fn add(path: &Path, ids: &[String], project: &Path, track: &[String]) -> Result<Value> {
    let mut pool: Pool = crate::spec::read(path)?;
    let agents = described(ids);
    if let Some(own) = ids.iter().find(|id| !agents.iter().any(|a| a.id == **id)) {
        bail!("{own} is connected when you make a factory. See `spool docs providers`");
    }
    let commands = pool.resources.values().map(|r| &r.command);
    let [python, script] = commands
        .filter(|words| words.len() > 2 && words[2].ends_with("worker.py"))
        .map(|words| [words[0].clone(), words[2].clone()])
        .find(|[_, script]| Path::new(script).is_absolute())
        .context("the pool has no worker.py of this computer")?;
    let usage = Path::new(&script).with_file_name("usage.py");
    crate::meter::configure(&mut pool, &usage, track)?;
    let told = connect(&mut pool, [&python, &script], project, &agents)?;
    crate::store::save(path, &pool)?;
    Ok(json!({
        "connected": ids,
        "pool": path,
        "contacted": false,
        "summary": format!("{told}\nStart a running `spool queue work` again."),
    }))
}

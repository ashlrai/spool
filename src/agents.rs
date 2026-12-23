//! One table of coding agents. A new agent is a row here, and a recording of a
//! session that was really run. Built-in workers keep their own flags.
use crate::spec::{Action, Group, Pool, Resource};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;

const TABLE: &str = include_str!("../adapters/agents.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    limit: u64,
    agents: Vec<Agent>,
    cannot: Vec<Cannot>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub mark: Option<String>,
    pub kind: String,
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub keep: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub model: Vec<String>,
    #[serde(default)]
    pub plan: Option<Value>,
    pub tried: bool,
    pub add: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cannot {
    name: String,
    reason: String,
}

fn catalog() -> Result<Catalog> {
    let catalog: Catalog = serde_json::from_str(TABLE).context("agents.json")?;
    ensure!(catalog.version == 1 && catalog.limit > 0, "agents.json");
    let mut ids = std::collections::BTreeSet::new();
    for agent in &catalog.agents {
        ensure!(
            ids.insert(agent.id.as_str())
                && matches!(agent.kind.as_str(), "builtin" | "acp" | "command")
                && matches!(agent.add.as_str(), "connect" | "model" | "agent")
                && (agent.kind == "builtin") == (agent.add != "agent"),
            "agents.json {}",
            agent.id
        );
        if agent.add == "agent" {
            ensure!(
                agent.program.as_ref().is_some_and(|name| !name.is_empty()),
                "agents.json {}",
                agent.id
            );
            ensure!(
                agent.model.first().is_none_or(|place| {
                    matches!(
                        place.as_str(),
                        "session" | "event" | "initialize" | "text" | "argv" | "env"
                    )
                }),
                "agents.json {}",
                agent.id
            );
            ensure!(
                agent.plan.as_ref().is_none_or(Value::is_object),
                "agents.json {}",
                agent.id
            );
        }
        ensure!(!agent.name.is_empty(), "agents.json {}", agent.id);
        ensure!(
            agent.mark.as_ref().is_none_or(|mark| !mark.is_empty()),
            "agents.json {}",
            agent.id
        );
        ensure!(
            agent.env.iter().all(|name| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }),
            "agents.json {}",
            agent.id
        );
    }
    for row in &catalog.cannot {
        ensure!(
            !row.name.is_empty() && !row.reason.is_empty(),
            "agents.json"
        );
    }
    Ok(catalog)
}

pub fn get(id: &str) -> Result<Agent> {
    catalog()?
        .agents
        .into_iter()
        .find(|agent| agent.id == id)
        .with_context(|| format!("unknown agent {id}"))
}

pub fn listed() -> Result<Vec<Agent>> {
    Ok(catalog()?.agents)
}

/// Add catalog agents that were tried. Each needs a Git project, because `acp`
/// and `command` work in a copy of it.
pub fn attach(
    pool: &mut Pool,
    worker: &str,
    python: &str,
    project: &Path,
    ids: &[String],
) -> Result<()> {
    ensure!(
        cfg!(unix),
        "catalog agents need macOS or Linux, where --project works"
    );
    ensure!(
        project.is_absolute() && project.is_dir(),
        "--project needs an absolute folder that is there"
    );
    let project = project
        .to_str()
        .context("expected a UTF-8 project path")?
        .to_owned();
    let limit = catalog()?.limit;
    for id in ids {
        let agent = get(id)?;
        ensure!(
            listed()?.iter().any(|row| row.id == agent.id),
            "unknown agent {id}"
        );
        ensure!(
            agent.add == "agent",
            "{} is added with --{}, not --agent",
            agent.name,
            agent.add
        );
        ensure!(
            agent.tried,
            "{} is not tried yet. A recording of a real session has to land first",
            agent.name
        );
        ensure!(
            !pool.resources.contains_key(id),
            "{id} is already in the pool"
        );
        let mut command = vec![
            python.into(),
            "-I".into(),
            worker.into(),
            agent.kind.clone(),
            "--allow-remote".into(),
            "--project".into(),
            project.clone(),
        ];
        for folder in &agent.keep {
            command.extend(["--keep".into(), folder.clone()]);
        }
        command.push("--".into());
        command.push(agent.program.clone().unwrap());
        command.extend(agent.args.iter().cloned());
        pool.groups.insert(
            id.clone(),
            Group {
                name: None,
                windows: vec![],
                slots: 1,
                limit,
                billing: "subscription".into(),
                expires_at: None,
            },
        );
        pool.resources.insert(
            id.clone(),
            Resource {
                target: None,
                follow: None,
                windows: vec![],
                group: id.clone(),
                command,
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
            },
        );
        pool.actions.insert(
            id.clone(),
            Action {
                max_attempts: None,
                readers: vec![],
                writer: id.clone(),
            },
        );
    }
    pool.validate()
}

pub fn worker_of(pool: &Pool) -> Result<(String, String)> {
    pool.resources
        .values()
        .find_map(|resource| {
            let at = resource
                .command
                .iter()
                .position(|word| word.rsplit(['/', '\\']).next() == Some("worker.py"))?;
            Some((
                resource.command.first()?.clone(),
                resource.command.get(at)?.clone(),
            ))
        })
        .context("pool has no worker.py")
}

pub fn add_to_pool(path: &Path, ids: &[String], project: &Path) -> Result<Value> {
    let mut pool: Pool = crate::spec::read(path)?;
    pool.validate()?;
    let (python, worker) = worker_of(&pool)?;
    let project = project_dir(project)?;
    attach(&mut pool, &worker, &python, &project, ids)?;
    crate::store::save(path, &pool)?;
    Ok(serde_json::json!({
        "added": ids,
        "project": project,
        "pool": path,
        "limit": catalog()?.limit,
        "contacted": false
    }))
}

pub fn project_dir(path: &Path) -> Result<std::path::PathBuf> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    crate::spec::find(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_names_the_program_and_the_mark() {
        let cursor = get("cursor").unwrap();
        assert_eq!(cursor.name, "Cursor");
        assert_eq!(cursor.kind, "acp");
        assert_eq!(cursor.program.as_deref(), Some("cursor-agent"));
        assert_eq!(cursor.mark.as_deref(), Some("cursor"));
        assert_eq!(cursor.model, ["session", "models", "currentModelId"]);
        assert!(cursor.plan.is_none());
        assert!(!cursor.tried);
        assert!(listed().unwrap().iter().any(|agent| agent.id == "claude"));
    }
}

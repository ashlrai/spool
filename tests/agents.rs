//! Catalog agents: one table, one command, and no worker until a real session
//! has been recorded.
use anyhow::Result;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn spool() -> Command {
    Command::new(env!("CARGO_BIN_EXE_spool"))
}

fn catalog() -> Value {
    serde_json::from_str(include_str!("../adapters/agents.json")).unwrap()
}

#[test]
fn the_catalog_is_one_row_per_agent() {
    let table = catalog();
    assert_eq!(table["version"], 1);
    let agents = table["agents"].as_array().unwrap();
    let mut ids = std::collections::BTreeSet::new();
    for agent in agents {
        let id = agent["id"].as_str().unwrap();
        assert!(ids.insert(id), "{id}");
        assert!(matches!(
            agent["kind"].as_str().unwrap(),
            "builtin" | "acp" | "command"
        ));
        if agent["kind"] != "builtin" {
            assert_eq!(agent["add"], "agent");
            assert!(
                agent["program"]
                    .as_str()
                    .is_some_and(|name| !name.is_empty())
            );
        }
    }
    assert!(agents.iter().any(|agent| agent["id"] == "claude"));
    assert!(agents.iter().any(|agent| agent["id"] == "cursor"));
    for row in table["cannot"].as_array().unwrap() {
        assert!(!row["name"].as_str().unwrap().is_empty());
        assert!(!row["reason"].as_str().unwrap().is_empty());
    }
}

#[test]
fn a_tried_agent_that_is_not_built_in_has_a_recording() {
    let table = catalog();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/agents");
    for agent in table["agents"].as_array().unwrap() {
        if agent["kind"] == "builtin" || agent["tried"] != true {
            continue;
        }
        let id = agent["id"].as_str().unwrap();
        let path = fixtures.join(format!("{id}.json"));
        assert!(
            path.is_file(),
            "{id} is tried, so {} has to be there",
            path.display()
        );
    }
}

#[test]
fn init_adds_a_tried_agent_with_one_command() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("repo");
    fs::create_dir(&project)?;
    let dir = tmp.path().join("factory");
    let out = spool()
        .args([
            "init",
            dir.to_str().unwrap(),
            "--agent",
            "aider",
            "--project",
            project.to_str().unwrap(),
        ])
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let pool: Value = serde_json::from_slice(&fs::read(dir.join("pool.json"))?)?;
    let command = pool["resources"]["aider"]["command"].as_array().unwrap();
    assert!(command.iter().any(|word| word == "command"));
    assert!(command.iter().any(|word| word == "aider"));
    assert!(command.iter().any(|word| word == "{prompt}"));
    assert_eq!(pool["resources"]["aider"]["disabled"], false);
    assert_eq!(pool["groups"]["aider"]["limit"], 20);
    Ok(())
}

#[test]
fn init_refuses_an_agent_that_was_not_tried() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("repo");
    fs::create_dir(&project)?;
    let dir = tmp.path().join("factory");
    let out = spool()
        .args([
            "init",
            dir.to_str().unwrap(),
            "--agent",
            "cursor",
            "--project",
            project.to_str().unwrap(),
        ])
        .output()?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not tried yet"), "{err}");
    assert!(!dir.exists());
    Ok(())
}

#[test]
fn init_needs_a_project_with_an_agent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("factory");
    let out = spool()
        .args(["init", dir.to_str().unwrap(), "--agent", "cursor"])
        .output()?;
    assert!(!out.status.success());
    assert!(!dir.exists());
    Ok(())
}

#[test]
fn pool_add_refuses_an_agent_that_was_not_tried() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("factory");
    let made = spool().args(["init", dir.to_str().unwrap()]).output()?;
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let project = tmp.path().join("repo");
    fs::create_dir(&project)?;
    let out = spool()
        .args([
            "--pool",
            dir.join("pool.json").to_str().unwrap(),
            "pool",
            "--add",
            "cursor",
            "--project",
            project.to_str().unwrap(),
        ])
        .output()?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not tried yet"), "{err}");
    let pool: Value = serde_json::from_slice(&fs::read(dir.join("pool.json"))?)?;
    assert!(pool["resources"].get("cursor").is_none());
    Ok(())
}

#[test]
fn a_built_in_agent_is_not_added_with_agent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("repo");
    fs::create_dir(&project)?;
    let dir = tmp.path().join("factory");
    let out = spool()
        .args([
            "init",
            dir.to_str().unwrap(),
            "--agent",
            "claude",
            "--project",
            project.to_str().unwrap(),
        ])
        .output()?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("--connect"), "{err}");
    Ok(())
}

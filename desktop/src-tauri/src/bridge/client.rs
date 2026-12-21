//! Create a local-only recipient and display a private stdio configuration.
//! Never write to third-party settings or accept an executable from the UI.
use super::*;

fn selected(pool: &str, agent: &str) -> Result<()> {
    ensure!(
        pool.len() == 64
            && pool
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            && agent.len() <= 64
            && agent
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && !matches!(agent, "leader" | "operator")
            && !agent.starts_with("gb-"),
        "Invalid client selection"
    );
    identifier(agent)?;
    Ok(())
}

pub(super) fn add(
    pool: &str,
    revision: u64,
    agent: &str,
    provider: &str,
    call: impl FnOnce(&[&str]) -> Result<Value>,
) -> Result<Value> {
    selected(pool, agent)?;
    ensure!(revision > 0, "Review the team first");
    call(&[
        "team",
        "--expect-pool",
        pool,
        "add-client",
        "--id",
        agent,
        "--provider",
        identifier(provider)?,
        "--revision",
        &revision.to_string(),
    ])
}

pub(super) fn config(
    engine: &Path,
    path: &Path,
    pool: &str,
    agent: &str,
    contribute: bool,
    call: impl Fn(&[&str]) -> Result<Value>,
) -> Result<Value> {
    selected(pool, agent)?;
    let team = call(&["team", "--expect-pool", pool, "status"])?;
    ensure!(
        team["pool_sha256"] == pool
            && team["share_all"] == true
            && team["agents"].as_array().is_some_and(|members| members
                .iter()
                .any(|a| a["id"] == agent && a["channel"] == "mcp" && a["worker"].is_null())),
        "Choose a shared MCP member without a worker"
    );
    let mut args = vec!["mcp", "--agent", agent, "--expect-pool", pool];
    if contribute {
        args.push("--contribute");
    }
    let canonical = path.canonicalize()?;
    let mut expected = vec!["--pool", path_str(&canonical)?];
    expected.extend(args.iter().copied());
    args.push("--config");
    let row = call(&args)?;
    // Only the bundled binary, the exact pool and the requested grant belong
    // on the clipboard. Reject extra flags and unrelated server definitions.
    ensure!(
        row == json!({"mcpServers":{"spool-team":{"command":engine.canonicalize()?,"args":expected}}}),
        "Client configuration changed"
    );
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn server_entry_cannot_add_permissions_or_forward_environment() {
        let engine = std::env::current_exe().unwrap().canonicalize().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("pool.json");
        std::fs::write(&path, "{}").unwrap();
        let pool = "c".repeat(64);
        let team =
            json!({"pool_sha256":pool,"share_all":true,"agents":[{"id":"helper","channel":"mcp"}]});
        let read = json!({"mcpServers":{"spool-team":{"command":engine,"args":[
              "--pool",path,"mcp","--agent","helper","--expect-pool",pool]}}});
        let invoke = |result: &Value| {
            config(&engine, &path, &pool, "helper", false, |args| {
                if args[0] == "team" {
                    return Ok(team.clone());
                }
                assert_eq!(
                    args,
                    [
                        "mcp",
                        "--agent",
                        "helper",
                        "--expect-pool",
                        &pool,
                        "--config"
                    ]
                );
                Ok(result.clone())
            })
        };
        assert_eq!(invoke(&read).unwrap(), read);
        let mut changed = read.clone();
        changed["mcpServers"]["spool-team"]["args"]
            .as_array_mut()
            .unwrap()
            .push(json!("--contribute"));
        assert!(invoke(&changed).is_err());
        let mut extra = read;
        extra["mcpServers"]["spool-team"]["env"] = json!({});
        assert!(invoke(&extra).is_err());
        assert!(add(&pool, 1, "operator", "local", |_| unreachable!()).is_err());
        assert!(add(&pool, 0, "helper", "local", |_| unreachable!()).is_err());
        assert!(add(&pool, 1, "helper", "--live", |_| unreachable!()).is_err());
    }
}

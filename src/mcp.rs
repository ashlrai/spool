//! Launch the same stdio adapter shipped with the source distribution.
//! No client-controlled executable, script, transport or native subcommand.
use crate::{
    spec::{Pool, hash, read},
    team, transport,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio};

const SCRIPT: &str = concat!(
    "import sys\nif sys.version_info < (3, 9): sys.exit('Spool MCP requires Python 3.9 or later.')\n",
    include_str!("../adapters/team_mcp.py")
);

/// The adapter without its comments. Windows takes 32,767 letters for a whole command line,
/// and `adapters/test_team_mcp.py` checks that this leaves enough for the paths.
fn script() -> String {
    let code = |line: &&str| !line.trim_start().starts_with('#');
    SCRIPT.lines().filter(code).collect::<Vec<_>>().join("\n")
}

#[derive(clap::Args)]
pub struct Options {
    /// Bind exactly one shared, non-operator team member.
    #[arg(long)]
    agent: String,
    /// Restrict the server to this member's single reviewed proposal.
    #[arg(long)]
    proposal: Option<String>,
    /// Print a private mcpServers configuration and exit without starting Python.
    #[arg(long)]
    config: bool,
    /// Reviewed canonical pool digest, required to serve.
    #[arg(long, required_unless_present = "config")]
    expect_pool: Option<String>,
    /// Enable proposal submission, or local team writes in ordinary mode.
    #[arg(long)]
    contribute: bool,
    /// Include the structuredContent copy of tool results.
    #[arg(long)]
    structured: bool,
}

impl Options {
    fn flags(&self) -> impl Iterator<Item = &str> {
        [
            self.proposal.as_ref().map(|_| "--proposal"),
            self.proposal.as_deref(),
            self.contribute.then_some("--contribute"),
            self.structured.then_some("--structured"),
        ]
        .into_iter()
        .flatten()
    }
}

fn serve(exe: &Path, pool: &Path, scope: &str, opts: &Options) -> Result<Value> {
    let mut cmd = transport::isolated_python(&script())
        .context("install Python 3.9+ on PATH for Spool MCP")?;
    // -c contains only the compile-time adapter. The client's stdin and
    // stdout stay untouched, including EOF, notifications and cancellation.
    cmd.arg("--spool")
        .arg(exe)
        .arg("--pool")
        .arg(pool)
        .args(["--actor", &opts.agent, "--expect-pool", scope])
        .args(opts.flags())
        .current_dir(exe.parent().context("missing Spool directory")?)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Keep the client's process handle and signal handling attached to
        // the actual server. A successful exec never returns to CLI printing.
        Err(cmd.exec()).context("could not start the Spool MCP interpreter")
    }
    #[cfg(windows)]
    {
        transport::wait_stdio(cmd)?;
        Ok(Value::Null)
    }
}

pub fn run(path: &Path, opts: Options) -> Result<Value> {
    // Keep provider configuration and paths out of startup errors.
    let path = path
        .canonicalize()
        .ok()
        .filter(|p| p.is_file())
        .context("MCP requires a readable pool file")?;
    let pool = read::<Pool>(&path)
        .ok()
        .filter(|p| p.validate().is_ok())
        .context("invalid MCP pool")?;
    let scope = hash(&pool)?;
    ensure!(
        opts.expect_pool
            .as_ref()
            .map_or(opts.config, |s| s == &scope),
        "MCP pool changed. Review the team, rerun this command with --config and without --expect-pool, then give the client the new configuration"
    );
    let state = path
        .parent()
        .context("missing pool directory")?
        .join(".spool");
    team::validate_actor(&pool, &state, &opts.agent)?;
    if let Some(id) = &opts.proposal {
        team::proposal::validate_offer(&pool, &state, &opts.agent, id)?;
    }
    let exe = crate::upkeep::lasting(crate::upkeep::program()?.canonicalize()?);
    ensure!(
        exe.is_file() && exe.to_str().is_some(),
        "MCP needs a UTF-8 executable path"
    );
    let pool_name = path.to_str().context("MCP needs a UTF-8 pool path")?;
    if opts.config {
        let mut args = vec![
            "--pool",
            pool_name,
            "mcp",
            "--agent",
            &opts.agent,
            "--expect-pool",
            &scope,
        ];
        args.extend(opts.flags());
        let name = if opts.proposal.is_some() {
            "spool-proposal"
        } else {
            "spool-team"
        };
        return Ok(json!({"mcpServers":{(name):{"command":exe,"args":args}}}));
    }
    serve(&exe, &path, &scope, &opts)
}

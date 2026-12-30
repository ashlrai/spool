//! A working copy from the project's `.spool-workspace.json`. The adapter
//! shows the plan first and writes only with the hash of that preview.
use super::*;
use crate::transport::{self, PYTHON};
use std::process::Command;

const SCRIPT: &str = include_str!("../../adapters/project_workspace.py");

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(repo).args(args);
    let out = transport::run(command, b"", 10_000, 1 << 16)?;
    ensure!(out.success, "the project is not in a Git repository");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn report(args: &[String], timeout_ms: u64) -> Result<Value> {
    let mut command = Command::new(PYTHON);
    command.args(["-I", "-S", "-B", "-X", "utf8", "-c", SCRIPT]);
    command.args(args);
    let out = transport::run(command, b"", timeout_ms, 16 << 20)
        .context("Python 3.9 or later is required")?;
    let said: Value = transport::object(&out.stdout).context("the workspace could not be read")?;
    if said["status"] == "error" {
        let reason = said["reason"].as_str().unwrap_or("workspace_unavailable");
        bail!("the workspace was refused: {reason}");
    }
    if said["status"] == "failed" {
        bail!("the workspace setup failed");
    }
    ensure!(out.success, "the workspace could not be read");
    Ok(said)
}

/// Show the working copy, or make it when the preview hash is named.
pub(super) fn prepare(submission: &Submission) -> Result<Option<Value>> {
    let Some(dir) = &submission.workspace else {
        return Ok(None);
    };
    let id = submission.id.as_deref().context("missing ID")?;
    let mission = submission.mission.as_ref().context("missing mission")?;
    validate_id(id)?;
    ensure!(
        id.len() <= 63
            && id
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "the job ID is the workspace name, so it has to start with a letter or digit and take at most 63 characters"
    );
    let mission = find(mission)?;
    let parent = mission.parent().context("missing parent")?;
    let repo = git(parent, &["rev-parse", "--show-toplevel"])?;
    let commit = git(Path::new(&repo), &["rev-parse", "HEAD"])?;
    let repo = repo.as_str();
    let dir = dir
        .to_str()
        .context("expected a UTF-8 path for the workspace")?;
    let mut args = vec![
        repo.to_owned(),
        commit,
        "--name".into(),
        id.to_owned(),
        "--dir".into(),
        dir.into(),
    ];
    if let Some(expect) = &submission.expect_workspace {
        args.extend(["--submit".into(), "--expect".into(), expect.clone()]);
        report(&args, 910_000).map(Some)
    } else {
        report(&args, 30_000).map(Some)
    }
}

//! Whether one change that spans several repositories can land, and in which
//! order. The adapter only reads the repositories: nothing is added or merged.
use super::*;
use crate::transport::{self, PYTHON};
use std::process::Command;

const SCRIPT: &str = include_str!("../../adapters/repo_groups.py");

pub(super) fn plan(submission: &Submission) -> Result<Value> {
    let change = submission
        .group
        .as_ref()
        .context("missing change file")?
        .to_str()
        .context("expected a UTF-8 path to the change")?;
    let mut args = vec![change.to_owned()];
    if let Some(results) = &submission.results {
        args.push(
            results
                .to_str()
                .context("expected a UTF-8 path to the results")?
                .to_owned(),
        );
    }
    let mut command = Command::new(PYTHON);
    command.args(["-I", "-S", "-B", "-X", "utf8", "-c", SCRIPT]);
    command.args(&args);
    let out = transport::run(command, b"", 120_000, 16 << 20)
        .context("Python 3.9 or later is required")?;
    let said: Value = transport::object(&out.stdout).context("the change could not be read")?;
    if let Some(problems) = said["problems"].as_array().filter(|rows| !rows.is_empty()) {
        let first = problems[0].as_str().unwrap_or("the change cannot land");
        bail!("{first}");
    }
    ensure!(out.success, "the change could not be read");
    Ok(said)
}

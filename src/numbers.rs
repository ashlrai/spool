//! What a project can prove about itself, from its history and from what GitHub
//! shows to everybody. Nothing of this factory is in it.
use crate::{agents, queue::improve::Hub, show, transport};
use anyhow::{Context, Result, bail};
use serde_json::Value;

const SCRIPT: &str = include_str!("../adapters/public_numbers.py");

#[derive(clap::Args)]
pub struct Options {
    /// Write the numbers, a picture of them and the list of proven merges to the
    /// branch `numbers` on GitHub.
    #[arg(long)]
    publish: bool,
    /// The check that decides whether a change counts, in place of those that the
    /// project requires. Repeat it for more.
    #[arg(long, value_name = "NAME")]
    check: Vec<String>,
    /// Also count the projects on GitHub that have this topic.
    #[arg(long)]
    topic: Option<String>,
}

pub fn run(options: &Options) -> Result<Value> {
    // Python reads the script from its input: Windows takes no command line this long.
    let mut argv = vec![transport::PYTHON, "-I", "-S", "-B", "-X", "utf8", "-"];
    argv.extend(["--agents", agents::TABLE]);
    argv.extend(options.publish.then_some("--publish"));
    argv.extend(options.check.iter().flat_map(|name| ["--check", name]));
    argv.extend(options.topic.iter().flat_map(|name| ["--topic", name]));
    let child = Hub::command(&std::env::current_dir()?, &argv)?;
    let out = transport::run(child, SCRIPT.as_bytes(), 900_000, 16 << 20)
        .context("the numbers were not ready after 15 minutes")?;
    let report: Value =
        transport::object(&out.stdout).context("Python 3.9 or later is required")?;
    if let Some(error) = report["error"].as_str() {
        bail!("{error}");
    }
    Ok(report)
}

/// The curve is for programs.
pub fn text(report: &Value) -> String {
    let mut report = report.clone();
    report.as_object_mut().map(|all| all.remove("history"));
    show::text(&report)
}

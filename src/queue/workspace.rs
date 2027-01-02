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
    if !out.success {
        let why = crate::checks::unreadable(repo)?;
        bail!(why.unwrap_or_else(|| match args {
            [.., "HEAD"] => "commit your project first".into(),
            _ => "the project is not in a Git repository".into(),
        }));
    }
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
        let word = |key: &str| said[key].as_str().unwrap_or_default();
        let lines = |key: &str, most: usize, between: &str| {
            let lines = word(key).lines().filter(|line| !line.trim().is_empty());
            let mut lines: Vec<_> = lines.rev().take(most).map(show::line).collect();
            lines.reverse();
            lines.join(between)
        };
        let mut output = String::new();
        // Without the folder only its branch is there.
        let there = Path::new(word("dir")).exists();
        let why = if word("reason") == "setup_failed" {
            let last = lines("setup_output", 1, "");
            let mut how = match said["setup_code"].as_i64() {
                None => "could not run, or took longer than 15 minutes".into(),
                Some(code) => format!("ended with {code}"),
            };
            if !last.is_empty() {
                how += &format!(": {last}");
            }
            // The last line of some only says where they keep the whole story.
            let end = lines("setup_output", 20, "\n  ");
            if end != last {
                output = format!("\nThe end of what it said:\n  {end}");
            }
            format!("the setup of the working copy {how}")
        } else {
            // Git first says what was wrong, and in its last line only that it gave up.
            let last = lines("output", 3, " ");
            let how = if there { "finished" } else { "made" };
            format!(
                "the working copy was not {how}: {}",
                last.trim_end_matches('.')
            )
        };
        // Another try is refused as long as this one is there.
        let git = |words: &[&str]| show::command([&["git", "-C", &args[0]], words].concat());
        let mut away = vec![git(&["branch", "-D", word("branch")])];
        let (mut place, mut what) = (String::new(), "its branch");
        if there {
            away.insert(0, git(&["worktree", "remove", "--force", word("dir")]));
            (place, what) = (made(&said), "it");
        }
        bail!(
            "{why}. The job was not added.{place}{output}\nTo try again, take {what} away first:\n  {}",
            away.join("\n  ")
        );
    }
    ensure!(out.success, "the workspace could not be read");
    Ok(said)
}

/// What would be made and run, for a person who has to say whether it may.
pub(super) fn told(id: &str, shown: &Value) -> String {
    let words = |value: &Value| show::line(value.as_str().unwrap_or_default());
    let mut text = format!(
        "This working copy is not made yet, and {id} is not in the queue.\n\n  \
         folder  {}\n  branch  {}\n  commit  {}\n",
        words(&shown["dir"]),
        words(&shown["branch"]),
        words(&shown["commit"])
    );
    let setup = shown["setup"].as_array().into_iter().flatten();
    let setup = show::command(setup.filter_map(Value::as_str));
    if !setup.is_empty() {
        text += &format!("  runs    {setup}\n");
    }
    for copy in shown["copies"].as_array().into_iter().flatten() {
        let bytes = show::size(copy["bytes"].as_u64().unwrap_or(0));
        text += &format!("  copies  {}, {bytes}\n", words(&copy["path"]));
    }
    let hash = words(&shown["preview_sha256"]);
    text + &format!(
        "\nTo make it and add the job, give the same command again with\n  --expect-workspace {hash}\n"
    )
}

/// Where a working copy is, after it was made.
pub(super) fn made(copy: &Value) -> String {
    let words = |key: &str| show::line(copy[key].as_str().unwrap_or_default());
    format!(
        "\nThe working copy is in {}, on the branch {}.",
        words("dir"),
        words("branch")
    )
}

/// Show the working copy of the project in `root`, or make it when the preview hash is named.
/// The mission file can lie elsewhere, such as beside the pool.
pub(super) fn prepare(submission: &Submission, root: &Path) -> Result<Option<Value>> {
    let Some(dir) = &submission.workspace else {
        return Ok(None);
    };
    let id = submission.id.as_deref().context("missing ID")?;
    validate_id(id)?;
    ensure!(
        id.len() <= 63
            && id
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "the job ID is the workspace name, so it has to start with a letter or digit and take at most 63 characters"
    );
    let repo = git(root, &["rev-parse", "--show-toplevel"])?;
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

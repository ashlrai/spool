//! Answers to the jobs of another Spool. Each is a branch and a pull request of
//! its own, and that Spool merges it. So it only comes to the branch here with
//! everything else that was merged there.
use super::{
    Change, JOB, Round, State, issues,
    ship::{Hub, end, named, running},
};
use crate::{queue::tree::Tree, store::now};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_secs(120);
/// For so long that Spool leaves the job to whoever answered.
const WEEK: u64 = 7 * 86_400;

/// Hand in what was approved, and take in what became of it. What goes wrong is
/// tried again and never stops the loop. Returns true when something moved.
pub fn step(p: &mut Round, watch: &mut issues::Watch) -> Result<bool> {
    let mut all: Vec<_> = (0..p.progress.log.len()).collect();
    all.retain(|n| {
        let change = &p.progress.log[*n];
        change.angle == JOB && change.state == State::Landing
    });
    let Some(ship) = p.program.ship.clone() else {
        // Nobody looks at GitHub any more, so nothing waits for it.
        for n in all {
            p.progress.log[n].turn(State::Overtaken);
        }
        return Ok(false);
    };
    if all.is_empty() || watch.answers.is_some_and(|t| Instant::now() < t) {
        return Ok(false);
    }
    watch.answers = Some(Instant::now() + LOOK);
    let mut moved = false;
    for n in all {
        let mut change = p.progress.log[n].clone();
        let at = change.at;
        let number = change.issue.unwrap_or_default();
        // The number tells that Spool which job it is. It also keeps two others
        // from answering the same one.
        let tree = Tree {
            branch: format!("spool/spool-{number}"),
            ..p.tree.clone()
        };
        let over = number == 0 || watch.at > 0 && !watch.found.contains_key(&number);
        if let Err(error) = tend(p, &Hub::new(&ship, &tree), &mut change, over) {
            issues::note(&mut p.progress.tracker.why, &error);
        }
        moved |= change.at != at;
        p.progress.log[n] = change;
        p.save()?;
    }
    Ok(moved)
}

/// Move one of them on. `over` says that nobody wants it any more.
fn tend(p: &Round, hub: &Hub, change: &mut Change, over: bool) -> Result<()> {
    let Some(pull) = change.pull else {
        if over {
            change.turn(State::Overtaken);
            return Ok(());
        }
        return hand_in(p, hub, change);
    };
    let pull = pull.to_string();
    let what = "state,headRefOid,mergeCommit,mergeable,statusCheckRollup";
    let there = hub.hub(&["gh", "pr", "view", &pull, "--json", what], &[])?;
    let (state, why) = match there["state"].as_str() {
        Some("MERGED") => {
            change.commit = there["mergeCommit"]["oid"].as_str().map(str::to_owned);
            change.lines = p.accepted(change).ok().map(|(.., lines)| lines);
            change.turn(State::Landed);
            return Ok(());
        }
        Some("CLOSED") => (State::Refused, "It was closed on GitHub.".to_owned()),
        _ if over => (State::Overtaken, "Its job is over.".into()),
        _ if there["mergeable"] == "CONFLICTING" => (
            State::Overtaken,
            "Something else changed the same lines first.".into(),
        ),
        _ if now() >= change.at + WEEK => {
            let why = "Nobody merged it within a week.".into();
            (State::Refused, why)
        }
        _ => {
            let seen = hub.seen(&there)?;
            let bad = seen.bad();
            let runs = seen.checks.iter().any(|c| running(c));
            if bad.is_empty() || runs || !hub.over(change.at, &seen)? {
                return Ok(());
            }
            // It may have been bad luck.
            if !std::mem::replace(&mut change.again, true) && hub.repeat(&bad)? {
                return Ok(());
            }
            let (failed, log) = (named(bad[0]), end(&hub.said(bad[0]), 800));
            let why = format!("{failed} failed on GitHub with it. The log ends with: {log}");
            (State::Broke, why)
        }
    };
    if there["state"] == "OPEN" {
        let argv = ["gh", "pr", "close", &pull, "--delete-branch", "--comment"];
        hub.text(&[&argv[..], &[&why]].concat(), &[])?;
    }
    change.turn(state);
    change.why = Some(why);
    Ok(())
}

/// Put it on what the project is now, check that here like any other change,
/// and open a pull request with nothing else in it.
fn hand_in(p: &Round, hub: &Hub, change: &mut Change) -> Result<()> {
    hub.fetch_target()?;
    let there = p.tree.text(&["rev-parse", &hub.there()])?;
    let (patch, message, _) = p.accepted(change)?;
    let made = p.tree.aside(&there, &[(patch, message.clone())])?;
    let Some(commit) = made.into_iter().flatten().next() else {
        change.turn(State::Overtaken);
        return Ok(());
    };
    let failing = p.tree.broken(&commit, &there)?;
    if !failing.is_empty() {
        let failing = failing.join(", ");
        change.why = Some(format!("these checks failed with it: {failing}"));
        change.turn(State::Broke);
        return Ok(());
    }
    let (title, text) = message.split_once('\n').context("missing text")?;
    let job = change.issue.context("missing job")?;
    let body = format!("Closes #{job}\n\n{}", text.trim());
    change.pull = hub.alone(&commit, title, &body)?;
    change.again = false;
    change.turn(State::Landing);
    if change.pull.is_none() {
        change.why = Some("Somebody else answered it first.".into());
        change.turn(State::Refused);
    }
    Ok(())
}

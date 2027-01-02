//! One run for a person: what happened, in order, a line for each thing.
use super::{Kind, Step, Told, long, many};
use crate::{
    report::countdown,
    show::{width, wrapped},
    store::Record,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write};

/// What stands before each line: the time since the run began.
const AT: usize = 9;

/// The lines of one run. What only a program needs, as checksums and the state of
/// each account, is in the JSON.
pub(super) fn page(
    record: &Record,
    alive: bool,
    events: &[Value],
    told: &BTreeMap<usize, Vec<Told>>,
) -> String {
    let at = |event: &Value| event["at"].as_u64().unwrap_or(0);
    let first = events.first().map_or(0, at);
    let state = record.state(alive);
    let mut out = format!("{}: {state}, {}\n", record.id, many(record.units, "unit"));
    let mut line = |at: u64, text: &str| {
        let since = match at.saturating_sub(first) {
            0 => "0s".into(),
            seconds => countdown(seconds),
        };
        let text = wrapped(text, width().saturating_sub(AT).max(20));
        for (n, part) in text.lines().enumerate() {
            let since = if n == 0 { since.as_str() } else { "" };
            writeln!(out, "{since:AT$}{part}").unwrap();
        }
    };
    for event in events {
        // Its place in the record, which the steps of a call are kept by.
        let calls = event["seq"].as_u64().and_then(|n| told.get(&(n as usize)));
        for call in calls.into_iter().flatten() {
            line(at(event), &asked(call));
            for step in call.steps.iter().flatten() {
                line(at(event) + step.at / 1000, &format!("   {}", did(step)));
            }
            for (who, words) in [
                ("thinks", Some(&call.thought)),
                ("says", call.text.as_ref()),
            ] {
                for (n, words) in words.into_iter().flat_map(|w| w.lines()).enumerate() {
                    let who = if n == 0 {
                        format!("It {who}: ")
                    } else {
                        "".into()
                    };
                    line(at(event), &format!("   {who}{words}"));
                }
            }
        }
        if let Some(text) = says(event) {
            line(at(event), &text);
        }
    }
    out
}

fn asked(told: &Told) -> String {
    let call = &told.call;
    let to = match call.role.as_str() {
        "writer" => " to write".into(),
        "reader" => " to read".into(),
        "" => "".into(),
        role => format!(" as {role}"),
    };
    let mut text = format!("Asked {}{to}", call.worker);
    if call.step > 1 {
        write!(text, ", try {}", call.step).unwrap();
    }
    if let Some(uses) = &call.uses {
        write!(text, " ({uses})").unwrap();
    }
    text += match call.outcome {
        "working" => ". It works on it",
        "replied" => ". It answered",
        "quota" => ". Its limit was reached",
        "declined" => ". It did not take it",
        "rejected" => ". Its answer could not be used",
        "stopped" => ". It ended without an answer",
        _ => ". Nobody knows how it ended",
    };
    if let Some(ms) = call.elapsed_ms {
        write!(text, " after {}", long(ms)).unwrap();
    }
    if let Some(tokens) = call.bill.tokens {
        write!(text, " and {} tokens", crate::show::tokens(tokens)).unwrap();
    }
    if let Some(why) = &call.why {
        write!(text, ": {why}").unwrap();
    }
    text
}

fn did(step: &Step) -> String {
    let kind = json!(step.kind);
    let mut text = kind.as_str().unwrap_or_default().to_owned();
    text[..1].make_ascii_uppercase();
    if let Some(target) = &step.target {
        write!(text, " {target}").unwrap();
    }
    // A shorter one is over before anyone could care.
    if step.ms() >= 1000 {
        write!(text, ", {}", long(step.ms())).unwrap();
    }
    match (step.end, step.kind) {
        (None, _) => text += ", still at it",
        (_, Kind::Testing | Kind::Command) if step.failed => text += ", failed",
        _ if step.failed => text += ", did not work",
        _ if step.undone => text += ", taken back",
        _ => {}
    }
    text
}

/// What an event says beside the calls. None for one that only a program needs.
fn says(event: &Value) -> Option<String> {
    let detail = &event["detail"];
    let word = |key: &str| detail[key].as_str();
    let passed = detail["passed"] == true;
    let kind = event["event"].as_str().unwrap_or_default();
    Some(match kind {
        // The calls tell these, and a probe that failed has an event of its own.
        "dispatch" | "probe" | "joined" => return None,
        kind if crate::activity::outcome(kind).is_some() => return None,
        "plan" => match (word("action"), word("why")) {
            (Some(action), Some(why)) => format!("Chose {action}. {why}"),
            (action, _) => format!("Chose {}", action?),
        },
        "baseline" if passed => "The check passed before anything was changed".into(),
        "baseline" => "The check failed before anything was changed, as it should".into(),
        "check" => {
            let lines = |key: &str| detail[key].as_u64().unwrap_or(0);
            let changed = match (lines("added"), lines("removed")) {
                (0, 0) => "".into(),
                (added, 0) => format!(", with {} added", many(added, "line")),
                (0, removed) => format!(", with {} removed", many(removed, "line")),
                (added, removed) => {
                    format!(", with {} added and {removed} removed", many(added, "line"))
                }
            };
            let same = detail["changed"] == false;
            let how = if passed { "passed" } else { "failed" };
            match same && !passed {
                true if detail["sent_back"] == true => {
                    "Nothing new to check: it is the change that was sent back".into()
                }
                true => "Nothing new to check: it is a version that failed before".into(),
                false => {
                    let place = word("computer").map(|c| format!(" on {c}"));
                    format!("The check {how}{}{changed}", place.unwrap_or_default())
                }
            }
        }
        "handoff" => format!("Gave the job to {}", word("writer")?),
        "held" if word("reason") == Some("lost_calls") => {
            "Nobody is left to ask. It can go on when an agent answers again, or after a while"
                .into()
        }
        crate::store::RETRY if detail["found"] == true => "Its agent is there again".into(),
        crate::store::RETRY => "Somebody wants it tried again".into(),
        "worker_recovered" => "It goes on".into(),
        "unavailable" => {
            let names = detail["workers"].as_array().into_iter().flatten();
            let names: Vec<_> = names.filter_map(Value::as_str).collect();
            format!("Could not reach {}", names.join(", "))
        }
        "hands" => {
            let part = |key: &str| word(key).map(|w| format!(" {w}")).unwrap_or_default();
            let app = word("app")
                .map(|app| format!(" in {app}"))
                .unwrap_or_default();
            let failed = part("failed");
            let failed = if failed.is_empty() {
                failed
            } else {
                format!(":{failed}")
            };
            format!(
                "{} did{}{}{app}{failed}",
                word("worker")?,
                part("did"),
                part("control")
            )
        }
        // A newer Spool may tell more than this one knows.
        _ => {
            let mut text = kind.replace('_', " ");
            text.get_mut(..1)?.make_ascii_uppercase();
            if let Some(reason) = word("why").or(word("reason")) {
                write!(text, ": {}", reason.replace('_', " ")).unwrap();
            }
            text
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_change_that_nobody_checked_again_says_why() {
        let told = |more: Value| {
            let mut detail = json!({"step":1,"passed":false,"changed":false});
            let more = more.as_object().unwrap().clone();
            detail.as_object_mut().unwrap().extend(more);
            says(&json!({"event":"check","detail":detail})).unwrap()
        };
        assert!(told(json!({})).ends_with("a version that failed before"));
        // That one passed, and it was still not what the person wanted.
        assert!(told(json!({"sent_back":true})).ends_with("the change that was sent back"));
    }
}

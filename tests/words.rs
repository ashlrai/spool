//! Each reason a job waits has one phrase.
#[path = "../src/words/waiting.rs"]
mod waiting;

use waiting::{REQUESTS, WAITING, waiting as phrase};

#[test]
fn every_waiting_reason_has_its_phrase() {
    let all = [
        ("asked", "Its agent asked you something"),
        ("changes_do_not_fit", "Changes it needs do not fit"),
        ("checkpoint_mismatch", "Its checkpoint does not match"),
        ("checkpoint_requested", "You stopped the queue"),
        ("disk_full", "No space left on its computers"),
        ("execution_error", "The check itself broke"),
        ("input_changed", "A file it names changed"),
        ("interrupted", "The queue stopped in the middle"),
        ("lost_calls", "Calls to its agents broke off"),
        ("no_agent_allowed", "No agent that is on may do it"),
        ("no_eligible_route", "No route fits this job"),
        ("other_computer", "It waits for the other computer"),
        ("plan_unreadable", "Its plan cannot be read now"),
        ("pool_changed", "The pool changed since approval"),
        ("requires_original_mode", "It needs its first options"),
        ("run_conflict", "A saved run does not match it"),
        ("signed_out", "An agent is signed out"),
        ("unconfirmed_dispatch", "An agent call broke off"),
        ("waiting_for_capacity", "No account has room now"),
        ("waits_for_jobs", "It waits for other jobs"),
    ];
    assert_eq!(WAITING, all);
    for (code, said) in all {
        assert_eq!(phrase(code), Some(said));
    }
    assert_eq!(phrase("a_new_reason"), None);
}

/// The code that stands right after a waiting status, as in `Status::Held, "asked"`.
fn code(after: &str) -> Option<&str> {
    let after = match after.split_once("=> Some(") {
        // A match arm may have a condition before its arrow, but nothing longer.
        Some((condition, rest)) if condition.len() < 50 && !condition.contains(',') => rest,
        _ => {
            let after = after.strip_prefix(", ")?;
            after.strip_prefix("Some(").unwrap_or(after)
        }
    };
    let (code, rest) = after.strip_prefix('"')?.split_once('"')?;
    // A reason ends its call. `"abandoned" => ...` is the next arm of a match.
    rest.starts_with([',', ')']).then_some(code)
}

/// `spool team work` names a reason for each request that it leaves.
#[test]
fn every_reason_to_leave_a_request_has_a_phrase_that_fits_in_a_table() {
    let source = include_str!("../src/team/work.rs");
    let given = [
        "hold(\"",
        "Held(\"",
        "Some(\"",
        "hold_if(queue, \"",
        "=> \"",
    ];
    let named = |call| {
        source
            .split(call)
            .skip(1)
            .filter_map(|rest: &str| rest.split_once('"'))
    };
    let codes: std::collections::BTreeSet<_> = given
        .into_iter()
        .flat_map(named)
        // A pattern asks for a code and gives none.
        .filter(|(_, rest)| !rest.starts_with(") =>"))
        .map(|(code, _)| code)
        .filter(|code| {
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .collect();
    assert!(codes.len() >= 15, "{codes:?}");
    for code in codes {
        assert!(
            phrase(code).is_some(),
            "{code} has no phrase in src/words/waiting.rs"
        );
    }
    for (code, said) in REQUESTS {
        assert!(
            said.len() <= 35 && !WAITING.iter().any(|(known, _)| known == code),
            "{said}"
        );
    }
}

/// Fails when the queue gets a new reason to wait and nobody gave it a phrase.
#[test]
fn a_reason_in_the_queue_without_a_phrase_fails() {
    let sources = [
        include_str!("../src/queue.rs"),
        include_str!("../src/queue/work.rs"),
        include_str!("../src/queue/split.rs"),
        include_str!("../src/queue/advance/inbox.rs"),
    ];
    let mut found = std::collections::BTreeSet::new();
    for source in sources {
        let line = source.split_whitespace().collect::<Vec<_>>().join(" ");
        for status in ["Queued", "Blocked", "Paused", "Held", "Uncertain"] {
            let status = format!("Status::{status}");
            found.extend(
                line.split(&status)
                    .skip(1)
                    .filter_map(code)
                    .map(str::to_owned),
            );
        }
    }
    assert!(
        found.len() >= 8,
        "the queue writes its reasons another way: {found:?}"
    );
    for code in found {
        assert!(
            phrase(&code).is_some(),
            "{code} has no phrase in src/words/waiting.rs"
        );
    }
}

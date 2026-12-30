//! Why a job waits, in one phrase each. The command line says these, and other views
//! can use them too. `tests/words.rs` reads this file by itself, so it needs nothing else.

/// Each code a waiting job can have, and what to say for it.
pub(crate) const WAITING: &[(&str, &str)] = &[
    ("asked", "Its agent asked you something"),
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
    ("pool_changed", "The pool changed since approval"),
    ("requires_original_mode", "It needs its first options"),
    ("run_conflict", "A saved run does not match it"),
    ("signed_out", "An agent is signed out"),
    ("unconfirmed_dispatch", "An agent call broke off"),
    ("waiting_for_capacity", "No account has room now"),
];

/// The phrase for this code.
pub(crate) fn waiting(code: &str) -> Option<&'static str> {
    let of = WAITING.iter().find(|(known, _)| *known == code)?;
    Some(of.1)
}

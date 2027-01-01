//! Why a job or a request to the team waits, in one phrase each. The command line says these, and other views
//! can use them too. `tests/words.rs` reads this file by itself, so it needs nothing else.

/// Each code a waiting job can have, and what to say for it.
pub(crate) const WAITING: &[(&str, &str)] = &[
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

/// Each code `spool team work` gives a request that it leaves, and what to say for it.
pub(crate) const REQUESTS: &[(&str, &str)] = &[
    ("access_or_model", "Its worker may not answer this way"),
    ("admission_or_claim", "Nobody could take it now"),
    ("capacity", "Its account has no room now"),
    ("capacity_unreadable", "What is used cannot be read"),
    ("claimed", "Its answer already began"),
    ("delivery_pending", "Its answer is not in the inbox"),
    ("existing_turn", "Its answer began and stopped"),
    ("failed_turn", "Its answer failed"),
    ("invalid_state", "What was saved cannot be read"),
    ("mailbox_full", "The team has no room for answers"),
    ("mailbox_unreadable", "The requests cannot be read"),
    ("no_longer_pending", "Somebody marked it as done"),
    ("no_solo_action", "No route has its worker alone"),
    ("probe_required", "Its worker was never tried"),
    ("queue_receipt", "It is a job in the queue"),
    ("reply_conflict", "Another message has its answer's ID"),
    ("too_long", "Too long for its worker"),
    ("unsettled", "An agent call broke off"),
    ("unverified_receipt", "Its saved answer does not fit it"),
    ("worker_unavailable", "Its worker had to refuse another"),
];

/// The phrase for this code.
pub(crate) fn waiting(code: &str) -> Option<&'static str> {
    let mut all = WAITING.iter().chain(REQUESTS);
    let of = all.find(|(known, _)| *known == code)?;
    Some(of.1)
}

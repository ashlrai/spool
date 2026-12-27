use super::*;
use crate::store::Reservation;
use std::alloc::{GlobalAlloc, Layout, System};

struct OfferAllocator;

#[global_allocator]
static OFFER_ALLOCATOR: OfferAllocator = OfferAllocator;

thread_local! {
    static LARGE_ALLOCATIONS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

unsafe impl GlobalAlloc for OfferAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= 8193 {
            let _ = LARGE_ALLOCATIONS.try_with(|count| {
                if let Some(n) = count.get() {
                    count.set(Some(n + 1));
                }
            });
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn empty_browser_readings_do_not_allocate_large_heap_buffers() {
    LARGE_ALLOCATIONS.with(|count| count.set(Some(0)));
    for _ in 0..20 {
        assert!(capture(&b""[..]).is_err());
    }
    let allocated = LARGE_ALLOCATIONS.with(|count| {
        let allocated = count.get().unwrap();
        count.set(None);
        allocated
    });
    assert_eq!(allocated, 0);
}

#[test]
fn claude_read_failure_reports_only_fixed_child_exit_categories() {
    for (code, message) in [
        (
            41,
            "Claude reader reported missing Accessibility for its launcher. Allow the launcher in System Settings > Privacy & Security > Accessibility and retry.",
        ),
        (
            42,
            "Claude reader reported missing Chrome Automation for its launcher. Allow the launcher to control Google Chrome in System Settings > Privacy & Security > Automation and retry.",
        ),
        (
            43,
            "Claude reader reported Chrome was not running. Open Google Chrome and retry.",
        ),
        (
            44,
            "Claude reader skipped the background read: Chrome was active. Switch to another app and retry.",
        ),
        (
            45,
            "Claude reader reported no matching usage page. Open the Claude Usage dialog in Chrome and retry.",
        ),
        (
            46,
            "Claude reader could not confirm one complete usage panel. Reload the Claude Usage dialog in Chrome and retry.",
        ),
    ] {
        assert_eq!(claude_read_failure(Some(code), None), message);
        assert_eq!(
            claude_read_failure(Some(code), Some(9)),
            "No reliable Claude usage reading. The reader did not identify the cause; take a new reading."
        );
    }
    for code in [
        None,
        Some(0),
        Some(1),
        Some(40),
        Some(47),
        Some(255),
        Some(-1),
    ] {
        assert_eq!(
            claude_read_failure(code, None),
            "No reliable Claude usage reading. The reader did not identify the cause; take a new reading."
        );
    }
}

#[test]
fn an_unclassified_reader_failure_says_how_to_retry() {
    let error = swift_error(&["--reload"], Some(1), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert_eq!(
        why,
        "No reliable Claude usage reading. The reader did not identify the cause; take a new reading."
    );
}

#[test]
fn missing_chrome_automation_says_where_to_restore_access() {
    let error = swift_error(&["--reload"], Some(42), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(
        why.contains("Allow the launcher to control Google Chrome"),
        "{why}"
    );
    assert!(why.contains("Privacy & Security > Automation"), "{why}");
}

#[test]
fn a_missing_usage_page_says_what_to_open_before_retrying() {
    let error = swift_error(&["--reload"], Some(45), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(
        why.contains("Open the Claude Usage dialog in Chrome and retry."),
        "{why}"
    );
}

#[test]
fn an_incomplete_usage_panel_says_how_to_retry() {
    let error = swift_error(&["--reload"], Some(46), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(
        why.contains("Reload the Claude Usage dialog in Chrome and retry."),
        "{why}"
    );
}

#[test]
fn a_skipped_background_read_says_how_to_retry() {
    let error = swift_error(&["--behind", "--reload"], Some(44), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(why.contains("Switch to another app and retry."), "{why}");
}

#[test]
fn a_closed_chrome_read_says_to_open_chrome_and_retry() {
    let error = swift_error(&["--reload"], Some(43), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(why.contains("Open Google Chrome and retry."), "{why}");
}

#[test]
fn a_failed_reset_submission_keeps_the_accessibility_repair_instructions() {
    assert_eq!(
        swift_error(&["--redeem-free", "1200", "2000"], Some(41), None).to_string(),
        "Open the Claude Usage dialog in Chrome and check Accessibility access"
    );
    assert_eq!(
        swift_error(&["--reload"], Some(41), None).to_string(),
        "Claude reader reported missing Accessibility for its launcher. Allow the launcher in System Settings > Privacy & Security > Accessibility and retry."
    );
}

#[test]
fn unconfirmed_reset_submissions_ask_for_review_before_retrying() {
    for output in ["", "unexpected"] {
        assert_eq!(
            confirm_submission(Ok(output.as_bytes().to_vec()))
                .unwrap_err()
                .to_string(),
            "free reset submission was not confirmed; review the prior reset before retrying"
        );
    }
    assert_eq!(
        confirm_submission(Err(anyhow::anyhow!("reader closed")))
            .unwrap_err()
            .to_string(),
        "could not confirm free reset submission; review the prior reset before retrying"
    );
    assert!(confirm_submission(Ok(b"submitted\n".to_vec())).is_ok());
}

#[test]
fn reset_submission_errors_do_not_expose_transport_diagnostics() {
    let error =
        confirm_submission(Err(anyhow::anyhow!("private transport diagnostic"))).unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        "could not confirm free reset submission; review the prior reset before retrying"
    );
}

#[test]
fn an_unconfirmed_reset_submission_reports_the_accessibility_repair() {
    let failure = swift_error(&["--redeem-free", "1200", "2000"], Some(41), None);
    let error = confirm_submission(Err(failure)).unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        "could not confirm free reset submission; review the prior reset before retrying: Open the Claude Usage dialog in Chrome and check Accessibility access"
    );
}

#[test]
fn failed_reset_submissions_skip_read_classification() {
    SWIFT_CLASSIFICATIONS.with(|count| count.set(0));
    for _ in 0..20 {
        let error = swift_error(&["--redeem-free", "1200", "2000"], Some(41), None);
        assert_eq!(
            error.to_string(),
            "Open the Claude Usage dialog in Chrome and check Accessibility access"
        );
    }
    assert_eq!(SWIFT_CLASSIFICATIONS.with(|count| count.get()), 0);
}

#[test]
fn failed_reads_classify_arguments_once() {
    SWIFT_CLASSIFICATIONS.with(|count| count.set(0));
    for _ in 0..20 {
        let error = swift_error(&["--reload"], Some(41), None);
        assert!(error.downcast_ref::<ClaudeReadFailure>().is_some());
    }
    assert_eq!(SWIFT_CLASSIFICATIONS.with(|count| count.get()), 20);
}

#[test]
fn missing_accessibility_says_where_to_restore_access() {
    let error = swift_error(&["--reload"], Some(41), None);
    let why = missed_reason(&error, || panic!("do not probe again"));
    assert!(
        why.contains("Privacy & Security > Accessibility and retry"),
        "{why}"
    );
}

#[test]
fn the_saved_duet_failure_comes_from_the_reader_not_a_different_probe() {
    let dir = tempfile::tempdir().unwrap();
    for (i, code) in [
        Some(41),
        Some(42),
        Some(43),
        Some(44),
        Some(45),
        Some(46),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let expected = claude_read_failure(code, None);
        let error = swift_error(&["--open", "--reload"], code, None);
        assert_eq!(error.to_string(), expected);
        let why = missed_reason(&error, || {
            panic!("a second probe cannot identify this failure")
        });
        record_missed(dir.path(), 1_000 + i as u64 * VALID, why).unwrap();
        let saved = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
        assert_eq!(saved.why, expected);
    }
    let untyped = anyhow::anyhow!("unclassified transport diagnostic");
    assert_eq!(
        missed_reason(&untyped, || Some("A separate access check".into())),
        "A separate access check"
    );
    assert_eq!(
        missed_reason(&untyped, || None),
        "Spool did not find Claude's usage page in Google Chrome. Check offers in Usage opens it."
    );
    let redeem = swift_error(&["--redeem-free", "1200", "2000"], Some(41), None);
    assert!(redeem.downcast_ref::<ClaudeReadFailure>().is_none());
    assert_eq!(
        redeem.to_string(),
        "Open the Claude Usage dialog in Chrome and check Accessibility access"
    );
}

fn fixture() -> (Pool, Ledger, Panel) {
    let p:Pool=serde_json::from_value(json!({
        "version":1,"default":"solo",
        "windows":{
            "claude-week":{"kind":"observed","limit":100,"max_age_seconds":600},
            "claude-short":{"kind":"observed","limit":100,"max_age_seconds":600},
            "fable":{"kind":"observed","limit":100,"max_age_seconds":600},
            "duet-day":{"kind":"observed","limit":100,"max_age_seconds":600},
            "duet-week":{"kind":"observed","limit":100,"max_age_seconds":600}
        },
        "groups":{"claude":{"windows":[WEEK,"claude-short"],"billing":"subscription","limit":500,"slots":2}},
        "resources":{"writer":{"group":"claude","command":["writer"],"context_bytes":5000,"units":3,"windows":["fable"]}},
        "actions":{"solo":{"writer":"writer"}},
        "collectors":{"claude":{"command":["read"],"windows":[WEEK,"claude-short","fable"]}}
    })).unwrap();
    p.validate().unwrap();
    let mut l = Ledger::default();
    for (id, bps, end) in [
        (WEEK, 2000, 12000),
        ("fable", 8000, 11000),
        ("claude-short", 4000, 5000),
    ] {
        l.usage.observe(&p, id, bps, end, 100, 100).unwrap();
    }
    let view = Panel {
        version: 1,
        observed_at: 100,
        remaining_bps: 2000,
        reset_at: 12000,
        boost_until: Some(30000),
        weekly_expires_at: Some(1200),
        holiday_weekly: true,
        duet: Map::from([
            (
                "duet-day".into(),
                Reading {
                    remaining_bps: 6300,
                    reset_at: 9000,
                },
            ),
            (
                "duet-week".into(),
                Reading {
                    remaining_bps: 7200,
                    reset_at: 14000,
                },
            ),
        ]),
    };
    (p, l, view)
}

fn decide(pool: &Pool, l: &mut Ledger, p: &Panel, at: u64, native: bool) -> Result<Evidence> {
    Ok(super::decide(pool, &hash(pool)?, l, p, at, native, tracks_duet(pool))?.0)
}

fn claimed() -> (Pool, Ledger) {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    for (id, bps, end) in [("fable", 8000, 11000), ("claude-short", 4000, 5000)] {
        l.usage.observe(&p, id, bps, end, 131, 131).unwrap();
    }
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "ready");
    let d = tempfile::tempdir().unwrap();
    assert_eq!(
        reserve(&l, d.path(), &view, &mut e, 131).unwrap(),
        Some(1200)
    );
    e.claim.as_mut().unwrap().status = "submitted".into();
    l.claude_offer = Some(e);
    (p, l)
}

fn poll(p: &Pool, l: &mut Ledger, id: &str, bps: u16, at: u64) -> u64 {
    let end = l.balances(p, at)[id]["reset_at"].as_u64().unwrap();
    l.usage.observe(p, id, bps, end, at, at).unwrap();
    l.balances(p, at)[id]["remaining"].as_u64().unwrap()
}

#[test]
fn promotion_only_changes_priority_and_duet_stays_independent() {
    let (p, mut l, view) = fixture();
    let e = decide(&p, &mut l, &view, 100, false).unwrap();
    assert_eq!(e.state(100), "available");
    assert!(e.duet);
    assert_eq!(e.deadline(&p, WEEK, 100), Some(1200));
    assert_eq!(e.deadline(&p, "fable", 100), Some(1200));
    assert_eq!(e.deadline(&p, "duet-day", 100), None);
    assert_eq!(e.deadline(&p, WEEK, 100 + VALID), None);
    l.claude_offer = Some(e);
    let rows = l.balances(&p, 100);
    assert_eq!(rows[WEEK]["remaining"], 20);
    assert_eq!(rows["duet-day"]["remaining"], 63);
    assert_eq!(rows["duet-week"]["remaining"], 72);
    assert_eq!(rows["claude-short"]["remaining"], 40);
    let mut mismatch = view.clone();
    mismatch.remaining_bps = 0;
    mismatch.duet.get_mut("duet-day").unwrap().remaining_bps = 10000;
    let ignored = decide(&p, &mut l, &mismatch, 100, true).unwrap();
    assert_eq!(ignored.state(100), "unmatched");
    assert!(!ignored.duet);
    assert_eq!(ignored.deadline(&p, WEEK, 100), None);
    assert_eq!(l.balances(&p, 100)["duet-day"]["remaining"], 63);
}

#[test]
fn timing_avoids_wasting_a_natural_refill_and_avoids_full_or_expired_balances() {
    let (_, _, mut v) = fixture();
    assert!(v.due(100));
    v.weekly_expires_at = Some(5000);
    assert!(!v.due(1399));
    // From one hour before its end.
    assert!(v.due(1400));
    v.remaining_bps = 0;
    assert!(v.due(100));
    v.reset_at = 350;
    assert!(!v.due(100));
    v.weekly_expires_at = Some(200);
    assert!(v.due(100));
    v.remaining_bps = 10000;
    assert!(!v.due(100));
    v.remaining_bps = 0;
    assert!(!v.due(175));
    assert!(!v.valid(201));
    v.observed_at = 100;
    v.reset_at = 12000;
    v.duet.remove("duet-week");
    assert!(v.valid(100));
}

#[test]
fn claim_requires_two_native_samples_idle_ledger_and_no_earlier_intent() {
    let (p, mut l, mut v) = fixture();
    let d = tempfile::tempdir().unwrap();
    let mut e = decide(&p, &mut l, &v, 100, true).unwrap();
    assert_eq!(e.state(100), "confirming");
    assert!(reserve(&l, d.path(), &v, &mut e, 100).unwrap().is_none());
    l.claude_offer = Some(e);
    v.observed_at = 129;
    assert_eq!(
        decide(&p, &mut l, &v, 129, true).unwrap().state(129),
        "confirming"
    );
    v.observed_at = 131;
    assert_eq!(
        decide(&p, &mut l, &v, 131, false).unwrap().state(131),
        "available"
    );
    l.pending.insert(
        "in-flight".into(),
        Reservation {
            role: "writer".into(),
            groups: vec!["claude".into()],
            total_units: 3,
            until: None,
            first: false,
            step: 1,
        },
    );
    assert_eq!(
        decide(&p, &mut l, &v, 131, true).unwrap().state(131),
        "available"
    );
    l.pending.clear();
    let mut ready = decide(&p, &mut l, &v, 131, true).unwrap();
    let mut interrupted = ready.clone();
    assert_eq!(
        reserve(&l, d.path(), &v, &mut ready, 131).unwrap(),
        Some(1200)
    );
    let bytes = fs::read(receipt(d.path(), 1200)).unwrap();
    assert_eq!(ready.state(131), "unconfirmed");
    assert_eq!(ready.hold("claude", 132), Some(221));
    assert_eq!(ready.hold("other", 132), None);
    assert_eq!(ready.hold("claude", 221), None);
    assert_eq!(
        reserve(&l, d.path(), &v, &mut interrupted, 132).unwrap(),
        None
    );
    assert_eq!(interrupted.state(132), "review");
    assert_eq!(fs::read(receipt(d.path(), 1200)).unwrap(), bytes);
}

#[test]
fn a_change_in_boost_expiry_starts_reset_confirmation_over() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    view.boost_until = Some(31000);
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "confirming");
    assert_eq!(e.ready_since, Some(131));
}

#[test]
fn a_change_in_holiday_scope_starts_reset_confirmation_over() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "confirming");
    assert_eq!(e.ready_since, Some(131));
}

#[test]
fn a_delayed_reading_before_the_final_hour_cannot_start_confirmation() {
    let (p, mut l, mut view) = fixture();
    view.weekly_expires_at = Some(100 + FINAL_WINDOW + 1);
    let e = decide(&p, &mut l, &view, 130, true).unwrap();
    assert_eq!(e.ready_since, None);
    l.claude_offer = Some(e);

    view.observed_at = 130;
    let next = decide(&p, &mut l, &view, 130, true).unwrap();
    assert_eq!(next.ready_since, Some(130));
    assert_eq!(next.state(130), "confirming");
}

#[test]
fn a_lower_second_reading_starts_reset_confirmation_over() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    view.remaining_bps = 1900;
    l.usage.observe(&p, WEEK, 1900, 12000, 131, 131).unwrap();
    let e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "confirming");
    assert_eq!(e.ready_since, Some(131));
}

#[test]
fn a_claimed_reset_counts_once_two_readings_agree() {
    let (p, mut l) = claimed();
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 135), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 9800, 160), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 9900, 165), 99);
    assert_eq!(poll(&p, &mut l, "fable", 10000, 215), 80);
    assert_eq!(poll(&p, &mut l, "fable", 9900, 245), 99);
    assert_eq!(poll(&p, &mut l, "claude-short", 9900, 250), 40);
    assert_eq!(poll(&p, &mut l, "claude-short", 10000, 280), 100);
}

#[test]
fn changed_pool_does_not_present_a_claimed_offer_as_fresh() {
    let (mut p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    p.groups.get_mut("claude").unwrap().limit += 1;
    view.observed_at = 140;
    let e = decide(&p, &mut l, &view, 140, true).unwrap();
    assert_eq!(e.state(140), "review");
    assert!(!e.unspent());
    assert_eq!(e.hold("claude", 140), Some(221));
    l.claude_offer = Some(e);
}

#[test]
fn changed_pool_does_not_reopen_an_already_observed_claim() {
    let (mut p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    view.observed_at = 140;
    view.remaining_bps = 10000;
    view.weekly_expires_at = None;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 10000, 12000, 140, 140).unwrap();
    let observed = decide(&p, &mut l, &view, 140, true).unwrap();
    assert_eq!(observed.state(140), "observed");
    assert_eq!(observed.hold("claude", 140), None);
    l.claude_offer = Some(observed);

    p.groups.get_mut("claude").unwrap().limit += 1;
    view.observed_at = 150;
    l.usage.observe(&p, WEEK, 10000, 12000, 150, 150).unwrap();
    let after = decide(&p, &mut l, &view, 150, true).unwrap();
    assert_eq!(after.state(150), "observed");
    assert_eq!(after.hold("claude", 150), None);
}

#[test]
fn a_claimed_offer_stays_spent_after_its_week_renews() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    let claim = l.claude_offer.as_mut().unwrap().claim.as_mut().unwrap();
    claim.reset_at = 150;
    view.observed_at = 160;
    l.usage.observe(&p, WEEK, 2000, 12000, 160, 160).unwrap();
    let mut e = decide(&p, &mut l, &view, 160, true).unwrap();
    assert!(e.matched);
    assert!(!e.unspent());
    assert_eq!(e.state(160), "submitted");
    let d = tempfile::tempdir().unwrap();
    assert_eq!(reserve(&l, d.path(), &view, &mut e, 160).unwrap(), None);
    assert_eq!(e.claim.as_ref().unwrap().requested_at, 131);
    assert_eq!(e.hold("claude", 221), None);
    assert_eq!(e.state(1200), "stale");
}

#[test]
fn an_old_reading_says_its_age_and_asks_for_a_new_one() {
    let (p, mut l, view) = fixture();
    assert!(decide(&p, &mut l, &view, 130, true).is_ok());
    let error = decide(&p, &mut l, &view, 131, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading is 31 seconds old (limit 30); take a new reading"
    );
}

#[test]
fn what_keeps_duet_from_being_read_is_remembered() {
    let (p, mut l, view) = fixture();
    let mut why = |change: &dyn Fn(&mut Panel), current| {
        let mut view = view.clone();
        change(&mut view);
        let e = decide(&p, &mut l, &view, 100, true).unwrap();
        (e.duet, unread(&view, &e, 100, current))
    };
    assert!(why(&|_| (), true).0);
    for (change, current, part) in [
        (&|v: &mut Panel| v.duet.clear(), true, "shows no numbers"),
        (&|v| v.duet.clear(), false, "shows no numbers"),
        (&|v| v.remaining_bps = 1000, true, "different numbers"),
        (
            &|v| v.remaining_bps = 1000,
            false,
            "Claude Code did not say",
        ),
        (
            &|v| v.duet.get_mut("duet-day").unwrap().reset_at = 8000,
            true,
            "do not fit",
        ),
    ] as [(&dyn Fn(&mut Panel), _, _); 5]
    {
        let (read, said) = why(change, current);
        assert!(!read && said.contains(part), "{said}");
    }

    // Unit tests run without the tools that read the page.
    let dir = tempfile::tempdir().unwrap();
    let look = |pool: &Pool| {
        let options = Options {
            refresh: true,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        };
        assert!(run(pool, dir.path(), options).is_err());
        Ledger::load(dir.path()).unwrap().claude_page
    };
    let mut other = p.clone();
    other.windows.remove("duet-day");
    assert!(look(&other).is_none());
    let said = look(&p).unwrap().why;
    let part = if cfg!(target_os = "macos") {
        "xcode-select --install"
    } else {
        "Chrome extension"
    };
    assert!(said.contains(part), "{said}");
}

#[test]
fn a_missing_claude_code_balance_says_how_to_retry() {
    let (p, _, view) = fixture();
    let mut l = Ledger::default();
    let key = hash(&p).unwrap();
    let (e, current) = super::decide(&p, &key, &mut l, &view, 100, true, tracks_duet(&p)).unwrap();
    assert!(!e.matched);
    assert!(!current);
    assert_eq!(
        unread(&view, &e, 100, current),
        "Claude Code did not say how much of the plan is left. Spool only takes Duet's numbers when both agree. Check that Claude Code is signed in, then take new readings."
    );
}

#[test]
fn mismatched_claude_balances_say_how_to_retry() {
    let (p, mut l, mut view) = fixture();
    view.remaining_bps = 1000;
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(!e.matched);
    assert_eq!(
        unread(&view, &e, 100, true),
        "The usage page and Claude Code show different numbers. Check that both use the same account, then take new readings."
    );
}

#[test]
fn a_page_without_duet_numbers_says_how_to_retry() {
    let (p, mut l, mut view) = fixture();
    view.duet.clear();
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert!(!e.duet);
    assert_eq!(
        unread(&view, &e, 100, true),
        "Claude's usage page shows no numbers for Duet. Check that this account has Duet, then take new readings."
    );
}

#[test]
fn invalid_duet_values_are_not_reported_as_conflicting_with_previous_numbers() {
    let (p, mut l, mut view) = fixture();
    view.duet.get_mut("duet-day").unwrap().reset_at = 100;
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert!(!e.duet);
    assert_eq!(
        unread(&view, &e, 100, true),
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    );
}

#[test]
fn an_incomplete_expired_duet_reading_reports_invalid_values() {
    let (p, mut l, mut view) = fixture();
    view.duet.remove("duet-week");
    view.duet.get_mut("duet-day").unwrap().reset_at = 100;
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(!e.duet);
    assert_eq!(
        unread(&view, &e, 100, true),
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    );
}

#[test]
fn an_incomplete_duet_reading_with_a_distant_reset_reports_invalid_values() {
    let (p, mut l, mut view) = fixture();
    view.duet.remove("duet-week");
    view.duet.get_mut("duet-day").unwrap().reset_at = 100 + 86_401;
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(!e.duet);
    assert_eq!(
        unread(&view, &e, 100, true),
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    );
}

#[test]
fn a_free_reset_is_shown_until_it_is_used_or_ends() {
    let (p, mut l, view) = fixture();
    let mut e = decide(&p, &mut l, &view, 100, true).unwrap();
    let sha = hash(&p).unwrap();
    let shown = Some(json!({"use_by":1200,"read_at":100}));
    assert_eq!(e.free_reset(&sha, 99), None);
    assert_eq!(e.free_reset(&sha, 100), shown);
    assert_eq!(e.free_reset(&sha, 100 + VALID - 1), shown);
    assert_eq!(e.free_reset(&sha, 100 + VALID), None);
    assert_eq!(e.free_reset(&sha, 1199), None);
    assert_eq!(e.free_reset(&sha, 1200), None);
    assert_eq!(e.free_reset("another", 100), None);
    let mut renewed = e.clone();
    renewed.reset_at = 150;
    assert_eq!(renewed.free_reset(&sha, 149), shown);
    assert_eq!(renewed.free_reset(&sha, 150), None);
    l.claude_offer = Some(e.clone());
    let usage = meter::snapshot(&p, &l, 100, Map::new()).unwrap();
    let list = crate::holdings::list(
        &p,
        &l,
        &usage,
        &Default::default(),
        &Value::Null,
        &|_| true,
        &Value::Null,
    );
    let rows = list.as_array().unwrap();
    let with: Vec<_> = rows.iter().filter(|a| !a["free_reset"].is_null()).collect();
    assert_eq!(with.len(), 1);
    assert_eq!(with[0]["name"], "Claude subscription");
    let (_, spent) = claimed();
    e = spent.claude_offer.unwrap();
    assert_eq!(e.free_reset(&sha, 131), None);
}

#[test]
fn a_full_weekly_balance_does_not_report_a_free_reset() {
    let (p, mut l, mut view) = fixture();
    view.remaining_bps = 10000;
    l.usage.observe(&p, WEEK, 10000, 12000, 100, 100).unwrap();
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert!(!view.due(100));
    assert_eq!(e.free_reset(&hash(&p).unwrap(), 100), None);
}

#[test]
fn a_full_week_without_a_boost_does_not_show_a_reset() {
    let (p, mut l, mut view) = fixture();
    view.remaining_bps = 10000;
    view.boost_until = None;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 10000, 12000, 100, 100).unwrap();
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert_eq!(e.state(100), "none");
    let more = text(&json!({"as_of":100,"state":"unknown","offer":null,"more":[]}));
    assert_eq!(
        text(&json!({"as_of":100,"state":e.state(100),"offer":e,"more":[]})),
        more
    );
}

#[test]
fn a_reader_that_closes_early_is_not_called_malformed() {
    for input in ["", "\n"] {
        assert_eq!(
            capture(input.as_bytes()).unwrap_err().to_string(),
            "browser reader closed without a reading; run it again"
        );
    }
    assert_eq!(
        capture(&b"{\"version\":1,"[..]).unwrap_err().to_string(),
        "invalid browser offer reading; run the browser reader again"
    );
}

#[test]
fn an_excessive_claude_balance_says_what_limit_it_exceeded() {
    let (p, mut l, mut view) = fixture();
    view.remaining_bps = 10_001;
    let error = decide(&p, &mut l, &view, 100, false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading has 10001 basis points remaining (limit 10000); take a new reading"
    );
}

#[test]
fn an_expired_value_in_a_reading_asks_for_a_new_one() {
    let (p, mut l, mut view) = fixture();
    view.reset_at = 100;
    let error = decide(&p, &mut l, &view, 100, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading has an expired or invalid value; take a new reading"
    );
}

#[test]
fn a_full_browser_reading_needs_only_two_reads() {
    struct Counted<'a> {
        bytes: &'a [u8],
        calls: &'a std::cell::Cell<usize>,
    }
    impl std::io::Read for Counted<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.calls.set(self.calls.get() + 1);
            let len = buf.len().min(self.bytes.len());
            buf[..len].copy_from_slice(&self.bytes[..len]);
            self.bytes = &self.bytes[len..];
            Ok(len)
        }
    }
    let (_, _, view) = fixture();
    let mut bytes = serde_json::to_vec(&view).unwrap();
    bytes.resize(8192, b' ');
    let calls = std::cell::Cell::new(0);
    let reading = capture(Counted {
        bytes: &bytes,
        calls: &calls,
    })
    .unwrap();
    assert_eq!(reading.observed_at, view.observed_at);
    assert_eq!(calls.get(), 2);
}

#[test]
fn an_unreadable_browser_reading_says_it_could_not_be_read() {
    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "private browser diagnostic",
            ))
        }
    }
    let error = capture(Broken).unwrap_err();
    assert_eq!(
        format!("{error:#}"),
        "browser reader output could not be read; run it again"
    );
}

#[test]
fn an_oversized_browser_reading_says_it_exceeded_the_size_limit() {
    let oversized = vec![b'x'; 8193];
    assert_eq!(
        capture(&oversized[..]).unwrap_err().to_string(),
        "browser reader output exceeds 8192 bytes; check the browser reader and run it again"
    );
}

#[test]
fn oversized_blank_browser_output_still_reports_the_size_limit() {
    let oversized = vec![b' '; 8193];
    assert_eq!(
        capture(&oversized[..]).unwrap_err().to_string(),
        "browser reader output exceeds 8192 bytes; check the browser reader and run it again"
    );
}

#[test]
fn oversized_browser_output_says_how_to_retry() {
    let oversized = vec![b'x'; 8193];
    let error = capture(&oversized[..]).unwrap_err().to_string();
    assert!(
        error.contains("check the browser reader and run it again"),
        "{error}"
    );
}

#[test]
fn expired_weekly_does_not_hide_an_active_boost() {
    let (p, mut l, mut view) = fixture();
    view.weekly_expires_at = Some(500);
    let e = decide(&p, &mut l, &view, 100, false).unwrap();
    assert_eq!(e.deadline(&p, WEEK, 501), Some(30000));
    assert_eq!(e.state(501), "boost");
}

#[test]
fn the_report_for_a_person_shows_a_reset_only_if_there_is_one() {
    let more = text(&json!({"as_of":100,"state":"unknown","offer":null,"more":[]}));
    for (end, at, state) in [
        (None, 100, "none"),
        (Some(500), 501, "expired"),
        (Some(1200), 100 + VALID, "stale"),
        (Some(1200), 100, "available"),
    ] {
        let (p, mut l, mut view) = fixture();
        view.weekly_expires_at = end;
        view.boost_until = None;
        view.holiday_weekly = false;
        let e = decide(&p, &mut l, &view, 100, false).unwrap();
        assert_eq!(e.state(at), state);
        let said = text(&json!({"as_of":100,"state":state,"offer":e,"more":[]}));
        assert_eq!(said == more, state != "available", "{state}: {said}");
    }
}

#[test]
fn an_unmatched_reading_without_an_offer_is_not_shown_to_a_person() {
    let more = text(&json!({"as_of":100,"state":"unknown","offer":null,"more":[]}));
    for end in [None, Some(1200)] {
        let (p, mut l, mut view) = fixture();
        view.remaining_bps = 1000;
        view.weekly_expires_at = end;
        view.boost_until = None;
        view.holiday_weekly = false;
        let e = decide(&p, &mut l, &view, 100, true).unwrap();
        assert_eq!(e.state(100), "unmatched");
        let said = text(&json!({"as_of":100,"state":e.state(100),"offer":e,"more":[]}));
        assert_eq!(said == more, end.is_none(), "{said}");
    }
}

#[test]
fn an_unmatched_reading_is_not_shown_once_its_offers_have_ended() {
    for (weekly, boost) in [(Some(500), None), (None, Some(500))] {
        let (p, mut l, mut view) = fixture();
        view.remaining_bps = 1000;
        view.weekly_expires_at = weekly;
        view.boost_until = boost;
        view.holiday_weekly = false;
        let e = decide(&p, &mut l, &view, 100, true).unwrap();
        for at in [499, 500] {
            assert_eq!(e.state(at), "unmatched");
            let more = text(&json!({"as_of":at,"state":"unknown","offer":null,"more":[]}));
            let said = text(&json!({"as_of":at,"state":e.state(at),"offer":e,"more":[]}));
            assert_eq!(said == more, at == 500, "{at}: {said}");
        }
    }
}

#[test]
fn a_reading_is_stale_once_its_week_has_reset() {
    let (p, mut l, view) = fixture();
    let mut e = decide(&p, &mut l, &view, 100, false).unwrap();
    e.reset_at = 150;
    assert_eq!(e.state(149), "available");
    assert_eq!(e.deadline(&p, WEEK, 149), Some(1200));
    assert_eq!(e.state(150), "stale");
    assert_eq!(e.deadline(&p, WEEK, 150), None);
}

#[test]
fn a_reading_from_a_fast_clock_does_not_block_later_readings() {
    let (p, mut l, mut view) = fixture();
    let mut ahead = decide(&p, &mut l, &view, 100, true).unwrap();
    ahead.observed_at = 5000;
    ahead.ready_since = Some(50);
    ahead.claim = Some(Claim {
        requested_at: 40,
        expires_at: 900,
        reset_at: 12000,
        prior_bps: 2000,
        status: "unconfirmed".into(),
    });
    l.claude_offer = Some(ahead);
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert_eq!(e.observed_at, 100);
    assert_eq!(e.ready_since, Some(100));
    assert_eq!(e.state(100), "confirming");
    assert_eq!(e.claim.as_ref().unwrap().expires_at, 900);
    l.claude_offer = Some(e);
    view.observed_at = 90;
    assert!(decide(&p, &mut l, &view, 100, true).is_err());
}

#[test]
fn an_unconfirmed_claim_cannot_be_promoted_to_observed_by_a_reading() {
    let (p, mut l) = claimed();
    l.claude_offer
        .as_mut()
        .unwrap()
        .claim
        .as_mut()
        .unwrap()
        .status = "unconfirmed".into();
    let (_, _, mut view) = fixture();
    view.observed_at = 140;
    view.remaining_bps = 10000;
    view.weekly_expires_at = None;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 10000, 12000, 140, 140).unwrap();
    let e = decide(&p, &mut l, &view, 140, false).unwrap();
    assert_eq!(e.state(140), "unconfirmed");
    assert_eq!(e.hold("claude", 140), Some(221));
    l.claude_offer = Some(e);
    // What the account says counts by itself, once it said so twice.
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 145), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 175), 100);
    assert_eq!(l.claude_offer.unwrap().state(175), "unconfirmed");
}

#[test]
fn a_ready_offer_is_no_longer_ready_in_its_final_25_seconds() {
    let (p, mut l, mut view) = fixture();
    view.weekly_expires_at = Some(200);
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(174), "ready");
    assert_eq!(e.state(175), "available");
}

#[test]
fn a_ready_offer_is_no_longer_ready_within_5_minutes_of_a_natural_reset() {
    let (p, _, mut view) = fixture();
    let mut l = Ledger::default();
    view.reset_at = 500;
    l.usage.observe(&p, WEEK, 2000, 500, 100, 100).unwrap();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 500, 131, 131).unwrap();
    let e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(199), "ready");
    assert_eq!(e.state(200), "available");
}

#[test]
fn an_unmatched_reading_does_not_report_a_free_reset() {
    let (p, mut l, mut view) = fixture();
    view.remaining_bps = 0;
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert_eq!(e.state(100), "unmatched");
    assert_eq!(e.free_reset(&hash(&p).unwrap(), 100), None);
}

#[test]
fn a_changed_pool_still_rejects_an_out_of_order_reading() {
    let (mut p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    p.groups.get_mut("claude").unwrap().limit += 1;
    view.observed_at = 90;
    let error = decide(&p, &mut l, &view, 100, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading is older than the last saved one; take a new reading"
    );
}

#[test]
fn an_out_of_order_reading_explains_what_happened_and_what_to_do() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 90;
    let error = decide(&p, &mut l, &view, 100, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading is older than the last saved one; take a new reading"
    );
}

#[test]
fn an_interrupted_reservation_does_not_start_its_hold_over() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let ready = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let mut first = ready.clone();
    assert_eq!(
        reserve(&l, d.path(), &view, &mut first, 131).unwrap(),
        Some(1200)
    );

    // The receipt was saved, but the ledger was not.
    for (at, hold) in [(200, Some(221)), (231, None)] {
        let mut again = ready.clone();
        assert_eq!(again.state(at), "ready");
        assert_eq!(reserve(&l, d.path(), &view, &mut again, at).unwrap(), None);
        assert_eq!(again.state(at), "review");
        assert!(!again.unspent());
        assert_eq!(again.hold("claude", at), hold);
    }
}

#[test]
fn repeated_reservations_do_not_scan_receipts_again() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let ready = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();

    RECEIPT_SCANS.with(|count| count.set(0));
    let mut first = ready.clone();
    assert_eq!(
        reserve(&l, d.path(), &view, &mut first, 131).unwrap(),
        Some(1200)
    );
    for _ in 0..20 {
        let mut repeated = ready.clone();
        assert_eq!(
            reserve(&l, d.path(), &view, &mut repeated, 131).unwrap(),
            None
        );
        assert_eq!(repeated.state(131), "review");
    }
    assert_eq!(RECEIPT_SCANS.with(|count| count.get()), 1);
}

#[test]
fn reserve_prunes_expired_receipts_and_keeps_recent_ones() {
    let (p, _, mut v) = fixture();
    v.duet.clear();
    let d = tempfile::tempdir().unwrap();
    let mut claim = |at: u64| {
        let mut l = Ledger::default();
        v.observed_at = at;
        v.reset_at = at + 12_000;
        v.weekly_expires_at = Some(at + 1_100);
        v.boost_until = Some(at + 30_000);
        l.usage.observe(&p, WEEK, 2000, v.reset_at, at, at).unwrap();
        l.claude_offer = Some(decide(&p, &mut l, &v, at, true).unwrap());
        let at2 = at + 31;
        v.observed_at = at2;
        l.usage
            .observe(&p, WEEK, 2000, v.reset_at, at2, at2)
            .unwrap();
        let mut e = decide(&p, &mut l, &v, at2, true).unwrap();
        assert_eq!(e.state(at2), "ready");
        assert_eq!(
            reserve(&l, d.path(), &v, &mut e, at2).unwrap(),
            v.weekly_expires_at
        );
    };
    let mut at = 100u64;
    for _ in 0..20 {
        claim(at);
        at += 100_000;
    }
    let last_end = at - 100_000 + 1_100;
    let count = || fs::read_dir(d.path().join("offers")).unwrap().count();
    assert_eq!(count(), 1);
    assert!(receipt(d.path(), last_end).exists());
    claim(at - 100_000 + 5_000);
    assert_eq!(count(), 2);
    assert!(receipt(d.path(), last_end).exists());
    assert!(receipt(d.path(), at - 100_000 + 6_100).exists());
}

#[test]
fn deadline_lookups_without_a_live_offer_do_not_hash_the_pool() {
    let (p, mut l, view) = fixture();
    let active = decide(&p, &mut l, &view, 100, true).unwrap();
    let mut offerless = active.clone();
    offerless.weekly_expires_at = None;
    offerless.boost_until = None;
    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..3 {
        assert_eq!(offerless.deadline(&p, WEEK, 100), None);
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    assert_eq!(active.deadline(&p, WEEK, 100), Some(1200));
    assert_eq!(POOL_HASHES.with(|count| count.get()), 1);
}

#[test]
fn a_future_reading_says_how_far_ahead_it_is_and_how_to_recover() {
    let (p, mut l, mut view) = fixture();
    view.observed_at = 105;
    let error = decide(&p, &mut l, &view, 100, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading is 5 seconds in the future; check the clock and take a new reading"
    );
}

#[cfg(unix)]
#[test]
fn a_marker_linked_after_check_does_not_date_its_target() {
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    touch(d.path()).unwrap();
    let marker = d.path().join(OWN);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
    fs::File::options()
        .write(true)
        .open(&marker)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let victim = outside.path().join("victim");
    let before = fs::metadata(&marker).unwrap().modified().unwrap();

    touch_with(d.path(), |path| {
        let found = meta(path)?;
        fs::hard_link(path, &victim)?;
        Ok(found)
    })
    .unwrap();

    assert_eq!(fs::metadata(&victim).unwrap().modified().unwrap(), before);
    assert!(single_link(&fs::metadata(&marker).unwrap()));
    assert!(by_itself(d.path()));
}

#[cfg(unix)]
#[test]
fn a_marker_swapped_for_a_link_does_not_date_its_target() {
    let d = tempfile::tempdir().unwrap();
    touch(d.path()).unwrap();
    let victim = d.path().join("victim");
    fs::write(&victim, "").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
    fs::File::options()
        .write(true)
        .open(&victim)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let before = fs::metadata(&victim).unwrap().modified().unwrap();

    touch_with(d.path(), |path| {
        let found = meta(path)?;
        fs::remove_file(path)?;
        std::os::unix::fs::symlink(&victim, path)?;
        Ok(found)
    })
    .unwrap();

    assert_eq!(fs::metadata(&victim).unwrap().modified().unwrap(), before);
    assert!(by_itself(d.path()));
    assert!(d.path().join(OWN).symlink_metadata().unwrap().is_file());
}

#[cfg(unix)]
#[test]
fn the_reset_marker_does_not_write_through_a_symlink() {
    let d = tempfile::tempdir().unwrap();
    let victim = d.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    std::os::unix::fs::symlink(&victim, d.path().join(OWN)).unwrap();
    touch(d.path()).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    assert!(
        !d.path()
            .join(OWN)
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn a_reset_marker_link_is_not_evidence_of_a_check() {
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    std::os::unix::fs::symlink(&victim, d.path().join(OWN)).unwrap();
    assert!(!by_itself(d.path()));
}

#[cfg(unix)]
#[test]
fn a_marker_behind_a_linked_state_directory_is_not_evidence_of_a_check() {
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    touch(outside.path()).unwrap();
    assert!(by_itself(outside.path()));
    let state = d.path().join("state");
    std::os::unix::fs::symlink(outside.path(), &state).unwrap();
    assert!(!by_itself(&state));
}

#[cfg(unix)]
#[test]
fn a_hard_link_to_another_file_is_not_evidence_of_a_reset_check() {
    let d = tempfile::tempdir().unwrap();
    let victim = d.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    fs::hard_link(&victim, d.path().join(OWN)).unwrap();
    assert!(!by_itself(d.path()));

    touch(d.path()).unwrap();
    assert!(by_itself(d.path()));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    assert!(fs::read(d.path().join(OWN)).unwrap().is_empty());
}

#[test]
fn a_reading_is_judged_without_hashing_the_pool_again() {
    let (p, mut l, view) = fixture();
    let key = pool_hash(&p).unwrap();
    POOL_HASHES.with(|count| count.set(0));
    let (e, _) = super::decide(&p, &key, &mut l, &view, 100, true, tracks_duet(&p)).unwrap();
    assert_eq!(e.pool_sha256, key);
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
}

#[test]
fn an_incomplete_duet_reading_does_not_discard_a_valid_claude_reading() {
    let (p, mut l, mut view) = fixture();
    view.duet.remove("duet-week");
    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert!(!e.duet);
    assert_eq!(e.deadline(&p, WEEK, 100), Some(1200));
    assert_eq!(
        unread(&view, &e, 100, true),
        "Claude's usage page shows incomplete numbers for Duet. Spool looks again."
    );
}

#[test]
fn a_marker_filled_after_check_is_replaced() {
    let d = tempfile::tempdir().unwrap();
    touch(d.path()).unwrap();
    let marker = d.path().join(OWN);

    touch_with(d.path(), |path| {
        let found = meta(path)?;
        fs::write(path, "unrelated")?;
        Ok(found)
    })
    .unwrap();

    assert!(fs::read(&marker).unwrap().is_empty());
    assert!(by_itself(d.path()));
}

#[test]
fn a_nonempty_file_is_not_evidence_of_a_reset_check() {
    let d = tempfile::tempdir().unwrap();
    let marker = d.path().join(OWN);
    fs::write(&marker, "unrelated").unwrap();
    assert!(!by_itself(d.path()));

    touch(d.path()).unwrap();
    assert!(by_itself(d.path()));
    assert!(fs::read(&marker).unwrap().is_empty());
}

#[test]
fn touching_a_fresh_reset_marker_reuses_it_until_it_ages() {
    let d = tempfile::tempdir().unwrap();
    MARKER_WRITES.with(|count| count.set(0));
    for _ in 0..20 {
        touch(d.path()).unwrap();
    }
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 1);
    assert!(by_itself(d.path()));

    let path = d.path().join(OWN);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(36_005);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    touch(d.path()).unwrap();
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 2);
    assert!(by_itself(d.path()));

    let future = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(future)
        .unwrap();
    assert!(!by_itself(d.path()));
    touch(d.path()).unwrap();
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 3);
    assert!(by_itself(d.path()));
}

#[test]
fn a_check_that_keeps_the_reset_marker_still_counts_for_a_day() {
    let d = tempfile::tempdir().unwrap();
    touch(d.path()).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(9 * 3_600);
    fs::File::options()
        .write(true)
        .open(d.path().join(OWN))
        .unwrap()
        .set_modified(old)
        .unwrap();

    MARKER_WRITES.with(|count| count.set(0));
    touch(d.path()).unwrap();
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 0);
    // Fifteen hours later it is still within a day.
    assert!(marker_age(d.path()).unwrap() + 15 * 3_600 < 86_400);
}

#[test]
fn hourly_checks_rewrite_the_reset_marker_every_ten_hours() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join(OWN);
    MARKER_WRITES.with(|count| count.set(0));
    let mut age = 0;
    for _ in 0..240 {
        if path.exists() {
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let before = MARKER_WRITES.with(|count| count.get());
        touch(d.path()).unwrap();
        if MARKER_WRITES.with(|count| count.get()) > before {
            age = 0;
        }
        assert!(by_itself(d.path()));
        age += 3_600;
    }
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 24);
}

#[test]
fn only_a_check_that_may_redeem_writes_the_reset_marker() {
    let (p, _, _) = fixture();
    let without_collector: Pool = serde_json::from_value(json!({
        "version": 1,
        "default": "solo",
        "windows": {
            "claude-week": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "claude-short": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "fable": {"kind": "observed", "limit": 100, "max_age_seconds": 600}
        },
        "groups": {"claude": {"windows": [WEEK, "claude-short"], "billing": "subscription", "limit": 500, "slots": 2}},
        "resources": {"writer": {"group": "claude", "command": ["writer"], "context_bytes": 5000, "units": 3, "windows": ["fable"]}},
        "actions": {"solo": {"writer": "writer"}},
        "collectors": {"claude": {"command": ["read"], "windows": ["claude-short", "fable"]}}
    }))
    .unwrap();
    without_collector.validate().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let _ = run(
        &p,
        dir.path(),
        Options {
            refresh: true,
            redeem_free: true,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    );
    assert!(!by_itself(dir.path()));

    let _ = run(
        &without_collector,
        dir.path(),
        Options {
            refresh: true,
            redeem_free: true,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: true,
        },
    );
    assert!(!by_itself(dir.path()));

    let _ = run(
        &p,
        dir.path(),
        Options {
            refresh: true,
            redeem_free: true,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: true,
        },
    );
    assert_eq!(by_itself(dir.path()), cfg!(target_os = "macos"));
}

#[test]
fn capturing_a_reading_does_not_reload_the_ledger() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let key = hash(&p).unwrap();

    LEDGER_LOADS.with(|count| count.set(0));
    for _ in 0..5 {
        let report = run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap();
        assert_eq!(report["offer"]["observed_at"], at);
        assert_eq!(report["state"], "unmatched");
    }
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 0);

    let report = run(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap();
    assert_eq!(report["offer"]["observed_at"], at);
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 1);
}

#[test]
fn an_empty_browser_pin_does_not_hash_the_pool() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..20 {
        let options = Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(String::new()),
            all_in: false,
        };
        let error = run_with(&p, dir.path(), options, &b""[..]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "pool changed since this browser reading started; review the pool and take a new reading"
        );
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    assert!(!dir.path().join("offers.lock").exists());
}

#[test]
fn captures_without_a_claude_subscription_do_not_hash_the_pool() {
    let (mut p, _, _) = fixture();
    p.groups
        .get_mut("claude")
        .unwrap()
        .windows
        .retain(|id| id != WEEK);
    p.validate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let key = hash(&p).unwrap();
    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..20 {
        let options = Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key.clone()),
            all_in: false,
        };
        let error = run_with(&p, dir.path(), options, &b""[..]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Track the Claude weekly subscription first: the pool has no subscription group claude with the window claude-week; add it and retry"
        );
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    assert!(!dir.path().join("offers.lock").exists());
}

#[test]
fn a_refresh_without_a_claude_subscription_says_what_to_add_to_the_pool() {
    let (mut p, _, _) = fixture();
    p.groups
        .get_mut("claude")
        .unwrap()
        .windows
        .retain(|id| id != WEEK);
    p.validate().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let options = Options {
        refresh: true,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: false,
        pool_sha256: None,
        all_in: false,
    };
    let error = run_with(&p, dir.path(), options, &b""[..])
        .unwrap_err()
        .to_string();
    assert!(
        error
            .contains("no subscription group claude with the window claude-week; add it and retry"),
        "{error}"
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn nonhex_browser_pins_do_not_hash_the_pool() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let check = |pin: String| {
        let options = Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(pin),
            all_in: false,
        };
        run_with(&p, dir.path(), options, &b""[..]).unwrap_err()
    };

    POOL_HASHES.with(|count| count.set(0));
    for i in 0..20 {
        let mut pin = "0".repeat(64);
        pin.replace_range(i..=i, "g");
        assert_eq!(
            check(pin).to_string(),
            "pool changed since this browser reading started; review the pool and take a new reading"
        );
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    assert!(!dir.path().join("offers.lock").exists());

    assert_eq!(
        check(hash(&p).unwrap()).to_string(),
        "browser reader closed without a reading; run it again"
    );
    assert_eq!(POOL_HASHES.with(|count| count.get()), 1);
}

#[test]
fn wrong_length_browser_pins_do_not_hash_the_pool() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..20 {
        let error = run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some("short".into()),
                all_in: false,
            },
            &b""[..],
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "pool changed since this browser reading started; review the pool and take a new reading"
        );
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    assert!(!dir.path().join("offers.lock").exists());

    let error = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some("0".repeat(64)),
            all_in: false,
        },
        &b""[..],
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "pool changed since this browser reading started; review the pool and take a new reading"
    );
    assert_eq!(POOL_HASHES.with(|count| count.get()), 1);
}

#[test]
fn capturing_after_a_pool_change_explains_what_happened_and_what_to_do() {
    let (mut p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let old_key = hash(&p).unwrap();
    p.groups.get_mut("claude").unwrap().limit += 1;
    let error = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(old_key),
            all_in: false,
        },
        &b""[..],
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "pool changed since this browser reading started; review the pool and take a new reading"
    );
}

#[test]
fn browser_capture_requires_a_pool_pin_and_never_runs_as_native_refresh() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let key = hash(&p).unwrap();

    let unpinned = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: None,
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap_err();
    assert_eq!(unpinned.to_string(), "browser reading requires a pool pin");
    assert!(Ledger::load(dir.path()).unwrap().claude_offer.is_none());

    let mixed = run_with(
        &p,
        dir.path(),
        Options {
            refresh: true,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap_err();
    assert_eq!(
        mixed.to_string(),
        "cannot combine a browser capture with a native refresh"
    );
    assert!(Ledger::load(dir.path()).unwrap().claude_offer.is_none());
}

#[test]
fn repeated_missed_duet_reads_reuse_the_saved_reason_until_it_ages() {
    let dir = tempfile::tempdir().unwrap();
    MISSED_WRITES.with(|count| count.set(0));
    for i in 0..20 {
        record_missed(dir.path(), 1_000 + i * 30, "Chrome was not running".into()).unwrap();
    }
    assert_eq!(MISSED_WRITES.with(|count| count.get()), 1);
    let saved = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert_eq!(saved.at, 1_000);
    assert_eq!(saved.why, "Chrome was not running");

    record_missed(dir.path(), 1_600, "No usage page".into()).unwrap();
    assert_eq!(MISSED_WRITES.with(|count| count.get()), 2);
    let saved = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert_eq!(saved.at, 1_600);
    assert_eq!(saved.why, "No usage page");

    record_missed(dir.path(), 1_600 + VALID, "No usage page".into()).unwrap();
    assert_eq!(MISSED_WRITES.with(|count| count.get()), 3);
    let saved = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert_eq!(saved.at, 1_600 + VALID);

    record_missed(dir.path(), 1_500, "No usage page".into()).unwrap();
    assert_eq!(MISSED_WRITES.with(|count| count.get()), 4);
    let saved = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert_eq!(saved.at, 1_500);
}

#[test]
fn browser_capture_records_why_duet_was_unread_and_clears_it_once_read() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.get_mut("duet-day").unwrap().reset_at = at + 9_000;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;

    let capture_view = |panel: &Panel| {
        let payload = serde_json::to_vec(panel).unwrap();
        run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap();
        Ledger::load(dir.path()).unwrap().claude_page
    };

    let missed = capture_view(&view).unwrap();
    assert!(
        missed.why.contains("Claude Code did not say"),
        "{}",
        missed.why
    );

    record_missed(dir.path(), at, claude_read_failure(Some(43), None).into()).unwrap();
    WEEK_REPORTS.with(|count| count.set(0));
    assert_eq!(capture_view(&view).unwrap().why, missed.why);
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 0);

    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, 2000, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();

    let mut mismatch = view.clone();
    mismatch.remaining_bps = 1000;
    let missed = capture_view(&mismatch).unwrap();
    assert!(missed.why.contains("different numbers"), "{}", missed.why);

    let mut without_duet = view.clone();
    without_duet.duet.clear();
    let missed = capture_view(&without_duet).unwrap();
    assert!(missed.why.contains("shows no numbers"), "{}", missed.why);

    let actual = swift_error(&["--reload"], Some(46), None);
    let why = missed_reason(&actual, || panic!("do not probe again"));
    // The native branch records this while holding the same offers lock as
    // browser capture. A later accepted reading clears the fixed reason.
    {
        let _guard = lock(&dir.path().join("offers.lock")).unwrap();
        record_missed(dir.path(), at, why).unwrap();
    }
    assert_eq!(
        Ledger::load(dir.path()).unwrap().claude_page.unwrap().why,
        "Claude reader could not confirm one complete usage panel. Reload the Claude Usage dialog in Chrome and retry."
    );
    WEEK_REPORTS.with(|count| count.set(0));
    assert!(capture_view(&view).is_none());
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 1);

    WEEK_REPORTS.with(|count| count.set(0));
    let missed = capture_view(&without_duet).unwrap();
    assert!(missed.why.contains("shows no numbers"), "{}", missed.why);
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 1);
}

#[test]
fn an_unsupported_reading_version_says_so_instead_of_blaming_values_or_clock() {
    let (p, mut l, mut view) = fixture();
    view.version = 2;
    let error = decide(&p, &mut l, &view, 100, false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading version 2 is not supported; update Spool or the browser reader"
    );
    view.observed_at = 200;
    let error = decide(&p, &mut l, &view, 100, false).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Claude usage reading version 2 is not supported; update Spool or the browser reader"
    );
}

#[test]
fn pool_pin_requires_a_browser_capture() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let key = hash(&p).unwrap();

    for pin in [key, "stale".into()] {
        let error = run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: Some(pin),
                all_in: false,
            },
            &b""[..],
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "pool pin requires a browser capture");
    }
}

#[test]
fn missing_weekly_observations_skip_usage_reports() {
    let (p, _, view) = fixture();
    let mut l = Ledger::default();
    WEEK_REPORTS.with(|count| count.set(0));
    for _ in 0..20 {
        let e = decide(&p, &mut l, &view, 100, false).unwrap();
        assert!(!e.matched);
    }
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 0);
    l.usage.observe(&p, WEEK, 2000, 12000, 100, 100).unwrap();
    assert!(decide(&p, &mut l, &view, 100, false).unwrap().matched);
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 1);
}

#[test]
fn stale_weekly_observations_skip_usage_reports() {
    let (p, mut l, mut view) = fixture();
    WEEK_REPORTS.with(|count| count.set(0));
    view.observed_at = 191;
    for _ in 0..20 {
        let e = decide(&p, &mut l, &view, 191, false).unwrap();
        assert!(!e.matched);
    }
    view.observed_at = 99;
    assert!(!decide(&p, &mut l, &view, 99, false).unwrap().matched);
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 0);

    view.observed_at = 190;
    assert!(decide(&p, &mut l, &view, 190, false).unwrap().matched);
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 1);
}

#[test]
fn unmatched_captures_report_the_claude_week_only_once() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();

    WEEK_REPORTS.with(|count| count.set(0));
    for _ in 0..5 {
        let report = run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap();
        assert_eq!(report["state"], "unmatched");
    }
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 0);
    let missed = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert!(
        missed.why.contains("Claude Code did not say"),
        "{}",
        missed.why
    );

    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, 2000, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    let mut mismatch = view.clone();
    mismatch.remaining_bps = 1000;
    let payload = serde_json::to_vec(&mismatch).unwrap();

    WEEK_REPORTS.with(|count| count.set(0));
    for _ in 0..5 {
        let report = run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap();
        assert_eq!(report["state"], "unmatched");
    }
    assert_eq!(WEEK_REPORTS.with(|count| count.get()), 5);
    let missed = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert!(missed.why.contains("different numbers"), "{}", missed.why);
}

#[test]
fn reserve_recovers_when_the_receipt_directory_appears_after_check() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");

    let reserved = reserve_with(&l, d.path(), &view, &mut e, 131, |target| {
        if target == dir.as_path() {
            fs::create_dir(&dir).unwrap();
            Ok(None)
        } else {
            meta(target)
        }
    })
    .unwrap();
    assert_eq!(reserved, Some(1200));
    assert!(receipt(d.path(), 1200).exists());
    assert_eq!(e.state(131), "unconfirmed");
}

#[test]
fn reserve_explains_when_the_receipt_directory_cannot_be_checked() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    let error = reserve(&l, &state, &view, &mut e, 131).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not check offer receipt directory {}; check the state directory and retry",
            state.join("offers").display()
        )
    );
    assert!(e.claim.is_none());
}

#[test]
fn reserve_reports_the_path_and_remedy_for_a_bad_receipt_directory() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "ready");

    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");
    let expected = format!(
        "offer receipt path {} is not a real directory; remove or replace it and retry",
        dir.display()
    );

    fs::write(&dir, "not a directory").unwrap();
    let error = reserve(&l, d.path(), &view, &mut e, 131).unwrap_err();
    assert_eq!(error.to_string(), expected);
    assert!(e.claim.is_none());

    #[cfg(unix)]
    {
        fs::remove_file(&dir).unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
        let error = reserve(&l, d.path(), &view, &mut e, 131).unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert!(e.claim.is_none());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_balance_before_the_reset_request_cannot_clear_the_hold() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    l.claude_offer
        .as_mut()
        .unwrap()
        .claim
        .as_mut()
        .unwrap()
        .requested_at = 145;
    l.usage.observe(&p, WEEK, 10000, 12000, 140, 140).unwrap();
    view.observed_at = 150;
    view.remaining_bps = 10000;
    view.weekly_expires_at = None;
    view.holiday_weekly = false;
    let e = decide(&p, &mut l, &view, 150, true).unwrap();
    assert!(e.matched);
    assert_eq!(e.state(150), "submitted");
    assert_eq!(e.hold("claude", 150), Some(235));

    l.usage.observe(&p, WEEK, 10000, 12000, 151, 151).unwrap();
    let e = decide(&p, &mut l, &view, 151, true).unwrap();
    assert_eq!(e.state(151), "observed");
    assert_eq!(e.hold("claude", 151), None);
}

#[test]
fn a_browser_reading_cannot_clear_a_submitted_reset_hold() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    view.observed_at = 140;
    view.remaining_bps = 10000;
    view.weekly_expires_at = None;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 10000, 12000, 140, 140).unwrap();

    let browser = decide(&p, &mut l, &view, 140, false).unwrap();
    assert_eq!(browser.state(140), "submitted");
    assert_eq!(browser.hold("claude", 140), Some(221));
    l.claude_offer = Some(browser);

    view.observed_at = 145;
    l.usage.observe(&p, WEEK, 10000, 12000, 145, 145).unwrap();
    let native = decide(&p, &mut l, &view, 145, true).unwrap();
    assert_eq!(native.state(145), "observed");
    assert_eq!(native.hold("claude", 145), None);
}

#[test]
fn invalid_browser_captures_do_not_lock_or_load_the_ledger() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();

    let mut stale = view.clone();
    stale.observed_at = at - 31;
    let mut future = view.clone();
    future.observed_at = at + 60;
    let mut unsupported = view.clone();
    unsupported.version = 2;
    let mut expired = view.clone();
    expired.reset_at = at;

    let bad = [
        serde_json::to_vec(&stale).unwrap(),
        serde_json::to_vec(&future).unwrap(),
        serde_json::to_vec(&unsupported).unwrap(),
        serde_json::to_vec(&expired).unwrap(),
    ];

    LEDGER_CHANGES.with(|count| count.set(0));
    for _ in 0..5 {
        for payload in &bad {
            assert!(
                run_with(
                    &p,
                    dir.path(),
                    Options {
                        refresh: false,
                        redeem_free: false,
                        open_usage: false,
                        behind: false,
                        capture: true,
                        pool_sha256: Some(key.clone()),
                        all_in: false,
                    },
                    payload.as_slice(),
                )
                .is_err()
            );
        }
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 0);
    assert!(!dir.path().join("offers.lock").exists());

    let payload = serde_json::to_vec(&view).unwrap();
    let report = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap();
    assert_eq!(report["offer"]["observed_at"], at);
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
}

#[test]
fn a_clock_rollback_keeps_an_unresolved_reset_hold() {
    let (_, l) = claimed();
    let e = l.claude_offer.unwrap();
    assert_eq!(e.hold("claude", 130), Some(221));
    assert_eq!(e.hold("other", 130), None);
    assert_eq!(e.hold("claude", 221), None);
}

#[test]
fn a_reset_hold_from_a_fast_clock_ends_without_a_new_reading() {
    let (_, l) = claimed();
    let mut e = l.claude_offer.unwrap();
    e.claim.as_mut().unwrap().requested_at = 10_000;
    assert_eq!(e.hold("claude", 140), None);
    assert_eq!(e.hold("claude", 9_909), None);
    assert_eq!(e.hold("claude", 9_910), Some(10_090));
    assert!(!e.unspent());
}

#[test]
fn an_ended_far_future_hold_does_not_return_after_a_failed_refresh() {
    let (p, l) = claimed();
    let mut offer = l.claude_offer.unwrap();
    let requested_at = now() + 10_000;
    offer.claim.as_mut().unwrap().requested_at = requested_at;
    let dir = tempfile::tempdir().unwrap();
    store::change(dir.path(), |saved| {
        saved.claude_offer = Some(offer);
        Ok(())
    })
    .unwrap();

    // Unit tests run without the tools that read the page.
    let options = Options {
        refresh: true,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: false,
        pool_sha256: None,
        all_in: false,
    };
    assert!(run(&p, dir.path(), options).is_err());

    let e = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    for at in [now(), requested_at - 90, requested_at, requested_at + 89] {
        assert_eq!(e.hold("claude", at), None);
    }
    assert!(!e.unspent());
}

#[test]
fn an_observed_reset_keeps_its_request_time_after_a_clock_rollback() {
    let (_, l) = claimed();
    let mut offer = l.claude_offer.unwrap();
    let requested_at = now() + 10_000;
    let claim = offer.claim.as_mut().unwrap();
    claim.status = "observed".into();
    claim.requested_at = requested_at;
    let dir = tempfile::tempdir().unwrap();
    store::change(dir.path(), |saved| {
        saved.claude_offer = Some(offer);
        Ok(())
    })
    .unwrap();

    LEDGER_CHANGES.with(|count| count.set(0));
    end_far_hold(dir.path(), now()).unwrap();
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 0);
    let saved = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    assert_eq!(saved.claim.unwrap().requested_at, requested_at);
}

#[test]
fn a_new_reading_keeps_an_observed_reset_request_time_after_a_clock_rollback() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    let ahead = l.claude_offer.as_mut().unwrap();
    ahead.observed_at = 10_000;
    let claim = ahead.claim.as_mut().unwrap();
    claim.status = "observed".into();
    claim.requested_at = 10_000;

    view.observed_at = 140;
    view.remaining_bps = 10000;
    view.weekly_expires_at = None;
    view.holiday_weekly = false;
    l.usage.observe(&p, WEEK, 10000, 12000, 140, 140).unwrap();

    let e = decide(&p, &mut l, &view, 140, true).unwrap();
    assert_eq!(e.state(140), "observed");
    assert_eq!(e.hold("claude", 140), None);
    assert_eq!(e.claim.as_ref().unwrap().requested_at, 10_000);

    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.duet.get_mut("duet-day").unwrap().reset_at = at + 9_000;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;
    store::change(dir.path(), |saved| {
        saved
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        saved.claude_offer = Some(Evidence {
            pool_sha256: key.clone(),
            observed_at: at,
            remaining_bps: view.remaining_bps,
            reset_at: view.reset_at,
            weekly_expires_at: None,
            boost_until: view.boost_until,
            holiday_weekly: false,
            matched: true,
            duet: false,
            source: "browser".into(),
            ready_since: None,
            claim: Some(Claim {
                requested_at: at + 10_000,
                expires_at: at + 1_200,
                reset_at: view.reset_at,
                prior_bps: 2000,
                status: "observed".into(),
            }),
        });
        Ok(())
    })
    .unwrap();
    let payload = serde_json::to_vec(&view).unwrap();
    let capture_opts = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: true,
        pool_sha256: Some(key.clone()),
        all_in: false,
    };
    LEDGER_CHANGES.with(|count| count.set(0));
    run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
    run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
    let saved = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    assert_eq!(saved.claim.unwrap().requested_at, at + 10_000);
}

#[test]
fn a_reset_requested_on_a_fast_clock_does_not_hold_until_that_time_returns() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    let ahead = l.claude_offer.as_mut().unwrap();
    ahead.observed_at = 10_000;
    ahead.claim.as_mut().unwrap().requested_at = 10_000;

    view.observed_at = 140;
    let e = decide(&p, &mut l, &view, 140, true).unwrap();
    assert_eq!(e.state(140), "submitted");
    assert!(!e.unspent());
    assert_eq!(e.hold("claude", 140), Some(230));
    l.claude_offer = Some(e);

    // A later reading does not extend it.
    view.observed_at = 150;
    let e = decide(&p, &mut l, &view, 150, true).unwrap();
    assert_eq!(e.hold("claude", 150), Some(230));
    assert_eq!(e.hold("claude", 230), None);
}

#[test]
fn reserve_waits_for_an_active_reset_hold_to_end() {
    let (p, mut l) = claimed();
    let (_, _, mut view) = fixture();
    view.weekly_expires_at = Some(1300);
    view.observed_at = 140;
    l.usage.observe(&p, WEEK, 2000, 12000, 140, 140).unwrap();
    l.claude_offer = Some(decide(&p, &mut l, &view, 140, true).unwrap());

    view.observed_at = 171;
    l.usage.observe(&p, WEEK, 2000, 12000, 171, 171).unwrap();
    let mut e = decide(&p, &mut l, &view, 171, true).unwrap();
    assert_eq!(e.state(171), "ready");
    assert_eq!(e.hold("claude", 171), Some(221));

    let d = tempfile::tempdir().unwrap();
    assert_eq!(reserve(&l, d.path(), &view, &mut e, 171).unwrap(), None);
    assert!(!receipt(d.path(), 1300).exists());
    assert_eq!(e.claim.as_ref().unwrap().expires_at, 1200);
    assert_eq!(e.hold("claude", 171), Some(221));

    assert_eq!(
        reserve(&l, d.path(), &view, &mut e, 221).unwrap(),
        Some(1300)
    );
    assert!(receipt(d.path(), 1300).exists());
    assert_eq!(e.claim.as_ref().unwrap().expires_at, 1300);
}

#[test]
fn a_submitted_reset_without_a_matching_claim_says_what_to_check() {
    let dir = tempfile::tempdir().unwrap();
    let error = record_submitted(dir.path(), 1200).unwrap_err();
    assert!(
        format!("{error:#}").contains(
            "free reset was submitted but no matching claim was found; check Claude Usage before retrying"
        )
    );
}

#[cfg(unix)]
#[test]
fn a_submitted_reset_does_not_write_through_a_linked_receipt_directory() {
    let (_, l) = claimed();
    let mut offer = l.claude_offer.unwrap();
    offer.claim.as_mut().unwrap().status = "unconfirmed".into();
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    store::change(dir.path(), |saved| {
        saved.claude_offer = Some(offer);
        Ok(())
    })
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("offers")).unwrap();

    record_submitted(dir.path(), 1200).unwrap();
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    let saved = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    assert_eq!(saved.claim.unwrap().status, "submitted");
}

#[test]
fn a_submitted_reset_is_recorded_when_its_receipt_cannot_be_saved() {
    let (_, l) = claimed();
    let mut offer = l.claude_offer.unwrap();
    offer.claim.as_mut().unwrap().status = "unconfirmed".into();
    let dir = tempfile::tempdir().unwrap();
    store::change(dir.path(), |saved| {
        saved.claude_offer = Some(offer);
        Ok(())
    })
    .unwrap();
    fs::write(dir.path().join("offers"), "not a directory").unwrap();

    let reported = record_submitted(dir.path(), 1200).unwrap().unwrap();
    assert_eq!(reported.claim.unwrap().status, "submitted");
    let saved = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    assert_eq!(saved.claim.unwrap().status, "submitted");
}

#[test]
fn touch_explains_when_the_marker_cannot_be_checked() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    let error = touch(&state).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not check reset marker path {}; check the state directory and retry",
            state.join(OWN).display()
        )
    );
}

#[test]
fn touch_explains_when_the_marker_path_changes_before_saving() {
    let d = tempfile::tempdir().unwrap();
    let marker = d.path().join(OWN);
    let error = touch_with(d.path(), |path| {
        fs::create_dir(path)?;
        Ok(None)
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not save reset marker {}; check the marker path and retry",
            marker.display()
        )
    );
    assert!(!by_itself(d.path()));
}

#[test]
fn touch_reports_a_missing_state_directory() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("missing");
    let error = touch(&state).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not create reset marker in {}; check the state directory and retry",
            state.display()
        )
    );
    assert!(!by_itself(&state));
}

#[test]
fn touch_reports_the_path_and_remedy_for_a_directory_marker() {
    let d = tempfile::tempdir().unwrap();
    let marker = d.path().join(OWN);
    fs::create_dir(&marker).unwrap();
    MARKER_WRITES.with(|count| count.set(0));

    let error = touch(d.path()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "reset marker path {} is a directory; remove it and retry",
            marker.display()
        )
    );
    assert_eq!(MARKER_WRITES.with(|count| count.get()), 0);
    assert!(!by_itself(d.path()));
}

#[test]
fn refresh_only_and_conflicting_offer_options_are_rejected() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            Options {
                refresh: true,
                redeem_free: false,
                open_usage: true,
                behind: true,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
            "cannot combine --open-usage with --behind",
        ),
        (
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: true,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
            "opening the usage window requires a native refresh",
        ),
        (
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: true,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
            "opening the usage window requires a native refresh",
        ),
        (
            Options {
                refresh: false,
                redeem_free: true,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: true,
            },
            "free weekly reset requires a native refresh with --all-in",
        ),
        (
            Options {
                refresh: true,
                redeem_free: true,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
            "free weekly reset requires a native refresh with --all-in",
        ),
    ];

    for (options, expected) in cases {
        let error = run_with(&p, dir.path(), options, &b""[..]).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    assert!(!dir.path().join("offers.lock").exists());
    assert!(!by_itself(dir.path()));
}

#[test]
fn checking_offers_without_a_state_directory_skips_ledger_reads() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("missing");
    let read_only = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: false,
        pool_sha256: None,
        all_in: false,
    };

    LEDGER_LOADS.with(|count| count.set(0));
    for _ in 0..20 {
        let report = run(&p, &state, read_only()).unwrap();
        assert_eq!(report["supported"], true);
        assert_eq!(report["state"], "unknown");
        assert!(report["offer"].is_null());
    }
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 0);
    assert!(!state.exists());

    fs::create_dir(&state).unwrap();
    run(&p, &state, read_only()).unwrap();
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 1);
}

#[test]
fn checking_offers_without_a_claude_subscription_does_not_load_the_ledger() {
    let (p, _, mut view) = fixture();
    let mut unsupported = p.clone();
    unsupported
        .groups
        .get_mut("claude")
        .unwrap()
        .windows
        .retain(|id| id != WEEK);
    unsupported.validate().unwrap();
    assert!(!account(&unsupported));

    let dir = tempfile::tempdir().unwrap();
    let at = now();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(hash(&p).unwrap()),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap();

    let read_only = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: false,
        pool_sha256: None,
        all_in: false,
    };

    LEDGER_LOADS.with(|count| count.set(0));
    for _ in 0..5 {
        let report = run(&unsupported, dir.path(), read_only()).unwrap();
        assert_eq!(report["supported"], false);
        assert_eq!(report["state"], "unknown");
        assert!(report["offer"].is_null());
    }
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 0);

    let report = run(&p, dir.path(), read_only()).unwrap();
    assert_eq!(report["supported"], true);
    assert_eq!(report["offer"]["observed_at"], at);
    assert_eq!(LEDGER_LOADS.with(|count| count.get()), 1);
}

#[test]
fn free_weekly_reset_requires_a_claude_week_collector() {
    let without_collector: Pool = serde_json::from_value(json!({
        "version": 1,
        "default": "solo",
        "windows": {
            "claude-week": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "claude-short": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "fable": {"kind": "observed", "limit": 100, "max_age_seconds": 600}
        },
        "groups": {"claude": {"windows": [WEEK, "claude-short"], "billing": "subscription", "limit": 500, "slots": 2}},
        "resources": {"writer": {"group": "claude", "command": ["writer"], "context_bytes": 5000, "units": 3, "windows": ["fable"]}},
        "actions": {"solo": {"writer": "writer"}},
        "collectors": {"claude": {"command": ["read"], "windows": ["claude-short", "fable"]}}
    }))
    .unwrap();
    without_collector.validate().unwrap();
    assert!(!meter::collected_by(&without_collector, "claude", WEEK));

    let dir = tempfile::tempdir().unwrap();
    let error = run(
        &without_collector,
        dir.path(),
        Options {
            refresh: true,
            redeem_free: true,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: true,
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "free weekly reset requires a collector for claude-week; configure one in the pool and retry"
    );
    assert!(!dir.path().join("offers.lock").exists());
    assert!(!by_itself(dir.path()));
}

#[test]
fn pruning_before_a_day_skips_directory_checks() {
    let d = tempfile::tempdir().unwrap();
    let receipt = d.path().join("claude-week-0.json");
    fs::write(&receipt, "{}").unwrap();
    RECEIPT_DIR_STATS.with(|count| count.set(0));
    for _ in 0..20 {
        prune(d.path(), 86_399);
    }
    assert_eq!(RECEIPT_DIR_STATS.with(|count| count.get()), 0);
    assert!(receipt.exists());
    prune(d.path(), 86_400);
    assert_eq!(RECEIPT_DIR_STATS.with(|count| count.get()), 1);
    assert!(!receipt.exists());
}

#[test]
fn recent_receipts_skip_number_parsing() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(
            d.path().join(format!("claude-week-{}.json", 14_000 + i)),
            "{}",
        )
        .unwrap();
    }
    let expired = d.path().join("claude-week-13600.json");
    fs::write(&expired, "{}").unwrap();

    RECEIPT_PARSES.with(|count| count.set(0));
    prune(d.path(), 100_000);
    assert_eq!(RECEIPT_PARSES.with(|count| count.get()), 0);
    assert!(!expired.exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 20);
}

#[test]
fn padded_receipt_names_skip_number_parsing() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(d.path().join(format!("claude-week-0{i}.json")), "{}").unwrap();
    }
    let canonical = d.path().join("claude-week-100.json");
    fs::write(&canonical, "{}").unwrap();

    RECEIPT_PARSES.with(|count| count.set(0));
    prune(d.path(), 100_000);
    assert_eq!(RECEIPT_PARSES.with(|count| count.get()), 0);
    assert!(!canonical.exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 20);
}

#[test]
fn long_receipt_names_skip_digit_scans() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(
            d.path()
                .join(format!("claude-week-10000000000000000000{i}.json")),
            "{}",
        )
        .unwrap();
    }
    fs::write(d.path().join("claude-week-100.json"), "{}").unwrap();
    RECEIPT_DIGIT_CHECKS.with(|count| count.set(0));
    prune(d.path(), 100_000);
    assert_eq!(RECEIPT_DIGIT_CHECKS.with(|count| count.get()), 3);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 20);
}

#[test]
fn receipt_names_with_a_bad_last_digit_stop_scanning_early() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(d.path().join(format!("claude-week-1{i:017}x.json")), "{}").unwrap();
    }
    let expired = d.path().join("claude-week-100.json");
    fs::write(&expired, "{}").unwrap();
    RECEIPT_DIGIT_CHECKS.with(|count| count.set(0));
    prune(d.path(), u64::MAX);
    assert_eq!(RECEIPT_DIGIT_CHECKS.with(|count| count.get()), 23);
    assert!(!expired.exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 20);
}

#[test]
fn oversized_receipt_numbers_skip_parsing() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(
            d.path()
                .join(format!("claude-week-10000000000000000000{i}.json")),
            "{}",
        )
        .unwrap();
    }
    let canonical = d.path().join("claude-week-100.json");
    fs::write(&canonical, "{}").unwrap();

    RECEIPT_PARSES.with(|count| count.set(0));
    prune(d.path(), 100_000);
    assert_eq!(RECEIPT_PARSES.with(|count| count.get()), 0);
    assert!(!canonical.exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 20);
}

#[test]
fn expired_receipts_are_removed_without_number_parsing() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(d.path().join(format!("claude-week-{}.json", 100 + i)), "{}").unwrap();
    }
    RECEIPT_PARSES.with(|count| count.set(0));
    prune(d.path(), 100_000);
    assert_eq!(RECEIPT_PARSES.with(|count| count.get()), 0);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0);
}

#[test]
fn prune_checks_metadata_only_when_links_can_be_checked() {
    let called = std::cell::Cell::new(false);
    let allowed = prune_single_link(|| {
        called.set(true);
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    });
    assert_eq!(called.get(), cfg!(unix));
    assert_eq!(allowed, !cfg!(unix));
}

#[test]
fn prune_only_removes_canonical_receipt_files_in_a_real_directory() {
    let d = tempfile::tempdir().unwrap();
    let expired = d.path().join("claude-week-100.json");
    let plus = d.path().join("claude-week-+100.json");
    let padded = d.path().join("claude-week-00100.json");
    for path in [&expired, &plus, &padded] {
        fs::write(path, "{}").unwrap();
    }
    prune(d.path(), 100_000);
    assert!(!expired.exists());
    assert!(plus.exists());
    assert!(padded.exists());

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("claude-week-100.json");
        fs::write(&victim, "{}").unwrap();
        let link = d.path().join("offers-link");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        prune(&link, 100_000);
        assert!(victim.exists());
    }
}

#[cfg(unix)]
#[test]
fn prune_keeps_hard_links_to_other_files() {
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    let link = d.path().join("claude-week-100.json");
    fs::write(&victim, "keep").unwrap();
    fs::hard_link(&victim, &link).unwrap();

    prune(d.path(), 100_000);
    assert_eq!(fs::read_to_string(&link).unwrap(), "keep");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

#[test]
fn rejected_offer_checks_do_not_hash_the_pool() {
    let (p, _, _) = fixture();
    let mut unsupported = p.clone();
    unsupported
        .groups
        .get_mut("claude")
        .unwrap()
        .windows
        .retain(|id| id != WEEK);
    unsupported.validate().unwrap();
    let without_collector: Pool = serde_json::from_value(json!({
        "version": 1,
        "default": "solo",
        "windows": {
            "claude-week": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "claude-short": {"kind": "observed", "limit": 100, "max_age_seconds": 600},
            "fable": {"kind": "observed", "limit": 100, "max_age_seconds": 600}
        },
        "groups": {"claude": {"windows": [WEEK, "claude-short"], "billing": "subscription", "limit": 500, "slots": 2}},
        "resources": {"writer": {"group": "claude", "command": ["writer"], "context_bytes": 5000, "units": 3, "windows": ["fable"]}},
        "actions": {"solo": {"writer": "writer"}},
        "collectors": {"claude": {"command": ["read"], "windows": ["claude-short", "fable"]}}
    }))
    .unwrap();
    without_collector.validate().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            &p,
            Options {
                refresh: true,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some("pin".into()),
                all_in: false,
            },
        ),
        (
            &p,
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: None,
                all_in: false,
            },
        ),
        (
            &p,
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: Some("pin".into()),
                all_in: false,
            },
        ),
        (
            &p,
            Options {
                refresh: true,
                redeem_free: false,
                open_usage: true,
                behind: true,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
        ),
        (
            &p,
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: true,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
        ),
        (
            &p,
            Options {
                refresh: true,
                redeem_free: true,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
        ),
        (
            &unsupported,
            Options {
                refresh: true,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
        ),
        (
            &without_collector,
            Options {
                refresh: true,
                redeem_free: true,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: true,
            },
        ),
    ];

    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..3 {
        for (pool, options) in &cases {
            let options = Options {
                refresh: options.refresh,
                redeem_free: options.redeem_free,
                open_usage: options.open_usage,
                behind: options.behind,
                capture: options.capture,
                pool_sha256: options.pool_sha256.clone(),
                all_in: options.all_in,
            };
            assert!(run_with(pool, dir.path(), options, &b""[..]).is_err());
        }
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);

    let report = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
        &b""[..],
    )
    .unwrap();
    assert_eq!(report["pool_sha256"], hash(&p).unwrap());
    assert_eq!(POOL_HASHES.with(|count| count.get()), 1);
}

#[test]
fn a_future_or_overflowing_ready_since_does_not_panic_or_confirm_a_reset() {
    let (p, mut l, mut view) = fixture();
    let mut e = decide(&p, &mut l, &view, 100, true).unwrap();
    e.ready_since = Some(u64::MAX);
    assert_eq!(e.state(100), "available");

    e.ready_since = Some(101);
    assert_eq!(e.state(100), "available");
    l.claude_offer = Some(e);

    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let next = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(next.ready_since, Some(131));
    assert_eq!(next.state(131), "confirming");
}

#[test]
fn due_handles_timestamps_near_u64_max_without_overflowing() {
    let (_, _, mut view) = fixture();
    view.weekly_expires_at = Some(u64::MAX);
    view.reset_at = u64::MAX;
    assert!(view.due(u64::MAX - 200));
    assert!(!view.due(u64::MAX - 10));
    view.reset_at = u64::MAX - 1;
    assert!(!view.due(u64::MAX - 200));
}

#[test]
fn readings_without_duet_windows_skip_duet_updates() {
    let (p, mut l, view) = fixture();
    let mut without_duet = p.clone();
    without_duet.windows.remove("duet-day");
    without_duet.windows.remove("duet-week");
    without_duet.validate().unwrap();
    let mut only_day = p.clone();
    only_day.windows.remove("duet-week");
    only_day.validate().unwrap();

    DUET_UPDATES.with(|count| count.set(0));
    for pool in [&without_duet, &only_day] {
        for _ in 0..5 {
            let e = decide(pool, &mut l, &view, 100, true).unwrap();
            assert!(e.matched);
            assert!(!e.duet);
        }
    }
    assert_eq!(DUET_UPDATES.with(|count| count.get()), 0);

    let e = decide(&p, &mut l, &view, 100, true).unwrap();
    assert!(e.matched);
    assert!(e.duet);
    assert_eq!(DUET_UPDATES.with(|count| count.get()), 1);
}

#[cfg(unix)]
#[test]
fn offer_lock_rejects_a_hard_link_to_another_file() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    let path = dir.path().join("offers.lock");
    fs::hard_link(&victim, &path).unwrap();
    assert!(offer_lock_path(dir.path()).is_err());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");

    fs::remove_file(&path).unwrap();
    fs::write(&path, "").unwrap();
    assert_eq!(offer_lock_path(dir.path()).unwrap(), path);
}

#[test]
fn offer_lock_does_not_follow_a_symlink_or_accept_a_directory() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();

    let lock_path = dir.path().join("offers.lock");
    let expected = format!(
        "offer lock path {} is not a regular file; remove it and retry",
        lock_path.display()
    );
    let capture_opts = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: true,
        pool_sha256: Some(key.clone()),
        all_in: false,
    };

    fs::create_dir(&lock_path).unwrap();
    POOL_HASHES.with(|count| count.set(0));
    for _ in 0..20 {
        let options = Options {
            refresh: true,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        };
        let error = run_with(&p, dir.path(), options, &b""[..]).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    assert_eq!(POOL_HASHES.with(|count| count.get()), 0);
    let error = run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap_err();
    assert_eq!(POOL_HASHES.with(|count| count.get()), 1);
    assert_eq!(error.to_string(), expected);
    assert!(Ledger::load(dir.path()).unwrap().claude_offer.is_none());
    fs::remove_dir(&lock_path).unwrap();

    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        std::os::unix::fs::symlink(&victim, &lock_path).unwrap();

        let error = run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert!(!victim.exists());
        assert!(Ledger::load(dir.path()).unwrap().claude_offer.is_none());

        let error = run_with(
            &p,
            dir.path(),
            Options {
                refresh: true,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: false,
                pool_sha256: None,
                all_in: false,
            },
            &b""[..],
        )
        .unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert!(!victim.exists());
        fs::remove_file(&lock_path).unwrap();
    }

    let report = run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
    assert_eq!(report["offer"]["observed_at"], at);
}

#[test]
fn older_browser_captures_do_not_open_a_ledger_change() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let capture_opts = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: true,
        pool_sha256: Some(key.clone()),
        all_in: false,
    };

    LEDGER_CHANGES.with(|count| count.set(0));
    let payload = serde_json::to_vec(&view).unwrap();
    run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
    view.observed_at = at - 1;
    let older = serde_json::to_vec(&view).unwrap();
    for _ in 0..20 {
        let error = run_with(&p, dir.path(), capture_opts(), older.as_slice()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Claude usage reading is older than the last saved one; take a new reading"
        );
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
    let saved = Ledger::load(dir.path()).unwrap().claude_offer.unwrap();
    assert_eq!(saved.observed_at, at);
}

#[test]
fn empty_browser_captures_skip_duet_tracking_checks() {
    let (p, _, _) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let key = hash(&p).unwrap();
    DUET_TRACKING_CHECKS.with(|count| count.set(0));
    for _ in 0..20 {
        let options = Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key.clone()),
            all_in: false,
        };
        let error = run_with(&p, dir.path(), options, &b""[..]).unwrap_err();
        assert_eq!(
            error.to_string(),
            "browser reader closed without a reading; run it again"
        );
    }
    assert_eq!(DUET_TRACKING_CHECKS.with(|count| count.get()), 0);
}

#[test]
fn unchanged_captures_check_duet_tracking_once_each() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let key = hash(&p).unwrap();
    let capture = || {
        run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap()
    };

    DUET_TRACKING_CHECKS.with(|count| count.set(0));
    assert_eq!(capture()["state"], "unmatched");
    let first = DUET_TRACKING_CHECKS.with(|count| count.get());
    assert_eq!(first, 1);
    DUET_TRACKING_CHECKS.with(|count| count.set(0));
    for _ in 0..20 {
        assert_eq!(capture()["state"], "unmatched");
    }
    assert_eq!(DUET_TRACKING_CHECKS.with(|count| count.get()), 20 * first);
}

#[test]
fn repeated_accepted_duet_captures_change_the_ledger_once() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.get_mut("duet-day").unwrap().reset_at = at + 9_000;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;
    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    let capture_view = |panel: &Panel| {
        let payload = serde_json::to_vec(panel).unwrap();
        run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap()
    };

    LEDGER_CHANGES.with(|count| count.set(0));
    for _ in 0..20 {
        assert_eq!(capture_view(&view)["offer"]["duet"], true);
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);

    view.duet.get_mut("duet-day").unwrap().remaining_bps = 6000;
    capture_view(&view);
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 2);
}

#[test]
fn unavailable_duet_windows_skip_usage_reports_when_checking_saved_readings() {
    let (p, mut l, view) = fixture();
    let e = decide(&p, &mut l, &view, 100, false).unwrap();
    assert!(e.duet);
    USAGE_REPORTS.with(|count| count.set(0));
    assert!(recorded(&p, &l, &e, &view, 100));
    assert_eq!(USAGE_REPORTS.with(|count| count.get()), 1);

    l.block_window(
        "duet-day",
        crate::store::MeterFailure {
            at: 100,
            passive: true,
            disabled: false,
        },
    );
    for _ in 0..20 {
        assert!(!recorded(&p, &l, &e, &view, 100));
    }
    assert_eq!(USAGE_REPORTS.with(|count| count.get()), 1);
}

#[test]
fn repeated_accepted_captures_build_one_usage_report_each() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.get_mut("duet-day").unwrap().reset_at = at + 9_000;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;
    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    let payload = serde_json::to_vec(&view).unwrap();
    let capture_again = || {
        let options = Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key.clone()),
            all_in: false,
        };
        run_with(&p, dir.path(), options, payload.as_slice()).unwrap()
    };
    assert_eq!(capture_again()["offer"]["duet"], true);

    LEDGER_CHANGES.with(|count| count.set(0));
    USAGE_REPORTS.with(|count| count.set(0));
    for _ in 0..20 {
        assert_eq!(capture_again()["offer"]["duet"], true);
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 0);
    assert_eq!(USAGE_REPORTS.with(|count| count.get()), 20);
}

#[test]
fn repeated_unchanged_captures_do_not_rewrite_the_ledger() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let capture_opts = || Options {
        refresh: false,
        redeem_free: false,
        open_usage: false,
        behind: false,
        capture: true,
        pool_sha256: Some(key.clone()),
        all_in: false,
    };

    LEDGER_CHANGES.with(|count| count.set(0));
    for _ in 0..20 {
        let report = run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
        assert_eq!(report["offer"]["observed_at"], at);
        assert_eq!(report["state"], "unmatched");
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);

    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    for _ in 0..20 {
        let report = run_with(&p, dir.path(), capture_opts(), payload.as_slice()).unwrap();
        assert_eq!(report["state"], "available");
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 2);

    let mut changed = view.clone();
    changed.remaining_bps = 1500;
    let changed_payload = serde_json::to_vec(&changed).unwrap();
    let report = run_with(&p, dir.path(), capture_opts(), changed_payload.as_slice()).unwrap();
    assert_eq!(report["offer"]["remaining_bps"], 1500);
    assert_eq!(report["state"], "unmatched");
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 3);
}

#[test]
fn unchanged_evidence_keeps_rejected_duet_history_without_accepting_the_reading() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.get_mut("duet-day").unwrap().reset_at = at + 9_000;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;
    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    let capture_view = |panel: &Panel| {
        let payload = serde_json::to_vec(panel).unwrap();
        run_with(
            &p,
            dir.path(),
            Options {
                refresh: false,
                redeem_free: false,
                open_usage: false,
                behind: false,
                capture: true,
                pool_sha256: Some(key.clone()),
                all_in: false,
            },
            payload.as_slice(),
        )
        .unwrap()
    };

    let mut incomplete = view.clone();
    incomplete.duet.remove("duet-week");
    let initial = capture_view(&incomplete);
    assert_eq!(initial["offer"]["matched"], true);
    assert_eq!(initial["offer"]["duet"], false);
    let why = Ledger::load(dir.path()).unwrap().claude_page.unwrap().why;
    assert!(why.contains("incomplete numbers"), "{why}");
    store::change(dir.path(), |ledger| {
        ledger.block_window(
            "duet-day",
            crate::store::MeterFailure {
                at,
                passive: true,
                disabled: false,
            },
        );
        Ok(())
    })
    .unwrap();

    let before = crate::leftover::load(dir.path());
    for id in ["duet-day", "duet-week"] {
        assert!(!before.contains_key(id));
    }
    LEDGER_CHANGES.with(|count| count.set(0));
    let unchanged = capture_view(&incomplete);
    assert_eq!(unchanged["offer"], initial["offer"]);
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 0);

    let rejected = capture_view(&view);
    assert_eq!(rejected["offer"], initial["offer"]);
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
    let saved = Ledger::load(dir.path()).unwrap();
    assert!(
        saved
            .claude_page
            .unwrap()
            .why
            .contains("do not fit the last ones")
    );
    assert!(saved.unavailable.contains("duet-day"));
    assert_eq!(saved.failures["duet-day"].at, at);
    assert!(saved.failures["duet-day"].passive);
    for _ in 0..20 {
        assert_eq!(capture_view(&view)["offer"], initial["offer"]);
    }
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 1);
    let history = crate::leftover::load(dir.path());
    for id in ["duet-day", "duet-week"] {
        assert_eq!(saved.usage.observed_at(id), None);
        let reading = &view.duet[id];
        assert_eq!(
            history[id],
            vec![crate::leftover::Level::new(
                at,
                reading.remaining_bps.into(),
                reading.reset_at
            )]
        );
    }

    // Other numbers from the same second are still recorded.
    view.duet.get_mut("duet-day").unwrap().remaining_bps = 6000;
    capture_view(&view);
    assert_eq!(LEDGER_CHANGES.with(|count| count.get()), 2);
}

#[test]
fn a_receipt_that_cannot_be_read_as_a_claim_keeps_its_file_time_hold() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "ready");

    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("offers")).unwrap();
    let path = receipt(d.path(), 1200);
    fs::write(&path, "not a claim").unwrap();
    let written = std::time::UNIX_EPOCH + std::time::Duration::from_secs(60);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(written)
        .unwrap();

    assert_eq!(reserve(&l, d.path(), &view, &mut e, 131).unwrap(), None);
    assert_eq!(e.state(131), "review");
    assert_eq!(e.claim.as_ref().unwrap().requested_at, 60);
    assert_eq!(e.hold("claude", 131), Some(150));
    assert_eq!(e.hold("claude", 150), None);
}

#[test]
fn reserve_reports_the_path_and_remedy_for_a_receipt_that_is_not_a_file() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    assert_eq!(e.state(131), "ready");

    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");
    fs::create_dir(&dir).unwrap();
    let path = receipt(d.path(), 1200);
    let expected = format!(
        "offer receipt path {} is not a regular file; remove it and retry",
        path.display()
    );

    fs::create_dir(&path).unwrap();
    let error = reserve(&l, d.path(), &view, &mut e, 131).unwrap_err();
    assert_eq!(error.to_string(), expected);
    assert!(e.claim.is_none());

    #[cfg(unix)]
    {
        fs::remove_dir(&path).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim");
        fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        let error = reserve(&l, d.path(), &view, &mut e, 131).unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert!(e.claim.is_none());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    }
}

#[cfg(unix)]
#[test]
fn reserve_rejects_a_receipt_linked_to_another_file() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::write(&victim, "keep").unwrap();
    fs::create_dir(d.path().join("offers")).unwrap();
    let path = receipt(d.path(), 1200);
    fs::hard_link(&victim, &path).unwrap();

    let error = reserve(&l, d.path(), &view, &mut e, 131).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "offer receipt path {} has multiple links; remove it and retry",
            path.display()
        )
    );
    assert!(e.claim.is_none());
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

#[test]
fn a_missing_reset_marker_skips_the_state_directory_check() {
    let d = tempfile::tempdir().unwrap();
    META_STATS.with(|count| count.set(0));
    for _ in 0..20 {
        assert!(!by_itself(d.path()));
    }
    assert_eq!(META_STATS.with(|count| count.get()), 20);

    touch(d.path()).unwrap();
    META_STATS.with(|count| count.set(0));
    assert!(by_itself(d.path()));
    assert_eq!(META_STATS.with(|count| count.get()), 2);
}

#[test]
fn touching_the_reset_marker_stats_it_only_once() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join(OWN);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3_605);

    META_STATS.with(|count| count.set(0));
    touch(d.path()).unwrap();
    assert_eq!(META_STATS.with(|count| count.get()), 1);

    for _ in 0..20 {
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        touch(d.path()).unwrap();
    }
    assert_eq!(META_STATS.with(|count| count.get()), 21);

    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    META_STATS.with(|count| count.set(0));
    for _ in 0..20 {
        assert!(touch(d.path()).is_err());
    }
    assert_eq!(META_STATS.with(|count| count.get()), 20);
}

#[cfg(unix)]
#[test]
fn an_offer_lock_that_cannot_be_opened_is_not_called_a_check_in_progress() {
    use std::os::unix::fs::PermissionsExt;

    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("offers.lock");
    fs::write(&path, "").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();

    let error = offer_lock_path(d.path()).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not open offer lock {}; check its permissions and retry",
            path.display()
        )
    );

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(offer_lock_path(d.path()).unwrap(), path);
}

#[test]
fn offer_lock_explains_when_the_lock_path_cannot_be_checked() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    let error = offer_lock_path(&state).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not check offer lock path {}; check the state directory and retry",
            state.join("offers.lock").display()
        )
    );
}

#[test]
fn a_state_file_explains_why_read_only_offers_cannot_be_checked() {
    let (p, _, _) = fixture();
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    let error = run(
        &p,
        &state,
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "state path {} is not a directory; remove or replace it and retry",
            state.display()
        )
    );
}

#[test]
fn a_state_file_explains_why_refresh_cannot_proceed() {
    let (p, _, _) = fixture();
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    let error = run(
        &p,
        &state,
        Options {
            refresh: true,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "state path {} is not a directory; remove or replace it and retry",
            state.display()
        )
    );
}

#[test]
fn create_state_names_a_file_blocking_the_state_directory() {
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::write(&state, "not a directory").unwrap();

    assert_eq!(
        create_state(&state).unwrap_err().to_string(),
        format!(
            "state path {} is not a directory; remove or replace it and retry",
            state.display()
        )
    );
}

#[cfg(unix)]
#[test]
fn reserve_explains_when_the_receipt_directory_cannot_be_created() {
    use std::os::unix::fs::PermissionsExt;

    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o555)).unwrap();

    let result = reserve(&l, &state, &view, &mut e, 131);
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();

    let error = result.unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not create offer receipt directory {}; check the state directory and retry",
            state.join("offers").display()
        )
    );
    assert!(e.claim.is_none());
}

#[cfg(unix)]
#[test]
fn a_trailing_slash_does_not_hide_a_linked_state_directory() {
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    touch(outside.path()).unwrap();
    let link = d.path().join("state");
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    let state = link.join("");

    assert!(create_state(&state).is_err());
    assert!(!by_itself(&state));
    assert!(create_state(&outside.path().join("")).is_ok());
}

#[cfg(unix)]
#[test]
fn read_only_offer_checks_do_not_follow_a_linked_state_directory() {
    let (p, mut ledger, view) = fixture();
    let offer = decide(&p, &mut ledger, &view, 100, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    store::change(outside.path(), |saved| {
        saved.claude_offer = Some(offer);
        Ok(())
    })
    .unwrap();
    let state = d.path().join("state");
    std::os::unix::fs::symlink(outside.path(), &state).unwrap();

    let error = run(
        &p,
        &state,
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "state path {} is a symbolic link; remove or replace it and retry",
            state.display()
        )
    );
}

#[cfg(unix)]
#[test]
fn offer_checks_do_not_write_through_a_symlinked_state_directory() {
    let (p, _, mut view) = fixture();
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let state = d.path().join("state");
    std::os::unix::fs::symlink(outside.path(), &state).unwrap();
    let expected = format!(
        "state path {} is a symbolic link; remove or replace it and retry",
        state.display()
    );

    let error = run(
        &p,
        &state,
        Options {
            refresh: true,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap_err();
    assert_eq!(error.to_string(), expected);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);

    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let error = run_with(
        &p,
        &state,
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), expected);
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn reserve_does_not_write_through_a_receipt_directory_swapped_in_during_creation() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");

    let result = reserve_with(&l, d.path(), &view, &mut e, 131, |target| {
        if target == dir.as_path() {
            std::os::unix::fs::symlink(outside.path(), &dir).unwrap();
            Ok(None)
        } else {
            meta(target)
        }
    });
    assert!(result.is_err());
    assert!(e.claim.is_none());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn reserve_explains_when_the_receipt_path_cannot_be_checked() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");
    fs::create_dir(&dir).unwrap();
    let path = receipt(d.path(), 1200);

    let error = reserve_with(&l, d.path(), &view, &mut e, 131, |target| {
        if target == path.as_path() {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into())
        } else {
            meta(target)
        }
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not check offer receipt path {}; check the state directory and retry",
            path.display()
        )
    );
    assert!(e.claim.is_none());
}

#[test]
fn reserve_explains_when_the_receipt_cannot_be_saved() {
    let (p, mut l, mut view) = fixture();
    l.claude_offer = Some(decide(&p, &mut l, &view, 100, true).unwrap());
    view.observed_at = 131;
    l.usage.observe(&p, WEEK, 2000, 12000, 131, 131).unwrap();
    let mut e = decide(&p, &mut l, &view, 131, true).unwrap();
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("offers");
    fs::create_dir(&dir).unwrap();
    let path = receipt(d.path(), 1200);

    let error = reserve_with(&l, d.path(), &view, &mut e, 131, |target| {
        if target == path.as_path() {
            fs::remove_dir(&dir).unwrap();
            fs::write(&dir, "not a directory").unwrap();
            Ok(None)
        } else {
            meta(target)
        }
    })
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not save offer receipt {}; no reset was requested; check the state directory and retry",
            path.display()
        )
    );
    assert!(e.claim.is_none());
}

#[test]
fn duet_readings_that_expire_before_recording_report_invalid_values() {
    let (p, mut l, mut view) = fixture();
    view.duet.get_mut("duet-day").unwrap().reset_at = 105;
    let e = decide(&p, &mut l, &view, 110, true).unwrap();
    assert!(e.matched);
    assert!(!e.duet);
    assert_eq!(
        unread(&view, &e, 110, true),
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    );

    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at - 10;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.get_mut("duet-day").unwrap().reset_at = at - 5;
    view.duet.get_mut("duet-week").unwrap().reset_at = at + 14_000;
    store::change(dir.path(), |ledger| {
        ledger
            .usage
            .observe(&p, WEEK, view.remaining_bps, view.reset_at, at, at)?;
        Ok(())
    })
    .unwrap();
    let payload = serde_json::to_vec(&view).unwrap();
    run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap();
    let missed = Ledger::load(dir.path()).unwrap().claude_page.unwrap();
    assert_eq!(
        missed.why,
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    );
}

#[test]
fn read_only_offer_checks_explain_when_the_state_directory_cannot_be_checked() {
    let (p, _, _) = fixture();
    let d = tempfile::tempdir().unwrap();
    let parent = d.path().join("parent");
    fs::write(&parent, "not a directory").unwrap();
    let state = parent.join("state");

    let error = run(
        &p,
        &state,
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: false,
            pool_sha256: None,
            all_in: false,
        },
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "could not check state directory {}; check the state path and retry",
            state.display()
        )
    );
}

#[test]
fn a_busy_offer_lock_says_how_to_retry() {
    let (p, _, mut view) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let at = now();
    let key = hash(&p).unwrap();
    view.observed_at = at;
    view.reset_at = at + 12_000;
    view.boost_until = Some(at + 30_000);
    view.weekly_expires_at = Some(at + 1_200);
    view.duet.clear();
    let payload = serde_json::to_vec(&view).unwrap();
    let lock_path = dir.path().join("offers.lock");
    fs::write(&lock_path, "").unwrap();
    let _guard = lock(&lock_path).unwrap();

    let error = run_with(
        &p,
        dir.path(),
        Options {
            refresh: false,
            redeem_free: false,
            open_usage: false,
            behind: false,
            capture: true,
            pool_sha256: Some(key),
            all_in: false,
        },
        payload.as_slice(),
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "offer check in progress; wait for it to finish and retry"
    );
}

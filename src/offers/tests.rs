use super::*;
use crate::{quota::recovery::Policy, store::Reservation};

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
        reserve(&p, &l, d.path(), &view, &mut e, 131).unwrap(),
        Some(1200)
    );
    e.claim.as_mut().unwrap().status = "submitted".into();
    l.claude_offer = Some(e);
    (p, l)
}

fn poll(p: &Pool, l: &mut Ledger, id: &str, bps: u16, at: u64) -> u64 {
    let before = l.clone();
    let end = l.balances(p, at)[id]["reset_at"].as_u64().unwrap();
    l.usage.observe(p, id, bps, end, at, at).unwrap();
    let policy = Policy::configured(p, &[], &[id.into()]).unwrap();
    policy.consider(id, &before, l, at);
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
    assert!(!v.due(100));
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
    assert!(!v.valid(100));
}

#[test]
fn claim_requires_two_native_samples_idle_ledger_and_no_earlier_intent() {
    let (p, mut l, mut v) = fixture();
    let d = tempfile::tempdir().unwrap();
    let mut e = decide(&p, &mut l, &v, 100, true).unwrap();
    assert_eq!(e.state(100), "confirming");
    assert!(
        reserve(&p, &l, d.path(), &v, &mut e, 100)
            .unwrap()
            .is_none()
    );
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
        reserve(&p, &l, d.path(), &v, &mut ready, 131).unwrap(),
        Some(1200)
    );
    let bytes = fs::read(receipt(d.path(), 1200)).unwrap();
    assert_eq!(ready.state(131), "unconfirmed");
    assert_eq!(ready.hold("claude", 132), Some(221));
    assert_eq!(ready.hold("other", 132), None);
    assert_eq!(ready.hold("claude", 221), None);
    assert_eq!(
        reserve(&p, &l, d.path(), &v, &mut interrupted, 132).unwrap(),
        None
    );
    assert_eq!(interrupted.state(132), "review");
    assert_eq!(fs::read(receipt(d.path(), 1200)).unwrap(), bytes);
}

#[test]
fn repeat_reserve_scans_companion_balances_once() {
    let (p, mut l, mut v) = fixture();
    let d = tempfile::tempdir().unwrap();
    let e = decide(&p, &mut l, &v, 100, true).unwrap();
    l.claude_offer = Some(e);
    v.observed_at = 131;
    let ready = decide(&p, &mut l, &v, 131, true).unwrap();
    BALANCE_SCANS.with(|n| n.set(0));
    let mut first = ready.clone();
    assert_eq!(
        reserve(&p, &l, d.path(), &v, &mut first, 131).unwrap(),
        Some(1200)
    );
    assert_eq!(BALANCE_SCANS.with(|n| n.get()), 1);
    let mut second = ready;
    assert_eq!(
        reserve(&p, &l, d.path(), &v, &mut second, 132).unwrap(),
        None
    );
    assert_eq!(BALANCE_SCANS.with(|n| n.get()), 1);
}

#[test]
fn only_two_distinct_fresh_post_request_readings_can_restore_each_meter() {
    let (p, mut l) = claimed();
    l.cooldowns.insert("claude".into(), 12000);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 135), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 9800, 160), 20);
    assert_eq!(l.cooldowns.get("claude"), Some(&12000));
    assert_eq!(poll(&p, &mut l, WEEK, 9900, 165), 98);
    assert!(!l.cooldowns.contains_key("claude"));
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 170), 98);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 210), 98);
    assert_eq!(poll(&p, &mut l, "fable", 10000, 215), 80);
    assert_eq!(poll(&p, &mut l, "fable", 9900, 245), 99);
    assert_eq!(poll(&p, &mut l, "claude-short", 9900, 250), 40);
    assert_eq!(poll(&p, &mut l, "claude-short", 10000, 280), 99);
}

#[test]
fn pre_request_samples_weak_signals_or_new_charges_never_lift_a_hold() {
    let (p, mut l) = claimed();
    // Simulate an ordinary rolling return pending prior to the claim.
    let evidence = l.claude_offer.take();
    assert_eq!(poll(&p, &mut l, WEEK, 0, 131), 0);
    assert_eq!(poll(&p, &mut l, WEEK, 9900, 131), 0);
    l.claude_offer = evidence;
    l.cooldowns.insert("claude".into(), 12000);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 162), 0);
    assert_eq!(poll(&p, &mut l, WEEK, 9400, 170), 0);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 200), 0);
    assert_eq!(poll(&p, &mut l, WEEK, 9600, 230), 96);
    let (p, mut l) = claimed();
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 140), 20);
    l.usage.charge(&p, "writer", 155).unwrap();
    l.cooldowns.insert("claude".into(), 12000);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 171), 17);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 201), 17);
    assert_eq!(l.cooldowns.get("claude"), Some(&12000));
}

#[test]
fn different_pool_and_unconfirmed_press_never_unlock_credit() {
    let (mut p, mut l) = claimed();
    let mut second = l.clone();
    second
        .claude_offer
        .as_mut()
        .unwrap()
        .claim
        .as_mut()
        .unwrap()
        .status = "unconfirmed".into();
    assert_eq!(poll(&p, &mut second, WEEK, 10000, 140), 20);
    assert_eq!(poll(&p, &mut second, WEEK, 10000, 170), 20);
    p.groups.get_mut("claude").unwrap().limit += 1;
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 140), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 170), 20);
    assert_eq!(
        l.claude_offer.as_ref().unwrap().deadline(&p, WEEK, 170),
        None
    );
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
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 150), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 180), 20);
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
    assert_eq!(reserve(&p, &l, d.path(), &view, &mut e, 160).unwrap(), None);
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
        (e.duet, unread(&view, &e, current))
    };
    assert!(why(&|_| (), true).0);
    for (change, current, part) in [
        (&|v: &mut Panel| v.duet.clear(), true, "shows no numbers"),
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
    ] as [(&dyn Fn(&mut Panel), _, _); 4]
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
fn a_free_reset_is_shown_until_it_is_used_or_ends() {
    let (p, mut l, view) = fixture();
    let mut e = decide(&p, &mut l, &view, 100, true).unwrap();
    let sha = hash(&p).unwrap();
    let shown = Some(json!({"use_by":1200,"read_at":100}));
    assert_eq!(e.free_reset(&sha, 1199), shown);
    assert_eq!(e.free_reset(&sha, 1200), None);
    assert_eq!(e.free_reset("another", 100), None);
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
fn a_reader_that_closes_early_is_not_called_malformed() {
    for input in ["", "\n"] {
        assert_eq!(
            capture(input.as_bytes()).unwrap_err().to_string(),
            "browser reader closed without a reading; run it again"
        );
    }
    assert_eq!(
        capture(&b"{\"version\":1,"[..]).unwrap_err().to_string(),
        "invalid offer reading"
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
        companions: Map::new(),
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
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 145), 20);
    assert_eq!(poll(&p, &mut l, WEEK, 10000, 175), 20);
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

use super::*;

fn pool(window: Value) -> Pool {
    // Only a plan can have an estimated window.
    let billing = if window.get("estimate").is_some() {
        "subscription"
    } else {
        "local"
    };
    let p: Pool = serde_json::from_value(json!({
        "version":1, "default":"run",
        "windows":{"cap":window},
        "groups":{"cpu":{"slots":3,"billing":billing,"limit":999,"windows":["cap"]}},
        "resources":{
            "a":{"group":"cpu","units":2,"command":["a"],"context_bytes":1,"windows":["cap"]},
            "b":{"group":"cpu","units":1,"command":["b"],"context_bytes":1}
        },
        "actions":{"run":{"writer":"a"}}
    }))
    .unwrap();
    p.validate().unwrap();
    p
}

#[test]
fn shared_overlap_is_atomic_and_charges_each_window_once() -> Result<()> {
    let mut p = pool(json!({"kind":"periodic","limit":8,"seconds":100}));
    p.windows.insert(
        "promo".into(),
        Window::Expires {
            limit: 3,
            expires_at: 50,
        },
    );
    p.resources
        .get_mut("a")
        .unwrap()
        .windows
        .push("promo".into());
    let mut usage = Usage::default();
    assert_eq!(usage.priority(&p, "a", 0), Some(50));
    usage.charge(&p, "a", 0)?;
    usage.charge(&p, "b", 1)?;
    let report = usage.report(&p, 1);
    assert_eq!(report["cap"]["used"], 3);
    assert_eq!(report["promo"]["remaining"], 1);
    assert_eq!(usage.priority(&p, "a", 1), None);
    assert!(usage.charge(&p, "a", 1).is_err());
    assert_eq!(usage.report(&p, 1), report);
    assert_eq!(usage.report(&p, 50)["promo"]["remaining"], 0);
    assert_eq!(usage.report(&p, 50)["promo"]["expired"], true);
    assert_eq!(usage.report(&p, 100)["cap"]["remaining"], 8);
    assert!(usage.charge(&p, "a", 100).is_err());
    Ok(())
}

#[test]
fn periodic_anchors_extend_in_both_directions() -> Result<()> {
    let mut p = pool(json!({"kind":"periodic","limit":2,"seconds":10,"anchor":103}));
    let window = p.windows["cap"];
    assert_eq!(window.period(0)?, (0, 3));
    assert_eq!(window.period(3)?, (3, 13));
    assert_eq!(window.period(102)?, (93, 103));
    assert_eq!(window.period(103)?, (103, 113));
    assert!(window.period(u64::MAX).is_err());
    let mut usage = Usage::default();
    usage.charge(&p, "a", 2)?;
    assert!(usage.charge(&p, "b", 2).is_err());
    usage.charge(&p, "a", 3)?;
    p.windows.insert(
        "cap".into(),
        Window::Periodic {
            limit: 3,
            seconds: 10,
            anchor: 3,
        },
    );
    assert_eq!(usage.report(&p, 4)["cap"]["remaining"], 1);
    usage.charge(&p, "b", 4)?;
    assert!(usage.charge(&p, "b", 3).is_err());
    p.windows.insert(
        "cap".into(),
        Window::Periodic {
            limit: 30,
            seconds: 20,
            anchor: 3,
        },
    );
    assert!(usage.charge(&p, "a", 50).is_err());
    assert!(usage.report(&p, 50)["cap"]["error"].is_string());
    Ok(())
}

#[test]
fn utc_calendar_includes_leap_years_and_century_exceptions() -> Result<()> {
    let p = pool(json!({"kind":"monthly","limit":2}));
    for (start, end) in [
        (0, 2_678_400),                   // Jan 1970
        (1_706_745_600, 1_709_251_200),   // Feb 2024
        (1_733_011_200, 1_735_689_600),   // Dec 2024
        (4_105_123_200, 4_107_542_400),   // Feb 2100
        (13_572_144_000, 13_574_649_600), // Feb 2400
    ] {
        assert_eq!(month(start)?, (start, end));
        assert_eq!(month(end - 1)?, (start, end));
        let mut usage = Usage::default();
        usage.charge(&p, "a", start)?;
        assert!(usage.charge(&p, "b", end - 1).is_err());
        usage.charge(&p, "b", end)?;
        assert_eq!(usage.report(&p, end)["cap"]["remaining"], 1);
    }
    assert!(month(u64::MAX).is_err());
    Ok(())
}

#[test]
fn rolling_releases_per_second_and_survives_restart() -> Result<()> {
    let p = pool(json!({"kind":"rolling","limit":5,"seconds":18000}));
    let mut usage = Usage::default();
    assert_eq!(usage.priority(&p, "a", 0), Some(18_000));
    usage.charge(&p, "a", 0)?;
    usage.charge(&p, "b", 0)?;
    usage.charge(&p, "a", 10)?;
    assert_eq!(usage.0["cap"].events.len(), 2);
    assert!(usage.charge(&p, "b", 17_999).is_err());
    let mut reloaded: Usage = serde_json::from_slice(&serde_json::to_vec(&usage)?)?;
    assert_eq!(reloaded.report(&p, 18_000)["cap"]["remaining"], 3);
    assert_eq!(reloaded.priority(&p, "a", 18_000), Some(18_010));
    reloaded.charge(&p, "b", 18_000)?;
    assert_eq!(reloaded.0["cap"].events.front(), Some(&(10, 2)));
    // One that reads an earlier clock counts for as long as the last one before it.
    reloaded.charge(&p, "b", 17_999)?;
    assert_eq!(reloaded.0["cap"].events.back(), Some(&(18_000, 2)));
    assert_eq!(reloaded.report(&p, 36_000)["cap"]["remaining"], 5);
    assert_eq!(reloaded.priority(&p, "b", 36_000), Some(54_000));
    reloaded.charge(&p, "b", 36_000)?;
    assert_eq!(reloaded.0["cap"].events.len(), 1);
    reloaded.0.get_mut("cap").unwrap().events.clear();
    assert!(reloaded.charge(&p, "b", 36_001).is_err());
    Ok(())
}

/// Nobody can tell whether the clock is wrong now or was wrong before.
#[test]
fn a_limit_opens_again_with_its_next_period_after_a_clock_that_was_far_ahead() -> Result<()> {
    const DAY: u64 = 86_400;
    let monthly = json!({"kind":"monthly","limit":5});
    let periodic = json!({"kind":"periodic","limit":5,"seconds":30 * DAY,"anchor":0});
    let rolling = json!({"kind":"rolling","limit":5,"seconds":5 * 3600});
    for window in [monthly, periodic, rolling] {
        let p = pool(window.clone());
        let left = |u: &Usage, at| u.remaining(&p, "cap", at).unwrap();
        let (now, later) = (1000 * DAY + 10, 2000 * DAY + 10);
        let mut u = Usage::default();
        u.charge(&p, "a", later)?;
        // What was used in this period before that is not known.
        assert_eq!(left(&u, now), 0, "{window}");
        assert!(u.charge(&p, "b", now).is_err(), "{window}");
        u.by_clock(now);
        let mut u: Usage = serde_json::from_slice(&serde_json::to_vec(&u)?)?;
        let row = &u.report(&p, now + 60)["cap"];
        assert_eq!(row["error"], Value::Null, "{window}");
        assert!(row["reset_at"].as_u64().unwrap() <= now + 31 * DAY, "{row}");
        assert_eq!(left(&u, now + 40 * DAY), 5, "{window}");
        u.charge(&p, "b", now + 40 * DAY)?;
        assert_eq!(left(&u, now + 40 * DAY), 4, "{window}");
        // It was right then and is wrong now, and somebody puts it right.
        assert_eq!(left(&u, later + 1), 3, "{window}");
        u.charge(&p, "a", later + 1)?;
        assert_eq!(left(&u, later + 2), 1, "{window}");
        assert_eq!(left(&u, later + 40 * DAY), 5, "{window}");
        assert!(!serde_json::to_string(&u)?.contains("ahead"));
    }
    Ok(())
}

#[test]
fn observations_never_refund_a_reservation_or_revive_an_expired_period() -> Result<()> {
    let mut p = pool(json!({"kind":"observed","limit":11,"max_age_seconds":30}));
    let mut u = Usage::default();
    assert!(u.charge(&p, "a", 100).is_err());
    assert_eq!(u.report(&p, 100)["cap"]["remaining"], 0);
    u.observe(&p, "cap", 5000, 200, 100, 100)?;
    assert_eq!(u.report(&p, 100)["cap"]["remaining"], 5);
    assert_eq!(u.priority(&p, "a", 100), Some(200));
    u.charge(&p, "a", 105)?;
    u.observe(&p, "cap", 5000, 200, 100, 106)?; // replay
    u.observe(&p, "cap", 10000, 200, 110, 111)?; // higher sample
    assert_eq!(u.report(&p, 111)["cap"]["remaining"], 3);
    u.observe(&p, "cap", 2000, 200, 120, 120)?;
    let mut u: Usage = serde_json::from_slice(&serde_json::to_vec(&u)?)?;
    assert_eq!(u.report(&p, 149)["cap"]["remaining"], 2);
    assert!(u.charge(&p, "b", 150).is_err());
    let stale = u.report(&p, 150);
    assert_eq!(stale["cap"]["observed_at"], 120);
    assert_eq!(stale["cap"]["reset_at"], 200);
    assert_eq!(stale["cap"]["remaining"], 0);
    u.observe(&p, "cap", 10000, 200, 198, 198)?;
    assert_eq!(u.report(&p, 199)["cap"]["remaining"], 2);
    assert!(u.charge(&p, "b", 200).is_err());
    assert!(u.observe(&p, "cap", 10000, 300, 199, 200).is_err());
    u.observe(&p, "cap", 10000, 300, 200, 200)?;
    assert_eq!(u.report(&p, 200)["cap"]["remaining"], 11);
    p.windows.insert(
        "cap".into(),
        Window::Observed {
            limit: 22,
            max_age_seconds: 30,
            estimate: false,
        },
    );
    assert!(u.charge(&p, "b", 201).is_err());
    assert!(u.observe(&p, "cap", 10000, 300, 201, 201).is_err());
    Ok(())
}

#[test]
fn a_limit_the_plan_does_not_have_is_no_end_to_spend_by() -> Result<()> {
    let mut p = pool(json!({"kind":"observed","limit":11,"max_age_seconds":300}));
    p.groups.get_mut("cpu").unwrap().billing = "subscription".into();
    p.windows.insert(
        "week".into(),
        Window::Observed {
            limit: 11,
            max_age_seconds: 300,
            estimate: false,
        },
    );
    p.groups
        .get_mut("cpu")
        .unwrap()
        .windows
        .extend(["week".into()]);
    let mut u = Usage::default();
    u.apply_absent(&p, "cap", 100, 100);
    u.observe(&p, "week", 10_000, 100 + 3 * 86_400, 100, 100)?;
    assert_eq!(u.left_and_end(&p, "cap", 100), (11, None));
    assert_eq!(u.left_and_end(&p, "week", 100).1, Some(100 + 3 * 86_400));
    Ok(())
}

#[test]
fn a_hosted_subscription_still_confirms_a_moved_reset() -> Result<()> {
    let window = json!({"kind":"observed","limit":10,"max_age_seconds":500});
    let mut p = pool(window);
    p.groups.get_mut("cpu").unwrap().billing = "subscription".into();
    for worker in p.resources.values_mut() {
        worker.probe = true;
        worker.target = Some(serde_json::from_value(json!({
            "kind":"hosted_session","provider":"claude"
        }))?);
    }
    p.validate()?;
    let mut u = Usage::default();
    u.observe(&p, "cap", 0, 1000, 900, 900)?;
    u.observe(&p, "cap", 10_000, 19_000, 950, 950)?;
    assert_eq!(u.report(&p, 950)["cap"]["remaining"], 0);
    assert_eq!(u.report(&p, 950)["cap"]["doubt"], true);
    u.observe(&p, "cap", 10_000, 19_000, 980, 980)?;
    assert_eq!(u.report(&p, 980)["cap"]["remaining"], 10);
    Ok(())
}

#[test]
fn a_local_credit_beside_a_cloud_session_still_holds_a_moved_reset() -> Result<()> {
    let window = json!({"kind":"observed","limit":10,"max_age_seconds":500});
    let mut p = pool(window);
    p.groups.get_mut("cpu").unwrap().billing = "subscription".into();
    p.groups.insert(
        "cloud".into(),
        serde_json::from_value(json!({
            "slots":1,"billing":"credit","limit":20,"windows":["cap"]
        }))?,
    );
    p.resources.insert(
        "desk".into(),
        serde_json::from_value(json!({
            "group":"cloud","units":1,"command":["true"],"context_bytes":1
        }))?,
    );
    p.resources.insert(
        "cloud".into(),
        serde_json::from_value(json!({
            "group":"cloud","units":1,"command":["true"],"context_bytes":1,"probe":true,
            "target":{"kind":"hosted_session","provider":"devin"}
        }))?,
    );
    p.validate()?;
    let mut u = Usage::default();
    u.observe(&p, "cap", 0, 1000, 900, 900)?;
    let moved = u.observe(&p, "cap", 10_000, 19_000, 950, 950);
    assert!(
        moved
            .as_ref()
            .is_err_and(|error| error.to_string().contains("conflicting reset")),
        "{moved:?}"
    );
    assert_eq!(u.report(&p, 950)["cap"]["remaining"], 0);
    Ok(())
}

#[test]
fn an_estimated_window_lets_work_go_on_without_a_reading() -> Result<()> {
    let window = |estimate: bool| json!({"kind":"observed","limit":11,"max_age_seconds":30,"estimate":estimate});
    let p = pool(window(true));
    let mut u = Usage::default();
    // Never read. Whatever ends at a known time goes first.
    assert_eq!(u.priority(&p, "a", 100), Some(100 + WEEK));
    u.charge(&p, "a", 100)?;
    assert_eq!(
        u.report(&p, 100)["cap"]["error"],
        "missing observation for cap"
    );

    // Too old, but still in its period. What is used counts on.
    u.observe(&p, "cap", 5000, 200, 101, 101)?;
    u.charge(&p, "a", 190)?;
    assert_eq!(u.priority(&p, "a", 190), Some(200));
    assert_eq!(
        u.report(&p, 190)["cap"]["error"],
        "stale observation for cap"
    );
    u.charge(&p, "a", 191)?;
    let out = u.charge(&p, "a", 192).unwrap_err().to_string();
    assert_eq!(out, "quota exhausted in window cap");

    // It has started over, and nobody has read it since.
    u.charge(&p, "a", 200)?;
    u.observe(&p, "cap", 5000, 300, 201, 201)?;
    // Turning it off keeps what was used.
    let strict = pool(window(false));
    u.charge(&strict, "a", 202)?;
    assert!(u.charge(&strict, "a", 299).is_err());
    u.charge(&p, "a", 299)?;
    Ok(())
}

#[test]
fn only_a_subscription_can_have_an_estimated_window() -> Result<()> {
    let mut p = pool(json!({"kind":"observed","limit":11,"max_age_seconds":30,"estimate":true}));
    for (billing, fine) in [
        ("subscription", true),
        ("credit", false),
        ("api", false),
        ("local", false),
    ] {
        for group in p.groups.values_mut() {
            group.billing = billing.into();
        }
        assert_eq!(validate(&p).is_ok(), fine, "{billing}");
    }
    Ok(())
}

#[test]
fn idle_deadlines_can_slide_only_until_provider_usage_begins() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":100,"max_age_seconds":60}));
    let mut u = Usage::default();
    u.observe(&p, "cap", 10_000, 200, 100, 100)?;
    u.observe(&p, "cap", 10_000, 205, 105, 105)?;
    assert_eq!(u.priority(&p, "a", 105), Some(205));
    assert_eq!(u.report(&p, 105)["cap"]["remaining"], 100);
    assert!(u.observe(&p, "cap", 10_000, 204, 106, 106).is_err());
    assert!(u.observe(&p, "cap", 10_000, 300, 204, 205).is_err());
    u.observe(&p, "cap", 8_000, 210, 110, 110)?;
    assert_eq!(u.report(&p, 110)["cap"]["remaining"], 80);
    assert!(u.observe(&p, "cap", 7_000, 211, 111, 111).is_err());
    // A transient high report cannot make the same window idle again.
    u.observe(&p, "cap", 10_000, 210, 112, 112)?;
    assert!(u.observe(&p, "cap", 10_000, 213, 113, 113).is_err());
    assert!(u.observe(&p, "cap", 9_000, 213, 113, 113).is_err());
    assert_eq!(u.report(&p, 113)["cap"]["remaining"], 80);
    Ok(())
}

#[test]
fn first_provider_debit_preserves_local_spend_across_restart() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":100,"max_age_seconds":60}));
    let mut u = Usage::default();
    u.observe(&p, "cap", 10_000, 200, 100, 100)?;
    u.charge(&p, "a", 105)?;
    let mut u: Usage = serde_json::from_slice(&serde_json::to_vec(&u)?)?;
    assert_eq!(u.report(&p, 105)["cap"]["observed_remaining_bps"], 10_000);
    assert!(u.observe(&p, "cap", 10_000, 206, 106, 106).is_err());
    assert!(u.observe(&p, "cap", 9_900, 206, 100, 106).is_err());
    u.observe(&p, "cap", 9_900, 207, 107, 107)?;
    let row = &u.report(&p, 107)["cap"];
    assert_eq!(row["remaining"], 98);
    assert_eq!(row["observed_remaining_bps"], 9_900);
    assert_eq!(row["reset_at"], 207);
    assert!(u.observe(&p, "cap", 9_800, 208, 108, 108).is_err());
    u.observe(&p, "cap", 10_000, 307, 207, 207)?;
    assert_eq!(u.report(&p, 207)["cap"]["remaining"], 100);
    Ok(())
}

#[test]
fn invalid_samples_leave_balances_intact() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":u64::MAX,"max_age_seconds":10}));
    let mut u = Usage::default();
    u.observe(&p, "cap", 10000, 100, 50, 50)?;
    assert_eq!(u.report(&p, 50)["cap"]["remaining"], u64::MAX);
    u.charge(&p, "b", 53)?;
    let first = json!(u);
    for (bps, reset, sample, now) in [
        (10001, 100, 54, 54),
        (0, 100, 60, 54),
        (0, 100, 50, 60),
        (0, 100, 49, 55),
        (0, 100, 51, 54),
        (0, 100, 50, 51),
        (10_000, 101, 54, 54),
        (0, 90, 54, 54),
        (0, 100, 100, 100),
    ] {
        assert!(u.observe(&p, "cap", bps, reset, sample, now).is_err());
    }
    assert!(u.observe(&p, "other", 500, 100, 54, 54).is_err());
    assert_eq!(json!(u), first);
    Ok(())
}

#[test]
fn invalid_configuration_cannot_be_charged() {
    let mut p = pool(json!({"kind":"rolling","limit":2,"seconds":1}));
    let mut u = Usage::default();
    assert!(u.observe(&p, "cap", 500, 100, 54, 54).is_err());
    assert!(u.charge(&p, "a", u64::MAX).is_err());
    p.windows.insert(
        "cap".into(),
        Window::Rolling {
            limit: 2,
            seconds: 0,
        },
    );
    assert!(validate(&p).is_err());
    p.windows.clear();
    assert!(validate(&p).is_err());
    assert!(u.charge(&p, "a", 0).is_err());
    assert!(u.is_empty());
}

#[test]
fn unbound_observed_window_marks_display_only_without_repurposing_effective_balance() -> Result<()>
{
    let bound: Pool = serde_json::from_value(json!({
        "version":1, "default":"run",
        "windows":{"week":{"kind":"observed","limit":100,"max_age_seconds":60}},
        "groups":{
            "paid":{"slots":2,"billing":"credit","limit":999,"windows":["week"]},
            "preview":{"slots":2,"billing":"local","limit":999,"windows":[]}
        },
        "resources":{
            "paid_w":{"group":"paid","units":10,"command":["paid"],"context_bytes":1},
            "free_w":{"group":"preview","units":1,"command":["free"],"context_bytes":1}
        },
        "actions":{"run":{"writer":"free_w"}}
    }))
    .unwrap();
    bound.validate().unwrap();
    let mut unbound = bound.clone();
    unbound.groups.get_mut("paid").unwrap().windows.clear();
    unbound.validate().unwrap();

    // No observation: marked display_only with missing-observation error, never false availability.
    let mut u = Usage::default();
    let unread = &u.report(&unbound, 100)["week"];
    assert_eq!(unread["display_only"], true);
    assert_eq!(unread["used"], Value::Null);
    assert_eq!(unread["remaining"], 0);
    assert_eq!(unread["observed_remaining_bps"], Value::Null);
    assert_eq!(unread["error"], "missing observation for week");

    // Partially used provider reading (90% left) followed by local debits exhausting effective balance.
    u.observe(&bound, "week", 9_000, 700_000, 100, 100)?;
    for i in 0..9 {
        u.charge(&bound, "paid_w", 101 + i)?;
    }
    assert_eq!(u.remaining(&bound, "week", 110)?, 0);
    assert!(u.report(&bound, 110)["week"]["display_only"].is_null());

    // Unbind window (workers with no metered window have no window); fresh provider reading says 80% left.
    assert!(u.charge(&unbound, "free_w", 111).is_ok());
    u.observe(&unbound, "week", 8_000, 700_000, 120, 120)?;
    let fresh = &u.report(&unbound, 120)["week"];
    assert_eq!(fresh["used"], 100);
    assert_eq!(fresh["remaining"], 0);
    assert_eq!(fresh["observed_remaining_bps"], 8_000);
    assert_eq!(fresh["observed_at"], 120);
    assert_eq!(fresh["error"], Value::Null);
    assert_eq!(fresh["expired"], false);
    assert_eq!(fresh["display_only"], true);

    // Stale and expired readings preserve existing validity fields alongside display_only.
    let stale = &u.report(&unbound, 180)["week"];
    assert_eq!(stale["used"], Value::Null);
    assert_eq!(stale["remaining"], 0);
    assert_eq!(stale["expired"], false);
    assert_eq!(stale["error"], "stale observation for week");
    assert_eq!(stale["display_only"], true);

    let expired = &u.report(&unbound, 700_000)["week"];
    assert_eq!(expired["used"], Value::Null);
    assert_eq!(expired["remaining"], 0);
    assert_eq!(expired["expired"], true);
    assert_eq!(expired["error"], "stale observation for week");
    assert_eq!(expired["display_only"], true);

    // Reattachment to paid route keeps eligibility/charge blocked and omits display_only.
    assert_eq!(u.remaining(&bound, "week", 125)?, 0);
    assert_eq!(u.priority(&bound, "paid_w", 125), None);
    assert!(u.charge(&bound, "paid_w", 125).is_err());
    let reattached = &u.report(&bound, 125)["week"];
    assert_eq!(reattached["used"], 100);
    assert_eq!(reattached["remaining"], 0);
    assert!(reattached["display_only"].is_null());
    Ok(())
}

#[test]
fn refusal_leaves_other_debits_and_new_periods_alone() -> Result<()> {
    let mut p = pool(json!({"kind":"periodic","limit":8,"seconds":100}));
    p.windows
        .insert("month".into(), Window::Monthly { limit: 8 });
    p.groups
        .get_mut("cpu")
        .unwrap()
        .windows
        .push("month".into());
    let mut u = Usage::default();
    u.charge(&p, "b", 97)?;
    u.charge(&p, "a", 98)?;
    let debit = u.debit(&p, "a", 98);
    u.charge(&p, "b", 99)?;
    u.refund(debit, &BTreeSet::new(), 99);
    // The resource and its group both name cap.
    assert_eq!(u.remaining(&p, "cap", 99)?, 6);
    assert_eq!(u.remaining(&p, "month", 99)?, 6);

    u.charge(&p, "a", 99)?;
    let debit = u.debit(&p, "a", 99);
    u.charge(&p, "a", 100)?;
    u.refund(debit, &BTreeSet::new(), 100);
    assert_eq!(u.remaining(&p, "cap", 100)?, 6);
    assert_eq!(u.remaining(&p, "month", 100)?, 4);
    Ok(())
}

#[test]
fn refusal_only_subtracts_from_the_original_rolling_bucket() -> Result<()> {
    let p = pool(json!({"kind":"rolling","limit":10,"seconds":30000}));
    let mut u = Usage::default();
    u.charge(&p, "a", 6)?;
    let first = u.debit(&p, "a", 6);
    u.charge(&p, "b", 7)?;
    u.charge(&p, "a", 9)?;
    let last = u.debit(&p, "a", 9);
    let mut u: Usage = serde_json::from_value(json!(u))?;
    u.refund(first, &BTreeSet::new(), 10);
    assert_eq!(u.0["cap"].events, [(7, 1), (9, 2)]);
    u.refund(last, &BTreeSet::new(), 10);
    assert_eq!(u.remaining(&p, "cap", 30_006)?, 9);
    assert_eq!(u.remaining(&p, "cap", 30_007)?, 10);

    u.charge(&p, "a", 30_008)?;
    let old = u.debit(&p, "a", 30_008);
    u.charge(&p, "a", 60_008)?;
    u.refund(old, &BTreeSet::new(), 60_008);
    assert_eq!(u.remaining(&p, "cap", 60_008)?, 8);
    Ok(())
}

#[test]
fn refusal_needs_exact_local_units_and_the_same_reading() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":10,"max_age_seconds":60}));
    let mut u = Usage::default();
    u.observe(&p, "cap", 8000, 200, 100, 100)?;
    u.charge(&p, "a", 101)?;
    let debit = u.debit(&p, "a", 101);
    u.refund(debit, &BTreeSet::new(), 101);
    assert_eq!(u.remaining(&p, "cap", 101)?, 8);
    assert!(!u.charged_after("cap", 100));

    u.charge(&p, "a", 102)?;
    let debit = u.debit(&p, "a", 102);
    u.charge(&p, "b", 103)?;
    u.refund(debit, &BTreeSet::new(), 103);
    assert_eq!(u.remaining(&p, "cap", 103)?, 7);
    assert_eq!(u.0["cap"].observation.unwrap().local_units, Some(1));
    assert!(u.charged_after("cap", 102));

    u.charge(&p, "a", 104)?;
    let debit = u.debit(&p, "a", 104);
    u.observe(&p, "cap", 3000, 200, 104, 104)?;
    let fresh = json!(u);
    u.refund(debit, &BTreeSet::new(), 105);
    assert_eq!(json!(u), fresh);

    // An old ledger knows the last charge time but not the sum.
    let mut old = fresh;
    old["cap"]["observation"]["local_units"] = Value::Null;
    let mut u: Usage = serde_json::from_value(old)?;
    u.charge(&p, "a", 106)?;
    let debit = u.debit(&p, "a", 106);
    let before = json!(u);
    u.refund(debit, &BTreeSet::new(), 107);
    assert_eq!(json!(u), before);
    Ok(())
}

#[test]
fn an_estimate_cannot_return_units_without_current_evidence() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":8,"max_age_seconds":10,"estimate":true}));
    let mut u = Usage::default();
    u.charge(&p, "a", 100)?;
    let missing = u.debit(&p, "a", 100);
    u.observe(&p, "cap", 10000, 200, 100, 100)?;
    u.charge(&p, "a", 100)?;
    let blocked = u.debit(&p, "a", 100);
    u.charge(&p, "a", 101)?;
    let stale = u.debit(&p, "a", 101);
    let before = json!(u);
    u.refund(missing, &BTreeSet::new(), 102);
    u.refund(blocked, &BTreeSet::from(["cap".to_owned()]), 102);
    u.refund(stale, &BTreeSet::new(), 110);
    assert_eq!(json!(u), before);
    Ok(())
}

#[test]
fn a_shared_window_is_read_once_until_it_is_charged() -> Result<()> {
    let mut p = pool(json!({"kind":"rolling","limit":10_000,"seconds":3600}));
    for n in 0..200 {
        p.resources
            .insert(format!("w{n}"), p.resources["b"].clone());
    }
    let mut usage = Usage::default();
    for at in 0..50 {
        usage.charge(&p, "a", at)?;
    }
    BALANCE_WALKS.set(0);
    for n in 0..200 {
        let key = if n == 0 { "a".into() } else { format!("w{n}") };
        assert_eq!(usage.remaining(&p, "cap", 50)?, 10_000 - 100);
        let _ = usage.priority(&p, &key, 50);
        let _ = usage.window_deadline(&p, "cap", 50, 0);
    }
    assert_eq!(BALANCE_WALKS.get(), 1);
    usage.charge(&p, "b", 50)?;
    assert_eq!(usage.remaining(&p, "cap", 50)?, 10_000 - 101);
    assert_eq!(BALANCE_WALKS.get(), 2);
    Ok(())
}

#[test]
fn many_charges_cannot_pass_a_shared_limit() -> Result<()> {
    let mut p = pool(json!({"kind":"periodic","limit":7,"seconds":100}));
    p.resources.get_mut("a").unwrap().units = 1;
    p.resources.get_mut("b").unwrap().units = 1;
    let mut usage = Usage::default();
    let mut taken = 0;
    for n in 0..40 {
        let key = if n % 2 == 0 { "a" } else { "b" };
        if usage.charge(&p, key, 1).is_ok() {
            taken += 1;
        }
    }
    assert_eq!(taken, 7);
    assert_eq!(usage.remaining(&p, "cap", 1)?, 0);
    let saved = serde_json::to_vec(&usage)?;
    let mut restarted: Usage = serde_json::from_slice(&saved)?;
    assert_eq!(restarted.remaining(&p, "cap", 1)?, 0);
    assert!(restarted.charge(&p, "a", 1).is_err());
    assert_eq!(restarted.remaining(&p, "cap", 100)?, 7);
    restarted.charge(&p, "a", 100)?;
    assert_eq!(restarted.remaining(&p, "cap", 100)?, 6);
    Ok(())
}

/// A plan, and a session in the cloud with a limit of its own that draws on the same week.
fn beside_the_cloud() -> Result<Pool> {
    let window = json!({"kind":"observed","limit":10,"max_age_seconds":500});
    let mut p = pool(window);
    p.groups.get_mut("cpu").unwrap().billing = "subscription".into();
    p.groups.insert(
        "cloud".into(),
        serde_json::from_value(json!({
            "slots":1,"billing":"credit","limit":20,"windows":["cap"]
        }))?,
    );
    p.resources.insert(
        "cloud".into(),
        serde_json::from_value(json!({
            "group":"cloud","units":1,"command":["true"],"context_bytes":1,"probe":true,
            "target":{"kind":"hosted_session","provider":"devin"}
        }))?,
    );
    p.validate()?;
    Ok(p)
}

#[test]
fn a_cloud_session_on_the_same_week_does_not_hold_an_early_reset() -> Result<()> {
    let p = beside_the_cloud()?;
    let mut u = Usage::default();
    u.observe(&p, "cap", 0, 1000, 900, 900)?;
    u.observe(&p, "cap", 10_000, 19_000, 950, 950)?;
    assert_eq!(u.report(&p, 950)["cap"]["remaining"], 0);
    assert_eq!(u.report(&p, 950)["cap"]["doubt"], true);
    u.observe(&p, "cap", 10_000, 19_000, 980, 980)?;
    assert_eq!(u.report(&p, 980)["cap"]["remaining"], 10);
    Ok(())
}

#[test]
fn a_week_that_nobody_began_moves_along_beside_a_cloud_session() -> Result<()> {
    let p = beside_the_cloud()?;
    let mut u = Usage::default();
    // Its page says "full, ends in 1000 seconds" at each look.
    for at in [100, 500, 900, 1300] {
        u.observe(&p, "cap", 10_000, at + 1000, at, at)?;
        let week = &u.report(&p, at)["cap"];
        assert_eq!(week["doubt"], Value::Null, "at {at}");
        assert_eq!(week["reset_at"], at + 1000);
    }
    // Once a session has drawn on it, its end is fixed, and one reading does not move it.
    u.charge(&p, "cloud", 1350)?;
    u.observe(&p, "cap", 10_000, 2800, 1400, 1400)?;
    assert_eq!(u.report(&p, 1400)["cap"]["doubt"], true);
    assert_eq!(u.report(&p, 1400)["cap"]["remaining"], 9);
    Ok(())
}

/// A page can take half a minute to read, and the limit starts over meanwhile.
#[test]
fn a_reading_that_was_on_its_way_at_the_reset_starts_the_next_period() -> Result<()> {
    let window = json!({"kind":"observed","limit":10,"max_age_seconds":500});
    let mut p = pool(window);
    p.groups.get_mut("cpu").unwrap().billing = "subscription".into();
    let mut u = Usage::default();
    u.observe(&p, "cap", 5000, 1000, 900, 900)?;
    u.charge(&p, "a", 950)?;
    u.observe(&p, "cap", 10_000, 19_000, 999, 1001)?;
    assert_eq!(u.report(&p, 1001)["cap"]["remaining"], 10);
    u.charge(&p, "a", 1002)?;
    u.observe(&p, "cap", 9000, 19_000, 1060, 1060)?;
    assert_eq!(u.report(&p, 1060)["cap"]["remaining"], 8);

    // What an older Spool kept in that case: the period before, seen after its end.
    let mut kept = Usage::default();
    kept.observe(&p, "cap", 5000, 1000, 900, 900)?;
    kept.0.get_mut("cap").unwrap().last_at = 1001;
    assert!(kept.charge(&p, "a", 1002).is_err());
    kept.observe(&p, "cap", 9000, 19_000, 1060, 1060)?;
    assert_eq!(kept.report(&p, 1060)["cap"]["remaining"], 9);
    Ok(())
}

#[test]
fn a_clock_that_was_ahead_for_a_while_closes_no_limit() -> Result<()> {
    // Two hours ahead for one call, then right again.
    let (now, ahead) = (1_000_000, 1_007_200);
    for (window, open) in [
        (json!({"kind":"rolling","limit":3,"seconds":18_000}), true),
        // A day, and an hour that had not begun, so nobody knows what was used in this one.
        (
            json!({"kind":"periodic","limit":3,"anchor":990_000,"seconds":86_400}),
            true,
        ),
        (
            json!({"kind":"periodic","limit":3,"anchor":990_000,"seconds":3600}),
            false,
        ),
        (json!({"kind":"rolling","limit":3,"seconds":3600}), false),
    ] {
        let p = pool(window.clone());
        let mut u = Usage::default();
        u.charge(&p, "b", now)?;
        u.charge(&p, "b", ahead)?;
        assert_eq!(u.charge(&p, "b", now + 60).is_ok(), open, "{window}");
        if !open {
            continue;
        }
        // All three count, and none of them for less time than it should.
        assert!(u.charge(&p, "b", now + 61).is_err(), "{window}");
        assert_eq!(u.remaining(&p, "cap", now + 61)?, 0, "{window}");
        assert_eq!(u.remaining(&p, "cap", ahead + 1)?, 0, "{window}");
    }
    Ok(())
}

#[test]
fn a_reading_with_the_right_clock_follows_one_from_the_future() -> Result<()> {
    let p = pool(json!({"kind":"observed","limit":10,"max_age_seconds":300}));
    let (now, ahead, reset) = (1_000_000, 1_007_200, 1_500_000);
    let mut u = Usage::default();
    u.observe(&p, "cap", 6000, reset, ahead, ahead)?;
    u.charge(&p, "b", ahead + 1)?;
    // Until the next one nobody knows how old this one is.
    assert!(u.charge(&p, "b", now).is_err());
    u.observe(&p, "cap", 5000, reset, now + 58, now + 60)?;
    assert_eq!(u.remaining(&p, "cap", now + 60)?, 5);
    u.charge(&p, "b", now + 61)?;
    assert_eq!(u.remaining(&p, "cap", now + 62)?, 4);
    // An older one still changes nothing.
    assert!(
        u.observe(&p, "cap", 9000, reset, now + 40, now + 62)
            .is_err()
    );
    assert_eq!(u.remaining(&p, "cap", now + 62)?, 4);
    Ok(())
}

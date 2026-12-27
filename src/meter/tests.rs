use super::*;
#[test]
fn disabled_windows_require_one_complete_unambiguous_zero_snapshot() -> Result<()> {
    let collector = Collector {
        command: vec![],
        env: vec![],
        windows: vec!["week".into(), "short".into()],
        every_seconds: None,
    };
    let snapshot = |remaining, disabled: Value| -> Result<()> {
        let sample: Collected = serde_json::from_value(json!({
            "version":1,"observed_at":100,"windows":{"week":{"remaining_bps":remaining,"reset_at":200}},
            "disabled_windows":disabled
        }))?;
        sample.validate(&collector, 99)
    };
    snapshot(0, json!(["short"]))?;
    for disabled in [
        json!([]),
        json!(["week"]),
        json!(["short", "short"]),
        json!(["other"]),
    ] {
        assert!(snapshot(0, disabled).is_err());
    }
    assert!(snapshot(5, json!(["short"])).is_err());
    Ok(())
}

#[test]
fn a_late_collector_cannot_roll_back_the_default_model() -> Result<()> {
    let window = json!({"kind":"observed","limit":100,"max_age_seconds":60});
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"groups":{},"resources":{},"actions":{},"default":"test",
        "windows":{"week":window,"day":window}
    }))?;
    let read = |at: u64, id: &str, model: &str, effort: &str| {
        let offer = json!({"model":model,"effort":effort});
        serde_json::from_value::<Collected>(json!({
            "version":1,"observed_at":at,"windows":{(id):{"remaining_bps":9900,"reset_at":200}},
            "models":{"codex":{"default":offer,(model):offer}}
        }))
    };
    let start = Ledger::default();
    let mut ledger = start.clone();
    let astra = "gpt-6.3-astra";
    let terra = "gpt-6.1-terra";
    read(101, "week", astra, "medium")?.apply(&pool, &mut ledger, 101, &start)?;
    let current = ledger.clone();
    // A poll of the same window in the same second, and an older one of another window.
    for (at, id) in [(101, "week"), (100, "day")] {
        read(at, id, terra, "low")?.apply(&pool, &mut ledger, 102, &start)?;
        assert_eq!(ledger.listed, current.listed);
        assert_eq!(ledger.usage.remaining(&pool, id, 102)?, 99);
    }
    // A poll that saw the list can replace it in the same second. A later
    // observation wins even if its poll started before the others.
    for (at, before, model, effort) in [
        (101, &current, terra, "low"),
        (102, &start, "gpt-6.2-sol", "high"),
    ] {
        let next = read(at, "week", model, effort)?;
        let expected = next.models["codex"].clone();
        next.apply(&pool, &mut ledger, 102, before)?;
        assert_eq!(ledger.listed["codex"].models, expected);
    }
    Ok(())
}

#[test]
fn same_second_recovery_requires_a_poll_started_after_a_collector_failure() -> Result<()> {
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"groups":{},"resources":{},"actions":{},"default":"test",
        "windows":{"one":{"kind":"observed","limit":10,"max_age_seconds":60}}
    }))?;
    let sample = Sample::parse(br#"{"version":1,"observed_at":100,"windows":{"one":{"remaining_bps":5000,"reset_at":200}}}"#)?;
    let mut ledger = Ledger::default();
    let before_failure = ledger.clone();
    ledger.block_window(
        "one",
        MeterFailure {
            at: 100,
            passive: false,
            disabled: false,
        },
    );
    assert!(sample.apply(&pool, &mut ledger, 100, None).is_err());
    assert!(
        sample
            .apply(&pool, &mut ledger, 100, Some(&before_failure))
            .is_err()
    );
    let retry = ledger.clone();
    sample.apply(&pool, &mut ledger, 100, Some(&retry))?;
    // Success followed by another failure can recreate an identical
    // timestamp. A poll started before that success cannot clear it.
    ledger.block_window(
        "one",
        MeterFailure {
            at: 100,
            passive: false,
            disabled: false,
        },
    );
    assert!(sample.apply(&pool, &mut ledger, 100, Some(&retry)).is_err());
    let latest = ledger.clone();
    sample.apply(&pool, &mut ledger, 100, Some(&latest))?;
    let unavailable = Unavailable {
        version: 1,
        observed_at: 100,
        windows: vec!["one".into()],
    };
    assert!(unavailable.fresh(131).is_err());
    unavailable.apply(&mut ledger, 130)?;
    let after = ledger.clone();
    assert!(sample.apply(&pool, &mut ledger, 130, Some(&after)).is_err());
    assert!(ledger.unavailable.contains("one"));
    Ok(())
}

#[test]
fn a_grant_switch_requires_a_fresh_poll_without_racing_work_or_readings() -> Result<()> {
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"actions":{},"default":"test",
        "resources":{"worker":{"group":"g","command":["never-run"],"units":7,"context_bytes":8192}},
        "groups":{"g":{"billing":"credit","slots":1,"limit":100,"windows":["w"]}},
        "windows":{"w":{"kind":"observed","limit":10,"max_age_seconds":300}}
    }))?;
    let read = |at: u64, end: u64, row: &str, depleted: Vec<String>| -> Result<Sample> {
        Sample::parse(&serde_json::to_vec(&json!({
            "version":1,"observed_at":at,
            "windows":{"w":{"remaining_bps":7000,"reset_at":end,"grant":{
                "scope_sha256":"a".repeat(64),"row_sha256":row.repeat(64),"depleted":depleted
            }}}
        }))?)
    };
    let first = read(100, 200, "b", vec![])?;
    let next = read(101, 300, "c", vec!["b".repeat(64)])?;
    let mut start = Ledger::default();
    first.apply(&pool, &mut start, 100, None)?;
    start.usage.charge(&pool, "worker", 100)?;
    assert_eq!(start.usage.remaining(&pool, "w", 100)?, 0);
    let mut ledger = start.clone();
    assert!(next.apply(&pool, &mut ledger, 132, Some(&start)).is_err());
    ledger.spent.insert("g".into(), 1);
    assert!(next.apply(&pool, &mut ledger, 101, Some(&start)).is_err());
    ledger = start.clone();
    first.apply(&pool, &mut ledger, 100, None)?;
    assert!(next.apply(&pool, &mut ledger, 101, Some(&start)).is_err());
    let fresh = ledger.clone();
    next.apply(&pool, &mut ledger, 101, Some(&fresh))?;
    assert_eq!(ledger.usage.remaining(&pool, "w", 101)?, 7);
    Ok(())
}

#[test]
fn only_a_source_that_took_too_long_is_late() {
    let source = |program: &str| Collector {
        command: ["python3", "-I", "-S", "-c", program]
            .map(Into::into)
            .into(),
        env: vec![],
        windows: vec!["one".into()],
        every_seconds: None,
    };
    let missed = |program: &str, limit| fetch(&source(program), limit).err().unwrap();
    let late = |program: &str, limit| missed(program, limit).late;
    let slow = missed("import time; time.sleep(30)", Duration::from_secs(1));
    assert!(slow.late);
    assert_eq!(
        slow.why,
        "It did not answer in 1 seconds. Try again, or run its command from pool.json yourself."
    );
    assert!(late("raise SystemExit(75)", LIMIT));
    for program in ["raise SystemExit(1)", "print('{}')"] {
        assert!(!late(program, LIMIT));
    }
}

#[test]
fn a_collector_cannot_supply_positional_grant_evidence() {
    let raw = serde_json::to_vec(&json!({
        "version":1,"observed_at":100,
        "windows":{"one":{"remaining_bps":7000,"reset_at":200,
            "grant":["a".repeat(64),"c".repeat(64),["b".repeat(64)]]}}
    }))
    .unwrap();
    assert!(parse::<Collected>(&raw).is_err());
}

#[test]
fn no_duplicate_window_can_override_a_zero_balance() {
    let raw=br#"{"version":1,"observed_at":100,"windows":{"one":{"remaining_bps":0,"reset_at":110},"one":{"remaining_bps":10000,"reset_at":110}}}"#;
    assert!(Sample::parse(raw).is_err());
}

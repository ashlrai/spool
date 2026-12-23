use super::*;

fn reading(at: u64, cpu: u16) -> Sample {
    serde_json::from_value(json!({"version":1,"platform":"linux","observed_at":at,"sample_ms":225,
        "cpu_threads":8,"cpu_busy_bps":cpu,"ram_total_bytes":1<<20,"ram_available_bytes":1<<19,
        "disk_total_bytes":1<<27,"disk_free_bytes":1<<25,"disk_pressure":"normal",
        "swap_total_bytes":800,"swap_used_bytes":20,"memory_pressure":"normal","pressure":"normal"})).unwrap()
}
fn example() -> Pool {
    let pool:Pool=serde_json::from_value(json!({
        "version":1,"default":"here",
        "groups":{"device":{"billing":"local","slots":2,"limit":100},
                  "online":{"billing":"subscription","slots":1,"limit":30}},
        "resources":{
            "local":{"group":"device","command":["worker"],"units":1,"context_bytes":6000},
            "other":{"group":"device","command":["worker"],"host":"other","units":1,"context_bytes":6000},
            "remote":{"group":"online","command":["worker"],"host":"other","units":1,"context_bytes":6000,
                "probe":true,"target":{"kind":"hosted_session","provider":"example"}}
        },
        "actions":{"here":{"writer":"local"},"peer":{"writer":"other"},"cloud":{"writer":"remote"}}
    })).unwrap();
    pool.validate().unwrap();
    pool
}
fn history(a: Sample, b: Sample) -> History {
    let mut h = History::default();
    h.machines
        .entry("local".into())
        .or_default()
        .receive(Some(a), 200);
    h.machines
        .entry("other".into())
        .or_default()
        .receive(Some(b), 200);
    h
}

#[test]
fn tie_break_requires_fresh_evidence_on_both_sides_and_material_difference() {
    let p = example();
    let first = reading(200, 7000);
    let choose = |h: &History, at| {
        h.prefer(&p.default, p.actions.keys(), &p, at)
            .map(|(id, trace)| (id.clone(), trace))
    };
    assert!(choose(&history(first.clone(), reading(200, 5501)), 200).is_none());
    let h = history(first.clone(), reading(200, 5500));
    let (winner, why) = choose(&h, 245).unwrap();
    assert_eq!(winner, "peer");
    assert_eq!(why["to_cpu_bps"], 5500);
    assert!(choose(&h, 246).is_none());
    assert!(choose(&h, 199).is_none());
    let mut failed = h;
    failed.machines.get_mut("other").unwrap().receive(None, 201);
    assert!(choose(&failed, 201).is_none());
    assert!(choose(&history(reading(188, 7000), reading(200, 0)), 234).is_none());
    assert!(choose(&history(reading(200, 7000), reading(188, 0)), 234).is_none());
    let mut unknown = reading(200, 0);
    unknown.memory_pressure = Pressure::Unknown;
    assert!(choose(&history(first, unknown), 201).is_none());
}

#[test]
fn pressure_outweighs_cpu_and_cloud_never_inherits_a_launcher_sample() {
    let p = example();
    let mut a = reading(200, 50);
    a.disk_pressure = Some(Pressure::Critical);
    let b = reading(200, 9300);
    let h = history(a.clone(), b.clone());
    let (id, why) = h.prefer(&p.default, p.actions.keys(), &p, 201).unwrap();
    assert_eq!(id, "peer");
    assert_eq!(why["from_pressure"], "critical");
    assert!(
        h.prefer(
            &p.default,
            p.actions.keys().filter(|s| s.as_str() == "cloud"),
            &p,
            201
        )
        .is_none()
    );
    let reverse = history(b, a);
    assert!(
        reverse
            .prefer(&p.default, p.actions.keys(), &p, 201)
            .is_none()
    );
    let cloud = String::from("cloud");
    assert!(reverse.prefer(&cloud, p.actions.keys(), &p, 201).is_none());
}

#[test]
fn history_is_bounded_stale_values_omit_live_metrics_and_new_platform_restarts_the_series() {
    let mut host = Machine::default();
    for n in 1..=40 {
        host.receive(Some(reading(n, n as u16)), n)
    }
    assert_eq!(host.trend.len(), HISTORY);
    assert_eq!(host.trend[0].observed_at, 11);
    host.receive(Some(reading(40, 1000)), 40);
    assert_eq!(host.trend.len(), HISTORY);
    assert_eq!(host.current(40).unwrap().cpu_busy_bps, Some(1000));
    assert!(host.current(40).unwrap().live_metrics(86).is_none());
    // Two that sample side by side can store in either order.
    host.receive(Some(reading(39, 2000)), 40);
    assert_eq!(host.current(40).unwrap().cpu_busy_bps, Some(1000));
    assert_eq!(host.trend.last().unwrap().observed_at, 40);
    let mut changed = reading(41, 40);
    changed.platform = "windows".into();
    host.receive(Some(changed.clone()), 41);
    assert_eq!(host.trend.len(), 1);
    changed.observed_at = 1050;
    host.receive(Some(changed), 1050);
    assert_eq!(host.trend.len(), 1);
    host.receive(Some(reading(1110, 90)), 1050);
    assert!(host.scan_failed);
    assert_eq!(host.trend.last().unwrap().observed_at, 1050);
}

#[test]
fn a_filling_disk_says_how_fast_and_when_it_is_full() {
    let mut host = Machine::default();
    let mut look = |at: u64, free: u64, available: Option<u64>| {
        let mut s = reading(at, 100);
        (s.disk_free_bytes, s.disk_available_bytes) =
            (Some(free << 20), available.map(|n| n << 20));
        assert!(s.valid());
        host.receive(Some(s), at);
        host.forecast()
    };
    assert!(look(1000, 100, None).is_none());
    assert!(look(1239, 90, None).is_none());
    let row = look(1300, 95, None).unwrap();
    assert_eq!(row["bytes_per_hour"], 60 << 20);
    assert_eq!(row["full_at"], 1300 + 95 * 60);
    // What a Mac would give back counts as room, once it says how much.
    look(5000, 40, Some(100));
    let row = look(5300, 30, Some(90)).unwrap();
    assert_eq!(row["full_at"], 5300 + 9 * 300);
    let row = look(5600, 20, Some(128)).unwrap();
    assert!(row["bytes_per_hour"].as_i64().unwrap() < 0);
    assert!(row["full_at"].is_null());
    // So slow that a few samples cannot tell when.
    let mut slow = reading(5900, 100);
    slow.disk_available_bytes = Some((100 << 20) - 9);
    host.receive(Some(slow), 5900);
    let row = host.forecast().unwrap();
    assert_eq!(
        (&row["bytes_per_hour"], &row["full_at"]),
        (&json!(36), &Value::Null)
    );
    let mut wrong = reading(9000, 1);
    wrong.disk_available_bytes = Some(1 << 28);
    assert!(!wrong.valid());
}

#[test]
fn a_computer_without_room_for_a_model_is_known_from_a_recent_sample() {
    let h = |cpu, memory| {
        let mut busy = reading(200, cpu);
        busy.memory_pressure = memory;
        history(busy, reading(200, 0))
    };
    assert!(!h(8999, Pressure::Normal).crowded("local", 200));
    assert!(!h(0, Pressure::Unknown).crowded("local", 200));
    assert!(h(9000, Pressure::Normal).crowded("local", 320));
    assert!(h(0, Pressure::Elevated).crowded("local", 320));
    assert!(!h(9000, Pressure::Critical).crowded("local", 321));
    assert!(!h(9000, Pressure::Critical).crowded("other", 200));
    assert!(!h(9000, Pressure::Critical).crowded("new", 200));
    // A full disk is no reason. A model needs none.
    let mut full = reading(200, 0);
    full.disk_pressure = Some(Pressure::Critical);
    assert!(!history(full, reading(200, 0)).crowded("local", 200));
    for (on_battery, crowded) in [(None, false), (Some(false), false), (Some(true), true)] {
        let mut s = reading(200, 0);
        s.on_battery = on_battery;
        assert_eq!(history(s, reading(200, 0)).crowded("local", 200), crowded);
    }
}

#[test]
fn a_model_server_that_holds_memory_for_nobody_is_named_after_two_hours() {
    let host = &mut Machine::default();
    let look = |host: &mut Machine, at, name: &str, gib: u64, cpu_ms: u64| {
        let mut s = reading(at, 100);
        let server = json!([{"name":name,"memory_bytes":gib << 30,"cpu_ms":cpu_ms}]);
        s.model_servers = serde_json::from_value(server).unwrap();
        host.receive(Some(s), at);
        host.idle_models()
    };
    // What it takes to wait is no work.
    for n in 0..12 {
        let said = look(host, 1000 + n * 600, "oMLX", 18, n * 3000);
        assert!(said.is_empty(), "{said:?}");
    }
    let said = "oMLX holds 19.3 GB of memory and has not worked for 2h 0m. With an Idle Timeout \
                in its settings it gives that back by itself.";
    assert_eq!(look(host, 8200, "oMLX", 18, 36_000), [said]);
    // One that is small bothers nobody.
    assert!(look(host, 8260, "oMLX", 1, 36_000).is_empty());
    let idle = |host: &mut Machine, from: u64, name| {
        let said = (from..=from + 7200).step_by(900);
        said.map(|at| look(host, at, name, 4, 5000)).last().unwrap()
    };
    for (name, how) in [("Ollama", "ollama stop"), ("vLLM", "Quit it")] {
        assert!(idle(host, 10_000, name)[0].contains(how));
    }
    // An answer, a new start and a gap in the samples begin anew.
    for (from, later, cpu) in [(20_000, 60, 7000), (40_000, 60, 100), (60_000, 1000, 5000)] {
        assert_eq!(idle(host, from, "oMLX").len(), 1);
        assert!(look(host, from + 7200 + later, "oMLX", 4, cpu).is_empty());
    }
}

#[test]
fn a_person_says_how_many_cores_checks_may_use() {
    assert_eq!(number("auto"), Ok(0));
    assert_eq!(number("1"), Ok(1));
    assert_eq!(number(&cores::all().to_string()), Ok(cores::all()));
    let most = format!("use auto or a number up to {}", cores::all());
    for wrong in ["0", "-1", "all", "", &(cores::all() + 1).to_string()] {
        assert_eq!(number(wrong), Err(most.clone()));
    }
}

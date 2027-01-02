use super::*;

#[test]
fn machine_history_retries_a_failed_path_check() {
    use std::io::{Error, ErrorKind};

    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path();
    let mut calls = 0;
    let found = owned_with(path, false, "fixture", |checked| {
        assert_eq!(checked, path);
        calls += 1;
        if calls == 1 {
            Err(Error::from(ErrorKind::Interrupted))
        } else {
            fs::symlink_metadata(checked)
        }
    })
    .unwrap();
    assert!(found.unwrap().is_file());
    assert_eq!(calls, 2);

    calls = 0;
    let absent = owned_with(path, false, "fixture", |_| {
        calls += 1;
        Err(Error::from(ErrorKind::NotFound))
    })
    .unwrap();
    assert!(absent.is_none());
    assert_eq!(calls, 1);

    calls = 0;
    assert!(
        owned_with(path, false, "fixture", |_| {
            calls += 1;
            Err(Error::from(ErrorKind::Interrupted))
        })
        .is_err()
    );
    assert_eq!(calls, 2);
}

fn reading(at: u64, cpu: u16) -> Sample {
    serde_json::from_value(json!({"version":1,"platform":"linux","observed_at":at,"sample_ms":225,
        "cpu_threads":8,"cpu_busy_bps":cpu,"ram_total_bytes":1<<20,"ram_available_bytes":1<<19,
        "disk_total_bytes":1<<27,"disk_free_bytes":1<<25,"disk_pressure":"normal",
        "swap_total_bytes":800,"swap_used_bytes":20,"memory_pressure":"normal","pressure":"normal"})).unwrap()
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
fn this_computer_takes_nothing_while_a_shift_gives_its_work_to_others() {
    let take = |sample: Option<&Sample>| own(sample)["could_take"].clone();
    let mut sample = reading(200, 8999);
    for quiet in [None, Some(&sample)] {
        let could = take(quiet);
        // Another test can use the cores of this computer.
        let all = [" cores", " core", "all it may use are busy"];
        let plain = |end: &&str| could.as_str().unwrap().ends_with(end);
        assert!(all.iter().any(plain), "{could}");
    }
    sample.cpu_busy_bps = Some(9000);
    assert_eq!(take(Some(&sample)), "nothing, it is busy");
    sample.cpu_busy_bps = Some(0);
    sample.load_1m = Some(8.1);
    assert_eq!(take(Some(&sample)), "nothing, it is busy");
    sample.memory_pressure = Pressure::Elevated;
    assert_eq!(take(Some(&sample)), "nothing, its memory is short");
    sample.on_battery = Some(true);
    assert_eq!(take(Some(&sample)), "nothing, it runs on its battery");
}

#[test]
fn a_computer_without_room_is_known_from_a_recent_sample() {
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
    for (load, crowded) in [(8.0, false), (8.1, true)] {
        let mut s = reading(200, 0);
        s.load_1m = Some(load);
        assert_eq!(history(s, reading(200, 0)).crowded("local", 200), crowded);
    }
    // A full disk is no reason. Work that needs one looks for itself.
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
    assert_eq!(number("8"), Ok(8));
    for wrong in ["0", "-1", "all", ""] {
        assert_eq!(number(wrong), Err("use auto or a number of cores".into()));
    }
}

/// What a shift sees that takes a sample every minute.
fn watched(host: &mut Machine, from: u64, minutes: u64, cpu: u16) -> u64 {
    let end = from + minutes * 60;
    for at in (from + 60..=end).step_by(60) {
        host.receive(Some(reading(at, cpu)), at);
    }
    end
}

/// Noon of some day, wherever this runs.
fn noon() -> u64 {
    let at = 1_800_000_000;
    at - crate::leftover::wall(at) % 86_400 + 43_200
}

#[test]
fn a_day_of_work_counts_although_only_the_last_samples_are_kept() {
    let mut host = Machine::default();
    assert_eq!(host.idle_today(noon()), json!({"says": "unknown"}));
    host.receive(Some(reading(noon(), 9000)), noon());
    // One sample says nothing about how long.
    assert_eq!(host.idle_today(noon()), json!({"says": "unknown"}));
    let at = watched(&mut host, noon(), 300, 9000);
    let at = watched(&mut host, at, 100, 500);
    assert_eq!(
        host.idle_today(at),
        json!({"share_bps": 2500, "idle_seconds": 6000, "seconds": 24_000,
            "says": "25% of the 6h 40m that Spool saw today"})
    );
    // Time that nobody watched counts for neither, and one that could take no work is not idle.
    let at = at + 3600;
    let mut battery = reading(at, 100);
    battery.on_battery = Some(true);
    host.receive(Some(battery.clone()), at);
    battery.observed_at += 800;
    host.receive(Some(battery), at + 800);
    let today = host.idle_today(at + 800);
    assert_eq!(
        (&today["idle_seconds"], &today["seconds"]),
        (&json!(6000), &json!(24_800))
    );
    // The next day begins anew.
    let midnight = noon() + 43_200;
    host.receive(Some(reading(midnight - 60, 500)), midnight - 60);
    assert_eq!(host.idle_today(midnight)["says"], "unknown");
    host.receive(Some(reading(midnight + 40, 500)), midnight + 40);
    let today = host.idle_today(midnight + 40);
    assert_eq!(
        (&today["idle_seconds"], &today["seconds"]),
        (&json!(40), &json!(40))
    );
}

#[test]
fn compute_json_says_idle_today_for_each_computer() {
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"default":"work",
        "groups":{"local":{"billing":"local","slots":1,"limit":10}},
        "resources":{"work":{"group":"local","units":1,"command":["work"],"context_bytes":1024}},
        "actions":{"work":{"writer":"work"}}
    }))
    .unwrap();
    pool.validate().unwrap();
    let state = tempfile::tempdir().unwrap();
    let file = History::path(state.path(), &pool).unwrap();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let at = now();
    let mut history = History::default();
    let host = history.machines.entry("local".into()).or_default();
    host.trend = vec![reading(at, 1000)];
    host.today = Some(Today {
        day: crate::leftover::wall(at) / 86_400,
        idle_seconds: 90,
        seconds: 120,
    });
    let took = Map::from([("local".to_owned(), (Some(reading(at, 1000)), at))]);
    save(&file, &history).unwrap();
    save(
        &days(&file),
        &Map::from([("local".to_owned(), host_today(&history))]),
    )
    .unwrap();
    assert_eq!(keep(&file, took).1, None);
    // An older Spool refuses a history with a word that it does not know.
    let kept = fs::read_to_string(&file).unwrap();
    assert!(!kept.contains("today"), "{kept}");
    let report = report(&pool, state.path(), vec!["local".into()], false).unwrap();
    assert_eq!(
        report["machines"]["local"]["idle_today"]["says"],
        "75% of the 2m 0s that Spool saw today"
    );
    let empty = report_without_samples(&pool, state.path());
    assert_eq!(empty["machines"]["local"]["idle_today"]["says"], "unknown");
}

fn host_today(history: &History) -> Today {
    history.machines["local"].today.unwrap()
}

fn report_without_samples(pool: &Pool, state: &Path) -> Value {
    let file = History::path(state, pool).unwrap();
    fs::write(&file, b"{\"machines\":{}}").unwrap();
    report(pool, state, vec!["local".into()], false).unwrap()
}

#[test]
fn a_sample_keeps_the_model_a_person_knows_and_refuses_a_serial_or_a_user_name() {
    let mut sample = reading(200, 100);
    sample.model = Some("MacBook Pro, M5 Max".into());
    sample.processor = Some("M5 Max".into());
    assert!(sample.valid());
    let raw = serde_json::to_value(&sample).unwrap();
    assert_eq!(raw["model"], "MacBook Pro, M5 Max");
    assert!(raw.get("serial").is_none());
    sample.model = Some("serial SERIAL-PRIVATE-99".into());
    assert!(!sample.valid());
    sample.model = Some("MacBook Pro, M5 Max".into());
    sample.processor = Some("username alex".into());
    assert!(!sample.valid());
    let old: Sample = serde_json::from_value(json!({"version":1,"platform":"linux","observed_at":200,"sample_ms":225,
        "cpu_threads":8,"cpu_busy_bps":100,"ram_total_bytes":1<<20,"ram_available_bytes":1<<19,
        "disk_total_bytes":1<<27,"disk_free_bytes":1<<25,"disk_pressure":"normal",
        "swap_total_bytes":800,"swap_used_bytes":20,"memory_pressure":"normal","pressure":"normal"}))
    .unwrap();
    assert!(old.valid());
    assert!(old.model.is_none());
}

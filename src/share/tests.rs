use super::*;
use crate::{meter, pace, spec::hash};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Ten in the morning on a Sunday.
const NOW: u64 = 21_990 * DAY + 10 * HOUR;
const RESET: u64 = NOW + 40 * HOUR;

fn pool() -> Pool {
    let limit = |many: u64| json!({"kind":"observed","limit":many,"max_age_seconds":300});
    let group = |windows: &[&str], billing| json!({"billing":billing,"slots":9,"limit":100,"windows":windows});
    let worker = |group| json!({"group":group,"command":["work"],"context_bytes":4096,"units":1});
    let mut special = worker("claude");
    special["windows"] = json!(["fable"]);
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"default":"opus",
        "windows":{"claude-week":limit(10),"fable":limit(10),"codex-week":limit(10)},
        "groups":{
            "claude":group(&["claude-week"], "subscription"),
            "codex":group(&["codex-week"], "subscription"),
            "grok":group(&[], "subscription"),
            "key":group(&[], "api"),
            "here":group(&[], "local")
        },
        "resources":{"opus":worker("claude"),"fable":special,"codex":worker("codex"),
            "grok":worker("grok"),"api":worker("key"),"own":worker("here")},
        "actions":{"opus":{"writer":"opus"}}
    }))
    .unwrap();
    pool.validate().unwrap();
    pool
}

/// A ledger in which each of these has so many percent left.
fn ledger(pool: &Pool, left: &[(&str, u16)]) -> Ledger {
    let mut ledger = Ledger::default();
    for (id, percent) in left {
        let usage = &mut ledger.usage;
        usage
            .observe(pool, id, percent * 100, RESET, NOW, NOW)
            .unwrap();
    }
    ledger
}

fn chosen(pool: &Pool, ledger: &mut Ledger, orders: &str, until: Option<u64>) {
    let orders: Vec<Order> = orders.split(' ').map(|o| o.parse().unwrap()).collect();
    choose(pool, ledger, &orders, until).unwrap();
}

/// How many calls one after the other this worker gets, and why no more.
fn calls(pool: &Pool, ledger: &Ledger, worker: &str, at: u64) -> (usize, String) {
    let mut ledger = ledger.clone();
    for done in 0..50 {
        if let Err(why) = ledger.stage_at(pool, &[worker.to_owned()], at) {
            return (done, why.to_string());
        }
        ledger.pending.clear();
    }
    (50, String::new())
}

#[test]
fn a_share_of_every_limit_stays_with_the_person() {
    let pool = pool();
    let mut l = ledger(
        &pool,
        &[("claude-week", 100), ("fable", 50), ("codex-week", 100)],
    );
    let count = |l: &Ledger, worker| calls(&pool, l, worker, NOW).0;
    assert_eq!((count(&l, "opus"), count(&l, "codex")), (10, 10));
    chosen(&pool, &mut l, "80%", None);
    let (opus, why) = calls(&pool, &l, "opus", NOW);
    assert_eq!((opus, count(&l, "codex")), (8, 8));
    assert_eq!(why, "20% of Claude's week stays for you");
    // What the person used themselves counts too. Every limit keeps its part.
    assert_eq!(count(&l, "fable"), 3);
    // An account can have its own, and give it back.
    chosen(&pool, &mut l, "claude=50 codex=all", None);
    assert_eq!((count(&l, "opus"), count(&l, "codex")), (5, 10));
    chosen(&pool, &mut l, "claude=pool", None);
    assert_eq!((count(&l, "opus"), count(&l, "codex")), (8, 10));
    chosen(&pool, &mut l, "all", None);
    assert_eq!(count(&l, "opus"), 10);
    // A refused call costs nothing.
    chosen(&pool, &mut l, "1", None);
    let before = hash(&l).unwrap();
    assert!(l.stage_at(&pool, &["opus".into()], NOW).is_err());
    assert_eq!(hash(&l).unwrap(), before);
}

#[test]
fn a_route_checks_the_kept_share_across_its_readers_and_writer() {
    let pool = pool();
    let mut ledger = ledger(&pool, &[("claude-week", 30)]);
    chosen(&pool, &mut ledger, "80%", None);
    let before = hash(&ledger).unwrap();
    let active = ledger.occupancy(true);
    let mut staged = crate::store::Staging::default();
    let keys = ["opus".into()];
    staged.stage(&ledger, &pool, &keys, NOW, &active).unwrap();
    let why = staged
        .stage(&ledger, &pool, &keys, NOW, &active)
        .unwrap_err();
    assert_eq!(why.to_string(), "20% of Claude's week stays for you");
    assert_eq!(hash(&ledger).unwrap(), before);
}

#[test]
fn what_a_person_chose_for_good_holds_again_after_a_choice_with_an_end() {
    let pool = pool();
    let mut l = ledger(&pool, &[("claude-week", 100), ("codex-week", 100)]);
    let count = |l: &Ledger, worker, at| calls(&pool, l, worker, at).0;
    let end = NOW + 60;
    chosen(&pool, &mut l, "50% codex=20%", None);
    for temporary in ["80% codex=all", "all codex=leftover", "leftover codex=90%"] {
        // Also after two of them, one after the other.
        chosen(&pool, &mut l, temporary, Some(end));
        assert_eq!(count(&l, "opus", end), 5, "{temporary}");
        assert_eq!(count(&l, "codex", end), 2, "{temporary}");
        assert_eq!(l.for_all(end), json!({"how":"share","percent":50}));
    }
    chosen(&pool, &mut l, "all codex=80%", Some(end));
    assert_eq!(count(&l, "opus", NOW), 10);
    assert_eq!(count(&l, "codex", NOW), 8);
    let says = |l: &Ledger, account| l.told(&pool, account, NOW).unwrap()["says"].clone();
    let until = leftover::told(end, NOW);
    let codex = format!("Up to 80%, until {until}, then up to 20%");
    assert_eq!(says(&l, "codex"), codex);
    let claude = format!("Everything, until {until}, then up to 50%");
    assert_eq!(says(&l, "claude"), claude);
    // What is chosen for good now takes the place of both.
    chosen(&pool, &mut l, "90% codex=pool", None);
    assert_eq!(count(&l, "opus", end), 9);
    assert_eq!(count(&l, "codex", end), 9);
    chosen(&pool, &mut l, "all", None);
    assert_eq!(count(&l, "opus", end), 10);
    // With an end an account cannot give up its own choice for a while.
    chosen(&pool, &mut l, "codex=20%", None);
    let order = ["codex=pool".parse().unwrap()];
    let why = choose(&pool, &mut l, &order, Some(end)).unwrap_err();
    assert!(why.to_string().contains("without --until"), "{why}");
    assert_eq!(count(&l, "codex", NOW), 2);
}

#[test]
fn a_choice_ends_by_itself() {
    let pool = pool();
    let mut l = ledger(&pool, &[("claude-week", 100)]);
    chosen(&pool, &mut l, "claude=50", Some(NOW + 60));
    assert_eq!(calls(&pool, &l, "opus", NOW + 59).0, 5);
    assert_eq!(calls(&pool, &l, "opus", NOW + 60).0, 10);
    assert_eq!(end("90m", NOW).unwrap(), NOW + 90 * 60);
    assert_eq!(end("2d", NOW).unwrap(), NOW + 2 * DAY);
    // The next time the clock shows it, today or tomorrow.
    let minutes = |at: u64| leftover::wall(at) / 60 % 1440;
    for text in ["00:00", "18:00", "23:59"] {
        let then = end(text, NOW).unwrap();
        let (hour, minute) = text.split_once(':').unwrap();
        let there = hour.parse::<u64>().unwrap() * 60 + minute.parse::<u64>().unwrap();
        assert_eq!(minutes(then), there, "{text}");
        assert!(then > NOW && then <= NOW + DAY, "{text}");
    }
    for wrong in [
        "", "6", "h", "0h", "24:00", "12:60", "-1h", "18:", "é", "soon",
    ] {
        assert!(end(wrong, NOW).is_err(), "{wrong}");
    }
}

#[test]
fn what_nobody_can_count_is_not_used_up_to_a_share() {
    let pool = pool();
    let mut l = Ledger::default();
    chosen(&pool, &mut l, "80", None);
    let (none, why) = calls(&pool, &l, "grok", NOW);
    assert_eq!(none, 0);
    assert_eq!(
        why,
        "nobody knows what is left of grok, so 20% of it cannot be kept"
    );
    // The same for a limit whose reading of this week did not come. It is no full one.
    let mut guessed = pool.clone();
    let limit = json!({"kind":"observed","limit":10,"max_age_seconds":300,"estimate":true});
    let limit = serde_json::from_value(limit).unwrap();
    guessed.windows.insert("codex-week".into(), limit);
    let mut read = ledger(&guessed, &[("codex-week", 60)]);
    chosen(&guessed, &mut read, "80", None);
    assert_eq!(calls(&guessed, &read, "codex", NOW + HOUR).0, 4);
    let (none, why) = calls(&guessed, &read, "codex", RESET + 1);
    assert_eq!(none, 0);
    assert!(
        why.starts_with("nobody knows what is left of codex"),
        "{why}"
    );
    chosen(&guessed, &mut read, "all", None);
    assert!(calls(&guessed, &read, "codex", RESET + 1).0 > 0);
    // A key has no whole, and a computer of one's own has more tomorrow.
    assert_eq!(calls(&pool, &l, "api", NOW).0, 50);
    assert_eq!(calls(&pool, &l, "own", NOW).0, 50);
    // A key loses nothing, so it gives nothing either.
    chosen(&pool, &mut l, "leftover", None);
    assert_eq!(calls(&pool, &l, "api", NOW).0, 0);
    assert_eq!(calls(&pool, &l, "own", NOW).0, 50);
}

/// A day of readings in which every hour took so much, down to this now.
fn history(state: &std::path::Path, id: &str, per_hour: u64, left_bps: u64) {
    let lines = (0..=24).rev().map(|ago| {
        let left = left_bps + ago * per_hour;
        json!({"window":id,"at":NOW - ago * HOUR,"left_bps":left,"ends_at":RESET}).to_string()
    });
    let lines: Vec<_> = lines.collect();
    std::fs::write(state.join("usage.jsonl"), lines.join("\n") + "\n").unwrap();
}

#[test]
fn only_what_would_be_lost_is_given_until_the_reset() {
    let (pool, dir) = (pool(), tempfile::tempdir().unwrap());
    let state = dir.path();
    let look = |per_hour, left: u16, at| {
        history(state, "claude-week", per_hour, u64::from(left) * 100);
        let mut l = ledger(&pool, &[("claude-week", left)]);
        l.lost.state = Some(state.into());
        chosen(&pool, &mut l, "leftover", None);
        (
            calls(&pool, &l, "opus", at).0,
            l.told(&pool, "claude", at).unwrap(),
        )
    };
    // At half a percent an hour 60 percent would be lost.
    let (some, told) = look(50, 80, NOW);
    assert_eq!(some, 8);
    assert_eq!(told["lost_until"], RESET);
    let until = leftover::told(RESET, NOW);
    assert_eq!(
        told["says"],
        format!("Only what would be lost, now until {until}")
    );
    // At three an hour the person needs all of it.
    let (none, told) = look(300, 30, NOW);
    assert_eq!(none, 0);
    assert_eq!(told["says"], "Only what would be lost, nothing now");
    // Without any history nobody knows, so nothing is given.
    let mut l = ledger(&pool, &[("claude-week", 80)]);
    chosen(&pool, &mut l, "leftover", None);
    let (none, why) = calls(&pool, &l, "opus", NOW);
    assert_eq!(none, 0);
    assert_eq!(
        why,
        "claude gives only what would be lost, and now nothing would"
    );
    // Whoever asks the leader gets an answer, but no share is broken for it.
    l.first = true;
    assert_eq!(calls(&pool, &l, "opus", NOW).0, 8);
    chosen(&pool, &mut l, "80%", None);
    assert_eq!(calls(&pool, &l, "opus", NOW).0, 6);
}

#[test]
fn a_leftover_writer_sees_the_periodic_units_spent_by_readers() {
    let mut pool = pool();
    let window = "claude-week";
    let reset = NOW + HOUR;
    pool.windows.insert(
        window.into(),
        crate::quota::Window::Periodic {
            limit: 1_000,
            seconds: 2 * DAY,
            anchor: reset - 2 * DAY,
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let lines: String = (1..=24)
        .rev()
        .map(|ago| {
            json!({"window":window,"at":NOW - ago * HOUR,"left_bps":100,"ends_at":reset})
                .to_string()
                + "\n"
        })
        .collect();
    std::fs::write(dir.path().join("usage.jsonl"), lines).unwrap();
    let mut ledger = Ledger::default();
    ledger.lost.state = Some(dir.path().into());
    pool.resources.get_mut("opus").unwrap().units = 990;
    ledger.usage.charge(&pool, "opus", NOW).unwrap();
    pool.resources.get_mut("opus").unwrap().units = 1;
    let codex = pool.groups.get_mut("codex").unwrap();
    codex.windows = vec![window.into()];
    chosen(&pool, &mut ledger, "codex=leftover", None);
    assert!(!ledger.closed(&pool, "codex", NOW));
    let reader = ["opus".into()];
    let writer = ["codex".into()];
    let expected = "codex gives only what would be lost, and now nothing would";
    let active = ledger.occupancy(true);
    let before = hash(&ledger).unwrap();
    let mut staged = crate::store::Staging::default();
    staged.stage(&ledger, &pool, &reader, NOW, &active).unwrap();
    let err = staged
        .stage(&ledger, &pool, &writer, NOW, &active)
        .unwrap_err();
    assert_eq!(err.to_string(), expected);
    assert_eq!(hash(&ledger).unwrap(), before);
    assert!(!ledger.closed(&pool, "codex", NOW));
    ledger.stage_at(&pool, &reader, NOW).unwrap();
    assert_eq!(ledger.usage.remaining(&pool, window, NOW).unwrap(), 9);
    let err = ledger.stage_at(&pool, &writer, NOW).unwrap_err();
    assert_eq!(err.to_string(), expected);
}

#[test]
fn every_view_says_the_same() {
    let pool = pool();
    let mut l = ledger(&pool, &[("claude-week", 100), ("codex-week", 100)]);
    chosen(&pool, &mut l, "80 codex=leftover", None);
    let mut report = meter::snapshot(&pool, &l, NOW, Map::default()).unwrap();
    pace::add_report(&pool, &mut report);
    let groups = &report["groups"];
    assert_eq!(
        groups["claude"]["may_use"],
        json!({"how":"share","percent":80,"own":false,"says":"Up to 80%"})
    );
    assert_eq!(
        groups["codex"]["may_use"],
        json!({"how":"leftover","own":true,"says":"Only what would be lost, nothing now"})
    );
    assert!(groups["here"]["may_use"].is_null());
    assert_eq!(report["windows"]["claude-week"]["kept"], 2);
    // The forecast needs what is really left.
    assert_eq!(report["windows"]["claude-week"]["remaining"], 10);
    // The plan for the next hours counts what may be used, live and from the report.
    for (worker, funded) in [("opus", 8), ("codex", 0), ("own", 100)] {
        assert_eq!(report["pace"]["workers"][worker]["funded"], funded);
        assert_eq!(pace::writer(&pool, &l, NOW, worker).funded, funded);
    }
    let note = "group codex gives only what would be lost, and now nothing would";
    assert!(
        report["pace"]["workers"]["codex"]["notes"]
            .as_array()
            .unwrap()
            .contains(&json!(note))
    );
    assert_eq!(l.for_all(NOW), json!({"how":"share","percent":80}));
    assert_eq!(Ledger::default().for_all(NOW), json!({"how":"all"}));
}

#[test]
fn an_order_is_short_and_a_wrong_one_is_named() {
    let order = |text: &str| text.parse::<Order>();
    let (whole, one) = (order("80%").unwrap(), order("claude=80").unwrap());
    assert_eq!(whole.way, one.way);
    assert_eq!(
        (whole.account.as_str(), one.account.as_str()),
        ("", "claude")
    );
    assert_eq!(order("100").unwrap(), order("all").unwrap());
    for wrong in [
        "",
        "0",
        "101",
        "most",
        "pool",
        "=80",
        "claude=",
        "claude=-5",
        "claude=0%",
    ] {
        assert!(order(wrong).is_err(), "{wrong}");
    }
    let pool = pool();
    let mut l = Ledger::default();
    let error = choose(&pool, &mut l, &[order("cloud=80").unwrap()], None);
    let error = error.unwrap_err().to_string();
    assert_eq!(
        error,
        "this pool has no account cloud. It has claude, codex, grok, here, key"
    );
    assert!(l.uses.is_empty());
    // Someone who never chose has the same ledger as before.
    assert!(!serde_json::to_string(&l).unwrap().contains("uses"));
}

#[test]
fn an_older_spool_finds_the_stricter_choice_and_no_time() {
    let share = |percent| Way::Share { percent };
    for (way, before, strict) in [
        (share(80), share(20), json!({"how":"share","percent":20})),
        (share(20), share(80), json!({"how":"share","percent":20})),
        (Way::All, Way::Leftover, json!({"how":"leftover"})),
    ] {
        let choice = Choice {
            way,
            until: Some(9),
            before: Some(before),
        };
        let mut saved = serde_json::to_value(choice).unwrap();
        let back: Choice = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(back, choice);
        // It knows nothing of this.
        saved.as_object_mut().unwrap().remove("now");
        assert_eq!(saved, strict);
    }
    // As `main` had it for some hours.
    let short = json!({"how":"share","percent":80,"until":9,"before":{"how":"all"}});
    let short: Choice = serde_json::from_value(short).unwrap();
    assert_eq!(short.at(9), Some(Choice::for_good(Way::All)));
}

#[test]
fn a_choice_for_a_name_that_is_gone_is_told() {
    let mut pool = pool();
    let mut ledger = ledger(&pool, &[("claude-week", 50), ("codex-week", 50)]);
    chosen(
        &pool,
        &mut ledger,
        "claude=all codex=80 grok=leftover 70",
        None,
    );
    ledger.off.insert("codex".into());
    assert_eq!(ledger.strays(&pool, NOW), None);
    // Both get other names in the file.
    for (id, name) in [("codex", "home"), ("claude", "own"), ("grok", "work")] {
        let group = pool.groups.remove(id).unwrap();
        pool.groups.insert(name.into(), group);
        for worker in pool.resources.values_mut().filter(|r| r.group == id) {
            worker.group = name.into();
        }
    }
    let worker = pool.resources.remove("codex").unwrap();
    pool.resources.insert("mine".into(), worker);
    assert_eq!(
        ledger.strays(&pool, NOW).unwrap(),
        "codex may be used up to 80%, grok gives only what would be lost, codex is turned off"
    );
    // Whoever chooses again has seen it.
    chosen(&pool, &mut ledger, "home=80", None);
    assert_eq!(ledger.strays(&pool, NOW).unwrap(), "codex is turned off");
}

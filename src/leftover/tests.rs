use super::*;

/// Ten in the morning on a Sunday.
const NOW: u64 = 21_990 * DAY + 10 * HOUR;

fn pool() -> Pool {
    let observed = json!({"kind":"observed","limit":10_000,"max_age_seconds":300});
    let group = |windows: &[&str], billing| json!({"billing":billing,"slots":1,"limit":100,"windows":windows});
    let worker = |group| json!({"group":group,"command":["work"],"context_bytes":4096,"units":1});
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"default":"opus",
        "windows":{"claude-week":observed,"fable":observed,"google-short":observed,
            "google-week":observed,"key":observed},
        "groups":{
            "claude":group(&["claude-week"], "subscription"),
            "google":group(&["google-short","google-week"], "subscription"),
            "key":group(&["key"], "api")
        },
        "resources":{"opus":worker("claude"),"gemini":worker("google"),"api":worker("key")},
        "actions":{"opus":{"writer":"opus"}}
    }))
    .unwrap();
    pool.validate().unwrap();
    pool
}

/// A reading every ten minutes for so many hours, down to `left` now.
fn steady(hours: u64, per_hour: u64, left: u64, ends_at: u64) -> Vec<Level> {
    until(NOW, hours, per_hour, left, ends_at)
}

fn until(last: u64, hours: u64, per_hour: u64, left: u64, ends_at: u64) -> Vec<Level> {
    let level = |ago| Level::new(last - ago * 10 * MINUTE, left + per_hour * ago / 6, ends_at);
    let mut levels = vec![];
    for ago in (0..=hours * 6).rev() {
        note(&mut levels, level(ago));
    }
    levels
}

fn history(rows: Vec<(&str, Vec<Level>)>) -> History {
    rows.into_iter()
        .map(|(id, levels)| (id.to_owned(), levels))
        .collect()
}

/// The report of a pool whose current readings are the last ones of its history.
fn told(pool: &Pool, all: History) -> Value {
    let mut data = json!({"as_of":NOW,"windows":{}});
    for id in pool.windows.keys() {
        data["windows"][id] = match all.get(id).and_then(|levels| levels.last()) {
            Some(l) => json!({"error":null,"expired":false,"observed_at":l.at,
                "observed_remaining_bps":l.left_bps,"reset_at":l.ends_at}),
            None => json!({"error":"missing observation"}),
        };
    }
    report(pool, all, &mut data, |at| at, Worked::default());
    data
}

fn summary<'a>(data: &'a Value, id: &str) -> &'a str {
    data["windows"][id]["summary"].as_str().unwrap()
}

#[test]
fn the_history_of_months_stays_small_and_knows_how_each_period_ended() {
    let mut levels = vec![];
    let (start, days) = (NOW - 60 * DAY, 60);
    // Five hours at a time, of which more is used every day.
    for minutes in (0..days * 24 * 60).step_by(4) {
        let at = start + minutes * MINUTE;
        let into = (at - start) % (5 * HOUR);
        let used = FULL * into / (5 * HOUR) * (minutes / 1440 + 1) / days;
        note(
            &mut levels,
            Level::new(at, FULL - used, at - into + 5 * HOUR),
        );
        thin(&mut levels, at);
    }
    let last = levels.last().unwrap();
    assert!(last.at > NOW - 5 * MINUTE);
    let ended: Vec<_> = levels.iter().filter(|l| l.ended_at.is_some()).collect();
    assert_eq!(ended.len(), PERIODS);
    // The last reading before a reset is what counts, not one ten minutes before it.
    assert!(ended.iter().all(|l| l.ends_at - l.at <= 4 * MINUTE));
    assert!(ended.iter().all(|l| l.ended_at == Some(l.ends_at)));
    let day = levels.iter().filter(|l| NOW - l.at < DAY).count();
    assert!((140..=155).contains(&day), "{day}");
    assert!(levels.len() < 24 * 6 + 7 * 24 + 2 * PERIODS, "{levels:?}");
    // What does not change takes no room at all.
    let mut idle = vec![];
    for minutes in 0..3000 {
        let at = NOW - (3000 - minutes) * MINUTE;
        // The end of an untouched limit can move along.
        note(&mut idle, Level::new(at, FULL, at + 7 * DAY));
        thin(&mut idle, at);
    }
    assert_eq!(idle.len(), 2);
    assert_eq!(idle[0].ends_at - idle[0].at, 7 * DAY);
    // Nor does what a clock wrote that was ahead for a while.
    idle.push(Level::new(NOW + DAY, 5000, NOW + 7 * DAY));
    thin(&mut idle, NOW);
    assert_eq!(idle.len(), 2);
}

#[test]
fn an_early_reset_ends_a_period_and_an_ordinary_change_does_not() {
    let end = NOW + 50 * HOUR;
    let ended = |next: Level| {
        let mut levels = vec![Level::new(NOW - 60, 4500, end)];
        note(&mut levels, next);
        levels[0].ended_at
    };
    // Given back with the same end, and with a new one.
    assert_eq!(ended(Level::new(NOW, FULL, end)), Some(NOW));
    assert_eq!(ended(Level::new(NOW, FULL, NOW + 7 * DAY)), Some(NOW));
    assert_eq!(ended(Level::new(NOW, 4500, end + DAY)), Some(NOW));
    // On time, even if nobody looked for a while.
    assert_eq!(ended(Level::new(end + DAY, 9000, end + 7 * DAY)), Some(end));
    // Readings go up and down a little.
    assert_eq!(ended(Level::new(NOW, 4542, end)), None);
    assert_eq!(ended(Level::new(NOW, 4400, end + 2)), None);
    // The first use of an untouched limit sets its end.
    let mut idle = vec![Level::new(NOW - 60, FULL, end)];
    note(&mut idle, Level::new(NOW, 9900, end + 60 * MINUTE));
    assert_eq!(idle[0].ended_at, None);
}

#[test]
fn what_the_next_reading_takes_back_never_happened() {
    let end = NOW + 50 * HOUR;
    let good = |ago| Level::new(NOW - ago, 4500, end);
    for wrong in [
        Level::new(NOW - 60, FULL, end),
        Level::new(NOW - 60, 0, end),
        Level::new(NOW - 60, FULL, NOW + 7 * DAY),
    ] {
        let mut levels = vec![good(120)];
        note(&mut levels, wrong);
        note(&mut levels, good(0));
        assert_eq!(levels, [good(120), good(0)]);
    }
    // One that stays did happen, and an older one changes nothing.
    let mut levels = vec![good(120)];
    note(&mut levels, Level::new(NOW - 60, FULL, end));
    note(&mut levels, Level::new(NOW, 9900, end));
    note(&mut levels, good(30));
    assert_eq!(levels.len(), 3);
    assert_eq!(levels[0].ended_at, Some(NOW - 60));
}

#[test]
fn a_forecast_says_what_is_left_or_when_it_is_used_up() {
    let pool = pool();
    // One percent an hour, seen for a day. Sixty hours to go.
    let data = told(
        &pool,
        history(vec![
            ("claude-week", steady(30, 100, 9100, NOW + 60 * HOUR)),
            ("google-week", steady(30, 200, 3000, NOW + 60 * HOUR)),
        ]),
    );
    let claude = &data["windows"]["claude-week"]["forecast"];
    assert_eq!(claude["left_bps"], 3100);
    assert_eq!(claude["bps_per_hour"], 100);
    assert_eq!(claude["used_up_at"], Value::Null);
    assert_eq!(claude["sure"], true);
    assert_eq!(claude["held_by"], Value::Null);
    assert_eq!(
        summary(&data, "claude-week"),
        "At this pace 31% of Claude's week is left on Tuesday at 10 PM."
    );
    let google = &data["windows"]["google-week"]["forecast"];
    assert_eq!(google["left_bps"], 0);
    assert_eq!(google["used_up_at"], NOW + 15 * HOUR);
    assert_eq!(google["held_by"], "google-week");
    assert_eq!(
        summary(&data, "google-week"),
        "At this pace Antigravity's week is used up tomorrow at about 1 AM, 45 hours before it starts over. \
         It is down to its last tenth today at about 8 PM. With `--all-in` that is kept for judges \
         and urgent jobs, so it lasts longer."
    );
    // The sum says what is lost, the next one first, and what it knows nothing of.
    assert_eq!(
        data["leftover"],
        json!({"summary":"At this pace 31% of Claude's week would expire on Tuesday at 10 PM. There is no forecast for 2 of 4 limits.",
            "would_expire":["claude-week"],"no_forecast":["fable","google-short"]})
    );
    let data = told(
        &pool,
        history(vec![
            ("claude-week", steady(30, 100, 9100, NOW + 60 * HOUR)),
            ("google-week", steady(30, 100, 9100, NOW + 50 * HOUR)),
        ]),
    );
    assert_eq!(
        data["leftover"]["would_expire"],
        json!(["google-week", "claude-week"])
    );
}

#[test]
fn too_short_a_time_gives_no_forecast() {
    let mut pool = pool();
    pool.windows
        .insert("openai-grant".into(), pool.windows["key"]);
    // Nothing tells when a credit was full.
    let credit = |levels| told(&pool, history(vec![("openai-grant", levels)]));
    let steady = |hours, ahead| credit(steady(hours, 100, 5000, NOW + ahead * HOUR));
    let data = steady(2, 60);
    assert_eq!(data["windows"]["openai-grant"]["forecast"], Value::Null);
    assert_eq!(
        summary(&data, "openai-grant"),
        "It is too early to say how much of OpenAI's credit will be left on Tuesday at 10 PM."
    );
    assert_eq!(
        data["leftover"]["summary"],
        "It is too early to say what will expire unused."
    );
    // Three hours say something about sixty, and two about forty. How the last three went
    // is only known once these were seen.
    for (hours, ahead, left, sure) in [(3, 60, 0, true), (2, 40, 1000, false)] {
        let data = steady(hours, ahead);
        let credit = &data["windows"]["openai-grant"]["forecast"];
        assert_eq!(
            (&credit["left_bps"], &credit["sure"]),
            (&json!(left), &json!(sure))
        );
    }
    // Less than an hour says nothing about anything.
    let short = until(NOW, 1, 1200, 5000, NOW + 2 * HOUR).split_off(1);
    assert_eq!(
        credit(short)["windows"]["openai-grant"]["forecast"],
        Value::Null
    );
}

#[test]
fn a_limit_was_full_when_it_started() {
    let pool = pool();
    let week = |readings: u64, per_hour, left, ahead| {
        let levels = steady(readings, per_hour, left, NOW + ahead * HOUR);
        told(&pool, history(vec![("claude-week", levels)]))
    };
    // The first reading comes after half of the week, of which 30% went.
    let data = week(0, 0, 7000, 84);
    assert_eq!(
        data["windows"]["claude-week"]["forecast"],
        json!({"left_bps":4000,"low_bps":4000,"high_bps":4000,"sure":false,
            "used_up_at":null,"bps_per_hour":36,"held_by":null})
    );
    assert_eq!(
        summary(&data, "claude-week"),
        "At this pace 40% of Claude's week is left on Wednesday at 10 PM."
    );
    let sum = data["leftover"]["summary"].as_str().unwrap();
    assert!(
        sum.starts_with("At this pace up to 40% of Claude's week could expire on Wednesday "),
        "{sum}"
    );
    // It is sure once it saw the last hours.
    for (readings, sure) in [(2, false), (3, true)] {
        let data = week(readings, 100, 1600, 84);
        let claude = &data["windows"]["claude-week"]["forecast"];
        assert_eq!(claude["used_up_at"], NOW + 16 * HOUR);
        assert_eq!(claude["sure"], sure);
        assert!(!summary(&data, "claude-week").contains("At the pace of the last"));
    }
    // An end that is more than a week away does not tell when this one started.
    let data = week(9, 100, 5000, 169);
    assert_eq!(
        data["windows"]["claude-week"]["forecast"]["bps_per_hour"],
        100
    );
    // The first hours of a week say nothing about the rest.
    let early = |ahead| week(0, 0, 9000, ahead)["windows"]["claude-week"]["forecast"].is_null();
    assert_eq!((early(161), early(160)), (true, false));
}

#[test]
fn it_says_so_when_the_last_hours_tell_something_else() {
    let pool = pool();
    let end = NOW + 40 * HOUR;
    // Busy until three hours ago, and quiet since.
    let mut levels = until(NOW - 3 * HOUR, 30, 200, 5000, end);
    note(&mut levels, Level::new(NOW, 5000, end));
    let data = told(&pool, history(vec![("claude-week", levels)]));
    let claude = &data["windows"]["claude-week"]["forecast"];
    assert_eq!(claude["sure"], false);
    assert_eq!(claude["low_bps"], 0);
    assert_eq!(claude["high_bps"], 5000);
    let text = summary(&data, "claude-week");
    assert!(
        text.ends_with(" At the pace of the last 3 hours, 50% of it is left."),
        "{text}"
    );
    // The first line warns of what can be lost, and says that it is not sure.
    let sum = data["leftover"]["summary"].as_str().unwrap();
    assert!(
        sum.starts_with("At this pace up to 50% of Claude's week could expire on Tuesday at 2 AM."),
        "{sum}"
    );
}

#[test]
fn time_with_nothing_left_says_nothing_about_the_pace() {
    let pool = pool();
    // Two percent an hour until nothing was left. A day later it started over.
    let reset = NOW - 2 * HOUR;
    let mut levels = until(reset - DAY, 30, 200, 0, reset);
    note(&mut levels, Level::new(reset - 60, 0, reset));
    for ago in (0..=12).rev() {
        let at = NOW - ago * 10 * MINUTE;
        let left = FULL - 200 * (12 - ago) / 6;
        note(&mut levels, Level::new(at, left, reset + 7 * DAY));
    }
    let data = told(&pool, history(vec![("claude-week", levels)]));
    let claude = &data["windows"]["claude-week"]["forecast"];
    assert_eq!(claude["bps_per_hour"], 200);
    assert_eq!(claude["used_up_at"], NOW + 48 * HOUR);
    assert!(summary(&data, "claude-week").ends_with(" Its last period ended with 0% left."));
}

#[test]
fn hours_before_a_reset_that_nobody_saw_belong_to_the_last_day_too() {
    let pool = pool();
    // A busy day, then nobody looked until some hours after it started over.
    let week = |unseen: u64, since: u64| {
        let reset = NOW - since;
        let mut levels = until(reset - unseen, 24, 240, 4000, reset);
        let left = FULL - since / HOUR * 50;
        for level in until(NOW, since / HOUR, 50, left, reset + 7 * DAY) {
            note(&mut levels, level);
        }
        let data = told(&pool, history(vec![("claude-week", levels)]));
        let early = "It is too early to say how much of Claude's week will be left ";
        let row = &data["windows"]["claude-week"]["forecast"];
        let told = summary(&data, "claude-week").starts_with(early);
        assert_eq!(told, row.is_null(), "{data:#}");
        (row["bps_per_hour"].as_u64(), row["sure"].as_bool())
    };
    // What went five days ago says nothing about this week, and two hours say too little.
    assert_eq!(week(5 * DAY, 2 * HOUR), (None, None));
    // After a night two of the 24 hours are from today and 14 from yesterday.
    assert_eq!(
        week(8 * HOUR, 2 * HOUR),
        (Some((2 * 50 + 14 * 240) / 16), Some(false))
    );
    // How the last hours went is not known before most of them were seen.
    assert_eq!(week(8 * HOUR, 0), (Some(240), Some(false)));
    // One reading a day after the reset says how that day went, and no more. That is so in a
    // new factory, and also if there are readings from before a pause of four days.
    let reset = NOW - DAY;
    let first = |mut levels: Vec<Level>| {
        note(&mut levels, Level::new(NOW, 9900, reset + 7 * DAY));
        let data = told(&pool, history(vec![("claude-week", levels)]));
        let row = &data["windows"]["claude-week"]["forecast"];
        let expires = data["leftover"]["summary"].as_str().unwrap();
        assert!(
            expires.starts_with("At this pace up to 93% of Claude's week could expire "),
            "{expires}"
        );
        (row["left_bps"].as_u64(), row["sure"].as_bool())
    };
    assert_eq!(first(vec![]), (Some(9300), Some(false)));
    let before = until(reset - 3 * DAY, 24, 100, 9000 - 2400, reset);
    assert_eq!(first(before), (Some(9300), Some(false)));
}

#[test]
fn what_went_before_the_first_reading_of_a_period_counts() {
    let pool = pool();
    // It started over ten hours ago. Two percent an hour went, also in the first five of
    // them, when nobody looked.
    let reset = NOW - 10 * HOUR;
    let mut levels = vec![Level::new(reset - 60, 2000, reset)];
    for level in steady(5, 200, 8000, NOW + 20 * HOUR) {
        note(&mut levels, level);
    }
    let data = told(&pool, history(vec![("key", levels)]));
    let key = &data["windows"]["key"]["forecast"];
    assert_eq!(key["bps_per_hour"], 200);
}

#[test]
fn a_night_in_which_nobody_worked_does_not_slow_the_morning_down() {
    let pool = pool();
    // Five hours ended at midnight. The next ones began at eight, with the first request.
    // An eighth went in each hour of work, before the night and after it.
    let (midnight, end) = (NOW - 10 * HOUR, NOW + 3 * HOUR);
    let mut levels = until(midnight - HOUR, 3, 1250, 4000, midnight);
    note(&mut levels, Level::new(NOW, 7500, end));
    let data = told(&pool, history(vec![("google-short", levels)]));
    let short = &data["windows"]["google-short"]["forecast"];
    assert_eq!(short["bps_per_hour"], 1250);
    assert_eq!(short["left_bps"], 3750);
}

#[test]
fn what_an_early_reset_gave_back_is_no_use() {
    let pool = pool();
    let (old, new) = (NOW + 9 * HOUR, NOW + 60 * HOUR);
    // Two percent an hour, before a free reset six hours ago and after it.
    let mut levels = until(NOW - 6 * HOUR, 12, 200, 4000, old);
    let after = steady(6, 200, 8800, new);
    after
        .into_iter()
        .skip(1)
        .for_each(|level| note(&mut levels, level));
    let data = told(&pool, history(vec![("key", levels)]));
    let key = &data["windows"]["key"];
    assert_eq!(key["past"][0]["left_bps"], 4000);
    let pace = key["forecast"]["bps_per_hour"].as_u64().unwrap();
    assert!((195..=200).contains(&pace), "{pace}");
}

#[test]
fn limits_are_called_what_people_call_them() {
    let mut pool = pool();
    let window = pool.windows["key"];
    for id in [
        "codex-primary",
        "openai-grant",
        "devin-max-week",
        "duet-day",
        "claude-2-week",
        "cursor-month",
        "acme-week",
    ] {
        pool.windows.insert(id.into(), window);
    }
    for (id, text) in [
        ("fable", "Claude Fable's week"),
        ("google-short", "Antigravity's five-hour limit"),
        ("codex-primary", "Codex's week"),
        ("openai-grant", "OpenAI's credit"),
        ("devin-max-week", "Devin's week"),
        ("duet-day", "Claude Duet's day"),
        ("claude-2-week", "Claude 2's week"),
        ("cursor-month", "Cursor's month"),
        ("acme-week", "acme-week"),
        ("key", "key"),
    ] {
        assert_eq!(called(&pool, id), text);
    }
    // Credit ends for good.
    let grant = steady(30, 200, 3000, NOW + 60 * HOUR);
    let data = told(&pool, history(vec![("openai-grant", grant)]));
    assert_eq!(
        summary(&data, "openai-grant"),
        "At this pace OpenAI's credit is used up tomorrow at about 1 AM, 45 hours before it ends. \
         It is down to its last tenth today at about 8 PM. With `--all-in` that is kept for judges \
         and urgent jobs, so it lasts longer."
    );
    let grant = steady(30, 200, 0, NOW + 60 * HOUR);
    let data = told(&pool, history(vec![("openai-grant", grant)]));
    assert_eq!(
        summary(&data, "openai-grant"),
        "OpenAI's credit is used up. It ends on Tuesday at 10 PM."
    );
    // With a second limit, the first one of Codex is the short one.
    pool.windows.insert("codex-secondary".into(), window);
    assert_eq!(called(&pool, "codex-primary"), "Codex's five-hour limit");
    assert_eq!(called(&pool, "codex-secondary"), "Codex's week");
}

#[test]
fn a_plan_is_not_used_up_while_a_limit_of_your_own_gives_nothing() {
    let mut pool = pool();
    let own = json!({"kind":"periodic","limit":40,"seconds":7 * DAY});
    let own = serde_json::from_value(own).unwrap();
    pool.windows.remove("google-short");
    pool.windows.insert("google-own".into(), own);
    let google = pool.groups.get_mut("google").unwrap();
    google.windows = vec!["google-week".into(), "google-own".into()];
    let forecast = |opens: u64| {
        let week = steady(30, 200, 3000, NOW + 60 * HOUR);
        let own = steady(30, 150, 0, NOW + opens * HOUR);
        let all = history(vec![("google-week", week), ("google-own", own)]);
        told(&pool, all)["windows"]["google-week"]["forecast"].take()
    };
    // At two percent an hour it is gone after 15, and these begin in 40.
    let week = forecast(40);
    assert_eq!(week["used_up_at"], NOW + 55 * HOUR, "{week}");
    // Only the last five hours are left for it, and the rest is lost.
    let week = forecast(55);
    assert_eq!(week["used_up_at"], json!(null), "{week}");
    assert_eq!(week["left_bps"], 3000 - 5 * 200);
    assert_eq!(week["held_by"], "google-own");
}

#[test]
fn a_longer_limit_holds_a_shorter_one_and_the_other_way_round() {
    let pool = pool();
    let google = |short, week| {
        let all = history(vec![("google-short", short), ("google-week", week)]);
        told(&pool, all)
    };
    // To the full hour this would be five o'clock, and it starts over before that.
    let data = google(
        steady(3, 2000, 4000 * 104 / 120, NOW + 105 * MINUTE),
        steady(30, 200, 3000, NOW + 60 * HOUR),
    );
    let says = "At this pace Antigravity's five-hour limit is used up today at 11:44 AM, \
                less than an hour before it starts over.";
    assert!(summary(&data, "google-short").starts_with(says), "{data:#}");
    // The week is used up tomorrow, so what is left of five hours is no loss.
    let data = google(
        steady(4, 500, 8000, NOW + 4 * HOUR),
        steady(30, 200, 3000, NOW + 60 * HOUR),
    );
    let short = &data["windows"]["google-short"]["forecast"];
    assert_eq!(short["left_bps"], 6000);
    assert_eq!(short["held_by"], "google-week");
    assert_eq!(
        summary(&data, "google-short"),
        "At this pace 60% of Antigravity's five-hour limit is left today at 2 PM. What holds the work back is Antigravity's week."
    );
    assert_eq!(data["leftover"]["would_expire"], json!([]));

    // A full five hours take a fifth of the week, and nothing is left of these. Only two
    // more begin before the week is over.
    let data = google(
        steady(3, 2250, 0, NOW + HOUR),
        steady(10, 450, 5500, NOW + 10 * HOUR),
    );
    let week = &data["windows"]["google-week"]["forecast"];
    assert_eq!(week["left_bps"], 5500 - 2 * 2000);
    assert_eq!(week["held_by"], "google-short");
    assert_eq!(data["leftover"]["would_expire"], json!(["google-week"]));

    // The same with a little left of the five hours, where nothing went in the last one.
    let quiet = |hours, per_hour, left, end| {
        let mut levels = until(NOW - HOUR, hours, per_hour, left, end);
        note(&mut levels, Level::new(NOW, left, end));
        levels
    };
    let data = google(
        quiet(3, 3000, 500, NOW + HOUR),
        quiet(5, 600, 7000, NOW + 6 * HOUR),
    );
    let week = &data["windows"]["google-week"]["forecast"];
    assert_eq!(week["left_bps"], 7000 - (500 + 10_000) / 5);
    assert_eq!(week["held_by"], "google-short");
    // With less to do nothing holds the work back.
    let data = google(
        steady(4, 1000, 5000, NOW + HOUR),
        steady(10, 100, 9000, NOW + 10 * HOUR),
    );
    let week = &data["windows"]["google-week"]["forecast"];
    assert_eq!(week["left_bps"], 8000);
    assert_eq!(week["held_by"], Value::Null);
    // The last of a week does not last for all of the five hours.
    let data = google(
        steady(4, 1500, 4000, NOW + HOUR),
        steady(4, 600, 200, NOW + 10 * HOUR),
    );
    let short = &data["windows"]["google-short"]["forecast"];
    assert_eq!(short["left_bps"], 4000 - 200 * 1500 / 600);
    // Too little use of one of them does not tell how both go together.
    for (short, week) in [(450, 100), (1800, 40)] {
        let data = google(
            steady(4, short, 100, NOW + HOUR),
            steady(4, week, 9000, NOW + HOUR),
        );
        let left = &data["windows"]["google-week"]["forecast"]["left_bps"];
        assert_eq!(*left, 9000 - week, "{data:#}");
    }
}

#[test]
fn a_shorter_limit_holds_a_week_back_if_all_of_it_together_lets_less_through() {
    let pool = pool();
    // Four hours took so much of both, and for two more nobody looked. The week has five days
    // to go, in which 24 times five hours begin.
    let holds = |short: u64, week: u64, left: u64| {
        let steady = |per_hour, left, end| until(NOW - 2 * HOUR, 4, per_hour, left, end);
        let all = history(vec![
            ("google-short", steady(short, 2000, NOW + HOUR)),
            ("google-week", steady(week, left, NOW + 5 * DAY)),
        ]);
        let mut found = View::new(&pool, all, &json!({"windows":{}}), NOW, Worked::default())
            .holds_back()
            .into_iter();
        (found.next(), found.next())
    };
    let short = |holds: bool| (Some(("google-short".to_owned(), holds)), None);
    // A tenth of the week in five hours is more than enough, and three percent are not.
    assert_eq!(holds(1000, 100, 8500), short(false));
    assert_eq!(holds(2000, 60, 8500), short(true));
    assert_eq!(holds(2000, 60, 7000), short(false));
    // Too little went to say so.
    assert_eq!(holds(1000, 40, 8500), (None, None));
}

#[test]
fn the_tightest_limit_holds() {
    let mut pool = pool();
    let window = pool.windows["key"];
    let google = pool.groups.get_mut("google").unwrap();
    google.windows.push("google-day".into());
    pool.windows.insert("google-day".into(), window);
    // Five percent of the day are left, and only one more begins before the week is over.
    // Nobody saw the start of this one.
    let data = told(
        &pool,
        history(vec![
            ("google-short", steady(4, 1000, 5000, NOW + HOUR)),
            ("google-day", steady(4, 1000, 500, NOW + 2 * HOUR)),
            ("google-week", steady(20, 200, 6000, NOW + 20 * HOUR)),
        ]),
    );
    let week = &data["windows"]["google-week"]["forecast"];
    assert_eq!(week["left_bps"], 6000 - (500 + 10_000) / 5);
    assert_eq!(week["held_by"], "google-day");
}

#[test]
fn what_is_lost_is_what_the_longest_limit_has_left() {
    let mut pool = pool();
    let week = NOW + 60 * HOUR;
    let data = told(
        &pool,
        history(vec![
            ("claude-week", steady(30, 200, 3000, week)),
            ("fable", steady(30, 0, FULL, week)),
            ("key", steady(30, 0, FULL, week)),
        ]),
    );
    // No worker uses Fable here, but its week is part of the week of Claude.
    for id in ["fable", "claude-week"] {
        assert_eq!(data["windows"][id]["forecast"]["held_by"], "claude-week");
    }
    // A key costs what it is used for. Nothing of it expires.
    assert_eq!(data["windows"]["key"]["forecast"]["left_bps"], FULL);
    assert_eq!(
        data["leftover"]["summary"],
        "Nothing expires unused this week. There is no forecast for 2 of 4 limits."
    );
    // Five hours are part of a week, also of one that nobody read.
    let short = steady(4, 500, 8000, NOW + 4 * HOUR);
    let data = told(&pool, history(vec![("google-short", short)]));
    assert_eq!(data["leftover"]["would_expire"], json!([]));

    // One model's own week is part of the account's, whatever they are called.
    let window = pool.windows["key"];
    let mut flash = pool.resources["gemini"].clone();
    flash.windows.push("flash-week".into());
    pool.resources.insert("flash".into(), flash);
    pool.windows.insert("flash-week".into(), window);
    let data = told(
        &pool,
        history(vec![
            ("flash-week", steady(30, 100, 9000, week)),
            ("google-week", steady(30, 100, 8000, week)),
        ]),
    );
    assert_eq!(data["leftover"]["would_expire"], json!(["google-week"]));

    // Where the names do not tell which one is longer, their ends do.
    let google = pool.groups.get_mut("google").unwrap();
    google.windows = vec!["burst".into(), "total".into()];
    for id in ["burst", "total"] {
        pool.windows.insert(id.into(), window);
    }
    let data = told(
        &pool,
        history(vec![
            ("burst", steady(4, 500, 8000, NOW + 4 * HOUR)),
            ("total", steady(30, 100, 8000, week)),
        ]),
    );
    assert_eq!(data["leftover"]["would_expire"], json!(["total"]));

    // Without Fable there is still all the rest of Claude, also where nobody here uses it.
    pool.groups.get_mut("claude").unwrap().windows.clear();
    let data = told(
        &pool,
        history(vec![
            ("fable", steady(30, 200, 3000, week)),
            ("claude-week", steady(30, 100, 9100, week)),
        ]),
    );
    assert_eq!(data["windows"]["fable"]["forecast"]["held_by"], "fable");
    let claude = &data["windows"]["claude-week"]["forecast"];
    assert_eq!(claude["held_by"], Value::Null);
    assert_eq!(data["leftover"]["would_expire"], json!(["claude-week"]));
}

#[test]
fn a_limit_whose_time_has_not_begun_loses_nothing() {
    let pool = pool();
    let full = |ago, ends_at| Level::new(NOW - ago, FULL, ends_at);
    // Some name an end that moves along until the first request. Claude names none, and
    // its reader one that is near.
    let moves = |ago| full(ago, NOW - ago + 7 * DAY);
    let near = |ago| full(ago, NOW - ago + 5 * MINUTE);
    for idle in [
        vec![moves(9 * HOUR), moves(0)],
        vec![near(9 * HOUR), near(HOUR), near(0)],
        vec![near(0)],
    ] {
        let mut levels = vec![];
        idle.into_iter().for_each(|level| note(&mut levels, level));
        assert!(levels.iter().all(|l| l.ended_at.is_none()), "{levels:?}");
        let data = told(&pool, history(vec![("claude-week", levels)]));
        assert_eq!(data["windows"]["claude-week"]["forecast"], Value::Null);
        assert_eq!(
            summary(&data, "claude-week"),
            "Claude's week has not started. Its time begins with the first request."
        );
        let silent = data["leftover"]["no_forecast"].as_array().unwrap();
        assert!(!silent.contains(&json!("claude-week")));
    }
    // Nobody looked since, and the near end passed. Nothing ended with it.
    let mut data = json!({"as_of":NOW,"windows":{"claude-week":{"error":"stale observation"}}});
    let once = history(vec![("claude-week", vec![near(HOUR)])]);
    report(&pool, once, &mut data, |at| at, Worked::default());
    assert_eq!(data["windows"]["claude-week"]["past"], json!([]));
    // An end that stays is one of a time that runs, and all of it can be lost.
    let end = NOW - HOUR;
    let mut levels = vec![];
    for level in [
        near(7 * DAY),
        full(6 * DAY, end),
        full(5 * DAY, end),
        full(HOUR + 60, end),
    ] {
        note(&mut levels, level);
        thin(&mut levels, NOW);
    }
    note(&mut levels, near(0));
    let data = told(&pool, history(vec![("claude-week", levels)]));
    assert_eq!(
        summary(&data, "claude-week"),
        "Claude's week has not started. Its time begins with the first request. Its last period ended with 100% left."
    );
}

#[test]
fn a_report_says_which_limit_nobody_began_for_all_who_show_it() {
    let pool = pool();
    let full = |ago, ends_at| Level::new(NOW - ago, FULL, ends_at);
    let row = |levels: Vec<Level>| {
        let data = told(&pool, history(vec![("google-week", levels)]));
        let row = data["windows"]["google-week"].clone();
        let waits = holdings::waits("google-week", &row);
        (row["unbegun"] == true, waits)
    };
    // One reading alone cannot tell of an end that moves along.
    let moves = |ago| full(ago, NOW - ago + 7 * DAY);
    assert_eq!(row(vec![moves(9 * HOUR), moves(0)]), (true, true));
    let end = NOW + 6 * DAY;
    assert_eq!(row(vec![full(9 * HOUR, end), full(0, end)]), (false, false));
    let used = Level::new(NOW, FULL - 100, NOW + 7 * DAY);
    assert_eq!(row(vec![moves(9 * HOUR), used]), (false, false));
}

#[test]
fn an_end_that_moves_along_is_none_however_soon_somebody_looks_again() {
    let pool = pool();
    let starts = NOW - HOUR;
    let end = NOW + 4 * DAY;
    for apart in [1, 3, 59, 61, 5 * MINUTE, HOUR] {
        // What the readers of Claude, z.ai and the pages name before the first request. Some
        // tools ask for the time twice, so theirs is off by a second.
        for ahead in [5 * MINUTE, 15 * MINUTE] {
            for late in [0, 1] {
                let near = |at: u64, late| Level::new(at, FULL, at + ahead + late);
                let mut levels = vec![];
                note(&mut levels, near(starts, 0));
                note(&mut levels, near(starts + apart, late));
                assert!(!begun(&levels), "{apart} {ahead} {late}");
                // So nothing of it ends, when somebody looks after it as well.
                note(&mut levels, near(starts + 2 * apart + HOUR, 0));
                thin(&mut levels, starts + 2 * apart + HOUR);
                assert!(levels.iter().all(|l| l.ended_at.is_none()), "{levels:?}");
                assert!(!begun(&levels), "{apart} {ahead} {late}");
                let again = Level::new(NOW, FULL, NOW + ahead);
                let all = vec![Level::new(NOW - apart, FULL, NOW - apart + ahead), again];
                let data = told(&pool, history(vec![("claude-week", all)]));
                assert_eq!(data["windows"]["claude-week"]["forecast"], Value::Null);
                assert_eq!(data["leftover"]["would_expire"], json!([]));
            }
        }
        // One that runs keeps its end, but for the seconds that its provider rounds. That
        // little was used shows as all of it.
        for wobble in [0, 1, 4] {
            let runs = |at, wobble| Level::new(at, FULL, end + wobble);
            let mut levels = vec![];
            note(&mut levels, runs(NOW - apart, wobble));
            note(&mut levels, runs(NOW, 0));
            assert!(begun(&levels), "{apart} {wobble}");
            let last = Level::new(end - 60, FULL, end);
            note(&mut levels, last);
            note(&mut levels, Level::new(end + 60, FULL, end + 360));
            let past: Vec<_> = levels.iter().filter_map(|l| l.ended_at).collect();
            assert_eq!(past, [end], "{apart} {wobble}");
        }
    }
    // In its last hour only a while between two looks tells that it runs.
    let soon = NOW + 10 * MINUTE;
    let runs = |ago, wobble| Level::new(NOW - ago, FULL, soon + wobble);
    assert!(!begun(&[runs(0, 0)]) && !begun(&[runs(3, 0), runs(0, 1)]));
    assert!(begun(&[runs(59, 2), runs(0, 0)]));
    assert!(begun(&[runs(HOUR, 1), runs(3, 0), runs(0, 1)]));
    // A week whose end moves along is known by that once two looks are far enough apart.
    let moves = |ago| Level::new(NOW - ago, FULL, NOW - ago + 7 * DAY);
    for apart in [59, 61, HOUR] {
        assert!(!begun(&[moves(apart), moves(0)]), "{apart}");
        assert!(!begun(&[moves(apart), moves(3), moves(0)]), "{apart}");
    }
}

#[test]
fn a_limit_of_your_own_that_you_change_did_not_start_over() {
    let pool: Pool = serde_json::from_value(json!({
        "version":1,"default":"api",
        "windows":{"key-month":{"kind":"monthly","limit":40}},
        "groups":{"key":{"billing":"api","slots":1,"limit":100,"windows":["key-month"]}},
        "resources":{"api":{"group":"key","command":["work"],"context_bytes":4096,"units":1}},
        "actions":{"api":{"writer":"api"}}
    }))
    .unwrap();
    let ends = NOW + 9 * DAY;
    let used = |at, used: u64, limit: u64| {
        let left = limit.saturating_sub(used) * FULL / limit;
        Level::new(at, left, ends).limit(limit)
    };
    // Three of twelve calls, and then the limit becomes another one.
    for (limit, left) in [(40, 9250), (7, 5715), (3, 0), (12, 7500)] {
        for next in [3, 4] {
            let mut levels = vec![];
            note(&mut levels, used(NOW - 3 * HOUR, 1, 12));
            note(&mut levels, used(NOW - 2 * HOUR, 3, 12));
            note(&mut levels, used(NOW, next, limit));
            assert!(levels.iter().all(|l| l.ended_at.is_none()), "{levels:?}");
            // What was used stays used, so the pace is right too.
            assert_eq!(levels[1].left_bps, left);
            assert!(levels[0].left_bps > levels[1].left_bps);
        }
    }
    // The same before the next call, when only the pool knows of it.
    let before = history(vec![("key-month", vec![used(NOW - 2 * HOUR, 3, 12)])]);
    let row = json!({"error":null,"remaining":37,"reset_at":ends});
    let mut data = json!({"as_of":NOW,"windows":{"key-month":row}});
    report(&pool, before, &mut data, |at| at, Worked::default());
    assert_eq!(data["windows"]["key-month"]["past"], json!([]));
    // What really comes back early still does.
    let mut levels = vec![used(NOW - HOUR, 9, 12)];
    note(&mut levels, used(NOW, 1, 12));
    assert_eq!(levels[0].ended_at, Some(NOW));
}

#[test]
fn the_report_tells_how_the_last_periods_ended() {
    let pool = pool();
    let period = |n: u64, left| {
        let end = NOW - n * 5 * HOUR;
        Level::new(end - 60, left, end)
    };
    let mut levels = vec![];
    for (n, left) in [(3, 8900), (2, 8450), (1, 0)] {
        note(&mut levels, period(n, left));
    }
    let later = levels.clone();
    note(&mut levels, Level::new(NOW, 9000, NOW + 60));
    let data = told(&pool, history(vec![("google-short", levels)]));
    let google = &data["windows"]["google-short"];
    assert_eq!(
        google["past"][0],
        json!({"ended_at":NOW - 5 * HOUR,"left_bps":0,"read_at":NOW - 5 * HOUR - 60,"at_most":false,"early":false})
    );
    assert_eq!(google["past"].as_array().unwrap().len(), 3);
    assert!(
        summary(&data, "google-short")
            .ends_with(" Its last periods ended with 0%, 84%, 89% left, the latest first."),
        "{data:#}"
    );
    // It tells only of the latest ones.
    let mut levels = vec![];
    (1..9)
        .rev()
        .for_each(|n| note(&mut levels, period(n, 5000)));
    note(&mut levels, Level::new(NOW, 9000, NOW + 60));
    let data = told(&pool, history(vec![("google-short", levels)]));
    let past = data["windows"]["google-short"]["past"].as_array().unwrap();
    assert_eq!(past.len(), SHOWN);
    // Nobody read it since the last one ended. It ended all the same.
    let mut data = json!({"as_of":NOW,"windows":{"google-short":{"error":"stale observation"}}});
    for id in ["claude-week", "fable", "google-week", "key"] {
        data["windows"][id] = json!({"error":"missing observation"});
    }
    report(
        &pool,
        history(vec![("google-short", later)]),
        &mut data,
        |at| at,
        Worked::default(),
    );
    assert_eq!(data["windows"]["google-short"]["past"][0]["left_bps"], 0);
    assert_eq!(data["leftover"], Value::Null);
    // An early reset comes with its time.
    let mut early = vec![Level::new(NOW - 26 * HOUR, 4500, NOW + HOUR)];
    note(&mut early, Level::new(NOW - 25 * HOUR, FULL, NOW + HOUR));
    let data = told(&pool, history(vec![("google-week", early)]));
    assert_eq!(data["windows"]["google-week"]["past"][0]["early"], true);
    assert_eq!(
        summary(&data, "google-week"),
        "It started over early, yesterday at 9 AM, with 45% left."
    );
    let says = &data["windows"]["google-week"]["at_resets"]["says"];
    assert!(
        says.as_str()
            .unwrap()
            .ends_with("started over only early lately."),
        "{says}"
    );
}

#[test]
fn a_plan_tells_four_weeks_of_resets_and_which_of_them_nobody_saw() {
    let pool = pool();
    let end = NOW + DAY;
    let week = |ago: u64, left| {
        let end = end - ago * 7 * DAY;
        Level::new(end - HOUR, left, end)
    };
    let read = |levels: &mut Vec<Level>, level: Level| {
        let at = level.at;
        note(levels, level);
        thin(levels, at);
    };
    let past = |data: &Value, id: &str| -> Vec<(u64, Option<u64>)> {
        let rows = data["windows"][id]["past"].as_array().unwrap();
        let row = |row: &Value| (row["ended_at"].as_u64().unwrap(), row["left_bps"].as_u64());
        rows.iter().map(row).collect()
    };
    let back = |ago: u64| end - ago * 7 * DAY;
    // Nobody looked at the week that ended two weeks ago.
    let mut levels = vec![];
    for (ago, left) in [(5, 7000), (4, 1200), (3, 800), (1, 300)] {
        read(&mut levels, week(ago, left));
    }
    let silent = levels.clone();
    read(&mut levels, Level::new(NOW, 9000, end));
    let data = told(&pool, history(vec![("claude-week", levels)]));
    let four = [
        (back(1), Some(300)),
        (back(2), None),
        (back(3), Some(800)),
        (back(4), Some(1200)),
    ];
    assert_eq!(past(&data, "claude-week")[..4], four);
    let row = &data["windows"]["claude-week"]["past"][1];
    assert_eq!(
        *row,
        json!({"ended_at":back(2),"left_bps":null,"read_at":null,"at_most":false,"early":false})
    );
    let says = summary(&data, "claude-week");
    let ends = "Its last periods ended with 3%, unknown, 8%, 12%, 70% left, the latest first.";
    assert!(says.ends_with(ends), "{says}");
    // Nor at any since then: nine days later one more has ended.
    let mut later = json!({"as_of":NOW + 9 * DAY,"windows":{}});
    for id in pool.windows.keys() {
        later["windows"][id] = json!({"error":"missing observation"});
    }
    report(
        &pool,
        history(vec![("claude-week", silent)]),
        &mut later,
        |at| at,
        Worked::default(),
    );
    let latest = [(end + 7 * DAY, None), (end, None), (back(1), Some(300))];
    assert_eq!(past(&later, "claude-week")[..3], latest);
    // A week that begins with the first use did not begin while somebody saw it untouched.
    let mut levels = vec![];
    read(&mut levels, Level::new(NOW - 20 * DAY, 400, NOW - 19 * DAY));
    for hours in (6 * 24..19 * 24).rev() {
        let at = NOW - hours * HOUR;
        read(&mut levels, Level::new(at, FULL, at + 7 * DAY));
    }
    read(&mut levels, Level::new(NOW, 5000, NOW + DAY));
    let data = told(&pool, history(vec![("google-week", levels)]));
    assert_eq!(past(&data, "google-week"), [(NOW - 19 * DAY, Some(400))]);
    // Where a longer limit decides what is lost, a night without a reading says nothing.
    let mut levels = vec![];
    let night = NOW - 14 * HOUR;
    read(&mut levels, Level::new(night - 60, 2000, night));
    read(&mut levels, Level::new(NOW, 9000, NOW + 4 * HOUR));
    let data = told(&pool, history(vec![("google-short", levels)]));
    assert_eq!(past(&data, "google-short"), [(night, Some(2000))]);
    // Nor does one long before the end, after which somebody may have used the rest.
    let mut levels = vec![];
    read(&mut levels, Level::new(night - 4 * HOUR, 9500, night));
    read(&mut levels, Level::new(NOW, 9000, NOW + 4 * HOUR));
    let data = told(&pool, history(vec![("google-short", levels)]));
    assert_eq!(past(&data, "google-short"), []);
    let says = summary(&data, "google-short");
    assert!(!says.contains("last period"), "{says}");
}

#[test]
fn a_period_that_an_early_reset_cut_short_did_not_end_with_something_left() {
    let pool = pool();
    let (first, second, third) = (NOW - 20 * DAY, NOW - 13 * DAY, NOW - 2 * DAY);
    let readings = |odd: Option<Level>| {
        let mut levels = vec![];
        for level in [
            // The first week runs to its end. The second starts over four days before that.
            Some(Level::new(first - 60, 1200, first)),
            Some(Level::new(second - 4 * DAY - 60, 4500, second)),
            Some(Level::new(second - 4 * DAY, FULL, third)),
            Some(Level::new(third - 180, 100, third)),
            Some(Level::new(third - 120, 100, third)),
            odd,
            Some(Level::new(third - 60, 100, third)),
            Some(Level::new(NOW, 9000, NOW + 5 * DAY)),
        ] {
            level.into_iter().for_each(|level| note(&mut levels, level));
        }
        told(&pool, history(vec![("google-week", levels)]))
    };
    let data = readings(None);
    let past = data["windows"]["google-week"]["past"].as_array().unwrap();
    let past: Vec<_> = past.iter().map(|p| (&p["left_bps"], &p["early"])).collect();
    assert_eq!(
        json!(past),
        json!([[100, false], [4500, true], [1200, false]])
    );
    assert!(
        summary(&data, "google-week")
            .ends_with("Its last periods ended with 1%, 12% left, the latest first."),
        "{data:#}"
    );
    // One odd reading is no reset.
    let odd = Level::new(third - 90, FULL, third + 7 * DAY);
    assert_eq!(readings(Some(odd)), data);
}

#[test]
fn a_plan_says_what_it_left_at_its_last_reset_and_on_average_of_four_weeks() {
    let pool = pool();
    let end = NOW + DAY;
    // What was left so many weeks ago, an hour before the end.
    let left = |weeks: &[(u64, u64)]| {
        let mut levels = vec![];
        for (ago, bps) in weeks {
            let end = end - ago * 7 * DAY;
            note(&mut levels, Level::new(end - HOUR, *bps, end));
        }
        note(&mut levels, Level::new(NOW, 9000, end));
        told(&pool, history(vec![("claude-week", levels)]))
    };
    let resets = |data: &Value| data["windows"]["claude-week"]["at_resets"].clone();
    // The fifth week is too long ago, and of the second nobody knows.
    let data = left(&[(5, 9000), (4, 1200), (3, 800), (1, 300)]);
    let says = "Claude's week had 3% left at its last reset. Over four weeks it was 8% on average, which is not under 5%. Of 4 resets, 1 had no reading.";
    assert_eq!(
        resets(&data),
        json!({"last_bps":300,"last_at_most":false,"average_bps":766,"average_at_most":false,
            "under_goal":false,"read":3,"unread":1,"says":says})
    );
    // A shorter limit of the same plan loses nothing by itself, and a key costs what it does.
    for id in ["google-short", "key"] {
        assert_eq!(data["windows"][id]["at_resets"], Value::Null);
    }
    let none = json!({"last_bps":null,"last_at_most":false,"average_bps":null,
        "average_at_most":false,"under_goal":null,"read":0,"unread":0,
        "says":"Antigravity's week was not read yet."});
    assert_eq!(data["windows"]["google-week"]["at_resets"], none);
    let good = resets(&left(&[(2, 600), (1, 200)]));
    let says = "Claude's week had 2% left at its last reset. Over four weeks it was 4% on average, which is under 5%.";
    assert_eq!(
        (&good["says"], &good["under_goal"]),
        (&json!(says), &json!(true))
    );
    let gone = resets(&left(&[(2, 600)]));
    let says = "Nobody read what Claude's week had left at its last reset. Over four weeks it was 6% on average, which is not under 5%. Of 2 resets, 1 had no reading.";
    assert_eq!(
        (&gone["says"], &gone["last_bps"]),
        (&json!(says), &Value::Null)
    );
    // What was left long before the end somebody may have used after that. So it is the most
    // that was lost, and no reason to say nothing of it.
    let old = |bps: u64| {
        let mut levels = vec![Level::new(end - 14 * DAY - HOUR, 200, end - 14 * DAY)];
        note(
            &mut levels,
            Level::new(end - 7 * DAY - 13 * HOUR, bps, end - 7 * DAY),
        );
        note(&mut levels, Level::new(NOW, 9000, end));
        told(&pool, history(vec![("claude-week", levels)]))
    };
    let data = old(900);
    let says = "Claude's week had at most 9% left at its last reset, read 13 hours before. Over four weeks it was at most 6% on average, which is not surely under 5%.";
    assert_eq!(
        resets(&data),
        json!({"last_bps":900,"last_at_most":true,"average_bps":550,"average_at_most":true,
            "under_goal":false,"read":2,"unread":0,"says":says})
    );
    let ends = "Its last periods ended with at most 9%, 2% left, the latest first.";
    assert!(summary(&data, "claude-week").ends_with(ends), "{data:#}");
    let row = &data["windows"]["claude-week"]["past"][0];
    let read_at = json!(end - 7 * DAY - 13 * HOUR);
    assert_eq!(
        (&row["left_bps"], &row["at_most"], &row["read_at"]),
        (&json!(900), &json!(true), &read_at)
    );
    // Also if somebody used it after that, the average is under the goal.
    let good = resets(&old(700));
    let ends = "Over four weeks it was at most 4% on average, which is under 5%.";
    assert!(good["says"].as_str().unwrap().ends_with(ends), "{good}");
    assert_eq!(good["under_goal"], true);
    // With so little nobody asks when it was read.
    let little = resets(&old(400));
    assert_eq!(
        (&little["last_bps"], &little["last_at_most"]),
        (&json!(400), &json!(false))
    );
    // One that came early ended nothing that somebody could have used in time.
    let mut levels = vec![];
    note(&mut levels, Level::new(NOW - 7 * DAY, 200, NOW - 6 * DAY));
    note(&mut levels, Level::new(NOW - 3 * DAY, 8000, end));
    note(&mut levels, Level::new(NOW - 2 * DAY, FULL, NOW + 5 * DAY));
    let all = history(vec![("claude-week", levels)]);
    let early = resets(&told(&pool, all));
    assert_eq!(
        (&early["last_bps"], &early["read"]),
        (&json!(200), &json!(1))
    );
}

#[test]
fn only_what_counts_now_has_a_forecast() {
    let mut pool = pool();
    let end = NOW + 40 * HOUR;
    let observed = json!({"kind":"observed","limit":10_000,"max_age_seconds":300});
    let rolling = json!({"kind":"rolling","limit":10_000,"seconds":5 * HOUR});
    let credit = |end| json!({"kind":"expires","limit":10_000,"expires_at":end});
    let read = |ago, error: Option<&str>| {
        json!({"error":error,"expired":false,"observed_at":NOW - ago,
        "observed_remaining_bps":5000,"remaining":5000,"reset_at":end})
    };
    let ends = |end, left, expired| json!({"error":null,"expired":expired,"remaining":left,"expires_at":end});
    for (window, seen, counts, missed) in [
        (&observed, read(0, None), true, false),
        // One poll that fails changes nothing.
        (
            &observed,
            read(600, Some("collector unavailable")),
            true,
            false,
        ),
        (
            &observed,
            read(HOUR, Some("stale observation")),
            false,
            true,
        ),
        (
            &observed,
            json!({"error":"missing observation"}),
            false,
            true,
        ),
        // What a rolling limit gives back comes bit by bit, so nothing of it ends at once.
        (&rolling, read(0, None), false, false),
        (&credit(end), ends(end, 5000, false), true, false),
        // A row with an error says 0, and that is not what is left.
        (
            &credit(end),
            json!({"error":"unexpected rolling history","remaining":0,"expires_at":end}),
            false,
            false,
        ),
        (&credit(NOW), ends(NOW, 0, true), false, false),
        (&credit(u64::MAX), ends(u64::MAX, 5000, false), false, false),
    ] {
        let window = serde_json::from_value(window.clone()).unwrap();
        pool.windows.insert("google-week".into(), window);
        let mut data =
            json!({"as_of":NOW,"windows":{"google-week":seen,"claude-week":read(0, None)}});
        let levels = until(NOW - HOUR, 30, 100, 5000, end);
        let all = history(vec![
            ("google-week", levels.clone()),
            ("claude-week", levels),
        ]);
        report(&pool, all, &mut data, |at| at, Worked::default());
        let forecast = &data["windows"]["google-week"]["forecast"];
        assert_eq!(forecast.is_object(), counts, "{data:#}");
        let silent = data["leftover"]["no_forecast"].as_array().unwrap();
        assert_eq!(silent.contains(&json!("google-week")), missed, "{data:#}");
    }
    // What was used up since the last reading is not told as if somebody had seen it.
    let levels = until(NOW - 50 * MINUTE, 30, 200, 100, end);
    let data = told(&pool, history(vec![("claude-week", levels)]));
    assert_eq!(
        summary(&data, "claude-week"),
        "At this pace Claude's week is used up today at about 10 AM, 40 hours before it starts over. \
         With `--all-in` what is left is kept for judges and urgent jobs, so it lasts longer."
    );
    // The ledger has only the reading before a reset that it refused in the same second.
    let mut levels = vec![Level::new(NOW, 4500, end)];
    note(&mut levels, Level::new(NOW, FULL, NOW + 7 * DAY));
    let mut data = json!({"as_of":NOW,"windows":{"claude-week":{"error":"collector unavailable",
        "observed_at":NOW,"observed_remaining_bps":4500,"reset_at":end}}});
    let all = history(vec![("claude-week", levels)]);
    report(&pool, all, &mut data, |at| at, Worked::default());
    assert_eq!(data["windows"]["claude-week"]["past"][0]["left_bps"], 4500);
    // What Spool counts itself always has a reading, but not from the start a forecast.
    let window = serde_json::from_value(credit(end)).unwrap();
    pool.windows.insert("google-week".into(), window);
    let mut data = json!({"as_of":NOW,"windows":{"google-week":ends(end, 5000, false)}});
    report(&pool, History::new(), &mut data, |at| at, Worked::default());
    assert_eq!(data["leftover"]["no_forecast"].as_array().unwrap().len(), 4);
    assert_eq!(
        summary(&data, "google-week"),
        "It is too early to say how much of Antigravity's credit will be left on Tuesday at 2 AM."
    );
}

#[test]
fn the_first_and_the_last_time_there_is_have_a_clock_too() {
    for at in [0, u64::MAX] {
        assert!(wall(at).abs_diff(at) <= DAY, "{at}");
    }
}

#[test]
fn times_read_the_way_people_say_them() {
    let sunday = NOW - 10 * HOUR;
    for (then, text) in [
        (NOW + 2 * HOUR, "today at noon"),
        (sunday + 18 * HOUR - 1, "today at 6 PM"),
        (sunday + DAY + 38 * MINUTE + 44, "tomorrow at 12:39 AM"),
        (
            sunday + 4 * DAY + 14 * HOUR + 5 * MINUTE,
            "on Thursday at 2:05 PM",
        ),
        (sunday + 6 * DAY, "on Saturday at 12 AM"),
        (sunday + 7 * DAY, "in 7 days"),
        (sunday - HOUR, "yesterday at 11 PM"),
        (sunday - 2 * DAY, "on Friday at 12 AM"),
        (sunday - 9 * DAY, "9 days ago"),
    ] {
        assert_eq!(moment(then, NOW, false), text);
    }
    assert_eq!(
        moment(sunday + 31 * HOUR + 40 * MINUTE, NOW, true),
        "tomorrow at about 8 AM"
    );
    for (hours, text) in [
        (1, "an hour"),
        (30, "30 hours"),
        (47, "47 hours"),
        (57, "2 days"),
    ] {
        assert_eq!(span(hours * HOUR), text);
    }
    assert_eq!(span(20 * MINUTE), "less than an hour");
    // No clock on earth is further than 14 hours from UTC, or off by less than a quarter.
    let away = wall(NOW).abs_diff(NOW);
    assert!(
        away <= 14 * HOUR && away.is_multiple_of(15 * MINUTE),
        "{away}"
    );
}

#[test]
fn nothing_new_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::load(dir.path()).unwrap();
    let level = Level::new(100, 4500, 900);
    ledger.heard.push(("week".into(), level.clone()));
    keep(dir.path(), &ledger).unwrap();
    assert_eq!(load(dir.path())["week"], [level]);
    // Writing it again would drop this line.
    let mut file = fs::OpenOptions::new();
    let mut file = file.append(true).open(dir.path().join(FILE)).unwrap();
    file.write_all(b"mark").unwrap();
    keep(dir.path(), &ledger).unwrap();
    assert!(fs::read(dir.path().join(FILE)).unwrap().ends_with(b"mark"));
}

#[test]
fn a_broken_line_does_not_cost_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let line = |left, end| {
        format!("{{\"window\":\"week\",\"at\":100,\"left_bps\":{left},\"ends_at\":{end}}}")
    };
    let good = line(4500, 900);
    let lines = [
        good.clone(),
        good[..30].into(),
        line(4500, 100),
        line(10_001, 900),
        line(4500, u64::MAX),
        good,
    ];
    fs::write(dir.path().join(FILE), lines.join("\n")).unwrap();
    assert_eq!(load(dir.path())["week"].len(), 2);
    assert!(load(&dir.path().join("none")).is_empty());
}

#[test]
fn what_jobs_took_begins_where_all_of_them_are_known() {
    let levels = steady(2, 600, 5000, NOW + DAY);
    let jobs = [(NOW, 600_000), (NOW - HOUR, 600_000)];
    assert_eq!(took(&levels, None, 0, &jobs), (200.0, 2.0));
    assert_eq!(took(&levels, None, NOW - HOUR, &jobs), (100.0, 1.0));
}

#[test]
fn what_lasts_a_month_or_longer_has_a_forecast_after_two_days_at_most() {
    let pool = pool();
    let says = |hours: u64, days: u64| {
        let levels = steady(hours, 36, 6000, NOW + days * DAY);
        let data = told(&pool, history(vec![("claude-week", levels)]));
        let forecast = &data["windows"]["claude-week"]["forecast"];
        assert_eq!(forecast.is_object(), forecast["sure"] == true, "{forecast}");
        forecast["used_up_at"].as_u64().map(|at| (at - NOW) / DAY)
    };
    // 36 hundredths of a percent an hour take 60 percent in a week.
    for (days, least) in [(19, 23), (21, 26), (25, 30), (30, 36), (90, 48), (365, 48)] {
        assert_eq!(says(120, days), Some(6), "{days}");
        assert_eq!(says(least, days), Some(6), "{days}");
        assert_eq!(says(least - 1, days), None, "{days}");
    }
}

#[test]
fn only_a_plan_that_surely_keeps_some_has_something_to_give() {
    let pool = pool();
    let end = NOW + 40 * HOUR;
    let unused = |all: History| {
        let data = json!({"windows":{}});
        View::new(&pool, all, &data, NOW, Worked::default()).unused()
    };
    let claude = |levels| history(vec![("claude-week", levels)]);
    // At one percent an hour 60 are left, and at two nothing is.
    let kept = unused(claude(steady(30, 100, 10_000, end)));
    assert_eq!(kept, BTreeMap::from([("claude".to_owned(), end)]));
    assert!(unused(claude(steady(30, 200, 5_000, end))).is_empty());
    // The last hours were quiet, so it is not sure.
    let mut levels = until(NOW - 3 * HOUR, 30, 100, 5_000, end);
    note(&mut levels, Level::new(NOW, 5_000, end));
    assert!(unused(claude(levels)).is_empty());
    assert!(unused(history(vec![])).is_empty());
    // An hour of what is short does not matter while the week runs out.
    let both = |week| {
        unused(history(vec![
            ("google-short", steady(3, 100, 9_000, NOW + 2 * HOUR)),
            ("google-week", steady(30, 200, week, end)),
        ]))
    };
    assert!(both(5_000).is_empty());
    assert_eq!(both(10_000), BTreeMap::from([("google".to_owned(), end)]));
    // Who empties these hours works now, and would miss them.
    let busy = unused(history(vec![
        ("google-short", steady(3, 2_000, 1_000, NOW + 2 * HOUR)),
        ("google-week", steady(30, 100, 10_000, end)),
    ]));
    assert!(busy.is_empty());
}

/// The first evening has one reading, and each call of it goes to some plan.
#[test]
fn the_pace_since_a_plan_started_over_counts_until_the_last_hours_are_known() {
    let pool = pool();
    let early = |levels: Vec<Level>| {
        let data = json!({"windows":{}});
        let view = View::new(
            &pool,
            history(vec![("claude-week", levels)]),
            &data,
            NOW,
            Worked::default(),
        );
        [false, true].map(|sure| view.early(sure).contains("claude"))
    };
    let end = NOW + 86 * HOUR;
    // Of a week that is half over, a tenth is left, or two thirds.
    assert_eq!(early(vec![Level::new(NOW, 1000, end)]), [true, false]);
    assert_eq!(early(vec![Level::new(NOW, 6600, end)]), [false, false]);
    assert_eq!(early(steady(4, 100, 1000, end)), [true, true]);
    // Since then nobody used it, so it may last after all.
    assert_eq!(early(steady(4, 0, 3000, end)), [false, false]);
    assert_eq!(early(vec![Level::new(NOW, 3000, end)]), [true, false]);
}

/// What `needed` says of one account, if its places were at work for so many hours in each
/// of the last ones, the latest first, and a shift ran in so much of them.
fn calls_needed(all: Vec<(&str, Vec<Level>)>, id: &str, work: &[f64], ran: f64) -> Option<f64> {
    calls_beside(&Ledger::default(), all, id, work, ran)
}

/// The same with what a person keeps.
fn calls_beside(
    ledger: &Ledger,
    all: Vec<(&str, Vec<Level>)>,
    id: &str,
    work: &[f64],
    ran: f64,
) -> Option<f64> {
    let hour = |(ago, hours): (usize, &f64)| {
        let does = json!({id:{"works":(hours * 3_600_000.0) as u64},
            "":{"ran":(ran * 3_600_000.0) as u64}});
        ((NOW / HOUR - 1 - ago as u64).to_string(), does)
    };
    let hours: serde_json::Map<_, _> = work.iter().enumerate().map(hour).collect();
    let worked = Worked::new(serde_json::from_value(hours.into()).unwrap(), NOW);
    let pool = pool();
    let view = View::new(&pool, history(all), &json!({"windows":{}}), NOW, worked);
    view.needed(ledger).get(id).map(|(calls, ..)| *calls)
}

#[test]
fn how_many_calls_use_up_a_plan_does_not_depend_on_how_many_there_are() {
    let end = NOW + 40 * HOUR;
    let near = |calls: Option<f64>, about: f64| {
        let calls = calls.unwrap();
        assert!((calls - about).abs() < 0.06 * about, "{calls}, not {about}");
    };
    // A call takes 1% in an hour. For a day it was one at a time, and four in the last hours,
    // so the forecasts of both are far apart.
    let mut levels = until(NOW - 3 * HOUR, 21, 100, 6_200, end);
    let quick = steady(3, 400, 5_000, end);
    quick.into_iter().for_each(|l| note(&mut levels, l));
    let mut work = vec![4.0; 3];
    work.extend([1.0; 21]);
    let week = |levels: &Vec<Level>| vec![("claude-week", levels.clone())];
    // It looks a little dearer than it is, by one more than the ten percent that it goes by.
    near(calls_needed(week(&levels), "claude", &work, 1.0), 1.1);
    let one = steady(24, 100, 5_000, end);
    near(calls_needed(week(&one), "claude", &[1.0; 24], 1.0), 1.1);
    let nine = steady(3, 900, 5_000, end);
    near(calls_needed(week(&nine), "claude", &[9.0; 3], 1.0), 1.1);
    // A queue that works for eight hours of each day has a third of the time.
    near(
        calls_needed(week(&nine), "claude", &[9.0; 3], 1.0 / 3.0),
        3.5,
    );
    // After one hour nobody knows what a call takes. Nothing was seen to go, and with full
    // percents that can still be nearly one.
    let first = steady(1, 0, 5_000, end);
    near(calls_needed(week(&first), "claude", &[1.0], 1.0), 1.2);
    assert_eq!(calls_needed(week(&first), "claude", &[0.0], 1.0), Some(0.0));
    // The forecast knows that something of it would be lost, and nobody that a call takes it.
    let slow = steady(24, 10, 5_000, end);
    assert_eq!(calls_needed(week(&slow), "claude", &[0.0], 1.0), Some(2.0));
    // More than the five hours let through would only empty these sooner.
    let both = |left| {
        vec![
            ("google-short", steady(3, 900, left, NOW + 2 * HOUR)),
            ("google-week", steady(24, 100, 9_000, end)),
        ]
    };
    near(calls_needed(both(7_000), "google", &[1.0; 24], 1.0), 2.0);
    near(calls_needed(both(1_900), "google", &[1.0; 24], 1.0), 0.9);
    // A fifth of the week stays with the person, so there is less to use up.
    let uses = json!({"claude":{"how":"share","percent":80}});
    let ledger = Ledger {
        uses: serde_json::from_value(uses).unwrap(),
        ..Default::default()
    };
    let beside = calls_beside(&ledger, week(&one), "claude", &[1.0; 24], 1.0);
    near(beside, 0.66);
    // Without a reading of the last hour nobody can say.
    let old = until(NOW - 2 * HOUR, 20, 100, 5_000, end);
    assert_eq!(calls_needed(week(&old), "claude", &[1.0; 24], 1.0), None);
}

/// The hours of a queue that works each day from midnight to noon with one call at a time. It
/// is ten o'clock now.
fn until_noon(id: &str) -> Worked {
    let day = |ago: u64| NOW / HOUR - 10 - ago * 24;
    let hours = [1, 0].into_iter().flat_map(|ago| day(ago)..day(ago) + 12);
    let does = json!({id:{"works":3_600_000},"":{"ran":3_600_000}});
    let hours = hours.filter(|hour| *hour < NOW / HOUR);
    let mut hours: serde_json::Map<_, _> = hours.map(|h| (h.to_string(), does.clone())).collect();
    hours.insert(
        (NOW / HOUR).to_string(),
        json!({"":{"until":NOW + 2 * HOUR}}),
    );
    Worked::new(serde_json::from_value(hours.into()).unwrap(), NOW)
}

#[test]
fn what_no_shift_can_use_before_a_reset_at_night_is_used_before_that() {
    let pool = pool();
    // An hour of work takes one percent. Eight are left, and the week starts over at ten in the
    // evening, ten hours after the last shift is over.
    let end = NOW + 12 * HOUR;
    let today = || steady(10, 100, 800, end);
    let mut both = until(NOW - 22 * HOUR, 2, 100, 1800, end);
    both.extend(today());
    for levels in [today(), both] {
        let week = history(vec![("claude-week", levels)]);
        let view = |worked| View::new(&pool, week.clone(), &json!({"windows":{}}), NOW, worked);
        let view = view(until_noon("claude"));
        let f = view.forecast("claude-week").unwrap();
        assert_eq!((f.left.round(), f.used_up_at), (600.0, None));
        assert!(f.sure());
        // So nothing of it is kept for judges, and it goes before others.
        assert!(view.early(true).is_empty() && view.early(false).is_empty());
        // Two hours are left for it, and not twelve. Each call looks a little dearer than it is.
        let (calls, ends_at, over_at) = view.needed(&Ledger::default())["claude"];
        assert!((3.0..3.5).contains(&calls), "{calls}");
        assert_eq!((ends_at, over_at), (end, NOW + 2 * HOUR));
    }
    // At noon of the day after that there is time enough, and eight percent do not last.
    let week = history(vec![("claude-week", steady(10, 100, 800, end + DAY))]);
    let view = View::new(
        &pool,
        week,
        &json!({"windows":{}}),
        NOW,
        until_noon("claude"),
    );
    let f = view.forecast("claude-week").unwrap();
    assert_eq!(f.used_up_at, Some(NOW + 14 * HOUR + 6 * HOUR));
    assert!(view.early(true).contains("claude"));
}

#[test]
fn the_last_day_of_a_person_goes_like_the_one_before() {
    let pool = pool();
    // They use one and a half percent an hour, each day from noon to nine. Their week starts
    // over at ten in the evening. Now it is ten in the morning, and the night was quiet.
    let end = NOW + 12 * HOUR;
    let left = |at: u64| {
        let used = |day: u64| at.clamp(day + 12 * HOUR, day + 21 * HOUR) - day - 12 * HOUR;
        let today = NOW / DAY * DAY;
        let hours = [2, 1, 0]
            .map(|ago| used(today - ago * DAY))
            .iter()
            .sum::<u64>()
            / HOUR;
        3 * 9 * 150 + 50 - hours * 150
    };
    let week = |now: u64| {
        let mut levels = vec![];
        for at in (NOW - 2 * DAY..=now).step_by(HOUR as usize) {
            note(&mut levels, Level::new(at, left(at), end));
        }
        history(vec![("claude-week", levels)])
    };
    let lost = |now: u64| !unused_from(&pool, week(now), json!({"windows":{}}), now).is_empty();
    for ago in [13, 9, 4, 1, 0] {
        assert!(!lost(NOW - ago * HOUR), "{ago} hours ago");
    }
    for hours in 1..12 {
        assert!(!lost(NOW + hours * HOUR), "in {hours} hours");
    }
    // With 28 percent more, some of it is lost also if it goes on as in the last hour, in which
    // somebody was busy. That and the day before are more than ten points apart.
    let mut levels = week(NOW - HOUR)["claude-week"].clone();
    levels.iter_mut().for_each(|level| level.left_bps += 3000);
    note(&mut levels, Level::new(NOW, left(NOW) + 2800, end));
    let all = history(vec![("claude-week", levels)]);
    assert!(!unused_from(&pool, all, json!({"windows":{}}), NOW).is_empty());
}

#[test]
fn a_credit_gives_each_day_its_share() {
    let mut pool = pool();
    let grant = pool.windows["key"];
    pool.windows.insert("openai-grant".into(), grant);
    let key = pool.groups.get_mut("key").unwrap();
    key.billing = "credit".into();
    key.windows = vec!["openai-grant".into()];
    let given = |pool: &Pool, levels| {
        let all = history(vec![("openai-grant", levels)]);
        !View::new(pool, all, &json!({"windows":{}}), NOW, Worked::default())
            .given()
            .is_empty()
    };
    // A twentieth of 80 percent is 4 percent a day.
    let end = NOW + 20 * DAY;
    assert!(given(&pool, steady(48, 17, 8000, end)));
    assert!(!given(&pool, steady(48, 16, 8000, end)));
    // One busy hour takes the share of the whole day, and gives it back a day later.
    let busy = |ago| {
        let mut levels = until(NOW - ago * HOUR, 1, 500, 8000, end);
        note(&mut levels, Level::new(NOW, 8000, end));
        levels
    };
    assert!(given(&pool, busy(20)));
    assert!(!given(&pool, busy(24)));
    // On its last day it may give all, also once more went in that than is left.
    assert!(!given(&pool, steady(24, 200, 5000, NOW + 20 * HOUR)));
    let last_day = |end| until(NOW - 2 * HOUR, 20, 100, 100, end);
    assert!(given(&pool, last_day(NOW + 25 * HOUR)));
    assert!(!given(&pool, last_day(NOW + 23 * HOUR)));
    assert!(!given(&pool, last_day(NOW + HOUR)));
    // It ended, so tomorrow it gives nothing.
    assert!(!given(&pool, last_day(NOW)));
    // A key without a credit costs what it is used for, and a plan has its own pace.
    pool.groups.get_mut("key").unwrap().billing = "subscription".into();
    assert!(!given(&pool, busy(20)));
    let week = history(vec![("claude-week", steady(24, 200, 5000, end))]);
    pool.groups.get_mut("claude").unwrap().billing = "credit".into();
    let view = View::new(&pool, week, &json!({"windows":{}}), NOW, Worked::default());
    assert!(view.given().is_empty());
}

#[test]
fn a_credit_is_shared_out_among_the_shifts_that_are_left() {
    let mut pool = pool();
    pool.windows
        .insert("openai-grant".into(), pool.windows["key"]);
    let key = pool.groups.get_mut("key").unwrap();
    (key.billing, key.windows) = ("credit".into(), vec!["openai-grant".into()]);
    let given = |used: u64, end: u64, worked: Worked| {
        let levels = steady(10, used / 10, 2000, end);
        let all = history(vec![("openai-grant", levels)]);
        let view = View::new(&pool, all, &json!({"windows":{}}), NOW, worked);
        !view.given().is_empty()
    };
    // A shift works for the first twelve hours of each day, and ten of them are over today. The
    // credit ends at eleven in the evening two days from now. That is two shifts and two hours
    // more, and two and a half days.
    let end = NOW + 61 * HOUR;
    assert!(!given(900, end, until_noon("key")) && given(950, end, until_noon("key")));
    assert!(!given(750, end, Worked::default()) && given(900, end, Worked::default()));
}

#[test]
fn what_is_left_of_a_credit_stays_known_without_a_call() {
    let mut pool = pool();
    let grant = pool.windows["key"];
    pool.windows.insert("openai-grant".into(), grant);
    let end = NOW + 20 * HOUR;
    let forecast = |row: Value| {
        let quiet = history(vec![(
            "openai-grant",
            until(NOW - 3 * HOUR, 3, 400, 5000, end),
        )]);
        let data = json!({"windows":{"openai-grant":row}});
        let view = View::new(&pool, quiet, &data, NOW, Worked::default());
        view.forecast("openai-grant").map(|f| f.per_hour)
    };
    assert_eq!(forecast(json!({"credit":{}})), Some(200.0));
    assert_eq!(forecast(json!({"credit":null})), None);
}

#[test]
fn a_kept_sentence_names_the_day_on_which_something_ends() {
    // It is Monday, March 22 2027, nine in the morning.
    let now = crate::prices::day("2027-03-22").unwrap() * DAY + 9 * HOUR;
    for (then, said) in [
        (now + 5 * MINUTE, "Monday at 9:05 AM"),
        // An hour earlier than it is now, tomorrow.
        (now + 23 * HOUR, "Tuesday at 8 AM"),
        (now + 47 * HOUR, "Wednesday at 8 AM"),
        (now + 47 * HOUR - 1, "Wednesday at 8 AM"),
        (now + 3 * DAY + 3 * HOUR, "Thursday at noon"),
        (now + 6 * DAY, "Sunday at 9 AM"),
        // The next Monday is not this one.
        (now + 7 * DAY, "March 29 at 9 AM"),
        (now + 10 * DAY + 14 * HOUR, "April 1 at 11 PM"),
    ] {
        assert_eq!(on_a_day(then, now), said);
        // It is the same sentence an hour later.
        assert_eq!(on_a_day(then, now + HOUR), said);
    }
    assert_eq!(named(u64::MAX, now), "further notice");
    for (text, said) in [
        ("1970-01-01", "January 1"),
        ("2027-12-31", "December 31"),
        ("2028-02-28", "February 28"),
        ("2028-02-29", "February 29"),
        ("2028-03-01", "March 1"),
        ("2100-02-28", "February 28"),
        ("2100-03-01", "March 1"),
        ("2400-02-29", "February 29"),
    ] {
        assert_eq!(date(crate::prices::day(text).unwrap()), said);
    }
}

/// One that was read while the clock was ahead for a minute.
#[test]
fn a_reading_from_the_future_holds_back_none_that_follows() {
    let ends_at = NOW + 2 * DAY;
    let mut levels = steady(24, 100, 5000, ends_at);
    let right = levels.clone();
    // It also ended the period, as the limit was to start over before that.
    note(
        &mut levels,
        Level::new(ends_at + HOUR, 10_000, ends_at + 7 * DAY),
    );
    assert!(levels.iter().any(|l| l.ended_at.is_some()));
    past(&mut levels, NOW + 10 * MINUTE);
    assert_eq!(levels, right);
    let next = Level::new(NOW + 10 * MINUTE, 1200, ends_at);
    note(&mut levels, next.clone());
    assert_eq!(levels.last(), Some(&next));
}

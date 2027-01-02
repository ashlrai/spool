//! Text presentation of the same snapshot consumed by agents. Never derive
//! observed percentages from locally reserved dispatch units.
use crate::{show, spec};
use serde_json::Value;
use std::fmt::Write;

fn percent(bps: u64) -> String {
    format!("{}.{:02}%", bps / 100, bps % 100)
}

pub(crate) fn countdown(seconds: u64) -> String {
    match seconds {
        0 => "due".into(),
        1..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        3600..86400 => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
        _ => format!("{}d {}h", seconds / 86400, seconds / 3600 % 24),
    }
}

fn age(seconds: u64) -> String {
    match seconds {
        0 => "0s ago".into(),
        _ => format!("{} ago", countdown(seconds)),
    }
}

fn reset_table(text: &mut String, resets: &[Value], now: u64) {
    let word = |row: &Value, key: &str| row[key].as_str().unwrap_or("-").to_owned();
    let width = |key: &str, least| {
        let all = resets.iter().map(|row| show::seen(&word(row, key)));
        all.fold(least, usize::max)
    };
    let (name, limit) = (width("name", 12), width("limit", 6));
    write!(
        text,
        "\n\n{:name$}  {:limit$}  {:>8}  Next",
        "Account", "Limit", "Left"
    )
    .unwrap();
    for row in resets {
        let left = match (row["dollars_left"].as_f64(), row["percent_left"].as_f64()) {
            // It was read too long ago to say what is left now.
            _ if row["state"] == "old" => "not read".into(),
            (Some(dollars), _) => show::usd((dollars * 1e6).round() as u64),
            (_, Some(left)) => percent((left * 100.0).round() as u64),
            _ => "-".into(),
        };
        let next = match (row["resets_at"].as_u64(), row["ends_at"].as_u64()) {
            (Some(at), _) => format!("starts over in {}", countdown(at.saturating_sub(now))),
            (_, Some(at)) => format!("ends in {}", countdown(at.saturating_sub(now))),
            _ => match row["ended_at"].as_u64() {
                Some(at) => format!("ended {}", age(now.saturating_sub(at))),
                None => "no reset known".into(),
            },
        };
        write!(
            text,
            "\n{}  {}  {left:>8}  {next}",
            show::fill(&word(row, "name"), name),
            show::fill(&word(row, "limit"), limit),
        )
        .unwrap();
    }
}

fn pace_table(text: &mut String, pace: &Value, now: u64) {
    let start = text.len();
    for (key, heading, unit) in [
        ("workers", "Worker", "Calls"),
        ("actions", "Team action", "Attempts"),
    ] {
        let Some(entries) = pace[key].as_object() else {
            continue;
        };
        // A solo action would repeat its writer's capacity.
        let mut rows: Vec<_> = entries
            .iter()
            .filter(|(_, row)| key == "workers" || row["workers"].as_u64().is_some_and(|n| n > 1))
            .collect();
        if rows.is_empty() {
            continue;
        }
        rows.sort_by_key(|(id, row)| {
            let by = row["spend_by"].as_u64();
            (by.is_none(), by, *id)
        });
        let width = rows.iter().map(|(id, _)| id.len()).fold(12, usize::max);
        write!(
            text,
            "\n\n{heading:width$}  {unit:>8}  Next hour  Time left  Free slots  Limited by"
        )
        .unwrap();
        for (id, row) in rows {
            let number = |field: &str| {
                row[field]
                    .as_u64()
                    .map_or_else(|| "-".into(), |v| v.to_string())
            };
            let funded = match row["funded"].as_u64().map(spec::left_of_limit) {
                Some(None) => "no limit".into(),
                _ => number("funded"),
            };
            let hour = number("next_hour");
            let left = row["spend_by"]
                .as_u64()
                .map_or_else(|| "-".into(), |at| countdown(at.saturating_sub(now)));
            let mut free = number("free_slots");
            if row["paused"] == true {
                free.push_str(" paused");
            }
            let mut limits = Vec::new();
            for (field, kind) in [("limiting_windows", "window"), ("limiting_groups", "group")] {
                if let Some(ids) = row[field].as_array() {
                    for name in ids.iter().filter_map(Value::as_str) {
                        limits.push(format!("{kind} {name}"));
                    }
                }
            }
            let limits = if limits.is_empty() {
                "-".into()
            } else {
                limits.join(", ")
            };
            write!(
                text,
                "\n{id:width$}  {funded:>8}  {hour:>9}  {left:>9}  {free:>10}  {limits}"
            )
            .unwrap();
        }
    }
    if text.len() == start {
        text.push_str("\n\nNo workers or team actions to pace.");
    } else {
        text.push_str(
            "\nPace estimates are overlapping upper bounds. Do not add rows.\n\
             Next hour assumes an even pace until the deadline and rounds up.\n\
             Worker health is unchecked.",
        );
        if let Some(calls) = pace["mix"]["calls"].as_object() {
            let rows = calls
                .iter()
                .filter_map(|(id, n)| n.as_u64().filter(|n| *n > 0).map(|n| format!("{id} {n}")))
                .collect::<Vec<_>>();
            if !rows.is_empty() {
                write!(text, "\n\nOne possible mix for the next hour\n{}\nShared limits counted once. No calls reserved.", rows.join("  ·  ")).unwrap();
            }
        }
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control()
            || matches!(
                c,
                '\\'
                    | '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
        {
            write!(out, "{}", c.escape_default()).unwrap();
        } else {
            out.push(c);
        }
    }
    out
}

/// Names and errors must not forge rows or send commands to the terminal.
fn printable(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(escape(text)),
        Value::Array(items) => Value::Array(items.iter().map(printable).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (escape(key), printable(item)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

pub fn table(report: &Value) -> String {
    let report = &printable(report);
    let now = report["as_of"].as_u64().unwrap();
    let rows = report["windows"].as_object().unwrap().iter();
    let mut rows: Vec<_> = rows.filter(|(_, row)| row["absent"] != true).collect();
    let deadline = |id: &str, row: &Value| {
        let reset = row["reset_at"]
            .as_u64()
            .filter(|_| !crate::holdings::waits(id, row));
        reset.or_else(|| row["expires_at"].as_u64())
    };
    rows.sort_by_key(|(id, row)| {
        (
            !row["error"].is_null() || row["expired"] == true,
            deadline(id, row).unwrap_or(u64::MAX),
            *id,
        )
    });
    let empty = rows.is_empty();
    let refresh_failed = report["collectors"]
        .as_object()
        .is_some_and(|c| c.values().any(|ok| *ok == false));
    let mut unread = false;
    let (mut unobserved, mut enter) = (vec![], vec![]);
    let (mut going, mut stops) = (vec![], false);
    let mut doubted = vec![];
    let mut doubted_refresh = false;
    let mut doubted_observe = false;
    let width = rows.iter().map(|(id, _)| id.len()).fold(12, usize::max);
    let sum = report["leftover"]["summary"].as_str();
    let sum = sum.map_or(String::new(), |sum| show::wrap(sum) + "\n");
    let (mut sentences, mut resets) = (String::new(), String::new());
    let mut text = format!(
        "{sum}{:width$}  {:>8}  {:>8}  {:>10}  {:>10}  {}",
        "Window", "Used", "Left", "Units left", "Reset/end", "Reading"
    );
    for (id, row) in rows {
        if let Some(summary) = row["summary"].as_str() {
            write!(sentences, "\n{id:width$}  {summary}").unwrap();
        }
        if let Some(says) = row["at_resets"]["says"].as_str() {
            write!(resets, "\n{id:width$}  {says}").unwrap();
        }
        let error = row["error"].as_str();
        let expired = row["expired"] == true;
        let valid = error.is_none() && !expired;
        let display_only = row["display_only"] == true;
        let bps = row["observed_remaining_bps"].as_u64();
        let goes_on = row["goes_on"].as_u64();
        let units = goes_on.or(row["remaining"].as_u64()).unwrap();
        let units_text = if display_only {
            "-".into()
        } else {
            units.to_string()
        };
        let (used, left) = match bps {
            Some(bps) if valid => (percent(10000 - bps), percent(bps)),
            _ => ("-".into(), "-".into()),
        };
        let event = valid
            .then(|| deadline(id, row))
            .flatten()
            .map_or_else(|| "-".into(), |at| countdown(at.saturating_sub(now)));
        let status = if let Some(
            reason @ ("disabled by provider" | "no eligible grant" | "grant check due"),
        ) = error
        {
            reason.to_owned()
        } else if row["unavailable_at"].is_u64() {
            "unavailable".to_owned()
        } else if expired {
            "ended".to_owned()
        } else if let Some(e) = error {
            e.strip_suffix(&format!(" for {id}"))
                .unwrap_or(e)
                .to_owned()
        } else if row["doubt"] == true {
            doubted.push(id.as_str());
            if row["reads"] == true {
                doubted_refresh = true;
            } else {
                doubted_observe = true;
            }
            "reading it once more".to_owned()
        } else if display_only {
            match row["observed_at"].as_u64() {
                Some(at) => format!("observed only, {}", age(now.saturating_sub(at))),
                None => "observed only".to_owned(),
            }
        } else if let Some(until) = row["credit"]["blocked_until"].as_u64() {
            format!("blocked for {}", countdown(until.saturating_sub(now)))
        } else if units == 0 && bps.is_some_and(|v| v > 0) {
            "no units until reset".to_owned()
        } else if let Some(at) = row["observed_at"].as_u64() {
            age(now.saturating_sub(at))
        } else {
            "local budget".to_owned()
        };
        let failed = error == Some("collector unavailable");
        if !expired && (failed || error.is_some_and(|e| e.contains("observation"))) {
            match goes_on {
                Some(_) => going.push(id.as_str()),
                None => stops = true,
            }
            if let Some(how) = row["enter"].as_str() {
                enter.push(format!("{id}: {how}"));
            } else if row["reads"] != true {
                unobserved.push(id.as_str());
            } else if !(failed && refresh_failed) {
                // If its own source has just failed, the reason stands below.
                unread = true;
            }
        }
        write!(
            text,
            "\n{id:width$}  {used:>8}  {left:>8}  {units_text:>10}  {event:>10}  {status}"
        )
        .unwrap();
    }
    if empty {
        text = "No tracked windows. Choose usage sources with spool init --track.".into();
    } else {
        text.push_str("\nPercentages come from providers. Units include local reservations.");
    }
    if stops && (unread || !unobserved.is_empty() || !enter.is_empty()) {
        text.push_str("\nWindows without a current reading offer no units.");
    }
    if let [first, rest @ ..] = &going[..] {
        let (take, its) = match rest {
            [] => ("takes", "its"),
            _ => ("take", "their"),
        };
        let ids = [&[*first], rest].concat().join(", ");
        write!(
            text,
            "\nWithout a reading, {ids} {take} jobs until {its} provider says that it is used up."
        )
        .unwrap();
    }
    if unread {
        text.push_str(" Run spool usage --refresh.");
    }
    for how in enter {
        write!(
            text,
            "\nThe page of its provider says what is left of {how}"
        )
        .unwrap();
    }
    if !unobserved.is_empty() {
        write!(
            text,
            "\nNo collector reads {}. Use spool observe, or what this page names:\n  \
             https://github.com/ashlrai/spool/blob/main/docs/usage.md#where-the-numbers-come-from",
            unobserved.join(", ")
        )
        .unwrap();
    }
    for says in report["slow_sources"].as_array().into_iter().flatten() {
        write!(text, "\n{}", says.as_str().unwrap_or_default()).unwrap();
    }
    if !doubted.is_empty() {
        let mut how = Vec::new();
        if doubted_refresh {
            how.push("spool usage --refresh");
        }
        if doubted_observe {
            how.push("spool observe");
        }
        let how = how.join(" and ");
        write!(
            text,
            "\nEarly reset reported for {}. Until a second reading confirms it, the one that leaves less counts. Run {how} in a minute.",
            doubted.join(", ")
        )
        .unwrap();
    }
    if let Some(groups) = report["groups"].as_object() {
        for (id, group) in groups {
            if let Some(until) = group["paused_until"].as_u64() {
                write!(
                    text,
                    "\n{id} paused for {} after a quota stop.",
                    countdown(until.saturating_sub(now))
                )
                .unwrap();
            }
            if let Some(why) = group["places_why"].as_str() {
                write!(text, "\n{id} {why}.").unwrap();
            }
        }
    }
    if let Some(collectors) = report["collectors"].as_object() {
        let failed: Vec<_> = collectors
            .iter()
            .filter(|(_, ok)| **ok == false)
            .map(|(id, _)| id.as_str())
            .collect();
        match failed.as_slice() {
            [] => {}
            [id] => write!(text, "\nCollector {id} failed. No new readings from it.").unwrap(),
            ids => write!(
                text,
                "\nCollectors {} failed. No new readings from them.",
                ids.join(", ")
            )
            .unwrap(),
        }
        for (id, why) in report["failed"].as_object().into_iter().flatten() {
            write!(text, "\n  {id}: {}", why.as_str().unwrap_or_default()).unwrap();
        }
    }
    // What a job takes, where somebody knows it.
    let mut known = Vec::new();
    let mut chosen = Vec::new();
    for a in report["accounts"].as_array().into_iter().flatten() {
        let Some(name) = a["name"].as_str() else {
            continue;
        };
        if a["cost"]["jobs"].is_u64()
            && let Some(says) = a["cost"]["says"].as_str()
        {
            known.push((name, says));
        }
        // An account that nobody connected gives nothing in any case.
        if a["workers"].as_array().is_none_or(|w| !w.is_empty())
            && a["may_use"]["how"].as_str().is_some_and(|how| how != "all")
            && let Some(says) = a["may_use"]["says"].as_str()
        {
            chosen.push((name, says));
        }
    }
    let width = known
        .iter()
        .map(|(name, _)| show::seen(name))
        .max()
        .unwrap_or(0);
    let mut takes = String::new();
    for (name, says) in known {
        write!(takes, "\n{}  {says}", show::fill(name, width)).unwrap();
    }
    let width = chosen.iter().map(|(name, _)| show::seen(name)).max();
    let width = width.unwrap_or(0);
    let mut uses = String::new();
    for (name, says) in chosen {
        let name = show::fill(name, width);
        write!(uses, "\n{name}  Spool may use: {says}.").unwrap();
    }
    for lines in [sentences, resets, uses, takes]
        .iter()
        .filter(|lines| !lines.is_empty())
    {
        write!(text, "\n{}", show::wrap(lines).trim_end()).unwrap();
    }
    if let Some(resets) = report["resets"].as_array() {
        reset_table(&mut text, resets, now);
    }
    if let Some(pace) = report.get("pace").filter(|p| p.is_object()) {
        pace_table(&mut text, pace, now);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pace_separates_calls_from_team_attempts_and_lists_shared_limits() {
        let mut snapshot = json!({"as_of":100,"windows":{}});
        let plain = table(&snapshot);
        let worker = json!({"workers":1,"funded":5,"next_hour":3,"spend_by":7300,
            "free_slots":1,"paused":false,"limiting_windows":["short","week"],
            "limiting_groups":["shared"]});
        snapshot["pace"] = json!({
            "workers":{"writer":worker},
            "actions":{"solo-alias":worker,"pair":{"workers":2,"funded":2,"next_hour":1,
                "spend_by":7300,"free_slots":1,"paused":false,
                "limiting_windows":["week"],"limiting_groups":[]}}
        });
        let text = table(&snapshot);
        let pace = text.strip_prefix(&plain).unwrap();
        let flat = pace.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Worker Calls Next hour Time left Free slots Limited by"));
        assert!(flat.contains("writer 5 3 2h 0m 1 window short, window week, group shared"));
        assert!(flat.contains("Team action Attempts Next hour Time left Free slots Limited by"));
        assert!(flat.contains("pair 2 1 2h 0m 1 window week"));
        assert!(!pace.contains("solo-alias"));
        assert!(pace.contains("overlapping upper bounds"));
        assert!(pace.contains("health is unchecked"));
    }

    #[test]
    fn usage_table_escapes_control_characters_in_names_and_errors() {
        let name = "x\n\u{1b}[2J";
        let text = table(&json!({
            "as_of":100,
            "windows":{(name):{"remaining":0,"error":"bad\u{9b}2J"}},
            "groups":{(name):{"paused_until":160}},
            "collectors":{(name):false},
            "pace":{
                "workers":{(name):{"limiting_windows":[name]}},"actions":{},
                "mix":{"calls":{(name):1}}
            }
        }));
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert_eq!(text.matches(r"x\n\u{1b}[2J").count(), 6, "{text:?}");
        assert!(text.contains(r"bad\u{9b}2J"), "{text:?}");
    }

    #[test]
    fn what_starts_over_next_is_listed_with_what_is_left_of_it() {
        let mut report = json!({"as_of":100,"windows":{}});
        let plain = table(&report);
        report["resets"] = json!([
            {"name":"One","limit":"5 hours","percent_left":12.5,"resets_at":7300},
            {"name":"Two","limit":"Credit","percent_left":90.0,"dollars_left":180.0,"ends_at":172_900},
            {"name":"Three"},
            {"name":"Four","limit":"Credit","state":"ended","dollars_left":0.0,"ended_at":40},
            // It was read two days ago. The name takes twice as many places as it has letters.
            {"name":"第五个账户的名字","limit":"Weekly","state":"old","percent_left":58.0,"resets_at":7300}
        ]);
        let text = table(&report);
        let column = |row: &str, word: &str| show::seen(row.split_once(word).unwrap().0);
        let row = |word: &str| text.lines().find(|row| row.contains(word)).unwrap();
        assert_eq!(
            column(row("Weekly"), "Weekly"),
            column(row("Limit"), "Limit")
        );
        let rows = text.strip_prefix(&plain).unwrap().trim_start().lines();
        let words = |row: &str| row.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            rows.map(words).collect::<Vec<_>>(),
            [
                "Account Limit Left Next",
                "One 5 hours 12.50% starts over in 2h 0m",
                "Two Credit $180 ends in 2d 0h",
                "Three - - no reset known",
                "Four Credit $0 ended 1m 0s ago",
                "第五个账户的名字 Weekly not read starts over in 2h 0m"
            ]
        );
    }

    #[test]
    fn no_pace_rows_when_workers_and_actions_are_empty() {
        let report = json!({"as_of":100,"windows":{},"pace":{"workers":{},"actions":{}}});
        assert!(table(&report).ends_with("No workers or team actions to pace."));
    }

    #[test]
    fn mix_lists_only_positive_allocations() {
        let data = json!({"as_of":100,"windows":{},"pace":{
            "workers":{"a":{},"b":{}},"actions":{},
            "mix":{"calls":{"a":0,"b":4}}
        }});
        let text = table(&data);
        assert!(text.ends_with("One possible mix for the next hour\nb 4\nShared limits counted once. No calls reserved."));
    }

    #[test]
    fn pace_shows_pauses_and_missing_rates_without_inventing_deadlines() {
        let output = table(&json!({"as_of":100,"windows":{},"pace":{
            "workers":{
                "cpu":{"workers":1,"funded":8,"next_hour":null,"spend_by":null,
                    "free_slots":2,"paused":false,"limiting_windows":[],"limiting_groups":["local"]},
                "quota":{"workers":1,"funded":0,"next_hour":null,"spend_by":159,
                    "free_slots":0,"paused":true,"limiting_windows":["week"],"limiting_groups":[]}
            },"actions":{}
        }}));
        let flat = output.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("quota 0 - 59s 0 paused window week cpu 8 - - 2 group local"));
        assert!(!output.contains("Team action"));
    }

    #[test]
    fn no_tracked_windows_still_reports_paused_accounts() {
        let mut snapshot = json!({"as_of":100,"windows":{},"groups":{"local":{}}});
        let message = "No tracked windows. Choose usage sources with spool init --track.";
        assert_eq!(table(&snapshot), message);

        snapshot["groups"]["local"]["paused_until"] = json!(3700);
        assert_eq!(
            table(&snapshot),
            format!("{message}\nlocal paused for 1h 0m after a quota stop.")
        );
    }

    #[test]
    fn distinguish_inactive_grants_from_missing_dashboard_evidence() {
        for (error, label) in [
            ("no eligible grant", "no eligible grant"),
            ("grant check due", "grant check due"),
            ("collector unavailable", "unavailable"),
        ] {
            let output = table(&json!({"as_of":150,"windows":{
                "grant":{"error":error,"remaining":0,"unavailable_at":144,"observed_remaining_bps":7000}
            }}));
            assert!(output.lines().nth(1).unwrap().ends_with(label));
            assert!(!output.contains("70.00%"));
        }
    }

    #[test]
    fn a_credit_that_has_ended_asks_for_no_reading() {
        let output = table(&json!({"as_of":150,"windows":{
            "grant":{"error":"collector unavailable","remaining":0,"expired":true,"reads":true}
        }}));
        assert!(output.lines().nth(1).unwrap().ends_with("ended"));
        assert!(!output.contains("--refresh"), "{output}");
    }

    #[test]
    fn one_basis_point_can_leave_zero_dispatchable_units() {
        let output = table(&json!({"as_of":100,"windows":{
            "short":{"remaining":0,"observed_remaining_bps":1,"observed_at":99,"reset_at":160}
        }}));
        let row = output.lines().nth(1).unwrap();
        assert_eq!(
            row.split_whitespace().collect::<Vec<_>>(),
            [
                "short", "99.99%", "0.01%", "0", "1m", "0s", "no", "units", "until", "reset"
            ]
        );
    }

    #[test]
    fn live_percentages_are_independent_of_local_charges() {
        let output = table(&json!({"as_of":200,"windows":{
            "week":{"remaining":92,"observed_remaining_bps":9900,"observed_at":193,"reset_at":90000},
            "short":{"remaining":0,"observed_remaining_bps":0,"observed_at":200,"reset_at":500},
            "stale":{"remaining":0,"observed_remaining_bps":2468,"error":"stale observation for stale","reset_at":202},
            "grant":{"remaining":5,"expires_at":270},
        }}));
        let lines: Vec<_> = output
            .lines()
            .skip(1)
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .collect();
        assert_eq!(
            lines[0],
            ["grant", "-", "-", "5", "1m", "10s", "local", "budget"]
        );
        assert_eq!(
            lines[1],
            ["short", "100.00%", "0.00%", "0", "5m", "0s", "0s", "ago"]
        );
        assert_eq!(
            lines[2],
            ["week", "1.00%", "99.00%", "92", "1d", "0h", "7s", "ago"]
        );
        assert_eq!(
            lines[3],
            ["stale", "-", "-", "0", "-", "stale", "observation"]
        );
    }

    #[test]
    fn display_only_rows_label_observed_only_and_preserve_errors() {
        let output = table(&json!({"as_of":200,"windows":{
            "bound":{"remaining":0,"observed_remaining_bps":8000,"observed_at":193,"reset_at":90000},
            "fresh":{"remaining":0,"observed_remaining_bps":8000,"observed_at":193,"reset_at":90000,"display_only":true},
            "stale":{"remaining":0,"observed_remaining_bps":8000,"observed_at":100,"error":"stale observation for stale","reset_at":90000,"display_only":true},
            "ended":{"remaining":0,"observed_remaining_bps":8000,"observed_at":100,"expired":true,"error":"stale observation for ended","reset_at":150,"display_only":true},
            "unread":{"remaining":0,"error":"missing observation for unread","display_only":true},
        }}));
        let lines: Vec<_> = output
            .lines()
            .skip(1)
            .map(|line| line.split_whitespace().collect::<Vec<_>>())
            .collect();
        assert_eq!(
            lines[0],
            [
                "bound", "20.00%", "80.00%", "0", "1d", "0h", "no", "units", "until", "reset"
            ]
        );
        assert_eq!(
            lines[1],
            [
                "fresh", "20.00%", "80.00%", "-", "1d", "0h", "observed", "only,", "7s", "ago"
            ]
        );
        assert_eq!(lines[2], ["ended", "-", "-", "-", "-", "ended"]);
        assert_eq!(
            lines[3],
            ["stale", "-", "-", "-", "-", "stale", "observation"]
        );
        assert_eq!(
            lines[4],
            ["unread", "-", "-", "-", "-", "missing", "observation"]
        );
    }
}

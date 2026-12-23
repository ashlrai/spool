//! Text presentation of the same snapshot consumed by agents. Never derive
//! observed percentages from locally reserved dispatch units.
use crate::show;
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
            let funded = number("funded");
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
                '\u{061c}'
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
    let mut rows: Vec<_> = report["windows"].as_object().unwrap().iter().collect();
    let deadline = |row: &Value| {
        row["reset_at"]
            .as_u64()
            .or_else(|| row["expires_at"].as_u64())
    };
    rows.sort_by_key(|(id, row)| {
        (
            !row["error"].is_null() || row["expired"] == true,
            deadline(row).unwrap_or(u64::MAX),
            *id,
        )
    });
    let empty = rows.is_empty();
    let refresh_failed = report["collectors"]
        .as_object()
        .is_some_and(|c| c.values().any(|ok| *ok == false));
    let mut unread = false;
    let mut unobserved = vec![];
    let width = rows.iter().map(|(id, _)| id.len()).fold(12, usize::max);
    let sum = report["leftover"]["summary"].as_str();
    let sum = sum.map_or(String::new(), |sum| show::wrap(sum) + "\n");
    let mut sentences = String::new();
    for (id, row) in &rows {
        if let Some(summary) = row["summary"].as_str() {
            write!(sentences, "\n{id:width$}  {summary}").unwrap();
        }
    }
    let mut text = format!(
        "{sum}{:width$}  {:>8}  {:>8}  {:>10}  {:>10}  {}",
        "Window", "Used", "Left", "Units left", "Reset/end", "Reading"
    );
    for (id, row) in rows {
        let error = row["error"].as_str();
        let expired = row["expired"] == true;
        let valid = error.is_none() && !expired;
        let bps = row["observed_remaining_bps"].as_u64();
        let units = row["remaining"].as_u64().unwrap();
        let (used, left) = match bps {
            Some(bps) if valid => (percent(10000 - bps), percent(bps)),
            _ => ("-".into(), "-".into()),
        };
        let event = valid
            .then(|| deadline(row))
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
        } else if row["rolling_return"]["pending"]["state"] == "pending" {
            "confirming another return".to_owned()
        } else if let Some(units) = row["rolling_return"]["withheld"].as_u64() {
            if row["rolling_return"]["legacy_bound"].is_u64() {
                format!("legacy reserve {units} units")
            } else {
                format!("{units} units already charged")
            }
        } else if row["recovery"]["state"] == "pending" {
            "awaiting confirmation".to_owned()
        } else if row["recovery"]["state"] == "confirmed" && units != 0 {
            format!(
                "{}, recovered",
                age(now.saturating_sub(row["observed_at"].as_u64().unwrap_or(now)))
            )
        } else if units == 0 && bps.is_some_and(|v| v > 0) {
            "no units until reset".to_owned()
        } else if let Some(at) = row["observed_at"].as_u64() {
            age(now.saturating_sub(at))
        } else {
            "local budget".to_owned()
        };
        let failed = error == Some("collector unavailable");
        if !expired && (failed || error.is_some_and(|e| e.contains("observation"))) {
            if row["reads"] != true {
                unobserved.push(id.as_str());
            } else if !(failed && refresh_failed) {
                // If its own source has just failed, the reason stands below.
                unread = true;
            }
        }
        write!(
            text,
            "\n{id:width$}  {used:>8}  {left:>8}  {units:>10}  {event:>10}  {status}"
        )
        .unwrap();
    }
    if empty {
        text = "No tracked windows. Choose usage sources with spool init --track.".into();
    } else {
        text.push_str("\nPercentages come from providers. Units include local reservations.");
    }
    if unread || !unobserved.is_empty() {
        text.push_str("\nWindows without a current reading offer no units.");
    }
    if unread {
        text.push_str(" Run spool usage --refresh.");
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
    let accounts = report["accounts"].as_array().into_iter().flatten();
    let known = accounts.filter(|a| a["cost"]["jobs"].is_u64());
    let known = known.filter_map(|a| Some((a["name"].as_str()?, a["cost"]["says"].as_str()?)));
    let known: Vec<_> = known.collect();
    let width = known.iter().map(|(name, _)| name.chars().count()).max();
    let width = width.unwrap_or(0);
    let mut takes = String::new();
    for (name, says) in known {
        write!(takes, "\n{name:width$}  {says}").unwrap();
    }
    let accounts = report["accounts"].as_array().into_iter().flatten();
    let chosen = accounts.filter(|a| a["may_use"]["how"].as_str().is_some_and(|how| how != "all"));
    let chosen = chosen.filter_map(|a| Some((a["name"].as_str()?, a["may_use"]["says"].as_str()?)));
    let chosen: Vec<_> = chosen.collect();
    let width = chosen.iter().map(|(name, _)| name.chars().count()).max();
    let width = width.unwrap_or(0);
    let mut uses = String::new();
    for (name, says) in chosen {
        write!(uses, "\n{name:width$}  Spool may use: {says}.").unwrap();
    }
    for lines in [sentences, uses, takes]
        .iter()
        .filter(|lines| !lines.is_empty())
    {
        write!(text, "\n{}", show::wrap(lines).trim_end()).unwrap();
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
    fn another_pending_return_takes_priority_over_the_original_receipt() {
        let mut sample = json!({"as_of":100,"windows":{"week":{
            "remaining":0,"observed_remaining_bps":83,"observed_at":99,"reset_at":300,
            "recovery":{"state":"confirmed"},"rolling_return":{"pending":{"state":"pending"}}
        }}});
        assert!(table(&sample).contains("confirming another return"));
        sample["windows"]["week"]["rolling_return"] = json!({"withheld":12});
        assert!(table(&sample).contains("12 units already charged"));
        sample["windows"]["week"]["rolling_return"]["legacy_bound"] = json!(12);
        assert!(table(&sample).contains("legacy reserve 12 units"));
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
}

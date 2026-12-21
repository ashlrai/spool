//! Text presentation of the same snapshot consumed by agents. Never derive
//! observed percentages from locally reserved dispatch units.
use serde_json::Value;
use std::fmt::Write;

fn percent(bps: u64) -> String {
    format!("{}.{:02}%", bps / 100, bps % 100)
}

fn countdown(seconds: u64) -> String {
    match seconds {
        0 => "due".into(),
        1..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        3600..86400 => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
        _ => format!("{}d {}h", seconds / 86400, seconds / 3600 % 24),
    }
}

pub fn table(report: &Value) -> String {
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
    let width = rows.iter().map(|(id, _)| id.len()).fold(12, usize::max);
    let mut text = format!(
        "{:width$}  {:>8}  {:>8}  {:>10}  {:>10}  {}",
        "Window", "Used", "Left", "Units left", "Reset/end", "Reading"
    );
    for (id, row) in rows {
        let error = row["error"].as_str();
        let expired = row["expired"] == true;
        let valid = error.is_none() && !expired;
        let (used, left) = match row["observed_remaining_bps"].as_u64() {
            Some(bps) if valid => (percent(10000 - bps), percent(bps)),
            _ => ("-".into(), "-".into()),
        };
        let event = if valid {
            deadline(row).map(|at| countdown(at.saturating_sub(now)))
        } else {
            None
        };
        let status = if error == Some("disabled by provider") {
            "disabled by provider".to_owned()
        } else if row["unavailable_at"].is_u64() {
            "unavailable".to_owned()
        } else if expired {
            "ended".to_owned()
        } else if let Some(e) = error {
            e.strip_suffix(&format!(" for {id}"))
                .unwrap_or(e)
                .to_owned()
        } else if row["remaining"] == 0
            && row["observed_remaining_bps"]
                .as_u64()
                .is_some_and(|v| v > 0)
        {
            "no units until reset".to_owned()
        } else if let Some(at) = row["observed_at"].as_u64() {
            format!("{}s ago", now.saturating_sub(at))
        } else {
            "local budget".to_owned()
        };
        let units = row["remaining"].as_u64().unwrap();
        write!(
            text,
            "\n{id:width$}  {used:>8}  {left:>8}  {units:>10}  {:>10}  {status}",
            event.as_deref().unwrap_or("-")
        )
        .unwrap();
    }
    if empty {
        text = "No tracked windows. Choose usage sources with spool init --track.".into();
    } else {
        text.push_str("\nPercentages come from providers. Units include local reservations.");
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
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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

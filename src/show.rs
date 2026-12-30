//! What a person sees in a terminal. A pipe gets the same result as JSON, and
//! what a short report leaves out is left out of both.
use crate::{report::countdown, store::now, terminal};
use serde_json::{Map, Value};
use std::{collections::BTreeSet, fmt::Write};

/// Rows of a table before the rest is only counted, and letters of a cell. A
/// longer text goes below its row.
const ROWS: usize = 40;
pub const CELL: usize = 48;

/// How much of what ended a report has when nobody asks for all of it.
pub(crate) const LATEST: usize = 20;

/// Keeps what goes on and the latest of what ended, in the order they have.
/// Returns how many older ones that leaves out.
pub fn latest<T>(rows: &mut Vec<T>, ended: impl Fn(&T) -> Option<u64>) -> usize {
    let ends = rows.iter().map(ended).zip(0..);
    let mut older: Vec<(_, usize)> = ends.filter(|(end, _)| end.is_some()).collect();
    older.sort_unstable();
    older.truncate(older.len().saturating_sub(LATEST));
    let older: BTreeSet<_> = older.into_iter().map(|(_, row)| row).collect();
    let mut row = 0..;
    rows.retain(|_| row.next().is_some_and(|row| !older.contains(&row)));
    older.len()
}

/// These fields of a row, as far as they have a value.
pub fn pick(row: &Value, keys: &[&str]) -> Value {
    let there = keys.iter().filter(|key| !row[**key].is_null());
    there.map(|key| (*key, row[*key].clone())).collect()
}

/// Drops the fields without a value, however deep they are.
pub fn trim(value: &mut Value) {
    match value {
        Value::Array(list) => list.iter_mut().for_each(trim),
        Value::Object(map) => {
            map.retain(|_, value| !value.is_null());
            map.values_mut().for_each(trim);
        }
        _ => {}
    }
}

/// The width of the terminal that standard output goes to.
pub fn width() -> usize {
    terminal::size().map_or(100, |(columns, _)| columns)
}

/// A result can say what matters in `summary`. Any other is laid out: short
/// facts first, then things of one kind as tables.
pub fn text(result: &Value) -> String {
    match result["summary"].as_str() {
        Some(summary) => summary.trim_end().into(),
        None => page(result, width()),
    }
}

/// A character that steers a terminal, or shows text in another order than it
/// has. Either can hide what a person is asked to judge.
pub fn hides(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => true,
        _ => c.is_control(),
    }
}

/// Words from an agent, a page or a file, for a person to read.
pub fn plain(text: &str) -> String {
    text.replace("\r\n", "\n").replace(hides, "\u{fffd}")
}

/// The same as part of one line, such as a name that somebody else gave.
pub fn line(text: &str) -> String {
    plain(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The words of a command, for a person to judge. It stays on one line, and what is no plain
/// word stands in quotes with every break written out.
pub fn command<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let word = |word: &str| {
        let bare = |c: char| c.is_ascii_alphanumeric() || "_-./=:,@+%".contains(c);
        if !word.is_empty() && word.chars().all(bare) {
            word.to_owned()
        } else {
            plain(&serde_json::Value::from(word).to_string())
        }
    };
    words.into_iter().map(word).collect::<Vec<_>>().join(" ")
}

/// Breaks lines at spaces where the terminal would cut a word. What follows
/// lines up below the last column.
pub fn wrap(text: &str) -> String {
    wrapped(text, width())
}

/// Letters that take room. A color is an escape sequence that ends in m.
pub fn seen(s: &str) -> usize {
    let colors = s.split('\x1b').skip(1);
    s.chars().count() - colors.map(|s| 2 + s.find('m').unwrap_or(0)).sum::<usize>()
}

pub fn wrapped(text: &str, width: usize) -> String {
    let mut out = String::new();
    for line in text.lines().map(str::trim_end) {
        let start = line.len() - line.trim_start().len();
        let column = match line[start..].rfind("  ") {
            // These two are commands to copy.
            _ if line[start..].starts_with("Next  ") => usize::MAX,
            _ if line[start..].starts_with("Verify  ") => usize::MAX,
            None if start == 2 => usize::MAX,
            Some(gap) => seen(&line[..start + gap + 2]),
            None => start,
        };
        let mut used = 0;
        for (at, word) in line.split(' ').enumerate() {
            if at > 0 && used > column && used + 1 + seen(word) > width {
                write!(out, "\n{:column$}", "").unwrap();
                used = column;
            } else if at > 0 {
                out.push(' ');
                used += 1;
            }
            out += word;
            used += seen(word);
        }
        out.push('\n');
    }
    out
}

fn page(result: &Value, width: usize) -> String {
    let mut page = Page {
        width,
        ..Page::default()
    };
    page.lay(result, 0);
    let mut out = page.out.trim_matches('\n').to_owned();
    // What matters most, in a sentence.
    if let Some(says) = result["says"].as_str() {
        out.insert_str(0, &format!("{says}\n\n"));
    }
    let time = ["As", "of", "now"];
    if out.is_empty() || out.split_whitespace().eq(time) {
        out = "Nothing yet.".into();
    }
    if result["check_local_receipt"] == true {
        let next = crate::team::bus::slack_next(result["state"].as_str().unwrap_or_default());
        // Only that knows whether a post began before it stopped.
        let next = format!("{next} `spool bus status` says how the message stands.");
        out.push_str(&format!("\n\n{}", wrapped(&next, width).trim_end()));
    }
    out = wrapped(&crate::still::lines(result), width) + &out;
    let mut ends = vec![];
    if page.left_out > 0 {
        let columns = match page.left_out {
            1 => "column",
            _ => "columns",
        };
        ends.push(format!("{} more {columns} with --json", page.left_out));
    }
    // A person sees the end of a long report first.
    if let Some(more) = result["more"].as_str() {
        ends.push(match result["older"].as_u64() {
            Some(older @ 1..) => format!("{older} older with {more}"),
            _ => format!("More: {more}"),
        });
    }
    if !ends.is_empty() {
        write!(out, "\n\n{}", ends.join("\n")).unwrap();
    }
    out
}

/// How a number of some unit reads.
type Unit = fn(u64) -> String;

/// A unit in a field's name goes to its value, where people look for it.
const UNITS: [(&str, Unit); 8] = [
    (" at", when),
    (" bps", |n| format!("{:.2}%", n as f64 / 100.)),
    (" bytes", size),
    (" micro usd", usd),
    (" ms", |n| {
        if n < 1000 {
            format!("{n} ms")
        } else {
            countdown(n / 1000)
        }
    }),
    (" ns", |n| when(n / 1_000_000_000)),
    (" seconds", span),
    (" tokens", |n| scaled(n, "", ["k", "M", "B", "T", "P", "E"])),
];

/// `countdown` calls a time that is up "due".
fn span(seconds: u64) -> String {
    match seconds {
        0 => "0s".into(),
        _ => countdown(seconds),
    }
}

fn when(at: u64) -> String {
    match (at, now()) {
        (0, _) => "never".into(),
        (at, now) if at > now => format!("in {}", countdown(at - now)),
        (at, now) if at + 5 > now => "now".into(),
        (at, now) => format!("{} ago", countdown(now - at)),
    }
}

pub(crate) fn size(bytes: u64) -> String {
    scaled(bytes, " bytes", [" kB", " MB", " GB", " TB", " PB", " EB"])
}

pub(crate) fn tokens(n: u64) -> String {
    scaled(n, "", ["K", "M", "B", "T", "P", "E"])
}

fn scaled(n: u64, one: &str, more: [&str; 6]) -> String {
    let (mut size, mut unit, mut digits) = (n as f64, one, 0);
    for next in more {
        if size >= 1000. {
            (size, unit, digits) = (size / 1000., next, 1);
        }
    }
    format!("{size:.digits$}{unit}")
}

/// Cents say nothing about hundreds of dollars, and a call can cost less than one.
pub(crate) fn usd(micros: u64) -> String {
    let digits = match micros {
        0 | 100_000_000.. => 0,
        100_000.. => 2,
        _ => 4,
    };
    format!("${:.digits$}", micros as f64 / 1e6)
}

fn label(key: &str) -> (String, Option<Unit>) {
    // The name of a worker or a file is no word of ours.
    if key.contains(['-', '.']) {
        return (key.into(), None);
    }
    let words = match key {
        "ms" => "took ms".into(),
        "tokens" => "tokens tokens".into(),
        "micro_usd" => "cost micro usd".into(),
        "time" => "time ms".into(),
        "week" => "week began at".into(),
        // A rate has its unit in the middle, such as `bytes_per_hour`.
        _ if key.contains("bytes_per_") => key.replace("bytes_", "").replace('_', " ") + " bytes",
        _ => key.replace('_', " "),
    };
    let (words, unit) = UNITS
        .iter()
        .find_map(|(end, unit)| Some((words.strip_suffix(end)?, Some(*unit))))
        .unwrap_or((&words, None));
    let mut letters = words.chars();
    let name = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect());
    let time = matches!(
        key,
        "at" | "as_of" | "since" | "day_start" | "next_reset" | "recheck_by" | "spend_by"
    ) || key.ends_with("until");
    (
        name.unwrap_or_default(),
        if time { Some(when) } else { unit },
    )
}

/// Bookkeeping that programs compare and nobody reads.
fn hidden(map: &Map<String, Value>, key: &str) -> bool {
    match key {
        "version" | "binding" | "funding" | "ledger" => true,
        // It stands above all else.
        "still" => true,
        // A sentence for the app. The other fields of its row say the same.
        "says" => true,
        // The reason names them.
        "waiting_for" => map.contains_key("reason"),
        // The app picks a picture with it.
        "mark" if map.contains_key("kind") => true,
        // And `steered` says where a person typed last.
        "mark" | "asked" | "seen" => map.contains_key("mark") && map.contains_key("tool"),
        // A sentence says what to do instead.
        "check_local_receipt" => true,
        // The last line says it.
        "older" | "more" => map.get("more").is_some_and(Value::is_string),
        // The next command asks for these, so a person has to see them.
        "binding_sha256" | "close_sha256" | "installed_sha256" | "offer_sha256" | "plan_sha256"
        | "preview_sha256" | "review_sha256" => false,
        // The one of the pool is on its own page, that of a note beside its text.
        "pool_sha256" if map.contains_key("default") => false,
        "sha256" if map.contains_key("text") => false,
        // `queue inspect` tells nothing else.
        _ => {
            let print = |key: &str| key.ends_with("sha256");
            print(key) && !map.keys().all(|key| key == "version" || print(key))
        }
    }
}

/// Fields worth showing, what says which thing this is first.
fn fields(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let there = |value: &Value| match value {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => !map.is_empty(),
        _ => true,
    };
    let fields = map.iter().filter(|(k, v)| there(v) && !hidden(map, k));
    let mut fields: Vec<_> = fields.collect();
    fields.sort_by_key(|(k, _)| rank(k));
    fields
}

fn rank(key: &str) -> usize {
    let first = "id name label title run status state blocked verified writer_runs units \
        runs action why tokens included_micro_usd credit_micro_usd \
        paid_micro_usd per_finished_micro_usd lost_micro_usd finished calls from_cache_bps \
        folder tool steered since agents";
    let mut first = first.split(' ');
    first.position(|k| k == key).unwrap_or(usize::MAX)
}

/// A command as one would type it, so that nobody has to guess where a word of it ends.
fn typed(key: &str, value: &Value) -> Option<String> {
    let list = value.as_array().filter(|_| key == "verify")?;
    let word = |word: &Value| {
        let word = word.as_str().filter(|word| !word.contains('\n'))?;
        let plain = |c: char| c.is_alphanumeric() || "_-./:=@%+,".contains(c);
        Some(match word.chars().all(plain) && !word.is_empty() {
            true => word.to_owned(),
            false => format!("'{}'", word.replace('\'', r"'\''")),
        })
    };
    let words: Vec<_> = list.iter().map(word).collect::<Option<_>>()?;
    Some(words.join(" "))
}

/// Why a job waits, in the one phrase for it. The JSON keeps the code.
fn waits(row: &Map<String, Value>, key: &str, value: &Value) -> Option<String> {
    let status = row.get("status")?.as_str()?;
    let waits = [
        "queued",
        "blocked",
        "paused",
        "held",
        "uncertain",
        "interrupted",
    ];
    if key != "reason" || !waits.contains(&status) {
        return None;
    }
    waits_for(row).or_else(|| crate::words::waiting(value.as_str()?).map(str::to_owned))
}

/// Whom a job waits for that has begun. The reason alone would only say that nobody has
/// room, though its limits may leave room for others.
fn waits_for(row: &Map<String, Value>) -> Option<String> {
    let teams = row
        .get("waiting_for")?
        .as_array()
        .filter(|t| !t.is_empty())?;
    let names = |team: &Value| {
        let names = team.as_array().into_iter().flatten();
        names
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let names: Vec<_> = teams.iter().map(names).collect();
    let told = format!("Waits for {}", names.join(" or "));
    Some(match told.chars().count() <= CELL {
        true => told,
        false if names.len() > 1 => format!("Waits for one of {} agents", names.len()),
        false => "Waits for its agents".into(),
    })
}

/// A value that fits on one line.
fn short(value: &Value, unit: Option<Unit>) -> Option<String> {
    Some(match value {
        Value::Null => String::new(),
        Value::Bool(yes) => if *yes { "yes" } else { "no" }.into(),
        Value::String(s) if s.contains('\n') => return None,
        // Git knows a commit by its first letters too.
        Value::String(s) if s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            s[..12].into()
        }
        Value::String(s) => s.clone(),
        Value::Number(n) => match (n.as_u64(), n.as_i64(), unit) {
            (Some(n), ..) if n == u64::from(u32::MAX) => "no limit".into(),
            (Some(n), _, Some(unit)) => unit(n),
            (None, Some(n), Some(unit)) => format!("-{}", unit(n.unsigned_abs())),
            _ => n.to_string(),
        },
        Value::Array(list) if list.iter().all(|v| !v.is_object() && !v.is_array()) => list
            .iter()
            .map(|v| short(v, unit))
            .collect::<Option<Vec<_>>>()?
            .join(", "),
        // Where the time went, most of it first.
        Value::Object(map) if unit.is_some() => {
            let mut parts: Vec<_> = map.iter().collect();
            parts.sort_by_key(|(_, v)| std::cmp::Reverse(v.as_u64()));
            let part = |(k, v): (&String, &Value)| Some(format!("{k} {}", short(v, unit)?));
            let parts = parts.into_iter().map(part).collect::<Option<Vec<_>>>()?;
            parts.join(", ")
        }
        _ => return None,
    })
}

#[derive(Default)]
struct Page {
    out: String,
    width: usize,
    left_out: usize,
}

impl Page {
    fn line(&mut self, depth: usize, text: &str) {
        let indent = "  ".repeat(depth);
        for text in wrapped(text, self.width.saturating_sub(indent.len())).lines() {
            write!(self.out, "\n{}", format!("{indent}{text}").trim_end()).unwrap();
        }
    }

    fn lay(&mut self, value: &Value, depth: usize) {
        let map = match value {
            Value::Object(map) => map,
            Value::Array(list) => {
                return match rows(value) {
                    Some(rows) if !rows.is_empty() => self.table(&rows, depth),
                    _ => list.iter().for_each(|v| self.lay(v, depth)),
                };
            }
            Value::String(text) => return self.line(depth, text),
            other => return self.line(depth, &short(other, None).unwrap_or_default()),
        };
        let (mut facts, mut parts) = (vec![], vec![]);
        for (key, value) in fields(map) {
            let (name, unit) = label(key);
            let told = waits(map, key, value).or_else(|| typed(key, value));
            match told.or_else(|| short(value, unit)) {
                Some(value) => facts.push((name, value)),
                None => parts.push((name, value)),
            }
        }
        let wide = facts.iter().map(|(name, _)| name.chars().count()).max();
        for (name, value) in facts {
            self.line(depth, &format!("{name:0$}  {value}", wide.unwrap_or(0)));
        }
        let empty = parts.iter().filter(|(_, value)| nothing(value));
        let empty: Vec<_> = empty.map(|(name, _)| name.clone()).collect();
        parts.retain(|(_, value)| !nothing(value));
        for (name, value) in parts {
            let before = self.out.len();
            self.out.push('\n');
            self.line(depth, &name);
            let start = self.out.len();
            match rows(value) {
                Some(rows) => self.table(&rows, depth + 1),
                None => self.lay(value, depth + 1),
            }
            if self.out.len() == start {
                self.out.truncate(before);
            }
        }
        if !empty.is_empty() {
            self.out.push('\n');
            self.line(depth, &format!("Nothing in: {}", empty.join(", ")));
        }
    }

    /// As many columns as fit, in the order of their names. What a cell cannot
    /// hold goes below its row.
    fn table(&mut self, rows: &[(&str, &Map<String, Value>)], depth: usize) {
        let shown = &rows[..rows.len().min(ROWS)];
        let mut keys: Vec<_> = shown.iter().flat_map(|row| fields(row.1)).collect();
        keys.sort_by_key(|(key, _)| (rank(key), *key));
        keys.dedup_by_key(|(key, _)| *key);
        // What a row is called stands before it already.
        if shown
            .iter()
            .all(|(name, row)| row.get("id").is_some_and(|id| id == name))
        {
            keys.retain(|(key, _)| *key != "id");
        }
        let mut below = vec![Map::new(); shown.len()];
        let names = shown.iter().map(|row| row.0);
        let mut columns: Vec<Vec<String>> =
            vec![[""].into_iter().chain(names).map(String::from).collect()];
        for (key, _) in keys {
            let (name, unit) = label(key);
            let mut column = vec![name];
            for ((_, row), below) in shown.iter().zip(&mut below) {
                let value = fields(row).into_iter().find(|(k, _)| *k == key);
                let cell = value.map_or(Some(String::new()), |(_, v)| {
                    waits(row, key, v).or_else(|| short(v, unit))
                });
                let cell = cell.filter(|cell| cell.chars().count() <= CELL);
                if cell.is_none() {
                    below.insert(key.clone(), row[key].clone());
                }
                column.push(cell.unwrap_or_default());
            }
            columns.push(column);
        }
        columns.retain(|column| column[1..].iter().any(|cell| !cell.is_empty()));
        let mut room = self.width.saturating_sub(2 * depth);
        let all = columns.len();
        let columns: Vec<_> = columns
            .into_iter()
            .filter_map(|column| {
                let wide = column.iter().map(|cell| cell.chars().count()).max()?;
                room = room.checked_sub(wide + 2)?;
                Some((wide, column))
            })
            .collect();
        self.left_out += all - columns.len();
        let line = |n: usize| {
            let cells = columns
                .iter()
                .map(|(wide, column)| format!("{:wide$}", column[n]));
            cells.collect::<Vec<_>>().join("  ").trim_end().to_owned()
        };
        self.line(depth, &line(0));
        let mut gap = false;
        for (n, below) in below.into_iter().enumerate() {
            if gap {
                self.out.push('\n');
            }
            self.line(depth, &line(n + 1));
            let start = self.out.len();
            self.lay(&Value::Object(below), depth + 1);
            gap = self.out[start..].contains("\n\n");
        }
        if rows.len() > shown.len() {
            self.line(depth, &format!("and {} more", rows.len() - shown.len()));
        }
    }
}

/// A long list of counts, all of them zero.
fn nothing(value: &Value) -> bool {
    let zero = |value: &Value| value.is_null() || value == 0;
    let counts = |map: &&Map<String, Value>| map.len() > 3 && map.values().all(zero);
    value.as_object().filter(counts).is_some()
}

/// Things of one kind, each with what it is called.
fn rows(value: &Value) -> Option<Vec<(&str, &Map<String, Value>)>> {
    match value {
        Value::Array(list) => list.iter().map(|v| Some(("", v.as_object()?))).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| Some((k.as_str(), v.as_object()?)))
            .collect(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_stands_still_comes_before_all_else() {
        let says = "Nothing landed for 40 minutes: a check fails. Spool set it aside.";
        let still = json!([{"kind":"landing", "turn":false, "says":says}]);
        let text = page(&json!({"counts": {"queued": 2}, "still": still}), 40);
        assert!(
            text.starts_with(
                "Nothing landed for 40 minutes: a check\nfails. Spool set it aside.\n\nCounts"
            ),
            "{text}"
        );
        assert!(!text.contains("Still"), "{text}");
    }

    #[test]
    fn a_unit_in_a_name_goes_to_the_value() {
        let ago = now() - 90;
        let result = json!({
            "observed_at": ago, "checked_at": 0, "elapsed_ms": 102_000, "wait_ms": 640,
            "used_bps": 944, "free_bytes": 26_500_000_000_u64, "small_bytes": 12,
            "max_age_seconds": 300, "limit": u32::MAX, "all_in": true, "tools": ["a", "b"],
            "changed_ns": ago * 1_000_000_000, "idle_seconds": 0, "next_reset": 0,
            "recheck_by": ago,
        });
        let lines: Vec<_> = page(&result, 80).lines().map(str::to_owned).collect();
        assert_eq!(
            page(
                &json!({"ms": 640, "time": {"editing": 90, "thinking": 65_000}}),
                80
            ),
            "Took  640 ms\nTime  thinking 1m 5s, editing 90 ms"
        );
        let expected = [
            "All in      yes",
            "Changed     1m 30s ago",
            "Checked     never",
            "Elapsed     1m 42s",
            "Free        26.5 GB",
            "Idle        0s",
            "Limit       no limit",
            "Max age     5m 0s",
            "Next reset  never",
            "Observed    1m 30s ago",
            "Recheck by  1m 30s ago",
            "Small       12 bytes",
            "Tools       a, b",
            "Used        9.44%",
            "Wait        640 ms",
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_week_says_how_long_ago_it_began() {
        let began = now() - 3 * 86_400 - 60;
        let weeks = json!({"weeks": [{"week": began, "kind": "fix", "tried": 2, "passed": 1}]});
        assert_eq!(
            page(&weeks, 60),
            "Weeks\n  Kind  Passed  Tried  Week began\n  fix   1       2      3d 0h ago"
        );
    }

    #[test]
    fn things_of_one_kind_become_a_table_as_wide_as_the_terminal() {
        let result = json!({
            "agents": {
                "one": {"state": "ready", "calls": 7},
                "two": {"state": "busy", "calls": 12, "about": null},
            },
            "jobs": [{"job": "fix", "id": "a"}, {"job": "test", "id": "b"}],
        });
        let shown = "
Agents
       State  Calls
  one  ready  7
  two  busy   12

Jobs
  Id  Job
  a   fix
  b   test";
        assert_eq!(page(&result, 60), shown.trim_start());
        let narrow = page(&result, 16);
        assert!(narrow.starts_with("Agents\n       State\n  one  ready\n"));
        assert!(narrow.ends_with("1 more column with --json"), "{narrow}");
        let many = json!({"jobs": vec![json!({"id": "a"}); ROWS + 2]});
        assert!(page(&many, 80).ends_with("  a\n  and 2 more"));
    }

    #[test]
    fn a_check_reads_as_one_would_type_it() {
        let shown = |verify: Value| page(&json!({"verify": verify}), 80);
        let check = json!([
            "python3",
            "-c",
            "assert mean([]) == 0",
            "it's",
            "",
            "a/b.py"
        ]);
        assert_eq!(
            shown(check),
            r"Verify  python3 -c 'assert mean([]) == 0' 'it'\''s' '' a/b.py"
        );
        assert_eq!(shown(json!(["a", "b\nc"])), "Verify\n  a\n  b\n  c");
        // Half of a command is another command.
        let narrow = page(&json!({"verify":["python3", "-c", "assert 1 == 1"]}), 24);
        assert_eq!(narrow, "Verify  python3 -c 'assert 1 == 1'");
    }

    #[test]
    fn a_report_with_only_its_time_says_that_there_is_nothing() {
        let empty = json!({"as_of": crate::store::now(), "offered": [], "work": []});
        assert_eq!(page(&empty, 80), "Nothing yet.");
    }

    #[test]
    fn a_short_report_ends_with_how_to_get_the_rest() {
        let more = |older| page(&json!({"older": older, "more": "spool all"}), 80);
        assert_eq!(more(7), "Nothing yet.\n\n7 older with spool all");
        assert_eq!(more(0), "Nothing yet.\n\nMore: spool all");
        assert_eq!(page(&json!({"more": true}), 80), "More  yes");
    }

    #[test]
    fn what_slack_did_not_do_ends_with_what_to_do_about_it() {
        let held = json!({"state":"missing_oauth","check_local_receipt":true});
        assert_eq!(
            page(&held, 80),
            "State  missing_oauth\n\n\
             Put the token of your Slack app into SPOOL_SLACK_TOKEN and run it again. `spool\n\
             bus status` says how the message stands."
        );
    }

    #[test]
    fn a_commit_goes_by_its_first_letters() {
        let result = json!({"commit": "0123456789abcdef".repeat(3)[..40]});
        assert_eq!(page(&result, 80), "Commit  0123456789ab");
    }

    #[test]
    fn a_rate_has_its_unit_and_its_sign() {
        let rates = json!({"bytes_per_hour": -40_466_074_883_i64, "swap_in_bytes_per_sec": 2048});
        let shown = "Per hour         -40.5 GB\nSwap in per sec  2.0 kB";
        assert_eq!(page(&rates, 80), shown);
    }

    #[test]
    fn tokens_and_money_are_as_exact_as_a_person_needs() {
        for (n, tokens, money) in [
            (0, "0", "$0"),
            (999, "999", "$0.0010"),
            (1000, "1.0k", "$0.0010"),
            (99_999, "100.0k", "$0.1000"),
            (100_000, "100.0k", "$0.10"),
            (69_599_847, "69.6M", "$69.60"),
            (412_400_000, "412.4M", "$412"),
        ] {
            let row = json!({"added_lines":n,"from_cache_bps":9000,"calls":n,"finished":n,
                "paid_micro_usd":n,"input_tokens":n,"credit_micro_usd":n,"tokens":n,
                "included_micro_usd":n,"lost_micro_usd":n,"per_finished_micro_usd":n,"name":"m"});
            let shown = format!(
                "\
Name          m
Tokens        {tokens}
Included      {money}
Credit        {money}
Paid          {money}
Per finished  {money}
Lost          {money}
Finished      {n}
Calls         {n}
From cache    90.00%
Added lines   {n}
Input         {tokens}"
            );
            assert_eq!(page(&row, 80), shown);
        }
    }

    #[test]
    fn what_runs_and_why_not_come_before_where_it_stands() {
        let result =
            json!({"left":[{"from":"a/long/way/down/to/ci.yml","runs":"make x","why":"no"}]});
        let text = page(&result, 24);
        assert!(text.contains("Runs    Why\n  make x  no\n"), "{text}");
        let plan = json!({"why":"cheap","all_in":true,"action":"solo"});
        assert!(page(&plan, 80).starts_with("Action  solo\nWhy     cheap\n"));
    }

    #[test]
    fn what_a_cell_cannot_hold_goes_below_its_row() {
        let long = "word ".repeat(12);
        let result = json!({"jobs": [
            {"id": "a", "goal": "Repair the clock.\nKeep its hands."},
            {"id": "b", "accounts": {"claude": {"signed_in": "one@example.com"}}},
            {"id": "c", "reason": long.trim()},
        ]});
        let shown = "
Jobs
  Id
  a

    Goal
      Repair the clock.
      Keep its hands.

  b

    Accounts
              Signed in
      claude  one@example.com

  c
    Reason  word word word word word word word
            word word word word word";
        assert_eq!(page(&result, 48), shown.trim_start());
    }

    #[test]
    fn a_name_stands_once_and_counts_of_nothing_in_one_line() {
        let none = json!({"runs":0,"calls":0,"checks":0,"p50_ms":null});
        let text = page(
            &json!({"plans":{"one":{"id":"one","units":2}},"lead":none,"previous":none,
                "workload":{"runs":1,"calls":0,"checks":0,"replies":0},"short":{"runs":0}}),
            80,
        );
        let plans = "Plans\n       Units\n  one  2\n";
        assert!(text.starts_with(plans), "{text}");
        assert!(text.contains("Workload\n  Runs     1\n"), "{text}");
        assert!(text.contains("Short\n  Runs  0"), "{text}");
        assert!(text.ends_with("\n\nNothing in: Lead, Previous"), "{text}");
        // A job of a list that is not called by its ID keeps it.
        let text = page(&json!({"jobs":{"a":{"id":"b","units":1}}}), 80);
        assert!(text.contains("Id"), "{text}");
    }

    #[test]
    fn a_name_with_a_dash_or_a_dot_stays_as_it_is() {
        let result = json!({"notes.md": 3, "studio-codex": "ready"});
        assert_eq!(page(&result, 80), "notes.md      3\nstudio-codex  ready");
    }

    #[test]
    fn what_stops_a_worker_comes_before_its_settings() {
        let worker = json!({"billing": "local", "blocked": "signed out"});
        let shown = page(&json!({"workers": {"one": worker}}), 80);
        assert!(shown.contains("Blocked     Billing"), "{shown}");
    }

    #[test]
    fn a_long_line_breaks_below_its_last_column() {
        let text = "Tells what it is for in a sentence that is long
  \x1b[1mqueue\x1b[0m   Add jobs and see how each one ended

  spool queue add mission.json --id a-line-to-copy
      --option-with-a-long-name
          Tells what it is for
";
        let expected = "Tells what it is for in a
sentence that is long
  \x1b[1mqueue\x1b[0m   Add jobs and see
          how each one
          ended

  spool queue add mission.json --id a-line-to-copy
      --option-with-a-long-name
          Tells what it is
          for
";
        assert_eq!(wrapped(text, 26), expected);
        assert_eq!(wrapped(text, 80), text);
    }

    #[test]
    fn the_next_command_stays_on_one_line() {
        let result = json!({"branch": "spool/ready", "next": "git log -p HEAD..spool/ready"});
        let shown = "Branch  spool/ready\nNext    git log -p HEAD..spool/ready";
        assert_eq!(page(&result, 20), shown);
    }

    #[test]
    fn a_session_shows_where_it_is_before_how_it_was_found() {
        let row = json!({"id": "a1", "title": "Ship", "folder": "shop", "tool": "Codex", "app": "terminal",
            "mark": "codex", "agents": 2, "asked": 1_798_041_003, "seen": 1_798_041_003, "steered": true});
        let shown = page(&json!({"sessions": [row]}), 80);
        let names = "Id  Title  Folder  Tool   Steered  Agents  App";
        assert!(shown.contains(names), "{shown}");
        assert!(!shown.contains("1798041003"), "{shown}");
        // Who works elsewhere has a kind, and the picture of it is for the app.
        let row = json!({"name": "OpenAI Dot", "kind": "chatgpt-dot", "mark": "chatgpt-dot"});
        let shown = page(&json!({"teammates": {"dot": row}}), 80);
        assert!(shown.contains("Kind") && !shown.contains("Mark"), "{shown}");
    }

    #[test]
    fn what_only_programs_read_is_left_out() {
        let result = json!({"version": 1, "pool_sha256": "ab", "jobs": [], "error": null});
        assert_eq!(page(&result, 80), "Nothing yet.");
        let result = json!({"id": "it", "input_sha256": "ab"});
        assert_eq!(page(&result, 80), "Id  it");
        assert_eq!(
            text(&json!({"summary": "All done.\n", "id": 1})),
            "All done."
        );
    }

    #[test]
    fn a_fingerprint_that_the_next_command_asks_for_is_shown() {
        for (result, shown) in [
            (
                json!({"id": "it", "plan_sha256": "ab"}),
                "Id           it\nPlan sha256  ab",
            ),
            (
                json!({"default": "solo", "pool_sha256": "ab"}),
                "Default      solo\nPool sha256  ab",
            ),
            (
                json!({"text": "Tabs.", "sha256": "ab"}),
                "Sha256  ab\nText    Tabs.",
            ),
            (
                json!({"version": 1, "input_sha256": "ab"}),
                "Input sha256  ab",
            ),
        ] {
            assert_eq!(page(&result, 80), shown);
        }
    }

    #[test]
    fn a_waiting_job_is_told_in_words() {
        let jobs = json!({"jobs": [
            {"id": "a", "status": "paused", "reason": "waiting_for_capacity"},
            {"id": "b", "status": "failed", "reason": "no_new_change"},
        ]});
        let text = page(&jobs, 80);
        assert!(text.contains("No account has room now"), "{text}");
        assert!(!text.contains("waiting_for_capacity"), "{text}");
        // What no longer waits keeps its code.
        assert!(text.contains("no_new_change"), "{text}");
        let one = |teams: Value| {
            let job = json!({"status": "paused", "reason": "waiting_for_capacity",
                "waiting_for": teams});
            page(&job, 80)
        };
        let named = one(json!([["codex", "review"], ["glm"]]));
        assert_eq!(
            named,
            "Status  paused\nReason  Waits for codex and review or glm"
        );
        let long = |i: u8| json!([format!("a-worker-with-a-long-name-{i}")]);
        let many = one(json!([long(1), long(2), long(3)]));
        assert!(many.ends_with("Waits for one of 3 agents"), "{many}");
        let one = page(&json!({"status": "held", "reason": "asked"}), 80);
        assert!(one.contains("Its agent asked you something"), "{one}");
    }
}

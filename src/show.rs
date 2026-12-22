//! What a person sees in a terminal. A pipe gets the same result as JSON.
use crate::{report::countdown, store::now};
use serde_json::{Map, Value};
use std::fmt::Write;

/// Rows of a table before the rest is only counted, and letters of a cell.
const ROWS: usize = 40;
const CELL: usize = 48;

/// The width of the terminal that standard output goes to.
fn width() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: the kernel fills a struct that lives here.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        let told = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &raw mut size) };
        if told == 0 && size.ws_col > 0 {
            return size.ws_col.into();
        }
    }
    100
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

/// Breaks lines at spaces where the terminal would cut a word. What follows
/// lines up below the last column.
pub fn wrap(text: &str) -> String {
    wrapped(text, width())
}

fn wrapped(text: &str, width: usize) -> String {
    // Letters that take room. A color is an escape sequence that ends in m.
    let seen = |s: &str| {
        let colors = s.split('\x1b').skip(1);
        s.chars().count() - colors.map(|s| 2 + s.find('m').unwrap_or(0)).sum::<usize>()
    };
    let mut out = String::new();
    for line in text.lines().map(str::trim_end) {
        let start = line.len() - line.trim_start().len();
        let column = match line[start..].rfind("  ") {
            Some(gap) => seen(&line[..start + gap + 2]),
            // This is a command to copy.
            None if start == 2 => usize::MAX,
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
    if out.is_empty() {
        out = "Nothing yet.".into();
    }
    if page.left_out > 0 {
        write!(out, "\n\n{} more with --json", page.left_out).unwrap();
    }
    out
}

/// How a number of some unit reads.
type Unit = fn(u64) -> String;

/// A unit in a field's name goes to its value, where people look for it.
const UNITS: [(&str, Unit); 5] = [
    (" at", when),
    (" bps", |n| format!("{:.2}%", n as f64 / 100.)),
    (" bytes", size),
    (" ms", |n| {
        if n < 1000 {
            format!("{n} ms")
        } else {
            countdown(n / 1000)
        }
    }),
    (" seconds", countdown),
];

fn when(at: u64) -> String {
    match (at, now()) {
        (0, _) => "never".into(),
        (at, now) if at > now => format!("in {}", countdown(at - now)),
        (at, now) if at + 5 > now => "now".into(),
        (at, now) => format!("{} ago", countdown(now - at)),
    }
}

pub(crate) fn size(bytes: u64) -> String {
    let (mut size, mut units) = (bytes as f64, ["kB", "MB", "GB", "TB", "PB", "EB"].iter());
    let mut unit = "bytes";
    while size >= 1000.
        && let Some(next) = units.next()
    {
        (size, unit) = (size / 1000., next);
    }
    let digits = if unit == "bytes" { 0 } else { 1 };
    format!("{size:.digits$} {unit}")
}

fn label(key: &str) -> (String, Option<Unit>) {
    let words = key.replace(['_', '-'], " ");
    let (words, unit) = UNITS
        .iter()
        .find_map(|(end, unit)| Some((words.strip_suffix(end)?, Some(*unit))))
        .unwrap_or((&words, None));
    let mut letters = words.chars();
    let name = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect());
    let time = matches!(key, "at" | "as_of" | "since" | "until");
    (
        name.unwrap_or_default(),
        if time { Some(when) } else { unit },
    )
}

/// Bookkeeping that programs compare and nobody reads, and what is not there.
fn hidden(key: &str, value: &Value) -> bool {
    key == "version"
        || key.ends_with("sha256")
        || match value {
            Value::Null => true,
            Value::String(s) => s.is_empty(),
            Value::Array(list) => list.is_empty(),
            Value::Object(map) => map.is_empty(),
            _ => false,
        }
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
        Value::Number(n) => match (n.as_u64(), unit) {
            (Some(n), _) if n == u64::from(u32::MAX) => "no limit".into(),
            (Some(n), Some(unit)) => unit(n),
            _ => n.to_string(),
        },
        Value::Array(list) if list.iter().all(|v| !v.is_object() && !v.is_array()) => list
            .iter()
            .map(|v| short(v, unit))
            .collect::<Option<Vec<_>>>()?
            .join(", "),
        _ => return None,
    })
}

/// Fields worth showing, what says which thing this is first.
fn fields(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut fields: Vec<_> = map.iter().filter(|(k, v)| !hidden(k, v)).collect();
    fields.sort_by_key(|(k, _)| rank(k));
    fields
}

fn rank(key: &str) -> usize {
    let first = ["id", "name", "label", "run", "status", "state", "blocked"];
    first.iter().position(|k| *k == key).unwrap_or(first.len())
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
        for text in text.lines() {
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
            match short(value, unit).filter(|v| v.chars().count() < 2 * self.width) {
                Some(value) => facts.push((name, value)),
                None => parts.push((name, value)),
            }
        }
        let wide = facts.iter().map(|(name, _)| name.chars().count()).max();
        for (name, value) in facts {
            self.line(depth, &format!("{name:0$}  {value}", wide.unwrap_or(0)));
        }
        for (name, value) in parts {
            self.out.push('\n');
            self.line(depth, &name);
            match rows(value) {
                Some(rows) => self.table(&rows, depth + 1),
                None => self.lay(value, depth + 1),
            }
        }
    }

    /// As many columns as fit, in the order of their names.
    fn table(&mut self, rows: &[(&str, &Map<String, Value>)], depth: usize) {
        let shown = &rows[..rows.len().min(ROWS)];
        let mut keys: Vec<&String> = vec![];
        for (_, row) in shown {
            keys.extend(fields(row).iter().map(|f| f.0));
        }
        keys.sort_by_key(|key| (rank(key), *key));
        keys.dedup();
        let ids = shown.iter().map(|(id, _)| Some((*id).into()));
        let mut columns = vec![column("", ids)];
        if rows.iter().all(|(id, _)| id.is_empty()) {
            columns.clear();
        }
        columns.extend(keys.iter().map(|key| {
            let (name, unit) = label(key);
            let cell = |row: &Map<String, Value>| {
                row.get(*key)
                    .map_or(Some(String::new()), |v| short(v, unit))
            };
            column(&name, shown.iter().map(|(_, row)| cell(row)))
        }));
        let mut room = self.width.saturating_sub(2 * depth);
        let all = columns.len();
        let columns: Vec<_> = columns
            .into_iter()
            .flatten()
            .filter(|(wide, _)| {
                let fits = wide + 2 <= room;
                room -= if fits { wide + 2 } else { 0 };
                fits
            })
            .collect();
        self.left_out += all - columns.len();
        for line in 0..=shown.len() {
            let cells = columns
                .iter()
                .map(|(wide, cells)| format!("{:wide$}", cells[line]));
            self.line(depth, cells.collect::<Vec<_>>().join("  ").trim_end());
        }
        if rows.len() > shown.len() {
            self.line(depth, &format!("and {} more", rows.len() - shown.len()));
        }
    }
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

/// A column and its width, or nothing when a cell does not fit on a line.
fn column(name: &str, cells: impl Iterator<Item = Option<String>>) -> Option<(usize, Vec<String>)> {
    let cut = |cell: String| match cell.char_indices().nth(CELL) {
        Some((end, _)) => cell[..end].to_owned() + "…",
        None => cell,
    };
    let cells: Vec<_> = [Some(name.into())]
        .into_iter()
        .chain(cells.map(|c| c.map(cut)))
        .collect::<Option<_>>()?;
    let wide = cells.iter().map(|c: &String| c.chars().count()).max()?;
    Some((wide, cells))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_unit_in_a_name_goes_to_the_value() {
        let ago = now() - 90;
        let result = json!({
            "observed_at": ago, "checked_at": 0, "elapsed_ms": 102_000, "wait_ms": 640,
            "used_bps": 944, "free_bytes": 26_500_000_000_u64, "small_bytes": 12,
            "max_age_seconds": 300, "limit": u32::MAX, "all_in": true, "tools": ["a", "b"],
        });
        let lines: Vec<_> = page(&result, 80).lines().map(str::to_owned).collect();
        let expected = [
            "All in    yes",
            "Checked   never",
            "Elapsed   1m 42s",
            "Free      26.5 GB",
            "Limit     no limit",
            "Max age   5m 0s",
            "Observed  1m 30s ago",
            "Small     12 bytes",
            "Tools     a, b",
            "Used      9.44%",
            "Wait      640 ms",
        ];
        assert_eq!(lines, expected);
    }

    #[test]
    fn things_of_one_kind_become_a_table_as_wide_as_the_terminal() {
        let result = json!({
            "agents": {
                "one": {"state": "ready", "calls": 7, "about": "x".repeat(60), "steps": [{"n": 1}]},
                "two": {"state": "busy", "calls": 12, "about": null},
            },
            "jobs": [{"job": "fix", "id": "a"}, {"job": "test", "id": "b"}],
        });
        let narrow = "
Agents
       State  Calls
  one  ready  7
  two  busy   12

Jobs
  Id  Job
  a   fix
  b   test

2 more with --json";
        assert_eq!(page(&result, 60), narrow.trim_start());
        let wide = page(&result, 100);
        assert!(
            wide.contains(&format!("{}…  7", "x".repeat(CELL))),
            "{wide}"
        );
        assert!(wide.ends_with("1 more with --json"), "{wide}");
        let many = json!({"jobs": vec![json!({"id": "a"}); ROWS + 2]});
        assert!(page(&many, 80).ends_with("  a\n  and 2 more"));
    }

    #[test]
    fn a_commit_goes_by_its_first_letters() {
        let result = json!({"commit": "0123456789abcdef".repeat(3)[..40]});
        assert_eq!(page(&result, 80), "Commit  0123456789ab");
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
    fn what_only_programs_read_is_left_out() {
        let result = json!({"version": 1, "pool_sha256": "ab", "jobs": [], "error": null});
        assert_eq!(page(&result, 80), "Nothing yet.");
        assert_eq!(
            text(&json!({"summary": "All done.\n", "id": 1})),
            "All done."
        );
    }
}

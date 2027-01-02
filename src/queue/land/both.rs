//! Two changes that each add lines at the same place of a file. Git takes that for a conflict,
//! also where both belong there, such as two lines in a list of changes. Two answers to one
//! question look much the same, so whatever is not plain stays a conflict.
use super::*;

/// Both changes of one text, and whether they clash. Then what the second one adds stands after
/// what the first one does. None if one of them changes or takes away a line there, or if it is
/// not certain that both additions belong there.
pub(in crate::queue) fn both_add(
    base: &str,
    one: &str,
    two: &str,
) -> Result<Option<(String, bool)>> {
    together(base, one, two, false)
}

/// The same where one of them may also change or take away what stands there, as long as the
/// other one only adds something above or below it.
pub(in crate::queue) fn both_fit(base: &str, one: &str, two: &str) -> Result<Option<String>> {
    Ok(together(base, one, two, true)?.map(|(all, _)| all))
}

fn together(base: &str, one: &str, two: &str, change: bool) -> Result<Option<(String, bool)>> {
    // Each has filled a file that was empty, so each is a whole answer.
    if base.trim().is_empty() {
        return Ok(None);
    }
    // No line of a file begins like this, so none is taken for one of these marks.
    const WIDTH: usize = 77;
    let dir = crate::storage::Folder::new()?;
    let mut args = vec!["merge-file".to_owned(), "-p".into(), "--diff3".into()];
    args.push(format!("--marker-size={WIDTH}"));
    for (name, text) in [("one", one), ("base", base), ("two", two)] {
        let path = dir.path().join(name);
        fs::write(&path, text)?;
        args.push(path.to_str().context("expected a UTF-8 path")?.into());
    }
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let merged = transport::project_git(dir.path(), &args, &[], None)?;
    let merged = String::from_utf8(merged.stdout)?;
    let mark = |line: &str| {
        let first = line.chars().next().filter(|c| "<|=>".contains(*c))?;
        line.starts_with(&first.to_string().repeat(WIDTH))
            .then_some(first)
    };
    let (mut all, mut clash, mut side) = (String::new(), false, None);
    let (mut first, mut was, mut second) = (String::new(), String::new(), String::new());
    for line in merged.split_inclusive('\n') {
        match (mark(line), side) {
            (Some('>'), _) => {
                let both = match was.is_empty() {
                    true => go_together(&first, &second).then(|| format!("{first}{second}")),
                    false => around(&was, &first, &second).filter(|_| change),
                };
                let Some(both) = both else {
                    return Ok(None);
                };
                all.push_str(&both);
                (first, was, second, side) = Default::default();
                clash = true;
            }
            (Some(mark), _) => side = Some(mark),
            (None, None) => all.push_str(line),
            (None, Some('<')) => first.push_str(line),
            (None, Some('=')) => second.push_str(line),
            (None, Some(_)) => was.push_str(line),
        }
    }
    let json = |text: &str| serde_json::from_str::<Value>(text).is_ok();
    let whole = !all.is_empty() && (json(&all) || !json(one) || !json(two));
    Ok(whole.then_some((all, clash)))
}

/// What is there then, where one side leaves `was` as it is and only adds something above or
/// below it. Whatever the other one did with it stays.
fn around(was: &str, one: &str, two: &str) -> Option<String> {
    [(one, two), (two, one)]
        .into_iter()
        .find_map(|(other, adds)| {
            let (below, above) = (adds.strip_prefix(was), adds.strip_suffix(was));
            let new = below.or(above)?;
            // It can go on with what is gone, or be in what the other one made of it.
            let alone = other.trim().is_empty() || go_together(other, new);
            let (first, second) = if below.is_some() {
                (other, new)
            } else {
                (new, other)
            };
            (alone && go_together(was, new)).then(|| format!("{first}{second}"))
        })
}

/// Whether each of two added parts stands by itself, so that one can follow the other.
fn go_together(one: &str, two: &str) -> bool {
    let (Some(one), Some(two)) = (Part::of(one), Part::of(two)) else {
        return false;
    };
    // The lines inside something else are in order, unless they are a list or a thing of its
    // own. Two ways to begin a function would both run, for one.
    let apart = one.deep == 0 || one.listed && two.listed || one.makes && two.makes;
    // What both name, or say in the same words, would be there twice, and mostly the last counts.
    let twice = one.names.intersection(&two.names).next().is_some();
    one.deep == two.deep && one.sort == two.sort && apart && !twice
}

/// What somebody added at one place, as its outermost lines say it.
struct Part<'a> {
    /// How far these lines are moved in.
    deep: usize,
    /// What begins it: a point of a list, a row of a table, a heading or anything else. A point
    /// that came after a new heading would be in another list.
    sort: char,
    names: BTreeSet<&'a str>,
    listed: bool,
    makes: bool,
}

/// The word before the name of something that stands by itself, in many languages.
const NEW: [&str; 11] = [
    "class",
    "def",
    "enum",
    "fn",
    "func",
    "function",
    "interface",
    "mod",
    "module",
    "struct",
    "trait",
];

impl<'a> Part<'a> {
    /// None if there is nothing in it, or if it goes on with what stands above it.
    fn of(text: &'a str) -> Option<Self> {
        let deep = |line: &str| line.len() - line.trim_start().len();
        let lines = text.lines().filter(|line| !line.trim().is_empty());
        let least = lines.clone().map(deep).min()?;
        let first = lines.clone().next().filter(|line| deep(line) == least)?;
        if first.trim_start().starts_with(CLOSES) {
            return None;
        }
        // In Rust and Go, something in brackets can come before the name.
        let bare = |line: &'a str| {
            let line = line.trim();
            let rest = ["pub(", "func ("].iter().find_map(|start| {
                let (_, rest) = line.strip_prefix(start)?.split_once(") ")?;
                Some(rest)
            });
            rest.unwrap_or(line)
        };
        let outer = lines.filter(|line| deep(line) == least).map(bare);
        let outer: Vec<_> = outer.collect();
        // What only closes something or says more about the next line has no name.
        let said = |line: &&str| {
            let more = line.starts_with("#[") || line.starts_with('@') && !line.ends_with('{');
            let mut notes = ["//", "#", "/*", "--"].iter();
            let note = least > 0 && notes.any(|sign| line.starts_with(sign));
            let end = line.starts_with(CLOSES) || *line == "end";
            line.contains(named) && !end && !more && !note
        };
        let said: Vec<_> = outer.iter().copied().filter(said).collect();
        let item = |line: &&str| line.ends_with([',', '(', '[', '{']);
        Some(Self {
            deep: least,
            sort: sort(first.trim_start()),
            names: match &said[..] {
                // All of it is in brackets, such as an object in a list.
                [] => text
                    .lines()
                    .map(str::trim)
                    .filter(|l| l.contains(named))
                    .collect(),
                said => said.iter().map(|line| about(line)).collect(),
            },
            listed: outer.iter().all(|line| sort(line) == '-')
                || text.trim_end().ends_with(',') && said.iter().all(item),
            makes: !said.is_empty() && said.iter().all(|line| made(line).is_some()),
        })
    }
}

const CLOSES: [char; 3] = [')', ']', '}'];

fn named(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn sort(line: &str) -> char {
    match line.chars().next().unwrap_or(' ') {
        '-' | '*' | '+' if line[1..].starts_with(' ') => '-',
        '#' if line.starts_with("##") => '#',
        first @ ('|' | '[') => first,
        _ => ' ',
    }
}

/// A line before and from the first sign that can end a name.
fn split(line: &str) -> (&str, &str) {
    let inside = |at: usize| {
        line[..at].ends_with(':') || line[at..].starts_with("::") || line[at..].starts_with("://")
    };
    let mut signs = line.match_indices(['(', '[', '{', '<', '=', ':']);
    let sign = signs.find(|(at, _)| !inside(*at));
    line.split_at(sign.map_or(line.len(), |(at, _)| at))
}

/// The name of the function or other thing that begins with this line.
fn made(line: &str) -> Option<&str> {
    let (before, rest) = split(line);
    let words: Vec<_> = before.split_whitespace().collect();
    let at = words.iter().position(|word| NEW.contains(word))?;
    let name = words.get(at + 1)?;
    (!rest.is_empty() || words.len() == 2).then(|| trimmed(name))
}

/// The name of what a line makes or sets. All of a line that only says or does something.
fn about(line: &str) -> &str {
    let line = line.trim_end_matches([',', ';']);
    if let Some(name) = made(line) {
        return name;
    }
    let inside = |quote: char| {
        line[1..]
            .split(quote)
            .next()
            .filter(|name| !name.is_empty())
    };
    match (sort(line), line.chars().next()) {
        ('|', _) => return inside('|').unwrap_or(line).trim(),
        (' ', Some(quote @ ('"' | '\''))) => return inside(quote).unwrap_or(line),
        (' ', _) => {}
        _ => return line,
    }
    let (before, rest) = split(line);
    let name = before.split_whitespace().rfind(|word| word.contains(named));
    // A call with a text, as many tests begin, is about that text.
    let text = |rest: &str| rest[1..].trim_start().starts_with(['"', '\'', '`']);
    let begins = line.ends_with(['{', ':']) && !rest.is_empty() && !text(rest);
    let name = name.filter(|_| begins || rest.starts_with([':', '=']));
    name.map_or(line, trimmed)
}

fn trimmed(name: &str) -> &str {
    name.trim_matches(|c| !named(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stands_by_itself_goes_together_and_the_rest_is_a_conflict() {
        for (one, two) in [
            // Lines of a list, and lines of a file.
            ("- Add mean\n", "- Add top\n  for no rows\n"),
            ("  - mean\n", "  - top\n"),
            ("    \"mean\",\n", "    \"top\",\n"),
            ("    \"test:mean\": 1,\n", "    \"test:top\": 1,\n"),
            ("    Mean,\n", "    Top {\n        rows: u8,\n    },\n"),
            ("| `mean` | The same |\n", "| `top` | The same |\n"),
            ("target/\n", "dist/\n"),
            ("MEAN=1\n", "TOP=1\n"),
            ("mod mean;\n", "mod top;\n"),
            ("assert mean([]) == 0\n", "assert mean([1]) == 1\n"),
            ("\n## Mean\n\nIt adds.\n", "\n## Top\n\nThe most.\n"),
            // Things of their own.
            (
                "    pub(crate) fn mean(&self) {\n    }\n",
                "    pub(crate) fn top(&self) {\n    }\n",
            ),
            (
                "\n\ndef mean(rows):\n    return 0\n",
                "\n\ndef top(rows):\n    return 0\n",
            ),
            (
                "\n    #[test]\n    fn mean() {\n        a();\n    }\n",
                "\n    #[test]\n    fn top() {\n        a();\n    }\n",
            ),
            ("pub(crate) fn mean() {\n}\n", "pub(crate) fn top() {\n}\n"),
            ("func (r Rows) Mean() {\n}\n", "func (r Rows) Top() {\n}\n"),
            (
                "test('mean', () => {\n  a()\n})\n",
                "test('top', () => {\n  a()\n})\n",
            ),
        ] {
            assert!(go_together(one, two), "{one}\n{two}");
        }
        for (one, two) in [
            // The same name.
            (
                "def mean(rows):\n    return 0\n",
                "async def mean(all, *more):\n    return 1\n",
            ),
            ("class Mean:\n    pass\n", "class Mean(Top):\n    pass\n"),
            ("LIMIT = 1\n", "LIMIT = 2\n"),
            ("    \"limit\": 1,\n", "    \"limit\": 2,\n"),
            ("| `limit` | 1 |\n", "| `limit` | 2 |\n"),
            ("const mean = (a) => a\n", "function mean(b) {\n  b\n}\n"),
            ("mean(a) {\n}\n", "mean(b) {\n}\n"),
            (
                "func (r Rows) Mean() {\n}\n",
                "func (r *Rows) Mean() {\n}\n",
            ),
            ("\n## Mean\n\nIt adds.\n", "\n## Mean\n\nThe sum of all.\n"),
            (
                "    {\n        \"id\": \"mean\",\n        \"run\": 1\n    },\n",
                "    {\n        \"id\": \"mean\",\n        \"run\": 2\n    },\n",
            ),
            // What is inside something has an order.
            (
                "    if not rows:\n        return 0\n",
                "    if len(rows) == 0:\n        return 0\n",
            ),
            ("    total = 0\n", "    count = 0\n"),
            ("    \"host\": 1\n", "    \"port\": 2\n"),
            // One that goes on with what stands above would go on with the other one.
            (
                "    return 0\n\n\ndef mean():\n    pass\n",
                "\n\ndef top():\n    pass\n",
            ),
            (
                "class Mean:\n    pass\n",
                "    def top(self):\n        pass\n",
            ),
            ("## Mean\n\n- It adds\n", "- Top\n"),
            ("It adds.\n\n", "| `top` | 1 |\n"),
            ("}\n\nfn mean() {\n", "fn top() {\n}\n"),
            ("\n", "- Top\n"),
        ] {
            assert!(!go_together(one, two), "{one}\n{two}");
            assert!(!go_together(two, one), "{two}\n{one}");
        }
    }

    #[test]
    fn both_stay_only_where_neither_takes_a_line_away_and_the_file_is_still_one() {
        let both = |base: &str, one: &str, two: &str| both_add(base, one, two).unwrap();
        let all = both("All.\n", "All.\none\n", "All.\ntwo\n");
        assert_eq!(all, Some(("All.\none\ntwo\n".into(), true)));
        // They do not meet, so nobody has to look at them.
        let all = both("a\nb\nc\n", "a\nb\nc\none\n", "two\nb\nc\n");
        assert_eq!(all, Some(("two\nb\nc\none\n".into(), false)));
        assert_eq!(both("All.\n", "All of it.\none\n", "All.\ntwo\n"), None);
        assert_eq!(both("All.\n", "Most.\n", "Some.\n"), None);
        for empty in ["", "\n"] {
            assert_eq!(both(empty, "one\n", "two\n"), None);
        }
        // Each is a list, and the two lines are none.
        assert_eq!(both("[\n]\n", "[\n1\n]\n", "[\n2\n]\n"), None);
        let all = both("[\n0]\n", "[\n1,\n0]\n", "[\n2,\n0]\n");
        assert_eq!(all, Some(("[\n1,\n2,\n0]\n".into(), true)));
    }

    #[test]
    fn what_stands_beside_something_stays_whatever_becomes_of_that() {
        let part = |name: &str, n: u8| format!("\n\ndef {name}():\n    return {n}\n");
        let text = |parts: &[(&str, u8)]| {
            let parts: String = parts.iter().map(|(name, n)| part(name, *n)).collect();
            format!("\"\"\"Sums.\"\"\"\n{parts}")
        };
        let base = text(&[("first", 1), ("last", 1)]);
        let below = text(&[("first", 1), ("last", 1), ("new", 1)]);
        let above = text(&[("first", 1), ("new", 1), ("last", 1)]);
        for (theirs, with_below, with_above) in [
            // It is gone.
            (
                text(&[("first", 1)]),
                text(&[("first", 1), ("new", 1)]),
                text(&[("first", 1), ("new", 1)]),
            ),
            // It changed, and another one came below it too.
            (
                text(&[("first", 1), ("last", 2), ("other", 1)]),
                text(&[("first", 1), ("last", 2), ("other", 1), ("new", 1)]),
                text(&[("first", 1), ("new", 1), ("last", 2), ("other", 1)]),
            ),
        ] {
            for (ours, both) in [(&below, with_below), (&above, with_above)] {
                assert_eq!(
                    both_fit(&base, &theirs, ours).unwrap().as_ref(),
                    Some(&both)
                );
                assert_eq!(both_fit(&base, ours, &theirs).unwrap(), Some(both));
            }
        }
        // `spool queue land` leaves that to a person.
        let gone = text(&[("first", 1)]);
        assert_eq!(both_add(&base, &gone, &below).unwrap(), None);
        for (theirs, ours) in [
            // It has the same name.
            (
                text(&[("first", 1), ("new", 2)]),
                text(&[("first", 1), ("last", 1), ("new", 1)]),
            ),
            // It goes on with what is gone.
            (text(&[("first", 1)]), format!("{base}    # Done\n")),
            // Both changed it.
            (
                text(&[("first", 1), ("last", 2)]),
                text(&[("first", 1), ("last", 3), ("new", 1)]),
            ),
        ] {
            assert_eq!(
                both_fit(&base, &theirs, &ours).unwrap(),
                None,
                "{theirs}{ours}"
            );
        }
    }
}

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
    together(base, one, two, |was, first, second| {
        (was.is_empty() && go_together(first, second)).then(|| format!("{first}{second}"))
    })
}

/// The same where one of them may also change or take away what stands there, as long as the
/// other one only adds something above or below it.
pub(in crate::queue) fn both_fit(base: &str, one: &str, two: &str) -> Result<Option<String>> {
    let fit = |was: &str, first: &str, second: &str| match was.is_empty() {
        true => go_together(first, second).then(|| format!("{first}{second}")),
        false => around(was, first, second),
    };
    Ok(together(base, one, two, fit)?.map(|(all, _)| all))
}

/// `one` once what led from `two` to `base` is taken back. What others did there stays. None
/// where nobody can tell the two apart.
pub(in crate::queue) fn back(base: &str, one: &str, two: &str) -> Result<Option<String>> {
    Ok(together(base, one, two, less)?.map(|(all, _)| all))
}

/// The same where all of it still is there. None if something was built on it since.
pub(in crate::queue) fn off(base: &str, one: &str, two: &str) -> Result<Option<String>> {
    let whole = |was: &str, one: &str, old: &str| {
        let (there, old) = (pieces(one), pieces(old));
        let has = |all: &[&str], part: &str| all.iter().any(|one| one.trim() == part.trim());
        let all = pieces(was)
            .iter()
            .all(|part| has(&old, part) || has(&there, part));
        all.then(|| less(was, one, &old.concat()))?
    };
    Ok(together(base, one, two, whole)?.map(|(all, _)| all))
}

/// Both changes of one text. Where they clash, `settle` says what stands there, from what was
/// there before and what each of them made of it.
fn together(
    base: &str,
    one: &str,
    two: &str,
    settle: impl Fn(&str, &str, &str) -> Option<String>,
) -> Result<Option<(String, bool)>> {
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
                let Some(both) = settle(&was, &first, &second) else {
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

/// `one` with the parts of `old` where it has those of `was`. None if a part is not plain to
/// find, or if only `old` has it, so that nothing says where it belongs.
fn less(was: &str, one: &str, old: &str) -> Option<String> {
    let (was, old) = (pieces(was), pieces(old));
    let mut one: Vec<_> = pieces(one).into_iter().map(str::to_owned).collect();
    let same = |a: &str, b: &str| a.trim() == b.trim();
    let (mut at, mut from) = (0, 0);
    while at < was.len() || from < old.len() {
        // What both have next. All before that is what the change did.
        let next = (at..was.len()).find_map(|w| {
            let o = (from..old.len()).find(|o| same(was[w], old[*o]))?;
            Some((w, o))
        });
        let (w, o) = next.unwrap_or((was.len(), old.len()));
        let (gone, came) = (&was[at..w], &old[from..o]);
        if gone.is_empty() && came.iter().any(|part| !part.trim().is_empty()) {
            return None;
        }
        // Where the change was left out, what was there before it is there again.
        let came = came.iter().copied();
        let mut came: String = came
            .filter(|part| !one.iter().any(|there| same(there, part)))
            .collect();
        for part in gone.iter().filter(|part| !part.trim().is_empty()) {
            let mut found = (0..one.len()).filter(|n| same(&one[*n], part));
            let Some(n) = found.next() else {
                continue;
            };
            if found.next().is_some() || old.iter().any(|stays| same(stays, part)) {
                return None;
            }
            one[n] = std::mem::take(&mut came);
        }
        (at, from) = (w + 1, o + 1);
    }
    Some(one.concat())
}

/// The outermost lines of a text, each with what stands inside it and the empty lines before it.
fn pieces(text: &str) -> Vec<&str> {
    let deep = |line: &str| line.len() - line.trim_start().len();
    let full = |line: &&str| !line.trim().is_empty();
    let least = text.lines().filter(full).map(deep).min().unwrap_or(0);
    let (mut from, mut blank, mut at, mut more) = (0, None, 0, false);
    let mut all = vec![];
    for line in text.split_inclusive('\n') {
        let said = line.trim();
        if said.is_empty() {
            blank = blank.or(Some(at));
        } else {
            let start = blank.take().unwrap_or(at);
            if deep(line) == least && !said.starts_with(CLOSES) && said != "end" {
                if !more && start > from {
                    all.push(&text[from..start]);
                    from = start;
                }
                more = says_more(said);
            }
        }
        at += line.len();
    }
    all.push(&text[from..]);
    all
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
            let more = says_more(line);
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

/// Whether this line says more about the next one.
fn says_more(line: &str) -> bool {
    line.starts_with("#[") || line.starts_with('@') && !line.ends_with('{')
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
    fn a_change_is_taken_back_between_what_others_did_there() -> Result<()> {
        let python = |name: &str| format!("\n\ndef {name}(x):\n    return x + 1\n");
        let rust = |name: &str| format!("\n#[test]\nfn {name}() {{\n    a();\n}}\n");
        let list = |name: &str| format!("- Add {name}\n  and say so\n");
        for one in [&python as &dyn Fn(&str) -> String, &rust, &list] {
            let file = |names: &[&str]| {
                let all: String = names.iter().map(|name| one(name)).collect();
                format!("import sums\n{all}")
            };
            let was = file(&["first", "wrong", "next", "last"]);
            // The first one was left out since, and somebody else added one.
            let now = file(&["theirs", "wrong", "next", "last"]);
            for (left, old) in [
                (
                    &["theirs", "wrong", "next"][..],
                    &["first", "wrong", "next"][..],
                ),
                (&["theirs", "wrong"], &["first", "wrong"]),
                (&["theirs"], &["first"]),
                (&["theirs"], &[]),
            ] {
                assert_eq!(back(&was, &now, &file(old))?, Some(file(left)));
            }
        }
        // What it changed is as before.
        let was = "def f(x):\n    return 2\n\n\ndef g(x):\n    return 1\n";
        let old = was.replace("return 2", "return x");
        let others = "\n\ndef h(x):\n    return 3\n";
        let now = was.replace("\n\n\ndef g(x):\n    return 1\n", others);
        assert_eq!(
            back(was, &now, &old)?,
            Some(now.replace("return 2", "return x"))
        );
        // Nobody can say which of these it was, so both stay.
        let (was, old) = ("a()\nb()\n", "a()\n");
        let now = "c()\nb()\nd()\nb()\n";
        assert_eq!(less(was, now, old), None);
        Ok(())
    }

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

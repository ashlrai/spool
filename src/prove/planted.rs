//! Small faults for code that nobody has tested yet. A first test has nothing to compare with.
//! But tests that pass whatever the code does say nothing, and a fault that they miss shows that.
use super::{inline, marks};
use std::{collections::BTreeMap, path::Path};

/// So many at most. Each one costs a run of the tests.
const MOST: usize = 8;
/// Fewer places say too little.
const LEAST: usize = 3;

/// What stands for what. Each leaves every type as it is, so that the code still builds. Names and
/// numbers have to stand alone, and signs have spaces around them, as in `a < b` and not `List<A>`.
const TURNS: &str = "==|!=\n!=|==\n===|!==\n!==|===\n<|>=\n>=|<\n>|<=\n<=|>\n&&|||\n|||&&\n\
    and|or\nor|and\ntrue|false\nfalse|true\nTrue|False\nFalse|True\n0|1\n1|2\n2|3\n*|/\n/|*\n\
    -|+\n-=|+=\neq|ne\nne|eq";
/// A sum can also be a text or a list, which has nothing to take away. Where no compiler looks,
/// the tests notice that only if they get there.
const SUMS: &str = "+|-\n+=|-=";
const FREE: &str = "py js mjs cjs jsx rb php lua ex exs pl pm";
const TYPED: &str =
    "ts mts cts tsx rs go java kt kts scala c h cc cpp cxx hpp hh cs swift dart zig";

/// A place in a text, and what goes there.
type Fault = (usize, &'static str, &'static str);

fn part(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii()
}

/// How long a text, a comment or a single letter is that begins here. 0 if none does.
fn told(kind: &str, name: &str, text: &str, at: usize) -> usize {
    let rest = &text[at..];
    let to = |from: usize, end: &str| {
        let found = rest.get(from..).and_then(|rest| rest.find(end));
        found.map_or(rest.len(), |more| from + more + end.len())
    };
    let (marks, _) = marks(name);
    if rest.starts_with('\n') {
        return 1;
    }
    if marks.notes.iter().any(|note| rest.starts_with(note)) {
        return to(0, "\n");
    }
    for (begins, ends) in marks.long {
        if rest.starts_with(begins) {
            return to(begins.len(), ends);
        }
    }
    for long in ["\"\"\"", "'''"] {
        if kind != "rs" && rest.starts_with(long) {
            return to(3, long);
        }
    }
    if kind == "rs" && !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric()) {
        let raw = rest.strip_prefix('b').unwrap_or(rest);
        if let Some(raw) = raw.strip_prefix('r') {
            let signs = raw.len() - raw.trim_start_matches('#').len();
            if raw[signs..].starts_with('"') {
                let end = format!("\"{}", "#".repeat(signs));
                return to(rest.len() - raw.len() + signs + 1, &end);
            }
        }
    }
    let quote = rest.as_bytes()[0];
    if !b"\"'`".contains(&quote) {
        return 0;
    }
    // In Rust it can also begin the name of a lifetime or a loop.
    let letter = || {
        let mut all = rest[1..].chars();
        all.next() == Some('\\') || all.next() == Some('\'')
    };
    if kind == "rs" && quote == b'\'' && !letter() {
        return 1;
    }
    let mut past = false;
    for (i, c) in rest.bytes().enumerate().skip(1) {
        match c {
            _ if past => past = false,
            b'\\' => past = true,
            b'\n' if quote != b'`' && kind != "rs" => return i,
            _ if c == quote => return i + 1,
            _ => {}
        }
    }
    rest.len()
}

/// The first places in this file where one fits, at most so many.
fn places(name: &str, text: &str, most: usize) -> Vec<Fault> {
    let kind = Path::new(name).extension().and_then(|kind| kind.to_str());
    let kind = kind.unwrap_or_default();
    let of = |kinds: &str| kinds.split(' ').any(|one| one == kind);
    let sums = if of(FREE) { SUMS } else { "" };
    if !of(FREE) && !of(TYPED) {
        return vec![];
    }
    let turns = TURNS.lines().chain(sums.lines());
    // The last `|` of a row stands between the two, but for the one that turns `||` round.
    let turns = turns.filter_map(|row| match row {
        "&&|||" => Some(("&&", "||")),
        "|||&&" => Some(("||", "&&")),
        _ => row.split_once('|'),
    });
    let turns: BTreeMap<_, _> = turns.collect();
    let tests = if kind == "rs" {
        inline::apart(text)
    } else {
        vec![]
    };
    let (bytes, mut found, mut at) = (text.as_bytes(), vec![], 0);
    while at < bytes.len() && found.len() < most {
        if !text.is_char_boundary(at) {
            at += 1;
            continue;
        }
        let skip = told(kind, name, text, at);
        if skip > 0 {
            at += skip;
            continue;
        }
        let (word, sign) = (part(bytes[at]), !bytes[at].is_ascii_whitespace());
        let run = bytes[at..].iter().take_while(|c| match word {
            true => part(**c),
            false => sign && !part(**c) && !c.is_ascii_whitespace(),
        });
        let end = at + run.count().max(1);
        let (one, before) = (&text[at..end], text[..at].trim_end());
        // `1` is no number of its own in `a.1`, `1.5` and `x[1]: [u8; 1]`.
        let alone = match word {
            true => {
                !text[..at].ends_with('.')
                    && !(text[end..].starts_with('.') && bytes[at].is_ascii_digit())
                    && !(text[end..].starts_with(']') && before.ends_with(';'))
            }
            false => {
                let spaces =
                    text[..at].ends_with([' ', '\n']) && text[end..].starts_with([' ', '\n']);
                // `|| a()` is a function without arguments.
                spaces
                    && !(one == "||" && before.ends_with(['=', '(', ',', '{', ';']))
                    && before.rsplit(|c: char| !c.is_alphabetic()).next() != Some("move")
            }
        };
        // One case less, or one twice, does not build. Numbers can be there twice in these three.
        let told = text[end..].trim_start();
        let case = before.ends_with("case") && !of("ts mts cts tsx");
        let arm = told.starts_with("=>") || told.starts_with("->");
        let arm = arm && !(of("rs kt kts") && bytes[at].is_ascii_digit());
        let alone = alone && !(word && of(TYPED) && (case || arm));
        let line = before.rfind('\n').map_or(0, |start| start + 1);
        let line = text[line..].lines().next().unwrap_or_default();
        // The part of a program that runs only by itself, and not in a test.
        if let Some((was, is)) = turns.get_key_value(one).filter(|_| alone)
            && !line.contains("__name__")
            && !tests.iter().any(|part| part.contains(&at))
        {
            found.push((at, *was, *is));
        }
        at = end;
    }
    found
}

/// Whether there is enough in these files that a test could notice.
pub(crate) fn fits<'a>(files: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    files
        .flat_map(|(name, text)| places(name, text, LEAST))
        .nth(LEAST - 1)
        .is_some()
}

/// These files with one fault each, from all over them: the name of the file, and its text.
pub(super) fn faults<'a>(files: &[(&'a str, &str)]) -> Vec<(&'a str, String)> {
    let each = files.iter().flat_map(|(name, text)| {
        places(name, text, usize::MAX)
            .into_iter()
            .map(move |fault| (*name, *text, fault))
    });
    let all: Vec<_> = each.collect();
    let count = all.len().min(MOST);
    let chosen = (0..count).map(|n| (2 * n + 1) * all.len() / (2 * count));
    chosen
        .map(|n| {
            let (name, text, (at, was, is)) = all[n];
            (
                name,
                format!("{}{is}{}", &text[..at], &text[at + was.len()..]),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words that would be another one, each with what it would be.
    fn turned(name: &str, text: &str) -> String {
        let all = places(name, text, usize::MAX).into_iter();
        let all = all.map(|(at, was, is)| {
            assert!(text[at..].starts_with(was));
            format!("{was}:{is}")
        });
        all.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_fault_is_put_only_where_the_code_still_builds() {
        for (name, text, wanted) in [
            (
                "a.py",
                "if a == b and not c:\n    return x + 1\n",
                "==:!= and:or +:- 1:2",
            ),
            (
                "a.py",
                "'''a == 1'''\n# a < b\ns = 'a < b' + \"1 \\\" == 2\"\n",
                "+:-",
            ),
            ("a.py", "if __name__ == '__main__':\n    main()\n", ""),
            ("a.py", "x = a.1 + 1.5 + v1 + 12\n", "+:- +:- +:-"),
            (
                "a.ts",
                "const f: Map<A, B> = a <= 0 || b ? 'x' + `${1 < 2}` : c - 1;",
                "<=:> 0:1 ||:&& -:+ 1:2",
            ),
            (
                "a.rs",
                "fn f<'a>(x: &'a str, y: [u8; 2]) { let z = || x == \"1 \\\n < 2\"; }",
                "==:!=",
            ),
            (
                "a.rs",
                "let a = r#\"1 < \" 2\"# ; spawn(move || 'a' != '\\'' && true)",
                "!=:== &&:|| true:false",
            ),
            (
                "a.rs",
                "fn a() { b == c }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn d() { assert!(1 == 1) }\n}\n",
                "==:!=",
            ),
            (
                "a.go",
                "for i := 0; i < len(a); i++ { /* 1 == 2 */ }",
                "0:1 <:>=",
            ),
            (
                "a.rs",
                "match a { true => 1 < 2, false => b } match c { 0 => 1, _ => 2 }",
                "1:2 <:>= 2:3 0:1 1:2 2:3",
            ),
            ("a.go", "switch a { case 1: b = 2 }", "2:3"),
            (
                "a.cs",
                "a switch { 1 => b == c, _ => true }",
                "==:!= true:false",
            ),
            ("a.ts", "switch (a) { case 1: b(x => 2) }", "1:2 2:3"),
            ("a.c", "#include <a.h>\nint *p = a * 2; // 1\n", "*:/ 2:3"),
            (
                "a.pm",
                "return $a eq 'x == 1' && $n > 0 ? 1 : 0; # 1 == 2\n",
                "eq:ne &&:|| >:<= 0:1 1:2 0:1",
            ),
            ("a.md", "1 == 2", ""),
            ("Makefile", "a: 1 == 2", ""),
        ] {
            assert_eq!(turned(name, text), wanted, "{name}: {text}");
        }
    }

    #[test]
    fn faults_come_from_all_over_the_files_and_one_at_a_time() {
        let rows = |n: usize| "x = 1\n".repeat(n);
        let (a, b) = (rows(30), rows(10));
        let files = [("a.py", &*a), ("b.py", &*b)];
        let made = faults(&files);
        assert_eq!(made.len(), 8);
        assert_eq!(made.iter().filter(|(name, _)| *name == "b.py").count(), 2);
        for (name, text) in &made {
            let was = files.iter().find(|file| file.0 == *name).unwrap().1;
            let other = was.lines().zip(text.lines()).filter(|(a, b)| a != b);
            assert_eq!(other.collect::<Vec<_>>(), [("x = 1", "x = 2")]);
        }
        assert_eq!(faults(&[("a.py", "x = 1\ny = 2\n")]).len(), 2);
        assert!(faults(&[("a.md", "1 == 2")]).is_empty());
        assert!(fits([("a.py", "x = 1 == 2\n")].into_iter()));
        assert!(!fits(
            [("a.py", "x = 1\n"), ("b.py", "y = 2\n")].into_iter()
        ));
    }
}

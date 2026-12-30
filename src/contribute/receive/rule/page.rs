//! A page is read by people, who copy commands from it, and becomes a page of the website.
//! What a stranger adds is compared with what may stand there, not with what may not: there
//! is always one more way to write a link.
use super::{PROGRAMS, Part, addresses, each, kept};
use crate::queue::improve::code;
use std::collections::BTreeSet;

/// Spaces, and the marks that open a quote or a point of a list.
fn front(line: &str) -> &str {
    let marks = |c: char| c.is_ascii_digit() || " \t>-*+.)".contains(c);
    &line[..line.len() - line.trim_start_matches(marks).len()]
}

/// Which lines are in a block of code, with the two that open and close it. From where that
/// is not certain, all are: a page can end a quote or a list, and a block with it, in the
/// middle of what looks like code.
fn blocks(text: &str) -> Vec<bool> {
    let mut open: Option<(char, usize, usize)> = None;
    let mut lost = false;
    let mark = |text: &str| {
        let first = text.chars().next().filter(|c| "`~".contains(*c))?;
        let many = text.chars().take_while(|c| *c == first).count();
        let opens = first == '~' || !text[many..].contains('`');
        (many >= 3).then_some((first, many, opens))
    };
    let mut one = |line: &str| {
        let own = line.trim_start();
        let space = line.len() - own.len();
        match (open, mark(own)) {
            (Some((first, many, at)), found) => {
                let ends = |(c, n, _): (char, usize, bool)| {
                    c == first && n >= many && own[n..].trim().is_empty()
                };
                if found.is_some_and(ends) {
                    lost |= at != space;
                    open = None;
                } else {
                    lost |= !own.is_empty() && space < at;
                }
                true
            }
            (None, Some((first, many, true))) => {
                open = Some((first, many, space));
                true
            }
            _ => {
                let within = &line[front(line).len()..];
                lost |= mark(within).is_some_and(|(.., opens)| opens);
                lost
            }
        }
    };
    text.split('\n').map(&mut one).collect()
}

/// What stands between the marks of code in a line. None if one of them has no partner.
fn spans(line: &str) -> Option<Vec<&str>> {
    let run = |text: &str| {
        let at = text.find('`')?;
        Some((at, text[at..].chars().take_while(|c| *c == '`').count()))
    };
    let (mut rest, mut all) = (line, vec![]);
    while let Some((at, many)) = run(rest) {
        let from = at + many;
        let mut to = from;
        loop {
            let (next, n) = run(&rest[to..])?;
            if n == many {
                all.push(&rest[from..to + next]);
                rest = &rest[to + next + n..];
                break;
            }
            to += next + n;
        }
    }
    Some(all)
}

/// Where the links of a line lead, and what it defines for links elsewhere.
fn targets(line: &str) -> impl Iterator<Item = &str> {
    ["](", "]:"]
        .into_iter()
        .flat_map(|open| line.match_indices(open))
        .map(|(at, _)| {
            let rest = line[at + 2..].trim_start();
            rest.split([' ', '\t', ')']).next().unwrap_or_default()
        })
}

/// A place on this page, or a file beside it.
fn near(target: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    let (file, place) = target.split_once('#').unwrap_or((target, "."));
    !target.is_empty()
        && !target.starts_with('/')
        && !target.contains("//")
        && file.chars().chain(place.chars()).all(plain)
}

/// `&colon;` is a colon for whoever opens the page.
fn entity(line: &str) -> bool {
    line.match_indices('&').any(|(at, _)| {
        let name = &line[at + 1..];
        let end = name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'));
        end.is_some_and(|end| end > 0 && name[end..].starts_with(';'))
    })
}

/// Only Spool itself, or a comment, with nothing for the shell.
fn harmless(text: &str) -> bool {
    (text.starts_with("spool ") || text.starts_with('#') || text.is_empty())
        && !text.contains(['|', ';', '&', '$', '>', '<', '`'])
}

pub(super) fn page(part: &Part) -> Option<String> {
    let (was, is) = (blocks(&part.was), blocks(&part.is));
    let lines: Vec<_> = part.is.split('\n').collect();
    let turns = |(old, new): (usize, usize)| was[old] != is[new] && !lines[new].trim().is_empty();
    if kept(part).any(turns) {
        return Some("it turns text into code, or code into text.".into());
    }
    let links: BTreeSet<_> = part.was.lines().flat_map(addresses).collect();
    let ends: BTreeSet<_> = part.was.lines().flat_map(targets).collect();
    let known: BTreeSet<_> = part.was.lines().map(str::trim).collect();
    let shown: BTreeSet<_> = part.was.lines().filter_map(spans).flatten().collect();
    for (at, line) in &part.added {
        let text = line.trim();
        if let Some(new) = addresses(line).into_iter().find(|a| !links.contains(a)) {
            return Some(format!("it leads to a new address, {}.", code(new)));
        }
        let tag = |(at, _): (usize, &str)| {
            let next = line[at + 1..].chars().next();
            next.is_some_and(|c| c.is_ascii_alphabetic() || "!/?".contains(c))
        };
        // `<ID>` in code is only shown. Nobody can tell that for certain in a line of text.
        if line.match_indices('<').any(tag) || entity(line) {
            return Some("it has HTML, which a page would run.".into());
        }
        let low = line.to_ascii_lowercase();
        if ["script:", "data:", "file:"]
            .iter()
            .any(|to| low.contains(to))
            || targets(line).any(|to| !ends.contains(to) && !near(to))
        {
            return Some("a link leads to something else than a page of this project.".into());
        }
        let fence = ["```", "~~~"].iter().any(|mark| text.starts_with(mark));
        let deep = front(line).contains("    ") || front(line).contains('\t');
        let runs = if fence {
            // Behind the mark stands the name of a language, as in ```sh.
            let name = text.trim_start_matches(['`', '~']);
            if !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-_".contains(c))
            {
                return Some("it shows a new command or a new example.".into());
            }
            vec![]
        } else if is[*at] || deep {
            if !harmless(text) && !known.contains(text) {
                return Some("it shows a new command or a new example.".into());
            }
            vec![text]
        } else {
            // A piece of code can go on in the next line of the same text.
            let same = |at: &usize| !is[*at] && !lines[*at].trim().is_empty();
            let mut all = (0..*at)
                .rev()
                .take_while(same)
                .chain((*at..lines.len()).take_while(same));
            if all.any(|at| spans(lines[at]).is_none()) || line.contains("\\`") {
                return Some("a piece of code in it has no clear end.".into());
            }
            spans(line).unwrap_or_default()
        };
        // In a sentence they are words like others. In code, people run them.
        let mut words = runs.iter().flat_map(|run| each(run));
        if let Some(name) = words.find(|word| PROGRAMS.contains(word)) {
            return Some(format!("it tells people to run {}.", code(name)));
        }
        // One word is a name. With more it is something to type.
        let types = |run: &&str| run.trim().contains(' ') && !harmless(run.trim());
        if !is[*at] && !deep && runs.iter().any(|run| types(run) && !shown.contains(run)) {
            return Some("it shows a new command or a new example.".into());
        }
    }
    None
}

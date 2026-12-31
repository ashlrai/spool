//! A page is read by people, who copy commands from it, and becomes a page of the website.
//! What a stranger adds is compared with what may stand there, not with what may not: there
//! is always one more way to write a link.
use super::{PROGRAMS, Part, addresses, each, kept, named};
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

/// A place on this page, or a file or a folder of the project, named from where the page is.
fn near(target: &str, page: &str, there: &BTreeSet<&str>) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    let (file, place) = target.split_once('#').unwrap_or((target, "."));
    if target.is_empty()
        || target.starts_with('/')
        || target.contains("//")
        || !file.chars().chain(place.chars()).all(plain)
    {
        return false;
    }
    let mut at: Vec<_> = page.split('/').collect();
    at.pop();
    for step in file.split('/').filter(|step| !matches!(*step, "" | ".")) {
        // Beyond the top folder of the project is the page of anybody.
        if step != ".." {
            at.push(step);
        } else if at.pop().is_none() {
            return false;
        }
    }
    let (at, below) = (at.join("/"), at.join("/") + "/");
    file.is_empty() || there.contains(&*at) || there.iter().any(|path| path.starts_with(&below))
}

/// `&colon;` is a colon for whoever opens the page.
fn entity(line: &str) -> bool {
    line.match_indices('&').any(|(at, _)| {
        let name = &line[at + 1..];
        let end = name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'));
        end.is_some_and(|end| end > 0 && name[end..].starts_with(';'))
    })
}

/// A name on the internet with nothing behind it looks like the name of a file. So whatever
/// does not end like one that people write about in a project counts.
fn site(line: &str) -> Option<&str> {
    const FILES: [&str; 32] = [
        "css", "csv", "env", "exe", "gz", "html", "ini", "jpg", "js", "json", "jsonl", "jsx",
        "lock", "log", "md", "patch", "pdf", "plist", "png", "py", "rb", "rs", "sql", "svg",
        "toml", "ts", "tsx", "txt", "xml", "yaml", "yml", "zip",
    ];
    let ends = |c: char| !(c.is_alphanumeric() || ".-_/".contains(c));
    line.split(ends)
        .map(|part| part.trim_matches(['.', '-', '_', '/']))
        .filter(|part| named(part))
        .find(|part| !FILES.iter().any(|end| part.ends_with(&format!(".{end}"))))
}

/// A comment, a command that only shows something, or one that this page has already, with
/// nothing for the shell. `had` is every command that stood here.
fn harmless(text: &str, had: &BTreeSet<&str>) -> bool {
    const SHOW: [&str; 7] = [
        "doctor",
        "factories",
        "help",
        "inbox",
        "map",
        "status",
        "usage",
    ];
    const BELOW: [&str; 4] = ["describe", "list", "show", "status"];
    const HOW: [&str; 4] = ["--help", "--json", "--list", "--refresh"];
    if text.contains(['|', ';', '&', '$', '>', '<', '`']) {
        return false;
    }
    if text.starts_with('#') || text.is_empty() {
        return true;
    }
    let words: Vec<_> = text.split_whitespace().collect();
    let Some(("spool", words)) = words.split_first().map(|(first, rest)| (*first, rest)) else {
        return false;
    };
    let how = |words: &[&str]| words.iter().all(|word| HOW.contains(word));
    let shows = match words {
        [first, rest @ ..] if SHOW.contains(first) => how(rest),
        [_, second, rest @ ..] if BELOW.contains(second) => {
            let name = |word: &&str| word.starts_with(|c: char| c.is_alphanumeric());
            let names = rest.iter().take_while(|word| name(word)).count();
            names < 2 && how(&rest[names..])
        }
        _ => false,
    };
    shows || had.contains(text)
}

pub(super) fn page(part: &Part, there: &BTreeSet<&str>) -> Option<String> {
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
    let was_code = part.was.lines().zip(&was).filter(|(_, code)| **code);
    let had: BTreeSet<_> = was_code
        .map(|(line, _)| line)
        .chain(shown.iter().copied())
        .map(str::trim)
        .filter(|text| text.starts_with("spool "))
        .collect();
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
            || targets(line).any(|to| !ends.contains(to) && !near(to, &part.path, there))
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
            if !harmless(text, &had) && !known.contains(text) {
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
        let types = |run: &&str| run.trim().contains(' ') && !harmless(run.trim(), &had);
        if !is[*at] && !deep && runs.iter().any(|run| types(run) && !shown.contains(run)) {
            return Some("it shows a new command or a new example.".into());
        }
        if let Some(new) = site(line).filter(|site| !part.was.contains(site)) {
            return Some(format!("it leads to a new address, {}.", code(new)));
        }
    }
    None
}

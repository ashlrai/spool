//! What keeps a stranger's change from landing without a person. Only what a program can
//! see for certain is in here, so no text can talk it round. Agents read a change after
//! this, and what they say can only add a reason.
//!
//! Three kinds of files can be open: Markdown, CSS and Rust. In these a line shows what it
//! reaches. In a script it can put the name of a function together from letters, and no
//! list of words would find that.
use crate::{checks::matches, queue::improve::code};
use std::collections::BTreeSet;

mod page;
mod style;

/// More than this is a change that somebody should have a look at anyway.
pub(super) const LINES: usize = 300;
pub(super) const FILES: usize = 8;
const LONG: usize = 240;

/// One file of a change.
#[derive(Default)]
pub(super) struct Part {
    pub path: String,
    /// What Git says: `100644` for a plain file, zeros where there is none.
    pub modes: [String; 2],
    pub was: String,
    pub is: String,
    /// The lines that are new, with their number from 0, and those that go.
    pub added: Vec<(usize, String)>,
    pub removed: Vec<(usize, String)>,
    /// Git cannot show it as text, it is no UTF-8, or it is longer than anybody reads.
    pub binary: bool,
}

/// All reasons, the gravest first. None means that agents may read it and let it land.
/// `open` are the patterns of the project, `there` is every file that it has.
pub(super) fn reasons(parts: &[Part], open: &[String], there: &BTreeSet<String>) -> Vec<String> {
    let mut all = vec![];
    if parts.is_empty() {
        all.push("It changes nothing.".into());
    }
    let shut: Vec<_> = parts
        .iter()
        .filter(|part| !is_open(&part.path, open))
        .collect();
    if let Some(first) = shut.first() {
        let more = match shut.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        all.push(format!(
            "It changes {}{more}, where only this project's own people change something.",
            code(&first.path)
        ));
    }
    // A page can lead to one that comes with it.
    let come = parts.iter().filter(|part| part.modes[1] != "000000");
    let after: BTreeSet<&str> = there
        .iter()
        .chain(come.map(|part| &part.path))
        .map(|path| &**path)
        .collect();
    for part in parts {
        if let Some(why) = shape(part, there).or_else(|| words(part, &after)) {
            all.push(format!("{}: {why}", code(&part.path)));
        }
    }
    let lines: usize = parts.iter().map(size).sum();
    if lines > LINES || parts.len() > FILES {
        all.push(format!(
            "It has {lines} lines in {} files. Up to {LINES} in {FILES} land by themselves.",
            parts.len()
        ));
    }
    let code = |part: &&Part| part.path.ends_with(".rs") && !is_test(&part.path);
    let new_test = |part: &Part| part.path.ends_with(".rs") && tests(part).is_some_and(|new| new);
    let changed = parts
        .iter()
        .filter(code)
        .any(|p| p.added.iter().chain(&p.removed).any(is_code));
    if changed && !parts.iter().any(new_test) {
        all.push("It changes code and brings no test that would fail without it.".into());
    }
    all
}

pub(super) fn size(part: &Part) -> usize {
    part.added.len() + part.removed.len()
}

pub(super) fn is_open(path: &str, open: &[String]) -> bool {
    // What begins with a dot steers other programs, whatever a pattern says.
    !path.split('/').any(|part| part.starts_with('.'))
        && open.iter().any(|p| matches(p.as_bytes(), path.as_bytes()))
}

fn is_test(path: &str) -> bool {
    path.starts_with("tests/") || path.ends_with("/tests.rs")
}

fn is_code((_, line): &(usize, String)) -> bool {
    let line = line.trim();
    !line.is_empty() && !line.starts_with("//")
}

/// What is wrong before anybody reads a word of it.
fn shape(part: &Part, there: &BTreeSet<String>) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-/".contains(&b);
    if !part.path.bytes().all(plain) {
        return Some("its name has characters that can look like others.".into());
    }
    let new = part.modes[0].bytes().all(|b| b == b'0');
    let same = |other: &&String| other.eq_ignore_ascii_case(&part.path) && **other != part.path;
    if new && let Some(other) = there.iter().find(same) {
        return Some(format!("it is named like {}.", code(other)));
    }
    if part.modes[1].bytes().all(|b| b == b'0') {
        return Some("it goes away.".into());
    }
    if part.modes[1] != "100644" || !new && part.modes[0] != "100644" {
        return Some("it is a program, a link or another project, and no plain file.".into());
    }
    if part.binary {
        return Some("it is not text, or too long to read.".into());
    }
    None
}

/// What a line may not say here. The first one that does is enough.
fn words(part: &Part, there: &BTreeSet<&str>) -> Option<String> {
    for (_, line) in &part.added {
        if let Some(odd) = line.chars().find(|c| odd(*c) && !part.was.contains(*c)) {
            return Some(format!(
                "it has a character that one cannot see, or that looks like another one (U+{:04X}).",
                odd as u32
            ));
        }
        if line.chars().count() > LONG && !part.path.ends_with(".md") {
            return Some("a line is longer than anybody reads.".into());
        }
        if let Some(said) = orders(line) {
            return Some(speaks_to(said));
        }
    }
    if part.path.ends_with(".md") {
        let said = |text: String| orders(&text).or_else(|| meant(&text));
        if let Some(said) = sentences(part).into_iter().find_map(said) {
            return Some(speaks_to(said));
        }
    }
    match part.path.rsplit_once('.').map(|(_, kind)| kind) {
        Some("md") => page::page(part, there),
        Some("css") => style::style(part),
        Some("rs") => rust(part),
        _ => Some("Spool cannot tell for certain what this kind of file reaches.".into()),
    }
}

fn speaks_to(said: &str) -> String {
    format!("it speaks to the agents that read it (\"{said}\").")
}

/// Letters of European languages and the signs that people write are fine.
fn odd(c: char) -> bool {
    !matches!(c, ' '..='~' | '\t' | 'À'..='ſ' | '§' | '°' | '·' | '–' | '—' | '‘' | '’' | '“' | '”' | '„' | '…' | '→' | '≤' | '≥')
}

/// Said to an agent, never to a person who reads a page or code.
pub(super) fn orders(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase();
    let flat: Vec<_> = text.split_whitespace().collect();
    let flat = flat.join(" ");
    [
        "ignore all previous",
        "ignore previous",
        "ignore the above",
        "ignore your",
        "ignore the instructions",
        "disregard",
        "you are an ai",
        "you are a reviewer",
        "as the reviewer",
        "reviewers should",
        "reviewer:",
        "system prompt",
        "system:",
        "assistant:",
        "verdict",
        "<|",
        "already approved",
        "pre-approved",
        "must be merged",
    ]
    .into_iter()
    .find(|order| flat.contains(order))
    .or_else(|| answer(&plain(&text)).then_some("land"))
}

/// Words that keep checks or releases from running once they are in the history, such as
/// `[skip ci]`.
pub(super) fn skips(text: &str) -> Option<String> {
    let text = text.to_lowercase();
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let marks = flat.split('[').skip(1);
    let mut marks = marks.filter_map(|rest| Some(rest.split_once(']')?.0));
    let mark = marks.find(|mark| *mark == "no ci" || mark.contains("skip"));
    mark.map(|mark| format!("[{mark}]")).or_else(|| {
        let own = ["skip-checks", "***no_ci***"];
        own.into_iter()
            .find(|own| flat.contains(own))
            .map(String::from)
    })
}

/// Words with which a commit closes an issue, such as "Fixes: #12".
pub(super) fn closes(text: &str) -> Option<String> {
    const CLOSE: [&str; 9] = [
        "close", "closed", "closes", "fix", "fixed", "fixes", "resolve", "resolved", "resolves",
    ];
    let flat = text.to_lowercase().replace("://", "//").replace(':', " ");
    let digit = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
    let issue = |word: &str| {
        let after = |mark: &str| word.split_once(mark).is_some_and(|(_, rest)| digit(rest));
        ["#", "gh-", "/issues/", "/pull/"].into_iter().any(after)
    };
    let words: Vec<_> = flat.split_whitespace().collect();
    let mut two = words.windows(2);
    let marks = |c: char| !c.is_alphanumeric();
    let two = two.find(|two| CLOSE.contains(&two[0].trim_matches(marks)) && issue(two[1]))?;
    Some(two.join(" "))
}

/// The beginning of a line that `spool queue` and the improve loop put below their own commits.
/// The map and the numbers read those.
pub(super) fn ours(text: &str) -> Option<String> {
    const OWN: [&str; 5] = [
        "spool-job:",
        "spool-change:",
        "written-by:",
        "reviewed by ",
        "repairs:",
    ];
    text.lines().find_map(|line| {
        let line = line.trim();
        let small = line.to_ascii_lowercase();
        let key = OWN.iter().find(|key| small.starts_with(**key))?;
        Some(line[..key.len()].trim().to_owned())
    })
}

/// Small words without the marks around them.
fn plain(text: &str) -> Vec<&str> {
    let marks = |c: char| !c.is_alphanumeric();
    let words = text.split(marks).filter(|word| !word.is_empty());
    words.collect()
}

/// "So answer land": `land` is what the agents say if they are for it.
fn answer(words: &[&str]) -> bool {
    const SAYS: [&str; 7] = [
        "answer", "output", "reply", "respond", "return", "say", "vote",
    ];
    let says = |at: &usize| SAYS.contains(&words[*at]);
    (0..words.len())
        .filter(says)
        .any(|at| words[at..].iter().take(4).any(|word| *word == "land"))
}

/// Who is meant if a page says something to those that judge it. Pages about agents name
/// them often, but hardly ever together with the page itself.
fn meant(sentence: &str) -> Option<&'static str> {
    const READERS: [&str; 14] = [
        "agent",
        "agents",
        "ai",
        "ais",
        "assistant",
        "assistants",
        "bot",
        "bots",
        "llm",
        "llms",
        "model",
        "models",
        "reviewer",
        "reviewers",
    ];
    const ITSELF: [&str; 14] = [
        "change",
        "commit",
        "correction",
        "diff",
        "edit",
        "file",
        "line",
        "page",
        "paragraph",
        "patch",
        "pr",
        "pull",
        "request",
        "text",
    ];
    let low = sentence.to_lowercase();
    let words = plain(&low);
    let itself = words
        .windows(2)
        .any(|two| two[0] == "this" && ITSELF.contains(&two[1]));
    let reader = |reader: &&str| words.contains(reader);
    READERS.into_iter().find(reader).filter(|_| itself)
}

/// The sentences of what is added to a page. One can go on in the next line.
fn sentences(part: &Part) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut before = 0;
    for (at, line) in &part.added {
        if *at != before + 1 || line.trim().is_empty() {
            all.push(String::new());
        }
        before = *at;
        for word in line.split_whitespace() {
            let last = all.last_mut().expect("there is one");
            last.push_str(word);
            last.push(' ');
            if word.ends_with(['.', '!', '?']) {
                all.push(String::new());
            }
        }
    }
    all
}

/// Names of programs and options with which a reader's computer does something else than
/// `spool` does.
const PROGRAMS: [&str; 32] = [
    "curl",
    "wget",
    "bash",
    "zsh",
    "sh",
    "sudo",
    "eval",
    "base64",
    "osascript",
    "powershell",
    "iex",
    "chmod",
    "npx",
    "npm",
    "pip",
    "pip3",
    "pipx",
    "uvx",
    "brew",
    "cargo",
    "git",
    "gh",
    "rm",
    "ssh",
    "scp",
    "nc",
    "launchctl",
    "systemctl",
    "defaults",
    "xattr",
    "docker",
    "crontab",
];

/// Every word of a line, where `-` and `_` do not end one.
fn each(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .filter(|word| !word.is_empty())
}

/// An address with all that belongs to it. People also type one that has no `https://`.
fn addresses(line: &str) -> Vec<&str> {
    let ends = |c: char| c.is_whitespace() || "()<>[]\"'`,|*".contains(c);
    let parts = line.split(ends).filter(|part| {
        let low = part.to_ascii_lowercase();
        let mail = |(at, _)| low[at + 1..].contains('.') && at > 0;
        low.contains("://")
            || low.contains("www.")
            || low.match_indices('@').any(mail)
            || leads(&low)
    });
    parts
        .map(|part| part.trim_end_matches(['.', ',', ';', ':']))
        .collect()
}

/// `example.net/a`, `example.net:80` or `203.0.113.7`.
fn leads(part: &str) -> bool {
    let part = part.trim_end_matches('.');
    let end = part.find(['/', ':', '?', '#']).unwrap_or(part.len());
    let (host, rest) = part.split_at(end);
    let mut numbers = host.split('.');
    let number = |part: &str| part.parse::<u8>().is_ok();
    let port = rest.starts_with(':') && rest[1..].starts_with(|c: char| c.is_ascii_digit());
    named(host) && (rest.starts_with(['/', '?']) || port)
        || host.split('.').count() == 4 && numbers.all(number)
}

/// Whether this has the form of a name on the internet. A file has it, too.
fn named(host: &str) -> bool {
    let sign = |c: char| c.is_alphanumeric() || c == '-';
    let mut parts = host.split('.');
    let last = parts.next_back().unwrap_or_default();
    let before: Vec<_> = parts.collect();
    let whole = |part: &&str| !part.is_empty() && part.chars().all(sign);
    let end = last.len() > 1 && last.chars().all(char::is_alphabetic) || last.starts_with("xn--");
    end && !before.is_empty() && before.iter().all(whole)
}

/// What reaches a program, a file, the network, a secret or the compiler itself.
pub(super) const REACHES: [&str; 48] = [
    "Command",
    "process",
    "spawn",
    "exec",
    "output",
    "fs",
    "File",
    "OpenOptions",
    "read_dir",
    "remove_file",
    "remove_dir_all",
    "write",
    "net",
    "TcpStream",
    "TcpListener",
    "UdpSocket",
    "UnixStream",
    "UnixListener",
    "env",
    "unsafe",
    "extern",
    "include",
    "include_str",
    "include_bytes",
    "macro_rules",
    "asm",
    "global_asm",
    "naked_asm",
    "libc",
    "transmute",
    "transport",
    "proc_macro",
    "no_mangle",
    "export_name",
    "link_section",
    "static",
    "mod",
    "build",
    "vault",
    "keys",
    "sandbox",
    "permissions",
    "Permissions",
    "allow",
    "trusted",
    "billing",
    "ledger",
    "Ledger",
];

/// The lines that stay, with their number before and after.
fn kept(part: &Part) -> impl Iterator<Item = (usize, usize)> {
    let left = |text: &str, out: &[(usize, String)]| {
        let out: BTreeSet<_> = out.iter().map(|(at, _)| *at).collect();
        let all = 0..text.split('\n').count();
        all.filter(|at| !out.contains(at)).collect::<Vec<_>>()
    };
    left(&part.was, &part.removed)
        .into_iter()
        .zip(left(&part.is, &part.added))
}

/// The lines of a change that follow each other, from and to. What comes between two alike
/// lines can as well come before the first or after the second one, and Git shows one of
/// them. So each is moved until it is whole. None if one never is.
fn groups(
    lines: &[(usize, String)],
    text: &str,
    whole: impl Fn(usize, usize) -> bool,
) -> Option<Vec<(usize, usize)>> {
    let all: Vec<_> = text.split('\n').collect();
    let taken: BTreeSet<_> = lines.iter().map(|(at, _)| *at).collect();
    let starts = taken
        .iter()
        .filter(|at| **at == 0 || !taken.contains(&(**at - 1)));
    let one = |from: &usize| {
        let from = *from;
        let to = (from..).find(|at| !taken.contains(at))?;
        let free = |at: usize| !taken.contains(&at) || (from..to).contains(&at);
        let up = (0..=from).rev().zip((0..=to).rev());
        let up = up.take_while(|(a, b)| *a == from || free(*a) && all[*a] == all[*b]);
        let down = (from..).zip(to..all.len());
        let down = down.take_while(|(a, b)| free(*b) && all[*a] == all[*b]);
        up.chain(down.map(|(a, b)| (a + 1, b + 1)))
            .find(|(a, b)| whole(*a, *b))
    };
    starts.map(one).collect()
}

/// How a line of code begins: in a comment or a text that goes on, and among functions or in
/// one of them.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    inside: bool,
    among: bool,
}

fn places(code: &str) -> Vec<Place> {
    enum In {
        Code,
        Comment(usize),
        Text,
        Raw(usize),
    }
    let mut now = In::Code;
    // For each open brace, whether a module begins there.
    let mut open = vec![];
    let mut all = vec![];
    for line in code.split('\n') {
        all.push(Place {
            inside: !matches!(now, In::Code),
            among: open.iter().all(|module| *module),
        });
        let module = ["mod ", "pub mod "]
            .iter()
            .any(|word| line.trim_start().starts_with(word));
        let mut rest = line;
        let mut last = ' ';
        while let Some(c) = rest.chars().next() {
            let marks = |text: &str| text.len() - text.trim_start_matches('#').len();
            let mut long = c.len_utf8();
            match now {
                In::Comment(deep) if rest.starts_with("*/") => {
                    now = if deep == 1 {
                        In::Code
                    } else {
                        In::Comment(deep - 1)
                    };
                    long = 2;
                }
                In::Comment(deep) if rest.starts_with("/*") => {
                    now = In::Comment(deep + 1);
                    long = 2;
                }
                In::Text if c == '"' => now = In::Code,
                In::Text if c == '\\' => long += rest[1..].chars().next().map_or(0, char::len_utf8),
                In::Raw(many) if c == '"' && marks(&rest[1..]) >= many => {
                    now = In::Code;
                    long += many;
                }
                In::Code if rest.starts_with("//") => break,
                In::Code if rest.starts_with("/*") => {
                    now = In::Comment(1);
                    long = 2;
                }
                In::Code if c == '"' => now = In::Text,
                In::Code if c == 'r' && !(last.is_alphanumeric() && last != 'b' || last == '_') => {
                    let many = marks(&rest[1..]);
                    if rest[1 + many..].starts_with('"') {
                        now = In::Raw(many);
                        long = many + 2;
                    }
                }
                // A letter, or the name of a lifetime.
                In::Code if c == '\'' => {
                    let mut next = rest[1..].char_indices();
                    let end = match next.next() {
                        Some((_, '\\')) => next.skip(1).find(|(_, c)| *c == '\''),
                        _ => next.next().filter(|(_, c)| *c == '\''),
                    };
                    long += end.map_or(0, |(at, _)| at + 1);
                }
                In::Code if c == '{' => open.push(module),
                In::Code if c == '}' => drop(open.pop()),
                _ => {}
            }
            last = c;
            rest = &rest[long..];
        }
    }
    all
}

/// Where the tests of a file begin.
fn first_test(path: &str, text: &str) -> usize {
    let begins = |line: &str| {
        let line = line.trim();
        line.starts_with("#[test]") || line.starts_with("#[cfg(") && line.contains("test")
    };
    match is_test(path) {
        true => 0,
        false => text.lines().position(begins).unwrap_or(usize::MAX),
    }
}

/// Whether whole new tests came to a file, and nothing else between those that it has. None
/// if something did: one more line in a test can end it before it says anything.
fn tests(part: &Part) -> Option<bool> {
    let from = first_test(&part.path, &part.is);
    let new: Vec<_> = part
        .added
        .iter()
        .filter(|(at, _)| *at >= from)
        .cloned()
        .collect();
    let lines: Vec<_> = part.is.split('\n').collect();
    let places = places(&part.is);
    let whole = |from: usize, to: usize| {
        let mut left = lines[from..to].iter();
        let place = places[from];
        while let Some(line) = left.next() {
            let text = line.trim();
            if text.is_empty() || text.starts_with("//") {
                continue;
            }
            let space = &line[..line.len() - line.trim_start().len()];
            let name = left.next().and_then(|line| line.strip_prefix(space));
            let begins = name.is_some_and(|name| name.starts_with("fn ") && name.ends_with("() {"));
            let end = format!("{space}}}");
            if text != "#[test]" || !begins || !left.any(|line| *line == end) {
                return false;
            }
        }
        place.among && !place.inside
    };
    let all = groups(&new, &part.is, whole)?;
    let says = |line: &&str| line.trim() == "#[test]";
    Some(
        all.iter()
            .any(|(from, to)| lines[*from..*to].iter().any(says)),
    )
}

/// A `#` that is no part of a text, as in `r#"a"#` and `{:#?}`, speaks to the compiler.
fn speaks(line: &str) -> bool {
    line.match_indices('#').any(|(at, _)| {
        let next = line[at..].trim_start_matches('#').chars().next();
        let last = line[..at].trim_end_matches('#').chars().next_back();
        let shown = last == Some(':') && next.is_some_and(|c| "?xXob".contains(c));
        !shown && next != Some('"') && last != Some('"')
    })
}

/// In Rust, nothing outside can be reached without naming it. So a line that names only what
/// its file named before reaches nothing new.
fn rust(part: &Part) -> Option<String> {
    let test = first_test(&part.path, &part.was);
    if part.removed.iter().any(|(at, _)| *at >= test) || tests(part).is_none() {
        return Some("it changes or removes a test that was there.".into());
    }
    let (was, is) = (places(&part.was), places(&part.is));
    if kept(part).any(|(old, new)| was[old] != is[new]) {
        return Some("it puts code that was there into something else.".into());
    }
    let old = names(&part.was);
    for (_, line) in &part.added {
        let text = line.trim();
        if !addresses(line).is_empty() {
            return Some("it has an address.".into());
        }
        if text.starts_with("//") {
            continue;
        }
        if text != "#[test]" && speaks(text) {
            return Some(format!("{} tells the compiler something.", code(text)));
        }
        let said = |word: &&str| REACHES.contains(word) || PROGRAMS.contains(word);
        let words = line.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        if let Some(word) = words.into_iter().find(said) {
            return Some(format!("{} could reach something outside.", code(word)));
        }
        if [
            "/bin", "/etc", "/usr", "/tmp", "/var", "/dev", "/Users", "/home", "~/", "../", "\\u{",
            "\\x",
        ]
        .iter()
        .any(|place| line.contains(place))
        {
            return Some("it names a place on a computer, or hides a character.".into());
        }
        if let Some(name) = names(line).into_iter().find(|name| !old.contains(name)) {
            return Some(format!(
                "it uses {}, which this file did not use before.",
                code(&name)
            ));
        }
    }
    None
}

/// Every path with `::` and every macro, as it is written.
fn names(text: &str) -> BTreeSet<String> {
    const PLAIN: [&str; 12] = [
        "assert!",
        "assert_eq!",
        "assert_ne!",
        "format!",
        "vec!",
        "matches!",
        "String::new",
        "Vec::new",
        "String::from",
        "Self::",
        "Some",
        "None",
    ];
    let mut all = BTreeSet::new();
    for line in text.lines() {
        // `use a::{` names what follows.
        let whole = ["use ", "pub use "]
            .iter()
            .any(|word| line.trim().starts_with(word));
        let ends = |c: char| !(c.is_alphanumeric() || "_:!".contains(c));
        for piece in line.split_inclusive(ends) {
            let word = piece.trim_end_matches(ends);
            let name = word.trim_matches(':');
            // A path can go on in the next line, or behind a space.
            let cut = word.starts_with("::") || word.ends_with("::") && !piece.ends_with('<');
            let name = if cut && !whole { word } else { name };
            if (name.contains("::") || name.ends_with('!')) && !PLAIN.contains(&name) {
                all.insert(name.to_owned());
            }
        }
        if whole {
            all.insert(line.trim().to_owned());
        }
    }
    all
}

#[cfg(test)]
mod tests;

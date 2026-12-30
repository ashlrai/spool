//! What keeps a stranger's change from landing without a person. Only what a program can
//! see for certain is in here, so no text can talk it round. Agents read a change after
//! this, and what they say can only add a reason.
//!
//! Three kinds of files can be open: Markdown, CSS and Rust. In these a line shows what it
//! reaches. In a script it can put the name of a function together from letters, and no
//! list of words would find that.
use crate::{checks::matches, queue::improve::code};
use std::collections::BTreeSet;

/// More than this is a change that somebody should have a look at anyway.
pub(super) const LINES: usize = 300;
const FILES: usize = 8;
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
    /// Git cannot show it as text, or it is no UTF-8.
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
    for part in parts {
        if let Some(why) = shape(part, there).or_else(|| words(part)) {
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
    let new_test = |part: &Part| part.added.iter().any(|(_, line)| line.trim() == "#[test]");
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
        return Some("it is not text.".into());
    }
    None
}

/// What a line may not say here. The first one that does is enough.
fn words(part: &Part) -> Option<String> {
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
            return Some(format!(
                "it speaks to the agents that read it (\"{said}\")."
            ));
        }
    }
    match part.path.rsplit_once('.').map(|(_, kind)| kind) {
        Some("md") => page(part),
        Some("css") => style(part),
        Some("rs") => rust(part),
        _ => Some("Spool cannot tell for certain what this kind of file reaches.".into()),
    }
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

/// An address with all that belongs to it.
fn addresses(line: &str) -> Vec<&str> {
    let ends = |c: char| c.is_whitespace() || "()<>[]\"'`".contains(c);
    let parts = line.split(ends).filter(|part| {
        part.contains("://") || part.starts_with("www.") || part.starts_with("mailto:")
    });
    parts
        .map(|part| part.trim_end_matches(['.', ',', ';', ':']))
        .collect()
}

/// A page is read by people, who copy commands from it, and becomes a page of the website.
fn page(part: &Part) -> Option<String> {
    let old: BTreeSet<_> = part.was.lines().flat_map(addresses).collect();
    let mut fenced = BTreeSet::new();
    let mut inside = false;
    for (at, line) in part.is.lines().enumerate() {
        let fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if fence || inside {
            fenced.insert(at);
        }
        inside ^= fence;
    }
    let known: BTreeSet<_> = part.was.lines().map(str::trim).collect();
    for (at, line) in &part.added {
        let text = line.trim();
        if let Some(new) = addresses(line).into_iter().find(|a| !old.contains(a)) {
            return Some(format!("it leads to a new address, {}.", code(new)));
        }
        let tag = |(at, _): (usize, &str)| {
            let next = line[at + 1..].chars().next();
            next.is_some_and(|c| c.is_ascii_alphabetic() || "!/?".contains(c))
        };
        // `<ID>` in code is only shown. Nobody can tell that for certain in a line of text.
        if line.match_indices('<').any(tag) || line.contains("&#") {
            return Some("it has HTML, which a page would run.".into());
        }
        let low = line.to_ascii_lowercase();
        if ["script:", "data:", "file:", "](//", "]: //"]
            .iter()
            .any(|to| low.contains(to))
        {
            return Some("a link leads to something else than a page.".into());
        }
        let command = text.starts_with("spool ") || text.starts_with('#') || text.is_empty();
        let command = command && !text.contains(['|', ';', '&', '$', '>', '<']);
        let steps = fenced.contains(at) || line.starts_with("    ") || line.starts_with('\t');
        let fence = text.starts_with("```") || text.starts_with("~~~");
        if steps && !fence && !command && !known.contains(text) {
            return Some("it shows a new command or a new example.".into());
        }
        // In a sentence they are words like others. In code, people run them.
        // The line that opens a block names a language, as in ```sh.
        let spans = line.split('`').skip(1).step_by(2).filter(|_| !fence);
        let runs = spans.chain((steps && !fence).then_some(line.as_str()));
        if let Some(name) = runs.flat_map(each).find(|word| PROGRAMS.contains(word)) {
            return Some(format!("it tells people to run {}.", code(name)));
        }
    }
    None
}

/// A style can load something from elsewhere, and it can hide a question or a warning.
fn style(part: &Part) -> Option<String> {
    const HIDES: [&str; 22] = [
        "url",
        "@import",
        "@font-face",
        "image",
        "image-set",
        "src",
        "expression",
        "content",
        "attr",
        "display",
        "visibility",
        "opacity",
        "position",
        "z-index",
        "clip",
        "clip-path",
        "transform",
        "pointer-events",
        "text-indent",
        "filter",
        "mask",
        "overflow",
    ];
    for (_, line) in &part.added {
        if line.contains('\\') {
            return Some("a backslash can hide a word there.".into());
        }
        let line = line.to_ascii_lowercase();
        let words = line.split(|c: char| !(c.is_ascii_alphanumeric() || "-@".contains(c)));
        if let Some(word) = words.into_iter().find(|word| HIDES.contains(word)) {
            return Some(format!(
                "{} can hide something or load it from elsewhere.",
                code(word)
            ));
        }
    }
    None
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

/// In Rust, nothing outside can be reached without naming it. So a line that names only what
/// its file named before reaches nothing new.
fn rust(part: &Part) -> Option<String> {
    if let Some(why) = tests(part) {
        return Some(why);
    }
    let old = names(&part.was);
    for (_, line) in &part.added {
        let text = line.trim();
        if !addresses(line).is_empty() || line.contains("www.") {
            return Some("it has an address.".into());
        }
        if text.starts_with("//") {
            continue;
        }
        if (text.contains("#[") || text.contains("#!")) && text != "#[test]" {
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

/// Where the tests of a file begin, by its lines.
fn tests_from(path: &str, text: &str) -> Option<usize> {
    let test = |line: &str| {
        let line = line.trim();
        line.starts_with("#[cfg(")
            && line
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == "test")
    };
    match is_test(path) {
        true => (!text.trim().is_empty()).then_some(0),
        false => text.lines().position(test),
    }
}

/// What the tests that were there say stays as it was. One line inside of one can end it
/// before it looks at anything, so a new test has to stand below all of them.
fn tests(part: &Part) -> Option<String> {
    let from = tests_from(&part.path, &part.was)?;
    if part.removed.iter().any(|(at, _)| *at >= from) {
        return Some("it changes or removes a test that was there.".into());
    }
    let rest = |text: &str, from: usize| text.lines().skip(from).collect::<Vec<_>>().join("\n");
    let old = rest(&part.was, from);
    let mut old = old.trim_end();
    if !is_test(&part.path) {
        // The end of their module.
        old = old.strip_suffix('}').unwrap_or(old).trim_end();
    }
    let new = tests_from(&part.path, &part.is).unwrap_or(0);
    if !rest(&part.is, new).starts_with(old) {
        return Some(
            "it adds something between the tests that were there. A new one belongs below them."
                .into(),
        );
    }
    // A function of the same name there would be tested in place of the real one.
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let known: BTreeSet<_> = old.split(|c| !word(c)).collect();
    let below = new + old.lines().count();
    for (_, line) in part.added.iter().filter(|(at, _)| *at >= below) {
        let mut rest = line.trim();
        if rest.starts_with("//") {
            continue;
        }
        while let Some(at) = rest.find(word) {
            let end = rest[at..].find(|c| !word(c)).map_or(rest.len(), |n| at + n);
            let (this, after) = (&rest[at..end], &rest[end..]);
            rest = after;
            if !ITEMS.contains(&this) {
                continue;
            }
            // Only a plain name can stand there, and no comment that hides another one.
            let name = after.split(['(', '<', '{', '=', ':', ';']).next();
            let name = name.unwrap_or("").trim();
            let name = name.strip_prefix("r#").unwrap_or(name);
            if name.is_empty() || !name.chars().all(word) || known.contains(name) {
                return Some("it gives something a name that the tests there use.".into());
            }
        }
    }
    None
}

/// What gives something a name in Rust.
const ITEMS: [&str; 8] = [
    "fn", "const", "struct", "enum", "union", "type", "trait", "use",
];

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
        // A line that only goes on begins with a dot, and `use a::{` names what follows.
        let ends = |c: char| !(c.is_alphanumeric() || "_:!".contains(c));
        for word in line.split(ends) {
            let name = word.trim_matches(':');
            if (name.contains("::") || name.ends_with('!')) && !PLAIN.contains(&name) {
                all.insert(name.to_owned());
            }
        }
        let line = line.trim();
        if line.starts_with("use ") || line.starts_with("pub use ") {
            all.insert(line.to_owned());
        }
    }
    all
}

#[cfg(test)]
mod tests;

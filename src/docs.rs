//! The pages of `docs/` and the changelog, as they were when this program was
//! made. So they fit its version and need no network. A pipe gets their
//! Markdown, a person the same with less punctuation, and `--json` what the app
//! shows.
use crate::{
    help, show,
    spec::read,
    store::{home, save},
};
use anyhow::{Context, Result, bail};
use clap::Command;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::{IsTerminal, stdout},
    path::PathBuf,
};

macro_rules! pages {
    ($($name:literal)*) => { [$(($name, include_str!(concat!("../docs/", $name, ".md")))),*] };
}
/// In the order of the index. A test fails when one is missing here or there.
const PAGES: [(&str, &str); 33] = pages!(
    "start" "releases" "about" "providers" "usage" "browser" "three-macs" "hands" "integrations"
    "queue" "discovery" "advance" "improve" "checks" "news" "inbox" "live" "analytics" "phone" "chat" "lead"
    "vault" "all-in" "sandbox" "storage" "protocol" "assistants" "team" "proposals" "bus" "hosted"
    "signing" "design"
);
const INDEX: &str = include_str!("../docs/README.md");
const CHANGELOG: &str = include_str!("../CHANGELOG.md");
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where to read about the commands that have no page of their name.
const ELSEWHERE: [(&str, &str); 19] = [
    ("start", "up init access factories"),
    ("releases", "changelog"),
    ("three-macs", "compute peer"),
    ("providers", "pool models"),
    ("usage", "offers observe"),
    ("integrations", "topology upkeep"),
    ("queue", "service batch"),
    ("inbox", "ask"),
    ("checks", "check"),
    ("news", "prove"),
    ("live", "activity"),
    ("analytics", "trace"),
    ("phone", "remote"),
    ("chat", "words"),
    ("vault", "account as"),
    (
        "protocol",
        "run plan patch resume settle status doctor schema experiment cycle",
    ),
    ("assistants", "docs"),
    ("team", "mcp"),
    ("hosted", "community"),
];

#[derive(clap::Args)]
pub struct Options {
    /// Page to read. With #SECTION only that part, as links in the pages name it.
    #[arg(conflicts_with = "find")]
    page: Option<String>,
    /// Show the places that answer this best, and the commands for it.
    #[arg(long, value_name = "WORDS", num_args = 1..)]
    find: Vec<String>,
}

#[derive(clap::Args)]
pub struct Changes {
    /// Only this version.
    #[arg(conflicts_with = "all")]
    version: Option<String>,
    /// Every version.
    #[arg(long)]
    all: bool,
}

/// A heading and what stands below it, up to the next one.
struct Part {
    page: &'static str,
    level: usize,
    title: String,
    text: &'static str,
}

impl Part {
    /// What `spool docs` and a link call it. GitHub makes the same names.
    fn at(&self) -> String {
        let name = |c: char| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            _ => c.is_alphanumeric().then_some(c),
        };
        let title: String = self.title.to_lowercase().chars().filter_map(name).collect();
        match self.level {
            1 => self.page.into(),
            _ => format!("{}#{title}", self.page),
        }
    }

    /// Without its heading.
    fn body(&self) -> &'static str {
        self.text.split_once('\n').map_or("", |(_, body)| body)
    }
}

fn parts() -> Vec<Part> {
    let mut all = vec![];
    for (page, text) in PAGES {
        let (mut at, mut from, mut code) = (0, 0, false);
        let mut add = |from: usize, to: usize| {
            let text = &text[from..to];
            let title = text.lines().next().unwrap_or_default();
            let level = title.bytes().take_while(|b| *b == b'#').count();
            let title = title[level..].trim().replace('`', "");
            all.push(Part {
                page,
                level,
                title,
                text,
            });
        };
        for line in text.split_inclusive('\n') {
            code ^= line.trim_start().starts_with("```");
            if !code && line.starts_with('#') && at > 0 {
                add(from, at);
                from = at;
            }
            at += line.len();
        }
        add(from, at);
    }
    all
}

/// What people want to do, and the pages about it with their short names.
fn groups() -> impl Iterator<Item = (&'static str, Vec<(&'static str, &'static str)>)> {
    let link = |link: &'static str| {
        let (title, page) = link.split_once("](")?;
        Some((page.split_once(".md)")?.0, title))
    };
    INDEX.lines().filter_map(move |line| {
        let (group, links) = line.strip_prefix("| **")?.split_once("** |")?;
        Some((group, links.split('[').filter_map(link).collect()))
    })
}

pub fn run(options: &Options, json: bool) -> Result<Value> {
    let (answer, text) = match &options.page {
        Some(page) => open(page)?,
        None if options.find.is_empty() => list(),
        None => find(&options.find.join(" ")),
    };
    Ok(say(answer, text, json))
}

/// Prints the text, or leaves the answer to the one who prints JSON.
fn say(answer: Value, text: String, json: bool) -> Value {
    if json {
        return answer;
    }
    // This leaves the colors out where nobody would see them.
    let _ = Command::new("spool").override_help(text).print_help();
    Value::Null
}

/// Markdown for whoever reads it here.
fn page(text: String) -> String {
    if stdout().is_terminal() {
        lay(&text, show::width().min(72))
    } else {
        text
    }
}

/// All pages, as `spool --help` lists the commands.
fn list() -> (Value, String) {
    let (head, bold) = help::styles();
    let mut text = String::new();
    for (group, pages) in groups() {
        text += &format!("{head}{group}:{head:#}\n");
        for (page, title) in pages {
            text += &format!("  {bold}{page:12}{bold:#}  {title}\n");
        }
        text += "\n";
    }
    let groups = groups().map(|(title, pages)| {
        let page = |(page, title)| json!({"page": page, "title": title});
        json!({"title": title, "pages": pages.into_iter().map(page).collect::<Vec<_>>()})
    });
    let groups: Vec<_> = groups.collect();
    text += "Read a page:\n  spool docs queue\n\
             Find a place and the commands for it:\n  spool docs --find \"use two accounts\"\n";
    (json!({"version": 1, "groups": groups}), text)
}

/// A page, or one part of it with everything below its heading.
fn open(typed: &str) -> Result<(Value, String)> {
    // Links in the pages, files and addresses of the website name the same thing.
    let name = typed.rsplit('/').next().unwrap_or_default();
    let (page, part) = name.split_once('#').unwrap_or((name, ""));
    let page = page.trim_end_matches(".md");
    let mut all = parts();
    all.retain(|part| part.page == page);
    if all.is_empty() {
        bail!(
            "there is no page called {typed}. `spool docs` lists them, and \
             `spool docs --find {page}` looks for it in all of them"
        );
    }
    let at = if part.is_empty() {
        page.into()
    } else {
        format!("{page}#{part}")
    };
    let Some(first) = all.iter().position(|part| part.at() == at) else {
        let names: Vec<_> = all[1..].iter().map(Part::at).collect();
        bail!("there is no {at}. This page has {}", names.join(", "));
    };
    let level = all[first].level;
    let below = all[first + 1..]
        .iter()
        .take_while(|part| part.level > level);
    let text: String = [&all[first]]
        .into_iter()
        .chain(below)
        .map(|part| part.text)
        .collect();
    let text = away(text.trim_end(), page) + "\n";
    let answer = json!({"version": 1, "at": at, "title": all[first].title, "text": text});
    Ok((answer, self::page(text)))
}

/// Links and pictures that lead to the right place from anywhere. Those to other
/// pages stay short, because `spool docs` takes them as they are.
fn away(text: &str, page: &str) -> String {
    let mut text = text.to_owned();
    // Pictures are HTML, one for light and one for dark.
    while let Some((before, rest)) = text.split_once("<picture>")
        && let Some((html, after)) = rest.split_once("</picture>")
    {
        let get = |name: &str| html.rsplit_once(name)?.1.split('"').next();
        let (alt, file) = (get(" alt=\""), get(" src=\""));
        text = format!(
            "{before}![{}](https://spool.ashlr.ai/docs/{}){after}",
            alt.unwrap_or_default(),
            file.unwrap_or_default()
        );
    }
    relink(&text, |out, to| {
        *out += &match to.strip_prefix("../") {
            _ if to.starts_with('#') => format!("]({page}.md{to})"),
            Some(file) => {
                format!("](https://github.com/ashlrai/spool/blob/v{VERSION}/{file})")
            }
            None => format!("]({to})"),
        }
    })
}

/// Writes the end of each link anew. What stands in backquotes has none.
fn relink(text: &str, end: impl Fn(&mut String, &str)) -> String {
    let mut out = String::new();
    // Every second part is code. A fence is, too: it has three of them.
    for (at, mut part) in text.split('`').enumerate() {
        if at > 0 {
            out.push('`');
        }
        while at % 2 == 0
            && let Some((before, rest)) = part.split_once("](")
            && let Some((to, after)) = rest.split_once(')')
        {
            out += before;
            end(&mut out, to);
            part = after;
        }
        out += part;
    }
    out
}

/// The three places that answer a question best, with their text, and the
/// commands for it.
fn find(asked: &str) -> (Value, String) {
    let parts = parts();
    let title = |page: &str| {
        let first = parts.iter().find(|part| part.page == page);
        first.map_or("", |part| &part.title)
    };
    let texts = parts.iter().map(|part| {
        let page = format!("{} {}", part.page, title(part.page));
        [words(&part.title), words(&page), words(part.body())]
    });
    let texts: Vec<_> = texts.collect();
    let asked = weigh(asked, &texts);
    let found = best(&asked, &texts, |_| 0.);
    let mut text = String::new();
    let mut places = vec![];
    for (n, _) in &found {
        let (part, page) = (&parts[*n], title(parts[*n].page));
        let (at, body) = (part.at(), away(part.body(), part.page));
        let name = if part.level == 1 {
            page.into()
        } else {
            format!("{page}: {}", part.title)
        };
        text += &format!(
            "## {name}\n\nFrom `spool docs {at}`:\n\n{}\n\n",
            body.trim()
        );
        places.push(json!({"at": at, "page": page, "title": part.title, "text": body.trim()}));
    }

    let every = help::every();
    let texts = every.iter().map(|one| {
        let title = words(&format!("{} {}", one.path, one.about));
        [title, vec![], words(&one.more)]
    });
    // One that stands in these places is likelier to be meant, above all in the first.
    let shown = |n: usize| {
        let path = &every[n].path;
        let mut places = found.iter();
        let here = places.position(|(at, _)| shows(&parts[*at], path).is_some());
        here.map_or(0., |place| 0.35 - 0.1 * place as f64)
    };
    let mut commands = vec![];
    // A wrong command is worse than none.
    for (n, _) in best(&asked, &texts.collect::<Vec<_>>(), shown)
        .into_iter()
        .filter(|(_, score)| *score >= 0.4)
    {
        let one = &every[n];
        if commands.is_empty() {
            text += "## Commands\n\n";
        }
        text += &format!(
            "- `{}`: {}. For example `{}`\n",
            one.path, one.about, one.example
        );
        commands.push(
            json!({"command": one.path, "about": one.about, "example": one.example,
            "docs": about(&one.path)}),
        );
    }
    if text.is_empty() {
        text = "Nothing here has these words. `spool docs` lists all pages.\n".into();
    }
    let answer = json!({"version": 1, "places": places, "commands": commands});
    (answer, page(text))
}

/// The words of a text without their endings, so that "stop" finds "stopped".
fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase();
    let words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    words
        .map(|word| {
            let end = ["ies", "ing", "ed", "es", "s", "e"]
                .into_iter()
                .find_map(|end| {
                    let stem = word.strip_suffix(end).filter(|stem| stem.len() > 1)?;
                    Some(if end == "ies" {
                        format!("{stem}y")
                    } else {
                        stem.into()
                    })
                });
            let mut word = end.unwrap_or_else(|| word.into());
            let mut last = word.chars().rev();
            if word.len() > 2 && last.next() == last.next() {
                word.pop();
            }
            word
        })
        .collect()
}

/// A text for the search: its title, the title of its page and what it says.
type Text = [Vec<String>; 3];

/// The words of a question, each with its share of what they say together. One
/// that is nearly everywhere in these texts says little.
fn weigh(asked: &str, texts: &[Text]) -> Vec<(String, f64)> {
    let mut asked = words(asked);
    asked.sort();
    asked.dedup();
    let rare = |word: &String| {
        let has = |text: &&Text| text.iter().any(|field| field.contains(word));
        let have = texts.iter().filter(has).count() as f64;
        (1. + (texts.len() as f64 - have + 0.5) / (have + 0.5)).ln()
    };
    let rare: Vec<_> = asked.iter().map(rare).collect();
    let all: f64 = rare.iter().sum();
    let share = |(word, rare)| (word, rare / all);
    asked.into_iter().zip(rare).map(share).collect()
}

/// Which texts have most of these words, and how much of them: at most three,
/// and none with less than half of the first. A word in the title counts almost
/// like many in the text, one in the title of the page a little.
fn best(asked: &[(String, f64)], texts: &[Text], more: impl Fn(usize) -> f64) -> Vec<(usize, f64)> {
    let length = texts.iter().map(|[.., text]| text.len()).sum::<usize>() as f64;
    let length = length / texts.len() as f64;
    let score = |(n, [title, page, text]): (usize, &Text)| {
        let says = asked.iter().map(|(word, share)| {
            let times = text.iter().filter(|other| *other == word).count() as f64;
            // The tenth time says less than the first, and in a long text less than in a short one.
            let says = times / (times + 1.05 + 0.45 * text.len() as f64 / length);
            let [title, page] = [title, page].map(|title| f64::from(title.contains(word)));
            share * (says + 0.8 * title + 0.2 * page)
        });
        (n, says.sum::<f64>() + more(n))
    };
    let mut order: Vec<_> = texts.iter().enumerate().map(score).collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    let first = order.first().map_or(0., |(_, score)| *score);
    order.retain(|(_, score)| *score > 0. && *score >= first / 2.);
    order.truncate(3);
    order
}

/// Where to read about a command: its own page, or the part of a page that
/// shows it first, in a block of code if there is one. A command that no page
/// shows is on the page of the one above it.
pub fn about(command: &str) -> Option<String> {
    let parts = parts();
    let mut path = command;
    while let Some(name) = path.split(' ').nth(1) {
        let place = ELSEWHERE
            .iter()
            .find(|(_, names)| names.split(' ').any(|other| other == name));
        let home = place.map_or(name, |(page, _)| page);
        if path.matches(' ').count() == 1 && PAGES.iter().any(|(page, _)| *page == name) {
            return Some(name.into());
        }
        let shown = parts
            .iter()
            .filter_map(|part| Some((part.page != home, !shows(part, path)?, part)));
        if let Some((.., part)) = shown.min_by_key(|(other, inline, _)| (*other, *inline)) {
            return Some(part.at());
        }
        path = path.rsplit_once(' ')?.0;
    }
    None
}

/// Whether a part has this command, and whether in a block of code.
fn shows(part: &Part, command: &str) -> Option<bool> {
    let (mut found, mut code) = (None, false);
    for line in part.text.lines() {
        code ^= line.trim_start().starts_with("```");
        let ends = |rest: &str| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-');
        if line.split(command).skip(1).any(ends) {
            found = found.max(Some(code));
        }
    }
    found
}

/// Markdown for a person at a terminal. Heads are bold, code stands in from the
/// edge without its fence, a link says what to type, and lines fit the screen.
fn lay(text: &str, width: usize) -> String {
    let (head, bold) = help::styles();
    let (mut out, mut rows, mut code) = (String::new(), vec![], false);
    for line in whole(text) {
        let inner = line.trim_start();
        let nested = inner.len() < line.len();
        if !inner.starts_with('|') && !rows.is_empty() {
            out += &table(&rows, width);
            rows.clear();
        }
        if inner.starts_with("```") {
            code = !code;
        } else if code {
            out += format!("  {line}").trim_end();
            out.push('\n');
        } else if let Some(row) = inner.strip_prefix('|') {
            rows.push(
                row.trim_end_matches('|')
                    .split('|')
                    .map(|cell| dress(cell.trim()))
                    .collect(),
            );
        } else if inner.is_empty() {
            // A picture that is left out had an empty line on both sides.
            out += if out.ends_with("\n\n") { "" } else { "\n" };
        } else if !inner.starts_with("![") {
            // Two spaces in a line say where the next one starts.
            let line = match inner.split_once(' ') {
                Some(("#", title)) => format!("{head}{}{head:#}", dress(title)),
                Some((mark, title)) if mark.starts_with("##") => {
                    format!("{bold}{}{bold:#}", dress(title))
                }
                Some((">", quote)) => format!("    {}", dress(quote)),
                Some((mark, item)) if begins(inner) => format!("{mark}  {}", dress(item)),
                _ => format!("{}{}", if nested { "   " } else { "" }, dress(inner)),
            };
            out += &show::wrapped(&line, width);
        }
    }
    out.trim_end().to_owned() + "\n"
}

/// Whether a line starts something new. Any other goes on with the one before.
fn begins(line: &str) -> bool {
    let number = |(number, _): (&str, &str)| number.bytes().all(|b| b.is_ascii_digit());
    line.is_empty()
        || line.starts_with(['#', '|', '!'])
        || ["- ", "```"].iter().any(|mark| line.starts_with(mark))
        || line.split_once(". ").is_some_and(number)
}

/// The lines of a text without the breaks inside of its sentences. Each says
/// one thing: a heading, an item, a row, a paragraph or a line of code.
fn whole(text: &str) -> Vec<String> {
    let (mut all, mut code, mut open): (Vec<String>, _, _) = (vec![], false, false);
    for line in text.lines().chain([""]) {
        let inner = line.trim_start();
        if open && !begins(inner) {
            let last = all.last_mut().unwrap();
            *last += " ";
            *last += inner.trim_start_matches(['>', ' ']);
            continue;
        }
        all.push(line.into());
        let fence = inner.starts_with("```");
        code ^= fence;
        open = !code && !fence && !inner.is_empty() && !inner.starts_with(['#', '|', '!']);
    }
    all
}

/// Bold words, and behind each link what to type or to open.
fn dress(text: &str) -> String {
    let bold = help::styles().1;
    let text = relink(text, |out, to| {
        // Its words can have code in them, so look back for where they began.
        if let Some(at) = out.rfind('[') {
            out.remove(at);
        }
        // The changelog has the address of a page, the pages have its name.
        let file = to.split_once("/ashlrai/spool/blob/");
        let page = file.and_then(|(_, file)| file.split_once("/docs/"));
        let page = page.map_or(to, |(_, page)| page).replace(".md", "");
        let here = PAGES
            .iter()
            .any(|(name, _)| page.split('#').next() == Some(name));
        *out += &match here {
            true => format!(" (spool docs {page})"),
            false => format!(" ({to})"),
        };
    });
    let mut out = String::new();
    let mut on = false;
    for (at, part) in text.split('`').enumerate() {
        out += if at > 0 { "`" } else { "" };
        for (n, words) in part.split("**").enumerate() {
            if at % 2 == 1 {
                out += if n > 0 { "**" } else { "" };
            } else if n > 0 {
                on = !on;
                out += &if on {
                    format!("{bold}")
                } else {
                    format!("{bold:#}")
                };
            }
            out += words;
        }
    }
    out
}

/// Columns if the last one has half of the screen for itself. Otherwise each
/// row is a group of lines, and the heads say what each line is.
fn table(rows: &[Vec<String>], width: usize) -> String {
    let bold = help::styles().1;
    let (heads, rows) = (&rows[0], rows.get(2..).unwrap_or_default());
    let last = heads.len() - 1;
    let widest = |n: usize| {
        let cells = [heads].into_iter().chain(rows).filter_map(|row| row.get(n));
        cells.map(|cell| show::seen(cell)).max().unwrap_or(0)
    };
    let widths: Vec<_> = (0..last).map(widest).collect();
    let mut out = String::new();
    if widths.iter().sum::<usize>() + 2 * last <= width / 2 {
        for (n, row) in [heads].into_iter().chain(rows).enumerate() {
            let mut line = String::new();
            for (cell, width) in row.iter().zip(&widths) {
                line += &format!("{cell}{:1$}", "", width + 2 - show::seen(cell));
            }
            line += row.last().map_or("", |cell| cell);
            if n == 0 {
                line = format!("{bold}{line}{bold:#}");
            }
            out += &show::wrapped(&line, width);
        }
    } else {
        for row in rows {
            out += &show::wrapped(&format!("{bold}{}{bold:#}", row[0]), width);
            for (head, cell) in heads
                .iter()
                .zip(row)
                .skip(1)
                .filter(|(_, cell)| !cell.is_empty())
            {
                let head = if last > 1 {
                    format!("{head}: ")
                } else {
                    String::new()
                };
                out += &show::wrapped(&format!("    {head}{cell}"), width);
            }
        }
    }
    out
}

/// One version of the changelog.
struct Release {
    version: &'static str,
    date: &'static str,
    text: &'static str,
}

/// The newest one is first.
fn releases() -> Vec<Release> {
    let entry = |text: &'static str| {
        let (version, rest) = text.split_once(" (")?;
        let (date, text) = rest.split_once(')')?;
        Some(Release {
            version,
            date,
            text: text.trim(),
        })
    };
    CHANGELOG
        .split("\n## v")
        .skip(1)
        .filter_map(entry)
        .collect()
}

/// Versions in their order, which is not that of their letters.
fn number(version: &str) -> Vec<u32> {
    let numbers = version.trim_start_matches('v').split('.');
    numbers.filter_map(|number| number.parse().ok()).collect()
}

/// What is new in the version asked for, or since the one that worked here
/// before. If nobody knows that one, what is new in the last.
pub fn changes(options: &Changes, json: bool) -> Result<Value> {
    let mut all = releases();
    let before = Versions::load().before;
    let mut shown = match &options.version {
        Some(version) => {
            let names: Vec<_> = all.iter().map(|one| one.version).collect();
            let at = names
                .iter()
                .position(|name| number(name) == number(version));
            let at = at.with_context(|| {
                format!(
                    "the changelog has no {version}. It has {}",
                    names.join(", ")
                )
            })?;
            all = all.split_off(at);
            1
        }
        None if options.all => all.len(),
        None => {
            let known = before.as_deref().map(number);
            let newer =
                |one: &&Release| known.as_ref().is_some_and(|old| number(one.version) > *old);
            all.iter().take_while(newer).count()
        }
    };
    shown = shown.max(1);
    let older = all.split_off(shown.min(all.len())).len();
    let mut text = String::new();
    for one in &all {
        text += &format!("## v{} ({})\n\n{}\n\n", one.version, one.date, one.text);
    }
    if older > 0 {
        text += "Every version: `spool changelog --all`\n";
    }
    let rows: Vec<_> = all
        .iter()
        .map(|one| json!({"version": one.version, "date": one.date, "text": one.text}))
        .collect();
    let answer =
        json!({"version": 1, "now": VERSION, "before": before, "releases": rows, "older": older});
    Ok(say(answer, page(text), json))
}

/// Which version works on this computer, and which one did before.
#[derive(Default, Deserialize, Serialize)]
struct Versions {
    now: String,
    before: Option<String>,
}

impl Versions {
    fn file() -> Result<PathBuf> {
        Ok(home()?.join("version.json"))
    }

    fn load() -> Self {
        let last: Self = Self::file()
            .and_then(|file| read(&file))
            .unwrap_or_default();
        if last.now == VERSION {
            return last;
        }
        let before = Some(last.now).filter(|version| !version.is_empty());
        Self {
            now: VERSION.into(),
            before,
        }
    }
}

/// Writes down that this version works here. Work never waits for this and
/// never fails with it.
pub(crate) fn seen() {
    if let Ok(file) = Versions::file()
        && read::<Versions>(&file).map_or(true, |last| last.now != VERSION)
    {
        let _ = save(&file, &Versions::load());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs};

    #[test]
    fn every_page_is_in_the_program_and_in_the_index() {
        let folder = fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/docs")).unwrap();
        let files = folder.map(|file| file.unwrap().file_name().into_string().unwrap());
        let files: BTreeSet<_> = files
            .filter_map(|file| Some(file.strip_suffix(".md")?.to_owned()))
            .filter(|page| page != "README")
            .collect();
        let here = PAGES.map(|(page, _)| page);
        assert_eq!(
            files,
            here.map(str::to_owned).into(),
            "the folder and PAGES"
        );
        let index: Vec<_> = groups().flat_map(|(_, pages)| pages).collect();
        let index: Vec<_> = index.iter().map(|(page, _)| *page).collect();
        assert_eq!(index, here, "docs/README.md and PAGES");
    }

    #[test]
    fn every_command_leads_to_a_page_that_is_there() {
        let every = help::every();
        for one in &every {
            let at = about(&one.path).unwrap_or_else(|| panic!("ELSEWHERE needs {}", one.path));
            open(&at).unwrap();
        }
        let mut seen = BTreeSet::new();
        for (home, names) in ELSEWHERE {
            open(home).unwrap();
            for name in names.split(' ') {
                assert!(seen.insert(name), "{name} is in ELSEWHERE twice");
                let command = format!("spool {name}");
                assert!(every.iter().any(|one| one.path == command), "{command}");
            }
        }
        for (command, at) in [
            ("spool queue", "queue"),
            ("spool queue land", "queue#land-finished-changes-together"),
            // No page shows this one, but the command above it.
            ("spool bus slack reconcile", "bus"),
        ] {
            assert_eq!(about(command).unwrap(), at);
        }
    }

    #[test]
    fn a_page_answers_to_every_name_that_links_have_for_it() {
        let whole = open("queue").unwrap().0;
        assert_eq!(whole["title"], "Give out jobs");
        let part = open("queue#keep-it-running").unwrap().0;
        let text = part["text"].as_str().unwrap();
        assert!(text.starts_with("## Keep it running"), "{text}");
        assert!(!text.contains("\n## "), "{text}");
        assert!(whole["text"].as_str().unwrap().contains(text));
        for (typed, page) in [
            ("queue.md", &whole),
            ("docs/queue.md", &whole),
            ("https://spool.ashlr.ai/docs/queue", &whole),
            ("queue.md#keep-it-running", &part),
            ("https://spool.ashlr.ai/docs/queue#keep-it-running", &part),
        ] {
            assert_eq!(&open(typed).unwrap().0, page, "{typed}");
        }
        // With what stands below its heading, down to the next of its level.
        let text = open("releases#keep-spool-up-to-date").unwrap().0["text"].to_string();
        assert!(text.contains("### Go back"), "{text}");

        let wrong = |typed| open(typed).err().unwrap().to_string();
        assert!(wrong("jobs").ends_with("`spool docs --find jobs` looks for it in all of them"));
        assert!(wrong("queue#nothing").contains(" queue#keep-it-running, "));
    }

    #[test]
    fn every_link_leads_to_something_from_anywhere() {
        let text = "[a](#b) [c](usage.md#d) [`e`](../README.md) [f](https://example.com) `[g](h)`\n\n\
            <picture>\n  <source srcset=\"images/a-dark.webp\">\n  <img alt=\"A page\" src=\"images/a.webp\">\n</picture>\n";
        let expected = format!(
            "[a](queue.md#b) [c](usage.md#d) \
             [`e`](https://github.com/ashlrai/spool/blob/v{VERSION}/README.md) \
             [f](https://example.com) `[g](h)`\n\n\
             ![A page](https://spool.ashlr.ai/docs/images/a.webp)\n"
        );
        assert_eq!(away(text, "queue"), expected);
        // Those between the pages lead to a page and a part that exist.
        for (page, text) in PAGES {
            relink(&away(text, page), |_, to| {
                if !to.contains("://") {
                    open(to).unwrap_or_else(|err| panic!("{page}: {err}"));
                }
            });
        }
    }

    #[test]
    fn a_question_finds_the_place_and_the_command_that_answer_it() {
        let named = |rows: &Value, name: &str| -> Vec<String> {
            let rows = rows.as_array().unwrap().iter();
            rows.map(|row| row[name].as_str().unwrap().into()).collect()
        };
        for (asked, at) in [
            (
                "use two accounts",
                "vault#the-right-account-for-each-organization",
            ),
            ("use two accounts", "spool account add"),
            ("a second computer", "three-macs"),
            ("roll back spool", "releases#go-back"),
            ("free claude reset", "spool offers"),
            ("github issues", "improve#take-work-from-issues"),
            ("which computer is busy", "spool compute"),
            ("delete a key", "vault#bring-the-keys-you-already-have"),
            ("stop after eight hours", "spool queue work"),
            (
                "keep going when the lid is closed",
                "queue#keep-computers-awake",
            ),
            ("names it hears wrong", "chat#names-you-dictate"),
            ("run the tests that a change needs", "spool check"),
        ] {
            let (answer, _) = find(asked);
            let found = [
                named(&answer["places"], "at"),
                named(&answer["commands"], "command"),
            ];
            assert!(
                found.concat().iter().any(|one| one == at),
                "{asked}: {found:?}"
            );
            assert!(
                found.iter().all(|rows| rows.len() <= 3),
                "{asked}: {found:?}"
            );
        }
        let (answer, text) = find("use two accounts");
        assert_eq!(
            answer["commands"][0]["docs"],
            "vault#the-right-account-for-each-organization"
        );
        let place = answer["places"][0]["text"].as_str().unwrap();
        assert!(text.contains(place), "{text}");
        assert!(text.contains("\n- `spool account add`: "), "{text}");
        assert_eq!(
            find("zzz").1,
            "Nothing here has these words. `spool docs` lists all pages.\n"
        );
        assert_eq!(
            words("Stopped stopping stops: a queue's entries"),
            words("stop stop stop a queue s entry")
        );
    }

    /// Without what makes letters bold.
    fn bare(text: &str) -> String {
        let parts = text.split('\x1b').enumerate();
        let bare = parts.map(|(at, part)| match part.split_once('m') {
            Some((_, text)) if at > 0 => text,
            _ => part,
        });
        bare.collect()
    }

    #[test]
    fn a_person_reads_a_page_without_its_marks() {
        let page = r#"# Jobs

Give it **one job**
and [look](live.md#from-the-command-line).

![A page](https://example.com/a.webp)

## Try `it`

```sh
spool queue add  a.json

spool queue work
```

- One item that is longer than this
  very narrow screen.
- [How](https://github.com/ashlrai/spool/blob/v0.1.10/docs/phone.md)
- [Other](https://example.com/docs/usage)

1. First

> A note.

| Field | Meaning |
| --- | --- |
| `id` | A name |
| `goal` | What to do |

| This needs more than its half | Next |
| --- | --- |
| A long first cell | Its words |
"#;
        let expected = "Jobs

Give it one job and look (spool docs
live#from-the-command-line).

Try `it`

  spool queue add  a.json

  spool queue work

-  One item that is longer than this
   very narrow screen.
-  How (spool docs phone)
-  Other
   (https://example.com/docs/usage)

1.  First

    A note.

Field   Meaning
`id`    A name
`goal`  What to do

A long first cell
    Its words
";
        let shown = lay(page, 40);
        assert_eq!(bare(&shown), expected);
        for (page, text) in PAGES {
            let shown = bare(&lay(&away(text, page), 80));
            for line in shown.lines().filter(|line| !line.starts_with("  ")) {
                // Only an address can be longer, because it stays in one piece.
                let fits = line.chars().count() <= 80 || !line.contains(' ');
                assert!(fits, "{page}: {line}");
                let marks = ["#", "```", "|", "<picture>", "**", "]("];
                let marked = marks.iter().any(|mark| line.starts_with(mark));
                assert!(!marked, "{page}: {line}");
            }
        }
    }

    #[test]
    fn the_changelog_has_every_version_with_the_newest_first() {
        let all = releases();
        let heads = CHANGELOG.lines().filter(|line| line.starts_with("## "));
        assert_eq!(
            all.len(),
            heads.count(),
            "a head is like `## v0.1.10 (2026-12-23)`"
        );
        for pair in all.windows(2) {
            let [new, old] = [&pair[0], &pair[1]].map(|one| number(one.version));
            assert!(new > old && pair[0].date >= pair[1].date, "{new:?} {old:?}");
        }
        for one in all {
            assert!(
                one.date.len() == 10 && !one.text.is_empty(),
                "{}",
                one.version
            );
        }
    }
}

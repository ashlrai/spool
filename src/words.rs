//! Names come out right when someone dictates. Up to four words are replaced
//! when, written as one, they are exactly a name Spool knows or a mishearing
//! listed for it. Nothing is guessed, and two possible names change nothing.
mod waiting;
pub(crate) use waiting::waiting;

use crate::{
    spec::read,
    store::{home, lock, save},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

/// Each name, with what is heard instead.
type Book = BTreeMap<String, BTreeSet<String>>;

#[derive(clap::Subcommand)]
pub enum Action {
    /// Write a name this way, and remember what is heard instead.
    Add {
        name: String,
        #[arg(long, required = true, value_delimiter = ',')]
        heard: Vec<String>,
    },
    /// Forget a name you added.
    Remove { name: String },
    /// Show how a text is understood. Reads stdin without TEXT.
    Fix { text: Option<String> },
}

pub fn run(action: Option<Action>, state: &Path) -> Result<Value> {
    Ok(match action {
        None => json!({"version":1,"names":known(own()?, state)}),
        Some(Action::Add { name, heard }) => edit(|book| {
            let name = name.trim().to_owned();
            let heard: Vec<String> = heard.into_iter().map(|s| s.trim().to_owned()).collect();
            let sound = |s: &String| !fold(s).is_empty() && s.len() <= 200;
            ensure!(
                sound(&name) && heard.iter().all(sound),
                "use short names with letters or digits"
            );
            for said in heard.iter().chain([&name]) {
                let key = fold(said);
                for (other, phrases) in book.iter() {
                    if other == &name {
                        continue;
                    }
                    let taken = phrases.iter().chain([other]).any(|old| fold(old) == key);
                    ensure!(
                        !taken,
                        "{said} already means {other}. Remove {other} or use other words"
                    );
                }
            }
            book.entry(name).or_default().extend(heard);
            Ok(())
        })?,
        Some(Action::Remove { name }) => edit(|book| {
            book.remove(&name).with_context(|| {
                let added = book.keys().cloned().collect::<Vec<_>>().join(", ");
                let added = if added.is_empty() { "none" } else { &added };
                format!(
                    "you have not added {name}. Names you can remove: {added}. \
                     Any other name comes from your Lexicon or this project; change it there"
                )
            })?;
            Ok(())
        })?,
        Some(Action::Fix { text }) => {
            let text = text.map_or_else(|| std::io::read_to_string(std::io::stdin()), Ok)?;
            json!({"version":1,"text":Names::new(&known(own()?, state)).fix(&text)})
        }
    })
}

/// What someone said, with every name as this project writes it. A names file
/// that can't be read must not keep the message from arriving.
pub(crate) fn heard(text: &str, state: &Path) -> String {
    Names::new(&known(own().unwrap_or_default(), state)).fix(text)
}

fn own() -> Result<Book> {
    let path = home()?.join("words.json");
    match path.symlink_metadata() {
        Ok(meta) if meta.file_type().is_file() => read(&path),
        Ok(_) => Err(anyhow::anyhow!(
            "cannot read {}: not a file",
            path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Book::new()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn edit(change: impl FnOnce(&mut Book) -> Result<()>) -> Result<Value> {
    let dir = home()?;
    fs::create_dir_all(&dir)?;
    let _held = lock(&dir.join("words.lock"))?;
    let mut book = own()?;
    change(&mut book)?;
    save(&dir.join("words.json"), &book)?;
    Ok(json!({"version":1,"names":book}))
}

/// A hash after whitespace starts a comment, unless it is inside quotes.
fn uncommented(line: &str) -> &str {
    let mut quote = None;
    let mut spaced = true;
    for (at, c) in line.char_indices() {
        match (quote, c) {
            (Some(mark), _) if c == mark => quote = None,
            (None, '"' | '\'') if spaced => quote = Some(c),
            (None, '#') if spaced => return line[..at].trim_end(),
            _ => {}
        }
        spaced = c.is_whitespace();
    }
    line
}

/// A clone's origin when its config uses the simple form Git writes.
fn configured_origin(dir: &Path) -> Option<String> {
    for dir in dir.ancestors() {
        let git = dir.join(".git");
        if git.symlink_metadata().is_err() {
            continue;
        }
        if !git.is_dir() {
            return None;
        }
        let config = fs::read_to_string(git.join("config")).ok()?;
        let (mut remote, mut url) = (false, None);
        for raw in config.lines() {
            let line = uncommented(raw).trim();
            if line.starts_with('[') {
                if line
                    .get(..8)
                    .is_some_and(|start| start.eq_ignore_ascii_case("[include"))
                {
                    return None;
                }
                remote = line == "[remote \"origin\"]";
            } else if remote
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "url"
            {
                let value = value.trim();
                let quoted = value
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'));
                let value = quoted.unwrap_or(value);
                let complex = value.is_empty()
                    || value
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '#' | ';'));
                if complex {
                    return None;
                }
                url = Some(value.to_owned());
            }
        }
        return url;
    }
    None
}

/// The operator's own names, their Lexicon, and what this project is called.
fn known(mut book: Book, state: &Path) -> Book {
    let lexicon = home()
        .ok()
        .map(|spool| spool.with_file_name("lexicon"))
        .filter(|dir| dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
        .map(|dir| dir.join("lexicon.yaml"))
        .filter(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_file()))
        .and_then(|path| fs::read_to_string(path).ok());
    let (mut aliases, mut listing) = (None, false);
    for raw in lexicon.iter().flat_map(|text| text.lines()) {
        let line = uncommented(raw).trim().trim_start_matches("- ").trim();
        if raw.starts_with('-') {
            aliases = None;
        }
        if line.is_empty() || line == "-" || line.starts_with('#') {
            continue;
        }
        let value = |s: &str| s.trim().trim_matches(['"', '\'']).to_owned();
        let quoted = |s: &str| {
            (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))
        };
        if let Some(canonical) = line.strip_prefix("canonical:") {
            let canonical = value(canonical);
            aliases = (!canonical.is_empty()).then(|| book.entry(canonical).or_default());
        } else if listing && (quoted(line) || (!line.contains(": ") && !line.ends_with(':'))) {
            let alias = value(line);
            if !alias.is_empty()
                && let Some(aliases) = &mut aliases
            {
                aliases.insert(alias);
            }
            continue;
        }
        listing = line == "aliases:";
    }
    let dir = state.parent().unwrap_or(state);
    let origin = configured_origin(dir).or_else(|| {
        transport::project_command(dir, &["config", "--get", "remote.origin.url"])
            .and_then(|git| transport::run(git, &[], 5_000, 4_096))
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .ok()
    });
    let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let origin = origin.as_deref().map_or("", |url| {
        url.trim_end_matches('/')
            .rsplit(['/', ':'])
            .next()
            .unwrap_or_default()
    });
    for name in [folder, origin.trim_end_matches(".git")] {
        if !name.is_empty() {
            book.entry(name.into()).or_default();
        }
    }
    book
}

/// As speech has it: without capitals, spaces or anything between them.
fn fold(text: &str) -> String {
    let letters = text.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

pub(crate) struct Names(BTreeMap<String, BTreeSet<String>>);

impl Names {
    fn new(book: &Book) -> Self {
        let mut names = Self(BTreeMap::new());
        for (name, heard) in book {
            for said in heard.iter().chain([name]) {
                let key = fold(said);
                if !key.is_empty() {
                    names.0.entry(key).or_default().insert(name.clone());
                }
            }
        }
        names
    }

    pub(crate) fn of(names: impl IntoIterator<Item = String>) -> Self {
        Self::new(&names.into_iter().map(|n| (n, BTreeSet::new())).collect())
    }

    /// Code between backticks stays as it is, and so do the exact words in quotation marks.
    pub(crate) fn fix(&self, text: &str) -> String {
        let parts = text.split('`').enumerate().map(|(n, part)| {
            let lines = part.split('\n').map(|line| match n % 2 {
                0 => self.unquoted(line),
                _ => line.to_owned(),
            });
            lines.collect::<Vec<_>>().join("\n")
        });
        parts.collect::<Vec<_>>().join("`")
    }

    fn unquoted(&self, line: &str) -> String {
        let open = line.char_indices().find_map(|(at, mark)| {
            let ends: &[char] = match mark {
                '"' => &['"'],
                '“' => &['”'],
                '„' => &['“', '”'],
                '«' => &['»'],
                '»' => &['«'],
                _ => return None,
            };
            let rest = at + mark.len_utf8();
            let end = line[rest..].find(ends)?;
            let end = rest + end;
            Some((at, end + line[end..].chars().next()?.len_utf8()))
        });
        match open {
            Some((from, to)) => {
                let (before, rest) = (self.line(&line[..from]), self.unquoted(&line[to..]));
                format!("{before}{}{rest}", &line[from..to])
            }
            None => self.line(line),
        }
    }

    fn line(&self, line: &str) -> String {
        let words: Vec<_> = line.split(' ').collect();
        let (mut out, mut at) = (vec![], 0);
        while at < words.len() {
            let hit = (1..=4).rev().find_map(|n| {
                let end = (at..words.len())
                    .filter(|index| !words[*index].is_empty())
                    .nth(n - 1)?;
                let phrase = words[at..=end].join(" ");
                Some((end + 1 - at, self.name(&phrase)?))
            });
            let (n, word) = hit.unwrap_or_else(|| (1, words[at].to_owned()));
            out.push(word);
            at += n;
        }
        out.join(" ")
    }

    /// The name this phrase stands for, inside the punctuation around it.
    fn name(&self, phrase: &str) -> Option<String> {
        let edge = |c: char| !c.is_alphanumeric();
        let core = phrase.trim_matches(edge);
        let known = self.0.get(&fold(core))?;
        let name = known.first().filter(|_| known.len() == 1)?;
        // A plain word is right as it was said, or was only meant as a word.
        let plain = !core.contains(' ')
            && name
                .chars()
                .skip(1)
                .all(|c| c.is_lowercase() || c.is_numeric())
            && fold(name) == fold(core);
        // Paths, links and addresses mean what they say. Between two words
        // there is only a space.
        let exact =
            phrase.contains(['/', '\\', '@', '~']) || core.split(' ').any(|w| w.contains(edge));
        (!plain && !exact).then(|| phrase.replacen(core, name, 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phrase_becomes_a_name_only_when_it_is_exactly_that_name() {
        let mut book: Book = ["fix-auth", "GitHub", "fast", "Atlas", "a-b", "A.B"]
            .map(|n| (n.to_owned(), BTreeSet::new()))
            .into();
        let heard = ["ashler a i", "Ashley AI"].map(str::to_owned);
        book.insert("Ashlr.AI".into(), heard.into());
        let names = Names::new(&book);
        for (said, meant) in [
            (
                "tell ashler a i to retry fix auth",
                "tell Ashlr.AI to retry fix-auth",
            ),
            (
                "(Fix Auth, please!) Ask ashley ai.",
                "(fix-auth, please!) Ask Ashlr.AI.",
            ),
            ("push it to git hub\nthen", "push it to GitHub\nthen"),
            // The exact words of somebody stay as they are.
            (
                "ask ashley ai for \"fix auth\" in “git hub” and fix auth",
                "ask Ashlr.AI for \"fix auth\" in “git hub” and fix-auth",
            ),
            ("a 3\" screen for fix auth", "a 3\" screen for fix-auth"),
        ] {
            assert_eq!(names.fix(said), meant);
            assert_eq!(names.fix(meant), meant);
        }
        for same in [
            // Plain words, two names at once, and more than a space between.
            "Fast is not atlas",
            "a b",
            "fix, auth",
            // Code, paths, links and addresses.
            "run `fix auth` or ```\nfix auth\n``` or `git hub",
            "„fix auth“ «fix auth» »fix auth«",
            "src/fix auth",
            "https://git hub",
            "me@git hub",
            "",
        ] {
            assert_eq!(names.fix(same), same);
        }
    }
}

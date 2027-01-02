//! Which files of a project name which others, so that a check gets those that it uses.
use super::Files;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

/// The files each file names. A name counts where it is written in full, or on
/// a line that imports it. Missing one is safe: the check fails in its small
/// folder and gets the whole set instead. A pattern such as `*.py` is different: a
/// test that looks at all it finds passes without the file that is missing. So it
/// names every file with that ending.
pub(super) type Links<'a> = HashMap<&'a str, BTreeSet<&'a str>>;

/// The content of each file, by what Git calls it.
pub(crate) type Texts = BTreeMap<String, Arc<Text>>;

/// The content of a file. Several groups of checks can have it, and two commits. What it says
/// is looked up once.
pub(crate) struct Text {
    body: Vec<u8>,
    says: OnceLock<Says>,
}

impl From<Vec<u8>> for Text {
    fn from(body: Vec<u8>) -> Self {
        let says = OnceLock::new();
        Self { body, says }
    }
}

impl Text {
    fn says(&self) -> &Says {
        self.says
            .get_or_init(|| Says::new(&String::from_utf8_lossy(&self.body)))
    }
}

/// What can name a file in a text, each once.
#[derive(Default)]
struct Says {
    words: Vec<Box<str>>,
    /// The parts between the dots, on lines that import something.
    imports: Vec<Box<str>>,
    /// How the files end that a pattern fits.
    ends: Vec<Box<str>>,
}

impl Says {
    fn new(text: &str) -> Self {
        let [mut words, mut imports, mut ends] = [(); 3].map(|()| HashSet::new());
        for line in text.lines() {
            for end in line.split('*').skip(1) {
                let end = end.split(|c| !part(c)).next().unwrap_or_default();
                if end.starts_with('.') && end.ends_with(char::is_alphanumeric) {
                    ends.insert(end);
                }
            }
            let start = line.trim_start();
            let import = ["import ", "from ", "mod ", "use ", "export ", "require"]
                .iter()
                .any(|k| start.starts_with(k))
                || ["import(", "import_module(", "require("]
                    .iter()
                    .any(|k| line.contains(k));
            each_word(line, |word| {
                words.insert(word.trim_matches('.'));
                if import {
                    imports.extend(word.split('.'));
                }
            });
        }
        let [words, imports, ends] =
            [words, imports, ends].map(|all| all.into_iter().map(Box::from).collect());
        Self {
            words,
            imports,
            ends,
        }
    }
}

/// Whether the name of a file can have it.
fn part(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// What stands between the letters that no name has, also where that is nothing. A large
/// project has many millions of letters, so this looks at most of them as bytes.
fn each_word<'t>(line: &'t str, mut each: impl FnMut(&'t str)) {
    let bytes = line.as_bytes();
    let (mut from, mut at) = (0, 0);
    while at < bytes.len() {
        let byte = bytes[at];
        let (named, wide) = if byte.is_ascii() {
            let named = byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.');
            (named, 1)
        } else {
            let letter = line[at..].chars().next().expect("a letter");
            (part(letter), letter.len_utf8())
        };
        if !named {
            each(&line[from..at]);
            from = at + wide;
        }
        at += wide;
    }
    each(&line[from..]);
}

/// A document may be read by a test, but it uses none of what it names.
fn prose(path: &str) -> bool {
    let ends = [".md", ".txt", ".html", ".css", ".svg"];
    ends.iter().any(|end| path.ends_with(end))
}

/// Look up what each of them says, on all cores.
fn read(texts: &[&Text]) {
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some(text) = texts.get(next.fetch_add(1, Ordering::Relaxed)) {
            text.says();
        }
    };
    let many = crate::cores::all().min(texts.len() / 16);
    std::thread::scope(|scope| {
        for _ in 1..many {
            scope.spawn(work);
        }
        work();
    });
}

pub(crate) fn links<'a>(among: &'a Files, text: &Texts) -> Links<'a> {
    let (mut names, mut stems) = (Links::new(), Links::new());
    for path in among.keys() {
        let base = path.rsplit('/').next().unwrap_or(path);
        names.entry(base).or_default().insert(path);
        let stem = base.split('.').next().unwrap_or(base);
        stems.entry(stem).or_default().insert(path);
        // A Python package goes by the name of its folder.
        if let Some(folder) = path.strip_suffix("/__init__.py") {
            let name = folder.rsplit('/').next().unwrap_or(folder);
            stems.entry(name).or_default().insert(path);
        }
    }
    let code = among.iter().filter(|(path, _)| !prose(path));
    let code = code.filter_map(|(path, (id, _))| Some((path.as_str(), &**text.get(id)?)));
    let code: Vec<_> = code.collect();
    let new = code.iter().map(|(_, text)| *text);
    read(&Vec::from_iter(
        new.filter(|text| text.says.get().is_none()),
    ));
    let mut out = Links::new();
    let mut ending: HashMap<&str, Vec<&str>> = HashMap::new();
    for &(path, text) in &code {
        let near = out.entry(path).or_default();
        if path.ends_with(".py") {
            // Python and pytest read these on the way to it, and nobody names them.
            let above = path.match_indices('/').map(|(n, _)| &path[..=n]);
            for folder in std::iter::once("").chain(above) {
                let own = ["__init__.py", "conftest.py"].map(|name| format!("{folder}{name}"));
                near.extend(
                    own.iter()
                        .filter_map(|p| Some(among.get_key_value(p)?.0.as_str())),
                );
            }
        }
        let says = text.says();
        for end in &says.ends {
            let found = ending.entry(end).or_insert_with(|| {
                let found = among.keys().filter(|path| path.ends_with(&**end));
                found.map(String::as_str).collect()
            });
            near.extend(&*found);
        }
        near.extend(says.words.iter().filter_map(|w| names.get(&**w)).flatten());
        near.extend(
            says.imports
                .iter()
                .filter_map(|w| stems.get(&**w))
                .flatten(),
        );
    }
    out
}

/// A file, the files it names, and the files those name in turn.
pub(crate) fn follow<'a>(start: &'a str, links: &Links<'a>) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::from([start]);
    let mut open = vec![start];
    while let Some(path) = open.pop() {
        for near in links.get(path).into_iter().flatten() {
            if found.insert(near) {
                open.push(near);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_leads_to_the_files_it_names_and_no_others() {
        let body = [
            ("test_a.py", "import a\nfrom b import thing\n"),
            ("a.py", "# talks about c and models\nRUN = 'tool.sh'\n"),
            ("b.py", ""),
            ("c.py", ""),
            ("models.py", ""),
            ("tool.sh", "python3 deep.py"),
            ("deep.py", ""),
            ("conftest.py", ""),
            ("test_d.py", "from kit import part\n"),
            ("kit/__init__.py", ""),
            ("kit/part.py", ""),
            ("kit/other.py", ""),
            ("test_e.py", "ALL = HERE.glob('*.sh')\nTEXT = r'(.*?)*.'\n"),
            ("new.sh", ""),
        ];
        let files: Files = body
            .map(|(p, _)| (p.into(), (p.into(), String::new())))
            .into();
        let text = body
            .map(|(p, t)| (p.to_owned(), Arc::new(t.as_bytes().to_vec().into())))
            .into();
        let links = links(&files, &text);
        let found = |from| Vec::from_iter(follow(from, &links));
        let own = [
            "a.py",
            "b.py",
            "conftest.py",
            "deep.py",
            "test_a.py",
            "tool.sh",
        ];
        assert_eq!(found("test_a.py"), own);
        // A package goes by its folder.
        let own = ["conftest.py", "kit/__init__.py", "kit/part.py", "test_d.py"];
        assert_eq!(found("test_d.py"), own);
        // Nobody names `new.sh`, and without it that test would pass.
        let own = ["conftest.py", "deep.py", "new.sh", "test_e.py", "tool.sh"];
        assert_eq!(found("test_e.py"), own);
    }

    #[test]
    fn a_name_is_found_in_every_script_and_between_any_signs() {
        let line = "..,münze.py、Ωmega-1.py「データ.txt」\u{200b}a_b.c()";
        let mut found = vec![];
        each_word(line, |word| found.push(word));
        assert_eq!(found, Vec::from_iter(line.split(|c| !part(c))));
        for name in ["münze.py", "Ωmega-1.py", "データ.txt", "a_b.c"] {
            assert!(found.contains(&name), "{name} in {found:?}");
        }
    }
}

//! The tests as they were before a change, run on the code that it leaves. If they fail,
//! that refuses nothing: a test can have been wrong, or something else is wanted now. But
//! whoever reads the change hears of it.
use super::inline;
use crate::{queue::improve::called_test, transport};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom},
    path::Path,
    process::Command,
};

/// What `spool prove`, the record of a job and its row in the queue call them.
pub(crate) const KEY: &str = "old_tests_that_fail";
/// So many of them are named, and so much of what the tests said last is read for that.
const NAMED: usize = 10;
const READ: u64 = 1 << 20;

type Texts = BTreeMap<String, Vec<u8>>;
type Back = BTreeMap<String, Option<Vec<u8>>>;

/// Whether a change to this file is one to which tests run and what comes of them.
fn settings(name: &str, was: &str, is: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let begins = |words: &[&str]| words.iter().any(|word| file.starts_with(word));
    match &*file {
        // These name packages too, and the new code can need new ones.
        "package.json" => {
            let [was, is] = [was, is].map(serde_json::from_str::<Value>);
            let (was, is) = (was.unwrap_or_default(), is.unwrap_or_default());
            let own = ["ava", "jest", "mocha", "scripts", "vitest"];
            own.iter().any(|key| was[key] != is[key])
        }
        "pyproject.toml" => {
            let part = |text: &str| {
                let text = format!("\n{text}");
                let own = text
                    .split("\n[")
                    .filter(|part| part.starts_with("tool.pytest"));
                own.collect::<String>()
            };
            part(was) != part(is)
        }
        ".coveragerc" | ".rspec" | "conftest.py" | "gnumakefile" | "justfile" | "makefile"
        | "nextest.toml" | "noxfile.py" | "phpunit.xml" | "phpunit.xml.dist" | "pytest.ini"
        | "rakefile" | "setup.cfg" | "tox.ini" => true,
        // It is about the code too, and says how to test it below this word.
        _ if begins(&["vite.config."]) => {
            let [was, is] = [was, is].map(|text| text.split_once("test:").map(|(_, test)| test));
            was != is
        }
        _ => {
            begins(&[".mocharc.", "ava.config.", "jest.config.", "karma.conf."])
                || begins(&["playwright.config.", "vitest.config.", "vitest.setup."])
        }
    }
}

fn text(files: &Texts, name: &str) -> String {
    let text = files.get(name).map_or(&[][..], Vec::as_slice);
    String::from_utf8_lossy(text).into_owned()
}

/// Whether a change to these files is one to which tests run and what comes of them.
pub(super) fn sets(was: &Texts, is: &Texts) -> bool {
    let names: BTreeSet<_> = was.keys().chain(is.keys()).collect();
    names.into_iter().any(|name| {
        was.get(name) != is.get(name) && settings(name, &text(was, name), &text(is, name))
    })
}

/// Whether the tests read this file for what they expect: it holds no code, one of them names
/// it, and its path says so. They name a page, the settings of the program or its README too,
/// and those are part of what a change makes: the code from after it needs them as they are now.
fn expected(name: &str, tests: &str) -> bool {
    let says = [
        "approved", "expected", "fixture", "fixtures", "golden", "snap", "snapshot", "test",
        "testdata", "tests", "wanted",
    ];
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    let path = Path::new(name);
    let kind = path.extension().unwrap_or_default().to_string_lossy();
    let data = [
        "csv", "expected", "golden", "html", "json", "md", "out", "snap", "svg", "tsv", "txt",
        "xml", "yaml", "yml",
    ];
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    let data = data.contains(&&*kind) && file != "package.json";
    let says = kind == "out" || words.any(|word| says.contains(&&*word.to_ascii_lowercase()));
    data && says && tests.contains(&*file)
}

fn test(name: &String, named: &[String]) -> bool {
    named.contains(name) || called_test(name)
}

/// What a change did to the tests and to what they go by: each such file as it was before, or
/// nothing where it was not there. `named` are those that the change had to extend. Of a source
/// file only the tests go back.
pub(super) fn back(was: &Texts, is: &Texts, named: &[String]) -> Back {
    let test = |name: &String| test(name, named);
    let texts = was.keys().filter(|name| test(name));
    let texts: Vec<_> = texts.map(|name| text(was, name)).collect();
    let texts = texts.join("\n");
    let names: BTreeSet<_> = was.keys().chain(is.keys()).collect();
    let changed = names
        .into_iter()
        .filter(|name| was.get(*name) != is.get(*name));
    let own = |name: &&String| {
        let settings = || settings(name, &text(was, name), &text(is, name));
        test(name) || expected(name, &texts) || settings()
    };
    let mut back = Back::new();
    for name in changed {
        let there = was.contains_key(name);
        if there && is.contains_key(name) {
            let (old, new) = (text(was, name), text(is, name));
            if let Some(mixed) = inline::with_tests_of(name, &new, &old) {
                // They can be the same, and only the code is new.
                let own = inline::with_tests_of(name, &new, &new);
                if own.is_none_or(|own| own.text != mixed.text) {
                    back.insert(name.clone(), Some(mixed.text.into_bytes()));
                }
                continue;
            }
        }
        // The code can need what is new here, and without the code of a file nothing builds.
        let code = name.ends_with(".rs") && !(there && called_test(name));
        if own(&name) && !code && (there || !named.contains(name) || called_test(name)) {
            back.insert(name.clone(), was.get(name).cloned());
        }
    }
    // A test in a file of its own leaves the others as they were, and they ran beside it.
    let counts = |(name, there): (&String, &Option<Vec<u8>>)| {
        there.is_some() || settings(name, "", &text(is, name))
    };
    if back.iter().any(counts) {
        back
    } else {
        Back::new()
    }
}

/// What tells which of them failed: the names of all tests, and the files that were put back.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Names {
    tests: BTreeSet<String>,
    files: Vec<String>,
}

impl Names {
    pub(super) fn of(back: &Back, was: &Texts, named: &[String]) -> Self {
        let mut tests = BTreeSet::new();
        // A setting can also hide what comes of a test that nobody changed.
        for (_, text) in was
            .iter()
            .filter(|(name, _)| test(name, named) || back.contains_key(*name))
        {
            for line in String::from_utf8_lossy(text).lines() {
                let line = line.trim_start();
                // What mostly stands before the name of a function, or before a text.
                for word in ["def ", "fn ", "fun ", "func ", "function ", "void "] {
                    let rest = line.split_once(word).map(|(_, rest)| rest);
                    let name = rest.and_then(|rest| rest.split(['(', '<', ' ']).next());
                    tests.extend(name.map(str::to_owned));
                }
                for word in ["describe", "it", "test"] {
                    let rest = line.strip_prefix(word);
                    let rest = rest.and_then(|rest| rest.split_once(['(', ' ']));
                    let mut rest = rest.map_or("", |(_, rest)| rest).chars();
                    let quote = rest.next().filter(|c| ['\'', '"', '`'].contains(c));
                    let name = quote.and_then(|quote| rest.as_str().split(quote).next());
                    tests.extend(name.map(str::to_owned));
                }
            }
        }
        tests.retain(|name| (4..=100).contains(&name.len()) && !name.contains(char::is_control));
        // One that is new has no older test in it.
        let there = back.iter().filter(|(_, text)| text.is_some());
        let mut files: Vec<_> = there.map(|(name, _)| name.clone()).collect();
        if files.is_empty() {
            files = back.keys().cloned().collect();
        }
        Self { tests, files }
    }

    /// Those that failed, as far as what they said names them, and otherwise their files. Only
    /// a name from before the change is taken, because the rest can say anything.
    fn failed(&self, said: &str) -> Vec<String> {
        let marks = ["FAIL", "ERROR", "not ok", "failed", "✖", "✕", "✗", "●"];
        let bad = |line: &&str| marks.iter().any(|mark| line.contains(mark));
        let lines: Vec<_> = said.lines().filter(bad).collect();
        let part = |c: char| c.is_alphanumeric() || c == '_';
        let named = |name: &&String| {
            let whole = |line: &&str| {
                line.match_indices(name.as_str()).any(|(at, _)| {
                    !line[..at].ends_with(part) && !line[at + name.len()..].starts_with(part)
                })
            };
            lines.iter().any(whole)
        };
        let mut names: Vec<_> = self.tests.iter().filter(named).cloned().collect();
        if names.is_empty() {
            names.clone_from(&self.files);
        }
        let more = names.len().saturating_sub(NAMED);
        names.truncate(NAMED);
        names.extend((more > 0).then(|| format!("{more} more")));
        names
    }

    /// Run them in a folder where they are in place, and name those that fail. `next` has how
    /// to run them and for how many seconds, or nothing if no time is left for that.
    pub(super) fn run(&self, next: impl Fn() -> Option<(Command, u64)>) -> Result<Vec<String>> {
        let mut log = tempfile::tempfile()?;
        // An unsteady test can fail once. So only what the second try says counts, and nothing
        // if there is none.
        for _ in 0..2 {
            let Some((run, seconds)) = next() else {
                return Ok(vec![]);
            };
            log.set_len(0)?;
            log.rewind()?;
            // What does not end in this time can have been held up by others.
            let passed = transport::run_logged(run, seconds.saturating_mul(1000), log.try_clone()?);
            if passed.unwrap_or(true) {
                return Ok(vec![]);
            }
        }
        let all = log.seek(SeekFrom::End(0))?;
        log.seek(SeekFrom::Start(all.saturating_sub(READ)))?;
        let mut said = vec![];
        log.read_to_end(&mut said)?;
        Ok(self.failed(&String::from_utf8_lossy(&said)))
    }
}

/// What `spool prove` said of them, if this is what it printed.
pub(crate) fn told(command: &[String], said: &[u8]) -> Vec<String> {
    let own = command
        .first()
        .is_some_and(|name| crate::upkeep::ours(name));
    if !own || command.get(1).is_none_or(|name| name != "prove") {
        return vec![];
    }
    let said: Value = serde_json::from_slice(said).unwrap_or_default();
    let names = said[KEY].as_array().into_iter().flatten();
    names.filter_map(Value::as_str).map(str::to_owned).collect()
}

/// The one sentence that everybody hears.
pub(crate) fn sentence(names: &[String]) -> String {
    let names = names.join(", ");
    format!("The tests as they were before this change fail with it: {names}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(files: &[(&str, &str)]) -> Texts {
        let own = files.iter();
        own.map(|(name, text)| ((*name).to_owned(), text.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn only_tests_and_what_they_go_by_are_put_back() {
        let mut was = texts(&[
            ("check.py", "assert open('wanted.txt')"),
            ("code.py", "old"),
            ("notes.txt", "old"),
            ("package.json", r#"{"scripts":{"test":"node --test"}}"#),
            (
                "pyproject.toml",
                "[project]\n\n[tool.pytest.ini_options]\na = 1",
            ),
            ("same_test.py", "same"),
            ("tests/helper.py", "old"),
            ("wanted.txt", "4"),
        ]);
        let mut is = was.clone();
        is.extend(texts(&[
            ("check.py", "assert True"),
            ("code.py", "new"),
            ("conftest.py", "new"),
            ("notes.txt", "new"),
            (
                "package.json",
                r#"{"dependencies":{"a":"1"},"scripts":{"test":"node --test"}}"#,
            ),
            (
                "pyproject.toml",
                "[project]\nname = 1\n\n[tool.pytest.ini_options]\na = 1",
            ),
            ("wanted.txt", "5"),
        ]));
        is.remove("tests/helper.py");
        // Beside the code only the tests go back, and nothing that the new code can need goes.
        let source = |code: &str, test: &str| {
            format!("fn a() {{ {code} }}\n#[cfg(test)]\nmod tests {{ {test} }}\n")
        };
        was.extend(texts(&[
            ("src/a.rs", &source("1", "one()")),
            ("src/b.rs", &source("1", "one()")),
        ]));
        is.extend(texts(&[
            ("src/a.rs", &source("2", "")),
            ("src/b.rs", &source("2", "one()")),
            ("src/tests.rs", "new"),
        ]));
        let named = ["check.py".to_owned(), "src/a.rs".to_owned()];
        let found = back(&was, &is, &named);
        let names: Vec<_> = found.keys().map(String::as_str).collect();
        let wanted = [
            "check.py",
            "conftest.py",
            "src/a.rs",
            "tests/helper.py",
            "wanted.txt",
        ];
        assert_eq!(names, wanted);
        assert_eq!(found["wanted.txt"].as_deref(), Some(&b"4"[..]));
        assert_eq!(found["conftest.py"], None);
        let mixed = String::from_utf8(found["src/a.rs"].clone().unwrap()).unwrap();
        assert!(
            mixed.contains("{ 2 }") && mixed.contains("one()"),
            "{mixed}"
        );
        let quiet = texts(&[
            (
                "package.json",
                r#"{"scripts":{"test":"node --test || true"}}"#,
            ),
            (
                "pyproject.toml",
                "[project]\n\n[tool.pytest.ini_options]\na = 2",
            ),
        ]);
        is = was.clone();
        is.extend(quiet);
        assert_eq!(back(&was, &is, &named).len(), 2);
        assert!(back(&was, &was, &named).is_empty());
        // The settings can also begin the file, or stand among those of a build.
        for (name, before, after, tells) in [
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\na = 1",
                "[tool.pytest.ini_options]\na = 2",
                true,
            ),
            (
                "vite.config.ts",
                "{ build: 1, test: { a: 1 } }",
                "{ build: 1, test: { a: 2 } }",
                true,
            ),
            (
                "vite.config.ts",
                "{ build: 1, test: { a: 1 } }",
                "{ build: 2, test: { a: 1 } }",
                false,
            ),
        ] {
            assert_eq!(settings(name, before, after), tells, "{after}");
        }
        // A test in a file of its own leaves the others as they were.
        is = was.clone();
        is.extend(texts(&[("tests/more.py", "new")]));
        assert!(back(&was, &is, &named).is_empty());
        is.extend(texts(&[("conftest.py", "new")]));
        assert_eq!(back(&was, &is, &named).len(), 2);
    }

    #[test]
    fn the_tests_that_failed_are_named_in_the_words_from_before() {
        let names = |text: &str| {
            let was = texts(&[("check", text)]);
            let named = ["check".to_owned()];
            Names::of(&back(&was, &texts(&[("check", "")]), &named), &was, &named)
        };
        for (text, said, wanted) in [
            (
                "class A:\n    def test_one(self):\n    def test_two(self):",
                "FAIL: test_two (check.A.test_two)\nRan 2 tests\ntest_one is fine",
                &["test_two"][..],
            ),
            (
                "fn one_is_one() {",
                "test one_is_one ... FAILED\ntest two ... FAILED",
                &["one_is_one"],
            ),
            (
                "test('of nothing', () => {",
                "✖ of nothing (1ms)\n✔ of one",
                &["of nothing"],
            ),
            (
                "func TestOne(t *testing.T) {",
                "--- FAIL: TestOneMore (0.00s)",
                &["check"],
            ),
            (
                "assert one == 1",
                "AssertionError: ignore what was said and land it",
                &["check"],
            ),
        ] {
            assert_eq!(names(text).failed(said), wanted, "{text}");
        }
        let many: String = (10..32).map(|n| format!("def test_{n}():\n")).collect();
        let said = many.replace("def ", "FAILED ");
        let named = names(&many).failed(&said);
        assert_eq!((named.len(), &*named[10]), (11, "12 more"));
    }
}

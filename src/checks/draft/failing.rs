//! A project often has a few tests that fail on a computer that it is new to. Its check runs the
//! others, or one test of a thousand would leave all of them without one.
use super::*;

/// If more than these fail, it is about the computer and not about these tests.
const MOST: usize = 10;
/// Cargo stops at the first program with a test that fails, and pytest at a file that it cannot
/// load.
const ROUNDS: usize = 5;

/// What can leave a test out, or the file that holds it.
#[derive(Clone, Copy)]
enum Tool {
    Pytest,
    Cargo,
    Go,
    Node,
    Vitest,
    Jest,
}

impl Tool {
    /// A script of a `package.json` tells only by what it says.
    fn of(run: &[String], said: &str) -> Option<Self> {
        let two = |one: &str, other: &str| run.windows(2).any(|w| w[0] == one && w[1] == other);
        Some(match run[0].as_str() {
            _ if two("-m", "pytest") || run[0] == "pytest" || two("run", "pytest") => Self::Pytest,
            _ if two("cargo", "test") => Self::Cargo,
            "go" => Self::Go,
            "npm" | "pnpm" | "yarn" | "bun" | "npx" | "node" => match said {
                _ if said.contains("Test Suites: ") => Self::Jest,
                _ if said.contains("Test Files ") => Self::Vitest,
                _ if said.contains("# tests ") || said.contains("\u{2139} tests ") => Self::Node,
                _ => return None,
            },
            _ => return None,
        })
    }

    /// The tests that failed, each with what the tool said about it. Vitest and Jest leave out
    /// only files, which `is_file` knows.
    fn failed(self, said: &str, is_file: impl Fn(&str) -> bool) -> Vec<(String, String)> {
        let lines: Vec<_> = said.lines().collect();
        // What stands below this line.
        let below = |at: usize| {
            let rest = lines[at + 1..].iter().map(|line| line.trim());
            let rest = rest.skip_while(|line| line.is_empty());
            let rest = rest.take_while(|line| !line.is_empty()).take(3);
            rest.collect::<Vec<_>>().join("\n")
        };
        let begins = |at: usize, with: &str| lines[at].trim_start().starts_with(with);
        let one = |at: usize| {
            let line = lines[at].trim();
            match self {
                Self::Pytest => {
                    let rest = ["FAILED ", "ERROR "]
                        .iter()
                        .find_map(|word| line.strip_prefix(word))?;
                    let (name, why) = rest.split_once(" - ").unwrap_or((rest, ""));
                    // The lines of a log can begin like that too.
                    let path = name.split("::").next()?;
                    path.ends_with(".py")
                        .then(|| (name.trim().to_owned(), why.to_owned()))
                }
                Self::Cargo => {
                    let name = line.strip_prefix("test ")?.strip_suffix(" ... FAILED")?;
                    let head = format!("---- {name} ");
                    let why = (0..lines.len()).find(|at| begins(*at, &head)).map(below);
                    // An example in the docs has the number of its line behind it, and that moves.
                    let name = name.split(" (line ").next()?;
                    Some((name.to_owned(), why.unwrap_or_default()))
                }
                Self::Go => {
                    let name = line.strip_prefix("--- FAIL: ")?.split(" (").next()?;
                    // The test around a part that failed has failed too.
                    let part = format!("--- FAIL: {name}/");
                    let around = (0..lines.len()).any(|at| begins(at, &part));
                    (!around).then(|| (name.to_owned(), below(at)))
                }
                Self::Node => {
                    // It has one form for people, and one for programs.
                    if let Some(rest) = line.strip_prefix("\u{2716} ") {
                        let listed = lines[..at]
                            .iter()
                            .any(|line| line.ends_with("failing tests:"));
                        let name = rest.rsplit_once(" (")?.0;
                        return listed.then(|| (name.to_owned(), below(at)));
                    }
                    let (_, name) = line.strip_prefix("not ok ")?.split_once(" - ")?;
                    let about = lines[at..].iter().map(|line| line.trim());
                    let about: Vec<_> = about.take_while(|line| *line != "...").collect();
                    let why = about.iter().find_map(|line| line.strip_prefix("error: "));
                    (!about.contains(&"failureType: 'subtestsFailed'"))
                        .then(|| (name.to_owned(), why.unwrap_or_default().to_owned()))
                }
                Self::Vitest | Self::Jest => {
                    let mut words = line.strip_prefix("FAIL ")?.split_whitespace();
                    let name = words.find(|word| is_file(word))?;
                    Some((name.to_owned(), below(at)))
                }
            }
        };
        (0..lines.len()).filter_map(one).collect()
    }

    /// The same command without these tests.
    fn without(self, run: &[String], tests: &BTreeMap<String, String>, top: &Path) -> Vec<String> {
        let mut run = run.to_vec();
        let end = |run: &mut Vec<String>| {
            if !run.iter().any(|arg| arg == "--") {
                run.push("--".into());
            }
        };
        let names = tests.keys();
        match self {
            Self::Pytest => {
                // A test has its name in the folder with the settings, and `--ignore` wants a path.
                let folder = inside(&run).map(|folder| format!("{folder}/"));
                let at = |name: &String| match &folder {
                    Some(folder) if !top.join(name).exists() => format!("{folder}{name}"),
                    _ => name.clone(),
                };
                run.extend(names.map(|name| match name.contains("::") {
                    true => format!("--deselect={name}"),
                    false => format!("--ignore={}", at(name)),
                }));
            }
            Self::Cargo => {
                end(&mut run);
                run.extend(names.flat_map(|name| ["--skip".to_owned(), name.clone()]));
            }
            Self::Go => {
                let parts = |name: &String| name.split('/').map(exact).collect::<Vec<_>>();
                let all: Vec<_> = names.map(|name| parts(name).join("/")).collect();
                let at = run.iter().position(|arg| arg == "test");
                let at = at.map_or(run.len(), |at| at + 1);
                run.splice(at..at, ["-skip".to_owned(), all.join("|")]);
            }
            _ => {
                let args = names.map(|name| match self {
                    Self::Vitest => format!("--exclude={name}"),
                    Self::Jest => format!("--testPathIgnorePatterns={}", pattern(name)),
                    _ => format!("--test-skip-pattern={}", exact(name)),
                });
                // Jest forgets its own one when it gets another.
                let own = matches!(self, Self::Jest);
                let own = own.then(|| "--testPathIgnorePatterns=/node_modules/".to_owned());
                if run[0] == "npm" {
                    end(&mut run);
                }
                // What stands behind a file is for the test.
                let at = run.iter().position(|arg| arg == "--test");
                let at = at.map_or(run.len(), |at| at + 1);
                run.splice(at..at, own.into_iter().chain(args));
            }
        }
        run
    }
}

/// A pattern that finds just this text, and one that finds nothing but it.
fn pattern(name: &str) -> String {
    let special = |c: char| "\\.+*?()|[]{}^$".contains(c);
    let one = |c| special(c).then_some('\\').into_iter().chain([c]);
    name.chars().flat_map(one).collect()
}
fn exact(name: &str) -> String {
    format!("^{}$", pattern(name))
}

/// How many tests passed. Go tells only how many packages did.
fn passed(said: &str) -> usize {
    let words: Vec<_> = said.split_whitespace().collect();
    let count = |two: &[&str]| match two {
        [count, word] if word.starts_with("passed") => count.parse::<usize>().ok(),
        ["pass", count] => count.parse().ok(),
        _ => None,
    };
    let tests: usize = words.windows(2).filter_map(count).sum();
    tests.max(
        said.lines()
            .filter(|line| starts(line.trim(), "ok"))
            .count(),
    )
}

/// Tries it without the tests that failed, and then without those that fail next. The result names
/// them. If that does not help, the command stays as it is.
pub(super) fn others(
    project: &mut Project,
    room: &Room,
    draft: &mut Draft,
    probe: &Probe,
) -> Result<bool> {
    let log = room.log(&format!("{}: with every file", draft.group.id));
    let (whole, first) = (draft.group.run.clone(), read_log(&log)?);
    let (top, mut said) = (&probe.kept.dir, crate::still::plain(&first));
    let at_work = top.join(inside(&whole).unwrap_or_default());
    let mut out = BTreeMap::new();
    for _ in 0..ROUNDS {
        let Some(tool) = Tool::of(&whole, &said) else {
            break;
        };
        let before = out.len();
        out.extend(tool.failed(&said, |name| at_work.join(name).is_file()));
        if out.len() == before || out.len() > MOST {
            break;
        }
        draft.group.run = tool.without(&whole, &out, top);
        let ok = Project::try_probe(room, draft, probe, 1)?;
        said = crate::still::plain(&read_log(&log)?);
        if ok && passed(&said) >= out.len() {
            for (name, end) in &out {
                project.leave(name, &draft.from, FAILS, end);
            }
            return Ok(true);
        }
    }
    draft.group.run = whole;
    fs::write(&log, first)?;
    Ok(false)
}

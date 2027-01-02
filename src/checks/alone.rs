//! The command of a check, for some of its tests alone. What works on one part of a project
//! needs the answer for that part, and soon.
use super::{
    draft::{NOT_YET, argv, for_pytest, in_folder, inside, language, one_of},
    *,
};

/// What runs tests, and the ending of the files that it takes by name.
const TOOLS: &[(&str, &str)] = &[
    ("cargo test", "rs"),
    ("cargo nextest run", "rs"),
    ("go test", "go"),
    ("pytest", "py"),
    ("unittest", "py"),
    ("node --test", "js"),
    ("bun test", "js"),
    ("vitest run", "js"),
    ("jest", "js"),
    ("mocha", "js"),
    ("rspec", "rb"),
    ("phpunit", "php"),
    ("pest", "php"),
    ("mvn test", "java"),
    ("mvnw test", "java"),
    ("gradle test", "java"),
    ("gradlew test", "java"),
    ("sbt test", "scala"),
    ("dotnet test", "cs"),
    ("swift test", "swift"),
    ("mix test", "exs"),
    ("prove", "t"),
    ("rake test", "rb"),
    ("deno test", "ts"),
    ("deno task test", "ts"),
    ("dart test", "dart"),
    ("flutter test", "dart"),
];
/// What a cargo command takes along beside the named tests.
const ALL: &str = "--all-targets --tests --lib --bins --examples --benches --workspace --all";
/// How a script at the top of a workspace runs that of each package.
const EACH: &str = "--workspaces -ws workspaces -r --recursive";
/// Words of a command that runs tests in some other way.
const TESTS: &str = "test tests spec specs verify";

/// Where the last word of this tool stands, if the command starts it. An option with a folder,
/// as in `go -C tools test`, can stand between its words.
fn after(run: &[String], tool: &str) -> Option<usize> {
    let mut words = tool.split(' ').peekable();
    for (at, word) in run.iter().enumerate() {
        let word = word.rsplit('/').next().unwrap_or(word);
        if words.peek() == Some(&word) {
            words.next();
            if words.peek().is_none() {
                return Some(at);
            }
        }
    }
    None
}

/// Whether this argument already stands for the test, as its folder or a pattern.
fn covers(arg: &str, test: &str) -> bool {
    let arg = arg.trim_start_matches("./").trim_end_matches('/');
    let below = test
        .strip_prefix(arg)
        .is_some_and(|rest| rest.starts_with('/'));
    !arg.is_empty() && (below || matches(arg.as_bytes(), test.as_bytes()))
}

/// The package of a source in Rust, and what makes cargo run only the tests in there.
fn module(path: &str) -> Option<(&str, Vec<String>)> {
    let (package, rest) = match path.strip_prefix("src/") {
        Some(rest) => ("", rest),
        None => path.split_once("/src/")?,
    };
    let rest = rest.strip_suffix(".rs")?;
    Some(match rest.strip_prefix("bin/") {
        Some(name) => (
            package,
            vec!["--bin".into(), name.split('/').next()?.to_owned()],
        ),
        // Those at the top have no name of their own, so all of them run.
        None if one_of(rest, "lib main") => (package, vec![]),
        None => {
            let rest = rest.strip_suffix("/mod").unwrap_or(rest);
            (package, vec![format!("{}::", rest.replace('/', "::"))])
        }
    })
}

/// Whether another file gives this one the name of its module, as `#[path = "a_test.rs"]` does. The
/// name of the file finds no test then, and Cargo takes that for a success.
fn renamed(test: &str, top: &Path) -> bool {
    let names = |at: &Path| {
        let from = Path::new(test).strip_prefix(at).ok()?;
        let wanted = format!("\"{}\"", from.display());
        let mut beside = fs::read_dir(top.join(at)).ok()?.flatten();
        let says = |path: &Path| fs::read_to_string(path).is_ok_and(|text| text.contains(&wanted));
        Some(
            beside.any(|item| {
                item.path().extension().is_some_and(|e| e == "rs") && says(&item.path())
            }),
        )
    };
    let above = Path::new(test).ancestors().skip(1);
    above.filter_map(names).any(|named| named)
}

/// The class that a file is named after, if it holds that. These tools ask for a class and not for
/// a file.
fn class<'a>(path: &'a str, folder: &Path) -> Option<&'a str> {
    let name = path.rsplit('/').next()?.rsplit_once('.')?.0;
    let text = fs::read_to_string(folder.join(path)).ok()?;
    let mut words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
    words.any(|word| word == name).then_some(name)
}

/// The part of a project in Java that a file belongs to. Its code lies in `src` of that part.
fn part(path: &str) -> Option<&str> {
    match path.strip_prefix("src/") {
        Some(_) => Some(""),
        None => Some(path.split_once("/src/")?.0),
    }
}

/// Whether this argument names tests, as a file, a folder or a pattern.
fn names_tests(arg: &str) -> bool {
    let path = !arg.starts_with('-') && arg.contains(['/', '.']);
    path && ["test", "spec"].iter().any(|name| arg.contains(name))
}

/// Whether the tests that a command names, if it names any, include all of these.
fn meant(run: &[String], tests: &[String]) -> bool {
    let named: Vec<_> = run.iter().filter(|arg| names_tests(arg)).collect();
    let has = |test: &String| named.iter().any(|arg| covers(arg, test));
    named.is_empty() || tests.iter().all(has)
}

/// Python's `discover` finds no test outside the folder that it starts in.
fn finds(run: &[String], test: &str) -> bool {
    let Some(at) = run.iter().position(|arg| arg == "discover") else {
        return true;
    };
    let rest = &run[at + 1..];
    let named = rest.iter().position(|a| one_of(a, "-s --start-directory"));
    let from = rest.get(named.map_or(0, |at| at + 1));
    let from = from.filter(|from| !from.starts_with('-'));
    from.is_none_or(|from| from == "." || Path::new(test).starts_with(from))
}

/// The commands that run only these tests, if this check can do so.
fn narrow(group: &Group, tests: &[&str], repo: &Path) -> Option<Vec<Vec<String>>> {
    if let Some(each) = &group.each {
        let one = |test: &&str| {
            let name = varying(each, test)?;
            Some(group.run.iter().map(|a| a.replace(NAME, name)).collect())
        };
        return tests.iter().map(one).collect();
    }
    // Once there is a test, it has to run.
    let run = match &*group.run {
        [_, flag, script] if flag == "-c" => script.strip_suffix(NOT_YET).map(argv),
        _ => None,
    };
    let run = &run.unwrap_or_else(|| group.run.clone());
    // A tool sees the names from the folder that it works in. Pytest takes only its settings
    // from there.
    let settings = after(run, "pytest").filter(|at| run[*at..].iter().any(|arg| arg == "-c"));
    let folder = inside(run).filter(|_| settings.is_none());
    let folder = folder.map(|folder| format!("{folder}/"));
    let local = |test: &&str| {
        test.strip_prefix(folder.as_deref().unwrap_or(""))
            .map(str::to_owned)
    };
    let local: Vec<_> = tests.iter().map(local).collect::<Option<_>>()?;
    let kind = language(tests[0])?;
    let fits = |ending: &str| one_of(ending, kind);
    let tool = |run: &[String]| {
        let mut all = TOOLS.iter().filter(|(_, ending)| fits(ending));
        all.find_map(|(tool, _)| Some((*tool, after(run, tool)?)))
    };
    let Some((tool, at)) = tool(run) else {
        return script(run, repo, folder.as_deref(), &local, |run| {
            tool(run).is_some()
        })
        .map(|run| vec![run]);
    };
    let (head, tail) = run.split_at(at + 1);
    let at_work = repo.join(folder.as_deref().unwrap_or(""));
    let (mut head, mut tail) = (head.to_vec(), tail.to_vec());
    if let Some(at) = tail
        .iter()
        .position(|arg| arg == "-c" && settings.is_some())
    {
        head.extend(tail.drain(at..(at + 2).min(tail.len())));
    }
    let head = &head[..];
    Some(match tool {
        "cargo test" | "cargo nextest run" => {
            tail.retain(|arg| !one_of(arg, ALL));
            let named = run
                .iter()
                .any(|arg| one_of(arg, "--manifest-path -p --package"));
            let begins = |at: &str| at.is_empty() || at_work.join(at).join("Cargo.toml").is_file();
            // Cargo takes the name of one module, and looks for it in every program. So each
            // module has a command of its own, and the programs in `tests` share one.
            let mut runs: Vec<(&str, Vec<String>)> = vec![];
            for test in &local {
                let (at, name) = test.strip_suffix(".rs")?.rsplit_once('/')?;
                // Only what lies right in `tests` is a program of its own, and what is in a
                // folder below helps it. A source holds its tests in the module of its name.
                let (package, more) = match at.strip_suffix("tests").filter(|at| begins(at)) {
                    Some(package) => (package, vec!["--test".into(), name.to_owned()]),
                    None if renamed(test, &at_work) => return None,
                    None => module(test)?,
                };
                let package = package.trim_end_matches('/');
                let program = |all: &[String]| all.first().is_some_and(|arg| arg == "--test");
                let like = runs.iter_mut().find(|(of, all)| {
                    *of == package && (*all == more || program(all) && program(&more))
                });
                match like {
                    Some((_, all)) if *all != more => all.extend(more),
                    Some(_) => {}
                    None => runs.push((package, more)),
                }
            }
            let one = |(package, more): (&str, Vec<String>)| {
                let manifest = match package.is_empty() || named {
                    true => vec![],
                    false => vec!["--manifest-path".into(), format!("{package}/Cargo.toml")],
                };
                [head, &manifest, &more, &tail].concat()
            };
            runs.into_iter().map(one).collect()
        }
        "go test" => {
            let place = |test: &String| match test.rsplit_once('/') {
                Some((at, _)) => format!("./{at}"),
                None => ".".into(),
            };
            tail.retain(|arg| !arg.contains("...") && !arg.starts_with('.'));
            let places: BTreeSet<_> = local.iter().map(place).collect();
            vec![[head, &tail, &places.into_iter().collect::<Vec<_>>()].concat()]
        }
        "mvn test" | "mvnw test" => {
            let names: Vec<_> = local
                .iter()
                .map(|test| class(test, &at_work))
                .collect::<Option<_>>()?;
            let parts: BTreeSet<_> = local.iter().map(|test| part(test)).collect::<Option<_>>()?;
            let mut more = vec![format!("-Dtest={}", names.join(","))];
            if parts.iter().any(|part| !part.is_empty()) {
                // The parts that it is built from have no such test.
                more.push("-Dsurefire.failIfNoSpecifiedTests=false".into());
                more.extend(["-pl".into(), Vec::from_iter(parts).join(","), "-am".into()]);
            }
            vec![[head, &more, &tail].concat()]
        }
        "gradle test" | "gradlew test" => {
            let mut names = BTreeMap::<String, Vec<String>>::new();
            for test in &local {
                let (part, name) = (part(test)?, class(test, &at_work)?);
                // Elsewhere the name of a part need not be that of its folder.
                let begins = |file: &str| at_work.join(part).join(file).is_file();
                if !begins("build.gradle") && !begins("build.gradle.kts") {
                    return None;
                }
                let task = format!(":{part}:test").replace('/', ":").replace("::", ":");
                let names = names.entry(task).or_default();
                names.extend(["--tests".into(), name.to_owned()]);
            }
            let names = names
                .into_iter()
                .flat_map(|(task, names)| [vec![task], names].concat());
            vec![[&head[..at], &Vec::from_iter(names), &tail].concat()]
        }
        "sbt test" | "dotnet test" | "swift test" => {
            let names = local.iter().map(|test| class(test, &at_work));
            let names: Vec<_> = names.collect::<Option<_>>()?;
            let (head, more) = match tool {
                "sbt test" => (&head[..at], vec![format!("testOnly *{}", names.join(" *"))]),
                "dotnet test" => {
                    let names = names
                        .iter()
                        .map(|name| format!("FullyQualifiedName~{name}"));
                    (
                        head,
                        vec!["--filter".into(), Vec::from_iter(names).join("|")],
                    )
                }
                _ => {
                    let names = names
                        .iter()
                        .flat_map(|name| ["--filter".into(), (*name).to_owned()]);
                    (head, names.collect())
                }
            };
            vec![[head, &more, &tail].concat()]
        }
        "rake test" => {
            let one = |test| [head, &[format!("TEST={test}")], &tail].concat();
            local.iter().map(one).collect()
        }
        _ => {
            let text = |test: &&str| fs::read_to_string(repo.join(test)).unwrap_or_default();
            if tool == "unittest" && tests.iter().any(|test| for_pytest(&text(test))) {
                return None;
            }
            if tail.first().is_some_and(|arg| arg == "discover") {
                if !local.iter().all(|test| finds(&tail, test)) {
                    return None;
                }
                // It makes a difference where a test is found from, so that stays.
                if let Some(at) = tail.iter().position(|a| one_of(a, "-p --pattern")) {
                    tail.drain(at..(at + 2).min(tail.len()));
                }
                let name = |test: &String| test.rsplit('/').next().map(str::to_owned);
                let one = |test| [head, &tail, &["-p".into(), name(test)?]].concat().into();
                return local.iter().map(one).collect();
            }
            if !meant(&tail, &local) {
                return None;
            }
            tail.retain(|arg| !names_tests(arg) && !local.iter().any(|test| covers(arg, test)));
            vec![[head, &tail, &local].concat()]
        }
    })
}

/// `npm test` and the like with the names of these tests, if the script is such a tool and
/// nothing else. At the top of a workspace, that of the package they belong to can be one.
fn script(
    run: &[String],
    repo: &Path,
    folder: Option<&str>,
    tests: &[String],
    is_tool: impl Fn(&[String]) -> bool,
) -> Option<Vec<String>> {
    let program = run.first()?.as_str();
    if !one_of(program, "npm pnpm yarn bun") {
        return None;
    }
    // Behind it can stand what the tool is to leave out.
    let own = run.iter().rposition(|arg| !arg.starts_with('-'))?;
    let (run, rest) = run.split_at(own + 1);
    let name = &run[own];
    let says = |at: &str| {
        let at = repo.join(folder.unwrap_or("")).join(at);
        let text = fs::read_to_string(at.join("package.json")).ok()?;
        let package: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        package["scripts"][name.as_str()]
            .as_str()
            .map(str::to_owned)
    };
    let plain = |script: &str| {
        !script.contains(['&', '|', ';', '$', '`', '"', '\'']) && is_tool(&argv(script))
    };
    // The others hand on all that follows.
    let more = (program == "npm" && rest.is_empty()).then(|| "--".to_owned());
    let more = more.into_iter().chain(rest.iter().cloned());
    let top = says("")?;
    if plain(&top) {
        return Some(
            run.iter()
                .cloned()
                .chain(more)
                .chain(tests.to_vec())
                .collect(),
        );
    }
    if folder.is_some() || !argv(&top).iter().any(|word| one_of(word, EACH)) {
        return None;
    }
    let mut above = Path::new(&tests[0]).ancestors().skip(1);
    let package = above.find(|at| repo.join(at).join("package.json").is_file())?;
    let package = package.to_str().filter(|at| !at.is_empty())?;
    let own = |test: &String| Some(test.strip_prefix(package)?.strip_prefix('/')?.to_owned());
    let own: Vec<_> = tests.iter().map(own).collect::<Option<_>>()?;
    plain(&says(package)?).then_some(())?;
    let start = [program, in_folder(program), package, "run", name];
    let start = start.into_iter().map(str::to_owned);
    Some(start.chain(more).chain(own).collect())
}

/// The commands that run these test files of the project, as few others with them as the tool
/// allows. What installs packages goes before them. They come from its `checks.json`.
pub(crate) fn alone(plan: &Plan, tests: &[&str], repo: &Path) -> Option<Vec<Vec<String>>> {
    let named = |test: &&str| ((*test).to_owned(), (String::new(), String::new()));
    let files: Files = tests.iter().map(named).collect();
    // Of the checks for each package only that of the package with these tests.
    let own = |g: &Group| g.of(tests[0]).unwrap_or_else(|| g.clone());
    let groups: Vec<_> = plan.groups.iter().filter(|g| g.here()).map(own).collect();
    let groups = groups
        .iter()
        .filter(|g| select(&files, &g.needs).len() == files.len());
    let groups: Vec<_> = groups.collect();
    let found = groups
        .iter()
        .find_map(|g| Some((*g, narrow(g, tests, repo)?)));
    // Otherwise all of a check runs: one that starts such a tool in a shell, or one that says
    // that it tests and starts none of another language.
    let words = |g: &Group| -> Vec<String> {
        let line = g.run.join(" ");
        let cut = [' ', '\'', '"', '(', ')'];
        line.split(cut).map(str::to_owned).collect()
    };
    let kind = language(tests[0]).unwrap_or_default();
    let starts = |run: &[String], own: bool| {
        let mut tools = TOOLS.iter().filter(|(_, end)| !own || one_of(end, kind));
        tools.any(|(tool, _)| after(run, tool).is_some())
    };
    let says = |run: &[String]| {
        // A path names a folder with tests, and not what is done there.
        let words = run.iter().filter(|word| !word.contains('/'));
        let mut words = words.flat_map(|word| word.split(|c: char| !c.is_alphanumeric()));
        words.any(|word| one_of(word, TESTS)) || run.join(" ").starts_with("gradle check")
    };
    let first = |fits: &dyn Fn(&[String]) -> bool| {
        let mut all = groups.iter().filter(|g| g.each.is_none());
        all.find(|g| {
            let run = words(g);
            let folder = run.windows(2).find(|two| two[0] == "cd");
            let folder = folder.map_or(String::new(), |two| format!("{}/", two[1]));
            let local = tests.iter().map(|test| test.strip_prefix(&folder));
            let local = local
                .map(|test| test.map(str::to_owned))
                .collect::<Option<Vec<_>>>();
            let own = |local: Vec<String>| {
                meant(&run, &local) && local.iter().all(|test| finds(&run, test))
            };
            local.is_some_and(own) && fits(&run)
        })
    };
    let found = found.or_else(|| {
        let group = first(&|run| starts(run, true));
        let group = group.or_else(|| first(&|run| says(run) && !starts(run, false)))?;
        Some((*group, vec![group.run.clone()]))
    });
    found.map(|(group, mut runs)| {
        // Its build can be that of another check. Cargo and Go make one by themselves.
        let other = |id: &String| plan.groups.iter().find(|g| g.id == *id);
        let first = group.from.as_ref().and_then(other).unwrap_or(group);
        if first
            .first
            .first()
            .is_some_and(|program| !one_of(program, "cargo go"))
        {
            runs.insert(0, first.first.clone());
        }
        runs
    })
}

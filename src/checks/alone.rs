//! The command of a check, for some of its tests alone. What works on one part of a project
//! needs the answer for that part, and soon.
use super::{
    draft::{argv, for_pytest, inside, language, one_of, starts},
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
];
/// What a cargo command takes along beside the named tests.
const ALL: &str = "--all-targets --tests --lib --bins --examples --benches";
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

/// The commands that run only these tests, if this check can do so.
fn narrow(group: &Group, tests: &[&str], repo: &Path) -> Option<Vec<Vec<String>>> {
    if let Some(each) = &group.each {
        let one = |test: &&str| {
            let name = varying(each, test)?;
            Some(group.run.iter().map(|a| a.replace(NAME, name)).collect())
        };
        return tests.iter().map(one).collect();
    }
    let run = &group.run;
    // A tool sees the names from the folder that it works in.
    let folder = inside(run).map(|folder| format!("{folder}/"));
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
        return script(run, repo, folder.as_deref(), |run| tool(run).is_some())
            .map(|to| vec![[to, local].concat()]);
    };
    let (head, tail) = run.split_at(at + 1);
    let mut tail = tail.to_vec();
    Some(match tool {
        "cargo test" | "cargo nextest run" => {
            tail.retain(|arg| !one_of(arg, ALL));
            let mut names = vec![];
            for test in &local {
                // Only these are programs of their own. What is in a folder below helps them.
                let (at, name) = test.strip_suffix(".rs")?.rsplit_once('/')?;
                let package = at.strip_suffix("tests")?.trim_end_matches('/');
                let says = |arg: &String| one_of(arg, "--workspace --all --manifest-path -p");
                if !package.is_empty() && !run.iter().any(says) && names.is_empty() {
                    names.extend(["--manifest-path".into(), format!("{package}/Cargo.toml")]);
                }
                names.extend(["--test".into(), name.to_owned()]);
            }
            vec![[head, &names, &tail].concat()]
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
        _ => {
            let text = |test: &&str| fs::read_to_string(repo.join(test)).unwrap_or_default();
            if tool == "unittest" && tests.iter().any(|test| for_pytest(&text(test))) {
                return None;
            }
            if tail.first().is_some_and(|arg| arg == "discover") {
                // It makes a difference where a test is found from, so that stays.
                if let Some(at) = tail.iter().position(|a| one_of(a, "-p --pattern")) {
                    tail.drain(at..(at + 2).min(tail.len()));
                }
                let name = |test: &String| test.rsplit('/').next().map(str::to_owned);
                let one = |test| [head, &tail, &["-p".into(), name(test)?]].concat().into();
                return local.iter().map(one).collect();
            }
            tail.retain(|arg| !local.iter().any(|test| covers(arg, test)));
            vec![[head, &tail, &local].concat()]
        }
    })
}

/// `npm test` and the like, so that names can follow: if the script is such a tool and
/// nothing else.
fn script(
    run: &[String],
    repo: &Path,
    folder: Option<&str>,
    is_tool: impl Fn(&[String]) -> bool,
) -> Option<Vec<String>> {
    let program = run.first()?.as_str();
    if !one_of(program, "npm pnpm yarn bun") {
        return None;
    }
    let name = run.last().filter(|name| !name.starts_with('-'))?;
    let text = fs::read_to_string(repo.join(folder.unwrap_or("")).join("package.json")).ok()?;
    let package: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let script = package["scripts"][name.as_str()].as_str()?;
    (!script.contains(['&', '|', ';', '$', '`', '"', '\'']) && is_tool(&argv(script)))
        .then_some(())?;
    // The others hand on all that follows.
    let more = (program == "npm").then(|| "--".to_owned());
    Some(run.iter().cloned().chain(more).collect())
}

/// The commands that run these test files of the project, as few others with them as the tool
/// allows. What installs packages goes before them. They come from its `checks.json`.
pub(crate) fn alone(plan: &[u8], tests: &[&str], repo: &Path) -> Result<Option<Vec<Vec<String>>>> {
    let plan = Plan::parse(plan)?;
    let named = |test: &&str| ((*test).to_owned(), (String::new(), String::new()));
    let files: Files = tests.iter().map(named).collect();
    let groups = plan
        .groups
        .iter()
        .filter(|g| g.here() && select(&files, &g.needs).len() == files.len());
    let groups: Vec<_> = groups.collect();
    let whole = |g: &&&Group| {
        let line = g.run.join(" ");
        let mut words = line.split(|c: char| !c.is_alphanumeric());
        let known = TOOLS.iter().any(|(tool, _)| after(&g.run, tool).is_some());
        g.each.is_none()
            && !known
            && (words.any(|w| one_of(w, TESTS)) || starts(&line, "gradle check"))
    };
    let found = groups
        .iter()
        .find_map(|g| Some((*g, narrow(g, tests, repo)?)));
    let found = found.or_else(|| groups.iter().find(whole).map(|g| (*g, vec![g.run.clone()])));
    Ok(found.map(|(group, mut runs)| {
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
    }))
}

//! Write a first `checks.json` for a project that has none.
//!
//! What a project runs as a check stands in its manifests and workflows. What
//! each check reads is found by trying: it runs once with every file, and the
//! disk says which ones were opened. Then it has to pass with only those.
//! To start from few files and add what is missing would be shorter, but a test
//! whose file is not there is not missed by anybody.
use super::*;
use std::time::{Duration, SystemTime};

/// Every file but the plan itself, so that writing it makes no check run again.
const ALL: [&str; 2] = ["**", "!checks.json"];
/// Where tools look for a proxy, for certificates and for their own files.
const NET: [&str; 9] = [
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "NODE_EXTRA_CA_CERTS",
    "CARGO_HTTP_CAINFO",
    "CARGO_HOME",
    "RUSTUP_HOME",
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cargo,
    Node,
    Python,
    Go,
    Make,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Node => "npm",
            Self::Python => "python",
            Self::Go => "go",
            Self::Make => "make",
        }
    }
}

/// A command that the project uses as a check.
struct Found {
    kind: Kind,
    id: String,
    run: Vec<String>,
    fix: Vec<String>,
    /// Where it stands.
    from: String,
    /// It runs the project's tests, and not only a tool over its files.
    tests: bool,
}

/// Commands that did not become a check, and why.
#[derive(Serialize)]
struct Left {
    from: String,
    why: String,
    runs: Vec<String>,
    /// The end of what it said.
    #[serde(skip_serializing_if = "String::is_empty")]
    end: String,
}

struct Project<'a> {
    files: &'a Files,
    text: BTreeMap<&'a str, String>,
    found: Vec<Found>,
    left: Vec<Left>,
    /// How the project's own workflow gets its packages.
    install: Vec<String>,
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

/// The words of a command, or nothing when it takes a shell to read it.
fn words(line: &str) -> Option<Vec<String>> {
    let (mut out, mut word, mut quote) = (vec![], None::<String>, None);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some('"') | None, '$' | '`' | '\\') => return None,
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                word.get_or_insert_default();
                quote = Some(c);
            }
            (None, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '*' | '?' | '#') => return None,
            (None, _) if c.is_whitespace() => out.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    (quote.is_none() && !out.is_empty()).then_some(out)
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// What the steps of a workflow run, and whether in a folder of their own.
fn steps(text: &str) -> Vec<(String, bool)> {
    let lines: Vec<_> = text.lines().collect();
    let folder = |line: &str| {
        let line = line.trim_start().trim_start_matches("- ");
        let at = line.strip_prefix("working-directory:");
        at.is_some_and(|at| !matches!(at.trim(), "." | "./"))
    };
    let everywhere = (0..lines.len()).any(|i| {
        lines[i].trim() == "defaults:" && lines[i..].iter().take(4).any(|line| folder(line))
    });
    let mut out = vec![];
    for (i, line) in lines.iter().enumerate() {
        let key = line.trim_start().trim_start_matches("- ").trim_start();
        let Some(said) = key.strip_prefix("run:").map(str::trim) else {
            continue;
        };
        let column = line.len() - key.len();
        let inside = |l: &&&str| l.trim().is_empty() || indent(l) >= column;
        // The step goes up to its dash and down to where its keys end.
        let top = (0..=i).rev().find(|n| !inside(&&lines[*n])).unwrap_or(i);
        let after = lines[i + 1..].iter().take_while(inside);
        let end = i + 1 + after.clone().count();
        let elsewhere = everywhere || lines[top..end].iter().any(|line| folder(line));
        let body = match said.chars().next() {
            Some('|' | '>') => {
                let text = after.take_while(|l| l.trim().is_empty() || indent(l) > column);
                let text: Vec<_> = text.map(|l| l.trim()).collect();
                text.join(if said.starts_with('>') { " " } else { "\n" })
            }
            Some(q @ ('"' | '\'')) => said.trim_matches(q).to_owned(),
            _ => said.to_owned(),
        };
        out.push((body, elsewhere));
    }
    out
}

/// The commands of a small script, one at a time.
fn parts(script: &str) -> Vec<String> {
    let script = script.replace("\\\n", " ");
    let lines = script.lines().flat_map(|line| line.split(" && "));
    let lines = lines.map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "));
    lines
        .filter(|part| !part.is_empty() && !part.starts_with('#'))
        .collect()
}

/// A script or target whose name says that it checks, and does nothing else.
fn sounds_like_a_check(name: &str) -> bool {
    let parts: Vec<_> = name.split([':', '-', '_', '.']).collect();
    let any = |of: &[&str]| parts.iter().any(|p| of.contains(p));
    any(&[
        "test",
        "tests",
        "unittest",
        "check",
        "lint",
        "typecheck",
        "types",
        "tsc",
        "vet",
        "style",
    ]) && !any(&[
        "fix", "write", "watch", "update", "ui", "e2e", "dev", "debug", "open", "release",
        "publish", "deploy", "bench", "browser", "browsers", "cov", "coverage", "ci", "tap",
        "report", "deps", "install", "all", "docker", "clean",
    ])
}

const UNKNOWN: &str = "Spool cannot tell that it only checks";
const NOTHING: &str = "It prepares, builds or publishes, and checks nothing";
const CHANGES: &str = "It changes files";
const APART: &str = "It runs in a folder of its own";
const VALUES: &str = "It needs values that only the workflow has";
const SHELL: &str = "It needs a shell. Put it in a script to use it as a check";

/// How a check starts, its name here, and the word without which it would
/// change files.
const TOOLS: [(&str, Kind, &str, &str); 25] = [
    ("cargo test", Kind::Cargo, "test", ""),
    ("cargo clippy", Kind::Cargo, "lint", ""),
    ("cargo check", Kind::Cargo, "compile", ""),
    ("cargo fmt", Kind::Cargo, "style", "--check"),
    ("go test", Kind::Go, "test", ""),
    ("go vet", Kind::Go, "vet", ""),
    ("staticcheck", Kind::Go, "staticcheck", ""),
    ("golangci-lint run", Kind::Go, "lint", ""),
    ("python3 -m pytest", Kind::Python, "test", ""),
    ("python3 -m unittest", Kind::Python, "test", ""),
    ("ruff check", Kind::Python, "lint", ""),
    ("ruff format", Kind::Python, "style", "--check"),
    ("black", Kind::Python, "style", "--check"),
    ("isort", Kind::Python, "imports", "--check"),
    ("flake8", Kind::Python, "lint", ""),
    ("pylint", Kind::Python, "lint", ""),
    ("mypy", Kind::Python, "types", ""),
    ("pyright", Kind::Python, "types", ""),
    ("node --test", Kind::Node, "test", ""),
    ("npx --no-install eslint", Kind::Node, "lint", ""),
    ("npx --no-install tsc", Kind::Node, "types", "--noEmit"),
    ("npx --no-install prettier", Kind::Node, "style", "--check"),
    ("npx --no-install vitest run", Kind::Node, "test", ""),
    ("npx --no-install jest", Kind::Node, "test", ""),
    ("npx --no-install mocha", Kind::Node, "test", ""),
];
/// How a command starts that is no check at all.
const SETUP: &str = "cargo build|cargo install|cargo run|cargo publish|cargo package|cargo doc|\
    cargo update|go build|go install|go mod|go get|go run|go generate|npm ci|npm install|npm i|\
    npm publish|npm pack|npm version|pnpm install|yarn install|bun install|yarn|pip|pip3|\
    python3 -m pip|python3 -m build|python3 -m venv|uv sync|uv pip|uv venv|uv build|poetry install|\
    sudo|apt|apt-get|brew|choco|rustup|corepack|git|gh|curl|wget|tar|unzip|docker|echo|printf|cd|\
    mkdir|cp|mv|rm|cat|ls|chmod|touch|export|set|exit|if|else|fi|for|while|do|done|then";

fn starts(line: &str, with: &str) -> bool {
    let rest = line.strip_prefix(with);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Why a command that Spool cannot take in is none.
fn about(line: &str, otherwise: &'static str) -> &'static str {
    let own = |word: &&str| word.contains('=') && !word.starts_with('-');
    let words: Vec<_> = line.split(' ').skip_while(own).collect();
    let line = words.join(" ");
    let mut tools = TOOLS.iter().map(|(start, ..)| *start);
    if tools.any(|t| starts(&line, t))
        || ["npm test", "npm run", "make"]
            .iter()
            .any(|t| starts(&line, t))
    {
        otherwise
    } else if SETUP.split('|').any(|start| starts(&line, start)) {
        NOTHING
    } else {
        UNKNOWN
    }
}

/// What to make of a command, or why it cannot be a check.
fn tool(run: Vec<String>, from: &str) -> Result<Found, &'static str> {
    let has = |word: &str| run.iter().any(|a| a == word);
    let line = run.join(" ");
    let Some((_, kind, id, word)) = TOOLS.iter().find(|(start, ..)| starts(&line, start)) else {
        return Err(about(&line, UNKNOWN));
    };
    if has("--fix") || has("--write") || !(word.is_empty() || has(word)) {
        return Err(CHANGES);
    }
    let mut fix = vec![];
    if *word == "--check" {
        fix.clone_from(&run);
        let at = fix.iter().position(|a| a == word).expect("it has it");
        if line.contains("prettier") {
            fix[at] = "--write".into();
        } else {
            fix.remove(at);
        }
        fix.pop_if(|last| last == "--");
    }
    let (kind, id, from) = (*kind, (*id).to_owned(), from.to_owned());
    Ok(Found {
        kind,
        tests: id == "test",
        id,
        run,
        fix,
        from,
    })
}

/// The same command in the same words, however it was written.
fn plain(mut argv: Vec<String>, manager: &str) -> Vec<String> {
    argv.retain(|a| {
        !matches!(
            a.as_str(),
            "-v" | "-vv" | "--verbose" | "--color=always" | "--color=yes"
        )
    });
    let words: Vec<_> = argv.iter().map(String::as_str).collect();
    let (skip, with): (usize, &[&str]) = match words[..] {
        ["pytest", ..] => (1, &["python3", "-m", "pytest"]),
        ["python", "-m", ..] => (2, &["python3", "-m"]),
        [
            "python3",
            "-m",
            "ruff" | "black" | "flake8" | "isort" | "mypy" | "pylint",
            ..,
        ] => (2, &[]),
        ["npx", "--no-install", ..] => (2, &["npx", "--no-install"]),
        ["npx", ..] => (1, &["npx", "--no-install"]),
        [
            "npm" | "pnpm" | "yarn" | "bun",
            "run" | "run-script",
            "test",
            ..,
        ] => (3, &[manager, "test"]),
        ["npm" | "pnpm" | "yarn" | "bun", "test" | "t", ..] => (2, &[manager, "test"]),
        ["npm" | "pnpm" | "yarn" | "bun", "run" | "run-script", ..] => (2, &[manager, "run"]),
        _ => (0, &[]),
    };
    with.iter()
        .map(|w| (*w).to_owned())
        .chain(argv.into_iter().skip(skip))
        .collect()
}

impl Project<'_> {
    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    fn says(&self, path: &str, what: &str) -> bool {
        self.text.get(path).is_some_and(|t| t.contains(what))
    }
    fn package(&self) -> Value {
        let text = self.text.get("package.json").map_or("", String::as_str);
        serde_json::from_str(text).unwrap_or_default()
    }
    fn manager(&self) -> &'static str {
        match () {
            () if self.has("pnpm-lock.yaml") => "pnpm",
            () if self.has("yarn.lock") => "yarn",
            () if self.has("bun.lock") => "bun",
            () => "npm",
        }
    }

    fn leave(&mut self, run: &str, from: &str, why: &str, end: &str) {
        let run: String = run.chars().take(120).collect();
        let same = |l: &&mut Left| l.from == from && l.why == why && l.end == end;
        match self.left.iter_mut().find(same) {
            Some(row) if row.runs.contains(&run) => {}
            Some(row) => row.runs.push(run),
            None => self.left.push(Left {
                from: from.to_owned(),
                why: why.to_owned(),
                runs: vec![run],
                end: end.to_owned(),
            }),
        }
    }

    fn take(&mut self, found: Result<Found, &str>, line: &str, from: &str) {
        match found {
            Ok(new) if self.found.iter().any(|f| f.run == new.run) => {}
            Ok(new) => self.found.push(new),
            Err(why) => self.leave(line, from, why, ""),
        }
    }

    /// One command of a workflow.
    fn command(&mut self, line: &str, from: &str) {
        let found = match words(line) {
            None if line.contains("${{") => Err(about(line, VALUES)),
            None => Err(about(line, SHELL)),
            Some(words) if words[0].contains('=') => Err(about(line, SHELL)),
            Some(words) => {
                let run = plain(words, self.manager());
                let names: Vec<_> = run.iter().map(String::as_str).collect();
                match names[..] {
                    ["make", target] => return self.target(target, from),
                    ["npm" | "pnpm" | "yarn" | "bun", "test"] => self.script("test", from),
                    ["npm" | "pnpm" | "yarn" | "bun", "run", name] => self.script(name, from),
                    ["npm", "ci" | "install"] | ["npm", "ci" | "install", "--ignore-scripts"] => {
                        self.install.clone_from(&run);
                        Err(NOTHING)
                    }
                    _ => tool(run, from),
                }
            }
        };
        self.take(found, line, from);
    }

    /// A script of `package.json`.
    fn script(&self, name: &str, from: &str) -> Result<Found, &'static str> {
        let package = self.package();
        let scripts = &package["scripts"];
        let known = |name: &str| sounds_like_a_check(name) && scripts[name].is_string();
        let body = scripts[name].as_str();
        let body = body.ok_or("There is no such script at the top of the project")?;
        // One that only starts others adds nothing to them.
        let others = parts(body).into_iter().all(|part| {
            let part = words(&part).map(|w| plain(w, self.manager()));
            match part
                .iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()[..]
            {
                [_, "test"] => known("test"),
                [_, "run", other] => known(other),
                ["run-s" | "run-p", ref others @ ..] => others.iter().all(|o| known(o)),
                _ => false,
            }
        });
        if !sounds_like_a_check(name) {
            return Err(UNKNOWN);
        } else if body.contains("no test specified") {
            return Err("The project has no tests there yet");
        } else if body.contains("--fix") || body.contains("--write") {
            return Err(CHANGES);
        } else if body.contains("watch") {
            return Err("It never ends");
        } else if others {
            return Err("It only starts other checks");
        }
        let run: &[&str] = if name == "test" {
            &["test"]
        } else {
            &["run", name]
        };
        Ok(Found {
            kind: Kind::Node,
            id: name.replace([':', '.'], "-"),
            run: argv(&[&[self.manager()], run].concat()),
            fix: vec![],
            from: from.to_owned(),
            tests: name.starts_with("test"),
        })
    }

    /// A target of the `Makefile`. Where it only runs known tools, those are the
    /// checks.
    fn target(&mut self, name: &str, from: &str) {
        let line = format!("make {name}");
        let text = self.text.get("Makefile").map(|t| t.replace("\\\n", " "));
        let text = text.unwrap_or_default();
        let mut rows = text.lines();
        let head = rows.find_map(|row| row.strip_prefix(name)?.trim_start().strip_prefix(':'));
        let Some(head) = head.filter(|h| !h.starts_with('=')) else {
            let why = "There is no such target at the top of the project";
            return self.leave(&line, from, why, "");
        };
        let recipe = rows.take_while(|r| r.starts_with('\t') || r.trim().is_empty());
        let recipe = recipe.map(|r| r.trim().trim_start_matches(['@', '-']).trim());
        let talk = |r: &str| r.is_empty() || r.starts_with("$(info") || r.starts_with("echo ");
        let recipe: Vec<_> = recipe.filter(|r| !talk(r)).collect();
        let own = format!("Makefile, {name}");
        let known = recipe
            .iter()
            .map(|r| tool(plain(words(r)?, self.manager()), &own).ok());
        let known: Option<Vec<_>> = known.collect();
        let alone = head.split('#').next().is_some_and(|h| h.trim().is_empty());
        if !sounds_like_a_check(name) {
            self.leave(&line, from, UNKNOWN, "");
        } else if recipe
            .iter()
            .any(|r| r.contains("--fix") || r.contains(" -w "))
        {
            self.leave(&line, from, CHANGES, "");
        } else if let Some(known) = known.filter(|k| alone && !k.is_empty()) {
            known
                .into_iter()
                .for_each(|k| self.take(Ok(k), &line, from));
        } else {
            let found = Found {
                kind: Kind::Make,
                id: name.replace('.', "-"),
                run: argv(&["make", name]),
                fix: vec![],
                from: from.to_owned(),
                tests: name.contains("test"),
            };
            self.take(Ok(found), &line, from);
        }
    }

    /// Everything that the project says it runs.
    fn look(&mut self) {
        let flows = self.text.iter().filter(|(p, _)| p.starts_with(".github/"));
        let flows: Vec<_> = flows.map(|(p, t)| (*p, steps(t))).collect();
        for (from, steps) in flows {
            for (script, mut apart) in steps {
                for line in parts(&script) {
                    apart |= starts(&line, "cd");
                    if apart {
                        self.leave(&line, from, about(&line, APART), "");
                    } else {
                        self.command(&line, from);
                    }
                }
            }
        }
        let make = self.text.get("Makefile").cloned().unwrap_or_default();
        let targets = make.lines().filter(|r| !r.starts_with(['\t', '.', '#']));
        for name in targets.filter_map(|r| Some(r.split_once(':')?.0.trim())) {
            if sounds_like_a_check(name) && !name.contains([' ', '$', '%']) {
                self.target(name, "Makefile");
            }
        }
        for name in self.package()["scripts"]
            .as_object()
            .into_iter()
            .flat_map(|s| s.keys())
        {
            if sounds_like_a_check(name) {
                let found = self.script(name, "package.json");
                self.take(
                    found,
                    &format!("{} run {name}", self.manager()),
                    "package.json",
                );
            }
        }
    }

    /// The tests that a manifest alone tells of, for a project whose own commands
    /// lead nowhere.
    fn usual(&self, kind: Kind) -> Option<Found> {
        let (line, from) = match kind {
            Kind::Cargo if self.says("Cargo.toml", "[workspace") => {
                ("cargo test --workspace", "Cargo.toml")
            }
            Kind::Cargo if self.has("Cargo.toml") => ("cargo test", "Cargo.toml"),
            Kind::Go if self.has("go.mod") => ("go test ./...", "go.mod"),
            Kind::Python => ("python3 -m pytest", self.pytest()?),
            _ => return None,
        };
        tool(words(line)?, from).ok()
    }

    /// The file that configures pytest.
    fn pytest(&self) -> Option<&'static str> {
        let at = [
            ("pytest.ini", "[pytest]"),
            ("pyproject.toml", "[tool.pytest"),
            ("tox.ini", "[pytest]"),
            ("setup.cfg", "[tool:pytest]"),
        ];
        let at = at.iter().find(|(path, part)| self.says(path, part));
        at.map(|(path, _)| *path)
    }

    /// With every file, and what it takes to run at all.
    fn group(&self, found: &Found) -> Group {
        let mut group = Group {
            id: found.id.clone(),
            run: found.run.clone(),
            fix: found.fix.clone(),
            each: None,
            needs: argv(&ALL),
            on: vec![],
            first: vec![],
            keep: vec![],
            from: None,
            env: vec![],
            cores: 1,
            seconds: 1800,
        };
        // Nobody can tell what a target of a Makefile calls.
        let any = found.kind == Kind::Make;
        let package = self.package();
        let packages = ["dependencies", "devDependencies"];
        if (found.kind == Kind::Cargo || any) && self.has("Cargo.toml") && found.id != "style" {
            group.keep = argv(&["target"]);
            // One that is not in Git is made once and stays.
            if !self.has("Cargo.lock") {
                group.keep.push("Cargo.lock".into());
            }
            group.cores = 4;
        }
        if (found.kind == Kind::Go || any) && self.has("go.mod") {
            group.first = argv(&["go", "mod", "download"]);
            group.cores = 4;
            // Go remembers what it built there.
            group.env = argv(&["HOME"]);
        }
        if (found.kind == Kind::Node || any) && packages.iter().any(|k| package[k].is_object()) {
            group.first = match self.manager() {
                "npm" if !self.install.is_empty() => self.install.clone(),
                "npm" if self.has("package-lock.json") => argv(&["npm", "ci"]),
                "npm" => argv(&["npm", "install", "--no-package-lock"]),
                "yarn" if self.has(".yarnrc.yml") => argv(&["yarn", "install", "--immutable"]),
                other => argv(&[other, "install", "--frozen-lockfile"]),
            };
            group.keep.push("node_modules".into());
        }
        if group.built() {
            let set = NET.iter().filter(|n| std::env::var_os(n).is_some());
            group.env.extend(set.map(|n| (*n).to_owned()));
        }
        let package = |p: &String| p.starts_with("src/") && p.ends_with("/__init__.py");
        if found.run.get(2).is_some_and(|w| w == "pytest")
            && self.files.keys().any(package)
            && !self.pytest().is_some_and(|at| self.says(at, "pythonpath"))
        {
            // Or it would test an installed copy of the project.
            group.run.extend(argv(&["-o", "pythonpath=src"]));
        }
        group
    }

    /// The same tests one file at a time, so that a change runs only some.
    fn split(&self, found: &Found, whole: &Group) -> Vec<Group> {
        match found.kind {
            Kind::Cargo if found.tests => self.split_cargo(found, whole),
            Kind::Python if found.tests => self.split_python(found, whole),
            _ => vec![],
        }
    }

    fn split_cargo(&self, found: &Found, whole: &Group) -> Vec<Group> {
        const EACH: &str = "tests/{name}.rs";
        let paths = || self.files.keys().map(String::as_str);
        let own = |p: &&str| varying(EACH, p).is_some();
        // Tests of another package, or in a folder of their own.
        let others =
            |p: &str| p.ends_with(".rs") && !own(&p) && format!("/{p}").contains("/tests/");
        let main = |p: &str| p.ends_with("/main.rs");
        let says = |what| self.says("Cargo.toml", what);
        if !found.run[2..]
            .iter()
            .all(|a| a.starts_with("--") && a != "--")
            || paths().filter(own).count() < 2
            || paths().any(|p| others(p) && (main(p) || !p.starts_with("tests/")))
            || says("[[test]]")
            || says("autotests")
        {
            return vec![];
        }
        let library = self.has("src/lib.rs") || says("[lib]");
        let programs = |p: &str| p == "src/main.rs" || p.starts_with("src/bin/");
        let program = paths().any(programs) || says("[[bin]]");
        let part = |id: &str, more: &[&str], each: Option<&str>| Group {
            id: id.to_owned(),
            run: [&found.run[..], &argv(more)].concat(),
            each: each.map(str::to_owned),
            first: [&found.run[..], &argv(&["--no-run"])].concat(),
            ..whole.clone()
        };
        let mut out = vec![];
        match (library, program) {
            (true, true) => out.push(part("unit", &["--lib", "--bins"], None)),
            (true, false) => out.push(part("unit", &["--lib"], None)),
            (false, true) => out.push(part("unit", &["--bins"], None)),
            (false, false) => {}
        }
        out.push(part("tests", &["--test", NAME], Some(EACH)));
        if library {
            out.push(part("docs", &["--doc"], None));
        }
        out
    }

    fn split_python(&self, found: &Found, whole: &Group) -> Vec<Group> {
        let kinds = ["test_{name}.py", "{name}_test.py"];
        let mut every = BTreeSet::new();
        for path in self.files.keys() {
            let (at, name) = path.rsplit_once('/').unwrap_or(("", path));
            let kind = kinds.iter().find(|kind| varying(kind, name).is_some());
            every.extend(kind.map(|kind| (at, *kind)));
        }
        let more = &found.run[3..];
        let flag = |a: &&String| {
            let long = a.starts_with("--") && (a.contains('=') || a.starts_with("--strict"));
            long || ["-q", "-x", "-b"].contains(&a.as_str())
        };
        let place = |a: &String| every.iter().any(|(at, _)| *at == a.trim_end_matches('/'));
        let known = |a: &String| flag(&a) || place(a) || ["discover", "-s"].contains(&a.as_str());
        if every.is_empty() || every.len() > 6 || !more.iter().all(known) {
            return vec![];
        }
        let mut run = found.run[..3].to_vec();
        run.extend(more.iter().filter(flag).cloned());
        if let Some(at) = self.pytest().filter(|_| run[2] == "pytest") {
            // Named, it is there for each of them.
            run.extend(argv(&["-c", at]));
        }
        run.extend_from_slice(&whole.run[found.run.len()..]);
        let part = |(at, kind): &(&str, &str)| {
            let file = Path::new(at)
                .join(kind)
                .to_string_lossy()
                .replace('\\', "/");
            Group {
                id: if at.is_empty() { "tests" } else { at }.replace(['/', '.'], "-"),
                run: [&run[..], std::slice::from_ref(&file)].concat(),
                each: Some(file),
                ..whole.clone()
            }
        };
        every.iter().map(part).collect()
    }
}

/// Files that a command opened, which the disk notes when they were not opened
/// since `LONG_AGO`. Nothing if this disk does not note it.
struct Watch<'a> {
    dir: &'a Path,
    files: &'a Files,
}
const LONG_AGO: Duration = Duration::from_secs(DAY);

impl Watch<'_> {
    fn mark(path: &Path) -> Result<()> {
        let file = File::options().read(true).write(cfg!(windows)).open(path)?;
        let then = SystemTime::UNIX_EPOCH + LONG_AGO;
        Ok(file.set_times(fs::FileTimes::new().set_accessed(then))?)
    }
    fn opened(path: &Path) -> bool {
        let then = SystemTime::UNIX_EPOCH + LONG_AGO;
        // A file that is gone was used. So may a link have been.
        fs::symlink_metadata(path).map_or(true, |m| {
            m.is_symlink() || m.accessed().map_or(true, |at| at != then)
        })
    }
    fn start(&self) -> Result<bool> {
        let probe = self.dir.join(".spool-probe");
        fs::write(&probe, "x")?;
        Self::mark(&probe)?;
        let quiet = !Self::opened(&probe);
        fs::read(&probe)?;
        let works = quiet && Self::opened(&probe);
        fs::remove_file(&probe)?;
        for path in self.files.keys().map(|p| self.dir.join(p)) {
            if works && !fs::symlink_metadata(&path)?.is_symlink() {
                Self::mark(&path)?;
            }
        }
        Ok(works)
    }
    fn end(&self) -> BTreeSet<String> {
        let used = self
            .files
            .keys()
            .filter(|p| Self::opened(&self.dir.join(p)));
        used.cloned().collect()
    }
}

/// Few patterns that cover these files, and new ones of the same kind beside
/// them. A list of names would leave a new test out without a word.
fn patterns(files: &Files, read: &BTreeSet<String>) -> Vec<String> {
    let not_itself = |p: &&str| *p != FILE;
    let files: Vec<_> = files
        .keys()
        .map(String::as_str)
        .filter(not_itself)
        .collect();
    let mut read: Vec<_> = read.iter().map(String::as_str).filter(not_itself).collect();
    if files.len() > 9 && read.len() * 10 >= files.len() * 9 {
        return argv(&ALL);
    }
    let mut out = vec![];
    for end in read
        .iter()
        .filter_map(|p| ending(p))
        .collect::<BTreeSet<_>>()
    {
        // What reads nearly all code also reads what is added anywhere.
        let count = |of: &[&str]| of.iter().filter(|p| ending(p) == Some(end)).count();
        if !DATA.contains(&end) && count(&read) * 4 >= count(&files) * 3 {
            out.push(format!("**/*.{end}"));
            read.retain(|p| ending(p) != Some(end));
        }
    }
    let top = read.iter().filter(|p| !p.contains('/'));
    out.extend(top.map(|p| (*p).to_owned()));
    for folder in folders("", &read) {
        cover(&folder, &files, &read, &mut out);
    }
    out
}

/// Endings that say nothing about what a file is for.
const DATA: [&str; 11] = [
    "json", "toml", "yaml", "yml", "lock", "md", "txt", "ini", "cfg", "mod", "sum",
];

fn ending(path: &str) -> Option<&str> {
    let (stem, end) = path.rsplit('/').next()?.rsplit_once('.')?;
    (!stem.is_empty()).then_some(end)
}

/// The folders right inside another one that hold any of these files.
fn folders(at: &str, of: &[&str]) -> BTreeSet<String> {
    let inside = of
        .iter()
        .filter_map(|p| p.strip_prefix(at)?.split_once('/'));
    inside.map(|(folder, _)| format!("{at}{folder}/")).collect()
}

fn cover(at: &str, files: &[&str], read: &[&str], out: &mut Vec<String>) {
    let inside = |of: &[&str]| of.iter().filter(|p| p.starts_with(at)).count();
    let (some, every) = (folders(at, read), folders(at, files));
    let direct = read
        .iter()
        .any(|p| p.strip_prefix(at).is_some_and(|p| !p.contains('/')));
    if !direct && some.len() * 2 < every.len() {
        return some
            .iter()
            .for_each(|folder| cover(folder, files, read, out));
    }
    let used = read.iter().filter(|p| p.starts_with(at));
    let ends: BTreeSet<_> = used.map(|p| ending(p)).collect();
    let all = inside(read) * 10 >= inside(files) * 9 && ends.len() > 2;
    if all || ends.len() > 5 || ends.contains(&None) {
        out.push(format!("{at}**"));
    } else {
        out.extend(ends.iter().flatten().map(|end| format!("{at}**/*.{end}")));
    }
}

/// One check in the making.
struct Draft {
    found: Found,
    /// How it is run: as it was found, or the same tests one file at a time.
    groups: Vec<Group>,
    /// As it was found, for when its parts do not pass alone.
    whole: Option<Group>,
    read: BTreeSet<String>,
    seconds: f64,
    note: &'static str,
}

const WIDE: &str = "It gets every file, because it fails without one that it does not name";
const BLIND: &str = "It gets every file, because this disk does not note what is read";

impl Draft {
    /// A check with a name that no other has.
    fn new(project: &Project, others: &[Self], found: Found) -> Self {
        let whole = project.group(&found);
        let mut groups = project.split(&found, &whole);
        let whole = if groups.is_empty() {
            groups.push(whole);
            None
        } else {
            Some(whole)
        };
        let all = others.iter().flat_map(|d| d.groups.iter().chain(&d.whole));
        let mut taken: BTreeSet<_> = all.map(|g| g.id.clone()).collect();
        let mut draft = Self {
            found,
            groups,
            whole,
            read: BTreeSet::new(),
            seconds: 0.0,
            note: "",
        };
        for group in draft.groups.iter_mut().chain(&mut draft.whole) {
            let plain = |c: &char| c.is_ascii_alphanumeric() || "_-".contains(*c);
            let id: String = group.id.chars().filter(plain).take(60).collect();
            let more = format!("{}-{id}", draft.found.kind.name());
            let names = [id, more.clone()].into_iter();
            let mut names = names.chain((2..).map(|n| format!("{more}-{n}")));
            group.id = names
                .find(|n| !n.is_empty() && taken.insert(n.clone()))
                .expect("endless");
        }
        draft
    }

    fn change(&mut self, change: impl Fn(&mut Group)) {
        self.groups
            .iter_mut()
            .chain(&mut self.whole)
            .for_each(change);
    }
    fn needs(&mut self, needs: &[String]) {
        self.change(|group| group.needs = needs.to_vec());
    }
}

/// Why a command failed, for a person who did not see it.
fn reason(log: &str) -> &'static str {
    let log = log.to_lowercase();
    let any = |of: &[&str]| of.iter().any(|w| log.contains(w));
    if any(&["not a git repository", "git describe", "not on git"]) {
        "It needs Git, and a check runs in a plain folder"
    } else if any(&[
        "no module named",
        "command not found",
        "not found in path",
        "no such command",
    ]) {
        "Something it needs is not installed here"
    } else {
        "It fails here, even with every file"
    }
}

/// Run it once with every file, and see what it opens. Or say why it fails.
fn attempt(room: &Room, project: &Project, draft: &mut Draft) -> Result<Option<String>> {
    let mut group = draft.whole.as_ref().unwrap_or(&draft.groups[0]).clone();
    let programs = [&group.first, &group.run]
        .into_iter()
        .filter_map(|r| r.first());
    if let Some(program) = programs.into_iter().find(|p| !found(p)) {
        return Ok(Some(lacks(std::slice::from_ref(program))));
    }
    let mut kept = Kept::take(room.memory, &draft.groups[0].id, &[])?;
    // From nothing, or what an earlier try built would not be opened again.
    Kept::clear(&kept.dir, Path::new(""), &Files::new(), &[])?;
    kept.was = Files::new();
    kept.lay(&room.source, project.files, &BTreeMap::new())?;
    let (id, began) = (format!("{}: with every file", group.id), Instant::now());
    let watch = Watch {
        dir: &kept.dir,
        files: project.files,
    };
    let notes = watch.start()?;
    if !room.first(&group, &kept.dir)? {
        return Ok(Some(tail(&room.log(&first(&group)))));
    }
    if starts(&group.run.join(" "), "go test") {
        // It would tell what it remembers, and open nothing.
        group.run.insert(2, "-count=1".into());
    }
    let run = |env: &[String]| room.command(&id, &group.run, env, group.seconds, &kept.dir);
    let mut env = group.env.clone();
    let mut passed = run(&env)?;
    let log = room.log(&id);
    if !passed && fs::read_to_string(&log).is_ok_and(|said| said.contains("HOME")) {
        env.push("HOME".into());
        passed = run(&env)?;
    }
    if !passed {
        return Ok(Some(tail(&log)));
    }
    draft.seconds = began.elapsed().as_secs_f64();
    // With room for a slower computer.
    let limit = ((draft.seconds * 5.0) as u64).clamp(seconds(), 7200);
    draft.change(|group| {
        group.env.clone_from(&env);
        group.seconds = limit;
    });
    if notes {
        draft.read = watch.end();
        draft.needs(&patterns(project.files, &draft.read));
    } else {
        draft.note = BLIND;
    }
    Ok(None)
}

/// It says that it tests this project and opened none of its code.
fn elsewhere(project: &Project, draft: &Draft) -> bool {
    let code = |p: &&String| {
        let name = p.rsplit('/').next().unwrap_or(p);
        p.ends_with(".py")
            && !["test", "doc", "example", "setup.py", "conftest", "noxfile"]
                .iter()
                .any(|w| p.contains(w))
            && name != "__init__.py"
    };
    draft.found.kind == Kind::Python
        && draft.found.tests
        && draft.note.is_empty()
        && project.files.keys().any(|p| code(&p))
        && !draft.read.iter().any(|p| code(&p))
}

/// The versions that decide whether an old pass still counts.
fn tools(source: &Source, drafts: &[Draft]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![];
    for draft in drafts {
        let run = &draft.found.run;
        let of: &[&[&str]] = match (draft.found.kind, run[0].as_str()) {
            (Kind::Cargo, _) if draft.found.id == "lint" => {
                &[&["rustc", "--version"], &["cargo", "clippy", "--version"]]
            }
            (Kind::Cargo, _) => &[&["rustc", "--version"]],
            (Kind::Go, "golangci-lint") => &[&["go", "version"], &["golangci-lint", "version"]],
            (Kind::Go, _) => &[&["go", "version"]],
            (Kind::Node, _) => &[&["node", "--version"]],
            (Kind::Python, "python3") if run[2] == "pytest" => &[
                &["python3", "--version"],
                &["python3", "-m", "pytest", "--version"],
            ],
            (Kind::Python, "python3") => &[&["python3", "--version"]],
            (Kind::Python, tool) => &[&[tool, "--version"]],
            (Kind::Make, _) => &[],
        };
        for tool in of.iter().map(|t| argv(t)) {
            let works = || transport::invoke(&tool, &source.repo, &[], 30_000, 1 << 16, &[]);
            if !out.contains(&tool) && works().is_ok_and(|o| o.success) {
                out.push(tool);
            }
        }
    }
    out
}

/// One line for each thing a person may want to change.
fn page(plan: &Plan) -> Result<String> {
    fn line(value: &Value) -> String {
        match value {
            Value::Array(all) => {
                format!("[{}]", all.iter().map(line).collect::<Vec<_>>().join(", "))
            }
            other => other.to_string(),
        }
    }
    let groups = plan.groups.iter().map(|group| {
        let of = serde_json::to_value(group)?;
        let order = [
            "id", "each", "run", "fix", "needs", "first", "keep", "env", "cores", "seconds",
        ];
        let usual = |key: &str| {
            (key == "cores" && of[key] == one()) || (key == "seconds" && of[key] == seconds())
        };
        let rows = order.iter().filter(|k| !of[**k].is_null() && !usual(k));
        let rows: Vec<_> = rows
            .map(|k| format!("      \"{k}\": {}", line(&of[*k])))
            .collect();
        Ok(format!("    {{\n{}\n    }}", rows.join(",\n")))
    });
    let groups = groups.collect::<Result<Vec<_>>>()?.join(",\n");
    let tools = line(&json!(plan.tools));
    Ok(format!(
        "{{\n  \"version\": 1,\n  \"tools\": {tools},\n  \"groups\": [\n{groups}\n  ]\n}}\n"
    ))
}

pub(super) fn write(repo: &Path, memory: &Path, jobs: usize) -> Result<Value> {
    let began = Instant::now();
    let at = repo.join(FILE);
    ensure!(
        fs::symlink_metadata(&at).is_err(),
        "{FILE} is already here, and stays as it is"
    );
    for dir in ["passed", "logs", "objects"] {
        fs::create_dir_all(memory.join(dir))?;
    }
    let memory = &memory.canonicalize()?;
    let room = Room {
        source: source(repo, memory)?,
        memory,
        tools: vec![],
    };
    let files = room.source.files(&room.source.tree(None)?)?;
    let known = [
        "package.json",
        "Cargo.toml",
        "pyproject.toml",
        "pytest.ini",
        "tox.ini",
        "setup.cfg",
        "Makefile",
    ];
    let flow = |p: &str| {
        p.starts_with(".github/workflows/") && (p.ends_with(".yml") || p.ends_with(".yaml"))
    };
    let said: Vec<_> = files
        .iter()
        .filter(|(p, _)| known.contains(&p.as_str()) || flow(p))
        .collect();
    let bodies = room
        .source
        .contents(said.iter().map(|(_, id)| id.0.as_str()).collect())?;
    let text = said.iter().map(|(p, id)| {
        (
            p.as_str(),
            String::from_utf8_lossy(&bodies[&id.0]).into_owned(),
        )
    });
    let text = text.collect();
    let mut project = Project {
        files: &files,
        text,
        found: vec![],
        left: vec![],
        install: vec![],
    };
    project.look();

    let mut drafts: Vec<Draft> = vec![];
    let mut open = std::mem::take(&mut project.found).into_iter();
    let mut kinds = [Kind::Cargo, Kind::Python, Kind::Go].into_iter();
    loop {
        let found = open.next().or_else(|| {
            // What is usual, where nothing of its own tests the project.
            kinds.by_ref().find_map(|kind| {
                let tested = drafts.iter().any(|d| d.found.kind == kind && d.found.tests);
                let new = |f: &Found| {
                    let line = f.run.join(" ");
                    !project.left.iter().any(|l| l.runs.contains(&line))
                };
                project.usual(kind).filter(|f| !tested && new(f))
            })
        });
        let Some(found) = found.filter(|_| drafts.len() < 32) else {
            break;
        };
        let mut draft = Draft::new(&project, &drafts, found);
        let line = draft.found.run.join(" ");
        if let Some(said) = attempt(&room, &project, &mut draft)? {
            let end: Vec<_> = said.lines().collect();
            let end = end[end.len().saturating_sub(8)..].join("\n");
            project.leave(&line, &draft.found.from, reason(&said), &end);
        } else if elsewhere(&project, &draft) {
            let why = "It tests an installed copy of the project and opens none of these files";
            project.leave(&line, &draft.found.from, why, "");
        } else {
            drafts.push(draft);
        }
    }

    // Now with only the files each of them opened. A pass counts from here on.
    let mut out = json!({"version":1,"file":FILE});
    let mut plan = Plan {
        version: 1,
        tools: tools(&room.source, &drafts),
        groups: vec![],
    };
    for round in 0.. {
        plan.groups = drafts.iter().flat_map(|d| d.groups.clone()).collect();
        if plan.groups.is_empty() {
            break;
        }
        let raw = serde_json::to_vec(&plan)?;
        let said = run_all(repo, None, Some(&raw), memory, jobs, Choice::default())?;
        out["unsteady"] = said["unsteady"].clone();
        let failed = said["failed"].as_array().context("missing list")?;
        if failed.is_empty() {
            break;
        }
        let of = |f: &Value| Some(f["id"].as_str()?.split(['/', ':']).next()?.to_owned());
        for mut draft in std::mem::take(&mut drafts) {
            let own = |f: &&Value| draft.groups.iter().any(|g| Some(&g.id) == of(f).as_ref());
            let failed: Vec<_> = failed.iter().filter(own).collect();
            if !failed.is_empty() {
                // It may say which file it did not get.
                let logs = failed
                    .iter()
                    .filter_map(|f| fs::read(f["log"].as_str()?).ok());
                let logs = String::from_utf8_lossy(&logs.collect::<Vec<_>>().concat()).into_owned();
                let has = select(&files, &draft.groups[0].needs);
                let named = |p: &&String| p.len() > 4 && !has.contains_key(*p) && logs.contains(*p);
                let named: Vec<_> = files.keys().filter(named).cloned().collect();
                if round < 4 && !named.is_empty() {
                    draft.read.extend(named);
                    draft.needs(&patterns(&files, &draft.read));
                } else if draft.note.is_empty() {
                    draft.note = WIDE;
                    draft.needs(&argv(&ALL));
                } else if let Some(whole) = draft.whole.take() {
                    draft.groups = vec![whole];
                    if draft.note == WIDE {
                        draft.note = "";
                        draft.needs(&patterns(&files, &draft.read));
                    }
                } else {
                    let (line, end) = (draft.found.run.join(" "), failed[0]["end"].as_str());
                    let why = "It passed at first and failed later";
                    project.leave(&line, &draft.found.from, why, end.unwrap_or_default());
                    continue;
                }
            }
            drafts.push(draft);
        }
    }
    out["left_out"] = json!(project.left);
    out["seconds"] = json!(began.elapsed().as_secs());
    if drafts.is_empty() {
        out["status"] = json!("nothing found");
        return Ok(out);
    }
    use std::io::Write;
    let mut file = File::options().write(true).create_new(true).open(&at)?;
    file.write_all(page(&plan)?.as_bytes())?;
    out["status"] = json!("written");
    out["checks"] = drafts
        .iter()
        .map(|d| {
            let ids: Vec<_> = d.groups.iter().map(|g| &g.id).collect();
            let mut row = json!({"ids":ids,"runs":d.found.run.join(" "),"from":d.found.from,
                "seconds":(d.seconds * 10.0).round() / 10.0,"files":select(&files, &d.groups[0].needs).len()});
            if !d.note.is_empty() {
                row["note"] = json!(d.note);
            }
            row
        })
        .collect();
    out["files"] = json!(files.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_read_only_when_it_needs_no_shell() {
        let read = |line: &str| words(line).map(|w| w.join("|"));
        assert_eq!(
            read(r#"a "b c"  'd"e' f=g"#).as_deref(),
            Some("a|b c|d\"e|f=g")
        );
        for line in [
            "", "a | b", "a > b", "a $B", "a \"$B\"", "a `b`", "a *.py", "a 'b", "a; b",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
        assert_eq!(parts("a \\\n  b && c\n# d\n\ne"), ["a b", "c", "e"]);
    }

    #[test]
    fn the_steps_of_a_workflow_keep_their_folder() {
        let text = "jobs:\n  a:\n    steps:\n    - run: one\n    - name: x\n      run: |\n        two\n\n        \
            three\n      shell: bash\n    - working-directory: web\n      run: \"four\"\n    - run: >-\n        five\n        \
            six\n      env:\n        A: b\n      working-directory: ./\n    - run: seven\n      working-directory: web\n";
        let read: Vec<_> = steps(text);
        let read: Vec<_> = read
            .iter()
            .map(|(s, apart)| (s.trim_end(), *apart))
            .collect();
        let want = [
            ("one", false),
            ("two\n\nthree", false),
            ("four", true),
            ("five six", false),
            ("seven", true),
        ];
        assert_eq!(read, want);
        let all = format!("defaults:\n  run:\n    working-directory: web\n{text}");
        assert!(steps(&all).iter().all(|(_, apart)| *apart));
    }

    #[test]
    fn only_a_name_that_checks_and_does_nothing_else_is_tried() {
        for name in ["test", "lint", "test:unit", "check-types", "typecheck"] {
            assert!(sounds_like_a_check(name), "{name}");
        }
        for name in [
            "build",
            "lint:fix",
            "test-watch",
            "deploy",
            "latest",
            "release-test",
        ] {
            assert!(!sounds_like_a_check(name), "{name}");
        }
        let kind = |line: &str| tool(words(line).unwrap(), "").map(|f| (f.id, f.fix.join(" ")));
        let style = kind("cargo fmt --all -- --check");
        assert_eq!(style, Ok(("style".into(), "cargo fmt --all".into())));
        let style = kind("npx --no-install prettier --check .");
        assert_eq!(
            style,
            Ok(("style".into(), "npx --no-install prettier --write .".into()))
        );
        assert_eq!(kind("cargo fmt"), Err(CHANGES));
        assert_eq!(kind("ruff check --fix"), Err(CHANGES));
        assert_eq!(kind("cargo publish --dry-run"), Err(NOTHING));
        assert_eq!(kind("cargo tests"), Err(UNKNOWN));
    }

    #[test]
    fn patterns_cover_what_was_read_and_what_comes_beside_it() {
        let all = [
            "Cargo.toml",
            "Makefile",
            "README.md",
            "a.json",
            "b.json",
            "docs/a.md",
            "docs/b.md",
            "crates/a/src/lib.rs",
            "crates/b/src/lib.rs",
            "web/one/x.ts",
            "web/two/x.ts",
            "web/three/x.ts",
            "web/four/x.ts",
            "tests/data/a.txt",
            "tests/data/sub/b.txt",
            "tests/LICENSE",
        ];
        let files: Files = all.map(|p| (p.to_owned(), Default::default())).into();
        let read =
            |some: &[&str]| patterns(&files, &some.iter().map(|p| (*p).to_owned()).collect());
        let rust = ["Cargo.toml", "crates/a/src/lib.rs", "crates/b/src/lib.rs"];
        assert_eq!(read(&rust), ["**/*.rs", "Cargo.toml"]);
        assert_eq!(
            read(&["a.json", "tests/data/a.txt"]),
            ["a.json", "tests/**/*.txt"]
        );
        // One of many packages, and a file that only its folder can stand for.
        assert_eq!(
            read(&["web/one/x.ts", "tests/LICENSE"]),
            ["tests/**", "web/one/**/*.ts"]
        );
        assert_eq!(read(&all), ALL);
    }
}

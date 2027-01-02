//! Write a first `checks.json` for a project that has none.
//!
//! What a project runs as a check stands in its manifests and workflows. What
//! each check reads is found by trying: it runs once with every file, and the
//! disk says which ones were opened. Then it has to pass without the rest.
//! To start from few files and add what is missing would be shorter, but a test
//! whose file is not there is not missed by anybody.
use super::*;
use std::time::{Duration, SystemTime};

mod alike;
mod failing;
use alike::FEW;

/// Every file but the plan itself, so that writing it makes no check run again.
const ALL: &str = "** !checks.json";
/// Where tools look for a proxy, for certificates and for their own files.
const NET: &str = "HTTPS_PROXY https_proxy NO_PROXY no_proxy SSL_CERT_FILE NODE_EXTRA_CA_CERTS \
    CARGO_HTTP_CAINFO CARGO_HOME RUSTUP_HOME";

/// Where the tools for Java look for it, for packages and for a proxy.
const JAVA: &str =
    "JAVA_HOME JAVA_TOOL_OPTIONS MAVEN_OPTS GRADLE_OPTS GRADLE_USER_HOME ANDROID_HOME";

/// How a check starts.
const TOOLS: &str = "cargo test|cargo nextest run|cargo clippy|cargo check|cargo fmt|go test|\
    go vet|staticcheck|golangci-lint run|pytest|unittest|ruff check|ruff format|black|isort|\
    flake8|pylint|mypy|pyright|node --test|bun test|eslint|tsc|prettier|vitest run|jest|mocha|\
    mvn test|mvn -B test|./mvnw test|./mvnw -B test|gradle test|./gradlew test|sbt test|\
    dotnet test|swift test|mix test|php vendor/bin/phpunit|php vendor/bin/pest|\
    bundle exec rspec|bundle exec rake test|rake test|deno test|deno task test|dart test|\
    flutter test|composer test|prove -lr";
/// Other programs that check, by their own name. Spool cannot tell what they change or load,
/// so it only says that they were left out.
const LEFT: &str = "tox nox pre-commit prek rspec minitest rubocop rake phpunit pest phpstan psalm \
    ctest behave ava biome oxlint shellcheck actionlint ktlint detekt swiftlint credo cypress \
    mvn mvnw gradle gradlew";
/// The files that begin a project, and what usually tests it. Where Spool cannot tell what that
/// changes or loads, it only says that nothing here does it.
const STARTS: &[(&str, &str)] = &[
    ("Cargo.toml", "cargo test"),
    ("go.mod", "go test ./..."),
    ("pom.xml", "mvn verify"),
    ("build.gradle", "gradle check"),
    ("build.gradle.kts", "gradle check"),
    ("Rakefile", "bundle exec rake"),
    ("manage.py", "python3 manage.py test"),
    ("composer.json", "composer test"),
    ("mix.exs", "mix test"),
    ("Makefile.PL", "perl Makefile.PL && make test"),
    ("Build.PL", "perl Build.PL && ./Build test"),
    ("Package.swift", "swift test"),
    ("build.sbt", "sbt test"),
];
/// The endings of one language in one text, and the names of the files that begin a project in it.
/// A check that read one of them can find another by looking.
const LANGUAGES: &[&str] = &[
    "js mjs cjs jsx ts mts cts tsx vue svelte package.json deno.json deno.jsonc",
    "py pyi pyproject.toml",
    "rs Cargo.toml",
    "go go.mod",
    "java kt kts scala sbt groovy gradle pom.xml",
    "c h cc cpp cxx hpp hh m mm CMakeLists.txt meson.build",
    "cs fs vb csproj fsproj sln slnx",
    "rb gemspec Gemfile Rakefile",
    "php composer.json",
    "ex exs",
    "swift",
    "dart pubspec.yaml",
    "lua",
    "zig",
    "pl pm t Makefile.PL Build.PL cpanfile",
];
/// How a usual command begins that only a shell can run.
const SH: &str = "sh -c ";
/// What comes behind `unittest` where there is no test yet. Python 3.12 ends with 5 then, and an
/// older one with 0.
pub(crate) const NOT_YET: &str = " || test $? -eq 5";
/// What can stand before it.
const THROUGH: &str = "python3 -m |npx --no-install |pnpm exec |bunx |yarn |uv run |poetry run ";
/// Tools that change files, unless one of `LOOK` tells them not to.
const FORMAT: &str = "fmt gofmt gofumpt goimports shfmt rustfmt clang-format prettier black isort \
    format";
const LOOK: &str = "--check --check-only --list-different --diff --dry-run -c -d";

/// A script that checks says so first in its name, or last after what it checks.
const VERB: &str =
    "test tests unittest pytest check checks lint eslint clippy typecheck tsc mypy vet";
const NOUN: &str = "run unit integration type types format fmt style prettier docs code \
    web app api client server frontend backend js ts css py python go rust";
/// Words in the name of what is more than one check, or does not end by itself.
const OTHER: &str = "fix write watch update ui e2e dev debug open bench browser browsers cov \
    coverage ci tap report deps all clean build start stop serve up down generate gen setup init \
    prepare create new add record prod production staging live remote and then";
/// Words of a command that reaches beyond its own folder.
const MORE: &str = "publish deploy release push upload ship commit send notify reset migrate seed \
    drop dropdb createdb wipe purge destroy install docker podman kubectl helm terraform pulumi \
    ansible ssh scp rsync sudo aws gcloud gsutil az firebase vercel netlify wrangler flyctl \
    heroku supabase railway psql mysql twine gh curl wget brew apt kill pkill killall";
/// Prose and pictures. Anything else that a check does not open can be code that
/// is not tested yet, or data that it only looks for by name.
const ASIDE: &str = "md mdx rst adoc png jpg jpeg gif svg webp ico pdf";

const UNKNOWN: &str = "Spool cannot tell that it only checks";
const CHANGES: &str = "It can change files";
const APART: &str = "It runs in a folder of its own, and a check starts at the top";
const SHELL: &str = "It needs a shell or values of the workflow. A script of yours can hold it";
const MADE: &str = "It makes a file and runs nothing";
const UNSEEN: &str = "None of the commands here finds this test";
const PLAIN: &str = "Only pytest finds this test";
const UNREAD: &str = "No check here reads its code. Add a command that tests it";
const EMPTY: &str =
    "It ran no test here yet. The improvement loop can write the first ones: spool improve draft";
const LATER: &str = "It is tried only if the tests that make starts do not read this folder";
const FAILS: &str =
    "It fails here already, so the check runs the others. Repair it and take it back in";
const FULL: &str = "A list has room for 64 checks";
const WIDE: &str = "It gets every file, because it fails without one that it does not open";
const BLIND: &str = "It gets every file, because this disk does not note what is read";

/// A check in the making.
struct Draft {
    group: Group,
    /// Where it stands.
    from: String,
    seconds: f64,
    note: &'static str,
    /// What it opened when it got every file.
    seen: BTreeSet<String>,
}

impl Draft {
    /// Whether it read code of this language in this folder, where nothing stands for the top.
    /// Before it ran, and on a disk that notes nothing, its command says what it is about.
    fn reads(&self, of: Option<&str>, folder: &str, ran: bool) -> bool {
        if ran && self.note != BLIND {
            let code = |p: &&String| language(p) == of && !begins(p);
            return self.seen.iter().filter(code).any(|p| within(p, folder));
        }
        let kind = manifest(starter(&self.group.run));
        let here = || inside(&self.group.run).is_none_or(|at| within(at, folder));
        kind == "Makefile" || language(kind) == of && here()
    }
}

/// What to try for a project below the top: its name, its command and the file that says so.
type Below = (String, Vec<String>, String);

type Rejection = (String, String);

/// A copy of the project with every file, and what a check opens there.
struct Probe {
    kept: Kept,
    all: Vec<String>,
    laid: BTreeMap<String, Option<Look>>,
    reads: bool,
    lists: bool,
    first_seen: BTreeSet<String>,
}

/// What a check can change of a file. The time it was last read is not in it.
type Look = (SystemTime, u64, fs::Permissions);

fn look(at: &Path) -> Option<Look> {
    let about = fs::symlink_metadata(at).ok()?;
    Some((about.modified().ok()?, about.len(), about.permissions()))
}

impl Probe {
    fn new(room: &Room, id: &str, files: &Files) -> Result<Self> {
        let mut kept = Kept::take(room.memory, id, &[])?;
        // From nothing, or what an earlier try built would not be opened again.
        Kept::clear(&kept.dir, Path::new(""), &[], &mut |_| false)?;
        kept.was = Files::new();
        kept.lay(&room.source, files)?;
        let [reads, lists] = notes(&kept.dir)?;
        let folders = folders(files).into_iter().map(str::to_owned);
        let at = |path: &String| (path.clone(), look(&kept.dir.join(path)));
        let mut probe = Self {
            laid: files.keys().map(at).collect(),
            all: files.keys().cloned().chain(folders).collect(),
            kept,
            reads,
            lists,
            first_seen: BTreeSet::new(),
        };
        probe.mark();
        probe.first_seen = probe.seen();
        Ok(probe)
    }

    /// The same copy for one more check. What the last one left or changed in it goes. In a
    /// repository with many packages, to write all files again takes longer than each check.
    fn again(mut self, room: &Room, files: &Files) -> Result<Self> {
        let (dir, mut was) = (&self.kept.dir, Files::new());
        Kept::clear(dir, Path::new(""), &[], &mut |name| {
            let (Some(id), Some(laid)) = (files.get(name), self.laid.get(name)) else {
                return false;
            };
            let same = laid.is_some() && look(&dir.join(name)) == *laid;
            if same {
                was.insert(name.to_owned(), id.clone());
            }
            same
        })?;
        room.source.lay(dir, &was, files)?;
        for path in files.keys().filter(|path| !was.contains_key(*path)) {
            self.laid.insert(path.clone(), look(&dir.join(path)));
        }
        Ok(self)
    }

    fn mark(&self) {
        self.all
            .iter()
            .filter(|p| self.reads && (self.lists || !p.ends_with('/')))
            .for_each(|p| _ = mark(&self.kept.dir.join(p)));
    }

    fn seen(&self) -> BTreeSet<String> {
        let used = |p: &&String| p.ends_with('/') && !self.lists || opened(&self.kept.dir.join(p));
        self.all.iter().filter(used).cloned().collect()
    }
}

/// A script of a `package.json`, a target of a Makefile or a file of commands.
struct Script {
    /// A variable of a Makefile has a `=` at its end, and a file has none.
    name: String,
    /// Its commands, and what a target needs first.
    runs: Vec<String>,
    from: String,
    /// A file that a rule of a Makefile makes, and that nothing runs there.
    made: bool,
    /// A target that has no commands.
    idle: bool,
}

struct Project<'a> {
    files: &'a Files,
    text: BTreeMap<&'a str, String>,
    package: Value,
    /// Also those in other folders, because one at the top can start them.
    scripts: Vec<Script>,
    found: Vec<Draft>,
    /// What waits until `make test` showed which folders it reads.
    later: Vec<Below>,
    /// What did not become a check, and why.
    left: Vec<Value>,
    /// How the project's own workflow gets its packages.
    install: Vec<String>,
    /// What each way to install packages read. The next check that needs the same
    /// ones gets a copy.
    installed: BTreeMap<Vec<String>, Installed>,
    /// Install commands that already failed, so later checks do not run them again.
    failed_first: BTreeMap<(Vec<String>, Vec<String>), Rejection>,
}

#[derive(Clone)]
struct Installed {
    seen: BTreeSet<String>,
    first_needs: Vec<String>,
    keep: Vec<String>,
}

pub(crate) fn argv(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

/// Keep a folder name in one argument even when it contains spaces.
fn arguments<const N: usize>(words: [&str; N]) -> Vec<String> {
    words.map(str::to_owned).into()
}

pub(crate) fn one_of(word: &str, list: &str) -> bool {
    list.split_whitespace().any(|w| w == word)
}

/// A few lines of what a command said, with the reason.
fn end(log: &str) -> String {
    let news = |l: &&str| !l.trim().is_empty() && !l.starts_with("npm notice");
    let lines: Vec<_> = log.lines().filter(news).collect();
    reason(&lines.join("\n"), 8)
}

pub(crate) fn starts(line: &str, with: &str) -> bool {
    let rest = line.strip_prefix(with);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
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

/// What the steps of a workflow run, and whether in a folder of their own.
fn steps(text: &str) -> Vec<(String, bool)> {
    let bare = |line: &str| line.trim_start_matches([' ', '-']).to_owned();
    let folder = |line: &&str| {
        let line = bare(line);
        let at = line.strip_prefix("working-directory:").map(str::trim);
        at.is_some_and(|at| !matches!(at, "." | "./"))
    };
    let mut steps: Vec<Vec<&str>> = vec![vec![]];
    for line in text.lines() {
        if line.trim_start().starts_with("- ") {
            steps.push(vec![]);
        }
        steps.last_mut().expect("one").push(line);
    }
    let usual = |step: &Vec<&str>| step.iter().any(|l| l.trim() == "defaults:");
    let everywhere = steps.iter().any(|s| usual(s) && s.iter().any(folder));
    let mut out = vec![];
    for step in steps {
        let Some(at) = step.iter().position(|l| bare(l).starts_with("run:")) else {
            continue;
        };
        let (key, said) = step[at].split_once("run:").expect("found above");
        let inside = |l: &&&str| l.trim().is_empty() || l.len() - l.trim_start().len() > key.len();
        let body: Vec<_> = step[at + 1..].iter().take_while(inside).copied().collect();
        let body = match said.trim().chars().next() {
            Some('|') => body.join("\n"),
            Some('>') => body.join(" "),
            _ => said.trim().trim_matches(['"', '\'']).to_owned(),
        };
        out.push((body, everywhere || step.iter().any(folder)));
    }
    out
}

/// The commands of a script, one at a time and without what it only says.
fn parts(script: &str) -> Vec<String> {
    let script = script
        .replace("\\\r\n", " ")
        .replace("\\\n", " ")
        .replace("2>&1", "");
    let lines = script
        .lines()
        .map(|l| l.trim_start_matches(['\t', ' ', '@', '-', '+']));
    let parts = lines
        .filter(|l| !l.starts_with('#'))
        .flat_map(|l| l.split(['&', '|', ';']));
    let parts = parts.map(|p| argv(p).join(" "));
    let says = |p: &String| starts(p, "echo") && !p.contains(['$', '`']);
    parts.filter(|p| !p.is_empty() && !says(p)).collect()
}

/// Is it a Makefile, or a part of one?
fn makes(path: &str) -> bool {
    let part = path.ends_with(".mk") || path.ends_with(".inc");
    // Perl writes one from `Makefile.PL`.
    part || path.to_lowercase().contains("makefile") && !path.ends_with(".PL")
}

/// Whether this target of a Makefile is a file that its rule makes, as with a compiler. The
/// name of a test says then what it is, and not that it runs.
fn made(name: &str, body: &str, phony: &[String]) -> bool {
    let (needs, recipe) = body.split_once('\n').unwrap_or((body, ""));
    let recipe = recipe.replace("$(@)", "$@").replace("${@}", "$@");
    let words: Vec<_> = recipe.split_whitespace().collect();
    let own = |word: &str| word == "$@" || word == name;
    let into = |w: &[&str]| ["-o", ">"].contains(&w[0]) && own(w[1]);
    let close = |w: &&str| {
        ["-o", ">"]
            .iter()
            .any(|to| w.strip_prefix(to).is_some_and(own))
    };
    let writes = words.windows(2).any(into) || words.iter().any(close);
    // Make knows itself how to get from these to a program.
    let source = |w: &str| {
        [".c", ".cc", ".cpp", ".cxx", ".o"]
            .iter()
            .any(|end| w.ends_with(end))
    };
    let known = words.is_empty() && needs.split_whitespace().any(source);
    let runs = |w: &&str| w.strip_prefix("./").is_some_and(own);
    (writes || known) && !words.iter().any(runs) && !phony.iter().any(|other| other == name)
}

/// The targets of a Makefile, each with what it needs and runs, and what its
/// variables hold.
fn targets(text: &str) -> Vec<(String, String)> {
    let (mut out, mut last, mut inside) = (Vec::<(String, String)>::new(), 0, false);
    for line in text.replace("\\\r\n", " ").replace("\\\n", " ").lines() {
        inside &= !line.starts_with("endef");
        // A project can choose another start than a tab, and most take this.
        if inside || line.starts_with(['\t', '>']) {
            for (_, runs) in &mut out[last..] {
                *runs += &format!("\n{line}");
            }
            continue;
        }
        // Behind a `;` it is no comment.
        let plain = line.split('#').next().filter(|_| !line.contains(';'));
        let line = plain.unwrap_or(line);
        inside = line.starts_with("define ");
        // `test: A = b` is a target.
        let (name, value) = line.split_once('=').unwrap_or((line, ""));
        let name = name.trim_end_matches([':', '?', '+', '!', ' ']);
        let new = if inside || line.contains('=') && !name.contains(':') {
            vec![(argv(name).pop().unwrap_or_default() + "=", value.to_owned())]
        } else if let Some((names, needs)) = line.split_once(':') {
            let names = argv(&names.replace('%', "**")).into_iter();
            names.map(|name| (name, needs.to_owned())).collect()
        } else {
            continue;
        };
        last = out.len();
        out.extend(new);
    }
    out
}

/// Does it sound like a check? Then it is worth a word when it is left out.
fn sounds(line: &str) -> bool {
    let first = line.split(' ').next().unwrap_or_default();
    let parsed = words(line).unwrap_or_else(|| argv(line));
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    // As in `vendor/bin/phpunit`, `bundle exec rspec` or `python -m tox`.
    let starter = "bundle exec python python3 -m uvx uv pipx poetry pipenv hatch run php";
    let program = parsed.iter().position(|w| !one_of(w, starter));
    let other = |at: usize| {
        let name = parsed[at].rsplit('/').next().unwrap_or_default();
        one_of(name, LEFT) && more(&parsed[at + 1..].join(" ")).is_none()
    };
    !one_of(first, "test echo printf if elif for while [")
        && !parsed.iter().any(|w| w == "install")
        && (words.any(|w| one_of(w, VERB))
            || TOOLS.split('|').any(|tool| line.contains(tool))
            || program.is_some_and(other))
}

/// A script or target whose name says that it checks, and does nothing else.
fn is_named_a_check(name: &str) -> bool {
    let words: Vec<_> = name.split(|c: char| !c.is_alphanumeric()).collect();
    let (first, last) = (words[0], words[words.len() - 1]);
    (one_of(first, VERB) || one_of(first, NOUN) && one_of(last, VERB))
        && !words.iter().any(|w| one_of(w, OTHER) || one_of(w, MORE))
        && !name.contains([' ', '*', '=', '$'])
}

/// A word that says that a command does more than check.
fn more(run: &str) -> Option<&str> {
    let test = |w: &str| [".test.", ".spec.", "_test."].iter().any(|t| w.contains(t));
    let words = run.split(' ').filter(|w| !w.starts_with('-') && !test(w));
    let mut words = words.flat_map(|w| w.split(|c: char| !c.is_alphanumeric()));
    words.find(|w| one_of(&w.to_lowercase(), MORE))
}

/// Why a command is no check, whatever it is called.
fn unfit(run: &str) -> Option<&'static str> {
    let has = |list: &str| run.split(' ').any(|w| one_of(w, list));
    let bare = THROUGH.split('|').find_map(|t| run.strip_prefix(t));
    let formats = bare
        .unwrap_or(run)
        .split(' ')
        .take(3)
        .any(|w| one_of(w, FORMAT));
    // Jest, Vitest and Bun write snapshots again by `-u`. Mocha only names a style.
    if has("--fix --write --apply --in-place --update --updateSnapshot --install-types")
        || has("-u --update-snapshots") && has("jest vitest bun")
        || formats && (has("-w -i") || !has(LOOK))
    {
        return Some(CHANGES);
    }
    // With `run` it is npm that gets the `-w`, and there it names a workspace.
    let watches = has("watch --watch --watchAll") || has("tsc mocha") && has("-w") && !has("run");
    watches.then_some("It never ends")
}

/// It gets every file and half an hour, until more is known.
fn group(name: &str, run: Vec<String>, fix: Vec<String>) -> Group {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
    let id: String = words.join("-").chars().take(80).collect();
    let group = json!({"id":id,"run":run,"fix":fix,"needs":argv(ALL),"seconds":1800});
    serde_json::from_value(group).expect("a group")
}

/// What to make of a command that starts a tool by itself.
fn tool(run: Vec<String>) -> Result<Group, String> {
    let line = run.join(" ");
    let bare = THROUGH.split('|').find_map(|t| line.strip_prefix(t));
    let bare = bare.unwrap_or(&line);
    let Some(name) = TOOLS.split('|').find(|tool| starts(bare, tool)) else {
        return Err(UNKNOWN.into());
    };
    if let Some(why) = unfit(&line) {
        return Err(why.into());
    }
    let mut fix = vec![];
    if bare.split(' ').take(2).any(|w| one_of(w, FORMAT)) {
        fix = run.iter().filter(|w| !one_of(w, LOOK)).cloned().collect();
        fix.pop_if(|last| last == "--");
        if name == "prettier" {
            fix.push("--write".into());
        }
    }
    Ok(group(name, run, fix))
}

/// The same for a usual command. What builds and then tests needs a shell.
fn usually(line: &str) -> Result<Group, String> {
    let Some(script) = line.strip_prefix(SH) else {
        return tool(argv(line));
    };
    let name = match script.ends_with(NOT_YET) {
        true => "unittest".into(),
        false => format!("{} test", script.split(' ').next().unwrap_or_default()),
    };
    Ok(group(&name, arguments(["sh", "-c", script]), vec![]))
}

/// The program that a command starts, also in a shell.
fn starter(run: &[String]) -> &str {
    match run {
        [sh, flag, script, ..] if sh == "sh" && flag == "-c" => {
            script.split(' ').next().unwrap_or_default()
        }
        _ => &run[0],
    }
}

/// The manifest of what a program works on.
fn manifest(program: &str) -> &'static str {
    match program {
        "cargo" => "Cargo.toml",
        "go" | "staticcheck" | "golangci-lint" => "go.mod",
        "npm" | "npx" | "pnpm" | "yarn" | "bun" | "bunx" | "node" | "eslint" | "tsc"
        | "prettier" | "vitest" | "jest" | "mocha" => "package.json",
        "make" => "Makefile",
        "mvn" | "./mvnw" => "pom.xml",
        "gradle" | "./gradlew" => "build.gradle",
        "sbt" => "build.sbt",
        "dotnet" => "csproj",
        "swift" => "Package.swift",
        "mix" => "mix.exs",
        "php" | "composer" => "composer.json",
        "prove" => "Makefile.PL",
        "bundle" | "rake" => "Rakefile",
        "deno" => "deno.json",
        "dart" | "flutter" => "pubspec.yaml",
        "cmake" | "meson" => "CMakeLists.txt",
        _ => "pyproject.toml",
    }
}

/// Code of a Python project itself, as far as a name can tell.
fn code(path: &str) -> bool {
    let other = "test tests testing testdata unittests conftest doctest doc docs example examples \
        noxfile";
    let mut words = path.split(|c: char| !c.is_ascii_alphanumeric());
    let own = !path.ends_with("setup.py") && !path.ends_with("__init__.py");
    path.ends_with(".py") && own && !words.any(|w| one_of(w, other))
}

/// The language that a file is in, if it holds code or begins a project.
pub(crate) fn language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    let end = name.rsplit_once('.').map_or(name, |(_, end)| end);
    let all = LANGUAGES.iter().copied();
    all.into_iter()
        .find(|words| one_of(name, words) || one_of(end, words))
}

/// A file that only begins a project.
pub(crate) fn begins(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    one_of(
        name,
        "package.json pyproject.toml pom.xml Gemfile Rakefile composer.json go.mod \
         settings.gradle settings.gradle.kts CMakeLists.txt meson.build deno.json deno.jsonc \
         pubspec.yaml",
    ) || STARTS.iter().any(|(start, _)| name == *start)
}

/// Is it there to be installed or tried by a test, and no part of the project itself?
pub(crate) fn aside(folder: &str) -> bool {
    let other = "node_modules vendor fixtures fixture testdata examples example";
    folder.split('/').any(|part| one_of(part, other))
}

/// Whether this folder holds it. The top, which has no name, holds everything.
fn within(path: &str, folder: &str) -> bool {
    Path::new(path).starts_with(folder)
}

/// What tells these to work in a folder.
pub(crate) fn in_folder(program: &str) -> &'static str {
    match program {
        "npm" => "--prefix",
        "pnpm" => "--dir",
        _ => "--cwd",
    }
}

/// The folder below the top that a command works in, if it names one.
pub(crate) fn inside(run: &[String]) -> Option<&str> {
    let at = run.windows(2).find_map(|w| match w[0].as_str() {
        "--prefix" | "--dir" | "--cwd" | "-C" => Some(w[1].as_str()),
        "-c" if w[1].starts_with("cd ") => w[1][3..].split_once(" && ").map(|(folder, _)| folder),
        "--manifest-path" | "-c" => w[1].rsplit_once('/').map(|(folder, _)| folder),
        _ => None,
    });
    at.filter(|at| !at.starts_with(['/', '.', '-']))
}

/// How pytest wants a file with tests to be called.
fn named_a_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("test_") && name.ends_with(".py") || name.ends_with("_test.py")
}

/// Where an app of Django has its tests. Only `manage.py test` looks there.
fn django_file(path: &str) -> bool {
    path == "tests.py" || path.ends_with("/tests.py")
}

/// A file that pytest or `unittest` may look into.
fn python_file(path: &str) -> bool {
    named_a_test(path) || python_test(path).is_some()
}

/// Whether Python code brings in this package.
fn brings(text: &str, what: &str) -> bool {
    // One line can go on in the next, but no comment does.
    let lines = text.lines().map(str::trim);
    let code = lines.filter(|line| !line.starts_with('#'));
    let text = code.collect::<Vec<_>>().join("\n").replace("\\\n", " ");
    let lines = text.lines();
    let mut lines = lines.filter(|l| l.starts_with("import ") || l.starts_with("from "));
    lines.any(|line| line.split([' ', ',', '.']).any(|word| word == what))
}

/// Whether `unittest` cannot run these tests, or finds none: functions, and classes that
/// are no `TestCase`.
pub(crate) fn for_pytest(text: &str) -> bool {
    let plain = |line: &str| {
        let function = ["def test_", "async def test_"];
        function.iter().any(|begin| line.starts_with(begin))
            || line.starts_with("class Test") && !line.contains('(')
    };
    brings(text, "pytest") || !text.contains("TestCase") && text.lines().any(plain)
}

/// A folder where `unittest` looks for tests, and the name of a file in it.
fn python_test(path: &str) -> Option<(&str, &str)> {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    (["tests", "test", ""].contains(&folder) && name.starts_with("test") && name.ends_with(".py"))
        .then_some((folder, name))
}

impl Script {
    /// Every word that can be the name of another, as in `$(MAKE) b` or `npm:b`.
    fn words(&self) -> impl Iterator<Item = &str> {
        let cut = |c: char| c.is_whitespace() || "\"'(){}$=,".contains(c);
        let words = self.runs.iter().flat_map(move |run| run.split(cut));
        let words = words.map(|w| w.trim_start_matches("npm:").trim_start_matches("./"));
        // A row of stars is no pattern, and would take forever as one.
        words.filter(|w| w.contains(char::is_alphanumeric) && !w.contains("***"))
    }
    /// Does this word start it? npm runs `prea` and `posta` around `a`.
    fn answers(&self, word: &str) -> bool {
        let fits = |one: &str, two: &str| matches(one.as_bytes(), two.as_bytes());
        if self.name.is_empty() {
            // Its last name is enough, because the folder may be a variable.
            let last = |path: &str| path.rsplit('/').next().map(str::to_owned);
            return word.contains(['/', '.'])
                && (last(word) == last(&self.from) || fits(word, &self.from));
        }
        let mut around = ["", "pre", "post"].iter();
        around.any(|a| {
            let name = self.name.trim_end_matches('=').strip_prefix(a);
            name.is_some_and(|name| fits(word, name) || fits(name, word))
        })
    }
}

impl<'a> Project<'a> {
    fn new(files: &'a Files, text: BTreeMap<&'a str, String>) -> Self {
        // npm passes over the mark that programs of Windows put in front.
        let json = |text: &String| {
            serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).unwrap_or_default()
        };
        let mut scripts = vec![];
        for (path, body) in &text {
            let mut phony = vec![];
            let all = if path.ends_with("package.json") {
                json(body)["scripts"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    // As `npm init` writes it.
                    .filter(|(_, runs)| !runs.contains("no test specified"))
                    .collect()
            } else if makes(path) {
                let all = targets(body);
                let named = all.iter().filter(|(name, _)| name == ".PHONY");
                phony = named.flat_map(|(_, names)| argv(names)).collect();
                all
            } else if path.ends_with(".py") {
                continue;
            } else if path.ends_with("sh") || body.starts_with("#!") {
                vec![(String::new(), body.clone())]
            } else {
                continue;
            };
            scripts.extend(all.into_iter().map(|(name, runs)| Script {
                made: makes(path) && made(&name, &runs, &phony),
                idle: makes(path) && !runs.contains(['\n', ';']),
                name,
                runs: parts(&runs),
                from: (*path).to_owned(),
            }));
        }
        Self {
            files,
            package: text.get("package.json").map(json).unwrap_or_default(),
            text,
            scripts,
            found: vec![],
            later: vec![],
            left: vec![],
            install: vec![],
            installed: BTreeMap::new(),
            failed_first: BTreeMap::new(),
        }
    }

    fn has(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    /// Whether `unittest` gets to this file from the top. It goes into a folder only if that is a
    /// package.
    fn packaged(&self, path: &str) -> bool {
        let mut ends = path.match_indices('/').map(|(end, _)| &path[..end]);
        ends.all(|folder| self.has(&format!("{folder}/__init__.py")))
    }
    fn says(&self, path: &str, what: &str) -> bool {
        self.text.get(path).is_some_and(|t| t.contains(what))
    }
    fn manager(&self) -> &'static str {
        self.locks("").unwrap_or("npm")
    }
    /// The package manager whose lock file lies in this folder, which ends with a slash.
    fn locks(&self, folder: &str) -> Option<&'static str> {
        let has = |name: &str| self.has(&format!("{folder}{name}"));
        match () {
            () if has("pnpm-lock.yaml") => Some("pnpm"),
            () if has("yarn.lock") => Some("yarn"),
            () if has("bun.lock") || has("bun.lockb") => Some("bun"),
            () => None,
        }
    }

    fn leave(&mut self, runs: &str, from: &str, why: &str, end: &str) {
        let same = |row: &Value| row["runs"] == runs && row["why"] == why;
        if !self.left.iter().any(same) {
            let mut row = json!({"runs":runs,"from":from,"why":why});
            if !end.is_empty() {
                row["end"] = json!(end);
            }
            self.left.push(row);
        }
    }

    fn take(&mut self, found: Result<Group, String>, line: &str, from: &str) {
        let mut group = match found {
            Ok(new) if self.found.iter().any(|d| d.group.run == new.run) => return,
            Ok(new) if alike::count(&self.found) < 64 => new,
            Ok(_) => return self.leave(line, from, FULL, ""),
            Err(why) => return self.leave(line, from, &why, ""),
        };
        let name = group.id.clone();
        let mut names = (2..).map(|n| format!("{name}-{n}"));
        while self.found.iter().any(|d| d.group.id == group.id) {
            group.id = names.next().expect("endless");
        }
        self.found.push(Draft {
            group,
            from: from.to_owned(),
            seconds: 0.0,
            note: "",
            seen: BTreeSet::new(),
        });
    }

    /// One command of a workflow.
    fn command(&self, line: &str) -> Result<Group, String> {
        // As it is called here, and npx downloads nothing.
        let names = [
            ("npx --no-install ", "npx "),
            ("npx ", "npx --no-install "),
            ("python ", "python3 "),
            ("pytest", "python3 -m pytest"),
        ];
        let line = names.iter().fold(line.to_owned(), |line, (was, now)| {
            let rest = line.strip_prefix(was);
            rest.map(|rest| format!("{now}{rest}")).unwrap_or(line)
        });
        let run = words(&line).ok_or(SHELL)?;
        let script = |name| {
            let mut own = self.scripts.iter().filter(|s| s.from == "package.json");
            own.any(|s| s.name == name)
        };
        match run.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["make", name] => self.named("make", name, ""),
            ["npm" | "pnpm" | "yarn" | "bun", "run", name] => self.named(self.manager(), name, ""),
            ["npm" | "pnpm" | "yarn", name] if script(name) => self.named(self.manager(), name, ""),
            _ => tool(run),
        }
    }

    /// A script or target, judged by its name and by all that it starts. The folder is that of a
    /// package below the top.
    fn named(&self, program: &str, name: &str, folder: &str) -> Result<Group, String> {
        let make = program == "make";
        let here = |s: &&Script| match folder {
            "" => !s.from.contains('/') && make != (s.from == "package.json"),
            _ => s.from.strip_prefix(folder) == Some("/package.json"),
        };
        let own = || self.scripts.iter().filter(here);
        let file = |name: &str| own().any(|s| s.name == name && s.made);
        if !own().any(|s| s.name == name) {
            return Err("There is none of this name at the top of the project".into());
        } else if !is_named_a_check(name) {
            return Err(UNKNOWN.into());
        } else if file(name) {
            return Err(MADE.into());
        }
        let mut all: Vec<_> = own().filter(|s| s.answers(name)).collect();
        let mut at = 0;
        while let Some(script) = all.get(at).copied() {
            for next in &self.scripts {
                let new = !all.iter().any(|s| std::ptr::eq(*s, next));
                if new && script.words().any(|w| next.answers(w)) {
                    all.push(next);
                }
            }
            at += 1;
        }
        for run in all.iter().flat_map(|s| &s.runs) {
            if let Some(word) = more(run) {
                return Err(format!("It may do more than check: {word}"));
            } else if let Some(why) = unfit(run) {
                return Err(why.into());
            }
        }
        let starter = "npm pnpm yarn bun run run-s run-p npm-run-all make MAKE";
        let check = |s: &&Script| s.name != name && is_named_a_check(&s.name) && !file(&s.name);
        let other = |w: &str| {
            w.starts_with('-') || one_of(w, starter) || own().filter(check).any(|s| s.answers(w))
        };
        if own()
            .filter(|s| s.name == name)
            .all(|s| s.words().all(other))
        {
            return Err("It only starts other checks".into());
        }
        let only = |s: &Script| s.idle && s.words().all(&file);
        if make && own().filter(|s| s.name == name).all(only) {
            return Err(MADE.into());
        }
        let run = match folder {
            _ if make => vec![program, name],
            "" => vec![program, "run", name],
            _ => vec![program, in_folder(program), folder, "run", name],
        };
        let last = folder.rsplit('/').next().unwrap_or_default();
        let title = format!("{program} {last} {name}");
        Ok(group(
            &title,
            run.into_iter().map(str::to_owned).collect(),
            vec![],
        ))
    }

    /// Everything that the project says it runs.
    fn look(&mut self) {
        let node = "package.json";
        if self.has(node) && !self.package.is_object() {
            let why = "Its scripts are unknown, because it is not a JSON object";
            self.leave(node, node, why, "");
        } else if self.has(node)
            && !self.package["scripts"].is_null()
            && !self.package["scripts"].is_object()
        {
            let why = "Its scripts are unknown, because `scripts` is not a JSON object";
            self.leave(node, node, why, "");
        }
        let flows = self.text.iter().filter(|(p, _)| p.starts_with(".github/"));
        let flows: Vec<_> = flows.map(|(p, t)| (*p, steps(t))).collect();
        for (from, steps) in flows {
            for (script, mut apart) in steps {
                for line in parts(&script) {
                    apart |= starts(&line, "cd");
                    if sounds(&line) {
                        let found = if apart {
                            Err(APART.into())
                        } else {
                            self.command(&line)
                        };
                        self.take(found, &line, from);
                    }
                    if let Some(run) = words(&line).filter(|run| !apart && run[0] == self.manager())
                        && let [_, verb, flags @ ..] = run.as_slice()
                        && self.install.is_empty()
                        && one_of(verb, "ci install")
                        && flags
                            .iter()
                            .all(|f| f.starts_with("--") && f != "--global" && !f.contains('='))
                    {
                        self.install = run;
                    }
                }
            }
        }
        let own = self.scripts.iter().filter(|s| !s.from.contains('/'));
        let own = own.filter(|s| is_named_a_check(&s.name) && !s.made);
        let own: Vec<_> = own.map(|s| (s.name.clone(), s.from.clone())).collect();
        for (name, from) in own {
            let node = from == "package.json";
            let program = if node { self.manager() } else { "make" };
            let line = format!("{program} {}{name}", if node { "run " } else { "" });
            self.take(self.named(program, &name, ""), &line, &from);
        }
        self.packages();
        let before = self.found.len();
        // What is usual, where nothing of its own runs the tests.
        for mut lines in self.usual() {
            lines.retain(|(line, _)| {
                let line = line.strip_prefix(SH).unwrap_or(line);
                let kind = manifest(line.split(' ').next().unwrap_or_default());
                let tests = |d: &Draft| {
                    let of = manifest(starter(&d.group.run));
                    d.group.id.contains("test") && (of == kind || of == "Makefile")
                };
                !self.found.iter().any(tests)
            });
            for (line, from) in lines {
                self.take(usually(&line), &line, from);
            }
        }
        self.below();
        // Commands of its own can find tests in another way, and so can settings.
        let python = |d: &Draft| {
            let kind = manifest(starter(&d.group.run));
            d.group.id.contains("test") && one_of(kind, "pyproject.toml Makefile")
        };
        let (own, new) = self.found.split_at(before);
        if self.pytest_settings().is_none() && !own.iter().any(python) {
            let new = new.iter().filter(|d| python(d));
            let lines: Vec<_> = new.map(|d| d.group.run.join(" ")).collect();
            self.unseen(&lines);
        }
    }

    fn pytest_settings(&self) -> Option<&'static str> {
        let settings = ["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"];
        settings.into_iter().find(|p| self.says(p, "pytest"))
    }

    /// What usually runs the tests at the top, and the file there that says so. Of two for one
    /// language, the second is for where the first is not.
    fn usual(&self) -> Vec<Vec<(String, &'a str)>> {
        let all = if self.says("Cargo.toml", "[workspace") {
            " --workspace"
        } else {
            ""
        };
        let unittest = self.unittest();
        let pytest = self.pytest_settings();
        let pytest = pytest.or_else(|| self.pytest(!unittest.is_empty()));
        // Those of a project of its own do not find its code from here.
        let pytest = pytest.filter(|from| self.python_below(from).is_none());
        let mut usual = vec![
            vec![(format!("cargo test{all}"), "Cargo.toml")],
            vec![("go test ./...".into(), "go.mod")],
            Vec::from_iter(pytest.map(|from| ("python3 -m pytest".into(), from))),
            unittest,
        ];
        usual
            .iter_mut()
            .for_each(|lines| lines.retain(|(_, from)| self.has(from)));
        usual.extend(self.usual_elsewhere());
        usual.extend(self.not_yet());
        usual
    }

    /// The same for a language without any test. These two find a first one by its name.
    fn not_yet(&self) -> Vec<Vec<(String, &'a str)>> {
        let all = |ends: &'static str| {
            let of = move |path: &&&String| {
                let end = path.rsplit_once('.').map_or("", |(_, end)| end);
                one_of(end, ends) && !aside(path)
            };
            self.files
                .keys()
                .filter(move |path| of(&path))
                .map(String::as_str)
        };
        let test = |path: &str| {
            let mut words = path.split(|c: char| !c.is_ascii_alphanumeric());
            words.any(|word| one_of(word, "test tests spec specs"))
        };
        // What runs the tests is known then. npm puts a line of its own there for none.
        let known = self
            .scripts
            .iter()
            .filter(|script| script.name.contains("test"));
        let none = |run: &String| run.contains("no test specified");
        if known
            .into_iter()
            .any(|script| !script.runs.iter().any(none))
        {
            return vec![];
        }
        // A few scripts in the project of another language are no project.
        let of = |like: &str| {
            let top = self
                .files
                .keys()
                .filter(|path| !path.contains('/') && begins(path));
            let all: Vec<_> = top.map(|path| language(path)).collect();
            all.is_empty() || all.contains(&language(like))
        };
        let mut lines = vec![];
        let found = |path: &&str| code(path) && self.packaged(path);
        if let Some(from) = all("py").find(found)
            && !all("py").any(test)
            // Django starts its tests in another way.
            && !self.has("manage.py")
            && of("a.py")
        {
            lines.push((format!("{SH}python3 -m unittest{NOT_YET}"), from));
        }
        let own = ["dependencies", "devDependencies"].iter().any(|key| {
            let all = self.package[*key].as_object().into_iter().flatten();
            all.into_iter()
                .any(|(name, _)| one_of(name, "vitest jest mocha ava tap jasmine"))
        });
        // It reads no other kind of script by itself.
        if let Some(from) = all("js mjs cjs").find(|path| !path.contains(".config."))
            && !own
            && of("a.js")
            && !all("js mjs cjs jsx ts mts cts tsx").any(test)
            && all("ts mts cts tsx").next().is_none()
        {
            lines.push(("node --test".into(), from));
        }
        lines.into_iter().map(|line| vec![line]).collect()
    }

    /// The same for languages whose tools Spool knows by their usual command alone.
    fn usual_elsewhere(&self) -> Vec<Vec<(String, &'a str)>> {
        let top = |fits: &dyn Fn(&str) -> bool| {
            let mut all = self.files.keys().filter(|path| !path.contains('/'));
            all.find(|path| fits(path)).map(String::as_str)
        };
        let named = |names: &str| top(&|path| one_of(path, names));
        // A project brings the version that it is built with.
        let own = |script: &str, program: &str| match self.has(script) {
            true => format!("./{script}"),
            false => program.to_owned(),
        };
        let says = |what: &str| self.says("composer.json", what);
        let php = match () {
            () if says("pestphp/pest") => Some("php vendor/bin/pest"),
            () if says("phpunit/phpunit") => Some("php vendor/bin/phpunit"),
            () => self.composer().then_some("composer test"),
        };
        let bundle = if self.has("Gemfile") {
            "bundle exec "
        } else {
            ""
        };
        let specs = self.has(".rspec") || self.files.keys().any(|path| path.ends_with("_spec.rb"));
        let ruby = match (specs, self.says("Rakefile", "TestTask")) {
            (true, _) => named("Gemfile").map(|from| ("bundle exec rspec".to_owned(), from)),
            (_, true) => named("Rakefile").map(|from| (format!("{bundle}rake test"), from)),
            _ => None,
        };
        let build = self.build();
        let ctest = self.says("CMakeLists.txt", "enable_testing")
            || self.says("CMakeLists.txt", "include(CTest)");
        let cmake = format!(
            "{SH}cmake -S . -B {build} && cmake --build {build} --parallel 4 && \
             ctest --test-dir {build} --output-on-failure"
        );
        let meson = format!("{SH}meson setup {build} && meson test -C {build} --print-errorlogs");
        let deno = named("deno.json deno.jsonc").map(|from| {
            let own = self
                .text
                .get(from)
                .and_then(|text| serde_json::from_str(text).ok());
            let own: Value = own.unwrap_or_default();
            let task = !own["tasks"]["test"].is_null();
            (
                if task { "deno task test" } else { "deno test" }.to_owned(),
                from,
            )
        });
        let dart = match self.says("pubspec.yaml", "sdk: flutter") {
            true => "flutter test",
            false => "dart test",
        };
        let solution = |path: &str| [".sln", ".slnx"].iter().any(|end| path.ends_with(end));
        let project = |path: &str| [".csproj", ".fsproj"].iter().any(|end| path.ends_with(end));
        let usual = [
            named("pom.xml").map(|from| (own("mvnw", "mvn") + " -B test", from)),
            named("build.gradle build.gradle.kts settings.gradle settings.gradle.kts")
                .map(|from| (own("gradlew", "gradle") + " test", from)),
            named("build.sbt").map(|from| ("sbt test".into(), from)),
            top(&solution)
                .or_else(|| top(&project))
                .map(|from| ("dotnet test".into(), from)),
            named("Package.swift").map(|from| ("swift test".into(), from)),
            named("mix.exs").map(|from| ("mix test".into(), from)),
            named("CMakeLists.txt")
                .filter(|_| ctest)
                .map(|from| (cmake, from)),
            named("meson.build").map(|from| (meson, from)),
            deno,
            named("pubspec.yaml").map(|from| (dart.into(), from)),
            php.and_then(|run| Some((run.to_owned(), named("composer.json")?))),
            self.perl().map(|from| ("prove -lr t".to_owned(), from)),
            ruby,
        ];
        // Without any code there is nothing to test.
        let code = |from: &str| {
            let of = language(from);
            let mut all = self.files.keys();
            all.any(|path| language(path) == of && !begins(path))
        };
        let usual = usual.map(|one| Vec::from_iter(one.filter(|(_, from)| code(from))));
        usual.into()
    }

    /// Whether `composer.json` has a script `test` that does nothing but check.
    fn composer(&self) -> bool {
        let text = self.text.get("composer.json");
        let all = text.and_then(|text| serde_json::from_str::<Value>(text).ok());
        let all = all.unwrap_or_default();
        let (mut names, mut at) = (vec!["test".to_owned()], 0);
        while let Some(name) = names.get(at).cloned() {
            let runs = match &all["scripts"][&name] {
                Value::String(one) => vec![one.as_str()],
                Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
                // Of Composer itself, as `@php`, or of nobody.
                _ if at > 0 => vec![],
                _ => return false,
            };
            for run in runs.iter().flat_map(|run| parts(run)) {
                if more(&run).is_some() || unfit(&run).is_some() {
                    return false;
                }
                let other = run.split(' ').next().and_then(|w| w.strip_prefix('@'));
                names.extend(
                    other
                        .filter(|w| !names.iter().any(|n| n == w))
                        .map(str::to_owned),
                );
            }
            at += 1;
        }
        true
    }

    /// What begins a project in Perl whose tests need nothing built. One with code in C does.
    fn perl(&self) -> Option<&'a str> {
        let mut all = self.files.keys();
        let tests = all.any(|path| path.starts_with("t/") && path.ends_with(".t"));
        let built = self.files.keys().any(|path| path.ends_with(".xs"));
        let begins = |path: &&String| one_of(path, "Makefile.PL Build.PL cpanfile");
        let from = self.files.keys().find(begins);
        let test = || self.files.keys().find(|path| path.ends_with(".t"));
        from.or_else(test)
            .filter(|_| tests && !built)
            .map(String::as_str)
    }

    /// A folder for what CMake and Meson build, without a file of the project in it.
    fn build(&self) -> &'static str {
        let taken = self.files.keys().any(|path| path.starts_with("build/"));
        if taken { "build-tests" } else { "build" }
    }

    /// The folder of the Python project below the top that this file belongs to, and the file
    /// there that holds its settings. Nothing if the top is a Python project, too.
    fn python_below(&self, path: &str) -> Option<(&str, &str)> {
        let settings = ["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"];
        if settings.iter().any(|name| self.has(name)) {
            return None;
        }
        let ends = path.rmatch_indices('/').map(|(end, _)| &path[..end]);
        ends.into_iter().find_map(|folder| {
            let own = |name: &&str| self.has(&format!("{folder}/{name}"));
            let name = settings.iter().find(|name| own(name))?;
            let (at, _) = self.files.get_key_value(&format!("{folder}/{name}"))?;
            Some((&at[..folder.len()], at.as_str()))
        })
    }

    /// A workspace with a package at its root otherwise tests only that package.
    /// Keep the project's own choice of members when it made one.
    fn all_members(&self, folder: &str, from: &str) -> bool {
        let Some(text) = self.text.get(from) else {
            return false;
        };
        let mut workspace = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            let table = line.strip_prefix('[').and_then(|s| s.strip_suffix(']'));
            workspace |= table.is_some_and(|name| name.trim() == "workspace");
            // Quoted keys may spell default-members with escapes.
            if let Some((key, _)) = line.split_once('=')
                && (key.contains("default-members") || key.contains('\\'))
            {
                return false;
            }
        }
        if !workspace {
            return false;
        }
        // A workflow may name one of the member manifests. For a script or
        // a step with its own working directory we cannot tell which one.
        let chosen = self.found.iter().any(|d| {
            let run = &d.group.run;
            d.group.id.starts_with("cargo-")
                && d.group.id.contains("test")
                && inside(run).is_none_or(|at| Path::new(at).starts_with(folder))
        });
        let scripts = self
            .scripts
            .iter()
            .flat_map(|s| s.runs.iter().map(String::as_str));
        let left = self.left.iter().filter_map(|row| row["runs"].as_str());
        !chosen
            && !scripts.chain(left).any(|line| {
                let mut words = line.split(|c: char| !c.is_ascii_alphanumeric());
                words.any(|w| w.eq_ignore_ascii_case("cargo"))
                    && words.any(|w| one_of(w, "test nextest"))
            })
    }

    /// The same for projects of their own below the top, if none of their kind is above them.
    fn below(&mut self) {
        let mut runs = vec![];
        for kind in ["go.mod", "Cargo.toml"] {
            for folder in self.starts(kind).filter(|folder| !folder.is_empty()) {
                let from = format!("{folder}/{kind}");
                let all = kind == "Cargo.toml" && self.all_members(folder, &from);
                let mut run = if kind == "go.mod" {
                    arguments(["go", "-C", folder, "test", "./..."])
                } else {
                    arguments(["cargo", "test", "--manifest-path", &from])
                };
                run.extend(all.then(|| "--workspace".to_owned()));
                runs.push((format!("{} test {folder}", run[0]), run, from));
            }
        }
        let mut done = BTreeSet::new();
        for (path, text) in self.text.iter().filter(|(path, _)| python_file(path)) {
            let Some((folder, settings)) = self.python_below(path) else {
                continue;
            };
            if for_pytest(text) && !aside(folder) && done.insert(folder) {
                let mut run = argv("python3 -m pytest -c");
                run.extend([settings.to_owned(), folder.to_owned()]);
                if !self.says(settings, "pythonpath") {
                    // As if it began in that folder. Settings count from there.
                    run.extend(["-o".into(), "pythonpath=. src".into()]);
                }
                runs.push((format!("pytest {folder}"), run, settings.to_owned()));
            }
        }
        // Pytest runs those of `unittest` too.
        let all = |d: &Draft| starts(&d.group.run.join(" "), "python3 -m pytest");
        if !self
            .found
            .iter()
            .any(|d| all(d) && inside(&d.group.run).is_none())
        {
            let own = self.unittest_below().into_iter();
            let own = own.filter(|(folder, ..)| !done.contains(&**folder));
            runs.extend(own.map(|(folder, script, from)| {
                let run = arguments(["sh", "-c", &script]);
                (format!("unittest {folder}"), run, from)
            }));
        }
        let make = |d: &Draft| starter(&d.group.run) == "make" && d.group.id.contains("test");
        let make = self.found.iter().any(make);
        for below in runs {
            let run = &below.1;
            if self.found.iter().any(|d| {
                manifest(starter(&d.group.run)) == manifest(starter(run))
                    && inside(&d.group.run) == inside(run)
            }) {
                continue;
            } else if make {
                self.later.push(below);
            } else {
                self.take_below(below);
            }
        }
    }

    fn take_below(&mut self, (name, run, from): Below) {
        let line = run.join(" ");
        self.take(Ok(group(&name, run, vec![])), &line, &from);
    }

    /// The folders where a file of this name begins a project, without those inside of another.
    fn starts(&self, name: &str) -> impl Iterator<Item = &'a str> + use<'a> {
        let mut out: Vec<&str> = vec![];
        let here = |path: &'a str| match path.strip_suffix(name)? {
            "" => Some(""),
            folder => folder.strip_suffix('/'),
        };
        let mut all: Vec<_> = self.files.keys().filter_map(|path| here(path)).collect();
        all.sort_unstable_by_key(|folder| folder.len());
        for folder in all {
            let above = |out: &&str| {
                out.is_empty()
                    || folder
                        .strip_prefix(*out)
                        .is_some_and(|rest| rest.starts_with('/'))
            };
            if !aside(folder) && !out.iter().any(above) {
                out.push(folder);
            }
        }
        out.into_iter()
    }

    /// After the first tries: what is usual at the top for a language that none of these checks
    /// read, as when `make test` turned out to run something else. Below the top, what none of
    /// their tests read in its folder.
    fn fill(&mut self, drafts: &[Draft], tried: &[Vec<String>]) {
        for (line, from) in self.usual().into_iter().flatten() {
            let run = match line.strip_prefix(SH) {
                Some(script) => arguments(["sh", "-c", script]),
                None => argv(&line),
            };
            let of = language(manifest(starter(&run)));
            let own = |p: &&String| {
                language(p) == of && !begins(p) && (of != language("a.py") || code(p))
            };
            if self.files.keys().any(|p| own(&p))
                && !drafts.iter().any(|d| d.reads(of, "", true))
                && !tried.iter().any(|was| was.starts_with(&run))
            {
                self.take(usually(&line), &line, from);
            }
        }
        for below in std::mem::take(&mut self.later) {
            // A script begins with `cd`, and only tests in Python are run by one.
            let of = language(manifest(starter(&below.1))).or_else(|| language("a.py"));
            let folder = inside(&below.1).unwrap_or_default();
            let mut tests = drafts.iter().filter(|d| d.group.id.contains("test"));
            if !tests.any(|d| d.reads(of, folder, true)) {
                self.take_below(below);
            }
        }
        // It runs the tests of `unittest` too, and can leave out those that fail.
        let (one, other) = ("python3 -m unittest", "python3 -m pytest");
        let was = |with: &str| tried.iter().any(|run| starts(&run.join(" "), with));
        let read = |d: &Draft| d.seen.iter().any(|path| code(path));
        if was(one)
            && !was(other)
            && !drafts.iter().any(read)
            && let Some((_, from)) = self.unittest().into_iter().next()
        {
            self.take(tool(argv(other)), other, from);
        }
    }

    /// Names what begins a project here and is read by no check, or nobody would miss it. Before
    /// anything ran, the commands alone say what they are about.
    fn unread(&mut self, drafts: &[Draft], ran: bool) {
        for (name, line) in STARTS {
            let of = language(name).or_else(|| language("a.py"));
            for folder in self.starts(name).collect::<Vec<_>>() {
                let read = drafts.iter().any(|d| d.reads(of, folder, ran));
                let from = match folder {
                    "" => (*name).to_owned(),
                    _ => format!("{folder}/{name}"),
                };
                let mut words = line.split(' ');
                let program = words.find(|w| !one_of(w, "bundle exec python3"));
                let program = program.unwrap_or(line);
                // The project's own command for it, as in `./gradlew build`.
                let said = |row: &Value| {
                    let runs = row["runs"].as_str().unwrap_or_default();
                    row["from"] == from.as_str() || folder.is_empty() && runs.contains(program)
                };
                let code = self
                    .files
                    .keys()
                    .any(|p| within(p, folder) && language(p) == of && !begins(p));
                if code && !read && !self.left.iter().any(said) {
                    self.leave(line, &from, UNREAD, "");
                }
            }
        }
    }

    /// The tests of the packages below the top, where nothing at the top runs any of them.
    fn packages(&mut self) {
        let node = |d: &Draft| {
            manifest(starter(&d.group.run)) == "package.json" && d.group.id.contains("test")
        };
        if self.found.iter().any(node) {
            return;
        }
        let below = self.scripts.iter().filter_map(|script| {
            let folder = script.from.strip_suffix("/package.json")?;
            (one_of("test", &script.name.replace(':', " ")) && !aside(folder))
                .then(|| (folder.to_owned(), script.name.clone(), script.from.clone()))
        });
        for (folder, name, from) in below.collect::<Vec<_>>() {
            let program = self.locks(&format!("{folder}/"));
            let program = program.unwrap_or_else(|| self.manager());
            let line = format!("{program} run {name} in {folder}");
            self.take(self.named(program, &name, &folder), &line, &from);
        }
    }

    /// What says that the tests are for pytest, where its settings do not. In a folder with
    /// something else, such as an example, that counts only without any other tests.
    fn pytest(&self, others: bool) -> Option<&'a str> {
        let says = |(path, text): &(&&str, &String)| {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let top = folder.split('/').next().unwrap_or_default();
            if others && !["", "tests", "test", "requirements"].contains(&top) {
                false
            } else if name.ends_with(".txt") {
                text.lines().any(|line| line.starts_with("pytest"))
            } else {
                name == "conftest.py" || python_file(path) && for_pytest(text)
            }
        };
        self.text.iter().find(says).map(|(path, _)| *path)
    }

    /// Name the tests of Python that none of these commands finds, a line for each folder.
    /// Nobody would miss them.
    fn unseen(&mut self, lines: &[String]) {
        let pytest = lines.iter().any(|line| starts(line, "python3 -m pytest"));
        // It goes into a folder only if that is a package.
        let finds = |line: &String, path: &str| {
            let start = line.split(" -s ").nth(1).and_then(|l| l.split(' ').next());
            let way = line.strip_prefix(SH).and_then(|l| l.strip_prefix("cd "));
            let way = way.and_then(|l| Some(l.split_once(" && ")?.0));
            let start = way.into_iter().chain(start);
            let start: String = start.map(|folder| format!("{folder}/")).collect();
            path.strip_prefix(&start).is_some_and(|rest| {
                let ends = rest.match_indices('/').map(|(n, _)| start.len() + n);
                let mut folders = ends.map(|end| format!("{}/__init__.py", &path[..end]));
                folders.all(|own| self.has(&own))
                    && path
                        .rsplit('/')
                        .next()
                        .is_some_and(|n| n.starts_with("test"))
            })
        };
        let mut missed: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let named = |path: &str| python_file(path) || django_file(path);
        for (path, text) in self.text.iter().filter(|(path, _)| named(path)) {
            let own = text.contains("TestCase") && text.contains("def test");
            let why = match pytest {
                true if own && !named_a_test(path) => UNSEEN,
                false if for_pytest(text) => PLAIN,
                false if own && !lines.iter().any(|line| finds(line, path)) => UNSEEN,
                _ => continue,
            };
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            missed.entry((folder, why)).or_default().push(*path);
        }
        for ((_, why), paths) in missed {
            let runs = match paths.len() {
                1 => paths[0].to_owned(),
                n => format!("{} and {} more beside it", paths[0], n - 1),
            };
            self.leave(&runs, paths[0], why, "");
        }
    }

    /// The tests of a Python project that needs nothing but Python, a line for each folder
    /// that has some, and a file there that says so.
    fn unittest(&self) -> Vec<(String, &'a str)> {
        let folder = |path| match python_test(path) {
            Some((folder, _)) => Some(folder),
            // Those inside of a package are found from the top.
            None => (named_a_test(path) && !aside(path) && self.packaged(path)).then_some(""),
        };
        let own = self.text.iter().filter_map(|(path, text)| {
            let folder = folder(path)?;
            brings(text, "unittest").then_some((folder, *path))
        });
        let own = BTreeMap::from_iter(own);
        let package = |folder: &str| self.has(&format!("{folder}/__init__.py"));
        let line = |(&folder, &from): (&&str, &&'a str)| {
            let line = match folder {
                "" => "python3 -m unittest".into(),
                // It is found from the top too.
                _ if package(folder) && own.contains_key("") => return None,
                // Its files are part of a package, so they can import each other.
                _ if package(folder) => format!("python3 -m unittest discover -s {folder} -t ."),
                _ => format!("python3 -m unittest discover -s {folder}"),
            };
            Some((line, from))
        };
        own.iter().filter_map(line).collect()
    }

    /// The folders below the top with tests for `unittest` that it does not find from there. Each
    /// with a command that runs them in the folder of their project, where they find its code, and
    /// the file that begins it.
    fn unittest_below(&self) -> Vec<(String, String, String)> {
        let package = |at: &str| self.has(&format!("{at}/__init__.py"));
        let mut out = BTreeMap::new();
        for (path, text) in &self.text {
            let (at, name) = path.rsplit_once('/').unwrap_or(("", path));
            let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
            if !(name.starts_with("test") && name.ends_with(".py") && at.chars().all(plain))
                || !brings(text, "unittest")
                || for_pytest(text)
                || aside(at)
                || django_file(path)
                || python_test(path).is_some()
                || self.packaged(path)
            {
                continue;
            }
            let mut ends = at.rmatch_indices('/').map(|(end, _)| &at[..end]);
            let tests = |at: &&str| one_of(at.rsplit('/').next().unwrap_or(at), "tests test");
            // What holds the folder with the tests, and is no package itself.
            let tests = std::iter::once(at).chain(ends.clone()).find(tests);
            let long = tests.map_or(at.len(), |at| at.rfind('/').unwrap_or(0));
            let all = std::iter::once(at).chain(&mut ends);
            let base = all.into_iter().find(|at| at.len() <= long && !package(at));
            let Some(base) = base.filter(|_| long > 0) else {
                continue;
            };
            let mut start = at;
            while let Some(above) = start.rfind('/').map(|end| &start[..end])
                && above.len() > base.len()
                && package(start)
            {
                start = above;
            }
            let own = start[base.len()..].trim_start_matches('/');
            let run = match own {
                "" => String::new(),
                _ if package(start) => format!(" discover -s {own} -t ."),
                _ => format!(" discover -s {own}"),
            };
            // As if its packages were installed.
            let src = format!("{base}/src/");
            let src = self
                .files
                .range(src.clone()..)
                .take_while(|(path, _)| path.starts_with(&src));
            let src = match src.into_iter().any(|(path, _)| path.ends_with(".py")) {
                true if !own.starts_with("src") => "PYTHONPATH=src ",
                _ => "",
            };
            let begins = "pyproject.toml setup.py setup.cfg requirements.txt";
            let mut begins = begins.split(' ').map(|name| format!("{base}/{name}"));
            let from = begins.find(|path| self.has(path));
            out.entry((base.to_owned(), own.to_owned()))
                .or_insert_with(|| {
                    let script = format!("cd {base} && {src}python3 -m unittest{run}");
                    (script, from.unwrap_or_else(|| (*path).to_owned()))
                });
        }
        let out = out.into_iter();
        out.map(|((base, _), (script, from))| (base, script, from))
            .collect()
    }

    /// What it takes to run at all.
    fn prepare(&self, group: &mut Group) {
        // Nobody can tell what a target of a Makefile calls.
        let (line, kind) = (group.run.join(" "), manifest(starter(&group.run)));
        let folder = inside(&group.run).map(|folder| format!("{folder}/"));
        let folder = folder.unwrap_or_default();
        let uses =
            |of: &str| (kind == of || kind == "Makefile") && self.has(&format!("{folder}{of}"));
        if uses("Cargo.toml") && !starts(&line, "cargo fmt") {
            group.keep = vec![format!("{folder}target")];
            // One that is not in Git is made once and stays.
            let lock = format!("{folder}Cargo.lock");
            if !self.has(&lock) {
                group.keep.push(lock);
            }
            group.cores = 4;
        }
        if uses("go.mod") {
            group.first = match folder.strip_suffix('/') {
                Some(folder) => arguments(["go", "-C", folder, "mod", "download"]),
                None => argv("go mod download"),
            };
            // Go remembers what it built there.
            group.env = argv("HOME");
            group.cores = 4;
        }
        self.prepare_elsewhere(group, kind);
        let packages = ["dependencies", "devDependencies", "workspaces"];
        let members = self.manager() == "pnpm" && self.has("pnpm-workspace.yaml");
        let shared = members || !self.package["workspaces"].is_null();
        let own = self.text.get(format!("{folder}package.json").as_str());
        let own = own.and_then(|text| serde_json::from_str::<Value>(text).ok());
        let own = own.unwrap_or_default();
        if !folder.is_empty() && uses("package.json") && !shared {
            // It has its packages in its own folder.
            if packages.iter().any(|k| !own[k].is_null()) {
                let program = self.locks(&folder);
                let program = program.unwrap_or_else(|| self.manager());
                let at = folder.trim_end_matches('/');
                group.keep.push(format!("{folder}node_modules"));
                group.first = match program {
                    "npm" if self.has(&format!("{folder}package-lock.json")) => {
                        arguments(["npm", "ci", "--prefix", at])
                    }
                    "npm" => arguments(["npm", "install", "--prefix", at, "--no-package-lock"]),
                    "pnpm" => arguments(["pnpm", "--dir", at, "install", "--frozen-lockfile"]),
                    "yarn" if self.has(&format!("{folder}.yarnrc.yml")) => {
                        arguments(["yarn", "--cwd", at, "install", "--immutable"])
                    }
                    other => arguments([other, "--cwd", at, "install", "--frozen-lockfile"]),
                };
            }
        } else if self.has("package.json")
            && (kind == "package.json" || kind == "Makefile")
            && (members || packages.iter().any(|k| !self.package[k].is_null()))
        {
            group.keep.push("node_modules".into());
            group.first = match self.manager() {
                _ if !self.install.is_empty() => self.install.clone(),
                "npm" if self.has("package-lock.json") => argv("npm ci"),
                "npm" => argv("npm install --no-package-lock"),
                "yarn" if self.has(".yarnrc.yml") => argv("yarn install --immutable"),
                other => argv(&format!("{other} install --frozen-lockfile")),
            };
        }
        let set = argv(NET)
            .into_iter()
            .filter(|n| std::env::var_os(n).is_some());
        group.env.extend(set);
        let package = |p: &String| p.starts_with("src/") && p.ends_with("/__init__.py");
        if starts(&line, "python3 -m pytest")
            && folder.is_empty()
            && self.files.keys().any(package)
            && !self.text.values().any(|t| t.contains("pythonpath"))
        {
            // Or it would test an installed copy of the project.
            group.run.extend(argv("-o pythonpath=src"));
        }
    }

    /// The same for the tools of `usual_elsewhere`. All of them find their packages by `HOME`.
    fn prepare_elsewhere(&self, group: &mut Group, kind: &str) {
        // What each part of the project builds lies beside the file that begins it.
        let beside = |begins: &dyn Fn(&str) -> bool, made: &[&str]| {
            let all = self.files.keys().filter(|path| begins(path));
            let folders = all.map(|path| path.rfind('/').map_or("", |end| &path[..=end]));
            let made = folders.flat_map(|at| made.iter().map(move |name| format!("{at}{name}")));
            let tracked = |folder: &String| self.files.keys().any(|path| path.starts_with(folder));
            let made: BTreeSet<_> = made.filter(|folder| !tracked(folder)).collect();
            Vec::from_iter(made)
        };
        let name = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
        let (keep, set) = match kind {
            "pom.xml" => (beside(&|path| name(path) == kind, &["target"]), JAVA),
            "build.gradle" => {
                // What stays behind for the next build would hold on to this folder.
                group.run.push("--no-daemon".into());
                let begins = |path: &str| name(path).starts_with(kind);
                let mut keep = beside(&begins, &["build"]);
                keep.push(".gradle".into());
                (keep, JAVA)
            }
            "build.sbt" => (argv("target project/target"), JAVA),
            "csproj" => {
                let begins = |path: &str| path.ends_with(".csproj") || path.ends_with(".fsproj");
                (beside(&begins, &["bin", "obj"]), "DOTNET_ROOT")
            }
            "Package.swift" => (argv(".build"), ""),
            "mix.exs" => {
                group.first = argv("mix deps.get");
                group.first_needs = argv("mix.exs mix.lock");
                (argv("deps _build"), "")
            }
            "composer.json" => {
                group.first = argv("composer install --no-interaction --no-progress");
                group.first_needs = argv("composer.json composer.lock");
                // As root it starts nothing without that.
                (argv("vendor"), "COMPOSER_ALLOW_SUPERUSER COMPOSER_HOME")
            }
            "Rakefile" => (vec![], "GEM_HOME GEM_PATH BUNDLE_PATH"),
            "Makefile.PL" => (vec![], "PERL5LIB PERL_LOCAL_LIB_ROOT"),
            "CMakeLists.txt" => (
                argv(self.build()),
                "CC CXX CMAKE_PREFIX_PATH PKG_CONFIG_PATH",
            ),
            "deno.json" => (vec![], "DENO_DIR"),
            "pubspec.yaml" => {
                group.first = argv(&format!("{} pub get", group.run[0]));
                group.first_needs = argv("pubspec.yaml pubspec.lock");
                (argv(".dart_tool"), "PUB_CACHE")
            }
            _ => return,
        };
        group.keep = keep;
        group.env = argv("HOME");
        let set = argv(set).into_iter();
        group
            .env
            .extend(set.filter(|name| std::env::var_os(name).is_some()));
        if !one_of(kind, "composer.json Rakefile Makefile.PL") {
            group.cores = 4;
        }
    }

    /// What its packages are made from, and all that came with them. While the
    /// first stays the same, nobody has to install them again.
    fn once(&self, group: &mut Group, seen: &BTreeSet<String>, dir: &Path) -> Result<()> {
        let mut from: Vec<_> = seen.iter().filter(|p| !p.ends_with('/')).cloned().collect();
        let mine = |p: &String| p.ends_with("/package.json");
        if from.iter().any(mine) {
            from.retain(|p| p != "package.json" && !mine(p));
            from.push("**/package.json".into());
        }
        // Settings count from the moment they are there.
        let settings = match self.manager() {
            "pnpm" => ".npmrc pnpm-workspace.yaml",
            "yarn" => ".npmrc .yarnrc.yml",
            "bun" => ".npmrc bunfig.toml",
            _ => ".npmrc",
        };
        from.extend(argv(settings).into_iter().filter(|p| !seen.contains(p)));
        let mut keep = vec![];
        added(dir, "", self.files, &folders(self.files), &mut keep)?;
        keep.retain(|name| !group.keep.contains(name));
        // An install that reads or writes all over the project is more than that.
        if from.len() <= 32 && keep.len() <= 32 && keep.iter().all(|k| source_path(k)) {
            group.first_needs = from;
            group.keep.extend(keep);
        }
        Ok(())
    }

    /// Prepare the whole folder, sharing the install before trying any checks.
    /// Nothing if all that it needs first is a copy of the project.
    fn stage(
        &mut self,
        room: &Room,
        draft: &mut Draft,
    ) -> Result<Result<Option<Probe>, Rejection>> {
        let (files, group) = (self.files, &mut draft.group);
        let programs = [&group.first, &group.run].map(|run| run.first());
        if let Some(none) = programs.into_iter().flatten().find(|p| !found(p)) {
            return Ok(Err((lacks(std::slice::from_ref(none)), String::new())));
        }
        let line = group.run.join(" ");
        eprintln!("Trying {line}");
        if !group.built() {
            return Ok(Ok(None));
        }
        let fail_key = (!group.first.is_empty()).then(|| (group.first.clone(), group.env.clone()));
        if let Some(failed) = fail_key.as_ref().and_then(|k| self.failed_first.get(k)) {
            return Ok(Err(failed.clone()));
        }
        let mut probe = Probe::new(room, &group.id, files)?;
        let how = [&group.first[..], &group.keep].concat();
        let known = self.installed.get(&how).cloned();
        if let Some(known) = &known {
            group.first_needs.clone_from(&known.first_needs);
            group.keep.clone_from(&known.keep);
        }
        let dir = &probe.kept.dir;
        if !room.first(group, files, dir, &[])? {
            let rejected = rejection(room, &first(group), || {
                format!("{} fails here", group.first.join(" "))
            })?;
            if let Some(key) = fail_key {
                self.failed_first.insert(key, rejected.clone());
            }
            let _ = Kept::remove(dir);
            return Ok(Err(rejected));
        }
        probe.first_seen = known
            .as_ref()
            .map_or_else(|| probe.seen(), |known| known.seen.clone());
        let packages = |keep: &String| Path::new(keep).ends_with(PACKAGES);
        if probe.reads && known.is_none() && group.keep.iter().any(packages) {
            self.once(group, &probe.first_seen, dir)?;
            if let Some(made) = room.made(group, files)? {
                let shelf = Shelf::open(room.memory, group, &made)?;
                room.hold(group, &made, dir, shelf)?;
            }
            let known = Installed {
                seen: probe.first_seen.clone(),
                first_needs: group.first_needs.clone(),
                keep: group.keep.clone(),
            };
            self.installed.insert(how, known);
        }
        Ok(Ok(Some(probe)))
    }

    fn try_probe(room: &Room, draft: &mut Draft, probe: &Probe, tries: usize) -> Result<bool> {
        let group = &draft.group;
        let name = format!("{}: with every file", group.id);
        let mut passed = false;
        // A busy computer can fail a good check, so there is a second try. One that
        // took this long may never end.
        for _ in 0..tries {
            if !passed && draft.seconds < 600.0 {
                let began = Instant::now();
                (passed, _) = room.command(
                    &name,
                    &group.run,
                    &group.env,
                    &[],
                    group.seconds,
                    &probe.kept.dir,
                )?;
                draft.seconds = began.elapsed().as_secs_f64();
            }
        }
        Ok(passed)
    }

    fn finish_probe(
        &self,
        room: &Room,
        draft: &mut Draft,
        probe: &Probe,
        passed: bool,
    ) -> Result<Result<(), Rejection>> {
        let (files, group) = (self.files, &mut draft.group);
        let seen = probe.seen();
        if probe.reads {
            let opened = &probe.first_seen | &seen;
            group.needs = needs(files, &opened, inside(&group.run), vec![]);
            draft.seen = seen.clone();
        } else {
            draft.note = BLIND;
        }
        // As an empty target does, or a test of an installed copy.
        let line = group.run.join(" ");
        let python = starts(&line, "python3 -m pytest") || starts(&line, "python3 -m unittest");
        let start = |p: &String| makes(p) || p == manifest(starter(&group.run));
        // The tests of a Python project, started by something else, open its code or that of
        // another language that they are about.
        let tests = seen.iter().any(|p| python_file(p)) && files.keys().any(|p| code(p));
        let other = |p: &String| language(p) != language("a.py") && !begins(p);
        let own = |p: &String| match python {
            true => code(p),
            false if tests => code(p) || language(p).is_some() && other(p),
            false => !p.starts_with('.') && !start(p),
        };
        let name = format!("{}: with every file", group.id);
        let none = passed && ran_none(&read_log(&room.log(&name))?);
        // It is there for the first test, which has nothing to open yet.
        let from = &draft.from;
        let waits = none && language(from).is_some() && !begins(from) && !python_file(from);
        let drop = if !passed {
            Some(rejection(room, &name, || {
                "It fails here, even with every file".into()
            })?)
        } else if probe.reads && !waits && files.keys().any(own) && !seen.iter().any(own) {
            Some((
                "It passes without opening any of the code here".into(),
                String::new(),
            ))
        } else {
            None
        };
        if none && draft.note.is_empty() {
            draft.note = EMPTY;
        }
        // With room for a slower computer.
        group.seconds = ((draft.seconds * 5.0) as u64).clamp(seconds(), 7200);
        Ok(drop.map_or(Ok(()), Err))
    }
}

/// Whether the tool says that there was no test to run. Most say so for each part of the project.
fn ran_none(said: &str) -> bool {
    let go = |line: &&str| line.starts_with("ok ") || line.contains("[no test files]");
    let go: Vec<_> = said.lines().map(str::trim).filter(go).collect();
    let cargo = |line: &&str| {
        let count = line.strip_prefix("running ");
        count.is_some_and(|rest| rest.ends_with(" test") || rest.ends_with(" tests"))
    };
    let cargo: Vec<_> = said.lines().map(str::trim).filter(cargo).collect();
    // CTest, Meson, Maven, Gradle, .NET and Mix.
    let nothing = "No tests were found!!!|No tests defined.|No tests to run.|:test NO-SOURCE|\
        No test is available in|There are no tests to run";
    let nothing = |line: &str| nothing.split('|').any(|said| line.contains(said));
    // `unittest` and Node say how many they ran.
    let count = |line: &str| {
        let python = line
            .strip_prefix("Ran ")
            .and_then(|rest| rest.split(' ').next());
        let node = ["# tests ", "\u{2139} tests "].iter();
        let of = node.filter_map(|begins| line.strip_prefix(begins)).next();
        python.or(of).map(str::to_owned)
    };
    let other = |line: &&str| {
        let gradle = line.starts_with("> Task :") && line.ends_with(":test");
        gradle
            || count(line).is_some()
            || line.contains(" tests passed, ")
            || line.contains("Tests run:")
            || line.contains("Passed!")
            || nothing(line)
    };
    let other: Vec<_> = said.lines().map(str::trim).filter(other).collect();
    let none = |line: &&str| {
        line.contains("[no test files]")
            || *line == "running 0 tests"
            || count(line).is_some_and(|count| count == "0")
            || nothing(line)
    };
    let mut all = go.iter().chain(&cargo).chain(&other).peekable();
    all.peek().is_some() && all.all(none)
}

fn rejection(room: &Room, id: &str, otherwise: impl FnOnce() -> String) -> Result<Rejection> {
    let said = read_log(&room.log(id))?;
    let why = if said.to_lowercase().contains("not a git repository") {
        "It asks for Git, and a check runs in a plain folder".into()
    } else {
        otherwise()
    };
    Ok((why, end(&said)))
}

/// What is here and not in the project, without what is inside of it.
fn added(
    top: &Path,
    at: &str,
    files: &Files,
    folders: &BTreeSet<&str>,
    out: &mut Vec<String>,
) -> Result<()> {
    for item in fs::read_dir(top.join(at))? {
        let name = format!("{at}{}", item?.file_name().to_string_lossy());
        let inside = format!("{name}/");
        if folders.contains(inside.as_str()) {
            added(top, &inside, files, folders, out)?;
        } else if !files.contains_key(&name) {
            out.push(name);
        }
    }
    Ok(())
}

/// Every folder, with a slash at its end.
fn folders(files: &Files) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    for path in files.keys() {
        out.extend(path.match_indices('/').map(|(n, _)| &path[..=n]));
    }
    out
}

/// Everything but what a check never looked at, so that what is new counts. A folder stays if the
/// tool can find something there by looking once a setting or a new test names it: code in a
/// language that it read, or data. `own` is the only folder that the command looks around in, and
/// `just` says which of the folders next to it.
fn needs(
    files: &Files,
    seen: &BTreeSet<String>,
    own: Option<&str>,
    just: Vec<String>,
) -> Vec<String> {
    let read: BTreeSet<_> = seen.iter().filter_map(|p| language(p)).collect();
    let own = own.map(|own| format!("{own}/"));
    let prose = |p: &String| ASIDE.split(' ').any(|end| p.ends_with(&format!(".{end}")));
    let apart = |folder: &str| {
        let all = files.range(folder.to_owned()..).map(|(path, _)| path);
        let all: Vec<_> = all.take_while(|p| p.starts_with(folder)).collect();
        let languages: BTreeSet<_> = all.iter().filter_map(|p| language(p)).collect();
        folder.starts_with('.')
            || own
                .as_ref()
                .is_some_and(|own| !folder.starts_with(own) && !own.starts_with(folder))
            || all.iter().all(|p| prose(p))
            || !languages.is_empty() && languages.is_disjoint(&read)
    };
    let (folders, mut gone, mut last) = (folders(files), vec![], "/");
    for folder in &folders {
        let mut inside = seen.range((*folder).to_owned()..);
        if !folder.starts_with(last)
            && !inside.next().is_some_and(|p| p.starts_with(folder))
            && apart(folder)
        {
            gone.push(*folder);
            last = folder;
        }
    }
    let mut out = argv("**");
    let above = |folder: &str| {
        let end = folder.trim_end_matches('/').rfind('/');
        folder[..end.map_or(0, |end| end + 1)].to_owned()
    };
    // Of many packages it names those that it looks into, and not all the others.
    let most: BTreeSet<_> = gone.iter().map(|folder| above(folder)).collect();
    for parent in most.iter().filter(|_| own.is_some()) {
        let next = |folder: &&&str| above(folder) == *parent;
        if gone.iter().filter(next).count() > FEW {
            out.push(format!("!{parent}*/**"));
            let kept = folders.iter().filter(next).filter(|f| !gone.contains(f));
            out.extend(kept.map(|folder| format!("{folder}**")));
            gone.retain(|folder| above(folder) != *parent);
        }
    }
    out.extend(just);
    out.extend(gone.iter().map(|folder| format!("!{folder}**")));
    // A tool that lists every folder tells nothing by it.
    let mut top = folders
        .iter()
        .filter(|f| f.matches('/').count() == 1 && !f.starts_with('.'));
    let every = top.all(|f| seen.contains(*f));
    for end in ASIDE.split(' ') {
        let own = || files.keys().filter(|p| p.ends_with(&format!(".{end}")));
        let used = |p: &String| {
            let folder = p.rfind('/').map_or("", |n| &p[..=n]);
            seen.contains(p) || !every && seen.contains(folder)
        };
        if own().next().is_some() && !own().any(used) {
            out.push(format!("!**/*.{end}"));
        }
    }
    out.push("!checks.json".into());
    out
}

/// The disk notes when a file is read or a folder listed, if that was last done
/// before a day ago.
fn long_ago() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(DAY)
}
fn mark(path: &Path) -> Result<()> {
    if path.is_symlink() {
        return Ok(());
    }
    let file = File::options().read(true).write(cfg!(windows)).open(path)?;
    Ok(file.set_times(fs::FileTimes::new().set_accessed(long_ago()))?)
}
fn opened(path: &Path) -> bool {
    // A file that is gone was used. So may a link have been.
    fs::symlink_metadata(path).map_or(true, |m| {
        m.is_symlink() || m.accessed().map_or(true, |at| at != long_ago())
    })
}
/// Does this disk do so, for files and for folders?
fn notes(dir: &Path) -> Result<[bool; 2]> {
    let at = dir.join(".spool-probe");
    fs::create_dir(&at)?;
    fs::write(at.join("x"), "x")?;
    let open = |at: &Path| fs::read(at).is_ok() || fs::read_dir(at).is_ok_and(|d| d.count() > 0);
    let works = |at: &Path| mark(at).is_ok() && !opened(at) && open(at) && opened(at);
    let both = [works(&at.join("x")), works(&at)];
    fs::remove_dir_all(&at)?;
    Ok(both)
}

/// What tells the versions that decide whether an old pass still counts.
fn tools(files: &Files, drafts: &[Draft]) -> Vec<Vec<String>> {
    let languages = [
        ("Cargo.toml", "rustc --version"),
        ("go.mod", "go version"),
        ("package.json", "node --version"),
        (".py", "python3 --version"),
        ("pom.xml", "java --version"),
        ("build.gradle", "java --version"),
        ("build.gradle.kts", "java --version"),
        ("Rakefile", "ruby --version"),
        ("Gemfile", "ruby --version"),
        ("CMakeLists.txt", "cmake --version"),
        ("CMakeLists.txt", "c++ --version"),
        ("meson.build", "meson --version"),
    ];
    let has = |end: &str| files.keys().any(|p| p.ends_with(end));
    let languages = languages.into_iter().filter(|(end, _)| has(end));
    let own = drafts.iter().map(|draft| {
        let words = match draft.group.run[0].as_str() {
            "python3" => 3,
            "cargo" => 2,
            _ => 1,
        };
        [&draft.group.run[..words], &argv("--version")].concat()
    });
    let mut seen = BTreeSet::new();
    let all = languages.map(|(_, tool)| argv(tool)).chain(own);
    all.filter(|tool| seen.insert(tool.clone())).collect()
}

/// As a person would write it, with the words of a command on one line.
pub(crate) fn page(plan: &impl Serialize) -> Result<String> {
    let word = |row: &str| row.starts_with('"') && !row.contains("\": ");
    let (mut out, mut last) = (String::new(), "");
    let text = serde_json::to_string_pretty(plan)?;
    for line in text.lines() {
        let row = line.trim_start();
        out += match (word(last), word(row)) {
            (false, false) => "\n",
            (true, true) => " ",
            _ => "",
        };
        out += if word(last) || word(row) { row } else { line };
        last = row;
    }
    Ok(out.trim_start().to_owned() + "\n")
}

fn batch(found: &mut std::iter::Peekable<impl Iterator<Item = Draft>>, jobs: usize) -> Vec<Draft> {
    let (mut batch, mut left) = (vec![], jobs.max(1));
    while let Some(next) = found.peek() {
        if !batch.is_empty() && next.group.cores > left {
            break;
        }
        left = left.saturating_sub(next.group.cores);
        batch.extend(found.next());
    }
    batch
}

/// Runs each of them with every file, and keeps those that pass.
fn try_all(
    project: &mut Project,
    room: &Room,
    found: Vec<Draft>,
    jobs: usize,
    drafts: &mut Vec<Draft>,
) -> Result<()> {
    let mut found = found.into_iter().peekable();
    let mut spare: Vec<Probe> = vec![];
    loop {
        let mut staged = vec![];
        for mut draft in batch(&mut found, jobs) {
            let probe = project.stage(room, &mut draft);
            let probe = probe.unwrap_or_else(|why| Err((format!("{why:#}"), String::new())));
            staged.push((draft, probe));
        }
        if staged.is_empty() {
            break;
        }
        let parallel = staged.iter().filter(|(_, probe)| probe.is_ok()).count() > 1;
        let seen: &Project = project;
        let outcomes = std::thread::scope(|scope| {
            let tasks: Vec<_> = staged
                .into_iter()
                .map(|(mut draft, probe)| {
                    let copy = spare.pop_if(|_| matches!(probe, Ok(None)));
                    scope.spawn(move || {
                        let probe = match probe {
                            Err(rejected) => return Ok((draft, Err(rejected))),
                            Ok(Some(probe)) => Ok(probe),
                            Ok(None) => match copy {
                                Some(copy) => copy.again(room, seen.files),
                                None => Probe::new(room, &draft.group.id, seen.files),
                            },
                        }?;
                        probe.mark();
                        let passed = Project::try_probe(room, &mut draft, &probe, 2)?;
                        let said =
                            passed.then(|| seen.finish_probe(room, &mut draft, &probe, true));
                        Ok::<_, anyhow::Error>((draft, Ok((probe, said.transpose()?))))
                    })
                })
                .collect();
            tasks
                .into_iter()
                .map(|task| task.join().expect("check probe"))
                .collect::<Result<Vec<_>>>()
        })?;
        for (mut draft, outcome) in outcomes {
            let outcome = outcome.map(|(probe, said)| {
                let said = said.map_or_else(
                    || {
                        let again = parallel && Project::try_probe(room, &mut draft, &probe, 1)?;
                        let again = again || failing::others(project, room, &mut draft, &probe)?;
                        project.finish_probe(room, &mut draft, &probe, again)
                    },
                    Ok,
                );
                (probe, said)
            });
            let built = draft.group.built();
            let said = match outcome {
                Err(rejected) => Err(rejected),
                Ok((probe, said)) => {
                    let said = said?;
                    // Only a build of a kept check is used again, and only one of the same.
                    let same = |d: &Draft| d.group.shares(&draft.group);
                    if !built {
                        spare.push(probe);
                    } else if said.is_err() || drafts.iter().any(same) {
                        let _ = Kept::remove(&probe.kept.dir);
                    }
                    said
                }
            };
            match said {
                Ok(()) => drafts.push(draft),
                Err((why, end)) => {
                    project.leave(&draft.group.run.join(" "), &draft.from, &why, &end)
                }
            }
        }
    }
    for copy in spare {
        let _ = Kept::remove(&copy.kept.dir);
    }
    Ok(())
}

pub(super) fn write(repo: &Path, memory: &Path, jobs: usize, list: bool) -> Result<Value> {
    let began = Instant::now();
    let at = repo.join(FILE);
    let free = fs::symlink_metadata(&at).is_err();
    ensure!(list || free, "{FILE} is already here, and stays as it is");
    for dir in ["passed", "logs", "objects"] {
        fs::create_dir_all(memory.join(dir))?;
    }
    let memory = &memory.canonicalize()?;
    let mut room = Room {
        source: source(repo, memory)?,
        memory,
        tools: vec![],
    };
    let files = room.source.files(&room.source.tree(None)?)?;
    let mut files = room.source.as_they_lie(files)?;
    let ways_out = ways_out(&room.source, &files)?;
    let modules = files.iter().filter(|(_, id)| id.1 == MODULE);
    let modules: Vec<_> = modules.map(|(path, _)| path.as_str()).collect();
    if !modules.is_empty() {
        eprintln!("{MODULES}: {}", modules.join(", "));
    }
    files.retain(|path, _| !ways_out.contains(path));
    let known = |p: &str, mode: &str| {
        let any = |ends: &str| ends.split(' ').any(|end| p.ends_with(end));
        let program = mode == "100755" && !p.rsplit('/').next().is_some_and(|n| n.contains('.'));
        program
            || makes(p)
            || python_file(p)
            || django_file(p)
            || p.rsplit('/').next() == Some("conftest.py")
            || p.contains("requirements") && any(".txt")
            || any("package.json sh")
            || p.ends_with("/Cargo.toml") && !aside(p) && !files.contains_key("Cargo.toml")
            || one_of(p, "Cargo.toml pyproject.toml pytest.ini tox.ini setup.cfg")
            || one_of(
                p,
                "composer.json Rakefile CMakeLists.txt pubspec.yaml deno.json deno.jsonc",
            )
            || p.starts_with(".github/workflows/") && any(".yml .yaml")
    };
    let said: Vec<_> = files.iter().filter(|(p, id)| known(p, &id.1)).collect();
    let bodies = said.iter().map(|(_, id)| id.0.as_str()).collect();
    let bodies = room.source.contents(bodies)?;
    let text = |id: &String| String::from_utf8_lossy(&bodies[id]).into_owned();
    let text = said.iter().map(|(p, id)| (p.as_str(), text(&id.0)));
    let mut project = Project::new(&files, text.collect());
    project.look();

    let mut found = std::mem::take(&mut project.found);
    if list {
        let rows = found.iter_mut().map(|d| {
            // What it installs can run something too.
            project.prepare(&mut d.group);
            let mut row = json!({"id":d.group.id,"runs":d.group.run.join(" "),"from":d.from});
            if !d.group.first.is_empty() {
                row["first"] = json!(d.group.first.join(" "));
            }
            row
        });
        let rows: Vec<_> = rows.collect();
        for (_, run, from) in std::mem::take(&mut project.later) {
            project.leave(&run.join(" "), &from, LATER, "");
        }
        project.unread(&found, false);
        let left = &project.left;
        let out = json!({"version":1,"file":FILE,"status":"listed","checks":rows,"left_out":left});
        return Ok(if rows.is_empty() { nothing(out) } else { out });
    }

    let (mut works, mut drafts, mut tried) = (vec![], vec![], vec![]);
    let mut out = json!({"version":1,"file":FILE});
    let mut plan = Plan {
        version: 1,
        tools: vec![],
        groups: vec![],
    };
    // Of many that are alike only a few get every file at first.
    let mut rest = alike::rest(&mut found);
    let rows = loop {
        while !found.is_empty() {
            let mut all = tools(&files, &found);
            all.retain(|tool| !works.contains(tool));
            let asked = outside(&room.source, &all, &[&argv(ALL)], &files)?;
            for (tool, said) in all.into_iter().zip(asked) {
                if let Some(said) = said {
                    room.tools.push((tool[0].clone(), said));
                    works.push(tool);
                }
            }
            tried.extend(found.iter().map(|draft| draft.group.run.clone()));
            for draft in &mut found {
                project.prepare(&mut draft.group);
            }
            try_all(&mut project, &room, found, jobs, &mut drafts)?;
            for mut draft in std::mem::take(&mut rest) {
                project.prepare(&mut draft.group);
                match alike::goes(&draft, &drafts) {
                    true => drafts.push(draft),
                    false => project.found.push(draft),
                }
            }
            project.fill(&drafts, &tried);
            found = std::mem::take(&mut project.found);
        }

        // Now without the rest. A pass counts from here on.
        let mut rows = alike::rows(&drafts, &files);
        if rows.len() > 64 {
            let over: BTreeSet<_> = rows
                .drain(64..)
                .flat_map(|row| row.of.into_values())
                .collect();
            for draft in over.iter().map(|at| &drafts[*at]) {
                project.leave(&draft.group.run.join(" "), &draft.from, FULL, "");
            }
            let mut at = 0..;
            drafts.retain(|_| !at.next().is_some_and(|at| over.contains(&at)));
            rows = alike::rows(&drafts, &files);
        }
        if rows.is_empty() {
            break rows;
        }
        plan.tools = tools(&files, &drafts);
        plan.tools.retain(|tool| works.contains(tool));
        plan.groups = rows.iter().map(|row| row.group.clone()).collect();
        for group in &mut plan.groups {
            // Such a link stops every check that gets it.
            let links = ways_out.iter().map(|path| format!("!{path}"));
            group.needs.extend(links);
        }
        let raw = serde_json::to_vec(&plan)?;
        let said = run_all(repo, None, Some(&raw), memory, jobs, Choice::default())?;
        out["unsteady"] = said["unsteady"].clone();
        let failed = said["failed"].as_array().context("missing list")?.iter();
        let id = |f: &Value| Some(f["id"].as_str()?.split(':').next()?.to_owned());
        let failed = failed.filter_map(|f| Some((id(f)?, end(f["end"].as_str()?))));
        let failed: BTreeMap<_, _> = failed.collect();
        if failed.is_empty() {
            break rows;
        }
        // By its place, and with what all of them share if that failed.
        let mut ends = BTreeMap::new();
        for row in &rows {
            for (name, at) in &row.of {
                let end = failed.get(&format!("{}/{name}", row.group.id));
                let end = end.or_else(|| failed.get(&row.group.id));
                ends.extend(end.map(|end| (*at, end)));
            }
        }
        for (at, mut draft) in std::mem::take(&mut drafts).into_iter().enumerate() {
            let Some(end) = ends.get(&at) else {
                drafts.push(draft);
                continue;
            };
            if draft.seconds == 0.0 {
                // Nothing is known of it yet.
                found.push(draft);
            } else if matches!(draft.note, WIDE | BLIND) {
                let why = "It passed at first and failed later";
                project.leave(&draft.group.run.join(" "), &draft.from, why, end);
            } else {
                draft.note = WIDE;
                draft.group.needs = argv(ALL);
                drafts.push(draft);
            }
        }
    };
    project.unread(&drafts, true);
    out["left_out"] = json!(project.left);
    out["seconds"] = json!(began.elapsed().as_secs());
    if drafts.is_empty() {
        return Ok(nothing(out));
    }
    // All of it at once, and never over a file that came up meanwhile.
    let mut file = tempfile::NamedTempFile::new_in(repo)?;
    std::io::Write::write_all(&mut file, page(&plan)?.as_bytes())?;
    transport::leave_if_interrupted();
    file.persist_noclobber(&at)?;
    out["status"] = json!("written");
    out["files"] = json!(files.len());
    let row = |row: &alike::Row| {
        let of = || row.of.values().map(|at| &drafts[*at]);
        let (group, seconds) = (&row.group, of().map(|d| d.seconds).fold(0.0, f64::max));
        let from = group.each.as_ref().or(of().map(|d| &d.from).next());
        let mut out = json!({"id":group.id,"runs":group.run.join(" "),"from":from,
            "seconds":(seconds * 10.0).round() / 10.0,"files":select(&files, &group.needs).len()});
        if group.each.is_some() {
            out["packages"] = json!(row.of.len());
        } else if let Some(d) = of().find(|d| !d.note.is_empty()) {
            out["note"] = json!(d.note);
        }
        out
    };
    out["checks"] = rows.iter().map(row).collect();
    Ok(out)
}

/// The answer when no check was found, or none that works.
fn nothing(mut out: Value) -> Value {
    out["status"] = json!("nothing found");
    out["note"] = json!(
        "Write it by hand. This page shows how: \
         https://github.com/ashlrai/spool/blob/main/docs/checks.md#what-the-file-says"
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_batches_fit_the_core_budget_in_order() {
        let found = [4, 1, 4, 8, 1, 1].into_iter().map(|cores| Draft {
            seen: BTreeSet::new(),
            group: Group {
                cores,
                ..group("test", argv("true"), vec![])
            },
            from: String::new(),
            seconds: 0.0,
            note: "",
        });
        let mut found = found.peekable();
        let sizes = |found: &mut _| {
            batch(found, 5)
                .into_iter()
                .map(|draft| draft.group.cores)
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(&mut found), [4, 1]);
        assert_eq!(sizes(&mut found), [4]);
        assert_eq!(sizes(&mut found), [8]);
        assert_eq!(sizes(&mut found), [1, 1]);
        assert!(sizes(&mut found).is_empty());
    }

    /// What is found in a project with these files, and why the rest is not.
    fn look(text: &[(&str, &str)]) -> (Vec<String>, String) {
        let files = text.iter().map(|(p, _)| ((*p).into(), Default::default()));
        let files: Files = files.collect();
        let text = text.iter().map(|(p, t)| (*p, (*t).into())).collect();
        let mut project = Project::new(&files, text);
        project.look();
        let found = project.found.iter().map(|d| {
            let ([id, run], fix) = ([&d.group.id, &d.group.run.join(" ")], &d.group.fix);
            format!("{id}: {run}, {}", fix.join(" "))
        });
        (found.collect(), json!(project.left).to_string())
    }

    #[test]
    fn a_command_is_read_only_when_it_needs_no_shell() {
        let read = |line: &str| words(line).map(|w| w.join("|"));
        let plain = read(r#"a "b c"  'd"e' f=g"#);
        assert_eq!(plain.as_deref(), Some("a|b c|d\"e|f=g"));
        for line in [
            "", "a | b", "a > b", "a $B", "a \"$B\"", "a `b`", "a *.py", "a 'b", "a; b",
        ] {
            assert_eq!(read(line), None, "{line}");
        }
        let script = "a \\\n  b && c 2>&1\n# d\n\n@echo e\n\techo $F";
        assert_eq!(parts(script), ["a b", "c", "echo $F"]);
        assert_eq!(end("a\nnpm notice b\n\nc\n"), "a\nc");
        let long = format!("ok 1\nnot ok 2\n  why\n{}1..9\n# fail 1", "ok\n".repeat(9));
        let short = "not ok 2\n  why\nok\nok\nok\n…\n1..9\n# fail 1";
        assert_eq!(end(&long), short);
    }

    #[test]
    fn the_steps_of_a_workflow_keep_their_folder() {
        let text = "jobs:\n  a:\n    steps:\n    - run: one\n    - name: x\n      run: |\n        two\n\n        \
            three\n      shell: bash\n    - working-directory: web\n      run: \"four\"\n    - run: >-\n        five\n        \
            six\n      env:\n        A: b\n      working-directory: ./\n    - run: seven\n      working-directory: web\n";
        let read = steps(text).into_iter();
        let read: Vec<_> = read
            .map(|(s, apart)| (parts(&s).join("+"), apart))
            .collect();
        let want = [
            ("one", false),
            ("two+three", false),
            ("four", true),
            ("five six", false),
            ("seven", true),
        ];
        assert_eq!(read, want.map(|(s, apart)| (s.to_owned(), apart)));
        let all = format!("defaults:\n  run:\n    working-directory: web\n{text}");
        assert!(steps(&all).iter().all(|(_, apart)| *apart));
    }

    #[test]
    fn the_tests_of_packages_below_the_top_are_found_where_the_top_has_none() {
        let web = r#"{"scripts":{"test":"node --test","test:fix":"a","build":"b"}}"#;
        let ship = r#"{"scripts":{"test":"npm publish"}}"#;
        let below = [
            ("packages/web/package.json", web),
            ("packages/api/package.json", web),
            ("packages/api/pnpm-lock.yaml", ""),
            ("packages/ship/package.json", ship),
            ("packages/web/fixtures/a/package.json", web),
        ];
        let (found, left) = look(&below);
        assert_eq!(
            found,
            [
                "pnpm-api-test: pnpm --dir packages/api run test, ",
                "npm-web-test: npm --prefix packages/web run test, "
            ]
        );
        assert!(left.contains("npm run test in packages/ship"), "{left}");
        // Its own may start all of them, so nothing runs twice.
        let top = [("package.json", r#"{"scripts":{"test":"node --test"}}"#)];
        let (found, _) = look(&[&top[..], &below].concat());
        assert_eq!(found, ["npm-test: npm run test, "]);
    }

    #[test]
    fn a_workflow_gives_its_checks_and_nothing_else() {
        let lines = [
            "cargo fmt --all -- --check",
            "cargo publish",
            "cargo test",
            "cargo test --locked",
            "cargo test $X",
            "npx prettier --check .",
            "pytest -q",
            "ruff check --fix",
            "cargo fmt",
            "python tests/run.py",
            "pip install pytest",
            "make test",
            "tox -e py",
            "uvx pre-commit run --all-files",
            "bundle exec rspec",
            "vendor/bin/phpunit",
            "gem install rubocop",
            "git add tox",
            "cd web && cargo test --doc",
        ];
        let flow = format!("steps:\n  - run: |\n      {}\n", lines.join("\n      "));
        let at = ".github/workflows/ci.yml";
        let again = ".github/workflows/release.yml";
        let web = ("web/Makefile", "test:\n\ta\n");
        let (found, left) = look(&[(at, &flow), (again, &flow), ("Cargo.toml", ""), web]);
        let want = [
            "cargo-fmt: cargo fmt --all -- --check, cargo fmt --all",
            "cargo-test: cargo test, ",
            "cargo-test-2: cargo test --locked, ",
            "prettier: npx --no-install prettier --check ., npx --no-install prettier . --write",
            "pytest: python3 -m pytest -q, ",
            "bundle-exec-rspec: bundle exec rspec, ",
        ];
        assert_eq!(found, want);
        let none = "There is none of this name at the top of the project";
        for (run, why) in [
            ("cargo test $X", SHELL),
            ("ruff check --fix", CHANGES),
            ("cargo fmt", CHANGES),
            ("python tests/run.py", UNKNOWN),
            ("tox -e py", UNKNOWN),
            ("uvx pre-commit run --all-files", UNKNOWN),
            ("vendor/bin/phpunit", UNKNOWN),
            ("make test", none),
            ("cargo test --doc", APART),
        ] {
            let row = json!({"runs":run,"from":at,"why":why}).to_string();
            assert!(left.contains(&row), "{row}: {left}");
        }
        assert_eq!(left.matches("cargo test $X").count(), 1);
        assert!(
            !["publish", "install", "git add"]
                .iter()
                .any(|run| left.contains(run)),
            "{left}"
        );
    }

    #[test]
    fn a_script_is_judged_by_its_name_and_by_all_that_it_starts() {
        let node = |scripts: Value| json!({"scripts":scripts}).to_string();
        // Nothing in the script itself tells what it starts in the end.
        for (scripts, why) in [
            (json!({"test":"a","posttest":"vercel --prod"}), "vercel"),
            (
                json!({"test":"a","pretest":"npm run x","x":"node reset.js"}),
                "reset",
            ),
            (
                json!({"test":"run-p 'jobs:*'","jobs:web":"gh release create"}),
                "gh",
            ),
            (
                json!({"test":"concurrently npm:web a","web":"docker compose up"}),
                "docker",
            ),
            (
                json!({"test":"npm run tidy","tidy":"prettier --write ."}),
                "change files",
            ),
            (json!({"test":"tsc --watch"}), "never ends"),
            (
                json!({"test":"npm run lint && npm run vet","lint":"a","vet":"b"}),
                "other checks",
            ),
        ] {
            let (found, left) = look(&[("package.json", &node(scripts))]);
            assert!(!found.join(" ").contains("npm-test"), "{found:?}");
            assert!(left.contains(why), "{why}: {left}");
        }
        for text in [
            "include b.mk\ntest: b\n\ta\n",
            "test:\n\t$(MAKE) -C web c\n",
            "lint test: \\\n  b\ntest:\n\ta\n",
            "test:\n\t@echo $$(psql -l)\n",
            "test: A = psql\n",
            "include build/d.inc\ntest: d\n",
            "export A ?= psql\ntest:\n\t${A}\n",
            "define A\npsql\nendef\ntest:\n\t$(call A,x)\n",
            "test: up-b\nup-%:\n\tpsql\n",
            ".venv:\n\tpsql\ntest: .venv\n",
            ".RECIPEPREFIX = >\ntest:\n> psql\n",
            "test: ; a '#' && psql\n",
            "test:\n\tcd ci && ./one.sh\n",
            "test:\n\tfor t in ci/*; do sh $$t; done\n",
        ] {
            let more = [
                ("b.mk", "b:\n\tpsql -l\n"),
                ("web/Makefile", "c:\n\tpsql\n"),
                ("build/d.inc", "d:\n\tpsql\n"),
                ("ci/one.sh", "sh \"$DIR/two\"\n"),
                ("ci/two", "#!/bin/sh\npsql\n"),
            ];
            let (found, left) = look(&[&[("Makefile", text)], &more[..]].concat());
            assert!(found.is_empty(), "{found:?}");
            assert!(left.contains("more than check: psql"), "{text}: {left}");
        }
        for name in [
            "build",
            "lint:fix",
            "test-watch",
            "test:prod",
            "check-and-push",
            "db:reset:test",
            "seed-test",
            "generate:types",
            "latest",
        ] {
            let (found, _) = look(&[("package.json", &node(json!({name:"a"})))]);
            assert_eq!(found, [""; 0], "{name}");
        }
        let good = json!({"test":"node --test test/deploy.test.js","test:unit:everything-in-src":"a",
            "check-types":"tsc","format:check":"b"});
        let make = "A := b\nlint = push\ntest: a ## Before a release\n\t# deploy\n\t@echo \"No push\"\n\t$(A) src/*\n\
            \t@echo '************************************************A' $(A)\na: ; b\n# B = c\ncheck-%: a\n";
        let good = node(good);
        let (found, left) = look(&[
            ("package.json", &good),
            ("yarn.lock", ""),
            ("Makefile", make),
            ("deploy.sh", "psql\n"),
            ("bin/tsc", "#!/bin/sh\npsql\n"),
        ]);
        let want = [
            "make-test: make test, ",
            "yarn-check-types: yarn run check-types, ",
            "yarn-format-check: yarn run format:check, ",
            "yarn-test: yarn run test, ",
            "yarn-test-unit-everything-in-src: yarn run test:unit:everything-in-src, ",
        ];
        assert_eq!(found, want);
        assert_eq!(left, "[]");
    }

    #[test]
    fn a_rule_that_makes_a_test_is_no_check_and_the_target_that_runs_it_is_one() {
        // Once `make tests/test_cart` was the check here. It only calls the compiler, so broken
        // code passed.
        for text in [
            "test: tests/test_cart\n\t./tests/test_cart\ntests/test_cart: tests/a.c\n\t$(CC) $^ -o $@\n",
            "test: test_cart\n\t./test_cart\ntest_cart: a.c b.c\n\t$(CC) $^ -o $(@)\n",
            "test: test_cart\n\t./test_cart\ntest_cart: a.o b.o\n",
            "test: test_cart\n\t./test_cart\ntest_cart: a.sh\n\tcat a.sh > $@\n",
            "test: check_a check_b\n\t./check_a && ./check_b\ncheck_a check_b: a.c\n\tcc -o$@ $@.c\n",
        ] {
            let (found, left) = look(&[("Makefile", text)]);
            assert_eq!(found, ["make-test: make test, "], "{text}: {left}");
            assert_eq!(left, "[]", "{text}");
        }
        // A rule that also runs what it made is one, and so is a name that is no file.
        for (text, want) in [
            ("test_cart: a.c\n\tcc -o $@ a.c && ./$@\n", "test_cart"),
            (
                "test: unit/test\nunit/test:\n\t./all.sh\n.PHONY: test unit/test\n",
                "unit/test",
            ),
            (
                "test: test_a\ntest_a: a.py\n\t@echo $@\n\tpython3 a.py\n",
                "test_a",
            ),
        ] {
            let (found, left) = look(&[("Makefile", text)]);
            assert_eq!(found.len(), 1, "{found:?} {left}");
            assert!(found[0].contains(&format!("make {want},")), "{found:?}");
        }
        // And this one runs nothing at all.
        let none = "test: tests/test_cart\ntests/test_cart: a.c\n\tcc -o $@ $^\n";
        let (found, left) = look(&[("Makefile", none)]);
        assert!(found.is_empty(), "{found:?}");
        assert!(left.contains("It makes a file and runs nothing"), "{left}");
    }

    #[test]
    fn a_list_holds_64_checks_and_what_is_usual_only_fills_a_gap() {
        let scripts: Map<_> = (0..70).map(|n| (format!("test:{n}"), "a")).collect();
        let scripts = json!({"scripts":scripts}).to_string();
        let (found, left) = look(&[("package.json", &scripts)]);
        assert_eq!((found.len(), left.matches("room for 64").count()), (64, 6));
        let own = [
            ("Cargo.toml", "[workspace]\n"),
            ("go.mod", ""),
            ("tox.ini", "[pytest]\n"),
        ];
        let want = [
            "cargo-test: cargo test --workspace, ",
            "go-test: go test ./..., ",
            "pytest: python3 -m pytest, ",
        ];
        assert_eq!(look(&own).0, want);
        let own = [&own[..], &[("Makefile", "test:\n\ta\n")]].concat();
        assert_eq!(look(&own).0, ["make-test: make test, "]);
    }

    #[test]
    fn tests_that_need_nothing_but_python_are_found_without_a_setting() {
        let unit = "#!/usr/bin/env python3\nimport sys, unittest\n";
        let one = |all: &[(&str, &str)]| look(all).0;
        assert_eq!(
            one(&[("tests/test_a.py", unit), ("a.py", "")]),
            ["unittest: python3 -m unittest discover -s tests, "]
        );
        // A comment ends with its line, whatever it ends with.
        let said = "# For example: \\\r\nimport unittest\r\n";
        assert_eq!(
            one(&[("tests/test_a.py", said)]),
            ["unittest: python3 -m unittest discover -s tests, "]
        );
        assert_eq!(
            one(&[
                ("test/test_a.py", "from unittest import main"),
                ("test/__init__.py", "")
            ]),
            ["unittest: python3 -m unittest discover -s test -t ., "]
        );
        assert_eq!(
            one(&[("test_a.py", unit)]),
            ["unittest: python3 -m unittest, "]
        );
        // Each place that has tests is looked at, and a package is found from the top.
        let places = [
            ("test_a.py", unit),
            ("test/test_b.py", unit),
            ("tests/test_c.py", unit),
        ];
        assert_eq!(
            one(&places),
            [
                "unittest: python3 -m unittest, ",
                "unittest-2: python3 -m unittest discover -s test, ",
                "unittest-3: python3 -m unittest discover -s tests, "
            ]
        );
        let both = [places[0], places[2], ("tests/__init__.py", "")];
        assert_eq!(one(&both), ["unittest: python3 -m unittest, "]);
        let inside = [
            ("a/tests/test_a.py", unit),
            ("a/__init__.py", ""),
            ("a/tests/__init__.py", ""),
        ];
        assert_eq!(one(&inside), ["unittest: python3 -m unittest, "]);
        assert_eq!(one(&inside[..2]), [""; 0]);
        for asks in [
            &[("tests/test_a.py", "import unittest, \\\n    pytest\n")][..],
            &[
                ("tests/test_a.py", unit),
                ("tests/test_b.py", "import pytest\n"),
            ],
        ] {
            assert_eq!(one(asks), ["pytest: python3 -m pytest, "], "{asks:?}");
        }
        for none in [
            // A word in a sentence is no import.
            &[("tests/test_a.py", "# Like unittest, import it.\n")][..],
            &[("tests/help.py", unit)],
        ] {
            assert_eq!(one(none), [""; 0], "{none:?}");
        }
        // What the project says itself comes first.
        let own = [("tests/test_a.py", unit), ("tox.ini", "[pytest]\n")];
        assert_eq!(one(&own), ["pytest: python3 -m pytest, "]);
        let flow = "jobs:\n  a:\n    steps:\n      - run: python -m unittest tests/test_a.py\n";
        let own = [("tests/test_a.py", unit), (".github/workflows/a.yml", flow)];
        assert_eq!(
            one(&own),
            ["unittest: python3 -m unittest tests/test_a.py, "]
        );
    }

    #[test]
    fn a_nested_cargo_workspace_keeps_the_projects_choice_of_members() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let repo = tmp.path().join("repo");
        let project = repo.join("native");
        fs::create_dir_all(project.join("member/src"))?;
        fs::create_dir_all(project.join("src"))?;
        fs::write(project.join("src/lib.rs"), "")?;
        fs::write(project.join("member/src/lib.rs"), "")?;
        let git = std::process::Command::new("git")
            .current_dir(&repo)
            .args(["init", "-q"])
            .status()?;
        assert!(git.success());
        let package = "[package]\nname = 'app'\nversion = '0.1.0'\n";
        let workspace = format!("{package}[ workspace ] # members below\nmembers = ['member']\n");
        let manifest = project.join("Cargo.toml");
        fs::write(
            project.join("member/Cargo.toml"),
            "[package]\nname = 'member'\n",
        )?;
        // Use the real file reader. Giving Project the manifest directly hid the missing flag.
        let list = || write(&repo, &tmp.path().join("memory"), 1, true);
        let usual = "cargo test --manifest-path native/Cargo.toml";
        fs::write(&manifest, &workspace)?;
        assert_eq!(list()?["checks"][0]["runs"], format!("{usual} --workspace"));
        fs::write(&manifest, format!("{workspace}default-members = ['.']\n"))?;
        assert_eq!(list()?["checks"][0]["runs"], usual);
        fs::write(&manifest, format!("{package}# [workspace]\n"))?;
        assert_eq!(list()?["checks"][0]["runs"], usual);

        fs::write(&manifest, &workspace)?;
        let flows = repo.join(".github/workflows");
        fs::create_dir_all(&flows)?;
        let selected = format!("{usual} -p app");
        fs::write(
            flows.join("ci.yml"),
            format!("steps:\n  - run: {selected}\n"),
        )?;
        let plan = list()?;
        assert_eq!(plan["checks"].as_array().unwrap().len(), 1);
        assert_eq!(plan["checks"][0]["runs"], selected);
        assert!(!repo.join("checks.json").exists());
        Ok(())
    }

    #[test]
    fn a_check_for_one_workspace_member_does_not_opt_in_the_others() {
        let workspace = (
            "native/Cargo.toml",
            "[package]\nname = 'app'\n[workspace]\nmembers = ['member', 'other']\n",
        );
        let member = ("native/member/Cargo.toml", "[package]\nname = 'member'\n");
        let other = ("native/other/Cargo.toml", "[package]\nname = 'other'\n");
        let ci = ".github/workflows/ci.yml";
        for check in [
            (
                ci,
                "steps:\n  - run: cargo test --manifest-path native/member/Cargo.toml\n",
            ),
            (
                ci,
                "steps:\n  - run: cargo test -p member\n    working-directory: native\n",
            ),
            (
                "Makefile",
                "CARGO ?= cargo\ntest:\n\t$(CARGO) test --manifest-path native/Cargo.toml -p member\n",
            ),
        ] {
            let (found, _) = look(&[workspace, member, other, check]);
            assert!(
                !found.iter().any(|run| run.contains("--workspace")),
                "{found:?}"
            );
        }
    }

    #[test]
    fn a_folder_with_spaces_stays_one_argument_for_setup_and_tests() {
        let web = r#"{"scripts":{"test":"node --test"},"dependencies":{}}"#;
        let names = [
            "Math Tools/Cargo.toml",
            "Math Core/Cargo.toml",
            "Go API/go.mod",
            "Web App/package.json",
        ];
        let files: Files = names.map(|p| (p.to_owned(), Default::default())).into();
        let text = BTreeMap::from([("Web App/package.json", web.to_owned())]);
        let mut project = Project::new(&files, text);
        project.look();
        let mut checks = BTreeMap::new();
        for mut draft in std::mem::take(&mut project.found) {
            project.prepare(&mut draft.group);
            checks.insert(draft.from, draft.group);
        }
        for path in ["Math Tools/Cargo.toml", "Math Core/Cargo.toml"] {
            assert_eq!(checks[path].run, ["cargo", "test", "--manifest-path", path]);
        }
        let go = &checks["Go API/go.mod"];
        assert_eq!(go.run, ["go", "-C", "Go API", "test", "./..."]);
        assert_eq!(go.first, ["go", "-C", "Go API", "mod", "download"]);
        assert_eq!(
            checks["Web App/package.json"].first,
            ["npm", "install", "--prefix", "Web App", "--no-package-lock"]
        );
    }

    #[test]
    fn each_language_and_each_folder_of_its_own_is_tried_or_named() {
        let unit = "import unittest\nclass T(unittest.TestCase):\n    def test_a(self): pass\n";
        let plain = "def test_b():\n    pass\n";
        let test = r#"{"scripts":{"test":"jest"},"devDependencies":{"jest":"1"}}"#;
        let runs = |text: &[(&str, &str)]| {
            let (found, left) = look(text);
            let run = |row: String| row.split_once(": ").unwrap().1.replace(", ", "");
            (found.into_iter().map(run).collect::<Vec<_>>(), left)
        };
        let side = [
            ("server/go.mod", ""),
            ("server/deep/go.mod", ""),
            ("tool/Cargo.toml", "[workspace]\n"),
            ("testdata/x/go.mod", ""),
            ("back/pyproject.toml", ""),
            ("back/tests/test_a.py", plain),
            ("front/package.json", test),
        ];
        let pytest = "python3 -m pytest -c back/pyproject.toml back -o pythonpath=. src";
        assert_eq!(
            runs(&side).0,
            [
                "npm --prefix front run test",
                "go -C server test ./...",
                "cargo test --manifest-path tool/Cargo.toml --workspace",
                pytest,
            ]
        );
        // A project at the top finds those below by itself, and settings of its own stay.
        let top = [
            ("pyproject.toml", ""),
            side[4],
            side[5],
            ("go.mod", ""),
            side[0],
        ];
        assert_eq!(runs(&top).0, ["go test ./...", "python3 -m pytest"]);
        let set = [("back/tox.ini", "[pytest]\npythonpath = lib\n"), side[5]];
        assert_eq!(runs(&set).0, ["python3 -m pytest -c back/tox.ini back"]);
        // Python's own tests begin in the folder of their project, where they find its code.
        for (files, wanted) in [
            (
                &[("back/setup.py", ""), ("back/tests/test_a.py", unit)][..],
                &["sh -c cd back && python3 -m unittest discover -s tests"][..],
            ),
            (
                &[
                    ("libs/a/src/a/__init__.py", ""),
                    ("libs/a/tests/__init__.py", ""),
                    ("libs/a/tests/deep/__init__.py", ""),
                    ("libs/a/tests/deep/test_a.py", unit),
                    ("libs/b/b/__init__.py", ""),
                    ("libs/b/b/test_b.py", unit),
                    ("tools/test_c.py", unit),
                ],
                &[
                    "sh -c cd libs/a && PYTHONPATH=src python3 -m unittest discover -s tests -t .",
                    "sh -c cd libs/b && python3 -m unittest discover -s b -t .",
                    "sh -c cd tools && python3 -m unittest",
                ],
            ),
            // Those at the top find these themselves.
            (
                &[
                    ("tests/test_a.py", unit),
                    ("lib/__init__.py", ""),
                    ("lib/test_b.py", unit),
                ],
                &[
                    "python3 -m unittest",
                    "python3 -m unittest discover -s tests",
                ],
            ),
            (
                &[("test_a.py", plain), ("back/tests/test_a.py", unit)],
                &["python3 -m pytest"],
            ),
        ] {
            assert_eq!(runs(files).0, wanted, "{files:?}");
        }
        // `npm init` writes a test that only fails.
        let none = r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#;
        assert_eq!(
            runs(&[("package.json", none), side[6]]).0,
            runs(&side[6..]).0
        );
        // Only Django looks into this file.
        let left = runs(&[("tests/test_a.py", unit), ("polls/tests.py", unit)]).1;
        assert!(left.contains("polls/tests.py"), "{left}");

        let named = |text: &[(&str, &str)]| {
            let files: Files = text
                .iter()
                .map(|(p, _)| ((*p).into(), Default::default()))
                .collect();
            let text = text.iter().map(|(p, t)| (*p, (*t).into())).collect();
            let mut project = Project::new(&files, text);
            project.look();
            let found = std::mem::take(&mut project.found);
            project.unread(&found, false);
            let left = project.left.iter();
            left.map(|row| row["runs"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let maven = [("pom.xml", ""), ("src/A.java", ""), side[6]];
        assert_eq!(named(&maven), [""; 0]);
        let below = [("java/pom.xml", ""), ("java/src/A.java", "")];
        assert_eq!(named(&below), ["mvn verify"]);
        let flow = (
            ".github/workflows/a.yml",
            "steps:\n  - run: mvn -B package --file pom.xml\n",
        );
        assert_eq!(
            named(&[maven[0], maven[1], flow]),
            ["mvn -B package --file pom.xml"]
        );
        assert_eq!(
            named(&[("manage.py", ""), ("a/b.py", "")]),
            ["python3 manage.py test"]
        );
        assert_eq!(
            named(&[("site/Rakefile", ""), ("site/a.rb", "")]),
            ["bundle exec rake"]
        );
        // Nothing to test, or there to be tried by a test.
        assert_eq!(
            named(&[
                ("pom.xml", ""),
                ("fixtures/a/go.mod", ""),
                ("fixtures/a/b.go", "")
            ]),
            [""; 0]
        );
    }

    #[test]
    fn what_make_reads_or_may_have_read_is_neither_tried_again_nor_named() {
        // What is tried after these checks passed, and what is named at the end. `seen` is what
        // they opened, where the disk notes that.
        let after = |text: &[(&str, &str)], seen: Option<&str>| {
            let files = text.iter().map(|(p, _)| ((*p).into(), Default::default()));
            let files: Files = files.collect();
            let text = text.iter().map(|(p, t)| (*p, (*t).into())).collect();
            let mut project = Project::new(&files, text);
            project.look();
            let mut drafts = std::mem::take(&mut project.found);
            for draft in &mut drafts {
                match seen {
                    Some(seen) => draft.seen = argv(seen).into_iter().collect(),
                    None => draft.note = BLIND,
                }
            }
            let runs = |all: &[Draft]| all.iter().map(|d| d.group.run.clone()).collect::<Vec<_>>();
            let tried = runs(&drafts);
            project.fill(&drafts, &tried);
            let more = runs(&project.found).into_iter().map(|run| run.join(" "));
            let more: Vec<_> = more.collect();
            project.unread(&drafts, true);
            let left = project.left.iter();
            let left: Vec<_> = left
                .map(|row| row["from"].as_str().unwrap().to_owned())
                .collect();
            (more, left)
        };
        let none = || (vec![], vec![]);
        let only = |run: &str| (vec![run.to_owned()], vec![]);
        let rust = [("Cargo.toml", ""), ("src/lib.rs", "")];
        assert_eq!(after(&rust, None), none());
        let unit = [
            ("Makefile", "test:\n\tpython3 -m unittest\n"),
            ("tests/test_a.py", "import unittest\n"),
            ("a.py", ""),
        ];
        assert_eq!(after(&unit, None), none());
        assert_eq!(after(&unit, Some("a.py")), none());
        let usual = "python3 -m unittest discover -s tests";
        assert_eq!(after(&unit, Some("b.txt")), only(usual));
        // The same for a project in a folder of its own.
        let below = [
            ("Makefile", "test:\n\tcd back && python3 -m pytest\n"),
            (
                "back/pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = ['.']\n",
            ),
            ("back/tests/test_a.py", "def test_a():\n    pass\n"),
            ("back/a.py", ""),
        ];
        let usual = "python3 -m pytest -c back/pyproject.toml back";
        assert_eq!(after(&below, None), none());
        assert_eq!(after(&below, Some("back/a.py")), none());
        assert_eq!(after(&below, Some("backup/a.py")), only(usual));
        // No command here is about this, so it is still named.
        let java = [&rust[..], &[("app/pom.xml", ""), ("app/A.java", "")]].concat();
        assert_eq!(after(&java, None).1, ["app/pom.xml"]);
    }

    #[test]
    fn a_run_without_a_test_is_told_from_one_that_has_some() {
        let go = "?   \ta/b\t[no test files]\n";
        assert!(ran_none(go));
        assert!(!ran_none(&format!("{go}ok  \ta/c\t0.1s\n")));
        assert!(ran_none(
            "\nrunning 0 tests\n\ntest result: ok.\n\nrunning 0 tests\n"
        ));
        assert!(!ran_none("running 0 tests\nrunning 1 test\n"));
        assert!(!ran_none("3 passed\n"));
        let gradle = "> Task :a:compileJava\n> Task :a:test NO-SOURCE\n";
        assert!(ran_none(gradle));
        assert!(!ran_none(&format!("{gradle}> Task :b:test\n")));
        let ctest = "Test project /p/build\nNo tests were found!!!\n";
        assert!(ran_none(ctest));
        assert!(!ran_none("100% tests passed, 0 tests failed out of 2\n"));
        let maven = "[INFO] No tests to run.\n";
        assert!(ran_none(maven));
        assert!(!ran_none(&format!(
            "{maven}[INFO] Tests run: 2, Failures: 0\n"
        )));
    }

    #[test]
    fn a_check_needs_all_but_what_it_never_looked_at() {
        let all = [
            "Cargo.toml",
            "README.md",
            "a.png",
            "docs/a.md",
            "docs/deep/b.md",
            "src/lib.rs",
            "src/new.rs",
            "tests/data/a.txt",
            "tests/data/notes.md",
            "web/a.ts",
            "web/b/c.ts",
        ];
        let files: Files = all.map(|p| (p.to_owned(), Default::default())).into();
        let some = |own, seen: &str| {
            let seen = argv(seen).into_iter().collect();
            needs(&files, &seen, own, vec![]).join(" ")
        };
        let needs = |seen: &str| some(None, seen);
        assert_eq!(
            needs("Cargo.toml src/ src/lib.rs"),
            "** !docs/** !web/** !**/*.md !**/*.png !checks.json"
        );
        // One that lists a folder may look for names only.
        assert_eq!(
            needs("src/lib.rs tests/data/"),
            "** !docs/** !web/** !**/*.png !checks.json"
        );
        // One that lists every folder is after something else.
        assert_eq!(
            needs("docs/ docs/deep/ src/ src/lib.rs tests/ tests/data/ web/ web/b/"),
            "** !**/*.md !**/*.png !checks.json"
        );
        assert_eq!(needs(&all.join(" ")), ALL);
        // What it can find by looking stays: code in its language, and data.
        assert_eq!(
            needs("src/lib.rs web/b/ web/b/c.ts"),
            "** !docs/** !**/*.md !**/*.png !checks.json"
        );
        // One that works in a folder of its own looks around only there.
        assert_eq!(
            some(Some("web"), "web/b/ web/b/c.ts"),
            "** !docs/** !src/** !tests/** !**/*.md !**/*.png !checks.json"
        );
        // Of many others it names only those that it reads.
        let many: Files = (0..12)
            .map(|n| (format!("libs/p{n}/a.py"), Default::default()))
            .collect();
        let seen = ["libs/p3/", "libs/p3/a.py", "libs/p5/a.py"].map(str::to_owned);
        assert_eq!(
            super::needs(&many, &seen.into(), Some("libs/p3"), vec![]).join(" "),
            "** !libs/*/** libs/p3/** libs/p5/** !checks.json"
        );
    }
}

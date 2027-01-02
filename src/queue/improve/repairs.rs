use super::*;
use crate::news::RepairEcosystem as Ecosystem;

const NPM_FILES: &[&str] = &["package-lock.json", "package.json"];
const GO_FILES: &[&str] = &["go.mod", "go.sum"];
const CARGO_FILES: &[&str] = &["Cargo.lock", "Cargo.toml"];
const PYPI_FILES: &[&str] = &["Pipfile", "Pipfile.lock"];
const RUBYGEMS_FILES: &[&str] = &["Gemfile", "Gemfile.lock"];
/// Python projects of uv and Poetry, which `spool news repair --ecosystem pypi` takes as well as
/// those of Pipenv.
const UV_FILES: &[&str] = &["pyproject.toml", "uv.lock"];
const POETRY_FILES: &[&str] = &["poetry.lock", "pyproject.toml"];
const PIP_FILE: &str = "requirements.txt";

/// Whether this holds the packages for the tests of a project with a `requirements.txt`, such as
/// `requirements-dev.txt`. A repair moves the version there too.
fn for_tests(file: &str) -> bool {
    let kind = file.strip_suffix(".txt").and_then(|name| {
        let after = name.strip_prefix("requirements");
        let after = after.and_then(|kind| kind.strip_prefix(['-', '_']));
        let before = name.strip_suffix("requirements");
        after.or_else(|| before?.strip_suffix(['-', '_']))
    });
    matches!(kind, Some("dev" | "test" | "tests"))
}
/// JavaScript projects of pnpm. The versions that all of its packages share stand in a third file.
const PNPM_FILES: &[&str] = &["package.json", "pnpm-lock.yaml"];
const PNPM_SHARED: &str = "pnpm-workspace.yaml";
const ECOSYSTEMS: [Ecosystem; 5] = [
    Ecosystem::Npm,
    Ecosystem::Go,
    Ecosystem::Cargo,
    Ecosystem::Pypi,
    Ecosystem::Rubygems,
];

impl Ecosystem {
    fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Go => "go",
            Self::Cargo => "cargo",
            Self::Pypi => "pypi",
            Self::Rubygems => "rubygems",
        }
    }

    fn settings(self, program: &Program) -> (Option<&str>, Option<&str>) {
        match self {
            Self::Npm => (
                program.npm_repairs.as_deref(),
                program.npm_repair_prs.as_deref(),
            ),
            Self::Go => (
                program.go_repairs.as_deref(),
                program.go_repair_prs.as_deref(),
            ),
            Self::Cargo => (
                program.cargo_repairs.as_deref(),
                program.cargo_repair_prs.as_deref(),
            ),
            Self::Pypi => (
                program.pypi_repairs.as_deref(),
                program.pypi_repair_prs.as_deref(),
            ),
            Self::Rubygems => (
                program.rubygems_repairs.as_deref(),
                program.rubygems_repair_prs.as_deref(),
            ),
        }
    }

    fn files(self) -> &'static [&'static str] {
        match self {
            Self::Npm => NPM_FILES,
            Self::Go => GO_FILES,
            Self::Cargo => CARGO_FILES,
            Self::Pypi => PYPI_FILES,
            Self::Rubygems => RUBYGEMS_FILES,
        }
    }

    /// The folders of the projects whose two files this area may change, "" for the root.
    fn projects(self, area: &Area) -> Vec<String> {
        let folder = |file: &String| {
            let pair = |files: &[&str]| {
                let folder = file.strip_suffix(files[0])?;
                let whole = folder.is_empty() || folder.ends_with('/');
                (whole && area.files.contains(&format!("{folder}{}", files[1])))
                    .then(|| folder.trim_end_matches('/').to_owned())
            };
            let python = matches!(self, Self::Pypi);
            pair(self.files())
                .or_else(|| matches!(self, Self::Npm).then(|| pair(PNPM_FILES))?)
                .or_else(|| python.then(|| pair(UV_FILES))?)
                .or_else(|| python.then(|| pair(POETRY_FILES))?)
                .or_else(|| python.then(|| pair(&[PIP_FILE, PIP_FILE]))?)
        };
        let mut folders = Vec::new();
        for folder in area.files.iter().filter_map(folder) {
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
        folders
    }

    /// With the names of the files as they are in the folder of the project.
    fn accepts(self, mut files: Vec<String>) -> bool {
        // A workspace has one lock, and each of its packages has a manifest of its own.
        match self {
            Self::Npm => files.retain(|file| !file.ends_with("/package.json")),
            Self::Cargo => files.retain(|file| !file.ends_with("/Cargo.toml")),
            Self::Pypi => {
                files.retain(|file| !file.ends_with("/pyproject.toml") && !for_tests(file))
            }
            _ => (),
        }
        // Where its range allows the fixed version, only the lock changes.
        let alone = self.locks()[0];
        let python = matches!(self, Self::Pypi)
            && (files == UV_FILES
                || files == POETRY_FILES
                || files == ["poetry.lock"]
                || files == [PIP_FILE]);
        let more = |file: &String| ![PNPM_FILES[0], PNPM_SHARED].contains(&file.as_str());
        let pnpm =
            matches!(self, Self::Npm) && files.iter().filter(|file| more(file)).eq([PNPM_FILES[1]]);
        files == self.files() || files == [alone] || python || pnpm
    }

    /// The files that can hold the version of each package.
    fn locks(self) -> &'static [&'static str] {
        match self {
            Self::Npm => &["package-lock.json", "pnpm-lock.yaml"],
            Self::Cargo => &["Cargo.lock"],
            Self::Rubygems => &["Gemfile.lock"],
            Self::Go => &["go.mod"],
            Self::Pypi => &["uv.lock", "Pipfile.lock", "poetry.lock", PIP_FILE],
        }
    }

    fn test(self) -> &'static str {
        match self {
            Self::Npm => "npm test",
            Self::Go => "go test -mod=readonly -count=1 -json ./...",
            Self::Cargo => "cargo test --locked --color never",
            Self::Pypi => "pipenv run python -m pytest",
            Self::Rubygems => "bundle exec rake test",
        }
    }
}

/// Where packages are kept that belong to somebody else or are old on purpose.
const NOT_OURS: &[&str] = &["node_modules", "vendor", "fixtures", "testdata"];

/// An area with the manifests and lockfiles of every project that the repository holds in
/// this commit.
fn every_project(repo: &Path, commit: &str) -> Result<Area> {
    let known = ECOSYSTEMS
        .iter()
        .flat_map(|eco| eco.files())
        .chain(UV_FILES)
        .chain(["poetry.lock"].iter())
        .chain(PNPM_FILES);
    let known: Vec<&str> = known.copied().chain([PIP_FILE, PNPM_SHARED]).collect();
    let git = |args: &[&str]| transport::project_git(repo, args, &[], None);
    // Against nothing at all, a diff names every file, and it takes patterns. The names of all
    // files of a large repository are too many.
    let nothing = git(&["hash-object", "-t", "tree", "--stdin"])?;
    let nothing = String::from_utf8(nothing.stdout)?;
    let mut args = vec!["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
    args.extend([nothing.trim(), commit, "--"]);
    let names = known.iter().copied().chain(["*requirements*.txt"]);
    let patterns: Vec<_> = names.map(|name| format!(":(glob)**/{name}")).collect();
    args.extend(patterns.iter().map(String::as_str));
    let tree = git(&args)?;
    ensure!(tree.success, "cannot list the files of the project");
    let ours = |file: &&str| {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        (known.contains(&name) || for_tests(name))
            && !folder.split('/').any(|part| NOT_OURS.contains(&part))
    };
    let files = String::from_utf8_lossy(&tree.stdout);
    let files: Vec<&str> = files.split('\0').filter(ours).collect();
    Ok(serde_json::from_value(
        json!({"id":"every project","files":files,"tests":[],"test":[]}),
    )?)
}

fn branch_ok(repo: &Path, name: &str) -> Result<bool> {
    let name_ok = ["check-ref-format", &format!("refs/heads/{name}")];
    Ok(!name.starts_with('-') && transport::project_git(repo, &name_ok, &[], None)?.success)
}

pub(super) fn validate(program: &Program, repo: &Path) -> Result<()> {
    if let Some(into) = &program.repair_prs {
        ensure!(branch_ok(repo, into)?, "`repair_prs` must name a branch");
    }
    for ecosystem in ECOSYSTEMS {
        let name = ecosystem.name();
        let (area, target) = ecosystem.settings(program);
        if let Some(id) = area {
            let area = program
                .area(id)
                .with_context(|| format!("unknown {name} repair area: {id}"))?;
            let files = ecosystem.files();
            ensure!(
                !ecosystem.projects(area).is_empty(),
                "{name} repair area {id} must allow {} and {}{}",
                files[0],
                files[1],
                match ecosystem {
                    Ecosystem::Npm => ", or package.json and pnpm-lock.yaml",
                    Ecosystem::Pypi =>
                        ", or pyproject.toml and uv.lock or poetry.lock, or requirements.txt",
                    _ => "",
                }
            );
        }
        if let Some(into) = target {
            ensure!(area.is_some(), "`{name}_repair_prs` needs `{name}_repairs`");
            ensure!(
                branch_ok(repo, into)?,
                "`{name}_repair_prs` must name a branch"
            );
        }
    }
    Ok(())
}

fn reachability(repair: &Value) -> String {
    let location = &repair["reachability_location"];
    let reached = match repair["reached"].as_str() {
        Some("imported") => match (location["file"].as_str(), location["line"].as_u64()) {
            (Some(file), Some(line)) => {
                let file = file.replace('`', "\\u{60}");
                let file = file.escape_debug();
                let note = if repair["reachability_type_reference"].as_bool() == Some(true) {
                    "; possible type reference, may be erased at compile time"
                } else {
                    ""
                };
                format!("imported (`{file}:{line}`{note})")
            }
            _ => "unknown".into(),
        },
        Some("not imported") => "not imported".into(),
        _ => "unknown".into(),
    };
    let method = repair["reachability_method"]
        .as_str()
        .unwrap_or("No import evidence available");
    format!(
        "Reached: {reached}.\n\nMethod: {method}. This is package import evidence, not proof that the vulnerable code runs."
    )
}

/// What the loop does about dependency repairs now, and what its last pass had no time for.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Repairs {
    /// The project whose repairs are tested, and since when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    now: Option<String>,
    #[serde(default)]
    since: u64,
    /// When this pass began, and how many seconds the last one took.
    #[serde(default)]
    began: u64,
    #[serde(default)]
    took: u64,
    /// How many repairs had no turn yet.
    #[serde(default)]
    waiting: u64,
}

impl Repairs {
    /// How many seconds the repairs of a project usually take at most. No other one starts
    /// after that, and an hour ends the last one too.
    pub const USUAL: u64 = 25 * 60;

    /// A loop begins. One before it can have ended in the middle of a pass.
    pub fn begin(&mut self, program: &Program) {
        self.now = None;
        if !enabled(program) {
            *self = Self::default();
        }
    }

    pub fn go_on(&mut self, project: &str) {
        if self.now.is_none() {
            self.began = now();
        }
        if self.now.as_deref() != Some(project) {
            (self.now, self.since) = (Some(project.into()), now());
        }
    }

    pub fn end(&mut self, report: &Value) {
        self.took = if self.busy() { self.takes() } else { 0 };
        self.now = None;
        // A pass that did not get to its end says nothing about them.
        let whole = report["status"] != "error" && report["status"] != "stopped";
        if let Some(waiting) = report["waiting"].as_u64().or(whole.then_some(0)) {
            self.waiting = waiting;
        }
    }

    pub fn busy(&self) -> bool {
        self.now.is_some()
    }

    fn takes(&self) -> u64 {
        now().saturating_sub(self.began)
    }

    /// How many seconds something usually waits for the loop because of these. Nothing begins
    /// or lands during a pass, and only a long one is worth a word.
    pub fn usual(&self) -> u64 {
        let long = self.took > 600 || self.busy() && self.takes() > 600;
        if long { Self::USUAL } else { 0 }
    }

    pub fn view(&self, live: bool) -> Option<Value> {
        let mut row = json!({});
        if let Some(project) = self.now.as_ref().filter(|_| live) {
            row = json!({"now":project, "since":self.since});
        }
        if self.waiting > 0 {
            row["waiting"] = json!(self.waiting);
        }
        row.as_object()
            .is_some_and(|row| !row.is_empty())
            .then_some(row)
    }
}

/// What had its turn in the passes so far, the last one at the end. The project keeps it beside
/// what the requests are of, so it holds without a loop and after a restart too.
struct Turns<'a> {
    repo: &'a Path,
    name: String,
    before: String,
}

impl<'a> Turns<'a> {
    fn of(repo: &'a Path, ecosystem: Ecosystem, into: Option<&str>, at: &str) -> Result<Self> {
        let id = hash(&(into, at))?;
        let name = format!("refs/spool/{}-repair-turns/{id}", ecosystem.name());
        let kept = transport::project_git(repo, &["cat-file", "blob", &name], &[], None)?;
        // Without it every repair has its first turn.
        let before = kept.success.then(|| String::from_utf8(kept.stdout).ok());
        Ok(Self {
            repo,
            name,
            before: before.flatten().unwrap_or_default(),
        })
    }

    /// Keep who had a turn in this pass. Says how many still had none, or nothing if nobody
    /// looked at the project.
    fn keep(&self, report: &Value) -> Result<Option<usize>> {
        let rows = report["repairs"].as_array().map_or(&[][..], Vec::as_slice);
        if !report["base"].is_string() {
            return Ok(None);
        }
        let failed = |row: &Value| {
            let all = report["proposals"].as_array().into_iter().flatten();
            let mut failed = all.filter(|made| made["status"] == "failed");
            failed.any(|made| {
                ["package", "version"]
                    .iter()
                    .all(|key| made[key] == row[key])
            })
        };
        let (mut waits, mut again, mut had) = (vec![], vec![], vec![]);
        for row in rows {
            let Some(cause) = row["cause"].as_str() else {
                continue;
            };
            match row["status"] == "not_tried" {
                true => waits.push(cause),
                // It passed, and only the way to its request failed. So it is next.
                false if failed(row) => again.push(cause),
                false => had.push(cause),
            }
        }
        let before = || self.before.split_whitespace();
        let first = waits.iter().filter(|cause| before().all(|b| b != **cause));
        let first = first.count();
        let longest = before().filter(|cause| waits.contains(cause));
        let after: Vec<_> = again.into_iter().chain(longest).chain(had).collect();
        let after = after.join(" ");
        if after != self.before {
            let git = |args: &[&str], text: &str| {
                let out = transport::project_git(self.repo, args, text.as_bytes(), None)?;
                ensure!(out.success, "cannot keep which repairs had their turn");
                Ok(String::from_utf8(out.stdout)?)
            };
            let made = git(&["hash-object", "-w", "--stdin"], &after)?;
            git(&["update-ref", &self.name, made.trim()], "")?;
        }
        Ok(Some(first))
    }
}

pub(crate) fn run(path: &Path) -> Result<Value> {
    let (program, repo) = Program::project(path)?;
    let scan =
        |dir: &Path, ecosystem, tried: &str| crate::news::repair_batch(dir, ecosystem, Some(tried));
    pass(&program, &repo, None, &|| Ok(false), &|_| Ok(()), scan)
}

#[cfg(test)]
fn prepare(path: &Path, scan: impl Fn(&Path, Ecosystem) -> Result<Value>) -> Result<Value> {
    let (program, repo) = Program::project(path)?;
    let scan = |dir: &Path, ecosystem, _: &str| scan(dir, ecosystem);
    pass(&program, &repo, None, &|| Ok(false), &|_| Ok(()), scan)
}

pub(super) fn enabled(program: &Program) -> bool {
    let own = |eco: &Ecosystem| eco.settings(program).0.is_some();
    program.repair_prs.is_some() || ECOSYSTEMS.iter().any(own)
}

/// `goes_on` hears the project before its repairs are tested and before each one is proposed.
pub(super) fn pass(
    program: &Program,
    repo: &Path,
    checkout: Option<&Tree>,
    stopped: &dyn Fn() -> Result<bool>,
    goes_on: &dyn Fn(&str) -> Result<()>,
    scan: impl Fn(&Path, Ecosystem, &str) -> Result<Value>,
) -> Result<Value> {
    let mut reports = Vec::new();
    let mut projects = Vec::new();
    let every = program.repair_prs.as_deref();
    let every = every.map(|into| {
        // The repairs are for that branch, whatever this checkout stands on.
        let commit = checkout.map_or(Ok("HEAD".into()), |tree| tip_of(tree, repo, into))?;
        anyhow::Ok((every_project(repo, &commit)?, into))
    });
    let every = every.transpose()?;
    for ecosystem in ECOSYSTEMS {
        let (area, into, named) = match (ecosystem.settings(program), &every) {
            ((Some(id), into), _) => {
                let area = program.area(id).context("unknown repair area")?;
                (area, into, true)
            }
            (_, Some((area, into))) => (area, Some(*into), false),
            _ => continue,
        };
        let folders = ecosystem.projects(area);
        projects.extend(
            folders
                .into_iter()
                .map(|at| (ecosystem, area, into, named, at)),
        );
    }
    let single = projects.len() == 1;
    for (ecosystem, area, into, named, folder) in projects {
        if stopped()? {
            break;
        }
        let name = match folder.as_str() {
            "" => ecosystem.name().to_owned(),
            folder => format!("{} in {folder}", ecosystem.name()),
        };
        // Whoever asks whether to stop goes on otherwise.
        let stopped = || {
            goes_on(&name)?;
            stopped()
        };
        let turns = Turns::of(repo, ecosystem, into, &folder)?;
        let scan = |dir: &Path| {
            if stopped()? {
                Ok(json!({"status":"stopped","repairs":[]}))
            } else {
                // Not every project in a repository has tests, or a lockfile that can be read.
                let report = scan(&dir.join(&folder), ecosystem, &turns.before);
                report.or_else(|error| match named {
                    true => Err(error),
                    false => {
                        Ok(json!({"status":"skipped","reason":format!("{error:#}"),"repairs":[]}))
                    }
                })
            }
        };
        let report = match checkout.zip(into) {
            Some((tree, target)) => scan_target(tree, repo, target, scan),
            None => into
                .map_or(Ok(()), |target| deliverable(repo, target))
                .and_then(|()| scan(repo)),
        }
        .and_then(|report| finish(repo, ecosystem, area, &folder, into, report, &stopped))
        .and_then(|mut report| {
            // What a stop kept from its request has its turn again.
            let waiting = match stopped()? {
                true => None,
                false => turns.keep(&report)?,
            };
            for row in report["repairs"].as_array_mut().into_iter().flatten() {
                row.as_object_mut().map(|row| row.remove("cause"));
            }
            if let Some(waiting @ 1..) = waiting {
                report["waiting"] = json!(waiting);
            }
            Ok(report)
        });
        reports.push((name, report));
    }
    if stopped()? {
        let mut report = if single {
            let mut report = reports.pop().map_or_else(
                || json!({"version":1,"proposed":0}),
                |(_, result)| scan_report(result),
            );
            let fields = report.as_object_mut().context("invalid repair report")?;
            for key in ["repairs", "proposals"] {
                fields.entry(key).or_insert_with(|| json!([]));
            }
            report
        } else {
            combine(reports)
        };
        report["status"] = json!("stopped");
        return Ok(report);
    }
    match reports.len() {
        0 => {
            let status = every.map_or("disabled", |_| "no project with a lockfile");
            Ok(json!({"version": 1, "status": status, "proposed": 0, "proposals": []}))
        }
        1 => reports.pop().unwrap().1,
        _ => Ok(combine(reports)),
    }
}

/// Say what keeps the pull requests from being opened before the long test and not after it.
fn deliverable(repo: &Path, target: &str) -> Result<()> {
    let ship = ship::Ship::repair_prs(target);
    Tree::detached(repo, "HEAD", |tree| {
        let base = tree.text(&["rev-parse", "HEAD"])?;
        ship::Hub::new(&ship, tree, repo).repair_repo(&base)?;
        Ok(())
    })
}

fn scan_target(
    tree: &Tree,
    repo: &Path,
    target: &str,
    scan: impl FnOnce(&Path) -> Result<Value>,
) -> Result<Value> {
    let tip = tip_of(tree, repo, target)?;
    Tree::detached(repo, &tip, |scan_tree| scan(&scan_tree.dir))
}

/// The commit that this branch has on origin now.
fn tip_of(tree: &Tree, repo: &Path, target: &str) -> Result<String> {
    let ship = ship::Ship::repair_prs(target);
    let hub = ship::Hub::new(&ship, tree, repo);
    hub.fetch_target()?;
    tree.text(&["rev-parse", "--verify", &hub.there()])
}

fn scan_report(result: Result<Value>) -> Value {
    result.unwrap_or_else(|error| json!({"status":"error","reason":format!("{error:#}")}))
}

fn combine(reports: Vec<(String, Result<Value>)>) -> Value {
    let reports = reports
        .into_iter()
        .map(|(name, result)| (name, scan_report(result)))
        .collect::<serde_json::Map<_, _>>();
    let sum = |key| {
        reports
            .values()
            .filter_map(|report| report[key].as_u64())
            .sum::<u64>()
    };
    let mut report = json!({"version":1,"proposed":sum("proposed")});
    if reports.values().any(|r| r["status"] == "error") {
        report["status"] = json!("error");
    }
    if reports.values().any(|r| r.get("opened").is_some()) {
        report["opened"] = json!(sum("opened"));
    }
    if reports.values().any(|r| r.get("waiting").is_some()) {
        report["waiting"] = json!(sum("waiting"));
    }
    report["ecosystems"] = json!(reports);
    report
}

fn finish(
    repo: &Path,
    ecosystem: Ecosystem,
    area: &Area,
    folder: &str,
    into: Option<&str>,
    mut report: Value,
    stopped: &dyn Fn() -> Result<bool>,
) -> Result<Value> {
    let proposals = if stopped()? {
        vec![]
    } else {
        propose(repo, ecosystem, area, folder, into, &report, stopped)?
    };
    let proposed = proposals
        .iter()
        .filter(|row| row["status"] == "proposed")
        .count();
    if let Some(repairs) = report["repairs"].as_array_mut() {
        for repair in repairs {
            if let Some(row) = repair.as_object_mut() {
                row.remove("patch");
            }
        }
    }
    report["proposed"] = json!(proposed);
    if into.is_some() {
        if proposals.iter().any(|row| row["status"] == "failed") {
            report["status"] = json!("error");
        }
        report["opened"] = json!(
            proposals
                .iter()
                .filter(|row| row["delivery"]["status"] == "opened")
                .count()
        );
    }
    report["proposals"] = json!(proposals);
    Ok(report)
}

fn propose(
    repo: &Path,
    ecosystem: Ecosystem,
    area: &Area,
    folder: &str,
    into: Option<&str>,
    report: &Value,
    stopped: &dyn Fn() -> Result<bool>,
) -> Result<Vec<Value>> {
    let repairs = report["repairs"]
        .as_array()
        .context("missing tested repairs")?;
    let mut tested = repairs
        .iter()
        .filter(|row| row["status"] == "tested")
        .peekable();
    let name = ecosystem.name();
    let pushed = format!("refs/spool/{name}-repair-about/");
    let pushed = transport::project_git(repo, &["for-each-ref", "--count=1", &pushed], &[], None)?;
    let looked = report.get("status").is_none() && into.is_some() && !pushed.stdout.is_empty();
    if tested.peek().is_none() && !looked {
        return Ok(vec![]);
    }
    let base = report["base"].as_str().context("missing repair baseline")?;
    ensure!(
        matches!(base.len(), 40 | 64) && base.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid repair baseline"
    );
    Tree::detached(repo, base, |tree| {
        let ship = into.map(ship::Ship::repair_prs);
        let hub = ship.as_ref().map(|ship| ship::Hub::new(ship, tree, repo));
        let forge = hub.as_ref().map(|hub| hub.repair_repo(base)).transpose()?;
        let mut proposals = Vec::new();
        for repair in tested {
            if stopped()? {
                break;
            }
            proposals.push(
                proposal(
                    tree,
                    base,
                    ecosystem,
                    (area, folder),
                    repair,
                    hub.as_ref().zip(forge.as_ref()),
                    stopped,
                )
                .unwrap_or_else(|error| {
                    json!({
                        "area":area.id, "package":repair["package"], "version":repair["version"],
                        "status":"failed", "reason":format!("{error:#}")
                    })
                }),
            );
        }
        if let Some((hub, (forge, tip))) = hub.as_ref().zip(forge.as_ref()).filter(|_| looked)
            && !stopped()?
        {
            let locks = ecosystem.locks().iter();
            let locks: Vec<_> = locks.map(|lock| Path::new(folder).join(lock)).collect();
            // What was read here says nothing of a branch that has other versions by now.
            let mut args = vec!["diff", "--quiet", base, tip, "--"];
            args.extend(locks.iter().filter_map(|lock| lock.to_str()));
            if tree.git(&args, &[])?.success {
                let read = |lock: &PathBuf| {
                    let text = fs::read(tree.dir.join(lock)).ok()?;
                    Some((lock.clone(), String::from_utf8_lossy(&text).into_owned()))
                };
                let locks: Vec<_> = locks.iter().filter_map(read).collect();
                let gone = |of: &ship::Repair| {
                    let found =
                        |row: &Value| row["package"] == of.package && row["version"] == of.version;
                    // A package from another registry is not looked at, but it is there.
                    of.folder == folder
                        && !repairs.iter().any(found)
                        && !locks
                            .iter()
                            .any(|(file, text)| holds(file, text, &of.package, &of.version))
                };
                proposals.extend(hub.close_repairs(forge, name, gone)?);
            }
        }
        Ok(proposals)
    })
}

/// Whether a lockfile still has this version of a package. In all of them it stands right after
/// the name, and a range such as `^1.0.0` is no version.
fn holds(file: &Path, lock: &str, package: &str, version: &str) -> bool {
    if file.ends_with(PNPM_FILES[1]) {
        // Here other packages follow closely, and the version always stands beside its name.
        let entry = format!("{package}@{version}");
        return lock.match_indices(&entry).any(|(at, _)| {
            let before = lock[..at].chars().next_back();
            let after = lock[at + entry.len()..].chars().next();
            before.is_none_or(|c| " '(\n".contains(c)) && after.is_none_or(|c| ":'()".contains(c))
        });
    }
    let part = |c: char| c.is_alphanumeric() || "_-".contains(c);
    let digit = |c: char| c.is_ascii_digit() || c == '.';
    lock.match_indices(package).any(|(at, _)| {
        let rest = &lock[at + package.len()..];
        if lock[..at].ends_with(part) || rest.starts_with(part) {
            return false;
        }
        let near: String = rest.chars().take(200).collect();
        near.match_indices(version).any(|(at, _)| {
            let (before, after) = (&near[..at], &near[at + version.len()..]);
            let sign = before.trim_end();
            (sign.ends_with("==") || !sign.ends_with(['<', '>', '=', '~', '^', '!']))
                && !before.ends_with(digit)
                && !after.starts_with(|c: char| part(c) || c == '.' || c == '+')
        })
    })
}

/// The same package can be in two projects of one repository.
fn named_here(package: &str, folder: &str) -> String {
    match folder {
        "" => package.to_owned(),
        folder => format!("{package} in {folder}"),
    }
}

fn proposal(
    tree: &Tree,
    base: &str,
    ecosystem: Ecosystem,
    (area, folder): (&Area, &str),
    repair: &Value,
    delivery: Option<(&ship::Hub<'_>, &(String, String))>,
    stopped: &dyn Fn() -> Result<bool>,
) -> Result<Value> {
    let name = ecosystem.name();
    let field = |key: &str| {
        repair[key]
            .as_str()
            .with_context(|| format!("missing {name} repair {key}"))
    };
    let (package, version) = (field("package")?, field("version")?);
    // An update of the packages that ask for it can leave it out.
    let fixed = repair["fixed"].as_str();
    let patch = field("patch")?;
    let package_here = named_here(package, folder);
    let id = hash(&(base, &package_here, version, fixed))?;
    let branch = format!("spool/{name}-repairs/{id}");
    let reference = format!("refs/heads/{branch}");
    let mut row = json!({"area":area.id, "package":package, "version":version, "branch":branch});
    let exists = || {
        tree.git(&["show-ref", "--verify", "--quiet", &reference], &[])
            .map(|out| out.success)
    };
    let known = exists()?;
    if known && delivery.is_none() {
        row["status"] = json!("already_proposed");
        return Ok(row);
    }
    let place = named_here("", folder);
    let title = match fixed {
        Some(fixed) => format!("Repair {name} {package} from {version} to {fixed}{place}"),
        None => format!("Update what brings {name} {package} {version}{place}"),
    };
    let change = (patch.as_bytes().to_vec(), title.clone());
    let commit = tree
        .stack(base, &[change], false)?
        .pop()
        .flatten()
        .with_context(|| format!("tested {name} repair no longer applies"))?;
    let inside = |file: String| {
        let name = Path::new(&file).strip_prefix(folder).ok()?;
        area.files
            .contains(&file)
            .then(|| name.to_str().map(str::to_owned))?
    };
    let changed = tree.files(&commit)?;
    let files: Option<Vec<_>> = changed.iter().cloned().map(inside).collect();
    ensure!(
        files.is_some_and(|files| ecosystem.accepts(files)),
        "{name} repair changed files outside its area"
    );
    if let Some((_, (_, tip))) = delivery {
        for file in &changed {
            let at = |commit| tree.git(&["rev-parse", &format!("{commit}:{file}")], &[]);
            ensure!(
                at(base)?.stdout == at(tip)?.stdout,
                "`{file}` changed on GitHub since the commit that was tested. The loop takes that in and tests it again. By hand, pull it first and then run this again"
            );
        }
    }
    let created = !known
        && tree
            .git(&["update-ref", &reference, &commit, ""], &[])?
            .success;
    if created {
        row["status"] = json!("proposed");
        row["commit"] = json!(commit);
    } else if exists()? {
        row["status"] = json!("already_proposed");
    } else {
        bail!("cannot create {name} repair proposal {branch}");
    }
    if let Some((hub, (repo, _))) = delivery {
        let on = tree.text(&["rev-parse", "--verify", &reference])?;
        if on != commit {
            let expected = tree.text(&["rev-parse", &format!("{commit}^{{tree}}")])?;
            ensure!(
                tree.text(&["rev-list", "--parents", "-n", "1", &on])? == format!("{on} {base}")
                    && tree.text(&["rev-parse", &format!("{on}^{{tree}}")])? == expected,
                "local repair branch {branch} no longer holds just the tested repair"
            );
        }
        let ids = repair["advisories"]
            .as_array()
            .context("missing repair advisories")?;
        let ids: Vec<&str> = ids
            .iter()
            .map(|id| id.as_str().context("invalid advisory ID"))
            .collect::<Result<_>>()?;
        ensure!(
            !ids.is_empty() && repair["test_exit"] == 0,
            "missing repair test evidence"
        );
        let reached = reachability(repair);
        let askers = repair["brought_by"].as_array().into_iter().flatten();
        let askers: Vec<_> = askers
            .filter_map(Value::as_str)
            .map(|asker| format!("`{asker}`"))
            .take(5)
            .collect();
        let brought = if askers.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nThis project does not name it. It comes with {}.",
                askers.join(", ")
            )
        };
        let others = others(&repair["also_changed"]);
        let fix = match fixed {
            Some(fixed) => format!("Fixed version: `{fixed}` (was `{version}`)."),
            None => format!("Nothing needs `{package}` any more (was `{version}`)."),
        };
        let newer = repair["go_version_upgrade"]["to"]
            .as_str()
            .map_or(String::new(), |go| {
                format!("\n\nThe fixed version needs Go {go}, so `go.mod` asks for that now.")
            });
        let body = format!(
            "OSV advisories: {}\n\n{fix}{brought}{others}{newer}\n\nTest: `{}` passed (exit 0) on the isolated repair.\n\n{reached}",
            ids.iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", "),
            repair["test_command"].as_str().unwrap_or(ecosystem.test())
        );
        let cause = hash(&(hub.target(), &package_here, version))?;
        let head = format!("spool/{name}-repair-prs/{cause}");
        if stopped()? {
            return Ok(row);
        }
        row["delivery"] = hub.offer_repair(repo, name, &head, &on, &title, &body)?;
        let of = ship::Repair {
            folder: folder.into(),
            package: package.into(),
            version: version.into(),
            closed: false,
        };
        hub.keep_repair(repo, name, &head, &of)?;
        row["delivery"]["branch"] = json!(head);
        // The request has it now, so nobody needs what was made on an earlier commit.
        let made = format!("refs/heads/spool/{name}-repairs/");
        let form = "--format=%(refname) %(objectname) %(parent) %(if)%(worktreepath)%(then)used%(else)free%(end)";
        for line in tree.text(&["for-each-ref", form, &made])?.lines() {
            let [old, commit, from, "free"] = *line.split(' ').collect::<Vec<_>>() else {
                continue;
            };
            // Its name is made from what it stands on. With more in it, it is somebody's own.
            let own = format!("{made}{}", hash(&(from, &package_here, version, fixed))?);
            if old == own && old != reference {
                tree.git(&["update-ref", "-d", old, commit], &[])?;
            }
        }
    }
    Ok(row)
}

/// What else a repair changes, since whoever reads a pull request does not read a lockfile.
fn others(rows: &Value) -> String {
    let rows = rows.as_array().map_or(&[][..], Vec::as_slice);
    let versions = |row: &Value| {
        let all = row.as_array().into_iter().flatten();
        all.filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
    };
    let mut told: Vec<_> = rows
        .iter()
        .take(8)
        .map(|row| {
            let name = row["package"].as_str().unwrap_or_default();
            match (versions(&row["from"]), versions(&row["to"])) {
                (_, to) if to.is_empty() => format!("`{name}` goes"),
                (from, to) if from.is_empty() => format!("`{name}` {to} comes"),
                (from, to) => format!("`{name}` {from} to {to}"),
            }
        })
        .collect();
    if rows.len() > told.len() {
        told.push(format!("{} more", rows.len() - told.len()));
    }
    match told.is_empty() {
        true => String::new(),
        false => format!("\n\nIt also changes others: {}.", told.join(", ")),
    }
}

/// How long the loop does its own work before the next pass. A pass tests each repair again, so
/// it gets a sixth of the time, and more only where a finding would wait for over an hour. Where
/// no pause is short enough for that, the loop gets as much time as the pass.
pub(super) fn rest(interval: Duration, took: Duration) -> Duration {
    let left = Duration::from_secs(3600).saturating_sub(took * 2);
    let rest = if left.is_zero() { took } else { left };
    rest.min(took * 5).max(interval)
}

#[cfg(test)]
mod tests {
    use super::NPM_FILES as FILES;
    use super::*;

    #[test]
    fn a_lockfile_holds_a_version_only_where_it_is_the_one_of_the_package() {
        let npm =
            r#""node_modules/b": {"version": "1.0.0"}, "c": {"dependencies": {"d": "^1.0.0"}}"#;
        for (lock, package, version, there) in [
            (npm, "b", "1.0.0", true),
            (npm, "b", "1.0", false),
            (npm, "d", "1.0.0", false),
            ("name = \"b\"\nversion = \"1.0.0\"\n", "b", "1.0.0", true),
            ("name = \"b-c\"\nversion = \"1.0.0\"\n", "b", "1.0.0", false),
            ("example.test/b v1.0.0\n", "example.test/b", "1.0.0", true),
            ("    b (1.0.0)\n", "b", "1.0.0", true),
            ("    b (~> 1.0.0)\n", "b", "1.0.0", false),
            ("b == 1.0.0 ; extra\n", "b", "1.0.0", true),
            ("b==11.0.0\n", "b", "1.0.0", false),
            ("b==1.0.0.post1\n", "b", "1.0.0", false),
        ] {
            assert_eq!(
                holds(Path::new("x.lock"), lock, package, version),
                there,
                "{lock}"
            );
        }
    }

    #[test]
    fn repairs_leave_the_loop_most_of_its_time() {
        let minutes = |n: u64| Duration::from_secs(60 * n);
        let interval = Duration::from_secs(15);
        for (took, left) in [(0, interval), (2, minutes(10)), (8, minutes(40))] {
            assert_eq!(rest(interval, minutes(took)), left, "{took}");
        }
        // Who learns of a hole just after a pass began still has its repair within the hour.
        assert_eq!(rest(interval, minutes(20)), minutes(20));
        // From half an hour on nobody can promise that, and the loop still has its own work.
        assert_eq!(rest(interval, minutes(40)), minutes(40));
        assert_eq!(rest(minutes(30), minutes(1)), minutes(30));
    }

    fn prepare(path: &Path, scan: impl Fn(&Path) -> Result<Value>) -> Result<Value> {
        super::prepare(path, |repo, ecosystem| {
            assert!(matches!(ecosystem, Ecosystem::Npm));
            scan(repo)
        })
    }

    #[cfg(unix)]
    #[test]
    fn opt_in_opens_two_repair_pulls_on_a_local_forge() -> Result<()> {
        use std::{env, os::unix::fs::PermissionsExt, process::Command};

        let key = "SPOOL_REPAIR_FORGE_FIXTURE";
        let Some(root) = env::var_os(key) else {
            let room = tempfile::tempdir()?;
            let root = room.path().canonicalize()?;
            fs::write(
                root.join("gh"),
                r#"#!/bin/sh
set -eu
cd "$HOME"
case "$1 $2" in
  'repo view') echo '{"url":"https://github.example/fixture/project"}';;
  'pr list'|'pr create')
    op=$2
    target=
    shift 2
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --head) branch=$2;;
        --base) target=$2;;
        --title) title=$2;;
        --repo) test "$2" = github.example/fixture/project;;
      esac
      shift 2
    done
    if [ -z "${branch:-}" ]; then
      n=0
      for file in "$target".*.row; do
        [ -f "$file" ] || continue
        { read -r head; read -r title; } < "$file"
        [ "$n" = 0 ] && printf '[' || printf ','
        n=$((n + 1))
        printf '{"number":%s,"url":"%s","isCrossRepository":false,"headRefName":"%s","title":"%s","headRefOid":"%s"}' \
          "$n" "$file" "$head" "$title" "$(git --git-dir=remote.git rev-parse "refs/heads/$head")"
      done
      [ "$n" = 0 ] && echo '[]' || echo ']'
      exit 0
    fi
    id=${branch##*/}
    if [ "$op" = list ]; then
      for file in ${target:-*}."$id".body; do
        if [ -f "$file" ]; then
          printf '[{"number":7,"url":"https://github.example/fixture/project/pull/7","isCrossRepository":false,"baseRefName":"%s","state":"%s"}]\n' "${file%%.*}" "$(cat state 2>/dev/null || echo OPEN)"
          exit 0
        fi
      done
      echo '[]'
    else
      git --git-dir=remote.git show-ref --quiet --verify "refs/heads/$branch"
      test ! -f "$target.$id.body"
      test ! -f "$target.fail"
      cat > "$target.$id.body"
      printf '%s\n%s\n' "$branch" "$title" > "$target.$id.row"
      echo 'https://github.example/fixture/project/pull/7'
    fi;;
  'pr edit') test "$3 $4 $6 $7 $8 $9" = '7 --title --body-file - --repo github.example/fixture/project'; cat > edited;;
  'pr close') echo "$3 $5" >> closed;;
  'pr reopen') echo "$3" >> reopened;;
  *) exit 1;;
esac
"#,
            )?;
            fs::set_permissions(root.join("gh"), fs::Permissions::from_mode(0o755))?;
            let dirs = std::iter::once(root.clone()).chain(
                env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>(),
            );
            let out = Command::new(env::current_exe()?)
                .args([
                    "opt_in_opens_two_repair_pulls_on_a_local_forge",
                    "--nocapture",
                ])
                .env(key, &root)
                .env("PATH", env::join_paths(dirs)?)
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()?;
            ensure!(
                out.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Ok(());
        };
        let root = PathBuf::from(root);
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {args:?} failed");
            Ok(String::from_utf8(out.stdout)?)
        };
        git(&["init", "-q", "-b", "main"])?;
        let patch = |text: &str, generate: bool| -> Result<String> {
            for file in FILES {
                fs::write(root.join(file), text)?;
            }
            if generate {
                git(&[
                    "diff",
                    "--binary",
                    "HEAD",
                    "--",
                    "package.json",
                    "package-lock.json",
                ])
            } else {
                Ok(String::new())
            }
        };
        patch("a 1.0.0\nb 1.0.0\n", false)?;
        git(&["add", "--", "package.json", "package-lock.json"])?;
        git(&["commit", "-qm", "Fixture"])?;
        git(&["clone", "-q", "--bare", ".", "remote.git"])?;
        git(&[
            "remote",
            "add",
            "origin",
            root.join("remote.git").to_str().unwrap(),
        ])?;
        let base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        git(&["tag", "-a", "-m", "Local only", "local-only"])?;
        git(&["config", "push.followTags", "true"])?;
        let first = patch("a 1.0.1\nb 1.0.0\n", true)?;
        // Only another package asks for this one, so its fixed version is just locked.
        patch("a 1.0.0\nb 1.0.0\n", false)?;
        fs::write(root.join("package-lock.json"), "a 1.0.0\nb 1.0.1\n")?;
        let second = git(&["diff", "--binary", "HEAD"])?;
        assert!(!second.contains("package.json"), "{second}");
        let scan = |_: &Path| {
            Ok(json!({"base":base,"repairs":[
                {"status":"tested","package":"a","version":"1.0.0","fixed":"1.0.1","patch":first,"advisories":["OSV-a","GHSA-a"],"test_exit":0,
                 "reached":"imported","reachability_location":{"file":"src/main.js","line":7},"reachability_method":"Static scan of committed JS/TS source"},
                {"status":"tested","package":"b","version":"1.0.0","fixed":"1.0.1","patch":second,"advisories":["OSV-b"],"test_exit":0,"brought_by":["c@2.0.0"],
                 "also_changed":[{"package":"d","from":["1.0.0"],"to":["1.2.0"]},{"package":"e","from":[],"to":["0.3.0"]},
                    {"package":"f","from":["4.1.0"],"to":[]}],
                 "reached":"imported","reachability_location":{"file":"src/types.ts","line":4},"reachability_type_reference":true,
                 "reachability_method":"Static scan of committed JS/TS source"},
                {"status":"tests_failed","package":"c"}
            ]}))
        };
        let program = root.join("improve.json");
        let mut config = json!({"version":1,"repo":".","budget":1,"npm_repairs":"deps","ship":{},"areas":[{
            "id":"deps", "files":FILES, "tests":["test.js"], "test":["npm","test"]
        }]});
        let branch_count = || {
            git(&[
                "ls-remote",
                "--heads",
                "origin",
                "refs/heads/spool/npm-repair-prs/*",
            ])
            .map(|text| text.lines().count())
        };
        save(&program, &config)?;
        assert_eq!(prepare(&program, scan)?["proposed"], 2);
        assert_eq!(branch_count()?, 0);
        config["npm_repair_prs"] = json!("main");
        save(&program, &config)?;
        let report = prepare(&program, scan)?;
        assert_eq!(report["opened"], 2);
        assert_eq!(branch_count()?, 2);
        let tags = git(&["ls-remote", "--tags", "origin"])?;
        assert!(tags.is_empty(), "{tags}");
        git(&["config", "--unset", "push.followTags"])?;
        for (row, (advisory, evidence)) in report["proposals"].as_array().unwrap().iter().zip([
            ("OSV-a", "Reached: imported (`src/main.js:7`)"),
            (
                "OSV-b",
                "Reached: imported (`src/types.ts:4`; possible type reference, may be erased at compile time)",
            ),
        ]) {
            let branch = row["delivery"]["branch"].as_str().unwrap();
            let local = git(&["rev-parse", row["branch"].as_str().unwrap()])?;
            assert!(git(&["ls-remote", "--heads", "origin", branch])?.starts_with(local.trim()));
            let body = fs::read_to_string(
                root.join(format!("main.{}.body", branch.rsplit('/').next().unwrap())),
            )?;
            for evidence in [
                advisory,
                "Fixed version: `1.0.1`",
                "`npm test` passed (exit 0)",
                evidence,
                "Method: Static scan of committed JS/TS source",
                "not proof that the vulnerable code runs",
        ] {
                assert!(body.contains(evidence), "{body}");
            }
            let brought = body.contains("does not name it. It comes with `c@2.0.0`.");
            assert_eq!(brought, advisory == "OSV-b", "{body}");
            let others = "It also changes others: `d` 1.0.0 to 1.2.0, `e` 0.3.0 comes, `f` goes.";
            assert_eq!(body.contains(others), advisory == "OSV-b", "{body}");
        }
        assert_eq!(prepare(&program, scan)?["opened"], 0);
        assert_eq!(branch_count()?, 2);
        assert!(git(&["ls-remote", "--heads", "origin", "main"])?.starts_with(&base));
        let head = report["proposals"][0]["delivery"]["branch"]
            .as_str()
            .unwrap();
        let previous = git(&["ls-remote", "--heads", "origin", head])?;
        let id = head.rsplit('/').next().unwrap();
        fs::rename(
            root.join(format!("main.{id}.body")),
            root.join(format!("maintainer.{id}.body")),
        )?;
        git(&["commit", "--allow-empty", "-qm", "New baseline"])?;
        git(&["push", "-q", "origin", "main"])?;
        let newer = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let updated = prepare(&program, |repo| {
            let mut report = scan(repo)?;
            report["base"] = json!(newer);
            Ok(report)
        })?;
        assert_eq!(updated["proposed"], 2);
        assert_eq!(updated["opened"], 0);
        assert_eq!(branch_count()?, 2);
        assert_eq!(git(&["ls-remote", "--heads", "origin", head])?, previous);
        assert_eq!(updated["proposals"][0]["delivery"]["status"], "retargeted");
        assert_eq!(updated["proposals"][0]["delivery"]["base"], "maintainer");
        // What was made on the commit before is not needed any more.
        let local = git(&["for-each-ref", "refs/heads/spool/npm-repairs/"])?;
        assert_eq!(local.lines().count(), 2, "{local}");
        assert!(!root.join(format!("main.{id}.body")).exists());

        git(&["push", "-q", "origin", "HEAD:other"])?;
        config["npm_repair_prs"] = json!("other");
        save(&program, &config)?;
        let against_other = |repo: &Path| {
            let mut report = scan(repo)?;
            report["base"] = json!(newer);
            Ok(report)
        };
        let other = prepare(&program, against_other)?;
        assert_eq!(other["opened"], 2);
        assert_eq!(branch_count()?, 4);

        git(&["push", "-q", "origin", "HEAD:mixed"])?;
        config["npm_repair_prs"] = json!("mixed");
        save(&program, &config)?;
        let mixed = prepare(&program, |repo| {
            let mut report = against_other(repo)?;
            report["repairs"][0]["patch"] = json!("not a Git patch");
            // The newest version of what brought this one does without it.
            report["repairs"][1]["fixed"] = Value::Null;
            Ok(report)
        })?;
        assert_eq!(mixed["proposals"][0]["status"], "failed");
        assert_eq!(mixed["proposals"][0]["package"], "a");
        assert_eq!(mixed["opened"], 1);
        let branch = &mixed["proposals"][1]["delivery"]["branch"];
        let (_, id) = branch.as_str().unwrap().rsplit_once('/').unwrap();
        let body = fs::read_to_string(root.join(format!("mixed.{id}.body")))?;
        assert!(
            body.contains("Nothing needs `b` any more (was `1.0.0`)."),
            "{body}"
        );
        assert_eq!(mixed["status"], "error");
        assert_eq!(branch_count()?, 5);

        // Others merge while the repairs are tested. Only the same files are in the way.
        for (target, file, opened) in [("busy", "README.md", 2), ("clash", "package-lock.json", 0)]
        {
            git(&["push", "-q", "origin", &format!("HEAD:{target}")])?;
            config["npm_repair_prs"] = json!(target);
            save(&program, &config)?;
            let moved = prepare(&program, |repo| {
                fs::write(root.join(file), "merged by somebody else\n")?;
                git(&["add", "--", file])?;
                git(&["commit", "-qm", "Merged meanwhile"])?;
                git(&["push", "-q", "origin", &format!("HEAD:{target}")])?;
                git(&["reset", "-q", "--hard", newer.as_str()])?;
                against_other(repo)
            })?;
            assert_eq!(moved["opened"], opened, "{moved}");
            let clash = moved["proposals"][0]["reason"].as_str().unwrap_or_default();
            assert_eq!(
                clash.contains("`package-lock.json` changed"),
                opened == 0,
                "{moved}"
            );
        }
        // Once one repair is merged, the other one does not fit into the lockfile any more.
        git(&["push", "-q", "origin", "HEAD:renew"])?;
        config["npm_repair_prs"] = json!("renew");
        save(&program, &config)?;
        let both = prepare(&program, against_other)?;
        assert_eq!(both["opened"], 2, "{both}");
        let [merged, waits] = [0, 1].map(|at| {
            let branch = &both["proposals"][at]["delivery"]["branch"];
            branch.as_str().unwrap().to_owned()
        });
        git(&["fetch", "-q", "origin", &merged])?;
        git(&["push", "-q", "origin", "FETCH_HEAD:renew"])?;
        let listed =
            |branch: &str| root.join(format!("renew.{}.row", branch.rsplit('/').next().unwrap()));
        fs::remove_file(listed(&merged))?;
        git(&["reset", "-q", "--hard", "FETCH_HEAD"])?;
        let base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        fs::write(root.join("package-lock.json"), "a 1.0.1\nb 1.0.1\n")?;
        let fresh = git(&["diff", "--binary", "HEAD"])?;
        git(&["reset", "-q", "--hard"])?;
        let left = |repo: &Path| {
            let mut report = scan(repo)?;
            report["base"] = json!(base);
            report["repairs"] = json!([report["repairs"][1]]);
            report["repairs"][0]["patch"] = json!(fresh);
            Ok(report)
        };
        let there = || git(&["ls-remote", "origin", &format!("refs/heads/{waits}")]);
        let old = there()?;
        // A closed one stays as it is, and so does one that somebody else worked on.
        fs::write(root.join("state"), "CLOSED")?;
        let closed = prepare(&program, left)?;
        assert_eq!(
            closed["proposals"][0]["delivery"]["status"],
            "already_opened"
        );
        fs::remove_file(root.join("state"))?;
        let old = old.split_whitespace().next().unwrap();
        let tree = format!("{old}^{{tree}}");
        let theirs = git(&["commit-tree", &tree, "-p", old, "-m", "Theirs"])?;
        let theirs = format!("{}:refs/heads/{waits}", theirs.trim());
        git(&["push", "-q", "origin", &theirs])?;
        let theirs = there()?;
        let worked = prepare(&program, left)?;
        assert_eq!(
            worked["proposals"][0]["delivery"]["status"],
            "already_opened"
        );
        assert_eq!(there()?, theirs);
        git(&[
            "push",
            "-q",
            "-f",
            "origin",
            &format!("{old}:refs/heads/{waits}"),
        ])?;
        assert!(!root.join("edited").exists());
        let renewed = prepare(&program, left)?;
        let row = &renewed["proposals"][0];
        assert_eq!(row["delivery"]["status"], "renewed", "{renewed}");
        let new = git(&["rev-parse", row["branch"].as_str().unwrap()])?;
        assert!(there()?.starts_with(new.trim()));
        assert_eq!(
            git(&["rev-parse", &format!("{}^", new.trim())])?.trim(),
            base
        );
        assert!(fs::read_to_string(root.join("edited"))?.contains("OSV-b"));
        let again = prepare(&program, left)?;
        assert_eq!(
            again["proposals"][0]["delivery"]["status"],
            "already_opened"
        );
        // What another change took along needs no repair any more. While the lockfile has it, it
        // is only out of sight, such as one from another registry.
        let gone = |base: &str| {
            let base = base.to_owned();
            move |_: &Path| Ok(json!({"base":base,"repairs":[]}))
        };
        let set = |lock: &str| -> Result<String> {
            fs::write(root.join("package-lock.json"), lock)?;
            git(&["commit", "-qam", "Another change"])?;
            git(&["push", "-q", "origin", "HEAD:renew"])?;
            Ok(git(&["rev-parse", "HEAD"])?.trim().to_owned())
        };
        assert_eq!(prepare(&program, gone(&base))?["proposals"], json!([]));
        let both = set("a 1.0.1\nb 1.0.1\n")?;
        // Nobody looked at what the branch has now.
        assert_eq!(prepare(&program, gone(&base))?["proposals"], json!([]));
        assert!(!root.join("closed").exists());
        // The title is no name. Anybody can change it.
        let row = fs::read_to_string(listed(&waits))?;
        fs::write(
            listed(&waits),
            row.replace("Repair npm b", "Make b in web safe"),
        )?;
        let done = prepare(&program, gone(&both))?;
        assert_eq!(done["proposals"][0]["status"], "closed", "{done}");
        assert_eq!(
            done["proposals"][0]["title"],
            "Make b in web safe from 1.0.0 to 1.0.1"
        );
        let said = fs::read_to_string(root.join("closed"))?;
        assert!(
            said.starts_with("1 Spool looked at `renew` again"),
            "{said}"
        );
        let away = root.join("away");
        fs::rename(listed(&waits), &away)?;
        assert_eq!(prepare(&program, gone(&both))?["proposals"], json!([]));
        // Somebody brings the vulnerable version back, and the repair with it.
        fs::write(root.join("state"), "CLOSED")?;
        let back = set("a 1.0.1\nb 1.0.0\n")?;
        let again = prepare(&program, |repo| {
            let mut report = left(repo)?;
            report["base"] = json!(back);
            Ok(report)
        })?;
        assert_eq!(
            again["proposals"][0]["delivery"]["status"],
            "already_opened"
        );
        assert_eq!(fs::read_to_string(root.join("reopened"))?, "7\n");
        fs::remove_file(root.join("state"))?;
        git(&["reset", "-q", "--hard", newer.as_str()])?;

        // What stands in the way of a pull request is said before the long test.
        config["npm_repair_prs"] = json!("nowhere");
        save(&program, &config)?;
        let refused = prepare(&program, |_| panic!("tested for nothing"));
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains("needs the tested baseline at origin/nowhere"),
            "{refused}"
        );
        assert_eq!(branch_count()?, 9);

        git(&["push", "-q", "origin", "HEAD:retry"])?;
        config["npm_repair_prs"] = json!("retry");
        save(&program, &config)?;
        fs::write(root.join("retry.fail"), "")?;
        let failed = prepare(&program, against_other)?;
        assert_eq!(failed["opened"], 0);
        assert_eq!(failed["status"], "error");
        assert_eq!(failed["proposals"][0]["reason"], "`gh pr` failed");
        assert_eq!(branch_count()?, 11);
        fs::remove_file(root.join("retry.fail"))?;
        git(&["commit", "--allow-empty", "-qm", "New retry baseline"])?;
        git(&["push", "-q", "origin", "HEAD:retry"])?;
        let retry_base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let retry = prepare(&program, |repo| {
            let mut report = scan(repo)?;
            report["base"] = json!(retry_base);
            Ok(report)
        })?;
        assert_eq!(retry["opened"], 2, "{retry}");
        assert_ne!(retry["status"], "error");
        assert_eq!(branch_count()?, 11);

        let go_mod = "module example.org/project\n\nrequire (\n\texample.org/a v1.0.0\n\texample.org/b v1.0.0\n)\n";
        fs::write(root.join("go.mod"), go_mod)?;
        let go_sum = "example.org/b v1.0.1 h1:already=\n";
        fs::write(root.join("go.sum"), go_sum)?;
        fs::write(root.join("project_test.go"), "package project\n")?;
        git(&["add", "--", "go.mod", "go.sum", "project_test.go"])?;
        git(&["commit", "-qm", "Go fixture"])?;
        git(&["push", "-q", "origin", "main"])?;
        let go_base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let go_patch = |name: &str| -> Result<String> {
            fs::write(
                root.join("go.mod"),
                go_mod.replace(
                    &format!("example.org/{name} v1.0.0"),
                    &format!("example.org/{name} v1.0.1"),
                ),
            )?;
            git(&["diff", "--binary", "HEAD", "--", "go.mod", "go.sum"])
        };
        fs::write(
            root.join("go.sum"),
            "example.org/a v1.0.1 h1:fixture=\nexample.org/b v1.0.1 h1:already=\n",
        )?;
        let first_go = go_patch("a")?;
        fs::write(root.join("go.sum"), go_sum)?;
        let second_go = go_patch("b")?;
        let go_scan = |_: &Path, ecosystem| {
            assert!(matches!(ecosystem, Ecosystem::Go));
            Ok(json!({"base":go_base,"repairs":[
                {"status":"tested","package":"example.org/a","version":"1.0.0","fixed":"1.0.1","patch":first_go,
                 "advisories":["GO-2026-0001"],"test_exit":0,"reached":"imported","go_version_upgrade":{"from":"1.23","to":"1.25.0"},
                 "reachability_location":{"file":"main.go","line":3},"reachability_method":"Static scan of committed Go source"},
                {"status":"tested","package":"example.org/b","version":"1.0.0","fixed":"1.0.1","patch":second_go,
                 "advisories":["GO-2026-0002"],"test_exit":0,"reached":"unknown",
                 "reachability_method":"Static scan of committed Go source"},
                {"status":"tests_failed","package":"example.org/c"}
            ]}))
        };
        config.as_object_mut().unwrap().remove("npm_repairs");
        config.as_object_mut().unwrap().remove("npm_repair_prs");
        config["go_repair_prs"] = json!("main");
        save(&program, &config)?;
        assert!(
            Program::project(&program)
                .err()
                .unwrap()
                .to_string()
                .contains("`go_repair_prs` needs `go_repairs`")
        );
        config.as_object_mut().unwrap().remove("go_repair_prs");
        config["go_repairs"] = json!("deps");
        save(&program, &config)?;
        assert!(
            Program::project(&program)
                .err()
                .unwrap()
                .to_string()
                .contains("must allow go.mod and go.sum")
        );
        config["areas"].as_array_mut().unwrap().push(json!({
            "id":"go-deps","files":GO_FILES,"tests":["project_test.go"],"test":["go","test","./..."]
        }));
        config["go_repairs"] = json!("go-deps");
        save(&program, &config)?;
        let go_remotes = || {
            git(&[
                "ls-remote",
                "--heads",
                "origin",
                "refs/heads/spool/go-repair-prs/*",
            ])
        };
        let local = super::prepare(&program, go_scan)?;
        assert_eq!(local["proposed"], 2);
        assert!(go_remotes()?.is_empty());
        config["go_repair_prs"] = json!("main");
        save(&program, &config)?;
        let delivered = super::prepare(&program, go_scan)?;
        assert_eq!(delivered["opened"], 2);
        assert_eq!(go_remotes()?.lines().count(), 2);
        for (row, (module, other, advisory)) in delivered["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .zip([("a", "b", "GO-2026-0001"), ("b", "a", "GO-2026-0002")])
        {
            let head = row["delivery"]["branch"].as_str().unwrap();
            let content = git(&["--git-dir=remote.git", "show", &format!("{head}:go.mod")])?;
            assert!(content.contains(&format!("example.org/{module} v1.0.1")));
            assert!(content.contains(&format!("example.org/{other} v1.0.0")));
            let body = fs::read_to_string(
                root.join(format!("main.{}.body", head.rsplit('/').next().unwrap())),
            )?;
            for evidence in [
                advisory,
                "Fixed version: `1.0.1`",
                "go test -mod=readonly -count=1 -json ./...` passed",
                if advisory == "GO-2026-0001" {
                    "Reached: imported (`main.go:3`)"
                } else {
                    "Reached: unknown."
                },
                "Method: Static scan of committed Go source",
            ] {
                assert!(body.contains(evidence), "{body}");
            }
            let newer = body.contains("needs Go 1.25.0, so `go.mod` asks for that now.");
            assert_eq!(newer, module == "a", "{body}");
        }
        assert_eq!(super::prepare(&program, go_scan)?["opened"], 0);
        assert!(git(&["ls-remote", "--heads", "origin", "main"])?.starts_with(&go_base));

        config["npm_repairs"] = json!("deps");
        save(&program, &config)?;
        let combined = super::prepare(&program, |repo, ecosystem| match ecosystem {
            Ecosystem::Npm => anyhow::bail!("npm scan failed"),
            Ecosystem::Go => go_scan(repo, ecosystem),
            Ecosystem::Cargo => anyhow::bail!("Cargo was not enabled"),
            Ecosystem::Pypi | Ecosystem::Rubygems => anyhow::bail!("The ecosystem was not enabled"),
        })?;
        assert_eq!(combined["status"], "error");
        assert_eq!(combined["ecosystems"]["npm"]["reason"], "npm scan failed");
        assert_eq!(
            combined["ecosystems"]["go"]["proposals"]
                .as_array()
                .unwrap()
                .len(),
            2
        );

        let cargo_toml = "[dependencies]\nalpha = \"=1.0.0\"\nbeta = \"=1.0.0\"\n";
        let cargo_lock = "version = 4\n\n[[package]]\nname = \"alpha\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"beta\"\nversion = \"1.0.0\"\n";
        fs::write(root.join("Cargo.toml"), cargo_toml)?;
        fs::write(root.join("Cargo.lock"), cargo_lock)?;
        git(&["add", "--", "Cargo.toml", "Cargo.lock"])?;
        git(&["commit", "-qm", "Cargo fixture"])?;
        git(&["push", "-q", "origin", "main"])?;
        let cargo_base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let cargo_patch = |name: &str| -> Result<String> {
            fs::write(
                root.join("Cargo.toml"),
                cargo_toml.replace(
                    &format!("{name} = \"=1.0.0\""),
                    &format!("{name} = \"=1.0.1\""),
                ),
            )?;
            fs::write(
                root.join("Cargo.lock"),
                cargo_lock.replace(
                    &format!("name = \"{name}\"\nversion = \"1.0.0\""),
                    &format!("name = \"{name}\"\nversion = \"1.0.1\""),
                ),
            )?;
            git(&["diff", "--binary", "HEAD", "--", "Cargo.lock", "Cargo.toml"])
        };
        let first_cargo = cargo_patch("alpha")?;
        // The requirement of this one allows its fixed version, so it is just locked.
        cargo_patch("beta")?;
        let second_cargo = git(&["diff", "--binary", "HEAD", "--", "Cargo.lock"])?;
        let cargo_scan = |_: &Path, ecosystem| {
            assert!(matches!(ecosystem, Ecosystem::Cargo));
            Ok(json!({"base":cargo_base,"repairs":[
                {"status":"tested","package":"alpha","version":"1.0.0","fixed":"1.0.1","patch":first_cargo,
                 "advisories":["RUSTSEC-2026-0001"],"test_exit":0,"reached":"imported",
                 "reachability_location":{"file":"src/lib.rs","line":1},"reachability_method":"Static scan of committed Rust use declarations"},
                {"status":"tested","package":"beta","version":"1.0.0","fixed":"1.0.1","patch":second_cargo,
                 "advisories":["RUSTSEC-2026-0002"],"test_exit":0,"reached":"not imported",
                 "test_command":"cargo test --locked --color never --workspace",
                 "reachability_method":"Static scan of committed Rust use declarations"},
                {"status":"tests_failed","package":"gamma"}
            ]}))
        };
        for key in ["npm_repairs", "go_repairs", "go_repair_prs"] {
            config.as_object_mut().unwrap().remove(key);
        }
        config["cargo_repair_prs"] = json!("main");
        save(&program, &config)?;
        assert!(
            Program::project(&program)
                .err()
                .unwrap()
                .to_string()
                .contains("`cargo_repair_prs` needs `cargo_repairs`")
        );
        config.as_object_mut().unwrap().remove("cargo_repair_prs");
        config["areas"].as_array_mut().unwrap().push(json!({
            "id":"cargo-deps","files":CARGO_FILES,"tests":["src/lib.rs"],"test":["cargo","test"]
        }));
        config["cargo_repairs"] = json!("cargo-deps");
        save(&program, &config)?;
        let cargo_remotes = || {
            git(&[
                "ls-remote",
                "--heads",
                "origin",
                "refs/heads/spool/cargo-repair-prs/*",
            ])
        };
        let local = super::prepare(&program, cargo_scan)?;
        assert_eq!(local["proposed"], 2);
        assert!(local.get("opened").is_none());
        assert!(cargo_remotes()?.is_empty());
        config["cargo_repair_prs"] = json!("main");
        save(&program, &config)?;
        let delivered = super::prepare(&program, cargo_scan)?;
        assert_eq!(delivered["opened"], 2);
        assert_eq!(cargo_remotes()?.lines().count(), 2);
        for (row, (name, other, moved, advisory)) in
            delivered["proposals"].as_array().unwrap().iter().zip([
                ("alpha", "beta", "alpha = \"=1.0.1\"", "RUSTSEC-2026-0001"),
                ("beta", "alpha", "alpha = \"=1.0.0\"", "RUSTSEC-2026-0002"),
            ])
        {
            let head = row["delivery"]["branch"].as_str().unwrap();
            let remote = |file| git(&["--git-dir=remote.git", "show", &format!("{head}:{file}")]);
            let manifest = remote("Cargo.toml")?;
            assert_eq!(
                manifest,
                cargo_toml.replace("alpha = \"=1.0.0\"", moved),
                "{name}"
            );
            let lock = remote("Cargo.lock")?;
            assert!(lock.contains(&format!("name = \"{name}\"\nversion = \"1.0.1\"")));
            assert!(lock.contains(&format!("name = \"{other}\"\nversion = \"1.0.0\"")));
            let body = fs::read_to_string(
                root.join(format!("main.{}.body", head.rsplit('/').next().unwrap())),
            )?;
            for evidence in [
                advisory,
                "Fixed version: `1.0.1`",
                if name == "alpha" {
                    "cargo test --locked --color never` passed"
                } else {
                    "cargo test --locked --color never --workspace` passed"
                },
                if name == "alpha" {
                    "Reached: imported (`src/lib.rs:1`)"
                } else {
                    "Reached: not imported."
                },
                "Method: Static scan of committed Rust use declarations",
            ] {
                assert!(body.contains(evidence), "{body}");
            }
        }
        assert_eq!(super::prepare(&program, cargo_scan)?["opened"], 0);
        assert!(git(&["ls-remote", "--heads", "origin", "main"])?.starts_with(&cargo_base));

        let fixtures = [
            (
                Ecosystem::Pypi,
                ["python-a", "python-b"],
                [
                    "[packages]\npython-a = \"==FIRST\"\npython-b = \"==SECOND\"\n",
                    "{\"default\":{\"python-a\":{\"version\":\"==FIRST\"},\"python-b\":{\"version\":\"==SECOND\"}}}\n",
                ],
                "pipenv run python -m pytest",
                "app.py",
                "Static scan of committed Python imports using the normalized distribution name as a guess",
            ),
            (
                Ecosystem::Rubygems,
                ["ruby-a", "ruby-b"],
                [
                    // Without a version in the Gemfile only the lock changes.
                    "gem 'ruby-a', 'FIRST'\ngem 'ruby-b'\n",
                    "GEM\n  specs:\n    ruby-a (FIRST)\n    ruby-b (SECOND)\n",
                ],
                "bundle exec rake test",
                "app.rb",
                "Static scan of committed Ruby source for literal require calls",
            ),
        ];
        let write = |eco: Ecosystem, templates: [&str; 2], versions: [&str; 2]| -> Result<()> {
            for (file, text) in eco.files().iter().zip(templates) {
                fs::write(
                    root.join(file),
                    text.replace("FIRST", versions[0])
                        .replace("SECOND", versions[1]),
                )?;
            }
            Ok(())
        };
        for (eco, _, templates, _, _, _) in fixtures {
            write(eco, templates, ["1.0.0", "1.0.0"])?;
            let [manifest, lock] = eco.files() else {
                unreachable!()
            };
            git(&["add", "--", manifest, lock])?;
        }
        git(&["commit", "-qm", "Pipenv and Bundler fixtures"])?;
        git(&["push", "-q", "origin", "main"])?;
        let base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        for key in ["cargo_repairs", "cargo_repair_prs"] {
            config.as_object_mut().unwrap().remove(key);
        }
        let mut scans = serde_json::Map::new();
        let refs = |name| {
            git(&[
                "ls-remote",
                "--heads",
                "origin",
                &format!("refs/heads/spool/{name}-repair-prs/*"),
            ])
        };
        for (eco, packages, templates, test, file, method) in fixtures {
            let name = eco.name();
            let area_key = format!("{name}_repairs");
            let target_key = format!("{name}_repair_prs");
            config[&target_key] = json!("main");
            save(&program, &config)?;
            assert!(
                Program::project(&program)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains(&format!("`{target_key}` needs `{area_key}`"))
            );
            config.as_object_mut().unwrap().remove(&target_key);
            config["areas"].as_array_mut().unwrap().push(json!({
                "id":name,"files":eco.files(),"tests":["fixture"],"test":test.split_whitespace().collect::<Vec<_>>()
            }));
            config[&area_key] = json!(name);
            let mut repairs = vec![json!({"status":"tests_failed","package":"failed"})];
            let [manifest, lock] = eco.files() else {
                unreachable!()
            };
            for (package, versions) in packages
                .into_iter()
                .zip([["1.0.1", "1.0.0"], ["1.0.0", "1.0.1"]])
            {
                write(eco, templates, versions)?;
                let patch = git(&[
                    "diff",
                    "--binary",
                    "--no-color",
                    "HEAD",
                    "--",
                    manifest,
                    lock,
                ])?;
                repairs.push(json!({"status":"tested","package":package,"version":"1.0.0","fixed":"1.0.1",
                    "patch":patch,"advisories":[format!("OSV-{package}")],"test_exit":0,"reached":"imported",
                    "reachability_location":{"file":file,"line":7},"reachability_method":method}));
            }
            scans.insert(name.to_owned(), json!({"base":base,"repairs":repairs}));
        }
        let scan = |_: &Path, eco: Ecosystem| Ok(scans[eco.name()].clone());
        save(&program, &config)?;
        let local = super::prepare(&program, scan)?;
        assert_eq!(local["proposed"], 4);
        assert!(local.get("opened").is_none());
        for (eco, _, _, _, _, _) in fixtures {
            let name = eco.name();
            assert_eq!(local["ecosystems"][name]["proposed"], 2);
            assert!(refs(name)?.is_empty());
            config[format!("{name}_repair_prs")] = json!("main");
        }
        save(&program, &config)?;
        let delivered = super::prepare(&program, scan)?;
        assert_eq!(delivered["opened"], 4);
        for (eco, packages, templates, test, file, method) in fixtures {
            let name = eco.name();
            let report = &delivered["ecosystems"][name];
            assert_eq!(report["opened"], 2, "{report}");
            assert_eq!(refs(name)?.lines().count(), 2);
            let proposals = report["proposals"].as_array().unwrap();
            assert_eq!(proposals.len(), 2);
            for ((row, package), versions) in proposals
                .iter()
                .zip(packages)
                .zip([["1.0.1", "1.0.0"], ["1.0.0", "1.0.1"]])
            {
                assert_eq!(row["package"], package);
                let head = row["delivery"]["branch"].as_str().unwrap();
                assert!(head.starts_with(&format!("spool/{name}-repair-prs/")));
                for (file, text) in eco.files().iter().zip(templates) {
                    assert_eq!(
                        git(&["--git-dir=remote.git", "show", &format!("{head}:{file}")])?,
                        text.replace("FIRST", versions[0])
                            .replace("SECOND", versions[1])
                    );
                }
                let body = fs::read_to_string(
                    root.join(format!("main.{}.body", head.rsplit('/').next().unwrap())),
                )?;
                for evidence in [
                    format!("OSV-{package}"),
                    "Fixed version: `1.0.1`".into(),
                    format!("`{test}` passed (exit 0)"),
                    format!("Reached: imported (`{file}:7`)"),
                    format!("Method: {method}"),
                    "not proof that the vulnerable code runs".into(),
                ] {
                    assert!(body.contains(&evidence), "{body}");
                }
            }
        }
        assert_eq!(super::prepare(&program, scan)?["opened"], 0);
        assert!(git(&["ls-remote", "--heads", "origin", "main"])?.starts_with(&base));

        // One line asks for all projects of the repository, wherever they are.
        for project in ["web", "web/node_modules/theirs", "tests/fixtures/old"] {
            fs::create_dir_all(root.join(project))?;
            for file in NPM_FILES {
                fs::write(root.join(project).join(file), "a 1.0.0\n")?;
            }
        }
        fs::create_dir(root.join("svc"))?;
        for file in GO_FILES {
            fs::write(root.join("svc").join(file), "a 1.0.0\n")?;
        }
        git(&["add", "-f", "--", "web", "svc", "tests"])?;
        git(&["commit", "-qm", "More projects"])?;
        git(&["push", "-q", "origin", "main"])?;
        let base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        fs::write(root.join("web/package-lock.json"), "a 1.0.1\n")?;
        let patch = git(&["diff", "--binary", "--no-color", "HEAD", "--", "web"])?;
        let alone = json!({"version":1,"repo":".","budget":1,"repair_prs":"main","areas":[{
            "id":"code","files":["main.rs"],"tests":["test.rs"],"test":["true"]
        }]});
        save(&program, &alone)?;
        let every = super::prepare(&program, |path, eco| {
            let web = path.ends_with("web") && matches!(eco, Ecosystem::Npm);
            ensure!(!path.ends_with("svc"), "this one has no tests");
            Ok(
                json!({"base":base,"repairs":if web { json!([{"status":"tested","package":"a","version":"1.0.0",
                "fixed":"1.0.1","patch":patch,"advisories":["OSV-web"],"test_exit":0,"reached":"unknown",
                "reachability_method":"A scan"}]) } else { json!([]) }}),
            )
        })?;
        assert_eq!(every["opened"], 1, "{every}");
        assert_ne!(every["status"], "error", "{every}");
        let reports = &every["ecosystems"];
        let names: Vec<_> = reports.as_object().unwrap().keys().collect();
        let roots = [
            "cargo",
            "go",
            "go in svc",
            "npm",
            "npm in web",
            "pypi",
            "rubygems",
        ];
        assert_eq!(names, roots);
        assert_eq!(
            reports["npm in web"]["proposals"][0]["delivery"]["status"],
            "opened"
        );
        assert_eq!(reports["go in svc"]["status"], "skipped");
        assert_eq!(reports["go in svc"]["reason"], "this one has no tests");
        Ok(())
    }

    #[test]
    fn python_projects_of_uv_pipenv_and_pip_are_all_found() -> Result<()> {
        let area: Area = serde_json::from_value(json!({
            "id":"deps","files":["Pipfile","Pipfile.lock","requirements.txt","api/pyproject.toml","api/uv.lock",
                "web/pyproject.toml","old/requirements.txt","old/more-requirements.txt",
                "jobs/poetry.lock","jobs/pyproject.toml"],
            "tests":["test.py"],"test":["pytest"]
        }))?;
        assert_eq!(Ecosystem::Pypi.projects(&area), ["", "api", "old", "jobs"]);
        assert!(Ecosystem::Rubygems.projects(&area).is_empty());
        let accepts = |files: &[&str]| {
            Ecosystem::Pypi.accepts(files.iter().map(|&file| file.to_owned()).collect())
        };
        for files in [
            &["Pipfile", "Pipfile.lock"][..],
            &["uv.lock"],
            &["pyproject.toml", "uv.lock"],
            &["packages/one/pyproject.toml", "uv.lock"],
            &["poetry.lock"],
            &["poetry.lock", "pyproject.toml"],
            &["requirements.txt"],
            &["requirements-dev.txt", "requirements.txt"],
            &["requirements.txt", "test_requirements.txt"],
        ] {
            assert!(accepts(files), "{files:?}");
        }
        for files in [
            &["Pipfile.lock"][..],
            &["pyproject.toml"],
            &["app.py", "uv.lock"],
            &["poetry.lock", "uv.lock"],
            &["requirements-dev.txt"],
            &["requirements-docs.txt", "requirements.txt"],
        ] {
            assert!(!accepts(files), "{files:?}");
        }
        Ok(())
    }

    #[test]
    fn javascript_projects_of_npm_and_pnpm_share_their_repairs() -> Result<()> {
        let area: Area = serde_json::from_value(json!({
            "id":"deps","files":["package.json","package-lock.json","app/package.json",
                "app/pnpm-lock.yaml","lib/package.json"],
            "tests":["test.js"],"test":["npm","test"]
        }))?;
        assert_eq!(Ecosystem::Npm.projects(&area), ["", "app"]);
        let accepts = |files: &[&str]| {
            Ecosystem::Npm.accepts(files.iter().map(|&file| file.to_owned()).collect())
        };
        for files in [
            &["package-lock.json"][..],
            &["package-lock.json", "packages/one/package.json"],
            &["pnpm-lock.yaml"],
            &["package.json", "pnpm-lock.yaml"],
            &["packages/one/package.json", "pnpm-lock.yaml"],
            &["pnpm-lock.yaml", "pnpm-workspace.yaml"],
        ] {
            assert!(accepts(files), "{files:?}");
        }
        for files in [
            &["package.json"][..],
            &["package.json", "pnpm-workspace.yaml"],
            &["package-lock.json", "pnpm-workspace.yaml"],
            &["package-lock.json", "pnpm-lock.yaml"],
            &["index.js", "pnpm-lock.yaml"],
        ] {
            assert!(!accepts(files), "{files:?}");
        }
        let lock = "  '@a/b@1.0.0':\n    resolution\n\n  b@1.0.0(c@2.0.0):\n\n  d@1.0.1: {}\n";
        let held =
            |package, version| holds(Path::new("app/pnpm-lock.yaml"), lock, package, version);
        assert!(held("@a/b", "1.0.0") && held("b", "1.0.0") && held("c", "2.0.0"));
        // The version of the next package is not this one's.
        assert!(!held("c", "1.0.1") && !held("a/b", "1.0.0") && !held("d", "1.0"));
        Ok(())
    }

    #[test]
    fn each_folder_with_a_project_that_the_area_names_gets_its_own_repairs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {} failed in the fixture", args[0]);
            Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
        };
        git(&["init", "-q"])?;
        let folders = ["", "app", "tools/site"];
        for folder in folders {
            fs::create_dir_all(root.join(folder))?;
            for file in FILES {
                fs::write(root.join(folder).join(file), "{\"a\": \"1.0.0\"}\n")?;
            }
        }
        git(&["add", "."])?;
        git(&["commit", "-qm", "Three projects"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        let patch = |file: &Path| -> Result<String> {
            fs::write(root.join(file), "{\"a\": \"1.0.1\"}\n")?;
            let patch = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
            git(&["checkout", "-q", "."])?;
            Ok(patch)
        };
        let lock = "package-lock.json";
        // The lock of the third one is not in the area, so the loop may not change it.
        let mut config = json!({"version":1,"repo":".","budget":1,"npm_repairs":"deps","areas":[{
            "id":"deps","files":[lock,"package.json","app/package-lock.json","app/package.json","tools/site/package.json"],
            "tests":["test.js"],"test":["npm","test"]
        }]});
        let program = root.join("improve.json");
        save(&program, &config)?;
        let scan = |project: &Path| {
            let folder = project.strip_prefix(&root)?;
            Ok(json!({"base":base,"repairs":[
                {"status":"tested","package":"a","version":"1.0.0","fixed":"1.0.1","patch":patch(&folder.join(lock))?}
            ]}))
        };
        let report = prepare(&program, scan)?;
        assert_eq!(report["proposed"], 2, "{report}");
        let changed = |name: &str| {
            let row = &report["ecosystems"][name]["proposals"][0];
            git(&[
                "show",
                "--format=%s",
                "--name-only",
                row["branch"].as_str().unwrap(),
            ])
        };
        assert_eq!(
            changed("npm")?,
            "Repair npm a from 1.0.0 to 1.0.1\n\npackage-lock.json"
        );
        assert_eq!(
            changed("npm in app")?,
            "Repair npm a from 1.0.0 to 1.0.1 in app\n\napp/package-lock.json"
        );

        // The workspaces of a project share its lock. The area says which of them may change.
        for (files, status) in [
            (
                json!([lock, "package.json", "app/package.json"]),
                "proposed",
            ),
            (json!([lock, "package.json"]), "failed"),
        ] {
            config["areas"][0]["files"] = files;
            save(&program, &config)?;
            let report = prepare(&program, |_| {
                fs::write(root.join(lock), "{\"a\": \"1.0.2\"}\n")?;
                let both = patch(Path::new("app/package.json"))?;
                Ok(json!({"base":base,"repairs":[
                    {"status":"tested","package":"c","version":"1.0.0","fixed":status,"patch":both}
                ]}))
            })?;
            assert_eq!(report["proposals"][0]["status"], status, "{report}");
        }

        // A repair of one project may not change another one.
        config["areas"][0]["files"] = json!(["app/package-lock.json", "app/package.json"]);
        save(&program, &config)?;
        let astray = prepare(&program, |_| {
            Ok(json!({"base":base,"repairs":[
                {"status":"tested","package":"b","version":"1.0.0","fixed":"1.0.1","patch":patch(Path::new(lock))?}
            ]}))
        })?;
        let reason = &astray["proposals"][0]["reason"];
        assert_eq!(
            reason, "npm repair changed files outside its area",
            "{astray}"
        );
        Ok(())
    }

    #[test]
    fn each_project_keeps_whose_turn_it_is_and_a_pass_says_that_it_goes_on() -> Result<()> {
        use std::cell::RefCell;
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {} failed in the fixture", args[0]);
            Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
        };
        git(&["init", "-q"])?;
        for folder in ["", "app"] {
            fs::create_dir_all(root.join(folder))?;
            for file in FILES {
                fs::write(root.join(folder).join(file), "{}\n")?;
            }
        }
        git(&["add", "."])?;
        git(&["commit", "-qm", "Two projects"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        let program = root.join("improve.json");
        let files = ["app/package-lock.json", "app/package.json"];
        let files = [FILES, &files].concat();
        save(
            &program,
            &json!({"version":1,"repo":".","budget":1,"npm_repairs":"deps","areas":[
                {"id":"deps","files":files,"tests":["test.js"],"test":["npm","test"]}]}),
        )?;
        let (program, repo) = Program::project(&program)?;
        let (told, seen) = (RefCell::new(vec![]), RefCell::new(vec![]));
        // What the project in the folder `app` finds. The other one never has time for its own.
        let look = |found: Value, stop: bool| {
            told.take();
            seen.take();
            pass(
                &program,
                &repo,
                None,
                // The stop comes once both were tested.
                &|| Ok(stop && seen.borrow().len() == 2),
                &|project| {
                    told.borrow_mut().push(project.to_owned());
                    Ok(())
                },
                |project, _, tried| {
                    seen.borrow_mut().push(tried.to_owned());
                    Ok(match project.ends_with("app") {
                        true => found.clone(),
                        false => json!({"base":base,"repairs":[
                            {"package":"z","version":"1","cause":"z","status":"not_tried"}]}),
                    })
                },
            )
        };
        let rows = |all: &[(&str, &str)]| {
            let row = |(cause, status): &(&str, &str)| json!({"package":cause,"version":"1","cause":cause,"status":status});
            json!({"base":base,"repairs":all.iter().map(row).collect::<Vec<_>>()})
        };
        let (none, tried) = ("not_tried", "no_tested_repair");
        let report = look(rows(&[("a", tried), ("b", tried), ("c", none)]), false)?;
        assert_eq!(report["waiting"], 2, "{report}");
        let app = &report["ecosystems"]["npm in app"];
        assert!(app["repairs"][0].get("cause").is_none(), "{report}");
        // Before each project and again before what follows its tests.
        let names = told.take();
        assert!(names.iter().filter(|name| *name == "npm").count() > 1);
        assert_eq!(names.last().unwrap(), "npm in app");
        // Nobody has the repair in hand that passed, so it is next. What had no time waited longest.
        let report = look(rows(&[("c", "tested"), ("a", tried), ("b", none)]), false)?;
        assert_eq!(seen.take(), ["", "a b"]);
        assert_eq!(
            report["ecosystems"]["npm in app"]["proposals"][0]["status"],
            "failed"
        );
        assert_eq!(report["waiting"], 1, "{report}");
        // Without a look at the project, or with a stop before the end, nothing had its turn.
        look(json!({"status":"skipped","repairs":[]}), false)?;
        assert_eq!(seen.take(), ["", "c b a"]);
        look(rows(&[("b", tried)]), true)?;
        look(rows(&[("b", tried)]), false)?;
        assert_eq!(seen.take(), ["", "c b a"]);
        // What is no hole any more is forgotten.
        look(rows(&[]), false)?;
        assert_eq!(seen.take(), ["", "b"]);
        Ok(())
    }

    #[test]
    fn only_opted_in_tested_pins_get_one_independent_local_proposal_each() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {} failed in the fixture", args[0]);
            Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
        };
        git(&["init", "-q"])?;
        let text = |a: &str, b: &str| format!("{{\n  \"a\": \"{a}\",\n  \"b\": \"{b}\"\n}}\n");
        let write = |a: &str, b: &str| -> Result<()> {
            for file in FILES {
                fs::write(root.join(file), text(a, b))?;
            }
            Ok(())
        };
        write("1.0.0", "1.0.0")?;
        git(&["add", "--", "package.json", "package-lock.json"])?;
        git(&["commit", "-qm", "Fixture"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        let original_branch = git(&["symbolic-ref", "HEAD"])?;
        let refs = || {
            git(&[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads/spool/npm-repairs",
            ])
        };
        let program = root.join("improve.json");
        let mut config = json!({"version":1,"repo":".","budget":1,"areas":[{
            "id":"dependencies", "files":FILES, "tests":["test.js"], "test":["npm","test"]
        }]});
        save(&program, &config)?;
        let disabled = prepare(&program, |_| panic!("a disabled program must not scan"))?;
        assert_eq!(disabled["proposed"], 0);
        assert_eq!(disabled["status"], "disabled");
        assert!(refs()?.is_empty());

        config["npm_repairs"] = json!("dependencies");
        save(&program, &config)?;
        write("1.0.1", "1.0.0")?;
        let first = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
        write("1.0.0", "1.0.1")?;
        let second = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
        write("9.0.0", "9.0.0")?;
        let scan = |repo: &Path| {
            assert_eq!(repo, root);
            Ok(json!({"base":base, "tested_repairs":2, "repairs":[
                {"status":"tested","package":"a","version":"1.0.0","fixed":"1.0.1","patch":first},
                {"status":"tested","package":"b","version":"1.0.0","fixed":"1.0.1","patch":second},
                {"status":"no_fixed_version_listed","package":"c","fixes":[{
                    "status":"not_listed","mitigation":"Remove or replace the dependency."
                }]}
            ]}))
        };
        let result = prepare(&program, scan)?;
        assert_eq!(result["proposed"], 2);
        assert_eq!(result["repairs"][2]["status"], "no_fixed_version_listed");
        assert_eq!(refs()?.lines().count(), 2);
        let branches = result["proposals"].as_array().unwrap();
        for (row, (a, b)) in branches
            .iter()
            .zip([("1.0.1", "1.0.0"), ("1.0.0", "1.0.1")])
        {
            let branch = row["branch"].as_str().unwrap();
            assert_eq!(git(&["rev-parse", &format!("{branch}^")])?, base);
            for file in FILES {
                assert_eq!(
                    git(&["show", &format!("{branch}:{file}")])?,
                    text(a, b).trim_end()
                );
            }
        }
        let repeat = prepare(&program, scan)?;
        assert_eq!(repeat["proposed"], 0);
        assert_eq!(repeat["proposals"][0]["status"], "already_proposed");
        assert_eq!(refs()?.lines().count(), 2);
        assert_eq!(git(&["rev-parse", "HEAD"])?, base);
        assert_eq!(git(&["symbolic-ref", "HEAD"])?, original_branch);
        assert_eq!(
            fs::read_to_string(root.join("package.json"))?,
            text("9.0.0", "9.0.0")
        );
        assert_eq!(
            git(&["worktree", "list", "--porcelain"])?
                .matches("worktree ")
                .count(),
            1
        );

        let try_repair = |parent: &str, fixed: &str| -> Result<()> {
            write(fixed, "1.0.0")?;
            let patch = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
            let scan = |_: &Path| {
                Ok(json!({"base":parent,"repairs":[
                    {"status":"tested","package":"a","version":"1.0.0","fixed":fixed,"patch":patch}
                ]}))
            };
            let result = prepare(&program, scan)?;
            assert_eq!(result["proposed"], 1, "{result}");
            let row = &result["proposals"][0];
            let branch = row["branch"].as_str().unwrap();
            assert_eq!(git(&["rev-parse", &format!("{branch}^")])?, parent);
            assert_eq!(
                git(&["show", &format!("{branch}:package.json")])?,
                text(fixed, "1.0.0").trim_end()
            );
            let repeat = prepare(&program, scan)?;
            assert_eq!(repeat["proposals"][0]["status"], "already_proposed");
            assert_eq!(git(&["rev-parse", branch])?, row["commit"]);
            Ok(())
        };
        try_repair(&base, "1.0.2")?;
        write("1.0.0", "1.0.0")?;
        git(&["commit", "--allow-empty", "-qm", "New baseline"])?;
        try_repair(&git(&["rev-parse", "HEAD"])?, "1.0.1")?;
        assert_eq!(refs()?.lines().count(), 4);
        Ok(())
    }

    #[test]
    fn a_long_list_of_other_packages_is_cut_short() {
        let row = |at| json!({"package":format!("p{at}"),"from":["1.0.0"],"to":["1.0.1"]});
        let text = others(&(0..11).map(row).collect());
        assert!(text.contains("`p7` 1.0.0 to 1.0.1, 3 more."), "{text}");
        assert!(!text.contains("p8"), "{text}");
        assert_eq!(others(&Value::Null), "");
    }
}

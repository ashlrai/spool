//! Write a first `improve.json` for a project that has none.
//!
//! The names of its files say which test is for which source, and `checks.json` says how
//! tests run there. The rest is for a person to say: what matters, and how much may be spent.
use crate::{
    checks::{self, aside, begins, language, one_of},
    prove::{INSIDE, planted},
    spec::{Pool, read, source_path},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "improve.json";
/// A project with so few sources can be one area, if no name says more.
const SMALL: usize = 12;
/// Folders that hold tests, whatever a file in them is called.
const TESTS: &str = "test tests __tests__ spec specs";
/// Folders whose files need no test.
const ASIDE: &str = "doc docs example examples bench benches benchmark benchmarks scripts";
/// Files that only set something up, or gather others that are changed with them.
const SETUP: &str = "__init__ __main__ build setup conftest noxfile";
const UNTESTED: &str = "No test has the name of this source, so no change there could prove itself";
const UNPAIRED: &str = "No source has the name of this test";
const UNRUN: &str = "No check in checks.json runs its tests";
const TOO_MANY: &str = "A program has at most 256 areas, and these were changed longest ago";

/// So many names say enough about what was left out for one reason.
const SHOWN: usize = 20;

#[derive(clap::Args)]
pub struct Options {
    /// The project: the top folder of a Git repository with a checks.json. The file is written
    /// beside the pool.
    repo: PathBuf,
    /// What it is for and what matters in it, in your words.
    #[arg(long, default_value = "")]
    aim: String,
    /// Units that the loop may spend. Two calls pay for one change that lands at once.
    #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u64).range(1..))]
    budget: u64,
}

#[derive(Serialize)]
struct Area {
    id: String,
    files: BTreeSet<String>,
    tests: BTreeSet<String>,
    test: Vec<String>,
    /// A test of another source that shows how they are written here. Its own is not there yet.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    read: BTreeSet<String>,
    /// It has none yet.
    #[serde(skip)]
    bare: bool,
}

#[derive(Serialize)]
struct Draft<'a> {
    version: u8,
    repo: &'a Path,
    aim: &'a str,
    areas: Vec<Area>,
    budget: u64,
}

fn folders(path: &str) -> impl Iterator<Item = &str> {
    path.rsplit_once('/')
        .map_or("", |(at, _)| at)
        .split('/')
        .filter(|at| !at.is_empty())
}

/// The name without its endings, as `mean` for `src/mean.rs` and `mean.test` for `mean.test.ts`.
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The same name however a language spells it.
fn plain(name: &str) -> String {
    name.to_lowercase().replace('-', "_")
}

/// What a test is for, by its own name: `test_mean.py`, `mean_test.go`, `mean.spec.ts` and
/// `MeanTest.java` are for `mean`, and so is `01-mean.t`. Nothing if the file is no test.
fn subject(path: &str, every: &BTreeSet<String>) -> Option<String> {
    let name = stem(path);
    let ends = [
        ".test", ".spec", "_test", "_spec", "-test", "-spec", "Tests", "Test", "Spec",
    ];
    let bare = ends.iter().find_map(|end| name.strip_suffix(end));
    let bare = bare.or_else(|| name.strip_prefix("test_"));
    if let Some(bare) = bare.filter(|bare| !bare.is_empty()) {
        return Some(plain(bare));
    }
    if path.ends_with(".t") {
        // Perl runs them by their names, so a number can say when.
        let bare = name.trim_start_matches(|c: char| c.is_ascii_digit());
        let bare = bare.trim_start_matches(['-', '_']);
        return Some(plain(bare)).filter(|bare| !bare.is_empty());
    }
    // In these languages every file in such a folder is one.
    let kind = language(path)?;
    let (at, _) = path.rsplit_once('/')?;
    let last = at.rsplit('/').next().unwrap_or(at);
    let there = match at.strip_suffix("tests") {
        Some(package) if one_of("rs", kind) => every.contains(&format!("{package}Cargo.toml")),
        _ => one_of("js", kind) && one_of(last, TESTS),
    };
    there.then(|| plain(name))
}

/// Code that a test can be for, as far as a name can tell.
fn is_source(path: &str) -> bool {
    let name = stem(path);
    let ends = [".config", ".d", ".stories"];
    !one_of(name, SETUP) && !one_of(name, TESTS) && !ends.iter().any(|end| name.ends_with(end))
}

/// What a source is called in the name of its test. `parser/mod.rs` and `parser/index.ts` are
/// `parser`.
fn called(path: &str) -> String {
    let name = stem(path);
    let folder = folders(path).last().filter(|_| one_of(name, "mod index"));
    plain(folder.unwrap_or(name))
}

/// The one of these sources that lies nearest to the test, if only one does.
fn nearest<'a>(test: &str, sources: &[&'a String]) -> Option<&'a String> {
    let near: BTreeSet<_> = folders(test).collect();
    let far = |path: &str| {
        let (same, other): (Vec<_>, Vec<_>) = folders(path).partition(|at| near.contains(at));
        (usize::MAX - same.len(), other.len())
    };
    let least = sources.iter().map(|path| far(path)).min()?;
    let mut all = sources.iter().filter(|path| far(path) == least);
    all.next().filter(|_| all.next().is_none()).copied()
}

/// A file in C or C++ that only says what another one holds.
fn header(path: &str) -> bool {
    let end = path.rsplit_once('.').map_or("", |(_, end)| end);
    one_of(end, "h hh hpp hxx")
}

/// What makes a name for an area.
fn plainest(text: &str) -> String {
    let keep = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let text: String = text.to_lowercase();
    let text = text.replace(|c| !keep(c), "-");
    let text = text.trim_matches('-');
    let text = text[text.len().saturating_sub(28)..].trim_matches('-');
    if text.is_empty() { "area" } else { text }.to_owned()
}

/// A short name for each of these sources: its own, with as many folders before it as it takes
/// to tell it from the others. So it does not depend on their order.
fn label(sources: &[&str]) -> Vec<String> {
    let with = |path: &str, most: usize| {
        let mut all: Vec<_> = folders(path).collect();
        if one_of(stem(path), "mod index") {
            all.pop();
        }
        let all = &all[all.len().saturating_sub(most)..];
        plainest(&[all, &[&called(path)]].concat().join("-"))
    };
    let deepest = sources.iter().map(|path| folders(path).count()).max();
    let all = (0..=deepest.unwrap_or(0)).map(|most| {
        let mut all = BTreeMap::<String, usize>::new();
        for path in sources {
            *all.entry(with(path, most)).or_default() += 1;
        }
        all
    });
    let all: Vec<_> = all.collect();
    let mut used = BTreeSet::new();
    let one = |path: &&str| {
        let mut ids = (0..all.len()).map(|most| (most, with(path, most)));
        let id = ids.find(|(most, id)| all[*most][id] == 1);
        let id = id.map_or_else(|| with(path, all.len()), |(_, id)| id);
        // They can still be the same once they are cut.
        let more = (2..).map(|n| format!("{id}-{n}"));
        let mut ids = std::iter::once(id.clone()).chain(more);
        ids.find(|id| used.insert(id.clone())).unwrap_or_default()
    };
    sources.iter().map(one).collect()
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(at, _)| at)
}

/// Where a source has its test: in the name what stands before and behind that of the source, and
/// what one folder is in place of the other, or the same one for all.
#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct Place {
    name: [String; 2],
    folder: [String; 2],
    same: bool,
}

impl Place {
    fn of(source: &str, test: &str) -> Option<[Self; 2]> {
        let name = test.rsplit('/').next()?;
        let (before, behind) = name.split_once(stem(source))?;
        let (mut from, mut to) = (folder(source), folder(test));
        // `a/b/mean.py` and `tests/b/test_mean.py` only differ in how they begin.
        let last = |path: &str| path.rsplit('/').next().unwrap_or_default().to_owned();
        while !from.is_empty() && !to.is_empty() && last(from) == last(to) {
            (from, to) = (folder(from), folder(to));
        }
        let place = |folder: [&str; 2], same| Self {
            name: [before, behind].map(str::to_owned),
            folder: folder.map(str::to_owned),
            same,
        };
        Some([place([from, to], false), place(["", folder(test)], true)])
    }

    fn test(&self, source: &str) -> Option<String> {
        let [from, to] = &self.folder;
        let rest = match self.same {
            true => "",
            false => folder(source).strip_prefix(&**from)?,
        };
        if !from.is_empty() && !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }
        let at = format!("{to}/{}", rest.trim_start_matches('/'));
        let [before, behind] = &self.name;
        let name = format!("{before}{}{behind}", stem(source));
        Some(
            format!("{}/{name}", at.trim_matches('/'))
                .trim_start_matches('/')
                .to_owned(),
        )
    }
}

/// Where its language expects the first test of a project.
fn expected(source: &str, every: &BTreeSet<String>) -> Option<String> {
    let (name, end) = (stem(source), source.rsplit_once('.')?.1);
    // `unittest` goes into a folder only if that is a package.
    let mut above = Path::new(source).ancestors().skip(1);
    let package = |at: &Path| every.contains(&*at.join("__init__.py").to_string_lossy());
    let packages = above.all(|at| at == Path::new("") || package(at));
    let name = match end {
        "go" => format!("{name}_test.go"),
        "js" | "mjs" | "cjs" => format!("{name}.test.{end}"),
        "py" if packages => format!("test_{name}.py"),
        _ => return None,
    };
    let at = folder(source);
    Some(if at.is_empty() {
        name
    } else {
        format!("{at}/{name}")
    })
}

/// The place that says of most of these pairs where the test is.
fn usual(pairs: &[(String, String)]) -> Option<Place> {
    let all = pairs
        .iter()
        .filter_map(|(source, test)| Place::of(source, test));
    let (mut best, mut seen) = (None, BTreeSet::new());
    // Most of them say the same.
    for place in all.flatten().filter(|place| seen.insert(place.clone())) {
        let right = |(source, test): &&(String, String)| place.test(source).as_ref() == Some(test);
        let right = pairs.iter().filter(right).count();
        if best.as_ref().is_none_or(|(most, _)| right > *most) {
            best = Some((right, place));
        }
    }
    best.map(|(_, place)| place)
}

/// The folders that a file lies in, from its own one up to the top.
fn above(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(folder(path)), |at| {
        (!at.is_empty()).then(|| folder(at))
    })
}

type Left = BTreeMap<&'static str, BTreeSet<String>>;

/// Put each test with the source that it is named after. The rest comes back with a reason.
/// `inside` says whether a source holds its own tests, and `fits` whether first ones could prove
/// themselves for one that has none.
fn pair(
    every: &BTreeSet<String>,
    project: &str,
    inside: impl Fn(&str) -> bool,
    fits: impl Fn(&str) -> bool,
) -> (Vec<Area>, Left) {
    let own = |path: &&String| {
        source_path(path) && language(path).is_some() && !begins(path) && !aside(path)
    };
    let code: Vec<_> = every.iter().filter(own).collect();
    let subject = |path: &&String| Some(((*path).clone(), subject(path, every)?));
    let tests: BTreeMap<_, _> = code.iter().filter_map(subject).collect();
    let tested: BTreeSet<_> = tests.keys().filter_map(|test| language(test)).collect();
    let sources = code.into_iter();
    let sources = sources.filter(|path| !tests.contains_key(*path) && is_source(path));
    let sources: Vec<_> = sources.collect();
    let mut named = BTreeMap::<_, Vec<&String>>::new();
    for path in &sources {
        let name = (called(path), language(path));
        named.entry(name).or_default().push(path);
    }
    let (mut found, mut alone) = (BTreeMap::<String, BTreeSet<String>>::new(), BTreeSet::new());
    for (test, subject) in tests {
        let same = named.get(&(subject, language(&test)));
        let mut same = same.cloned().unwrap_or_default();
        if same.iter().any(|path| !header(path)) {
            same.retain(|path| !header(path));
        }
        match nearest(&test, &same).cloned() {
            Some(source) => found.entry(source).or_default().insert(test),
            None => alone.insert(test),
        };
    }
    let needs = |path: &&String| {
        let apart = |at: &str| one_of(at, ASIDE) || one_of(at, TESTS);
        !found.contains_key(*path) && !folders(path).any(apart)
    };
    let mut left: BTreeSet<_> = sources.into_iter().filter(needs).cloned().collect();
    let mut headers = BTreeMap::<String, Vec<String>>::new();
    for path in left.iter().filter(|path| header(path)) {
        headers.entry(called(path)).or_default().push(path.clone());
    }
    let mut areas = vec![];
    for (source, tests) in found {
        // What lies in a folder of that name belongs to it.
        let at = source.rsplit_once('.').map_or("", |(at, _)| at);
        let folder = at.strip_suffix("/mod").or(at.strip_suffix("/index"));
        let folder = format!("{}/", folder.unwrap_or(at));
        let below = left.range(folder.clone()..);
        let below = below.take_while(|path| path.starts_with(&folder));
        let below = below.filter(|path| !path[folder.len()..].contains('/'));
        let mut files: BTreeSet<_> = below.cloned().collect();
        for path in &files {
            left.remove(path);
        }
        // Its header can lie in another folder.
        let own = headers.get(&called(&source)).into_iter().flatten();
        let own: Vec<_> = own.filter(|path| left.contains(*path)).collect();
        if let Some(own) = nearest(&source, &own).cloned() {
            left.remove(&own);
            files.insert(own);
        }
        files.insert(source.clone());
        areas.push(Area {
            id: source,
            files,
            tests,
            test: vec![],
            read: BTreeSet::new(),
            bare: false,
        });
    }
    let own: BTreeSet<_> = left.iter().filter(|path| inside(path)).cloned().collect();
    for source in own {
        left.remove(&source);
        let files = BTreeSet::from([source.clone()]);
        areas.push(Area {
            id: source,
            tests: files.clone(),
            files,
            test: vec![],
            read: BTreeSet::new(),
            bare: false,
        });
    }
    // In C somebody has to say that a new file is a test.
    let other = |path: &&String| language(path) != language("a.c");
    let bare = left.iter().filter(other);
    // Those that have a test, by language and by each folder above.
    let mut like = BTreeMap::<_, Vec<(String, String)>>::new();
    for area in &areas {
        let Some(test) = area.tests.first() else {
            continue;
        };
        for at in above(&area.id) {
            let name = (language(&area.id), at.to_owned());
            let pair = (area.id.clone(), test.clone());
            like.entry(name).or_default().push(pair);
        }
    }
    let mut places = BTreeMap::new();
    for source in Vec::from_iter(bare.cloned()) {
        // In Rust they stand in the source.
        if source.ends_with(".rs") {
            if fits(&source) {
                left.remove(&source);
                let files = BTreeSet::from([source.clone()]);
                areas.push(Area {
                    id: source,
                    tests: files.clone(),
                    files,
                    test: vec![],
                    read: BTreeSet::new(),
                    bare: true,
                });
            }
            continue;
        }
        // The sources around it say where, and one of their tests shows how.
        let of = source.clone();
        let mut near = above(&of).map(|at| (language(&source), at.to_owned()));
        let near = near.find_map(|name| like.get_key_value(&name));
        let pairs = near.map_or(&[][..], |(_, pairs)| pairs);
        let place = match tested.contains(language(&source).unwrap_or_default()) {
            true => near.and_then(|(name, pairs)| {
                let place = places.entry(name).or_insert_with(|| usual(pairs));
                place.as_ref()?.test(&source)
            }),
            false => expected(&source, every),
        };
        let Some(test) = place.filter(|test| !every.contains(test) && fits(&source)) else {
            continue;
        };
        let read = pairs.first().map(|(_, test)| test.clone());
        let read = read.into_iter().collect();
        left.remove(&source);
        areas.push(Area {
            files: BTreeSet::from([source.clone()]),
            tests: BTreeSet::from([test]),
            test: vec![],
            id: source,
            read,
            bare: true,
        });
    }
    let sources: Vec<_> = areas.iter().map(|area: &Area| area.id.as_str()).collect();
    let ids = label(&sources);
    for (area, id) in areas.iter_mut().zip(ids) {
        area.id = id;
    }
    if areas.is_empty() && !alone.is_empty() && (1..=SMALL).contains(&left.len()) {
        areas.push(Area {
            id: plainest(project),
            files: std::mem::take(&mut left),
            tests: std::mem::take(&mut alone),
            test: vec![],
            read: BTreeSet::new(),
            bare: false,
        });
    }
    (areas, BTreeMap::from([(UNTESTED, left), (UNPAIRED, alone)]))
}

/// What Git lists, each name once and in its order.
fn names(repo: &Path, args: &[&str]) -> Result<Option<Vec<String>>> {
    let list = transport::project_command(repo, args)?;
    let list = transport::run(list, &[], 60_000, 64 << 20)?;
    let text = String::from_utf8_lossy(&list.stdout);
    let mut seen = BTreeSet::new();
    let names = text.split('\0').map(|name| name.trim_start_matches('\n'));
    let names = names.filter(|name| !name.is_empty() && seen.insert(name.to_owned()));
    let names = names.map(str::to_owned).collect();
    Ok(list.success.then_some(names))
}

/// One command that runs all of these, one after the other.
fn joined(mut runs: Vec<Vec<String>>) -> Vec<String> {
    if runs.len() == 1 {
        return runs.remove(0);
    }
    let all: Vec<_> = runs.iter().map(|run| super::offer::words(run)).collect();
    vec!["sh".into(), "-c".into(), all.join(" && ")]
}

/// The areas of this folder, as its files and its checks say. At most so many, and the rest
/// comes back with a reason. What is in `taken` belongs to another area already, and the ones
/// named in `busy` stay, however old their files are.
fn look(
    repo: &Path,
    every: &BTreeSet<String>,
    taken: &BTreeSet<&String>,
    busy: &BTreeSet<&String>,
    most: usize,
) -> Result<(Vec<Area>, Left)> {
    let plan = checks::Plan::parse(&fs::read(repo.join(checks::FILE))?)?;
    let project = repo.file_name().unwrap_or_default().to_string_lossy();
    let inside = |path: &str| {
        let text = || fs::read_to_string(repo.join(path)).unwrap_or_default();
        path.ends_with(".rs") && text().contains(INSIDE)
    };
    let fits = |path: &str| {
        let text = fs::read_to_string(repo.join(path)).unwrap_or_default();
        planted::fits(std::iter::once((path, &*text)))
    };
    let (mut found, mut left) = pair(every, &project, inside, fits);
    found.retain(|area| {
        !area
            .files
            .iter()
            .chain(&area.tests)
            .any(|path| taken.contains(path))
    });
    if found.len() > most {
        let log = [
            "log",
            "-n",
            "5000",
            "-z",
            "--name-only",
            "--format=",
            "HEAD",
        ];
        let log = names(repo, &log)?.unwrap_or_default();
        let last: BTreeMap<_, _> = log.iter().zip(0..).collect();
        let last = |path: &String| last.get(path).copied();
        found.sort_by_key(|area| {
            let files = area.files.iter();
            (
                !busy.contains(&area.id),
                area.bare,
                files.filter_map(last).min().unwrap_or(usize::MAX),
            )
        });
    }
    let mut areas = vec![];
    for mut area in found {
        let tests: Vec<_> = area.tests.iter().map(String::as_str).collect();
        let why = match checks::alone(&plan, &tests, repo) {
            Some(_) if areas.len() == most => TOO_MANY,
            Some(runs) => {
                area.test = joined(runs);
                areas.push(area);
                continue;
            }
            None => UNRUN,
        };
        left.entry(why).or_default().extend(area.files);
    }
    Ok((areas, left))
}

/// What is committed there. Only that counts for the loop.
fn committed(repo: &Path) -> Result<BTreeSet<String>> {
    let every = names(repo, &["ls-tree", "-r", "-z", "--name-only", "HEAD"])?;
    Ok(BTreeSet::from_iter(
        every.context("the project has no commit yet")?,
    ))
}

/// The areas beside those that a program lists.
pub(super) fn more(
    repo: &Path,
    listed: &[super::Area],
    busy: &BTreeSet<&String>,
) -> Result<Vec<super::Area>> {
    let every = committed(repo)?;
    if !every.contains(checks::FILE) {
        return Ok(vec![]);
    }
    let taken = listed.iter().flat_map(super::Area::own).collect();
    let most = super::MOST_AREAS.saturating_sub(listed.len());
    let (found, _) = look(repo, &every, &taken, busy, most)?;
    let named = |id: &String| listed.iter().any(|area| area.id == *id);
    let found = found.into_iter().map(|area| {
        // The name of a listed one is taken, whatever files that has.
        let more = (2..).map(|n| format!("{}-{n}", area.id));
        let id = std::iter::once(area.id.clone())
            .chain(more)
            .find(|id| !named(id));
        super::Area {
            id: id.unwrap_or_default(),
            aim: String::new(),
            files: area.files.into_iter().collect(),
            tests: area.tests.into_iter().collect(),
            read: area.read.into_iter().collect(),
            test: area.test,
            parallel_proof_seconds: None,
            requires: vec![],
            all_runs: false,
            owns: vec![],
            judge: None,
        }
    });
    Ok(found.collect())
}

/// What the program beside this pool says, and why it cannot begin, if it cannot.
pub(super) fn known(at: &Path, pool: &Pool) -> Option<Value> {
    let file = at.join(FILE);
    let program: super::Program = read(&file).ok()?;
    let repo = at.join(&program.repo);
    let mut said = json!({"file":file, "repo":repo.canonicalize().unwrap_or(repo),
        "aim":program.aim, "areas":program.areas.len(), "find_areas":program.find_areas,
        "budget":program.budget});
    if let Err(why) = super::Program::load(&file, pool) {
        said["why"] = json!(format!("{why:#}"));
    }
    Some(said)
}

/// Write it beside this pool.
pub(crate) fn write(opts: &Options, pool: &Path) -> Result<Value> {
    // Empty for the folder that this is called in.
    let folder = pool.parent().unwrap_or(Path::new(""));
    let here = folder.as_os_str().is_empty();
    let file = &folder.join(FILE);
    ensure!(
        fs::symlink_metadata(file).is_err(),
        "{FILE} is already here, and stays as it is"
    );
    ensure!(
        opts.repo.join(".git").exists(),
        "{} must be the top folder of a Git repository",
        opts.repo.display()
    );
    let every = committed(&opts.repo)?;
    ensure!(
        every.contains(checks::FILE),
        "the loop needs the checks of the project. In it, run `spool check --write` and commit {}",
        checks::FILE
    );
    let repo = opts.repo.canonicalize()?;
    let none = BTreeSet::new();
    let (areas, mut left) = look(&repo, &every, &none, &none, super::MOST_AREAS)?;
    left.retain(|_, files| !files.is_empty());
    let left = left.iter().map(|(why, files)| {
        let mut row = json!({"why":why,"files":Vec::from_iter(files.iter().take(SHOWN))});
        if files.len() > SHOWN {
            row["more"] = json!(files.len() - SHOWN);
        }
        row
    });
    let mut out = json!({"version":1,"file":file,"left_out":left.collect::<Vec<_>>()});
    if areas.is_empty() {
        out["status"] = json!("nothing found");
        out["note"] =
            json!("No test here has the name of a source. Write it by hand: spool docs improve");
        return Ok(out);
    }
    let mut new = tempfile::NamedTempFile::new_in(if here { Path::new(".") } else { folder })?;
    let draft = Draft {
        version: 1,
        // As it was typed, if it means the same there.
        repo: if here { &opts.repo } else { &repo },
        aim: &opts.aim,
        areas,
        budget: opts.budget,
    };
    new.write_all(checks::page(&draft)?.as_bytes())?;
    new.persist_noclobber(file)?;
    out["status"] = json!("written");
    let row = |area: &Area| json!({"id":area.id,"files":area.files.len(),"test":super::offer::words(&area.test)});
    out["areas"] = draft.areas.iter().map(row).collect();
    out["next"] = json!("spool improve run improve.json --plan");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_that_somebody_works_on_stays_when_there_are_too_many() {
        let dir = tempfile::tempdir().unwrap();
        let checks = json!({"version":1,"groups":[
            {"id":"all","run":["python3","-m","unittest"],"needs":["*.py"]}]});
        fs::write(dir.path().join(checks::FILE), checks.to_string()).unwrap();
        let every = ["a.py", "test_a.py", "b.py", "test_b.py"].map(str::to_owned);
        let every = BTreeSet::from(every);
        let areas = |busy: &[&String]| {
            let busy = busy.iter().copied().collect();
            let (areas, left) = look(dir.path(), &every, &BTreeSet::new(), &busy, 1).unwrap();
            (areas[0].id.clone(), left[TOO_MANY].len())
        };
        assert_eq!(areas(&[]), ("a".into(), 1));
        assert_eq!(areas(&["b".into()].each_ref()), ("b".into(), 1));
    }
}

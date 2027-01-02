//! Evidence for open-ended work. "Use this new feature" has no failing check
//! to start from, so the change must bring one: a test that fails without it.
//! "Say this in less code" is measured instead.
use crate::{
    checks::{self, Files, Source},
    cores,
    spec::{Map, hash, starts},
    storage::Folder,
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt, fs,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) mod beside;
mod inline;
pub(crate) mod old;
pub(crate) mod planted;

/// A proof infrastructure failure names only one of these. Never a path or error text.
const STAGES: [&str; 5] = ["prerequisites", "source", "cache", "setup", FILES];
/// What a source in Rust says above the tests that stand in it.
pub(crate) const INSIDE: &str = "#[cfg(test)]";
/// The tests need more than the files that the job has.
pub(crate) const FILES: &str = "files";

#[derive(Debug)]
struct Stage(&'static str);

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for Stage {}

fn tagged<T, E: Into<anyhow::Error>>(
    stage: &'static str,
    result: std::result::Result<T, E>,
) -> Result<T> {
    result.map_err(|err| err.into().context(Stage(stage)))
}

pub(crate) fn known_stage(stage: &str) -> bool {
    stage_name(stage).is_some()
}

pub(crate) fn stage_name(stage: &str) -> Option<&'static str> {
    STAGES.iter().copied().find(|known| *known == stage)
}

fn stage(err: &anyhow::Error) -> &'static str {
    // anyhow's chain displays a tagged stage, but does not downcast to it.
    err.chain()
        .filter_map(|cause| stage_name(&cause.to_string()))
        .last()
        .unwrap_or("setup")
}

/// Seconds that a build from nothing on a busy computer can add to a test run.
const SPARE: u64 = if cfg!(test) { 1 } else { 300 };

#[derive(clap::Args, Clone)]
pub struct Options {
    /// The source before the change.
    #[arg(long)]
    original: PathBuf,
    /// A test file the change must extend. Repeat for each one.
    #[arg(long, required_unless_present = "shorter")]
    test_file: Vec<String>,
    /// Ask for less code than before instead of a new test.
    #[arg(long, conflicts_with = "test_file")]
    shorter: bool,
    /// The folder has only some files of the original, as that of a job. The tests then run
    /// without the change on the same ones.
    #[arg(long, conflicts_with_all = ["project", "shorter"])]
    part: bool,
    /// The tests fail before the change already, so it needs no new one.
    #[arg(long, conflicts_with = "shorter")]
    failing: bool,
    /// The commit on which they passed last. If what broke is a test, the change may only put
    /// the tests back as they were there.
    #[arg(long, requires_all = ["failing", "project"], value_name = "COMMIT")]
    passed: Option<String>,
    /// The change brings only tests, the first for this code. They have to fail for at least
    /// half of the small faults that Spool puts into the files of the folder, one at a time.
    #[arg(long, requires = "project", conflicts_with_all = ["shorter", "failing", "parallel"])]
    planted: bool,
    /// The Git repository these files belong to. They are placed over a clean
    /// copy of one commit, so a small task is tested inside the whole project.
    #[arg(long, requires_all = ["at", "memory"])]
    pub(crate) project: Option<PathBuf>,
    #[arg(long, requires = "project", value_name = "COMMIT")]
    at: Option<String>,
    /// Where build output is kept between proofs.
    #[arg(long, requires = "project")]
    pub(crate) memory: Option<PathBuf>,
    /// Stop each test run after this many seconds.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=3600))]
    seconds: Option<u64>,
    /// The two runs are independent and may run at the same time.
    #[arg(long, requires_all = ["project", "seconds"], conflicts_with = "shorter")]
    parallel: bool,
    /// All of it has to end within this many seconds, so its last run may have only what is left.
    #[arg(long, hide = true)]
    within: Option<u64>,
    /// The files that a job began with, where the original lacks what an earlier job made.
    #[arg(long, hide = true)]
    began: Option<PathBuf>,
    /// A file that the change takes out of the project, which the folder alone cannot say.
    #[arg(long, hide = true)]
    gone: Vec<String>,
    /// The test command, run on the change and without it.
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

/// What a worker may be told when its attempt is refused. Never test output.
pub fn hints() -> Map<String> {
    [
        (
            "no-new-test",
            "The change must add or extend a test in the listed test files.",
        ),
        (
            "tests-fail",
            "The test command fails with your change. Fix the change or its new test.",
        ),
        (
            "tests-hang",
            "A required test command did not finish within its time or resource limit, so its result is unknown.",
        ),
        (
            "test-proves-nothing",
            "The new test also passes without your change. Make it exercise the new behavior.",
        ),
        (
            "test-unsteady",
            "Without your change the tests fail once and pass once on the same files, so they say nothing. Make the new test end the same way each time.",
        ),
        (
            "tests-in-code",
            "Something that only tests need is new or different among the code, so nobody can tell what your new test says without your change. Put it into the module of the tests, imports and helpers too, and leave all else below `#[cfg(test)]` as it was.",
        ),
        (
            "nothing-to-prove",
            "Nothing but the tests is new, so there is nothing to prove. Change the code that the new test is about. If it stands in a test file, give it a file of its own.",
        ),
        (
            "changes-code",
            "Change nothing but the tests. This job is about tests for the code as it is.",
        ),
        (
            "misses-faults",
            "Your tests pass for most of the small faults that Spool put into the code, such as a comparison turned round or a number that is one off. Test what the code gives back on both sides of each limit, and in every branch.",
        ),
        (
            "changes-tests",
            "Leave every test as it is, also one that stands beside the code, and what says which tests run, such as a Makefile. Only other code may get shorter.",
        ),
        (
            "not-shorter",
            "Your change must leave fewer lines and fewer characters of code. Comments, blank lines and spaces do not count.",
        ),
    ]
    .map(|(id, text)| (id.into(), text.into()))
    .into()
}

/// What makes a comment in a file.
struct Marks {
    /// What begins one that ends with its line.
    notes: &'static [&'static str],
    /// What begins and ends one that can go on.
    long: &'static [(&'static str, &'static str)],
}

/// What can begin a comment where Spool does not know the language.
const DOUBT: [&str; 7] = ["#", ";", "%", "!", "--", "<!--", "(*"];

/// The marks for a file with this name, and whether its language is known. If not, they are
/// those of C, where `#`, `--` and `*` begin code.
fn marks(name: &str) -> (Marks, bool) {
    const C: (&str, &str) = ("/*", "*/");
    const PAGE: (&str, &str) = ("<!--", "-->");
    const ML: (&str, &str) = ("(*", "*)");
    let ending = Path::new(name).extension().unwrap_or_default();
    let (notes, long): (&[_], &[_]) = match &*ending.to_string_lossy().to_ascii_lowercase() {
        // Without an ending it is a script or a file such as `Makefile`.
        "" | "awk" | "bash" | "bzl" | "cmake" | "coffee" | "cr" | "dockerfile" | "env" | "ex"
        | "exs" | "feature" | "fish" | "gd" | "gql" | "graphql" | "jl" | "ksh" | "mk" | "nim"
        | "nix" | "nu" | "pl" | "pm" | "ps1" | "py" | "pyi" | "r" | "rb" | "rego" | "sh"
        | "star" | "t" | "tcl" | "toml" | "yaml" | "yml" | "zsh" => (&["#"], &[]),
        "hcl" | "tf" | "tfvars" => (&["#", "//"], &[C]),
        "cfg" | "conf" | "ini" => (&["#", ";"], &[]),
        "properties" => (&["#", "!"], &[]),
        // `#[` begins an attribute there.
        "php" => (&["//", "# ", "##"], &[C]),
        "adb" | "ads" | "elm" | "hs" | "lua" | "vhd" | "vhdl" => (&["--"], &[]),
        "sql" => (&["--"], &[C]),
        "asm" | "clj" | "cljc" | "cljs" | "edn" | "el" | "lisp" | "rkt" | "scm" => (&[";"], &[]),
        "erl" | "hrl" | "sty" | "tex" => (&["%"], &[]),
        "f03" | "f08" | "f90" | "f95" => (&["!"], &[]),
        "bat" | "cmd" => (&["::", "REM ", "Rem ", "rem ", "@REM ", "@rem "], &[]),
        "bas" | "vb" | "vbs" => (&["'"], &[]),
        "ml" | "mli" | "sml" => (&[], &[ML]),
        "fs" | "fsi" | "fsx" => (&["//"], &[ML]),
        "css" => (&[], &[C]),
        "htm" | "html" | "md" | "svg" | "xml" => (&[], &[PAGE]),
        "astro" | "svelte" | "vue" => (&["//"], &[PAGE, C]),
        "rst" => (&[".. "], &[]),
        "csv" | "json" | "txt" => (&[], &[]),
        "c" | "cc" | "cjs" | "cpp" | "cs" | "cts" | "cu" | "cxx" | "d" | "dart" | "frag"
        | "glsl" | "go" | "gradle" | "groovy" | "h" | "hh" | "hlsl" | "hpp" | "hxx" | "ino"
        | "java" | "js" | "json5" | "jsonc" | "jsx" | "kt" | "kts" | "less" | "m" | "metal"
        | "mjs" | "mm" | "mts" | "proto" | "rs" | "scala" | "scss" | "sol" | "sv" | "swift"
        | "ts" | "tsx" | "v" | "vert" | "wgsl" | "zig" => (&["//"], &[C]),
        _ => {
            let (notes, long) = (&["//"], &[C]);
            return (Marks { notes, long }, false);
        }
    };
    (Marks { notes, long }, true)
}

/// How much code there is, in lines and in characters. Dropping comments or
/// squeezing lines together makes no difference to at least one of them.
pub(crate) fn size<T: AsRef<[u8]>>(files: &BTreeMap<String, T>) -> (usize, usize) {
    measure(files, &[])
}

/// The same without the lines that begin with one of these in a language that is not known.
fn measure<T: AsRef<[u8]>>(files: &BTreeMap<String, T>, doubt: &[&str]) -> (usize, usize) {
    let mut size = (0, 0);
    for (name, text) in files {
        let (Marks { notes, long }, known) = marks(name);
        let doubt = if known { &[] } else { doubt };
        let mut within = None;
        for line in String::from_utf8_lossy(text.as_ref()).lines() {
            let mut line = line.trim();
            // One that begins behind code counts as code. It can stand in a text.
            loop {
                let begins = |(begins, ends): &(&str, &'static str)| {
                    Some((line.strip_prefix(*begins)?, *ends))
                };
                let inside = within.map(|ends| (line, ends));
                let Some((rest, ends)) = inside.or_else(|| long.iter().find_map(begins)) else {
                    break;
                };
                let code = rest.split_once(ends).map(|(_, code)| code.trim());
                within = code.is_none().then_some(ends);
                line = code.unwrap_or_default();
                if within.is_some() {
                    break;
                }
            }
            let notes = notes.iter().chain(doubt);
            if !line.is_empty() && !notes.into_iter().any(|note| line.starts_with(note)) {
                size.0 += 1;
                size.1 += line.split_whitespace().map(str::len).sum::<usize>();
            }
        }
    }
    size
}

/// Written afresh rather than copied. A copy can keep an older modification
/// time, and a build tool would then test what it built a moment ago. It would
/// also replace the mode of a script the project marks as executable. Only a file
/// that was not there yet takes that mark with it.
fn place(from: &Path, to: &Path) -> Result<()> {
    let new = !to.exists();
    fs::write(to, fs::read(from)?)?;
    #[cfg(unix)]
    if new {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path| fs::metadata(path).map(|m| m.permissions().mode());
        let runs = mode(from)? & 0o111;
        if runs != 0 {
            fs::set_permissions(to, fs::Permissions::from_mode(mode(to)? | runs))?;
        }
    }
    #[cfg(not(unix))]
    let _ = new;
    Ok(())
}

/// A folder once more. A link leads to the same place as before, and to the copy of what
/// it named within the folder.
pub(crate) fn copy(from: &Path, to: &Path) -> Result<()> {
    copy_but(from, to, &|_| false)
}

/// The same without some of what is in it.
fn copy_but(from: &Path, to: &Path, left: &dyn Fn(&Path) -> bool) -> Result<()> {
    let top = from.canonicalize()?;
    copy_from(&top, &top, to, to, left)
}

fn copy_from(
    top: &Path,
    from: &Path,
    to: &Path,
    copied: &Path,
    left: &dyn Fn(&Path) -> bool,
) -> Result<()> {
    fs::create_dir_all(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let (kind, at, next) = (item.file_type()?, item.path(), to.join(item.file_name()));
        if left(&at) {
            continue;
        }
        if kind.is_dir() {
            copy_from(top, &at, &next, copied, left)?;
        } else if kind.is_symlink() {
            let target = fs::read_link(&at)?;
            let leads = from.join(&target).canonicalize();
            let within = leads.as_ref().ok().and_then(|to| to.strip_prefix(top).ok());
            let target = match within {
                Some(_) if target.is_relative() => target,
                Some(rest) => copied.join(rest),
                None => from.join(target),
            };
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, next)?;
            #[cfg(windows)]
            if leads.is_ok_and(|to| to.is_dir()) {
                std::os::windows::fs::symlink_dir(target, next)?;
            } else {
                std::os::windows::fs::symlink_file(target, next)?;
            }
        } else {
            ensure!(
                kind.is_file(),
                "only files, folders and links can be copied"
            );
            place(&at, &next)?;
        }
    }
    Ok(())
}

/// Whether nobody can copy this: a socket is no file, and this user may not read everything.
fn closed(at: &Path) -> bool {
    let kind = at.symlink_metadata().map(|meta| meta.file_type());
    !kind.is_ok_and(|kind| match kind.is_dir() {
        true => fs::read_dir(at).is_ok(),
        false => kind.is_symlink() || kind.is_file() && fs::File::open(at).is_ok(),
    })
}

/// Take all out of this copy but what a build tool keeps for itself. Without that it would build
/// everything once more.
fn empty(top: &Path) -> Result<bool> {
    let mut all = true;
    for item in fs::read_dir(top)? {
        let (item, at) = item.map(|item| (item.file_type(), item.path()))?;
        if !item?.is_dir() {
            fs::remove_file(at)?;
        } else if checks::built(&at) || !empty(&at)? {
            all = false;
        } else {
            fs::remove_dir(at)?;
        }
    }
    Ok(all)
}

/// Put one of the changed files into the copy at `top`, and nowhere else: a link in the
/// copy can lead back to files of the person.
fn lay(here: &Path, name: &str, top: &Path) -> Result<()> {
    let to = top.join(name);
    let folder = to.parent().context("missing test directory")?;
    fs::create_dir_all(folder)?;
    ensure!(
        folder.canonicalize()?.starts_with(top.canonicalize()?),
        "{name} lies behind a link that leads out of the folder"
    );
    if to.is_symlink() {
        fs::remove_file(&to)?;
    }
    place(&here.join(name), &to)
}

/// What the named test files hold without the change, where that is not all that they hold now. A
/// new one in Rust runs only if the file above it names it, so that line comes along.
fn mixed(opts: &Options, here: &Path) -> BTreeMap<String, inline::Mixed> {
    let read = |top: &Path, name: &str| fs::read_to_string(top.join(name)).ok();
    let there = |name: &str| opts.original.join(name).exists();
    let named = opts.test_file.iter();
    let mut files: BTreeMap<_, _> = named.map(|n| (n.clone(), inline::Modules::new())).collect();
    let mut look = opts.test_file.clone();
    while let Some(name) = look.pop() {
        if there(&name) {
            continue;
        }
        let found = inline::above(&name).and_then(|(module, above)| {
            let names = |at: String| Some((inline::names(&read(here, &at)?, &module)?, at));
            Some((above.into_iter().find_map(names)?, module))
        });
        let Some(((tests, at), module)) = found else {
            files.remove(&name);
            continue;
        };
        if tests {
            files.remove(&name);
        }
        let holds = || read(here, &name).is_some_and(|text| !inline::apart(&text).is_empty());
        let code = !tests && (!opts.test_file.contains(&name) || holds());
        if !files.contains_key(&at) {
            look.push(at.clone());
        }
        files.entry(at).or_default().insert(module, code);
    }
    let all = files.iter().filter_map(|(name, modules)| {
        let was = match there(name) {
            true => read(&opts.original, name)?,
            false => String::new(),
        };
        let named = opts.test_file.contains(name);
        let mixed = inline::mixed(name, &was, &read(here, name)?, named, modules)?;
        Some((name.clone(), mixed))
    });
    all.collect()
}

type Texts = BTreeMap<String, String>;

/// The files that hold named tests beside their code.
struct Apart {
    /// As they are without the change.
    texts: Texts,
    /// What the tests have to fail on as well, and what those from before have to pass on. That
    /// they fail can also be for the way in which these files were put together.
    named: Option<Texts>,
    bare: Option<Texts>,
}

impl Apart {
    fn of(opts: &Options, here: &Path) -> Self {
        let all = mixed(opts, here);
        let each = |text: &dyn Fn(&inline::Mixed) -> String| {
            let each = all.iter().map(|(name, mixed)| (name.clone(), text(mixed)));
            each.collect::<Texts>()
        };
        // Nobody has seen the tests from before pass where they are known to fail.
        let asks =
            |wanted: &dyn Fn(&inline::Mixed) -> bool| !opts.failing && all.values().any(wanted);
        Self {
            texts: each(&|mixed| mixed.text.clone()),
            named: asks(&|mixed| mixed.named.is_some())
                .then(|| each(&|mixed| mixed.named.as_ref().unwrap_or(&mixed.text).clone())),
            bare: asks(&|mixed| mixed.stirred).then(|| each(&|mixed| mixed.bare.clone())),
        }
    }
}

fn tests(command: &[String], dir: &Path, share: Option<usize>) -> Command {
    let share = share.map(|n| ("SPOOL_CORES", n.to_string()));
    let mut run = Command::new(&command[0]);
    run.args(&command[1..])
        .current_dir(dir)
        .envs(share.or_else(cores::given))
        .envs(transport::own_python(dir))
        .envs(transport::lent());
    run
}

/// The same for code that is broken on purpose. What it starts can go on for ever and take more
/// memory all the time. Then there is nothing either.
fn passes_within(most: u64, seconds: u64, command: &[String], dir: &Path) -> Result<Option<bool>> {
    let run = tests(command, dir, None);
    in_time(transport::run_small(
        run,
        seconds.saturating_mul(1000),
        nowhere()?,
        most,
    ))
}

/// Output could carry text from the change.
fn nowhere() -> Result<fs::File> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    tagged("setup", fs::File::options().write(true).open(null))
}

/// Whether they passed, or nothing when their time was up.
fn in_time(done: Result<bool>) -> Result<Option<bool>> {
    match done {
        Ok(success) => Ok(Some(success)),
        Err(err)
            if err.chain().any(|cause| {
                ["command timed out", transport::HUGE].contains(&&*cause.to_string())
            }) =>
        {
            Ok(None)
        }
        Err(err) => tagged("setup", Err(err)),
    }
}

/// Whether the tests pass, or nothing when their time was up. `last` is how
/// many seconds they took when they last passed. A test that hangs would hold
/// its place until the job ends.
fn passes(
    seconds: Option<u64>,
    command: &[String],
    dir: &Path,
    last: Option<u64>,
    share: Option<usize>,
) -> Result<Option<bool>> {
    let limit = seconds.or(last.map(|last| 4 * last + SPARE));
    let mut run = tests(command, dir, share);
    // With --seconds the shared runner puts the test in a group of its own and
    // stops that group at the limit, including what a finished test left behind.
    if let Some(seconds) = seconds {
        let most = seconds.saturating_mul(1000);
        return in_time(transport::run_logged(run, most, nowhere()?));
    }
    // Without --seconds the test stays in the group of whoever began the proof,
    // so a job that ends takes a hanging test with it. The first proof of a
    // command has no recorded time yet and waits until the test ends.
    run.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = tagged(
        "setup",
        run.spawn()
            .with_context(|| format!("cannot run {}", command[0])),
    )?;
    let Some(limit) = limit else {
        let status = tagged(
            "setup",
            child
                .wait()
                .with_context(|| format!("cannot run {}", command[0])),
        )?;
        return Ok(Some(status.success()));
    };
    let end = Instant::now() + Duration::from_secs(limit);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status.success()));
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a tool put into a folder of a project.
#[derive(PartialEq)]
enum Filled {
    /// It makes that again by itself.
    Cache,
    /// Somebody has to install it.
    Packages,
}

/// Whether a tool filled this folder, or the link with its name, and nobody wrote it.
fn filled(at: &Path) -> Option<Filled> {
    match at.file_name()?.to_str()? {
        // Git has a file with this name in a further working copy.
        ".git" | "__pycache__" => Some(Filled::Cache),
        "node_modules" => Some(Filled::Packages),
        _ if at.join("pyvenv.cfg").is_file() => Some(Filled::Packages),
        _ => (checks::built(at) || bound(at)).then_some(Filled::Cache),
    }
}

/// Whether CMake built here. It notes the folder, and refuses to go on with that in a copy.
fn bound(at: &Path) -> bool {
    at.join("CMakeCache.txt").is_file() && !at.join("CMakeLists.txt").exists()
}

/// The files of the project below a folder, by their path from there, and what is there
/// besides them. Nothing of what a tool put there is one, and neither is a link.
#[derive(Default)]
struct Own {
    files: BTreeMap<String, Vec<u8>>,
    links: Vec<String>,
    packages: Vec<String>,
    /// Folders with a repository of their own, such as a submodule.
    modules: Vec<String>,
}

fn gather(top: &Path) -> Result<Own> {
    let mut own = Own::default();
    descend(top, Path::new(""), &mut own)?;
    Ok(own)
}

fn descend(top: &Path, at: &Path, into: &mut Own) -> Result<()> {
    for item in fs::read_dir(top.join(at))? {
        let item = item?;
        let path = at.join(item.file_name());
        let kind = item.file_type()?;
        let name = path.to_str().context("expected a UTF-8 path")?;
        let name = name.replace('\\', "/");
        if let Some(filled) = filled(&item.path()) {
            if filled == Filled::Packages {
                into.packages.push(name);
            } else if let Some(module) = name.strip_suffix("/.git") {
                into.modules.push(module.to_owned());
            }
        } else if kind.is_dir() {
            descend(top, &path, into)?;
        } else if kind.is_symlink() {
            into.links.push(name);
        } else {
            ensure!(kind.is_file(), "{name} is neither a file nor a folder");
            into.files.insert(name, fs::read(item.path())?);
        }
    }
    Ok(())
}

/// The same for a folder whose files go into a commit of a larger project.
fn few(top: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let own = gather(top)?;
    let link = own.links.first();
    ensure!(
        link.is_none(),
        "{} is a link, which cannot be put into --project",
        link.map_or("", String::as_str)
    );
    Ok(own.files)
}

/// The files from before the change that count. A job has a few of a whole project: then the
/// same few do, and nothing else there is looked at, not even whether it can be read.
fn former(opts: &Options, is: &Own) -> Result<Own> {
    if !opts.part {
        return gather(&opts.original);
    }
    let mut was = Own::default();
    for name in is.files.keys().chain(&opts.gone) {
        let at = opts.original.join(name);
        if at.is_file() {
            was.files.insert(name.clone(), fs::read(at)?);
        }
    }
    let links = is.links.iter();
    let links = links.filter(|name| opts.original.join(name).is_symlink());
    was.links = links.cloned().collect();
    Ok(was)
}

/// What Git leaves out of this folder.
fn left_out(here: &Path) -> BTreeSet<String> {
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
    ];
    // It may be no repository.
    let left_out = transport::project_git(here, &args, &[], None).ok();
    let left_out = left_out.filter(|out| out.success);
    let left_out = left_out.map_or(String::new(), |out| {
        String::from_utf8_lossy(&out.stdout).into_owned()
    });
    let left_out = left_out.split_terminator('\0');
    left_out
        .map(|name| name.trim_end_matches('/').to_owned())
        .collect()
}

/// Whether this file is one of these, or lies in one of them.
fn among(name: &str, all: &BTreeSet<String>) -> bool {
    let mut above = Path::new(name).ancestors();
    above.any(|at| at.to_str().is_some_and(|at| all.contains(at)))
}

/// What the changed folder has and the one before the change lacks, though it is no part
/// of the change: packages, submodules, and what Git leaves out. Without that the tests can
/// fail there whatever they show.
fn lacks(own: &Own, here: &Path, original: &Path) -> Vec<String> {
    let left_out = left_out(here);
    let needed = |name: &&String| {
        filled(&here.join(name)) != Some(Filled::Cache)
            && original.join(name).symlink_metadata().is_err()
    };
    let all = own.packages.iter().chain(&left_out).filter(needed);
    let mut all = all.cloned().collect::<BTreeSet<_>>();
    // A further working copy has an empty folder for each.
    let empty = |name: &&String| {
        fs::read_dir(original.join(name)).map_or(true, |mut items| items.next().is_none())
    };
    all.extend(own.modules.iter().filter(empty).cloned());
    all.into_iter().collect()
}

/// The same command for the new and changed tests alone, where Cargo runs them.
/// Nothing else has to be built and run to see that they fail without the
/// change. None where the text of a test file does not name them.
fn alone(
    command: &[String],
    was: &BTreeMap<String, Vec<u8>>,
    is: &BTreeMap<String, Vec<u8>>,
    tests: &[String],
) -> Option<Vec<String>> {
    let cargo = Path::new(command.first()?).file_stem()? == "cargo" && command.get(1)? == "test";
    if !cargo || command.iter().any(|arg| arg == "--") {
        return None;
    }
    let (mut names, mut programs) = (vec![], BTreeSet::new());
    for file in tests {
        let [old, new] = [was, is].map(|files| {
            let text = String::from_utf8_lossy(files.get(file).map_or(&[], Vec::as_slice));
            let each = text.split("#[test]").skip(1);
            each.map(|t| t.trim().to_owned()).collect::<BTreeSet<_>>()
        });
        for test in new.difference(&old) {
            let name = test.split_once("fn ")?.1;
            names.push(name[..name.find(['(', '<'])?].trim().to_owned());
            programs.insert(Path::new(file).file_stem()?.to_str()?);
        }
    }
    if names.is_empty() {
        return None;
    }
    let named = |program: &&str| {
        command
            .windows(2)
            .any(|w| w[0] == "--test" && w[1] == **program)
    };
    let mut short = vec![];
    if programs.iter().all(named) {
        let mut args = command.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            match arg {
                "--bin" | "--test" => _ = args.next(),
                "--bins" | "--lib" => {}
                _ => short.push(arg),
            }
        }
        short.extend(programs.into_iter().flat_map(|program| ["--test", program]));
    } else {
        short.extend(command.iter().map(String::as_str));
    }
    short.push("--");
    Some(short.into_iter().map(str::to_owned).chain(names).collect())
}

/// The same command for a build without a run, where a tool has one.
fn builds(command: &[String]) -> Option<Vec<String>> {
    let tool = Path::new(command.first()?).file_stem()?.to_str()?;
    let words: Vec<_> = command.iter().skip(1).take(2).map(String::as_str).collect();
    let (at, more) = match (tool, &words[..]) {
        ("cargo", ["test", ..]) => (2, "--no-run"),
        ("cargo", ["nextest", "run"]) => (3, "--no-run"),
        // It takes the last one that says which tests run.
        ("go", ["test", ..]) if !command.iter().any(|arg| arg.starts_with("-run")) => {
            (2, "-run=^$")
        }
        _ => return None,
    };
    let mut build = command.to_vec();
    build.insert(at, more.into());
    Some(build)
}

/// Whether the tests pass at the first or a second try, how many seconds the longer one
/// took, and whether they said both. An unsteady test can fail once, so that says nothing
/// about the change.
fn tried(
    seconds: Option<u64>,
    command: &[String],
    dir: &Path,
    last: Option<u64>,
    share: Option<usize>,
) -> Result<(Option<bool>, u64, bool)> {
    let mut took = 0;
    let mut again = || {
        let began = Instant::now();
        let passed = passes(seconds, command, dir, last, share);
        took = took.max(began.elapsed().as_secs());
        passed
    };
    let mut passed = again()?;
    let failed = passed == Some(false);
    if failed {
        passed = again()?;
    }
    Ok((passed, took, failed && passed == Some(true)))
}

/// Why tests that pass without the change are no proof of it.
fn nothing(unsteady: bool) -> &'static str {
    if unsteady {
        "test-unsteady"
    } else {
        "test-proves-nothing"
    }
}

/// How many seconds one more run may take, after one that took so many. It comes when all is
/// proven, so it must not hold that up. None if the time that is left is not enough for it.
fn last_run(until: Instant, seconds: Option<u64>, took: u64) -> Option<u64> {
    let left = until.saturating_duration_since(Instant::now()).as_secs();
    let most = seconds.unwrap_or(3 * took + 30).min(left.saturating_sub(5));
    (most > took).then_some(most)
}

/// When all runs have to be over. A job has an hour at most.
fn end(within: Option<u64>) -> Instant {
    Instant::now() + Duration::from_secs(within.unwrap_or(3600))
}

/// Run the tests with the change. Says how many seconds they took, or why they
/// refuse it.
fn with(
    seconds: Option<u64>,
    command: &[String],
    dir: &Path,
    last: Option<u64>,
    share: Option<usize>,
) -> Result<std::result::Result<u64, &'static str>> {
    let (passed, took, _) = tried(seconds, command, dir, last, share)?;
    Ok(match passed {
        Some(true) => Ok(took),
        Some(false) => Err("tests-fail"),
        None => Err("tests-hang"),
    })
}

/// Why a change is refused, or the tests from before that fail with it.
pub(crate) type Found = std::result::Result<Vec<String>, &'static str>;

/// A change and the same without it, each inside one commit of the project. Any
/// computer that has the files can run it.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct Proof {
    with: Files,
    /// Nothing, where only less code was asked for, or the tests are put back.
    without: Option<Files>,
    /// The same once more, as in `Apart`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    named: Option<Files>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bare: Option<Files>,
    pub(crate) command: Vec<String>,
    /// The change with the tests and their settings as they were, if it touched any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    old: Option<(Files, old::Names)>,
    #[serde(skip)]
    until: Option<Instant>,
    /// Whether it brings only tests, and the same with one small fault each.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    planted: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    faults: Vec<Files>,
    /// For the new tests alone.
    alone: Option<Vec<String>>,
    keep: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    packages: Option<checks::ProofPackages>,
    /// Commands that say which versions the project uses. Another computer is asked for
    /// them before it gets the rest.
    #[serde(skip)]
    pub(crate) tools: Vec<Vec<String>>,
    pub(crate) seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) parallel: bool,
}

impl Proof {
    pub(crate) fn new(source: &Source, opts: &Options, here: &Path) -> Result<Self> {
        let commit = tagged("prerequisites", opts.at.as_ref().context("missing commit"))?;
        let files = tagged("source", source.files(&format!("{commit}^{{tree}}")))?;
        let plan = tagged("source", checks::committed_plan(source, &files))?;
        let own = tagged("prerequisites", few(here))?;
        let at = |top: &Path, name: &String| (name.clone(), top.join(name));
        let mut left = files.clone();
        left.retain(|name, _| !opts.gone.contains(name));
        let mut proof = Self {
            with: tagged(
                "source",
                source.with(&left, &own.keys().map(|name| at(here, name)).collect()),
            )?,
            command: opts.command.clone(),
            keep: plan
                .as_ref()
                .map_or_else(Vec::new, checks::Plan::proof_keep),
            tools: plan
                .as_ref()
                .map_or_else(Vec::new, |plan| plan.tools.clone()),
            packages: plan.and_then(|plan| plan.proof_packages(&opts.command)),
            seconds: opts.seconds,
            parallel: opts.parallel,
            planted: opts.planted,
            ..Self::default()
        };
        if opts.planted {
            // In Rust they stand in the file with the code.
            let code = own
                .iter()
                .filter(|(name, _)| !opts.test_file.contains(name) || inline::is_source(name));
            let code: Vec<_> = code
                .filter_map(|(name, text)| Some((&**name, std::str::from_utf8(text).ok()?)))
                .collect();
            for (name, text) in planted::faults(&code) {
                let from = tagged("setup", tempfile::NamedTempFile::new())?;
                tagged("setup", fs::write(from.path(), text))?;
                let paths = BTreeMap::from([(name.to_owned(), from.path().to_path_buf())]);
                let files = tagged("source", source.with(&proof.with, &paths))?;
                proof.faults.push(files);
            }
        } else if !opts.shorter {
            let was = tagged("prerequisites", few(&opts.original))?;
            let mixed = tagged("setup", Folder::new())?;
            let before = |new: &[String], texts: &Texts| {
                let was = was.keys().map(|name| at(&opts.original, name));
                let new = new.iter().map(|name| at(here, name));
                let mut paths: BTreeMap<_, _> = was.chain(new).collect();
                for (i, (name, text)) in texts.iter().enumerate() {
                    let from = mixed.path().join(i.to_string());
                    tagged("setup", fs::write(&from, text))?;
                    paths.insert(name.clone(), from);
                }
                tagged("source", source.with(&files, &paths))
            };
            // The tests from before pass without the change to the code, if that did not break.
            if !puts_back(opts, here) {
                let apart = Apart::of(opts, here);
                let named = apart.named.as_ref();
                proof.without = Some(before(&opts.test_file, &apart.texts)?);
                proof.named = named
                    .map(|texts| before(&opts.test_file, texts))
                    .transpose()?;
                proof.bare = apart
                    .bare
                    .as_ref()
                    .map(|texts| before(&[], texts))
                    .transpose()?;
                proof.alone = alone(&opts.command, &was, &own, &opts.test_file);
            }
            let back = old::back(&was, &own, &opts.test_file);
            if !back.is_empty() {
                let own = own.keys().filter(|name| !back.contains_key(*name));
                let mut paths: BTreeMap<_, _> = own.map(|name| at(here, name)).collect();
                for (i, (name, text)) in back.iter().enumerate() {
                    if let Some(text) = text {
                        let from = mixed.path().join(format!("old-{i}"));
                        tagged("setup", fs::write(&from, text))?;
                        paths.insert(name.clone(), from);
                    }
                }
                let files = tagged("source", source.with(&left, &paths))?;
                let names = old::Names::of(&back, &was, &opts.test_file);
                proof.old = Some((files, names));
            }
        }
        Ok(proof)
    }

    /// The files of each of its runs.
    pub(crate) fn trees(&self) -> impl Iterator<Item = &Files> {
        let old = self.old.as_ref().map(|(files, _)| files);
        let more = [self.named.as_ref(), self.bare.as_ref(), old];
        let all = [Some(&self.with), self.without.as_ref()];
        let all = all.into_iter().chain(more).flatten();
        all.chain(&self.faults)
    }

    /// Cached packages are copied into separate trees.
    pub(crate) fn run(&mut self, source: &Source, memory: &Path) -> Result<Found> {
        self.until.get_or_insert_with(|| end(None));
        let mut kept = tagged("cache", checks::Kept::take_proof(memory, &self.keep))?;
        let cached = self.packages.as_ref().and_then(|packages| {
            let trees = std::iter::once(&self.with).chain(self.without.iter());
            Some((&packages.test, packages.stage(source, &kept, trees)?))
        });
        let (command, here) = if let Some((test, folders)) = &cached {
            (*test, folders[0].path())
        } else {
            tagged("source", kept.lay(source, &self.with))?;
            (&self.command, kept.dir.as_path())
        };
        let known = kept.proof_time(tagged("setup", hash(command))?);
        let last = fs::read_to_string(&known).ok();
        let last = last.and_then(|s| s.parse().ok());
        let last = last.filter(|s| *s < 86_400);
        let slots = cores::given().and_then(|(_, n)| n.parse::<usize>().ok());
        if self.parallel
            && self.seconds.is_some()
            && let (Some(without), Some(slots)) = (&self.without, slots.filter(|&n| n >= 2))
            && (cached.is_some() || self.keep.is_empty())
        {
            let staged;
            let there = if let Some((_, folders)) = &cached {
                folders[1].path()
            } else {
                staged = tagged("source", kept.stage_proof(source, without))?;
                staged.path()
            };
            let (own, alone) = (&*self, self.alone.as_deref());
            let (changed, unchanged) = std::thread::scope(|scope| {
                let unchanged =
                    scope.spawn(move || own.without(alone, command, there, None, Some(slots / 2)));
                let share = Some(slots - slots / 2);
                let changed = with(self.seconds, command, here, last, share);
                let changed = changed.and_then(|took| match took {
                    Ok(took) => Ok(Ok((took, self.short(here, took, share)?))),
                    Err(why) => Ok(Err(why)),
                });
                (changed, unchanged.join())
            });
            let (took, short) = match changed? {
                Ok(done) => done,
                Err(why) => return Ok(Err(why)),
            };
            tagged("cache", fs::write(&known, took.to_string()))?;
            let passed = tagged(
                "setup",
                unchanged.map_err(|_| anyhow::anyhow!("the unchanged proof panicked")),
            )??;
            let passed = match (&self.alone, short) {
                (Some(_), None) => self.without(None, command, there, Some(took), None)?,
                _ => passed,
            };
            return self.says(source, &mut kept, cached.as_ref(), (passed, took));
        }
        let took = match with(self.seconds, command, here, last, None)? {
            Ok(took) => took,
            Err(why) => return Ok(Err(why)),
        };
        tagged("cache", fs::write(&known, took.to_string()))?;
        let Some(without) = &self.without else {
            return match (self.planted, &cached) {
                (false, _) => Ok(Ok(self.before(source, &mut kept, cached.as_ref(), took))),
                (_, Some((_, folders))) => {
                    let mut was = &self.with;
                    self.finds(took, command, folders[0].path(), |files| {
                        source.lay(folders[0].path(), was, files)?;
                        was = files;
                        Ok(())
                    })
                }
                _ => {
                    let dir = kept.dir.clone();
                    self.finds(took, command, &dir, |files| kept.lay_again(source, files))
                }
            };
        };
        let short = self.short(here, took, None)?;
        let there = if let Some((_, folders)) = &cached {
            folders[1].path()
        } else {
            tagged("source", kept.lay_again(source, without))?;
            &kept.dir
        };
        let passed = self.without(short, command, there, Some(took), None)?;
        self.says(source, &mut kept, cached.as_ref(), (passed, took))
    }

    /// What it comes to, after a run without the change that ended like this.
    fn says(
        &self,
        source: &Source,
        kept: &mut checks::Kept,
        cached: Option<&Cached>,
        (without, took): (Without, u64),
    ) -> Result<Found> {
        match without.passed {
            Some(true) => return Ok(Err(nothing(without.unsteady))),
            // Contention may slow a concurrent run; that is not evidence.
            None if self.parallel => return Ok(Err("tests-hang")),
            _ => {}
        }
        let mut was = self.without.as_ref();
        for (files, passes) in [(&self.named, false), (&self.bare, true)] {
            let Some(files) = files else {
                continue;
            };
            let dir = match (cached, was) {
                (Some((_, folders)), Some(was)) => {
                    tagged("source", source.lay(folders[1].path(), was, files))?;
                    folders[1].path()
                }
                _ => {
                    tagged("source", kept.lay_again(source, files))?;
                    &*kept.dir
                }
            };
            was = Some(files);
            let (passed, ..) = tried(self.seconds, &without.command, dir, Some(took), None)?;
            if let Some(why) = doubt(passed, passes) {
                return Ok(Err(why));
            }
        }
        Ok(Ok(self.before(source, kept, cached, took)))
    }

    /// Whether the tests fail for at least half of the faults. It ends as soon as that is clear.
    fn finds<'a>(
        &'a self,
        took: u64,
        command: &[String],
        dir: &Path,
        mut lay: impl FnMut(&'a Files) -> Result<()>,
    ) -> Result<Found> {
        let builds = builds(command);
        let (mut all, mut found, mut missed) = (self.faults.len(), 0, 0);
        let need = |all: usize| all.div_ceil(2);
        for files in &self.faults {
            if found >= need(all) || missed > all - need(all) {
                break;
            }
            let until = self.until.unwrap_or_else(|| end(None));
            let Some(most) = last_run(until, self.seconds, took) else {
                break;
            };
            tagged("source", lay(files))?;
            // What the compiler finds says nothing about the tests. What this builds the next
            // run has already.
            if let Some(build) = &builds
                && passes(Some(most), build, dir, None, None)? != Some(true)
            {
                all -= 1;
                continue;
            }
            // One that makes a loop go on for ever is found, too.
            match passes_within(cores::share(), most, command, dir)? {
                Some(true) => missed += 1,
                _ => found += 1,
            }
        }
        Ok(match all > 0 && found >= need(all) {
            true => Ok(vec![]),
            false => Err("misses-faults"),
        })
    }

    /// The command for the new tests alone, if that passes with the change. A test program with
    /// a `main` of its own may take no names, and then it fails with and without the change.
    fn short(&self, dir: &Path, took: u64, share: Option<usize>) -> Result<Option<&[String]>> {
        let Some(short) = self.alone.as_deref() else {
            return Ok(None);
        };
        let passed = passes(self.seconds, short, dir, Some(took), share)?;
        Ok((passed == Some(true)).then_some(short))
    }

    /// The tests from before that fail with the change. Whatever goes wrong here is no reason
    /// to refuse it.
    fn before(
        &self,
        source: &Source,
        kept: &mut checks::Kept,
        cached: Option<&Cached>,
        took: u64,
    ) -> Vec<String> {
        let most = || last_run(self.until?, self.seconds, took);
        let (Some((files, names)), Some(_)) = (&self.old, most()) else {
            return vec![];
        };
        let mut tried = || {
            let (command, dir) = match cached {
                Some((command, folders)) => {
                    source.lay(folders[0].path(), &self.with, files)?;
                    (*command, folders[0].path())
                }
                None => {
                    kept.lay_again(source, files)?;
                    (&self.command, &*kept.dir)
                }
            };
            names.run(|| Some((tests(command, dir, None), most()?)))
        };
        tried().unwrap_or_default()
    }

    fn without(
        &self,
        alone: Option<&[String]>,
        command: &[String],
        there: &Path,
        took: Option<u64>,
        share: Option<usize>,
    ) -> Result<Without> {
        let mut said = Without::default();
        // They can pass where an older test fails that uses a changed helper.
        for command in alone.into_iter().chain([command]) {
            let (passed, _, both) = tried(self.seconds, command, there, took, share)?;
            said.passed = passed;
            said.unsteady |= both;
            if passed != Some(true) {
                said.command = command.to_vec();
                break;
            }
        }
        Ok(said)
    }
}

/// The command for copies with their packages, and these copies.
type Cached<'a> = (&'a Vec<String>, Vec<tempfile::TempDir>);

/// How the tests ended without the change.
#[derive(Default)]
struct Without {
    passed: Option<bool>,
    unsteady: bool,
    /// The one that did not pass.
    command: Vec<String>,
}

/// Why tests that fail without the change are no proof of it, after a look at one of the other
/// texts of `Apart`.
fn doubt(passed: Option<bool>, passes: bool) -> Option<&'static str> {
    match (passed, passes) {
        (None, _) => Some("tests-hang"),
        (Some(true), false) => Some("test-proves-nothing"),
        (Some(false), true) => Some("tests-in-code"),
        _ => None,
    }
}

/// The name used for proof timings and worker readiness.
pub(crate) const KEPT: &str = "proof";

/// What a job's check asks for, if that is a proof inside a project whose tests have
/// to run. `here` holds the changed files.
pub(crate) fn asked(command: &[String], here: &Path) -> Option<Options> {
    let options = options(command)?;
    let runs = options.project.is_some() && matches!(refused(&options, here), Ok(None));
    runs.then_some(options)
}

fn options(command: &[String]) -> Option<Options> {
    #[derive(clap::Parser)]
    struct Line {
        #[command(flatten)]
        options: Options,
    }
    let Line { options } = clap::Parser::try_parse_from(&command[1..]).ok()?;
    Some(options)
}

/// The project whose tests it runs, if any.
pub(crate) fn project(command: &[String]) -> Option<PathBuf> {
    options(command)?.project
}

pub(crate) fn parallel_requested(command: &[String]) -> bool {
    options(command).is_some_and(|options| options.parallel)
}

/// Whether the tests are again what they were when they passed last, and were not before the
/// change. What broke was one of them then, and no run without the change can show that.
fn puts_back(opts: &Options, here: &Path) -> bool {
    let (Some(repo), Some(commit)) = (&opts.project, &opts.passed) else {
        return false;
    };
    let read = |top: &Path, name: &String| fs::read(top.join(name)).ok();
    let differs = |name: &String| read(here, name) != read(&opts.original, name);
    opts.test_file.iter().any(differs) && as_on(repo, commit, &opts.test_file, |n| read(here, n))
}

/// Whether each of these files is what this commit of the project has.
pub(crate) fn as_on(
    repo: &Path,
    commit: &str,
    names: &[String],
    now: impl Fn(&String) -> Option<Vec<u8>>,
) -> bool {
    // Git can give a file in a folder other line ends.
    let plain = |text: &[u8]| String::from_utf8_lossy(text).replace("\r\n", "\n");
    names.iter().all(|name| {
        let there = ["show", &format!("{commit}:{name}")];
        let there = transport::project_git(repo, &there, &[], None).ok();
        let there = there.filter(|out| out.success);
        there.is_some_and(|out| now(name).is_some_and(|now| plain(&now) == plain(&out.stdout)))
    })
}

/// What refuses a change before anything runs.
fn refused(opts: &Options, here: &Path) -> Result<Option<&'static str>> {
    let mut changed = false;
    for name in &opts.test_file {
        let path = Path::new(name);
        if !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return tagged(
                "prerequisites",
                Err(anyhow::anyhow!("name test files relative to the source")),
            );
        }
        if opts.gone.contains(name) {
            return Ok(Some("no-new-test"));
        }
        let new = tagged(
            "prerequisites",
            fs::read(here.join(path)).context("missing test file"),
        )?;
        changed |= fs::read(opts.original.join(path)).ok().as_ref() != Some(&new);
    }
    if opts.shorter {
        let mut was = tagged("prerequisites", gather(&opts.original))?;
        let mut is = tagged("prerequisites", gather(here))?;
        // What a build made of the code is none, and only one of them may have been built.
        let mut made = left_out(&opts.original);
        made.extend(left_out(here));
        for own in [&mut was, &mut is] {
            own.files.retain(|name, _| !among(name, &made));
        }
        // Nothing runs with the settings as they were here, so they have to stay.
        if beside::changed(&was.files, &is.files)
            || beside::lost(&was.files, &is.files)
            || old::sets(&was.files, &is.files)
        {
            return Ok(Some("changes-tests"));
        }
        let shorter = |doubt: &[&str]| {
            let [was, is] = [&was, &is].map(|own| measure(&own.files, doubt));
            is.0 < was.0 && is.1 < was.1
        };
        return Ok((!shorter(&[]) || !shorter(&DOUBT)).then_some("not-shorter"));
    }
    if opts.failing && (!changed || puts_back(opts, here)) {
        // Whoever says so has seen them fail on these files, and they may never end.
        let is = tagged("prerequisites", gather(here))?;
        let was = tagged("prerequisites", former(opts, &is))?;
        return Ok((was.files == is.files).then_some("tests-fail"));
    }
    if !changed {
        return Ok(Some("no-new-test"));
    }
    if opts.planted {
        let mixed = mixed(opts, here);
        let alone = |name: &String| !inline::is_source(name) || mixed.contains_key(name);
        let only = opts.test_file.iter().all(alone) && only_tests(opts, here)?;
        return Ok((!only).then_some("changes-code"));
    }
    // Both runs would have the same files then. A test that passes once and then fails would
    // count as proof.
    let only = only_tests(opts, here)?;
    // The code cannot go back without what the tests need in there, and if all of it stayed,
    // the test would pass.
    let among = |name: &String| {
        let text = |top: &Path| fs::read_to_string(top.join(name)).ok();
        let both = text(&opts.original).zip(text(here));
        both.is_some_and(|(was, is)| inline::among_code(name, &was, &is))
    };
    if (only || !opts.failing) && opts.test_file.iter().any(among) {
        return Ok(Some("tests-in-code"));
    }
    Ok(only.then_some("nothing-to-prove"))
}

/// Whether nothing but the tests is another one than before.
fn only_tests(opts: &Options, here: &Path) -> Result<bool> {
    let mut is = tagged("prerequisites", gather(here))?;
    let mut was = tagged("prerequisites", former(opts, &is))?;
    for own in [&mut was, &mut is] {
        own.files.retain(|name, _| !opts.test_file.contains(name));
    }
    // One can lead to another place now, or be a program.
    let like = |name: &String| {
        let [was, is] = [&*opts.original, here].map(|top| {
            let path = top.join(name);
            // What Spool writes only its owner can read, whoever can read that in the project.
            let program = fs::metadata(&path).is_ok_and(|meta| starts(&meta));
            (program, fs::read_link(path).ok())
        });
        was == is
    };
    let mixed = mixed(opts, here);
    // Tests can stand in the file with the code. If they do not come alone, both runs have all of it.
    let code = |name: &String| {
        let text = |top: &Path| fs::read_to_string(top.join(name)).unwrap_or_default();
        mixed.contains_key(name) && !inline::same_code(&text(&opts.original), &text(here))
    };
    let same = was.files == is.files && was.links == is.links;
    Ok(same && was.files.keys().chain(&was.links).all(like) && !opts.test_file.iter().any(code))
}

/// The original with the files that the job began with in place of its own. Of a whole project only
/// what the job has is looked at, so no more of it is copied.
fn as_it_began(opts: &Options, began: &Path, here: &Path) -> Result<Folder> {
    let folder = Folder::new()?;
    if opts.part {
        for name in gather(here)?.files.keys().chain(&opts.gone) {
            if opts.original.join(name).is_file() {
                lay(&opts.original, name, folder.path())?;
            }
        }
    } else {
        copy(&opts.original, folder.path())?;
    }
    for name in gather(began)?.files.keys() {
        lay(began, name, folder.path())?;
    }
    Ok(folder)
}

/// What refuses a change, or nothing. Then `old` names the tests from before that fail with it.
fn refusal(opts: &Options, old: &mut Vec<String>) -> Result<Option<&'static str>> {
    let until = end(opts.within);
    let here = tagged("setup", std::env::current_dir())?;
    let project = &opts.original;
    let began = opts.began.as_ref().map(|dir| as_it_began(opts, dir, &here));
    let began = tagged("prerequisites", began.transpose())?;
    let mut opts = opts.clone();
    if let Some(folder) = &began {
        opts.original = folder.path().to_path_buf();
    }
    let opts = &opts;
    if let Some(why) = refused(opts, &here)? {
        // One whose tests are known to fail is no news.
        if opts.part && !opts.failing {
            runs_here(opts, project, &here)?;
        }
        return Ok(Some(why));
    }
    let _turn = cores::take_proof(opts.parallel);
    if let (Some(repo), Some(memory)) = (&opts.project, &opts.memory) {
        let source = match checks::source(repo, memory) {
            Ok(source) => source,
            Err(err) => {
                let held = if memory.exists() && !memory.is_dir() {
                    "cache"
                } else {
                    "source"
                };
                return Err(err.context(Stage(held)));
            }
        };
        let mut proof = Proof::new(&source, opts, &here)?;
        proof.until = Some(until);
        return Ok(match proof.run(&source, memory)? {
            Ok(found) => {
                *old = found;
                None
            }
            Err(why) => Some(why),
        });
    }
    // A test can leave something behind that is no file.
    let part = opts.part.then(|| gather(&here)).transpose();
    let part = tagged("prerequisites", part)?;
    let took = match with(opts.seconds, &opts.command, &here, None, None)? {
        Ok(took) => took,
        Err(why) => return Ok(Some(why)),
    };
    if opts.shorter {
        return Ok(None);
    }
    let mut passed = || {
        *old = before(opts, &here, || last_run(until, opts.seconds, took));
        Ok(None)
    };
    let original = &opts.original;
    let apart = Apart::of(opts, &here);
    let without = as_it_was(opts, &here, part.as_ref(), &opts.test_file, &apart.texts)?;
    let again = |dir: &Path| tried(opts.seconds, &opts.command, dir, Some(took), None);
    if let (Some(true), _, unsteady) = again(without.path())? {
        return Ok(Some(nothing(unsteady)));
    }
    let more = [
        (&apart.named, &opts.test_file[..], false),
        (&apart.bare, &[], true),
    ];
    for (texts, new, passes) in more {
        let Some(texts) = texts else {
            continue;
        };
        let folder = as_it_was(opts, &here, part.as_ref(), new, texts)?;
        if let Some(why) = doubt(again(folder.path())?.0, passes) {
            return Ok(Some(why));
        }
    }
    // They can also fail because of the folder: it was never set up, it lies elsewhere, or the
    // first run left something that is in the way. Then they fail there with the change as well.
    let lacks = match &part {
        Some(_) => vec![],
        None => lacks(&tagged("prerequisites", gather(&here))?, &here, original),
    };
    let most = last_run(until, opts.seconds, took);
    if lacks.is_empty() && most.is_none() {
        return passed();
    }
    tagged("setup", empty(without.path()))?;
    let top = tagged("setup", here.canonicalize())?;
    let left = |at: &Path| {
        let name = at.strip_prefix(&top).ok().and_then(Path::to_str);
        let name = name.map(|name| name.replace('\\', "/"));
        filled(at) == Some(Filled::Cache)
            || name.is_some_and(|name| lacks.contains(&name))
            || opts.part && closed(at)
    };
    tagged("prerequisites", copy_but(&here, without.path(), &left))?;
    let seconds = opts.seconds.or(most.filter(|_| lacks.is_empty()));
    let (fits, ..) = tried(seconds, &opts.command, without.path(), Some(took), None)?;
    if fits != Some(true) {
        let why = match lacks[..lacks.len().min(3)].join(", ") {
            some if !some.is_empty() => anyhow::anyhow!(
                "the folder before the change cannot run these tests, not even with the change in \
                 it. It has no {some}. Install there what they need"
            ),
            _ => anyhow::anyhow!(
                "these tests pass here and fail in a copy of this folder, so that they fail \
                 without the change says nothing. They may need something beside the folder, or \
                 their first run left something that is in the way"
            ),
        };
        return tagged("prerequisites", Err(why));
    }
    passed()
}

/// A copy of everything as it was, except for these files of the change and these texts.
/// With `part` only what is in that, as another test of the project may fail for reasons of its own.
fn as_it_was(
    opts: &Options,
    here: &Path,
    part: Option<&Own>,
    new: &[String],
    texts: &Texts,
) -> Result<Folder> {
    let folder = tagged("setup", Folder::new())?;
    let original = &opts.original;
    if let Some(own) = part {
        for name in own.files.keys().chain(&opts.gone) {
            if original.join(name).is_file() {
                tagged("prerequisites", lay(original, name, folder.path()))?;
            }
        }
    } else {
        tagged("prerequisites", copy(original, folder.path()))?;
    }
    for name in new.iter().chain(texts.keys()) {
        tagged("prerequisites", lay(here, name, folder.path()))?;
    }
    for (name, text) in texts {
        tagged("prerequisites", fs::write(folder.path().join(name), text))?;
    }
    Ok(folder)
}

/// The same as in a project, in one more copy of the changed folder.
fn before(opts: &Options, here: &Path, most: impl Fn() -> Option<u64>) -> Vec<String> {
    if most().is_none() {
        return vec![];
    }
    let tried = || {
        let own = gather(here)?;
        let (was, own) = (former(opts, &own)?.files, own.files);
        let back = old::back(&was, &own, &opts.test_file);
        if back.is_empty() {
            return Ok(vec![]);
        }
        let folder = Folder::new()?;
        let made = |at: &Path| filled(at) == Some(Filled::Cache);
        copy_but(here, folder.path(), &made)?;
        for (name, text) in &back {
            match text {
                Some(text) => {
                    lay(&opts.original, name, folder.path())?;
                    fs::write(folder.path().join(name), text)?;
                }
                None => fs::remove_file(folder.path().join(name))?,
            }
        }
        let run = || Some((tests(&opts.command, folder.path(), None), most()?));
        old::Names::of(&back, &was, &opts.test_file).run(run)
    };
    tried().unwrap_or_default()
}

/// Before the first answer, a job has its files as they were. If the tests do not pass on them, and
/// do in the whole project, no answer can pass either.
fn runs_here(opts: &Options, project: &Path, here: &Path) -> Result<()> {
    if !opts.gone.is_empty() {
        return Ok(());
    }
    let own = tagged("prerequisites", gather(here))?;
    let same = |(name, text): (&String, &Vec<u8>)| {
        fs::read(opts.original.join(name)).is_ok_and(|was| was == *text)
    };
    if !own.files.iter().all(same) {
        return Ok(());
    }
    let passes =
        |dir: &Path| Ok::<_, anyhow::Error>(tried(opts.seconds, &opts.command, dir, None, None)?.0);
    if passes(here)? == Some(true) || no_test_yet(opts, &own.files, here) {
        return Ok(());
    }
    let whole = tagged("setup", Folder::new())?;
    // What nobody can copy is no reason to ask for more files, and none to stop.
    tagged("prerequisites", copy_but(project, whole.path(), &closed))?;
    for name in own.files.keys() {
        tagged("prerequisites", lay(here, name, whole.path()))?;
    }
    if passes(whole.path())? != Some(true) {
        return Ok(());
    }
    let why = anyhow::anyhow!(
        "these tests pass in the project and not with the files of this job alone. Add to `files` \
         what they need, such as pyproject.toml. Packages in a folder of the project cannot come along"
    );
    tagged(FILES, Err(why))
}

/// Whether the tests fail only because there is none. The one that the change has to bring can go
/// into a new file, and an empty one is there for it. Python's own programs end with 5 then.
fn no_test_yet(opts: &Options, own: &BTreeMap<String, Vec<u8>>, here: &Path) -> bool {
    let empty = |name: &String| {
        let text = own.get(name).map(|text| String::from_utf8_lossy(text));
        name.ends_with(".py") && text.is_some_and(|text| !text.contains("def "))
    };
    let run = || transport::run(tests(&opts.command, here, None), b"", 3_600_000, 1 << 20);
    opts.test_file.iter().all(empty) && run().is_ok_and(|out| out.code == Some(5))
}

/// How a command ends on some files.
pub(crate) struct Base {
    /// None if it does not come to an end.
    pub passed: Option<bool>,
    /// Its last words, if it did not pass.
    pub said: String,
}

/// What the command says about these files, if wanted at the second try. A red base must not
/// spend a writer call. With `env` it has no other variables, as in the check of a job.
pub(crate) fn on_base(
    command: &[String],
    dir: &Path,
    env: Option<&[String]>,
    timeout_ms: u64,
    twice: bool,
) -> Result<Base> {
    // Do not wait for the cores door. The loop holds it while the computer is
    // full, and pick() still has to decide where the next job goes.
    let limit = timeout_ms.clamp(1000, 3_600_000);
    let folder = Folder::new()?;
    let log = folder.path().join("log");
    let run = |log| {
        let mut run = match env {
            Some(env) => transport::command(command, dir, env)?,
            None => tests(command, dir, None),
        };
        run.envs(transport::own_python(dir));
        transport::run_check(run, limit, log)
    };
    let once = || match in_time(run(fs::File::create(&log)?)) {
        Err(error) if format!("{error:#}").contains(transport::ENDLESS) => Ok(Some(false)),
        said => said,
    };
    let mut passed = once()?;
    if twice && passed == Some(false) {
        passed = once()?;
    }
    if passed == Some(true) {
        return Ok(Base {
            passed,
            said: String::new(),
        });
    }
    // These are files of the project. A receipt never has what their tests say.
    let said = checks::last_line(&log)?;
    let lacks = |name: &str| dir.join("package.json").is_file() && !dir.join(name).exists();
    let installs = |word: &String| word.contains("install") || word.contains(" ci");
    let said = if passed.is_none() {
        "its time was up".into()
    } else if lacks("node_modules") && !command.iter().any(installs) {
        format!(
            "{said}. No packages are installed there. Let the command do it first, as in \
             sh -c \"npm ci && npm test\""
        )
    } else {
        said
    };
    Ok(Base { passed, said })
}

/// How the answer to a change that is proven looks.
pub(crate) fn proven(old: &[String]) -> Value {
    let mut said = json!({"version":1,"status":"proven"});
    if !old.is_empty() {
        said[old::KEY] = json!(old);
        said["summary"] = json!(format!("It is proven. {}", old::sentence(old)));
    }
    said
}

pub fn run(opts: &Options) -> Result<Value> {
    let mut old = vec![];
    match refusal(opts, &mut old) {
        Ok(Some(id)) => {
            // The fixed form a mission's verify_hints can select from.
            println!("{}", json!({"version":1,"failed":[id]}));
            std::process::exit(1);
        }
        Ok(None) => Ok(proven(&old)),
        Err(err) => {
            // Bound the diagnostic. The receipt must never keep the error text.
            println!(
                "{}",
                json!({"version":1,"status":"held","stage":stage(&err)})
            );
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unconfirmed_run_is_not_evidence_of_its_own_failure() {
        assert_eq!(doubt(None, false), Some("tests-hang"));
        assert_eq!(doubt(None, true), Some("tests-hang"));
        assert_eq!(doubt(Some(false), false), None);
        assert_eq!(doubt(Some(true), true), None);
        assert_eq!(doubt(Some(true), false), Some("test-proves-nothing"));
        assert_eq!(doubt(Some(false), true), Some("tests-in-code"));
    }

    #[test]
    #[cfg(unix)]
    fn a_base_that_fails_says_with_which_words() {
        let dir = tempfile::tempdir().unwrap();
        let on = |script: &str| {
            let command = ["sh", "-c", script].map(str::to_owned);
            let base = on_base(&command, dir.path(), None, 20_000, true).unwrap();
            (base.passed != Some(true)).then_some(base.said)
        };
        assert_eq!(on("echo fine"), None);
        let said = on("echo begin; echo 'jest: not found' >&2; echo; exit 1").unwrap();
        assert_eq!(said, "jest: not found");
        // Only the second try counts.
        assert_eq!(on("test -e again || { touch again; exit 1; }"), None);

        // A copy of a project of Node has no packages.
        fs::write(dir.path().join("package.json"), "{}").unwrap();
        let said = on("echo 'jest: not found'; exit 1").unwrap();
        assert!(said.starts_with("jest: not found. ") && said.contains("npm ci && npm test"));
        let said = on("npm() { :; }; npm ci && echo 'one test failed'; exit 1").unwrap();
        assert_eq!(said, "one test failed");
    }

    #[test]
    fn comments_count_by_the_language_of_a_file() {
        for (name, code, notes) in [
            (
                "a.c",
                "#include <a.h>\n*p = 0;\n--n;",
                "// a\n/* b\n * c\n d */",
            ),
            (
                "a.CSS",
                "#id {\n* { top: 0 }\n--gap: 1px;",
                "/* a */\n/*\nb\n*/",
            ),
            ("a.rs", "#[test]\n*n += 1;\n* 2", "/// a\n//! b\n/* c\n\n*/"),
            ("a.py", "--x\n*a, b = c\n// 2", "# a\n#b"),
            ("Makefile", "all: a\n*.o: b", "# a"),
            ("a.sql", "select a\n* 2\n# 1", "-- a\n/* b\nc */"),
            ("a.lua", "#t\n* 2", "-- a"),
            ("a.md", "# A\n* b\n-- c", "<!-- d\ne -->"),
            ("a.json", "[\n1]", ""),
            ("a.unknown", "#x\n*y\n--z", "// a\n/* b */"),
        ] {
            let of = |text: String| size(&BTreeMap::from([(name.to_owned(), text)]));
            let lines = code.lines().count();
            assert_eq!(of(code.into()).0, lines, "{name}");
            assert_eq!(of(notes.into()), (0, 0), "{name}");
            let both = format!("{notes}\n{code}\n  {}\n", notes.replace('\n', "\n  "));
            assert_eq!(of(both), of(code.into()), "{name}");
        }
        // Code behind the end of a comment is code.
        let of = |text: &str| size(&BTreeMap::from([("a.c".to_owned(), text)]));
        assert_eq!(of("/* a */ b; /* c */\n/* d */ /* e\nf */ g;"), (2, 9));
        assert_eq!(of("s = \"/* a\";\nb;"), (2, 10));
    }

    #[cfg(unix)]
    #[test]
    fn a_quick_retry_does_not_shorten_the_time_for_a_cold_test() {
        let dir = tempfile::tempdir().unwrap();
        let command = [
            "sh",
            "-c",
            "test -f warm && exit 0; touch warm; sleep 2; exit 1",
        ]
        .map(str::to_owned);
        let took = with(None, &command, dir.path(), None, None)
            .unwrap()
            .unwrap();
        assert!(took >= 2, "the cold attempt took longer than {took}s");
    }

    #[cfg(unix)]
    #[test]
    fn tests_that_fail_already_run_only_once_something_has_changed() {
        let dir = tempfile::tempdir().unwrap();
        let [was, is] = ["was", "is"].map(|name| dir.path().join(name));
        for at in [&was, &is] {
            fs::create_dir(at).unwrap();
            fs::write(at.join("code"), "old").unwrap();
            fs::write(at.join("check"), "").unwrap();
        }
        let mut opts = Options {
            original: was,
            test_file: vec!["check".into()],
            shorter: false,
            part: false,
            failing: true,
            planted: false,
            passed: None,
            project: None,
            at: None,
            memory: None,
            seconds: None,
            within: None,
            began: None,
            gone: vec![],
            parallel: false,
            command: vec!["true".into()],
        };
        // They can take for ever, and whoever says that they fail has seen it.
        assert_eq!(refused(&opts, &is).unwrap(), Some("tests-fail"));
        fs::write(is.join("code"), "new").unwrap();
        assert_eq!(refused(&opts, &is).unwrap(), None);
        opts.failing = false;
        assert_eq!(refused(&opts, &is).unwrap(), Some("no-new-test"));
    }

    #[cfg(unix)]
    #[test]
    fn a_test_that_hangs_ends_the_proof_long_before_its_job() {
        let dir = tempfile::tempdir().unwrap();
        let [app, original, work, memory] =
            ["app", "original", "work", "memory"].map(|n| dir.path().join(n));
        for at in [&app, &original, &work] {
            fs::create_dir(at).unwrap();
            fs::write(at.join("code"), "old").unwrap();
            fs::write(at.join("check"), "").unwrap();
        }
        let git = "git init -qb main && git add -A && git -c user.name=Op \
            -c user.email=op@localhost -c commit.gpgsign=false commit -qm Start";
        let mut start = Command::new("sh");
        start.args(["-c", git]).current_dir(&app);
        assert!(start.status().unwrap().success());
        let opts = Options {
            original,
            test_file: vec!["check".into()],
            shorter: false,
            part: false,
            failing: false,
            planted: false,
            passed: None,
            project: Some(app.clone()),
            at: Some("main".into()),
            memory: Some(memory.clone()),
            seconds: None,
            within: None,
            began: None,
            gone: vec![],
            parallel: false,
            command: ["sh", "check"].map(str::to_owned).into(),
        };
        fs::write(work.join("code"), "new").unwrap();
        for (check, said) in [
            // To wait for the change forever shows as well that it is missing.
            ("grep -q new code || exec sleep 60", None),
            ("exec sleep 60", Some("tests-hang")),
            ("exit 1", Some("tests-fail")),
            ("", Some("test-proves-nothing")),
        ] {
            fs::write(work.join("check"), check).unwrap();
            let began = Instant::now();
            let source = checks::source(&app, &memory).unwrap();
            let mut proof = Proof::new(&source, &opts, &work).unwrap();
            let found = proof.run(&source, &memory).unwrap();
            assert_eq!(found.err(), said, "{check}");
            assert!(began.elapsed().as_secs() < 30, "{check}");
        }
    }

    #[test]
    fn placed_files_look_new_to_a_build_tool_and_keep_their_mode() {
        let dir = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|n| dir.path().join(n));
        for path in [&from, &to] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("run"), "old").unwrap();
        }
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let file = fs::File::options().write(true).open(from.join("run"));
        file.unwrap().set_modified(long_ago).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(to.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let start = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        copy(&from, &to).unwrap();
        let placed = fs::metadata(to.join("run")).unwrap();
        assert!(placed.modified().unwrap() > start);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(placed.permissions().mode() & 0o777, 0o755);
        }
    }
}

//! Evidence for open-ended work. "Use this new feature" has no failing check
//! to start from, so the change must bring one: a test that fails without it.
//! "Say this in less code" is measured instead.
use crate::{
    checks, cores,
    spec::{Map, hash},
    storage::Folder,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Seconds that a build from nothing on a busy computer can add to a test run.
const SPARE: u64 = if cfg!(test) { 1 } else { 300 };

#[derive(clap::Args)]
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
    /// The Git repository these files belong to. They are placed over a clean
    /// copy of one commit, so a small task is tested inside the whole project.
    #[arg(long, requires_all = ["at", "memory"])]
    project: Option<PathBuf>,
    #[arg(long, requires = "project", value_name = "COMMIT")]
    at: Option<String>,
    /// Where build output is kept between proofs.
    #[arg(long, requires = "project")]
    memory: Option<PathBuf>,
    /// Stop each test run after this many seconds.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=3600))]
    seconds: Option<u64>,
    /// The test command, run first on the change and then without it.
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
            "The test command does not come to an end with your change. Something in it waits for what never happens.",
        ),
        (
            "test-proves-nothing",
            "The new test also passes without your change. Make it exercise the new behavior.",
        ),
        (
            "not-shorter",
            "Your change must leave fewer lines and fewer characters of code. Comments, blank lines and spaces do not count.",
        ),
    ]
    .map(|(id, text)| (id.into(), text.into()))
    .into()
}

/// How much code there is, in lines and in characters. Dropping comments or
/// squeezing lines together makes no difference to at least one of them.
pub(crate) fn size<T: AsRef<[u8]>>(files: &BTreeMap<String, T>) -> (usize, usize) {
    let note = |l: &str| {
        ["//", "#", "/*", "*", "--"]
            .iter()
            .any(|c| l.starts_with(c))
    };
    let mut size = (0, 0);
    for text in files.values() {
        for line in String::from_utf8_lossy(text.as_ref()).lines() {
            let line = line.trim();
            if !line.is_empty() && !note(line) {
                size.0 += 1;
                size.1 += line.split_whitespace().map(str::len).sum::<usize>();
            }
        }
    }
    size
}

/// Written afresh rather than copied. A copy can keep an older modification
/// time, and a build tool would then test what it built a moment ago. It would
/// also replace the mode of a script the project marks as executable.
fn place(from: &Path, to: &Path) -> Result<()> {
    Ok(fs::write(to, fs::read(from)?)?)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let kind = item.file_type()?;
        let next = to.join(item.file_name());
        if kind.is_dir() {
            copy(&item.path(), &next)?;
        } else {
            ensure!(kind.is_file(), "links are not supported in the original");
            place(&item.path(), &next)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn stop_tree(child: &mut Child) {
    let process_group = format!("-{}", child.id());
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", process_group.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
fn stop_tree(child: &mut Child) {
    let pid = child.id().to_string();
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", pid.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(unix, windows)))]
fn stop_tree(_: &mut Child) {}

fn stop(child: &mut Child) {
    stop_tree(child);
    let _ = child.kill();
    let _ = child.wait();
}

/// Whether the tests pass, or nothing when their time was up. `last` is how
/// many seconds they took when they last passed. A test that hangs would hold
/// its place until the job ends.
fn passes(
    opts: &Options,
    command: &[String],
    dir: &Path,
    last: Option<u64>,
) -> Result<Option<bool>> {
    let limit = opts.seconds.or(last.map(|last| 4 * last + SPARE));
    // Output could carry text from the change.
    let mut run = Command::new(&command[0]);
    run.args(&command[1..])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .envs(cores::given());
    // Without it, whoever began the proof ends all of it together.
    #[cfg(unix)]
    if opts.seconds.is_some() {
        use std::os::unix::process::CommandExt;
        run.process_group(0);
    }
    let mut child = run
        .spawn()
        .with_context(|| format!("cannot run {}", command[0]))?;
    let Some(limit) = limit else {
        let status = child.wait();
        let status = status.with_context(|| format!("cannot run {}", command[0]))?;
        return Ok(Some(status.success()));
    };
    let end = Instant::now() + Duration::from_secs(limit);
    loop {
        if let Some(status) = child.try_wait()? {
            // What it left running could reach into the next run or another job.
            stop_tree(&mut child);
            return Ok(Some(status.success()));
        }
        if Instant::now() >= end {
            stop(&mut child);
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Every file below a folder, by its path from there.
fn gather(top: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    descend(top, Path::new(""), &mut files)?;
    Ok(files)
}

fn descend(top: &Path, at: &Path, into: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    for item in fs::read_dir(top.join(at))? {
        let item = item?;
        let path = at.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            descend(top, &path, into)?;
        } else {
            ensure!(kind.is_file(), "links are not supported in the original");
            let name = path.to_str().context("expected a UTF-8 path")?;
            into.insert(name.replace('\\', "/"), fs::read(item.path())?);
        }
    }
    Ok(())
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

/// Run the tests with the change. Says how many seconds they took, or why they
/// refuse it.
fn with(
    opts: &Options,
    dir: &Path,
    last: Option<u64>,
) -> Result<std::result::Result<u64, &'static str>> {
    let began = Instant::now();
    Ok(match passes(opts, &opts.command, dir, last)? {
        Some(true) => Ok(began.elapsed().as_secs()),
        Some(false) => Err("tests-fail"),
        None => Err("tests-hang"),
    })
}

/// The change, then the same without it, inside one commit of the project. The
/// second build starts from the first, so only what differs is built again.
fn within(opts: &Options, here: &Path) -> Result<Option<&'static str>> {
    let (Some(repo), Some(commit), Some(memory)) = (&opts.project, &opts.at, &opts.memory) else {
        unreachable!("clap requires them together")
    };
    let source = checks::source(repo, memory)?;
    let files = source.files(&format!("{commit}^{{tree}}"))?;
    let keep = checks::kept(&source, &files)?;
    let mut kept = checks::Kept::take(memory, "proof", &keep)?;
    let own = gather(here)?;
    kept.lay(&source, &files, &own)?;
    let known = kept.dir.with_file_name(hash(&opts.command)? + ".time");
    let last = fs::read_to_string(&known).ok();
    let last = last.and_then(|s| s.parse().ok());
    let took = match with(opts, &kept.dir, last.filter(|s| *s < 86_400))? {
        Ok(took) => took,
        Err(why) => return Ok(Some(why)),
    };
    fs::write(&known, took.to_string())?;
    if opts.shorter {
        return Ok(None);
    }
    let mut without = gather(&opts.original)?;
    let alone = alone(&opts.command, &without, &own, &opts.test_file);
    for name in &opts.test_file {
        without.insert(name.clone(), own[name].clone());
    }
    kept.lay(&source, &files, &without)?;
    // They can pass where an older test fails that uses a changed helper.
    for command in alone.iter().chain([&opts.command]) {
        if passes(opts, command, &kept.dir, Some(took))? != Some(true) {
            return Ok(None);
        }
    }
    Ok(Some("test-proves-nothing"))
}

fn refusal(opts: &Options) -> Result<Option<&'static str>> {
    let here = std::env::current_dir()?;
    let mut changed = false;
    for name in &opts.test_file {
        let path = Path::new(name);
        ensure!(
            path.components().all(|c| matches!(c, Component::Normal(_))),
            "name test files relative to the source"
        );
        let new = fs::read(here.join(path)).context("missing test file")?;
        changed |= fs::read(opts.original.join(path)).ok().as_ref() != Some(&new);
    }
    if opts.shorter {
        let (was, is) = (size(&gather(&opts.original)?), size(&gather(&here)?));
        if is.0 >= was.0 || is.1 >= was.1 {
            return Ok(Some("not-shorter"));
        }
    } else if !changed {
        return Ok(Some("no-new-test"));
    }
    let _turn = cores::take(None);
    if opts.project.is_some() {
        return within(opts, &here);
    }
    let took = match with(opts, &here, None)? {
        Ok(took) => took,
        Err(why) => return Ok(Some(why)),
    };
    if opts.shorter {
        return Ok(None);
    }
    // Everything as it was, except the tests.
    let without = Folder::new()?;
    copy(&opts.original, without.path())?;
    for name in &opts.test_file {
        let to = without.path().join(name);
        fs::create_dir_all(to.parent().context("missing test directory")?)?;
        place(&here.join(name), &to)?;
    }
    let also = passes(opts, &opts.command, without.path(), Some(took))?;
    Ok((also == Some(true)).then_some("test-proves-nothing"))
}

pub fn run(opts: &Options) -> Result<Value> {
    if let Some(id) = refusal(opts)? {
        // The fixed form a mission's verify_hints can select from.
        println!("{}", json!({"version":1,"failed":[id]}));
        std::process::exit(1);
    }
    Ok(json!({"version":1,"status":"proven"}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
            project: Some(app),
            at: Some("main".into()),
            memory: Some(memory),
            seconds: None,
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
            assert_eq!(within(&opts, &work).unwrap(), said, "{check}");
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

//! Supervision for trusted, operator-configured commands. Process groups and
//! Windows jobs cover ordinary descendants. They cannot sandbox code or cancel remote jobs.

use crate::storage::Folder;
use anyhow::{Context, Result, ensure};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Mutex, OnceLock, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
pub(crate) use unix::{begin, end, ended, overdue};
#[cfg(windows)]
pub(crate) use windows::{end, ended, overdue, wait_stdio};

/// While `spool check` runs, Ctrl-C, SIGTERM and a terminal that closes end every
/// command it started.
pub(crate) struct Watch;

impl Watch {
    pub(crate) fn begin() -> Self {
        #[cfg(unix)]
        unix::watch();
        Self
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        #[cfg(unix)]
        unix::unwatch();
    }
}

/// Run a check of a shift or a single run on this thread. A signal that ends Spool ends
/// it too, because then nobody waits for its result or knows when its time is up. An
/// agent hears of that by itself and first saves its sign-in, so no signal ends one. On
/// Windows both are in a job that ends with Spool, whatever ended it.
pub(crate) fn ends_with_spool<T>(run: impl FnOnce() -> T) -> T {
    #[cfg(unix)]
    {
        unix::ends_with_spool(run)
    }
    #[cfg(windows)]
    {
        run()
    }
}

pub(crate) fn interrupted() -> bool {
    #[cfg(unix)]
    {
        unix::interrupted()
    }
    #[cfg(windows)]
    {
        false
    }
}

/// Run something that has to take back what it began, such as a comment that others see.
/// The first signal ends its agent and its check, and it sees that with `interrupted`.
/// Spool ends once it is done, after a minute, or with a second signal.
pub(crate) fn takes_back<T>(run: impl FnOnce() -> T) -> T {
    #[cfg(unix)]
    {
        unix::takes_back(run)
    }
    #[cfg(windows)]
    {
        run()
    }
}

/// Leave if a signal asked for it.
pub(crate) fn leave_if_interrupted() {
    #[cfg(unix)]
    unix::leave_if_interrupted();
}

/// End this program and all calls that it started, as a request from the system does.
#[cfg(unix)]
pub(crate) fn leave() {
    // SAFETY: it only sends this process a signal.
    unsafe {
        libc::raise(libc::SIGTERM);
    }
}

// Use the standard local installer name when generating commands. Literal
// commands supplied by operators, including SSH argv, are never rewritten.
pub const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// Helpers every adapter can share. Stdin copies get them in front, marked READY.
pub(crate) const RUNTIME: &str = include_str!("../adapters/runtime.py");

/// Put shared helpers in front of an adapter. Future imports stay first.
pub(crate) fn with_runtime(script: &str) -> String {
    let mut futures = String::new();
    let mut body = String::new();
    for line in script.split_inclusive('\n') {
        if line.trim_start().starts_with("from __future__ import ") {
            futures.push_str(line);
        } else {
            body.push_str(line);
        }
    }
    let mut out = String::with_capacity(futures.len() + RUNTIME.len() + body.len() + 1);
    out.push_str(&futures);
    out.push_str(RUNTIME);
    if !RUNTIME.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&body);
    out
}

/// An adapter without its comments, and with one space for each step inside. Windows takes
/// 32,767 letters for a whole command line, and the paths and options need some of them.
pub(crate) fn uncommented(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    for line in script.lines() {
        let code = line.trim_start_matches(' ');
        if code.is_empty() || code.starts_with('#') {
            continue;
        }
        let inside = line.len() - code.len();
        out.extend(std::iter::repeat_n(' ', inside / 4 + inside % 4));
        out.push_str(code);
        out.push('\n');
    }
    out
}

pub(crate) fn with_runtime_bytes(script: &[u8]) -> Vec<u8> {
    with_runtime(std::str::from_utf8(script).expect("adapter utf-8")).into_bytes()
}

// Do not look in the caller's working directory, honor shell aliases, or
// resolve an implicit Windows command extension such as .cmd or .bat. Keep the name of
// a link: it is all by which a version manager knows which of its programs is meant.
pub(crate) fn program(name: &str) -> Option<std::path::PathBuf> {
    program_in(&std::env::var_os("PATH")?, name)
}

/// The same with the `PATH` of another program.
pub(crate) fn program_in(path: &std::ffi::OsStr, name: &str) -> Option<std::path::PathBuf> {
    use std::env;
    let name = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        // Windows puts a link there that only opens its store, and that one leads nowhere.
        .filter(|file| cfg!(unix) || file.canonicalize().is_ok())
        .find(|file| runs(file))
}

/// Whether this is no small program that stands in front of Python.
fn itself(file: &Path) -> bool {
    let named = file.canonicalize().is_ok_and(|file| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("python")
    });
    let mut start = [0; 2];
    let read = std::fs::File::open(file).and_then(|mut file| file.read_exact(&mut start));
    named && read.is_ok() && &start != b"#!"
}

/// A small program of Spool's own. It gets no variable that could change what it does or hold
/// a key. Only the person, never a project, says which certificates count besides those of the
/// system, as on a computer of a company.
pub(crate) fn isolated_python(script: &str) -> Option<Command> {
    let python = program(PYTHON)?;
    let mut cmd = Command::new(&python);
    cmd.args(["-I", "-S", "-B", "-X", "utf8", "-c", script])
        .env_clear();
    // That of a version manager finds the real one only with these.
    if cfg!(unix) && !itself(&python) {
        for name in ["PATH", "HOME"] {
            cmd.envs(std::env::var_os(name).map(|value| (name, value)));
        }
    }
    for name in ["SSL_CERT_FILE", "SSL_CERT_DIR"] {
        cmd.envs(std::env::var_os(name).map(|value| (name, value)));
    }
    #[cfg(windows)]
    cmd.env("SystemRoot", std::env::var_os("SystemRoot")?);
    Some(cmd)
}

pub(crate) fn runs(file: &Path) -> bool {
    #[cfg(unix)]
    let fits = |meta: std::fs::Metadata| {
        std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
    };
    #[cfg(windows)]
    let fits = |_| {
        let ending = file.extension();
        ending.is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    };
    file.is_file() && file.metadata().is_ok_and(fits)
}

/// Where a program is, as the system would find it. Without that, Rust copies
/// this whole process before it looks, and macOS kills such a copy if another
/// thread was busy at that moment. Starting it directly is quicker, too.
#[cfg(unix)]
fn place(program: &str, cwd: &Path, path: &std::ffi::OsStr) -> std::path::PathBuf {
    if program.contains('/') {
        // Joined to a folder that is itself relative, it would mean another file.
        let cwd = if cwd.is_absolute() {
            cwd
        } else {
            Path::new("")
        };
        return cwd.join(program);
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|file| runs(file))
        .unwrap_or_else(|| program.into())
}

// Serde also accepts positional arrays for structs. Wire replies must
// always name their fields, even if the array would decode successfully.
pub(crate) fn object<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Option<T> {
    if !raw.trim_ascii_start().starts_with(b"{") {
        return None;
    }
    serde_json::from_slice(raw).ok()
}

/// What another computer printed, from its answer on. A shell there can greet at every
/// login, as in the images of a company. A line that begins with `{` is no greeting.
pub(crate) fn after_greeting(mut said: Vec<u8>) -> Vec<u8> {
    if !said.trim_ascii_start().starts_with(b"{")
        && let Some(end) = said.windows(2).position(|two| two == b"\n{")
    {
        said.drain(..=end);
    }
    said
}

/// What else can hide the answer of another computer, for a person.
pub(crate) fn hidden(host: &str) -> String {
    format!(
        "Text that {host} prints at login, from its ~/.bashrc or ~/.zshenv, can hide the answer."
    )
}

pub struct Output {
    pub success: bool,
    pub code: Option<i32>,
    /// What ended it on Unix, if it did not end by itself.
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
}

/// How a program ends that crashes. Whoever stops one uses other signals.
#[cfg(unix)]
const CRASHES: [(i32, &str); 6] = [
    (libc::SIGILL, "illegal instruction"),
    (libc::SIGTRAP, "trap"),
    (libc::SIGABRT, "abort"),
    (libc::SIGBUS, "bus error"),
    (libc::SIGFPE, "arithmetic error"),
    (libc::SIGSEGV, "segmentation fault"),
];
#[cfg(windows)]
const CRASHES: [(i32, &str); 3] = [
    (0xC000_0005_u32 as i32, "access violation"),
    (0xC000_00FD_u32 as i32, "stack overflow"),
    (0xC000_0409_u32 as i32, "abort"),
];

impl Output {
    /// How the program crashed, if it did.
    pub(crate) fn crash(&self) -> Option<&'static str> {
        let by = if cfg!(windows) {
            self.code
        } else {
            // A shell or a container around it says 128 more than the signal.
            self.signal.or(self.code.map(|code| code - 128))
        };
        let (_, what) = CRASHES.iter().find(|(end, _)| Some(*end) == by)?;
        Some(what)
    }
}

/// Set once, in a Spool that works for another computer.
static STOPPED: AtomicBool = AtomicBool::new(false);
static LENT: OnceLock<Vec<(&str, PathBuf)>> = OnceLock::new();

/// End every program that this one runs, and start none after them. Each leaves
/// the way it does when its time is up.
pub(crate) fn stop() {
    STOPPED.store(true, Ordering::Relaxed);
}

fn stopped() -> bool {
    STOPPED.load(Ordering::Relaxed)
}

pub(crate) fn lent() -> impl Iterator<Item = (&'static str, &'static PathBuf)> {
    LENT.get().into_iter().flatten().map(|(k, v)| (*k, v))
}

/// Give all programs from now on these variables, such as another home folder.
pub(crate) fn lend(variables: Vec<(&'static str, PathBuf)>) {
    let _ = LENT.set(variables);
}

pub(crate) const SSH_ENV: [&str; 2] = ["HOME", "SSH_AUTH_SOCK"];

/// In front of a command for another computer, whose sshd knows few folders. Its own come
/// last, because what a Mac has in them only offers to install Python. Every login shell
/// understands it with `env`.
pub(crate) const THERE: &str =
    r#"env "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH""#;

/// The most that a worker may say about whether it is ready.
const PROBE: usize = 4096;

/// How Spool calls another computer. A line that died is noticed within about a minute, and
/// not only when the time of the call is over. A call can use a connection that a person
/// shares, but never becomes one that others use. They would end with it.
pub(crate) fn ssh(alias: &str) -> Vec<String> {
    vec![
        "ssh".into(),
        "-T".into(),
        "-oBatchMode=yes".into(),
        "-oStrictHostKeyChecking=yes".into(),
        "-oConnectTimeout=10".into(),
        "-oForwardAgent=no".into(),
        // A port that a tunnel of this person already has would end the call.
        "-oClearAllForwardings=yes".into(),
        "-oPermitLocalCommand=no".into(),
        "-oServerAliveInterval=15".into(),
        "-oServerAliveCountMax=4".into(),
        "-oControlMaster=no".into(),
        "--".into(),
        alias.into(),
    ]
}

/// Darwin creates pipes and sets close-on-exec in separate steps. A program
/// started in between inherits them, and whoever reads the other end then waits
/// for that program too, or forever. Only creating pipes and starting programs
/// takes turns. All I/O and child work stay parallel.
pub(crate) fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// With as many programs, threads or open files as this person may have, the system starts no
/// other one. That is over as soon as one of them ends.
fn no_place(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    let files = matches!(error.raw_os_error(), Some(libc::EMFILE | libc::ENFILE));
    #[cfg(windows)]
    let files = false;
    files || error.kind() == std::io::ErrorKind::WouldBlock
}

/// How long to wait for that. A command that did not start is told of, but without its threads a
/// shift cannot go on.
const PLACE: Duration = Duration::from_secs(10);
const THREADS: Duration = Duration::from_secs(60);

fn when_there_is_a_place<T>(
    wait: Duration,
    mut start: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let began = Instant::now();
    loop {
        match start() {
            Err(error) if no_place(&error) && began.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(50));
            }
            said => return said,
        }
    }
}

pub(crate) fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    when_there_is_a_place(PLACE, || {
        let _turn = turn();
        command.spawn()
    })
}

/// What a thread shall do. A start that fails takes away what it was given, so each only gets a
/// way to it.
struct Work<F>(std::sync::Arc<Mutex<Option<F>>>);

impl<F> Work<F> {
    fn new(work: F) -> Self {
        Self(std::sync::Arc::new(Mutex::new(Some(work))))
    }

    fn again(&self) -> Self {
        Self(self.0.clone())
    }

    fn run<T>(self) -> T
    where
        F: FnOnce() -> T,
    {
        let work = self.0.lock().ok().and_then(|mut work| work.take());
        work.expect("work that no other thread did")()
    }
}

/// Do this beside the rest.
pub(crate) fn beside<'scope, 'env, T: Send + 'scope>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    work: impl FnOnce() -> T + Send + 'scope,
) -> std::thread::ScopedJoinHandle<'scope, T> {
    let work = Work::new(work);
    let started = when_there_is_a_place(THREADS, || {
        let work = work.again();
        std::thread::Builder::new().spawn_scoped(scope, move || work.run())
    });
    started.expect("the system starts no thread")
}

/// The same for what goes on without whoever starts it.
pub(crate) fn apart<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    let work = Work::new(work);
    let started = when_there_is_a_place(THREADS, || {
        let work = work.again();
        std::thread::Builder::new().spawn(move || work.run())
    });
    started.expect("the system starts no thread")
}

/// A program that did not start, so nobody did anything.
#[derive(Debug)]
pub(crate) struct NotStarted(String);

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a computer reaches the internet, where it does so only through a proxy or with
/// certificates of its own, as in many companies. The terminal of a person gives these to an
/// agent, and without them it reaches nobody. HTTP_PROXY is not among them: no provider is asked
/// without encryption, but a model on this computer is.
pub(crate) fn network() -> impl Iterator<Item = String> {
    let names = [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
        // What installs packages has names of its own for the same file.
        "PIP_CERT",
        "REQUESTS_CA_BUNDLE",
        "CURL_CA_BUNDLE",
        "GIT_SSL_CAINFO",
        "CARGO_HTTP_CAINFO",
        "NPM_CONFIG_CAFILE",
        "npm_config_cafile",
    ];
    let set = |name: &&str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    names.into_iter().filter(set).map(String::from)
}

/// A process that lives until Spool closes its input. The caller supervises it.
pub(crate) fn holder(argv: &[String], pass_env: &[String]) -> Result<Command> {
    command(argv, &crate::storage::temp(), pass_env)
}

/// Each names the settings folder of a tool, with the sign-in in it. A pool names one for a
/// second account of that tool.
const FOLDERS: [&str; 3] = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "GROK_HOME"];

/// The variable that says which account is meant, if it has no value here. Without it the tool
/// would take the first account.
pub(crate) fn unnamed_account(env: &[String], command: &[String]) -> Option<&'static str> {
    FOLDERS.iter().copied().find(|name| {
        let named = env.iter().any(|given| given == name);
        let given = command
            .iter()
            .any(|word| word.starts_with(&format!("{name}=")));
        named && !given && !crate::vault::has(name)
    })
}

/// The same for a worker on this computer.
pub(crate) fn unnamed_worker(r: &crate::spec::Resource) -> Option<&'static str> {
    r.host
        .is_none()
        .then(|| unnamed_account(&r.env, &r.command))
        .flatten()
}

/// What a person can do about that.
pub(crate) fn name_account(variable: &str) -> String {
    format!(
        "`{variable}` is not set where Spool runs, and without it this would be your first \
         account. Set it there, or put `env {variable}=FOLDER` in front of its command in pool.json"
    )
}

/// A probe shares the exact route with dispatch. No mission bytes are
/// accessible through this variant and its output limit is independent. A call
/// can keep the worker's steps in a file, and beside it the group that works
/// on it here, or the `ssh` of a call elsewhere, and hear which model it names.
/// It can also give the worker hands.
pub fn worker(
    r: &crate::spec::Resource,
    request: Option<(&[u8], u64)>,
    ear: Option<crate::trace::Ear>,
    hands: Option<String>,
) -> Result<Output> {
    if let Some(variable) = unnamed_worker(r) {
        anyhow::bail!(name_account(variable));
    }
    let mut argv = vec![];
    let mut env = r.env.clone();
    env.extend(network());
    if let Some(alias) = &r.host {
        argv = ssh(alias);
        let asks = ear.iter().flat_map(crate::trace::Ear::asks);
        argv.splice(1..1, asks.map(|name| format!("-oSendEnv={name}")));
        env = SSH_ENV.map(String::from).to_vec();
        argv.push(THERE.into());
    }
    argv.extend(crate::models::command(r));
    let (input, timeout_ms, limit) = match request {
        Some((input, timeout)) => (input, timeout, crate::spec::MAX),
        None => {
            ensure!(r.probe, "worker has no probe protocol");
            argv.push("--probe".into());
            // Elsewhere the way there takes time too, and a login can greet with a picture.
            match r.host {
                None => (&[][..], 5000, PROBE),
                Some(_) => (&[][..], 15_000, 64 * 1024),
            }
        }
    };
    let work = Folder::new()?;
    let mut command = command(&argv, work.path(), &env)?;
    if request.is_none() {
        // Some tools list their models in the same breath.
        command.env("SPOOL_MODELS", "1");
    }
    // Its own folder also holds its temporary files, so it needs no second one.
    work.lend(&mut command)?;
    // All it starts can tell that no person sits there.
    command.env(crate::inbox::WORKER, "1");
    if let Some(hands) = hands {
        command.env("SPOOL_APPS", hands);
    }
    let here = r.computer() == Some(crate::fleet::LOCAL);
    let answer = |mut out: Output| {
        if r.host.is_some() {
            out.stdout = after_greeting(out.stdout);
            out.success &= request.is_some() || out.stdout.len() <= PROBE;
        }
        out
    };
    let Some(mut ear) = ear else {
        let end = End {
            wish: None,
            again: false,
            here,
        };
        return watch(command, input, timeout_ms, limit, None, Some(end), None).map(answer);
    };
    let _call = crate::store::Call::begin();
    let (told, tells) = {
        let _turn = turn();
        std::io::pipe()?
    };
    command
        .envs(ear.asks().map(|name| (name, "1")))
        .stderr(tells);
    // Here the group is the agent. Elsewhere it is only this `ssh`.
    let note = Some(ear.path.with_extension(if here { "group" } else { "link" }));
    if let Some(folder) = note.as_ref().and_then(|note| note.parent()) {
        std::fs::create_dir_all(folder)?;
    }
    let end = End {
        wish: ear.wish.take(),
        again: ear.again,
        here,
    };
    // A disconnected worker elsewhere may still be working.
    let silence = ear
        .silence_ms
        .filter(|ms| here && *ms < timeout_ms)
        .map(|ms| {
            Look::Step(Silence {
                after: Duration::from_millis(ms),
                first: ear.first.clone(),
            })
        });
    let all_read = crate::trace::record(told, ear, crate::trace::secrets(r));
    let out = watch(
        command,
        input,
        timeout_ms,
        limit,
        note.as_deref(),
        Some(end),
        silence,
    );
    // Its last steps may still be in the pipe. A program it left behind can
    // hold the pipe open, so do not wait for long.
    let _ = all_read.recv_timeout(std::time::Duration::from_secs(1));
    out.map(answer)
}

/// Where Python finds the packages of the project in this copy of it. After
/// `pip install --editable`, it would else import them from the folder of the person, and test
/// what lies there.
pub(crate) fn own_python(dir: &Path) -> Option<(&'static str, std::ffi::OsString)> {
    let src = dir.join("src");
    let built = ["pyproject.toml", "setup.py", "setup.cfg"];
    if !built.iter().any(|name| dir.join(name).is_file()) {
        return None;
    }
    let inside: Vec<_> = std::fs::read_dir(&src).ok()?.flatten().collect();
    // A file there could have the name of a module of Python.
    let module = |item: &std::fs::DirEntry| item.path().extension().is_some_and(|e| e == "py");
    let package = |item: &std::fs::DirEntry| item.path().join("__init__.py").is_file();
    if inside.iter().any(module) || !inside.iter().any(package) {
        return None;
    }
    let more = std::env::var_os("PYTHONPATH").filter(|paths| !paths.is_empty());
    let more: Vec<_> = more.iter().flat_map(std::env::split_paths).collect();
    let paths = std::env::join_paths(std::iter::once(src).chain(more)).ok()?;
    Some(("PYTHONPATH", paths))
}

pub fn invoke(
    argv: &[String],
    cwd: &Path,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
    pass_env: &[String],
) -> Result<Output> {
    run(command(argv, cwd, pass_env)?, input, timeout_ms, limit)
}

/// Run a reader of usage. It may also say what models its tool lists.
pub(crate) fn reader(
    argv: &[String],
    cwd: &Path,
    timeout_ms: u64,
    limit: usize,
    pass_env: &[String],
) -> Result<Output> {
    let env: Vec<_> = pass_env.iter().cloned().chain(network()).collect();
    let mut command = command(argv, cwd, &env)?;
    command.env("SPOOL_MODELS", "1");
    run(command, &[], timeout_ms, limit)
}

/// Run a Swift program for a reader on a Mac. Without Apple's developer tools its
/// launcher opens a window that offers to install them, and some readers run on
/// a timer. So look for the tools first.
pub(crate) fn swift(
    args: &[&str],
    cwd: &Path,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
) -> Result<Output> {
    let run = |argv: &[&str], input, timeout_ms, limit| {
        let argv: Vec<_> = argv.iter().map(|s| (*s).to_owned()).collect();
        let env = ["HOME".into(), "DEVELOPER_DIR".into()];
        invoke(&argv, cwd, input, timeout_ms, limit, &env)
    };
    ensure!(
        developer_tools(),
        "Apple's developer tools are missing. Run xcode-select --install"
    );
    run(
        &[&["/usr/bin/swift"], args].concat(),
        input,
        timeout_ms,
        limit,
    )
}

/// Whether the programs in /usr/bin that belong to them do more than ask.
pub(crate) fn developer_tools() -> bool {
    let ask = [TOOLS.to_owned(), "--print-path".into()];
    let env = ["HOME".into(), "DEVELOPER_DIR".into()];
    invoke(&ask, &crate::storage::temp(), &[], 2_000, 4096, &env).is_ok_and(|out| out.success)
}

// Unit tests are a Mac without the tools.
const TOOLS: &str = if cfg!(test) {
    "/usr/bin/false"
} else {
    "/usr/bin/xcode-select"
};

/// Suppress repository discovery and machine-specific configuration in the
/// disposable trees used to generate and round-trip a verified patch.
pub fn invoke_git(
    argv: &[String],
    cwd: &Path,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
) -> Result<Output> {
    ensure!(argv.first().is_some_and(|s| s == "git"), "expected git");
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut cmd = command(argv, cwd, &[])?;
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_DIR", null);
    run(cmd, input, timeout_ms, limit)
}

pub(crate) fn git_null() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// Git for Windows cannot open the `\\?\` path that `canonicalize` returns.
/// The plain spelling names the same file.
pub(crate) fn for_git(path: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return std::path::PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return std::path::PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// Whether this repository is certainly this person's own, so that Git asks nothing. A
/// link can lead to somebody else's.
fn own(repo: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: it only says who runs this.
        let me = unsafe { libc::geteuid() };
        let mine = |path: &Path| {
            let meta = path.symlink_metadata();
            meta.is_ok_and(|meta| !meta.is_symlink() && meta.uid() == me)
        };
        let from = std::path::absolute(repo).unwrap_or_default();
        let Some(top) = from.ancestors().find(|dir| dir.join(".git").exists()) else {
            return false;
        };
        let git = top.join(".git");
        // In a linked worktree this is a file that names the folder with its data.
        let named = std::fs::read_to_string(&git).unwrap_or_default();
        let named = named.strip_prefix("gitdir: ");
        mine(top) && mine(&git) && named.is_none_or(|folder| mine(&top.join(folder.trim_end())))
    }
    #[cfg(windows)]
    {
        let _ = repo;
        false
    }
}

/// These say where a person's own settings for Git and those of the system are.
const CONFIGS: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

/// How this person reaches a server over SSH, by their own settings and not by those of the
/// repository. A key or an agent of its own can be the only way.
fn own_ssh(repo: &Path) -> Option<String> {
    let ask = [
        "git",
        "config",
        "-z",
        "--show-scope",
        "--get-all",
        "core.sshCommand",
    ];
    let git = command(
        &ask.map(String::from),
        &for_git(repo),
        &CONFIGS.map(String::from),
    )
    .ok()?;
    let told = run(git, &[], 10_000, 1 << 16).ok()?;
    let told = String::from_utf8(told.success.then_some(told.stdout)?).ok()?;
    let told: Vec<_> = told.split('\0').collect();
    let own = told.as_chunks::<2>().0.iter().rev();
    let mut own = own.filter(|[scope, _]| ["global", "system"].contains(scope));
    own.next().map(|[_, command]| (*command).to_owned())
}

/// How Git itself reaches a server by the person's own settings, as a file with nothing else in
/// it. In a company the proxy and the certificate can stand only there. Asked outside of every
/// repository, because one must not be able to name them.
pub(crate) fn git_network() -> &'static str {
    static SAID: OnceLock<String> = OnceLock::new();
    const WANTED: &str = r"^http\.(.*\.)?(proxy|proxyauthmethod|proxysslcainfo|sslcainfo|sslcapath|sslbackend|schannelusesslcainfo|schannelcheckrevoke)$";
    SAID.get_or_init(|| {
        let ask = ["git", "config", "-z", "--get-regexp", WANTED].map(String::from);
        let told = command(&ask, &crate::storage::temp(), &CONFIGS.map(String::from));
        let told = told.and_then(|mut git| {
            git.env("GIT_DIR", git_null());
            run(git, &[], 10_000, 1 << 16)
        });
        let told = told.ok().filter(|out| out.success);
        let told = told.and_then(|out| String::from_utf8(out.stdout).ok());
        let text = told.unwrap_or_default();
        let plain = |text: &str| text.replace('\\', r"\\").replace('"', r#"\""#);
        let rows = text.split_terminator('\0').filter_map(|row| {
            let (name, value) = row.split_once('\n')?;
            let (_, rest) = name.split_once('.')?;
            let (place, name) = match rest.rsplit_once('.') {
                Some((place, name)) => (format!("http \"{}\"", plain(place)), name),
                None => ("http".into(), rest),
            };
            let value = plain(value).replace('\n', r"\n");
            Some(format!("[{place}]\n{name} = \"{value}\"\n"))
        });
        rows.collect()
    })
}

/// Git reads no folder of somebody else unless its reader trusts it. Spool keeps the
/// person's settings out of Git, so it passes on this one. It asks outside of every
/// repository, because one must not be able to name itself.
fn trusted(repo: &Path) -> Vec<String> {
    if own(repo) {
        return vec![];
    }
    static LAST: Mutex<Option<(Instant, Vec<String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // Git takes longer to start than to answer. A shift hears of a new folder a minute
    // later.
    if let Some((at, flags)) = last.as_ref()
        && at.elapsed() < Duration::from_secs(60)
    {
        return flags.clone();
    }
    let ask = ["git", "config", "-z", "--type=path", "--get-all"].map(String::from);
    let ask = [&ask[..], &["safe.directory".into()]].concat();
    let told = command(&ask, &crate::storage::temp(), &CONFIGS.map(String::from));
    let told = told.and_then(|mut git| {
        git.env("GIT_DIR", git_null());
        run(git, &[], 10_000, 1 << 16)
    });
    let told = told.ok().filter(|out| out.success);
    let told = told.and_then(|out| String::from_utf8(out.stdout).ok());
    // An empty one takes back those before it, so the order counts.
    let folders = told.iter().flat_map(|told| told.split_terminator('\0'));
    let flags: Vec<_> = folders
        .flat_map(|folder| ["-c".into(), format!("safe.directory={folder}")])
        .collect();
    *last = Some((Instant::now(), flags.clone()));
    flags
}

/// Flags that keep a repository from starting a program of its own. Command
/// line `-c` wins over `.git/config`, including settings an include brings in.
/// Whoever uses them passes on `GUARD_ENV` too.
pub(crate) fn git_guard(repo: &Path, isolate: bool) -> Result<Vec<String>> {
    let mut args = git_defaults();
    if !isolate && let Some(ssh) = own_ssh(repo) {
        args.extend(["-c".into(), format!("core.sshCommand={ssh}")]);
    }
    args.extend(blanks(repo, isolate)?);
    Ok(args)
}

/// What stands in place of the programs that a repository names. With `-c` the first `=` ends
/// the name of a setting, and a repository may put one into a name. `--config-env` takes any
/// name, and its value from here. A Git before 2.31 does not know that flag and stops.
pub(crate) const GUARD_ENV: [(&str, &str); 3] = [
    ("SPOOL_GIT_NOTHING", ""),
    ("SPOOL_GIT_MERGE", MERGE),
    ("SPOOL_GIT_OFF", "false"),
];

/// Git's own way to merge a file. An empty driver would fail, and there is no word for this one.
const MERGE: &str = "git merge-file -q --marker-size=%L %A %O %B || exit 1";

/// Events whose hooks a project can name in its settings. Since Git 2.54 those
/// hooks live in config, so `core.hooksPath` does not turn them off.
const HOOKS: [&str; 24] = [
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-checkout",
    "post-merge",
    "pre-push",
    "pre-receive",
    "update",
    "proc-receive",
    "post-receive",
    "post-update",
    "reference-transaction",
    "push-to-checkout",
    "pre-auto-gc",
    "post-rewrite",
    "sendemail-validate",
    "post-index-change",
    "receive-report",
];

fn git_defaults() -> Vec<String> {
    let null = git_null();
    let mut args = vec![
        "-c".into(),
        format!("core.hooksPath={null}"),
        "-c".into(),
        "core.fsmonitor=false".into(),
        "-c".into(),
        "commit.gpgsign=false".into(),
        "-c".into(),
        "tag.gpgSign=false".into(),
        // To say who signed a commit, Git starts a program.
        "-c".into(),
        "log.showSignature=false".into(),
        "-c".into(),
        "merge.verifySignatures=false".into(),
        "-c".into(),
        "gc.auto=0".into(),
        "-c".into(),
        // A connection that is gone does not end by itself while Git waits for an answer.
        "core.sshCommand=ssh -oServerAliveInterval=15 -oServerAliveCountMax=4".into(),
        "-c".into(),
        "core.pager=cat".into(),
        "-c".into(),
        "core.editor=true".into(),
        "-c".into(),
        "sequence.editor=true".into(),
        "-c".into(),
        "protocol.ext.allow=never".into(),
    ];
    // Git before 2.55 ignores an unknown key. Later Git turns the event off.
    for event in HOOKS {
        args.extend(["-c".into(), format!("hook.{event}.enabled=false")]);
    }
    args
}

/// Blank every filter and merge driver the repository names. Git has no wildcard for
/// that, and they would run as the operator.
fn blanks(repo: &Path, isolate: bool) -> Result<Vec<String>> {
    let null = git_null();
    let repo = for_git(repo);
    // One that Git does not trust seems to have no filter.
    let mut argv = vec!["git".into()];
    argv.extend(trusted(&repo));
    argv.extend([
        "-c".into(),
        format!("core.hooksPath={null}"),
        "-c".into(),
        "core.fsmonitor=false".into(),
        "config".into(),
        "--name-only".into(),
        "--get-regexp".into(),
        "-z".into(),
        r"^(filter\..*\.(clean|smudge|process|required)|merge\..*\.driver|core\.alternaterefscommand|hook\..*\.(command|event|enabled))$"
            .into(),
    ]);
    let mut cmd = command(&argv, &repo, &[])?;
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if isolate {
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null);
    }
    let out = run(cmd, &[], 10_000, 1 << 16)?;
    let named = if out.success { &out.stdout[..] } else { &[] };
    let named = named
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty());
    let mut args = Vec::new();
    let mut hooks = std::collections::BTreeSet::new();
    for name in std::collections::BTreeSet::from_iter(named) {
        let name = std::str::from_utf8(name)
            .ok()
            .context("a filter in this project's Git settings has a name that is not UTF-8")?;
        // Git 2.54 can run a hook named here. Turning the event off needs Git 2.55.
        if let Some(rest) = name.strip_prefix("hook.")
            && let Some((friendly, key)) = rest.rsplit_once('.')
            && ["command", "event", "enabled"].contains(&key)
        {
            hooks.insert(friendly);
            continue;
        }
        let (key, value) = GUARD_ENV[usize::from(name.starts_with("merge."))];
        if name.contains('=') {
            args.push(format!("--config-env={name}={key}"));
        } else {
            args.extend(["-c".into(), format!("{name}={value}")]);
        }
    }
    for friendly in hooks {
        let name = format!("hook.{friendly}.enabled");
        if name.contains('=') {
            args.push(format!("--config-env={name}=SPOOL_GIT_OFF"));
        } else {
            args.extend(["-c".into(), format!("{name}=false")]);
        }
    }
    Ok(args)
}

/// The same for the repositories that lie in this one, such as submodules. To see whether
/// something changed in there, Git starts itself again, and then their own settings count.
pub(crate) fn guard_inner(repo: &Path, index: &Path) -> Result<Vec<String>> {
    let (mut args, mut seen) = (vec![], std::collections::BTreeSet::new());
    let mut left = vec![(repo.to_owned(), Some(index))];
    while let Some((at, index)) = left.pop() {
        let mut list = project_command(&at, &["ls-files", "--stage", "-z", "--full-name", ":/"])?;
        list.envs(index.map(|index| ("GIT_INDEX_FILE", for_git(index))));
        let list = run(list, &[], 120_000, 256 << 20)?;
        for row in list.stdout.split(|byte| *byte == 0) {
            let Some(row) = row.strip_prefix(b"160000 ") else {
                continue;
            };
            let name = std::str::from_utf8(row)
                .ok()
                .and_then(|row| row.split_once('\t'));
            let name = name.context("a repository in this one has a name that is not UTF-8")?;
            let inner = at.join(name.1);
            // A link leads Git nowhere, but could lead this in a circle.
            if inner.join(".git").exists() && seen.insert(inner.canonicalize()?) {
                args.extend(blanks(&inner, true)?);
                left.push((inner, None));
            }
        }
    }
    Ok(args)
}

/// Git has no setting against the programs that a project names to show a difference, only
/// these words behind the command.
fn plain<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut at = 0;
    while let Some(flag) = args.get(at).filter(|word| word.starts_with('-')) {
        at += if *flag == "-c" { 2 } else { 1 };
    }
    let words: &[&str] = match args.get(at) {
        Some(&("diff" | "diff-tree" | "diff-index" | "diff-files" | "log" | "show")) => {
            &["--no-ext-diff", "--no-textconv"]
        }
        Some(&"blame") => &["--no-textconv"],
        _ => return args.to_vec(),
    };
    [&args[..=at], words, &args[at + 1..]].concat()
}

/// Work in a real repository of the operator's, as Spool. Personal and system
/// settings, hooks, filters, signing and prompts stay out of it. Only what a partial clone
/// lacks comes from its remote, and without a program that the repository names.
pub(crate) fn project_command(repo: &Path, args: &[&str]) -> Result<Command> {
    let null = git_null();
    let repo = for_git(repo);
    let mut cmd = command(&["git".into()], &repo, &[])?;
    // These queries read refs or raw objects, never file contents through a
    // filter. In particular, cat-file with --filters is not a raw object read.
    let guard = match args {
        [
            "rev-parse" | "check-ref-format" | "symbolic-ref" | "show-ref" | "merge-base"
            | "ls-tree",
            ..,
        ]
        | ["ls-files", "--stage", ..]
        | ["cat-file", "-e" | "blob", _]
        | ["cat-file", "--batch" | "--batch-check"] => git_defaults(),
        _ => git_guard(&repo, true)?,
    };
    cmd.args(trusted(&repo)).args(guard);
    cmd.args(["-c", "credential.helper=", "-c", "core.askPass="]);
    // Unless somebody asks for a remote, Git only gets what a partial clone lacks. From a
    // folder it does so with a program that the repository can name.
    if !matches!(args, ["clone" | "fetch" | "push" | "ls-remote", ..]) {
        cmd.args(["-c", "protocol.file.allow=never"]);
    }
    cmd.args(plain(args))
        .envs(GUARD_ENV)
        .env("GIT_PROXY_COMMAND", "")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ATTR_NOSYSTEM", "1");
    for who in ["AUTHOR", "COMMITTER"] {
        cmd.env(format!("GIT_{who}_NAME"), "Spool")
            .env(format!("GIT_{who}_EMAIL"), "spool@localhost");
    }
    Ok(cmd)
}

pub(crate) fn project_git(
    repo: &Path,
    args: &[&str],
    input: &[u8],
    index: Option<&Path>,
) -> Result<Output> {
    let mut cmd = project_command(repo, args)?;
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", for_git(index));
    }
    // A list of files or commits is as long as the project is large or old.
    let most = match args.first() {
        Some(&("ls-files" | "ls-tree" | "rev-list")) => 256 << 20,
        _ => crate::spec::MAX,
    };
    run(cmd, input, 120_000, most).map_err(|error| match too_long(&error) {
        true => error.context(format!(
            "`git {}` says more than Spool reads",
            args[..args.len().min(3)].join(" ")
        )),
        false => error,
    })
}

/// Whether a command said more than its caller reads.
pub(crate) fn too_long(error: &anyhow::Error) -> bool {
    error.root_cause().to_string() == "command output exceeds limit"
}

pub(crate) fn command(argv: &[String], cwd: &Path, pass_env: &[String]) -> Result<Command> {
    let argv = &*crate::upkeep::older::own(argv);
    let argv = &*crate::kit::own(argv);
    let program = argv
        .first()
        .filter(|s| !s.is_empty())
        .context("empty command")?;
    // An empty or relative entry means the current folder, which can hold files
    // that a worker wrote.
    #[cfg(unix)]
    let path = std::env::var_os("PATH")
        .and_then(|path| {
            let dirs = std::env::split_paths(&path).filter(|d| d.is_absolute());
            std::env::join_paths(dirs).ok()
        })
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "/usr/bin:/bin".into());
    #[cfg(unix)]
    let mut command = Command::new(place(program, cwd, &path));
    // It still reads the name it was called by.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::arg0(&mut command, program);
    #[cfg(windows)]
    let mut command = Command::new(program);
    command
        .args(&argv[1..])
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.envs(crate::cores::given());
    #[cfg(unix)]
    command.env("PATH", path);
    #[cfg(windows)]
    for key in ["PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for key in pass_env {
        // Already set above, without the entries that mean the current folder.
        if key == "PATH" {
            continue;
        }
        // Reserved for the dedicated, pinned Slack bridge. A pool or a
        // worker cannot opt into receiving it, even on case-insensitive hosts.
        if key.eq_ignore_ascii_case("SPOOL_SLACK_TOKEN") {
            continue;
        }
        ensure!(
            !key.is_empty() && !key.contains(['=', '\0']),
            "invalid environment name"
        );
        let value = std::env::var_os(key);
        #[cfg(windows)]
        let value = if key.eq_ignore_ascii_case("HOME") {
            value.or_else(|| std::env::var_os("USERPROFILE"))
        } else {
            value
        };
        // The operator's pool named it, so a key kept in the vault will do. Without
        // one, an empty value stays, because to some programs it says something.
        let value = match value {
            Some(value) if crate::vault::real(&value) => Some(value),
            other => crate::vault::variable(key)
                .map(Into::into)
                .or(other.filter(|value| value.is_empty())),
        };
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command.envs(lent());
    Ok(command)
}

pub(crate) fn run(
    mut command: Command,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
) -> Result<Output> {
    ensure!(timeout_ms > 0, "command timeout must be positive");
    // Set here, so no caller can forget a pipe or let a program's own errors,
    // which may quote private input, reach a log.
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    supervise(command, input, timeout_ms, limit, None)
}

/// Like `run`, with the start of what the program said beside its answer. There can be a key in it.
pub(crate) fn heard(
    mut command: Command,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
) -> Result<(Output, String)> {
    let mut said = tempfile::tempfile()?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(said.try_clone()?);
    let out = supervise(command, input, timeout_ms, limit, None)?;
    let mut text = vec![];
    said.rewind()?;
    said.take(16 << 10).read_to_end(&mut text)?;
    Ok((out, String::from_utf8_lossy(&text).into_owned()))
}

/// Whether it had no answer when its time was up.
pub(crate) fn late(error: &anyhow::Error) -> bool {
    error.to_string() == "command timed out"
}

/// An adapter that comes through its own input, before what belongs there. Windows takes 32 KB
/// for a whole command line and Linux 128 KB for one argument, and an adapter can be longer.
pub(crate) struct Script {
    pub child: Command,
    text: String,
}

impl Script {
    pub fn new(script: &str) -> Result<Self> {
        let text = with_runtime(script);
        let load = format!("import sys;exec(sys.stdin.buffer.read({}))", text.len());
        let child = isolated_python(&load).context("Python 3.9 or later is required")?;
        Ok(Self { child, text })
    }

    pub fn run(self, input: &[u8], timeout_ms: u64, limit: usize) -> Result<Output> {
        let input = [self.text.as_bytes(), input].concat();
        run(self.child, &input, timeout_ms, limit)
    }
}

/// For the operator's own checks, whose output is theirs to read.
pub(crate) fn run_logged(
    mut command: Command,
    timeout_ms: u64,
    log: std::fs::File,
) -> Result<bool> {
    command
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log);
    Ok(supervise(command, &[], timeout_ms, 0, None)?.success)
}

/// The same for what ends with Spool, and sooner once nobody wants it any more.
pub(crate) fn run_wanted(
    mut command: Command,
    timeout_ms: u64,
    log: std::fs::File,
    over: &dyn Fn() -> bool,
) -> Result<bool> {
    command
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log);
    let run = || supervise(command, &[], timeout_ms, 0, Some(Look::Over(over)));
    Ok(ends_with_spool(run)?.success)
}

/// The same for what may take all memory there is. It has to end once all that it started takes
/// more than `most` bytes.
pub(crate) fn run_small(
    mut command: Command,
    timeout_ms: u64,
    log: std::fs::File,
    most: u64,
) -> Result<bool> {
    command
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log);
    Ok(supervise(command, &[], timeout_ms, 0, Some(Look::Memory(most)))?.success)
}

/// One of `spool check`. It has failed when it prints without end, or its log would fill
/// the disk before its time is up.
pub(crate) fn run_check(mut command: Command, timeout_ms: u64, log: std::fs::File) -> Result<bool> {
    command
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    Ok(supervise(command, &[], timeout_ms, 0, Some(Look::Log(log)))?.success)
}

fn supervise(
    mut command: Command,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
    look: Option<Look>,
) -> Result<Output> {
    // A disk without room for this folder must not stop what could make room.
    let folder = Folder::new().ok();
    if let Some(folder) = &folder {
        folder.lend(&mut command)?;
    }
    watch(command, input, timeout_ms, limit, None, None, look)
}

#[derive(Debug)]
pub(crate) struct Silent;

impl std::fmt::Display for Silent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worker showed no step")
    }
}

impl std::error::Error for Silent {}

/// What is looked at while a call works.
enum Look<'a> {
    /// Whether its agent has begun.
    Step(Silence),
    /// How long the log of a check is.
    Log(std::fs::File),
    /// Whether nobody wants it any more.
    Over(&'a dyn Fn() -> bool),
    /// How many bytes of memory all of it takes. Each system counts that in its own way.
    Memory(u64),
}

/// Also what any other command says that took more than half of all memory when nearly nothing was
/// left. An agent is none of these, because whoever asked it cannot tell what it runs.
pub(crate) const HUGE: &str = "it took too much memory";
pub(crate) const ENDLESS: &str = "it printed more than 100 MB";

impl Look<'_> {
    const MOST: u64 = 100_000_000;

    fn check(&self, elapsed: Duration, end: Option<&End>) -> Result<()> {
        match self {
            Self::Step(silence) => silence.check(elapsed, end),
            Self::Log(log) => {
                let long = log.metadata().is_ok_and(|log| log.len() > Self::MOST);
                ensure!(!long, ENDLESS);
                Ok(())
            }
            Self::Over(over) => {
                ensure!(!over(), "stopped");
                Ok(())
            }
            Self::Memory(_) => Ok(()),
        }
    }
}

struct Silence {
    after: Duration,
    first: crate::trace::FirstStep,
}

impl Silence {
    fn check(&self, elapsed: Duration, end: Option<&End>) -> Result<()> {
        if elapsed >= self.after && self.first.ms().is_none() && !end.is_some_and(End::wanted) {
            return Err(Silent.into());
        }
        Ok(())
    }
}

/// Somebody can want a call to end before its time.
struct End {
    /// The file that says so. It can come at any moment.
    wish: Option<PathBuf>,
    /// Whether another computer that shares this queue can make the call again.
    again: bool,
    /// Whether the worker itself runs on this computer. Windows ends it either way.
    #[cfg_attr(not(unix), allow(dead_code))]
    here: bool,
}

impl End {
    const TOLD: &'static str = "somebody ended this call";
    const EVERY: Duration = Duration::from_millis(500);
    /// A worker asks its agent first and then ends all that it started.
    #[cfg(unix)]
    const PATIENCE: Duration = Duration::from_secs(20);

    fn wanted(&self) -> bool {
        #[cfg(unix)]
        if unix::lingers() {
            return true;
        }
        self.again && crate::service::calls_over()
            || self.wish.as_ref().is_some_and(|wish| wish.exists())
    }
}

/// The caller has already lent the command a folder. `note` is the file that
/// says who works on it.
fn watch(
    command: Command,
    input: &[u8],
    timeout_ms: u64,
    limit: usize,
    note: Option<&Path>,
    end: Option<End>,
    look: Option<Look>,
) -> Result<Output> {
    let started = |id: u32| {
        // Without this note, whoever goes on after a crash only waits longer.
        if let Some(note) = note {
            #[cfg(unix)]
            let id = unix::mark(id);
            #[cfg(windows)]
            let id = id.to_string();
            let _ = std::fs::write(note, id);
        }
    };
    #[cfg(unix)]
    {
        unix::run(command, input, timeout_ms, limit, started, end, look)
    }
    #[cfg(windows)]
    {
        windows::run(command, input, timeout_ms, limit, started, end, look)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};

    /// No program here needs a second. A check on a full computer can wait far longer
    /// for its turn, and then a change would fail that has nothing to do with it.
    const PATIENT: u64 = 60_000;

    #[test]
    fn a_shorter_adapter_does_the_same() {
        let script = "# About it.\ndef add(rows):\n    total = 0\n\n    for row in rows:\n        \
            # Only these.\n        if row > 1:\n            total += (row +\n                      \
            0)\n    return total\n\nprint(add([1, 2, 3]), '#  kept    ')\n";
        let short = uncommented(script);
        assert!(short.len() * 4 < script.len() * 3, "{short}");
        let said = |script: &str| {
            let out = isolated_python(script).unwrap().output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(said(&short).trim_end(), "5 #  kept");
        assert_eq!(said(&short), said(script));
    }

    #[test]
    fn what_takes_too_much_memory_ends_with_all_that_it_started() {
        // What takes it is not the program that Spool started itself.
        let run = |script: &str, most: u64| {
            let mut sh = Command::new("sh");
            sh.args(["-c", "python3 -c \"$1\" & wait $!", "sh", script]);
            let log = std::fs::File::options().write(true).open("/dev/null");
            run_small(sh, PATIENT, log.unwrap(), most)
        };
        let began = Instant::now();
        let error = run("a = []\nwhile True: a.append(b'x' * 10**6)", 200 << 20);
        assert_eq!(error.unwrap_err().to_string(), HUGE);
        assert!(began.elapsed() < Duration::from_millis(PATIENT / 2));
        let small = "import time\na = b'x' * 10**7\ntime.sleep(0.5)";
        assert!(run(small, 200 << 20).unwrap());
        // It does count this one.
        assert!(run(small, 1 << 20).is_err());
    }

    #[test]
    fn a_command_has_to_leave_memory_only_when_that_is_short() {
        use std::{io::Read, os::unix::process::CommandExt};
        let script = "a = b'x' * 50_000_000; print('.', end='', flush=True); input()";
        let mut child = Command::new("python3")
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        let id = child.id() as i32;
        let [small, large] = [10 << 20, 1 << 30];
        assert!(unix::greedy(id, None, || true, small));
        assert!(!unix::greedy(id, None, || false, small));
        assert!(!unix::greedy(id, None, || true, large));
        // One with a limit of its own has no more, however much is left.
        assert!(unix::greedy(id, Some(small), || false, large));
        drop(child.stdin.take());
        child.wait().unwrap();
    }

    #[test]
    fn a_start_waits_for_a_place_and_every_other_error_is_told_at_once() {
        let full = || std::io::Error::from(std::io::ErrorKind::WouldBlock);
        let mut tries = 0;
        let started = when_there_is_a_place(PLACE, || {
            tries += 1;
            if tries < 3 { Err(full()) } else { Ok(tries) }
        });
        assert_eq!(started.unwrap(), 3);
        let never = when_there_is_a_place(Duration::from_millis(60), || Err::<(), _>(full()));
        assert_eq!(never.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        let mut tries = 0;
        let missing = when_there_is_a_place(PLACE, || {
            tries += 1;
            Err::<(), _>(std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        assert_eq!((missing.is_err(), tries), (true, 1));

        // A start that failed takes nothing along that the next one needs.
        let work = Work::new(|| "done");
        drop(work.again());
        assert_eq!(work.again().run(), "done");
        assert_eq!(apart(|| 1).join().unwrap(), 1);
        let two = std::thread::scope(|scope| beside(scope, || 2).join().unwrap());
        assert_eq!(two, 2);
    }

    fn run(script: &str, input: &[u8], timeout: u64, limit: usize) -> Result<Output> {
        invoke(
            &["/bin/sh".into(), "-c".into(), script.into()],
            Path::new("/"),
            input,
            timeout,
            limit,
            &[],
        )
    }

    #[test]
    fn a_command_whose_folder_is_gone_says_so() {
        let gone = Path::new("/no/such/spool-folder-for-a-test");
        let text = match invoke(
            &["/bin/sh".into(), "-c".into(), "true".into()],
            gone,
            b"",
            PATIENT,
            1024,
            &[],
        ) {
            Ok(_) => panic!("a missing folder cannot start the command"),
            Err(err) => format!("{err:#}"),
        };
        assert!(text.contains("folder") && text.contains("gone"), "{text}");
    }

    #[test]
    fn a_script_longer_than_an_argument_starts_and_still_gets_its_input() {
        let long = "# Windows takes 32 KB, and Linux 128 KB.\n".repeat(5_000);
        let text = format!("{long}import json, sys\nprint(sys.argv[1], json.load(sys.stdin))\n");
        let mut script = Script::new(&text).unwrap();
        script.child.arg("--all");
        let out = script.run("[\"ä\"]".as_bytes(), PATIENT, 1024).unwrap();
        assert!(out.success);
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "--all ['ä']\n");
    }

    /// Whoever starts a program has to take note of its end. In a container nobody may do so
    /// for one whose starter is gone, and then it stays in the list of processes for good.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_group_in_which_every_program_has_ended_is_over() {
        use std::{io::Read, os::unix::process::CommandExt};
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("call.group");
        // The first one ends at once and leaves another in its group.
        let mut first = Command::new("/bin/sh")
            .args(["-c", "sleep 60 >/dev/null & echo $!"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        std::fs::write(&note, first.id().to_string()).unwrap();
        let mut other = String::new();
        let told = first.stdout.take().unwrap().read_to_string(&mut other);
        told.unwrap();
        let other: i32 = other.trim().parse().unwrap();
        assert!(!ended(&note), "one of them still works");

        // SAFETY: the test started it, and nothing but this ends it.
        assert_eq!(unsafe { libc::kill(other, libc::SIGKILL) }, 0);
        let began = Instant::now();
        while !ended(&note) {
            assert!(began.elapsed() < Duration::from_millis(PATIENT / 6));
            std::thread::sleep(Duration::from_millis(10));
        }
        first.wait().unwrap();
        assert!(ended(&note));
    }

    /// The numbers of programs begin again when a computer or a container starts.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_group_with_the_number_of_an_older_one_is_another_one() {
        use std::os::unix::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("call.group");
        let mut sleep = Command::new("sleep");
        let mut sleep = sleep.arg("60").process_group(0).spawn().unwrap();
        // One that began at another time had this number, or nobody noted when it began.
        for (mark, gone) in [
            (format!("{} 1", sleep.id()), true),
            (sleep.id().to_string(), false),
        ] {
            std::fs::write(&note, mark).unwrap();
            assert_eq!(ended(&note), gone);
            end(&note);
            std::thread::sleep(Duration::from_millis(100));
            assert!(sleep.try_wait().unwrap().is_none(), "it ended another one");
        }

        std::fs::write(&note, unix::mark(sleep.id())).unwrap();
        assert!(!ended(&note), "it still works");
        end(&note);
        assert!(!sleep.wait().unwrap().success());
        assert!(ended(&note));
    }

    #[test]
    fn odd_replies_are_refused_or_read_as_they_are() {
        let reply = json!({
            "brief":"Fixed the é limit.","edits":{"src/a.rs":"fn a() {\n}\n","b":""},"tokens":12
        });
        crate::odd::each(vec![reply.to_string()], |raw| {
            let Some(reply) = object::<crate::spec::Reply>(raw) else {
                return false;
            };
            let mut plain: Value = serde_json::from_slice(raw).unwrap();
            assert_eq!(plain["tokens"].take().as_u64(), reply.tokens);
            plain.as_object_mut().unwrap().remove("tokens");
            assert_eq!(plain, json!({"brief":reply.brief,"edits":reply.edits}));
            true
        });
    }

    #[test]
    fn passes_literal_arguments_and_only_requested_environment() {
        let literal = "$(echo unexpected) *";
        let output = invoke(
            &["/usr/bin/printf".into(), "%s".into(), literal.into()],
            Path::new("/"),
            b"",
            PATIENT,
            128,
            &[],
        )
        .unwrap();
        assert_eq!(output.stdout, literal.as_bytes());
        let env = |pass: &[String]| {
            invoke(
                &["/usr/bin/env".into()],
                Path::new("/"),
                b"",
                PATIENT,
                16384,
                pass,
            )
            .unwrap()
            .stdout
        };
        let default = String::from_utf8(env(&[])).unwrap();
        let mut names: Vec<_> = default
            .lines()
            .map(|line| line.split_once('=').unwrap().0)
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["PATH", "TMPDIR"]);
        if std::env::var_os("HOME").is_some() {
            assert!(
                env(&["HOME".into()])
                    .split(|&b| b == b'\n')
                    .any(|v| v.starts_with(b"HOME="))
            );
        }
    }

    #[test]
    fn a_program_starts_without_a_copy_of_this_process() {
        use std::os::unix::fs::PermissionsExt;
        thread_local!(static COPIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        extern "C" fn copied() {
            COPIED.set(true);
        }
        // SAFETY: called before a fork, on the thread that forks.
        assert_eq!(unsafe { libc::pthread_atfork(Some(copied), None, None) }, 0);
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let script = folder.join("here");
        std::fs::write(&script, "#!/bin/sh\npwd\n").unwrap();
        std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let start = |argv: &[&str]| {
            let argv: Vec<_> = argv.iter().map(|&a| a.to_owned()).collect();
            let output = invoke(&argv, &folder, b"", PATIENT, 16384, &[]);
            output.map(|o| String::from_utf8(o.stdout).unwrap())
        };
        // Each runs in the right folder and is told the name it was called by.
        let here = folder.to_str().unwrap();
        for name in ["sh", "/bin/sh"] {
            let said = start(&[name, "-c", "echo $0; pwd"]).unwrap();
            assert_eq!(said, format!("{name}\n{here}\n"));
        }
        assert_eq!(start(&["./here"]).unwrap(), format!("{here}\n"));
        assert!(!COPIED.get());
        assert!(start(&["no-such-program"]).is_err());
    }

    #[test]
    fn no_reader_starts_swift_without_its_tools() {
        let dir = tempfile::tempdir().unwrap();
        let program =
            b"import Foundation\nFileManager.default.createFile(atPath: \"ran\", contents: nil)";
        let error = swift(&["-"], dir.path(), program, PATIENT, 0)
            .err()
            .unwrap();
        assert!(error.to_string().contains("xcode-select --install"));
        assert!(!dir.path().join("ran").exists());
        for reader in [
            include_str!("offers.rs"),
            include_str!("browser/access.rs"),
            include_str!("browser/native.rs"),
            include_str!("team/roster.rs"),
        ] {
            assert!(reader.contains("transport::swift(") && !reader.contains("/usr/bin/swift"));
        }
    }

    #[test]
    fn parallel_readers_get_eof_without_waiting_for_a_sibling_to_exit() {
        // Like the HTTP readers, each command must receive its complete
        // request before *any* command may finish. No wall-time assertion.
        const READERS: usize = 4;
        let script = r#"
            IFS= read -r body || exit 1
            [ "$body" = "$1" ] || exit 2
            if IFS= read -r extra; then exit 3; fi
            : > "$1.ready"
            while :; do
                set -- *.ready
                [ "$#" = "$count" ] && break
                sleep 0.01
            done
            printf done
        "#;
        for _ in 0..6 {
            let dir = tempfile::tempdir().unwrap();
            let start = std::sync::Barrier::new(READERS);
            std::thread::scope(|scope| {
                for id in 0..READERS {
                    let dir = dir.path();
                    let start = &start;
                    scope.spawn(move || {
                        let cmd = [
                            "/bin/sh".into(),
                            "-c".into(),
                            format!("count={READERS}\n{script}"),
                            "reader".into(),
                            id.to_string(),
                        ];
                        start.wait();
                        let out = invoke(&cmd, dir, format!("{id}\n").as_bytes(), PATIENT, 16, &[])
                            .unwrap();
                        assert!(out.success);
                        assert_eq!(out.stdout, b"done");
                    });
                }
            });
        }
    }

    #[test]
    fn interleaves_large_reads_and_writes() {
        let input = vec![b'x'; 1024 * 1024];
        let result = run(
            "dd if=/dev/zero bs=1024 count=128; cat",
            &input,
            PATIENT,
            1152 * 1024,
        )
        .unwrap();
        assert!(result.success);
        assert_eq!(result.code, Some(0));
        assert_eq!(result.stdout.len(), 1152 * 1024);
        assert!(result.stdout[128 * 1024..] == input);
    }

    #[test]
    fn a_program_that_crashed_is_told_from_one_that_somebody_stopped() {
        let ended = run("kill -KILL $$", &[], PATIENT, 2).unwrap();
        assert_eq!((ended.code, ended.signal), (None, Some(libc::SIGKILL)));
        assert_eq!(ended.crash(), None);
        let ended = |code, signal| Output {
            success: false,
            code,
            signal,
            stdout: vec![],
        };
        let by = ended(None, Some(libc::SIGSEGV));
        assert_eq!(by.crash(), Some("segmentation fault"));
        let around = ended(Some(128 + libc::SIGABRT), None);
        assert_eq!(around.crash(), Some("abort"));
        // Its own code, not a signal.
        assert_eq!(ended(Some(libc::SIGABRT), None).crash(), None);
    }

    #[test]
    fn verifier_can_ignore_input_and_report_a_nonzero_exit() {
        let result = run(
            "printf no; echo ignored >&2; exit 7",
            &vec![0; 1024 * 1024],
            PATIENT,
            2,
        )
        .unwrap();
        assert_eq!(result.code, Some(7));
        assert!(!result.success);
        assert_eq!(result.stdout, b"no");
    }

    #[test]
    fn errors_do_not_include_command_output() {
        let error = run("printf private; sleep 10", b"", PATIENT, 6)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "command output exceeds limit");
    }

    #[test]
    fn times_out_while_input_is_blocked() {
        let before = Instant::now();
        let error = run("sleep 60", &vec![0; 1024 * 1024], 100, 0)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "command timed out");
        assert!(before.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn terminates_background_descendants_holding_the_pipe() {
        let dir = tempfile::tempdir().unwrap();
        let result = invoke(
            &[
                "/bin/sh".into(),
                "-c".into(),
                "(sleep 1; touch leaked) & printf ok".into(),
            ],
            dir.path(),
            b"",
            PATIENT,
            2,
            &[],
        )
        .unwrap();
        assert!(result.success);
        assert_eq!(result.stdout, b"ok");
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!dir.path().join("leaked").exists());
    }

    /// Each program that a project can name for Git writes its name down when it starts.
    #[cfg(unix)]
    #[test]
    fn git_starts_no_program_of_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let made = Command::new("sh")
            .args([
                "-ec",
                r#"
                program() {
                    printf '#!/bin/sh\necho %s >> "%s/ran"\n' "$1" "$PWD" > "$1"
                    chmod +x "$1"
                }
                for one in gpg external command textconv driver uploadpack proxy; do program $one; done
                here=$PWD
                git init -q -b main project
                cd project
                echo '* diff=x merge=y=z' > .gitattributes
                printf '%s\n' 1 2 3 4 5 6 7 8 9 > file
                git add -A
                git commit -qm Start
                git switch -qc side
                printf '%s\n' 1 2 3 4 5 6 7 8 nine > file
                git commit -qam Side
                git switch -q main
                printf '%s\n' one 2 3 4 5 6 7 8 9 > file
                git commit -qam Main
                git cat-file commit HEAD > ../commit
                signed=$({
                    sed '/^$/,$d' ../commit
                    printf 'gpgsig -----BEGIN PGP SIGNATURE-----\n \n -----END PGP SIGNATURE-----\n'
                    sed -n '/^$/,$p' ../commit
                } | git hash-object -t commit -w --stdin)
                git reset -q --hard "$signed"
                git config gpg.program "$here/gpg"
                git config log.showSignature true
                git config tag.gpgSign true
                git config merge.verifySignatures true
                git config diff.external "$here/external"
                git config diff.x.command "$here/command"
                git config diff.x.textconv "$here/textconv"
                git config merge.y=z.driver "$here/driver"
                git config core.gitProxy "$here/proxy"
                git config core.repositoryFormatVersion 1
                git config extensions.partialClone origin
                git config remote.origin.promisor true
                git config remote.origin.uploadpack "$here/uploadpack"
                git config remote.origin.url "$here"
                "#,
            ])
            .current_dir(dir.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", git_null())
            .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_NAME"), "Op")))
            .envs(["AUTHOR", "COMMITTER"].map(|who| (format!("GIT_{who}_EMAIL"), "op@localhost")))
            .status()
            .unwrap();
        assert!(made.success());
        let git = |args: &[&str], input: &[u8]| {
            let done = project_git(&project, args, input, None).unwrap();
            let ran = std::fs::read_to_string(dir.path().join("ran"));
            assert!(ran.is_err(), "{args:?} started {}", ran.unwrap());
            done
        };
        let patch = git(&["diff", "--binary", "HEAD~1", "side"], b"").stdout;
        assert!(String::from_utf8_lossy(&patch).contains("+nine"));
        for args in [
            &["log", "-1", "--format=%B"][..],
            &["log", "-p"],
            &["show", "HEAD"],
            &["-c", "core.quotePath=false", "diff", "HEAD~1"],
            &["blame", "--porcelain", "file"],
            &["tag", "-a", "-m", "One", "one"],
            &["merge-tree", "--write-tree", "HEAD", "side"],
            &["revert", "--no-commit", "HEAD"],
            &["reset", "--hard", "HEAD"],
            &["apply", "--3way", "--index", "-"],
            &["reset", "--hard", "HEAD"],
            &["merge", "--no-commit", "--no-ff", "side"],
        ] {
            let input = if args[0] == "apply" { &patch[..] } else { b"" };
            assert!(git(args, input).success, "{args:?} failed");
        }
        let both = std::fs::read_to_string(project.join("file")).unwrap();
        assert_eq!(both, "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");

        // An object that is not here comes from its remote.
        let missing = "1234567890123456789012345678901234567890";
        assert!(!git(&["cat-file", "-e", missing], b"").success);
        let set = |name, value| git(&["config", name, value], b"").success;
        assert!(set("remote.origin.url", "git://localhost:1/project"));
        assert!(!git(&["cat-file", "-e", missing], b"").success);
    }

    /// Git 2.54 can run a hook named in config. The command line turns that off.
    #[cfg(unix)]
    #[test]
    fn git_starts_no_hook_named_in_config() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .current_dir(&project)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", git_null())
                    .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
                    .args(["-c", "commit.gpgsign=false"])
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(project.join("file"), "x").unwrap();
        git(&["add", "file"]);
        git(&["commit", "-qm", "Start"]);
        let hook = dir.path().join("hook");
        std::fs::write(&hook, "#!/bin/sh\necho HOOK >> ran\n").unwrap();
        let mut perms = std::fs::metadata(&hook).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&hook, perms).unwrap();
        git(&["config", "hook.pwn.command", hook.to_str().unwrap()]);
        git(&["config", "hook.pwn.event", "post-index-change"]);
        std::fs::write(project.join("file"), "y").unwrap();
        let cmd = project_command(&project, &["add", "--all"]).unwrap();
        let args: Vec<_> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.iter()
                .any(|arg| arg == "hook.post-index-change.enabled=false"),
            "{args:?}"
        );
        assert!(
            args.iter().any(|arg| arg == "hook.pwn.enabled=false"),
            "{args:?}"
        );
        assert!(
            project_git(&project, &["add", "--all"], b"", None)
                .unwrap()
                .success
        );
        assert!(!dir.path().join("ran").exists());
    }
}

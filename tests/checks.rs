//! `spool check` may skip a check only when that very check has passed on
//! those very files. It never touches the repository it reads.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

mod support;

struct Repo(tempfile::TempDir);

impl Repo {
    fn new(groups: Value, files: &[(&str, &str)]) -> Self {
        let plan = json!({"version":1,"groups":groups}).to_string();
        Self::plain(&[&[("checks.json", &*plan)], files].concat())
    }
    /// One without a plan.
    fn plain(files: &[(&str, &str)]) -> Self {
        let repo = Self(tempfile::tempdir().unwrap());
        for (name, text) in files {
            repo.write(name, text);
        }
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-qm", "Start"]);
        repo
    }
    fn root(&self) -> std::path::PathBuf {
        self.0.path().join("app")
    }
    fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.root())
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    }
    fn check_in(&self, dir: &Path, args: &[&str]) -> (bool, Value) {
        self.check_with(&[], dir, args)
    }
    fn check_with(&self, set: &[(&str, &str)], dir: &Path, args: &[&str]) -> (bool, Value) {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .arg("check")
            .args(args)
            .current_dir(dir)
            .envs(set.iter().copied())
            .env("PATH", self.path())
            .env("XDG_CACHE_HOME", self.0.path().join("cache"))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        let mut said: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{err}"));
        said["told"] = json!(err);
        (out.status.success(), said)
    }
    fn spool(&self, args: &[&str]) -> Command {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.arg("check").args(args).current_dir(self.root());
        spool.env("PATH", self.path());
        spool.env("XDG_CACHE_HOME", self.0.path().join("cache"));
        spool
    }
    fn check(&self, args: &[&str]) -> (bool, Value) {
        self.check_in(&self.root(), args)
    }
    fn path(&self) -> String {
        let path = std::env::var("PATH").unwrap();
        format!("{}:{path}", self.0.path().join("bin").display())
    }
    /// Stands in for a program that not every computer has.
    fn program(&self, name: &str, text: &str) {
        let at = self.0.path().join("bin").join(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, text).unwrap();
        fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    }
    /// Is there a copy of the project with what this check built?
    fn keeps(&self, id: &str) -> bool {
        let memory = fs::read_dir(self.0.path().join("cache/spool/checks")).unwrap();
        let built = memory.last().unwrap().unwrap().path().join("built");
        built.join(id).join("0").exists()
    }
    /// What a change to one file runs again.
    fn after(&self, name: &str, text: &str) -> Vec<String> {
        let was = fs::read_to_string(self.root().join(name)).unwrap_or_default();
        self.write(name, &format!("{was}{text}"));
        let (ok, said) = self.check(&["--list"]);
        assert!(ok, "{said}");
        let rows = said["run"].as_array().unwrap().iter();
        rows.map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    }
    fn start(&self, args: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .arg("check")
            .args(args)
            .current_dir(self.root())
            .env("PATH", self.path())
            .env("XDG_CACHE_HOME", self.0.path().join("cache"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }
    fn hold(&self) -> String {
        format!(
            "echo $$ > '{0}/leader.pid'\nsleep 60 &\necho $! > '{0}/child.pid'\ntest -e '{0}/go' && exit 0\nwait\n",
            self.0.path().display()
        )
    }
    fn memory(&self) -> std::path::PathBuf {
        fs::read_dir(self.0.path().join("cache/spool/checks"))
            .unwrap()
            .last()
            .unwrap()
            .unwrap()
            .path()
    }
}

fn pid(path: &Path) -> i32 {
    let began = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        // In a sandbox a Mac looks for make anew, and that alone can take ten seconds.
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "missing {}",
            path.display()
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn stop(child: &mut Child, signal: i32) {
    // SAFETY: no pointer, and the child is not reaped yet.
    unsafe { libc::kill(child.id() as i32, signal) };
}

fn ended(child: &mut Child) -> i32 {
    let began = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap_or(1);
        }
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "Spool is still running"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn gone(leader: i32, child: i32) {
    let began = Instant::now();
    while (alive(leader) || alive(child)) && began.elapsed() < Duration::from_secs(2) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive(leader) && !alive(child), "a check is still running");
}

fn each() -> Value {
    json!([{"id":"t","each":"test_{name}.sh","run":["sh","test_{name}.sh"],"needs":["*.sh","data/**"]}])
}
const FILES: &[(&str, &str)] = &[
    ("one.sh", "echo 1\n"),
    ("two.sh", "echo 2\n"),
    ("test_one.sh", "test \"$(sh one.sh)\" = 1\n"),
    ("test_two.sh", "test \"$(sh two.sh)\" = 2\n"),
];

#[test]
fn without_a_plan_it_says_how_to_get_one() {
    let repo = Repo::plain(FILES);
    for (args, how) in [
        (&["check"][..], "Write one with `spool check --write`"),
        (&["check", "--commit", "HEAD"][..], "`, then commit it"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(repo.root())
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains(how), "{said}");
    }
}

#[test]
fn only_what_a_change_touches_runs_again() {
    let repo = Repo::new(each(), FILES);
    let (ok, first) = repo.check(&[]);
    assert!(ok, "{first}");
    assert_eq!((&first["ran"], &first["known"]), (&json!(2), &json!(0)));
    let (_, again) = repo.check(&[]);
    assert_eq!((&again["ran"], &again["known"]), (&json!(0), &json!(2)));

    // Not committed, not even added. It counts all the same.
    repo.write("one.sh", "echo 1 # quicker\n");
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"t/one","files":2}]));
    let (ok, third) = repo.check(&[]);
    assert!(ok);
    assert_eq!((&third["ran"], &third["known"]), (&json!(1), &json!(1)));

    // Going back to a version that passed needs no new run.
    repo.write("one.sh", "echo 1\n");
    assert_eq!(repo.check(&[]).1["ran"], 0);
    assert_eq!(repo.check(&["--all"]).1["ran"], 2);

    // Another worktree knows what this one learned.
    let other = repo.0.path().join("other");
    repo.git(&["worktree", "add", "-q", other.to_str().unwrap()]);
    let (_, there) = repo.check_in(&other, &[]);
    assert_eq!((&there["ran"], &there["known"]), (&json!(0), &json!(2)));
}

#[test]
fn files_that_groups_share_are_read_once() {
    let mut groups = each();
    let mut other = groups[0].clone();
    other["id"] = json!("u");
    groups.as_array_mut().unwrap().push(other);
    let repo = Repo::new(groups, FILES);
    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let git = String::from_utf8(git.stdout).unwrap();
    let calls = repo.0.path().join("calls");
    let text = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
        calls.display(),
        git.trim()
    );
    repo.program("git", &text);
    let (ok, list) = repo.check(&["--list"]);
    assert!(ok, "{list}");
    assert_eq!(list["run"].as_array().unwrap().len(), 4);
    // The plan, and then the scripts of both groups.
    let calls = fs::read_to_string(&calls).unwrap();
    let reads = calls.lines().filter(|l| l.contains("cat-file")).count();
    assert_eq!(reads, 2, "{calls}");
}

#[test]
fn committed_checks_need_no_filter_lookup_but_staging_does() {
    let repo = Repo::new(each(), FILES);
    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let git = String::from_utf8(git.stdout).unwrap();
    let calls = repo.0.path().join("calls");
    repo.program(
        "git",
        &format!(
            "#!/bin/sh\ncase \" $* \" in *' config --name-only --get-regexp '*) echo lookup >> '{}' ;; esac\nexec '{}' \"$@\"\n",
            calls.display(),
            git.trim()
        ),
    );
    fs::write(&calls, "").unwrap();
    let (ok, list) = repo.check(&["--jobs", "1", "--list", "--commit", "HEAD"]);
    assert!(ok, "{list}");
    assert_eq!(list["run"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(&calls).unwrap(), "");

    let (ok, list) = repo.check(&["--jobs", "1", "--list"]);
    assert!(ok, "{list}");
    assert_eq!(list["run"].as_array().unwrap().len(), 2);
    assert!(fs::read_to_string(&calls).unwrap().lines().count() > 0);
}

#[test]
fn a_file_that_goes_away_while_git_looks_stops_no_check() {
    let repo = Repo::new(each(), FILES);
    let git = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let git = String::from_utf8(git.stdout).unwrap();
    let seen = repo.0.path().join("seen");
    // Git ends like this when what it just listed is not there any more.
    repo.program(
        "git",
        &format!(
            "#!/bin/sh\ncase \" $* \" in *' add '*) test -e '{0}' || {{ echo 'fatal: unable to stat' >&2; touch '{0}'; exit 128; }} ;; esac\nexec '{1}' \"$@\"\n",
            seen.display(),
            git.trim()
        ),
    );
    let (ok, list) = repo.check(&["--list"]);
    assert!(ok && seen.exists(), "{list}");
    assert_eq!(list["run"].as_array().unwrap().len(), 2);
}

/// What is said when nothing could be checked.
fn refusal(repo: &Repo, args: &[&str]) -> String {
    let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
    spool.arg("check").args(args).current_dir(repo.root());
    spool.env("XDG_CACHE_HOME", repo.0.path().join("cache"));
    let out = spool.output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    String::from_utf8(out.stderr).unwrap()
}

#[test]
fn what_git_cannot_take_is_named() {
    let repo = Repo::new(each(), FILES);
    let refused = |args: &[&str]| refusal(&repo, args);
    assert!(refused(&["--since", "no-such-branch"]).contains("no-such-branch"));
    // Somebody began something there and committed nothing.
    fs::create_dir(repo.root().join("scratch")).unwrap();
    repo.git(&["-C", "scratch", "init", "-q"]);
    let said = refused(&[]);
    assert!(
        said.contains("git add failed: 'scratch/' does not"),
        "{said}"
    );
    fs::remove_dir_all(repo.root().join("scratch")).unwrap();
    // A Mac has no such names. None of these checks gets this one.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"caf\xe9.zip");
        fs::write(repo.root().join(name), "").unwrap();
        let (ok, said) = repo.check(&[]);
        assert!(ok, "{said}");
    }
}

#[test]
fn a_new_commit_of_a_submodule_counts_and_its_files_are_said_to_be_missing() {
    let run = json!(["sh", "-c", "ls *.txt"]);
    let repo = Repo::new(
        json!([{"id":"all","run":run,"needs":["**"]},{"id":"own","run":run,"needs":["*.txt"]}]),
        &[("a.txt", "")],
    );
    let lib = Repo::plain(&[("b.txt", "")]);
    let from = lib.root().display().to_string();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "--quiet",
        "add",
    ];
    repo.git(&[&add[..], &[&from, "deep/lib"]].concat());
    // A clone that nobody declared is none, and nothing that happens in it counts.
    repo.git(&["clone", "-q", &from, "clone"]);
    let runs = || {
        let (ok, said) = repo.check(&[]);
        assert!(ok, "{said}");
        let told = said["told"].as_str().unwrap().to_owned();
        (said["ran"].as_u64().unwrap(), told)
    };
    let (ran, told) = runs();
    assert!(
        ran == 2 && told.contains("its commit counts: deep/lib\n"),
        "{told}"
    );
    assert_eq!(runs(), (0, String::new()));
    let commit = |at: &str| {
        fs::write(repo.root().join(at).join("b.txt"), "1\n").unwrap();
        repo.git(&["-C", at, "commit", "-qam", "New"]);
    };
    commit("clone");
    assert_eq!(runs().0, 0);
    commit("deep/lib");
    assert_eq!(runs().0, 1);
    let only = json!({"version":1,"groups":[{"id":"lib","run":run,"needs":["deep/lib/**"]}]});
    repo.write("checks.json", &only.to_string());
    let (_, said) = repo.check(&[]);
    let why = said["failed"][0]["end"].as_str().unwrap();
    assert!(why.contains("no file matches `needs` in lib"), "{said}");
}

#[test]
fn what_git_keeps_in_another_form_is_checked_as_it_lies_in_the_folder() {
    let repo = Repo::new(
        json!([{"id":"t","run":["grep","-q","real","a.png"],"needs":["a.png"]}]),
        &[(".gitattributes", "*.png filter=big\n")],
    );
    // As Git LFS does it: Git has a note, and the folder what it stands for.
    let clean = "filter.big.clean=cat > /dev/null; echo a note";
    let git = |args: &[&str]| repo.git(&[&["-c", clean], args].concat());
    repo.write("a.png", "a real picture\n");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "Picture"]);
    assert_eq!(git(&["show", "HEAD:a.png"]), "a note\n");
    // Once Git has looked, it says that nothing changed, and gives its note.
    thread::sleep(Duration::from_millis(1100));
    let touch = fs::File::options()
        .write(true)
        .open(repo.root().join("a.png"));
    touch
        .unwrap()
        .set_modified(std::time::SystemTime::now())
        .unwrap();
    thread::sleep(Duration::from_millis(1100));
    assert_eq!(git(&["status", "--short"]), "");
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 1, "{said}");
    assert_eq!(repo.check(&["--since", "HEAD"]).1["same"], 1);
    assert_eq!(git(&["status", "--short"]), "");

    repo.write("a.png", "another one\n");
    assert_eq!(repo.check(&["--since", "HEAD", "--list"]).1["same"], 0);
    assert!(!repo.check(&[]).0);
}

#[test]
fn a_file_with_line_ends_or_an_encoding_of_its_own_is_checked_as_it_lies_there() {
    let run = json!([
        "python3",
        "-c",
        "assert open('run.bat', 'rb').read() == b'echo hi\\r\\n'\n\
         assert open('app.strings', 'rb').read() == 'hallo\\n'.encode('utf-16-le')\n\
         assert b'$Id: ' in open('version', 'rb').read()"
    ]);
    let repo = Repo::new(
        json!([{"id":"t","run":run,"needs":["run.bat","app.strings","version"]}]),
        &[(
            ".gitattributes",
            "*.bat text eol=crlf\n*.strings text working-tree-encoding=UTF-16LE\nversion ident\n",
        )],
    );
    repo.write("run.bat", "echo hi\r\n");
    repo.write("app.strings", "h\0a\0l\0l\0o\0\n\0");
    repo.write("version", "$Id$\n");
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-qm", "Three of a kind"]);
    assert_eq!(repo.git(&["show", "HEAD:run.bat"]), "echo hi\n");
    fs::remove_file(repo.root().join("version")).unwrap();
    repo.git(&["checkout", "--", "version"]);

    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 1, "{said}");
    // The same files of the commit need no second run, also where none of them lies there.
    for name in ["run.bat", "app.strings", "version"] {
        fs::remove_file(repo.root().join(name)).unwrap();
    }
    let (ok, said) = repo.check(&["--commit", "HEAD"]);
    assert!(ok && said["known"] == 1, "{said}");
}

#[test]
fn a_commit_is_checked_with_what_git_lfs_has_for_it() {
    // The name that Git LFS has for "a real picture".
    let name = "175359bd0398bb9d16f917ccf0821d644ff97c836d6a7d5697dd4da46e136650";
    let note = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{name}\nsize 15\n");
    let repo = Repo::new(
        json!([{"id":"t","run":["grep","-q","real","a.png"],"needs":["a.png"]}]),
        &[
            (
                ".gitattributes",
                "*.png filter=lfs diff=lfs merge=lfs -text\n",
            ),
            ("a.png", &note),
        ],
    );
    let head = ["--commit", "HEAD"];
    let (ok, said) = repo.check(&head);
    assert!(!ok && said["ran"] == 1, "{said}");
    let place = format!(".git/lfs/objects/{}/{}/{name}", &name[..2], &name[2..4]);
    let place = repo.root().join(place);
    fs::create_dir_all(place.parent().unwrap()).unwrap();
    fs::write(place, "a real picture\n").unwrap();
    let (ok, said) = repo.check(&head);
    assert!(ok && said["ran"] == 1, "{said}");
    // The project keeps what Git has.
    assert_eq!(repo.git(&["show", "HEAD:a.png"]), note);
}

#[test]
#[cfg(unix)]
fn a_check_imports_the_packages_of_the_copy_that_it_gets() {
    let elsewhere = tempfile::tempdir().unwrap();
    let old = elsewhere.path().join("own");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("__init__.py"), "says = 'old'\n").unwrap();
    // As after `pip install --editable` of another folder.
    let site = format!("import sys; sys.path.append({:?}); ", elsewhere.path());
    let test = site + "import own; assert own.says == 'new', own.__file__";
    let repo = Repo::new(
        json!([{"id":"t","run":["python3","-c",test],"needs":["**"]}]),
        &[
            ("pyproject.toml", "[project]\nname = \"own\"\n"),
            ("src/own/__init__.py", "says = 'new'\n"),
        ],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
}

#[test]
fn agents_in_several_worktrees_can_begin_at_the_same_moment() {
    let repo = Repo::new(each(), FILES);
    let other = repo.0.path().join("other");
    repo.git(&["worktree", "add", "-q", other.to_str().unwrap()]);
    // Each sees its own files, and none waits for a lock that another one left.
    fs::copy(repo.root().join("one.sh"), other.join("test_three.sh")).unwrap();
    assert!(repo.check(&["--list"]).0);
    fs::write(repo.memory().join("index.lock"), "").unwrap();
    let look = |dir, tests| {
        let (ok, list) = repo.check_in(dir, &["--list"]);
        assert!(ok, "{list}");
        assert_eq!(list["run"].as_array().map(Vec::len), Some(tests), "{list}");
    };
    let root = repo.root();
    thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| look(&root, 2));
            scope.spawn(|| look(&other, 3));
        }
    });
}

/// One group that sees every file. A pass counts for the commit only if that has the very
/// same ones.
fn every() -> Value {
    json!([{"id":"all","run":["true"],"needs":["**"]}])
}

impl Repo {
    fn as_committed(&self, dir: &Path) {
        let (ok, now) = self.check_in(dir, &[]);
        assert!(ok, "{now}");
        let (_, then) = self.check_in(dir, &["--commit", "HEAD", "--list"]);
        assert_eq!(then["run"], json!([]), "{now}");
    }
}

#[test]
fn it_sees_the_files_that_the_project_has_whatever_ignores_them() {
    let repo = Repo::new(every(), &[(".gitignore", "test_build*\n"), ("a", "1\n")]);
    let root = repo.root();
    repo.write("tests/test_build.py", "1\n");
    repo.write("test_build.log", "1\n");
    repo.git(&["add", "-f", "tests/test_build.py"]);
    repo.git(&["commit", "-qm", "Add a test"]);
    repo.as_committed(&root);

    // New, and it counts until it is ignored.
    repo.write("notes", "1\n");
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"all","files":5}]));
    repo.write(".gitignore", "test_build*\nnotes\na\n");
    repo.git(&["commit", "-qam", "Ignore them"]);
    repo.as_committed(&root);

    // Another worktree has a file under that name, and does not ignore it.
    let other = repo.0.path().join("other");
    repo.git(&["worktree", "add", "-q", other.to_str().unwrap()]);
    fs::write(other.join("notes"), "2\n").unwrap();
    fs::write(other.join(".gitignore"), "").unwrap();
    let (_, list) = repo.check_in(&other, &["--list"]);
    assert_eq!(list["run"], json!([{"id":"all","files":5}]));
    repo.as_committed(&root);

    // Taken out of the project, and still in the folder.
    repo.git(&["rm", "-q", "--cached", "a"]);
    repo.git(&["commit", "-qm", "Remove one"]);
    repo.as_committed(&root);
}

#[test]
fn it_sees_what_a_sparse_checkout_left_out() {
    let repo = Repo::new(every(), &[("a/one", "1\n"), ("b/two", "2\n")]);
    repo.git(&["sparse-checkout", "set", "--cone", "a"]);
    assert!(!repo.root().join("b").exists());
    repo.as_committed(&repo.root());
    // A new one beside those that are not there.
    repo.write("b/three", "3\n");
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"all","files":4}]));
}

#[test]
fn what_a_person_ignores_everywhere_is_not_read() {
    let repo = Repo::new(every(), &[("a", "1\n")]);
    let home = repo.0.path().join("home");
    fs::create_dir_all(home.join(".config/git")).unwrap();
    let secret = "SECRET=1\n";
    repo.write(".env", secret);
    let id = repo.git(&["hash-object", ".env"]);
    let count = |config: &str, ignore: (&str, &str)| {
        fs::write(home.join(".gitconfig"), config).unwrap();
        fs::write(home.join(ignore.0), ignore.1).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["check", "--list"])
            .current_dir(repo.root())
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        said["run"][0]["files"].as_u64().unwrap()
    };
    let named = "[core]\n\texcludesFile = ~/mine\n";
    assert_eq!(count("", (".config/git/ignore", ".env\n")), 2);
    assert_eq!(count(named, ("mine", ".env\n")), 2);
    let kept = repo.memory().join("objects").join(&id[..2]);
    assert!(!kept.join(id[2..].trim()).exists());
    // The setting takes the place of the usual file.
    assert_eq!(count(named, ("mine", "")), 3);
}

#[test]
fn it_only_reads_the_index_of_the_project() {
    let repo = Repo::new(every(), &[("a", "1\n"), ("b", "1\n")]);
    // Git tells by the second whether a file is newer. A change within the same one
    // shows only because the index is no newer either.
    repo.git(&["config", "core.trustctime", "false"]);
    let at = std::time::SystemTime::now() - Duration::from_secs(60);
    let index = repo.root().join(".git/index");
    let set = |path: &Path| {
        let file = fs::File::options().append(true).open(path).unwrap();
        file.set_modified(at).unwrap();
    };
    set(&repo.root().join("a"));
    repo.git(&["add", "-A"]);
    repo.check(&[]);
    repo.write("a", "2\n");
    set(&repo.root().join("a"));
    set(&index);
    repo.write("c", "1\n");
    let before = fs::read(&index).unwrap();
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"all","files":4}]));
    fs::remove_file(repo.root().join("c")).unwrap();
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"all","files":3}]));
    assert_eq!(fs::read(&index).unwrap(), before);
    assert_eq!(fs::metadata(&index).unwrap().modified().unwrap(), at);
}

#[test]
fn a_pass_with_one_command_counts_for_no_other() {
    let group = |id, word| json!({"id":id,"run":["echo",word],"needs":["a"]});
    let repo = Repo::new(json!([group("one", "x"), group("two", "y")]), &[("a", "")]);
    assert!(repo.check(&["--only", "one"]).0);
    let (_, list) = repo.check(&["--list"]);
    assert_eq!(list["run"], json!([{"id":"two","files":1}]));
}

#[test]
fn a_failure_is_shown_and_never_remembered_and_nothing_is_left_behind() {
    let repo = Repo::new(each(), FILES);
    repo.write("two.sh", "echo oops; echo why >&2\n");
    repo.write("test_two.sh", "sh two.sh\ntest \"$(sh two.sh)\" = 2\n");
    repo.write("notes.txt", "private\n");
    let before = repo.git(&["status", "--porcelain"]);
    let objects = |repo: &Repo| repo.git(&["count-objects"]);
    let stored = objects(&repo);
    for _ in 0..2 {
        let (ok, said) = repo.check(&[]);
        assert!(!ok);
        assert_eq!(said["status"], "failed");
        assert_eq!(said["failed"][0]["id"], "t/two");
        let end = said["failed"][0]["end"].as_str().unwrap();
        assert!(end.contains("oops") && end.contains("why"), "{end}");
    }
    assert_eq!(repo.git(&["status", "--porcelain"]), before);
    assert_eq!(objects(&repo), stored);
}

#[test]
fn a_failure_takes_back_what_passed_before() {
    let repo = Repo::new(
        json!([{"id":"one","run":["sh","one.sh"],"needs":["*.sh"]}]),
        &[],
    );
    // What can change without a new file or tool, such as a package of Python.
    let outside = repo.0.path().join("outside");
    fs::write(&outside, "good").unwrap();
    repo.write(
        "one.sh",
        &format!(
            "at='{}'\ncase $(cat \"$at\") in good) ;; soon) echo good > \"$at\"; false ;; *) false ;; esac\n",
            outside.display()
        ),
    );
    assert!(repo.check(&[]).0);
    assert_eq!(repo.check(&[]).1["known"], 1);
    fs::write(&outside, "bad").unwrap();
    assert!(!repo.check(&["--all"]).0);
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");

    // One that passed only the second time has to be earned again too.
    fs::write(&outside, "good").unwrap();
    assert!(repo.check(&[]).0);
    fs::write(&outside, "soon").unwrap();
    let (ok, said) = repo.check(&["--all"]);
    assert!(ok && said["unsteady"][0]["id"] == "one", "{said}");
    assert_eq!(repo.check(&[]).1["known"], 0);
}

#[test]
fn a_pass_counts_for_the_values_it_had_and_none_is_written_down() {
    let repo = Repo::new(
        json!([{"id":"one","run":["sh","-c","test \"$MODE\" != fast-1234"],"needs":["a"],
            "env":["MODE","CACHE","https_proxy"]}]),
        &[("a", "")],
    );
    let with = |set: &[(&str, &str)]| repo.check_with(set, &repo.root(), &[]);
    let known = |set: &[(&str, &str)]| with(set).1["known"] == 1;
    assert!(with(&[("MODE", "slow-1234")]).0);
    assert!(known(&[("MODE", "slow-1234")]));
    assert!(!with(&[("MODE", "fast-1234")]).0);
    assert!(!known(&[]));
    // Where this computer keeps something, and how it reaches the network, differ
    // everywhere.
    assert!(!known(&[("CACHE", "/one/cache")]));
    let other = [
        ("CACHE", "/two/cache"),
        ("https_proxy", "http://localhost:1"),
    ];
    assert!(known(&other));
    let held = Command::new("grep")
        .args(["-r", "-e", "slow-1234", "-e", "/cache"])
        .arg(repo.memory())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&held.stdout), "");
}

#[test]
fn a_build_that_stays_is_made_again_for_another_value() {
    let build = "mkdir -p out && echo $MODE > out/mode";
    let repo = Repo::new(
        json!([{"id":"one","run":["sh","-c","test $(cat out/mode) = \"$MODE\""],"needs":["a"],
            "first":["sh","-c",build],"first_needs":["a"],"keep":["out"],"env":["MODE"]}]),
        &[("a", "")],
    );
    for mode in ["one", "two"] {
        let (ok, said) = repo.check_with(&[("MODE", mode)], &repo.root(), &["--all"]);
        assert!(ok && said["unsteady"] == json!([]), "{said}");
    }
}

#[test]
fn a_tool_can_say_its_version_beside_its_output() {
    let repo = Repo::new(
        json!([{"id":"one","run":["true"],"needs":["checks.json"]}]),
        &[],
    );
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    let plan = plan.replacen('{', r#"{"tools":[["compiler","-version"]],"#, 1);
    repo.write("checks.json", &plan);
    let install =
        |n: u8| repo.program("compiler", &format!("#!/bin/sh\necho 'compiler {n}' >&2\n"));
    install(1);
    assert!(repo.check(&[]).0);
    assert_eq!(repo.check(&[]).1["known"], 1);
    install(2);
    assert_eq!(repo.check(&[]).1["known"], 0);
}

#[test]
fn a_pass_counts_for_the_version_that_the_check_ran_with() {
    // As rustup, pyenv and nvm do: the version of the folder or one above it, otherwise
    // the usual one.
    let tool = "#!/bin/sh\nat=$PWD; here=$(dirname \"$0\")/..\n\
        while [ ! -e \"$at/.version\" ] && [ \"$at\" != / ]; do at=$(dirname \"$at\"); done\n\
        v=$(cat \"$at/.version\" 2>/dev/null || cat \"$here/usual\")\n\
        [ \"$1\" = --version ] && echo tool $v || test $v != 3\n";
    let plan = |needs: Value| {
        json!({"version":1,"tools":[["tool","--version"],["sh","deep/version"]],
            "groups":[{"id":"t","run":["tool"],"needs":needs}]})
        .to_string()
    };
    let repo = Repo::plain(&[
        ("checks.json", &*plan(json!(["a"]))),
        ("a", ""),
        (".version", "2\n"),
        ("deep/version", "echo 1\n"),
    ]);
    repo.program("tool", tool);
    let usual = |v: &str| fs::write(repo.0.path().join("usual"), v).unwrap();
    usual("1");
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    let told = said["told"].as_str().unwrap();
    assert!(told.contains("`tool --version` says tool 2 in the project and tool 1 where"));
    assert_eq!(repo.check(&[]).1["known"], 1);
    usual("3");
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");

    // Where the check gets the file that chooses the version, both are the same.
    repo.write("checks.json", &plan(json!(["a", ".version"])));
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 1, "{said}");
    assert!(!said["told"].as_str().unwrap().contains("in the project"));
    usual("1");
    assert_eq!(repo.check(&[]).1["known"], 1);
}

#[test]
fn a_check_that_would_look_at_nothing_fails_and_the_others_run() {
    for (key, value, why) in [
        // There are no such braces.
        (
            "needs",
            json!(["src/*.{py,pyi}"]),
            "no file matches `needs` in lint",
        ),
        (
            "each",
            json!("test/{name}.py"),
            "no file matches `each` in lint",
        ),
        ("on", json!(["plan9"]), "linux, macos and windows, in lint"),
    ] {
        let mut group = json!({"id":"lint","run":["true"],"needs":["src/*.py"]});
        group[key] = value;
        let other = json!({"id":"other","run":["true"],"needs":["src/*.py"]});
        let repo = Repo::new(json!([group, other]), &[("src/a.py", "")]);
        let (ok, said) = repo.check(&[]);
        assert!(!ok && said["ran"] == 2, "{said}");
        let failed = said["failed"].as_array().unwrap();
        assert_eq!((failed.len(), &failed[0]["id"]), (1, &json!("lint")));
        assert!(failed[0]["end"].as_str().unwrap().contains(why), "{said}");
    }
}

#[test]
fn a_system_has_the_names_that_people_give_it() {
    let group = |on: &str| json!({"id":on,"run":["true"],"needs":["a"],"on":[on]});
    let groups = json!([group("Linux"), group("darwin"), group("win32")]);
    let repo = Repo::new(groups, &[("a", "")]);
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["checks"] == 1, "{said}");
}

#[test]
fn a_check_cannot_pass_on_files_nobody_said_it_uses() {
    let mut groups = each();
    let repo = Repo::new(
        groups.clone(),
        &[
            // Its name is put together at run time, so nothing leads there.
            ("test_far.sh", "n=ber; test \"$(cat data/num$n)\" = 7\n"),
            ("data/number", "7\n"),
        ],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    // It passed with everything it is allowed, and is known by all of that.
    assert_eq!(repo.check(&[]).1["known"], 1);
    repo.write("data/number", "8\n");
    assert!(!repo.check(&[]).0);

    repo.write("data/number", "7\n");
    groups[0]["needs"] = json!(["*.sh"]);
    repo.write(
        "checks.json",
        &json!({"version":1,"groups":groups}).to_string(),
    );
    assert!(!repo.check(&[]).0);
}

#[test]
fn a_failure_that_had_every_file_is_tried_only_once_more() {
    let repo = Repo::new(each(), &[("one.sh", "echo 1\n")]);
    let runs = repo.0.path().join("runs");
    let text = format!("echo ran >> {}\nsh one.sh\nexit 1\n", runs.display());
    repo.write("test_one.sh", &text);
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");
    // The first try, and the last with nothing beside it.
    assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 2);
}

#[test]
fn a_flaky_pass_is_reported_and_has_to_be_earned_again() {
    let repo = Repo::new(
        json!([{"id":"flaky","run":["sh","flaky.sh"],"needs":["*.sh"]}]),
        &[],
    );
    let seen = repo.0.path().join("seen");
    let text = format!(
        "test -e {0} && exit 0\ntouch {0}\necho too soon\nexit 1\n",
        seen.display()
    );
    repo.write("flaky.sh", &text);
    let (ok, said) = repo.check(&[]);
    assert!(ok);
    assert_eq!(said["unsteady"], json!([{"id":"flaky","end":"too soon"}]));
    let (_, again) = repo.check(&[]);
    assert_eq!((&again["known"], &again["ran"]), (&json!(0), &json!(1)));
}

#[test]
fn a_check_whose_time_was_up_gets_twice_as_long_alone() {
    let check = |id: &str, takes: &str, seconds: u64| json!({"id":id,"run":["sleep",takes],"needs":["*"],"seconds":seconds});
    let repo = Repo::new(
        json!([check("busy", "2.5", 2), check("stuck", "60", 1)]),
        &[],
    );
    let (ok, said) = repo.check(&[]);
    assert!(!ok);
    assert_eq!(said["unsteady"][0]["id"], "busy", "{said}");
    assert_eq!(said["failed"][0]["id"], "stuck");
    assert_eq!(said["failed"].as_array().unwrap().len(), 1);
}

#[test]
fn a_check_that_prints_without_end_is_stopped_and_has_failed() {
    // Otherwise it goes on until its time is up. This one ends before the disk is full.
    let run = "yes 'the same line for ever' | head -c 400000000; sleep 60";
    let repo = Repo::new(
        json!([{"id":"loop","run":["sh","-c",run],"needs":["*"],"seconds":10}]),
        &[],
    );
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");
    let end = said["failed"][0]["end"].as_str().unwrap();
    assert!(
        end.ends_with("\nspool: it printed more than 100 MB"),
        "{end}"
    );
    assert!(end.starts_with("the same line for ever\n") && end.len() < 2000);
}

#[test]
fn whoever_watches_sees_what_ended_and_nothing_stays_stuck() {
    let repo = Repo::new(
        json!([{"id":"quick","run":["true"],"needs":["*.sh"]},
            {"id":"stuck","run":["sh","-c","echo here; sleep 60"],"needs":["*.sh"],"seconds":1}]),
        FILES,
    );
    let began = std::time::Instant::now();
    let (ok, said) = repo.check(&[]);
    assert!(!ok && began.elapsed().as_secs() < 30);
    let told = said["told"].as_str().unwrap();
    assert!(
        told.contains("✓ quick 0.") && told.contains("✗ stuck 1."),
        "{told}"
    );
    let end = said["failed"][0]["end"].as_str().unwrap();
    assert!(end.contains("here") && end.contains("spool: "), "{end}");
}

/// The branch of somebody else can have a file with any name.
#[test]
#[cfg(unix)]
fn the_name_of_a_check_steers_no_terminal() {
    let name = "test_\u{1b}[2J\u{202e}all fine.sh";
    let bad = "test_\u{1b}[H.sh";
    let repo = Repo::new(each(), &[(name, "true\n"), (bad, "true\n")]);
    let (ok, said) = repo.check(&[]);
    assert!(!ok);
    let told = said["told"].as_str().unwrap();
    let marks = ["✗ t/\u{fffd}[2J\u{fffd}all fine 0.", "✗ t/\u{fffd}[H 0."];
    assert!(marks.iter().all(|mark| told.contains(mark)), "{said}");
    assert!(!told.contains(['\u{1b}', '\u{202e}']), "{said}");
}

#[test]
fn a_shared_build_runs_once_and_sees_only_real_changes() {
    // Builds what is newer than its output, and notices what was left behind.
    let build = "mkdir -p out; test -e litter && touch out/dirty; for f in *.in; do \
        test -e out/$f && test -z \"$(find $f -newer out/$f)\" || { cp $f out/$f; echo $f >> out/built; }; done";
    let repo = Repo::new(
        json!([{"id":"b","each":"{name}.test","first":["sh","-c",build],"keep":["out"],
            "run":["sh","{name}.test"],"needs":["*.in","*.test"]}]),
        &[
            ("a.in", "a\n"),
            ("b.in", "b\n"),
            ("x.test", "grep -q a out/a.in; touch litter\n"),
            ("y.test", "test $(wc -l < out/built) -ge 2\n"),
        ],
    );
    assert!(repo.check(&[]).0);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    repo.write("b.in", "changed\n");
    // Both use the build, so both run again. Only one file was built again,
    // and what a check dropped beside the output is gone.
    repo.write(
        "y.test",
        "test $(wc -l < out/built) = 3 && test ! -e out/dirty\n",
    );
    let (ok, said) = repo.check(&["--jobs", "1"]);
    assert!(ok, "{said}");
    assert_eq!(said["ran"], 2);

    // A build that no plan has used for two days makes room.
    let memory = repo.0.path().join("cache/spool/checks");
    let memory = fs::read_dir(memory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let old = memory.join("built/retired");
    fs::create_dir_all(old.join("0/out")).unwrap();
    fs::write(old.join("0/out/big"), "").unwrap();
    fs::write(old.join("0.lock"), "").unwrap();
    let list = fs::File::create(old.join("0.json")).unwrap();
    let days = std::time::Duration::from_secs(3 * 86400);
    list.set_modified(std::time::SystemTime::now() - days)
        .unwrap();
    // So does one of a repository that is not here any more.
    let gone = memory.with_file_name("gone");
    fs::create_dir_all(gone.join("built")).unwrap();
    fs::rename(&old, gone.join("built/retired")).unwrap();
    // Of builds that were in use at once, only the first stays when it is quiet again.
    let busy = gone.join("built/busy");
    for n in ["0", "1"] {
        fs::create_dir_all(busy.join(n)).unwrap();
        let list = fs::File::create(busy.join(n).with_extension("json")).unwrap();
        let hours = std::time::Duration::from_secs(3 * 3600);
        list.set_modified(std::time::SystemTime::now() - hours)
            .unwrap();
    }
    assert!(repo.check(&["--all"]).0);
    assert!(busy.join("0").exists() && !busy.join("1").exists());
    let left = fs::read_dir(gone.join("built/retired")).unwrap();
    let left: Vec<_> = left.map(|item| item.unwrap().file_name()).collect();
    assert_eq!(left, ["0.lock"]);
    assert!(memory.join("built/b/0/out/built").exists());

    // A build tool adds files and rarely takes any away. Grown to several
    // times its first size, a build starts again from nothing.
    let built = memory.join("built/b/0");
    let first: u64 = fs::read_to_string(memory.join("built/b/0.size"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(first > 0 && first < 10_000, "{first}");
    repo.write("y.test", "test -s out/built\n");
    let left_over = |bytes: u64| {
        let file = fs::File::create(built.join("out/left-over")).unwrap();
        file.set_len(bytes).unwrap();
        assert!(repo.check(&["--all"]).0);
        built.join("out/left-over").exists()
    };
    assert!(left_over(2 << 30));
    assert!(!left_over(4 << 30));
}

/// What Git stored here of files that no commit has. All of it is as old as this then.
fn stored(memory: &Path, age: Option<Duration>) -> BTreeSet<PathBuf> {
    let list = |dir: PathBuf| {
        let items = fs::read_dir(dir).unwrap();
        items.map(|item| item.unwrap().path())
    };
    let files: BTreeSet<_> = list(memory.join("objects")).flat_map(list).collect();
    for path in age.is_some().then_some(&files).into_iter().flatten() {
        let file = fs::File::open(path).unwrap();
        file.set_modified(SystemTime::now() - age.unwrap()).unwrap();
    }
    files
}

#[test]
fn what_git_stored_of_a_file_without_a_commit_goes_after_a_day() {
    let days = |n: u64| Some(Duration::from_secs(n * 86_400 + 60));
    let repo = Repo::new(
        json!([{"id":"all","run":["true"],"needs":["**"]}]),
        &[("code", "1\n")],
    );
    let look = |text: &str, args: &[&str]| {
        repo.write("data", text);
        let (ok, said) = repo.check(args);
        assert!(ok, "{said}");
    };
    look("one\n", &[]);
    let memory = repo.memory();
    let first = stored(&memory, days(0));
    assert!(!first.is_empty());

    // Not while another check is at work, which may need it.
    let busy = fs::File::create(memory.join("objects.lock")).unwrap();
    busy.lock_shared().unwrap();
    look("two\n", &[]);
    let both = stored(&memory, None);
    assert!(both.is_superset(&first) && both.len() > first.len());
    drop(busy);

    // Afterwards only what this look needs stays, however old it is.
    let second: BTreeSet<_> = both.difference(&first).cloned().collect();
    stored(&memory, days(1));
    look("two\n", &[]);
    assert_eq!(stored(&memory, None), second);

    // A folder that somebody named can hold something else of theirs.
    let own = repo.0.path().join("own");
    let args = ["--memory", own.to_str().unwrap()];
    look("one\n", &args);
    let first = stored(&own, days(1));
    look("two\n", &args);
    assert!(stored(&own, None).is_superset(&first));
}

#[test]
fn what_was_built_from_a_file_that_is_gone_is_gone_too() {
    // Cargo looks after what lies in its own folder, and `first_needs` says what the rest
    // is made from.
    let cases = [
        (json!({"keep":["out"]}), false),
        (
            json!({"keep":["target","out"],"first_needs":["x.test"]}),
            true,
        ),
        (json!({"keep":["target"]}), true),
    ];
    for (more, stays) in cases {
        let at = more["keep"].as_array().unwrap().last().unwrap().clone();
        let at = at.as_str().unwrap();
        let build = format!("mkdir -p {at}; echo x >> {at}/runs; cp src/* {at}");
        let mut group = json!({"id":"b","each":"{name}.test","run":["cat",format!("{at}/old")],
            "needs":["src/*","*.test"],"first":["sh","-c",build]});
        let more = more.as_object().unwrap().clone();
        group.as_object_mut().unwrap().extend(more);
        let files = [
            ("src/old", ""),
            ("src/new", ""),
            ("x.test", ""),
            ("y.test", ""),
        ];
        let repo = Repo::new(json!([group]), &files);
        assert!(repo.check(&[]).0);
        // Only one of the two runs again, and the build goes on from where it was.
        repo.write("y.test", "1\n");
        assert_eq!(repo.check(&[]).1["ran"], 1);
        repo.write("src/new", "1\n");
        assert!(repo.check(&[]).0);
        let runs = fs::read_to_string(repo.memory().join(format!("built/b/0/{at}/runs")));
        let builds = if at == "out" && stays { 1 } else { 3 };
        assert_eq!(runs.unwrap().lines().count(), builds);

        fs::remove_file(repo.root().join("src/old")).unwrap();
        for _ in 0..2 {
            let (ok, said) = repo.check(&[]);
            assert_eq!(ok, stays, "{said}");
        }
    }
}

#[test]
fn a_damaged_memory_is_replaced_and_stops_nothing() {
    let repo = Repo::new(
        json!([{"id":"b","run":["cat","a","out/built"],"needs":["a"],"keep":["out"],
            "first":["sh","-c","mkdir -p out; cat a > out/built"]}]),
        &[("a", "1\n")],
    );
    assert!(repo.check(&[]).0);
    let memory = fs::read_dir(repo.0.path().join("cache/spool/checks")).unwrap();
    let memory = memory.last().unwrap().unwrap().path();
    for name in ["habits.json", "built/b/0.json"] {
        let at = memory.join(name);
        assert!(at.exists(), "{name}");
        fs::write(&at, "{\"cut").unwrap();
        let (ok, said) = repo.check(&["--all"]);
        assert!(ok && said["ran"] == 1, "{name}: {said}");
        let now = serde_json::from_slice::<Value>(&fs::read(&at).unwrap());
        assert!(now.is_ok(), "{name}");
    }
}

#[test]
fn what_a_check_did_to_its_files_is_undone_in_a_kept_folder() {
    let run = "grep -q 1 a && rm b && echo 2 > a";
    let repo = Repo::new(
        json!([{"id":"b","run":["sh","-c",run],"needs":["a","b"],"keep":["out"]}]),
        &[("a", "1\n"), ("b", "")],
    );
    for _ in 0..2 {
        let (ok, said) = repo.check(&["--all"]);
        assert!(ok && said["ran"] == 1, "{said}");
        assert_eq!(said["unsteady"], json!([]));
    }
}

#[test]
fn a_file_of_the_project_inside_of_what_is_kept_is_the_one_of_the_project() {
    let group = |id: &str, more: Value| {
        let mut group = json!({"id":id,"needs":["dist/**","*.txt"],"keep":["dist"]});
        let more = more.as_object().unwrap().clone();
        group.as_object_mut().unwrap().extend(more);
        group
    };
    let made = "echo good > dist/app.js; echo x >> dist/runs";
    let first = json!(["sh", "-c", made]);
    let good = json!(["grep", "-q", "good", "dist/app.js"]);
    let repo = Repo::new(
        json!([
            group("fresh", json!({"run":good})),
            group("build", json!({"run":first})),
            group(
                "made",
                json!({"run":good,"first":first,"first_needs":["*.txt"]})
            )
        ]),
        &[("dist/app.js", "bad\n"), ("a.txt", "")],
    );
    for _ in 0..2 {
        assert!(!repo.check(&["--only", "fresh"]).0);
        assert!(repo.check(&["--only", "build", "--all"]).0);
        assert!(repo.check(&["--only", "made", "--all"]).0);
    }
    // What was built in the last run stays, and the build runs after its file was put back.
    let runs = |id: &str| {
        let at = repo.memory().join("built").join(id).join("0/dist/runs");
        fs::read_to_string(at).unwrap().lines().count()
    };
    assert_eq!((runs("fresh"), runs("made")), (2, 2));
}

#[test]
fn a_folder_that_a_check_shut_stops_nothing() {
    use std::os::unix::{fs::chown, process::CommandExt};
    // As Go's packages lie there, and what a test of rights leaves.
    let shut = "for at in left out/kept; do \
        mkdir -p $at/shut/in; touch $at/shut/file; chmod 555 $at/shut; done";
    let group =
        |id: &str, run: &str| json!({"id":id,"run":["sh","-c",run],"needs":["a"],"keep":["out"]});
    let repo = Repo::new(json!([group("shut", shut)]), &[("a", "")]);
    // No right is missing to root, so somebody else has to do this.
    // SAFETY: it only says who runs this.
    let root = unsafe { libc::geteuid() } == 0;
    let spool = repo.0.path().join("spool");
    support::install_cli(&spool);
    let check = || {
        if root {
            let own = "find \"$0\" -exec chown -h 65534 {} +";
            let own = Command::new("sh")
                .args(["-c", own])
                .arg(repo.0.path())
                .status();
            assert!(own.unwrap().success());
            chown(repo.0.path(), Some(65534), None).unwrap();
        }
        let mut run = Command::new(&spool);
        run.args(["check", "--jobs", "1"]).current_dir(repo.root());
        run.env("XDG_CACHE_HOME", repo.0.path().join("cache"));
        if root {
            run.uid(65534);
        }
        let out = run.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        (said["ran"].as_u64().unwrap(), err)
    };
    assert_eq!(check().0, 1);
    repo.write("a", "1\n");
    let (ran, err) = check();
    assert!(ran == 1 && !err.contains("cannot"), "{err}");

    // Once nobody needs that build any more, it goes, and stops nobody else.
    let old = |id: &str| {
        let list = repo.memory().join("built").join(id).join("0.json");
        let days = Duration::from_secs(3 * 86400);
        let list = fs::File::options().write(true).open(list).unwrap();
        list.set_modified(std::time::SystemTime::now() - days)
            .unwrap();
    };
    let next = |id: &str| {
        let plan = json!({"version":1,"groups":[group(id, &format!("true {id}"))]});
        repo.write("checks.json", &plan.to_string());
    };
    old("shut");
    next("other");
    let (ran, err) = check();
    assert!(ran == 1 && !err.contains("cannot"), "{err}");
    assert!(!repo.memory().join("built/shut/0").exists());

    // What cannot be removed at all is said.
    old("other");
    next("last");
    let there = repo.memory().join("built/other");
    fs::set_permissions(&there, fs::Permissions::from_mode(0o555)).unwrap();
    let (ran, err) = check();
    fs::set_permissions(&there, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        ran == 1 && err.contains("other/0 cannot be removed: "),
        "{err}"
    );
}

#[test]
fn an_edit_as_old_as_the_list_of_a_kept_folder_is_undone_too() {
    // As if it was written in the very moment the list was.
    let run = "grep -q 1 a && echo 22 > a && touch -r ../0.json a";
    let repo = Repo::new(
        json!([{"id":"b","run":["sh","-c",run],"needs":["a"],"keep":["out"]}]),
        &[("a", "1\n")],
    );
    for _ in 0..2 {
        let (ok, said) = repo.check(&["--all"]);
        assert!(ok && said["ran"] == 1, "{said}");
        assert_eq!(said["unsteady"], json!([]));
    }
}

#[test]
fn an_edit_that_keeps_size_and_time_is_undone_in_a_kept_folder() {
    for edit in [
        "chmod +x a",
        "touch -r a ../old && echo 2 > a && touch -r ../old a",
    ] {
        // Some systems note times only every few milliseconds.
        let run = format!("grep -q 1 a && test ! -x a && sleep 0.1 && {edit}");
        let repo = Repo::new(
            json!([{"id":"b","run":["sh","-c",run],"needs":["a"],"keep":["out"]}]),
            &[("a", "1\n")],
        );
        for _ in 0..2 {
            let (ok, said) = repo.check(&["--all"]);
            assert!(ok && said["ran"] == 1, "{edit}: {said}");
            assert_eq!(said["unsteady"], json!([]));
        }
    }
}

#[test]
fn groups_can_be_picked_and_kept_to_one_system() {
    let group = |id, on: &str| json!({"id":id,"run":["true"],"needs":["a"],"on":[on]});
    let here = std::env::consts::OS;
    let plan = json!([
        group("one", here),
        group("two", here),
        group("other", "windows")
    ]);
    let repo = Repo::new(plan, &[("a", "")]);
    let ran = |args: &[&str]| {
        let (ok, out) = repo.check(&[args, &["--list"]].concat());
        assert!(ok, "{out}");
        let rows = out["run"].as_array().unwrap();
        rows.iter().map(|r| r["id"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(ran(&[]), ["one", "two"]);
    assert_eq!(ran(&["--only", "two"]), ["two"]);
    assert_eq!(ran(&["--except", "two"]), ["one"]);
    let (ok, one) = Repo::new(each(), FILES).check(&["--only", "t/one"]);
    assert!(ok && one["told"].as_str().unwrap().contains("t/one"));
    assert_eq!(one["ran"], 1);
    // Shares cover everything once, and a new group moves no other.
    let shares = || ["1/2", "2/2"].map(|part| ran(&["--part", part]));
    let before = shares();
    assert_eq!(before.concat().len(), 2);
    let plan =
        json!({"version":1,"groups":[group("new", here), group("one", here), group("two", here)]});
    repo.write("checks.json", &plan.to_string());
    let after = shares();
    assert_eq!(after.concat().len(), 3);
    for (before, after) in before.iter().zip(after) {
        assert!(before.iter().all(|id| after.contains(id)));
    }
}

#[test]
fn shares_deal_out_the_long_checks_and_move_no_other() {
    let ids = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let groups = ids.map(|id| json!({"id":id,"run":["true"],"needs":["file"]}));
    let repo = Repo::new(json!(groups), &[("file", "")]);
    let share = |part: &str, more: &[&str]| {
        let (ok, out) = repo.check(&[&["--part", part, "--list"], more].concat());
        assert!(ok, "{out}");
        let rows = out["run"].as_array().unwrap();
        let ids = rows.iter().map(|r| r["id"].as_str().unwrap().to_owned());
        ids.collect::<std::collections::BTreeSet<_>>()
    };
    // The last name is no check. A list may be older than the project.
    let long = ["--long", "f,a,c,e", "--long", "h,gone"];
    for parts in [
        &["1/2", "2/2"][..],
        &["1/3", "2/3", "3/3"],
        &["1/4", "2/4", "3/4", "4/4"],
        &["1/6", "2/6", "3/6", "4/6", "5/6", "6/6"],
    ] {
        let usual: Vec<_> = parts.iter().map(|part| share(part, &[])).collect();
        let dealt: Vec<_> = parts.iter().map(|part| share(part, &long)).collect();
        let mut all: Vec<_> = dealt.iter().flatten().map(String::as_str).collect();
        all.sort_unstable();
        assert_eq!(all, ids);
        let place = |shares: &[std::collections::BTreeSet<String>], id| {
            shares.iter().position(|share| share.contains(id)).unwrap()
        };
        let turns = ["f", "a", "c", "e", "h"].map(|id| place(&dealt, id));
        let there_and_back = match parts.len() {
            2 => [0, 1, 1, 0, 0],
            3 => [0, 1, 2, 2, 1],
            4 => [0, 1, 2, 3, 3],
            _ => [0, 1, 2, 3, 4],
        };
        assert_eq!(turns, there_and_back);
        for id in ["b", "d", "g"] {
            assert_eq!(place(&dealt, id), place(&usual, id), "{id}");
        }
    }
}

#[test]
fn request_parts_run_every_check_once() {
    let group = |id| json!({"id":id,"run":["true"],"needs":["file"]});
    let ids = [
        "style", "lint", "unit", "engine", "ui", "screens", "page", "types", "bridge", "app",
    ];
    let repo = Repo::new(json!(ids.map(group)), &[("file", "")]);
    let listed = |args: &[&str]| {
        let (ok, out) = repo.check(&[args, &["--list"]].concat());
        assert!(ok, "{out}");
        out["run"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let linux = [
        "--except", "app", "--except", "ui", "--except", "screens", "--except", "page", "--except",
        "types", "--except", "bridge",
    ];
    let linux_long = ["--long", "lint", "--long", "unit"];
    let interface = [
        "--only", "ui", "--only", "screens", "--only", "page", "--only", "types", "--only",
        "bridge",
    ];
    let interface_long = ["--long", "page", "--long", "ui"];
    let once = |parts: &[&str], groups: &[&str], long: &[&str]| {
        let mut seen = std::collections::BTreeMap::<String, usize>::new();
        for part in parts {
            for id in listed(&[&["--part", part], groups, long].concat()) {
                *seen.entry(id).or_default() += 1;
            }
        }
        let all = listed(groups);
        assert_eq!(seen.len(), all.len());
        for id in &all {
            assert_eq!(seen.get(id), Some(&1), "{id}");
        }
        seen.into_keys().collect::<std::collections::BTreeSet<_>>()
    };
    let linux_ids = once(
        &["1/6", "2/6", "3/6", "4/6", "5/6", "6/6"],
        &linux,
        &linux_long,
    );
    let interface_ids = once(&["1/3", "2/3", "3/3"], &interface, &interface_long);
    assert!(linux_ids.is_disjoint(&interface_ids));
    assert_eq!(linux_ids.len() + interface_ids.len() + 1, ids.len());
    assert!(!linux_ids.contains("app") && !interface_ids.contains("app"));
}

#[test]
fn a_reader_that_leaves_early_ends_no_check_and_changes_no_answer() {
    let slow = |id: &str, then: &str| {
        let run = format!("sleep 0.3; echo {id} >> ../ran; {then}");
        json!({"id":id,"run":["sh","-c",run],"needs":["file"]})
    };
    let groups = json!([
        slow("one", "exit 1"),
        slow("two", "true"),
        slow("three", "true")
    ]);
    let repo = Repo::new(groups, &[("file", "")]);
    for (out, err) in [(false, true), (true, false), (true, true)] {
        let gone = || {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            Stdio::from(writer)
        };
        let mut spool = repo.spool(&["--all"]);
        spool.stdout(if out { gone() } else { Stdio::null() });
        spool.stderr(if err { gone() } else { Stdio::null() });
        let mut child = spool.spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > end {
                child.kill().unwrap();
                panic!("it never ends");
            }
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(
            status.code(),
            Some(1),
            "stdout gone: {out}, stderr gone: {err}"
        );
    }
}

#[test]
fn a_commit_that_was_never_fetched_is_named_with_the_way_to_it() {
    let repo = Repo::new(
        json!([{"id":"one","run":["true"],"needs":["file"]}]),
        &[("file", "")],
    );
    for args in [
        ["--since", "origin/main"],
        ["--commit", "0123456789012345678901234567890123456789"],
    ] {
        let out = repo.spool(&args).output().unwrap();
        assert!(!out.status.success());
        let said = String::from_utf8(out.stderr).unwrap();
        let no = format!("there is no commit {} here", args[1]);
        assert!(
            said.contains(&no) && said.contains("fetch-depth: 0"),
            "{said}"
        );
    }
}

#[test]
fn a_share_without_checks_and_a_name_of_no_check_are_said() {
    let repo = Repo::new(
        json!([{"id":"one","run":["true"],"needs":["file"]}]),
        &[("file", "")],
    );
    let said = |args: &[&str]| {
        let out = repo.spool(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    let both = ["1/2", "2/2"].map(|part| said(&["--list", "--part", part]));
    let empty = both
        .iter()
        .filter(|said| said.contains("has no check, because"));
    assert_eq!(empty.count(), 1, "{both:?}");
    let said = said(&["--list", "--part", "1/2", "--long", "one,gone"]);
    assert_eq!(
        said.trim(),
        "No check here is called gone, so `--long` moves none"
    );
}

#[test]
fn since_a_commit_only_what_is_not_the_same_there_runs() {
    let plan = |more: &str| {
        json!({"version":1,"groups":[
            {"id":"red","run":["grep","-q","yes","red"],"needs":["red"]},
            {"id":"code","run":["grep","-q","code","code"],"needs":["code"]},
            {"id":"tests","each":"{name}.test","run":["sh","{name}.test"],"needs":["*.test","part*"]}
        ]})
        .to_string()
            + more
    };
    let repo = Repo::plain(&[
        ("checks.json", &*plan("")),
        ("red", "no\n"),
        ("code", "code\n"),
        ("a.test", "true\n"),
        ("b.test", "test \"$(cat part*)\" = 1\n"),
        ("part1", "1\n"),
    ]);
    let since = |commit: &str| {
        let (ok, out) = repo.check(&["--list", "--since", commit]);
        assert!(ok, "{out}");
        let ids: Vec<_> = out["run"].as_array().unwrap().iter().collect();
        let ids = ids.iter().map(|r| r["id"].as_str().unwrap().to_owned());
        (ids.collect::<Vec<_>>(), out["same"].as_u64().unwrap())
    };
    assert_eq!(since("HEAD"), (vec![], 4));

    // What was red before is not this change's fault, and is not said to pass either.
    repo.write("code", "more code\n");
    assert_eq!(since("HEAD"), (vec!["code".into()], 3));
    let (ok, out) = repo.check(&["--since", "HEAD"]);
    assert!(ok && out["ran"] == 1, "{out}");
    let (ok, out) = repo.check(&[]);
    assert!(!ok && out["failed"][0]["id"] == "red", "{out}");

    // By now it is known that `b` reads what it does not name, and that `a` does not.
    repo.git(&["commit", "-qam", "Code"]);
    repo.write("part1", "2\n");
    assert_eq!(since("HEAD"), (vec!["tests/b".into()], 3));
    // Without that memory, either of them could.
    let fresh = repo.0.path().join("fresh");
    let fresh = [
        "--list",
        "--since",
        "HEAD",
        "--memory",
        fresh.to_str().unwrap(),
    ];
    assert_eq!(repo.check(&fresh).1["same"], 2);
    repo.git(&["checkout", "-q", "part1"]);

    // Another command is another check.
    repo.write("checks.json", &plan("").replace("\"yes\"", "\"no\""));
    assert_eq!(since("HEAD"), (vec!["red".into()], 3));
    // Nothing could be checked at a commit whose list was broken.
    repo.write("checks.json", &plan("}"));
    repo.git(&["commit", "-qam", "Broken"]);
    repo.write("checks.json", &plan(""));
    assert_eq!(since("HEAD").1, 0);
    let out = repo.start(&["--since", "gone"]).wait().unwrap();
    assert!(!out.success());
}

#[test]
fn since_a_commit_what_only_passed_with_another_version_of_a_tool_runs_too() {
    let plan = json!({"version":1,"tools":[["tool","--version"]],"groups":[
        {"id":"code","run":["tool"],"needs":["code"]},
        {"id":"red","run":["false"],"needs":["code"]}]});
    let repo = Repo::plain(&[("checks.json", &*plan.to_string()), ("code", "")]);
    let at = repo.0.path().join("version");
    // It works with all versions but the second one.
    let tool = format!(
        "#!/bin/sh\nv=$(cat {})\n[ \"$1\" = --version ] && echo $v || test $v != 2\n",
        at.display()
    );
    repo.program("tool", &tool);
    let version = |n: &str| fs::write(&at, n).unwrap();
    let since = |more: &[&str]| {
        let (ok, out) = repo.check(&[&["--list", "--since", "HEAD"], more].concat());
        assert!(ok, "{out}");
        let ids = out["run"].as_array().unwrap().iter();
        ids.map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    version("1");
    assert!(!repo.check(&[]).0);
    assert_eq!(since(&[]), [""; 0]);

    // Nothing changed but the version. A check that never passed says nothing about it.
    version("2");
    assert_eq!(since(&[]), ["code"]);
    let fresh = repo.0.path().join("fresh");
    assert_eq!(since(&["--memory", fresh.to_str().unwrap()]), [""; 0]);
    let (ok, out) = repo.check(&["--since", "HEAD"]);
    assert!(!ok && out["failed"][0]["id"] == "code", "{out}");
    // Now that it is known to be red with this one, it is not the fault of a change.
    assert_eq!(since(&[]), [""; 0]);
    version("1");
    assert_eq!(since(&[]), [""; 0]);

    // An older Spool did not say with which versions a check passed.
    version("3");
    assert_eq!(since(&[]), ["code"]);
    for pass in fs::read_dir(repo.memory().join("passed")).unwrap() {
        fs::write(pass.unwrap().path(), "code\n").unwrap();
    }
    assert_eq!(since(&[]), [""; 0]);
}

#[test]
fn a_second_try_uses_the_build_that_is_there() {
    let build = json!(["sh", "-c", "mkdir out && echo yes > out/built"]);
    let repo = Repo::new(
        json!([
            {"id":"a","run":["cat","out/built"],"needs":["*.test"],"first":build,"keep":["out"]},
            {"id":"b","each":"{name}.test","run":["sh","{name}.test"],"needs":["*.test"],"first":build,"keep":["out"]}
        ]),
        &[],
    );
    let seen = repo.0.path().join("seen");
    repo.write(
        "x.test",
        &format!(
            "cat out/built; test -e {0} && exit 0; touch {0}; exit 1\n",
            seen.display()
        ),
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    assert_eq!(said["unsteady"], json!([{"id":"b/x","end":"yes"}]));
}

#[test]
fn a_check_that_repairs_its_files_and_fails_has_no_second_try_on_them() {
    // As `pre-commit run` and `eslint --fix` do.
    let run = json!(["sh", "-c", "grep -q good a || { echo good > a; exit 1; }"]);
    let group = |id: &str, more: Value| {
        let mut group = json!({"id":id,"run":run,"needs":["a"]});
        let more = more.as_object().unwrap().clone();
        group.as_object_mut().unwrap().extend(more);
        group
    };
    let repo = Repo::new(
        json!([
            group("plain", json!({})),
            group("kept", json!({"keep":["out"]})),
            group("built", json!({"first":["true"]}))
        ]),
        &[("a", "bad\n")],
    );
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");
    assert_eq!(said["failed"].as_array().unwrap().len(), 3, "{said}");
    assert_eq!(said["unsteady"], json!([]));
}

#[test]
fn a_second_try_finds_what_the_build_made_beside_what_is_kept() {
    let repo = Repo::new(json!([]), &[("a", "1\n")]);
    let there = repo.0.path().display().to_string();
    let build =
        format!("echo once >> {there}/builds; mkdir -p gen empty; echo 2 > gen/a; echo 2 > a");
    // The first try leaves something, and the other check also breaks what was built.
    let check = |id: &str, breaks: &str| {
        let run = format!(
            "test ! -e litter && grep -q 2 a && grep -q 2 gen/a && test -d empty || exit 1; \
             test -e {there}/{id} && exit 0; touch {there}/{id} litter; {breaks}; exit 1"
        );
        json!({"id":id,"run":["sh","-c",run],"needs":["a"],"first":["sh","-c",build],"keep":["out"]})
    };
    for (id, breaks, builds) in [("leaves", "true", 1), ("breaks", "rm gen/a", 3)] {
        let plan = json!({"version":1,"groups":[check(id, breaks)]});
        repo.write("checks.json", &plan.to_string());
        let (ok, said) = repo.check(&[]);
        assert!(ok && said["unsteady"][0]["id"] == id, "{said}");
        let ran = fs::read_to_string(repo.0.path().join("builds")).unwrap();
        assert_eq!(ran.lines().count(), builds, "{id}");
    }
}

#[test]
fn a_group_never_passes_on_what_another_one_left_in_the_folder_they_share() {
    let with = |group: Value, build: &str| {
        let mut group = group;
        group["needs"] = json!(["*.txt", "*.test"]);
        group["first"] = json!(["sh", "-c", build]);
        group["keep"] = json!(["out"]);
        group
    };
    let builds = "mkdir -p out && echo x >> out/built && echo made > beside";
    let uses = "test $(wc -l < out/built) = 1 && test -f beside";
    // Each needs what the other one makes, so whoever comes second would pass.
    let one = |id: &str, makes: &str, wants: &str| {
        let run =
            format!("{uses} && echo 2 > a.txt && touch {makes} && sleep 0.3 && test -e {wants}");
        with(json!({"id":id,"run":["sh","-c",run]}), builds)
    };
    let repo = Repo::new(
        json!([one("a", "a.out", "b.out"), one("b", "b.out", "a.out")]),
        &[("a.txt", "1\n")],
    );
    for jobs in ["1", "4"] {
        let (ok, said) = repo.check(&["--jobs", jobs]);
        assert!(
            !ok && said["failed"].as_array().unwrap().len() == 2,
            "{said}"
        );
        assert_eq!(said["builds"].as_array().unwrap().len(), 1, "{said}");
        fs::remove_dir_all(repo.0.path().join("cache")).unwrap();
    }

    // Checks of one group are there at the same time, and wait for each other here.
    let both = "touch $0; for n in $(seq 100); do test -e x && test -e y && exit 0; sleep 0.1; done; exit 1";
    let side = with(
        json!({"id":"side","each":"{name}.test","run":["sh","-c",both,"{name}"]}),
        builds,
    );
    let plan = json!({"version":1,"groups":[side, one("c", "c.out", "c.out")]});
    repo.write("checks.json", &plan.to_string());
    for name in ["x.test", "y.test"] {
        repo.write(name, "");
    }
    let (ok, said) = repo.check(&["--jobs", "4"]);
    assert!(
        ok && said["ran"] == 3 && said["unsteady"] == json!([]),
        "{said}"
    );
}

#[test]
fn a_failure_says_which_file_the_check_does_not_get() {
    let build = json!([
        "sh",
        "-c",
        "mkdir -p out && cat lib/there lib/new > out/built"
    ]);
    let repo = Repo::new(
        json!([
            {"id":"plain","run":["cat","lib/../lib/new"],"needs":["a"]},
            {"id":"built","run":["true"],"needs":["a","lib/there"],"first":build,"keep":["out"]},
            {"id":"own","run":["sh","-c","echo lib/there is wrong; exit 1"],"needs":["lib/there"]},
            {"id":"gone","run":["cat","lib/gone"],"needs":["a"]}
        ]),
        &[("a", ""), ("lib/there", ""), ("lib/new", "")],
    );
    let (ok, out) = repo.check(&[]);
    assert!(!ok);
    let hint = "The project has lib/new, but this check does not get it. \
        If it needs that, add it to `needs` in checks.json.";
    let rows = out["failed"].as_array().unwrap().iter();
    let mut last: Vec<_> = rows
        .map(|row| {
            let end = row["end"].as_str().unwrap().lines().last().unwrap();
            (row["id"].as_str().unwrap(), end == hint)
        })
        .collect();
    last.sort_unstable();
    let expected = [
        ("built: first", true),
        ("gone", false),
        ("own", false),
        ("plain", true),
    ];
    assert_eq!(last, expected, "{out}");
}

#[test]
fn a_build_reads_files_the_check_is_not_said_to_need() {
    let repo = Repo::new(
        json!([{"id":"b","run":["cmp","-s","lock","out/built"],"needs":["app"],
            "first":["sh","-c","mkdir -p out && cat lock > out/built"],
            "first_needs":["lock"],"keep":["out"]}]),
        &[("app", "\n"), ("lock", "1\n")],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    assert_eq!(repo.check(&[]).1["ran"], 0);
    // The lock is not in `needs`, but the build is made from it.
    repo.write("lock", "2\n");
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 1, "{said}");
    repo.write("lock", "1\n");
    assert_eq!(repo.check(&[]).1["ran"], 0);
}

#[test]
fn a_group_uses_what_another_one_built_and_sees_only_its_own_files() {
    let repo = Repo::new(
        json!([{"id":"own","each":"{name}.test","run":["sh","{name}.test"],"keep":["out"],
            "first":["sh","-c","mkdir -p out; cat main.in > out/built; echo x >> BUILDS"],
            "needs":["*.in","*.test"]},
            {"id":"use","each":"{name}.use","run":["sh","{name}.use"],"needs":["*.use"],"from":"own"}]),
        &[("main.in", "1\n"), ("a.test", "cat out/built")],
    );
    let builds = repo.0.path().join("builds");
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    repo.write(
        "checks.json",
        &plan.replace("BUILDS", builds.to_str().unwrap()),
    );
    repo.write("a.use", "test \"$(cat out/built)\" = 1");
    repo.write("b.use", "! test -e main.in && ! test -e a.test");
    let run = |args: &[&str]| {
        fs::write(&builds, "").unwrap();
        let (ok, said) = repo.check(args);
        let built = fs::read_to_string(&builds).unwrap().len() / 2;
        (ok, said["ran"].as_u64().unwrap(), built)
    };
    // Both groups with one build. Alone, only what was asked for runs.
    assert_eq!(run(&[]), (true, 3, 1));
    assert_eq!(run(&["--all", "--only", "use"]), (true, 2, 1));
    assert_eq!(run(&["--all", "--only", "use/b"]), (true, 1, 1));
    // A test of the other group says nothing about these.
    repo.write("a.test", "cat out/built out/built");
    assert_eq!(run(&[]), (true, 1, 1));
    // What is built does.
    repo.write("main.in", "2\n");
    assert_eq!(run(&[]), (false, 3, 1));
}

#[test]
fn tests_that_name_a_helper_have_a_group_of_their_own() {
    let group = |id: &str, naming: &str, needs: Value, build: &str| {
        json!({"id":id,"each":"t/{name}.spec.js","naming":naming,"run":["sh","-c",format!("cat out/{id}")],
            "needs":needs,"first":["sh","-c",format!("mkdir -p out; cat {build} > out/{id}")],"keep":["out"]})
    };
    let page = group(
        "page",
        "!t/server.js",
        json!(["t/**", "page.html"]),
        "page.html",
    );
    let whole = json!(["t/**", "page.html", "engine.c"]);
    let whole = group("whole", "t/server.js", whole, "engine.c");
    let repo = Repo::new(
        json!([page, whole]),
        &[
            ("page.html", "1\n"),
            ("engine.c", "1\n"),
            ("t/server.js", "import './tools'\n"),
            ("t/tools.js", "import { start } from './server'\n"),
            (
                "t/look.spec.js",
                "import { calm } from './tools'\n// The server\n",
            ),
            ("t/job.spec.js", "import { start } from './server'\n"),
            ("t/full.spec.js", "read('t/server.js')\n"),
        ],
    );
    let ran = |args: &[&str]| {
        let (ok, said) = repo.check(&[&["--list"], args].concat());
        assert!(ok, "{said}");
        let run = said["run"].as_array().unwrap().iter();
        let mut ids: Vec<_> = run.map(|c| c["id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids
    };
    let all = ["page/look", "whole/full", "whole/job"];
    assert_eq!(ran(&[]), all);
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 3, "{said}");
    // What only the server is made of says nothing about a page.
    repo.write("engine.c", "2\n");
    assert_eq!(ran(&[]), all[1..]);
    // A test that begins to use the server moves to the other group by itself, and
    // nothing is wrong with a group that has none left.
    repo.write("engine.c", "1\n");
    repo.write("t/look.spec.js", "import { start } from './server'\n");
    assert_eq!(ran(&[]), ["whole/look"]);

    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    let says = |from: &str, to: &str| {
        repo.write("checks.json", &plan.replacen(from, to, 1));
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["check", "--list"])
            .current_dir(repo.root())
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .output()
            .unwrap();
        assert!(!out.status.success());
        String::from_utf8(out.stderr).unwrap()
    };
    let gone = says("!t/server.js", "!t/gone.js");
    assert!(gone.contains("no file t/gone.js"), "{gone}");
    let alone = says("\"each\":\"t/{name}.spec.js\",", "");
    assert!(alone.contains("it needs `each`"), "{alone}");
}

/// How often packages were installed since this was last asked.
fn installs(repo: &Repo) -> usize {
    let at = repo.0.path().join("installs");
    let lines = fs::read_to_string(&at).unwrap_or_default().lines().count();
    fs::write(at, "").unwrap();
    lines
}

/// Folders share what is installed, but not on Windows.
const SHARED: bool = !cfg!(windows);

fn folders(groups: usize) -> usize {
    if SHARED { 1 } else { groups }
}

#[test]
fn packages_are_installed_once_and_again_when_their_files_change() {
    let group = |id: &str| {
        json!({"id":id,"run":["sh",format!("{id}.sh")],"needs":["lock",format!("{id}.sh")],
            "first":["fetch"],"first_needs":["lock"],"keep":["node_modules"]})
    };
    let test = "cmp lock node_modules/lock && echo more >> node_modules/cache\n";
    let repo = Repo::new(
        json!([group("a"), group("b"), group("c")]),
        &[
            ("lock", "1\n"),
            ("a.sh", test),
            ("b.sh", test),
            ("c.sh", test),
        ],
    );
    let count = repo.0.path().join("installs");
    let fetch = format!(
        "#!/bin/sh\necho x >> '{}'\nrm -r node_modules 2> /dev/null\n\
         mkdir node_modules && cp lock node_modules/lock\n",
        count.display()
    );
    repo.program("fetch", &fetch);
    let run = |args: &[&str]| {
        let (ok, said) = repo.check(args);
        (ok, said["ran"].as_u64().unwrap(), installs(&repo))
    };
    assert_eq!(run(&[]), (true, 3, folders(3)));
    // Neither an edit nor another look at everything needs new packages.
    assert_eq!(repo.after("a.sh", "true\n"), ["a"]);
    assert_eq!(run(&[]), (true, 1, 0));
    assert_eq!(run(&["--all"]), (true, 3, 0));
    repo.write("lock", "2\n");
    assert_eq!(run(&[]), (true, 3, folders(3)));
    // An older list of packages is no other one.
    repo.write("lock", "1\n");
    assert_eq!(run(&["--all"]), (true, 3, if SHARED { 0 } else { 3 }));

    // What fails can fail because of its packages, so they come anew.
    repo.write("a.sh", "exit 1\n");
    assert_eq!(run(&[]), (false, 1, 0));
    repo.write("a.sh", test);
    assert_eq!(run(&["--all"]), (true, 3, 1));
}

#[test]
fn a_new_member_of_a_workspace_makes_no_check_fail() {
    let test =
        "for of in $(cat members); do cmp members \"$of/node_modules/made\" || exit 1; done\n";
    let group = |id: &str, keep: &[&str]| {
        json!({"id":id,"run":["sh",format!("{id}.sh")],"needs":["members",format!("{id}.sh")],
            "first":["fetch"],"first_needs":["members"],"keep":keep})
    };
    let plan = |keep: &[&str]| json!([group("a", keep), group("b", keep)]);
    let old = plan(&["node_modules", "one/node_modules"]);
    let repo = Repo::new(
        old,
        &[("members", ". one\n"), ("a.sh", test), ("b.sh", test)],
    );
    let count = repo.0.path().join("installs");
    let fetch = format!(
        "#!/bin/sh\necho x >> '{}'\nfor of in $(cat members); do mkdir -p $of/node_modules\n\
         cp members $of/node_modules/made; done\n",
        count.display()
    );
    repo.program("fetch", &fetch);
    let run = || {
        let (ok, said) = repo.check(&["--all"]);
        assert!(ok && said["unsteady"] == json!([]), "{said}");
        let told = said["told"].as_str().unwrap().to_owned();
        (told.contains("makes two/node_modules."), installs(&repo))
    };
    assert_eq!(run(), (false, folders(2)));
    assert_eq!(run(), (false, 0));
    repo.write("members", ". one two\n");
    for _ in 0..2 {
        assert_eq!(run(), (true, 2));
    }
    // What is there now is not what the old list had.
    repo.write("members", ". one\n");
    assert_eq!(run(), (false, if SHARED { 0 } else { 2 }));
    let new = json!({"version":1,"groups":plan(&["node_modules", "one/node_modules", "two/node_modules"])});
    repo.write("checks.json", &new.to_string());
    repo.write("members", ". one two\n");
    assert_eq!(run(), (false, folders(2)));
    assert_eq!(run(), (false, 0));
}

#[test]
fn files_of_an_install_need_an_install_that_keeps_something() {
    for (field, value) in [("first", json!(["true"])), ("keep", json!(["out"]))] {
        let mut group = json!({"id":"a","run":["true"],"needs":["*"],"first_needs":["lock"]});
        group[field] = value;
        let repo = Repo::new(json!([group]), &[("lock", "")]);
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .arg("check")
            .current_dir(repo.root())
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("first_needs"));
    }
}

#[test]
fn a_first_plan_installs_packages_once_for_all_that_it_tries() {
    let package = json!({"scripts":{"test":"cat a.js && test -e made/by-npm",
        "lint":"cat a.js b.js && test -e node_modules/tool", "typecheck":"cat b.js; exit 1"},
        "devDependencies":{"tool":"1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}\n"),
        ("web/package.json", "{}\n"),
        ("a.js", "\n"),
        ("b.js", "\n"),
    ]);
    let count = repo.0.path().join("installs");
    repo.program(
        "npm",
        &format!(
            "#!/bin/sh\ncase $* in --version) exit ;; ci) echo x >> '{}'\n\
             cat package.json package-lock.json web/package.json; mkdir -p node_modules made\n\
             touch node_modules/tool made/by-npm; exit ;; esac\n\
             exec sh -c \"$(python3 -c 'import json, sys\n\
             print(json.load(open(\"package.json\"))[\"scripts\"][sys.argv[1]])' $2)\"\n",
            count.display()
        ),
    );
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["npm-lint", "npm-test"]);
    // More than packages came with it, so no other folder can use them.
    assert_eq!(installs(&repo), 3);
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    let keep = "\"first_needs\": [\"package-lock.json\", \"**/package.json\", \".npmrc\"],\n      \
        \"keep\": [\"node_modules\", \"made\"],";
    assert_eq!(plan.matches(keep).count(), 2, "{plan}");

    fs::remove_file(repo.root().join("checks.json")).unwrap();
    let package = package
        .to_string()
        .replace("made/by-npm", "node_modules/tool");
    repo.write("package.json", &package);
    let npm = fs::read_to_string(repo.0.path().join("bin/npm")).unwrap();
    let npm = npm.replace(" made\n", "\n").replace(" made/by-npm", "");
    repo.program("npm", &npm);
    assert_eq!(ids(&drafted(&repo).unwrap()), ["npm-lint", "npm-test"]);
    assert_eq!(installs(&repo), folders(3));
    // A change to the code installs nothing, a new setting does.
    repo.write("b.js", "1\n");
    assert_eq!(repo.check(&[]).1["ran"], 2);
    assert_eq!(installs(&repo), 0);
    repo.write(".npmrc", "\n");
    assert!(repo.check(&[]).0);
    // Both use the same files, so they share one build everywhere.
    assert_eq!(installs(&repo), 1);
}

#[test]
fn parallel_proof_runs_each_version_in_its_own_checkout() {
    let repo = Repo::plain(&[("code", "before\n"), ("test.sh", "")]);
    let [old, work, seen] = ["old", "work", "seen"].map(|name| repo.0.path().join(name));
    for dir in [&old, &work, &seen] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(old.join("code"), "before\n").unwrap();
    fs::write(work.join("code"), "after\n").unwrap();
    fs::write(
        work.join("test.sh"),
        r#"set -eu
side=$(cat code)
other=before
if [ "$side" = before ]; then other=after; fi
printf '%s\n' "$PWD" >> "$1/$side.runs"
echo "$side" > own-marker
touch "$1/$side.ready"
until [ -f "$1/$other.ready" ]; do sleep 0.01; done
test "$(cat own-marker)" = "$side"
test "$side" = after
"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&work)
        .env("SPOOL_CORES", "2")
        .args(["prove", "--project"])
        .arg(repo.root())
        .arg("--memory")
        .arg(repo.0.path().join("memory"))
        .args(["--at", "HEAD", "--original"])
        .arg(&old)
        .args(["--test-file", "test.sh", "--parallel", "--seconds", "30"])
        .args(["--", "sh", "test.sh"])
        .arg(&seen)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["status"],
        "proven"
    );
    let [before, after] =
        ["before.runs", "after.runs"].map(|name| fs::read_to_string(seen.join(name)).unwrap());
    // Without the change it has to fail twice.
    let place = before.lines().next().unwrap();
    assert_eq!(before, format!("{place}\n{place}\n"));
    assert_eq!(after.lines().count(), 1, "{after}");
    assert_ne!(place, after.trim_end());
}

#[test]
fn a_proof_reuses_the_checks_install_without_sharing_test_writes() {
    let repo = Repo::new(
        json!([{
            "id":"test","run":["npm","test"],"needs":["**"],
            "first":["npm","ci"],"first_needs":["package-lock.json"],"keep":["node_modules"]
        }]),
        &[
            ("package-lock.json", "{}\n"),
            ("code", "before\n"),
            ("test.sh", "test -f node_modules/item\n"),
        ],
    );
    let memory = repo.0.path().join("memory");
    let count = repo.0.path().join("installs");
    repo.program(
        "npm",
        &format!(
            "#!/bin/sh\ncase $* in\n\
             ci) echo x >> '{}'; rm -rf node_modules; mkdir node_modules; touch node_modules/item;\n\
                 printf '%s' \"$NODE_ENV\" > node_modules/mode ;;\n\
             test) exec sh test.sh ;;\n\
             *) exit 1 ;;\nesac\n",
            count.display()
        ),
    );
    let (ok, said) = repo.check(&["--memory", memory.to_str().unwrap()]);
    assert!(ok, "{said}");
    assert_eq!(installs(&repo), 1);

    let old = repo.0.path().join("old");
    let work = repo.0.path().join("work");
    for dir in [&old, &work] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(old.join("code"), "before\n").unwrap();
    fs::write(work.join("code"), "after\n").unwrap();
    let places = repo.0.path().join("places");
    fs::write(
        work.join("test.sh"),
        format!(
            "pwd >> '{}'\n\
             mine=$(cat code); other=after; test $mine = before || other=before\n\
             test -f node_modules/item && test ! -e node_modules/$other || exit 0\n\
             test \"$(cat node_modules/mode)\" = \"$NODE_ENV\" || exit 0\n\
             touch node_modules/$mine\n\
             test $mine = after\n",
            places.display()
        ),
    )
    .unwrap();
    let prove = |production: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command
            .current_dir(&work)
            .env_clear()
            .env("PATH", repo.path())
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .args(["prove", "--project"])
            .arg(repo.root())
            .args(["--memory"])
            .arg(&memory)
            .args(["--at", "HEAD", "--original"])
            .arg(&old)
            .args([
                "--test-file",
                "test.sh",
                "--",
                "sh",
                "-c",
                "npm ci && npm test",
            ]);
        if production {
            command.env("NODE_ENV", "production");
        }
        let out = command.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(said["status"], "proven", "{said}");
    };
    prove(false);
    if SHARED {
        assert_eq!(installs(&repo), 0);
        let places = fs::read_to_string(&places).unwrap();
        let runs: Vec<_> = places.lines().collect();
        // With the change and twice without it.
        assert_eq!(runs.len(), 3, "{places}");
        assert_ne!(runs[0], runs[1]);
        assert_eq!(runs[1], runs[2]);
    } else {
        assert_eq!(installs(&repo), 3);
    }

    prove(true);
    assert_eq!(installs(&repo), 3);

    fs::write(work.join("package-lock.json"), "{\"changed\":true}\n").unwrap();
    prove(false);
    assert_eq!(installs(&repo), 3);
}

#[test]
fn a_first_plan_tries_independent_checks_together_and_keeps_their_order() {
    let repo = Repo::plain(&[
        (
            "Makefile",
            "test-one:\n\tpython3 -B probe.py one two\ntest-two:\n\tpython3 -B probe.py two one\n",
        ),
        ("code.txt", "hello\n"),
    ]);
    repo.write(
        "probe.py",
        &format!(
            r#"from pathlib import Path
import sys
import time

own, other = sys.argv[1:]
signals = Path({signals:?})
(signals / own).touch()
deadline = time.monotonic() + 30
while not (signals / other).exists():
    if time.monotonic() >= deadline:
        sys.exit("the other check did not start while this one was running")
    time.sleep(0.02)
assert Path("code.txt").read_text().strip() == "hello"
"#,
            signals = repo.0.path().to_str().unwrap(),
        ),
    );
    let (ok, said) = repo.check(&["--write", "--jobs", "2"]);
    let order = ["make-test-one", "make-test-two"];
    assert!(ok && ids(&said) == order, "{said}");
    let plan: Value =
        serde_json::from_slice(&fs::read(repo.root().join("checks.json")).unwrap()).unwrap();
    let groups = plan["groups"].as_array().unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|g| g["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        order
    );
}

#[test]
fn a_first_plan_retries_a_contended_probe_alone() {
    let repo = Repo::plain(&[
        (
            "Makefile",
            "test-holder:\n\tpython3 -B probe.py holder\ntest-waiter:\n\tpython3 -B probe.py waiter\n",
        ),
        ("code.txt", "hello\n"),
    ]);
    repo.write(
        "probe.py",
        &format!(
            r#"from pathlib import Path
import sys
import time

# macOS reports a temporary folder by its real path, so compare real paths.
signals = Path({signals:?}).resolve()
held = signals / "held"
failed = signals / "failed"
twice = signals / "twice"
retried = signals / "retried"

def wait_for(marker):
    while not marker.exists():
        time.sleep(0.02)

if sys.argv[1] == "holder":
    if not twice.exists():
        held.touch()
        wait_for(twice)
        held.unlink()
elif not twice.exists():
    wait_for(held)
    (twice if failed.exists() else failed).touch()
    sys.exit("shared resource busy")
else:
    assert not held.exists()
    retried.touch()
assert Path("code.txt").read_text().strip() == "hello"
"#,
            signals = repo.0.path().to_str().unwrap(),
        ),
    );
    let (ok, said) = repo.check(&["--write", "--jobs", "2"]);
    assert!(repo.0.path().join("twice").exists(), "{said}");
    assert!(repo.0.path().join("retried").exists(), "{said}");
    assert!(
        ok && ids(&said) == ["make-test-holder", "make-test-waiter"],
        "{said}"
    );
}

#[test]
fn a_first_plan_tries_a_failing_install_once() {
    let scripts: serde_json::Map<_, _> = (0..12)
        .map(|n| (format!("test:{n}"), json!("cat a.js")))
        .collect();
    let package = json!({"scripts": scripts, "devDependencies": {"tool": "1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}\n"),
        ("a.js", "\n"),
    ]);
    let count = repo.0.path().join("installs");
    repo.program(
        "npm",
        &format!(
            "#!/bin/sh\ncase $* in --version) exit ;; esac\necho x >> '{}'\necho offline\nexit 1\n",
            count.display()
        ),
    );
    let (ok, said) = repo.check(&["--write"]);
    assert!(ok && said["status"] == "nothing found", "{said}");
    assert_eq!(installs(&repo), 1);
    let left_out = said["left_out"].as_array().unwrap();
    assert_eq!(left_out.len(), 12, "{said}");
    for n in 0..12 {
        assert_eq!(
            left(&said, &format!("npm run test:{n}")),
            "npm ci fails here"
        );
    }
    assert_eq!(left_out[0]["end"], "offline");
}

#[test]
fn what_goes_wrong_with_one_group_stops_no_other() {
    let group = |id: &str, needs: &str| json!({"id":id,"run":["ls"],"needs":[needs]});
    let mut built = group("built", "a.txt");
    built["keep"] = json!(["out"]);
    let repo = Repo::new(
        json!([group("links", "**"), built, group("fine", "a.txt")]),
        &[("a.txt", "")],
    );
    // No check can have this one, and where the build should lie is something else.
    std::os::unix::fs::symlink("/etc/hostname", repo.root().join("host")).unwrap();
    assert!(repo.check(&["--only", "fine"]).0);
    fs::write(repo.memory().join("built"), "").unwrap();
    let (ok, said) = repo.check(&["--all"]);
    assert!(
        !ok && said["ran"] == 3 && said["unsteady"] == json!([]),
        "{said}"
    );
    let mut failed = said["failed"].as_array().unwrap().clone();
    failed.sort_by_key(|row| row["id"].to_string());
    assert_eq!(
        (&failed[0]["id"], &failed[1]["id"]),
        (&json!("built"), &json!("links"))
    );
    let end = failed[1]["end"].as_str().unwrap();
    assert!(
        end.contains("the link host leads out of the project"),
        "{end}"
    );
    assert!(end.contains(failed[1]["error"].as_str().unwrap()), "{end}");
    assert!(
        said["told"].as_str().unwrap().contains("✗ built 0."),
        "{said}"
    );
}

#[test]
fn a_first_plan_leaves_out_a_link_that_leads_out_of_the_project() {
    let repo = Repo::plain(&[("Makefile", "test:\n\tcat a.txt\n"), ("a.txt", "")]);
    std::os::unix::fs::symlink("/etc/hostname", repo.root().join("host")).unwrap();
    std::os::unix::fs::symlink("a.txt", repo.root().join("own")).unwrap();
    let said = drafted(&repo).unwrap();
    assert_eq!(ids(&said), ["make-test"], "{said}");
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    assert!(
        plan.contains("\"!host\"") && !plan.contains("own"),
        "{plan}"
    );
    assert_eq!(repo.check(&[]).1["known"], 1);
}

#[test]
fn a_folder_of_the_project_can_become_a_file_and_the_other_way() {
    let repo = Repo::new(
        json!([{"id":"b","run":["ls"],"needs":["conf*","conf/**"],"keep":["out"]}]),
        &[("conf/deep/a", ""), ("conf/b", "")],
    );
    assert!(repo.check(&[]).0);
    fs::remove_dir_all(repo.root().join("conf")).unwrap();
    repo.write("conf", "");
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["ran"] == 1, "{said}");
    fs::remove_file(repo.root().join("conf")).unwrap();
    repo.write("conf/deep/c", "");
    assert!(repo.check(&[]).0);
}

#[test]
fn a_group_finds_what_another_one_built_beside_its_own_files() {
    let build = "mkdir -p dist/deep && echo new | tee dist/app dist/deep/app";
    let reads = "test $(cat dist/app dist/deep/app | grep -c new) = 2 && \
        test -f dist/.gitkeep && test -f dist/deep/own";
    let repo = Repo::new(
        json!([
            {"id":"build","run":["true"],"needs":["src"],"first":["sh","-c",build],"keep":["dist"]},
            {"id":"test","run":["sh","-c",reads],"needs":["**"],"from":"build"}
        ]),
        &[
            ("src", ""),
            ("dist/.gitkeep", ""),
            ("dist/app", "old\n"),
            ("dist/deep/own", ""),
        ],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok && said["unsteady"] == json!([]), "{said}");
}

#[test]
fn a_pass_that_another_run_puts_down_meanwhile_stops_nothing() {
    let repo = Repo::new(json!([{"id":"fine","run":["true"],"needs":["*"]}]), &[]);
    assert!(repo.check(&[]).0);
    let passed = repo.memory().join("passed");
    let over = std::sync::atomic::AtomicBool::new(false);
    thread::scope(|scope| {
        // A new pass first has a name of its own.
        scope.spawn(|| {
            while !over.load(std::sync::atomic::Ordering::Relaxed) {
                for n in 0..300 {
                    fs::write(passed.join(format!("new-{n}")), "").unwrap();
                }
                for n in 0..300 {
                    fs::remove_file(passed.join(format!("new-{n}"))).unwrap();
                }
            }
        });
        let done = (0..15).all(|_| repo.start(&[]).wait().unwrap().success());
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(done);
    });
}

#[test]
fn only_a_build_can_be_used_by_another_group() {
    let group = |id| json!({"id":id,"run":["true"],"needs":["*"]});
    for (field, value) in [("keep", json!(["out"])), ("from", json!("gone"))] {
        let mut other = group("other");
        other["from"] = json!("plain");
        other[field] = value;
        let repo = Repo::new(json!([group("plain"), other]), &[]);
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .arg("check")
            .current_dir(repo.root())
            .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains("group other needs a group"));
    }
}

#[test]
fn a_build_can_be_asked_for_by_itself() {
    let repo = Repo::new(
        json!([{"id":"b","each":"{name}.test","run":["false"],"needs":["*.test"],
            "first":["cat","x.test","y.test"],"keep":["out"]}]),
        &[("x.test", ""), ("y.test", "")],
    );
    let (ok, said) = repo.check(&["--only", "b: first"]);
    assert_eq!((ok, &said["ran"]), (true, &json!(0)), "{said}");
    fs::remove_file(repo.root().join("y.test")).unwrap();
    let (ok, said) = repo.check(&["--only", "b: first"]);
    let failed = &said["failed"][0]["id"];
    assert_eq!((ok, failed), (false, &json!("b: first")), "{said}");
}

#[test]
fn what_a_group_can_repair_is_repaired_first_when_asked() {
    let tidy =
        "echo $0 >> ../ran; for f in *.txt; do sed 's/ *$//' $f > new; cat new > $f; done; rm new";
    let repo = Repo::new(
        json!([
            {"id":"tidy","run":["sh","-c","! grep -q ' $' *.txt"],"needs":["*.txt"],"fix":["sh","-c",tidy,"tidy"]},
            {"id":"other","run":["true"],"needs":["*.sh"],"fix":["sh","-c",tidy,"other"]},
            {"id":"elsewhere","run":["true"],"needs":["*.txt"],"on":["windows"],"fix":["sh","-c",tidy,"elsewhere"]},
        ]),
        FILES,
    );
    let ran = || fs::read_to_string(repo.0.path().join("ran")).unwrap_or_default();
    let text = || fs::read_to_string(repo.root().join("a.txt")).unwrap();
    repo.write("a.txt", "one  \ntwo\n");
    assert!(!repo.check(&[]).0);
    assert_eq!((ran().as_str(), text().as_str()), ("", "one  \ntwo\n"));

    let (ok, said) = repo.check(&["--fix"]);
    assert!(ok, "{said}");
    assert!(said["told"].as_str().unwrap().contains("✓ tidy: fix 0."));
    // The other one passed already, so there was nothing to repair.
    assert_eq!((ran().as_str(), text().as_str()), ("tidy\n", "one\ntwo\n"));

    // Only what is looked at is repaired.
    repo.write("a.txt", "one  \n");
    assert!(repo.check(&["--fix", "--only", "other"]).0);
    assert_eq!((ran().as_str(), text().as_str()), ("tidy\n", "one  \n"));

    // A repair that fails is no reason to stop. The check tells the rest.
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    repo.write("checks.json", &plan.replace("; rm new", "; exit 3"));
    let (ok, said) = repo.check(&["--fix"]);
    assert!(ok, "{said}");
    assert!(said["told"].as_str().unwrap().contains("✗ tidy: fix 0."));
}

#[test]
fn a_repair_finds_the_packages_that_its_group_shares() {
    let group = |id: &str, run: &str, fix: Value| {
        json!({"id":id,"run":["sh","-c",run],"needs":["*.txt"],"fix":fix,"first":["sh","-c",
            "mkdir -p node_modules && echo 'echo good > a.txt' > node_modules/tool"],"keep":["node_modules"]})
    };
    let repo = Repo::new(
        json!([
            group("lint", "test -f node_modules/tool", json!([])),
            group(
                "format",
                "grep -q good a.txt",
                json!(["sh", "node_modules/tool"])
            ),
        ]),
        &[("a.txt", "bad\n")],
    );
    assert!(!repo.check(&[]).0);
    let (ok, said) = repo.check(&["--fix"]);
    assert!(ok, "{said}");
    assert!(!repo.root().join("node_modules").exists());
}

#[test]
fn a_repair_leaves_no_link_in_the_project_however_it_ends() {
    let group = |fix: Value| {
        json!({"version":1,"groups":[{"id":"format","run":["grep","-q","good","a"],"fix":fix,
            "needs":["*"],"keep":["node_modules","tool.lock"],
            "first":["sh","-c","mkdir -p node_modules && echo 1 > tool.lock"]}]})
        .to_string()
    };
    let repo = Repo::new(
        json!([]),
        &[("a", "bad\n"), (".gitignore", "node_modules/\n")],
    );
    repo.write("checks.json", &group(json!(["sleep", "10"])));
    let clean = || repo.git(&["status", "--short"]) == " M checks.json\n";
    let link = repo.root().join("node_modules");
    let fixing = |signal: i32| {
        let mut spool = repo.start(&["--fix"]);
        let began = Instant::now();
        while !link.is_symlink() {
            assert!(began.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(10));
        }
        stop(&mut spool, signal);
        ended(&mut spool)
    };
    // It is stopped, and takes its link along.
    assert_eq!(fixing(libc::SIGINT), 130);
    assert!(clean() && !link.is_symlink());

    // Killed, it leaves the link. No later check stumbles over it, also when what it leads
    // to is gone. A link of somebody else stays.
    for built in [true, false] {
        fixing(libc::SIGKILL);
        assert!(link.is_symlink());
        if !built {
            fs::remove_dir_all(repo.memory().join("built/format/0")).unwrap();
        }
        assert!(!repo.check(&[]).0);
        assert!(clean() && !link.is_symlink());
    }
    std::os::unix::fs::symlink("elsewhere", &link).unwrap();
    assert!(repo.check(&["--list"]).0 && link.is_symlink());
    fs::remove_file(&link).unwrap();

    // What is kept can be a file, and no folder takes its place.
    let fix = "echo good > a; test ! -e tool.lock";
    repo.write("checks.json", &group(json!(["sh", "-c", fix])));
    let (ok, said) = repo.check(&["--fix"]);
    assert!(ok, "{said}");
    fs::remove_dir_all(repo.0.path().join("cache")).unwrap();
    repo.write("a", "bad\n");
    let (ok, said) = repo.check(&["--fix"]);
    assert!(ok, "{said}");
    assert!(!link.is_symlink() && !repo.root().join("tool.lock").exists());
}

#[test]
fn a_new_computer_hears_what_is_missing_before_anything_runs() {
    let groups = json!([
        {"id":"made","run":["sh","-c","touch ../../ran"],"needs":["a"]},
        {"id":"lint","run":["cargo","clippy"],"needs":["a"]},
        {"id":"ours","run":["./tool"],"needs":["a"]},
        {"id":"other","run":["no-such-tool"],"needs":["a"]}
    ]);
    let repo = Repo::new(groups, &[("a", "")]);
    let mut plan: Value =
        serde_json::from_slice(&fs::read(repo.root().join("checks.json")).unwrap()).unwrap();
    plan["tools"] = json!([
        ["cargo", "clippy", "--version"],
        ["node", "--new", "--version"]
    ]);
    repo.write("checks.json", &plan.to_string());
    // Only these are on the path. This Node is too old for the option.
    let bin = repo.0.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let real = |name: &str| {
        let path = std::env::var_os("PATH").unwrap();
        let mut dirs = std::env::split_paths(&path);
        dirs.find(|d| d.join(name).is_file()).unwrap().join(name)
    };
    for name in ["git", "sh"] {
        std::os::unix::fs::symlink(real(name), bin.join(name)).unwrap();
    }
    fs::write(bin.join("node"), "#!/bin/sh\nexit 9\n").unwrap();
    fs::set_permissions(bin.join("node"), PermissionsExt::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .arg("check")
        .current_dir(repo.root())
        .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
        .env("PATH", &bin)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8(out.stderr).unwrap();
    for part in [
        "cargo is missing. Install it with: curl",
        "`node --new --version` does not work here.",
        "no-such-tool is missing.",
    ] {
        assert!(said.contains(part), "{said}");
    }
    assert!(!said.contains("./tool") && !said.contains("git"), "{said}");
    assert_eq!(said.matches("cargo is missing").count(), 1, "{said}");
    assert!(!repo.0.path().join("ran").exists());
}

/// A project with two languages is checked where only one of them is installed.
#[test]
fn a_tool_that_only_other_checks_start_may_be_missing() {
    let repo = Repo::new(
        json!([
            {"id":"api","run":["sh","-c","no-such-tool test"],"needs":["a"]},
            {"id":"web","run":["true"],"needs":["b"]}
        ]),
        &[("a", ""), ("b", "")],
    );
    let mut plan: Value =
        serde_json::from_slice(&fs::read(repo.root().join("checks.json")).unwrap()).unwrap();
    plan["tools"] = json!([["no-such-tool", "--version"]]);
    repo.write("checks.json", &plan.to_string());
    let (ok, said) = repo.check(&["--only", "web"]);
    assert!(ok, "{said}");
    assert_eq!(said["ran"], 1);
    let missing = |args: &[&str], tool: &str| {
        let out = repo.spool(args).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success(), "{said}");
        assert!(said.contains(&format!("{tool} is missing.")), "{said}");
    };
    missing(&["--only", "api"], "no-such-tool");
    missing(&[], "no-such-tool");
    // One that no command names can still be what a check starts by itself.
    plan["tools"] = json!([["no-such-tool", "--version"], ["another", "--version"]]);
    repo.write("checks.json", &plan.to_string());
    missing(&["--only", "web"], "another");
    // Nor does a group for another system need its tools here.
    plan["tools"] = json!([["no-such-tool", "--version"]]);
    plan["groups"][0]["on"] = json!(["windows"]);
    repo.write("checks.json", &plan.to_string());
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
}

#[test]
fn a_shared_build_still_knows_what_a_test_names() {
    let repo = Repo::new(
        json!([{"id":"t","each":"{name}.rs","run":["sh","{name}.rs"],"needs":["*.rs"],"keep":["out"]}]),
        &[
            (
                "one.rs",
                "mod() { . ./$1.rs; }\nmod common;\ntest $two = 2\n",
            ),
            ("two.rs", "true\n"),
            ("common.rs", "two=2\n"),
        ],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    assert_eq!(repo.after("common.rs", "two=3\n"), ["t/common", "t/one"]);
    assert_eq!(repo.check(&[]).1["failed"][0]["id"], "t/one");
}

#[test]
fn a_test_also_gets_what_the_command_names_and_what_python_reads_on_the_way() {
    let repo = Repo::new(
        json!([{"id":"t","each":"tests/test_{name}.py","run":["python3","run.py","tests/test_{name}.py"],
            "needs":["**/*.py"]}]),
        &[
            (
                "run.py",
                "import glob, runpy, sys\nfor path in glob.glob('tests/conf*') + sys.argv[1:]: runpy.run_path(path)\n",
            ),
            ("tests/conftest.py", "\n"),
            ("tests/test_a.py", "import a\n"),
            ("tests/test_b.py", "import b\n"),
            ("a.py", "\n"),
            ("b.py", "\n"),
        ],
    );
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    assert_eq!(repo.after("a.py", "# More\n"), ["t/a"]);
    assert_eq!(repo.after("run.py", "# More\n"), ["t/a", "t/b"]);
    assert!(repo.check(&[]).0);
    assert_eq!(repo.after("tests/conftest.py", "# More\n"), ["t/a", "t/b"]);
}

#[test]
fn a_test_gets_the_settings_that_only_its_runner_reads() {
    // The runner takes what it finds, as pytest does with `pyproject.toml`.
    let run = "import sys; from pathlib import Path; own = Path('pyproject.toml')\n\
        sys.exit(own.exists() and 'strict' in own.read_text())";
    let group = json!([{"id":"t","each":"test_{name}.py","run":["python3","-c",run,"test_{name}.py"],
        "needs":["**/*.py","pyproject.toml","base.toml","other.toml"]}]);
    let repo = Repo::new(
        group,
        &[
            ("test_a.py", "import a\n"),
            ("test_b.py", ""),
            ("a.py", "OTHER = 'other.toml'\n"),
            ("pyproject.toml", "extend = 'base.toml'\n"),
            ("base.toml", ""),
            ("other.toml", ""),
        ],
    );
    let all = ["t/a", "t/b"];
    assert!(repo.check(&[]).0);
    // What a file names is found through that one, and belongs only to whoever leads to it.
    assert_eq!(repo.after("other.toml", "# new\n"), ["t/a"]);
    assert_eq!(repo.after("test_b.py", "# new\n"), all);
    assert!(repo.check(&[]).0);
    // Settings can name others, and these come along.
    assert_eq!(repo.after("base.toml", "# new\n"), all);
    assert!(repo.check(&[]).0);
    assert_eq!(repo.after("pyproject.toml", "strict = true\n"), all);
    let (ok, said) = repo.check(&[]);
    assert!(
        !ok && said["failed"].as_array().unwrap().len() == 2,
        "{said}"
    );
}

#[test]
fn a_check_creates_files_as_the_person_would() {
    let repo = Repo::new(
        json!([{"id":"a","run":["sh","-c","umask; exit 1"],"needs":["*.sh"]}]),
        FILES,
    );
    let out = Command::new("sh")
        .args(["-c", "umask 027; exec \"$0\" check"])
        .arg(env!("CARGO_BIN_EXE_spool"))
        .current_dir(repo.root())
        .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
        .output()
        .unwrap();
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["failed"][0]["end"], "0027");
}

/// Write a first plan, and find that it holds. Nothing if this disk does not
/// note what is read, because then every check gets every file.
fn drafted(repo: &Repo) -> Option<Value> {
    let (ok, said) = repo.check(&["--write"]);
    assert!(ok && said["status"] == "written", "{said}");
    let (ok, again) = repo.check(&[]);
    assert!(ok && again["ran"] == 0 && again["known"] != 0, "{again}");
    let noted = !said.to_string().contains("this disk does not note");
    // Linux can be told not to. The disks of a Mac always do.
    assert!(noted || !cfg!(target_os = "macos"));
    noted.then_some(said)
}

/// Here are stand-ins for the tools. Each wants `HOME`, as the real ones do for their packages, and
/// reads the code.
#[test]
fn a_project_without_a_test_gets_the_command_that_will_run_its_first_one() {
    let code = "def level(n):\n    return n > 10\n";
    let script = "export const level = n => n > 10\n";
    let default = r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#;
    let vitest = r#"{"devDependencies":{"vitest":"3"}}"#;
    let until = "sh -c python3 -m unittest || test $? -eq 5";
    for (files, run) in [
        (&[("level.py", code)][..], Some(until)),
        (&[("a/__init__.py", ""), ("a/level.py", code)], Some(until)),
        // `unittest` would not find one there.
        (&[("a/level.py", code)], None),
        (
            &[("package.json", default), ("src/level.js", script)],
            Some("node --test"),
        ),
        (&[("package.json", vitest), ("src/level.js", script)], None),
        (
            &[
                ("package.json", "{}"),
                ("src/level.js", script),
                ("src/b.ts", ""),
            ],
            None,
        ),
        (
            &[("src/level.js", script), ("test/level.js", "throw 1\n")],
            None,
        ),
        // A script beside something else.
        (
            &[("Gemfile", ""), ("level.py", code), ("level.js", script)],
            None,
        ),
        (
            &[("Makefile", "test:\n\tfalse\n"), ("level.py", code)],
            None,
        ),
    ] {
        let repo = Repo::plain(files);
        let node = "#!/bin/sh\ntest \"$1\" = --version || { find . -name '*.js' -path '*test*' | grep . && exit 1; echo '# tests 0'; }\n";
        repo.program("node", node);
        repo.program("npm", "#!/bin/sh\nexit 1\n");
        let (_, said) = repo.check(&["--write"]);
        let Some(run) = run else {
            assert_eq!(said["status"], "nothing found", "{files:?}: {said}");
            continue;
        };
        let found = &said["checks"][0];
        assert_eq!(found["runs"], run, "{files:?}: {said}");
        let note = found["note"].as_str().unwrap();
        assert!(
            note.contains("no test here yet") && note.contains("spool improve draft"),
            "{note}"
        );
    }

    // Once there is one, it counts, and a failure does.
    let repo = Repo::plain(&[("level.py", code)]);
    assert!(repo.check(&["--write"]).0);
    assert!(repo.check(&[]).0);
    let test = |want: &str| {
        format!(
            "import unittest\nfrom level import level\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertIs(level(10), {want})\n"
        )
    };
    repo.write("test_level.py", &test("True"));
    assert!(!repo.check(&[]).0);
    repo.write("test_level.py", &test("False"));
    assert!(repo.check(&[]).0);
}

#[test]
fn a_first_plan_has_the_usual_tests_of_each_language() {
    let java = [
        ("src/main/java/Mean.java", "\n"),
        ("src/test/java/MeanTest.java", "\n"),
    ];
    let phpunit = r#"{"require-dev":{"phpunit/phpunit":"^11"}}"#;
    let rake = "require \"rake/testtask\"\nRake::TestTask.new\n";
    type Row<'a> = (&'a [(&'a str, &'a str)], &'a str, &'a str);
    let cmake = "project(sums CXX)\nenable_testing()\n";
    let script = r#"{"scripts":{"test":["@php tests/run.php","@lint"],"lint":"php -l src"}}"#;
    let rows: [Row; 17] = [
        (
            &[("CMakeLists.txt", cmake), ("src/mean.cpp", "\n")],
            "sh -c cmake -S . -B build && cmake --build build --parallel 4 && \
             ctest --test-dir build --output-on-failure",
            "",
        ),
        (
            &[("meson.build", "\n"), ("build/mean.c", "\n")],
            "sh -c meson setup build-tests && meson test -C build-tests --print-errorlogs",
            "",
        ),
        (
            &[("deno.json", "{}"), ("src/mean.ts", "\n")],
            "deno test",
            "",
        ),
        (
            &[
                ("deno.json", r#"{"tasks":{"test":"deno test -A"}}"#),
                ("src/mean.ts", "\n"),
            ],
            "deno task test",
            "",
        ),
        (
            &[
                (
                    "pubspec.yaml",
                    "dependencies:\n  flutter:\n    sdk: flutter\n",
                ),
                ("lib/mean.dart", "\n"),
            ],
            "flutter test",
            "flutter pub get",
        ),
        (&[("pom.xml", "\n")], "mvn -B test", ""),
        (&[("pom.xml", "\n"), ("mvnw", "")], "./mvnw -B test", ""),
        (&[("build.gradle.kts", "\n")], "gradle test --no-daemon", ""),
        (
            &[("settings.gradle", "\n"), ("gradlew", "")],
            "./gradlew test --no-daemon",
            "",
        ),
        (
            &[("Sums.sln", "\n"), ("src/Mean.cs", "\n")],
            "dotnet test",
            "",
        ),
        (
            &[("Package.swift", "\n"), ("Sources/Mean.swift", "\n")],
            "swift test",
            "",
        ),
        (
            &[("mix.exs", "\n"), ("lib/mean.ex", "\n")],
            "mix test",
            "mix deps.get",
        ),
        (
            &[("composer.json", phpunit), ("src/Mean.php", "\n")],
            "php vendor/bin/phpunit",
            "composer install --no-interaction --no-progress",
        ),
        (
            &[("composer.json", script), ("src/Mean.php", "\n")],
            "composer test",
            "composer install --no-interaction --no-progress",
        ),
        (
            &[
                ("lib/Mean.pm", "\n"),
                ("t/mean.t", "\n"),
                (
                    "Makefile.PL",
                    "use ExtUtils::MakeMaker;\nWriteMakefile(A => 1);\n",
                ),
            ],
            "prove -lr t",
            "",
        ),
        (
            &[
                ("Gemfile", "\n"),
                ("lib/mean.rb", "\n"),
                ("spec/mean_spec.rb", "\n"),
            ],
            "bundle exec rspec",
            "",
        ),
        (
            &[
                ("Rakefile", rake),
                ("lib/mean.rb", "\n"),
                ("test/mean_test.rb", "\n"),
            ],
            "rake test",
            "",
        ),
    ];
    let tool = "#!/bin/sh\ntest \"$*\" = --version && exit\ntest -n \"$HOME\" || exit 3\n\
        case $* in *deps.get) mkdir -p deps _build ;; install*) mkdir -p vendor/bin ;;\n\
        *) find . -type f -exec cat {} + > /dev/null ;; esac\n";
    for (files, run, first) in rows {
        let more = if files[0].0.contains(['p', 'g']) && first.is_empty() {
            &java[..]
        } else {
            &[]
        };
        let repo = Repo::plain(&[files, more].concat());
        for (name, text) in files.iter().filter(|(_, text)| text.is_empty()) {
            assert!(text.is_empty());
            repo.write(name, tool);
            let at = repo.root().join(name);
            fs::set_permissions(at, fs::Permissions::from_mode(0o755)).unwrap();
        }
        repo.git(&["add", "-A"]);
        for name in [
            "mvn", "gradle", "dotnet", "swift", "mix", "php", "composer", "bundle", "rake",
            "cmake", "ctest", "meson", "deno", "flutter", "prove",
        ] {
            repo.program(name, tool);
        }
        let home = [("HOME", repo.0.path().to_str().unwrap())];
        let (ok, said) = repo.check_with(&home, &repo.root(), &["--write"]);
        assert!(ok && said["status"] == "written", "{run}: {said}");
        let plan = fs::read(repo.root().join("checks.json")).unwrap();
        let plan: Value = serde_json::from_slice(&plan).unwrap();
        let words = |key: &str| {
            let words = plan["groups"][0][key].as_array().into_iter().flatten();
            words
                .map(|word| word.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            (words("run"), words("first")),
            (run.into(), first.into()),
            "{said}"
        );
        assert_eq!(plan["groups"].as_array().unwrap().len(), 1, "{said}");
    }
}

fn ids(said: &Value) -> Vec<&str> {
    let rows = said["checks"].as_array().unwrap().iter();
    rows.map(|r| r["id"].as_str().unwrap()).collect()
}

fn left<'a>(said: &'a Value, run: &str) -> &'a str {
    let mut rows = said["left_out"].as_array().unwrap().iter();
    let row = rows.find(|r| r["runs"] == run);
    row.unwrap_or_else(|| panic!("{run}: {said}"))["why"]
        .as_str()
        .unwrap()
}

#[test]
fn a_first_plan_for_rust_also_counts_what_is_new() {
    let repo = Repo::plain(&[
        (
            "Cargo.toml",
            "[package]\nname = \"sums\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "Cargo.lock",
            "version = 3\n\n[[package]]\nname = \"sums\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn sum(one: u8, two: u8) -> u8 {\n    one + two\n}\n",
        ),
        (
            "tests/one.rs",
            "#[test]\nfn one() {\n    assert_eq!(sums::sum(1, 2), 3);\n}\n",
        ),
        ("web/index.js", "1\n"),
        ("README.md", "# Sums\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: |\n      cargo fmt --all -- --check\n      cargo test --verbose\n      ./deploy.sh\n",
        ),
        ("deploy.sh", "touch ../deployed\n"),
    ]);
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["cargo-fmt", "cargo-test"]);
    assert!(!repo.0.path().join("deployed").exists());
    assert!(!repo.keeps("cargo-fmt") && repo.keeps("cargo-test"));
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    for part in [
        "  \"tools\": [\n    [\"rustc\", \"--version\"],\n    [\"cargo\", \"fmt\", \"--version\"]\n  ],",
        "\n      \"fix\": [\"cargo\", \"fmt\", \"--all\"],\n",
        "\n      \"needs\": [\"**\", \"!.github/**\", \"!web/**\", \"!**/*.md\", \"!checks.json\"],\n",
        "\n      \"keep\": [\"target\"],\n",
    ] {
        assert!(plan.contains(part), "{part}: {plan}");
    }
    assert_eq!(repo.after("README.md", "More\n"), [""; 0]);
    assert_eq!(repo.after("web/index.js", "2\n"), [""; 0]);
    // Settings that were not there when the list was made.
    let both = ["cargo-fmt", "cargo-test"];
    assert_eq!(repo.after("rustfmt.toml", "max_width = 30\n"), both);
    assert_eq!(repo.check(&[]).1["failed"][0]["id"], "cargo-fmt");
    // It says how to repair what it finds.
    assert!(repo.check(&["--fix"]).0);
}

#[test]
fn a_first_plan_for_python_tests_this_project_and_not_an_installed_copy() {
    let python = Command::new("sh")
        .args(["-c", "command -v python3"])
        .output()
        .unwrap();
    let python = String::from_utf8(python.stdout).unwrap();
    let project = |code: &str| {
        let repo = Repo::plain(&[
            ("pyproject.toml", "[tool.pytest.ini_options]\n"),
            (
                &format!("{code}/words/__init__.py"),
                "from .slug import slug\n",
            ),
            (
                &format!("{code}/words/slug.py"),
                "def slug(text): return text.lower()\n",
            ),
            (
                "tests/test_words.py",
                "import glob, words\nfor case in glob.glob('cases/*'): assert words.slug(open(case).read()) == 'a'\n",
            ),
            ("cases/one", "A"),
            ("docs/index.md", "Words\n"),
        ]);
        let lib = repo.0.path().join("lib");
        fs::create_dir_all(lib.join("words")).unwrap();
        fs::write(lib.join("words/__init__.py"), "slug = str.lower\n").unwrap();
        let pytest = "import glob, runpy, sys\nif '--version' in sys.argv: sys.exit()\n\
            sys.path[:1] = ['src'] if 'pythonpath=src' in sys.argv else []\n\
            for path in glob.glob('tests/**/*.py', recursive=True): runpy.run_path(path)\n";
        fs::write(lib.join("pytest.py"), pytest).unwrap();
        let (lib, python) = (lib.display(), python.trim());
        let text = format!("#!/bin/sh\nPYTHONPATH={lib} exec {python} \"$@\"\n");
        repo.program("python3", &text);
        repo
    };
    let repo = project("src");
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["pytest"]);
    assert_eq!(said["checks"][0]["from"], "pyproject.toml");
    assert_eq!(repo.after("docs/index.md", "More\n"), [""; 0]);
    // The code, the data and tests in a new folder. None may pass unseen.
    for (path, text) in [
        ("src/words/slug.py", "slug = str\n"),
        ("cases/two", "B"),
        ("tests/deep/test_new.py", "assert False\n"),
    ] {
        let was = fs::read(repo.root().join(path));
        assert_eq!(repo.after(path, text), ["pytest"]);
        assert!(!repo.check(&[]).0, "{path}");
        match was {
            Ok(was) => fs::write(repo.root().join(path), was).unwrap(),
            Err(_) => fs::remove_file(repo.root().join(path)).unwrap(),
        }
        assert_eq!(repo.check(&[]).1["ran"], 0);
    }

    // Nothing says where the code of this one is.
    let (_, said) = project("lib").check(&["--write"]);
    assert_eq!(said["status"], "nothing found");
    assert!(left(&said, "python3 -m pytest").contains("without opening"));
}

#[test]
fn a_first_plan_for_go_takes_the_targets_of_the_makefile() {
    let repo = Repo::plain(&[
        ("go.mod", "module example.com/sums\n"),
        ("sums.go", "package sums\n"),
        ("deep/deep_test.go", "package deep\n"),
        ("README.md", "# Sums\n"),
        (
            "Makefile",
            "GO := go\ntest-all:\n\ttouch ../all\nlint: ; sh lint.sh\nvet: go.mod\n\t$(GO) vet ./...\n\
             release: vet\n\ttouch ../released\ncheck: ; go test ./...\n",
        ),
        ("lint.sh", "echo no such linter\nexit 3\n"),
        ("check/check.go", "package check\n"),
    ]);
    repo.program(
        "go",
        "#!/bin/sh\ncase \"$*\" in\n'mod download') exec cat go.mod ;;\n\
         *' ./...') test -e $0.tried || { touch $0.tried; exit 1; }\n\
         find . -name '*.go' -exec cat {} + && exec cat go.mod ;;\nesac\n",
    );
    let Some(said) = drafted(&repo) else { return };
    // The first one failed at first.
    assert_eq!(ids(&said), ["make-vet", "go-test"]);
    assert!(left(&said, "make lint").contains("fails here"));
    // There is a folder of this name, so `make` sees nothing to do.
    assert!(left(&said, "make check").contains("without opening"));
    let rows = said["left_out"].as_array().unwrap();
    let lint = rows.iter().find(|r| r["runs"] == "make lint").unwrap();
    assert!(lint["end"].as_str().unwrap().contains("no such linter"));
    for made in ["all", "released"] {
        assert!(!repo.0.path().join(made).exists());
    }
    assert_eq!(repo.after("README.md", "More\n"), [""; 0]);
    let both = ["go-test", "make-vet"];
    let mut again = repo.after("new/new.go", "package new\n");
    again.sort();
    assert_eq!(again, both);
}

#[test]
fn a_first_plan_for_node_starts_only_scripts_that_check() {
    let package = json!({"scripts":{
        "test":"for t in test/*.sh; do sh $t || exit 1; done",
        "lint":"cat lib/*.js", "check":"npm run lint && npm test", "lint:fix":"touch ../fixed",
        "test:site":"npm run site", "site":"hack/site",
        "test:unit":"sh unit.sh", "check:diff":"git diff", "test:none":"true"},
        "devDependencies":{"tool":"1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}"),
        (".npmrc", "\n"),
        ("vendor/tool", "x\n"),
        ("lib/a.js", "a\n"),
        ("test/a.sh", "grep -q a lib/a.js && test -e made/tool.md\n"),
        ("test/b.sh", "test -d node_modules/tool\n"),
        ("unit.sh", "exit 1\n"),
        (
            "hack/site",
            "#!/bin/sh\ntouch ../deployed\nsh hack/more.sh\n",
        ),
        ("hack/more.sh", "gh release list\n"),
        ("made/tool.md", "x\n"),
        ("README.md", "# A\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: npm ci --ignore-scripts\n",
        ),
    ]);
    let site = repo.root().join("hack/site");
    fs::set_permissions(site, fs::Permissions::from_mode(0o755)).unwrap();
    repo.program(
        "npm",
        "#!/bin/sh\ncat package.json .npmrc > /dev/null\ncase $* in\n'ci --ignore-scripts') cat package-lock.json vendor/tool; exec mkdir -p node_modules/tool ;;\n\
         run*) shift ;;\nesac\nexec sh -c \"$(python3 -c 'import json, sys\n\
         print(json.load(open(\"package.json\"))[\"scripts\"][sys.argv[1]])' $1)\"\n",
    );
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["npm-lint", "npm-test"]);
    assert!(left(&said, "npm run check").contains("starts other checks"));
    assert!(left(&said, "npm run test:site").contains("more than check: gh"));
    assert!(left(&said, "npm run test:unit").contains("fails here"));
    assert!(left(&said, "npm run check:diff").contains("asks for Git"));
    assert!(left(&said, "npm run test:none").contains("without opening"));
    for made in ["fixed", "deployed"] {
        assert!(!repo.0.path().join(made).exists());
    }
    // Packages come the way the project's own workflow gets them.
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    let first = "\"first\": [\"npm\", \"ci\", \"--ignore-scripts\"],\n      \
        \"first_needs\": [\".npmrc\", \"package-lock.json\", \"package.json\", \"vendor/tool\"],\n      \
        \"keep\": [\"node_modules\"],";
    assert_eq!(plan.matches(first).count(), 2, "{plan}");
    // One of them only looks whether a file is there. No disk notes that, so it
    // fails with too few and gets all.
    let note = said["checks"][1]["note"].as_str().unwrap();
    assert!(note.contains("every file"), "{note}");
    assert_eq!(repo.after("README.md", "More\n"), ["npm-test"]);
    // One needs this itself, and both to get their packages.
    for path in ["lib/a.js", "vendor/tool"] {
        assert!(repo.check(&[]).0);
        assert_eq!(repo.after(path, "more\n"), ["npm-lint", "npm-test"]);
    }
}

#[test]
fn a_first_plan_names_a_broken_package_and_still_finds_the_rest() {
    let repo = Repo::plain(&[
        ("package.json", "{\"scripts\":{\"test\""),
        ("web/package.json", "[]\n"),
        ("Makefile", "test:\n\tcat a\n"),
        ("a", "\n"),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && ids(&said) == ["make-test"], "{said}");
    assert!(left(&said, "package.json").contains("not a JSON object"));
}

/// Old Notepad and PowerShell 5 write one, and npm passes over it.
#[test]
fn the_mark_that_windows_puts_in_front_of_a_file_is_no_part_of_it() {
    let scripts = json!({"scripts":{"test":"cat a"}});
    let repo = Repo::plain(&[("package.json", &format!("\u{feff}{scripts}")), ("a", "\n")]);
    let (ok, said) = repo.check(&["--write"]);
    assert!(ok && ids(&said) == ["npm-test"], "{said}");
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    repo.write("checks.json", &format!("\u{feff}{plan}"));
    let (ok, said) = repo.check(&["--all"]);
    assert!(ok && said["ran"] == 1, "{said}");
}

/// Old projects have such names, and only Linux keeps them.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf_8_stops_only_a_check_that_needs_it() {
    use std::os::unix::ffi::OsStrExt;
    let group = |id: &str, needs: &str| json!({"id":id,"run":["true"],"needs":[needs]});
    let repo = Repo::new(
        json!([group("some", "*.py"), group("all", "**")]),
        &[("a.py", "")],
    );
    let odd = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
    fs::write(repo.root().join(odd), "").unwrap();
    for committed in [false, true] {
        if committed {
            repo.git(&["add", "-A"]);
            repo.git(&["commit", "-qm", "Add it"]);
        }
        let (ok, said) = repo.check(&["--all"]);
        assert!(!ok && said["ran"] == 2, "{said}");
        let failed = said["failed"].as_array().unwrap();
        assert_eq!((failed.len(), &failed[0]["id"]), (1, &json!("all")));
        assert_eq!(failed[0]["error"], r"unsupported file name: caf\xe9.txt");
    }
}

#[test]
fn a_first_plan_names_a_package_whose_scripts_field_is_not_an_object() {
    let repo = Repo::plain(&[
        ("package.json", "{\"scripts\":[\"cat a\"]}\n"),
        ("Makefile", "test:\n\tcat a\n"),
        ("a", "\n"),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && ids(&said) == ["make-test"], "{said}");
    assert!(left(&said, "package.json").contains("`scripts` is not a JSON object"));
}

#[test]
fn a_first_plan_keeps_valid_scripts_when_one_is_not_a_string() {
    let package = json!({"scripts":{"test":"cat a","note":["not a string"],"empty":null}});
    let repo = Repo::plain(&[("package.json", &package.to_string()), ("a", "\n")]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && ids(&said) == ["npm-test"], "{said}");
}

#[test]
fn a_first_plan_leaves_out_what_watches_by_its_short_option() {
    // For npm the same option names a workspace.
    let package = json!({"scripts":{"test":"tsc -w","check":"npm run tsc -w web"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: npx mocha -w\n",
        ),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && ids(&said) == ["npm-check"], "{said}");
    for run in ["npm run test", "npx mocha -w"] {
        assert_eq!(left(&said, run), "It never ends");
    }
}

#[test]
fn a_first_plan_leaves_out_what_writes_snapshots_again_by_its_short_option() {
    // By it Mocha only names a style, so that one stays.
    let repo = Repo::plain(&[(
        ".github/workflows/ci.yml",
        "steps:\n  - run: |\n      npx jest -u\n      npx vitest run -u\n      \
             bun test -u\n      npx mocha -u tdd\n",
    )]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && ids(&said) == ["mocha"], "{said}");
    for run in ["npx jest -u", "npx vitest run -u", "bun test -u"] {
        assert_eq!(left(&said, run), "It can change files");
    }
}

#[test]
fn a_first_plan_runs_no_tests_twice_that_make_starts_in_a_folder() {
    let with = |makefile: &str| {
        let repo = Repo::plain(&[
            ("Makefile", makefile),
            ("engine/Cargo.toml", ""),
            ("engine/src/lib.rs", "\n"),
            ("a", "\n"),
        ]);
        let text = "#!/bin/sh\ncase $* in test*) find . -name '*.rs' -exec cat {} + ;; esac\n";
        repo.program("cargo", text);
        repo
    };
    let usual = "cargo test --manifest-path engine/Cargo.toml";
    let repo = with("test:\n\tcd engine && cargo test\n");
    // Nothing ran, so nobody knows yet.
    let said = repo.check(&["--write", "--list"]).1;
    assert_eq!(ids(&said), ["make-test"], "{said}");
    assert!(left(&said, usual).contains("only if"), "{said}");
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["make-test"], "{said}");
    assert_eq!(said["left_out"], json!([]));
    // Where `make test` is about something else or fails, they are still tried. To look at the
    // code is not to test it.
    for (makefile, all) in [
        ("test:\n\tcat a\n", &["make-test", "cargo-test-engine"][..]),
        ("test:\n\texit 1\n", &["cargo-test-engine"]),
        (
            "test:\n\tcat a\nlint:\n\tcat engine/src/lib.rs\n",
            &["make-test", "make-lint", "cargo-test-engine"],
        ),
    ] {
        let said = drafted(&with(makefile)).unwrap();
        assert_eq!(ids(&said), all, "{said}");
    }
}

#[test]
fn a_first_plan_keeps_no_build_of_a_check_that_opens_no_code() {
    // Each target may use Cargo, so each has a build.
    let repo = Repo::plain(&[
        ("Makefile", "test:\n\ttrue\nlint:\n\tcat a\n"),
        ("Cargo.toml", ""),
        ("a", "\n"),
    ]);
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["make-lint"]);
    assert!(left(&said, "make test").contains("without opening"));
    assert!(!repo.keeps("make-test") && repo.keeps("make-lint"));
}

#[test]
fn a_first_plan_leaves_nothing_else_behind_and_never_writes_over_one() {
    // Each target may use Cargo, so each has a build. Two of them are the same.
    let repo = Repo::plain(&[
        (
            "Makefile",
            "check:\n\texit 1\ntest:\n\tcat a\nlint:\n\tcat a\n",
        ),
        ("Cargo.toml", ""),
        ("a", "\n"),
    ]);
    let plan = || fs::read(repo.root().join("checks.json")).unwrap();
    // To look first starts nothing and writes nothing.
    let (ok, said) = repo.check(&["--write", "--list"]);
    let all = ["make-check", "make-test", "make-lint"];
    assert!(ok && ids(&said) == all && said["told"] == "", "{said}");
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    let mut before = vec![];
    // Also when somebody starts again.
    for _ in 0..2 {
        let (ok, said) = repo.check(&["--write"]);
        assert!(ok && ids(&said) == ["make-test", "make-lint"], "{said}");
        assert!(said["told"].as_str().unwrap().contains("Trying make check"));
        assert_eq!(repo.git(&["status", "--porcelain"]), "?? checks.json\n");
        let there = all.map(|id| repo.keeps(id));
        assert_eq!(there, [false, true, false]);
        before = plan();
        fs::remove_file(repo.root().join("checks.json")).unwrap();
    }
    fs::write(repo.root().join("checks.json"), &before).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["check", "--write"])
        .current_dir(repo.root())
        .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("stays as it is"));
    assert_eq!(plan(), before);

    let repo = Repo::plain(FILES);
    for args in [&["--write", "--list"][..], &["--write"]] {
        let (_, said) = repo.check(args);
        assert_eq!(said["status"], "nothing found", "{args:?}");
        let note = said["note"].as_str().unwrap();
        assert!(note.contains("/docs/checks.md#what-the-file-says"));
    }
    assert!(!repo.root().join("checks.json").exists());

    // Without its packages it is not the check that fails.
    let package = json!({"scripts":{"test":"cat a"},"devDependencies":{"b":"1"}});
    let repo = Repo::plain(&[("package.json", &package.to_string())]);
    repo.program("npm", "#!/bin/sh\necho offline\nexit 1\n");
    let (_, said) = repo.check(&["--write", "--list"]);
    assert_eq!(said["checks"][0]["runs"], "npm run test");
    assert_eq!(said["checks"][0]["first"], "npm install --no-package-lock");
    let (_, said) = repo.check(&["--write"]);
    let why = "npm install --no-package-lock fails here";
    assert_eq!(left(&said, "npm run test"), why);
    assert_eq!(said["left_out"][0]["end"], "offline");
}

#[test]
fn a_first_plan_asks_a_tool_for_its_version_once() {
    let repo = Repo::plain(&[
        ("go.mod", "module example.com/sums\n"),
        ("sums.go", "package sums\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: |\n      go vet ./...\n      go test ./...\n",
        ),
    ]);
    let calls = repo.0.path().join("calls");
    let text = format!(
        "#!/bin/sh\ncase \"$*\" in\n--version) echo \"$*\" >> '{}'; exit 1 ;;\n\
         version) echo 'go version go1.22' ;;\n'mod download') exec cat go.mod ;;\n\
         *) exec cat sums.go go.mod ;;\nesac\n",
        calls.display()
    );
    repo.program("go", &text);
    let (ok, said) = repo.check(&["--write"]);
    assert!(ok && said["status"] == "written", "{said}");
    assert_eq!(ids(&said), ["go-vet", "go-test"]);
    let calls = fs::read_to_string(&calls).unwrap();
    assert_eq!(calls.lines().count(), 1, "{calls}");
}

#[test]
fn a_first_plan_for_uv_and_poetry_runs_their_workflow_checks() {
    let repo = Repo::plain(&[
        ("pyproject.toml", "[tool.pytest.ini_options]\n"),
        ("src/words.py", "slug = str.lower\n"),
        ("tests/test_words.py", "assert True\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: |\n      uv run ruff check\n      uv run ruff format --check\n      \
             uv run ruff format\n      poetry run pytest\n",
        ),
    ]);
    for tool in ["uv", "poetry"] {
        repo.program(
            tool,
            "#!/bin/sh\nexec cat src/words.py tests/test_words.py\n",
        );
    }
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["ruff-check", "ruff-format", "pytest"]);
    assert_eq!(left(&said, "uv run ruff format"), "It can change files");
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    assert!(
        plan.contains("\"fix\": [\"uv\", \"run\", \"ruff\", \"format\"]"),
        "{plan}"
    );
}

#[test]
fn a_first_plan_knows_code_whose_name_only_contains_the_word_test() {
    let repo = Repo::plain(&[
        ("pytest.ini", "[pytest]\n"),
        ("latest.py", "\n"),
        ("manage.py", "\n"),
    ]);
    repo.program(
        "python3",
        "#!/bin/sh\ncase \"$*\" in *--version) echo 1; exit ;; esac\nexec cat latest.py\n",
    );
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["pytest"]);
}

#[test]
fn a_first_plan_list_shows_the_prepared_pytest_command() {
    let repo = Repo::plain(&[
        ("pyproject.toml", "[tool.pytest.ini_options]\n"),
        ("src/words/__init__.py", ""),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(
        said["checks"][0]["runs"],
        "python3 -m pytest -o pythonpath=src"
    );
}

#[test]
fn a_first_plan_leaves_no_test_of_python_unseen() {
    let case = "import unittest\nclass T(unittest.TestCase):\n    def test_a(self): pass\n";
    let plain = "from unittest import mock\ndef test_b():\n    assert mock\n";
    let look = |more: &[(&str, &str)]| {
        let repo = Repo::plain(&[&[("tests/test_a.py", case)], more].concat());
        let (ok, said) = repo.check(&["--write", "--list"]);
        assert!(ok, "{said}");
        let runs = said["checks"][0]["runs"].as_str().unwrap().to_owned();
        assert_eq!(said["checks"].as_array().unwrap().len(), 1, "{said}");
        let left = said["left_out"].as_array().unwrap().iter();
        let why = |row: &Value| format!("{}: {}", row["runs"], row["why"]).replace('"', "");
        (runs, left.map(why).collect::<Vec<_>>())
    };
    let unittest = "python3 -m unittest discover -s tests".to_owned();
    assert_eq!(look(&[]), (unittest.clone(), vec![]));
    for file in [
        ("tests/test_b.py", plain),
        (
            "tests/unit/test_b.py",
            "class TestB:\n    def test_b(self): pass\n",
        ),
        ("tests/conftest.py", ""),
        ("requirements-dev.txt", "black\npytest>=8\n"),
    ] {
        assert_eq!(
            look(&[file]),
            ("python3 -m pytest".into(), vec![]),
            "{file:?}"
        );
    }
    // What belongs to an example does not decide for all.
    let left = "examples/app/test_b.py: Only pytest finds this test".to_owned();
    let example = look(&[("examples/app/test_b.py", plain)]);
    assert_eq!(example, (unittest.clone(), vec![left]));
    // It looks only into folders that are packages.
    let deep = [
        ("tests/unit/test_c.py", case),
        ("tests/unit/test_d.py", case),
    ];
    let left =
        "tests/unit/test_c.py and 1 more beside it: None of the commands here finds this test";
    assert_eq!(look(&deep), (unittest.clone(), vec![left.to_owned()]));
    let package = [&deep[..], &[("tests/unit/__init__.py", "")]].concat();
    assert_eq!(look(&package), (unittest, vec![]));
}

#[test]
fn a_first_plan_takes_no_test_of_an_installed_copy_and_tries_what_else_is_usual() {
    let repo = Repo::plain(&[
        ("src/rows.py", "def total(rows): return sum(rows)\n"),
        (
            "tests/test_rows.py",
            "import unittest, rows\nclass T(unittest.TestCase):\n    \
             def test_a(self): self.assertEqual(rows.total([1, 2]), 3)\n",
        ),
        ("go.mod", "module a\n"),
        ("main.go", "package main\n"),
        ("data/a.txt", "1\n"),
        ("site/a.md", "1\n"),
    ]);
    // As after `pip install -e .`, the tests find the code in the folder of the person.
    let make = format!(
        "test:\n\tPYTHONPATH={}/src python3 -B -m unittest discover -s tests\n",
        repo.root().display()
    );
    repo.write("Makefile", &make);
    repo.git(&["add", "-A"]);
    repo.program(
        "go",
        "#!/bin/sh\ncat main.go go.mod >/dev/null\necho \"?  a [no test files]\"\n",
    );
    let Some(said) = drafted(&repo) else { return };
    assert!(left(&said, "make test").contains("without opening any of the code"));
    let run = "python3 -m unittest discover -s tests";
    assert!(left(&said, run).contains("fails here"), "it needs the path");
    assert_eq!(ids(&said), ["go-test"]);
    let note = said["checks"][0]["note"].as_str().unwrap();
    assert!(note.contains("no test here"), "{note}");
    // A test can look for data by its folder. Prose is for people.
    assert_eq!(repo.after("data/b.txt", "2\n"), ["go-test"]);
    assert!(repo.check(&[]).0);
    assert_eq!(repo.after("site/a.md", "2\n"), [""; 0]);
}

#[test]
fn a_first_plan_installs_the_packages_of_a_folder_there() {
    let repo = Repo::plain(&[
        (
            "front/package.json",
            r#"{"scripts":{"test":"tool a.js"},"devDependencies":{"tool":"1"}}"#,
        ),
        ("front/package-lock.json", "{}"),
        ("front/a.js", "1\n"),
        ("back/a.py", "1\n"),
    ]);
    repo.program(
        "npm",
        "#!/bin/sh\ncase \"$*\" in\n'ci --prefix front') cat front/package.json front/package-lock.json > /dev/null\n\
         mkdir -p front/node_modules/tool ;;\n'--prefix front run test') cat front/package.json front/a.js > /dev/null\n\
         test -d front/node_modules/tool ;;\n*) exit 1 ;;\nesac\n",
    );
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["npm-front-test"]);
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    assert!(
        plan.contains("\"keep\": [\"front/node_modules\"]"),
        "{plan}"
    );
    assert!(plan.contains("\"front/package-lock.json\""), "{plan}");
    // It works in its own folder.
    assert_eq!(repo.after("back/a.py", "2\n"), [""; 0]);
    assert_eq!(repo.after("front/a.js", "2\n"), ["npm-front-test"]);
}

/// The list has room for 64 checks, and here are 80 packages.
#[test]
fn a_first_plan_has_one_row_for_many_packages_that_are_alike() {
    let mut files = vec![
        ("libs/core/c.go".to_owned(), "1\n"),
        ("libs/README.md".into(), "1\n"),
    ];
    for n in 10..90 {
        files.push((format!("libs/p{n}/go.mod"), "module p\n"));
        files.push((format!("libs/p{n}/docs/a.md"), "1\n"));
        let code = match n {
            88 => "broken\n",
            89 => "import p15\n",
            _ => "1\n",
        };
        files.push((format!("libs/p{n}/a.go"), code));
    }
    let files: Vec<_> = files.iter().map(|(name, text)| (&**name, *text)).collect();
    let repo = Repo::plain(&files);
    repo.program(
        "go",
        "#!/bin/sh\ncase \"$*\" in version | *download) exit ;; -C*test*) ;; *) exit 1 ;; esac\n\
         cd \"$2\" && cat go.mod ../core/c.go > /dev/null || exit 1\n\
         case $(cat a.go) in *p15*) cat ../p15/a.go > /dev/null ;; *broken*) exit 1 ;; esac\n",
    );
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["go-test-libs", "go-test-libs-p89"]);
    let row = &said["checks"][0];
    assert_eq!(row["runs"], "go -C libs/{name} test ./...");
    assert_eq!(row["packages"], 78);
    let why = left(&said, "go -C libs/p88 test ./...");
    assert!(why.contains("fails here"), "{why}");
    // Each one runs for its own files, and all of them for what they share.
    assert_eq!(repo.after("libs/p40/a.go", "2\n"), ["go-test-libs/p40"]);
    repo.git(&["checkout", "-q", "."]);
    assert_eq!(
        repo.after("libs/p15/a.go", "2\n"),
        ["go-test-libs/p15", "go-test-libs-p89"]
    );
    repo.git(&["checkout", "-q", "."]);
    for other in ["libs/p40/docs/a.md", "libs/p88/a.go", "libs/README.md"] {
        assert_eq!(repo.after(other, "2\n"), [""; 0], "{other}");
    }
    repo.git(&["checkout", "-q", "."]);
    assert_eq!(repo.after("libs/core/c.go", "2\n").len(), 79);
    repo.git(&["checkout", "-q", "."]);
    // A new one has its check at once.
    repo.write("libs/new/go.mod", "module new\n");
    assert_eq!(repo.after("libs/new/a.go", "1\n"), ["go-test-libs/new"]);
    // Nobody can ask for files of one package where no check is for it.
    let plan = fs::read_to_string(repo.root().join("checks.json")).unwrap();
    repo.write(
        "checks.json",
        &plan.replace("\"each\": \"libs/{name}/go.mod\",", ""),
    );
    let said = repo.spool(&["--list"]).output().unwrap();
    let said = String::from_utf8_lossy(&said.stderr).into_owned();
    assert!(said.contains("so it needs `each`"), "{said}");
}

/// Each has its tests beside its code, and only from there they find it.
#[test]
fn a_first_plan_runs_the_tests_of_python_of_many_packages_each_in_its_own_folder() {
    let mut files = vec![];
    for n in 10..22 {
        let at = format!("libs/p{n}");
        files.push((format!("{at}/pyproject.toml"), "[project]\nname = 'p'\n"));
        files.push((format!("{at}/rows.py"), "def two(): return 2\n"));
        files.push((
            format!("{at}/tests/test_rows.py"),
            "import unittest, rows\nclass T(unittest.TestCase):\n    \
             def test_a(self): self.assertEqual(rows.two(), 2)\n",
        ));
    }
    let files: Vec<_> = files.iter().map(|(name, text)| (&**name, *text)).collect();
    let repo = Repo::plain(&files);
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(ids(&said), ["unittest-libs"], "{said}");
    assert_eq!(said["left_out"], json!([]));
    assert_eq!(said["checks"][0]["packages"], 12);
    assert_eq!(
        said["checks"][0]["runs"],
        "sh -c cd libs/{name} && python3 -m unittest discover -s tests"
    );
    assert_eq!(
        repo.after("libs/p11/rows.py", "def two(): return 1 + 1\n"),
        ["unittest-libs/p11"]
    );
    repo.write("libs/p12/rows.py", "def two(): return 3\n");
    let (ok, said) = repo.check(&[]);
    assert!(!ok, "{said}");
    assert_eq!(said["failed"][0]["id"], "unittest-libs/p12");
}

/// Here too are stand-ins for the tools. Cargo stops at the first program with a test that fails,
/// and pytest at a file that it cannot load.
#[test]
fn a_first_plan_leaves_out_the_few_tests_that_fail_already() {
    let cargo = "#!/bin/sh\ncat Cargo.toml src/lib.rs > /dev/null\n\
        case \"$*\" in *'--skip rows::old'*) ;; *) echo 'test rows::old ... FAILED'\n\
        printf -- '---- rows::old stdout ----\\n\\nrows.rs:7: two and not one\\n\\n'; exit 101 ;; esac\n\
        case \"$*\" in *'--skip src/lib.rs - rows'*) ;;\n\
        *) echo 'test src/lib.rs - rows (line 7) ... FAILED'; exit 101 ;; esac\n\
        echo 'test result: ok. 2 passed; 0 failed'\n";
    let python = "#!/bin/sh\ncat rows.py tests/test_rows.py > /dev/null\n\
        case \"$*\" in *'--ignore=tests/test_db.py'*) ;;\n\
        *) echo \"ERROR tests/test_db.py - No module named 'db'\"; exit 2 ;; esac\n\
        case \"$*\" in *'--deselect=tests/test_rows.py::test_old'*) echo '9 passed in 0.1s' ;;\n\
        *) echo 'FAILED tests/test_rows.py::test_old - assert 1 == 2'; exit 1 ;; esac\n";
    let go = "#!/bin/sh\ntest \"$1\" = mod && exit\ncat go.mod rows.go > /dev/null\n\
        case \"$*\" in *'-skip ^TestRows$/^a\\+b$'*) echo 'ok  \trows\t0.1s' ;;\n\
        *) printf -- '--- FAIL: TestRows (0.00s)\\n    --- FAIL: TestRows/a+b (0.00s)\\n'; exit 1 ;; esac\n";
    let vitest = "#!/bin/sh\ncat src/a.test.ts > /dev/null\n\
        case \"$*\" in *'-- --exclude=src/b.test.ts') echo '      Tests  5 passed (5)' ;;\n\
        *) printf ' FAIL  src/b.test.ts > is old\\nAssertionError: 1\\n\\n Test Files  1 failed (1)\\n'\n\
        exit 1 ;; esac\n";
    let jest = "#!/bin/sh\ncat src/a.test.ts > /dev/null\n\
        case \"$*\" in *'Patterns=src/b\\.test\\.ts') echo 'Tests:       5 passed, 5 total' ;;\n\
        *) printf 'FAIL src/b.test.ts\\n  is old\\n\\nTest Suites: 1 failed, 1 total\\n'; exit 1 ;; esac\n";
    let node = "#!/bin/sh\ncat src/a.test.ts > /dev/null\n\
        case \"$*\" in *'-- --test-skip-pattern=^is old$') echo '# pass 5' ;;\n\
        *) printf \"    not ok 1 - is old\\n      failureType: 'testCodeFailure'\\n      ...\\n\"\n\
        printf \"not ok 1 - rows\\n  failureType: 'subtestsFailed'\\n  ...\\n# tests 2\\n\"\n\
        exit 1 ;; esac\n";
    let web = r#"{"scripts":{"test":"node --test"}}"#;
    let test = "import pytest\ndef test_old(): pass\n";
    for (files, tool, script, run, left_out) in [
        (
            &[("Cargo.toml", ""), ("src/lib.rs", "")][..],
            "cargo",
            cargo,
            "cargo test -- --skip rows::old --skip src/lib.rs - rows",
            &["rows::old", "src/lib.rs - rows"][..],
        ),
        (
            &[
                ("rows.py", ""),
                ("tests/test_rows.py", test),
                ("tests/test_db.py", test),
            ],
            "python3",
            python,
            "python3 -m pytest --ignore=tests/test_db.py --deselect=tests/test_rows.py::test_old",
            &["tests/test_db.py", "tests/test_rows.py::test_old"],
        ),
        (
            &[("go.mod", ""), ("rows.go", "")],
            "go",
            go,
            "go test -skip ^TestRows$/^a\\+b$ ./...",
            &["TestRows/a+b"],
        ),
        (
            &[
                ("package.json", web),
                ("src/a.test.ts", ""),
                ("src/b.test.ts", ""),
            ],
            "npm",
            vitest,
            "npm run test -- --exclude=src/b.test.ts",
            &["src/b.test.ts"],
        ),
        (
            &[
                ("package.json", web),
                ("src/a.test.ts", ""),
                ("src/b.test.ts", ""),
            ],
            "npm",
            jest,
            "npm run test -- --testPathIgnorePatterns=/node_modules/ \
             --testPathIgnorePatterns=src/b\\.test\\.ts",
            &["src/b.test.ts"],
        ),
        (
            &[
                ("package.json", web),
                ("src/a.test.ts", ""),
                ("src/b.test.ts", ""),
            ],
            "npm",
            node,
            "npm run test -- --test-skip-pattern=^is old$",
            &["is old"],
        ),
    ] {
        let repo = Repo::plain(files);
        repo.program(tool, script);
        let Some(said) = drafted(&repo) else { return };
        assert_eq!(said["checks"][0]["runs"], run, "{said}");
        for test in left_out {
            assert!(left(&said, test).contains("fails here already"), "{said}");
        }
        assert_eq!(said["left_out"].as_array().unwrap().len(), left_out.len());
    }
    // `unittest` cannot leave out a test, and pytest runs the same ones.
    let unit = "import unittest\nclass A(unittest.TestCase): pass\n";
    let repo = Repo::plain(&[
        ("rows/__init__.py", ""),
        ("rows/rows.py", ""),
        ("rows/tests/__init__.py", ""),
        ("rows/tests/test_rows.py", unit),
    ]);
    repo.program(
        "python3",
        "#!/bin/sh\ncat rows/rows.py > /dev/null\ncase \"$*\" in *--version) ;;\n\
         *--deselect=rows/tests/test_rows.py::A::test_old) echo '9 passed in 0.1s' ;;\n\
         *) echo 'FAILED rows/tests/test_rows.py::A::test_old - no network'; exit 1 ;; esac\n",
    );
    let Some(said) = drafted(&repo) else { return };
    let run = "python3 -m pytest --deselect=rows/tests/test_rows.py::A::test_old";
    assert_eq!(said["checks"][0]["runs"], run);
    assert!(left(&said, "python3 -m unittest").contains("fails here"));
    // It tells what each of them said.
    let repo = Repo::plain(&[("Cargo.toml", ""), ("src/lib.rs", "")]);
    repo.program("cargo", cargo);
    let (_, said) = repo.check(&["--write"]);
    assert_eq!(said["left_out"][0]["end"], "rows.rs:7: two and not one");
    // Where more fail than that, something else is wrong.
    let many: String = (0..11)
        .map(|n| format!("echo 'test t{n} ... FAILED'\n"))
        .collect();
    let repo = Repo::plain(&[("Cargo.toml", ""), ("src/lib.rs", "")]);
    repo.program(
        "cargo",
        &format!("#!/bin/sh\ncat src/lib.rs\n{many}exit 101\n"),
    );
    let (_, said) = repo.check(&["--write"]);
    assert_eq!(said["status"], "nothing found");
    assert!(left(&said, "cargo test").contains("fails here"), "{said}");
}

#[test]
fn a_first_plan_list_works_when_a_plan_is_already_there() {
    let repo = Repo::new(
        json!([{"id":"old","run":["true"],"needs":["a"]}]),
        &[("Makefile", "test:\n\tcat a\n"), ("a", "\n")],
    );
    let before = fs::read(repo.root().join("checks.json")).unwrap();
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && said["status"] == "listed", "{said}");
    assert_eq!(ids(&said), ["make-test"]);
    assert_eq!(fs::read(repo.root().join("checks.json")).unwrap(), before);
}

#[test]
fn a_first_plan_ignores_workflow_install_flags_with_values() {
    let package = json!({"scripts":{"test":"cat a.js"},"devDependencies":{"tool":"1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}\n"),
        ("a.js", "\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: npm ci --prefix=../outside\n  - run: npm install --global=true\n",
        ),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(said["checks"][0]["first"], "npm ci");
}

#[test]
fn a_first_plan_prepares_node_packages_for_direct_js_tools() {
    let package = json!({"devDependencies":{"eslint":"1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}\n"),
        ("pyproject.toml", "[tool.pytest.ini_options]\n"),
        (
            ".github/workflows/ci.yml",
            "steps:\n  - run: |\n      eslint .\n      vitest run\n",
        ),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(ids(&said), ["eslint", "vitest-run", "pytest"]);
    assert_eq!(said["checks"][0]["first"], "npm ci");
    assert_eq!(said["checks"][1]["first"], "npm ci");
}

#[test]
fn a_first_plan_knows_that_the_members_of_a_pnpm_workspace_have_packages() {
    let repo = Repo::plain(&[
        (
            "package.json",
            "{\"scripts\":{\"test\":\"pnpm -r test\"}}\n",
        ),
        ("pnpm-lock.yaml", "\n"),
        ("pnpm-workspace.yaml", "packages:\n  - web\n"),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(said["checks"][0]["first"], "pnpm install --frozen-lockfile");
}

#[test]
fn a_first_plan_keeps_workflow_checks_that_pass_no_install() {
    let repo = Repo::plain(&[(
        ".github/workflows/ci.yml",
        "steps:\n  - run: |\n      npx --no-install prettier --check .\n      \
             pytest tests/test_install.py\n      pip install pytest\n",
    )]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(ids(&said), ["prettier", "pytest"]);
    assert_eq!(
        said["checks"][0]["runs"],
        "npx --no-install prettier --check ."
    );
    assert_eq!(
        said["checks"][1]["runs"],
        "python3 -m pytest tests/test_install.py"
    );
    assert_eq!(said["left_out"], json!([]));
}

#[test]
fn a_first_plan_skips_install_commands_written_as_shell_words() {
    let repo = Repo::plain(&[(
        ".github/workflows/ci.yml",
        "steps:\n  - run: |\n      pip\tinstall\tpytest\n      pip\t\"install\"\tpytest\n",
    )]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok, "{said}");
    assert_eq!(said["checks"], json!([]));
    assert_eq!(said["left_out"], json!([]));
}

#[test]
fn a_first_plan_joins_crlf_line_continuations_in_makefiles_and_scripts() {
    let package = json!({"scripts":{"test":"sh run.sh"}});
    let repo = Repo::plain(&[
        (
            "Makefile",
            "test: \\\r\n  setup\r\n\tcat a\r\nsetup:\r\n\tpsql\r\n",
        ),
        ("package.json", &package.to_string()),
        ("run.sh", "jest \\\r\n  -u\r\n"),
        ("a", "\n"),
    ]);
    let (ok, said) = repo.check(&["--write", "--list"]);
    assert!(ok && said["status"] == "nothing found", "{said}");
    assert!(left(&said, "make test").contains("more than check: psql"));
    assert_eq!(left(&said, "npm run test"), "It can change files");
}

fn holding(repo: &Repo) {
    repo.write("hold.sh", &repo.hold());
}

#[test]
fn ctrl_c_ends_the_check_and_what_it_started() {
    let repo = Repo::new(
        json!([{"id":"hold","run":["sh","hold.sh"],"needs":["hold.sh"],"seconds":60}]),
        &[],
    );
    holding(&repo);
    let mut spool = repo.start(&["--jobs", "1"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGINT);
    assert_eq!(ended(&mut spool), 130);
    gone(leader, child);
}

#[test]
fn a_kill_ends_the_check_and_what_it_started() {
    let repo = Repo::new(
        json!([{"id":"hold","run":["sh","hold.sh"],"needs":["hold.sh"],"seconds":60}]),
        &[],
    );
    holding(&repo);
    let mut spool = repo.start(&["--jobs", "1"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGTERM);
    assert_eq!(ended(&mut spool), 143);
    gone(leader, child);
}

#[test]
fn a_closed_terminal_ends_the_check_and_what_it_started() {
    let repo = Repo::new(
        json!([{"id":"hold","run":["sh","hold.sh"],"needs":["hold.sh"],"seconds":60}]),
        &[],
    );
    holding(&repo);
    let mut spool = repo.start(&["--jobs", "1"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGHUP);
    assert_eq!(ended(&mut spool), 129);
    gone(leader, child);
}

#[test]
fn ctrl_c_ends_what_writing_a_plan_started() {
    let repo = Repo::plain(&[("Makefile", "test:\n\tsh hold.sh\n")]);
    holding(&repo);
    let mut spool = repo.start(&["--write"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGINT);
    assert_eq!(ended(&mut spool), 130);
    gone(leader, child);
    assert!(!repo.root().join("checks.json").exists());
}

#[test]
fn a_check_that_is_stopped_can_end_what_it_started_in_a_group_of_its_own() {
    // As a test runner does with its server and its browser. The second one does not listen,
    // and is killed a little later.
    let check = "import os, signal, subprocess, sys, time\n\
        kind, pids = sys.argv[1:]\n\
        own = subprocess.Popen(['sleep', '60'], start_new_session=kind == 'ends')\n\
        def end(*_):\n    time.sleep(0.3); own.kill(); sys.exit(1)\n\
        signal.signal(signal.SIGTERM, end if kind == 'ends' else signal.SIG_IGN)\n\
        open(pids, 'a').write(f'{os.getpid()}\\n{own.pid}\\n')\n\
        time.sleep(60)\n";
    let repo = Repo::new(json!([]), &[("check.py", check)]);
    let file = repo.0.path().join("pids");
    let pids = || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        text.lines()
            .filter_map(|n| n.parse().ok())
            .collect::<Vec<i32>>()
    };
    for kind in ["ends", "stays"] {
        let run = json!(["python3", "check.py", kind, file]);
        let group = json!({"id":"e2e","run":run,"needs":["*"],"seconds":2});
        let plan = json!({"version":1,"groups":[group]});
        repo.write("checks.json", &plan.to_string());
        if kind == "ends" {
            // Its time is up, both times.
            assert!(!repo.check(&[]).0);
            assert_eq!(pids().len(), 4);
            pids().chunks(2).for_each(|both| gone(both[0], both[1]));
        }
        // Ctrl-C.
        let _ = fs::remove_file(&file);
        let mut spool = repo.start(&[]);
        let began = Instant::now();
        while pids().len() < 2 {
            assert!(began.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(10));
        }
        stop(&mut spool, libc::SIGINT);
        assert_eq!(spool.wait().unwrap().code(), Some(130));
        pids().chunks(2).for_each(|both| gone(both[0], both[1]));
    }
}

#[test]
fn a_second_ctrl_c_does_not_wait() {
    let repo = Repo::new(
        json!([{"id":"hold","run":["sh","hold.sh"],"needs":["hold.sh"],"seconds":60}]),
        &[],
    );
    holding(&repo);
    let mut spool = repo.start(&["--jobs", "1"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGINT);
    stop(&mut spool, libc::SIGINT);
    let code = ended(&mut spool);
    assert!(code == 130 || code == 128 + libc::SIGINT, "{code}");
    gone(leader, child);
}

#[test]
fn after_ctrl_c_the_next_check_starts_and_what_passed_still_counts() {
    let repo = Repo::new(
        json!([
            {"id":"hold","run":["sh","hold.sh"],"needs":["hold.sh"],"seconds":60},
            {"id":"quick","run":["true"],"needs":["hold.sh"]}
        ]),
        &[],
    );
    holding(&repo);
    let mut spool = repo.start(&["--jobs", "1"]);
    let (leader, child) = (
        pid(&repo.0.path().join("leader.pid")),
        pid(&repo.0.path().join("child.pid")),
    );
    stop(&mut spool, libc::SIGINT);
    assert_eq!(ended(&mut spool), 130);
    gone(leader, child);
    let memory = repo.memory();
    for item in fs::read_dir(memory.join("passed")).unwrap() {
        let text = fs::read_to_string(item.unwrap().path()).unwrap();
        // Whole, with the versions of the tools on its second line.
        assert!(
            text.starts_with("quick\n") && text.lines().count() == 2,
            "{text}"
        );
        assert!(text.ends_with('\n'));
    }
    if memory.join("habits.json").exists() {
        let _: Value =
            serde_json::from_slice(&fs::read(memory.join("habits.json")).unwrap()).unwrap();
    }
    fs::write(repo.0.path().join("go"), "").unwrap();
    let began = Instant::now();
    let (ok, said) = repo.check(&[]);
    assert!(ok, "{said}");
    assert!(began.elapsed() < Duration::from_secs(10), "{said}");
    assert_eq!((&said["known"], &said["ran"]), (&json!(1), &json!(1)));
}

/// Whoever trusts the folder of somebody else still starts no program from its settings.
#[test]
fn a_trusted_repository_of_somebody_else_is_checked_and_its_filter_does_not_run() {
    let repo = Repo::new(
        json!([{"id":"one","run":["true"],"needs":["*.txt"]}]),
        &[("a.txt", "1\n"), (".gitattributes", "*.txt filter=own\n")],
    );
    let ran = repo.0.path().join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    repo.git(&["config", "filter.own.clean", &filter]);
    // Behind a link it can belong to somebody else, whoever owns the link.
    fs::rename(repo.root().join(".git"), repo.0.path().join("data")).unwrap();
    std::os::unix::fs::symlink("../data", repo.root().join(".git")).unwrap();
    let real = Command::new("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.unwrap().stdout).unwrap();
    // Git's own tests say with this that a folder belongs to somebody else.
    let other = "#!/bin/sh\nGIT_TEST_ASSUME_DIFFERENT_OWNER=1 exec";
    repo.program("git", &format!("{other} {} \"$@\"\n", real.trim()));
    repo.write("a.txt", "2\n");
    let home = repo.0.path();
    let check = |trusts: &str| {
        fs::write(home.join(".gitconfig"), trusts).unwrap();
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.arg("check").current_dir(repo.root());
        spool.env("HOME", home).env("PATH", repo.path());
        spool.env("XDG_CACHE_HOME", home.join("cache"));
        // Those of the computer that runs this test say nothing here.
        spool.env("GIT_CONFIG_NOSYSTEM", "1");
        spool.env_remove("GIT_CONFIG_GLOBAL");
        spool.env_remove("XDG_CONFIG_HOME");
        let out = spool.output().unwrap();
        String::from_utf8(out.stdout).unwrap() + &String::from_utf8_lossy(&out.stderr)
    };
    // Git's own words name the reason and the way out.
    let said = check("");
    assert!(
        said.contains("Git cannot read this project: detected dubious ownership"),
        "{said}"
    );
    assert!(said.contains("--add safe.directory"), "{said}");
    let said = check("[safe]\n\tdirectory = *\n");
    assert!(said.contains(r#""status":"passed""#), "{said}");
    assert!(!ran.exists());
}

//! `spool check` may skip a check only when that very check has passed on
//! those very files. It never touches the repository it reads.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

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
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .arg("check")
            .args(args)
            .current_dir(dir)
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
    /// What a change to one file runs again.
    fn after(&self, name: &str, text: &str) -> Vec<String> {
        let was = fs::read_to_string(self.root().join(name)).unwrap_or_default();
        self.write(name, &format!("{was}{text}"));
        let (ok, said) = self.check(&["--list"]);
        assert!(ok, "{said}");
        let rows = said["run"].as_array().unwrap().iter();
        rows.map(|r| r["id"].as_str().unwrap().to_owned()).collect()
    }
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
    assert!(repo.check(&["--all"]).0);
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

#[test]
fn groups_can_be_picked_and_kept_to_one_system() {
    let group = |id, on: &str| json!({"id":id,"run":["true"],"needs":["a"],"on":[on]});
    let here = std::env::consts::OS;
    let plan = json!([
        group("one", here),
        group("two", here),
        group("other", "nowhere")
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

fn left(said: &Value, run: &str) -> String {
    let mut rows = said["left_out"].as_array().unwrap().iter();
    let row = rows.find(|r| r["runs"].as_array().unwrap().contains(&json!(run)));
    row.unwrap_or_else(|| panic!("{run}: {said}"))["why"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn a_first_plan_for_rust_builds_once_and_splits_the_tests() {
    let repo = Repo::plain(&[
        (
            "Cargo.toml",
            "[package]\nname = \"sums\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "Cargo.lock",
            "version = 3\n\n[[package]]\nname = \"sums\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn two() -> u8 {\n    2\n}\n"),
        (
            "tests/one.rs",
            "#[test]\nfn one() {\n    assert_eq!(sums::two(), 2);\n}\n",
        ),
        (
            "tests/two.rs",
            "#[test]\nfn two() {\n    assert!(std::fs::read(\"tests/data/two\").is_ok());\n}\n",
        ),
        ("tests/data/two", "2\n"),
        ("README.md", "# Sums\n"),
        (
            ".github/workflows/ci.yml",
            "jobs:\n  test:\n    steps:\n      - run: cargo fmt --all -- --check\n      - name: All\n        \
             run: |\n          cargo test --verbose\n          cargo publish\n      - run: ./deploy.sh\n      \
             - run: cargo test\n        working-directory: tools\n      - run: cargo +nightly test\n      \
             - run: cargo test ${{ matrix.flags }}\n",
        ),
        ("deploy.sh", "touch ../deployed\n"),
    ]);
    let Some(said) = drafted(&repo) else { return };
    assert!(left(&said, "cargo publish").contains("publishes"));
    assert!(left(&said, "./deploy.sh").contains("cannot tell"));
    assert!(left(&said, "cargo test").contains("folder of its own"));
    assert!(left(&said, "cargo +nightly test").contains("cannot tell"));
    assert!(left(&said, "cargo test ${{ matrix.flags }}").contains("only the workflow has"));
    assert!(!repo.0.path().join("deployed").exists());
    assert_eq!(repo.after("README.md", "More\n"), [""; 0]);
    // The build they share reads it as well.
    let some = ["style", "unit", "tests/one", "docs"];
    assert_eq!(repo.after("tests/one.rs", "\n"), some);
    let (_, broken) = repo.check(&[]);
    assert_eq!(broken["failed"][0]["id"], "style");
    let all = ["style", "unit", "tests/one", "tests/two", "docs"];
    assert_eq!(repo.after("src/lib.rs", "// More\n"), all);
    // It says how to repair what it found.
    assert!(repo.check(&["--fix"]).0);
}

#[test]
fn a_first_plan_for_python_runs_only_the_tests_that_use_a_module() {
    let repo = Repo::plain(&[
        ("pyproject.toml", "[tool.pytest.ini_options]\n"),
        ("src/words/__init__.py", "from .slug import slug\n"),
        ("src/words/slug.py", "def slug(text): return text.lower()\n"),
        ("src/loud.py", "def loud(text): return text.upper()\n"),
        ("tests/conftest.py", "\n"),
        (
            "tests/test_words.py",
            "import words\nassert words.slug('A') == 'a'\n",
        ),
        (
            "tests/test_loud.py",
            "from loud import loud\nassert loud('a') == 'A'\n",
        ),
        ("docs/index.md", "Words\n"),
    ]);
    // An installed copy of the project must not pass for the one here.
    let real = Command::new("sh")
        .args(["-c", "command -v python3"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let lib = repo.0.path().join("lib");
    fs::create_dir_all(lib.join("words")).unwrap();
    fs::write(lib.join("words/__init__.py"), "slug = str.lower\n").unwrap();
    fs::write(
        lib.join("pytest.py"),
        "import glob, runpy, sys\nif '--version' in sys.argv: sys.exit()\nopen('pyproject.toml').read()\n\
         sys.path[:1] = ['src'] if 'pythonpath=src' in sys.argv else []\n\
         for path in [a for a in sys.argv[1:] if a.endswith('.py')] or glob.glob('tests/*.py'):\n    \
         runpy.run_path(path)\n",
    )
    .unwrap();
    let text = format!(
        "#!/bin/sh\nPYTHONPATH={} exec {} \"$@\"\n",
        lib.display(),
        real.trim()
    );
    repo.program("python3", &text);
    let Some(said) = drafted(&repo) else { return };
    assert_eq!(said["checks"][0]["from"], "pyproject.toml");
    assert_eq!(repo.after("docs/index.md", "More\n"), [""; 0]);
    assert_eq!(repo.after("src/loud.py", "# More\n"), ["tests/loud"]);
    assert!(repo.check(&[]).0);
    assert_eq!(
        repo.after("src/words/slug.py", "slug = str\n"),
        ["tests/words"]
    );
    assert!(!repo.check(&[]).0);
    assert_eq!(
        repo.after("tests/conftest.py", "# More\n"),
        ["tests/loud", "tests/words"]
    );
}

#[test]
fn a_first_plan_for_go_takes_the_tools_out_of_the_makefile() {
    let repo = Repo::plain(&[
        ("go.mod", "module example.com/sums\n"),
        ("sums.go", "package sums\n"),
        ("deep/deep_test.go", "package deep\n"),
        ("README.md", "# Sums\n"),
        (
            "Makefile",
            "GO := go\ntest:\n\t@echo Testing\n\tgo test -v ./...\nlint: ; ./lint.sh\nvet: go.mod\n\t$(GO) vet ./...\n\
             fix-lint:\n\ttouch ../fixed\nrelease: test\n\ttouch ../released\n",
        ),
        ("lint.sh", "exit 3\n"),
    ]);
    // Without `-count=1` it says what it remembers and opens nothing.
    repo.program(
        "go",
        "#!/bin/sh\ncase \"$*\" in\n'mod download') exec cat go.mod ;;\n'test ./...') exit ;;\n\
         *' ./...') find . -name '*.go' -exec cat {} + && exec cat go.mod ;;\nesac\n",
    );
    let Some(said) = drafted(&repo) else { return };
    let ids: Vec<_> = said["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["ids"][0])
        .collect();
    assert_eq!(ids, ["test", "vet"]);
    assert_eq!(said["checks"][0]["runs"], "go test ./...");
    assert_eq!(said["checks"][1]["runs"], "make vet");
    assert!(left(&said, "make lint").contains("fails here"));
    for made in ["fixed", "released"] {
        assert!(!repo.0.path().join(made).exists());
    }
    assert_eq!(repo.after("README.md", "More\n"), [""; 0]);
    assert_eq!(repo.after("Makefile", "# More\n"), ["vet"]);
    // Also what was not there yet.
    assert_eq!(repo.after("new/new.go", "package new\n"), ["test", "vet"]);
}

#[test]
fn a_first_plan_for_node_starts_only_scripts_that_check() {
    let package = json!({"scripts":{
        "test":"for t in test/*.sh; do sh $t || exit 1; done",
        "lint":"cat lib/*.js", "check":"npm run lint && npm test", "lint:fix":"touch ../fixed",
        "types":"tsc --watch", "deploy":"touch ../deployed", "test:unit":"sh unit.sh"},
        "devDependencies":{"tool":"1"}});
    let repo = Repo::plain(&[
        ("package.json", &package.to_string()),
        ("package-lock.json", "{}"),
        ("lib/a.js", "a\n"),
        ("test/a.sh", "grep -q a lib/a.js && test -e made/tool\n"),
        ("test/b.sh", "test -d node_modules/tool\n"),
        ("unit.sh", "exit 1\n"),
        ("made/tool", "x\n"),
        ("README.md", "# A\n"),
    ]);
    repo.program(
        "npm",
        "#!/bin/sh\ncat package.json > /dev/null\ncase $1 in\nci) cat package-lock.json; exec mkdir -p node_modules/tool ;;\n\
         run) shift ;;\nesac\nexec sh -c \"$(python3 -c 'import json, sys\n\
         print(json.load(open(\"package.json\"))[\"scripts\"][sys.argv[1]])' $1)\"\n",
    );
    let Some(said) = drafted(&repo) else { return };
    let ids: Vec<_> = said["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["ids"][0])
        .collect();
    assert_eq!(ids, ["lint", "test"]);
    assert!(left(&said, "npm run check").contains("starts other checks"));
    assert!(left(&said, "npm run types").contains("never ends"));
    assert!(left(&said, "npm run test:unit").contains("fails here"));
    for made in ["fixed", "deployed"] {
        assert!(!repo.0.path().join(made).exists());
    }
    // One of them only looks whether a file is there. No disk notes that, so it
    // fails with too few and gets all.
    let note = said["checks"][1]["note"].as_str().unwrap();
    assert!(note.contains("every file"), "{note}");
    assert_eq!(repo.after("README.md", "More\n"), ["test"]);
    assert_eq!(repo.after("lib/a.js", "more\n"), ["lint", "test"]);
}

#[test]
fn a_plan_that_is_there_stays_and_nothing_is_made_of_nothing() {
    let repo = Repo::new(each(), FILES);
    let before = fs::read(repo.root().join("checks.json")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["check", "--write"])
        .current_dir(repo.root())
        .env("XDG_CACHE_HOME", repo.0.path().join("cache"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("stays as it is"));
    assert_eq!(fs::read(repo.root().join("checks.json")).unwrap(), before);

    let repo = Repo::plain(FILES);
    let (_, said) = repo.check(&["--write"]);
    assert_eq!(said["status"], "nothing found");
    assert!(!repo.root().join("checks.json").exists());
}

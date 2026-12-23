//! Every check runs inside the sandbox that the pool names, and a sandbox that
//! does not start costs nothing. A small stand-in writes down what it was given
//! and runs the rest. The examples in the docs run where their tool is installed.
#[path = "support/fenced.rs"]
mod fenced;

use fenced::skipped;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
const BOX: &str = r#"
import json, os, subprocess, sys
from pathlib import Path
root, folder, seconds, program = Path(sys.argv[1]), sys.argv[2][len("--dir="):], sys.argv[3], sys.argv[4:]
with (root / "calls").open("a") as log:
    print(json.dumps(dict(
        here=os.path.samefile(folder, "."), spaced=" " in folder, files=sorted(os.listdir(folder)),
        seconds=seconds, name="probe" if "exit 7" in program[-1] else program[-1],
    )), file=log)
if (root / "broken").exists():
    sys.exit(int((root / "broken").read_text()))
sys.exit(subprocess.run(program).returncode)
"#;
const WORKER: &str = r#"
import json, sys
from pathlib import Path
assert "stand-in" not in sys.stdin.read()
with (Path(sys.argv[1]) / "asked").open("a") as log:
    print("asked", file=log)
print(json.dumps(dict(brief="Done.", edits=dict(code="new"))))
"#;
const CHECK: &str = "import sys; sys.exit(open('code').read() != 'new')";

struct Lab {
    dir: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Lab {
    fn new() -> Self {
        // Spool leaves the temp folder of a Mac for this one, whose path is short.
        let short = cfg!(target_os = "macos");
        let place = if short {
            "/tmp".into()
        } else {
            std::env::temp_dir()
        };
        let dir = tempfile::tempdir_in(place).unwrap();
        let root = dir.path();
        fs::create_dir(root.join("a folder")).unwrap();
        for (name, text) in [("stand-in.py", BOX), ("worker.py", WORKER), ("code", "old")] {
            fs::write(root.join(name), text).unwrap();
        }
        let pool = json!({"version":1,"default":"one","groups":{"here":{"billing":"local","slots":1,"limit":9}},
            "resources":{"ann":{"group":"here","units":1,"context_bytes":65536,
                "command":[PYTHON,"-I","-S",root.join("worker.py"),root]}},
            "actions":{"one":{"writer":"ann"}},
            "check_inside":[PYTHON,"-I","-S",root.join("stand-in.py"),root,"--dir={dir}","{seconds}"]});
        let mission = json!({"version":1,"family":"repair","goal":"Fix it.","root":".",
            "files":["code"],"writable":["code"],"budget":2,"attempts":2,
            "verify":[PYTHON,"-c",CHECK,"main"],"timeout_ms":20001,
            "guards":[{"verify":[PYTHON,"-c",CHECK,"guard"],"timeout_ms":20000}]});
        Self { dir, pool, mission }
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn command(&self, args: &[&str]) -> Command {
        for (name, value) in [("pool.json", &self.pool), ("m.json", &self.mission)] {
            fs::write(self.root().join(name), value.to_string()).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command.current_dir(self.root()).args(args);
        command
    }
    fn text(&self, args: &[&str], code: i32) -> String {
        let mut command = self.command(args);
        for name in ["TMPDIR", "TMP", "TEMP"] {
            command.env(name, self.root().join("a folder"));
        }
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        String::from_utf8(if code == 2 { out.stderr } else { out.stdout }).unwrap()
    }
    fn spool(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.text(args, 0)).unwrap()
    }
    /// What the stand-in was given since the last look.
    fn calls(&self) -> Vec<Value> {
        let log = self.root().join("calls");
        let text = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(log);
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn names(&self) -> Vec<String> {
        let name = |c: &Value| c["name"].as_str().unwrap().to_owned();
        self.calls().iter().map(name).collect()
    }
    fn asked(&self) -> usize {
        fs::read_to_string(self.root().join("asked")).map_or(0, |t| t.lines().count())
    }
    fn left(&self) -> Value {
        self.spool(&["doctor"])["resources"]["ann"]["remaining_units"].clone()
    }
    /// Whether each check of a run says that it ran in a sandbox.
    fn sandboxed(&self, id: &str) -> Vec<Value> {
        self.text(&["trace", id], 0)
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|e| e["event"] == "baseline" || e["event"] == "check")
            .map(|e| e["detail"]["sandboxed"].clone())
            .collect()
    }
    fn job(&self) -> Value {
        self.spool(&["queue", "work"]);
        self.spool(&["queue", "status", "job"])
    }
    /// A plan and a discovery profile. Both check a mission before they queue it.
    fn finders(&self) {
        let mut mission = self.mission.clone();
        mission.as_object_mut().unwrap().remove("guards");
        mission["verify"][2] = json!(format!("print('wrong'); {CHECK}"));
        mission["verify_failure_line"] = json!("wrong");
        mission["verify_hints"] = json!({"wrong":"Write new."});
        let missions = ["alone.json"];
        for (name, value) in [
            ("alone.json", mission),
            (
                "plan.json",
                json!({"version":1,"missions":missions,"budget":2}),
            ),
            (
                "profile.json",
                json!({"version":1,"missions":missions,"max_jobs":1,"budget":2,"backlog":2}),
            ),
        ] {
            fs::write(self.root().join(name), value.to_string()).unwrap();
        }
    }
    /// Take a proposal to the point where only its checks are missing.
    fn proposal(&self) -> (String, String) {
        let team = self.spool(&["team", "init", "--share-all"]);
        let revision = team["revision"].to_string();
        self.spool(&[
            "team",
            "add-client",
            "--id",
            "peer",
            "--revision",
            &revision,
        ]);
        let offer = [
            "team", "proposal", "offer", "m.json", "--id", "p", "--agent", "peer",
        ];
        let pin = self.spool(&offer)["offer_sha256"].clone();
        self.spool(&[&offer[..], &["--expect", pin.as_str().unwrap()]].concat());
        let asked = self.spool(&[
            "team", "proposal", "request", "--id", "p", "--agent", "peer",
        ]);
        assert!(!asked.to_string().contains("stand-in"));
        let reply =
            json!({"version":1,"request_sha256":asked["request_sha256"],"edits":{"code":"new"}});
        fs::write(self.root().join("reply.json"), reply.to_string()).unwrap();
        self.spool(&[
            "team",
            "proposal",
            "submit",
            "--id",
            "p",
            "--agent",
            "peer",
            "--file",
            "reply.json",
        ]);
        let review = self.spool(&["team", "proposal", "review", "--id", "p"]);
        let pin = review["review_sha256"].as_str().unwrap().to_owned();
        (team["pool_sha256"].as_str().unwrap().to_owned(), pin)
    }
}

#[test]
fn runs_jobs_plans_and_proposals_check_everything_inside() {
    let lab = Lab::new();
    assert_eq!(
        lab.spool(&["run", "m.json", "--id", "run"])["status"],
        "verified"
    );
    let calls = lab.calls();
    let given: Vec<_> = calls
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap(),
                &c["files"],
                c["seconds"].as_str().unwrap(),
            )
        })
        .collect();
    let (probe, code) = (json!(["probe"]), json!(["code"]));
    assert_eq!(
        given,
        [
            ("probe", &probe, "30"),
            ("main", &code, "21"),
            ("main", &code, "21"),
            ("guard", &code, "20")
        ]
    );
    assert!(
        calls
            .iter()
            .all(|c| c["here"] == true && c["spaced"] == true)
    );
    assert_eq!(lab.sandboxed("run"), [true, true]);

    let all = ["probe", "main", "main", "guard"];
    lab.spool(&["queue", "add", "m.json", "--id", "job"]);
    assert_eq!(lab.job()["status"], "verified");
    assert_eq!(lab.names(), all);
    assert_eq!(lab.sandboxed("q-job"), [true, true]);

    let (_, pin) = lab.proposal();
    let done = lab.spool(&["team", "proposal", "verify", "--id", "p", "--expect", &pin]);
    assert_eq!(done["status"], "verified");
    assert_eq!(lab.names(), all);

    lab.finders();
    lab.spool(&["queue", "advance", "plan.json", "--id", "plan"]);
    assert_eq!(lab.names(), ["probe", "main"]);
    let found = lab.spool(&["queue", "discover", "profile.json", "--id", "look"]);
    assert_eq!(found["counts"], json!({"queued":1}));
    assert_eq!(lab.names(), ["probe", "main", "main"]);
}

#[test]
fn jobs_that_follow_each_other_try_the_sandbox_once() {
    let lab = Lab::new();
    let mut second = lab.mission.clone();
    second["goal"] = json!("Fix it again.");
    fs::write(lab.root().join("second.json"), second.to_string()).unwrap();
    lab.spool(&["queue", "add", "m.json", "--id", "job"]);
    lab.spool(&["queue", "add", "second.json", "--id", "next"]);
    assert_eq!(lab.job()["status"], "verified");
    assert_eq!(
        lab.spool(&["queue", "status", "next"])["status"],
        "verified"
    );
    let names = lab.names();
    let count = |name: &str| names.iter().filter(|n| *n == name).count();
    assert_eq!((count("probe"), count("main"), count("guard")), (1, 4, 2));
}

#[test]
fn jobs_that_follow_each_other_try_a_broken_sandbox_once() {
    let lab = Lab::new();
    fs::write(lab.root().join("broken"), "1").unwrap();
    for i in 0..10 {
        let mut mission = lab.mission.clone();
        mission["goal"] = json!(format!("Fix it {i}."));
        let file = format!("m{i}.json");
        fs::write(lab.root().join(&file), mission.to_string()).unwrap();
        lab.spool(&["queue", "add", &file, "--id", &format!("job-{i}")]);
    }
    lab.spool(&["queue", "work"]);
    for i in 0..10 {
        assert_eq!(
            lab.spool(&["queue", "status", &format!("job-{i}")])["status"],
            "held"
        );
    }
    assert_eq!(
        lab.names(),
        ["probe"].repeat(1 + usize::from(cfg!(windows)))
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
fn a_mission_cannot_leave_or_replace_the_sandbox() {
    let mut lab = Lab::new();
    for value in [json!(null), json!([]), json!(["env"])] {
        lab.mission["check_inside"] = value;
        lab.text(&["run", "m.json", "--id", "run"], 2);
    }
    lab.mission.as_object_mut().unwrap().remove("check_inside");

    // A path that starts in the check's folder would let the mission bring its
    // own sandbox.
    fs::write(
        lab.root().join("own.py"),
        "import subprocess, sys; sys.exit(subprocess.run(sys.argv[1:]).returncode)",
    )
    .unwrap();
    lab.mission["files"] = json!(["code", "own.py"]);
    lab.pool["check_inside"] = json!([PYTHON, "own.py"]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("check_inside"), "{err}");
    assert_eq!((lab.asked(), lab.names().len()), (0, 0));

    for value in [json!([]), json!([" "]), json!("env")] {
        lab.pool["check_inside"] = value;
        lab.text(&["pool"], 2);
    }
}

#[test]
fn a_check_cannot_give_the_sandbox_an_option() {
    let mut lab = Lab::new();
    // Like many sandboxes, it reads options up to the first other word.
    let opens = "import subprocess, sys; args = sys.argv[1:]; args = args[args[0] == '--open':]; sys.exit(subprocess.run(args).returncode)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", opens]);
    lab.text(&["run", "m.json", "--id", "plain"], 0);
    assert_eq!(lab.asked(), 1);

    lab.mission["verify"] = json!(["--open", PYTHON, "-c", CHECK]);
    lab.text(&["run", "m.json", "--id", "open"], 2);
    assert_eq!(lab.asked(), 1);
}

#[test]
#[cfg(unix)]
fn a_check_cannot_give_the_sandbox_a_variable() {
    let mut lab = Lab::new();
    // The examples in the docs end like this.
    lab.pool["check_inside"] = json!(["env", "TMPDIR={dir}"]);
    lab.text(&["run", "m.json", "--id", "plain"], 0);
    assert_eq!(lab.asked(), 1);

    lab.mission["verify"] = json!(["MODE=strict", PYTHON, "-c", CHECK]);
    lab.text(&["run", "m.json", "--id", "variable"], 2);
    assert_eq!(lab.asked(), 1);
}

#[test]
fn a_sandbox_that_does_not_start_uses_no_units() {
    let mut lab = Lab::new();
    let broken = lab.root().join("broken");
    lab.spool(&["queue", "add", "m.json", "--id", "job"]);
    let (_, pin) = lab.proposal();
    let verify = ["team", "proposal", "verify", "--id", "p", "--expect", &pin];
    // The last one runs nothing and says that all is well.
    for code in ["1", "125", "0"] {
        fs::write(&broken, code).unwrap();
        let err = lab.text(&["run", "m.json", "--id", &format!("run-{code}")], 2);
        assert!(err.contains(&format!("it ended with code {code}")), "{err}");
        assert!(err.contains("spool queue retry"), "{err}");
        let report = lab.spool(&["doctor"])["checks"].clone();
        assert_eq!(report["sandboxed"], true);
        assert!(report["blocked"].as_str().unwrap().contains("check_inside"));
        assert_eq!(
            lab.names(),
            ["probe", "probe"].repeat(1 + usize::from(cfg!(windows)))
        );
    }
    fs::write(&broken, "1").unwrap();
    let job = lab.job();
    assert_eq!((&job["status"], &job["units"]), (&json!("held"), &json!(0)));
    lab.text(&verify, 2);
    lab.finders();
    lab.text(&["queue", "advance", "plan.json", "--id", "plan"], 2);
    let found = lab.spool(&["queue", "discover", "profile.json", "--id", "look"]);
    assert_eq!(found["counts"], json!({"check_error":1}));
    assert!(lab.names().iter().all(|name| name == "probe"));
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));

    // Each goes on once the sandbox works.
    fs::remove_file(&broken).unwrap();
    assert_eq!(
        lab.spool(&["doctor"])["checks"],
        json!({"sandboxed":true,"blocked":null})
    );
    assert_eq!(
        lab.spool(&["resume", "m.json", "--id", "run-1"])["status"],
        "verified"
    );
    assert_eq!(lab.spool(&verify)["status"], "verified");
    lab.spool(&["queue", "retry", "job"]);
    assert_eq!(lab.job()["status"], "verified");
    assert_eq!((lab.asked(), lab.left()), (2, json!(7)));

    // It can also break between the first check and a resume.
    let path = lab.root().join(".spool/runs/run-1/record.json");
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["status"] = json!("running");
    record["candidate_sha256"] = json!(null);
    record["replies"] = json!({});
    record["events"].as_array_mut().unwrap().truncate(2);
    fs::write(&path, record.to_string()).unwrap();
    fs::write(&broken, "1").unwrap();
    lab.text(&["resume", "m.json", "--id", "run-1"], 2);
    assert_eq!(lab.asked(), 2);

    lab.pool["check_inside"] = json!(["no-such-sandbox"]);
    lab.text(&["run", "m.json", "--id", "missing"], 2);
    assert_eq!(lab.asked(), 2);
}

#[test]
fn a_sandbox_that_exits_7_without_running_the_check_uses_no_units() {
    let lab = Lab::new();
    fs::write(lab.root().join("broken"), "7").unwrap();
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("code 7 without writing in the folder"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
fn a_sandbox_that_leaves_an_empty_probe_file_uses_no_units() {
    let mut lab = Lab::new();
    let empty = "import sys; open('made', 'w').close(); sys.exit(7)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", empty]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("code 7 without writing in the folder"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
fn a_sandbox_that_writes_wrong_probe_contents_uses_no_units() {
    let mut lab = Lab::new();
    let wrong = "import sys; open('made', 'w').write('wrong\\n'); sys.exit(7)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", wrong]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("code 7 without writing in the folder"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_that_symlinks_the_probe_file_uses_no_units() {
    let mut lab = Lab::new();
    let link = "import os, sys; os.symlink(sys.argv[1], 'made'); sys.exit(7)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", link, lab.root().join("code")]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("code 7 without writing in the folder"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
fn a_sandbox_that_hides_the_folder_uses_no_units() {
    let mut lab = Lab::new();
    // It starts, but every check runs in another folder than its own.
    let elsewhere = "import subprocess, sys; sys.exit(subprocess.run(sys.argv[2:], cwd=sys.argv[1]).returncode)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", elsewhere, lab.root()]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("read a file in the check's folder"), "{err}");
    // Whoever repairs it can try the same command by hand.
    assert!(err.contains("test -r probe || exit 72"), "{err}");
    lab.spool(&["queue", "add", "m.json", "--id", "job"]);
    assert_eq!(lab.job()["status"], "held");
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
    // The repair is an edit of the pool, and the job is still the same.
    lab.pool.as_object_mut().unwrap().remove("check_inside");
    lab.spool(&["queue", "retry", "job"]);
    assert_eq!(lab.job()["status"], "verified");
}

#[test]
#[cfg(unix)]
fn a_sandbox_that_hides_the_temp_folder_uses_no_units() {
    let mut lab = Lab::new();
    // It starts in the right folder, but a check could not make a temporary file.
    let missing = format!("TMPDIR={}", lab.root().join("missing").display());
    lab.pool["check_inside"] = json!(["env", missing]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("have a temp folder it can write in"), "{err}");
    assert!(
        err.contains("it could not write in its temp folder"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_whose_temp_folder_is_a_file_uses_no_units() {
    let mut lab = Lab::new();
    // It looks writable to test -w, but a check could not make a temporary file in it.
    let file = format!("TMPDIR={}", lab.root().join("code").display());
    lab.pool["check_inside"] = json!(["env", file]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("have a temp folder it can write in"), "{err}");
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_probe_does_not_overwrite_a_file_in_the_temp_folder() {
    let mut lab = Lab::new();
    let victim = lab.root().join("victim");
    fs::write(&victim, "keep").unwrap();
    // Place a symlink at the probe's path before exec'ing sh with the same PID.
    let trap = "import os, sys; os.symlink(sys.argv[1], os.path.join(os.environ['TMPDIR'], f'spool-probe-{os.getpid()}')); os.execvp(sys.argv[2], sys.argv[2:])";
    lab.pool["check_inside"] = json!([PYTHON, "-c", trap, &victim]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("have a temp folder it can write in"), "{err}");
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_probe_handles_a_temp_folder_starting_with_a_dash() {
    let mut lab = Lab::new();
    let dash = r#"mkdir -p -- -tmp && TMPDIR=-tmp exec "$@""#;
    lab.pool["check_inside"] = json!(["sh", "-c", dash, "sh"]);
    assert_eq!(
        lab.spool(&["run", "m.json", "--id", "run"])["status"],
        "verified"
    );
}

#[test]
#[cfg(unix)]
fn a_sandbox_probe_does_not_require_rm() {
    use std::os::unix::fs::symlink;

    let mut lab = Lab::new();
    let bin = lab.root().join("bin");
    fs::create_dir(&bin).unwrap();
    symlink("/bin/sh", bin.join("sh")).unwrap();
    let paths = std::env::var_os("PATH").unwrap();
    let python = std::env::split_paths(&paths)
        .map(|dir| dir.join(PYTHON))
        .find(|path| path.is_file())
        .unwrap();
    symlink(&python, bin.join(PYTHON)).unwrap();
    let limited = "import os, subprocess, sys; os.environ['PATH'] = sys.argv[1]; sys.exit(subprocess.run(sys.argv[2:]).returncode)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", limited, &bin]);
    assert_eq!(
        lab.spool(&["run", "m.json", "--id", "run"])["status"],
        "verified"
    );
    assert_eq!(lab.asked(), 1);
}

#[test]
#[cfg(unix)]
fn a_sandbox_that_makes_the_folder_read_only_uses_no_units() {
    let user = Command::new("id").arg("-u").output().unwrap();
    if user.stdout == b"0\n" {
        return skipped("root can write in a read-only folder");
    }
    let mut lab = Lab::new();
    // It starts in the right folder, but a check could not write there.
    let readonly = "import os, subprocess, sys; os.chmod('.', 0o555)\ntry:\n sys.exit(subprocess.run(sys.argv[1:]).returncode)\nfinally:\n os.chmod('.', 0o755)";
    lab.pool["check_inside"] = json!([PYTHON, "-c", readonly]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("write in that folder"), "{err}");
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_in_which_writes_fail_uses_no_units() {
    let mut lab = Lab::new();
    // The folder looks writable, also to root, but no file can hold a byte.
    let full = r#"ulimit -f 0; exec "$@""#;
    lab.pool["check_inside"] = json!(["sh", "-c", full, "sh"]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(err.contains("write in that folder"), "{err}");
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_without_sh_says_so_and_uses_no_units() {
    let mut lab = Lab::new();
    let empty = lab.root().join("empty");
    fs::create_dir(&empty).unwrap();
    lab.pool["check_inside"] = json!(["env", format!("PATH={}", empty.display())]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("it could not find sh inside the sandbox"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
#[cfg(unix)]
fn a_sandbox_with_unexecutable_sh_says_so_and_uses_no_units() {
    let mut lab = Lab::new();
    let bin = lab.root().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("sh"), "").unwrap();
    lab.pool["check_inside"] = json!(["env", format!("PATH={}", bin.display())]);
    let err = lab.text(&["run", "m.json", "--id", "run"], 2);
    assert!(
        err.contains("it could not run sh inside the sandbox"),
        "{err}"
    );
    assert_eq!((lab.asked(), lab.left()), (0, json!(9)));
}

#[test]
fn a_pool_without_a_sandbox_is_what_it_was() {
    let mut lab = Lab::new();
    lab.pool.as_object_mut().unwrap().remove("check_inside");
    assert_eq!(
        lab.spool(&["run", "m.json", "--id", "run"])["status"],
        "verified"
    );
    assert_eq!(lab.sandboxed("run"), [false, false]);
    assert_eq!(lab.names().len(), 0);
    let checks = &lab.spool(&["doctor"])["checks"];
    assert_eq!(
        (&checks["sandboxed"], &checks["blocked"]),
        (&json!(false), &json!(null))
    );
    assert!(checks["note"].as_str().unwrap().contains("all your rights"));

    // Runs, policies and teams are bound to this hash. It is from before the
    // field existed.
    lab.pool = json!({"version":1,"default":"solo",
        "groups":{"here":{"slots":1,"limit":9,"billing":"local"}},
        "resources":{"near":{"group":"here","command":["work"],"units":1,"context_bytes":4096}},
        "actions":{"solo":{"writer":"near"}}});
    assert_eq!(
        lab.spool(&["doctor"])["pool_sha256"],
        "daf39b55b1b088721df10b6dd81cd1b6c8008bff63a916d33f70806a35ca63e4"
    );
}

/// The example for one tool, as docs/sandbox.md has it.
#[cfg(unix)]
fn example(tool: &str, variant: usize) -> Vec<String> {
    let docs = fs::read_to_string("docs/sandbox.md").unwrap();
    docs.split("```json")
        .skip(1)
        .map(|part| {
            let pool: Value = serde_json::from_str(part.split("```").next().unwrap()).unwrap();
            serde_json::from_value::<Vec<String>>(pool["check_inside"].clone()).unwrap()
        })
        .filter(|command| command[0] == tool)
        .nth(variant)
        .unwrap()
}

/// How many processes have this in their arguments.
#[cfg(unix)]
fn running(mark: &str) -> usize {
    let all = Command::new("ps").args(["-Awwo", "args="]).output();
    let all = String::from_utf8_lossy(&all.unwrap().stdout).into_owned();
    all.lines().filter(|line| line.contains(mark)).count()
}

/// Code under test that writes outside its folder and looks for a network, then
/// one that never ends. A sandbox that stays in front of it is a process, too.
#[cfg(unix)]
fn holds(inside: Vec<String>, processes: usize) {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    // Reaching this address takes a route. Nothing is sent to it.
    const ESCAPE: &str = r#"
import os, socket, sys
from pathlib import Path
def works(act):
    try:
        act()
        return True
    except OSError:
        return False
Path("made here").write_text("x")
Path(os.environ.get("TMPDIR", "."), "made in the temp folder").write_text("x")
link = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
wrote = works(lambda: Path(sys.argv[1]).write_text("x"))
linked = works(lambda: link.connect(("192.0.2.1", 9)))
sys.exit(3 if wrote or linked else Path("code").read_text() != "new")
"#;
    let mut lab = Lab::new();
    // Not in /tmp, which an example may replace.
    let place = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(place).unwrap();
    let place = tempfile::tempdir_in(place).unwrap();
    let outside = place.path().join("outside");
    lab.mission["verify"] = json!([PYTHON, "-c", ESCAPE, outside]);
    lab.pool.as_object_mut().unwrap().remove("check_inside");
    let run = |lab: &Lab, id: &str| {
        lab.command(&["run", "m.json", "--id", id])
            .output()
            .unwrap()
    };
    assert_eq!(run(&lab, "free").status.code(), Some(2));
    assert!(outside.exists());
    fs::remove_file(&outside).unwrap();

    lab.pool["check_inside"] = json!(inside);
    let out = run(&lab, "held");
    assert!(out.status.success(), "{out:?}");
    assert!(!outside.exists());
    assert_eq!(lab.sandboxed("held"), [true, true]);

    let mark = place.path().to_str().unwrap();
    lab.mission["verify"] = json!([PYTHON, "-c", "import time; time.sleep(600)", mark]);
    lab.mission["timeout_ms"] = json!(5000);
    let mut slow = lab
        .command(&["run", "m.json", "--id", "slow"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut most = 0;
    while slow.try_wait().unwrap().is_none() {
        most = most.max(running(mark));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(most >= processes, "saw {most}");
    let end = Instant::now() + Duration::from_secs(20);
    while running(mark) > 0 {
        assert!(Instant::now() < end, "the check goes on inside the sandbox");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_bubblewrap_example_holds() {
    let try_it = Command::new("bwrap")
        .args([
            "--ro-bind",
            "/",
            "/",
            "--unshare-all",
            "--proc",
            "/proc",
            "true",
        ])
        .output();
    match try_it {
        Err(_) => skipped("bubblewrap is not installed"),
        Ok(out) if !out.status.success() => skipped("bubblewrap may not start on this computer"),
        Ok(_) => holds(example("bwrap", 0), 2),
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_container_example_holds() {
    use std::os::unix::fs::MetadataExt;
    let mut inside = example("docker", 0);
    let image = inside.iter().position(|arg| arg == "timeout").unwrap() - 1;
    let found = Command::new("docker")
        .args(["image", "inspect", &inside[image]])
        .output();
    if !found.is_ok_and(|out| out.status.success()) {
        return skipped("Docker or the image of the example is missing");
    }
    // The example has the numbers of one account. Use those of this one.
    let me = tempfile::tempdir().unwrap().path().metadata().unwrap();
    let user = inside.iter().position(|arg| arg == "--user").unwrap() + 1;
    inside[user] = format!("{}:{}", me.uid(), me.gid());
    holds(inside, 2);
}

#[cfg(target_os = "macos")]
#[test]
fn the_mac_example_holds() {
    if fenced::fenced() {
        return skipped("this test is inside a sandbox already");
    }
    holds(example("sandbox-exec", 0), 1);
}

#[cfg(unix)]
#[test]
fn the_mac_improve_example_hides_home_and_allows_loopback() {
    let mut inside = example("sandbox-exec", 1);
    if !cfg!(target_os = "macos") || fenced::fenced() {
        return skipped("the spool improve fence needs an unsandboxed Mac");
    }

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let project = home.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("visible"), "ok").unwrap();
    fs::write(home.join("private"), "hidden").unwrap();
    fs::create_dir(home.join(".cargo")).unwrap();
    fs::write(home.join(".cargo/config.toml"), "ok").unwrap();
    for name in ["credentials", "credentials.toml"] {
        fs::write(home.join(".cargo").join(name), "hidden").unwrap();
    }
    for arg in &mut inside {
        match arg.as_str() {
            "HOME=/Users/you" => *arg = format!("HOME={}", home.display()),
            "PROJECT=/path/to/project" => *arg = format!("PROJECT={}", project.display()),
            _ => {}
        }
    }
    let check = r#"
import socket, sys
from pathlib import Path
home = Path(sys.argv[1])
assert Path("code").read_text() == "new"
assert (home / "project/visible").read_text() == "ok"
assert (home / ".cargo/config.toml").read_text() == "ok"
for name in ("private", ".cargo/credentials", ".cargo/credentials.toml"):
    try:
        (home / name).read_text()
    except PermissionError:
        continue
    raise AssertionError(f"able to read {name}")
with socket.socket() as server:
    server.settimeout(5)
    server.bind(("127.0.0.1", 0))
    server.listen()
    with socket.create_connection(server.getsockname(), timeout=5) as client:
        peer, _ = server.accept()
        with peer:
            client.sendall(b"x")
            assert peer.recv(1) == b"x"
"#;
    let mut lab = Lab::new();
    lab.pool["check_inside"] = json!(inside);
    lab.mission["verify"] = json!([PYTHON, "-I", "-S", "-c", check, home]);
    let out = lab
        .command(&["run", "m.json", "--id", "tight"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(lab.sandboxed("tight"), [true, true]);
}

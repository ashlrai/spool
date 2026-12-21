use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};

struct Project {
    dir: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

fn parse(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("code"), "old").unwrap();
        fs::write(dir.path().join("check"), "grep -qx new code").unwrap();
        let pool = json!({
            "version":1,"default":"one",
            "groups":{"shared":{"slots":1,"limit":20,"billing":"local"}},
            "resources":{"a":{"group":"shared","units":1,"context_bytes":8192,
                "command":["printf","%s",json!({"brief":"fixed","edits":{"code":"new"}}).to_string()]}},
            "actions":{"one":{"writer":"a"}}
        });
        let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
            "family":"test","goal":"do not include this text in the trace","timeout_ms":3000,"budget":1,
            "verify":["sh",dir.path().join("check")],"verify_files":["check"]});
        Self { dir, pool, mission }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn write(&self, name: &str, v: &Value) {
        fs::write(self.root().join(name), v.to_string()).unwrap();
    }
    fn read(&self, name: &str) -> Value {
        parse(&fs::read(self.root().join(name)).unwrap())
    }
    fn command(&self, args: &[&str]) -> Command {
        self.write("pool.json", &self.pool);
        self.write("m.json", &self.mission);
        let mut c = Command::new(env!("CARGO_BIN_EXE_spool"));
        c.current_dir(self.root()).args(args);
        c
    }
    fn out(&self, args: &[&str], code: i32) -> Output {
        let out = self.command(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
    fn run(&self, code: i32) -> Value {
        let out = self.out(&["run", "m.json", "--id", "test"], code);
        parse(if code == 2 { &out.stderr } else { &out.stdout })
    }
}

#[test]
fn checked_output_is_separate_and_bound_to_exact_inputs() {
    let p = Project::new();
    let first = p.run(0);
    assert_eq!(first["status"], "verified");
    assert_eq!(fs::read_to_string(p.root().join("code")).unwrap(), "old");
    let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
    assert!(!trace.contains("do not include"));
    assert!(!trace.contains("fixed"));
    assert_eq!(
        parse(trace.lines().next_back().unwrap().as_bytes())["event"],
        "check"
    );
    p.run(2);
    let resume = ["resume", "m.json", "--id", "test"];
    assert_eq!(parse(&p.out(&resume, 0).stdout), first);
    fs::write(p.root().join("check"), "exit 0").unwrap();
    p.out(&resume, 2);
    fs::write(
        Path::new(first["candidate"].as_str().unwrap()).join("code"),
        "changed",
    )
    .unwrap();
    p.out(&["status", "test"], 2);
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
}

#[test]
fn undeclared_files_and_symlinks_are_rejected() {
    let mut p = Project::new();
    let link = p.root().join("link");
    symlink("code", &link).unwrap();
    for path in [
        "link",
        "./code",
        "../test",
        "/tmp/no",
        "code//test",
        ".git/config",
    ] {
        p.mission["files"] = json!([path]);
        p.mission["writable"] = json!([path]);
        p.out(&["plan", "m.json"], 2);
    }
    assert!(!p.root().join(".spool").exists());
}

#[test]
fn model_cannot_grant_credit_or_bypass_expiry_or_budget() {
    let mut p = Project::new();
    p.pool["planner"] = json!(["printf", "%s", r#"{"action":"one"}"#]);
    p.pool["groups"]["shared"]["billing"] = json!("credit");
    p.out(&["plan", "m.json", "--planner"], 2);
    let allowed = ["plan", "m.json", "--planner", "--allow", "credit"];
    p.out(&allowed, 0);
    p.pool["groups"]["shared"]["expires_at"] = json!(1);
    p.out(&allowed, 2);
    p.pool["groups"]["shared"]["expires_at"] = Value::Null;
    p.pool["resources"]["a"]["units"] = json!(2);
    p.out(&allowed, 2);
    p.pool["resources"]["a"]["units"] = json!(1);
    p.pool["planner"] = json!(["printf", "%s", r#"{"action":"one","command":["id"]}"#]);
    p.out(&allowed, 2);
    assert!(!p.root().join(".spool").exists());
}

#[test]
fn uncertain_work_stays_charged_without_replay() {
    let mut p = Project::new();
    p.pool["resources"]["a"]["command"] =
        json!(["printf", "%s", r#"{"brief":"x","edits":{"other":"new"}}"#]);
    p.run(2);
    let held = parse(&p.out(&["status", "test"], 1).stdout);
    assert_eq!(held["status"], "uncertain");
    p.out(&["resume", "m.json", "--id", "test"], 2);
    p.out(&["run", "m.json", "--id", "competing"], 2);
    p.out(&["settle", "test"], 2);
    p.out(&["settle", "test", "--workers-stopped"], 0);
    p.out(&["resume", "m.json", "--id", "test"], 1);
    let ledger = p.read(".spool/capacity.json");
    assert_eq!(ledger["spent"]["shared"], 1);
    assert_eq!(ledger["pending"], json!({}));
}

#[test]
fn retry_uses_feedback_and_cannot_overdraw() {
    let mut p = Project::new();
    p.mission["attempts"] = json!(2);
    p.pool["resources"]["a"]["command"] = json!([
        "python3",
        "-I",
        "-c",
        r#"
import sys,json
req=json.load(sys.stdin)
print(json.dumps(dict(brief="proposal", edits=dict(code="new" if "wrong" in req["feedback"] else "wrong"))))
"#
    ]);
    let failed = p.run(1);
    assert_eq!(failed["units"], 1);
    assert_eq!(failed["status"], "failed");
    p.mission["budget"] = json!(2);
    let passed = parse(&p.out(&["run", "m.json", "--id", "retry"], 0).stdout);
    assert_eq!(passed["units"], 2);
    assert_eq!(passed["status"], "verified");
}

#[test]
fn failed_infrastructure_can_resume_without_a_second_worker_call() {
    let p = Project::new();
    let flag = p.root().join("offline");
    fs::write(&flag, "1").unwrap();
    fs::write(
        p.root().join("check"),
        format!(
            "grep -qx new code || exit 1\n[ -f '{}' ] && exit 2\nexit 0",
            flag.display()
        ),
    )
    .unwrap();
    p.run(2);
    fs::remove_file(flag).unwrap();
    p.out(&["resume", "m.json", "--id", "test"], 0);
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
}

#[test]
fn ssh_uses_fixed_arguments_and_json_stdin_only() {
    let mut p = Project::new();
    let r = &mut p.pool["resources"]["a"];
    r["host"] = json!("spool-mini");
    r["command"] = json!(["worker", "bad;word"]);
    p.out(&["plan", "m.json", "--allow", "ssh"], 2);
    p.pool["resources"]["a"]["command"] = json!(["python3", "-I", "spool-home/worker.py", "local"]);
    p.out(&["plan", "m.json"], 2);
    let ssh = p.root().join("ssh");
    fs::write(
        &ssh,
        r#"#!/usr/bin/env python3
import sys,json
assert sys.argv[-6:]==['--','spool-mini','python3','-I','spool-home/worker.py','local']
assert '-oStrictHostKeyChecking=yes' in sys.argv
assert '-oForwardAgent=no' in sys.argv
assert json.load(sys.stdin)['files']=={'code':'old'}
print(json.dumps(dict(brief='fix',edits=dict(code='new'))))
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let output = p
        .command(&["run", "m.json", "--allow", "ssh", "--id", "remote"])
        .env(
            "PATH",
            format!("{}:{}", p.root().display(), std::env::var("PATH").unwrap()),
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{:?}", output);
    assert_eq!(parse(&output.stdout)["status"], "verified");
}

#[test]
fn already_passing_inputs_use_no_workers() {
    let p = Project::new();
    fs::write(p.root().join("code"), "new").unwrap();
    assert_eq!(p.run(0)["status"], "already_passing");
    assert!(!p.root().join(".spool/capacity.json").exists());
}

#[test]
fn a_live_reservation_excludes_other_processes_on_the_same_account() {
    use std::{
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };
    let mut p = Project::new();
    let gate = p.root().join("release");
    let ready = p.root().join("ready");
    p.mission["timeout_ms"] = json!(15_000);
    p.pool["resources"]["a"]["command"] = json!([
        "python3",
        "-I",
        "-c",
        r#"
import json,sys,time
from pathlib import Path
Path(sys.argv[1]).touch()
while not Path(sys.argv[2]).exists():
    time.sleep(0.01)
print(json.dumps(dict(brief="done",edits=dict(code="new"))))
"#,
        ready,
        gate
    ]);
    let mut first = p
        .command(&["run", "m.json", "--id", "first"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !ready.is_file() && start.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ready.is_file());
    let mut second = p.command(&["run", "m.json", "--id", "second"]);
    let output = second.output().unwrap();
    fs::write(&gate, "release").unwrap();
    assert!(first.wait().unwrap().success());
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no free slots"));
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
    assert!(second.output().unwrap().status.success());
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 2);
}

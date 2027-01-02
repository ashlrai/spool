use serde_json::{Value, json};
use std::{
    fs,
    os::unix::{
        fs::{PermissionsExt, symlink},
        process::ExitStatusExt,
    },
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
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
fn directory_in_place_of_pool_returns_a_structured_error() {
    let p = Project::new();
    for path in ["/", "."] {
        let result = p.out(&["--pool", path, "usage", "--table"], 2);
        assert!(result.stdout.is_empty());
        assert_eq!(parse(&result.stderr)["error"], "expected a pool file");
    }
}

#[test]
fn a_time_that_never_ends_is_refused_in_words() {
    let p = Project::new();
    let ever = ["--for-seconds", "9223372036854775807"];
    for command in [
        "receive o/r",
        "requests linear --team x --label x --mission m.json",
        "requests jira --site x --project x --email x --label x --mission m.json",
        "requests slack --workspace x --channel x --person x --missions x",
        "improve run m.json",
        "queue work",
    ] {
        let command: Vec<_> = command.split(' ').chain(ever).collect();
        let said = p.out(&command, 2);
        let said = String::from_utf8_lossy(&said.stderr);
        assert!(said.contains("--for-seconds <"), "{command:?}: {said}");
        // What is kept going can have had more than a week from an older Spool, and has to go on.
        let most = match &command[..] {
            ["queue", ..] => "0..=604800",
            _ => "0..=31536000",
        };
        assert!(said.contains(most), "{command:?}: {said}");
    }
}

#[test]
fn a_damaged_file_of_a_team_or_of_notes_is_named() {
    let p = Project::new();
    p.out(&["team", "init", "--share-all"], 0);
    p.out(&["queue", "add", "m.json", "--id", "one"], 0);
    p.out(&["queue", "note", "one", "PRIVATE_"], 0);
    let find = |pattern: &str| {
        let sh = Command::new("sh")
            .current_dir(p.root())
            .args(["-c", &format!("ls {pattern}")])
            .output()
            .unwrap();
        String::from_utf8(sh.stdout).unwrap().trim().to_owned()
    };
    for (pattern, command) in [
        (".spool/team/*/state.json", &["team", "status"][..]),
        (
            ".spool/queue/jobs/one/notes.json",
            &["queue", "notes", "one"],
        ),
    ] {
        let file = find(pattern);
        let mut damaged = p.read(&file);
        for (field, value) in [("version", 9), ("later", 1)] {
            damaged[field] = json!(value);
            p.write(&file, &damaged);
            let said = p.out(command, 2);
            let said = String::from_utf8_lossy(&said.stderr);
            assert!(said.contains(&file), "{said}");
            assert!(!said.contains("PRIVATE_"), "{said}");
        }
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
    p.pool["resources"]["a"]["command"] = json!(["sh", "-c", "exit 70"]);
    let run = p.run(2);
    let held = parse(&p.out(&["status", "test"], 1).stdout);
    assert_eq!(held["status"], "uncertain");
    let resumed = parse(&p.out(&["resume", "m.json", "--id", "test"], 2).stderr);
    for error in [&run["error"], &resumed["error"]] {
        let error = error.as_str().unwrap();
        assert!(error.contains("in 2 minutes at the latest"), "{error}");
        assert!(
            error.contains("spool settle test --workers-stopped"),
            "{error}"
        );
    }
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
    // Its log says what went wrong.
    assert_eq!(failed["more"], "spool trace test");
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

/// A real crash would put a report on the person's screen, so the check says
/// here what a shell says about one.
#[test]
fn a_check_that_crashes_runs_once_more_and_then_counts() {
    let p = Project::new();
    let checks = |then: &str| {
        let ran = p.root().join("ran").display().to_string();
        let check = format!("grep -qx new code || exit 1\necho x >> '{ran}'\n{then}");
        fs::write(p.root().join("check"), check.replace("RAN", &ran)).unwrap();
        _ = fs::remove_file(&ran);
        _ = fs::remove_dir_all(p.root().join(".spool"));
    };
    let last = || {
        let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
        parse(trace.lines().next_back().unwrap().as_bytes())["detail"].clone()
    };
    let ran = || {
        fs::read_to_string(p.root().join("ran"))
            .unwrap()
            .lines()
            .count()
    };
    // The computer was the reason.
    checks("[ $(wc -l < 'RAN') -gt 1 ] || exit 139");
    assert_eq!(p.run(0)["status"], "verified");
    assert_eq!(last()["crashed"], "segmentation fault");
    assert_eq!(ran(), 2);
    // The change is. Nobody has to look, and its agent could try again.
    checks("exit 134");
    assert_eq!(p.run(1)["status"], "failed");
    assert_eq!(
        (&last()["crashed"], &last()["passed"]),
        (&json!("abort"), &json!(false))
    );
    assert_eq!(ran(), 2);
    // Somebody ended it, so it said nothing.
    checks("kill -KILL $$");
    p.run(2);
    assert_eq!(ran(), 1);
}

/// An agent that gives these answers one after another, and a check that passes `new`
/// and does something else with the others.
fn answers(p: &mut Project, answers: &[&str], check: &str) {
    let replies = answers.iter().enumerate().map(|(n, code)| {
        let reply = json!({"brief":"tried","edits":{"code":code}});
        format!("{}) printf %s '{reply}';;", n + 1)
    });
    let asked = p.root().join("asked").display().to_string();
    let replies = replies.collect::<String>();
    let agent = format!("echo x >> '{asked}'\ncase $(($(wc -l < '{asked}'))) in {replies} esac");
    p.pool["resources"]["a"]["command"] = json!(["sh", "-c", agent]);
    p.mission["attempts"] = json!(answers.len());
    p.mission["budget"] = json!(answers.len());
    p.mission["timeout_ms"] = json!(1500);
    let root = p.root().display().to_string();
    let check = format!(
        "grep -qx new code && exit 0\n{}\nexit 1",
        check.replace("ROOT", &root)
    );
    fs::write(p.root().join("check"), check).unwrap();
}

fn checks(p: &Project) -> Vec<Value> {
    let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
    let events = trace.lines().map(|line| parse(line.as_bytes()));
    let checks = events.filter(|e| e["event"] == "check");
    checks.map(|e| e["detail"].clone()).collect()
}

#[test]
fn an_answer_that_never_ends_or_prints_too_much_is_not_checked_forever() {
    for (then, how) in [
        ("exec sleep 30", "did not end in time"),
        ("exec yes", "printed too much"),
    ] {
        let mut p = Project::new();
        let check = format!("grep -qx bad code && echo x >> 'ROOT/ran' && {then}");
        answers(&mut p, &["bad", "new"], &check);
        let done = p.run(0);
        assert_eq!(
            (&done["status"], &done["units"]),
            (&json!("verified"), &json!(2))
        );
        let checks = checks(&p);
        assert_eq!(checks[0]["passed"], false);
        assert_eq!(checks[0]["crashed"], how);
        assert_eq!(checks[1]["passed"], true);
        // The computer can be the reason once.
        assert_eq!(fs::read_to_string(p.root().join("ran")).unwrap(), "x\nx\n");
    }
}

#[test]
fn a_check_that_ends_in_time_the_second_time_counts() {
    let mut p = Project::new();
    let check = "grep -qx slow code || exit 1\n[ -f 'ROOT/ran' ] && exit 0\n\
                 touch 'ROOT/ran'\nexec sleep 30";
    answers(&mut p, &["slow"], check);
    assert_eq!(p.run(0)["status"], "verified");
    assert_eq!(checks(&p)[0]["crashed"], "did not end in time");
}

#[test]
fn a_check_that_never_ends_by_itself_blames_no_answer() {
    // Nobody is asked for one.
    let mut p = Project::new();
    answers(&mut p, &["bad", "new"], "exec sleep 30");
    assert_eq!(p.run(2)["error"], "command timed out");
    assert!(!p.root().join("asked").exists());

    // No guard runs before there is an answer. The answer is kept until it can.
    let mut p = Project::new();
    answers(&mut p, &["new", "bad"], "");
    let broken = p.root().join("broken");
    fs::write(&broken, "").unwrap();
    let guard = format!("[ ! -f '{}' ] || exec sleep 30", broken.display());
    p.mission["guards"] = json!([{"verify":["sh", "-c", guard],"timeout_ms":1000}]);
    let resume = ["resume", "m.json", "--id", "test"];
    assert_eq!(p.run(2)["error"], "command timed out");
    p.out(&resume, 2);
    fs::remove_file(broken).unwrap();
    assert_eq!(parse(&p.out(&resume, 0).stdout)["status"], "verified");
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
}

#[test]
fn an_answer_that_breaks_its_check_is_checked_once_more_and_not_again() {
    let mut p = Project::new();
    answers(&mut p, &["bad", "new"], "grep -qx bad code && exit 2");
    let stopped = p.run(2);
    assert_eq!(
        stopped["error"],
        "the check ended with code 2, and only 0 and 1 are answers. Run it yourself to see what it says"
    );
    // Somebody may have repaired it, so the answer gets a second chance. It is the
    // answer when the check still works without it.
    let resume = ["resume", "m.json", "--id", "test"];
    let done = parse(&p.out(&resume, 0).stdout);
    assert_eq!(
        (&done["status"], &done["units"]),
        (&json!("verified"), &json!(2))
    );
    assert_eq!(checks(&p)[0]["crashed"], "broke its check again");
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
path='env "PATH=$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"'
assert sys.argv[-7:]==['--','spool-mini',path,'python3','-I','spool-home/worker.py','local']
assert '-oClearAllForwardings=yes' in sys.argv
assert '-oPermitLocalCommand=no' in sys.argv
assert '-oStrictHostKeyChecking=yes' in sys.argv
assert '-oForwardAgent=no' in sys.argv
assert '-oServerAliveInterval=15' in sys.argv
assert '-oServerAliveCountMax=4' in sys.argv
assert '-oControlMaster=no' in sys.argv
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

/// Let a program answer in the place of ssh. Returns the PATH that finds it.
fn ssh(p: &Project, script: &str) -> String {
    let path = p.root().join("ssh");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    format!("{}:{}", p.root().display(), std::env::var("PATH").unwrap())
}

/// What sshd gives a command has few folders in it. All other calls look in these too.
#[test]
fn a_worker_elsewhere_finds_the_python_that_its_setup_found() {
    let mut p = Project::new();
    let r = &mut p.pool["resources"]["a"];
    r["host"] = json!("spool-mini");
    r["command"] = json!(["python3", "-I", "spool-home/worker.py", "local"]);
    let bin = p.root().join("there/.local/bin");
    fs::create_dir_all(&bin).unwrap();
    let python = bin.join("python3");
    let reply = json!({"brief":"fixed","edits":{"code":"new"}});
    let answers = format!("#!/bin/sh\nwhile read -r line; do :; done\necho '{reply}'\n");
    fs::write(&python, answers).unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();
    let there = p.root().join("there");
    let path = ssh(
        &p,
        &format!(
            "#!/bin/sh\nwhile [ \"$1\" != -- ]; do shift; done\nshift 2\n\
             HOME='{}' PATH=/usr/bin:/bin exec /bin/sh -c \"$*\"\n",
            there.display()
        ),
    );
    let run = ["run", "m.json", "--id", "far", "--allow", "ssh"];
    let out = p.command(&run).env("PATH", path).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(parse(&out.stdout)["status"], "verified");
}

#[test]
fn a_computer_that_is_slow_to_answer_and_greets_at_length_is_ready() {
    let mut p = Project::new();
    let r = &mut p.pool["resources"]["a"];
    r["host"] = json!("spool-mini");
    r["probe"] = json!(true);
    r["command"] = json!(["python3", "-I", "spool-home/worker.py", "local"]);
    let ready = json!({"version":1,"state":"available","evidence":"worker_ready"});
    let greeting = "  .8888888888:.  OS: Debian 13 x86_64\n".repeat(200);
    fs::write(p.root().join("greeting"), greeting).unwrap();
    let path = ssh(
        &p,
        &format!(
            "#!/bin/sh\ncat '{}'\nsleep 6\necho '{ready}'\n",
            p.root().join("greeting").display()
        ),
    );
    let live = ["doctor", "--live", "--allow", "ssh"];
    let out = p.command(&live).env("PATH", path).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let seen = &parse(&out.stdout)["resources"]["a"]["observation"];
    assert_eq!(seen["state"], "available", "{seen}");
}

/// As the images of some companies do, and old settings of a tool.
#[test]
fn what_a_computer_prints_at_login_is_no_part_of_an_answer() {
    let hidden = "Text that spool-mini prints at login";
    for (host, before, after, fine) in [
        (true, "", "", true),
        (
            true,
            r"Welcome\n\n\033[1m*** Ask us first ***\033[0m\n",
            "",
            true,
        ),
        // Nobody can tell where the answer begins, and after it all is as strict as here.
        (true, "Welcome ", "", false),
        (true, r"Welcome\n", r"Bye\n", false),
        (false, r"Welcome\n", "", false),
    ] {
        let mut p = Project::new();
        let ready = json!({"version":1,"state":"available","evidence":"worker_ready"});
        let reply = json!({"brief":"fixed","edits":{"code":"new"}});
        let script = format!(
            "#!/bin/sh\nprintf '{before}'\ncase \"$*\" in\n*--probe) echo '{ready}';;\n\
             *) cat > /dev/null; echo '{reply}';;\nesac\nprintf '{after}'\n"
        );
        let path = ssh(&p, &script);
        let here = p.root().join("ssh");
        let r = &mut p.pool["resources"]["a"];
        r["probe"] = json!(true);
        r["command"] = json!([here]);
        if host {
            r["host"] = json!("spool-mini");
            r["command"] = json!(["python3", "-I", "spool-home/worker.py", "local"]);
        }
        let ask = |args: &[&str], code| {
            let out = p.command(args).env("PATH", &path).output().unwrap();
            assert_eq!(out.status.code(), Some(code), "{before:?} {out:?}");
            String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
        };
        let live = ["plan", "m.json", "--allow", "ssh", "--live"];
        let probed = ask(&live, if fine { 0 } else { 2 });
        assert_eq!(probed.contains(hidden), host && !fine, "{probed}");
        let ran = ask(
            &["run", "m.json", "--allow", "ssh", "--id", "far"],
            if fine { 0 } else { 1 },
        );
        assert_eq!(parse(ran.as_bytes())["status"] == "verified", fine, "{ran}");
        let trace = ask(&["trace", "far"], 0);
        assert_eq!(trace.contains(hidden), host && !fine, "{trace}");
        assert_eq!(
            trace.contains("not in the format of a reply"),
            !fine,
            "{trace}"
        );
    }
}

#[test]
fn a_call_elsewhere_is_over_only_when_its_worker_said_so() {
    // 255 comes from ssh itself, 137 from a shell whose program was killed, and
    // 1 from any script that crashed.
    let codes = [
        (4, true),
        (68, true),
        (1, false),
        (137, false),
        (255, false),
    ];
    for (code, over) in codes {
        for literal in [false, true] {
            let mut p = Project::new();
            let worker = ["python3", "-I", "spool-home/worker.py", "local"];
            let r = &mut p.pool["resources"]["a"];
            if literal {
                r["command"] = json!([&["ssh", "-T", "--", "spool-mini"][..], &worker].concat());
            } else {
                r["host"] = json!("spool-mini");
                r["command"] = json!(worker);
            }
            let path = ssh(&p, &format!("#!/bin/sh\ncat > /dev/null\nexit {code}\n"));
            let run = ["run", "m.json", "--id", "far", "--allow", "ssh"];
            let out = p.command(&run).env("PATH", path).output().unwrap();
            assert_eq!(out.status.code(), Some(if over { 1 } else { 2 }), "{out:?}");
            let state = parse(&p.out(&["status", "far"], 1).stdout);
            let expected = if over { "held" } else { "uncertain" };
            assert_eq!(state["status"], expected, "{code} {literal}");
        }
    }
}

#[test]
fn a_lost_call_elsewhere_lasts_as_long_as_an_older_worker_there_may_take() {
    for (limit, seconds) in [(&["--timeout", "1200"][..], 1260), (&[], 150)] {
        let mut p = Project::new();
        let r = &mut p.pool["resources"]["a"];
        r["host"] = json!("spool-mini");
        r["command"] = json!([&["python3", "-I", "spool-home/worker.py", "local"], limit].concat());
        let path = ssh(&p, "#!/bin/sh\ncat > /dev/null\nexit 255\n");
        let time = || UNIX_EPOCH.elapsed().unwrap().as_secs();
        let before = time();
        let run = ["run", "m.json", "--id", "far", "--allow", "ssh"];
        p.command(&run).env("PATH", path).output().unwrap();
        let call = &p.read(".spool/capacity.json")["pending"]["far"];
        let until = call["until"].as_u64().unwrap();
        let expected = before + seconds..=time() + seconds;
        assert!(expected.contains(&until), "{until} {expected:?}");
    }
}

#[test]
fn a_run_can_be_given_up_at_any_time_and_nobody_is_asked_again() {
    let mut p = Project::new();
    p.mission["budget"] = json!(3);
    let calls = p.root().join("calls");
    let script = r#"cat > /dev/null; echo called >> "$0"; exit 70"#;
    p.pool["resources"]["a"]["command"] = json!(["sh", "-c", script, calls]);
    p.run(2);
    // Its agent has surely ended, so the run could go on.
    let mut ledger = p.read(".spool/capacity.json");
    ledger["pending"]["test"]["until"] = json!(1);
    p.write(".spool/capacity.json", &ledger);
    let settle = ["settle", "test", "--workers-stopped"];
    p.out(&settle, 0);
    let out = p.out(&["resume", "m.json", "--id", "test"], 1);
    assert_eq!(parse(&out.stdout)["status"], "abandoned");
    assert_eq!(fs::read_to_string(&calls).unwrap(), "called\n");
    let again = parse(&p.out(&settle, 2).stderr);
    assert_eq!(again["error"], "test is over");
}

#[test]
fn a_run_whose_spool_died_between_two_calls_is_interrupted() {
    let mut p = Project::new();
    p.mission["timeout_ms"] = json!(20_000);
    // The check of the change says that it began, and waits.
    let check = r#"grep -qx new code || exit 1; touch "$0.began"; sleep 20"#;
    fs::write(p.root().join("check"), check).unwrap();
    let mut spool = p.command(&["run", "m.json", "--id", "test"]);
    let mut spool = spool.spawn().unwrap();
    while !p.root().join("check.began").exists() {
        assert!(spool.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        parse(&p.out(&["status", "test"], 0).stdout)["status"],
        "running"
    );
    spool.kill().unwrap();
    spool.wait().unwrap();
    let state = parse(&p.out(&["status", "test"], 1).stdout);
    assert_eq!(state["status"], "interrupted");
    assert_eq!(
        (&state["pending"], &state["units"]),
        (&json!(false), &json!(1))
    );
}

#[test]
fn ssh_probe_does_not_request_trace_environment() {
    let mut p = Project::new();
    let r = &mut p.pool["resources"]["a"];
    r["host"] = json!("spool-mini");
    r["probe"] = json!(true);
    r["command"] = json!(["python3", "-I", "spool-home/worker.py", "local"]);
    let ssh = p.root().join("ssh");
    fs::write(
        &ssh,
        r#"#!/usr/bin/env python3
import sys,json
assert not any(a.startswith('-oSendEnv=') for a in sys.argv), sys.argv
print(json.dumps(dict(version=1,state='available',evidence='worker_ready')))
"#,
    )
    .unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let output = p
        .command(&["doctor", "--live", "--allow", "ssh"])
        .env(
            "PATH",
            format!("{}:{}", p.root().display(), std::env::var("PATH").unwrap()),
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{:?}", output);
    assert_eq!(
        parse(&output.stdout)["resources"]["a"]["observation"]["state"],
        "available"
    );
}

#[test]
fn a_check_that_deletes_a_file_is_told_which_one() {
    for (own, expected) in [
        (false, "cannot read code after the check"),
        (true, "cannot read verifier input"),
    ] {
        let mut p = Project::new();
        let check = p.root().join("check");
        let target = if own {
            check.as_path()
        } else {
            Path::new("code")
        };
        p.mission["verify"] = json!(["sh", "-c", r#"rm -f "$1"; exit 1"#, "check", target]);
        let failed = p.run(2);
        let error = failed["error"].as_str().unwrap();
        assert!(error.contains(expected), "{error}");
        assert!(!p.root().join(".spool/capacity.json").exists());
    }
}

#[test]
fn a_check_that_changes_a_file_is_told_which_one() {
    for (own, expected) in [
        (false, "verifier modified its inputs: code"),
        (true, "verifier input changed: "),
    ] {
        let mut p = Project::new();
        let check = p.root().join("check");
        let target = if own {
            check.as_path()
        } else {
            Path::new("code")
        };
        let script = r#"rm -f "$1"; echo other > "$1"; exit 1"#;
        p.mission["verify"] = json!(["sh", "-c", script, "check", target]);
        let failed = p.run(2);
        let error = failed["error"].as_str().unwrap();
        assert!(error.contains(expected), "{error}");
        assert!(!p.root().join(".spool/capacity.json").exists());
    }
}

#[test]
fn a_check_cannot_point_spool_at_another_file() {
    for (own, expected) in [
        (false, "verifier replaced its input with a link: code"),
        (true, "verifier input is a link: "),
    ] {
        let mut p = Project::new();
        let secret = p.root().join("secret");
        fs::write(&secret, "TOPSECRET").unwrap();
        let check = p.root().join("check");
        let target = if own {
            check.as_path()
        } else {
            Path::new("code")
        };
        let script = r#"rm -f "$1"; ln -s "$2" "$1"; exit 1"#;
        p.mission["verify"] = json!(["sh", "-c", script, "check", target, &secret]);
        let failed = p.out(&["run", "m.json", "--id", "test"], 2);
        let error = parse(&failed.stderr)["error"].as_str().unwrap().to_owned();
        assert!(error.contains(expected), "{error}");
        assert!(
            !error.contains("TOPSECRET")
                && !String::from_utf8_lossy(&failed.stderr).contains("TOPSECRET"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(p.root().join("code")).unwrap(), "old");
        assert!(!p.root().join(".spool/capacity.json").exists());
    }
}

#[test]
fn resume_says_which_input_changed_and_what_to_do() {
    let mut p = Project::new();
    p.run(0);
    let refused = |p: &Project, what: &str| {
        let out = p.out(&["resume", "m.json", "--id", "test"], 2);
        let failed = parse(&out.stderr);
        let error = failed["error"].as_str().unwrap();
        let expected = format!("changed: {what}. Start again with a new --id");
        assert!(error.contains(&expected), "{error}");
    };
    fs::write(p.root().join("code"), "edited").unwrap();
    refused(&p, "a file of the mission");
    p.pool["groups"]["shared"]["limit"] = json!(21);
    refused(&p, "the pool and a file of the mission");
    fs::write(p.root().join("code"), "old").unwrap();
    refused(&p, "the pool");
    p.pool["groups"]["shared"]["limit"] = json!(20);
    p.mission["goal"] = json!("another goal");
    refused(&p, "the mission or a file its check reads");
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
}

#[test]
fn a_run_that_died_before_its_plan_was_saved_can_start_again() {
    let p = Project::new();
    let other = parse(&p.out(&["run", "m.json", "--id", "other"], 0).stdout);
    let candidate = Path::new(other["candidate"].as_str().unwrap());
    // A crash left only the folder and its lock.
    let dir = candidate.parent().unwrap().with_file_name("test");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("lock"), "").unwrap();
    assert_eq!(p.run(0)["status"], "verified");
    let again = p.run(2);
    let error = again["error"].as_str().unwrap();
    assert!(error.contains("run directory exists"), "{error}");
    assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 2);
}

#[test]
fn already_passing_inputs_use_no_workers() {
    let p = Project::new();
    fs::write(p.root().join("code"), "new").unwrap();
    assert_eq!(p.run(0)["status"], "already_passing");
    assert!(!p.root().join(".spool/capacity.json").exists());
}

#[test]
fn a_command_that_finished_while_spool_was_paused_keeps_its_result() {
    let mut p = Project::new();
    p.mission["timeout_ms"] = json!(1500);
    fs::write(p.root().join("code"), "new").unwrap();
    // The check pauses Spool and finishes. Its helper wakes Spool too late. A pause begins a
    // moment after it was asked for, and until then Spool would end the helper with the check.
    fs::write(
        p.root().join("check"),
        r#"(sleep 2; kill -CONT "$PPID") &
kill -STOP "$PPID"
until ps -o state= -p "$PPID" | grep -q T; do sleep 0.01; done
grep -qx new code"#,
    )
    .unwrap();
    assert_eq!(p.run(0)["status"], "already_passing");
}

#[test]
fn a_live_reservation_excludes_other_processes_on_the_same_account() {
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

// A probe reads an operator-owned response file. A real dispatch leaves
// a separate marker so readiness tests can detect even an unbilled launch.
fn probe_worker(p: &Project, name: &str, answer: &str) -> Value {
    let script = r#"
        set -eu
        if [ "${3-}" = --probe ]; then
            [ -z "$(cat)" ] || exit 3
            echo probe >> "$1/$2.events"
            cat "$1/$2.reply"
        else
            echo dispatch >> "$1/$2.events"
            printf '%s' '{"brief":"fixed","edits":{"code":"new"}}'
        fi"#;
    fs::write(p.root().join(format!("{name}.reply")), answer).unwrap();
    json!({"group":"shared","units":1,"context_bytes":8192,"probe":true,
        "command":["sh","-c",script,"worker",p.root(),name]})
}

const READY: &str = r#"{"version":1,"state":"available","evidence":"worker_ready"}"#;
const OFF: &str = r#"{"version":1,"state":"unavailable","evidence":"worker_unavailable"}"#;

#[test]
fn automatic_routes_can_fall_back_but_pinned_routes_never_do() {
    let mut p = Project::new();
    p.pool["resources"]["a"] = probe_worker(&p, "a", OFF);
    p.pool["resources"]["b"] = probe_worker(&p, "b", READY);
    p.pool["actions"]["two"] = json!({"writer":"b"});
    p.pool["actions"]["three"] = json!({"writer":"b"});
    p.pool["planner"] = json!(["printf", "%s", r#"{"action":"one"}"#]);
    let offline = parse(&p.out(&["plan", "m.json"], 0).stdout);
    assert_eq!(offline["action"], "one");
    p.out(&["doctor"], 0);
    assert!(!p.root().join("a.events").exists());
    p.write(
        "policy",
        &json!({"version":1,"pool_sha256":offline["pool_sha256"],"routes":{"test":"one"}}),
    );
    for args in [
        vec!["--action", "one"],
        vec!["--policy", "policy"],
        vec!["--planner"],
    ] {
        let mut cmd = vec!["plan", "m.json", "--live"];
        cmd.extend(args);
        let err = p.out(&cmd, 2);
        assert!(String::from_utf8_lossy(&err.stderr).contains("worker_unavailable"));
    }
    assert!(!p.root().join("b.events").exists());
    let live = parse(&p.out(&["plan", "m.json", "--live"], 0).stdout);
    assert_eq!(live["action"], "three");
    assert_eq!(live["observations"]["b"]["evidence"], "worker_ready");
    assert_eq!(
        fs::read_to_string(p.root().join("b.events")).unwrap(),
        "probe\n"
    );
    assert!(!p.root().join(".spool").exists());
    let result = parse(
        &p.out(&["run", "m.json", "--id", "fallback", "--live"], 0)
            .stdout,
    );
    assert_eq!(result["status"], "verified");
    assert_eq!(result["action"], "three");
    assert_eq!(result["units"], 1);
    assert_eq!(
        fs::read_to_string(p.root().join("b.events")).unwrap(),
        "probe\nprobe\nprobe\ndispatch\n"
    );
}

#[test]
fn no_probe_without_protocol_permission_or_mission_scope() {
    let mut p = Project::new();
    p.pool["resources"]["a"] = probe_worker(&p, "a", READY);
    let events = p.root().join("a.events");
    p.pool["resources"]["a"]["probe"] = json!(false);
    let legacy = parse(&p.out(&["pool"], 0).stdout);
    p.pool["resources"]["a"]
        .as_object_mut()
        .unwrap()
        .remove("probe");
    assert_eq!(
        parse(&p.out(&["pool"], 0).stdout)["pool_sha256"],
        legacy["pool_sha256"]
    );
    p.out(&["plan", "m.json", "--live"], 2);
    p.out(&["doctor", "--live"], 0);
    p.pool["resources"]["a"]["probe"] = json!(true);
    p.pool["groups"]["shared"]["billing"] = json!("subscription");
    p.out(&["doctor", "--live"], 0);
    p.out(&["plan", "m.json", "--live"], 2);
    p.pool["resources"]["a"]["disabled"] = json!(true);
    p.out(&["doctor", "--live", "--allow", "subscription"], 0);
    p.pool["resources"]["a"]["disabled"] = json!(false);
    p.mission["allow_resources"] = json!(["other"]);
    p.out(&["plan", "m.json", "--live", "--allow", "subscription"], 2);
    assert!(!events.exists());
    let doctor = parse(
        &p.out(&["doctor", "--live", "--allow", "subscription"], 0)
            .stdout,
    );
    assert_eq!(doctor["resources"]["a"]["provider_quota"], "unknown");
    assert_eq!(doctor["resources"]["a"]["authentication"], "unknown");
    assert_eq!(fs::read_to_string(events).unwrap(), "probe\n");
}

#[test]
fn inconclusive_wrong_class_and_untrusted_replies_are_never_admitted_or_logged() {
    let mut p = Project::new();
    for answer in [
        r#"{"version":1,"state":"available","evidence":"PRIVATE"}"#,
        r#"{"version":1,"state":"available","evidence":"worker_ready","debug":"PRIVATE"}"#,
        r#"{"version":1,"state":"available","evidence":"server_unreachable"}"#,
        r#"{"version":1,"state":"unknown","evidence":"inventory_unknown"}"#,
        r#"{"version":1,"state":"available","evidence":"settings_present","billing_class":"api"}"#,
        r#"{"version":2,"state":"available","evidence":"worker_ready"}"#,
        &"PRIVATE".repeat(600),
    ] {
        p.pool["resources"]["a"] = probe_worker(&p, "a", answer);
        let output = p.out(&["run", "m.json", "--id", "bad", "--live"], 2);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE"));
        let diagnostic = p.out(&["doctor", "--live"], 0);
        assert!(!String::from_utf8_lossy(&diagnostic.stdout).contains("PRIVATE"));
        assert_eq!(
            parse(&diagnostic.stdout)["resources"]["a"]["observation"]["state"],
            "unknown"
        );
    }
    assert!(!p.root().join(".spool").exists());
    assert!(
        !fs::read_to_string(p.root().join("a.events"))
            .unwrap()
            .contains("dispatch")
    );
    p.pool["resources"]["a"] = probe_worker(
        &p,
        "a",
        r#"{"version":1,"state":"available","evidence":"settings_present","billing_class":"api"}"#,
    );
    p.pool["groups"]["shared"]["billing"] = json!("credit");
    p.out(&["plan", "m.json", "--live", "--allow", "credit"], 0);
}

#[test]
fn a_worker_that_is_not_ready_says_what_to_do() {
    let mut p = Project::new();
    for (evidence, step) in [
        ("server_unreachable", "Start its server."),
        (
            "model_missing",
            "Load its model, for Ollama with ollama pull.",
        ),
        ("cli_missing", "Install its program, or put it on PATH."),
        ("signed_out", "Sign in to its program."),
        (
            "placeholder",
            "Fill in what its command in pool.json leaves open.",
        ),
        (
            "workspace_invalid",
            "Its workspace has to be an empty folder.",
        ),
        (
            "sandbox_missing",
            "Its sandbox needs bubblewrap and socat. On Debian and Ubuntu: sudo apt-get install bubblewrap socat",
        ),
        (
            "settings_missing",
            "This page names its keys and settings: https://github.com/ashlrai/spool/blob/main/docs/providers.md",
        ),
    ] {
        let answer = json!({"version":1,"state":"unavailable","evidence":evidence});
        p.pool["resources"]["a"] = probe_worker(&p, "a", &answer.to_string());
        let output = p.out(&["plan", "m.json", "--live"], 2);
        let said = parse(&output.stderr)["error"].to_string();
        let line = format!("probe unavailable: a ({evidence}). {step}");
        assert!(said.contains(&line), "{said}");
    }
    // The settings of a session in the cloud of its maker are on a page of their own.
    let answer = json!({"version":1,"state":"unavailable","evidence":"settings_missing"});
    p.pool["resources"]["a"] = probe_worker(&p, "a", &answer.to_string());
    p.pool["resources"]["a"]["target"] = json!({"kind":"hosted_session","provider":"claude"});
    p.pool["groups"]["shared"]["billing"] = json!("subscription");
    let output = p.out(&["plan", "m.json", "--live", "--allow", "subscription"], 2);
    let said = parse(&output.stderr)["error"].to_string();
    assert!(said.contains("/blob/main/docs/hosted.md"), "{said}");
}

#[test]
fn changed_health_is_checked_after_baseline_and_preserved_on_resume() {
    let mut p = Project::new();
    p.pool["resources"]["a"] = probe_worker(&p, "a", READY);
    p.mission["verify"] = json!([
        "sh",
        "-c",
        r#"printf '%s' "$2" > "$1"; grep -qx new code"#,
        "check",
        p.root().join("a.reply"),
        OFF
    ]);
    p.out(&["run", "m.json", "--id", "live", "--live"], 2);
    let before = parse(&p.out(&["status", "live"], 1).stdout);
    assert_eq!(before["pending"], false);
    assert_eq!(before["units"], 0);
    assert!(!p.root().join(".spool/capacity.json").exists());
    fs::write(p.root().join("a.reply"), READY).unwrap();
    p.out(&["resume", "m.json", "--id", "live"], 2);
    let result = parse(
        &p.out(&["resume", "m.json", "--id", "live", "--live"], 0)
            .stdout,
    );
    assert_eq!(result["status"], "verified");
    assert_eq!(result["units"], 1);
    assert_eq!(
        fs::read_to_string(p.root().join("a.events")).unwrap(),
        "probe\nprobe\nprobe\ndispatch\n"
    );
}

#[test]
fn a_resume_without_capacity_starts_no_probe() {
    let mut p = Project::new();
    p.pool["resources"]["a"] = probe_worker(&p, "a", READY);
    p.mission["verify"] = json!([
        "sh",
        "-c",
        r#"printf '%s' "$2" > "$1"; grep -qx new code"#,
        "check",
        p.root().join("a.reply"),
        OFF
    ]);
    // The worker goes away after the plan, so the run stops before its call.
    p.out(&["run", "m.json", "--id", "full", "--live"], 2);
    fs::write(p.root().join("a.reply"), READY).unwrap();
    let events = || fs::read_to_string(p.root().join("a.events")).unwrap();
    assert_eq!(events(), "probe\nprobe\n");
    let resume = ["resume", "m.json", "--id", "full", "--live"];
    let spent = |units: u64| {
        p.write(
            ".spool/capacity.json",
            &json!({"spent":{"shared":units},"pending":{}}),
        )
    };
    spent(20);
    for _ in 0..2 {
        let error = p.out(&resume, 2);
        assert!(String::from_utf8_lossy(&error.stderr).contains("quota exhausted"));
    }
    assert_eq!(events(), "probe\nprobe\n");
    spent(19);
    assert_eq!(parse(&p.out(&resume, 0).stdout)["status"], "verified");
    assert_eq!(events(), "probe\nprobe\nprobe\ndispatch\n");
}

#[test]
fn writer_capacity_lost_during_probes_cannot_charge_readers() {
    let mut p = Project::new();
    p.mission["budget"] = json!(2);
    p.pool["actions"]["one"]["readers"] = json!(["reader"]);
    p.pool["resources"]["reader"] = probe_worker(&p, "reader", READY);
    p.pool["resources"]["a"] = probe_worker(&p, "writer", READY);
    p.pool["groups"]["shared"]["limit"] = json!(2);
    // Simulate another run using one unit after the initial plan. The
    // reader still fits by itself, but there is no budget for its writer.
    p.pool["resources"]["a"]["command"][2] = json!(
        r#"
        set -eu
        if [ -d "$1/.spool" ]; then
            printf '%s' '{"spent":{"shared":1},"pending":{}}' > "$1/.spool/capacity.json"
        fi
        cat "$1/$2.reply"
    "#
    );
    let error = p.out(&["run", "m.json", "--id", "contended", "--live"], 2);
    assert!(String::from_utf8_lossy(&error.stderr).contains("quota exhausted"));
    let ledger = p.read(".spool/capacity.json");
    assert_eq!(ledger, json!({"spent":{"shared":1},"pending":{}}));
    assert_eq!(
        fs::read_to_string(p.root().join("reader.events")).unwrap(),
        "probe\nprobe\n"
    );
}

#[test]
fn actions_can_limit_but_never_raise_mission_attempts_or_spending() {
    let mut p = Project::new();
    p.mission["attempts"] = json!(3);
    p.mission["budget"] = json!(2);
    p.pool["resources"]["a"]["command"] = json!([
        "printf",
        "%s",
        r#"{"brief":"try","edits":{"code":"wrong"}}"#
    ]);
    for invalid in [0, 9] {
        p.pool["actions"]["one"]["max_attempts"] = json!(invalid);
        p.out(&["plan", "m.json"], 2);
    }
    for (ceiling, budget, expected) in [(1, 2, 1), (8, 2, 2), (8, 10, 3)] {
        p.pool["actions"]["one"]["max_attempts"] = json!(ceiling);
        p.mission["budget"] = json!(budget);
        let plan = parse(&p.out(&["plan", "m.json"], 0).stdout);
        assert_eq!(plan["max_attempts"], expected);
        assert_eq!(plan["max_units"], expected);
        let run = parse(
            &p.out(&["run", "m.json", "--id", &format!("at-{expected}")], 1)
                .stdout,
        );
        assert_eq!(run["units"], expected);
        assert_eq!(run["status"], "failed");
    }
}

#[test]
fn empty_hint_map_preserves_input_identity_and_invalid_hints_are_refused() {
    let mut p = Project::new();
    let original = p.run(0);
    p.mission["verify_hints"] = json!({});
    let resumed = parse(&p.out(&["resume", "m.json", "--id", "test"], 0).stdout);
    assert_eq!(original["input_sha256"], resumed["input_sha256"]);
    for hints in [
        json!({"invalid key":"private"}),
        json!({"blank":"  "}),
        json!({"too_long":"x".repeat(449)}),
        json!({"control":"untrusted\nsuffix"}),
        json!(
            (0..33)
                .map(|n| (n.to_string(), "x"))
                .collect::<std::collections::BTreeMap<_, _>>()
        ),
    ] {
        p.mission["verify_hints"] = hints;
        p.out(&["plan", "m.json"], 2);
    }
}

#[test]
fn positional_planner_decision_cannot_choose_an_action() {
    let mut p = Project::new();
    p.pool["planner"] = json!(["printf", "%s", r#"["one"]"#]);
    p.out(&["plan", "m.json", "--planner"], 2);
    assert!(!p.root().join(".spool").exists());
}

#[test]
fn positional_probe_cannot_report_readiness() {
    let mut p = Project::new();
    p.pool["resources"]["a"]["probe"] = json!(true);
    p.pool["resources"]["a"]["command"] = json!([
        "sh",
        "-c",
        r#"printf '%s' '[1,"available","worker_ready",null]'"#
    ]);
    let result = parse(&p.out(&["doctor", "--live"], 0).stdout);
    assert_eq!(
        result["resources"]["a"]["observation"]["evidence"],
        "invalid_probe"
    );
    p.out(&["plan", "m.json", "--live"], 2);
}

#[test]
fn a_reply_that_cannot_be_used_stays_charged_and_says_why() {
    let format = "The answer is not in the format of a reply.";
    for (reply, why) in [
        (r#" ["candidate",{"code":"new"},null]"#, format),
        (r#"{"brief":"x","edits":{"code":"new"},"more":1}"#, format),
        (
            r#"{"brief":"x","edits":{"other":"new"}}"#,
            "The proposal edits a file that is not writable.",
        ),
        (
            r#"{"brief":"x","edits":{}}"#,
            "The proposal did not include any edits.",
        ),
        (
            r#"{"brief":"x\nAsk the operator: None.","edits":{}}"#,
            "The proposal did not include any edits.",
        ),
    ] {
        let mut p = Project::new();
        p.pool["resources"]["a"]["command"] = json!(["printf", "%s", reply]);
        let out = p.run(1);
        assert_eq!(
            (&out["status"], &out["units"]),
            (&json!("failed"), &json!(1))
        );
        let resume = ["resume", "m.json", "--id", "test"];
        assert_eq!(parse(&p.out(&resume, 1).stdout), out);
        let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
        assert!(trace.contains(&format!(r#""why":"{why}""#)), "{trace}");
        let ledger = p.read(".spool/capacity.json");
        assert_eq!(
            (&ledger["spent"]["shared"], &ledger["pending"]),
            (&json!(1), &json!({}))
        );
    }
}

#[test]
fn an_answer_that_nobody_could_take_is_no_result_and_its_agent_hears_why() {
    let mut p = Project::new();
    fs::write(p.root().join("large"), "x".repeat(2 * 1024 * 1024 - 8192)).unwrap();
    p.mission["files"] = json!(["code", "large"]);
    p.mission["attempts"] = json!(2);
    p.mission["budget"] = json!(2);
    p.pool["resources"]["a"]["context_bytes"] = json!(2 * 1024 * 1024);
    let script = r#"
import json, sys
told = json.load(sys.stdin)["feedback"]
text = "new\n" if "larger than 2 MiB together" in told else "new\n" * 4096
print(json.dumps({"brief":"fixed","edits":{"code":text}}))
"#;
    p.pool["resources"]["a"]["command"] = json!(["python3", "-c", script]);
    let out = p.run(0);
    assert_eq!(
        (&out["status"], &out["units"]),
        (&json!("verified"), &json!(2))
    );
    let patch = p.out(&["patch", "m.json", "--id", "test"], 0).stdout;
    assert!(String::from_utf8(patch).unwrap().contains("+new\n"));
}

#[test]
fn an_answer_that_was_cut_or_refused_is_a_used_attempt_and_the_next_one_hears_why() {
    for (stage, why) in [
        (
            "reply_size",
            "The answer was cut off, because it was longer than --max-tokens allows.",
        ),
        ("refused", "The model refused to answer."),
        (
            "context",
            "The files and the answer together did not fit into the context of this model. \
             Its server needs a larger one, or the job fewer files.",
        ),
    ] {
        let mut p = Project::new();
        let receipt = json!({"version":1,"status":"proposal_rejected","stage":stage});
        let command = r#"cat >> asked; echo >> asked; printf %s "$1"; exit 66"#;
        let asked = p.root().join("asked");
        let command = command.replace("asked", asked.to_str().unwrap());
        p.pool["resources"]["a"]["command"] =
            json!(["sh", "-c", command, "sh", receipt.to_string()]);
        p.mission["attempts"] = json!(2);
        p.mission["budget"] = json!(5);
        let out = p.run(1);
        assert_eq!(
            (&out["status"], &out["units"]),
            (&json!("failed"), &json!(2))
        );
        let asked = fs::read_to_string(asked).unwrap();
        let heard = asked
            .lines()
            .map(|line| parse(line.as_bytes())["feedback"].clone());
        let heard: Vec<_> = heard.collect();
        assert_eq!(heard, ["", &*format!("Previous proposal rejected. {why}")]);
        let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
        assert!(trace.contains(&format!(r#""why":"{why}""#)), "{trace}");
    }
}

#[test]
fn a_worker_that_runs_out_of_time_or_is_killed_ends_its_call() {
    for (command, why) in [
        (json!(["sleep", "30"]), "command timed out"),
        (json!(["sh", "-c", "kill -9 $$"]), "it was killed"),
        (
            json!(["no-such-program"]),
            "could not start command no-such-program. Check that it is installed",
        ),
    ] {
        let mut p = Project::new();
        p.mission["timeout_ms"] = json!(500);
        p.pool["resources"]["a"]["command"] = command;
        assert_eq!(p.run(1)["status"], "held");
        let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
        assert!(trace.contains(&format!(r#""why":"{why}"#)), "{trace}");
        assert_eq!(p.read(".spool/capacity.json")["pending"], json!({}));
    }
}

#[test]
fn a_program_that_is_there_but_cannot_start_is_not_called_missing() {
    let mut p = Project::new();
    // It exists, but nobody may execute it.
    p.pool["resources"]["a"]["command"] = json!(["/dev/null"]);
    assert_eq!(p.run(1)["status"], "held");
    let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
    let why = r#""why":"could not start command /dev/null"#;
    assert!(trace.contains(why), "{trace}");
    assert!(trace.contains(r#""stage":"not_started""#), "{trace}");
    assert!(!trace.contains("Check that it is installed"), "{trace}");
}

#[test]
fn a_script_with_a_missing_interpreter_is_not_called_missing() {
    let mut p = Project::new();
    let script = p.root().join("worker");
    fs::write(&script, "#!/no/such/interpreter\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    p.pool["resources"]["a"]["command"] = json!([&script]);
    assert_eq!(p.run(1)["status"], "held");
    let trace = String::from_utf8(p.out(&["trace", "test"], 0).stdout).unwrap();
    let why = format!(r#""why":"could not start command {}"#, script.display());
    assert!(trace.contains(&why), "{trace}");
    assert!(!trace.contains("Check that it is installed"), "{trace}");
}

#[test]
fn managed_environments_require_exact_fresh_probe_and_explicit_billing() {
    for kind in ["hosted_session", "vm", "serverless", "computer"] {
        let mut p = Project::new();
        let target = json!({"kind":kind,"provider":"example","accelerator":"test-gpu"});
        p.pool["groups"]["shared"]["billing"] = json!("subscription");
        p.pool["resources"]["a"] = probe_worker(&p, "a", READY);
        p.pool["resources"]["a"]["target"] = target.clone();
        p.pool["resources"]["a"]["capabilities"] = json!(["test-gpu"]);
        p.mission["requires"] = json!(["test-gpu"]);
        let run = ["run", "m.json", "--id", "remote", "--live", "--all-in"];
        p.out(&["plan", "m.json", "--all-in"], 2);
        p.out(&["plan", "m.json", "--live"], 2);
        assert!(!p.root().join("a.events").exists());
        p.out(&run, 2);
        let mut ready = json!({"version":1,"state":"available","target":target,"evidence":"worker_ready","billing_class":"subscription"});
        for invalid in [
            json!(null),
            json!([kind, "example", "test-gpu"]),
            json!({"kind":kind,"provider":"example"}),
            json!({"kind":kind,"provider":"other","accelerator":"test-gpu"}),
        ] {
            ready["target"] = invalid;
            p.write("a.reply", &ready);
            p.out(&run, 2);
        }
        ready["target"] = target;
        ready["evidence"] = json!("cli_present");
        p.write("a.reply", &ready);
        p.out(&run, 2);
        ready["evidence"] = json!("worker_ready");
        ready["billing_class"] = Value::Null;
        p.write("a.reply", &ready);
        p.out(&run, 2);
        assert!(!p.root().join(".spool").exists());
        ready["billing_class"] = json!("subscription");
        p.write("a.reply", &ready);
        let success = parse(&p.out(&run, 0).stdout);
        assert_eq!(success["status"], "verified");
        assert_eq!(success["units"], 1);
        assert_eq!(
            fs::read_to_string(p.root().join("a.events"))
                .unwrap()
                .matches("dispatch")
                .count(),
            1
        )
    }
}

#[test]
fn a_disappearing_allocation_can_resume_without_billing_the_lost_slot() {
    let mut p = Project::new();
    let target = json!({"kind":"vm","provider":"example","accelerator":"test-gpu"});
    let ready = json!({"version":1,"state":"available","target":target,"evidence":"worker_ready","billing_class":"subscription"});
    p.pool["groups"]["shared"]["billing"] = json!("subscription");
    p.pool["resources"]["a"] = probe_worker(&p, "a", &ready.to_string());
    p.pool["resources"]["a"]["target"] = target;
    p.pool["resources"]["a"]["capabilities"] = json!(["test-gpu"]);
    p.mission["verify"] = json!([
        "sh",
        "-c",
        r#"printf '%s' "$2" > "$1"; grep -qx new code"#,
        "check",
        p.root().join("a.reply"),
        READY
    ]);
    p.out(
        &[
            "run",
            "m.json",
            "--id",
            "leased",
            "--live",
            "--allow",
            "subscription",
        ],
        2,
    );
    assert!(!p.root().join(".spool/capacity.json").exists());
    p.write("a.reply", &ready);
    let receipt = parse(
        &p.out(
            &[
                "resume",
                "m.json",
                "--id",
                "leased",
                "--live",
                "--allow",
                "subscription",
            ],
            0,
        )
        .stdout,
    );
    assert_eq!(receipt["status"], "verified");
    assert_eq!(receipt["units"], 1);
}

#[test]
fn each_worker_call_and_probe_makes_only_one_folder() {
    let mut p = Project::new();
    // The worker counts the separate folders that Spool made for it.
    let script = r#"
        set -eu
        cwd=$(pwd -P)
        temp=$(cd "$TMPDIR" && pwd -P)
        case "$temp/" in
            "$cwd"/*) echo 1 >> "$1/folders" ;;
            *) echo 2 >> "$1/folders" ;;
        esac
        if [ "${3-}" = --probe ]; then
            printf '%s' "$2"
        else
            printf '%s' '{"brief":"fixed","edits":{"code":"new"}}'
        fi"#;
    p.pool["resources"]["a"]["probe"] = json!(true);
    p.pool["resources"]["a"]["command"] = json!(["sh", "-c", script, "worker", p.root(), READY]);
    p.out(&["run", "m.json", "--id", "test", "--live"], 0);
    // Two probes and one dispatch.
    assert_eq!(
        fs::read_to_string(p.root().join("folders")).unwrap(),
        "1\n1\n1\n"
    );
}

#[test]
fn a_file_in_the_current_folder_is_never_found_as_a_program() {
    // A pool that names PATH does not bring the current folder back.
    for (entry, env) in [(".", json!([])), ("", json!([])), (".", json!(["PATH"]))] {
        let mut p = Project::new();
        let script = r#"
            printf '#!/bin/sh\n' > planted
            chmod 700 planted
            if planted 2> /dev/null; then exit 4; fi
            printf '%s' '{"brief":"fixed","edits":{"code":"new"}}'"#;
        p.pool["resources"]["a"]["command"] = json!(["sh", "-c", script]);
        p.pool["resources"]["a"]["env"] = env;
        let path = format!("{entry}:{}", std::env::var("PATH").unwrap());
        let run = ["run", "m.json", "--id", "test"];
        let out = p.command(&run).env("PATH", path).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{entry:?} {out:?}");
        assert_eq!(parse(&out.stdout)["status"], "verified");
    }
}

/// Windows starts a program with 1 MB of stack.
#[test]
fn every_command_fits_the_smallest_stack() {
    let run = format!("ulimit -s 1000 && '{}' --help", env!("CARGO_BIN_EXE_spool"));
    let out = Command::new("sh").args(["-c", &run]).output().unwrap();
    assert!(out.status.success(), "{:?}", out.status);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Usage: spool"));
}

fn signaled(command: &mut Command, ignores: bool) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    // Whoever runs these tests can ignore signals, and a program inherits that.
    // SAFETY: signal is async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                let how = match signal {
                    libc::SIGINT | libc::SIGHUP if ignores => libc::SIG_IGN,
                    _ => libc::SIG_DFL,
                };
                libc::signal(signal, how);
            }
            Ok(())
        })
    };
    let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
    quiet.spawn().unwrap()
}

fn pid(path: &Path) -> i32 {
    let start = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "{path:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn send(spool: &std::process::Child, signal: i32) {
    // SAFETY: no pointer, and the child is not reaped yet.
    unsafe { libc::kill(spool.id() as i32, signal) };
}

fn gone(pid: i32) -> bool {
    let start = Instant::now();
    while alive(pid) && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

/// It works until `go` is there.
const LONG_CHECK: &str = r#"grep -qx new code || exit 1
sleep 60 &
echo $! > "$0.child"
echo $$ > "$0.pid"
until [ -e "$0.go" ]; do sleep 0.05; done"#;

#[test]
fn a_check_ends_with_its_spool_and_the_run_goes_on_later() {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let mut p = Project::new();
        p.mission["timeout_ms"] = json!(60_000);
        fs::write(p.root().join("check"), LONG_CHECK).unwrap();
        let mut spool = signaled(&mut p.command(&["run", "m.json", "--id", "test"]), false);
        let check = ["check.pid", "check.child"].map(|name| pid(&p.root().join(name)));
        send(&spool, signal);
        // A shell sees the same as before: this signal ended it.
        assert_eq!(spool.wait().unwrap().signal(), Some(signal));
        assert!(
            check.map(gone) == [true; 2],
            "{signal} left the check behind"
        );
        // It did not count as an answer, and no agent is asked again.
        fs::write(p.root().join("check.go"), "").unwrap();
        let said = p.out(&["resume", "m.json", "--id", "test"], 0);
        assert_eq!(parse(&said.stdout)["status"], "verified");
        assert_eq!(p.read(".spool/capacity.json")["spent"]["shared"], 1);
    }
}

#[test]
fn a_spool_that_ignores_a_closed_terminal_still_does() {
    let mut p = Project::new();
    p.mission["timeout_ms"] = json!(60_000);
    fs::write(p.root().join("check"), LONG_CHECK).unwrap();
    let mut spool = signaled(&mut p.command(&["run", "m.json", "--id", "test"]), true);
    pid(&p.root().join("check.pid"));
    // As nohup starts it, and as a script starts what it puts in the background.
    for signal in [libc::SIGHUP, libc::SIGINT] {
        send(&spool, signal);
    }
    fs::write(p.root().join("check.go"), "").unwrap();
    assert_eq!(spool.wait().unwrap().code(), Some(0));
}

#[test]
fn a_signal_ends_all_checks_of_a_shift_and_no_agent() {
    let mut p = Project::new();
    p.mission["timeout_ms"] = json!(60_000);
    p.pool["groups"]["shared"]["slots"] = json!(3);
    // An agent has its own way to end, and needs time to save its sign-in.
    let agent =
        r#"case "$(cat)" in *slow*) echo $$ > "$0/agent"; exec sleep 60;; esac; printf %s "$1""#;
    let answer = json!({"brief":"fixed","edits":{"code":"new"}}).to_string();
    p.pool["resources"]["a"]["command"] = json!(["sh", "-c", agent, p.root(), answer]);
    for name in ["one", "two", "slow"] {
        let check = p.root().join(name);
        fs::write(&check, LONG_CHECK).unwrap();
        p.mission["goal"] = json!(name);
        p.mission["verify"] = json!(["sh", check]);
        p.mission["verify_files"] = json!([name]);
        p.out(&["queue", "add", "m.json", "--id", name], 0);
    }
    let mut spool = signaled(&mut p.command(&["queue", "work", "--jobs", "3"]), false);
    let checks = ["one.pid", "one.child", "two.pid", "two.child"];
    let checks = checks.map(|name| pid(&p.root().join(name)));
    let agent = pid(&p.root().join("agent"));
    send(&spool, libc::SIGTERM);
    assert_eq!(spool.wait().unwrap().signal(), Some(libc::SIGTERM));
    let ended = checks.map(gone);
    let works = alive(agent);
    // SAFETY: no pointer. It leads a group of its own.
    unsafe { libc::kill(agent, libc::SIGKILL) };
    assert!(ended == [true; 4] && works, "{ended:?} {works}");
}

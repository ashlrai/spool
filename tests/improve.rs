//! A project that improves itself asks for changes to its areas: an idea of its own or of a person,
//! what broke, several at once. The other tests of it are in `improve_land.rs`, `improve_issues.rs`,
//! `improve_repairs.rs`, `improve_ship.rs`, `improve_red.rs` and `improve_pulls.rs`. In one file
//! they took longer than a check may take, and one computer had to run them all.
#![allow(dead_code, unused_imports)]

#[cfg(unix)]
#[path = "support/mod.rs"]
mod support;
#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

#[cfg(unix)]
fn first_change_fixture() -> Factory {
    let f = Factory::new();
    let app = f.root().join("app");
    for name in ["code_.py", "check.py", "whole.py", "checks.json"] {
        fs::remove_file(app.join(name)).unwrap();
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in ["hello.py", "other.py", "test_hello.py", "test_other.py"] {
        fs::copy(source.join("examples/checks").join(name), app.join(name)).unwrap();
    }
    fs::write(
        app.join("Makefile"),
        "test-hello:\n\tpython3 -B -m unittest test_hello\ntest-other:\n\tpython3 -B -m unittest test_other\n",
    )
    .unwrap();
    f.commit("Use the bundled check demo");
    f.program(json!({"aim":"Let a greeting name its recipient.",
        "areas":[{"id":"hello","files":["hello.py"],"tests":["test_hello.py"],
            "test":[PYTHON,"-B","-m","unittest","test_hello"]}],
        "judges":["bob"],"budget":4}));
    let test = fs::read_to_string(app.join("test_hello.py")).unwrap();
    let test = format!(
        "{test}\n    def test_greeting_can_name_someone(self):\n        self.assertEqual(greet(\"Ada\"), \"hello Ada\")\n"
    );
    let answer = json!({"brief":"Let a greeting name its recipient.", "edits":{
        "hello.py":"def greet(name=None):\n    return f\"hello {name}\" if name else \"hello\"\n",
        "test_hello.py":test
    }});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let verdict = json!({"verdict":"land","reason":"The added case proves that greetings can name someone.",
        "quote":"self.assertEqual(greet(\"Ada\"), \"hello Ada\")","next":""});
    let answer = json!({"brief":"Judged.","edits":{"verdict.json":verdict.to_string()}});
    fs::write(f.root().join("verdict"), answer.to_string()).unwrap();
    f
}

#[cfg(unix)]
fn first_change_clock(f: &Factory, args: &[&str]) -> std::process::Output {
    Command::new(PYTHON)
        .arg("-B")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/first_change.py"))
        .arg(f.root().join("app"))
        .args(["--spool", env!("CARGO_BIN_EXE_spool"), "--agent", "ann"])
        .arg("--pool")
        .arg(f.root().join("pool.json"))
        .arg("--plan")
        .arg(f.root().join("improve.json"))
        .args(args)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
#[ignore = "offline performance fixture; run explicitly with --ignored --nocapture"]
fn first_change_clock_with_a_one_second_check() {
    let f = first_change_fixture();
    let app = f.root().join("app");
    fs::write(
        app.join("Makefile"),
        "test-hello:\n\tsleep 1\n\tpython3 -B -m unittest test_hello\n",
    )
    .unwrap();
    f.commit("Run one slow check");
    f.program(json!({"aim":"Let a greeting name its recipient.",
        "areas":[{"id":"hello","files":["hello.py"],"tests":["test_hello.py"],
            "test":["make","test-hello"],"parallel_proof_seconds":60}],
        "judges":["bob"],"budget":4}));
    let spool = std::env::var("SPOOL_FIRST_CHANGE_EXEC").ok();
    let args = spool
        .as_deref()
        .map_or_else(Vec::new, |path| vec!["--spool", path]);
    let run = first_change_clock(&f, &args);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    println!("{}", String::from_utf8_lossy(&run.stdout));
}

#[cfg(unix)]
#[test]
fn first_change_clock_times_setup_checks_and_a_proven_change() {
    let f = first_change_fixture();
    let head = f.git(&["rev-parse", "HEAD"]);
    let run = first_change_clock(&f, &[]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report: Value = serde_json::from_slice(&run.stdout).unwrap();
    let stages = report["stages"].as_array().unwrap();
    assert_eq!(
        stages
            .iter()
            .map(|stage| stage["stage"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["init", "check --write", "check", "improve"]
    );
    assert!(
        stages
            .iter()
            .all(|stage| stage["seconds"].as_f64().unwrap() >= 0.0)
    );
    assert_ne!(report["commit"], head);
    assert_eq!(f.asked(false)[0]["by"], "ann");
    assert_eq!(f.asked(true)[0]["by"], "bob");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(f.git(&["status", "--porcelain"]), "");
    println!("{}", String::from_utf8_lossy(&run.stdout));
}

#[cfg(unix)]
#[test]
fn a_loop_whose_program_was_replaced_goes_on_with_the_new_one() {
    let f = Factory::new();
    let bin = f.root().join("bin");
    fs::create_dir(&bin).unwrap();
    let install = || {
        support::install_cli(&bin.join("next"));
        fs::rename(bin.join("next"), bin.join("spool")).unwrap();
    };
    install();
    // It asks for nothing before that.
    f.json(&["improve", "pause"]);
    let args = ["improve", "run", "improve.json", "--interval-seconds", "1"];
    let this = f.spool(&[&args[..], &["--for-seconds", "60"]].concat());
    let mut looping = Command::new(bin.join("spool"));
    looping.args(this.get_args()).current_dir(f.root());
    for (name, value) in this.get_envs() {
        match value {
            Some(value) => looping.env(name, value),
            None => looping.env_remove(name),
        };
    }
    let mut looping = looping.stdout(Stdio::null()).spawn().unwrap();
    let soon = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            sleep(Duration::from_millis(50));
        }
    };
    let status = || f.json(&["improve", "status"]);
    soon("it runs", &|| status()["running"] == true);
    install();
    f.json(&["improve", "continue"]);
    soon("it asks", &|| status()["open"][0].is_object());
    let job = status()["open"][0]["job"].as_str().unwrap().to_owned();
    let mission = f.root().join(".spool/queue/jobs").join(&job);
    // The loop notes what it wants before it is in the queue.
    let mission = mission.join("mission.json");
    soon("the queue has it", &|| mission.is_file());
    let mission = fs::read(mission).unwrap();
    let mission: Value = serde_json::from_slice(&mission).unwrap();
    // The new file, under whichever name: a Mac also reaches `/private/tmp` as `/tmp`.
    let program = bin.canonicalize().unwrap().join("spool");
    let named = mission["verify"][0].as_str().unwrap();
    assert_eq!(fs::canonicalize(named).unwrap(), program);
    f.json(&["queue", "work", "--live"]);
    assert_eq!(f.json(&["queue", "status", &job])["status"], "verified");
    let _ = looping.kill();
    let _ = looping.wait();
}

#[cfg(unix)]
#[test]
fn first_change_clock_can_dispatch_a_writer_without_a_probe() {
    let f = first_change_fixture();
    let file = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    pool["resources"]["ann"]["probe"] = json!(false);
    fs::write(&file, pool.to_string()).unwrap();

    let run = first_change_clock(&f, &[]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(f.asked(false)[0]["by"], "ann");
}

#[cfg(unix)]
#[test]
fn first_change_clock_inherits_a_null_area_judge() {
    let f = first_change_fixture();
    let file = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    pool["groups"]["bob"]["billing"] = json!("credit");
    fs::write(&file, pool.to_string()).unwrap();
    let file = f.root().join("improve.json");
    let mut plan: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    plan["areas"][0]["judge"] = Value::Null;
    fs::write(&file, plan.to_string()).unwrap();

    let run = first_change_clock(&f, &["--timeout", "60"]);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        !run.status.success() && err.contains("judge bob requires --allow credit"),
        "{err}"
    );
    assert_eq!(f.asked(false)[0]["by"], "ann");
    assert!(f.asked(true).is_empty());
}

#[cfg(unix)]
#[test]
fn first_change_clock_does_not_require_a_paid_judge_for_a_later_area() {
    let f = first_change_fixture();
    let file = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    pool["groups"]["bob"]["billing"] = json!("credit");
    fs::write(&file, pool.to_string()).unwrap();
    let file = f.root().join("improve.json");
    let mut plan: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    plan["areas"][0]["judge"] = json!("after");
    plan["areas"].as_array_mut().unwrap().push(json!({
        "id":"other","files":["other.py"],"tests":["test_other.py"],
        "test":[PYTHON,"-B","-m","unittest","test_other"],"judge":"before"
    }));
    plan["budget"] = json!(8);
    fs::write(&file, plan.to_string()).unwrap();

    let run = first_change_clock(&f, &[]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(f.asked(false)[0]["by"], "ann");
    assert!(f.asked(true).is_empty());
}

#[cfg(unix)]
#[test]
fn first_change_clock_never_grants_paid_billing_without_permission() {
    let f = first_change_fixture();
    let file = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    pool["groups"]["ann"]["billing"] = json!("api");
    pool["groups"]["bob"]["billing"] = json!("credit");
    fs::write(&file, pool.to_string()).unwrap();

    for (args, message, writer_called) in [
        (&[][..], "writer ann requires --allow api", false),
        (
            &["--allow", "api"][..],
            "judge bob requires --allow credit",
            true,
        ),
    ] {
        let run = first_change_clock(&f, args);
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success() && err.contains(message), "{err}");
        assert_eq!(!f.asked(false).is_empty(), writer_called);
        assert!(f.asked(true).is_empty());
    }
    let run = first_change_clock(&f, &["--allow", "api,credit"]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(f.asked(false)[0]["by"], "ann");
    assert_eq!(f.asked(true)[0]["by"], "bob");
}

#[test]
fn past_failures_do_not_block_the_only_writer_that_can_do_the_job() {
    for (limit, expected) in [
        (196608, "short"),
        (196900, "short"), // The minimum fits, but the baseline hint needs room too.
        (200000, "full"),
        (190000, "blocked"),
    ] {
        let f = Factory::new();
        question(&f, 0);
        f.remember(|old| {
            old["log"] = json!([{"job":"old","area":"mean","angle":"defect","state":"nothing",
                "at":1,"why":"\\".repeat(300)}]);
        });
        edit(&f.root().join("pool.json"), |p| {
            p["resources"]["ann"]["context_bytes"] = json!(limit);
            p["resources"]["bob"]["context_bytes"] = json!(300000);
            p["resources"]["ann"]["capabilities"] = json!(["tools"]);
        });
        edit(&f.root().join("improve.json"), |p| {
            p["areas"][0]["read"] = json!(["notes.txt"]);
            p["areas"][0]["requires"] = json!(["tools"]);
        });
        let notes = "🙂".repeat(48750);
        fs::write(f.root().join("app/notes.txt"), &notes).unwrap();
        f.commit("Context");
        f.json(&["improve", "idea", "mean", "Return zero for an empty list."]);
        f.turns(1);
        let asked = f.asked(false);
        if expected == "blocked" {
            assert!(asked.is_empty());
            let status = f.json(&["queue", "status"]);
            assert_eq!(status["counts"]["blocked"], 1);
            assert_eq!(status["units"], 0);
            // One considered action is excluded by capabilities, not input size.
            // Mixed exclusions are not a canonical all-route size diagnosis.
            let report = f.json(&["improve", "status"]);
            assert_eq!(report["blocked_context"], json!([]));
            let open = &report["open"][0];
            assert_eq!(open["state"], "writing");
            assert_eq!(open["queue_status"], "blocked");
            assert!(
                open["why"]
                    .as_str()
                    .unwrap()
                    .contains("No worker has begun")
            );
            continue;
        }
        assert_eq!(asked.len(), 1, "{}", f.json(&["queue", "status"]));
        let request = &asked[0];
        assert_eq!(
            request["files"],
            json!({"code_.py":CODE,"check.py":TEST,"notes.txt":notes})
        );
        assert_eq!(request["writable"], json!(["code_.py", "check.py"]));
        let goal = request["goal"].as_str().unwrap();
        assert!(goal.contains("Return zero for an empty list."));
        assert!(goal.contains("Add a test in check.py"));
        assert_eq!(goal.contains("These came to nothing"), expected == "full");
        f.turns(1);
        assert_eq!(f.pass()["landed"], 1);
    }
}

const LONG: &str = "def mean(rows):\n    total = 0\n    for row in rows:\n        total += row\n    return total / len(rows)\n";

/// A factory about to ask for less code, whose worker answers with this.
fn simplifies(code: &str) -> Factory {
    let f = Factory::new();
    f.program(json!({"attempts":1}));
    fs::write(f.root().join("app/code_.py"), LONG).unwrap();
    f.commit("The long way");
    let answer =
        json!({"brief":"Sum in one expression. The result is the same.","edits":{"code_.py":code}});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let said =
        json!({"verdict":"land","reason":REASON,"quote":"def mean(rows):","next":""}).to_string();
    let answer = json!({"brief":"Judged.","edits":{"verdict.json":said}});
    fs::write(f.root().join("verdict"), answer.to_string()).unwrap();
    question(&f, 6);
    f
}

/// The only area gets this question next.
fn question(f: &Factory, next: usize) {
    let dir = f.root().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    let last = json!({"serial":0,"granted":0,"log":[],
        "areas":{"mean":{"source":"","next":next,"tried":0,"asked_at":0}}});
    fs::write(dir.join("progress.json"), last.to_string()).unwrap();
}

#[test]
fn one_question_asks_for_a_leap_and_a_test_that_counts_it() {
    let f = Factory::new();
    question(&f, 7);
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    let next = &plan["next"][0];
    assert_eq!(next["angle"], "tenfold");
    let goal = next["goal"].as_str().unwrap();
    assert!(goal.contains("ten times better, not ten percent"), "{goal}");
    assert!(goal.contains("as large as that takes") && !goal.contains("smallest change"));
    assert!(goal.contains("Add a test in check.py"), "{goal}");
}

#[test]
fn less_code_lands_without_a_new_test_and_its_lines_are_counted() {
    let f = simplifies(CODE);
    let done = f.round();
    assert_eq!((&done["landed"], &done["lines"]), (&json!(1), &json!(-3)));
    assert_eq!(done["recent"][0]["angle"], "simplify");
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), CODE.trim());
    let asked = f.asked(false).remove(0);
    let goal = asked["goal"].as_str().unwrap();
    assert!(goal.contains("less code") && !goal.contains("Add a test"));
    // It can read the test, but only the code is its to change.
    assert_eq!(asked["writable"], json!(["code_.py"]));
    assert_eq!(asked["files"]["check.py"], TEST);
    let judged = f.asked(true).remove(0);
    assert!(judged["goal"].as_str().unwrap().contains("not just denser"));
}

/// In Rust most tests stand in the source itself.
#[cfg(unix)]
#[test]
fn a_source_that_holds_its_own_tests_is_an_area_by_itself() {
    let source = |body: &str, more: &str| {
        format!(
            "pub fn mean(a: &[i32]) -> i32 {{\n{body}}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n\n    #[test]\n    fn two() {{\n        assert_eq!(mean(&[1, 3]), 2);\n    }}\n{more}}}\n"
        )
    };
    let old = "    let mut total = 0;\n    for row in a {\n        total += row;\n    }\n    total / a.len() as i32\n";
    let guard = format!("    if a.is_empty() {{\n        return 0;\n    }}\n{old}");
    let none = "\n    #[test]\n    fn none() {\n        assert_eq!(mean(&[]), 0);\n    }\n";
    let first = source(old, "");
    let f = Factory::new();
    fs::write(f.root().join("app/mean.rs"), &first).unwrap();
    f.commit("In Rust");
    let build = "rustc --edition 2021 --test mean.rs -o program && ./program -q";
    f.program(
        json!({"attempts":1,"judge":"after","areas":[{"id":"mean","files":["mean.rs"],
        "tests":["mean.rs"],"test":["sh","-c",build]}]}),
    );
    let answers = |text: &str| {
        let answer = json!({"brief":"Give zero for no rows.","edits":{"mean.rs":text}});
        fs::write(f.root().join("change"), answer.to_string()).unwrap();
    };
    // Its new test has to fail without the change, as anywhere else.
    answers(&source(&guard, ""));
    let done = f.round();
    assert_eq!(
        (&done["landed"], &done["recent"][0]["state"]),
        (&json!(0), &json!("nothing")),
        "{done:#}"
    );
    answers(&source(&guard, none));
    let done = f.round();
    assert_eq!(done["landed"], 1, "{done:#}");
    let landed = f.git(&["show", "spool/improve:mean.rs"]);
    assert_eq!(landed, source(&guard, none).trim());
    let asked = f.asked(false).remove(0);
    assert_eq!(asked["writable"], json!(["mean.rs"]));
    let goal = asked["goal"].as_str().unwrap();
    assert!(goal.contains("Add a test in mean.rs"), "{goal}");

    // Less code is its to write, but the tests in there stay.
    let progress = f.root().join(".spool/improve/main/progress.json");
    let sum = "    a.iter().sum::<i32>() / a.len() as i32\n";
    let short = guard.replace(old, sum);
    for (text, landed) in [(source(&short, ""), 1), (source(&short, none), 2)] {
        edit(&progress, |all| all["areas"]["mean"]["next"] = json!(6));
        answers(&text);
        let done = f.round();
        assert_eq!(done["recent"][0]["angle"], "simplify");
        assert_eq!(done["landed"], landed, "{done:#}");
    }
    let asked = f.asked(false).pop().unwrap();
    let goal = asked["goal"].as_str().unwrap();
    assert!(
        goal.contains("Leave the tests in mean.rs as they are"),
        "{goal}"
    );
}

/// Sources with a test of their own name need no word in the program.
#[test]
fn a_loop_finds_its_areas_and_takes_new_ones_as_the_project_grows() {
    let f = Factory::new();
    let app = f.root().join("app");
    let write = |name: &str| {
        let test = format!(
            "import unittest, {name}\nclass T(unittest.TestCase):\n    def test(self):\n        self.assertEqual({name}.one, 1)\n"
        );
        fs::write(app.join(format!("{name}.py")), "one = 1\n").unwrap();
        fs::write(app.join(format!("test_{name}.py")), test).unwrap();
    };
    write("rows");
    write("more");
    fs::write(app.join("alone.py"), "one = 1\n").unwrap();
    let checks = json!({"version":1,"groups":[
        {"id":"units","run":[PYTHON,"-B","-m","unittest"],"needs":["*.py"]}]});
    fs::write(app.join("checks.json"), checks.to_string()).unwrap();
    f.commit("More parts");
    let parts = || -> Vec<String> {
        let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
        let next = plan["next"].as_array().unwrap().iter();
        let mut next: Vec<_> = next
            .map(|n| n["area"].as_str().unwrap().to_owned())
            .collect();
        next.sort();
        next
    };
    let listed = json!([{"id":"rows","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]},
        {"id":"own","files":["more.py"],"tests":["test_more.py"],"test":[PYTHON,"-B","test_more.py"]}]);
    f.program(json!({"areas":listed,"at_once":8}));
    assert_eq!(parts(), ["own", "rows"]);
    // The listed ones keep their names and their files.
    f.program(json!({"areas":listed,"at_once":8,"find_areas":true}));
    assert_eq!(parts(), ["own", "rows", "rows-2"]);

    let none = json!({"version":1,"repo":"app","budget":90,"at_once":8,"timeout_ms":30000});
    fs::write(f.root().join("improve.json"), none.to_string()).unwrap();
    let out = f.run(&["improve", "run", "improve.json", "--plan"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("1–256 areas"));
    let mut all = none;
    all["find_areas"] = json!(true);
    fs::write(f.root().join("improve.json"), all.to_string()).unwrap();
    // `check.py` has no test of its own, so it gets one.
    assert_eq!(parts(), ["check", "more", "rows"]);
    f.pass();
    let idea = |area: &str| f.run(&["improve", "idea", area, "Say two in place of one."]);
    assert!(!idea("late").status.success());
    write("late");
    f.commit("One more part");
    f.pass();
    assert!(idea("late").status.success());
    let waits = f.pass();
    let late = waits["open"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["area"] == "late");
    assert!(late, "{waits:#}");
}

#[test]
fn a_change_that_only_looks_simpler_is_not_even_judged() {
    for code in [
        // Fewer lines but more code, only a note more, and less code but wrong.
        "def mean(rows):\n    total = 0; answer = None; again = None\n    for row in rows: total += row\n    return total / len(rows)\n",
        &format!("# The mean.\n{LONG}"),
        "def mean(rows):\n    return sum(rows)\n",
    ] {
        let f = simplifies(code);
        let done = f.round();
        let first = done["recent"].as_array().unwrap().last().unwrap();
        assert_eq!(first["angle"], "simplify");
        assert_eq!(
            (&first["state"], &done["landed"]),
            (&json!("nothing"), &json!(0))
        );
        assert!(f.asked(true).is_empty(), "{code}");
    }
}

#[test]
fn nobody_is_asked_while_the_project_fails_its_own_checks() {
    let f = Factory::new();
    fs::write(f.root().join("app/whole.py"), "raise SystemExit(1)\n").unwrap();
    f.commit("Broken");
    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("fails its own checks") && err.contains(": whole."),
        "{err}"
    );
    assert!(!f.root().join(".spool/queue/jobs").exists());
}

#[test]
fn a_change_that_took_several_smaller_jobs_lands_like_any_other() {
    let f = Factory::new();
    // Each file fits into one call, and both together do not.
    let long = |text: &str| format!("{text}#{}\n", "x".repeat(40_000));
    let (code, test) = (long(CODE), long(TEST));
    fs::write(f.root().join("app/code_.py"), &code).unwrap();
    fs::write(f.root().join("app/check.py"), &test).unwrap();
    f.commit("Longer");
    f.program(json!({"judge":"after"}));
    let edits = json!({"code_.py":long(FIXED),"check.py":format!("{test}assert mean([]) == 0\n")});
    let answer = json!({"brief":"Return zero for an empty list.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let done = f.round();
    assert_eq!(done["landed"], 1, "{done:#}");
    assert_eq!(f.asked(false).len(), 2);
    let said = f.git(&["log", "-1", "--format=%B", "spool/improve"]);
    assert!(said.contains("Return zero for an empty list"), "{said}");
    assert!(
        said.contains("Written-By: ann") || said.contains("Written-By: bob"),
        "{said}"
    );
}

#[test]
fn the_tests_of_a_job_get_the_variables_that_the_checks_name() {
    let f = Factory::new();
    // Go needs such a variable to find what it has built. The terminal has both of these.
    let needs =
        "test -z \"$XDG_CONFIG_HOME\" && test -n \"$XDG_CACHE_HOME\" || { echo no cache; exit 1; }";
    let line = format!("{needs}; {PYTHON} -B check.py");
    f.program(
        json!({"areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],
        "test":["sh","-c",line]}]}),
    );
    let out = f.run(&["improve", "run", "improve.json"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("area mean waits") && said.contains("no cache"),
        "{said}"
    );
    assert!(f.asked(false).is_empty());

    let mut plan: Value = serde_json::from_str(CHECKS).unwrap();
    plan["groups"][0]["env"] = json!(["XDG_CACHE_HOME"]);
    // A change of the sum is not what this one reads.
    let other = json!({"id":"words","run":["true"],"needs":["*.md"],"env":["XDG_CONFIG_HOME"]});
    plan["groups"].as_array_mut().unwrap().push(other);
    fs::write(f.root().join("app/checks.json"), plan.to_string()).unwrap();
    fs::write(f.root().join("app/notes.md"), "Sums.\n").unwrap();
    f.commit("Name the cache");
    let done = f.round();
    assert_eq!(done["landed"], 1, "{done:#}");
}

#[test]
fn an_idea_for_any_area_is_heard_while_the_loop_is_paused_from_its_start() {
    let f = Factory::new();
    let area = |id: &str, code: &str, test: &str| json!({"id":id,"files":[code],"tests":[test],"test":[PYTHON,"-B",test]});
    f.program(json!({"areas":[
        area("mean", "code_.py", "check.py"),
        area("whole", "whole.py", "check.py"),
    ]}));
    f.json(&["improve", "idea", "mean", "The first idea."]);
    f.json(&["improve", "pause"]);
    f.pass();
    let noted = f.json(&["improve", "idea", "whole", "The second idea."]);
    assert_eq!(
        (&noted["noted"], &noted["waiting"]),
        (&json!("whole"), &json!(2))
    );
    let wrong = f.run(&["improve", "idea", "hole", "For no area."]);
    let said = String::from_utf8(wrong.stderr).unwrap();
    assert!(
        !wrong.status.success() && said.contains("Choose one of: mean, whole."),
        "{said}"
    );
}

#[test]
fn an_operators_idea_goes_first_and_a_plan_costs_nothing() {
    let f = Factory::new();
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["next"][0]["angle"], "defect");
    assert!(
        plan["next"][0]["goal"]
            .as_str()
            .unwrap()
            .contains("Small, exact sums.")
    );
    assert!(!f.root().join(".spool/queue/jobs").exists());

    let noted = f.json(&["improve", "idea", "mean", "Skip rows that are None."]);
    assert_eq!(noted, json!({"version":1,"noted":"mean","waiting":1}));
    // The plan shows the request that comes, and leaves the idea for it.
    f.json(&["improve", "idea", "mean", "Skip rows that are empty."]);
    for _ in 0..2 {
        let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
        let goal = plan["next"][0]["goal"].as_str().unwrap();
        assert!(goal.contains("Skip rows that are None."), "{goal}");
        assert_eq!(f.json(&["improve", "status"])["waiting"], 2);
    }
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let goal = asked[0]["goal"].as_str().unwrap();
    assert!(goal.contains("Skip rows that are None.") && !goal.contains("information, not"));

    let out = f.run(&["improve", "idea", "nowhere/else", "Do it."]);
    assert!(!out.status.success());
}

const SKIP: &str = "Skip rows that are None instead of failing.";

const SKIPS: &str = "def mean(rows):\n    return sum(r for r in rows if r is not None) / len(rows) if rows else 0\n";

/// How many jobs asked for that.
fn asked_to_skip(f: &Factory) -> usize {
    asked_for(f, SKIP)
}

fn asked_for(f: &Factory, words: &str) -> usize {
    let jobs = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
    let goals = jobs.filter_map(|job| {
        let mission = fs::read(job.unwrap().path().join("mission.json")).unwrap();
        let mission: Value = serde_json::from_slice(&mission).unwrap();
        Some(mission["goal"].as_str()?.to_owned())
    });
    goals.filter(|goal| goal.contains(words)).count()
}

/// An operator had that idea, and an agent who gets it can do it.
fn wanted_skip() -> Factory {
    let f = Factory::new();
    f.change(SKIPS, "Skip rows that are None. They failed.");
    f.json(&["improve", "idea", "mean", SKIP]);
    f
}

#[test]
fn an_idea_whose_change_no_longer_fits_goes_out_again() {
    for pace in ["backlog", "at_once"] {
        let f = wanted_skip();
        f.program(json!({pace: 1}));
        f.lands_first();
        f.turns(1);
        // Its operator changes the same lines meanwhile.
        let theirs = "def mean(rows, start=0):\n    return sum(rows, start) / len(rows)\n";
        fs::write(f.root().join("app/code_.py"), theirs).unwrap();
        f.commit("Mine");
        let done = f.pass();
        assert_eq!((&done["overtaken"], asked_to_skip(&f)), (&json!(1), 1));
        assert_eq!(done["waiting"], 1, "{done}");
        f.turns(1);
        assert_eq!(f.pass()["landed"], 1, "{pace}");
        assert_eq!(f.git(&["show", "spool/improve:code_.py"]), SKIPS.trim());
        // It was answered, so nobody is asked a third time.
        f.turns(3);
        assert_eq!((asked_to_skip(&f), &f.pass()["waiting"]), (2, &json!(0)));
    }
}

#[test]
fn an_idea_that_nobody_answered_goes_out_again() {
    // The shift began again with other options, or somebody edited the files of the job.
    let f = wanted_skip();
    for (tries, (status, reason)) in [
        ("paused", "requires_original_mode"),
        ("held", "input_changed"),
        ("held", "execution_error"),
    ]
    .into_iter()
    .enumerate()
    {
        let job = f.pass()["open"][0]["job"].as_str().unwrap().to_owned();
        assert_eq!(asked_to_skip(&f), tries + 1, "{reason}");
        f.ends(&job, status, reason);
    }
    // An error that comes each time does not go on for ever.
    f.ends(
        f.pass()["open"][0]["job"].as_str().unwrap(),
        "held",
        "execution_error",
    );
    f.pass();
    assert_eq!(asked_to_skip(&f), 4);
    assert_eq!(f.pass()["waiting"], 0);
}

#[test]
fn an_idea_whose_agents_gave_no_usable_answer_goes_out_again() {
    let f = wanted_skip();
    let answer = fs::read(f.root().join("change")).unwrap();
    f.mumbles();
    f.turns(1);
    let done = f.pass();
    let why = &done["recent"][0]["why"];
    assert_eq!(why, "No agent gave an answer that could be used.", "{done}");
    assert_eq!(asked_to_skip(&f), 2, "{done}");
    fs::write(f.root().join("change"), answer).unwrap();
    assert_eq!(f.round()["recent"][0]["state"], "landed");

    // One that no agent can answer does not go on for ever.
    let f = wanted_skip();
    f.mumbles();
    f.turns(5);
    assert_eq!(asked_to_skip(&f), 3);
    // The next idea still has all of its tries.
    let other = "Give zero for no rows.";
    f.json(&["improve", "idea", "mean", other]);
    f.turns(1);
    f.pass();
    assert_eq!(asked_for(&f, other), 2);
}

/// 0.1.59 and those before it kept the words of a person only in the job that they made of them.
#[test]
fn an_idea_that_an_older_version_gave_out_goes_out_again() {
    let f = wanted_skip();
    let job = f.pass()["open"][0]["job"].as_str().unwrap().to_owned();
    edit(&f.root().join(".spool/improve/main/progress.json"), |all| {
        let idea = all["log"][0].as_object_mut().unwrap().remove("idea");
        assert_eq!(idea.unwrap()["text"], SKIP);
    });
    f.ends(&job, "paused", "requires_original_mode");
    f.pass();
    assert_eq!(asked_to_skip(&f), 2);
}

#[test]
fn an_idea_waits_until_somebody_is_signed_in() {
    let f = wanted_skip();
    let worker = f.root().join("worker.py");
    let reads = "request = json.load(sys.stdin)\n";
    let refuses = "if (root / 'signed-out').exists():\n    \
        print(json.dumps(dict(version=1, status='worker_stopped', stage='signed_out')))\n    \
        sys.exit(68)\n";
    let script = fs::read_to_string(&worker).unwrap();
    fs::write(&worker, script.replace(reads, &format!("{reads}{refuses}"))).unwrap();
    fs::write(f.root().join("signed-out"), "").unwrap();
    f.turns(3);
    let done = f.pass();
    assert_eq!(done["recent"], json!([]), "{done}");
    // Nobody heard it so far, so it is still the same request.
    assert_eq!(
        (asked_to_skip(&f), done["open"].as_array().unwrap().len()),
        (1, 1)
    );
    assert_eq!(f.asked(false).len(), 0);

    fs::remove_file(f.root().join("signed-out")).unwrap();
    f.json(&["access", "--refresh"]);
    // Its agent, whoever judges the change, and the look that lands it.
    f.turns(2);
    assert_eq!(f.pass()["landed"], 1);
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), SKIPS.trim());
    assert_eq!(asked_to_skip(&f), 1);
}

#[test]
fn a_request_that_nobody_answered_gives_no_reason_of_a_check() {
    let f = Factory::new();
    let answer = json!({"brief":"","edits":{}});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.turns(1);
    let done = f.pass();
    let why = &done["recent"][0]["why"];
    assert_eq!(why, "No agent gave an answer that could be used.", "{done}");
}

#[test]
fn an_idea_that_was_refused_or_whose_job_was_cancelled_is_not_asked_again() {
    let f = wanted_skip();
    f.verdict(
        "refuse",
        "Nobody ever has such rows, so it only adds words.",
    );
    f.round();
    f.turns(2);
    assert_eq!((asked_to_skip(&f), &f.pass()["waiting"]), (1, &json!(0)));

    let f = wanted_skip();
    f.pass();
    f.take_back();
    f.turns(2);
    assert_eq!((asked_to_skip(&f), &f.pass()["waiting"]), (1, &json!(0)));
}

#[test]
fn an_idea_outlives_a_new_name_of_its_area() {
    let f = wanted_skip();
    let area = |name: &str, file: &str| json!([{"id":name,"files":[file],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]}]);
    // The loop takes it in and asks nobody yet.
    f.json(&["improve", "pause"]);
    f.pass();
    f.json(&["improve", "continue"]);
    f.program(json!({"areas":area("average", "code_.py")}));
    let done = f.pass();
    assert_eq!(done["open"][0]["area"], "average", "{done}");
    assert_eq!((asked_to_skip(&f), &done["waiting"]), (1, &json!(0)));
    f.turns(4);
    assert_eq!((asked_to_skip(&f), &f.pass()["waiting"]), (1, &json!(0)));
}

#[test]
fn an_idea_waits_with_a_word_while_no_area_has_its_file() {
    let f = Factory::new();
    f.lands_first();
    f.pass();
    let app = f.root().join("app");
    fs::create_dir(app.join("src")).unwrap();
    f.git(&["mv", "code_.py", "src/code_.py"]);
    f.git(&["mv", "check.py", "src/check.py"]);
    fs::write(app.join("whole.py"), "x = 1\n").unwrap();
    f.commit("Move it");
    let early = f.json(&["improve", "idea", "mean", SKIP]);
    assert_eq!(early, json!({"version":1,"noted":"mean","waiting":1}));
    f.json(&["queue", "work", "--live"]);
    f.pass();
    let why = "No area of the program has its files now, so its ideas wait.";
    for args in [&["improve", "status"][..], &["improve", "status", "--all"]] {
        let told = f.json(args);
        assert_eq!(
            (&told["waiting"], &told["areas"][0]["id"]),
            (&json!(1), &json!("mean"))
        );
        assert!(told["areas"][0]["waits"].as_str().unwrap().starts_with(why));
    }
    // Whoever has another one hears it at once.
    let noted = f.json(&["improve", "idea", "mean", "Say what a mean is."]);
    assert_eq!(noted["waiting"], 2);
    assert!(noted["waits"].as_str().unwrap().starts_with(why), "{noted}");
    f.pass();
    assert_eq!(f.json(&["improve", "status"])["waiting"], 2);

    // The program names the new place.
    f.program(
        json!({"areas":[{"id":"mean","files":["src/code_.py"],"tests":["src/check.py"],
        "test":[PYTHON,"-B","src/check.py"]}]}),
    );
    f.lands_first();
    let done = f.pass();
    assert_eq!(done["open"][0]["angle"], "idea", "{done}");
    let told = f.json(&["improve", "status"]);
    assert_eq!((&told["waiting"], &told["areas"]), (&json!(1), &json!([])));
}

#[test]
fn a_report_has_what_is_open_and_the_latest_that_closed() {
    let f = Factory::new();
    // One that never ran says how to begin.
    let first = f.json(&["improve", "status"])["summary"].take();
    assert!(first.as_str().unwrap().contains("spool improve run"));
    let long = "It looks right. ".repeat(20);
    let change = |n: u64, state: &str| {
        json!({"job":format!("job-{n}"),"area":"mean","angle":"defect","at":n,"state":state,
            "title":format!("Change {n}"),"why":long,"by":"ann","judged_by":"bob"})
    };
    let ended = (1..=25).map(|n| change(n, if n % 2 == 0 { "refused" } else { "landed" }));
    let log: Vec<_> = ended.chain([change(26, "landing")]).collect();
    let area = |tried: u64, missing| json!({"source":"","next":0,"tried":tried,"asked_at":0,"missing":missing});
    let progress = json!({"serial":26,"granted":26,"log":log,"areas":{
        "mean":area(0, Value::Null),"later":area(0, json!("later.py")),"done":area(99, Value::Null)}});
    let dir = f.root().join(".spool/improve/main");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("progress.json"), progress.to_string()).unwrap();

    let short = f.json(&["improve", "status"]);
    assert!(!short.to_string().contains("null"), "{short}");
    assert!(short.get("summary").is_none(), "{short}");
    assert_eq!(
        short["open"],
        json!([{"job":"job-26","state":"landing","title":"Change 26"}])
    );
    let recent = short["recent"].as_array().unwrap();
    assert_eq!((recent.len(), &short["older"]), (20, &json!(5)));
    assert_eq!(
        recent[0],
        json!({"job":"job-25","state":"landed","title":"Change 25"})
    );
    assert_eq!(recent[19]["job"], "job-6");
    let why = recent[19]["why"].as_str().unwrap();
    assert!(long.starts_with(why.strip_suffix('…').unwrap()) && why.len() > 100);
    assert_eq!(
        (&short["landed"], &short["refused"]),
        (&json!(13), &json!(12))
    );
    assert_eq!(short["areas"], json!([{"id":"later","missing":"later.py"}]));
    assert_eq!(short["resting"], 2);
    assert_eq!(short["more"], "spool improve status --id main --all");

    let all = f.json(&["improve", "status", "--all"]);
    let count = |key: &str| all[key].as_array().map(Vec::len);
    assert_eq!(count("landings"), Some(13));
    assert_eq!(count("refusals"), Some(12));
    assert_eq!(count("areas"), Some(3));
    assert_eq!(all["recent"][19], change(6, "refused"));
    for key in ["landings", "refusals"] {
        assert!(short.get(key).is_none(), "{key}");
    }
    for key in ["older", "resting", "more"] {
        assert!(all.get(key).is_none(), "{key}");
    }
}

#[test]
fn an_area_waits_for_a_missing_file_while_the_others_go_on() {
    let f = Factory::new();
    let area = |id: &str, code: &str, test: &str| json!({"id":id,"files":[code],"tests":[test],"read":["old.md"],"test":[PYTHON,"-B",test]});
    f.program(json!({"areas":[
        area("mean", "code_.py", "check.py"),
        area("later", "later.py", "check_later.py"),
    ]}));
    let run = || f.run(&["improve", "run", "improve.json"]);
    let row = |id: &str| {
        let status = f.json(&["improve", "status", "--all"]);
        let rows = status["areas"].as_array().unwrap().clone();
        rows.into_iter().find(|r| r["id"] == id).unwrap()
    };
    let told = run();
    assert!(told.status.success());
    let told = String::from_utf8(told.stderr).unwrap();
    assert_eq!(told.matches("later.py").count(), 1, "{told}");
    assert_eq!(row("later")["missing"], "later.py");
    assert_eq!(row("mean")["missing"], Value::Null);
    let open = |status: Value| {
        let open = status["open"].as_array().unwrap().clone();
        open.iter().map(|c| c["area"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(open(f.pass()), ["mean"]);
    fs::write(f.root().join("app/later.py"), "").unwrap();
    fs::write(f.root().join("app/check_later.py"), "").unwrap();
    f.commit("Now it is there");
    assert_eq!(open(f.pass()), ["mean", "later"]);
    assert_eq!(row("later")["missing"], Value::Null);
}

#[test]
fn an_area_whose_files_were_deleted_is_left_out() {
    let f = Factory::new();
    fs::write(f.root().join("app/gone.py"), "x = 1\n").unwrap();
    fs::write(f.root().join("app/check_gone.py"), "assert True\n").unwrap();
    f.commit("A part that will go");
    fs::remove_file(f.root().join("app/gone.py")).unwrap();
    fs::remove_file(f.root().join("app/check_gone.py")).unwrap();
    f.commit("Drop that part");
    let area = |id: &str, code: &str, test: &str| json!({"id":id,"files":[code],"tests":[test],"test":[PYTHON,"-B",test]});
    f.program(json!({"areas":[
        area("mean", "code_.py", "check.py"),
        area("gone", "gone.py", "check_gone.py"),
    ]}));
    let done = f.pass();
    assert_eq!(done["open"].as_array().unwrap().len(), 1, "{done}");
    assert_eq!(done["open"][0]["area"], "mean", "{done}");
    // Status says which one, and what it lacks.
    let left_out = json!([{"id":"gone","missing":"gone.py"}]);
    assert_eq!(f.json(&["improve", "status"])["areas"], left_out);
}

#[test]
fn a_loop_whose_files_have_all_moved_names_them_until_the_program_does() {
    let f = Factory::new();
    f.pass();
    let areas = || f.json(&["improve", "status"])["areas"].take();
    assert_eq!(areas(), json!([]));
    fs::create_dir(f.root().join("app/lib")).unwrap();
    for name in ["code_.py", "check.py"] {
        f.git(&["mv", name, &format!("lib/{name}")]);
    }
    fs::write(f.root().join("app/whole.py"), "x = 1\n").unwrap();
    f.commit("Move the files");
    f.pass();
    assert_eq!(areas(), json!([{"id":"mean","missing":"code_.py"}]));
    // The program has their new names. Its last job is still out, so nobody looks at this area
    // yet. Then the area gets another name, too, and nobody waits for the old one.
    for id in ["mean", "sums"] {
        f.program(json!({"areas":[{"id":id,"files":["lib/code_.py"],
            "tests":["lib/check.py"],"test":[PYTHON,"-B","lib/check.py"]}]}));
        let open = f.pass()["open"].take();
        assert_eq!(areas(), json!([]), "{id}");
        assert_eq!(open[0]["area"], "mean", "{open}");
        assert_eq!(open[1]["area"].as_str(), (id == "sums").then_some(id));
    }
}

#[test]
fn a_deleted_file_leaves_its_area_whatever_its_name_and_wherever_it_went() {
    let f = Factory::new();
    let names = ["plain.py", "gelöscht.py", "with space.py", "odd[1].py"];
    let add = |names: &[&str]| -> String {
        let one = |name: &&str| format!("M 100644 inline {name}\ndata 1\nx\n");
        names.iter().map(one).collect()
    };
    let drop =
        |names: &[&str]| -> String { names.iter().map(|name| format!("D {name}\n")).collect() };
    let from = "from refs/heads/main^0\n";
    let commits = [
        commit("main", from, &add(&names)),
        commit("main", "", &drop(&names)),
        // It came and went on a branch, so `main` itself never had it.
        commit("side", from, &add(&["aside.py"])),
        commit("side", "", &drop(&["aside.py"])),
        commit("main", "", "M 100644 inline later.txt\ndata 1\nx\n"),
        commit("main", "merge refs/heads/side\n", ""),
    ];
    history(&f, &commits.concat());
    assert_eq!(f.git(&["log", "--merges", "--format=%s"]), "More");
    let files = [&["code_.py", "aside.py"], &names[..]].concat();
    f.program(
        json!({"areas":[{"id":"mean","files":files,"tests":["check.py"],
        "test":[PYTHON,"-B","check.py"]}]}),
    );
    let done = f.pass();
    assert_eq!(done["areas"][0]["missing"], Value::Null, "{done}");
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    assert_eq!(asked[0]["writable"], json!(["code_.py", "check.py"]));
}

#[test]
fn a_project_that_once_removed_many_files_still_has_its_areas() {
    let f = Factory::new();
    // Their names alone are longer than what one answer of Git may be.
    let folder = [&*"n".repeat(200); 4].join("/");
    let add: String = (0..2_700)
        .map(|n| format!("M 100644 inline {folder}/{n}.js\ndata 1\nx\n"))
        .collect();
    let from = "from refs/heads/main^0\n";
    let remove = format!("D {}\n", "n".repeat(200));
    let commits = [commit("main", from, &add), commit("main", "", &remove)];
    history(&f, &commits.concat());
    // Those that an area names are still known to be gone, also when they are many.
    let mut files = vec!["code_.py".to_owned()];
    files.extend((0..200).map(|n| format!("{folder}/{n}.js")));
    f.program(
        json!({"areas":[{"id":"mean","files":files,"tests":["check.py"],
        "test":[PYTHON,"-B","check.py"]}]}),
    );
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["next"][0]["area"], "mean", "{plan}");
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    assert_eq!(asked[0]["writable"], json!(["code_.py", "check.py"]));
}

#[test]
fn a_file_that_is_no_text_is_not_said_to_be_absent() {
    let f = Factory::new();
    let latin = b"# -*- coding: latin-1 -*-\nNAME = 'M\xfcller'\n";
    fs::write(f.root().join("app/latin.py"), latin).unwrap();
    f.commit("Not in UTF-8");
    let area = |id: &str, code: &str| json!({"id":id,"files":[code],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]});
    f.program(json!({"areas":[area("mean", "latin.py"), area("later", "later.py")]}));
    let told = f.run(&["improve", "run", "improve.json"]);
    let told = String::from_utf8(told.stderr).unwrap();
    for line in [
        "area mean waits for latin.py as UTF-8 text, which the project does not have",
        "area later waits for later.py, which the project does not have",
    ] {
        assert!(told.lines().any(|l| l == line), "{told}");
    }
    assert_eq!(
        f.json(&["improve", "status"])["areas"],
        json!([{"id":"later","missing":"later.py"},
            {"id":"mean","missing":"latin.py as UTF-8 text"}])
    );
}

#[test]
fn a_deleted_file_can_have_any_letter_in_its_name() {
    let f = Factory::new();
    fs::write(f.root().join("app/größe.py"), "x = 1\n").unwrap();
    f.commit("A part that will go");
    fs::remove_file(f.root().join("app/größe.py")).unwrap();
    f.commit("Drop that part");
    f.program(json!({"areas":[{
        "id":"mean","files":["code_.py","größe.py"],"tests":["check.py"],
        "test":[PYTHON,"-B","check.py"]
    }]}));
    let done = f.pass();
    assert_eq!(done["open"][0]["area"], "mean", "{done}");
}

#[test]
fn an_idea_that_is_too_long_is_refused_as_a_whole() {
    let f = Factory::new();
    let idea = |text: &str| f.run(&["improve", "idea", "mean", text]);
    let refused = idea(&"word ".repeat(401));
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("room for 2000 characters"), "{said}");
    assert!(said.contains("has 2004"), "{said}");
    assert!(idea(&"word ".repeat(400)).status.success());
    assert_eq!(f.json(&["improve", "status"])["waiting"], 1);
}

#[test]
fn listed_tests_follow_the_command_when_the_listed_file_is_the_wrong_one() {
    let f = Factory::new();
    fs::write(f.root().join("app/other.py"), "assert True\n").unwrap();
    f.commit("A test the command does not run");
    f.program(json!({"areas":[{
        "id":"mean","files":["code_.py"],"tests":["other.py"],
        "test":[PYTHON,"-B","check.py"]
    }]}));
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let files = asked.last().unwrap()["files"].as_object().unwrap();
    assert!(files.contains_key("check.py"), "{files:?}");
    assert!(!files.contains_key("other.py"), "{files:?}");
}

#[test]
fn listed_tests_stay_when_the_command_names_only_what_runs_them() {
    // A script among the tests, and a test with the name of an argument.
    for (command, other) in [
        (json!([PYTHON, "-B", "tests/run.py"]), "tests/run.py"),
        (json!([PYTHON, "-B", "run.py", "mean"]), "tests/mean.rs"),
        (json!([PYTHON, "-B", "check_all.sh"]), "check_all.sh"),
    ] {
        let f = Factory::new();
        fs::create_dir(f.root().join("app/tests")).unwrap();
        let run = "import runpy, sys\nsys.path.insert(0, '.')\nrunpy.run_path('check.py')\n";
        for name in ["tests/run.py", "run.py", "check_all.sh", "tests/mean.rs"] {
            fs::write(f.root().join("app").join(name), run).unwrap();
        }
        f.commit("Run the tests from a script");
        f.program(json!({"areas":[{
            "id":"mean","files":["code_.py"],"tests":["check.py"],"test":command
        }]}));
        f.pass();
        f.json(&["queue", "work", "--live"]);
        let asked = f.asked(false);
        let writable = &asked.last().unwrap()["writable"];
        assert_eq!(*writable, json!(["code_.py", "check.py"]), "{other}");
    }
}

#[test]
fn a_deleted_test_file_is_replaced_by_the_one_the_command_runs() {
    let f = Factory::new();
    fs::write(f.root().join("app/old_check.py"), TEST).unwrap();
    f.commit("The old test");
    fs::remove_file(f.root().join("app/old_check.py")).unwrap();
    f.commit("Drop the old test");
    f.program(json!({"areas":[{
        "id":"mean","files":["code_.py"],"tests":["old_check.py"],
        "test":[PYTHON,"-B","check.py"]
    }]}));
    let done = f.pass();
    assert_eq!(done["open"][0]["area"], "mean", "{done}");
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let files = asked.last().unwrap()["files"].as_object().unwrap();
    assert!(files.contains_key("check.py"), "{files:?}");
}

#[cfg(unix)]
#[test]
fn a_link_among_the_files_of_one_area_keeps_only_that_one_waiting() {
    let f = Factory::new();
    let app = f.root().join("app");
    std::os::unix::fs::symlink("code_.py", app.join("link.py")).unwrap();
    fs::write(app.join("latin.py"), b"# caf\xe9\n").unwrap();
    f.commit("Files of every kind");
    let area = |id: &str, code: &str, read: &[&str]| json!({"id":id,"files":[code],"tests":["check.py"],"read":read,"test":[PYTHON,"-B","check.py"]});
    f.program(json!({"areas":[area("link", "link.py", &[]), area("reads", "whole.py", &["link.py"]),
        area("text", "whole.py", &["latin.py", "gone.py"]), area("mean", "code_.py", &["gone.py"])]}));
    let out = f.run(&["improve", "run", "improve.json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(
        err.contains("area link waits for link.py as a regular file"),
        "{err}"
    );
    assert_eq!(
        f.json(&["improve", "status"])["areas"],
        json!([{"id":"link","missing":"link.py as a regular file"},
            {"id":"reads","missing":"link.py as a regular file"},
            {"id":"text","missing":"latin.py as UTF-8 text"}])
    );
    f.json(&["queue", "work", "--live"]);
    f.turns(1);
    assert_eq!(f.pass()["landed"], 1);
}

#[test]
fn a_change_that_came_to_nothing_always_keeps_a_reason() {
    let f = Factory::new();
    f.pass();
    f.remember(|progress| {
        progress["log"] = json!([{
            "job":"job-1","area":"mean","angle":"defect","at":1,"state":"nothing"
        }]);
    });
    let told = f.json(&["improve", "status"]);
    let because = told["nothing_because"].as_array().unwrap();
    assert_eq!(because.len(), 1, "{told}");
    let why = because[0]["why"].as_str().unwrap();
    assert!(!why.is_empty(), "{told}");
    assert_ne!(why, "No reason was kept.", "{told}");
}

#[test]
fn an_agent_that_changes_nothing_is_no_failure() {
    let f = Factory::new();
    f.program(json!({"attempts":1}));
    let answer = json!({"brief": NOTHING, "edits": {}});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.turns(3);
    let told = f.json(&["improve", "status", "--all"]);
    let because = told["nothing_because"].as_array().unwrap();
    assert_eq!(because.len(), 1, "{told}");
    // The check of the project as it was had something to say too. Nobody asked it.
    assert_eq!(because[0]["why"], "Its agent changed nothing.", "{told}");
    assert_eq!(told["recent"][0]["said"], NOTHING, "{told}");
    // The next one hears that nothing was found, and none of those words as a reason.
    let asked = f.asked(false);
    let goal = asked.last().unwrap()["goal"].as_str().unwrap();
    assert!(goal.contains("changed nothing"), "{goal}");
    assert!(!goal.contains("first line of mean"), "{goal}");
}

#[test]
fn whoever_looks_last_and_changes_nothing_has_the_last_word() {
    let f = Factory::new();
    f.program(json!({"attempts":2}));
    f.fails("Nothing here helps.");
    // The second try finds that the first one had nothing to repair.
    let nothing = json!({"brief": NOTHING, "edits": {}});
    fs::write(f.root().join("then"), nothing.to_string()).unwrap();
    f.turns(1);
    assert!(!f.root().join("then").exists());
    let told = f.pass();
    let first = told["recent"].as_array().unwrap().last().unwrap();
    assert_eq!(first["why"], "Its agent changed nothing.", "{told}");
    assert_eq!(first["said"], NOTHING, "{told}");
}

#[test]
fn what_broke_the_tests_of_a_part_becomes_its_next_job() {
    let f = Factory::new();
    // They pass, so somebody is asked about something else.
    f.fails("Nothing here helps.");
    f.turns(1);
    let was = f.asked(false).len();
    assert!(was > 0);

    f.breaks();
    // The test that was there is enough. It fails without the repair.
    f.mends();
    let done = f.round();
    assert_eq!(done["recent"][0]["state"], "landed", "{done}");

    let asked = f.asked(false);
    assert_eq!(asked.len(), was + 1, "{asked:?}");
    let goal = asked.last().unwrap()["goal"].as_str().unwrap();
    for part in [
        "passed before and fail now",
        "Count the rows in a simpler way",
        r"+    return sum(rows) / (len(rows) + 1)",
        "fail as the project is now",
        "Never weaken a test.",
    ] {
        assert!(goal.contains(part), "{part:?} is not in {goal}");
    }
    // Whoever judges it is not told of a new test.
    let judge = f.asked(true).last().unwrap()["goal"].clone();
    let judge = judge.as_str().unwrap();
    assert!(judge.contains("failed before and pass with it"), "{judge}");
    assert!(!judge.contains("its own new test"), "{judge}");
    let done = f.pass();
    assert_eq!(done["areas"][0].get("failing"), None, "{done}");
}

/// The project's own checks run the test of its only part too.
fn checked_by_its_test() -> Factory {
    let f = Factory::new();
    fs::write(f.root().join("app/whole.py"), "import check\n").unwrap();
    f.commit("Check all of it");
    f
}

/// What the inbox says about checks that no change is to blame for.
fn checks_to_repair(f: &Factory) -> usize {
    let inbox = f.json(&["inbox"]);
    let entries = inbox["entries"].as_array().unwrap().iter();
    let ask = "Repair the checks of your project.";
    entries.filter(|entry| entry["ask"] == ask).count()
}

#[test]
fn what_broke_is_repaired_also_where_the_checks_of_the_project_run_that_test() {
    for branch_has in ["nothing", "a file", "the same line"] {
        let f = checked_by_its_test();
        match branch_has {
            "the same line" => assert_eq!(f.round()["landed"], 1),
            _ => {
                f.fails("Nothing here helps.");
                f.turns(1);
            }
        }
        if branch_has == "a file" {
            f.lands("later.py");
        }
        let was = f.asked(false).len();
        f.breaks();
        f.mends();
        let done = f.round();
        assert_eq!(done["recent"][0]["state"], "landed", "{branch_has}: {done}");
        assert_eq!(f.asked(false).len(), was + 1, "{branch_has}");
        assert_eq!(done["trouble"], json!(null), "{branch_has}: {done}");
        assert_eq!(checks_to_repair(&f), 0, "{branch_has}");
        let code = f.git(&["show", "spool/improve:code_.py"]);
        assert_eq!(code, CODE.trim(), "{branch_has}");
        if branch_has == "a file" {
            f.git(&["cat-file", "-e", "spool/improve:later.py"]);
        }
    }
}

#[test]
fn two_parts_that_broke_together_are_repaired_together() {
    let f = four_parts("import check_a, check_c");
    let change = fs::read(f.root().join("change")).unwrap();
    f.fails("Nothing here helps.");
    f.turns(1);
    for name in ["a", "b", "c"] {
        let text = match name {
            // Somebody was there, and nothing broke.
            "b" => "def value():\n    return 0 # Zero.\n",
            _ => "def value():\n    return 2\n",
        };
        fs::write(f.root().join("app").join(format!("{name}.py")), text).unwrap();
    }
    f.commit("Return two");
    fs::write(f.root().join("change"), change).unwrap();
    f.turns(4);
    let done = f.pass();
    assert_eq!(done["landed"], 2, "{done}");
    assert_eq!(done["trouble"], json!(null), "{done}");
    let landed = done["landings"].as_array().unwrap().iter();
    let areas: Vec<_> = landed
        .map(|change| change["area"].as_str().unwrap())
        .collect();
    assert_eq!(areas, ["a", "c"]);
}

#[test]
fn a_break_that_no_agent_repairs_is_in_the_inbox_and_costs_nothing_more() {
    let f = checked_by_its_test();
    f.fails("Nothing here helps.");
    f.turns(1);
    let broken = f.breaks();
    f.miscounts(&broken);
    f.turns(1);
    let asked = f.asked(false).len();
    for _ in 0..3 {
        let out = f.run(&["improve", "run", "improve.json"]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && said.contains("fails its own checks"),
            "{said}"
        );
        assert_eq!(checks_to_repair(&f), 1);
        f.json(&["queue", "work", "--live"]);
    }
    assert_eq!(f.asked(false).len(), asked);

    fs::write(f.root().join("app/code_.py"), CODE).unwrap();
    f.commit("Count the rows as before");
    assert_eq!(f.pass()["open"][0]["area"], "mean");
    assert_eq!(checks_to_repair(&f), 0);
}

#[test]
fn checks_that_nobody_can_repair_here_are_in_the_inbox_and_the_branch_stays() {
    for branch_has in [&[][..], &["later.py"]] {
        let f = Factory::new();
        f.fails("Nothing here helps.");
        f.turns(1);
        branch_has.iter().for_each(|name| f.lands(name));
        fs::write(f.root().join("app/whole.py"), "raise SystemExit(1)\n").unwrap();
        f.commit("Break what no part has");
        let out = f.run(&["improve", "run", "improve.json"]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && said.contains("fail"), "{said}");
        assert_eq!(checks_to_repair(&f), 1, "{branch_has:?}");
        if !branch_has.is_empty() {
            let has = f.git(&["show", "spool/improve:whole.py"]);
            assert_eq!(has, "import code_");
        }
    }
}

#[test]
fn a_repair_that_no_agent_answered_is_no_try() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    f.breaks();
    f.mumbles();
    f.turns(1);
    // Nobody has said anything about it yet, so it does not wait for a person.
    f.mends();
    let done = f.round();
    assert_eq!(done["recent"][0]["state"], "landed", "{done}");
    let done = f.pass();
    assert_eq!(done["areas"][0].get("failing"), None, "{done}");
}

#[test]
fn what_somebody_else_broke_comes_before_every_other_part() {
    let f = four_parts("");
    let app = f.root().join("app");
    edit(&f.root().join("improve.json"), |p| p["at_once"] = json!(1));
    f.fails("Nothing here helps.");
    // One after the other, and then the first one again.
    f.turns(5);
    let asked = f.json(&["improve", "status", "--all"])["recent"].clone();
    let areas = asked.as_array().unwrap().iter().map(|r| r["area"].clone());
    assert_eq!(
        json!(areas.collect::<Vec<_>>()),
        json!(["d", "c", "b", "a"])
    );

    // Its next turn would come last.
    fs::write(app.join("a.py"), "def value():\n    return 2\n").unwrap();
    f.commit("Return two");
    let done = f.pass();
    let row = &done["areas"].as_array().unwrap()[0];
    assert_eq!(
        (&row["id"], row["failing"].is_string()),
        (&json!("a"), true),
        "{done}"
    );
    f.json(&["queue", "work", "--live"]);
    let done = f.pass();
    let next = done["recent"].as_array().unwrap();
    assert_eq!(next[0]["area"], "a", "{done}");
}

#[test]
fn the_repair_of_what_broke_waits_for_no_place() {
    let f = four_parts("");
    edit(&f.root().join("improve.json"), |p| p["at_once"] = json!(1));
    f.fails("Nothing here helps.");
    f.turns(4);
    // Whoever waited longest is next, and the loop counts in seconds.
    std::thread::sleep(std::time::Duration::from_secs(1));
    f.turns(1);
    let breaks = |part: &str| {
        let file = f.root().join("app").join(format!("{part}.py"));
        fs::write(file, "def value():\n    return 2\n").unwrap();
        f.commit("Return two");
        at_work(&f)
    };
    // The one place there is has an agent that takes long.
    assert_eq!(f.pass()["open"][0]["area"], "b");
    assert_eq!(breaks("d"), json!(["b", "d"]));
    // One of them is enough at a time.
    assert_eq!(breaks("c"), json!(["b", "d"]));
}

#[test]
fn the_repair_of_what_broke_waits_for_no_other_job_in_its_part() {
    let f = four_parts("");
    f.fails("Nothing here helps.");
    f.turns(4);
    let open = |f: &Factory| {
        let open = f.pass()["open"].clone();
        let open = open.as_array().unwrap().iter();
        open.filter(|r| r["area"] == "b").count()
    };
    while open(&f) == 0 {
        f.json(&["queue", "work", "--live"]);
    }
    assert_eq!(open(&f), 1);
    // Its agent takes long, and began before this came in.
    fs::write(f.root().join("app/b.py"), "def value():\n    return 2\n").unwrap();
    f.commit("Return two");
    assert_eq!(open(&f), 2);
    assert_eq!(open(&f), 2);
}

#[test]
fn a_running_loop_sees_what_is_committed_meanwhile() {
    let f = four_parts("");
    edit(&f.root().join("improve.json"), |p| p["at_once"] = json!(1));
    f.fails("Nothing here helps.");
    f.turns(4);
    let app = f.root().join("app");
    let breaks = |part: &str| {
        let text = "def value():\n    return 2\n";
        fs::write(app.join(format!("{part}.py")), text).unwrap();
        f.commit("Return two");
    };
    let has = |commit: &str| {
        let args = ["merge-base", "--is-ancestor", commit, "spool/improve"];
        let mut git = Command::new("git");
        git.current_dir(&app).args(args).status().unwrap().success()
    };
    let soon = |what: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(40);
        while !what() && Instant::now() < end {
            sleep(Duration::from_millis(100));
        }
        assert!(what());
    };

    let log = f.root().join("log");
    let run = "improve run improve.json --for-seconds 90 --interval-seconds 1";
    let mut running = f.spool(&run.split(' ').collect::<Vec<_>>());
    running.stdout(Stdio::null());
    running.stderr(fs::File::create(&log).unwrap());
    let mut running = running.spawn().unwrap();
    let open = || f.json(&["improve", "status", "--all"])["open"].clone();
    // The one place there is has an agent that takes long.
    soon(&|| open()[0]["area"] == "a");

    // Somebody tries something on another branch. That is not for the loop.
    f.git(&["checkout", "-qb", "aside"]);
    breaks("c");
    sleep(Duration::from_secs(3));
    f.git(&["checkout", "-q", "main"]);

    // A commit that fails the checks of the project is left alone, and said once.
    let whole = fs::read(app.join("whole.py")).unwrap();
    fs::write(app.join("whole.py"), "raise SystemExit(1)\n").unwrap();
    f.commit("Broken");
    let said = || fs::read_to_string(&log).unwrap();
    soon(&|| said().contains("goes on without the last commit"));
    assert!(!has("main"));
    let asks = || {
        let inbox = f.json(&["inbox"])["entries"].to_string();
        inbox.contains("Repair the last commit of your project.")
            && inbox.contains("It fails whole.")
    };
    soon(&asks);
    sleep(Duration::from_secs(3));
    assert_eq!(said().matches("goes on without the last commit").count(), 1);

    fs::write(app.join("whole.py"), whole).unwrap();
    breaks("b");
    soon(&|| open().as_array().unwrap().len() == 2);
    soon(&|| !asks());
    running.kill().unwrap();
    running.wait().unwrap();
    let parts = open()
        .as_array()
        .unwrap()
        .iter()
        .map(|job| job["area"].clone())
        .collect();
    assert_eq!(Value::Array(parts), json!(["a", "b"]));
    assert!(has("main") && !has("aside"));
}

/// The part that each open job is for.
fn at_work(f: &Factory) -> Value {
    let open = f.pass()["open"].clone();
    let mut open = Vec::from_iter(open.as_array().unwrap().iter().map(|r| r["area"].clone()));
    open.sort_by_key(Value::to_string);
    json!(open)
}

#[test]
fn two_parts_with_the_file_that_broke_get_one_repair() {
    let f = four_parts("");
    for file in ["check_c.py", "check_d.py"] {
        let path = f.root().join("app").join(file);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("import shared\nassert shared.OK\n{text}")).unwrap();
    }
    fs::write(f.root().join("app/shared.py"), "OK = True\n").unwrap();
    f.commit("Share a file");
    edit(&f.root().join("improve.json"), |p| {
        p["backlog"] = json!(8);
        for at in [2, 3] {
            let files = p["areas"][at]["files"].as_array_mut().unwrap();
            files.push(json!("shared.py"));
        }
    });
    f.fails("Nothing here helps.");
    f.turns(6);
    let before = at_work(&f).as_array().unwrap().len();
    fs::write(f.root().join("app/shared.py"), "OK = False\n").unwrap();
    f.commit("Not OK");
    for _ in 0..2 {
        assert_eq!(at_work(&f).as_array().unwrap().len(), before + 1);
    }
}

#[test]
fn a_repair_that_comes_back_keeps_its_place_before_other_ideas() {
    let f = four_parts("");
    edit(&f.root().join("improve.json"), |p| p["at_once"] = json!(1));
    f.fails("Nothing here helps.");
    f.turns(5);
    // A fast computer asks for several within one second, and then the first of them goes first.
    f.remember(|p| p["areas"]["b"]["asked_at"] = json!(1));
    assert_eq!(at_work(&f), json!(["b"]));
    fs::write(f.root().join("app/d.py"), "def value():\n    return 2\n").unwrap();
    f.commit("Return two");
    assert_eq!(at_work(&f), json!(["b", "d"]));
    // As if its calls had broken off, so that its idea waits again.
    f.remember(|p| {
        let gone = p["log"].as_array_mut().unwrap().pop().unwrap();
        assert_eq!(gone["area"], "d");
        p["areas"]["d"]["ideas"] = json!([gone["idea"]]);
    });
    for n in 0..3 {
        let idea = format!("Say more in check_d.py about case {n}.");
        f.json(&["improve", "idea", "d", &idea]);
    }
    fs::write(f.root().join("app/far.py"), "FAR = 1\n").unwrap();
    f.commit("Something else");
    for _ in 0..2 {
        assert_eq!(at_work(&f), json!(["b", "d"]));
    }
}

#[test]
fn only_a_repair_goes_without_a_new_test() {
    let f = Factory::new();
    f.program(json!({"attempts":1}));
    f.fails("Nothing here helps.");
    f.turns(1);
    let broken = f.breaks();
    f.miscounts(&broken);
    f.turns(2);
    // This one only takes back what broke.
    f.json(&[
        "improve",
        "idea",
        "mean",
        "Give zero for an empty list, and say so in check.py.",
    ]);
    f.mends();
    let done = f.round();
    let last = f.asked(false).last().unwrap()["goal"].clone();
    let last = last.as_str().unwrap();
    assert!(last.contains("Give zero for an empty list"), "{last}");
    assert!(last.contains("Add a test in check.py that fails"), "{last}");
    assert_eq!(done["landed"], 0, "{done}");
}

#[test]
fn your_own_idea_goes_out_without_a_rule_against_it() {
    let f = Factory::new();
    f.lands_first();
    f.json(&[
        "improve",
        "idea",
        "mean",
        "Rename mean to average everywhere.",
    ]);
    f.round();
    let asked = f.asked(false);
    let goal = |n: usize| asked[n]["goal"].as_str().unwrap();
    assert!(
        goal(0).contains("Rename mean to average everywhere."),
        "{}",
        goal(0)
    );
    assert!(!goal(0).contains("No new dependencies"), "{}", goal(0));
    assert!(
        goal(0).contains("rename or reformatting that this does not need"),
        "{}",
        goal(0)
    );
    assert!(
        goal(0).contains("Make the smallest change that does all of it."),
        "{}",
        goal(0)
    );
    // What the loop thought of itself keeps the rule.
    f.round();
    let own = f.asked(false).last().unwrap()["goal"].clone();
    let own = own.as_str().unwrap();
    assert!(!own.contains("Rename mean to average everywhere."), "{own}");
    assert!(
        own.contains("No new dependencies, options, renames or reformatting."),
        "{own}"
    );
}

#[test]
fn nobody_repairs_what_nobody_broke() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let was = f.asked(false).len();
    // The operator names another command, with a mistake in it.
    edit(&f.root().join("improve.json"), |p| {
        p["areas"][0]["test"] = json!([PYTHON, "-B", "chekc.py"]);
    });
    f.turns(2);
    assert_eq!(f.asked(false).len(), was);

    // With the right one again, a test that never ends says only that it took too long.
    edit(&f.root().join("improve.json"), |p| {
        p["areas"][0]["test"] = json!([PYTHON, "-B", "check.py"]);
        p["timeout_ms"] = json!(1000);
    });
    let slow = format!("import time\ntime.sleep(9)\n{CODE}");
    fs::write(f.root().join("app/code_.py"), slow).unwrap();
    f.commit("Wait before the first sum");
    let done = f.pass();
    assert!(done["areas"][0]["failing"].is_string(), "{done}");
    assert_eq!(done["open"], json!([]), "{done}");
}

#[test]
fn tests_that_took_too_long_before_they_failed_are_repaired_too() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let was = f.asked(false).len();
    let limit = |ms: u64| {
        edit(&f.root().join("improve.json"), |p| {
            p["timeout_ms"] = json!(ms)
        })
    };
    limit(1000);
    let code = f.root().join("app/code_.py");
    fs::write(&code, format!("import time\ntime.sleep(9)\n{CODE}")).unwrap();
    f.commit("Wait before the first sum");
    assert_eq!(f.pass()["open"], json!([]));
    limit(30_000);
    f.breaks();
    f.mends();
    let done = f.round();
    assert_eq!(done["recent"][0]["state"], "landed", "{done}");
    assert_eq!(f.asked(false).len(), was + 1);
}

#[test]
fn a_loop_of_an_older_spool_repairs_the_first_break_too() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    f.remember(|progress| {
        let track = progress["areas"]["mean"].as_object_mut().unwrap();
        assert!(track.remove("passed_on").is_some());
    });
    f.turns(1);
    f.breaks();
    f.mends();
    assert_eq!(f.round()["landed"], 1);
}

#[test]
fn a_weaker_test_repairs_nothing() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let broken = f.breaks();
    let edits =
        json!({"code_.py": broken, "check.py": "from code_ import mean\nassert mean([1, 3])\n"});
    let answer = json!({"brief": "Ask only for a number.", "edits": edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    let done = f.round();
    assert_eq!(done["landed"], 0, "{done}");
    assert_eq!(done["recent"][0]["state"], "nothing", "{done}");
    let why = done["recent"][0]["why"].as_str().unwrap();
    assert!(why.contains("there is nothing to prove"), "{why}");
}

#[test]
fn a_test_that_somebody_broke_is_put_back_and_read_before_it_goes_out() {
    for code_too in [false, true] {
        let f = Factory::new();
        f.lands_first();
        // The test that has to come back is one of the loop itself, which did not look at it since.
        f.turns(1);
        assert_eq!(f.pass()["landed"], 1);
        f.git(&["merge", "-q", "--ff-only", "spool/improve"]);
        let check = f.root().join("app/check.py");
        let good = fs::read_to_string(&check).unwrap();
        fs::write(&check, good.replace("== 2", "== 22")).unwrap();
        f.commit("Write the test in a simpler way");
        f.take_back();
        let code = if code_too {
            format!("# Exact.\n{FIXED}")
        } else {
            FIXED.into()
        };
        let test = good.strip_prefix(TEST).unwrap();
        f.changes(
            &code,
            test,
            "Expect two again. The test was changed by mistake.",
        );
        let done = f.round();
        let last = &done["recent"][0];
        assert_eq!(last["state"], "landed", "{done}");
        assert_eq!(last["read_first"], true, "{last}");
        assert_eq!(f.git(&["show", "spool/improve:check.py"]), good.trim());
        let goal = f.asked(false).last().unwrap()["goal"].clone();
        let goal = goal.as_str().unwrap();
        assert!(goal.contains("put it back exactly as it was"), "{goal}");
    }
}

#[test]
fn a_part_that_no_agent_could_repair_is_in_the_inbox_until_it_passes() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let asks = || {
        let inbox = f.json(&["inbox"]);
        let entries = inbox["entries"].as_array().unwrap().iter();
        let ask = "Repair the tests of mean.";
        entries.filter(|entry| entry["ask"] == ask).count()
    };
    // Its code changed on purpose, and nobody thought of the test.
    let whole = CODE.replace("sum(rows) / len(rows)", "sum(rows) // len(rows) + 1");
    fs::write(f.root().join("app/code_.py"), &whole).unwrap();
    f.commit("Round up");
    let edits = json!({"code_.py": whole, "check.py": TEST.replace("== 2", "== 3")});
    let answer = json!({"brief": "Expect what it gives now.", "edits": edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.pass();
    assert_eq!(asks(), 0, "an agent is at it");
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false).len();
    f.turns(3);
    assert_eq!((asks(), f.asked(false).len()), (1, asked));
    fs::write(f.root().join("app/check.py"), TEST.replace("== 2", "== 3")).unwrap();
    f.commit("Expect what it gives now");
    f.pass();
    assert_eq!(asks(), 0);
}

#[test]
fn a_part_that_stays_broken_after_one_try_waits_for_a_person() {
    let f = Factory::new();
    f.fails("Nothing here helps.");
    f.turns(1);
    let broken = f.breaks();
    f.miscounts(&broken);
    let was = f.asked(false).len();
    f.turns(4);
    let tries = f.asked(false).len() - was;
    fs::write(f.root().join("app/other.py"), "").unwrap();
    f.commit("Begin another part");
    f.turns(2);
    assert_eq!(f.asked(false).len() - was, tries);
    // The change before that, and the repair that did not help.
    let told = f.json(&["improve", "status", "--all"]);
    assert_eq!(told["nothing"], 2, "{told}");
}

#[test]
fn a_change_that_is_not_in_a_new_clone_of_the_project_stops_no_loop() {
    let f = Factory::new();
    f.lands_first();
    f.turns(1);
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["unread"]["changes"]),
        (&json!(1), &json!(1)),
        "{done}"
    );
    // The change was only on the branch of the loop here.
    let (app, new) = (f.root().join("app"), f.root().join("new"));
    let to = new.to_str().unwrap();
    f.git(&["clone", "-q", "--no-local", "--single-branch", ".", to]);
    fs::rename(&app, f.root().join("old")).unwrap();
    fs::rename(&new, &app).unwrap();
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(done["unread"]["given_up"], 1, "{done}");
    let row = &done["recent"][0];
    assert_eq!(
        row["why"], "Its commit is not in this copy of the project.",
        "{done}"
    );
    f.turns(1);
    assert_eq!(f.pass()["landed"], 2);
}

#[test]
fn an_older_backup_beside_newer_jobs_stops_no_loop() {
    let f = Factory::new();
    f.turns(1);
    let progress = f.root().join(".spool/improve/main/progress.json");
    let before = fs::read(&progress).unwrap();
    f.fails("Nothing here helps.");
    f.turns(3);
    let asked = f.asked(false).len();
    fs::write(&progress, before).unwrap();
    f.turns(3);
    assert!(f.asked(false).len() > asked);
}

#[test]
fn a_red_base_asks_no_writer() {
    let f = Factory::new();
    fs::write(f.root().join("app/check.py"), "assert False\n").unwrap();
    f.commit("The tests fail without a change");
    let done = f.pass();
    assert_eq!(done["open"], json!([]), "{done}");
    assert!(f.asked(false).is_empty(), "{:?}", f.asked(false));
    let status = f.json(&["improve", "status"]);
    assert_eq!(
        status["areas"],
        json!([{"id":"mean","failing":"The test command fails without a change: AssertionError"}]),
        "{status}"
    );
    // It has looked, so nobody has to begin it.
    assert_eq!(status.get("summary"), None, "{status}");
    fs::write(f.root().join("app/check.py"), TEST).unwrap();
    f.commit("The tests pass again");
    assert_eq!(f.pass()["open"][0]["area"], "mean");
}

#[test]
fn a_person_can_name_the_test_that_keeps_an_area_waiting() {
    let f = Factory::new();
    fs::write(f.root().join("app/check.py"), "assert False\n").unwrap();
    f.commit("The tests fail without a change");
    f.json(&["improve", "idea", "mean", "Round the sums."]);
    // That could not prove itself.
    assert_eq!(f.pass()["open"], json!([]));
    f.json(&[
        "improve",
        "idea",
        "mean",
        "Nothing true is asserted in check.py.",
    ]);
    f.round();
    let goal = f.asked(false)[0]["goal"].clone();
    assert!(
        goal.as_str().unwrap().contains("asserted in check.py"),
        "{goal}"
    );
}

#[test]
fn a_red_base_is_looked_at_again_once_something_could_have_repaired_it() {
    let f = Factory::new();
    let runs = f.root().join("runs");
    let count = || fs::read_to_string(&runs).unwrap_or_default().len();
    let (note, app) = (json!(runs), f.root().join("app"));
    let test = format!("open({note}, 'a').write('.')\nimport helper\n{TEST}");
    fs::write(app.join("check.py"), &test).unwrap();
    f.commit("Need a helper that is not there yet");
    f.pass();
    let first = count();
    f.pass();
    assert_eq!((first, count()), (2, 2), "nothing had changed");

    // No file of this part, and no repair. One look is enough for that.
    fs::write(app.join("other.py"), "").unwrap();
    f.commit("Begin another part");
    f.pass();
    f.pass();
    assert_eq!(count(), 3);

    // The repair is in a file that this part does not have.
    fs::write(app.join("helper.py"), "").unwrap();
    f.commit("Add the helper");
    let done = f.pass();
    assert_eq!(done["areas"][0].get("failing"), None, "{done}");
    assert_eq!(done["open"][0]["area"], "mean", "{done}");
}

#[test]
fn only_the_part_whose_turn_it_is_has_to_pass_its_tests_before_it_is_asked_about() {
    let f = Factory::new();
    let app = f.root().join("app");
    let runs = json!(f.root().join("runs"));
    let mut areas = vec![];
    for (name, more) in [("a", "assert False\n"), ("b", ""), ("c", ""), ("d", "")] {
        let (code, check) = (format!("{name}.py"), format!("check_{name}.py"));
        fs::write(app.join(&code), "value = 0\n").unwrap();
        let test = format!("open({runs}, 'a').write('{name}')\n{more}");
        fs::write(app.join(&check), test).unwrap();
        areas.push(json!({"id":name,"files":[code],"tests":[check],"test":[PYTHON,"-B",check]}));
    }
    f.commit("Four parts, and the first one fails");
    f.program(json!({"areas":areas,"backlog":1}));
    let done = f.pass();
    assert_eq!(done["open"][0]["area"], "b", "{done}");
    assert_eq!(done["areas"][0]["id"], "a", "{done}");
    let ran = || fs::read_to_string(f.root().join("runs")).unwrap();
    // It gets a second try before it counts as failed.
    assert_eq!(ran(), "aab");
    f.program(json!({"areas":areas,"backlog":2}));
    assert_eq!(f.pass()["open"][1]["area"], "c");
    assert_eq!(ran(), "aabc");
}

#[test]
fn a_corrected_test_command_is_tried_once() {
    let f = Factory::new();
    let area = |test: &str| {
        json!({"areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],
            "test":[PYTHON,"-B",test]}]})
    };
    f.program(area("chek.py"));
    assert_eq!(f.pass()["open"], json!([]));
    f.program(area("check.py"));
    assert_eq!(f.pass()["open"][0]["area"], "mean");
}

#[test]
fn a_paused_loop_asks_for_nothing_until_it_is_continued() {
    let f = Factory::new();
    let paused = f.json(&["improve", "pause"]);
    assert_eq!(paused, json!({"version":1,"paused":true}));
    let status = f.json(&["improve", "status"]);
    assert_eq!(status["paused"], true);
    assert_eq!(status["running"], false);
    assert_eq!(status["waiting"], 0);
    let held = f.pass();
    assert_eq!(held["status"], "paused");
    assert!(!f.root().join(".spool/queue/jobs").exists());
    let continued = f.json(&["improve", "continue"]);
    assert_eq!(continued, json!({"version":1,"paused":false}));
    f.pass();
    assert!(f.root().join(".spool/queue/jobs").exists());
}

#[test]
fn a_job_that_no_shift_goes_on_with_is_not_waited_for() {
    for why in ["options", "held"] {
        let f = Factory::new();
        f.pass();
        let jobs = || -> Vec<_> {
            let jobs = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
            jobs.map(|job| job.unwrap().path()).collect()
        };
        f.pass();
        let [old] = &jobs()[..] else {
            panic!("one change to an area at a time")
        };
        let receipt = old.join("receipt.json");
        // So the queue leaves what a shift with other options began, and what
        // something stopped before its agent got it.
        let (status, reason) = match why {
            "options" => ("paused", "requires_original_mode"),
            _ => ("held", "execution_error"),
        };
        let becomes = |status: &str, reason: &str| {
            edit(&receipt, |job| {
                job["status"] = json!(status);
                job["reason"] = json!(reason);
                // Not one that nobody had begun.
                job["units"] = json!(1);
            });
        };
        if why == "held" {
            // A person can still answer this one.
            becomes("held", "asked");
            f.pass();
            let old: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
            assert_eq!(old["status"], "held");
        }
        becomes(status, reason);
        assert_eq!(f.round()["landed"], 1, "{why}");
        assert_eq!(jobs().len(), 3, "the old job, a new one and its review");
        let old: Value = serde_json::from_slice(&fs::read(receipt).unwrap()).unwrap();
        assert_eq!(old["status"], "cancelled");
        let told = f.json(&["improve", "status"]);
        let because = match why {
            "options" => "It had begun in a shift with other options.",
            _ => "An error stopped it, and nobody tried it again.",
        };
        let expected = json!([{"changes":1,"why":because}]);
        assert_eq!(told["nothing_because"], expected, "{told}");
        // The next writer has nothing to learn from that.
        let asked = f.asked(false);
        let goal = asked.last().unwrap()["goal"].as_str().unwrap();
        assert!(!goal.contains("came to nothing"), "{goal}");
    }
}

#[test]
fn an_edit_of_the_pool_ends_no_change() {
    let f = Factory::new();
    f.pass();
    edit(&f.root().join("pool.json"), |pool| {
        pool["groups"]["ann"]["limit"] = json!(80);
    });
    let done = f.round();
    assert_eq!(
        (&done["landed"], &done["overtaken"]),
        (&json!(1), &json!(0))
    );
    let jobs = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
    assert_eq!(jobs.count(), 2, "the change and its review");
}

#[test]
fn a_change_whose_writer_left_the_pool_does_not_stop_the_loop() {
    let f = Factory::new();
    f.turns(1);
    let asked = f.asked(false);
    let by = asked[0]["by"].as_str().unwrap();
    let file = f.root().join("pool.json");
    let pool = fs::read_to_string(&file).unwrap();
    fs::write(file, pool.replace(&format!("\"{by}\""), "\"cy\"")).unwrap();

    let done = f.pass();
    assert_eq!(done["refused"], 1, "{done}");
    let why = "No worker on another account could judge it.";
    assert_eq!(done["recent"][0]["why"], why);
    assert!(f.asked(true).is_empty());
    assert_eq!(f.round()["landed"], 1);
}

#[test]
fn status_sees_a_loop_that_is_already_running() {
    let f = Factory::new();
    f.json(&["improve", "pause"]);
    let mut child = f.spawn(&["improve", "run", "improve.json", "--for-seconds", "20"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut saw = false;
    while std::time::Instant::now() < deadline {
        if f.json(&["improve", "status"])["running"] == true {
            saw = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(saw, "status never reported the loop as running");
}

#[test]
fn a_kept_loop_ends_once_nobody_holds_its_input() {
    let f = Factory::new();
    // While it is paused, it waits until its time is up.
    f.json(&["improve", "pause"]);
    let run = "--kept improve run improve.json --for-seconds 600 --interval-seconds 1";
    let mut kept = f.spool(&run.split(' ').collect::<Vec<_>>());
    let pipe = std::process::Stdio::piped;
    let mut kept = kept.stdin(pipe()).stdout(pipe()).spawn().unwrap();
    while f.json(&["improve", "status"])["running"] != true {
        assert!(kept.try_wait().unwrap().is_none());
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    drop(kept.stdin.take());
    let out = kept.wait_with_output().unwrap();
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(done["status"], "stopped");
}

#[test]
fn an_idea_that_was_taken_right_before_a_kill_is_asked_for_once() {
    let f = Factory::new();
    f.pass();
    f.json(&["improve", "idea", "mean", "Skip rows that are None."]);
    let ideas = f.root().join(".spool/improve/main/ideas");
    let note = fs::read_dir(&ideas)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = fs::read(&note).unwrap();
    f.pass();
    assert_eq!(f.json(&["improve", "status"])["waiting"], 1);
    // It is in the loop's record, and its file was not removed yet.
    fs::write(&note, text).unwrap();
    f.pass();
    assert_eq!(f.json(&["improve", "status"])["waiting"], 1);
    assert!(!note.exists());
}

/// The loop writes a change down before its job is in the queue. A kill in between leaves this.
#[test]
fn what_never_got_into_the_queue_is_asked_for_again_with_its_words() {
    let judges = json!({"text":"Skip rows that are None.","judge":true});
    let persons = json!({"text":"Skip rows that are None.","at":1,"judge":false});
    for idea in [Some(persons), Some(judges), None] {
        let f = Factory::new();
        let first = f.pass();
        assert_eq!(first["granted_units"], 2);
        f.remember(|progress| {
            if let Some(idea) = &idea {
                progress["log"][0]["angle"] = json!("idea");
                progress["log"][0]["idea"] = idea.clone();
            }
        });
        let jobs = f.root().join(".spool/queue/jobs");
        fs::remove_dir_all(jobs.join("improve-main-mean-1")).unwrap();
        let done = f.pass();
        assert_eq!(
            (&done["nothing"], &done["granted_units"]),
            (&json!(0), &json!(2))
        );
        assert_eq!(done["open"].as_array().unwrap().len(), 1, "{done}");
        f.json(&["queue", "work", "--live"]);
        let asked = f.asked(false);
        let goal = asked[0]["goal"].as_str().unwrap();
        assert!(!goal.contains("came to nothing"), "{goal}");
        match idea {
            Some(_) => assert!(goal.contains("Skip rows that are None."), "{goal}"),
            // The first question again.
            None => assert!(goal.contains("Find one real defect"), "{goal}"),
        }
    }
}

#[test]
fn an_idea_that_is_still_being_written_is_left_alone_and_does_not_wait() {
    let f = Factory::new();
    let ideas = f.root().join(".spool/improve/main/ideas");
    fs::create_dir_all(&ideas).unwrap();
    // The command gives it its name last. One that was killed never does.
    fs::write(ideas.join(".tmpA1b2C3"), r#"["mean","Skip rows."]"#).unwrap();
    fs::write(ideas.join(".tmpD4e5F6"), r#"["mean","Sk"#).unwrap();
    assert_eq!(f.json(&["improve", "status"])["waiting"], 0);
    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(out.status.success(), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("unreadable idea"), "{err}");
    assert!(ideas.join(".tmpA1b2C3").exists());
    f.json(&["queue", "work", "--live"]);
    let goal = f.asked(false)[0]["goal"].to_string();
    assert!(!goal.contains("Skip rows."), "{goal}");
}

#[test]
fn an_unreadable_idea_does_not_stop_the_other_ideas() {
    let f = Factory::new();
    let ideas = f.root().join(".spool/improve/main/ideas");
    fs::create_dir_all(&ideas).unwrap();
    fs::write(ideas.join("999999999999999999999.json"), "not json").unwrap();
    f.json(&["improve", "idea", "mean", "Skip rows that are None."]);

    let out = f.run(&["improve", "run", "improve.json"]);
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("unreadable idea") && err.contains("999999999999999999999.json"),
        "{err}"
    );

    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    assert!(
        asked[0]["goal"]
            .as_str()
            .unwrap()
            .contains("Skip rows that are None.")
    );
}

#[test]
fn a_defect_that_spool_found_goes_first_to_the_area_with_its_file() {
    let f = Factory::new();
    let defects = f.root().join(".spool/defects");
    fs::create_dir_all(&defects).unwrap();
    let write = |name: &str, what: Value| fs::write(defects.join(name), what.to_string()).unwrap();
    write("ours.json", json!(["code_.py", "Read the new form."]));
    write("other.json", json!(["elsewhere.py", "Not for this one."]));
    write("old.json", json!("nobody reads this"));
    f.json(&["improve", "idea", "mean", "Skip rows that are None."]);
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    assert!(
        asked[0]["goal"]
            .as_str()
            .unwrap()
            .contains("Read the new form.")
    );
    let left: Vec<_> = fs::read_dir(&defects).unwrap().collect();
    assert_eq!(left.len(), 1);
    assert!(defects.join("other.json").exists());
}

#[test]
fn an_idea_for_an_unknown_area_is_dropped_with_a_word() {
    let f = Factory::new();
    // Before the first run nobody knows the areas yet.
    f.json(&["improve", "idea", "nowhere", "Skip rows that are None."]);
    let said = || {
        let out = f.run(&["improve", "run", "improve.json"]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{err}");
        err.lines().filter(|l| l.contains("nowhere")).count()
    };
    assert_eq!(said(), 1);
    assert_eq!(said(), 0);
}

#[test]
fn a_program_that_is_refused_hears_which_number_is_wrong() {
    let f = Factory::new();
    f.program(json!({"timeout_ms":3_600_000}));
    let out = f.run(&["improve", "run", "improve.json", "--plan"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("a timeout_ms of 1000–1800000"), "{said}");
    f.program(
        json!({"areas":[{"id":"mean","files":["code_.py","checks.json"],
        "tests":["check.py"],"test":[PYTHON,"-B","check.py"]}]}),
    );
    let out = f.run(&["improve", "run", "improve.json", "--plan"]);
    let said = String::from_utf8_lossy(&out.stderr);
    let why = "area mean names checks.json. That says what every change has to pass";
    assert!(said.contains(why), "{said}");
}

#[test]
fn a_program_that_could_judge_itself_is_refused() {
    let f = Factory::new();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(f.root().join("pool.json")).unwrap()).unwrap();
    pool["resources"]["bob"]["group"] = json!("ann");
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    let out = f.run(&["improve", "run", "improve.json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("another account"),
        "{err}"
    );

    f.program(json!({"branch":"main"}));
    pool["resources"]["bob"]["group"] = json!("bob");
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    let out = f.run(&["improve", "run", "improve.json"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("checked out"),
        "{err}"
    );
}

#[test]
fn a_request_says_what_matters_in_the_project_and_then_in_this_part() {
    let f = Factory::new();
    let program = fs::read(f.root().join("improve.json")).unwrap();
    let mut areas = serde_json::from_slice::<Value>(&program).unwrap()["areas"].take();
    areas[0]["aim"] = json!("Its callers pass thousands of rows.");
    f.program(json!({"areas":areas}));
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    let goal = plan["next"][0]["goal"].as_str().unwrap();
    assert!(
        goal.starts_with(
            "About this project: Small, exact sums.\n\n\
             About this part: Its callers pass thousands of rows.\n\n\
             Make one improvement to this part of the project. "
        ),
        "{goal}"
    );
}

#[test]
fn what_the_project_wants_now_reaches_everybody_once_it_is_committed() {
    let f = Factory::new();
    let says = |text: &str| {
        let text = format!("# Rules\n\n## What we want now\n\n{text}\n\n## Style\n\nShort.\n");
        fs::write(f.root().join("app/AGENTS.md"), text).unwrap();
    };
    says("Fewer steps.");
    f.commit("Say what we want");
    says("More steps.");
    f.turns(1);
    f.pass();
    f.json(&["queue", "work", "--live"]);
    let start = "About this project: Small, exact sums.\n\nWhat we want now: Fewer steps.\n\n";
    for judge in [false, true] {
        let asked = f.asked(judge).remove(0);
        let goal = asked["goal"].as_str().unwrap();
        assert!(goal.starts_with(start), "{goal}");
        assert!(!goal.contains("More steps.") && !goal.contains("Short."));
    }
    // The next request has what was committed since, without a new start.
    f.commit("Want something else");
    f.turns(2);
    let asked = f.asked(false).pop().unwrap();
    let goal = asked["goal"].as_str().unwrap();
    assert!(goal.contains("What we want now: More steps.\n\n"), "{goal}");
}

#[test]
fn an_area_goes_only_to_a_worker_that_can_do_what_it_requires() {
    let f = Factory::new();
    let pool = fs::read(f.root().join("pool.json")).unwrap();
    let program = fs::read(f.root().join("improve.json")).unwrap();
    for able in ["ann", "bob"] {
        let mut pool: Value = serde_json::from_slice(&pool).unwrap();
        pool["resources"][able]["capabilities"] = json!(["browser"]);
        fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
        let mut areas = serde_json::from_slice::<Value>(&program).unwrap()["areas"].take();
        areas[0]["requires"] = json!(["browser"]);
        f.program(json!({"areas":areas,"branch":format!("spool/{able}")}));
        f.json(&["improve", "run", "improve.json", "--id", able]);
        f.json(&["queue", "work", "--live"]);
        assert_eq!(f.asked(false).last().unwrap()["by"], able);

        areas[0]["requires"] = json!(["browser", "wings"]);
        f.program(json!({"areas":areas}));
        let out = f.run(&["improve", "run", "improve.json", "--id", able]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("requires: browser, wings"),
            "{err}"
        );
    }
}

#[cfg(unix)]
#[test]
fn an_idea_goes_again_when_a_merge_leaves_its_change_out() {
    let f = with_issues(&[]);
    f.json(&["improve", "idea", "mean", SKIP]);
    f.change(SKIPS, "Skip rows that are None. They failed.");
    f.ci("");
    f.round();
    let theirs = "def mean(rows):\n    return sum(rows) / max(1, len(rows))\n";
    f.git(&["worktree", "add", "-q", "-b", "other", "../other"]);
    fs::write(f.root().join("other/code_.py"), theirs).unwrap();
    f.git(&["-C", "../other", "commit", "-qam", "By somebody else"]);
    f.git(&["push", "-q", "origin", "other:main"]);
    f.json(&["improve", "pause"]);
    let done = f.pass();
    assert_eq!(
        (&done["overtaken"], &done["waiting"]),
        (&json!(1), &json!(1))
    );
}

#[test]
fn a_queued_proof_has_time_for_four_test_runs() {
    let f = Factory::new();
    f.pass();
    f.pass();
    let mut jobs = fs::read_dir(f.root().join(".spool/queue/jobs")).unwrap();
    let job = jobs.next().unwrap().unwrap().path();
    assert!(jobs.next().is_none());
    let mission: Value =
        serde_json::from_slice(&fs::read(job.join("mission.json")).unwrap()).unwrap();
    assert_eq!(mission["timeout_ms"], 120_000, "{mission}");
}

#[test]
fn a_queued_parallel_proof_budget_covers_serial_fallback_and_setup() {
    let f = Factory::new();
    f.program(
        json!({"timeout_ms":1000,"areas":[{"id":"mean","files":["code_.py"],
        "tests":["check.py"],"test":[PYTHON,"-B","check.py"],"parallel_proof_seconds":890}]}),
    );
    f.pass();
    f.pass();
    let job = fs::read_dir(f.root().join(".spool/queue/jobs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mission: Value =
        serde_json::from_slice(&fs::read(job.join("mission.json")).unwrap()).unwrap();
    // Four runs and the setup, within the hour that a job may take.
    assert_eq!(mission["timeout_ms"], 4 * 890_000 + 30_000, "{mission}");
}

#[test]
fn a_longer_proof_run_than_fits_is_refused_but_does_not_stop_a_loop_that_has_it() {
    let f = Factory::new();
    let gives = |id: &str, seconds: u64| {
        f.program(
            json!({"areas":[{"id":id,"files":["code_.py"],"tests":["check.py"],
            "test":[PYTHON,"-B","check.py"],"parallel_proof_seconds":seconds}]}),
        );
        let out = f.run(&["improve", "run", "improve.json"]);
        let said = String::from_utf8_lossy(&out.stderr);
        (out.status.success(), said.matches("890 seconds").count())
    };
    // Four runs of it take longer than a job may.
    assert_eq!(gives("mean", 891), (false, 1));
    assert_eq!(gives("mean", 890), (true, 0));
    // Until lately a program could say so, and an update must not stop its loop.
    assert_eq!(gives("mean", 1190), (true, 1));
    assert_eq!(gives("mean", 1191), (false, 1));
    assert_eq!(gives("other", 1190), (false, 1));
}

#[cfg(target_os = "linux")]
#[test]
fn a_queue_worker_can_run_both_proof_sides_on_four_cores() {
    let size = std::mem::size_of::<libc::cpu_set_t>();
    // SAFETY: Both affinity calls get a live cpu_set_t of the specified size.
    let (mut available, mut four): (libc::cpu_set_t, libc::cpu_set_t) =
        unsafe { std::mem::zeroed() };
    assert_eq!(
        unsafe { libc::sched_getaffinity(0, size, &mut available) },
        0
    );
    let first: Vec<_> = (0..libc::CPU_SETSIZE as usize)
        .filter(|&cpu| unsafe { libc::CPU_ISSET(cpu, &available) })
        .take(4)
        .collect();
    if first.len() != 4 {
        return;
    }
    for cpu in first {
        unsafe { libc::CPU_SET(cpu, &mut four) };
    }

    let f = Factory::new();
    let scratch = f.root().join("scratch");
    fs::create_dir(&scratch).unwrap();
    let check = r#"from pathlib import Path
import sys, time
root = Path(sys.argv[1])
side = "after" if 'if rows else' in Path('code_.py').read_text() else "before"
(root / side).touch()
while not (root / ("before" if side == "after" else "after")).exists():
    time.sleep(0.01)
assert side == "after"
"#;
    f.changes(FIXED, check, "Return zero for an empty list.");
    f.program(
        json!({"areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],
        "test":[PYTHON,"-B","check.py",f.root()],"parallel_proof_seconds":10}]}),
    );
    f.pass();
    let mut work = f.spool(&["queue", "work", "--live"]);
    work.env("TMPDIR", &scratch).env_remove("SPOOL_CORES");
    // SAFETY: sched_setaffinity only changes the new child's affinity.
    unsafe {
        work.pre_exec(move || {
            if libc::sched_setaffinity(0, size, &four) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    let out = work.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(f.root().join("before").exists(), "{out:?}");
    assert!(f.root().join("after").exists(), "{out:?}");
    assert_eq!(f.pass()["open"][0]["state"], "judging");
}

#[test]
fn prove_stops_a_test_run_and_its_processes_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    let work = dir.path().join("work");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(original.join("check.py"), "pass\n").unwrap();
    fs::write(work.join("feature.py"), "").unwrap();
    fs::write(
        work.join("check.py"),
        r#"import subprocess, sys, time
subprocess.Popen([sys.executable, "-c", "import time, pathlib; time.sleep(1.5); pathlib.Path('escaped').write_text('yes')"])
time.sleep(10)
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&work)
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .args([
            "prove",
            "--original",
            original.to_str().unwrap(),
            "--test-file",
            "check.py",
            "--seconds",
            "1",
            "--",
            PYTHON,
            "-B",
            "check.py",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tests-hang"), "{stdout}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(!work.join("escaped").exists());
}

#[cfg(unix)]
#[test]
fn prove_stops_what_a_finished_test_left_running() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    let work = dir.path().join("work");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(original.join("check.py"), "pass\n").unwrap();
    fs::write(work.join("feature.py"), "").unwrap();
    fs::write(
        work.join("check.py"),
        r#"import subprocess, sys
subprocess.Popen([sys.executable, "-c", "import time, pathlib; time.sleep(2); pathlib.Path('escaped').write_text('yes')"])
import feature
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&work)
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .args(["prove", "--original", original.to_str().unwrap()])
        .args(["--test-file", "check.py", "--seconds", "60"])
        .args(["--", PYTHON, "-B", "check.py"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!work.join("escaped").exists());
}

/// Without `--seconds` the test stays in the group of whoever began the proof.
/// A job that ends then takes a hanging test with it.
#[cfg(unix)]
#[test]
fn a_proof_without_seconds_ends_with_whoever_began_it() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    let work = dir.path().join("work");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(original.join("check.py"), "pass\n").unwrap();
    // With only another test it would not begin.
    fs::write(work.join("feature.py"), "").unwrap();
    fs::write(
        work.join("check.py"),
        "import fcntl, os, time, pathlib\nheld = open('sleeper.lock', 'w')\nfcntl.flock(held, fcntl.LOCK_EX)\n\
         pathlib.Path('sleeper.new').write_text(str(os.getpid()))\nos.rename('sleeper.new', 'sleeper.pid')\ntime.sleep(60)\n",
    )
    .unwrap();
    let mut prove = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(&work)
        .env("XDG_CACHE_HOME", dir.path().join("cache"))
        .args(["prove", "--original", original.to_str().unwrap()])
        .args(["--test-file", "check.py", "--", PYTHON, "-B", "check.py"])
        .process_group(0)
        .spawn()
        .unwrap();
    let pid_file = work.join("sleeper.pid");
    let began = std::time::Instant::now();
    while !pid_file.exists() {
        assert!(began.elapsed().as_secs() < 5, "the test did not start");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let sleeper = fs::read_to_string(&pid_file).unwrap();
    let group = format!("-{}", prove.id());
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", group.as_str()])
        .status();
    let _ = prove.wait();
    // Its number can stay for a while after its end, in a container for minutes. The lock
    // that it held does not.
    let lock = fs::File::open(work.join("sleeper.lock")).unwrap();
    let ended = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut alive = true;
    while alive && std::time::Instant::now() < ended {
        std::thread::sleep(std::time::Duration::from_millis(20));
        alive = lock.try_lock().is_err();
    }
    if alive {
        let _ = Command::new("kill")
            .args(["-s", "KILL", sleeper.trim()])
            .status();
    }
    assert!(!alive, "the hanging test outlived the proof");
}

/// Cargo as far as a proof can tell. A test holds when the code has every word
/// in it, or in the helper it names.
#[cfg(unix)]
const CARGO: &str = r##"#!/usr/bin/env python3
import re, sys
from pathlib import Path
args = sys.argv[1:]
with Path(__file__).with_name("built").open("a") as log:
    print(*args, file=log)
names = args[args.index("--") + 1:] if "--" in args else [""]
code = Path("src/main.rs").read_text().split()
text = Path("src/inner.rs").read_text() + Path("tests/one.rs").read_text()
bodies = dict(re.findall(r"fn (\w+)\(\) \{(.*)\}", text))
def holds(name):
    return all(holds(w) if w in bodies else w in code for w in bodies[name].split())
tests = re.findall(r"#\[test\]\nfn (\w+)", text)
sys.exit(not all(holds(t) for t in tests if any(n in t for n in names)))
"##;

#[cfg(unix)]
#[test]
fn without_a_change_only_its_own_tests_are_built_and_run() {
    use std::os::unix::fs::PermissionsExt;
    const OLD: &str = "fn helper() { sum }\n#[test]\nfn old() { helper }\n";
    let whole = "test --locked --bin app --test one --test two";
    let (alone, within) = ("test --locked --test one -- new", format!("{whole} -- new"));
    let new = |word: &str| format!("{OLD}#[test]\nfn new() {{ {word} }}\n");
    for (code, test, text, said, built) in [
        // The rest of the project has nothing to say about the new test. Only that one has to
        // pass with the change when it is asked for by its name, and then to fail twice without
        // it. The tests as they were run once more with all others.
        (
            "sum mean",
            "tests/one.rs",
            new("mean"),
            "proven",
            vec![alone, alone, alone, whole],
        ),
        // A test inside the crate is in none of the named test programs.
        (
            "sum mean",
            "src/inner.rs",
            new("mean"),
            "proven",
            vec![&within, &within, &within],
        ),
        // It passes without the change, and so does everything else.
        (
            "sum mean",
            "tests/one.rs",
            new("sum"),
            "test-proves-nothing",
            vec![alone, alone, whole],
        ),
        // It passes, but an older test that uses a changed helper does not.
        (
            "sum mean",
            "tests/one.rs",
            new("sum").replace("helper() { sum", "helper() { mean"),
            "proven",
            vec![alone, alone, whole, whole, whole],
        ),
        (
            "sum more",
            "tests/one.rs",
            new("mean"),
            "tests-fail",
            vec![whole],
        ),
    ] {
        let f = Factory::new();
        let cargo = f.root().join("cargo");
        fs::write(&cargo, CARGO).unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
        let place = |at: &str, name: &str, text: &str| {
            let file = f.root().join(at).join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        for at in ["app", "original", "work"] {
            place(at, "src/main.rs", "sum");
            place(at, "src/inner.rs", OLD);
            place(at, "tests/one.rs", OLD);
        }
        f.commit("Sums");
        place("work", "src/main.rs", code);
        place("work", test, &text);
        let [original, app, memory] = ["original", "app", "memory"].map(|n| f.root().join(n));
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(f.root().join("work"))
            .env("XDG_CACHE_HOME", f.root().join("cache"))
            .args(["prove", "--test-file", test, "--at", "main"])
            .args(["--original".as_ref(), original.as_os_str()])
            .args(["--project".as_ref(), app.as_os_str()])
            .args(["--memory".as_ref(), memory.as_os_str()])
            .arg("--")
            .arg(&cargo)
            .args(whole.split(' '))
            .output()
            .unwrap();
        let out = String::from_utf8(out.stdout).unwrap();
        assert!(out.contains(said), "{code}, {text}: {out}");
        let ran = fs::read_to_string(f.root().join("built")).unwrap();
        let ran: Vec<_> = ran.lines().collect();
        assert_eq!((ran[0], &ran[1..]), (whole, &built[..]), "{code}, {text}");
    }
}

#[test]
fn a_loop_that_rests_for_lack_of_budget_says_so() {
    let f = Factory::new();
    let run = |budget: u64| {
        f.program(json!({"budget":budget}));
        let out = f.run(&["improve", "run", "improve.json"]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{err}");
        let done: Value = serde_json::from_slice(&out.stdout).unwrap();
        (done, err)
    };
    // Two attempts and a review need four.
    let (done, err) = run(3);
    assert_eq!(done["status"], "resting");
    assert!(
        err.contains("0 of 3 units") && err.contains("needs 4. Raise `budget`"),
        "{err}"
    );
    let (done, err) = run(4);
    assert_eq!(done["open"].as_array().unwrap().len(), 1);
    assert!(!err.contains("budget"), "{err}");
}

#[test]
fn in_flight_writing_reserves_its_judging_budget() {
    let f = Factory::new();
    fs::write(f.root().join("app/other.py"), CODE).unwrap();
    fs::write(
        f.root().join("app/other_check.py"),
        "from other import mean\nassert mean([1, 3]) == 2\n",
    )
    .unwrap();
    f.commit("Second area");
    f.program(json!({
        "budget": 6,
        "areas": [
            {"id":"mean","files":["code_.py"],"tests":["check.py"],"test":[PYTHON,"-B","check.py"]},
            {"id":"other","files":["other.py"],"tests":["other_check.py"],"test":[PYTHON,"-B","other_check.py"]},
        ],
    }));
    let pass = f.pass();
    assert_eq!(pass["open"].as_array().unwrap().len(), 1);
    let done = f.round();
    assert_eq!(done["landed"], 1);
    assert!(done["granted_units"].as_u64().unwrap() <= 6);
}

#[test]
fn half_of_the_jobs_do_without_a_part_on_trial_and_each_counts_after_a_day() {
    let f = Factory::new();
    f.program(json!({"trial":"refused", "budget":400}));
    f.verdict(
        "refuse",
        "Nobody ever calls this with an empty list, so it only adds a line.",
    );
    let told = "Refused here. Do not propose these again:";
    let asked = |n: usize| {
        let goal = f.asked(false)[n - 1]["goal"].to_string();
        let jobs = f.json(&["improve", "status", "--all"])["refusals"].take();
        let mut jobs: Vec<_> = jobs.as_array().unwrap().iter().collect();
        jobs.sort_by_key(|c| c["asked_at"].as_u64());
        let job = jobs[n - 1]["job"].as_str().unwrap();
        (
            goal.contains(told),
            f.json(&["queue", "status", job])["trial"].take(),
        )
    };
    let half = |out: bool| json!({"part":"refused","left_out":out});
    let mut halves = [0, 0];
    for n in 1..=8 {
        f.round();
        let (has, lot) = asked(n);
        if n == 1 {
            // Nothing was refused yet, so there was nothing to leave out.
            assert_eq!((has, &lot), (false, &Value::Null));
            continue;
        }
        assert_eq!(lot, half(!has), "{n}");
        halves[usize::from(!has)] += 1;
    }
    let [with, without] = halves;
    assert!(with > 0 && without > 0, "{halves:?}");
    // A judge can still find something wrong with what landed, so nothing counts at once.
    let trial = || f.pass()["trial"].as_str().unwrap().to_owned();
    assert!(trial().contains("With it 0 of 0 "), "{}", trial());
    f.remember(|old| {
        for change in old["log"].as_array_mut().unwrap() {
            change["at"] = json!(change["at"].as_u64().unwrap() - 86_400);
        }
    });
    for _ in 0..2 {
        let (said, one) = (trial(), format!("With it 0 of {with} "));
        let other = format!("without it 0 of {without} ");
        assert!(said.contains(&one) && said.contains(&other), "{said}");
    }
    // A part that does no good is left out of every request, until nobody asks anymore.
    f.remember(|old| {
        let count = json!({"stayed":700,"all":1300});
        old["trials"] = json!({"refused":{"with":count,"without":count,"stays":false}});
    });
    let said = trial();
    assert!(
        said.contains("no clear difference") && said.contains("No request has it"),
        "{said}"
    );
    let plan = |trial: Value| {
        f.program(trial);
        f.remember(|old| {
            old["log"]
                .as_array_mut()
                .unwrap()
                .retain(|c| c["state"] == "refused")
        });
        f.json(&["improve", "run", "improve.json", "--plan"])["next"][0]["goal"].to_string()
    };
    assert!(!plan(json!({"trial":"landed", "budget":400})).contains(told));
    assert!(plan(json!({"budget":400})).contains(told));
}

#[test]
fn one_call_is_set_aside_for_all_that_is_judged_after_it_landed() {
    for (when, open) in [("before", 2), ("after", 3)] {
        let f = four_parts("import a, b, c, d");
        let program = fs::read(f.root().join("improve.json")).unwrap();
        let areas = serde_json::from_slice::<Value>(&program).unwrap()["areas"].take();
        f.program(json!({"areas":areas,"backlog":4,"budget":10,"judge":when}));
        assert_eq!(f.pass()["open"].as_array().unwrap().len(), open, "{when}");
    }
}

#[cfg(unix)]
#[test]
fn accounts_that_are_shared_improve_only_what_everybody_can_read() {
    for (visibility, landed) in [("PRIVATE", 0), ("INTERNAL", 0), ("PUBLIC", 1)] {
        let f = on_github();
        fs::write(f.root().join("visibility"), visibility).unwrap();
        let file = f.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        for name in ["ann", "bob"] {
            pool["groups"][name]["shared"] = json!(true);
        }
        fs::write(&file, pool.to_string()).unwrap();
        // One writes and the other one judges.
        assert_eq!(f.round()["landed"], landed, "{visibility}");
        let asked = |judging| f.asked(judging).len();
        assert_eq!(
            (asked(false), asked(true)),
            (landed, landed),
            "{visibility}"
        );
        assert!(f.called("visibility") > 0);
    }
    // Without such an account nobody asks GitHub about it.
    let f = on_github();
    assert_eq!(f.round()["landed"], 1);
    assert_eq!(f.called("visibility"), 0);
}

/// The only other account is one that may not judge, and here is why.
#[cfg(unix)]
fn no_judge(key: &str) -> Factory {
    let f = on_github();
    fs::write(f.root().join("visibility"), "PRIVATE").unwrap();
    edit(&f.root().join("pool.json"), |pool| match key {
        "shared" => pool["groups"]["bob"]["shared"] = json!(true),
        // One answer of a judge has only two.
        _ => pool["resources"]["bob"]["units"] = json!(3),
    });
    f
}

#[cfg(unix)]
#[test]
fn a_change_says_when_the_only_other_account_may_not_judge_it() {
    let nobody = "No worker on another account could judge it.";
    for key in ["shared", "units"] {
        // Judged before it lands.
        let f = no_judge(key);
        f.turns(1);
        let done = f.pass();
        assert_eq!(
            (&done["landed"], &done["refused"]),
            (&json!(0), &json!(1)),
            "{key}"
        );
        assert_eq!(done["refusals"][0]["why"], nobody, "{key}");

        // Judged after that. What waits for a judge goes on then.
        let f = no_judge(key);
        let released = f.root().join("released");
        let then = ["sh", "-c", "echo x >> \"$0\"", released.to_str().unwrap()];
        f.program(json!({"ship":{"every_minutes":0,"then":then}}));
        f.lands_first();
        f.ci("SUCCESS");
        f.turns(2);
        f.json(&["improve", "pause"]);
        let done = f.until("merged", json!(1));
        assert_eq!(done["landings"][0]["why"], nobody, "{key}: {done}");
        assert_eq!(
            (&done["unread"]["changes"], &done["unread"]["given_up"]),
            (&json!(0), &json!(1)),
            "{key}"
        );
        for _ in 0..3 {
            f.pass();
        }
        assert!(released.exists(), "{key}");
        assert!(f.requests("faults").is_empty(), "{key}");
    }
}

#[cfg(unix)]
#[test]
fn a_shared_judge_is_asked_later_when_github_does_not_say_whether_everybody_can_read() {
    let f = no_judge("shared");
    fs::remove_file(f.root().join("visibility")).unwrap();
    f.lands_first();
    f.turns(2);
    f.json(&["improve", "pause"]);
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 1, "{done}");
    assert!(f.called("visibility") > 0 && f.requests("faults").is_empty());
    fs::write(f.root().join("visibility"), "PUBLIC").unwrap();
    f.turns(1);
    let done = f.pass();
    assert_eq!(done["landings"][0]["judged_by"], "bob", "{done}");
}

const HINT: &str =
    "The new test also passes without your change. Make it exercise the new behavior.";
const LEAK_AGENT: &str = "LEAK_AGENT_BRIEF_TEXT";
const LEAK_CHECK: &str = "LEAK_CHECK_OUTPUT_TEXT";

fn failed_twice() -> Factory {
    let f = Factory::new();
    f.program(json!({"backlog": 2, "attempts": 1}));
    fs::write(
        f.root().join("app/check.py"),
        format!("{TEST}# {LEAK_CHECK}\n"),
    )
    .unwrap();
    f.git(&["add", "-A"]);
    f.commit("Name the leak");
    f.fails(LEAK_AGENT);
    // One area has one job at a time, so two failures take two rounds.
    for _ in 0..2 {
        f.pass();
        f.json(&["queue", "work", "--live"]);
    }
    f
}

#[test]
fn the_next_request_names_why_the_last_job_failed() {
    let f = failed_twice();
    let done = f.pass();
    assert!(done["nothing"].as_u64().unwrap() >= 1, "{done}");
    // The most frequent reason first.
    let because = done["nothing_because"].as_array().unwrap();
    assert_eq!(because[0]["changes"], done["nothing"], "{done}");
    let recent = done["recent"].as_array().unwrap();
    assert!(
        recent
            .iter()
            .any(|row| row["why"].as_str().is_some_and(|why| why.contains("test"))),
        "{recent:?}"
    );
    f.json(&["queue", "work", "--live"]);
    let asked = f.asked(false);
    let goal = asked.last().unwrap()["goal"].as_str().unwrap();
    assert!(goal.contains("came to nothing"), "{goal}");
    assert!(goal.contains("because"), "{goal}");
    assert!(goal.contains("test") || goal.contains(HINT), "{goal}");
}

#[test]
fn several_failures_for_one_reason_wake_the_leader_with_spool_facts() {
    let f = failed_twice();
    f.pass();
    let turns = f.requests("answer");
    assert_eq!(turns.len(), 1, "{turns:?}");
    let turn = &turns[0];
    let facts: Value = serde_json::from_str(turn["files"]["facts.json"].as_str().unwrap()).unwrap();
    let keys: Vec<_> = facts.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["agent", "how_many", "job", "reason"]);
    assert!(facts["how_many"].as_u64().unwrap() >= 2, "{facts}");
    assert!(facts["job"].as_str().unwrap().starts_with("improve-"));
    assert!(!facts["agent"].as_str().unwrap().is_empty());
    assert!(
        facts["reason"].as_str().unwrap().contains("test"),
        "{facts}"
    );
    let blob = turn.to_string();
    assert!(!blob.contains(LEAK_AGENT), "{blob}");
    assert!(!blob.contains(LEAK_CHECK), "{blob}");
    assert_eq!(family_of(&f, "repeats-"), "repeats");
}

#[test]
fn the_leader_hears_of_one_reason_again_only_when_it_is_twice_as_many() {
    let f = Factory::new();
    // One agent costs two units, so a turn of the leader can cost four. After two changes
    // the first budget does not have that left.
    edit(&f.root().join("pool.json"), |pool| {
        pool["resources"]["bob"]["units"] = json!(2);
    });
    let told = || {
        let turns = f.requests("answer");
        let facts = turns
            .iter()
            .map(|t| t["files"]["facts.json"].as_str().unwrap());
        let facts = facts.map(|facts| serde_json::from_str::<Value>(facts).unwrap());
        facts
            .map(|facts| facts["how_many"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    f.fails("Nothing new.");
    f.program(json!({"attempts":1, "budget":4}));
    f.turns(2);
    assert_eq!(f.pass()["granted_units"], 2);
    assert_eq!(told(), [0; 0]);
    f.program(json!({"attempts":1}));
    f.turns(5);
    let done = f.pass();
    assert_eq!(told(), [2, 4]);
    // One for each change, the open one too, and one for each turn of the leader.
    let changes = f.asked(false).len() as u64 + 1;
    assert_eq!(done["granted_units"], changes + 2);
}

fn family_of(f: &Factory, prefix: &str) -> String {
    let dir = fs::read_dir(f.root().join(".spool/runs"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(prefix)
        })
        .expect("run");
    let record: Value =
        serde_json::from_slice(&fs::read(dir.join("record.json")).unwrap()).unwrap();
    record["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["detail"]["family"].is_string())
        .unwrap()["detail"]["family"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn repeats_take_agents_that_are_on_and_that_the_job_permits() {
    let f = Factory::new();
    let worker = |name: &str, group: &str| {
        json!({"group":group,"units":1,"context_bytes":65536,"probe":true,
            "capabilities":["need"],
            "command": worker::command(&f.root().join("worker.py"), &[name])})
    };
    let pool = json!({"version":1,"default":"plan",
    "resources":{
        "plan": worker("plan", "plan"),
        "cash": worker("cash", "cash"),
        "here": worker("here", "here"),
        "off": worker("off", "off"),
        "other": {"group":"other","units":1,"context_bytes":65536,"probe":true,
            "command": worker::command(&f.root().join("worker.py"), &["other"])}
    },
    "groups":{
        "plan":{"billing":"subscription","slots":2,"limit":90},
        "cash":{"billing":"api","slots":2,"limit":90},
        "here":{"billing":"local","slots":2,"limit":90},
        "off":{"billing":"local","slots":2,"limit":90},
        "other":{"billing":"local","slots":2,"limit":90}
    },
    "actions":{
        "plan":{"writer":"plan"}, "cash":{"writer":"cash"}, "here":{"writer":"here"},
        "off":{"writer":"off"}, "other":{"writer":"other"}
    }});
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    f.program(json!({
        "backlog": 2,
        "attempts": 1,
        "areas":[{"id":"mean","files":["code_.py"],"tests":["check.py"],
            "test":[PYTHON,"-B","check.py"], "requires":["need"]}]
    }));
    f.json(&["pool", "--off", "off"]);
    f.fails("Try once.");
    for _ in 0..2 {
        f.pass();
        f.json(&["queue", "work", "--all-in", "--live"]);
    }
    f.pass();
    let turns = f.requests("answer");
    assert_eq!(turns.len(), 1, "{turns:?}");
    assert_eq!(turns[0]["by"], "plan");
    assert_eq!(family_of(&f, "repeats-"), "repeats");
    // A person who asks the leader still has the family `leader`.
    let mut lead = f
        .spool(&[
            "lead",
            "--id",
            "ask",
            "--resource",
            "plan,here",
            "--all-in",
            "--live",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    lead.stdin
        .take()
        .unwrap()
        .write_all(br#"{"version":1,"message":"What waits?"}"#)
        .unwrap();
    let out = lead.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(family_of(&f, "ask"), "leader");
}

#[test]
fn an_agent_cannot_take_a_leader_step() {
    let f = failed_twice();
    fs::write(
        f.root().join("steps"),
        r#"[{"do":"pause","why":"Several failed.","expect":"No new jobs."}]"#,
    )
    .unwrap();
    f.pass();
    let id = fs::read_dir(f.root().join(".spool/runs"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("repeats-"))
        .expect("repeats turn");
    let mut command = f.spool(&["lead", "--id", &id, "--do", "1"]);
    let out = command.env("SPOOL_WORKER", "1").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("an agent cannot answer for a person"), "{err}");
}

#[test]
fn a_plan_says_at_once_that_the_project_has_no_checks() {
    let f = Factory::new();
    fs::remove_file(f.root().join("app/checks.json")).unwrap();
    f.commit("No checks");
    for options in [&["--plan"][..], &[]] {
        let out = f.run(&[&["improve", "run", "improve.json"], options].concat());
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{options:?}");
        assert!(said.contains("has no checks.json"), "{options:?}: {said}");
    }
}

#[test]
fn a_plan_says_at_once_what_is_wrong_with_the_checks() {
    let f = Factory::new();
    fs::write(
        f.root().join("app/checks.json"),
        r#"{"version":1,"groups":[]}"#,
    )
    .unwrap();
    f.commit("Checks without a group");
    for options in [&["--plan"][..], &[]] {
        let out = f.run(&[&["improve", "run", "improve.json"], options].concat());
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{options:?}");
        assert!(said.contains("checks.json needs"), "{options:?}: {said}");
    }
}

/// Replay of #408: two jobs rewrite the same lines, and the second undoes the first.
#[cfg(unix)]
#[test]
fn a_change_that_undoes_one_from_the_last_days_needs_a_reason() {
    let f = Factory::new();
    assert_eq!(f.round()["landed"], 1);
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), FIXED.trim());
    let kept = f.git(&["rev-parse", "spool/improve"]);

    let reverse = |brief: &str| {
        let quote = "TestCase().assertRaises(ZeroDivisionError, mean, [])";
        let test = format!(
            "from code_ import mean\nfrom unittest import TestCase\nassert mean([1, 3]) == 2\n{quote}\n"
        );
        let answer = json!({"brief": brief, "edits": {"code_.py": CODE, "check.py": test}});
        fs::write(f.root().join("change"), answer.to_string()).unwrap();
        let said = json!({"verdict": "land", "reason": REASON, "quote": quote, "next": ""});
        let verdict = json!({"brief": "Judged.", "edits": {"verdict.json": said.to_string()}});
        fs::write(f.root().join("verdict"), verdict.to_string()).unwrap();
        f.round()
    };

    // The job sees what landed, and a reverse with no reason is not written.
    let done = reverse("Raise on an empty list.");
    let asked = f.asked(false);
    let goal = asked.last().unwrap()["goal"].as_str().unwrap();
    assert!(goal.contains("Return zero for an empty list"), "{goal}");
    assert!(
        goal.contains("It divided by zero") || goal.contains(REASON),
        "{goal}"
    );
    assert_eq!(done["landed"], 1, "{done}");
    assert_eq!(f.git(&["rev-parse", "spool/improve"]), kept);
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), FIXED.trim());
    let why = done["recent"][0]["why"].as_str().unwrap_or("");
    assert!(why.contains("does not say why"), "{done}");

    // With a reason it may land.
    let done = reverse("Raise on an empty list. Zero would hide a missing reading.");
    assert_eq!(done["landed"], 2, "{done}");
    assert_eq!(f.git(&["show", "spool/improve:code_.py"]), CODE.trim());
    let week = f.json(&["analytics"])["way"]["week"].clone();
    assert_eq!(week["undone"], 1, "{week}");
}

/// A Git that also writes down how many commits each question about the lines of a file
/// makes it read.
#[cfg(unix)]
const COUNTING_GIT: &str = r#"#!/bin/sh
case " $* " in *" blame "*)
    cat > "ROOT/lines"
    (
        for a; do
            shift
            case $a in
                --incremental | --line-porcelain) ;;
                blame) set -- "$@" blame --show-stats ;;
                *) set -- "$@" "$a" ;;
            esac
        done
        "GIT" "$@" < "ROOT/lines" | sed -n 's/^num commits: //p' >> "ROOT/walked"
    )
    exec "GIT" "$@" < "ROOT/lines" ;;
esac
exec "GIT" "$@"
"#;

#[cfg(unix)]
#[test]
fn who_wrote_a_line_lately_is_asked_without_the_history_before_that() {
    use std::os::unix::fs::PermissionsExt;
    let f = Factory::new();
    let code = f.root().join("app/code_.py");
    let days = |ago: u64, message: &str| {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let at = format!("{} +0000", now - ago * 86_400);
        let out = Command::new("git")
            .current_dir(f.root().join("app"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false", "commit", "-qam", message])
            .env("GIT_COMMITTER_DATE", at)
            .status();
        assert!(out.unwrap().success());
    };
    let mut lines = vec![CODE.to_owned()];
    for n in 0..30 {
        lines.push(format!("# Old line {n}.\n"));
        fs::write(&code, lines.concat()).unwrap();
        days(60 - n, "Grow");
    }
    for ago in [10, 5, 2] {
        lines.push(format!("# From {ago} days ago.\n"));
        fs::write(&code, lines.concat()).unwrap();
        let said = format!("Say {ago}. It was not said.\n\nSpool-Job: improve-main-mean-9{ago}\n");
        days(ago, &said);
    }
    let path = std::env::var_os("PATH").unwrap();
    let git = std::env::split_paths(&path).map(|dir| dir.join("git"));
    let git = git.into_iter().find(|git| git.is_file()).unwrap();
    let text = COUNTING_GIT
        .replace("ROOT", f.root().to_str().unwrap())
        .replace("GIT", git.to_str().unwrap());
    let bin = f.root().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("git"), text).unwrap();
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let walked = || -> Vec<usize> {
        let file = f.root().join("walked");
        let said = fs::read_to_string(&file).unwrap_or_default();
        fs::write(file, "").unwrap();
        said.lines().map(|n| n.parse().unwrap()).collect()
    };

    // It takes back what each of them wrote, and does not say why.
    f.change(FIXED, "Return zero for an empty list.");
    f.turns(1);
    let goal = f.asked(false)[0]["goal"].as_str().unwrap().to_owned();
    assert!(goal.contains("Say 2") && !goal.contains("Say 5"), "{goal}");
    let done = f.pass();
    let why = done["recent"][0]["why"].as_str().unwrap_or("");
    assert!(why.contains("\"Say 2"), "{done}");
    f.remember(|kept| {
        let jobs = json!(["improve-main-mean-95", "improve-main-mean-92"]);
        assert_eq!(kept["log"][0]["undoes"], jobs);
    });
    // The code and its test before each of two requests, and the code once more for the
    // answer to the first. None of them goes back to where the file began.
    let walked = walked();
    assert_eq!(walked.len(), 5, "{walked:?}");
    assert!(walked.iter().all(|commits| *commits < 6), "{walked:?}");
}

#[test]
fn what_landed_lately_is_found_in_a_long_file_too() {
    let f = Factory::new();
    let long = |code: &str| code.to_owned() + &"#\n".repeat(12_000);
    fs::write(f.root().join("app/code_.py"), long(CODE)).unwrap();
    f.commit("Grow");
    f.change(&long(FIXED), "Return zero for an empty list.");
    assert_eq!(f.round()["landed"], 1);
    // The next one writes that line anew. All of the test it was proven with stays.
    let test = "assert mean([]) == 0\nassert str(mean([])) == '0.0'\n";
    let decimal = FIXED.replace("else 0", "else 0.0");
    f.changes(&long(&decimal), test, "Return a decimal number.");
    let done = f.round();
    assert_eq!(done["landed"], 1, "{done}");
    let why = done["recent"][0]["why"].as_str().unwrap_or("");
    assert!(why.contains("does not say why"), "{done}");
}

fn writing(done: &Value) -> Vec<String> {
    let mut areas: Vec<_> = done["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["state"] == "writing")
        .map(|row| row["area"].as_str().unwrap().to_owned())
        .collect();
    areas.sort();
    areas
}

#[test]
fn without_at_once_the_loop_keeps_its_usual_pace() {
    let f = four_parts("import a, b, c, d");
    let mut program: Value =
        serde_json::from_slice(&fs::read(f.root().join("improve.json")).unwrap()).unwrap();
    program.as_object_mut().unwrap().remove("backlog");
    fs::write(f.root().join("improve.json"), program.to_string()).unwrap();
    let done = f.pass();
    // Default still starts three, as it did before `at_once`.
    assert_eq!(writing(&done).len(), 3, "{done}");
}

#[test]
fn at_once_starts_that_many_disjoint_areas() {
    let f = four_parts("import a, b, c, d");
    f.program(json!({"areas": serde_json::from_slice::<Value>(&fs::read(f.root().join("improve.json")).unwrap()).unwrap()["areas"], "at_once": 2}));
    let done = f.pass();
    assert_eq!(writing(&done), ["a", "b"], "{done}");
    // They need no folder of their own. In a large project each would take seconds to write.
    assert_eq!(rooms(&f), Vec::<String>::new());
}

/// The worktrees that this loop has beside its own.
fn rooms(f: &Factory) -> Vec<String> {
    let names = fs::read_dir(f.root().join(".spool/improve/main")).unwrap();
    let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.starts_with("work-")).collect()
}

#[test]
fn the_folder_that_an_older_version_made_for_a_job_goes_when_the_job_ends() {
    for at_once in [json!(2), Value::Null] {
        let f = four_parts("import a, b, c, d");
        edit(&f.root().join("improve.json"), |program| {
            program["at_once"] = at_once.clone();
        });
        let job = f.pass()["open"][0]["job"].as_str().unwrap().to_owned();
        for name in [&job, "mine"] {
            let room = f.root().join(format!(".spool/improve/main/work-{name}"));
            f.git(&["worktree", "add", "--detach", room.to_str().unwrap()]);
        }
        f.json(&["queue", "work", "--live"]);
        f.pass();
        assert_eq!(rooms(&f), ["work-mine"], "{at_once}");
        assert!(!f.git(&["worktree", "list"]).contains(&job));
    }
}

#[test]
fn areas_that_share_a_file_do_not_run_together() {
    let f = Factory::new();
    let app = f.root().join("app");
    fs::write(app.join("shared.py"), "VALUE = 0\n").unwrap();
    for name in ["a", "b"] {
        fs::write(
            app.join(format!("{name}.py")),
            "def value():\n    return 0\n",
        )
        .unwrap();
        fs::write(
            app.join(format!("check_{name}.py")),
            format!("from {name} import value\nassert value() in (0, 1)\n"),
        )
        .unwrap();
    }
    f.commit("Shared file");
    f.program(json!({"at_once": 2, "areas": [
        {"id":"a","files":["a.py","shared.py"],"tests":["check_a.py"],"test":[PYTHON,"-B","check_a.py"]},
        {"id":"b","files":["b.py","shared.py"],"tests":["check_b.py"],"test":[PYTHON,"-B","check_b.py"]}
    ]}));
    let done = f.pass();
    assert_eq!(writing(&done).len(), 1, "{done}");
}

#[test]
fn with_at_once_those_that_wait_land_together() {
    let f = four_parts("import a, b, c, d\nassert c.value() == 0");
    edit(&f.root().join("improve.json"), |program| {
        program["at_once"] = json!(4);
    });
    f.turns(2);
    f.counted("passed");
    // One breaks the check. The others land without it.
    assert_eq!(f.pass()["broke"], 1);
    let done = f.pass();
    assert_eq!((&done["landed"], &done["broke"]), (&json!(3), &json!(1)));
    // Once to find it, and once for all three.
    assert_eq!(f.counted("passed"), 2);
}

#[test]
fn at_once_auto_follows_free_pool_slots() {
    let f = four_parts("import a, b, c, d");
    edit(&f.root().join("pool.json"), |pool| {
        pool["groups"]["ann"]["slots"] = json!(1);
        pool["groups"]["bob"]["slots"] = json!(1);
        pool["groups"]["ann"]["billing"] = json!("subscription");
        pool["groups"]["bob"]["billing"] = json!("subscription");
    });
    f.program(json!({"areas": serde_json::from_slice::<Value>(&fs::read(f.root().join("improve.json")).unwrap()).unwrap()["areas"], "at_once": "auto"}));
    let done = f.pass();
    assert_eq!(writing(&done).len(), 2, "{done}");
}

#[test]
fn a_program_refuses_an_at_once_that_is_neither_a_count_nor_auto() {
    let f = Factory::new();
    f.program(json!({"at_once": 0}));
    let failed = f.run(&["improve", "run", "improve.json"]);
    assert!(!failed.status.success());
    f.program(json!({"at_once": "many"}));
    let failed = f.run(&["improve", "run", "improve.json"]);
    assert!(!failed.status.success());
}

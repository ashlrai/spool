//! Drive the actual CLI and capture requests at a separate worker process.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

// The verifier owns the failure IDs. It never tells the worker which text
// to return. Logs count calls independently of Spool's dispatch journal.
const VERIFY: &str = r#"
from pathlib import Path
import sys
root = Path(__file__).parent
body = Path("code").read_text()
with (root / "checks").open("a") as out:
    print(body, file=out)
print("PRIVATE_STDERR", file=sys.stderr)
if body == "fixed":
    print('{"version":1,"failed":["zero-input"]}')
    sys.exit(0)
if body == "intermediate":
    if (root / "fault").exists():
        print('{"version":1,"failed":["zero-input"]}')
        sys.exit(2)
    if (root / "pause-after").exists():
        (root / "offline").touch()
    print('{"version":1,"failed":["empty-range"]}')
else:
    sys.stdout.buffer.write((root / "baseline").read_bytes())
sys.exit(1)
"#;

const WORKER: &str = r#"
from pathlib import Path
import json, sys
root = Path(__file__).parent
if sys.argv[1:] == ["--probe"]:
    off = (root / "offline").exists()
    state = "unavailable" if off else "available"
    evidence = "worker_unavailable" if off else "worker_ready"
    print(json.dumps(dict(version=1, state=state, evidence=evidence)))
    sys.exit(0)
req = json.load(sys.stdin)
with (root / "requests").open("a") as out:
    print(json.dumps(req), file=out)
feedback = json.loads(req["feedback"]) if req["feedback"] else {}
edits = {}
if req["role"] == "writer":
    hints = feedback.get("hints", [])
    if not feedback:
        edits["code"] = "unassisted"
    elif len(hints) == 4:
        edits["code"] = "fixed"
    elif hints == ["Handle zero."]:
        edits["code"] = "intermediate"
    elif hints == ["Guard empty ranges."]:
        edits["code"] = "fixed"
    else:
        edits["code"] = "unexpected hints"
print(json.dumps(dict(brief="reviewed", edits=edits)))
"#;

struct Project {
    dir: tempfile::TempDir,
    pool: Value,
    mission: Value,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("code"), "original").unwrap();
        fs::write(root.join("verify.py"), VERIFY).unwrap();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(
            root.join("baseline"),
            r#"{"version":1,"failed":["zero-input"]}"#,
        )
        .unwrap();
        let resource = json!({"group":"machine","units":1,"context_bytes":8192,
            "probe":true,"command":["python3","-I","-S",root.join("worker.py")]});
        let pool = json!({"version":1,"default":"review",
            "groups":{"machine":{"billing":"local","slots":1,"limit":4}},
            "resources":{"reader":resource,"writer":resource},
            "actions":{"review":{"readers":["reader"],"writer":"writer"}}});
        let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
            "goal":"Repair","family":"test","attempts":2,"budget":4,"timeout_ms":5000,
            "verify":["python3","-I","-S",root.join("verify.py")],
            "verify_files":["verify.py","baseline"],
            "verify_hints":{"zero-input":"Handle zero.","empty-range":"Guard empty ranges.",
                "third":"Third.","fourth":"Fourth.","fifth":"Fifth."}});
        Self { dir, pool, mission }
    }

    fn write(&self, name: &str, body: &str) {
        fs::write(self.dir.path().join(name), body).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    fn output(&self, args: &[&str], expected: i32) -> String {
        self.write("pool.json", &self.pool.to_string());
        self.write("m.json", &self.mission.to_string());
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.dir.path())
            .args(args)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{args:?}: {stdout} {stderr}"
        );
        for forbidden in [
            "PRIVATE",
            "zero-input",
            "empty-range",
            "Handle zero.",
            "Guard empty ranges.",
            "intermediate",
        ] {
            assert!(
                !stdout.contains(forbidden) && !stderr.contains(forbidden),
                "CLI leaked {forbidden:?}: {args:?}"
            );
        }
        stdout
    }

    fn call(&self, args: &[&str], expected: i32) -> Value {
        parse(&self.output(args, expected))
    }

    fn requests(&self) -> Vec<Value> {
        let text = self.read("requests");
        for forbidden in ["PRIVATE", "zero-input", "empty-range", "verify_hints"] {
            assert!(!text.contains(forbidden), "worker saw {forbidden:?}");
        }
        text.lines().map(parse).collect()
    }

    fn hints(&self) -> Vec<Value> {
        self.output(&["trace", "repair"], 0)
            .lines()
            .map(parse)
            .filter(|e| matches!(e["event"].as_str(), Some("baseline" | "check")))
            .map(|e| e["detail"]["hint_count"].clone())
            .collect()
    }

    fn charges(&self, expected: u64) {
        let ledger = parse(&self.read(".spool/capacity.json"));
        assert_eq!(ledger["spent"]["machine"], expected);
        assert_eq!(ledger["pending"], json!({}));
        assert_eq!(self.requests().len() as u64, expected);
    }
}

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// The feedback that a model gets when Spool's own worker has this request.
fn heard(request: &Value) -> Value {
    let adapters = Path::new(env!("CARGO_MANIFEST_DIR")).join("adapters");
    let script = "import json, sys\nsys.path.insert(0, sys.argv[1])\nimport worker\n\
                  print(json.dumps(worker.model_feedback(json.loads(sys.argv[2]))))";
    let out = Command::new("python3")
        .args(["-B", "-c", script])
        .arg(adapters)
        .arg(request.to_string())
        .output()
        .unwrap();
    parse(std::str::from_utf8(&out.stdout).unwrap())
}

const RUN: &[&str] = &["run", "m.json", "--id", "repair"];
const RESUME: &[&str] = &["resume", "m.json", "--id", "repair"];

#[test]
fn independent_failures_steer_reader_and_writer_without_sharing_previous_edits() {
    let p = Project::new();
    let result = p.call(RUN, 0);
    assert_eq!(result["status"], "verified");
    assert_eq!(result["units"], 4);
    assert_eq!(p.read("code"), "original");
    let candidate = Path::new(result["candidate"].as_str().unwrap()).join("code");
    assert_eq!(fs::read_to_string(candidate).unwrap(), "fixed");
    assert_eq!(p.read("checks"), "original\nintermediate\nfixed\n");
    p.charges(4);
    assert_eq!(p.hints(), [1, 1, 0]);
    for (i, request) in p.requests().iter().enumerate() {
        assert_eq!(request["files"], json!({"code":"original"}));
        assert_eq!(request["timeout_ms"], 5000);
        let feedback = parse(request["feedback"].as_str().unwrap());
        assert_eq!(feedback["version"], 1);
        let (stage, hint) = if i < 2 {
            ("baseline", "Handle zero.")
        } else {
            ("retry", "Guard empty ranges.")
        };
        assert_eq!(feedback["stage"], stage);
        assert_eq!(feedback["hints"], json!([hint]));
        if i % 2 == 0 {
            assert_eq!(request["role"], "reader");
            assert_eq!(request["writable"], json!([]));
            assert!(!request.to_string().contains("intermediate"));
        } else {
            assert_eq!(request["role"], "writer");
            assert_eq!(request["briefs"], json!(["reviewed"]));
        }
        if i == 3 {
            assert_eq!(feedback["previous_edits"], json!({"code": "intermediate"}));
        } else {
            assert!(feedback.get("previous_edits").is_none());
        }
    }
}

#[test]
fn invalid_diagnostics_are_ignored_as_a_whole() {
    let valid = r#"{"version":1,"failed":["zero-input"]}"#;
    for diagnostic in [
        "",
        "PRIVATE_LOG",
        r#"[1,["zero-input"]]"#,
        r#"{"version":2,"failed":["zero-input"]}"#,
        r#"{"version":1,"failed":["zero-input"],"debug":"PRIVATE_LOG"}"#,
        r#"{"version":1,"failed":["zero-input","PRIVATE_UNKNOWN"]}"#,
        r#"{"version":1,"failed":["zero-input","zero-input"]}"#,
        r#"{"version":1,"failed":["zero-input","empty-range","third","fourth","fifth"]}"#,
        &format!("{valid} PRIVATE_LOG"),
        &format!("{valid:4097}"),
    ] {
        let mut p = Project::new();
        p.mission["attempts"] = json!(1);
        p.write("baseline", diagnostic);
        assert_eq!(p.call(RUN, 1)["status"], "failed");
        assert_eq!(p.hints(), [0, 0]);
        p.charges(2);
        for request in p.requests() {
            assert_eq!(request["feedback"], "", "diagnostic {diagnostic:?}");
        }
        assert!(!p.read(".spool/runs/repair/record.json").contains("PRIVATE"));
    }
}

#[test]
fn a_retry_without_a_matching_hint_says_what_happened() {
    let p = Project::new();
    p.write("baseline", "");
    let worker = WORKER.replace(
        r#""unexpected hints""#,
        r#""fixed" if "message" in feedback else "unexpected hints""#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(4);
    let requests = p.requests();
    let mut expected = json!({"version":1,"stage":"retry","hints":[],
        "message":"The checks rejected the previous proposal without naming a cause. Try a different approach."});
    assert_eq!(parse(requests[2]["feedback"].as_str().unwrap()), expected);
    expected["previous_edits"] = json!({"code":"unassisted"});
    assert_eq!(parse(requests[3]["feedback"].as_str().unwrap()), expected);
}

#[test]
fn a_retry_keeps_the_baseline_hints_when_the_last_check_named_no_cause() {
    let p = Project::new();
    // The first proposal breaks the check, so it prints a log instead.
    let verify = VERIFY.replace(r#"{"version":1,"failed":["empty-range"]}"#, "PRIVATE_LOG");
    p.write("verify.py", &verify);
    let worker = WORKER.replace(
        r#""unexpected hints""#,
        r#""fixed" if "Handle zero." in req["feedback"] else "unexpected hints""#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    assert_eq!(p.read("checks"), "original\nintermediate\nfixed\n");
    assert_eq!(p.hints(), [1, 0, 0]);
    p.charges(4);
    let requests = p.requests();
    let mut expected = json!({"version":1,"stage":"retry","hints":[],
        "hints_for_original_files":["Handle zero."],
        "message":"The checks rejected the previous proposal without naming a cause. Try a different approach."});
    assert_eq!(parse(requests[2]["feedback"].as_str().unwrap()), expected);
    expected["previous_edits"] = json!({"code":"intermediate"});
    assert_eq!(parse(requests[3]["feedback"].as_str().unwrap()), expected);
    for request in &requests[2..] {
        let heard = heard(request);
        let known = &heard["verifier_hints_for_original_files"];
        assert_eq!(known, &json!(["Handle zero."]), "{heard}");
    }
}

#[test]
fn a_retry_after_an_unchanged_proposal_says_that_it_was_not_checked() {
    let p = Project::new();
    p.write("baseline", "");
    let worker = WORKER
        .replace(r#""unassisted""#, r#""original""#)
        .replace(r#""unexpected hints""#, r#""fixed""#);
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    // The unchanged files were not checked again.
    assert_eq!(p.read("checks"), "original\nfixed\n");
    p.charges(4);
    let requests = p.requests();
    let mut expected = json!({"version":1,"stage":"retry","hints":[],
        "message":"The previous proposal was not checked because it repeats a version that was already turned down. Try a different approach."});
    assert_eq!(parse(requests[2]["feedback"].as_str().unwrap()), expected);
    expected["previous_edits"] = json!({"code":"original"});
    assert_eq!(parse(requests[3]["feedback"].as_str().unwrap()), expected);
}

#[test]
fn a_retry_after_an_unchanged_proposal_with_hints_says_that_it_was_not_checked() {
    let p = Project::new();
    let worker = WORKER.replace(
        r#""intermediate""#,
        r#""fixed" if "message" in feedback else "original""#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    // The unchanged files were not checked again.
    assert_eq!(p.read("checks"), "original\nfixed\n");
    p.charges(4);
    let requests = p.requests();
    let mut expected = json!({"version":1,"stage":"retry","hints":["Handle zero."],
        "message":"The previous proposal was not checked because it repeats a version that was already turned down. Try a different approach."});
    assert_eq!(parse(requests[2]["feedback"].as_str().unwrap()), expected);
    expected["previous_edits"] = json!({"code":"original"});
    assert_eq!(parse(requests[3]["feedback"].as_str().unwrap()), expected);
}

#[test]
fn a_valid_diagnostic_requires_operator_opt_in() {
    let mut p = Project::new();
    p.mission.as_object_mut().unwrap().remove("verify_hints");
    p.mission["attempts"] = json!(1);
    assert_eq!(p.call(RUN, 1)["status"], "failed");
    for req in p.requests() {
        assert_eq!(req["feedback"], "");
    }
    p.charges(2);
}

#[test]
fn accepts_four_approved_ids_at_the_byte_limit() {
    let p = Project::new();
    let diagnostic = r#"{"version":1,"failed":["zero-input","empty-range","third","fourth"]}"#;
    p.write("baseline", &format!("{diagnostic:4096}"));
    p.call(RUN, 0);
    assert_eq!(p.hints(), [4, 0]);
    for req in p.requests() {
        let feedback = parse(req["feedback"].as_str().unwrap());
        let hints = feedback["hints"].as_array().unwrap();
        for expected in ["Handle zero.", "Guard empty ranges.", "Third.", "Fourth."] {
            assert!(hints.contains(&json!(expected)));
        }
        assert_eq!(hints.len(), 4);
    }
}

#[test]
fn live_resume_uses_committed_rejection_without_replaying_paid_work() {
    let mut p = Project::new();
    p.pool["groups"]["machine"]["billing"] = json!("credit");
    p.write("pause-after", "");
    p.output(
        &[
            "run", "m.json", "--id", "repair", "--live", "--allow", "credit",
        ],
        2,
    );
    assert_eq!(p.hints(), [1, 1]);
    let checkpoint = p.read(".spool/runs/repair/record.json");
    assert!(checkpoint.contains("empty-range"));
    assert!(!checkpoint.contains("PRIVATE"));
    p.charges(2);
    fs::remove_file(p.dir.path().join("offline")).unwrap();
    p.output(
        &["resume", "m.json", "--id", "repair", "--allow", "credit"],
        2,
    );
    p.output(&["resume", "m.json", "--id", "repair", "--live"], 2);
    let resume = [
        "resume", "m.json", "--id", "repair", "--live", "--allow", "credit",
    ];
    p.mission["verify_hints"]["empty-range"] = json!("Different advice.");
    p.output(&resume, 2);
    p.mission["verify_hints"]["empty-range"] = json!("Guard empty ranges.");
    p.charges(2);
    assert_eq!(p.read("checks"), "original\nintermediate\n");
    let result = p.call(&resume, 0);
    assert_eq!(result["status"], "verified");
    assert_eq!(p.call(&resume, 0), result);
    assert_eq!(p.read("checks"), "original\nintermediate\nfixed\n");
    assert_eq!(p.hints(), [1, 1, 0]);
    p.charges(4);
}

#[test]
fn long_previous_edits_are_named_instead_of_cut_without_hints() {
    let mut p = Project::new();
    p.mission.as_object_mut().unwrap().remove("verify_hints");
    // Without hints the feedback is plain text, so this worker only looks
    // at whether there is any.
    let worker = WORKER
        .replace(
            r#"json.loads(req["feedback"])"#,
            r#"dict(hints=["Guard empty ranges."])"#,
        )
        .replace(r#""unassisted""#, r#""x" * 5000"#);
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(4);
    let requests = p.requests();
    assert_eq!(
        requests[2]["feedback"],
        "Previous proposal failed. Try a different approach."
    );
    assert_eq!(
        requests[3]["feedback"],
        "Previous proposal failed. Try a different edit. Previous edits were too long to include. Files edited: [\"code\"]"
    );
}

#[test]
fn a_long_file_comes_back_as_the_lines_that_changed() {
    for hints in [true, false] {
        let mut p = Project::new();
        let long: String = (0..900).map(|n| format!("line {n}\n")).collect();
        p.write("long", &long);
        for list in ["files", "writable"] {
            p.mission[list] = json!(["code", "long"]);
        }
        for resource in ["reader", "writer"] {
            p.pool["resources"][resource]["context_bytes"] = json!(65536);
        }
        let mut worker = WORKER.replace(
            r#"    hints = feedback.get("hints", [])"#,
            r#"    hints = feedback.get("hints", [])
    edits["long"] = req["files"]["long"].replace("line 7\n", "line seven\n")"#,
        );
        if !hints {
            p.mission.as_object_mut().unwrap().remove("verify_hints");
            worker = worker.replace(
                r#"json.loads(req["feedback"])"#,
                r#"dict(hints=["Guard empty ranges."])"#,
            );
        }
        p.write("worker.py", &worker);
        assert_eq!(p.call(RUN, 0)["status"], "verified");
        let requests = p.requests();
        let told = |n: usize| requests[n]["feedback"].as_str().unwrap();
        assert!(!told(2).contains("line seven"), "{}", told(2));
        let diff = if hints {
            parse(told(3))["previous_diff"].as_str().unwrap().to_owned()
        } else {
            let start =
                "Previous proposal failed. Try a different edit. Previous edits as a diff:\n";
            told(3).strip_prefix(start).unwrap().to_owned()
        };
        assert!(diff.contains("\n-line 7\n+line seven\n"), "{diff}");
        assert!(
            diff.contains("b/code") && !diff.contains("line 100"),
            "{diff}"
        );
    }
}

#[test]
fn a_third_attempt_does_not_repeat_a_failed_edit_of_a_long_file() {
    for hints in [true, false] {
        let mut p = Project::new();
        let long: String = (0..900).map(|n| format!("line {n}\n")).collect();
        p.write("long", &long);
        for list in ["files", "writable"] {
            p.mission[list] = json!(["code", "long"]);
        }
        for resource in ["reader", "writer"] {
            p.pool["resources"][resource]["context_bytes"] = json!(65536);
        }
        p.mission["attempts"] = json!(3);
        p.mission["budget"] = json!(6);
        p.pool["groups"]["machine"]["limit"] = json!(6);
        // This worker proposes the first edit that it was not told has failed.
        let pick = r#"next(x for x in ["first", "second", "fixed"] if x not in req["feedback"])"#;
        let mut worker = WORKER
            .replace(
                r#"    hints = feedback.get("hints", [])"#,
                r#"    hints = feedback.get("hints", [])
    edits["long"] = req["files"]["long"].replace("line 7\n", "line seven\n")"#,
            )
            .replace(r#""intermediate""#, pick);
        if !hints {
            p.mission.as_object_mut().unwrap().remove("verify_hints");
            worker = worker
                .replace(
                    r#"json.loads(req["feedback"])"#,
                    r#"dict(hints=["Guard empty ranges."])"#,
                )
                .replace(r#""unassisted""#, r#""first""#)
                .replace(
                    r#"edits["code"] = "fixed""#,
                    &format!(r#"edits["code"] = {pick}"#),
                );
        }
        p.write("worker.py", &worker);
        assert_eq!(p.call(RUN, 0)["status"], "verified");
        assert_eq!(p.read("checks"), "original\nfirst\nsecond\nfixed\n");
        p.charges(6);
    }
}

#[test]
fn an_earlier_long_failure_names_the_files_it_changed() {
    let mut p = Project::new();
    p.write("first.txt", "original");
    p.write("second.txt", "original");
    for list in ["files", "writable"] {
        p.mission[list] = json!(["first.txt", "second.txt"]);
    }
    for resource in ["reader", "writer"] {
        p.pool["resources"][resource]["context_bytes"] = json!(65536);
    }
    p.mission["attempts"] = json!(3);
    p.mission["budget"] = json!(6);
    p.pool["groups"]["machine"]["limit"] = json!(6);
    p.write("verify.py", &VERIFY.replace("code", "first.txt"));
    let worker = WORKER.replace(
        r#"edits["code"] = "intermediate""#,
        r#"if feedback["stage"] == "baseline":
            edits["first.txt"] = "a" * 8000
            edits["second.txt"] = req["files"]["second.txt"]
        elif "first.txt" in feedback["previous_edits_omitted"]:
            edits["second.txt"] = "b" * 8000
        else:
            edits["first.txt"] = "fixed""#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(6);
    let requests = p.requests();
    let writer = &requests[5];
    assert_eq!(writer["role"], "writer");
    let feedback = writer["feedback"].as_str().unwrap();
    let third = parse(feedback);
    assert_eq!(third["previous_edits_omitted"], json!(["second.txt"]));
    assert_eq!(
        third["earlier_edits"],
        json!([{"earlier_failed_files":["first.txt"]}])
    );
    assert!(!feedback.contains(&"a".repeat(8000)));
    let heard = heard(writer);
    assert_eq!(heard["rejected_files"], json!(["second.txt"]), "{heard}");
    assert_eq!(heard["earlier_rejected_edits"], third["earlier_edits"]);
    assert!(feedback.len() <= 4096);
}

/// It works in a copy of the project, so nothing of this takes room in its context.
#[test]
fn an_agent_that_opens_the_files_itself_gets_all_of_the_attempts_before() {
    for own in [true, false] {
        let mut p = Project::new();
        p.mission["attempts"] = json!(3);
        p.mission["budget"] = json!(6);
        p.pool["groups"]["machine"]["limit"] = json!(6);
        if own {
            let command = p.pool["resources"]["writer"]["command"].as_array_mut();
            command.unwrap().extend([json!("--project"), json!(".")]);
        }
        let worker = WORKER.replace(
            r#""intermediate""#,
            r#"{2: "x" * 50000, 4: "y" * 60000, 6: "fixed"}[len((root / "requests").read_text().splitlines())]"#,
        );
        p.write("worker.py", &worker);
        assert_eq!(p.call(RUN, 0)["status"], "verified");
        let requests = p.requests();
        for (n, request) in requests.iter().enumerate() {
            let first = json!({"code":"x".repeat(50_000)});
            let second = json!({"code":"y".repeat(60_000)});
            let before = match n {
                3 if own => json!([first]),
                5 if own => json!([first, second]),
                _ => Value::Null,
            };
            assert!(request["attempts"] == before, "{n}");
            let words = request["feedback"].as_str().unwrap();
            let named = words.contains("previous_edits_omitted");
            assert_eq!(named, !own && matches!(n, 3 | 5), "{words}");
        }
    }
}

#[test]
fn a_tight_context_drops_previous_edits_without_hints_too() {
    let mut p = Project::new();
    p.mission.as_object_mut().unwrap().remove("verify_hints");
    p.pool["resources"]["writer"]["context_bytes"] = json!(900);
    let worker = WORKER
        .replace(
            r#"json.loads(req["feedback"])"#,
            r#"dict(hints=["Guard empty ranges."])"#,
        )
        .replace(r#""unassisted""#, r#""x" * 1000"#);
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(4);
    assert_eq!(
        p.requests()[3]["feedback"],
        "Previous proposal failed. Try a different approach."
    );
}

#[test]
fn a_list_of_edited_files_that_is_too_long_is_left_out_instead_of_cut() {
    let mut p = Project::new();
    p.mission.as_object_mut().unwrap().remove("verify_hints");
    let mut names = vec!["code".to_string()];
    for i in 0..24 {
        let name = format!("{i:0200}");
        p.write(&name, "original");
        names.push(name);
    }
    p.mission["files"] = json!(names);
    p.mission["writable"] = json!(names);
    for resource in ["reader", "writer"] {
        p.pool["resources"][resource]["context_bytes"] = json!(65536);
    }
    let worker = WORKER
        .replace(
            r#"json.loads(req["feedback"])"#,
            r#"dict(hints=["Guard empty ranges."])"#,
        )
        .replace(
            r#"edits["code"] = "unassisted""#,
            r#"edits = dict.fromkeys(req["writable"], "x")"#,
        );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(4);
    assert_eq!(
        p.requests()[3]["feedback"],
        "Previous proposal failed. Try a different edit. Previous edits were too long to include."
    );
}

#[test]
fn long_previous_edits_are_named_beside_the_hints() {
    let p = Project::new();
    let worker = WORKER.replace(
        r#""intermediate""#,
        r#""x" * 5000 if feedback["stage"] == "baseline" else "fixed""#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(4);
    let requests = p.requests();
    let mut expected = json!({"version":1,"stage":"retry","hints":["Handle zero."]});
    assert_eq!(parse(requests[2]["feedback"].as_str().unwrap()), expected);
    expected["previous_edits_omitted"] = json!(["code"]);
    assert_eq!(parse(requests[3]["feedback"].as_str().unwrap()), expected);
}

#[test]
fn a_third_attempt_does_not_repeat_the_first_failed_edit() {
    let mut p = Project::new();
    p.mission["attempts"] = json!(3);
    p.mission["budget"] = json!(6);
    p.pool["groups"]["machine"]["limit"] = json!(6);
    // This worker proposes the first edit that it was not told has failed.
    let worker = WORKER.replace(
        r#""intermediate""#,
        r#"next(x for x in ["first", "second", "fixed"] if x not in req["feedback"])"#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    // Every edit is checked once.
    assert_eq!(p.read("checks"), "original\nfirst\nsecond\nfixed\n");
    p.charges(6);
    let requests = p.requests();
    let second = parse(requests[3]["feedback"].as_str().unwrap());
    assert!(second.get("earlier_edits").is_none());
    let reader = parse(requests[4]["feedback"].as_str().unwrap());
    assert!(reader.get("earlier_edits").is_none());
    let third = parse(requests[5]["feedback"].as_str().unwrap());
    assert_eq!(third["previous_edits"], json!({"code":"second"}));
    assert_eq!(third["earlier_edits"], json!([{"code":"first"}]));
    let heard = heard(&requests[5]);
    assert_eq!(heard["rejected_edits"], json!({"code":"second"}), "{heard}");
    assert_eq!(heard["earlier_rejected_edits"], json!([{"code":"first"}]));
}

#[test]
fn a_third_attempt_without_hints_does_not_repeat_the_first_failed_edit() {
    let mut p = Project::new();
    p.mission.as_object_mut().unwrap().remove("verify_hints");
    p.mission["attempts"] = json!(3);
    p.mission["budget"] = json!(6);
    p.pool["groups"]["machine"]["limit"] = json!(6);
    // This worker proposes the first edit that it was not told has failed.
    let worker = WORKER
        .replace(
            r#"json.loads(req["feedback"])"#,
            r#"dict(hints=["Guard empty ranges."])"#,
        )
        .replace(r#""unassisted""#, r#""first""#)
        .replace(
            r#"edits["code"] = "fixed""#,
            r#"edits["code"] = next(x for x in ["first", "second", "fixed"] if x not in req["feedback"])"#,
        );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    // Every edit is checked once.
    assert_eq!(p.read("checks"), "original\nfirst\nsecond\nfixed\n");
    p.charges(6);
    let requests = p.requests();
    assert_eq!(
        requests[3]["feedback"],
        r#"Previous proposal failed. Try a different edit. Previous edits: {"code":"first"}"#
    );
    assert_eq!(
        requests[4]["feedback"],
        "Previous proposal failed. Try a different approach."
    );
    assert_eq!(
        requests[5]["feedback"],
        r#"Previous proposal failed. Try a different edit. Previous edits: {"code":"second"} Earlier edits that also failed: [{"code":"first"}]"#
    );
}

#[test]
fn an_oversized_earlier_edit_does_not_hide_smaller_older_ones() {
    let mut p = Project::new();
    p.mission["attempts"] = json!(4);
    p.mission["budget"] = json!(8);
    p.pool["groups"]["machine"]["limit"] = json!(8);
    let worker = WORKER.replace(
        r#""intermediate""#,
        r#""first" if feedback["stage"] == "baseline" else ("third" if "previous_edits_omitted" in feedback else ("x" * 5000 if "third" not in req["feedback"] else ("fixed" if "first" in req["feedback"] else "first")))"#,
    );
    p.write("worker.py", &worker);
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(8);
    let fourth = parse(p.requests()[7]["feedback"].as_str().unwrap());
    assert_eq!(fourth["previous_edits"], json!({"code":"third"}));
    assert_eq!(
        fourth["earlier_edits"],
        json!([{"earlier_failed_files":["code"]}, {"code":"first"}])
    );
}

#[test]
fn infrastructure_failure_rechecks_only_the_saved_candidate() {
    let p = Project::new();
    p.write("fault", "");
    p.output(RUN, 2);
    p.charges(2);
    assert_eq!(p.hints(), [1]);
    fs::remove_file(p.dir.path().join("fault")).unwrap();
    assert_eq!(p.call(RESUME, 0)["status"], "verified");
    assert_eq!(
        p.read("checks"),
        "original\nintermediate\nintermediate\nfixed\n"
    );
    p.charges(4);
}

#[test]
fn a_saved_edit_outside_the_writable_files_stops_the_resume() {
    let p = Project::new();
    p.write("fault", "");
    p.output(RUN, 2);
    p.charges(2);
    fs::remove_file(p.dir.path().join("fault")).unwrap();
    let path = ".spool/runs/repair/record.json";
    let mut record = parse(&p.read(path));
    let edits = &mut record["replies"]["1-writer-writer"]["edits"];
    assert_eq!(*edits, json!({"code":"intermediate"}));
    edits["unlisted"] = json!("text of another file");
    p.write(path, &record.to_string());
    p.output(RESUME, 2);
    // No other worker was asked, so none saw the text.
    p.charges(2);
    assert!(!p.read("requests").contains("unlisted"));
}

#[test]
fn a_saved_reader_reply_with_an_edit_stops_the_resume() {
    let p = Project::new();
    p.write("fault", "");
    p.output(RUN, 2);
    p.charges(2);
    fs::remove_file(p.dir.path().join("fault")).unwrap();
    let path = ".spool/runs/repair/record.json";
    let mut record = parse(&p.read(path));
    let reply = &mut record["replies"]["1-reader-reader"];
    assert_eq!(reply["brief"], "reviewed");
    reply["edits"] = json!({"code":"from a reader"});
    p.write(path, &record.to_string());
    p.output(RESUME, 2);
    p.charges(2);
}

#[test]
fn a_saved_writer_reply_without_edits_stops_the_resume() {
    let p = Project::new();
    p.write("fault", "");
    p.output(RUN, 2);
    p.charges(2);
    fs::remove_file(p.dir.path().join("fault")).unwrap();
    let path = ".spool/runs/repair/record.json";
    let mut record = parse(&p.read(path));
    let edits = &mut record["replies"]["1-writer-writer"]["edits"];
    assert_eq!(*edits, json!({"code":"intermediate"}));
    *edits = json!({});
    p.write(path, &record.to_string());
    p.output(RESUME, 2);
    p.charges(2);
}

#[test]
fn repeated_writable_paths_take_room_only_once() {
    let mut p = Project::new();
    p.write("z", "original");
    p.write("notes", "λ\n\"read only\"");
    p.mission["files"] = json!(["code", "z", "notes"]);
    p.mission["writable"] = json!(["z", "code"].repeat(32));
    p.write("baseline", r#"{"version":1,"failed":["empty-range"]}"#);
    let feedback = json!({"version":1,"stage":"baseline","hints":["Guard empty ranges."]});
    let writer = json!({
        "version":1,"role":"writer","goal":"Repair","timeout_ms":5000,
        "files":{"code":"original","z":"original","notes":"λ\n\"read only\""},
        "writable":["z","code"],"briefs":["reviewed"],"feedback":feedback.to_string()
    });
    p.pool["resources"]["writer"]["context_bytes"] = json!(writer.to_string().len());
    assert_eq!(p.call(RUN, 0)["status"], "verified");
    p.charges(2);
    let requests = p.requests();
    assert_eq!(requests[0]["writable"], json!([]));
    assert_eq!(requests[0]["files"], writer["files"]);
    assert_eq!(requests[1], writer);
}

#[test]
fn actual_hint_envelope_must_fit_before_dispatch() {
    for resource in ["reader", "writer"] {
        let mut p = Project::new();
        p.pool["resources"][resource]["context_bytes"] = json!(140);
        p.call(&["plan", "m.json"], 0);
        p.output(RUN, 2);
        assert_eq!(p.hints(), [1]);
        assert!(!p.dir.path().join("requests").exists());
        assert!(!p.dir.path().join(".spool/capacity.json").exists());
    }
}

#[test]
fn tight_writer_context_drops_optional_edits_but_keeps_complete_hints() {
    // The retry with edits is 237 bytes before the brief and 247 after.
    // Exercise both the initial estimate and the final handoff check.
    for limit in [220, 242] {
        let mut p = Project::new();
        p.pool["resources"]["writer"]["context_bytes"] = json!(limit);
        assert_eq!(p.call(RUN, 0)["status"], "verified");
        p.charges(4);
        let writer = &p.requests()[3];
        let feedback = parse(writer["feedback"].as_str().unwrap());
        assert_eq!(feedback["hints"], json!(["Guard empty ranges."]));
        assert!(feedback.get("previous_edits").is_none());
        assert_eq!(writer["briefs"], json!(["reviewed"]));
    }
}

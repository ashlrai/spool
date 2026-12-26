//! Exercise the same CLI as the desktop, with disposable offline accounts.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[cfg(unix)]
mod support;

const CASES: &str = "examples/community/cases.json";
const SEEDS: &str = include_str!("../examples/community/cases.json");

fn run(root: &Path, args: &[&str], expected: i32) -> std::process::Output {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(expected), "{args:?} {out:?}");
    if expected == 2 {
        assert!(out.stdout.is_empty(), "partial export {args:?}");
    }
    out
}

fn invoke(root: &Path, args: &[&str], expected: i32) -> Vec<u8> {
    run(root, args, expected).stdout
}

fn refusal(root: &Path, args: &[&str]) -> String {
    let stderr = String::from_utf8(run(root, args, 2).stderr).unwrap();
    assert!(!stderr.contains("PRIVATE") && !stderr.contains(root.to_string_lossy().as_ref()));
    let reply: Value = serde_json::from_str(&stderr).unwrap();
    reply["error"].as_str().unwrap().to_owned()
}

fn cli(root: &Path, args: &[&str]) -> Value {
    serde_json::from_slice(&invoke(root, args, 0)).unwrap()
}

/// A challenge that nobody has solved. There is one until every kind has ended.
fn open(root: &Path) -> String {
    let list = cli(root, &["community", "list"]);
    let mut rows = list["challenges"].as_array().unwrap().iter();
    let row = rows
        .find(|c| c["status"] == "open")
        .expect("no open challenge");
    row["id"].as_str().unwrap().to_owned()
}

#[test]
fn first_run_demo_retries_preserve_the_reviewed_case_and_hide_private_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("PRIVATE workspace")).unwrap();
    let path = "PRIVATE workspace/case.json";
    let demo = ["community", "demo", "--out", path];
    let record = cli(root, &demo);
    let original = fs::read(root.join(path)).unwrap();
    let retry = refusal(root, &demo);
    assert!(
        retry.contains("already exists")
            && retry.contains("new filename")
            && retry.contains("--out")
    );
    assert_eq!(
        refusal(root, &["community", "check", path, "--out", path]),
        retry
    );
    assert_eq!(fs::read(root.join(path)).unwrap(), original);
    assert_eq!(cli(root, &["community", "check", path]), record);
    let missing = refusal(
        root,
        &["community", "demo", "--out", "PRIVATE missing/case.json"],
    );
    assert!(missing.contains("--out") && missing.contains("directory"));
    assert!(!root.join("PRIVATE missing").exists());
    #[cfg(unix)]
    {
        let link = "PRIVATE workspace/link";
        std::os::unix::fs::symlink("missing", root.join(link)).unwrap();
        assert_eq!(refusal(root, &["community", "demo", "--out", link]), retry);
        assert!(root.join(link).is_symlink());
        assert!(!root.join("PRIVATE workspace/missing").exists());
    }
}

#[test]
fn first_run_empty_project_lists_supported_files_without_changing_the_team() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let prep = cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let pool = prep["pool"].as_str().unwrap();
    cli(root, &["--pool", pool, "team", "init"]);
    let revision = || cli(root, &["--pool", pool, "team", "status"])["revision"].clone();
    let initial = revision();
    let notes = "PRIVATE project";
    fs::create_dir(root.join(notes)).unwrap();
    fs::write(root.join(notes).join("README.md"), "PRIVATE_IGNORE").unwrap();
    fs::write(root.join(notes).join("SPOOL.md"), "  \n").unwrap();
    let msg = refusal(root, &["--pool", pool, "team", "project", notes]);
    assert!(msg.contains("nonempty") && msg.contains("team project"));
    for name in [
        "AGENTS.md",
        "CLAUDE.md",
        "GEMINI.md",
        "GROK.md",
        "SPOOL.md",
        "CONTRIBUTING.md",
    ] {
        assert!(msg.contains(name));
    }
    fs::write(root.join("empty.json"), r#"{"version":1}"#).unwrap();
    assert_eq!(
        refusal(root, &["--pool", pool, "team", "import", "empty.json"]),
        "empty or oversized import"
    );
    assert_eq!(revision(), initial);
}

#[test]
fn every_challenge_runs_offline_and_published_cases_replay() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    let list = cli(root, &["community", "list"]);
    let items = list["challenges"].as_array().unwrap();
    // Every kind has at least its three first sizes.
    assert!(items.len() >= 8 * 3);
    assert_eq!(list["more"], "spool community prompt ID");
    let mut covered = 0;
    for item in items {
        let id = item["id"].as_str().unwrap();
        assert!(item["title"].is_string() && item.get("prompt").is_none());
        let values = &seeds[id];
        if values.is_null() {
            assert_eq!(item["status"], "open");
        } else {
            assert_eq!(item["status"], "covered");
            covered += 1;
            fs::write(
                root.join("case.json"),
                json!({"version":1,"challenge":id,"values":values}).to_string(),
            )
            .unwrap();
            assert_eq!(
                cli(root, &["community", "check", "case.json"])["values"],
                *values
            );
            invoke(root, &["community", "check", "case.json", "--patch"], 2);
            invoke(root, &["community", "prepare", id, "work"], 2);
            assert!(!root.join("work").exists());
        }
        // Even an explicit --pool cannot make demo call another worker.
        let record = cli(root, &["--pool", "absent", "community", "demo", id]);
        assert_eq!(record["challenge"], id);
        assert_eq!(record["case_sha256"].as_str().unwrap().len(), 64);
        assert_ne!(record["evidence"]["before"], record["evidence"]["after"]);
        assert_eq!(record.as_object().unwrap().len(), 5);
    }
    assert_eq!(covered, seeds.as_object().unwrap().len());
    assert_eq!(list["covered"], covered);
    assert_eq!(list["open"], items.len() - covered);
    assert!(items.len() > covered, "nothing is left to solve");
    assert!(!root.join(".spool").exists());
}

#[test]
fn only_small_typed_data_can_be_replayed_and_claimed_evidence_is_recomputed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "alias-1"]);
    fs::write(root.join("input"), record.to_string()).unwrap();
    let check = ["community", "check", "input"];
    assert_eq!(cli(root, &check), record);
    for (key, bad) in [
        ("case_sha256", json!("forged")),
        (
            "evidence",
            json!({"before":[5,2],"after":[5,3],"change":"test","shared_units":[0,0]}),
        ),
        // The right claims, but as a list without their names.
        (
            "evidence",
            json!([
                record["evidence"]["change"],
                null,
                record["evidence"]["before"],
                record["evidence"]["after"],
                record["evidence"]["shared_units"]
            ]),
        ),
        ("challenge", json!("../alias-1")),
        ("verify", json!(["untrusted-program"])),
        ("version", json!(2)),
    ] {
        let mut changed = record.clone();
        changed[key] = bad;
        fs::write(root.join("input"), changed.to_string()).unwrap();
        invoke(root, &check, 2);
    }
    let mut unclaimed = record.clone();
    let object = unclaimed.as_object_mut().unwrap();
    object.remove("case_sha256");
    object.remove("evidence");
    fs::write(root.join("input"), unclaimed.to_string()).unwrap();
    assert_eq!(cli(root, &check), record);
    for key in ["case_sha256", "evidence"] {
        let mut claimed = unclaimed.clone();
        claimed[key] = json!(null);
        fs::write(root.join("input"), claimed.to_string()).unwrap();
        invoke(root, &check, 2);
    }
    for data in [
        r#"{"version":1,"challenge":"alias-1","values":[1,2,1,4],"case_sha256":null,"evidence":null}"#,
        r#"{"version":1,"challenge":"alias-1","values":[1,2,1,3]}"#,
        r#"{"version":1,"challenge":"alias-1","values":[1,2,1,4],"values":[1,2,1,4]}"#,
        r#"{"version":1,"challenge":"alias-1","values":[1.0,2,1,4]}"#,
        r#"{"version":1,"challenge":"alias-1","values":[true,2,1,4]}"#,
        r#"{"version":1,"challenge":"alias-1","values":[1,2,1,4,0]}"#,
        r#"{"version":1,"challenge":"alias-1","values":[1,2,1,256]}"#,
        r#"[1,"alias-1",[1,2,1,4]]"#,
    ] {
        fs::write(root.join("input"), data).unwrap();
        invoke(root, &check, 2);
    }
    fs::write(root.join("input"), format!("{record}{}", " ".repeat(4096))).unwrap();
    assert_eq!(
        refusal(root, &check),
        "case exceeds 4096 bytes. Remove extra whitespace and try again."
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("input"), root.join("linked")).unwrap();
        fs::write(root.join("input"), record.to_string()).unwrap();
        assert_eq!(
            refusal(root, &["community", "check", "linked"]),
            "expected a regular case file. Pass the file itself instead of a link or directory."
        );
        fs::hard_link(root.join("input"), root.join("PRIVATE hardlink")).unwrap();
        assert_eq!(
            refusal(root, &["community", "check", "PRIVATE hardlink"]),
            "case file has multiple hard links. Make a separate copy and check that copy."
        );
        fs::copy(root.join("PRIVATE hardlink"), root.join("copy.json")).unwrap();
        assert_eq!(cli(root, &["community", "check", "copy.json"]), record);
    }
}

#[test]
fn oversized_case_is_rejected_before_reading_contents() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("input"), vec![b' '; 4097]).unwrap();
    assert_eq!(
        refusal(tmp.path(), &["community", "check", "input"]),
        "case exceeds 4096 bytes. Remove extra whitespace and try again."
    );
    let source = include_str!("../src/community.rs");
    let inspect = source
        .split_once("fn inspect(file: &Path) -> Result<Self> {")
        .unwrap()
        .1
        .split_once("\n    fn diff(")
        .unwrap()
        .0;
    let (before_read, _) = inspect.split_once(".read_to_end(&mut input)").unwrap();
    assert_eq!(before_read.matches("meta.len() <= LIMIT").count(), 1);
}

#[test]
fn oversized_case_is_rejected_before_opening_it() {
    let source = include_str!("../src/community.rs");
    let inspect = source
        .split_once("fn inspect(file: &Path) -> Result<Self> {")
        .unwrap()
        .1
        .split_once("\n    fn diff(")
        .unwrap()
        .0;
    assert!(inspect.find("meta.len() <= LIMIT").unwrap() < inspect.find("fs::File::open").unwrap());
}

#[test]
fn empty_case_files_explain_how_to_fill_the_case() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for data in ["", "\u{feff} \t\r\n"] {
        fs::write(root.join("PRIVATE input"), data).unwrap();
        assert_eq!(
            refusal(root, &["community", "check", "PRIVATE input"]),
            "community case file is empty. Run `spool community list` to choose an ID, then `spool community prompt ID`; fill its JSON template, save it in the file, and retry."
        );
    }
}

#[test]
fn a_case_saved_with_a_byte_order_mark_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "alias-1"]);
    fs::write(root.join("input"), format!("\u{feff}{record}\r\n")).unwrap();
    assert_eq!(cli(root, &["community", "check", "input"]), record);
}

#[test]
fn incomplete_case_claims_explain_which_fields_belong_together() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "alias-1"]);
    for key in ["case_sha256", "evidence"] {
        let mut case = record.clone();
        case.as_object_mut().unwrap().remove(key).unwrap();
        fs::write(root.join("input"), case.to_string()).unwrap();
        assert_eq!(
            refusal(root, &["community", "check", "input"]),
            "provide both case_sha256 and evidence or omit both"
        );
    }
}

#[test]
fn evidence_errors_do_not_repeat_private_field_names() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut record = cli(root, &["community", "demo", "alias-1"]);
    record["evidence"]["PRIVATE field"] = json!(1);
    fs::write(root.join("input"), record.to_string()).unwrap();
    refusal(root, &["community", "check", "input"]);
    let source = include_str!("../src/community/cases.rs");
    let reader = source
        .split_once("Evidence::deserialize(MapAccessDeserializer::new(map))")
        .unwrap()
        .1
        .split_once("from.deserialize_map(Object)")
        .unwrap()
        .0;
    assert!(reader.contains(".map_err(|_|"), "{reader}");
}

#[test]
fn a_null_claim_in_the_evidence_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let check = ["community", "check", "input"];
    for (id, claim) in [("checks-2", "shared_units"), ("pause-1", "shared_units")] {
        let mut record = cli(root, &["community", "demo", id]);
        assert!(record["evidence"].get(claim).is_none());
        fs::write(root.join("input"), record.to_string()).unwrap();
        assert_eq!(cli(root, &check), record);
        record["evidence"][claim] = Value::Null;
        fs::write(root.join("input"), record.to_string()).unwrap();
        invoke(root, &check, 2);
    }
}

#[test]
fn hourly_evidence_names_the_calls_of_each_writer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "alias-1"]);
    assert_eq!(
        record["evidence"]["counts"],
        json!(["Calls of A", "Calls of B"])
    );
}

#[test]
fn export_builds_no_candidate_filenames() {
    let source = include_str!("../src/community.rs");
    let export = source
        .split_once("fn export(")
        .unwrap()
        .1
        .split_once("\nfn verify(")
        .unwrap()
        .0;
    let names = export.matches("filename(").count();
    assert_eq!(names, 0, "formatted candidate filenames during export");
}

#[test]
fn offline_queue_to_replayable_one_line_git_patch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = &open(root);
    let start = [
        "community",
        "prepare",
        id,
        "private workspace",
        "--budget",
        "1",
    ];
    let prepared = cli(root, &start);
    assert_eq!(prepared["offline"], true);
    assert_eq!(prepared["budget"], 1);
    assert_eq!(prepared["resources"], json!(["search"]));
    invoke(root, &start, 2);
    let pool = prepared["pool"].as_str().unwrap();
    let mission = prepared["mission"].as_str().unwrap();
    let job = prepared["job"].as_str().unwrap();
    assert!(!root.join("private workspace/.spool").exists());
    let inspection = cli(root, &["--pool", pool, "queue", "inspect", mission]);
    let submit = [
        "--pool",
        pool,
        "queue",
        "add",
        mission,
        "--id",
        job,
        "--expect-input",
        inspection["input_sha256"].as_str().unwrap(),
        "--expect-definition",
        inspection["definition_sha256"].as_str().unwrap(),
        "--expect-pool",
        inspection["pool_sha256"].as_str().unwrap(),
    ];
    assert_eq!(cli(root, &submit)["accepted"], true);
    assert_eq!(cli(root, &submit)["duplicate"], true);
    let export = ["--pool", pool, "community", "export", job];
    invoke(root, &export, 2);
    let work = ["--pool", pool, "queue", "work", "--live", "--learn"];
    assert_eq!(cli(root, &work)["units"], 1);
    assert_eq!(cli(root, &work)["finished"], 0);
    let record = cli(root, &export);
    assert_eq!(record, cli(root, &["community", "demo", id]));
    assert!(!record.to_string().contains("private"));
    fs::write(root.join("case.json"), record.to_string()).unwrap();
    let diff = invoke(
        root,
        &["--pool", pool, "community", "export", job, "--patch"],
        0,
    );
    assert_eq!(
        invoke(root, &["community", "check", "case.json", "--patch"], 0),
        diff
    );
    assert!(!String::from_utf8_lossy(&diff).contains("private"));
    fs::create_dir_all(root.join("examples/community")).unwrap();
    fs::write(root.join(CASES), SEEDS.replace("\r\n", "\n")).unwrap();
    let text = String::from_utf8(diff.clone()).unwrap();
    let changed = text.lines().skip_while(|l| !l.starts_with("@@"));
    let changed: Vec<_> = changed.filter(|l| l.starts_with(['+', '-'])).collect();
    assert_eq!(changed.len(), 1, "{text}");
    assert!(changed[0].starts_with(&format!("+  \"{id}\": [")), "{text}");
    fs::write(root.join("case.patch"), diff).unwrap();
    let applied = Command::new("git")
        .args([
            "-c",
            "core.autocrlf=false",
            "apply",
            "--no-index",
            "case.patch",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(applied.status.success(), "{applied:?}");
    let mut expected: Value = serde_json::from_str(SEEDS).unwrap();
    expected[id] = record["values"].clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(root.join(CASES)).unwrap()).unwrap(),
        expected
    );
    // A valid-looking replacement outside the original receipt is not exportable.
    let file = root.join(format!(
        "private workspace/.spool/runs/q-{job}/candidate/case-{id}.json"
    ));
    fs::write(file, "[]").unwrap();
    invoke(root, &export, 2);
}

#[test]
fn user_selected_workers_can_hand_off_and_leave_no_account_data_in_a_case() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = &open(root);
    // A local test double for a clean quota stop. The backup is the same
    // real compiled search worker used by demo. No provider is contacted.
    let python = if cfg!(windows) { "python" } else { "python3" };
    let stop = r#"import json,sys
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1,state="available",evidence="worker_ready")))
    sys.exit(0)
r = json.load(sys.stdin)
if len(r["files"])!=1 or list(r["files"].values())!=["[]\n"]:
    sys.exit(2)
print(json.dumps(dict(version=1,status="quota_paused")))
sys.exit(75)"#;
    let pool = json!({
        "version":1,"default":"primary",
        "groups":{
            "priv-a":{"slots":1,"limit":2,"billing":"subscription","expires_at":4102444800_u64},
            "priv-b":{"slots":1,"limit":2,"billing":"local"}
        },
        "resources":{
            "priv-first":{"group":"priv-a","command":[python,"-I","-S","-c",stop],"probe":true,"units":1,"context_bytes":8192},
            "priv-other":{"group":"priv-b","command":[env!("CARGO_BIN_EXE_spool"),"community","search",id],"probe":true,"units":1,"context_bytes":8192}
        },
        "actions":{"primary":{"writer":"priv-first"},"alternate":{"writer":"priv-other"}}
    });
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    for bad in ["priv-first,priv-first", "missing", ""] {
        invoke(
            root,
            &["community", "prepare", id, "work", "--resource", bad],
            2,
        );
        assert!(!root.join("work").exists());
    }
    let prepared = cli(
        root,
        &[
            "community",
            "prepare",
            id,
            "work",
            "--resource",
            "priv-first,priv-other",
            "--budget",
            "2",
        ],
    );
    assert_eq!(prepared["offline"], false);
    assert!(!root.join("work/pool.json").exists());
    assert!(!root.join(".spool").exists());
    let job = "priv-contribution";
    cli(root, &["queue", "add", "work/mission.json", "--id", job]);
    cli(root, &["queue", "work", "--all-in", "--live"]);
    let report = cli(root, &["queue", "status", "--all"]);
    let job_report = &report["jobs"][0];
    assert_eq!(job_report["status"], "verified", "{report}");
    assert_eq!(job_report["handoffs"], 1, "{report}");
    assert_eq!(job_report["units"], 2);
    assert_eq!(job_report["writer"], "priv-other");
    assert_eq!(cli(root, &["usage"])["pending"], json!({}));
    let case = cli(root, &["community", "export", job]);
    assert!(!case.to_string().contains("priv-"));
    assert_eq!(case, cli(root, &["community", "demo", id]));
}

#[test]
fn one_direct_mission_leaves_an_unrelated_queue_job_alone_and_never_overwrites_an_export() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = &open(root);
    let prepared = cli(
        root,
        &["community", "prepare", id, "private", "--budget", "1"],
    );
    let pool = prepared["pool"].as_str().unwrap();
    let mission = prepared["mission"].as_str().unwrap();
    cli(
        root,
        &["--pool", pool, "queue", "add", mission, "--id", "other"],
    );
    let run = cli(
        root,
        &["--pool", pool, "run", mission, "--id", "once", "--live"],
    );
    assert_eq!(run["status"], "verified");
    assert_eq!(
        cli(root, &["--pool", pool, "queue", "status", "other"])["status"],
        "queued"
    );
    let export = [
        "--pool",
        pool,
        "community",
        "export",
        "once",
        "--mission",
        mission,
        "--out",
        "mine.json",
    ];
    let result = cli(root, &export);
    assert_eq!(cli(root, &["community", "check", "mine.json"]), result);
    assert_eq!(
        cli(root, &["community", "demo", id, "--out", "again.json"]),
        result
    );
    assert_eq!(
        fs::read(root.join("mine.json")).unwrap(),
        fs::read(root.join("again.json")).unwrap()
    );
    let save = [
        "community",
        "check",
        "mine.json",
        "--patch",
        "--out",
        "change.patch",
    ];
    assert_eq!(cli(root, &save), result);
    assert_eq!(
        fs::read(root.join("change.patch")).unwrap(),
        invoke(root, &["community", "check", "mine.json", "--patch"], 0)
    );
    fs::write(root.join("change.patch"), "reviewed\n").unwrap();
    invoke(root, &save, 2);
    assert_eq!(
        fs::read_to_string(root.join("change.patch")).unwrap(),
        "reviewed\n"
    );
    invoke(root, &export, 2);
    fs::write(root.join(format!("private/case-{id}.json")), "[1,2,3,4]\n").unwrap();
    invoke(
        root,
        &[
            "--pool",
            pool,
            "community",
            "export",
            "once",
            "--mission",
            mission,
        ],
        2,
    );
}

#[test]
fn printable_prompts_contain_only_the_public_case_and_replay_without_a_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let listing = cli(root, &["community", "list", "--all"]);
    let table = String::from_utf8(invoke(root, &["community", "list", "--table"], 0)).unwrap();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    for (id, before, after, units) in [
        ("alias-2", [2, 1], [2, 2], [7, 10]),
        ("grant-3", [1, 4], [2, 1], [14, 14]),
    ] {
        let row = listing["challenges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap();
        assert!(table.contains(id));
        assert_eq!(row["status"], "covered");
        let raw = invoke(root, &["--pool", "unused", "community", "prompt", id], 0);
        let prompt = String::from_utf8(raw).unwrap();
        assert_eq!(prompt.trim(), row["prompt"].as_str().unwrap());
        assert!(!prompt.contains("unused"));
        let mut reply: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
        assert_eq!(
            reply,
            json!({"version":1,"challenge":id,"values":[null,null,null,null]})
        );
        reply["values"] = seeds[id].clone();
        fs::write(root.join("reply.json"), reply.to_string()).unwrap();
        let record = cli(root, &["community", "check", "reply.json"]);
        assert_eq!(record["evidence"]["before"], json!(before));
        assert_eq!(record["evidence"]["after"], json!(after));
        assert_eq!(record["evidence"]["shared_units"], json!(units));
    }
    invoke(root, &["community", "prompt", "unknown"], 2);
}

#[cfg(unix)]
#[test]
fn verification_stops_reading_an_oversized_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::write(&fixture, vec![b' '; 4096]).unwrap();
    let out = Command::new(&verify[0])
        .current_dir(&work)
        .args(&verify[1..])
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["status"], "failed", "{out:?}");
    fs::remove_file(&fixture).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&fixture)
            .status()
            .unwrap()
            .success()
    );
    let args: Vec<&str> = verify[1..].iter().map(String::as_str).collect();
    assert_eq!(refusal(&work, &args), "expected a regular case file");
}

#[test]
fn weekly_challenge_titles_count_calls_for_b() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let list = cli(root, &["community", "list"]);
    let rows = list["challenges"].as_array().unwrap();
    let row = rows.iter().find(|c| c["id"] == "weekly-1").unwrap();
    assert_eq!(row["title"], "Weekly plan · B gets 1");
}

#[test]
fn weekly_prompts_state_that_the_hourly_budget_covers_a_call_of_b() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "weekly-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("half of s rounded up, but at least b."),
        "{prompt}"
    );
}

#[test]
fn size_one_prompts_use_singular_units() {
    let tmp = tempfile::tempdir().unwrap();
    for (id, phrase) in [
        ("alias-1", "exactly 1 call from c."),
        ("tie-1", "lose exactly 1 call in"),
        ("weekly-1", "gets exactly 1 call from"),
        ("pause-1", "exactly 1 minute after"),
        ("turn-1", "exactly 1 minute longer"),
    ] {
        let raw = invoke(tmp.path(), &["community", "prompt", id], 0);
        let prompt = String::from_utf8(raw).unwrap();
        assert!(prompt.contains(phrase), "{id}: {prompt}");
    }
}

#[test]
fn covered_challenges_allow_offline_practice_but_never_generate_a_duplicate_patch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(
        root,
        &[
            "community",
            "prepare",
            "alias-2",
            "run",
            "--practice",
            "--resource",
            "search",
        ],
        2,
    );
    assert!(!root.join("run").exists());
    let task = cli(
        root,
        &[
            "--pool",
            "unused",
            "community",
            "prepare",
            "alias-2",
            "run",
            "--practice",
        ],
    );
    assert_eq!(task["offline"], true);
    assert_eq!(task["practice"], true);
    assert_eq!(task["resources"], json!(["search"]));
    let pool = task["pool"].as_str().unwrap();
    let job = task["job"].as_str().unwrap();
    cli(
        root,
        &[
            "--pool",
            pool,
            "queue",
            "add",
            "run/mission.json",
            "--id",
            job,
        ],
    );
    assert_eq!(
        cli(root, &["--pool", pool, "queue", "work", "--live"])["units"],
        1
    );
    let export = cli(root, &["--pool", pool, "community", "export", job]);
    assert_eq!(export["challenge"], "alias-2");
    invoke(
        root,
        &["--pool", pool, "community", "export", job, "--patch"],
        2,
    );
}

#[test]
fn covered_challenge_points_to_the_list_of_open_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    let case = json!({"version":1,"challenge":"alias-2","values":seeds["alias-2"]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let prepare = ["community", "prepare", "alias-2", "work"];
    let check = ["community", "check", "case.json", "--patch"];
    for args in [&prepare[..], &check[..]] {
        assert_eq!(
            refusal(root, args),
            "challenge is already covered in this build. Run `spool community list` to find an open one."
        );
    }
    assert!(!root.join("work").exists());
}

#[test]
fn a_size_that_is_not_open_yet_can_be_checked_but_not_published() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let offered = cli(root, &["community", "list"])["challenges"].to_string();
    // Every size opens one day. These are the last of their kinds.
    let last = [("alias-32", [1, 2, 32, 35]), ("pause-150", [5, 2, 75, 6])];
    let locked = last.iter().find(|(id, _)| !offered.contains(id));
    let Some((id, values)) = locked else { return };
    let case = json!({"version":1,"challenge":id,"values":values});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let check = ["community", "check", "case.json", "--patch"];
    assert!(cli(root, &check[..3])["evidence"]["after"].is_array());
    let prepare = ["community", "prepare", id, "work", "--practice"];
    for args in [&check[..], &prepare[..4], &prepare[..]] {
        assert_eq!(
            refusal(root, args),
            "challenge opens when the smaller sizes are covered. Run `spool community list` to find an open one."
        );
    }
    assert!(!root.join("work").exists());
    // And one beyond the last size is no challenge at all.
    invoke(root, &["community", "prompt", "alias-33"], 2);
}

#[test]
fn shared_hourly_budget_can_bind_before_the_writers_personal_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let check = ["community", "check", "input.json"];
    for (values, code) in [([8, 1, 17, 20], 0), ([3, 1, 6, 10], 2)] {
        let case = json!({"version":1,"challenge":"weekly-2","values":values});
        fs::write(root.join("input.json"), case.to_string()).unwrap();
        let data = invoke(root, &check, code);
        if code == 0 {
            let record: Value = serde_json::from_slice(&data).unwrap();
            assert_eq!(record["evidence"]["before"], json!([1, 2]));
            assert_eq!(record["evidence"]["after"], json!([1, 3]));
        }
    }
}

#[test]
fn unknown_challenge_points_to_the_list_of_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"PRIVATE","values":[1,2,1,4]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let prompt = ["community", "prompt", "PRIVATE"];
    let demo = ["community", "demo", "PRIVATE"];
    let prepare = ["community", "prepare", "PRIVATE", "work"];
    let check = ["community", "check", "case.json"];
    for args in [&prompt[..], &demo[..], &prepare[..], &check[..]] {
        assert_eq!(
            refusal(root, args),
            "unknown community challenge. Run `spool community list` to see the IDs."
        );
    }
    assert!(!root.join("work").exists());
}

#[cfg(unix)]
#[test]
fn prepare_keeps_the_mission_directory_private() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = Command::new("sh")
        .current_dir(root)
        .args([
            "-c",
            "umask 022; exec \"$@\"",
            "sh",
            env!("CARGO_BIN_EXE_spool"),
        ])
        .args(["community", "prepare", "alias-1", "work", "--practice"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let mode = fs::metadata(root.join("work"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn prepare_below_a_regular_file_explains_the_parent_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("PRIVATE notes"), "keep\n").unwrap();
    let prepare = [
        "community",
        "prepare",
        "alias-1",
        "PRIVATE notes/work",
        "--practice",
    ];
    assert_eq!(
        refusal(root, &prepare),
        "cannot create the parent directory. Choose another path for the challenge."
    );
    assert_eq!(
        fs::read_to_string(root.join("PRIVATE notes")).unwrap(),
        "keep\n"
    );
}

#[test]
fn missing_case_file_reports_a_clear_error_without_leaking_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    assert_eq!(
        refusal(root, &["community", "check", "PRIVATE missing.json"]),
        "community case file not found"
    );
}

#[cfg(unix)]
#[test]
fn demo_without_a_temporary_directory_hides_its_private_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("TMPDIR", root.join("PRIVATE missing"))
        .args(["community", "demo", "alias-1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(
        reply["error"],
        "could not create a temporary directory for the demo"
    );
}

#[cfg(unix)]
#[test]
fn unreadable_case_file_reports_a_clear_error() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("PRIVATE unreadable.json");
    fs::write(&path, "{}").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    support::like_anyone(&mut command);
    let out = command
        .current_dir(root)
        .args(["community", "check", "PRIVATE unreadable.json"])
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(reply["error"], "could not read community case file");
}

#[cfg(unix)]
#[test]
fn demo_with_missing_output_directory_skips_the_offline_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("TMPDIR", root.join("PRIVATE missing tmp"))
        .args([
            "community",
            "demo",
            "alias-1",
            "--out",
            "PRIVATE missing/case.json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    let msg = reply["error"].as_str().unwrap();
    assert!(msg.contains("--out") && msg.contains("directory"), "{msg}");
}

#[test]
fn verification_checks_answer_size_before_opening_it() {
    let source = include_str!("../src/community.rs");
    let verify = source
        .split_once("fn verify(c: Challenge, expected: &str) -> Result<Value> {")
        .unwrap()
        .1
        .split_once("\nfn search(")
        .unwrap()
        .0;
    assert!(verify.find("meta.len() > 128").unwrap() < verify.find("fs::File::open").unwrap());
}

#[cfg(unix)]
#[test]
fn verification_explains_an_unreadable_answer() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&work, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o000)).unwrap();
    let mut command = Command::new(&verify[0]);
    support::like_anyone(&mut command);
    let out = command
        .current_dir(&work)
        .args(&verify[1..])
        .output()
        .unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(reply["error"], "could not read community answer");
}

#[test]
fn verification_explains_metadata_errors() {
    let source = include_str!("../src/community.rs");
    let verify = source
        .split_once("fn verify(c: Challenge, expected: &str) -> Result<Value> {")
        .unwrap()
        .1
        .split_once("\nfn search(")
        .unwrap()
        .0;
    assert!(verify.contains("Err(_) => bail!(\"could not inspect community answer\")"));
}

#[test]
fn verification_reports_a_missing_answer_as_failed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    fs::remove_file(work.join("case-alias-1.json")).unwrap();
    let out = Command::new(&verify[0])
        .current_dir(&work)
        .args(&verify[1..])
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["status"], "failed", "{out:?}");
}

#[cfg(unix)]
#[test]
fn verification_refuses_a_symlinked_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let outside = root.join("PRIVATE outside.json");
    fs::write(&outside, seeds["alias-1"].to_string()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::remove_file(&fixture).unwrap();
    std::os::unix::fs::symlink(&outside, &fixture).unwrap();
    let args: Vec<&str> = verify[1..].iter().map(String::as_str).collect();
    assert_eq!(refusal(&work, &args), "expected a regular case file");
}

#[cfg(unix)]
#[test]
fn verification_refuses_a_hard_linked_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let outside = root.join("PRIVATE outside.json");
    fs::write(&outside, seeds["alias-1"].to_string()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::remove_file(&fixture).unwrap();
    fs::hard_link(&outside, &fixture).unwrap();
    let args: Vec<&str> = verify[1..].iter().map(String::as_str).collect();
    assert_eq!(refusal(&work, &args), "expected a regular case file");
}

#[cfg(unix)]
#[test]
fn verification_refuses_a_socket_as_the_answer() {
    use std::os::unix::net::UnixListener;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::remove_file(&fixture).unwrap();
    let _listener = UnixListener::bind(&fixture).unwrap();
    let args: Vec<&str> = verify[1..].iter().map(String::as_str).collect();
    assert_eq!(refusal(&work, &args), "expected a regular case file");
}

#[test]
fn verification_refuses_a_directory_as_the_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let work = root.join("work");
    let mission: Value =
        serde_json::from_slice(&fs::read(work.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<String> = serde_json::from_value(mission["verify"].clone()).unwrap();
    let fixture = work.join("case-alias-1.json");
    fs::remove_file(&fixture).unwrap();
    fs::create_dir(&fixture).unwrap();
    let args: Vec<&str> = verify[1..].iter().map(String::as_str).collect();
    assert_eq!(refusal(&work, &args), "expected a regular case file");
}

#[cfg(unix)]
#[test]
fn demo_with_an_output_path_ending_in_a_slash_skips_the_offline_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("TMPDIR", root.join("PRIVATE missing tmp"))
        .args(["community", "demo", "alias-1", "--out", "PRIVATE new/"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    let msg = reply["error"].as_str().unwrap();
    assert!(msg.contains("--out") && msg.contains("filename"), "{msg}");
    assert!(!root.join("PRIVATE new").exists());
}

#[test]
fn output_write_and_sync_errors_have_a_clear_message() {
    let source = include_str!("../src/community.rs");
    let emit = source
        .split_once("fn emit(self, Output { patch, out }: Output) -> Result<Value> {")
        .unwrap()
        .1
        .split_once("tmp.persist_noclobber(&path)")
        .unwrap()
        .0;
    assert!(emit.contains("write_all(&diff).ok().context(OUTPUT_FAILED)?"));
    assert!(
        emit.contains("writeln!(tmp.as_file_mut(), \"{record}\").ok().context(OUTPUT_FAILED)?")
    );
    assert!(emit.contains("sync_all().ok().context(OUTPUT_FAILED)?"));
}

#[test]
fn output_preflight_rejects_an_empty_path() {
    let source = include_str!("../src/community.rs");
    let check = source
        .split_once("fn check_out(out: &Option<PathBuf>) -> Result<()> {")
        .unwrap()
        .1
        .split_once("\npub fn run(")
        .unwrap()
        .0;
    assert!(check.contains("!path.as_os_str().is_empty()"));
}

#[cfg(unix)]
#[test]
fn demo_with_a_current_dir_output_path_skips_the_offline_worker() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .env("TMPDIR", root.join("PRIVATE missing tmp"))
        .args(["community", "demo", "alias-1", "--out", "PRIVATE new/."])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    let msg = reply["error"].as_str().unwrap();
    assert!(msg.contains("--out") && msg.contains("filename"), "{msg}");
    assert!(!root.join("PRIVATE new").exists());
}

#[test]
fn alias_prompts_explain_why_the_shared_limit_counts_once() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "alias-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("A inherits the shared limit and names it again."),
        "{prompt}"
    );
    assert!(
        prompt.contains("Each call spends shared units only once."),
        "{prompt}"
    );
    assert!(
        prompt.contains("A spends first and makes as many whole calls as c allows."),
        "{prompt}"
    );
}

#[test]
fn busy_prompts_state_that_b_has_only_one_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "busy-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("its only slot is occupied"), "{prompt}");
}

#[test]
fn busy_prompts_explain_the_available_call_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "busy-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("b while B is available and a while B is busy."),
        "{prompt}"
    );
}

#[test]
fn deadline_tie_prompts_state_the_cost_inequality() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "tie-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("A costs less than B (a < b)."), "{prompt}");
}

#[test]
fn deadline_tie_credit_does_not_add_to_the_shared_balance() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "tie-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("This credit does not add to the shared balance."),
        "{prompt}"
    );
}

#[test]
fn weekly_prompts_state_the_cost_inequality() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "weekly-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("A costs more than B (a > b)."), "{prompt}");
}

#[test]
fn hourly_prompts_state_the_range_of_c_in_plain_words() {
    let tmp = tempfile::tempdir().unwrap();
    for id in ["alias-1", "busy-2", "grant-2", "tie-1", "weekly-1"] {
        let raw = invoke(tmp.path(), &["community", "prompt", id], 0);
        let prompt = String::from_utf8(raw).unwrap();
        assert!(
            prompt.contains("up to c units (a to 32)."),
            "{id}: {prompt}"
        );
    }
}

#[test]
fn hourly_prompts_state_the_range_of_a_and_b_in_plain_words() {
    let tmp = tempfile::tempdir().unwrap();
    for id in ["alias-1", "busy-2", "grant-2", "tie-1", "weekly-1"] {
        let raw = invoke(tmp.path(), &["community", "prompt", id], 0);
        let prompt = String::from_utf8(raw).unwrap();
        assert!(
            prompt.contains("per whole call (each 1 to 8)."),
            "{id}: {prompt}"
        );
    }
}

#[test]
fn non_hourly_prompts_state_their_ranges_in_plain_words() {
    let tmp = tempfile::tempdir().unwrap();
    for (id, phrase) in [
        ("checks-2", "b is 1 to 4"),
        ("checks-2", "each 1 to a"),
        ("pause-1", "s is 1 to 32"),
        ("pause-1", "a units (1 to 32)"),
        ("pause-1", "b units (2 to 8)"),
        ("pause-1", "c minutes (1 to 149)"),
        ("turn-1", "a and b are 1 to 250"),
        ("turn-1", "c and d are 1 to 8"),
    ] {
        let raw = invoke(tmp.path(), &["community", "prompt", id], 0);
        let prompt = String::from_utf8(raw).unwrap();
        assert!(prompt.contains(phrase), "{id}: {prompt}");
    }
}

#[test]
fn changed_file_prompts_state_the_range_of_a_in_plain_words() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "checks-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("a is 1 to 150"), "{prompt}");
}

#[test]
fn export_refuses_a_directory_as_the_mission_without_leaking_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let prep = cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let pool = prep["pool"].as_str().unwrap();
    fs::create_dir(root.join("PRIVATE dir")).unwrap();
    assert_eq!(
        refusal(
            root,
            &[
                "--pool",
                pool,
                "community",
                "export",
                "once",
                "--mission",
                "PRIVATE dir",
            ]
        ),
        "expected a mission file"
    );
}

#[cfg(unix)]
#[test]
fn prepare_does_not_read_the_pool_when_the_directory_exists() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    let dest = "PRIVATE work";
    fs::create_dir(root.join(dest)).unwrap();
    let pool = root.join("counted-pool.json");
    assert!(
        Command::new("mkfifo")
            .arg(&pool)
            .status()
            .unwrap()
            .success()
    );
    let child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "counted-pool.json",
            "community",
            "prepare",
            &id,
            dest,
            "--resource",
            "search",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    // A pipe counts openings of a pool that a taken directory must not read.
    let mut opened = 0;
    let output = loop {
        match rx.try_recv() {
            Ok(done) => break done.unwrap(),
            Err(mpsc::TryRecvError::Disconnected) => panic!("prepare watcher stopped"),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let flag = if cfg!(target_os = "linux") { 0o4000 } else { 4 };
        if let Ok(mut pipe) = fs::OpenOptions::new()
            .write(true)
            .custom_flags(flag)
            .open(&pool)
        {
            opened += 1;
            let _ = pipe.write_all(&[b' '; 4096]);
            drop(pipe);
            break rx.recv().unwrap().unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(
        opened, 0,
        "opened the pool {opened} times for a directory that already exists"
    );
    assert!(output.stdout.is_empty());
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("PRIVATE") && !stderr.contains(root.to_string_lossy().as_ref()));
    let reply: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(reply["error"], "choose a new directory for this challenge");
}

#[test]
fn default_demo_stops_at_the_first_open_challenge() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    assert_eq!(cli(root, &["community", "demo"])["challenge"], id);
    let source = include_str!("../src/community.rs");
    let demo = source
        .split_once("fn demo(selected: Option<String>) -> Result<Packet> {")
        .unwrap()
        .1
        .split_once("\nfn check_out(")
        .unwrap()
        .0;
    assert_eq!(
        demo.matches(".find(|(_, values)| values.is_none())")
            .count(),
        1
    );
    assert_eq!(demo.matches(".min_by_key(").count(), 0);
}

#[test]
fn demo_checks_the_catalog_before_an_explicit_challenge() {
    let source = include_str!("../src/community.rs");
    let demo = source
        .split_once("fn demo(selected: Option<String>) -> Result<Packet> {")
        .unwrap()
        .1;
    let catalog = demo.find("catalog()?").unwrap();
    let selected = demo.find("match selected").unwrap();
    assert!(catalog < selected);
}

#[test]
fn rendering_does_not_allocate_a_string_per_solved_case() {
    let source = include_str!("../src/community.rs");
    let render = source
        .split_once("fn render(catalog: &Catalog) -> String {")
        .unwrap()
        .1
        .split_once("\nfn parse(")
        .unwrap()
        .0;
    let allocations = render.matches("format!(").count();
    assert_eq!(allocations, 0, "allocated temporary strings in render");
    assert_eq!(render.matches("write!(text,").count(), 1);
}

#[test]
fn covered_patch_does_not_copy_the_case_index() {
    let source = include_str!("../src/community.rs");
    let diff = source
        .split_once("fn diff(&self) -> Result<Vec<u8>> {")
        .unwrap()
        .1
        .split_once("\n\n    fn emit")
        .unwrap()
        .0;
    let (refusal, open) = diff.split_once("require_open(&data, c)?;").unwrap();
    assert_eq!(refusal.matches("INCLUDED.replace(").count(), 0);
    assert_eq!(open.matches("INCLUDED.replace(").count(), 1);
}

#[test]
fn patch_generation_renders_the_growing_catalog_once() {
    let source = include_str!("../src/community.rs");
    let diff = source
        .split_once("fn diff(&self) -> Result<Vec<u8>> {")
        .unwrap()
        .1
        .split_once("\n\n    fn emit")
        .unwrap()
        .0;
    let renders = diff.matches("render(&data)").count();
    assert_eq!(renders, 1, "rendered the catalog {renders} times");
}

#[test]
fn every_hourly_kind_has_a_direct_example() {
    let source = include_str!("../src/community/cases.rs");
    let direct = source
        .split_once("fn direct(self) -> Option<Numbers> {")
        .unwrap()
        .1
        .split_once("\n    fn search")
        .unwrap()
        .0;
    let constructed = ["Alias", "Busy", "Grant", "Tie", "Weekly"]
        .into_iter()
        .filter(|rule| direct.contains(&format!("{rule} =>")))
        .count();
    assert_eq!(constructed, 5);
}

#[test]
fn direct_examples_do_not_claim_local_enumeration() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let task = cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let request = json!({
        "version":1,"role":"writer","goal":task["goal"],
        "writable":["case-alias-1.json"],"files":{"case-alias-1.json":"[]\n"}
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["community", "search", "alias-1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reply["brief"], "Found a numerical example.");
}

#[test]
fn hourly_demos_return_the_direct_examples() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (id, values, before, after) in [
        ("alias-3", [1, 2, 3, 6], [3, 1], [3, 2]),
        ("busy-2", [4, 2, 8, 16], [0, 1], [1, 0]),
        ("weekly-3", [2, 1, 2, 10], [1, 3], [1, 4]),
    ] {
        let record = cli(root, &["community", "demo", id]);
        assert_eq!(record["values"], json!(values));
        assert_eq!(record["evidence"]["before"], json!(before));
        assert_eq!(record["evidence"]["after"], json!(after));
    }
}

#[test]
fn changed_file_map_formats_each_name_once() {
    let source = include_str!("../src/community/cases.rs");
    let files = source
        .split_once("let files: checks::Files = (1..=a)")
        .unwrap()
        .1
        .split_once(".collect();")
        .unwrap()
        .0;
    let calls = files.matches("name(k)").count();
    assert_eq!(calls, 1, "formatted each file name {calls} times");
}

#[test]
fn changed_file_text_reuses_names_in_numeric_order() {
    let source = include_str!("../src/community/cases.rs");
    let text = source
        .split_once("let text = (1..=a)")
        .unwrap()
        .1
        .split_once("let edited")
        .unwrap()
        .0;
    assert_eq!(text.matches("name(k)").count(), 0);
    assert_eq!(text.matches(".zip(names)").count(), 1);
    let tmp = tempfile::tempdir().unwrap();
    let case = json!({"version":1,"challenge":"checks-50","values":[150,2,99,100]});
    fs::write(tmp.path().join("case.json"), case.to_string()).unwrap();
    let record = cli(tmp.path(), &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([50, 100]));
    assert_eq!(record["evidence"]["after"], json!([100, 50]));
}

#[test]
fn changed_file_imports_reuse_formatted_names() {
    let source = include_str!("../src/community/cases.rs");
    let runs = source
        .split_once("fn runs([a, b, c, d]: Numbers)")
        .unwrap()
        .1
        .split_once("\nfn worker(")
        .unwrap()
        .0;
    let imports = runs.split_once("let imports:").unwrap().1;
    assert_eq!(imports.matches("format!(").count(), 0);
    assert!(imports.contains("names[k + b - 1]"));
    let tmp = tempfile::tempdir().unwrap();
    let case = json!({"version":1,"challenge":"checks-50","values":[150,2,99,100]});
    fs::write(tmp.path().join("case.json"), case.to_string()).unwrap();
    let record = cli(tmp.path(), &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([50, 100]));
    assert_eq!(record["evidence"]["after"], json!([100, 50]));
}

#[test]
fn changed_file_fixtures_import_only_files_that_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "checks-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("if there is one"), "{prompt}");
    let source = include_str!("../src/community/cases.rs");
    let fixture = source
        .split_once("let imports: Vec<_> = (1..=a)")
        .unwrap()
        .1
        .split_once("let text = (1..=a)")
        .unwrap()
        .0;
    assert!(fixture.contains("k + b <= a"), "{fixture}");
}

#[test]
fn changed_files_on_one_import_chain_share_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let raw = invoke(root, &["community", "prompt", "checks-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(prompt.contains("A check runs only once"), "{prompt}");
    let case = json!({"version":1,"challenge":"checks-2","values":[6,1,2,4]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let record = cli(root, &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([2, 4]));
    assert_eq!(record["evidence"]["after"], json!([4, 2]));
}

#[test]
fn changed_file_demo_returns_the_direct_example() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let list = cli(root, &["community", "list"]);
    let rows = list["challenges"].as_array().unwrap();
    let row = rows.iter().find(|c| c["id"] == "checks-4").unwrap();
    assert_eq!(row["title"], "Changed file · 4 checks run for file c alone");
    let record = cli(root, &["community", "demo", "checks-4"]);
    assert_eq!(record["values"], json!([12, 2, 7, 8]));
    assert_eq!(record["evidence"]["before"], json!([4, 8]));
    assert_eq!(record["evidence"]["after"], json!([8, 4]));
}

#[test]
fn slower_worker_demo_returns_the_direct_example() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "turn-4"]);
    assert_eq!(record["values"], json!([6, 2, 1, 2]));
    assert_eq!(record["evidence"]["before"], json!([1, 0]));
    assert_eq!(record["evidence"]["after"], json!([0, 1]));
}

#[test]
fn next_worker_replays_do_not_make_a_project_file_writable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("file"), "keep").unwrap();
    cli(root, &["community", "demo", "turn-4"]);
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "keep");
    let source = include_str!("../src/community/cases.rs");
    let mission = source
        .split_once("let mission = serde_json::from_value(json!({")
        .unwrap()
        .1
        .split_once("}))?;")
        .unwrap()
        .0;
    assert!(mission.contains("\"writable\":[]"));
}

#[test]
fn paused_account_titles_measure_the_wait_from_the_first_return() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let list = cli(root, &["community", "list"]);
    let rows = list["challenges"].as_array().unwrap();
    let row = rows.iter().find(|c| c["id"] == "pause-2").unwrap();
    assert_eq!(
        row["title"],
        "Paused account · A waits 2 min after the first units return"
    );
    let record = cli(root, &["community", "demo", "pause-2"]);
    assert_eq!(record["evidence"]["before"], json!([302, 300]));
    assert_eq!(record["evidence"]["after"], json!([301, 300]));
}

#[test]
fn paused_account_prompt_explains_the_unused_extra_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "pause-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("With one extra unit, B makes the same calls and leaves one unit unused."),
        "{prompt}"
    );
}

#[test]
fn paused_account_demo_returns_the_direct_example() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "pause-4"]);
    assert_eq!(record["values"], json!([5, 2, 2, 6]));
    assert_eq!(record["evidence"]["before"], json!([304, 300]));
    assert_eq!(record["evidence"]["after"], json!([302, 300]));
}

#[test]
fn expiring_credit_demo_returns_the_direct_example() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "grant-3"]);
    assert_eq!(record["values"], json!([6, 2, 11, 14]));
    assert_eq!(record["evidence"]["before"], json!([1, 4]));
    assert_eq!(record["evidence"]["after"], json!([2, 1]));
}

#[test]
fn deadline_tie_demo_returns_the_direct_example() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "tie-4"]);
    assert_eq!(record["values"], json!([1, 2, 8, 16]));
    assert_eq!(record["evidence"]["before"], json!([0, 8]));
    assert_eq!(record["evidence"]["after"], json!([8, 4]));
}

#[cfg(unix)]
#[test]
fn prepare_does_not_read_the_pool_for_an_empty_resource() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    let dest = "PRIVATE work";
    let pool = root.join("counted-pool.json");
    assert!(
        Command::new("mkfifo")
            .arg(&pool)
            .status()
            .unwrap()
            .success()
    );
    let child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args([
            "--pool",
            "counted-pool.json",
            "community",
            "prepare",
            &id,
            dest,
            "--resource",
            "",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    // A pipe counts openings of a pool that an empty resource must not read.
    let mut opened = 0;
    let output = loop {
        match rx.try_recv() {
            Ok(done) => break done.unwrap(),
            Err(mpsc::TryRecvError::Disconnected) => panic!("prepare watcher stopped"),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let flag = if cfg!(target_os = "linux") { 0o4000 } else { 4 };
        if let Ok(mut pipe) = fs::OpenOptions::new()
            .write(true)
            .custom_flags(flag)
            .open(&pool)
        {
            opened += 1;
            let _ = pipe.write_all(&[b' '; 4096]);
            drop(pipe);
            break rx.recv().unwrap().unwrap();
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(
        opened, 0,
        "opened the pool {opened} times for an empty resource"
    );
    assert!(!root.join(dest).exists());
    assert!(output.stdout.is_empty());
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.contains("PRIVATE") && !stderr.contains(root.to_string_lossy().as_ref()));
    let reply: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        reply["error"],
        "select distinct, enabled resources from --pool"
    );
}

#[test]
fn prepare_builds_the_resource_set_once() {
    let source = include_str!("../src/community.rs");
    let prepare = source
        .split_once("fn prepare(")
        .unwrap()
        .1
        .split_once("\nfn demo(")
        .unwrap()
        .0;
    let builds = prepare.matches("resources.iter().collect").count();
    assert_eq!(builds, 1, "built the resource set {builds} times");
    let scans = prepare.matches("resources.iter()").count();
    assert_eq!(scans, 1, "scanned the resource list {scans} times");
}

#[test]
fn prepare_refuses_duplicate_resources_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    assert_eq!(
        refusal(
            root,
            &[
                "--pool",
                "PRIVATE missing-pool.json",
                "community",
                "prepare",
                id.as_str(),
                "PRIVATE work",
                "--resource",
                "search,search",
            ]
        ),
        "select distinct, enabled resources from --pool"
    );
    assert!(!root.join("PRIVATE work").exists());
}

#[cfg(unix)]
#[test]
fn prepare_refuses_an_oversized_directory_name_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    let dir = "x".repeat(4096);
    assert_eq!(
        refusal(
            root,
            &[
                "--pool",
                "PRIVATE missing-pool.json",
                "community",
                "prepare",
                &id,
                &dir,
                "--resource",
                "search",
            ]
        ),
        "choose a new directory for this challenge"
    );
}

#[cfg(unix)]
#[test]
fn prepare_refuses_an_oversized_nested_directory_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    let dir = format!("PRIVATE missing/{}", "x".repeat(4096));
    assert_eq!(
        refusal(
            root,
            &[
                "--pool",
                "PRIVATE missing-pool.json",
                "community",
                "prepare",
                &id,
                &dir,
                "--resource",
                "search",
            ]
        ),
        "choose a new directory for this challenge"
    );
    assert_eq!(
        refusal(
            root,
            &["community", "prepare", "alias-1", &dir, "--practice"]
        ),
        "choose a new directory for this challenge"
    );
    assert!(!root.join("PRIVATE missing").exists());
}

#[cfg(unix)]
#[test]
fn prepare_refuses_a_nested_leaf_over_name_limit_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    let dir = format!("PRIVATE missing/{}", "x".repeat(300));
    assert_eq!(
        refusal(
            root,
            &[
                "--pool",
                "PRIVATE missing-pool.json",
                "community",
                "prepare",
                &id,
                &dir,
                "--resource",
                "search",
            ]
        ),
        "choose a new directory for this challenge"
    );
    assert_eq!(
        refusal(
            root,
            &["community", "prepare", "alias-1", &dir, "--practice"]
        ),
        "choose a new directory for this challenge"
    );
    assert!(!root.join("PRIVATE missing").exists());
    fs::create_dir(root.join("work")).unwrap();
    cli(
        root,
        &[
            "community",
            "prepare",
            "alias-1",
            "PRIVATE missing/work",
            "--practice",
        ],
    );
    assert!(root.join("PRIVATE missing/work/mission.json").is_file());
}

#[test]
fn prepare_refuses_a_parent_path_without_creating_missing_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    assert_eq!(
        refusal(
            root,
            &[
                "community",
                "prepare",
                "alias-1",
                "PRIVATE missing/..",
                "--practice",
            ]
        ),
        "choose a new directory for this challenge"
    );
    assert!(!root.join("PRIVATE missing").exists());
}

#[test]
fn prepare_refuses_a_current_dir_leaf_without_creating_missing_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for dir in ["PRIVATE missing/sub/.", "PRIVATE missing/sub/./"] {
        assert_eq!(
            refusal(
                root,
                &["community", "prepare", "alias-1", dir, "--practice"]
            ),
            "choose a new directory for this challenge"
        );
    }
    assert!(!root.join("PRIVATE missing").exists());
}

#[cfg(unix)]
#[test]
fn prepare_with_a_trailing_slash_on_a_file_or_link_refuses_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    fs::write(root.join("PRIVATE file"), "keep\n").unwrap();
    std::os::unix::fs::symlink("PRIVATE missing", root.join("PRIVATE link")).unwrap();
    for dir in ["PRIVATE file/", "PRIVATE link/"] {
        assert_eq!(
            refusal(
                root,
                &[
                    "--pool",
                    "PRIVATE missing-pool.json",
                    "community",
                    "prepare",
                    &id,
                    dir,
                    "--resource",
                    "search",
                ]
            ),
            "choose a new directory for this challenge"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("PRIVATE file")).unwrap(),
        "keep\n"
    );
    assert!(!root.join("PRIVATE missing").exists());
}

#[cfg(unix)]
#[test]
fn prepare_below_a_dangling_symlink_refuses_before_reading_the_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    std::os::unix::fs::symlink("PRIVATE missing", root.join("PRIVATE link")).unwrap();
    for dir in ["PRIVATE link/work", "PRIVATE link/sub/work"] {
        assert_eq!(
            refusal(
                root,
                &[
                    "--pool",
                    "PRIVATE missing-pool.json",
                    "community",
                    "prepare",
                    &id,
                    dir,
                    "--resource",
                    "search",
                ]
            ),
            "cannot create the parent directory. Choose another path for the challenge."
        );
    }
    assert!(!root.join("PRIVATE missing").exists());
}

#[cfg(unix)]
#[test]
fn prepare_through_a_missing_parent_traversal_refuses_before_creating_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = open(root);
    for dir in ["PRIVATE missing/../work", "PRIVATE missing/../sub/work"] {
        assert_eq!(
            refusal(
                root,
                &[
                    "--pool",
                    "PRIVATE missing-pool.json",
                    "community",
                    "prepare",
                    &id,
                    dir,
                    "--resource",
                    "search",
                ]
            ),
            "cannot create the parent directory. Choose another path for the challenge."
        );
    }
    assert_eq!(
        refusal(
            root,
            &[
                "community",
                "prepare",
                "alias-1",
                "PRIVATE missing/../work",
                "--practice",
            ]
        ),
        "cannot create the parent directory. Choose another path for the challenge."
    );
    assert!(!root.join("PRIVATE missing").exists());
    assert!(!root.join("work").exists());
}

#[test]
fn fresh_checks_dangling_links_before_missing_parent_traversals() {
    let source = include_str!("../src/community.rs");
    let fresh = source
        .split_once("fn fresh(dir: &Path) -> Result<()> {")
        .unwrap()
        .1
        .split_once("\nfn prepare(")
        .unwrap()
        .0;
    let dangling = fresh
        .find("p.is_symlink() && p.metadata().is_err()")
        .unwrap();
    let traversal = fresh.find("std::path::Component::ParentDir").unwrap();
    assert!(dangling < traversal);
    assert_eq!(
        fresh.matches(".ancestors()").count(),
        2,
        "the two checks must keep separate filesystem passes"
    );
}

#[test]
fn example_failures_are_fast_and_name_the_challenge() {
    let source = include_str!("../src/community/cases.rs");
    let search = source
        .split_once("fn search(self, mut check: impl FnMut(Numbers) -> bool) -> Option<Numbers> {")
        .unwrap()
        .1
        .split_once("\n\n    // The bundled offline worker")
        .unwrap()
        .0;
    assert!(!search.contains("self.rule.inputs(check)"));
    assert!(source.contains("format!(\"no example for {}\", self.id())"));
}

#[test]
fn changed_file_replay_walks_the_dependency_graph_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"checks-50","values":[150,2,99,100]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let record = cli(root, &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([50, 100]));
    assert_eq!(record["evidence"]["after"], json!([100, 50]));
    let source = include_str!("../src/community/cases.rs");
    let confirm = source
        .split_once("fn confirm(self, values: Numbers,")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    let (setup, sides) = confirm
        .split_once("for (i, expected) in results.into_iter().enumerate() {")
        .unwrap();
    let per_replay = setup.matches("runs(").count();
    let per_side = sides.matches("runs(").count();
    assert_eq!(per_replay, 1, "called runs {per_replay} times before loop");
    assert_eq!(per_side, 0, "called runs {per_side} times per side");
}

#[test]
fn next_worker_replays_name_no_project_files_or_verify_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "turn-4"]);
    assert_eq!(record["evidence"]["before"], json!([1, 0]));
    assert_eq!(record["evidence"]["after"], json!([0, 1]));
    let source = include_str!("../src/community/cases.rs");
    let mission = source
        .split_once("let mission = serde_json::from_value(json!({")
        .unwrap()
        .1
        .split_once("}))?;")
        .unwrap()
        .0;
    assert!(mission.contains("\"files\":[]"), "{mission}");
    assert!(mission.contains("\"verify\":[]"), "{mission}");
}

#[test]
fn next_worker_replay_builds_the_engine_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "turn-4"]);
    assert_eq!(record["evidence"]["before"], json!([1, 0]));
    assert_eq!(record["evidence"]["after"], json!([0, 1]));
    let source = include_str!("../src/community/cases.rs");
    let confirm = source
        .split_once("fn confirm(self, values: Numbers,")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    let (setup, sides) = confirm
        .split_once("for (i, expected) in results.into_iter().enumerate() {")
        .unwrap();
    let per_replay = setup.matches("job(").count();
    let per_side = sides.matches("job(").count();
    assert_eq!(per_replay, 1, "called job {per_replay} times before loop");
    assert_eq!(per_side, 0, "called job {per_side} times per side");
}

#[test]
fn slower_worker_search_keeps_scanning_after_a_rejected_candidate() {
    let source = include_str!("../src/community/cases.rs");
    let search = source
        .split_once("fn search(self, mut check: impl FnMut(Numbers) -> bool) -> Option<Numbers> {")
        .unwrap()
        .1
        .split_once("\n\n    // The bundled offline worker")
        .unwrap()
        .0;
    let turn = search
        .split_once("if self.rule == Turn {")
        .expect("Turn search loop missing from Challenge::search")
        .1;
    assert!(turn.contains("for c in 1..=8_u8"), "{turn}");
    assert!(turn.contains("check(values)"), "{turn}");
}

#[test]
fn paused_account_replay_stages_the_pause_once_and_binary_searches_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"pause-15","values":[31,2,1,32]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let record = cli(root, &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([315, 300]));
    assert_eq!(record["evidence"]["after"], json!([314, 300]));
    let source = include_str!("../src/community/cases.rs");
    let confirm = source
        .split_once("fn confirm(self, values: Numbers,")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    let (setup, sides) = confirm
        .split_once("for (i, expected) in results.into_iter().enumerate() {")
        .unwrap();
    let per_replay = setup.matches("starts(").count();
    let per_side = sides.matches("starts(").count();
    assert_eq!(
        per_replay, 1,
        "called starts {per_replay} times before loop"
    );
    assert_eq!(per_side, 0, "called starts {per_side} times per side");
    let starts = source
        .split_once("fn starts([a, b, c, s]: Numbers)")
        .expect("starts should replay both sides in one call")
        .1
        .split_once("\n/// Who gets the next job")
        .unwrap()
        .0;
    let searches = starts.matches(".partition_point(").count();
    assert_eq!(searches, 1, "expected binary search over restart times");
    assert!(
        !starts.contains(".filter(|&&at|"),
        "restart search should not linearly scan every timestamp"
    );
}

#[test]
fn paused_account_after_side_stages_b_until_it_pauses() {
    let source = include_str!("../src/community/cases.rs");
    let starts = source
        .split_once("fn starts([a, b, c, s]: Numbers)")
        .expect("starts should replay both sides in one call")
        .1
        .split_once("\n/// Who gets the next job")
        .unwrap()
        .0;
    let after = starts
        .split_once("if changed == 1 {")
        .expect("after side branch missing from starts")
        .1
        .split_once("ledger.pause_group(")
        .unwrap()
        .0;
    assert!(
        after.contains("while let Some(next) = accepts(pool, &ledger, \"b\","),
        "{after}"
    );
    assert!(
        !after.contains("accepts(pool, &ledger, \"b\", stop).is_none()"),
        "{after}"
    );
}

#[test]
fn hourly_mix_reports_missing_b_calls_separately_from_busy_b() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let busy = cli(root, &["community", "demo", "busy-2"]);
    assert_eq!(busy["evidence"]["before"], json!([0, 1]));
    assert_eq!(busy["evidence"]["after"], json!([1, 0]));
    let source = include_str!("../src/community/cases.rs");
    let mix = source
        .split_once("fn mix(rule: Rule, values: Numbers, changed: bool)")
        .unwrap()
        .1
        .split_once("\n#[cfg(test)]")
        .unwrap()
        .0;
    assert!(
        mix.contains("calls(\"b\").context(\"no calls for B\")?"),
        "{mix}"
    );
    assert!(
        mix.contains("mix[\"calls\"].get(\"b\").is_none()"),
        "a malformed count must not pass for an absent busy worker: {mix}"
    );
}

#[test]
fn offering_skips_solved_checks_after_an_open_size() {
    let source = include_str!("../src/community/cases.rs");
    let offered = source
        .split_once("pub(super) fn offered(")
        .unwrap()
        .1
        .split_once("\n#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]")
        .unwrap()
        .0;
    assert_eq!(offered.matches("solved(c)").count(), 1);
    assert!(offered.contains("if all {\n                all = solved(c);"));
}

#[test]
fn challenge_argument_lists_need_no_temporary_strings() {
    let tmp = tempfile::tempdir().unwrap();
    let list = cli(tmp.path(), &["community", "list", "--all"]);
    let rows = list["challenges"].as_array().unwrap();
    for row in rows {
        let id = row["id"].as_str().unwrap();
        let (goal, prompt) = if id.starts_with("checks-") || id.starts_with("turn-") {
            ("[a,b,c,d]", "a, b, c, d in that order")
        } else {
            ("[a,b,c,s]", "a, b, c, s in that order")
        };
        assert!(row["goal"].as_str().unwrap().contains(goal), "{id}");
        assert!(row["prompt"].as_str().unwrap().contains(prompt), "{id}");
    }
    let source = include_str!("../src/community/cases.rs");
    let formatting = source
        .split_once("fn letters(self)")
        .unwrap()
        .1
        .split_once("pub(super) fn summary(")
        .unwrap()
        .0;
    let joins = formatting.matches(".join(").count();
    assert_eq!(joins, 0, "joined argument names {joins} times per row");
}

#[test]
fn prompt_templates_need_no_temporary_json_trees() {
    let tmp = tempfile::tempdir().unwrap();
    let list = cli(tmp.path(), &["community", "list", "--all"]);
    let rows = list["challenges"].as_array().unwrap();
    assert!(rows.len() >= 24);
    for row in rows {
        let prompt = row["prompt"].as_str().unwrap();
        let reply: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
        assert_eq!(
            reply,
            json!({"version":1,"challenge":row["id"],"values":[null,null,null,null]})
        );
    }
    let source = include_str!("../src/community/cases.rs");
    let prompt = source
        .split_once("fn prompt_with(self, conditions: &str) -> String {")
        .unwrap()
        .1
        .split_once("pub(super) fn summary(")
        .unwrap()
        .0;
    let trees = prompt.matches("json!(").count();
    assert_eq!(trees, 0, "built {trees} temporary JSON trees per prompt");
}

#[test]
fn full_summary_formats_conditions_once() {
    let source = include_str!("../src/community/cases.rs");
    let summary = source
        .split_once("pub(super) fn summary(self, covered: bool) -> Value {")
        .unwrap()
        .1
        .split_once("\n    }")
        .unwrap()
        .0;
    let builds = summary.matches("self.conditions()").count()
        + summary.matches("self.goal()").count()
        + summary.matches("self.prompt()").count();
    assert_eq!(builds, 1, "formatted conditions {builds} times per row");
    assert_eq!(summary.matches("_with(&conditions)").count(), 2);
}

#[test]
fn table_prints_open_rows_first_without_collecting_the_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let list = cli(root, &["community", "list"]);
    let rows = list["challenges"].as_array().unwrap();
    assert!(rows.len() >= 24);
    let table = String::from_utf8(invoke(root, &["community", "list", "--table"], 0)).unwrap();
    let mut printed = table.lines().skip(3).take_while(|line| !line.is_empty());
    for status in ["open", "covered"] {
        for row in rows.iter().filter(|row| row["status"] == status) {
            let mut fields = printed.next().unwrap().split_whitespace();
            assert_eq!(fields.next(), row["id"].as_str());
            assert_eq!(fields.next(), Some(status));
        }
    }
    assert_eq!(printed.count(), 0);
    let source = include_str!("../src/community.rs");
    let table = source
        .split_once("if table {")
        .unwrap()
        .1
        .split_once("return Ok(Value::Null);")
        .unwrap()
        .0;
    assert_eq!(table.matches(".collect(").count(), 0);
}

#[test]
fn default_list_builds_compact_rows_without_full_summaries() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let compact = cli(root, &["community", "list"]);
    let full = cli(root, &["community", "list", "--all"]);
    let compact_rows = compact["challenges"].as_array().unwrap();
    let full_rows = full["challenges"].as_array().unwrap();
    assert_eq!(compact_rows.len(), full_rows.len());
    for (row, all) in compact_rows.iter().zip(full_rows) {
        assert_eq!(
            *row,
            json!({
                "id": all["id"],
                "status": all["status"],
                "title": all["title"],
            })
        );
    }
    let source = include_str!("../src/community.rs");
    let list = source
        .split_once("fn list(table: bool, all: bool) -> Result<Value> {")
        .unwrap()
        .1
        .split_once("\n#[derive(Serialize, Deserialize)]")
        .unwrap()
        .0;
    let (_, compact_branch) = list
        .split_once("if all {")
        .expect("list should branch on all");
    let (_, compact_branch) = compact_branch.split_once("} else {").unwrap();
    let summaries = compact_branch.matches(".summary(").count();
    let picks = list.matches("show::pick(").count();
    assert_eq!(
        summaries, 0,
        "built {summaries} full summaries in compact list"
    );
    assert_eq!(picks, 0, "rebuilt rows with show::pick {picks} times");
    let copies = list.matches("json!(rows)").count();
    assert_eq!(copies, 0, "serialized completed rows {copies} times");
}

#[cfg(unix)]
#[test]
fn covered_patch_reports_covered_without_creating_an_output_tempfile() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let seeds: Value = serde_json::from_str(SEEDS).unwrap();
    let case = json!({"version":1,"challenge":"alias-2","values":seeds["alias-2"]});
    let case_path = root.join("case.json");
    fs::write(&case_path, case.to_string()).unwrap();
    let readonly = root.join("PRIVATE readonly");
    fs::create_dir(&readonly).unwrap();
    fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&case_path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o555)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    support::like_anyone(&mut command);
    let out = command
        .current_dir(root)
        .args([
            "community",
            "check",
            "case.json",
            "--patch",
            "--out",
            "PRIVATE readonly/change.patch",
        ])
        .output()
        .unwrap();
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!stderr.contains("PRIVATE") && !stderr.contains(root.to_string_lossy().as_ref()));
    let reply: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        reply["error"],
        "challenge is already covered in this build. Run `spool community list` to find an open one."
    );
}

#[test]
fn engine_disagreement_includes_expected_and_actual_results() {
    let source = include_str!("../src/community/cases.rs");
    let confirm = source
        .split_once("fn confirm(self, values: Numbers,")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    assert!(!confirm.contains("{values:?}"), "{confirm}");
    assert!(confirm.contains("expected {expected:?}"), "{confirm}");
    assert!(confirm.contains("got {actual:?}"), "{confirm}");
    assert!(confirm.contains("{spent:?}"), "{confirm}");
    assert!(confirm.contains("{planned:?}"), "{confirm}");
}

#[test]
fn next_worker_replays_do_not_point_at_the_working_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "turn-4"]);
    assert_eq!(record["evidence"]["before"], json!([1, 0]));
    assert_eq!(record["evidence"]["after"], json!([0, 1]));
    let source = include_str!("../src/community/cases.rs");
    let mission = source
        .split_once("let mission = serde_json::from_value(json!({")
        .unwrap()
        .1
        .split_once("}))?;")
        .unwrap()
        .0;
    assert!(mission.contains("\"root\":\"\""), "{mission}");
    assert!(!mission.contains("\"root\":\".\""), "{mission}");
}

#[test]
fn rule_inputs_skips_impossible_combinations_across_all_kinds() {
    let source = include_str!("../src/community/cases.rs");
    let inputs = source
        .split_once("fn inputs(self, mut stop: impl FnMut(Numbers) -> bool) -> Option<Numbers> {")
        .unwrap()
        .1
        .split_once("\n}\n\n#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]")
        .unwrap()
        .0;
    let handled = [
        "Alias =>",
        "Busy =>",
        "Checks =>",
        "Grant =>",
        "Pause =>",
        "Tie =>",
        "Turn =>",
        "Weekly =>",
    ]
    .into_iter()
    .filter(|arm| inputs.contains(arm))
    .count();
    assert_eq!(handled, 8, "only {handled} rules prune impossible inputs");
    assert!(
        !inputs.contains("for a in 1..=a {\n            for b in 1..=b {"),
        "inputs still walks the full Cartesian product"
    );
}

#[test]
fn expiring_credit_prompts_state_the_cost_inequalities() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "grant-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("Initially, A can spend up to c units"),
        "{prompt}"
    );
    assert!(
        prompt.contains("A costs more than B (a > b) and B costs at least two units (b >= 2)."),
        "{prompt}"
    );
}

#[test]
fn expiring_credit_prompts_state_how_a_spends_credit() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "grant-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("making as many whole calls as c allows."),
        "{prompt}"
    );
}

#[test]
fn expiring_credit_prompts_state_that_the_credit_is_not_extra() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "grant-2"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("This credit does not add to the shared balance."),
        "{prompt}"
    );
}

#[test]
fn hourly_mix_checks_the_first_side_before_replaying_the_second() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let record = cli(root, &["community", "demo", "alias-1"]);
    assert_eq!(record["evidence"]["before"], json!([1, 1]));
    assert_eq!(record["evidence"]["after"], json!([1, 2]));
    assert_eq!(record["evidence"]["shared_units"], json!([3, 5]));
    let source = include_str!("../src/community/cases.rs");
    let confirm = source
        .split_once("fn confirm(self, values: Numbers,")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    let (setup, sides) = confirm
        .split_once("for (i, expected) in results.into_iter().enumerate() {")
        .unwrap();
    assert_eq!(
        setup.matches("mix(").count(),
        0,
        "ran mix before checking the first side"
    );
    assert_eq!(
        sides.matches("mix(").count(),
        1,
        "expected mix to run once per side inside the loop"
    );
    assert!(
        sides.find("mix(").unwrap() < sides.find("ensure!(").unwrap(),
        "expected each side to be checked right after its mix replay"
    );
}

#[test]
fn non_object_evidence_errors_do_not_repeat_private_values() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut record = cli(root, &["community", "demo", "alias-1"]);
    record["evidence"] = json!("PRIVATE value");
    fs::write(root.join("input"), record.to_string()).unwrap();
    refusal(root, &["community", "check", "input"]);
    let source = include_str!("../src/community/cases.rs");
    let reader = source
        .split_once("from.deserialize_map(Object)")
        .unwrap()
        .1
        .split_once("\n}\n\nimpl Challenge")
        .unwrap()
        .0;
    assert!(reader.contains(".map_err(|_|"), "{reader}");
}

#[test]
fn search_rejects_wrong_files_before_building_the_goal() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(tmp.path())
        .args(["community", "search", "alias-1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({
            "version": 1, "role": "writer", "goal": "wrong",
            "writable": ["wrong"], "files": {}
        })
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(reply["error"], "expected a fresh community mission");
    let source = include_str!("../src/community.rs");
    let search = source
        .split_once("fn search(c: Challenge, probe: bool)")
        .unwrap()
        .1
        .split_once("\nstruct Prepared")
        .unwrap()
        .0;
    assert_eq!(search.matches("c.goal()").count(), 1);
    assert!(search.find("req[\"writable\"]").unwrap() < search.find("c.goal()").unwrap());
    assert!(search.find("req[\"files\"]").unwrap() < search.find("c.goal()").unwrap());
}

#[test]
fn oversized_search_request_is_refused_before_parsing_truncated_json() {
    use std::io::Write;
    use std::process::Stdio;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let task = cli(
        root,
        &["community", "prepare", "alias-1", "work", "--practice"],
    );
    let request = json!({
        "version":1,"role":"writer","goal":task["goal"],
        "writable":["case-alias-1.json"],"files":{"case-alias-1.json":"[]\n"},
        "extra":"x".repeat(8192)
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(root)
        .args(["community", "search", "alias-1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = writeln!(child.stdin.take().unwrap(), "{request}");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(reply["error"], "expected a fresh community mission");
}

#[test]
fn case_merge_test_isolates_git_from_host_config() {
    let source = include_str!("../src/community/cases.rs");
    let merge = source
        .split_once("let mut git = Command::new(\"git\");")
        .unwrap()
        .1
        .split_once("let conflicts = git.status()")
        .unwrap()
        .0;
    assert!(merge.contains("\"GIT_CONFIG_NOSYSTEM\""), "{merge}");
    assert!(merge.contains("\"GIT_CONFIG_GLOBAL\""), "{merge}");
    assert!(merge.contains("\"GIT_CONFIG_COUNT\""), "{merge}");
    assert!(merge.contains("\"GIT_CONFIG_PARAMETERS\""), "{merge}");
    assert!(merge.contains("\"core.autocrlf=false\""), "{merge}");
}

#[test]
fn deadline_tie_requires_b_to_lose_at_least_one_call() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"tie-1","values":[1,3,1,5]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    invoke(root, &["community", "check", "case.json"], 2);
    let source = include_str!("../src/community/cases.rs");
    let expected = source
        .split_once("fn expected(self, values: Numbers)")
        .unwrap()
        .1
        .split_once("\n    /// Run both sides")
        .unwrap()
        .0;
    assert!(expected.contains("Tie => (y - q, y > q),"), "{expected}");
}

#[test]
fn weekly_plan_requires_b_to_get_at_least_one_call() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"weekly-1","values":[4,2,4,10]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    invoke(root, &["community", "check", "case.json"], 2);
    let source = include_str!("../src/community/cases.rs");
    let expected = source
        .split_once("fn expected(self, values: Numbers)")
        .unwrap()
        .1
        .split_once("\n    /// Run both sides")
        .unwrap()
        .0;
    assert!(
        expected.contains("Weekly => (y, y > 0 && p == x && q == y + 1),"),
        "{expected}"
    );
}

#[test]
fn case_merge_test_isolates_git_from_outer_repositories() {
    let source = include_str!("../src/community/cases.rs");
    let merge = source
        .split_once("let mut git = Command::new(\"git\");")
        .unwrap()
        .1
        .split_once("let conflicts = git.status()")
        .unwrap()
        .0;
    assert!(merge.contains("\"GIT_CEILING_DIRECTORIES\""), "{merge}");
    assert!(merge.contains("\"GIT_DIR\""), "{merge}");
    assert!(merge.contains("\"GIT_WORK_TREE\""), "{merge}");
    assert!(merge.contains("\"GIT_COMMON_DIR\""), "{merge}");
}

#[test]
fn case_merge_test_isolates_git_from_host_attributes() {
    let source = include_str!("../src/community/cases.rs");
    let merge = source
        .split_once("let mut git = Command::new(\"git\");")
        .unwrap()
        .1
        .split_once("let conflicts = git.status()")
        .unwrap()
        .0;
    assert!(merge.contains("\"GIT_ATTR_NOSYSTEM\""), "{merge}");
    assert!(merge.contains("\"HOME\""), "{merge}");
    assert!(merge.contains("\"XDG_CONFIG_HOME\""), "{merge}");
}

#[test]
fn paused_account_replay_reuses_worker_names_across_ledger_probes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let case = json!({"version":1,"challenge":"pause-15","values":[31,2,1,32]});
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    let record = cli(root, &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([315, 300]));
    assert_eq!(record["evidence"]["after"], json!([314, 300]));
    let source = include_str!("../src/community/cases.rs");
    let starts = source
        .split_once("fn starts([a, b, c, s]: Numbers)")
        .unwrap()
        .1
        .split_once("\n/// Who gets the next job")
        .unwrap()
        .0;
    let accepts = starts
        .split_once("let accepts =")
        .unwrap()
        .1
        .split_once("let before =")
        .unwrap()
        .0;
    let allocations = accepts.matches(".to_owned()").count()
        + accepts.matches(".to_string()").count()
        + accepts.matches("String::from(").count();
    assert_eq!(
        allocations, 0,
        "allocated {allocations} worker name strings per ledger probe"
    );
}

#[test]
fn outcome_rejects_out_of_range_and_zero_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (id, values) in [
        ("alias-1", [0, 2, 0, 4]),
        ("alias-1", [1, 2, 33, 36]),
        ("checks-2", [6, 0, 1, 2]),
        ("pause-1", [3, 2, 0, 4]),
    ] {
        let case = json!({"version":1,"challenge":id,"values":values});
        fs::write(root.join("case.json"), case.to_string()).unwrap();
        invoke(root, &["community", "check", "case.json"], 2);
    }
    let source = include_str!("../src/community/cases.rs");
    let outcome = source
        .split_once("fn outcome(self, values: Numbers) -> Option<[[u64; 2]; 2]> {")
        .unwrap()
        .1
        .split_once("\n    /// The size whose conditions these numbers meet")
        .unwrap()
        .0;
    assert!(outcome.contains("if !self.covers(values)"), "{outcome}");
}

#[test]
fn slower_worker_search_rejects_oversized_n_before_multiplying() {
    let source = include_str!("../src/community/cases.rs");
    let turn = source
        .split_once("if self.rule == Turn {")
        .unwrap()
        .1
        .split_once("\n        None")
        .unwrap()
        .0;
    let guard = turn
        .find("u8::try_from(self.n)")
        .expect("Turn search must bound self.n before multiplying");
    let loop_start = turn.find("for c in 1..=8_u8").unwrap();
    assert!(guard < loop_start, "{turn}");
}

#[test]
fn weekly_prompts_state_that_a_makes_whole_calls() {
    let tmp = tempfile::tempdir().unwrap();
    let raw = invoke(tmp.path(), &["community", "prompt", "weekly-1"], 0);
    let prompt = String::from_utf8(raw).unwrap();
    assert!(
        prompt.contains("makes as many whole calls as its c units allow within this budget."),
        "{prompt}"
    );
}

#[test]
fn changed_file_imports_size_each_buffer_once() {
    let source = include_str!("../src/community/cases.rs");
    let imports = source
        .split_once("let imports: Vec<_> = (1..=a)")
        .unwrap()
        .1
        .split_once("let text = (1..=a)")
        .unwrap()
        .0;
    let undersized = imports.matches(".to_vec()").count();
    assert_eq!(
        undersized, 0,
        "allocated {undersized} undersized import buffers before extending"
    );
    let sized = imports.matches("Vec::with_capacity(").count();
    assert_eq!(sized, 1, "expected one sized import buffer, found {sized}");
    let tmp = tempfile::tempdir().unwrap();
    let case = json!({"version":1,"challenge":"checks-50","values":[150,2,99,100]});
    fs::write(tmp.path().join("case.json"), case.to_string()).unwrap();
    let record = cli(tmp.path(), &["community", "check", "case.json"]);
    assert_eq!(record["evidence"]["before"], json!([50, 100]));
    assert_eq!(record["evidence"]["after"], json!([100, 50]));
}

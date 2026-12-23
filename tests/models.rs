//! Model releases and inventory changes must never grant a new spending route.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const SOURCE: &str = r#"
import json,os,pathlib,sys,time
root=pathlib.Path(__file__).parent
def note(s):  # A file each: two that append at once can lose a line on Windows.
    (root/'events').mkdir(exist_ok=True)
    (root/'events'/f'{time.time_ns()}-{os.getpid()}').write_bytes(f'{s}\n'.encode())
if sys.argv[1]=='catalog':
    note('inventory')
    rows=json.loads((root/'models').read_bytes())
    if 'fail' in rows:
        print('PRIVATE ERROR');sys.exit(1)
    print(json.dumps(dict(version=1,models=rows,observed_at=int(time.time()))))
else:
    assert sys.argv.count('--model')==1
    model=sys.argv[sys.argv.index('--model')+1]
    if '--probe' in sys.argv:
        note('probe '+model)
        print(json.dumps(dict(version=1,state='available',evidence='worker_ready')))
    else:
        request=json.load(sys.stdin)
        note('call '+model)
        if (root/'lost').exists():
            print('PRIVATE');sys.exit(70)
        if (root/'stop').exists():
            print('{"version":1,"status":"quota_paused"}');sys.exit(75)
        text=request['files']['slots.py'].replace('total + busy','total - busy')
        if (root/'fail').exists():text+='wrong'
        print(json.dumps(dict(brief='PRIVATE ANSWER',edits={'slots.py':text})))
"#;

struct Setup(tempfile::TempDir, Value);
impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("source.py");
        fs::write(&script, SOURCE).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        let setup = Self(
            dir,
            json!({
                "version":1,"default":"solo",
                "groups":{"shared":{"billing":"local","limit":6,"slots":1}},
                "model_sources":{"lab":{"command":[python,"-I","-S",script,"catalog","PRIVATE_OPTION"]}},
                "resources":{"worker":{"group":"shared","units":1,"context_bytes":16000,"probe":true,
                    "command":[python,"-I","-S",script,"work","--model","legacy"],
                    "follow":{"source":"lab","channel":"stable","prefix":"example-"}}},
                "actions":{"solo":{"writer":"worker"}}
            }),
        );
        setup.write(
            "slots.py",
            "def free_slots(total, busy):\n    return max(0, total + busy)\n",
        );
        setup.write("mission.json",&json!({"version":1,"root":".","family":"test","goal":"Repair free slots",
            "files":["slots.py"],"writable":["slots.py"],"budget":1,"attempts":1,"timeout_ms":10000,
            "verify":[python,"-I","-S","-c","import pathlib,sys;sys.exit('total - busy' not in pathlib.Path('slots.py').read_text())"]
        }).to_string());
        setup.inventory("example-1", false);
        setup
    }
    fn path(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, name: &str, data: &str) {
        fs::write(self.path().join(name), data).unwrap()
    }
    fn inventory(&self, id: &str, keep: bool) {
        let mut items = vec![json!({"id":id,"channels":["stable"]})];
        if keep {
            items.push(json!({"id":"example-1","channels":[]}))
        }
        self.write("models", &json!(items).to_string())
    }
    fn events(&self) -> String {
        let Ok(dir) = fs::read_dir(self.path().join("events")) else {
            return String::new();
        };
        let mut files: Vec<_> = dir.map(|entry| entry.unwrap().path()).collect();
        files.sort();
        files
            .iter()
            .map(|f| fs::read_to_string(f).unwrap())
            .collect()
    }
    fn command(&self, words: &str, code: i32) -> Value {
        self.write("pool.json", &self.1.to_string());
        let r = Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.path())
            .args(words.split_ascii_whitespace())
            .output()
            .unwrap();
        let out = String::from_utf8(r.stdout).unwrap();
        let err = String::from_utf8(r.stderr).unwrap();
        assert_eq!(r.status.code(), Some(code), "{words} {err} {out}");
        assert!(!out.contains("PRIVATE") && !err.contains("PRIVATE"));
        if code == 2 {
            return serde_json::from_str(&err).unwrap();
        }
        serde_json::from_str(&out).unwrap()
    }
    fn run(&self, words: &str) -> Value {
        self.command(words, 0)
    }
}

#[test]
fn updates_require_verification_and_use_the_same_ledger_and_pool_fingerprint() {
    let f = Setup::new();
    let initial = f.run("models");
    assert!(f.events().is_empty());
    assert!(initial["tracks"]["worker"]["model"].is_null());
    let first = f.run("models --refresh");
    assert_eq!(first["tracks"]["worker"]["candidate"], "example-1");
    f.command("plan mission.json --live", 2);
    f.run("models --refresh --if-due");
    assert_eq!(f.events(), "inventory\n");
    let pass = f.run("models --qualify --live");
    assert_eq!(pass["checks"]["worker"]["status"], "verified", "{pass}");
    assert_eq!(pass["tracks"]["worker"]["model"], "example-1");
    assert_eq!(pass["pool_sha256"], initial["pool_sha256"]);
    assert_eq!(
        f.run("models --live --qualify")["checks"]["worker"]["status"],
        "already_checked"
    );
    let plan = f.run("plan mission.json --live");
    assert_eq!(plan["pool_sha256"], initial["pool_sha256"]);
    assert_eq!(plan["models"]["worker"], "example-1");
    let output = f.run("run mission.json --live --id first");
    assert_eq!(output["status"], "verified");
    assert_eq!(f.run("status")["groups"]["shared"]["used"], 2);
    // Spool alone knows which model the worker follows, like status does.
    let status = f.run("status --all-in");
    let hello = f.run("")["summary"].to_string();
    assert!(
        hello.contains(status["message"].as_str().unwrap()),
        "{hello}"
    );
    assert_eq!(f.events().matches("call example-1").count(), 2);
    f.inventory("example-2", true);
    let update = f.run("models --refresh");
    assert_eq!(update["tracks"]["worker"]["model"], "example-1");
    assert_eq!(update["tracks"]["worker"]["candidate"], "example-2");
    assert_eq!(update["tracks"]["worker"]["pending"], true);
    f.write("fail", "");
    assert_eq!(
        f.run("models --live --qualify")["checks"]["worker"]["status"],
        "failed"
    );
    assert_eq!(
        f.run("models --live --qualify")["tracks"]["worker"]["model"],
        "example-1"
    );
    assert_eq!(f.events().matches("call example-2").count(), 1);
    fs::remove_file(f.path().join("fail")).unwrap();
    let promoted = f.run("models --live --qualify --resource worker --retry-failed");
    assert_eq!(promoted["tracks"]["worker"]["model"], "example-2");
    assert_eq!(f.run("status")["groups"]["shared"]["used"], 4);
    f.inventory("example-3", false);
    assert!(f.run("models --refresh")["tracks"]["worker"]["model"].is_null());
    f.command("plan mission.json", 2);
}

#[test]
fn maintenance_checks_a_new_model() {
    let f = Setup::new();
    f.run("upkeep configure --models --qualify");
    let pass = f.run("upkeep maintain --live --all-in");
    assert_eq!(pass["models"]["checks"]["worker"]["status"], "verified");
    assert_eq!(f.run("models")["tracks"]["worker"]["model"], "example-1");
}

#[test]
fn a_model_is_not_tried_when_checks_have_no_working_sandbox() {
    let mut f = Setup::new();
    let python = if cfg!(windows) { "python" } else { "python3" };
    f.1["check_inside"] = json!([python, "-c", "raise SystemExit(1)"]);
    let result = f.command("models --refresh --qualify --live", 2);
    assert!(result.to_string().contains("check_inside"), "{result}");
    assert_eq!(f.events().matches("call ").count(), 0);
    assert_eq!(f.run("status")["groups"]["shared"]["used"], 0);
}

#[test]
fn a_skipped_failed_check_names_the_command_that_retries_it() {
    let f = Setup::new();
    f.write("fail", "");
    let first = f.run("models --refresh --qualify --live");
    assert_eq!(first["checks"]["worker"]["status"], "failed", "{first}");
    fs::remove_file(f.path().join("fail")).unwrap();
    let skipped = f.run("models --qualify --live");
    let check = &skipped["checks"]["worker"];
    assert_eq!(check["status"], "failed", "{skipped}");
    assert_eq!(f.events().matches("call ").count(), 1);
    let next = check["next"].as_str().expect("a next step");
    assert!(next.contains("was not called again"), "{next}");
    let (_, words) = next.split_once("run: spool ").unwrap();
    let again = f.run(words);
    assert_eq!(again["checks"]["worker"]["status"], "verified", "{again}");
    assert_eq!(f.events().matches("call ").count(), 2);
}

#[test]
fn uncertain_qualifications_never_automatically_replay() {
    let f = Setup::new();
    f.write("lost", "");
    let status = f.run("models --refresh --qualify --live");
    let check = &status["checks"]["worker"];
    assert_eq!(check["status"], "uncertain");
    assert!(status["tracks"]["worker"]["model"].is_null());
    let retry = f.run("models --refresh --qualify --live --resource worker --retry-failed");
    assert_eq!(retry["checks"]["worker"]["status"], "held");
    assert_eq!(f.events().matches("call ").count(), 1);
    assert!(f.run("usage")["pending"][check["run"].as_str().unwrap()].is_object());
}

#[test]
fn untrusted_rows_never_resolve_as_worker_arguments() {
    let f = Setup::new();
    for rows in [
        json!(["fail"]),
        json!([{"id":"--model","channels":["stable"]}]),
        json!([{"id":"example-1","channels":["stable"]},{"id":"example-2","channels":["stable"]}]),
        json!([{"id":"example-1","channels":["stable"]},{"id":"example-1","channels":[]}]),
        json!([{"id":"example-1","channels":["stable"],"private":"PRIVATE"}]),
        json!([["example-1", ["stable"]]]),
    ] {
        f.write("models", &rows.to_string());
        let c = f.run("models --refresh --qualify --live");
        assert_eq!(c["sources"]["lab"]["failed"], true, "{c}");
        assert!(c["tracks"]["worker"]["model"].is_null());
    }
    f.inventory("other-1", false);
    let c = f.run("models --refresh --qualify --live");
    assert_eq!(c["sources"]["lab"]["fresh"], true);
    assert!(c["tracks"]["worker"]["candidate"].is_null());
    assert!(!f.events().contains("call"));
}

#[test]
fn missing_evidence_and_changed_pool_revoke_access_without_new_spending() {
    let mut f = Setup::new();
    let status = f.run("models --refresh --qualify --live");
    f.write("models", r#"["fail"]"#);
    let report = f.run("models --refresh");
    assert_eq!(report["sources"]["lab"]["failed"], true);
    assert_eq!(report["tracks"]["worker"]["model"], "example-1");
    let run = status["checks"]["worker"]["run"].as_str().unwrap();
    fs::remove_file(f.path().join(".spool/runs").join(run).join("record.json")).unwrap();
    assert!(f.run("models")["tracks"]["worker"]["model"].is_null());
    f.command("plan mission.json", 2);
    f.1["groups"]["shared"]["limit"] = json!(7);
    assert!(f.run("models")["tracks"]["worker"]["candidate"].is_null());
    assert_eq!(f.events().matches("call ").count(), 1);
}

#[test]
fn subscription_checks_require_permission_and_do_not_expand_model_scope() {
    let mut f = Setup::new();
    f.1["groups"]["shared"]["billing"] = json!("subscription");
    let r = f.run("models --refresh --qualify --live");
    assert_eq!(r["checks"]["worker"]["status"], "requires_permission");
    assert!(!f.events().contains("call"));
    let promoted = f.run("models --qualify --all-in --live");
    assert_eq!(promoted["tracks"]["worker"]["model"], "example-1");
    f.1["resources"]["worker"]["host"] = json!("peer");
    f.command("models", 2);
    f.1["resources"]["worker"]["host"] = Value::Null;
    f.1["groups"]["shared"]["billing"] = json!("api");
    f.command("models", 2);
    f.1["groups"]["shared"]["billing"] = json!("local");
    f.1["resources"]["worker"]["follow"]["active"] = json!({"model":"example-1"});
    f.command("models", 2);
}

#[test]
fn generated_kit_is_offline_and_shares_claude_limits() {
    let f = Setup::new();
    let setup=f.run("init team --track claude-cli,fable,codex,agy --connect claude,opus,fable,codex,agy --all-in --follow-models");
    assert_eq!(setup["contacted"], false);
    assert!(f.path().join("team/models.py").exists());
    let kit: Value =
        serde_json::from_slice(&fs::read(f.path().join("team/pool.json")).unwrap()).unwrap();
    assert_eq!(kit["resources"]["opus"]["group"], "claude");
    assert_eq!(kit["resources"]["opus"]["follow"]["channel"], "opus");
    assert_eq!(kit["resources"]["fable"]["windows"], json!(["fable"]));
    assert_eq!(kit["resources"]["agy"]["follow"]["channel"], "neon-low");
    assert_eq!(kit["model_sources"].as_object().unwrap().len(), 3);
    f.command(
        "init bad --track claude --connect opus --all-in --follow-models",
        2,
    );
    assert!(!f.path().join("bad").exists());
}

#[test]
fn selected_workers_poll_only_their_own_inventories() {
    let mut f = Setup::new();
    let mut source = f.1["model_sources"]["lab"].clone();
    source["command"][5] = json!("OTHER");
    f.1["model_sources"]["other"] = source;
    let mut spare = f.1["resources"]["worker"].clone();
    spare["follow"]["source"] = json!("other");
    f.1["resources"]["spare"] = spare;
    f.1["actions"]["spare"] = json!({"writer":"spare"});
    f.run("models --refresh");
    assert_eq!(f.events().matches("inventory").count(), 2);
    let r = f.run("models --refresh --qualify --live --resource worker");
    assert_eq!(f.events().matches("inventory").count(), 3);
    assert_eq!(r["checks"]["worker"]["status"], "verified", "{r}");
    assert_eq!(r["tracks"]["spare"]["candidate"], "example-1");
}

#[test]
fn inventories_of_disabled_workers_are_not_polled() {
    let mut f = Setup::new();
    let mut source = f.1["model_sources"]["lab"].clone();
    source["command"][5] = json!("OTHER");
    f.1["model_sources"]["other"] = source;
    let mut spare = f.1["resources"]["worker"].clone();
    spare["follow"]["source"] = json!("other");
    spare["disabled"] = json!(true);
    f.1["resources"]["spare"] = spare;
    f.1["actions"]["spare"] = json!({"writer":"spare"});
    let r = f.run("models --refresh");
    assert_eq!(r["tracks"]["worker"]["candidate"], "example-1", "{r}");
    assert_eq!(f.events().matches("inventory").count(), 1);
    f.1["resources"]["spare"]["disabled"] = json!(false);
    f.run("models --refresh");
    assert_eq!(f.events().matches("inventory").count(), 3);
}

#[test]
fn lost_evidence_is_replaced_by_one_new_qualification() {
    let f = Setup::new();
    let first = f.run("models --refresh --qualify --live");
    let run = first["checks"]["worker"]["run"].as_str().unwrap();
    fs::remove_file(f.path().join(".spool/runs").join(run).join("record.json")).unwrap();
    assert!(f.run("models")["tracks"]["worker"]["model"].is_null());
    let again = f.run("models --qualify --live");
    assert_eq!(again["checks"]["worker"]["status"], "verified", "{again}");
    assert_eq!(again["tracks"]["worker"]["model"], "example-1");
    assert_eq!(
        f.run("models --qualify --live")["checks"]["worker"]["status"],
        "already_checked"
    );
    assert_eq!(f.events().matches("call ").count(), 2);
}

#[test]
fn lost_evidence_for_a_newer_model_keeps_its_proven_predecessor() {
    let f = Setup::new();
    f.run("models --refresh --qualify --live");
    f.inventory("example-2", true);
    let newer = f.run("models --refresh --qualify --live");
    assert_eq!(newer["tracks"]["worker"]["model"], "example-2", "{newer}");
    let run = newer["checks"]["worker"]["run"].as_str().unwrap();
    fs::remove_file(f.path().join(".spool/runs").join(run).join("record.json")).unwrap();
    let report = f.run("models");
    assert_eq!(report["tracks"]["worker"]["model"], "example-1", "{report}");
    assert_eq!(report["tracks"]["worker"]["pending"], true);
    assert_eq!(
        f.run("plan mission.json --live")["models"]["worker"],
        "example-1"
    );
    // The predecessor must not hide that the newer model needs a new check.
    let again = f.run("models --qualify --live");
    assert_eq!(again["checks"]["worker"]["status"], "verified", "{again}");
    assert_eq!(again["tracks"]["worker"]["model"], "example-2");
    assert_eq!(f.events().matches("call example-1").count(), 1);
    assert_eq!(f.events().matches("call example-2").count(), 2);
}

#[test]
fn a_checked_model_moved_to_another_channel_is_revoked() {
    let f = Setup::new();
    let first = f.run("models --refresh --qualify --live");
    assert_eq!(first["tracks"]["worker"]["model"], "example-1", "{first}");
    let rows = json!([
        {"id":"example-2","channels":["stable"]},
        {"id":"example-1","channels":["preview"]}
    ]);
    f.write("models", &rows.to_string());
    let moved = f.run("models --refresh");
    assert_eq!(moved["sources"]["lab"]["failed"], false, "{moved}");
    assert_eq!(moved["tracks"]["worker"]["candidate"], "example-2");
    assert!(moved["tracks"]["worker"]["model"].is_null(), "{moved}");
    f.command("plan mission.json --live", 2);
    assert_eq!(f.events().matches("call ").count(), 1);
    let next = f.run("models --qualify --live");
    assert_eq!(next["tracks"]["worker"]["model"], "example-2", "{next}");
}

#[test]
fn no_inventory_name_can_select_fable_without_its_allowance() {
    let mut f = Setup::new();
    f.inventory("claude-fable-5", false);
    for prefix in ["c", "claude-", "claude-fable-5"] {
        f.1["resources"]["worker"]["follow"]["prefix"] = json!(prefix);
        f.command("models --refresh", 2);
    }
    assert!(f.events().is_empty());
    f.1["resources"]["worker"]["follow"]["prefix"] = json!("claude-sonnet-");
    let r = f.run("models --refresh");
    assert!(r["tracks"]["worker"]["candidate"].is_null(), "{r}");
}

#[test]
fn a_provider_path_cannot_select_fable_without_its_allowance() {
    let mut f = Setup::new();
    f.inventory("anthropic/claude-fable-5", false);
    for prefix in [
        "anthropic/",
        "anthropic/claude-",
        "anthropic/claude-fable-5",
        "router/anthropic/",
    ] {
        f.1["resources"]["worker"]["follow"]["prefix"] = json!(prefix);
        let error = f.command("models --refresh", 2).to_string();
        assert!(error.contains("separate fable allowance"), "{error}");
    }
    assert!(f.events().is_empty());
    f.1["resources"]["worker"]["follow"]["prefix"] = json!("anthropic/claude-sonnet-");
    let r = f.run("models --refresh");
    assert!(r["tracks"]["worker"]["candidate"].is_null(), "{r}");
    f.inventory("anthropic/claude-sonnet-5", false);
    let r = f.run("models --refresh");
    assert_eq!(
        r["tracks"]["worker"]["candidate"], "anthropic/claude-sonnet-5",
        "{r}"
    );
}

#[test]
fn tracked_worker_rejects_model_flag_as_program() {
    let mut f = Setup::new();
    f.1["resources"]["worker"]["command"] = json!(["--model", "legacy"]);
    f.command("models", 2);
}

#[test]
fn local_only_refresh_allows_selected_local_worker_with_remote_source() {
    let mut f = Setup::new();
    f.1["model_sources"]["remote"] = json!({"host":"peer","command":["echo","unused"]});
    let mut remote = f.1["resources"]["worker"].clone();
    remote["host"] = json!("peer");
    // A path of Windows is not a word that ssh passes on as it is.
    remote["command"] = json!(["echo", "--model", "unused"]);
    remote["follow"]["source"] = json!("remote");
    f.1["resources"]["remote"] = remote;
    f.1["actions"]["remote"] = json!({"writer":"remote"});
    f.command("models --refresh --local-only", 2);
    f.command(
        "models --refresh --local-only --qualify --live --resource remote",
        2,
    );
    let r = f.run("models --refresh --local-only --qualify --live --resource worker");
    assert_eq!(r["checks"]["worker"]["status"], "verified", "{r}");
    assert_eq!(f.events().matches("inventory").count(), 1);
}

#[test]
fn a_reviewed_model_that_does_not_match_names_the_next_step() {
    let f = Setup::new();
    let words = "models --qualify --live --resource worker --expect-model";
    let missing = f.command(&format!("{words} example-1"), 2).to_string();
    assert!(missing.contains("spool models --refresh"), "{missing}");
    f.run("models --refresh");
    let changed = f.command(&format!("{words} example-0"), 2).to_string();
    assert!(changed.contains("--expect-model example-1"), "{changed}");
    assert!(!f.events().contains("call"));
    let r = f.run(&format!("{words} example-1"));
    assert_eq!(r["checks"]["worker"]["status"], "verified", "{r}");
}

#[test]
fn an_unusable_expected_model_is_refused_before_any_inventory() {
    let mut f = Setup::new();
    let spare = f.1["resources"]["worker"].clone();
    f.1["resources"]["spare"] = spare;
    f.1["actions"]["spare"] = json!({"writer":"spare"});
    for words in [
        "--resource worker,spare --expect-model example-1",
        "--resource worker --expect-model example..1",
    ] {
        let words = format!("models --refresh --qualify --live {words}");
        let error = f.command(&words, 2).to_string();
        assert!(error.contains("review one model candidate"), "{error}");
        assert!(f.events().is_empty(), "{words}");
    }
}

#[test]
fn a_wrong_worker_is_named_with_the_workers_to_select() {
    let mut f = Setup::new();
    let mut spare = f.1["resources"]["worker"].clone();
    spare["disabled"] = json!(true);
    f.1["resources"]["spare"] = spare;
    f.1["actions"]["spare"] = json!({"writer":"spare"});
    let words = "models --refresh --qualify --live --resource";
    for id in ["wroker", "spare"] {
        let error = f.command(&format!("{words} {id}"), 2).to_string();
        let next = format!("Cannot check {id}, select an enabled, tracked worker: worker");
        assert!(error.contains(&next), "{error}");
        assert!(f.events().is_empty(), "{id}");
    }
    let r = f.run(&format!("{words} worker"));
    assert_eq!(r["checks"]["worker"]["status"], "verified", "{r}");
}

#[test]
fn a_paused_check_with_a_future_timestamp_is_due_again() {
    let f = Setup::new();
    let first = f.run("models --refresh --qualify --live");
    assert_eq!(first["checks"]["worker"]["status"], "verified", "{first}");
    let key = first["pool_sha256"].as_str().unwrap();
    let cache_path = f.path().join(".spool").join(format!("models-{key}.json"));
    let mut cache: Value = serde_json::from_slice(&fs::read(&cache_path).unwrap()).unwrap();
    let at = cache["attempts"]["worker"][0]["at"].as_u64().unwrap();
    cache["attempts"]["worker"][0]["status"] = json!("paused");
    fs::write(&cache_path, cache.to_string()).unwrap();
    let recent = f.run("models --refresh --if-due --qualify --live");
    assert_eq!(recent["checks"]["worker"]["status"], "paused", "{recent}");
    assert_eq!(f.events().matches("call ").count(), 1);
    // The clock was ahead when the pause was saved and has been corrected.
    cache["attempts"]["worker"][0]["at"] = json!(at + 3600);
    fs::write(&cache_path, cache.to_string()).unwrap();
    let again = f.run("models --refresh --if-due --qualify --live");
    assert_eq!(again["checks"]["worker"]["status"], "verified", "{again}");
    assert_eq!(f.events().matches("call ").count(), 2);
}

#[test]
fn a_passed_check_survives_a_stop_before_its_status_is_saved() {
    let f = Setup::new();
    let first = f.run("models --refresh --qualify --live");
    assert_eq!(first["checks"]["worker"]["status"], "verified", "{first}");
    let key = first["pool_sha256"].as_str().unwrap();
    let cache_path = f.path().join(".spool").join(format!("models-{key}.json"));
    let mut cache: Value = serde_json::from_slice(&fs::read(&cache_path).unwrap()).unwrap();
    cache["attempts"]["worker"][0]["status"] = json!("started");
    fs::write(&cache_path, cache.to_string()).unwrap();
    let report = f.run("models");
    assert_eq!(report["tracks"]["worker"]["model"], "example-1", "{report}");
    let again = f.run("models --qualify --live");
    assert_eq!(
        again["checks"]["worker"]["status"], "already_checked",
        "{again}"
    );
    // Without its record, an interrupted check proves nothing and is held.
    let run = first["checks"]["worker"]["run"].as_str().unwrap();
    fs::remove_file(f.path().join(".spool/runs").join(run).join("record.json")).unwrap();
    let held = f.run("models --qualify --live");
    assert_eq!(held["checks"]["worker"]["status"], "held", "{held}");
    assert!(held["tracks"]["worker"]["model"].is_null(), "{held}");
    assert_eq!(f.events().matches("call ").count(), 1);
}

#[test]
fn a_damaged_model_cache_names_the_file_and_the_next_step() {
    let f = Setup::new();
    let first = f.run("models --refresh");
    let name = format!("models-{}.json", first["pool_sha256"].as_str().unwrap());
    let cache_path = f.path().join(".spool").join(&name);
    fs::write(&cache_path, "{").unwrap();
    for words in ["models", "models --refresh --qualify --live"] {
        let error = f.command(words, 2).to_string();
        assert!(error.contains("Cannot read the model cache"), "{error}");
        assert!(error.contains(&name), "{error}");
        assert!(error.contains("spool models --refresh"), "{error}");
    }
    // Earlier attempts are never discarded without the operator.
    assert_eq!(fs::read_to_string(&cache_path).unwrap(), "{");
    assert_eq!(f.events(), "inventory\n");
    fs::remove_file(&cache_path).unwrap();
    let again = f.run("models --refresh");
    assert_eq!(again["tracks"]["worker"]["candidate"], "example-1");
}

#[test]
fn a_refresh_with_nothing_due_does_not_save_the_cache_again() {
    let f = Setup::new();
    let first = f.run("models --refresh");
    let key = first["pool_sha256"].as_str().unwrap();
    let cache_path = f.path().join(".spool").join(format!("models-{key}.json"));
    // Any save drops the leading blank line, so it marks an untouched file.
    let marked = format!("\n{}", fs::read_to_string(&cache_path).unwrap());
    let mut saves = 0;
    for _ in 0..3 {
        fs::write(&cache_path, &marked).unwrap();
        f.run("models --refresh --if-due");
        saves += usize::from(fs::read_to_string(&cache_path).unwrap() != marked);
    }
    assert_eq!(saves, 0);
    assert_eq!(f.events(), "inventory\n");
    f.inventory("example-2", true);
    f.run("models --refresh");
    assert_ne!(fs::read_to_string(&cache_path).unwrap(), marked);
    let saved = f.run("models");
    assert_eq!(saved["tracks"]["worker"]["candidate"], "example-2");
}

#[test]
fn refresh_recovers_from_a_future_cached_inventory_timestamp() {
    let f = Setup::new();
    let initial = f.run("models --refresh");
    let key = initial["pool_sha256"].as_str().unwrap();
    let cache_path = f.path().join(".spool").join(format!("models-{key}.json"));
    let mut cache: Value = serde_json::from_slice(&fs::read(&cache_path).unwrap()).unwrap();
    let observed = cache["sources"]["lab"]["last_good"]["observed_at"]
        .as_u64()
        .unwrap();
    cache["sources"]["lab"]["last_good"]["observed_at"] = json!(observed + 3600);
    fs::write(&cache_path, cache.to_string()).unwrap();
    let stale = f.run("models");
    assert_eq!(stale["sources"]["lab"]["fresh"], false);
    assert!(stale["tracks"]["worker"]["candidate"].is_null());
    let recovered = f.run("models --refresh");
    assert_eq!(recovered["sources"]["lab"]["failed"], false, "{recovered}");
    assert_eq!(recovered["sources"]["lab"]["fresh"], true, "{recovered}");
    assert_eq!(recovered["tracks"]["worker"]["candidate"], "example-1");
}

#[test]
fn qualification_proves_the_sandbox_once_across_multiple_workers() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let wrapper = "import pathlib,subprocess,sys; pathlib.Path(sys.argv[1]).open('a').write('1'); sys.exit(subprocess.call(sys.argv[2:]))";
    let proofs = |kit: &Setup| fs::read(kit.path().join("sandboxes")).unwrap().len();
    let mut single = Setup::new();
    single.1["check_inside"] = json!([
        python,
        "-I",
        "-S",
        "-c",
        wrapper,
        single.path().join("sandboxes")
    ]);
    let one_run = single.run("models --refresh --qualify --live");
    assert_eq!(
        one_run["checks"]["worker"]["status"], "verified",
        "{one_run}"
    );
    let one = proofs(&single);
    assert!(one > 0);

    let mut both = Setup::new();
    both.1["check_inside"] = json!([
        python,
        "-I",
        "-S",
        "-c",
        wrapper,
        both.path().join("sandboxes")
    ]);
    let spare = both.1["resources"]["worker"].clone();
    both.1["resources"]["spare"] = spare;
    both.1["actions"]["spare"] = json!({"writer":"spare"});
    let two_runs = both.run("models --refresh --qualify --live");
    assert_eq!(
        two_runs["checks"]["worker"]["status"], "verified",
        "{two_runs}"
    );
    assert_eq!(
        two_runs["checks"]["spare"]["status"], "verified",
        "{two_runs}"
    );
    let two = proofs(&both);
    assert!(two < one * 2, "one={one} two={two}");
}

#[test]
fn unavailable_workers_do_not_prove_the_sandbox() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let wrapper = "import pathlib,subprocess,sys; pathlib.Path(sys.argv[1]).open('a').write('sandbox\\n'); sys.exit(subprocess.call(sys.argv[2:]))";
    let mut f = Setup::new();
    f.1["groups"]["shared"]["limit"] = json!(1);
    f.1["check_inside"] = json!([
        python,
        "-I",
        "-S",
        "-c",
        wrapper,
        f.path().join("events")
    ]);
    let first = f.run("models --refresh --qualify --live");
    assert_eq!(
        first["checks"]["worker"]["status"], "verified",
        "{first}"
    );
    let before = f.events().matches("sandbox\n").count();
    assert!(before > 0);
    f.inventory("example-2", true);
    f.run("models --refresh");
    for _ in 0..3 {
        let skipped = f.run("models --qualify --live");
        assert_eq!(
            skipped["checks"]["worker"]["status"], "unavailable",
            "{skipped}"
        );
    }
    assert_eq!(f.events().matches("sandbox\n").count(), before);
}

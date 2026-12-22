//! Replay the generated numerical witnesses against real queue and ledger code.
//! All commands, permissions and source files are fixed by the test.
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

type Case = [u32; 7];

fn cli(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn replay(case: Case, first: &str, team_fits: bool) {
    let [r1, r2, w, slots, account, grant, repeat] = case;
    let total = r1 + r2 + w;
    let room = tempfile::tempdir().unwrap();
    let root = room.path();
    let group = |limit, slots| {
        json!({"billing":"subscription","slots":slots,"limit":limit,
                                     "expires_at":u64::MAX})
    };
    let reader = json!({"brief":"reviewed","edits":{}});
    let writer = json!({"brief":"repair","edits":{"code":"fixed"}});
    let resource = |group: &str, units, reply: &Value| {
        let command = if cfg!(windows) {
            json!([
                "python",
                "-I",
                "-S",
                "-c",
                "import sys; sys.stdout.write(sys.argv[1])",
                reply.to_string()
            ])
        } else {
            json!(["printf", "%s", reply.to_string()])
        };
        json!({
            "group":group, "units":units, "context_bytes":8192,
            "command":command
        })
    };
    let verify = if cfg!(windows) {
        json!([
            "python",
            "-I",
            "-S",
            "-c",
            "import pathlib,sys; sys.exit(pathlib.Path('code').read_bytes() != b'fixed')"
        ])
    } else {
        json!(["grep", "-qx", "fixed", "code"])
    };
    let mut pool = json!({
        "version":1,"default":"a",
        "groups":{"a":group(1,1),"b":group(1,1),"team":group(account,slots)},
        "windows":{"grant":{"kind":"expires","expires_at":u64::MAX,"limit":grant}},
        "resources":{"a":resource("a",1,&writer),"b":resource("b",1,&writer),
                     "r1":resource("team",r1,&reader),"w":resource("team",w,&writer)},
        "actions":{"a":{"writer":"a"},"b":{"writer":"b"},
                   "team":{"readers":["r1"],"writer":"w"}}
    });
    pool["groups"]["team"]["windows"] = json!(["grant"]);
    pool["groups"]["a"]["windows"] = json!(["grant"]);
    if repeat == 1 {
        pool["resources"]["w"]["windows"] = json!(["grant"]);
    }
    let mut allowed = vec!["r1", "w"];
    if r2 > 0 {
        pool["resources"]["r2"] = resource("team", r2, &reader);
        pool["actions"]["team"]["readers"] = json!(["r1", "r2"]);
        allowed.push("r2");
    }
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    fs::write(root.join("code"), "broken").unwrap();
    for (id, priority, resources, budget) in [
        ("flex", "1", vec!["a", "b"], 1),
        ("review", "0", allowed, total),
    ] {
        let job = json!({"version":1,"root":".","family":"fix","goal":id,
            "files":["code"],"writable":["code"],"allow_resources":resources,
            "timeout_ms":5000,"budget":budget,"verify":verify});
        let file = format!("{id}.json");
        fs::write(root.join(&file), job.to_string()).unwrap();
        cli(
            root,
            &["queue", "add", &file, "--id", id, "--priority", priority],
        );
    }
    let work = ["queue", "work", "--all-in", "--jobs", "2"];
    let report = cli(root, &work);
    let jobs = &cli(root, &["queue", "status", "--all"])["jobs"];
    assert_eq!(jobs[0]["writer"], first, "{case:?} {report}");
    assert_eq!(jobs[0]["status"], "verified", "{case:?} {report}");
    let charged = if team_fits { total } else { 0 };
    assert_eq!(report["units"], 1 + charged, "{case:?} {report}");
    assert_eq!(jobs[1]["units"], charged, "{case:?}");
    if team_fits {
        assert_eq!(jobs[1]["status"], "verified", "{case:?} {report}");
        assert_eq!(jobs[1]["writer"], "w");
        let record: Value =
            serde_json::from_slice(&fs::read(root.join(".spool/runs/q-flex/record.json")).unwrap())
                .unwrap();
        let placement = &record["events"][0]["detail"]["placement"];
        assert_eq!(placement["initial_action"], "a", "{case:?}");
        assert_eq!(placement["projected_jobs"], 2, "{case:?}");
        assert_eq!(placement["state_limit_reached"], false);
    } else {
        assert_eq!(jobs[1]["status"], "blocked", "{case:?}");
    }
    let usage = cli(root, &["usage"]);
    assert_eq!(usage["pending"], json!({}));
    assert_eq!(usage["groups"][first]["used"], 1);
    assert_eq!(
        usage["groups"]["team"]["remaining"],
        account - charged,
        "{case:?}"
    );
    assert_eq!(
        usage["windows"]["grant"]["remaining"],
        grant - charged - u32::from(first == "a"),
        "{case:?}"
    );
    assert_eq!(cli(root, &work)["finished"], 0, "{case:?}");
    assert_eq!(cli(root, &["usage"])["spent"], usage["spent"], "{case:?}");
}

#[test]
fn weighted_team_witnesses_and_single_step_controls() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/discover/team_cases.json");
    let cases: Vec<Case> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let mut covered = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for case in cases {
        let [r1, r2, w, slots, account, grant, repeat] = case;
        assert!(seen.insert(case), "duplicate witness {case:?}");
        assert!((1..=6).contains(&r1) && (1..=6).contains(&w));
        assert!(r2 == 0 || (r1 < r2 && r2 <= 6));
        assert!((1..=20).contains(&account) && (1..=20).contains(&grant));
        // Independent boundary equations. A needs one grant unit beyond
        // the team cost. B needs none. Missing slots or account units
        // block the team on both routes and restore the default A.
        let total = r1 + r2 + w;
        let mut control = case;
        let name = match (slots, account, grant, repeat) {
            (1, a, g, 0) if r2 == 0 && r1 < w && a == total + 1 && g == total => {
                control[5] += 1;
                replay(case, "b", true);
                replay(control, "a", true);
                "writer-reuse"
            }
            (1, a, g, 0) if r2 > 0 && a == total && g == total => {
                control[3] += 1;
                replay(case, "a", false);
                replay(control, "b", true);
                "parallel-slots"
            }
            (3, a, g, 0) if r1 < w && w < r2 && a == total + 1 && g == total => {
                control[5] += 1;
                replay(case, "b", true);
                replay(control, "a", true);
                "weighted-grant"
            }
            (3, a, g, 1) if r2 > 0 && w == 1 && a == total && g == total + 1 => {
                control[5] -= 1;
                replay(case, "a", true);
                replay(control, "b", true);
                "inherited-scope"
            }
            (2, a, g, 0) if r2 > 0 && w > r2 && a + 1 == total && g == total => {
                control[4] += 1;
                replay(case, "a", false);
                replay(control, "b", true);
                "account-short"
            }
            _ => panic!("not a team witness: {case:?}"),
        };
        covered.insert(name);
    }
    assert_eq!(covered.len(), 5, "covered {covered:?}");
}

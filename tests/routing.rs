//! Who gets a job, from what each agent lately needed. The earlier runs are
//! made up and every worker is an offline test double.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root, name = Path(__file__).parent, sys.argv[1]
job = json.load(sys.stdin)['goal'].splitlines()[0]
with (root/'calls').open('a') as log:
    log.write(' '.join([job, *sys.argv[1:]]) + '\n')
end = time.monotonic() + 15
while any((root/h).exists() for h in ('hold', 'hold-'+job, 'hold '+name)) and time.monotonic() < end:
    time.sleep(0.02)
if name == 'bad' or (root/'twice').exists() and (root/'calls').read_text().count(job + ' ') == 1:
    print(json.dumps(dict(brief='edit', edits={'code':'wrong'})))
    sys.exit()
if name == 'flaky':
    print('{"version":1,"status":"worker_stopped"}')
    sys.exit(68)
print(json.dumps(dict(brief='edit', edits={'code':'fixed'})))
"#;

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap().as_secs()
}

struct Fleet(tempfile::TempDir);

impl Fleet {
    /// One account with one slot for each name. The first is the default.
    fn new(names: &[&str]) -> Self {
        let fleet = Self(tempfile::tempdir().unwrap());
        let script = fleet.root().join("worker.py");
        fs::write(&script, WORKER).unwrap();
        fs::write(fleet.root().join("code"), "broken").unwrap();
        let (mut groups, mut resources, mut actions) = (json!({}), json!({}), json!({}));
        for name in names {
            groups[name] = json!({"billing":"subscription","limit":30,"slots":1});
            resources[name] = json!({"command":worker::command(&script, &[name]),"group":name,
                "units":1,"context_bytes":8192});
            actions[name] = json!({"writer":name});
        }
        let pool = json!({"version":1,"default":names[0],"groups":groups,
            "resources":resources,"actions":actions});
        fs::write(fleet.root().join("pool.json"), pool.to_string()).unwrap();
        fleet
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
        command.current_dir(self.root()).args(args);
        command.env_remove("SPOOL_WORKER");
        command
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn mission(&self, id: &str) {
        let mission = json!({"version":1,"family":"fix","goal":id,"root":".",
            "files":["code"],"writable":["code"],"timeout_ms":20000,"budget":2,
            "verify":["sh","-c","grep -qx fixed code"]});
        fs::write(self.root().join("m.json"), mission.to_string()).unwrap();
    }

    fn add(&self, id: &str) {
        self.mission(id);
        self.json(&["queue", "add", "m.json", "--id", id]);
    }

    /// Jobs that ended just now: who did them, how many seconds they took, and
    /// whether they went well.
    fn remember(&self, tries: &[(&str, u64, bool)]) {
        let line = |(n, (way, seconds, passed)): (usize, &(&str, u64, bool))| {
            let line = json!({"job":format!("earlier-{n}"),"family":"fix","way":way,"at":now(),
                "ms":seconds * 1000,"passed":passed});
            format!("{line}\n")
        };
        let lines: String = tries.iter().enumerate().map(line).collect();
        let dir = self.root().join(".spool/queue");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("results.jsonl"), lines).unwrap();
    }

    /// How busy each computer was just now, in hundredths of a percent, and
    /// what else is not as usual there.
    fn measured(&self, pool: &Value, computers: &[(&str, u16, Value)]) {
        let mut machines = json!({});
        for (name, busy, other) in computers {
            let mut sample = json!({"version":1,"platform":"linux","observed_at":now(),
                "sample_ms":200,"cpu_threads":8,"cpu_busy_bps":busy,"ram_total_bytes":2,
                "ram_available_bytes":1,"memory_pressure":"normal","pressure":"normal"});
            let other = other.as_object().unwrap().clone();
            sample.as_object_mut().unwrap().extend(other);
            machines[name] = json!({"scan_failed":false,"trend":[sample]});
        }
        let dir = self.root().join(".spool/inventory");
        fs::create_dir_all(&dir).unwrap();
        let file = format!("compute-{}.json", pool.as_str().unwrap());
        fs::write(dir.join(file), json!({"machines":machines}).to_string()).unwrap();
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root().join("calls")).unwrap_or_default()
    }

    /// Ask until the answer is what the test needs, or fail with the last one.
    fn until(&self, args: &[&str], ready: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = self.json(args);
            if ready(&seen) {
                return seen;
            }
            assert!(Instant::now() < end, "{seen}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}

const WORK: [&str; 7] = [
    "queue",
    "work",
    "--learn",
    "--jobs",
    "3",
    "--allow",
    "subscription",
];

#[test]
fn jobs_wait_for_a_busy_agent_that_would_still_be_first() {
    let f = Fleet::new(&["slow", "quick"]);
    f.remember(&[
        ("quick", 10, true),
        ("quick", 10, true),
        ("slow", 600, true),
        ("slow", 600, true),
    ]);
    for id in ["one", "two", "three"] {
        f.add(id);
    }
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    f.until(&["queue", "status", "one"], |j| {
        j["calling"]["workers"][0] == "quick"
    });
    // The others leave the slow agent alone, which has room, and say why. Each counts
    // the work of those before it, also when it comes later.
    let waits = |id, time: &str| {
        let job = f.until(&["queue", "status", id], |j| j["why"].is_string());
        assert_eq!(job["status"], "queued", "{job}");
        let why = job["why"].as_str().unwrap();
        let until = why.strip_prefix("Waits for quick, which is busy but should deliver in about ");
        let free = ", sooner than slow, which has room: 2 of 2 such jobs succeeded at about \
            10 min each.";
        let until = until.and_then(|rest| rest.strip_suffix(free));
        assert!(until.is_some_and(|t| t.ends_with(time)), "{why}");
    };
    waits("two", " s");
    waits("three", "3 min");
    f.add("four");
    waits("four", "5 min");
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    // Whoever waited goes in the order they came, and the drain leaves nobody.
    assert_eq!(f.calls(), "one quick\ntwo quick\nthree quick\nfour quick\n");
    let one = f.json(&["queue", "status", "one"]);
    assert_eq!(
        (&one["status"], &one["learned"]),
        (&json!("verified"), &json!(true))
    );
    let why = "quick goes first: 2 of 2 such jobs succeeded at about 10 s each, \
        slow 2 of 2 at about 10 min.";
    assert_eq!(one["why"], why);
    let run = fs::read(f.root().join(".spool/runs/q-one/record.json")).unwrap();
    let run: Value = serde_json::from_slice(&run).unwrap();
    assert_eq!(run["events"][0]["detail"]["why"], why);
}

/// The order in which one agent does these jobs, each with its kind and its priority.
/// It needs four times as long for logic as another one that has nothing left, and half as
/// long for docs.
fn in_turn(jobs: &[(&str, &str, &str)], first: Option<&str>) -> (Fleet, Vec<String>) {
    let f = Fleet::new(&["free", "gone"]);
    let path = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["gone"]["limit"] = json!(1);
    fs::write(&path, pool.to_string()).unwrap();
    f.mission("last");
    let mission = f.root().join("m.json");
    let edit = |key: &str, value: Value| {
        let mut m: Value = serde_json::from_slice(&fs::read(&mission).unwrap()).unwrap();
        m[key] = value;
        fs::write(&mission, m.to_string()).unwrap();
    };
    edit("allow_resources", json!(["gone"]));
    f.json(&["queue", "add", "m.json", "--id", "last"]);
    f.json(&WORK);
    let mut lines = String::new();
    for (family, way, seconds) in [
        ("logic", "free", 400),
        ("logic", "gone", 100),
        ("docs", "free", 100),
        ("docs", "gone", 200),
    ] {
        for (n, start) in ["", "improve-"]
            .iter()
            .flat_map(|start| [(0, start), (1, start)])
        {
            let line = json!({"job":format!("{start}{family}-{way}-{n}"),"at":now(),"way":way,
                "family":format!("{start}{family}"),"ms":seconds * 1000,"passed":true});
            lines += &format!("{line}\n");
        }
    }
    fs::write(f.root().join(".spool/queue/results.jsonl"), lines).unwrap();
    for (id, family, priority) in jobs {
        f.mission(id);
        edit("family", json!(family));
        f.json(&["queue", "add", "m.json", "--id", id, "--priority", priority]);
    }
    if let Some(id) = first {
        f.json(&["queue", "first", id]);
    }
    f.json(&WORK);
    let calls = f.calls();
    let calls = calls.lines().skip(1);
    let calls = calls.map(|line| line.strip_suffix(" free").unwrap().to_owned());
    let calls = calls.collect();
    (f, calls)
}

#[test]
fn a_free_agent_takes_the_job_that_it_does_best_compared_with_the_others() {
    let jobs = [
        ("one", "logic", "0"),
        ("two", "logic", "0"),
        ("three", "docs", "0"),
    ];
    let (f, calls) = in_turn(&jobs, None);
    assert_eq!(calls, ["three", "one", "two"]);
    let why = |id: &str| f.json(&["queue", "status", id])["why"].to_string();
    let said = "It goes before one, which this agent does less well.";
    assert!(why("three").contains(said), "{}", why("three"));
    assert!(!why("one").contains("It goes before"), "{}", why("one"));
}

#[test]
fn nothing_goes_before_what_somebody_put_in_order() {
    let ids = |jobs: &[(&str, &str, &str)], first| in_turn(jobs, first).1;
    // More urgent, put first, and the order in which a loop wants its changes.
    let urgent = [("one", "logic", "1"), ("two", "docs", "0")];
    assert_eq!(ids(&urgent, None), ["one", "two"]);
    let plain = [("one", "logic", "0"), ("two", "docs", "0")];
    assert_eq!(ids(&plain, Some("one")), ["one", "two"]);
    let looped = [("one", "improve-logic", "0"), ("two", "improve-docs", "0")];
    assert_eq!(ids(&looped, None), ["one", "two"]);
    // Another one can still go before what a loop writes.
    let both = [looped[0], looped[1], ("three", "docs", "0")];
    assert_eq!(ids(&both, None), ["three", "one", "two"]);
}

#[test]
fn a_job_lets_no_more_than_twelve_others_go_first() {
    let names: Vec<_> = (0..14).map(|n| format!("docs-{n:02}")).collect();
    let docs = names.iter().map(|id| (id.as_str(), "docs", "0"));
    let jobs: Vec<_> = [("logic", "logic", "0")].into_iter().chain(docs).collect();
    let mut order: Vec<_> = names.iter().map(String::as_str).collect();
    order.insert(12, "logic");
    assert_eq!(in_turn(&jobs, None).1, order);
}

#[test]
fn what_the_loop_writes_starts_at_once_on_a_free_plan() {
    // Who gets the second job while the quick one is busy.
    let second = |family: &str, priority: &str, billing: &str, slow: &[bool]| {
        let f = Fleet::new(&["slow", "quick"]);
        let path = f.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        pool["groups"]["slow"]["billing"] = json!(billing);
        fs::write(&path, pool.to_string()).unwrap();
        let quick = [("quick", 10, true), ("quick", 10, true)];
        let slow = slow.iter().map(|passed| ("slow", 600, *passed));
        f.remember(&quick.into_iter().chain(slow).collect::<Vec<_>>());
        // Both the results and the jobs are of this kind.
        let results = f.root().join(".spool/queue/results.jsonl");
        let kind =
            |text: String| text.replace(r#""family":"fix""#, &format!(r#""family":"{family}""#));
        fs::write(&results, kind(fs::read_to_string(&results).unwrap())).unwrap();
        for id in ["one", "two"] {
            f.mission(id);
            let mission = f.root().join("m.json");
            fs::write(&mission, kind(fs::read_to_string(&mission).unwrap())).unwrap();
            f.json(&["queue", "add", "m.json", "--id", id, "--priority", priority]);
        }
        fs::write(f.root().join("hold"), "").unwrap();
        let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
        let job = f.until(&["queue", "status", "two"], |job| job["why"].is_string());
        fs::remove_file(f.root().join("hold")).unwrap();
        assert!(work.wait().unwrap().success());
        let calls = f.calls();
        assert!(calls.contains("one quick\n"), "{calls}");
        let waited = job["why"].as_str().unwrap().starts_with("Waits for quick");
        let who = if waited { "quick" } else { "slow" };
        assert!(calls.contains(&format!("two {who}\n")), "{job} {calls}");
        who
    };
    let (good, half) = (&[true; 2][..], &[true, true, true, false, false, false][..]);
    assert_eq!(second("improve-rs", "0", "subscription", good), "slow");
    assert_eq!(second("improve", "0", "subscription", half), "slow");
    // Somebody waits for these: a person, and the change that a judge reads.
    assert_eq!(second("fix", "0", "subscription", good), "quick");
    assert_eq!(second("improve-rs", "1", "subscription", good), "quick");
    // An agent that mostly fails would only make the work twice.
    let bad = &[true, false, false, false, false][..];
    assert_eq!(second("improve-rs", "0", "subscription", bad), "quick");
    // A model of your own loses nothing when it rests.
    assert_eq!(second("improve-rs", "0", "local", good), "quick");
}

#[test]
fn a_job_stops_waiting_for_a_call_that_hangs() {
    let f = Fleet::new(&["slow", "quick"]);
    f.remember(&[("quick", 1, true), ("slow", 5, true)].repeat(2));
    for id in ["one", "two"] {
        f.add(id);
    }
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    let two = ["queue", "status", "two"];
    let job = f.until(&two, |job| job["why"].is_string());
    assert!(job["why"].as_str().unwrap().starts_with("Waits for quick"));
    f.until(&two, |job| job["calling"]["workers"][0] == "slow");
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    assert_eq!(f.calls(), "one quick\ntwo slow\n");
}

#[test]
fn an_agent_that_keeps_stopping_goes_after_the_others() {
    let f = Fleet::new(&["flaky", "steady"]);
    // The default gives up at once, so counting only its time would favor it.
    let both = [("flaky", 1, false), ("steady", 60, true)];
    f.remember(&both.repeat(5));
    f.add("fix");
    f.json(&WORK);
    let job = f.json(&["queue", "status", "fix"]);
    assert_eq!(
        (&job["status"], &job["units"]),
        (&json!("verified"), &json!(1))
    );
    assert_eq!(f.calls(), "fix steady\n");
    let why = "steady goes first: 5 of 5 such jobs succeeded at about 60 s each, \
        flaky 0 of 5 at about 1 s.";
    assert_eq!(job["why"], why);
}

#[test]
fn a_replay_lets_stand_ins_do_what_the_agents_did() {
    let f = Fleet::new(&["flaky", "steady"]);
    f.add("fix");
    f.json(&["queue", "work", "--all-in", "--allow", "subscription"]);
    let calls = "fix flaky\nfix steady\n";
    assert_eq!(f.calls(), calls);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/replay.py");
    let python = if cfg!(windows) { "python" } else { "python3" };
    let out = Command::new(python)
        .args(["-I", "-S", "-B"])
        .arg(script)
        .arg(f.root())
        .args([env!("CARGO_BIN_EXE_spool"), "--speed", "1000"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let seen: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (&seen["fix"]["jobs"], &seen["fix"]["checked"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(seen["fix"]["calls"], json!({"flaky":1,"steady":1}));
    assert_eq!(f.calls(), calls, "no agent is asked again");
}

#[test]
fn a_job_that_only_lacks_a_free_agent_is_not_blocked() {
    let f = Fleet::new(&["only"]);
    for id in ["one", "two"] {
        f.add(id);
    }
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    let two = ["queue", "status", "two"];
    let job = f.until(&two, |job| {
        job["why"].is_string() || job["status"] == "blocked"
    });
    assert_eq!(
        (&job["status"], &job["why"]),
        (&json!("queued"), &json!("Everyone who may do it is busy."))
    );
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    assert_eq!(f.json(&two)["status"], "verified");
}

#[test]
fn a_job_that_cannot_start_any_more_says_no_longer_what_it_waited_for() {
    let f = Fleet::new(&["slow", "quick"]);
    f.remember(&[("quick", 10, true), ("slow", 600, true)].repeat(2));
    for id in ["one", "two"] {
        f.add(id);
    }
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    let two = ["queue", "status", "two"];
    f.until(&two, |job| job["why"].is_string());
    f.json(&["pool", "--off", "slow", "--off", "quick"]);
    let job = f.until(&two, |job| job["status"] == "blocked");
    let nobody =
        "Nobody can take this job now.\n  quick: quick is turned off\n  slow: slow is turned off";
    assert_eq!(
        (&job["reason"], &job["why"]),
        (&json!("no_agent_allowed"), &json!(nobody))
    );
    // The list has no room for that, so it says where to read it.
    assert_eq!(
        f.json(&["queue", "status"])["more"],
        "spool queue status ID"
    );
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    let gone = f.json(&["queue", "cancel", "two"]);
    assert_eq!(
        (&gone["status"], &gone["why"]),
        (&json!("cancelled"), &Value::Null)
    );
}

#[test]
fn if_nobody_can_take_a_job_those_who_are_on_say_why() {
    let f = Fleet::new(&["a", "b", "template"]);
    f.mission("job");
    let off = |name: &str| {
        f.change("pool.json", |pool| {
            pool["resources"][name]["disabled"] = json!(true)
        })
    };
    let refused = |args: &[&str]| {
        let args = [&["plan", "m.json"], args].concat();
        let out = f.command(&args).output().unwrap();
        assert!(!out.status.success());
        let said: Value = serde_json::from_slice(&out.stderr).unwrap();
        said["error"].as_str().unwrap().to_owned()
    };
    off("template");
    let ask = "It needs your permission: --allow subscription, or --all-in for all";
    assert_eq!(
        refused(&[]),
        format!("Nobody can take this job now.\n  a: {ask}\n  b: {ask}")
    );
    assert_eq!(
        refused(&["--action", "b"]),
        format!("b cannot take this job now: {ask}")
    );
    let allowed = ["--allow", "subscription"];
    let plan = f.json(&[&["plan", "m.json"][..], &allowed].concat());
    assert_eq!(plan["excluded"], json!({}));
    off("b");
    f.change("pool.json", |pool| {
        pool["windows"] = json!({"week":{"kind":"observed","limit":100,"max_age_seconds":300}});
        pool["groups"]["a"]["windows"] = json!(["week"]);
    });
    assert_eq!(
        refused(&allowed),
        "Nobody can take this job now.\n  a: nobody has read yet how much is left of week\n\
         spool usage --refresh says why a reading is missing."
    );
    f.change("pool.json", |pool| {
        pool["collectors"] = json!({"claude":{"command":["false"],"windows":["week"]}});
    });
    let read = f.command(&["usage", "--refresh"]).status().unwrap();
    assert!(!read.success());
    assert_eq!(
        refused(&allowed),
        "Nobody can take this job now.\n  a: how much is left of week could not be read. It did \
         not say why. See who is signed in with spool access --refresh, or run its command from \
         pool.json yourself."
    );
    // A job that asks for somebody by name learns that this one is off.
    f.change("m.json", |m| m["allow_resources"] = json!(["b"]));
    let on = "To switch one on, name it with spool pool --connect, or take \
              \"disabled\" from it in pool.json.";
    assert_eq!(
        refused(&allowed),
        format!(
            "Nobody can take this job now.\n  a: outside mission allowlist: a\n  \
             b: resource disabled: b\n{on}"
        )
    );
    f.change("m.json", |m| m["allow_resources"] = json!([]));
    // Here one is on, but every action also needs one that is not.
    f.change("pool.json", |pool| {
        pool["actions"]["a"]["readers"] = json!(["template"])
    });
    let said = refused(&allowed);
    assert!(
        said.starts_with("Nobody can take this job now.\n  a: resource disabled: template\n"),
        "{said}"
    );
    off("a");
    let said = refused(&allowed);
    assert_eq!(
        said,
        format!("Every worker in the pool is switched off. {on}")
    );
}

/// What a case changes in the pool and in the mission.
type Change = fn(&mut Value, &mut Value);

#[test]
fn every_choice_is_told_in_one_sentence() {
    let f = Fleet::new(&["b", "a", "c"]);
    let read = |name| -> Value {
        serde_json::from_slice(&fs::read(f.root().join(name)).unwrap()).unwrap()
    };
    f.mission("job");
    let (pool, mission) = (read("pool.json"), read("m.json"));
    let plan = |args: &[&str], change: Change| {
        let (mut pool, mut mission) = (pool.clone(), mission.clone());
        change(&mut pool, &mut mission);
        fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
        fs::write(f.root().join("m.json"), mission.to_string()).unwrap();
        f.json(&[&["plan", "m.json", "--allow", "subscription"], args].concat())
    };
    let cases: [(&str, &[&str], Change); 13] = [
        ("b is the usual first choice.", &[], |_, _| {}),
        (
            "a draws on a plan that is already paid for, b does not.",
            &[],
            |pool, mission| {
                pool["groups"]["b"]["billing"] = json!("local");
                mission["allow_resources"] = json!(["a", "b"]);
            },
        ),
        (
            "b steps in because no plan can take this job now.",
            &[],
            |pool, _| {
                pool["groups"]["b"]["billing"] = json!("local");
                pool["groups"]["a"]["limit"] = json!(0);
                pool["groups"]["c"]["limit"] = json!(0);
            },
        ),
        ("b is the usual first choice.", &[], |pool, _| {
            pool["groups"]["b"]["billing"] = json!("local");
            pool["groups"]["b"]["spare"] = json!(false);
        }),
        ("Only b can start this job now.", &[], |pool, mission| {
            pool["groups"]["b"]["billing"] = json!("local");
            mission["allow_resources"] = json!(["b"]);
        }),
        (
            "c goes first because its allowance resets soonest.",
            &[],
            |pool, _| {
                pool["groups"]["c"]["expires_at"] = json!(4_102_444_800_u64);
            },
        ),
        ("Only a can start this job now.", &[], |_, mission| {
            mission["allow_resources"] = json!(["a"]);
        }),
        (
            "a and c suit this job equally, and a comes first by name.",
            &[],
            |_, mission| {
                mission["allow_resources"] = json!(["a", "c"]);
            },
        ),
        ("c costs 1 unit, a costs 2.", &[], |pool, mission| {
            pool["resources"]["a"]["units"] = json!(2);
            mission["allow_resources"] = json!(["a", "c"]);
        }),
        (
            "a draws on a plan that is already paid for, b does not.",
            &["--all-in", "--allow", "api"],
            |pool, mission| {
                pool["groups"]["b"]["billing"] = json!("api");
                mission["allow_resources"] = json!(["a", "b"]);
            },
        ),
        (
            "c has more allowance to use up soon than a.",
            &["--all-in"],
            |pool, mission| {
                for (name, limit) in [("a", 30), ("c", 60)] {
                    pool["groups"][name]["expires_at"] = json!(4_102_444_800_u64);
                    pool["groups"][name]["limit"] = json!(limit * 1_000_000);
                }
                mission["allow_resources"] = json!(["a", "c"]);
            },
        ),
        ("c was asked for by name.", &["--action", "c"], |_, _| {}),
        ("c is what the planner chose.", &["--planner"], |pool, _| {
            pool["planner"] = json!(["sh", "-c", r#"cat >/dev/null; echo '{"action":"c"}'"#]);
        }),
    ];
    for (why, args, change) in cases {
        let plan = plan(args, change);
        assert_eq!(plan["why"], why);
        assert!(why.contains(plan["action"].as_str().unwrap()), "{plan}");
    }
    // What a policy and the load of a computer say belongs to one exact pool.
    let sha = plan(&[], |_, _| {})["pool_sha256"].clone();
    let policy = json!({"version":1,"pool_sha256":sha,"routes":{"fix":"c"}});
    fs::write(f.root().join("policy.json"), policy.to_string()).unwrap();
    let sent = plan(&["--policy", "policy.json"], |_, _| {});
    assert_eq!(sent["why"], "c is where the policy sends this kind of job.");

    let two_computers: Change = |pool, mission| {
        for name in ["a", "b"] {
            pool["groups"][name]["billing"] = json!("local");
        }
        pool["resources"]["a"]["host"] = json!("box");
        pool["resources"]["a"]["command"] = json!(["worker"]);
        mission["allow_resources"] = json!(["a", "b"]);
    };
    let sha = plan(&["--allow", "ssh"], two_computers)["pool_sha256"].clone();
    f.measured(&sha, &[("local", 9000, json!({})), ("box", 0, json!({}))]);
    let moved = plan(&["--allow", "ssh"], two_computers);
    let room = "a goes first because its computer has room, and that of b is busy.";
    assert_eq!(moved["why"], room);
}

#[test]
fn a_busy_computer_gets_less_but_no_plan_and_no_money_is_lost_for_it() {
    let f = Fleet::new(&["b", "a"]);
    f.mission("job");
    let pool: Value =
        serde_json::from_slice(&fs::read(f.root().join("pool.json")).unwrap()).unwrap();
    let (busy, room) = (json!({"load_1m":8.5}), json!({"load_1m":8.0}));
    let soonest = "b goes first because its allowance resets soonest.";
    let elsewhere = "a goes first because its computer has room, and that of b is busy.";
    // When the plan here ends, who pays for the other one, and how busy both computers are.
    for (hours, billing, here, there, why) in [
        (5, "subscription", &busy, &room, elsewhere),
        (5, "subscription", &room, &room, soonest),
        (5, "subscription", &busy, &busy, soonest),
        (1, "subscription", &busy, &room, soonest),
        (5, "api", &busy, &room, soonest),
        (
            11,
            "api",
            &busy,
            &room,
            "a goes first because its allowance resets soonest.",
        ),
    ] {
        let mut pool = pool.clone();
        pool["groups"]["b"]["expires_at"] = json!(now() + hours * 3600);
        pool["groups"]["a"]["expires_at"] = json!(now() + 9 * 3600);
        pool["groups"]["a"]["billing"] = json!(billing);
        pool["resources"]["a"]["host"] = json!("box");
        pool["resources"]["a"]["command"] = json!(["worker"]);
        fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
        for all in [&[][..], &["--all-in"]] {
            let allowed = ["--allow", "ssh,subscription,api"];
            let plan = || f.json(&[&["plan", "m.json"], &allowed[..], all].concat());
            let sha = plan()["pool_sha256"].clone();
            f.measured(
                &sha,
                &[("local", 0, here.clone()), ("box", 0, there.clone())],
            );
            assert_eq!(
                plan()["why"],
                why,
                "{hours} {billing} {here} {there} {all:?}"
            );
        }
    }
}

/// A cap says how much a paid key may cost at most. Nobody loses what is left of it.
#[test]
fn a_cap_does_not_send_work_to_a_paid_key_before_a_plan() {
    let f = Fleet::new(&["plan", "key"]);
    f.mission("job");
    let day = json!({"kind":"periodic","limit":20,"seconds":86_400});
    // It begins now. One by the calendar can have less left than the grant.
    let week = json!({"kind":"periodic","limit":500,"seconds":604_800,"anchor":now()});
    let grant = json!({"kind":"expires","limit":20,"expires_at":now() + 3600});
    f.change("pool.json", |pool| {
        pool["groups"]["key"]["billing"] = json!("api");
    });
    for (own, first) in [(None, "plan"), (Some(&day), "plan"), (Some(&grant), "key")] {
        // The plan has a week, or it is a model of one's own without any limit.
        for billing in ["subscription", "local"] {
            f.change("pool.json", |pool| {
                pool["windows"] = json!({"week":week});
                pool["groups"]["plan"]["billing"] = json!(billing);
                pool["groups"]["plan"]["windows"] = match billing {
                    "local" => json!([]),
                    _ => json!(["week"]),
                };
                pool["groups"]["key"]["windows"] = json!([]);
                if let Some(own) = own {
                    pool["windows"]["own"] = own.clone();
                    pool["groups"]["key"]["windows"] = json!(["own"]);
                }
            });
            for all in [&[][..], &["--all-in"]] {
                let allowed = ["plan", "m.json", "--allow", "subscription,api"];
                let plan = f.json(&[&allowed[..], all].concat());
                assert_eq!(plan["action"], first, "{own:?} {billing} {all:?} {plan}");
            }
        }
    }
}

#[test]
fn between_equals_goes_first_who_needed_less_time_for_such_work() {
    let f = Fleet::new(&["usual", "a", "b"]);
    let path = f.root().join("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["groups"]["usual"]["limit"] = json!(0);
    fs::write(&path, pool.to_string()).unwrap();
    f.remember(&[
        ("a", 20, true),
        ("a", 20, true),
        ("b", 14, true),
        ("b", 14, true),
    ]);
    f.add("one");
    f.json(&["queue", "work", "--allow", "subscription", "--learn"]);
    assert_eq!(f.calls(), "one b\n");
    let why = "b goes first: 2 of 2 such jobs succeeded at about 14 s each, \
        a 2 of 2 at about 20 s.";
    assert_eq!(f.json(&["queue", "status", "one"])["why"], why);
}

#[test]
fn without_learning_the_usual_order_decides_and_says_so() {
    let f = Fleet::new(&["slow", "quick"]);
    f.remember(&[
        ("quick", 10, true),
        ("slow", 600, true),
        ("slow", 600, true),
    ]);
    f.add("one");
    f.json(&["queue", "work", "--allow", "subscription"]);
    assert_eq!(f.calls(), "one slow\n");
    let job = f.json(&["queue", "status", "one"]);
    assert_eq!(job["why"], "slow is the usual first choice.");
    f.mission("two");
    let plan = f.json(&["plan", "m.json", "--allow", "subscription"]);
    assert_eq!(
        (&plan["action"], &plan["why"]),
        (&json!("slow"), &job["why"])
    );
}

/// Agents of which `own` runs a model on this computer. The others have plans.
fn spare(names: &[&str]) -> Fleet {
    let f = Fleet::new(names);
    f.change("pool.json", |pool| {
        pool["groups"]["own"]["billing"] = json!("local");
    });
    f
}

#[test]
fn a_model_of_ones_own_takes_only_what_no_plan_can() {
    for learn in [true, false] {
        let f = spare(&["own", "plan"]);
        // Being quicker does not change that.
        f.remember(&[("own", 1, true), ("plan", 600, true)].repeat(2));
        for id in ["one", "two"] {
            f.add(id);
        }
        fs::write(f.root().join("hold"), "").unwrap();
        let mut args = WORK.to_vec();
        args.retain(|arg| learn || *arg != "--learn");
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        let why = |id| f.json(&["queue", "status", id])["why"].clone();
        let job = f.until(&["queue", "status", "two"], |job| job["why"].is_string());
        assert_eq!(job["status"], "queued");
        let waits = "Waits for plan, which is only busy. own steps in when no plan can take it.";
        assert_eq!(job["why"], waits);
        fs::remove_file(f.root().join("hold")).unwrap();
        assert!(work.wait().unwrap().success());
        assert_eq!(f.calls(), "one plan\ntwo plan\n");
        f.json(&["pool", "--off", "plan"]);
        f.add("three");
        f.json(&args);
        assert_eq!(f.calls(), "one plan\ntwo plan\nthree own\n");
        let steps_in = "own steps in because no plan can take this job now.";
        assert_eq!(why("three"), steps_in);
    }
}

#[test]
fn a_model_of_ones_own_works_like_a_plan_where_the_pool_says_so() {
    let f = spare(&["own", "plan"]);
    f.mission("plan");
    let sha = || f.json(&["plan", "m.json", "--allow", "subscription"])["pool_sha256"].clone();
    let before = sha();
    f.change("pool.json", |pool| {
        pool["groups"]["own"]["spare"] = json!(false);
    });
    assert_eq!(sha(), before, "jobs that wait stay valid");
    for id in ["one", "two"] {
        f.add(id);
    }
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    f.until(&["queue", "status", "two"], |job| {
        job["calling"].is_object()
    });
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    let calls = f.calls();
    let mut calls: Vec<_> = calls.lines().collect();
    calls.sort();
    assert_eq!(calls, ["one own", "two plan"]);
}

#[test]
fn a_model_of_ones_own_waits_until_its_computer_has_room() {
    let f = spare(&["own", "plan"]);
    f.json(&["pool", "--off", "plan"]);
    f.mission("one");
    let sha = f.json(&["plan", "m.json", "--allow", "subscription"])["pool_sha256"].clone();
    f.add("one");
    for (busy, other) in [
        (9000, json!({})),
        (100, json!({"memory_pressure":"elevated"})),
        (100, json!({"memory_pressure":"critical"})),
        (100, json!({"on_battery":true})),
    ] {
        f.measured(&sha, &[("local", busy, other.clone())]);
        f.json(&WORK);
        let job = f.json(&["queue", "status", "one"]);
        assert_eq!(job["status"], "queued", "{busy} {other}");
        assert_eq!(
            job["why"],
            "Waits until the computer of own has room for it."
        );
    }
    assert_eq!(f.calls(), "");
    f.measured(&sha, &[("local", 8900, json!({"on_battery":false}))]);
    f.json(&WORK);
    assert_eq!(f.calls(), "one own\n");
}

impl Fleet {
    /// A job that only has to leave less code, as the check says that the loop
    /// gives it. A stand-in for `spool prove` looks at the answer.
    fn add_small(&self, id: &str) {
        fs::write(self.root().join("prove"), "grep -qx fixed code").unwrap();
        self.mission(id);
        self.change("m.json", |mission| {
            mission["files"] = json!(["code", "prove"]);
            mission["verify"] = json!(["sh", "prove", "--shorter", "--", "test"]);
            mission["attempts"] = json!(2);
        });
        self.json(&["queue", "add", "m.json", "--id", id]);
    }
}

#[test]
fn a_model_of_ones_own_is_no_help_for_a_plan_that_is_only_busy() {
    let f = spare(&["plan", "own"]);
    // Somebody else keeps the plan busy, not this shift.
    f.mission("theirs");
    fs::write(f.root().join("hold-theirs"), "").unwrap();
    let theirs = ["run", "m.json", "--id", "x", "--allow", "subscription"];
    let mut theirs = f.command(&theirs).stdout(Stdio::null()).spawn().unwrap();
    f.wait("calls");
    f.add("one");
    f.add_small("small");
    let all_in = ["queue", "work", "--all-in"];
    f.json(&all_in);
    for id in ["one", "small"] {
        let job = f.json(&["queue", "status", id]);
        assert_eq!(job["status"], "queued", "{job}");
        let waits = "Waits for plan, which is only busy. own steps in when no plan can take it.";
        assert_eq!(job["why"], waits);
    }
    fs::remove_file(f.root().join("hold-theirs")).unwrap();
    assert!(theirs.wait().unwrap().success());
    f.json(&all_in);
    assert_eq!(f.calls(), "theirs plan\none plan\nsmall plan\n");

    // A plan that rests is another matter.
    f.change(".spool/capacity.json", |ledger| {
        ledger["cooldowns"] = json!({"plan":now() + 3600});
    });
    f.add("two");
    f.json(&all_in);
    assert!(f.calls().ends_with("two own\n"), "{}", f.calls());

    // So is one that nobody can reach.
    f.change("pool.json", |pool| {
        for name in ["plan", "own"] {
            pool["resources"][name]["probe"] = json!(true);
        }
    });
    f.change(".spool/capacity.json", |ledger| {
        ledger["cooldowns"] = json!({});
    });
    fs::write(f.root().join("plan.offline"), "").unwrap();
    f.add("three");
    f.json(&["queue", "work", "--all-in", "--live"]);
    assert!(f.calls().ends_with("three own\n"), "{}", f.calls());
}

#[test]
fn models_of_ones_own_work_one_at_a_time_on_each_computer() {
    for (spare_too, at_once) in [(true, 1), (false, 3)] {
        let f = spare(&["plan", "own", "other"]);
        f.change("pool.json", |pool| {
            pool["groups"]["own"]["slots"] = json!(2);
            pool["groups"]["other"]["billing"] = json!("local");
            for name in ["own", "other"] {
                pool["groups"][name]["spare"] = json!(spare_too);
            }
        });
        f.json(&["pool", "--off", "plan"]);
        for id in ["one", "two", "three"] {
            f.add(id);
        }
        fs::write(f.root().join("hold"), "").unwrap();
        let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
        f.until(&["queue", "status", "three"], |_| {
            let jobs = ["one", "two", "three"].map(|id| f.json(&["queue", "status", id]));
            let count = |is: fn(&&Value) -> bool| jobs.iter().filter(is).count();
            let wait = count(|job| job["why"] == "Everyone who may do it is busy.");
            count(|job| job["calling"].is_object()) == at_once && wait == 3 - at_once
        });
        fs::remove_file(f.root().join("hold")).unwrap();
        assert!(work.wait().unwrap().success());
        assert_eq!(f.calls().lines().count(), 3);
    }
}

#[test]
fn a_plan_that_is_back_takes_over_what_a_model_of_ones_own_got_wrong() {
    // Of several plans it is the usual one, or the best that is known.
    for (learn, plan) in [(None, "other"), (Some("--learn"), "quick")] {
        let f = spare(&["other", "own", "quick"]);
        f.remember(&[("other", 15, true), ("own", 1, true), ("quick", 10, true)].repeat(2));
        for file in ["twice", "hold own"] {
            fs::write(f.root().join(file), "").unwrap();
        }
        f.json(&["pool", "--off", "other", "--off", "quick"]);
        f.mission("one");
        f.change("m.json", |mission| mission["attempts"] = json!(2));
        f.json(&["queue", "add", "m.json", "--id", "one"]);
        let args = ["queue", "work", "--all-in"].into_iter().chain(learn);
        let args = args.collect::<Vec<_>>();
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        f.wait("calls");
        f.json(&["pool", "--on", "other", "--on", "quick"]);
        fs::remove_file(f.root().join("hold own")).unwrap();
        assert!(work.wait().unwrap().success());
        assert_eq!(f.calls(), format!("one own\none {plan}\n"));
        assert_eq!(f.json(&["queue", "status", "one"])["status"], "verified");
    }
}

#[test]
fn a_job_in_hand_goes_to_a_model_of_ones_own_only_when_no_plan_is_left() {
    for plan_left in [true, false] {
        let f = spare(&["flaky", "own", "plan"]);
        fs::write(f.root().join("hold plan"), "").unwrap();
        f.mission("busy");
        f.change("m.json", |mission| {
            mission["allow_resources"] = json!(["plan"]);
        });
        f.json(&["queue", "add", "m.json", "--id", "busy"]);
        let args = ["queue", "work", "--jobs", "2", "--all-in"];
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        f.until(&["queue", "status", "busy"], |_| f.calls() == "busy plan\n");
        if !plan_left {
            // What it does now it may finish.
            f.json(&["pool", "--off", "plan"]);
        }
        f.add("one");
        let status = if plan_left { "paused" } else { "verified" };
        f.until(&["queue", "status", "one"], |job| job["status"] == status);
        let last = if plan_left { "" } else { "one own\n" };
        assert_eq!(f.calls(), format!("busy plan\none flaky\n{last}"));
        fs::remove_file(f.root().join("hold plan")).unwrap();
        assert!(work.wait().unwrap().success());
        let last = if plan_left { "one plan\n" } else { last };
        assert_eq!(f.calls(), format!("busy plan\none flaky\n{last}"));
    }
}

#[test]
fn a_job_in_hand_goes_to_a_model_of_ones_own_before_it_costs_money() {
    let f = spare(&["flaky", "own", "paid"]);
    f.change("pool.json", |pool| {
        pool["groups"]["paid"]["billing"] = json!("api");
        pool["resources"]["paid"]["units"] = json!(2);
    });
    f.mission("one");
    f.change("m.json", |mission| mission["budget"] = json!(3));
    f.json(&["queue", "add", "m.json", "--id", "one"]);
    f.json(&["queue", "work", "--all-in", "--allow", "api"]);
    assert_eq!(f.calls(), "one flaky\none own\n");
}

#[test]
fn a_job_in_hand_waits_until_the_computer_of_ones_own_model_has_room() {
    let f = spare(&["flaky", "own"]);
    f.mission("one");
    let sha = f.json(&["plan", "m.json", "--allow", "subscription"])["pool_sha256"].clone();
    f.add("one");
    for (busy, status, calls) in [
        (9000, "paused", "one flaky\n"),
        (100, "verified", "one flaky\none own\n"),
    ] {
        f.measured(&sha, &[("local", busy, json!({}))]);
        f.json(&["queue", "work", "--all-in"]);
        assert_eq!(f.json(&["queue", "status", "one"])["status"], status);
        assert_eq!(f.calls(), calls);
    }
}

/// Says when it looks at an answer and ends once the test allows it.
const CHECK: &str = r#"
import sys, time
from pathlib import Path
root, seen = Path(sys.argv[1]), Path('code').read_text().strip()
(root/f'saw-{seen}').touch()
end = time.monotonic() + 15
while (root/f'hold-{seen}').exists() and time.monotonic() < end:
    time.sleep(0.02)
sys.exit(seen != 'fixed')
"#;

impl Fleet {
    /// A job whose first answer is wrong, and whose check takes its time.
    fn add_slow_check(&self, id: &str, attempts: u8) {
        self.mission(id);
        let script = self.root().join("check.py");
        fs::write(&script, CHECK).unwrap();
        let python = if cfg!(windows) { "python" } else { "python3" };
        self.change("m.json", |mission| {
            mission["verify"] = json!([python, "-I", "-S", script, self.root()]);
            mission["attempts"] = json!(attempts);
        });
        self.json(&["queue", "add", "m.json", "--id", id]);
    }

    fn change(&self, name: &str, edit: impl FnOnce(&mut Value)) {
        let file = self.root().join(name);
        let mut value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        edit(&mut value);
        fs::write(file, value.to_string()).unwrap();
    }

    fn wait(&self, name: &str) {
        let end = Instant::now() + Duration::from_secs(10);
        while !self.root().join(name).exists() {
            assert!(Instant::now() < end, "{name} {}", self.calls());
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The first job waits until its probe gives up. No job after it does.
#[cfg(unix)]
#[test]
fn a_computer_that_sleeps_keeps_no_agent_here_waiting() {
    let f = Fleet::new(&["here", "far"]);
    let ssh = f.root().join("ssh");
    fs::write(&ssh, "#!/bin/sh\nexec sleep 60\n").unwrap();
    fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    f.change("pool.json", |pool| {
        pool["resources"]["here"]["probe"] = json!(true);
        pool["resources"]["far"]["probe"] = json!(true);
        pool["resources"]["far"]["host"] = json!("mini");
        pool["resources"]["far"]["command"] = json!(["worker"]);
    });
    for id in ["one", "two", "three", "four"] {
        f.add(id);
    }
    let path = format!("{}:{}", f.root().display(), std::env::var("PATH").unwrap());
    let mut work = f.command(&["queue", "work", "--live", "--allow", "subscription,ssh"]);
    let mut work = work
        .env("PATH", path)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while f.calls().is_empty() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(20));
    }
    let first = Instant::now();
    assert!(work.wait().unwrap().success());
    // A probe of a computer that says nothing takes 15 seconds, and three jobs were left.
    let took = first.elapsed();
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(f.calls().matches(" here").count(), 4, "{}", f.calls());
}

#[test]
fn an_agent_works_on_the_next_job_while_its_answer_is_checked() {
    let f = Fleet::new(&["only"]);
    f.add_slow_check("one", 1);
    f.add("two");
    fs::write(f.root().join("hold-fixed"), "").unwrap();
    let mut work = f.command(&WORK).stdout(Stdio::null()).spawn().unwrap();
    f.wait("saw-fixed");
    let two = f.until(&["queue", "status", "two"], |job| {
        job["status"] == "verified"
    });
    assert_eq!(two["units"], 1);
    assert_eq!(f.json(&["queue", "status", "one"])["status"], "running");
    fs::remove_file(f.root().join("hold-fixed")).unwrap();
    assert!(work.wait().unwrap().success());
    assert_eq!(f.json(&["queue", "status", "one"])["status"], "verified");
    assert_eq!(f.calls(), "one only\ntwo only\n");
}

#[test]
fn only_what_an_agent_works_on_counts_as_a_job() {
    // Five jobs, some with a check that waits. So many calls begin, and then no more.
    let begin = |jobs: &[&str], checks: usize, hold: &str, calls: usize| {
        let f = Fleet::new(&["only"]);
        f.change("pool.json", |pool| {
            pool["groups"]["only"]["slots"] = json!(4);
        });
        for (n, id) in ["a", "b", "c", "d", "e"].into_iter().enumerate() {
            if n < checks {
                f.add_slow_check(id, 1);
            } else {
                f.add(id);
            }
        }
        fs::write(f.root().join(hold), "").unwrap();
        let args = [&["queue", "work", "--allow", "subscription"], jobs].concat();
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while f.calls().lines().count() < calls {
            assert!(Instant::now() < end, "{jobs:?} {checks} {}", f.calls());
            thread::sleep(Duration::from_millis(20));
        }
        // It looks at the queue twice a second.
        thread::sleep(Duration::from_millis(1200));
        assert_eq!(f.calls().lines().count(), calls, "{jobs:?} {checks}");
        fs::remove_file(f.root().join(hold)).unwrap();
        assert!(work.wait().unwrap().success());
        assert_eq!(f.calls().lines().count(), 5);
    };
    // Without a number, all places of the pool are used.
    begin(&[], 0, "hold", 4);
    begin(&["--jobs", "2"], 0, "hold", 2);
    // What is only checked keeps nobody from the next job.
    begin(&["--jobs", "2"], 2, "hold-fixed", 5);
    // Unless as many jobs again wait for this computer.
    begin(&["--jobs", "2"], 5, "hold-fixed", 4);
    // One at a time is over when its check is.
    begin(&["--jobs", "1"], 5, "hold-fixed", 1);
}

#[test]
fn another_try_goes_back_to_its_agent_once_that_has_a_place() {
    let goes_back = |how| {
        let f = Fleet::new(&["mine", "other"]);
        f.change("pool.json", |pool| {
            for name in ["mine", "other"] {
                pool["resources"][name]["probe"] = json!(true);
            }
        });
        // Who is known to be good at it gets the next try too.
        f.remember(&[("mine", 5, true)]);
        fs::write(f.root().join("twice"), "").unwrap();
        f.add_slow_check("one", 2);
        // To read so much takes a while. So "one" often looks for its agent just as "two" ends,
        // and must not take the other one because that is no longer busy.
        let gone = (0..20_000).map(|n| (format!("gone-{n}"), json!(1)));
        let spent: serde_json::Map<String, Value> = gone.collect();
        let ledger = json!({"spent":spent,"pending":{}}).to_string();
        fs::write(f.root().join(".spool/capacity.json"), ledger).unwrap();
        for hold in ["hold", "hold-wrong"] {
            fs::write(f.root().join(hold), "").unwrap();
        }
        let args = [&WORK[..], &[how]].concat();
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        let checked = |id: &str| {
            let record = f.root().join(format!(".spool/runs/q-{id}/record.json"));
            let end = Instant::now() + Duration::from_secs(10);
            while !fs::read_to_string(&record).is_ok_and(|text| text.contains("\"check\"")) {
                assert!(Instant::now() < end, "{how} {}", f.calls());
                thread::sleep(Duration::from_millis(20));
            }
        };
        // Its first answer takes a while, so its next one is worth waiting for that long.
        f.wait("calls");
        thread::sleep(Duration::from_secs(6));
        fs::remove_file(f.root().join("hold")).unwrap();
        f.wait("saw-wrong");
        // Somebody else takes the free place before the check ends.
        fs::write(f.root().join("hold"), "").unwrap();
        for id in ["two", "three"] {
            f.mission(id);
            f.change("m.json", |mission| {
                mission["allow_resources"] = json!(["mine"]);
                mission["attempts"] = json!(2);
            });
            f.json(&["queue", "add", "m.json", "--id", id]);
            f.until(&["queue", "status", "two"], |job| {
                job["calling"]["workers"][0] == "mine"
            });
        }
        // This answer takes a while too, because "two" waits no longer than that for its next
        // one while "one" has the agent. But "one" has to wait only for the end of it, much
        // less long than its own first answer took, also on a busy computer.
        let end = Instant::now() + Duration::from_secs(10);
        while f.calls().lines().count() < 2 {
            assert!(Instant::now() < end, "{how} {}", f.calls());
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(1500));
        fs::remove_file(f.root().join("hold-wrong")).unwrap();
        checked("one");
        thread::sleep(Duration::from_millis(500));
        assert_eq!(f.calls(), "one mine\ntwo mine\n", "{how}");
        // While it is checked, a new job may have its agent. So keep that agent
        // until the check is over.
        fs::write(f.root().join("hold-one"), "").unwrap();
        fs::remove_file(f.root().join("hold")).unwrap();
        checked("two");
        fs::remove_file(f.root().join("hold-one")).unwrap();
        assert!(work.wait().unwrap().success());
        for id in ["one", "two", "three"] {
            let job = f.json(&["queue", "status", id]);
            assert_eq!(
                (&job["status"], &job["units"]),
                (&json!("verified"), &json!(2)),
                "{how} {job}"
            );
        }
        // Whoever is in the middle of a job goes before a new one.
        let calls = f.calls();
        assert!(!calls.contains("other"), "{how} {calls}");
        assert!(
            calls.ends_with("\nthree mine\nthree mine\n"),
            "{how} {calls}"
        );
    };
    thread::scope(|scope| {
        for how in ["--all-in", "--live"] {
            scope.spawn(move || goes_back(how));
        }
    });
}

#[test]
fn a_job_that_waits_for_its_agent_takes_no_place_and_asks_nobody() {
    for how in ["--all-in", "--live"] {
        let f = Fleet::new(&["mine", "other"]);
        f.change("pool.json", |pool| {
            for name in ["mine", "other"] {
                pool["resources"][name]["probe"] = json!(true);
            }
        });
        f.remember(&[("mine", 5, true)]);
        let add = |id: &str, agent: &str| {
            f.mission(id);
            f.change("m.json", |mission| {
                mission["allow_resources"] = json!([agent]);
                mission["attempts"] = json!(2);
            });
            f.json(&["queue", "add", "m.json", "--id", id]);
        };
        let until_called = |calls: &str| {
            let end = Instant::now() + Duration::from_secs(10);
            while f.calls() != calls {
                assert!(Instant::now() < end, "{how} {}", f.calls());
                thread::sleep(Duration::from_millis(20));
            }
        };
        for file in ["twice", "hold", "hold-wrong", "probes"] {
            fs::write(f.root().join(file), "").unwrap();
        }
        f.add_slow_check("one", 2);
        // By default there are as many places as the pool has, so one for each agent.
        let args = ["queue", "work", "--learn", "--allow", "subscription", how];
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        // Its first answer takes a while, so later it waits that long for its agent.
        until_called("one mine\n");
        thread::sleep(Duration::from_secs(4));
        fs::remove_file(f.root().join("hold")).unwrap();
        f.wait("saw-wrong");
        fs::write(f.root().join("hold"), "").unwrap();
        add("two", "mine");
        until_called("one mine\ntwo mine\n");
        fs::remove_file(f.root().join("hold-wrong")).unwrap();
        let record = f.root().join(".spool/runs/q-one/record.json");
        let end = Instant::now() + Duration::from_secs(10);
        while !fs::read_to_string(&record).is_ok_and(|text| text.contains("\"check\"")) {
            assert!(Instant::now() < end, "{how} {}", f.calls());
            thread::sleep(Duration::from_millis(20));
        }
        add("three", "other");
        until_called("one mine\ntwo mine\nthree other\n");
        let waits = || f.json(&["queue", "status", "one"])["status"] == "running";
        assert!(waits(), "{how}");
        if cfg!(unix) {
            // It sees by itself that the place is taken.
            let asked = || fs::read_to_string(f.root().join("probes")).unwrap();
            let before = asked();
            thread::sleep(Duration::from_secs(1));
            assert_eq!(asked(), before, "{how}");
            assert!(waits(), "{how}");
        }
        fs::remove_file(f.root().join("hold")).unwrap();
        assert!(work.wait().unwrap().success());
        for id in ["one", "two", "three"] {
            let job = f.json(&["queue", "status", id]);
            assert_eq!(
                (&job["status"], &job["units"]),
                (&json!("verified"), &json!(2)),
                "{how} {job}"
            );
        }
    }
}

#[test]
fn what_failed_its_check_goes_to_whoever_does_best() {
    let f = Fleet::new(&["usual", "best"]);
    // The usual one is quick enough to begin.
    f.remember(&[("usual", 15, true), ("best", 10, true)].repeat(2));
    fs::write(f.root().join("twice"), "").unwrap();
    f.add_slow_check("one", 2);
    fs::write(f.root().join("hold-wrong"), "").unwrap();
    let args = [&WORK[..], &["--all-in"]].concat();
    let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
    f.wait("saw-wrong");
    f.json(&["queue", "stop", "--checkpoint"]);
    fs::remove_file(f.root().join("hold-wrong")).unwrap();
    assert!(work.wait().unwrap().success());
    assert_eq!(f.calls(), "one usual\n");
    // The job goes on as it was planned, whatever others did meanwhile.
    f.remember(&[("usual", 1, true)]);
    f.json(&args);
    assert_eq!(f.calls(), "one usual\none best\n");
    assert_eq!(f.json(&["queue", "status", "one"])["status"], "verified");
    // Only the first one had no help from a check.
    let results = fs::read_to_string(f.root().join(".spool/queue/results.jsonl")).unwrap();
    let results: Vec<Value> = results
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(
        (
            &results[1]["job"],
            &results[1]["way"],
            &results[1]["passed"]
        ),
        (&json!("one"), &json!("usual"), &json!(false))
    );
}

/// The cheap one is quick at what it can do. That says nothing about a job at which it failed.
#[test]
fn what_the_best_one_failed_at_goes_to_the_next_best() {
    let f = Fleet::new(&["cheap", "strong"]);
    f.remember(&[("cheap", 10, true), ("strong", 15, true)].repeat(2));
    fs::write(f.root().join("twice"), "").unwrap();
    f.add_slow_check("one", 2);
    f.json(&[&WORK[..], &["--all-in"]].concat());
    assert_eq!(f.calls(), "one cheap\none strong\n");
    assert_eq!(f.json(&["queue", "status", "one"])["status"], "verified");
}

#[test]
fn a_second_try_goes_to_the_best_also_in_a_job_from_a_trial_that_is_over() {
    for as_before in [json!(null), json!(true)] {
        let f = Fleet::new(&["usual", "best"]);
        f.remember(&[("usual", 15, true), ("best", 10, true)].repeat(2));
        fs::write(f.root().join("twice"), "").unwrap();
        f.add_slow_check("one", 2);
        f.change(".spool/queue/jobs/one/receipt.json", |job| {
            job["as_before"] = as_before;
        });
        f.json(&[&WORK[..], &["--all-in"]].concat());
        assert_eq!(f.calls(), "one usual\none best\n");
    }
}

#[test]
fn while_nobody_is_good_at_it_somebody_new_gets_the_next_try() {
    let f = Fleet::new(&["bad", "good"]);
    let args = [&WORK[..], &["--all-in"]].concat();
    for (id, calls) in [("one", "one bad\none good\n"), ("two", "two good\n")] {
        f.mission(id);
        f.change("m.json", |mission| mission["attempts"] = json!(2));
        f.json(&["queue", "add", "m.json", "--id", id]);
        f.json(&args);
        assert_eq!(f.calls(), calls);
        fs::remove_file(f.root().join("calls")).unwrap();
        assert_eq!(f.json(&["queue", "status", id])["status"], "verified");
    }
    let why = f.json(&["queue", "status", "two"])["why"].to_string();
    let said = "good gets a try first: with bad, 0 of 1 such jobs succeeded";
    assert!(why.contains(said), "{why}");
    // When all of them failed, whoever failed less goes first.
    f.remember(&[("bad", 1, false), ("bad", 1, false), ("good", 9, false)]);
    f.add("three");
    f.json(&args);
    assert_eq!(f.calls(), "three good\n");
}

#[test]
fn whoever_does_best_comes_next_when_somebody_gives_no_answer() {
    let f = Fleet::new(&["flaky", "other", "quick"]);
    let tries = [
        ("flaky", 12, true),
        ("other", 15, true),
        ("quick", 10, true),
    ];
    f.remember(&tries.repeat(2));
    f.add("one");
    f.json(&[&WORK[..], &["--all-in"]].concat());
    assert_eq!(f.calls(), "one flaky\none quick\n");
}

/// Codex without a model in the pool. Its tool lists these and takes the first.
fn codex(models: &[&str]) -> Fleet {
    let f = Fleet::new(&["codex"]);
    list(&f, models);
    f
}

fn list(f: &Fleet, models: &[&str]) {
    let offer = |id: &&str| json!({"model":id,"effort":"low","efforts":["low"]});
    let mut all = json!({"default":offer(&models[0])});
    for id in models {
        all[id] = offer(id);
    }
    let ledger = json!({"spent":{},"pending":{},"listed":{"codex":{"at":now(),"models":all}}});
    fs::create_dir_all(f.root().join(".spool")).unwrap();
    fs::write(f.root().join(".spool/capacity.json"), ledger.to_string()).unwrap();
}

const SOL: (&str, u64, bool) = ("codex gpt-6.2-sol low", 60, true);
const ASTRA: (&str, u64, bool) = ("codex gpt-6.3-astra low", 10, true);

#[test]
fn a_worker_without_a_model_works_with_what_did_best() {
    for gone in [false, true] {
        let f = codex(&["gpt-6.2-sol", "gpt-6.3-astra"]);
        f.remember(&[SOL, ASTRA].repeat(5));
        fs::write(f.root().join("twice"), "").unwrap();
        f.add_slow_check("one", 2);
        fs::write(f.root().join("hold-wrong"), "").unwrap();
        let args = [&WORK[..], &["--all-in"]].concat();
        let mut work = f.command(&args).stdout(Stdio::null()).spawn().unwrap();
        f.wait("saw-wrong");
        f.json(&["queue", "stop", "--checkpoint"]);
        fs::remove_file(f.root().join("hold-wrong")).unwrap();
        assert!(work.wait().unwrap().success());
        let first = "one codex --model gpt-6.3-astra --effort low\n";
        assert_eq!(f.calls(), first);
        let job = f.json(&["queue", "status", "one"]);
        assert_eq!(
            job["why"],
            "Only GPT-6.3-Astra low can start this job now. It took over from GPT-6.2-Sol low: \
             5 of 5 such jobs succeeded at about 10 s each, before that 5 of 5 at about 60 s."
        );
        // The job goes on as it was planned, whatever the results say now. Only what the
        // tool has no more is replaced by what it takes itself.
        f.remember(&[SOL].repeat(5));
        if gone {
            list(&f, &["gpt-6.2-sol"]);
        }
        f.json(&args);
        let second = if gone { "one codex\n" } else { first };
        assert_eq!(f.calls(), [first, second].concat());
        assert_eq!(f.json(&["queue", "status", "one"])["status"], "verified");
    }
}

#[test]
fn while_no_model_is_good_at_it_the_one_that_failed_least_works() {
    let f = codex(&["gpt-6.2-sol", "gpt-6.3-astra"]);
    let (sol, astra) = ((SOL.0, 60, false), (ASTRA.0, 10, false));
    let new = " --model gpt-6.3-astra --effort low";
    let why = "With GPT-6.2-Sol low, 0 of 1 such jobs succeeded.";
    for (id, tries, model, says) in [
        ("one", &[sol][..], new, why),
        ("two", &[sol, astra], "", "Only"),
        (
            "three",
            &[sol, astra, sol],
            new,
            "With GPT-6.2-Sol low, 0 of 2",
        ),
    ] {
        f.remember(tries);
        f.add(id);
        f.json(&WORK);
        let calls = f.calls();
        assert!(calls.ends_with(&format!("{id} codex{model}\n")), "{calls}");
        let job = f.json(&["queue", "status", id]);
        assert!(job["why"].as_str().unwrap().contains(says), "{job}");
    }
}

#[test]
fn a_new_model_gets_one_job_in_twenty() {
    let f = codex(&["gpt-6.2-sol", "gpt-6.3-astra"]);
    f.remember(&[SOL].repeat(5));
    // The name decides, so this one is always drawn, but not when somebody waits for it.
    for (id, priority) in [("new-8", "0"), ("new-9", "0"), ("new-12", "1")] {
        f.mission(id);
        f.json(&["queue", "add", "m.json", "--id", id, "--priority", priority]);
    }
    f.json(&WORK);
    let calls = f.calls();
    let mut calls: Vec<_> = calls.lines().collect();
    calls.sort_unstable();
    let new = "new-8 codex --model gpt-6.3-astra --effort low";
    assert_eq!(calls, ["new-12 codex", new, "new-9 codex"]);
    let job = f.json(&["queue", "status", "new-8"]);
    assert_eq!(
        job["why"],
        "GPT-6.3-Astra low gets a try, like one such job in 20. This is its first."
    );
    // It counts for what was asked.
    let results = fs::read_to_string(f.root().join(".spool/queue/results.jsonl")).unwrap();
    let ways = |job: &str| -> Vec<Value> {
        let lines = results
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines
            .filter(|line| line["job"] == job)
            .map(|line| line["way"].clone())
            .collect()
    };
    assert_eq!(ways("new-8"), [ASTRA.0]);
    assert_eq!(ways("new-9"), [SOL.0]);
}

/// What an account shares with its maker must never be private. So the mission has to say
/// that it is public, and GitHub has to say the same.
#[cfg(unix)]
#[test]
fn an_account_that_is_shared_gets_only_what_everybody_can_read() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fleet::new(&["open", "plan"]);
    let mut pool: Value =
        serde_json::from_slice(&fs::read(f.root().join("pool.json")).unwrap()).unwrap();
    pool["groups"]["open"]["shared"] = json!(true);
    fs::write(f.root().join("pool.json"), pool.to_string()).unwrap();
    let write = |more: Value| {
        f.mission("job");
        let file = f.root().join("m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        for (key, value) in more.as_object().unwrap() {
            mission[key] = value.clone();
        }
        fs::write(&file, mission.to_string()).unwrap();
    };
    let gh = f.root().join("bin/gh");
    fs::create_dir(gh.parent().unwrap()).unwrap();
    let hub = |visibility: &str| {
        // It knows this one repository, and nobody asks it for anything else.
        let script = format!(
            "#!/bin/sh\n[ \"$*\" = 'repo view --json visibility --jq .visibility -- \
             https://github.com/acme/app' ] && {visibility}\n"
        );
        fs::write(&gh, script).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", gh.parent().unwrap().display());
    let ask = |args: &[&str]| {
        let out = f.command(args).env("PATH", &path).output().unwrap();
        let text = [&out.stdout[..], &out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };
    let run = |id: &str, action: &[&str]| {
        let fixed = ["run", "m.json", "--allow", "subscription", "--id", id];
        ask(&[&fixed[..], action].concat())
    };
    hub("echo PUBLIC");
    // It is the usual first choice, but nothing says that this job is public.
    write(json!({}));
    assert!(run("first", &[]).0);
    assert_eq!(f.calls(), "job plan\n");
    for more in [json!({}), json!({"allow_resources":["open"]})] {
        write(more);
        let (fine, why) = run("named", &["--action", "open"]);
        assert!(!fine && why.contains("this job is not public"), "{why}");
    }
    // The mission says so, but this folder comes from nowhere.
    write(json!({"public":true}));
    let batch = json!({"version":1,"jobs":[{"id":"one","mission":"m.json"}]});
    fs::write(f.root().join("batch.json"), batch.to_string()).unwrap();
    let refused = |why: &str| {
        for args in [
            &["run", "m.json", "--id", "no", "--allow", "subscription"][..],
            &["queue", "add", "m.json", "--id", "no"],
            &[
                "batch",
                "batch.json",
                "--id",
                "no",
                "--allow",
                "subscription",
            ],
        ] {
            let (fine, said) = ask(args);
            assert!(
                !fine && said.contains("does not say that this repository is public"),
                "{why}: {said}"
            );
        }
    };
    refused("no repository");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(f.root())
            .args(args)
            .output();
        assert!(out.unwrap().status.success());
    };
    git(&["init", "-q"]);
    refused("no origin");
    git(&["remote", "add", "origin", "https://github.com/acme/app"]);
    for answer in [
        "echo PRIVATE",
        "echo INTERNAL",
        "exit 1",
        "{ echo PUBLIC; exit 1; }",
    ] {
        hub(answer);
        refused(answer);
    }
    assert_eq!(f.calls(), "job plan\n");
    hub("echo PUBLIC");
    let (fine, said) = run("second", &[]);
    assert!(fine, "{said}");
    assert_eq!(f.calls(), "job plan\njob open\n");
    assert!(ask(&["queue", "add", "m.json", "--id", "third"]).0);
    assert!(ask(&["queue", "work", "--allow", "subscription"]).0);
    assert_eq!(f.calls(), "job plan\njob open\njob open\n");
    // What the person says of a change is not public, even if the change is.
    let revise = ["queue", "revise", "third", "--id", "fourth"];
    let mut asked = f.command(&revise).stdin(Stdio::piped()).spawn().unwrap();
    let mut remark = asked.stdin.take().unwrap();
    write!(remark, r#"{{"text":"Our customer needs it shorter."}}"#).unwrap();
    drop(remark);
    assert!(asked.wait().unwrap().success());
    f.json(&["queue", "work", "--allow", "subscription"]);
    assert_eq!(f.calls(), "job plan\njob open\njob open\njob plan\n");
}

/// A repository can become private while its jobs wait.
#[cfg(unix)]
#[test]
fn github_is_asked_again_before_a_shared_account_gets_a_waiting_job() {
    use std::os::unix::fs::PermissionsExt;
    let begin = |names: &[&str]| {
        let f = Fleet::new(names);
        let file = f.root().join("pool.json");
        let mut pool: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        pool["groups"]["open"]["shared"] = json!(true);
        fs::write(&file, pool.to_string()).unwrap();
        let gh = f.root().join("bin/gh");
        fs::create_dir(gh.parent().unwrap()).unwrap();
        let script = "#!/bin/sh\necho \"$*\" >>\"$HOME/asked\"\ncat \"$HOME/visibility\"\n";
        fs::write(&gh, script).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let origin = "https://me:secret@github.com/acme/app";
        for args in [&["init", "-q"][..], &["remote", "add", "origin", origin]] {
            let out = Command::new("git")
                .current_dir(f.root())
                .args(args)
                .output();
            assert!(out.unwrap().status.success());
        }
        f
    };
    let says = |f: &Fleet, word: &str| fs::write(f.root().join("visibility"), word).unwrap();
    // How often it was asked since the last time, always about the same repository.
    let asked = |f: &Fleet| {
        let file = f.root().join("asked");
        let all = fs::read_to_string(&file).unwrap_or_default();
        let _ = fs::remove_file(file);
        let about = |line: &str| line.ends_with(" -- https://github.com/acme/app");
        assert!(all.lines().all(about), "{all}");
        all.lines().count()
    };
    let spool = |f: &Fleet, args: &[&str]| {
        let path = format!(
            "{}:{}",
            f.root().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let mut command = f.command(args);
        command.env("PATH", path).env("HOME", f.root());
        command.env("XDG_CONFIG_HOME", f.root().join("config"));
        let out = command.output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let add = |f: &Fleet, id: &str, more: Value| {
        f.mission(id);
        let file = f.root().join("m.json");
        let mut mission: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        mission["public"] = json!(true);
        for (key, value) in more.as_object().unwrap() {
            mission[key] = value.clone();
        }
        fs::write(&file, mission.to_string()).unwrap();
        says(f, "PUBLIC");
        spool(f, &["queue", "add", "m.json", "--id", id]);
        assert_eq!(asked(f), 1);
    };
    let work = ["queue", "work", "--allow", "subscription"];

    let f = begin(&["open", "plan"]);
    add(&f, "one", json!({}));
    spool(&f, &work);
    assert_eq!((f.calls().as_str(), asked(&f)), ("one open\n", 1));
    // The usual first choice does not get it anymore. No answer means no, too.
    for (id, word) in [("two", "PRIVATE"), ("three", "")] {
        add(&f, id, json!({}));
        says(&f, word);
        spool(&f, &work);
        assert!(
            f.calls().ends_with(&format!("{id} plan\n")),
            "{}",
            f.calls()
        );
        assert_eq!(asked(&f), 1);
    }
    // Where nobody else may do it, it waits. A long shift asks once for each job.
    let alone = json!({"allow_resources":["open"]});
    add(&f, "four", alone.clone());
    add(&f, "five", alone);
    says(&f, "PRIVATE");
    let before = f.calls();
    spool(&f, &[&work[..], &["--for-seconds", "3"]].concat());
    assert_eq!((f.calls(), asked(&f)), (before.clone(), 2));
    let four = f.json(&["queue", "status", "four"]);
    let why = four["why"].as_str().unwrap();
    assert_eq!(four["status"], "blocked");
    assert!(why.contains("GitHub does not say anymore"), "{four}");
    says(&f, "PUBLIC");
    spool(&f, &work);
    assert_eq!(f.calls(), before + "four open\nfive open\n");

    // The same for whoever goes on with a job that another agent began.
    for (word, then, status) in [
        ("PUBLIC", "job flaky\njob open\n", "verified"),
        ("PRIVATE", "job flaky\n", "paused"),
    ] {
        let f = begin(&["flaky", "open"]);
        add(&f, "job", json!({}));
        says(&f, word);
        spool(&f, &["queue", "work", "--all-in"]);
        assert_eq!((f.calls().as_str(), asked(&f)), (then, 1));
        assert_eq!(f.json(&["queue", "status", "job"])["status"], status);
    }
}

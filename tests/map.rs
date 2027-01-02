//! What the map says about a small factory with made-up agents, and what of it a
//! model gets to read.
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
here = Path(__file__).parent
if '--probe' in sys.argv:
    assert not sys.stdin.read()
    print(json.dumps(dict(version=1, state='available', evidence='worker_ready')))
    sys.exit(0)
json.load(sys.stdin)
(here/'asked').touch()
end = time.monotonic() + 15
while (here/'hold').exists() and time.monotonic() < end:
    time.sleep(0.02)
right = 'gpt-6.2-sol' in sys.argv
if not right and (here/'broken').exists():
    # With another stage Spool would ask the real tool whether somebody is signed in.
    print('{"version":1,"status":"worker_stopped","stage":"no_answer"}')
    sys.exit(68)
print(json.dumps(dict(brief='PRIVATE', edits={'PRIVATE_FILE':'fixed' if right else 'wrong'})))
"#;

/// What must never reach a model.
const SECRET: &str = "PRIVATE";
/// Another computer, whose name stays here too.
const HOST: &str = "den-mac";

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap().as_secs()
}

struct Factory(tempfile::TempDir);

impl Factory {
    /// One agent does its job, the other one never does, and a third lives elsewhere.
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let script = f.root().join("worker.py");
        fs::write(&script, WORKER).unwrap();
        fs::write(f.root().join("PRIVATE_FILE"), "PRIVATE").unwrap();
        let agent = |group: &str, args: &[&str]| {
            json!({"command":worker::command(&script, args),"group":group,"units":1,
                "context_bytes":8192,"env":["PRIVATE_VARIABLE"],"capabilities":["PRIVATE"]})
        };
        let mut pool = json!({
            "version":1,"default":"good",
            "groups":{
                "plan":{"billing":"subscription","limit":30,"slots":1},
                "desk":{"billing":"local","limit":30,"slots":2}
            },
            "resources":{
                "good":agent("plan", &["codex", "--model", "gpt-6.2-sol", "--effort", "low"]),
                "poor":agent("desk", &["codex", "--model", "gpt-6.3-astra", "--effort", "high"]),
                "far":agent("desk", &["codex", "--model", "gpt-6.3-astra", "--effort", "low"])
            },
            "actions":{"good":{"writer":"good"},"poor":{"writer":"poor"},"far":{"writer":"far"}},
            "teammates":{"helper":{"kind":"other","file":f.root().join("PRIVATE")}}
        });
        let far = pool["resources"]["far"].as_object_mut().unwrap();
        far.insert("host".into(), json!(HOST));
        far.remove("env");
        let there = [
            "python3",
            "worker.py",
            "codex",
            "--model",
            "gpt-6.3-astra",
            "--effort",
            "low",
        ];
        far.insert("command".into(), json!(there));
        f.write("pool.json", &pool);
        f
    }

    /// Jobs of both agents, one that waits, and a reading of both computers.
    fn worked(self) -> Self {
        self.add("done", "good");
        self.add("lost", "poor");
        self.ask(&["queue", "work", "--allow", "subscription"]);
        self.add("waits", "good");
        let sample = json!({"version":1,"platform":"linux","observed_at":now(),"sample_ms":200,
            "cpu_threads":8,"cpu_busy_bps":4200,"ram_total_bytes":64,"ram_available_bytes":16,
            "load_1m":3.5,"memory_pressure":"normal","pressure":"normal"});
        let machine = json!({"scan_failed":false,"trend":[sample]});
        let status = self.ask(&["status"]);
        let file = format!("compute-{}.json", status["pool_sha256"].as_str().unwrap());
        fs::create_dir_all(self.root().join(".spool/inventory")).unwrap();
        let machines = json!({"machines":{"local":machine,HOST:machine}});
        self.write(&format!(".spool/inventory/{file}"), &machines);
        let sign = json!({"at":now(),"what":"PRIVATE","url":"PRIVATE","asks":"PRIVATE"});
        let of = json!({"kind":"other","file":self.root().join("PRIVATE")});
        let seen = json!({"helper":{"of":of,"last":sign,"checked_at":now()}});
        self.write(".spool/teammates.json", &seen);
        self
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, file: &str, value: &Value) {
        fs::write(self.root().join(file), value.to_string()).unwrap();
    }

    fn add(&self, id: &str, agent: &str) {
        self.want(id, agent, "PRIVATE");
    }

    fn want(&self, id: &str, agent: &str, goal: &str) {
        let mission = json!({"version":1,"family":"PRIVATE","goal":goal,"root":".",
            "files":["PRIVATE_FILE"],"writable":["PRIVATE_FILE"],"timeout_ms":20000,"budget":1,
            "attempts":2,"allow_resources":[agent],
            "verify":["sh","-c","grep -qx fixed PRIVATE_FILE || { echo PRIVATE; exit 1; }"]});
        self.write("mission.json", &mission);
        self.ask(&["queue", "add", "mission.json", "--id", id]);
    }

    fn run(&self, args: &[&str]) -> Result<Value, String> {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(self.root())
            .env("HOME", self.root())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(serde_json::from_slice(&out.stdout).unwrap()),
            false => Err(String::from_utf8([out.stdout, out.stderr].concat()).unwrap()),
        }
    }

    fn ask(&self, args: &[&str]) -> Value {
        self.run(args).unwrap_or_else(|e| panic!("{args:?} {e}"))
    }

    fn map(&self, args: &[&str]) -> Value {
        self.ask(&[&["map"], args].concat())
    }

    /// The answers that a model gets to these questions.
    fn told(&self, questions: &[&str]) -> Value {
        let args: Vec<_> = questions.iter().flat_map(|q| ["--ask", q]).collect();
        self.map(&args)
    }
}

/// Another process does this, and it stays at it until the file `hold` is gone.
fn wait(what: &str, ready: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !ready() {
        assert!(Instant::now() < end, "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_agent_at_work_says_so_however_it_is_asked_about() {
    let f = Factory::new().worked();
    // What is over is not worked on any more.
    let good = &f.map(&["agent:good", "job:done"])["path"];
    assert_eq!(good, &json!(["agent:good", "did", "job:done"]));
    fs::remove_file(f.root().join("asked")).unwrap();
    fs::write(f.root().join("hold"), "").unwrap();
    let mut work = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "work", "--allow", "subscription"])
        .current_dir(f.root())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    wait("a call", || f.root().join("asked").exists());
    let seen = ["agent:good", "agents --by good", "job:waits good"].map(|asked| {
        let all = f.map(&asked.split(' ').collect::<Vec<_>>())["things"].take();
        let mut all = all.as_array().unwrap().clone().into_iter();
        all.find(|t| t["id"] == "agent:good").unwrap()
    });
    let job = f.map(&["job:waits"])["things"][0].take();
    fs::remove_file(f.root().join("hold")).unwrap();
    assert!(work.wait().unwrap().success());
    for agent in seen {
        assert_eq!(agent["state"], "working", "{agent}");
        assert_eq!(linked(&agent, "works on"), ["job:waits"]);
    }
    assert_eq!(linked(&job, "worked on by"), ["agent:good"], "{job}");
    let after = &f.map(&["agent:good"])["things"][0];
    assert_eq!(after["state"], "free");
}

#[test]
fn an_effort_in_the_id_of_a_model_makes_no_second_model() {
    let f = Factory::new().worked();
    let file = f.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let offer = |id: &str| json!({"model":id,"efforts":[]});
    ledger["listed"] = json!({"agy":{"at":now(),"models":{
        "a":offer("gemini-4-neon-high"),"b":offer("gemini-4-neon-low")}}});
    fs::write(&file, ledger.to_string()).unwrap();
    let models = f.map(&["models", "--by", "tool:agy"]);
    assert_eq!(ids(&models), ["model:gemini-4-neon"]);
    assert_eq!(models["things"][0]["efforts"], json!(["high", "low"]));
}

#[test]
fn agents_that_break_together_say_what_changed_and_what_only_they_share() {
    let mut f = Factory::new();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(f.root().join("pool.json")).unwrap()).unwrap();
    pool["resources"]["poor"]["probe"] = json!(true);
    let mut late = pool["resources"]["poor"].clone();
    let args = late["command"].as_array_mut().unwrap();
    *args.last_mut().unwrap() = json!("medium");
    pool["resources"]["late"] = late;
    pool["actions"]["late"] = json!({"writer":"late"});
    f.write("pool.json", &pool);
    f = f.worked();
    let work = |agents: &[&str], from: usize| {
        for (n, agent) in agents.iter().cycle().take(3 * agents.len()).enumerate() {
            f.add(&format!("job-{}", from + n), agent);
        }
        f.ask(&["queue", "work", "--allow", "subscription"]);
    };
    // A wrong answer is an answer.
    work(&["poor", "late"], 0);
    assert_eq!(f.map(&["faults"])["things"], json!([]));
    // The pool changes, and from then on these two break. The other one goes on.
    pool["groups"]["plan"]["limit"] = json!(40);
    f.write("pool.json", &pool);
    fs::write(f.root().join("broken"), "").unwrap();
    work(&["poor", "late", "good"], 10);
    let faults = f.map(&["faults"]);
    let [fault] = &faults["things"].as_array().unwrap()[..] else {
        panic!("{faults}");
    };
    assert_eq!(linked(fault, "stops"), ["agent:late", "agent:poor"]);
    let why = fault["why"].as_str().unwrap();
    let begins = "all 6 calls since the pool changed broke off within ";
    assert!(why.starts_with(begins), "{why}");
    assert_eq!(fault["pool_changed"], true, "{fault}");
    let shares = json!(["account:desk", "model:gpt-6.3-astra"]);
    assert_eq!(
        fault["shares"], shares,
        "the other one has the tool and the computer too"
    );
    // It is the first thing in short, and what a model gets to know too.
    assert_eq!(f.map(&[])["things"][0]["id"], fault["id"]);
    assert_eq!(f.told(&["faults"])["answers"][0]["things"][0]["why"], why);
    // A worker that passes its probe is no fault any more. Both rest, so wake them first.
    fs::remove_file(f.root().join("broken")).unwrap();
    let file = f.root().join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for id in ["poor", "late"] {
        ledger["rests"][id]["until"] = json!(0);
    }
    fs::write(&file, ledger.to_string()).unwrap();
    work(&["poor"], 30);
    assert_eq!(
        linked(&f.map(&["faults"])["things"][0], "stops"),
        ["agent:late"]
    );
    // With the same pool nobody says that it changed.
    fs::write(f.root().join("broken"), "").unwrap();
    work(&["poor"], 40);
    let faults = f.map(&["faults", "--by", "poor"]);
    let fault = &faults["things"][0];
    assert_eq!(fault["pool_changed"], false, "{fault}");
    assert!(
        fault["why"]
            .as_str()
            .unwrap()
            .starts_with("the last 3 calls broke off")
    );
    // Whoever turned an agent off knows, and nothing waits for it any more.
    f.ask(&["pool", "--off", "poor"]);
    let faults = f.map(&["faults"]);
    let [fault] = &faults["things"].as_array().unwrap()[..] else {
        panic!("{faults}");
    };
    assert_eq!(linked(fault, "stops"), ["agent:late"]);
}

fn ids(answer: &Value) -> Vec<&str> {
    let things = answer["things"].as_array().unwrap().iter();
    things.map(|t| t["id"].as_str().unwrap()).collect()
}

fn linked(thing: &Value, word: &str) -> Vec<String> {
    let links = thing["links"].as_array().unwrap().iter();
    let links = links.filter(|l| l[0] == word);
    links.map(|l| l[1].as_str().unwrap().to_owned()).collect()
}

/// The commands in the table below this title of the page.
fn documented(title: &str) -> Vec<Vec<&'static str>> {
    let page = include_str!("../docs/map.md").split_once(title).unwrap().1;
    let part = page.split("\n## ").next().unwrap();
    let command = |line: &'static str| {
        let (_, words) = line.split_once("`spool map ")?;
        Some(words.split_once('`')?.0.split_whitespace().collect())
    };
    part.lines().filter_map(command).collect()
}

fn changed(f: &Factory) {
    let at = now();
    let a = "improve-main-usage-1";
    let fault = |job: &str| {
        json!({"job":job,"state":"landed","at":at-172800,
        "area":"PRIVATE","angle":"defect","title":"PRIVATE","why":"PRIVATE","fault":"PRIVATE",
        "by":"good","judged_by":"poor"})
    };
    let mut original = fault(a);
    original["commit"] = json!("a".repeat(40));
    let mut offer = fault("improve-main-usage-2");
    offer["pull"] = json!(42);
    let repair = |job: &str, state: &str, area: &str, angle: &str, target: &str| {
        json!({"job":job,"state":state,"at":at,"area":area,"angle":angle,"repairs":target,
            "by":"poor","judged_by":"PRIVATE"})
    };
    fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
    f.write(
        ".spool/improve/main/progress.json",
        &json!({
            "serial":8,"granted":0,"areas":{},"log":[original,
                offer, fault("improve-main-usage-3"),
                repair("improve-main-tests-4","refused","tests","PRIVATE","improve-main-usage-2"),
                repair("improve-main-tests-5","landed","tests","defect",a),
                repair("undo-main-usage-6","landed","usage","undo","improve-main-usage-3"),
                repair("improve-main-tests-7","overtaken","tests","defect","improve-main-usage-2"),
                repair("PRIVATE","landed","tests","defect","improve-main-usage-2"),
            ],
        }),
    );
}

#[test]
fn a_fault_whose_repair_was_taken_back_is_there_again() {
    let f = Factory::new();
    let row = |job: &str, more: Value| {
        let mut row = json!({"job":job,"state":"landed","area":"usage","angle":"defect",
            "title":"Change","by":"good","judged_by":"poor"});
        let more = more.as_object().unwrap().clone();
        row.as_object_mut().unwrap().extend(more);
        row
    };
    let (first, second) = ("improve-main-usage-1", "improve-main-usage-2");
    fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
    let faults = |log: &mut [Value]| {
        // The loop notes each one whose repair has landed.
        let repaired = log.len() - 1;
        for change in &mut log[..repaired] {
            change["told"] = json!(true);
        }
        let progress = json!({"serial":3,"granted":0,"areas":{},"faults":[2,repaired],"log":log});
        f.write(".spool/improve/main/progress.json", &progress);
        let things = f.map(&["changes", "--state", "faulty"])["things"].take();
        let things = things.as_array().unwrap().iter();
        let things: Vec<_> = things.map(|t| t["id"].clone()).collect();
        (things, f.ask(&["improve", "status"])["faults"].take())
    };
    let mut log = [
        row(
            first,
            json!({"at":100,"fault":"An empty list divides by zero."}),
        ),
        row(
            second,
            json!({"at":200,"fault":"It returns a text.","repairs":first}),
        ),
        row(
            "undo-main-usage-3",
            json!({"at":300,"angle":"undo","repairs":second,"undoes":[second]}),
        ),
    ];
    let (things, counts) = faults(&mut log[..2]);
    assert_eq!(things, [json!(format!("change:{second}"))]);
    assert_eq!(counts, json!({"found":2,"repaired":1,"open":1}));
    let (things, counts) = faults(&mut log);
    assert_eq!(things, [json!(format!("change:{first}"))]);
    assert_eq!(counts, json!({"found":2,"repaired":0,"open":1}));
}

#[test]
fn the_change_and_decision_questions_have_recorded_answers() {
    let f = Factory::new();
    let a = "improve-main-usage-1";
    f.add(a, "good");
    f.add("other-job", "good");
    f.ask(&["queue", "work", "--allow", "subscription"]);
    changed(&f);
    fs::create_dir_all(f.root().join(".spool/leader")).unwrap();
    let at = now();
    let row = |id, n, action, to, state| {
        json!({"id":id,"n":n,"at":at,"do":action,"to":to,"state":state,
            "quoted":true,"text":"PRIVATE","why":"PRIVATE","expect":"PRIVATE","says":"PRIVATE",
            "failed":"PRIVATE"})
    };
    let rows = [
        row("turn.1", 1, "note", a, "began"),
        row("turn.1", 1, "note", a, "done"),
        row("turn.2", 2, "off", "good", "done"),
        row("turn.3", 3, "PRIVATE", "PRIVATE", "failed"),
    ];
    fs::write(
        f.root().join(".spool/leader/decisions.jsonl"),
        rows.map(|r| r.to_string()).join("\n") + "\nnot a receipt\n",
    )
    .unwrap();
    let commands = documented("## Ask about changes and decisions");
    let got: Vec<_> = commands.iter().map(|cmd| f.map(cmd)).collect();
    let expected = [
        vec!["change:improve-main-usage-1"],
        vec!["change:improve-main-usage-1"],
        vec!["change:improve-main-usage-3"],
        vec!["change:improve-main-usage-2"],
        vec!["change:improve-main-tests-5", "change:undo-main-usage-6"],
        vec![
            "change:improve-main-usage-1",
            "change:improve-main-usage-2",
            "change:improve-main-usage-3",
        ],
        vec!["change:improve-main-tests-4"],
        vec!["change:improve-main-tests-7"],
        vec![
            "change:undo-main-usage-6",
            "change:improve-main-usage-1",
            "change:improve-main-usage-2",
            "change:improve-main-usage-3",
        ],
        vec!["job:improve-main-usage-1"],
        vec!["decision:turn.1", "decision:turn.2", "decision:turn.3"],
        vec![
            "change:improve-main-usage-1",
            "job:improve-main-usage-1",
            "decision:turn.1",
        ],
    ];
    assert_eq!(got.len(), expected.len());
    for (answer, want) in got.iter().zip(expected) {
        assert_eq!(ids(answer), want, "{answer}");
    }
    let original = &got[0]["things"][0];
    assert_eq!(original["state"], "landed");
    assert_eq!(original["outcome"], "repaired");
    assert_eq!(linked(original, "brought by"), ["job:improve-main-usage-1"]);
    assert_eq!(linked(original, "written by"), ["agent:good"]);
    assert_eq!(linked(original, "judged by"), ["agent:poor"]);
    assert_eq!(
        linked(original, "repaired by"),
        ["change:improve-main-tests-5"]
    );
    assert_eq!(
        linked(&got[9]["things"][0], "brought"),
        ["change:improve-main-usage-1"]
    );
    assert_eq!(got[10]["things"][0]["state"], "done");
    assert_eq!(f.map(&[&"a".repeat(40)])["things"][0], *original);
    let unrelated = f.map(&["change:improve-main-usage-1", "decision:turn.2"]);
    assert!(unrelated["path"].is_null(), "{unrelated}");
    let unrelated = f.map(&["decision:turn.2", "change:improve-main-usage-1"]);
    assert!(unrelated["path"].is_null(), "{unrelated}");
    let decision = f.map(&["decision:turn.1"]);
    let step = &decision["things"][0];
    assert_eq!(step["said"]["why"], SECRET);
    assert!(step["why"].is_null());
    assert_eq!(step["failed"], SECRET);
    assert_eq!(f.map(&["turn.1"])["things"], decision["things"]);
    let offer = &got[3]["things"][0];
    assert_eq!(offer["pull"], 42);
    assert!(linked(offer, "brought by").is_empty(), "{offer}");
    let jobs = f.map(&["job:improve-main-usage-1", "job:other-job"]);
    assert_eq!(
        jobs["path"],
        json!([
            "job:improve-main-usage-1",
            "done by",
            "agent:good",
            "did",
            "job:other-job"
        ])
    );
    let batch = f.told(&[
        "change:improve-main-usage-1 decision:turn.1",
        "job:improve-main-usage-1",
    ]);
    let after_path = &batch["answers"][1]["things"][0];
    assert_eq!(after_path["id"], "job:improve-main-usage-1");
    assert_eq!(after_path["calls"][0]["agent"], "agent:good", "{batch}");
    let told = f.told(&["decisions", "decision:turn.1", "changes"]);
    assert!(!told.to_string().contains(SECRET), "{told}");
}

#[test]
fn a_change_from_an_issue_names_the_milestone_of_that_issue() {
    let f = Factory::new();
    let quoted = |text: &str| format!("Somebody asked for this: {}", json!(text));
    let named = quoted("PRIVATE\n\nPart of #12, milestone 3: PRIVATE");
    let (at, name) = (now(), |n: u64| format!("improve-main-usage-{n}"));
    let goals = [
        named.clone(),
        quoted("Part of #12. The milestone is not named."),
        quoted("Part of #12, milestone three"),
        // An idea of the loop itself has no issue, whatever it was asked.
        named,
    ];
    let log = (1..).zip(goals).map(|(n, goal)| {
        f.want(&name(n), "good", &goal);
        let issue = (n < 4).then_some(100 + n);
        json!({"job":name(n),"state":"landed","at":at - n,"area":"usage","angle":"defect",
            "issue":issue})
    });
    let mut log: Vec<_> = log.collect();
    // The job of an old change can be gone.
    log.push(
        json!({"job":name(5),"state":"landed","at":at - 5,"area":"usage","angle":"defect",
        "issue":105}),
    );
    fs::create_dir_all(f.root().join(".spool/improve/main")).unwrap();
    f.write(
        ".spool/improve/main/progress.json",
        &json!({"serial":5,"granted":0,"areas":{},"log":log}),
    );
    let list = f.map(&["changes"]);
    let told = |answer: &Value| {
        let things = answer["things"].as_array().unwrap().clone();
        let one = |t: Value| {
            (
                t["issue"].as_u64(),
                t["milestone"].as_str().map(str::to_owned),
            )
        };
        things.into_iter().map(one).collect::<Vec<_>>()
    };
    let milestone = || Some("3 of #12".to_owned());
    let want = [
        (Some(101), milestone()),
        (Some(102), None),
        (Some(103), None),
        (None, None),
        (Some(105), None),
    ];
    assert_eq!(told(&list), want, "{list}");
    let one = f.map(&[&format!("change:{}", name(1))]);
    assert_eq!(told(&one), want[..1], "{one}");
    let model = f.told(&["changes"]);
    assert_eq!(told(&model["answers"][0]), want, "{model}");
    assert!(!model.to_string().contains(SECRET), "{model}");
}

#[test]
fn no_history_lists_nothing_and_an_unknown_name_has_no_answer() {
    let f = Factory::new();
    assert!(ids(&f.map(&["changes"])).is_empty());
    assert!(ids(&f.map(&["decisions"])).is_empty());
    let answer = f.told(&["change:absent", "decision:turn.1"]);
    assert_eq!(answer["answers"][0]["nearest"], "changes");
    assert_eq!(answer["answers"][1]["nearest"], "decisions");
}

#[test]
fn a_kind_a_name_and_two_names_have_an_answer() {
    let f = Factory::new().worked();
    // Everything in short, with what came of the last hour.
    let all = f.map(&[]);
    for id in ["account:plan", "computer:local", "agent:helper"] {
        assert!(ids(&all).contains(&id), "{all}");
    }
    let hour = &all["numbers"]["hour"];
    assert_eq!(
        (
            &hour["jobs"],
            &hour["good"],
            &hour["failed"],
            &hour["calls"]
        ),
        (&json!(2), &json!(1), &json!(1), &json!(2))
    );
    let helper = &f.map(&["agent:helper"])["things"][0];
    assert_eq!(
        (&helper["state"], &helper["asks"]),
        (&json!("waits"), &json!("PRIVATE"))
    );
    // An account with what hangs on it and how it did.
    let plan = &f.map(&["account:plan"])["things"][0];
    assert_eq!(linked(plan, "pays for"), ["agent:good"]);
    assert_eq!(linked(plan, "limited by"), ["limit:plan-own"]);
    assert_eq!(plan["numbers"]["day"]["good"], 1);
    assert_eq!(plan["numbers"]["day_before"]["jobs"], 0);
    let computer = &f.map(&["computer:local"])["things"][0];
    assert_eq!(
        (
            &computer["cores"],
            &computer["busy_percent"],
            &computer["load"]
        ),
        (&json!(8), &json!(42.0), &json!(3.5))
    );
    let model = &f.map(&["gpt-6.3-astra"])["things"][0];
    assert_eq!(model["in_use"], json!(["high", "low"]));
    assert_eq!(linked(model, "used by"), ["agent:far", "agent:poor"]);
    assert_eq!(linked(model, "made by"), ["maker:openai"]);
    // A job says who did it, why it failed and what its calls took.
    let failed = f.map(&["jobs", "--failed", "--since", "1h", "--by", "poor"]);
    assert_eq!(ids(&failed), ["job:lost"]);
    let cause = "Its change did not pass the check, after 1 attempt.";
    assert_eq!(failed["things"][0]["cause"], cause);
    assert_eq!(
        failed["says"],
        "Jobs that failed by GPT-6.3-Astra high in the last hour"
    );
    let job = &f.map(&["job:lost"])["things"][0];
    assert_eq!(linked(job, "done by"), ["agent:poor"]);
    assert_eq!(job["calls"][0]["agent"], "agent:poor");
    // The conditions hold for each kind, and an open job goes first.
    assert_eq!(ids(&f.map(&["jobs"]))[0], "job:waits");
    assert_eq!(
        ids(&f.map(&["jobs", "--by", "account:plan", "--state", "verified"])),
        ["job:done"]
    );
    assert_eq!(ids(&f.map(&["agents", "--on", HOST])), ["agent:far"]);
    let first = f.map(&["jobs", "--limit", "1"]);
    assert_eq!((ids(&first).len(), &first["more"]), (1, &json!(2)));
    // The way from one to the other, with a word for each step.
    let path = f.map(&["job:done", "account:plan"])["path"].take();
    let way = [
        "job:done",
        "done by",
        "agent:good",
        "paid by",
        "account:plan",
    ];
    assert_eq!(path, json!(way));
}

#[test]
fn nobody_gets_the_credit_for_a_job_whose_check_passed_before() {
    let f = Factory::new();
    fs::write(f.root().join("PRIVATE_FILE"), "fixed").unwrap();
    f.add("before", "good");
    f.ask(&["queue", "work", "--allow", "subscription"]);
    let job = &f.map(&["job:before"])["things"][0];
    assert_eq!(job["state"], "already_passing", "{job}");
    assert!(job["links"].is_null(), "{job}");
    let agent = &f.map(&["agent:good"])["things"][0];
    assert_eq!(agent["numbers"]["day"], json!({"jobs":0}), "{agent}");
    // It ended, and no change of it passed.
    assert_eq!(f.map(&[])["numbers"]["day"], json!({"jobs":1}));
}

#[test]
fn what_nobody_knows_names_the_nearest_question() {
    let f = Factory::new().worked();
    for (asked, nearest) in [
        ("account:plam", "`spool map account:plan`"),
        ("agent:nobody", "`spool map agents`"),
        ("jbos", "`spool map jobs`"),
        ("unheard-of", "`spool map`"),
    ] {
        let error = f.run(&["map", asked]).unwrap_err();
        assert!(error.contains(nearest), "{asked}: {error}");
    }
    let error = &f.told(&["jobs --failled"])["answers"][0];
    assert_eq!(error["nearest"], "jobs", "{error}");
    // An empty factory has an answer too.
    let empty = Factory::new();
    assert_eq!(empty.map(&["jobs"])["things"], json!([]));
    assert_eq!(empty.map(&[])["numbers"]["week"]["jobs"], 0);
    assert!(
        !empty.root().join(".spool/queue").exists(),
        "a question makes nothing"
    );
}

#[test]
fn what_narrows_a_list_is_never_dropped_without_a_word() {
    let f = Factory::new().worked();
    for (asked, nearest) in [
        (&["--failed"][..], "jobs --failed"),
        (
            &["--since", "2h", "--by", "good"],
            "jobs --since 120m --by good",
        ),
        (&["good", "--state", "failed"], "jobs --state failed"),
        (&["agents", "good", "--limit", "3"], "agents --limit 3"),
    ] {
        let said = f.run(&[&["map"][..], asked].concat()).unwrap_err();
        assert!(
            said.contains(&format!("`spool map {nearest}`")),
            "{asked:?}: {said}"
        );
        let words: Vec<_> = nearest.split(' ').collect();
        f.map(&words);
        let told = f.told(&[&asked.join(" ")]);
        assert_eq!(told["answers"][0]["nearest"], nearest, "{told}");
    }
}

#[test]
fn a_state_that_nothing_is_in_names_those_that_there_are() {
    let f = Factory::new().worked();
    let there = json!(["failed", "queued", "verified"]);
    let empty = f.map(&["jobs", "--state", "faild"]);
    assert_eq!((&empty["things"], &empty["states"]), (&json!([]), &there));
    // Also who looks for a part of them only. A model has nobody to ask.
    let told = &f.told(&["jobs --state running --by good"])["answers"][0];
    assert_eq!((&told["things"], &told["states"]), (&json!([]), &there));
    // One that fails is there, only not by this agent.
    let other = f.map(&["jobs", "--failed", "--by", "good"]);
    assert_eq!(
        (&other["things"], &other["states"]),
        (&json!([]), &json!(null))
    );
    // What became of a change is asked for like its state.
    let nothing = Factory::new().map(&["changes", "--state", "repaired"]);
    assert!(nothing["states"].is_null(), "{nothing}");
}

#[test]
fn a_cause_ends_with_one_full_stop() {
    let f = Factory::new();
    fs::write(f.root().join("worker.py"), "print('No idea.')").unwrap();
    f.add("lost", "poor");
    f.ask(&["queue", "work", "--allow", "subscription"]);
    let job = &f.map(&["job:lost"])["things"][0];
    let cause = "poor: The answer is not in the format of a reply.";
    assert_eq!(job["cause"], cause, "{job}");
}

#[test]
fn what_an_unanswered_job_took_is_in_every_number() {
    let f = Factory::new();
    // One that Spool adds for itself, whose agent gives no answer that can be used.
    f.add("read", "poor");
    f.ask(&["queue", "cancel", "read"]);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(f.root().join("mission.json")).unwrap()).unwrap();
    mission["family"] = json!("review");
    f.write("mission.json", &mission);
    f.ask(&["queue", "add", "mission.json", "--id", "judge"]);
    f.ask(&["queue", "work", "--allow", "subscription"]);
    let job = &f.map(&["job:judge"])["things"][0];
    assert_eq!(job["state"], "unanswered", "{job}");
    // It is neither good nor failed, but it ended and its call took something.
    for whose in [&["agent:poor"][..], &["computer:local"]] {
        let day = &f.map(whose)["things"][0]["numbers"]["day"];
        assert_eq!((&day["jobs"], &day["calls"]), (&json!(1), &json!(1)));
        assert_eq!((&day["good"], &day["failed"]), (&Value::Null, &Value::Null));
    }
    assert_eq!(f.map(&[])["numbers"]["day"]["jobs"], 1);
}

#[test]
fn a_receipt_says_what_its_calls_took_and_older_ones_are_read() {
    let f = Factory::new().worked();
    let file = f.root().join(".spool/queue/jobs/done/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let spent = &receipt["spent"]["good gpt-6.2-sol low"];
    assert_eq!(spent["calls"], 1, "{receipt}");
    let before = f.map(&["agent:good"])["things"][0]["numbers"].take();
    receipt.as_object_mut().unwrap().remove("spent");
    fs::write(&file, receipt.to_string()).unwrap();
    let after = f.map(&["agent:good"])["things"][0]["numbers"].take();
    assert_eq!((&after, &after["week"]["calls"]), (&before, &json!(1)));
}

#[test]
fn a_job_that_no_queue_gave_out_is_in_every_list_and_number() {
    let f = Factory::new();
    // Nothing waits here afterwards. It only writes the mission.
    f.add("waits", "good");
    let alone = ["run", "mission.json", "--id", "alone", "--all-in"];
    f.ask(&[&alone[..], &["--allow", "subscription"]].concat());

    let jobs = f.map(&["jobs"]);
    assert_eq!(ids(&jobs), ["job:waits", "job:alone"], "{jobs}");
    let job = &jobs["things"][1];
    assert_eq!(
        (&job["state"], &job["from"]),
        (&json!("verified"), &json!("record of its run"))
    );
    assert_eq!(linked(job, "done by"), ["agent:good"], "{job}");
    assert_eq!(ids(&f.map(&["jobs", "--by", "good"]))[..], ["job:alone"]);
    for whose in ["agent:good", "account:plan"] {
        let week = &f.map(&[whose])["things"][0]["numbers"]["week"];
        assert_eq!(week["jobs"], 1, "{whose} {week}");
        assert_eq!((&week["good"], &week["calls"]), (&json!(1), &json!(1)));
    }

    // A question to the leader is no job.
    let run = f.root().join(".spool/runs/alone");
    fs::write(run.join("lead.json"), "{}").unwrap();
    assert_eq!(ids(&f.map(&["jobs"])), ["job:waits"]);
}

#[test]
fn answers_together_keep_to_their_size_and_the_first_goes_first() {
    let f = Factory::new().worked();
    let questions = ["jobs --failed", "accounts", "agents", "computers"];
    let ask = |bytes: &str| {
        let args: Vec<_> = questions.iter().flat_map(|q| ["--ask", q]).collect();
        f.map(&[&args[..], &["--bytes", bytes]].concat())
    };
    let whole = ask("24000");
    assert_eq!(whole["left_out"], json!([]));
    let asked: Vec<_> = whole["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["asked"])
        .collect();
    assert_eq!(json!(asked), json!(questions));
    for bytes in ["300", "1500", "3000"] {
        let part = ask(bytes);
        assert!(part.to_string().len() <= bytes.parse().unwrap(), "{part}");
        let cut = |a: &Value| a["more"].is_u64();
        let all = part["answers"].as_array().unwrap();
        assert!(
            all.iter().any(cut) || part["left_out"][0].is_string(),
            "{part}"
        );
    }
}

/// Every text in a record, by its place.
fn texts(value: &Value, at: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) => out.push((at.into(), text.clone())),
        Value::Array(list) => {
            let rows = list.iter().enumerate();
            rows.for_each(|(n, v)| texts(v, &format!("{at}/{n}"), out));
        }
        Value::Object(map) => map.iter().for_each(|(k, v)| {
            texts(
                v,
                &format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")),
                out,
            );
        }),
        _ => {}
    }
}

fn records(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => records(&path, out),
            false if path.extension().is_some_and(|e| e == "json") => out.push(path),
            false => {}
        }
    }
}

/// The last ones are about the other computer, by the name that a model knows or by
/// one that is nearly its own.
const QUESTIONS: [&str; 20] = [
    "",
    "accounts",
    "limits",
    "models",
    "tools",
    "computers",
    "agents",
    "jobs",
    "jobs --failed",
    "job:lost",
    "job:done",
    "job:waits",
    "agent:far",
    "job:lost account:desk",
    "agents --on computer:peer-d673",
    "agent:far computer:peer-d673",
    "den-mak",
    "changes",
    "change:improve-main-usage-1",
    "decisions",
];

/// What the answers say about each kind of record.
const KNOWN: [&str; 4] = [
    "job:lost",
    "agent:far",
    "account:desk",
    "did not pass the check",
];

#[test]
fn a_secret_in_any_field_of_any_record_never_reaches_a_model() {
    let f = Factory::new().worked();
    changed(&f);
    let whole = f.told(&QUESTIONS);
    let text = whole.to_string();
    for known in KNOWN {
        assert!(text.contains(known), "{known} is missing in {text}");
    }
    // What stands around a secret says which fact it is.
    let leak = |text: &str| {
        let at = text.find(SECRET).or(text.find(HOST))?;
        let from = (0..=at.saturating_sub(80)).rfind(|n| text.is_char_boundary(*n))?;
        Some(text[from..at].to_owned())
    };
    assert_eq!(leak(&text), None, "in the records as they are");
    // The computer has another name for a model, and that one works in a question.
    let other = whole["answers"][5]["things"].as_array().unwrap().iter();
    let mut other = other
        .filter_map(|t| t["id"].as_str())
        .filter(|id| id.contains("peer-"));
    let other = other.next().expect("a name for the other computer");
    let again = f.told(&[other]);
    assert_eq!(again["answers"][0]["things"][0]["id"], other);
    // A model may read these names. Where one stands, another name is no secret.
    let names = [
        "good", "poor", "far", "plan", "desk", "done", "lost", "waits", "low", "high",
    ];
    let named = |text: &str| {
        let text = text.trim_start_matches("q-");
        names.contains(&text) || text.starts_with("gpt-6.")
    };
    let mut files = vec![];
    records(&f.root().join(".spool"), &mut files);
    let (mut tried, mut leaks) = (0, vec![]);
    for file in files {
        let before = fs::read(&file).unwrap();
        let value: Value = serde_json::from_slice(&before).unwrap();
        let mut all = vec![];
        texts(&value, "", &mut all);
        for (at, old) in all.into_iter().filter(|(_, old)| !named(old)) {
            // Spool writes its reasons itself, so there only a path can be a secret.
            let own = ["/why", "/reason"].iter().any(|name| at.ends_with(name));
            let secret = if own {
                "Waits for /PRIVATE/folder."
            } else {
                "PRIVATE"
            };
            let mut changed = value.clone();
            *changed.pointer_mut(&at).unwrap() = json!(secret);
            fs::write(&file, changed.to_string()).unwrap();
            // The copy that keeps the receipts warm would hide the change.
            let _ = fs::remove_file(f.root().join(".spool/queue/receipts.copy"));
            let args: Vec<_> = QUESTIONS.iter().flat_map(|q| ["--ask", q]).collect();
            let told = f.run(&[&["map"], &args[..]].concat());
            let place = format!("{} {at}, which said {old:?}", file.display());
            let told = told.unwrap_or_default().to_string();
            leaks.extend(leak(&told).map(|told| format!("{place}: {told}")));
            // A record that nobody can read any more would prove nothing.
            tried += u32::from(KNOWN.iter().all(|known| told.contains(known)));
        }
        fs::write(&file, before).unwrap();
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    assert!(tried > 40, "only {tried} fields still had an answer");
    println!("{tried} fields");
}

#[test]
fn the_questions_about_work_and_accounts_have_an_answer() {
    let f = Factory::new().worked();
    // It waits for an agent that is off.
    f.ask(&["pool", "--off", "good"]);
    f.ask(&["queue", "work", "--allow", "subscription"]);
    let commands = documented("## Ask who works and what is left");
    let got: Vec<_> = commands.iter().map(|cmd| f.map(cmd)).collect();
    let expected = [
        vec!["job:lost"],
        vec!["job:waits"],
        vec!["account:plan"],
        vec!["computer:local"],
        vec!["limit:plan-own"],
        vec![],
        vec![],
    ];
    assert_eq!(got.len(), expected.len());
    for (answer, want) in got.iter().zip(expected) {
        assert_eq!(ids(answer), want, "{answer}");
    }
    let first = |n: usize| &got[n]["things"][0];
    let failed = "Its change did not pass the check, after 1 attempt.";
    assert_eq!(first(0)["cause"], failed);
    assert_eq!(first(1)["state"], "blocked", "{}", first(1));
    assert!(first(1)["reason"].is_string(), "{}", first(1));
    assert_eq!(linked(first(2), "pays for"), ["agent:good"]);
    assert!(first(4)["percent_left"].is_number());
}

#[test]
fn what_others_landed_as_one_commit_is_known_for_each_project() {
    let f = Factory::new();
    let landed = |of: &str, titles: &[&str]| {
        let tree = f.root().join(".spool/improve").join(of).join("tree");
        fs::create_dir_all(&tree).unwrap();
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            git.args(["-c", "user.name=Op", "-c", "user.email=op@localhost"]);
            git.args(["-c", "commit.gpgsign=false"]).current_dir(&tree);
            assert!(git.args(args).output().unwrap().status.success());
        };
        git(&["init", "-q", "-b", "spool/improve"]);
        for title in titles {
            git(&["commit", "-q", "--allow-empty", "-m", title]);
        }
    };
    landed(
        "app",
        &[
            "Read it once (#12)\n\nIt was read twice.\n",
            "Say (#4) better",
        ],
    );
    landed("site", &["Revert \"A page (#8)\" (#12)"]);
    let answer = f.map(&["changes", "--since", "1h"]);
    let mut told: Vec<_> = answer["things"].as_array().unwrap().iter().collect();
    told.sort_by_key(|t| t["id"].to_string());
    let told: Vec<_> = told
        .iter()
        .map(|t| (&t["id"], &t["pull"], &t["title"], &t["from"]))
        .collect();
    let from = |of: &str| json!(format!("the Git history of the project of {of}"));
    assert_eq!(
        told,
        [
            (
                &json!("change:pull-12"),
                &json!(12),
                &json!("Read it once"),
                &from("app")
            ),
            (
                &json!("change:pull-12-site"),
                &json!(12),
                &json!("Revert \"A page (#8)\""),
                &from("site")
            ),
        ]
    );
}

#[test]
fn what_the_log_forgot_and_what_others_merged_is_in_the_history() {
    let f = Factory::new();
    changed(&f);
    let tree = f.root().join(".spool/improve/main/tree");
    fs::create_dir_all(&tree).unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=Spool", "-c", "user.email=spool@localhost"]);
        git.args(["-c", "commit.gpgsign=false"]).current_dir(&tree);
        let out = git.args(args).output().unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "-b", "spool/improve"]);
    let commit = |said: &str| {
        git(&["commit", "-q", "--allow-empty", "-m", said]);
        git(&["rev-parse", "HEAD"])
    };
    let old = commit(
        "Read a file once\n\nIt was read twice.\n\nReviewed by poor: It is good: really.\n\n\
         Spool-Job: improve-main-docs-0\nWritten-By: good\n",
    );
    commit(&format!(
        "Read it to the end\n\nSpool-Job: improve-main-docs-9\nWritten-By: poor\nRepairs: {old}\n"
    ));
    commit("Merge pull request #12 from someone/fix\n\nPRIVATE title\n");
    commit("Merge pull request #13 from acme/spool/improve\n\nWhat the loop did\n");
    // It has the form of one of the loop's, but is none.
    commit("Fix it\n\nSpool-Job: PRIVATE\n");
    commit("Say it better\n\nSpool-Job: improve-other-docs-3\n");
    // Nor is what somebody else wrote into a commit of their own.
    let theirs = "Say it so (#14)\n\nReviewed by poor: Good.\n\nSpool-Job: improve-main-docs-7\n";
    let who = "--author=Somebody <somebody@example.invalid>";
    git(&["commit", "-q", "--allow-empty", who, "-m", theirs]);
    // The log knows more of this one.
    commit("Another title\n\nSpool-Job: improve-main-usage-1\nWritten-By: far\n");

    let landed = f.map(&["changes", "--state", "landed", "--since", "1h"]);
    let mut found = ids(&landed);
    found.sort_unstable();
    let want = [
        "change:improve-main-docs-0",
        "change:improve-main-docs-9",
        "change:improve-main-tests-5",
        "change:pull-12",
        "change:pull-14",
        "change:undo-main-usage-6",
    ];
    assert_eq!(found, want, "{landed}");
    assert!(landed.get("back_to").is_none(), "that is all there is");
    let docs = &f.map(&["change:improve-main-docs-0"])["things"][0];
    assert_eq!(docs["area"], "docs");
    assert_eq!(docs["commit"], json!(old));
    assert_eq!(docs["why"], "It is good: really.");
    assert_eq!(docs["outcome"], "repaired");
    assert_eq!(linked(docs, "written by"), ["agent:good"]);
    assert_eq!(linked(docs, "judged by"), ["agent:poor"]);
    assert_eq!(linked(docs, "repaired by"), ["change:improve-main-docs-9"]);
    assert_eq!(f.map(&[&old])["things"][0], *docs);
    let pull = &f.map(&["change:pull-12"])["things"][0];
    assert_eq!(
        (&pull["pull"], &pull["title"]),
        (&json!(12), &json!("PRIVATE title"))
    );
    let logged = &f.map(&["changes", "--by", "account:plan"]);
    assert!(
        ids(logged).contains(&"change:improve-main-usage-1"),
        "{logged}"
    );
    // What never landed is in no history, and no title leaves this computer.
    let told = f.told(&["changes", "change:pull-12", "changes --state refused"]);
    assert!(!told.to_string().contains(SECRET), "{told}");
    let refused = &told["answers"][2]["things"];
    assert_eq!(refused[0]["id"], "change:improve-main-tests-4");
}

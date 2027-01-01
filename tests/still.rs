//! What Spool says when something stands still, and what it leaves to its own loop.
//! The state of a loop is made up in the shape that a real one had.
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MINUTE: u64 = 60;

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.unwrap().as_secs()
}

/// A factory whose loop runs, as far as anybody can tell from its files.
struct Factory {
    dir: tempfile::TempDir,
    _runs: File,
}

impl Factory {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let group = json!({"billing":"local","spare":false,"slots":8,"limit":100});
        let worker =
            |group: &str| json!({"group":group,"units":1,"context_bytes":8192,"command":["true"]});
        let pool = json!({"version":1,"default":"a","groups":{"a":group,"b":group},
            "resources":{"a":worker("a"),"b":worker("b")},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}});
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        fs::create_dir_all(root.join(".spool/improve/main")).unwrap();
        let runs = File::create(root.join(".spool/improve/main/lock")).unwrap();
        runs.lock().unwrap();
        Self { dir, _runs: runs }
    }

    fn state(&self) -> std::path::PathBuf {
        self.dir.path().join(".spool")
    }

    /// Somebody has looked for that long already.
    fn looked(&self, minutes: u64) {
        let look = json!({"as_of":now(),"began":now() - minutes * MINUTE,"events":[]});
        fs::write(self.state().join("still.json"), look.to_string()).unwrap();
    }

    fn loop_is(&self, log: &[Value], more: Value) {
        let mut progress = json!({"serial":1,"granted":0,"areas":{},"log":log});
        let all = progress.as_object_mut().unwrap();
        all.extend(more.as_object().unwrap().clone());
        let path = self.state().join("improve/main/progress.json");
        fs::write(path, progress.to_string()).unwrap();
    }

    fn cli(&self, args: &[&str]) -> std::process::Output {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        let spool = spool.current_dir(self.dir.path()).args(args);
        spool.env("HOME", self.dir.path()).output().unwrap()
    }

    /// What a short shift finds.
    fn finds(&self) -> Vec<Value> {
        let written = || {
            fs::metadata(self.state().join("still.json"))
                .and_then(|m| m.modified())
                .ok()
        };
        let before = written();
        let mut shift = Command::new(env!("CARGO_BIN_EXE_spool"));
        shift
            .current_dir(self.dir.path())
            .env("HOME", self.dir.path());
        shift
            .args(["queue", "work", "--for-seconds", "60"])
            .stdout(Stdio::null());
        let mut shift = shift.spawn().unwrap();
        while written().is_none() || written() == before {
            assert!(shift.try_wait().unwrap().is_none(), "the shift ended");
            thread::sleep(Duration::from_millis(20));
        }
        let found = self.status(&["queue", "status"])["still"].clone();
        let whole = self.status(&["status"])["still"].clone();
        self.cli(&["queue", "stop"]);
        assert!(shift.wait().unwrap().success());
        assert_eq!(whole, found);
        found.as_array().cloned().unwrap_or_default()
    }

    fn status(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.cli(args).stdout).unwrap()
    }
}

/// So many changes that came to a state so many minutes ago.
fn changes(state: &str, count: usize, minutes: u64) -> Vec<Value> {
    let change = |n| {
        json!({"job":format!("improve-main-{state}-{minutes}-{n}"),"area":"a","angle":"defect",
            "state":state,"at":now() - minutes * MINUTE})
    };
    (0..count).map(change).collect()
}

fn says(row: &Value) -> &str {
    row["says"].as_str().unwrap()
}

#[test]
fn a_place_that_is_idle_while_an_issue_is_open_does_not_count_as_out_of_work() {
    let factory = Factory::new();
    let issue = |status: &str| json!({"title":"","text":"","status":status});
    let places = |statuses: &[&str]| {
        let _ = fs::remove_file(factory.state().join("queue/places.json"));
        let issues = statuses.iter().enumerate();
        let issues = issues.map(|(n, status)| (n.to_string(), issue(status)));
        let issues: serde_json::Map<_, _> = issues.collect();
        factory.loop_is(&[], json!({"tracker":{"why":null,"issues":issues}}));
        factory.finds();
        let report = factory.status(&["analytics"])["places"]["places"].clone();
        let rows = report.as_array().unwrap().iter();
        rows.map(|row| (row["does"].clone(), row["share_bps"].clone()))
            .collect::<Vec<_>>()
    };
    // Sixteen places are free. Nobody can begin with the last two.
    assert_eq!(
        places(&[
            "In line for a.",
            "A worker has to find its area first.",
            "In line for b.",
            "It is taken.",
            "It is being worked on.",
        ]),
        [
            (json!("no_job"), json!(8125)),
            (json!("open_issue"), json!(1875))
        ]
    );
    let none = [(json!("no_job"), json!(10_000))];
    assert_eq!(places(&["It is taken."]), none);
    // Nor while a person has paused the loop.
    fs::write(factory.state().join("improve/main/paused"), "").unwrap();
    assert_eq!(places(&["In line for a."]), none);
}

#[test]
fn status_carries_open_issue_when_labeled_issues_wait_and_no_job_is_waiting() {
    let factory = Factory::new();
    let issue = |status: &str| json!({"title":"","text":"","status":status});
    let why = |statuses: &[&str]| {
        let issues = statuses.iter().enumerate();
        let issues = issues.map(|(n, status)| (n.to_string(), issue(status)));
        let issues: serde_json::Map<_, _> = issues.collect();
        factory.loop_is(&[], json!({"tracker":{"why":null,"issues":issues}}));
        factory.status(&["status"])["idle_why"].clone()
    };
    let open = why(&["In line for a.", "A worker has to find its area first."]);
    assert!(
        open.as_object()
            .unwrap()
            .values()
            .any(|reason| reason == "open_issue"),
        "{open}"
    );
    let none = why(&["It is taken."]);
    let reasons = none.as_object().unwrap();
    assert!(!reasons.is_empty(), "{none}");
    assert!(reasons.values().all(|reason| reason == "no_job"), "{none}");
}

#[test]
fn changes_that_wait_while_nothing_lands_are_the_first_line_with_the_reason() {
    let factory = Factory::new();
    // Something landed every other minute. Then one change failed a check, and 43
    // others waited for it for more than an hour, with 16 agents idle.
    let mut log: Vec<_> = (70..90)
        .flat_map(|at| changes("landed", 2, 2 * at - 66))
        .collect();
    log.extend(changes("landing", 43, 73));
    factory.looked(300);
    factory.loop_is(&log, json!({}));
    let found = factory.finds();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["kind"], "landing");
    assert_eq!(found[0]["places"], 16);
    assert!(
        says(&found[0]).starts_with("Nothing landed for 73 minutes: "),
        "{}",
        found[0]
    );
    let first = &found[0];
    assert_eq!(
        (&first["turn"], &first["said"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(first["evidence"]["waiting"], 43);
    // It was the formatter, and that change is out. The others wait less long, but
    // nothing has landed since, so it is still the same standstill.
    let mut broke = changes("broke", 1, 1);
    broke[0]["why"] = json!("These checks failed with it: style in /home/somebody/project");
    log.truncate(40);
    log.extend(changes("landing", 42, 50));
    log.extend(broke.clone());
    factory.loop_is(&log, json!({}));
    let next = &factory.finds()[0];
    assert_eq!(next["id"], first["id"]);
    assert_eq!(
        says(next),
        "Nothing landed for 73 minutes: these checks failed with it: style in …. Spool set \
         that change aside and goes on with the others."
    );
    assert_eq!(next["what"], "Nothing landed for 73 minutes");
    // Whoever acts on it can tell Spool's words from those of others, and a command
    // from a sentence.
    assert_eq!(next["why"], "a change failed a check with the others");
    let said = json!({"by":"a check","text":"these checks failed with it: style in …"});
    assert_eq!(next["said"], said);
    assert_eq!(next["evidence"]["job"], broke[0]["job"]);
    assert_eq!(next["helps"][0], json!({"run":["improve","status"]}));
    assert!(next["helps"][1]["say"].is_string());
    // Something landed. Now anybody can say how long it took.
    assert!(!factory.state().join("stills.jsonl").exists());
    log.extend(changes("landed", 9, 0));
    factory.loop_is(&log, json!({}));
    assert_eq!(factory.finds(), [] as [Value; 0]);
    let past = fs::read_to_string(factory.state().join("stills.jsonl")).unwrap();
    let past: Value = serde_json::from_str(&past).unwrap();
    assert_eq!(past["id"], first["id"]);
    assert!(past["ended"].as_u64().unwrap() >= first["since"].as_u64().unwrap() + 73 * MINUTE);
}

#[test]
fn standstills_of_one_kind_in_one_day_are_counted_together() {
    let factory = Factory::new();
    let day = now() / 86_400 * 86_400;
    // So many minutes before a day begins or after it, for so many minutes.
    let line = |kind: &str, ended: i64, minutes: u64, does: &str| {
        let ended = day.checked_add_signed(ended * 60).unwrap();
        json!({"id":"x","kind":kind,"key":"main","since":ended - minutes * MINUTE,"places":4,
            "why":"","does":does,"ended":ended})
    };
    // The first version wrote no more than this. Nobody can read the last line.
    let older = json!({"kind":"landing","since":day - 90 * MINUTE,"ended":day});
    let lines = [
        line("landing", -5, 40, "It tried again."),
        line("worker", -5, 10, "Others got its jobs."),
        older,
        line("landing", 0, 20, "It tried again."),
        line("landing", 0, 10, "It set that change aside."),
        line("gone", 0, 1, ""),
        line("landing", -9 * 1440, 10, ""),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    fs::write(factory.state().join("stills.jsonl"), text + "{\"kind\":").unwrap();
    let row = |day: u64,
               kind: &str,
               what: &str,
               (count, all, longest): (u64, u64, u64),
               does: &str| {
        json!({"day_start":day,"kind":kind,"what":what,"count":count,"lasted_seconds":all * MINUTE,
            "longest_seconds":longest * MINUTE,"does":does})
    };
    let before = day - 86_400;
    let rows = json!([
        row(day, "gone", "gone", (1, 1, 1), ""),
        row(
            day,
            "landing",
            "Nothing landed",
            (3, 120, 90),
            "It set that change aside."
        ),
        row(
            before,
            "landing",
            "Nothing landed",
            (1, 40, 40),
            "It tried again."
        ),
        row(
            before,
            "worker",
            "An agent gave no answer",
            (1, 10, 10),
            "Others got its jobs."
        ),
    ]);
    assert_eq!(factory.status(&["analytics"])["stills"], rows);
}

#[test]
fn a_loop_that_usually_lands_seldom_may_take_longer() {
    let factory = Factory::new();
    let mut log: Vec<_> = (1..9).flat_map(|n| changes("landed", 3, 30 * n)).collect();
    log.extend(changes("landing", 2, 30));
    factory.looked(300);
    factory.loop_is(&log, json!({}));
    assert_eq!(factory.finds(), [] as [Value; 0]);
}

#[test]
fn a_loop_that_hangs_is_noticed_from_outside_and_becomes_a_defect_once() {
    let factory = Factory::new();
    let progress = factory.state().join("improve/main/progress.json");
    let hangs = |minutes: u64| {
        factory.loop_is(&[], json!({}));
        let file = File::options().write(true).open(&progress).unwrap();
        let then = SystemTime::now() - Duration::from_secs(minutes * MINUTE);
        file.set_modified(then).unwrap();
    };
    let defect = factory.state().join("defects/still-round.json");
    // Nobody looked before, or this computer slept. So it can have been busy.
    hangs(75);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    factory.looked(300);
    hangs(20);
    let found = factory.finds();
    assert!(says(&found[0]).starts_with("The improvement loop stood still for 20 minutes: "));
    assert!(!defect.exists());
    // Spool could not end it.
    hangs(75);
    factory.finds();
    let idea: (String, String) = serde_json::from_slice(&fs::read(&defect).unwrap()).unwrap();
    assert_eq!(idea.0, "src/queue/improve.rs");
    assert!(idea.1.contains("stood still for 75 minutes") && idea.1.contains("16 agents"));
    assert_eq!(factory.finds()[0]["turn"], true);
    // The loop took it. The same goes on, and that is no new idea.
    fs::remove_file(&defect).unwrap();
    factory.finds();
    assert!(!defect.exists());
    // It goes on, so nothing stands still any more. The next step has its own time.
    hangs(1);
    assert_eq!(factory.finds(), [] as [Value; 0]);
}

#[test]
fn a_pass_of_dependency_repairs_may_take_its_time_and_one_that_hangs_is_noticed() {
    let factory = Factory::new();
    let progress = factory.state().join("improve/main/progress.json");
    let issues =
        json!({"issues":{"12":{"title":"one","text":"a","sorted":{},"status":"In line for a."}}});
    // A change waits to land and an issue to be begun, both since the pass began.
    let pass = |minutes: u64, repairs: Value| {
        let more = json!({"tracker":issues,"repairs":repairs});
        factory.loop_is(&changes("landing", 1, minutes), more);
        let file = File::options().write(true).open(&progress).unwrap();
        let then = SystemTime::now() - Duration::from_secs(minutes * MINUTE);
        file.set_modified(then).unwrap();
        let since = now() - minutes * MINUTE;
        let row = json!({"kind":"issues","key":"loop","since":since,"places":0,"why":"","does":""});
        let look = json!({"as_of":now(),"began":now() - 600 * MINUTE,"events":[],"young":[row]});
        fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
        factory.finds()
    };
    let repairs = |minutes: u64| {
        let began = now() - minutes * MINUTE;
        json!({"now":"npm in desktop","since":began,"began":began})
    };
    let defect = factory.state().join("defects");
    // Each repair installs the packages and runs all tests.
    assert_eq!(pass(35, repairs(35)), [] as [Value; 0]);
    assert_eq!(pass(59, repairs(59)), [] as [Value; 0]);
    // By then the repairs of one project have ended, or somebody has to look.
    let found = pass(80, repairs(80));
    let says: Vec<_> = found.iter().map(says).collect();
    let round = "The improvement loop stood still for 80 minutes: its dependency repairs take that \
                 long. It goes on once that ends.";
    assert!(says.contains(&round), "{says:?}");
    assert!(found.iter().all(|row| row["turn"] == false), "{found:?}");
    assert!(!defect.exists());
    let found = pass(160, repairs(160));
    let round = found.iter().find(|row| row["kind"] == "round");
    assert_eq!(round.unwrap()["turn"], true, "{found:?}");
    assert!(defect.join("still-round.json").exists());
    // Short passes hide nothing, and neither does one that is over.
    for took in [30, 2400] {
        let found = pass(20, json!({"took":took}));
        let kinds: Vec<_> = found.iter().map(|row| row["kind"].as_str()).collect();
        assert!(kinds.contains(&Some("round")), "{kinds:?}");
        // What waits for the loop did so during the pass.
        assert_eq!(kinds.contains(&Some("landing")), took == 30, "{kinds:?}");
    }
}

#[test]
fn a_request_that_stays_open_and_a_release_that_fails_say_so() {
    let factory = Factory::new();
    let delivery = |stage: &str, more: Value| {
        let mut all = json!({"stage":stage,"at":now(),"commit":"","merged":1,"number":162});
        all.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({"delivery":all})
    };
    let since = |kind: &str, key: &str, minutes: u64| {
        let row = json!({"kind":kind,"key":key,"since":now() - minutes * MINUTE,"places":0,"why":"","does":""});
        let look = json!({"as_of":now(),"began":now() - 600 * MINUTE,"events":[],"young":[row]});
        fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
    };
    // It is sent again and again, because `main` moves. That is still the same request.
    since("request", "main-162", 100);
    factory.loop_is(
        &[],
        delivery(
            "checking",
            json!({"why":"What failed on GitHub runs once more"}),
        ),
    );
    assert_eq!(
        says(&factory.finds()[0]),
        "A pull request of the loop is open for 100 minutes: what failed on GitHub runs once \
         more. Spool merges it once its checks pass."
    );
    since("request", "main-161", 100);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    since("release", "main", 45);
    let failed = json!({"then":"abc","why":"the follow-up failed: see /home/somebody/shipped.log"});
    factory.loop_is(&[], delivery("idle", failed));
    let fails = "What follows a merge did not work for 45 minutes: the command in `then` failed. \
                 Spool runs it again every five minutes.";
    assert_eq!(says(&factory.finds()[0]), fails);
    // The next request is open by now, and the record says how that one goes.
    let next = json!({"then":"abc","fails":true,"why":"In GitHub's merge queue"});
    factory.loop_is(&[], delivery("checking", next));
    assert_eq!(says(&factory.finds()[0]), fails);
    // And while a release waits or runs, a request can still stand still.
    since("request", "main-162", 100);
    factory.loop_is(&[], delivery("checking", json!({"then":"abc"})));
    assert!(says(&factory.finds()[0]).starts_with("A pull request of the loop is open for 100"));
}

#[test]
fn agents_that_fail_since_the_pool_changed_are_one_event_at_once() {
    let factory = Factory::new();
    let since = now() - 5 * MINUTE;
    let rest = json!({"calls":3,"since":since,"family":"fix","others":false,"lately":[3,900]});
    let calls = json!({"pool":"new","before":"old","changed_at":since,"answered":{}});
    let ledger = json!({"spent":{},"pending":{},"rests":{"a":rest,"b":rest},"calls":calls});
    fs::write(factory.state().join("capacity.json"), ledger.to_string()).unwrap();
    let found = factory.finds();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        says(&found[0]),
        "a and b gave no answer for 5 minutes: all 6 calls since the pool changed broke off \
         within 1 second. Look at what the last change of the pool did to them."
    );
    assert_eq!(
        (&found[0]["key"], &found[0]["turn"]),
        (&json!("pool"), &json!(false))
    );
    // What helps one worker is no command for the pool.
    let helps = found[0]["helps"].as_array().unwrap();
    assert!(helps.iter().all(|help| help["run"].is_null()));
}

/// A network that wants a sign-in answers every reader with its own page.
#[test]
fn jobs_that_wait_because_no_account_can_be_read_are_a_standstill() {
    let factory = Factory::new();
    let root = factory.dir.path();
    let readers = |said: &str| {
        let mut pool: Value =
            serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
        for id in ["a", "b"] {
            let window = format!("{id}-week");
            pool["windows"][&window] =
                json!({"kind":"observed","limit":100,"max_age_seconds":3600});
            pool["groups"][id]["windows"] = json!([window]);
            pool["collectors"][id] =
                json!({"command":["sh","-c",said.replace("WINDOW", &window)],"windows":[window]});
        }
        fs::write(root.join("pool.json"), pool.to_string()).unwrap();
        factory.cli(&["usage", "--refresh"]);
    };
    let since = |minutes: u64| {
        let row = json!({"kind":"unread","key":"accounts","since":now() - minutes * MINUTE,
            "places":0,"why":"","does":""});
        let look = json!({"as_of":now(),"began":now() - 600 * MINUTE,"events":[],"young":[row]});
        fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
    };
    let asked = || {
        let entries = factory.status(&["inbox"])["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == "unread");
        entries
    };
    readers("echo '<html>Sign in to this network</html>'");
    fs::write(root.join("code"), "broken").unwrap();
    let mission = json!({"version":1,"family":"fix","goal":"Repair it.","root":".","timeout_ms":20000,"budget":2,
        "files":["code"],"writable":["code"],"verify":["grep","-qx","fixed","code"]});
    fs::write(root.join("mission.json"), mission.to_string()).unwrap();
    factory.status(&["queue", "add", "mission.json", "--id", "job"]);
    // One that is only busy has answered by then.
    since(5);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    assert_eq!(asked(), [] as [Value; 0]);
    since(25);
    let found = factory.finds();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        says(&found[0]),
        "Nobody could read what is left of a and b for 25 minutes, and jobs wait: it printed a \
         web page in place of a reading. Networks that want a sign-in first answer like that. \
         Open a page in a browser here and see. Spool asks again every minute, and the jobs go \
         on as soon as an answer comes."
    );
    assert_eq!(found[0]["helps"][0], json!({"run":["usage","--refresh"]}));
    // A person hears of it once, with what the readers said.
    let asked = asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        (&asked[0]["waiting"], &asked[0]["since"]),
        (&json!(1), &found[0]["since"])
    );
    assert!(
        asked[0]["why"]
            .as_str()
            .unwrap()
            .contains("printed a web page")
    );

    let good = r#"echo "{\"version\":1,\"observed_at\":$(date +%s),\"windows\":{\"WINDOW\":{\"remaining_bps\":5000,\"reset_at\":$(($(date +%s)+90000))}}}""#;
    readers(good);
    since(25);
    assert_eq!(factory.finds(), [] as [Value; 0]);
}

#[test]
fn places_that_stay_free_while_labeled_issues_wait_are_a_standstill() {
    let factory = Factory::new();
    let issues = |rows: Value| {
        factory.loop_is(&[], json!({"tracker":{"issues": rows}}));
    };
    let waiting = json!({
        "12":{"title":"one","text":"a","sorted":{},"status":"In line for a."},
        "13":{"title":"two","text":"b","sorted":{},"status":"In line for a."},
        "14":{"title":"three","text":"c","sorted":{},"status":"A worker has to find its area first."}
    });
    let since = |minutes: u64| {
        let row = json!({"kind":"issues","key":"loop","since":now() - minutes * MINUTE,
            "places":0,"why":"","does":""});
        let look = json!({"as_of":now(),"began":now() - 600 * MINUTE,"events":[],"young":[row]});
        fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
    };
    issues(waiting.clone());
    // It has not lasted its usual time yet.
    since(5);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    since(12);
    let found = factory.finds();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["kind"], "issues");
    assert_eq!(found[0]["places"], 16);
    assert_eq!(found[0]["evidence"]["issues"], 3);
    assert_eq!(found[0]["evidence"]["places"], 16);
    assert!(
        says(&found[0]).starts_with("Places were free for 12 minutes: "),
        "{}",
        found[0]
    );
    assert!(
        says(&found[0]).contains("16 places and 3 labeled issues waited, and nothing was begun"),
        "{}",
        found[0]
    );
    // Every free place has a job.
    let mut pending = serde_json::Map::new();
    for n in 0..8 {
        let job = json!({"groups":["a"],"step":1,"role":"writer","total_units":1});
        pending.insert(format!("a{n}"), job);
        let job = json!({"groups":["b"],"step":1,"role":"writer","total_units":1});
        pending.insert(format!("b{n}"), job);
    }
    let ledger = json!({"spent":{},"pending":pending});
    fs::write(factory.state().join("capacity.json"), ledger.to_string()).unwrap();
    since(12);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    fs::remove_file(factory.state().join("capacity.json")).unwrap();
    let counts = |more: Value| {
        let mut rows = waiting.clone();
        rows["15"] = more;
        issues(rows);
        since(12);
        let found = factory.finds();
        found.first().map(|row| row["evidence"]["issues"].clone())
    };
    // What somebody else took hides no issue that waits beside it. One that fits no area
    // cannot be begun.
    let taken = json!({"title":"","text":"d","sorted":{},"status":"It is taken."});
    assert_eq!(counts(taken), Some(json!(3)));
    let none = "It fits no area. Add a label that names one.";
    let lost = json!({"title":"","text":"d","sorted":{},"status":none});
    assert_eq!(counts(lost), Some(json!(3)));
    // The loop is at work on one.
    let begun = json!({"title":"","text":"d","sorted":{},"state":"writing",
        "status":"It is being worked on."});
    assert_eq!(counts(begun), None);
    // A person who paused the loop or the queue wants it so.
    issues(waiting);
    let paused = factory.state().join("improve/main/paused");
    fs::write(&paused, "").unwrap();
    since(12);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    fs::remove_file(paused).unwrap();
    assert!(factory.cli(&["queue", "pause"]).status.success());
    since(12);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    assert!(factory.cli(&["queue", "resume"]).status.success());
    since(12);
    assert_eq!(factory.finds().len(), 1);
    // No labeled issue is open.
    issues(json!({}));
    since(12);
    assert_eq!(factory.finds(), [] as [Value; 0]);
}

#[test]
fn a_shift_that_hangs_itself_is_noticed_by_whoever_asks() {
    let factory = Factory::new();
    fs::create_dir_all(factory.state().join("queue")).unwrap();
    let shift = File::create(factory.state().join("queue/worker.lock")).unwrap();
    let look = |minutes: u64| {
        let at = now() - minutes * MINUTE;
        let look = json!({"as_of":at,"began":at,"events":[]});
        fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
        factory.status(&["queue", "status"])["still"].clone()
    };
    // It has ended, so nobody looks and nothing stands still.
    assert_eq!(look(12), Value::Null);
    shift.lock().unwrap();
    assert!(says(&look(12)[0]).starts_with("The queue stood still for 12 minutes: "));
    assert_eq!(look(1), Value::Null);
}

/// Half a second after somebody opens the laptop, before the shift has looked again.
#[cfg(unix)]
#[test]
fn a_queue_did_not_stand_still_while_the_computer_slept() {
    let factory = Factory::new();
    factory.finds();
    let path = factory.state().join("still.json");
    let mut look: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let shift = File::create(factory.state().join("queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    let night = 9 * 60 * MINUTE;
    look["as_of"] = json!(look["as_of"].as_u64().unwrap() - night);
    look["events"] = json!([{"kind":"landing","key":"main","since":now() - night - 30 * MINUTE,
        "places":3,"why":"a check fails","does":"Spool set it aside."}]);
    let began = File::create(factory.state().join("queue/worker.json")).unwrap();
    began
        .set_modified(SystemTime::now() - Duration::from_secs(2 * night))
        .unwrap();
    let still = |look: &Value| {
        fs::write(&path, look.to_string()).unwrap();
        factory.status(&["queue", "status"])["still"].clone()
    };
    // Only the clock on the wall went on.
    assert_eq!(still(&look), Value::Null);
    // The other one began anew, or nobody wrote it down. Then it may well be a standstill.
    for awake in [json!(1_u64 << 40), Value::Null] {
        look["awake"] = awake;
        let found = still(&look);
        assert_eq!(found.as_array().unwrap().len(), 2, "{found}");
        assert!(says(&found[0]).starts_with("The queue stood still for 9 hours: "));
    }
}

#[test]
fn a_shift_that_has_just_begun_is_not_blamed_for_the_night_before() {
    let factory = Factory::new();
    fs::create_dir_all(factory.state().join("queue")).unwrap();
    let shift = File::create(factory.state().join("queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    let row = json!({"kind":"landing","key":"main","since":now() - 1300 * MINUTE,"places":3,
        "why":"a check fails","does":"Spool set it aside."});
    let at = now() - 1200 * MINUTE;
    let look = json!({"as_of":at,"began":at,"events":[row]});
    fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
    // It runs all checks before its first look.
    let begun = |minutes: u64| {
        let file = File::create(factory.state().join("queue/worker.json")).unwrap();
        let ago = Duration::from_secs(minutes * MINUTE);
        file.set_modified(SystemTime::now() - ago).unwrap();
        factory.status(&["queue", "status"])["still"].clone()
    };
    assert_eq!(begun(0), Value::Null);
    let found = begun(12);
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert!(says(&found[0]).starts_with("The queue stood still for 12 minutes: "));
}

#[test]
fn a_person_reads_it_before_everything_else() {
    let factory = Factory::new();
    fs::create_dir_all(factory.state().join("queue")).unwrap();
    let shift = File::create(factory.state().join("queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    let row = json!({"kind":"landing","key":"main","since":now() - 40 * MINUTE,"places":3,
        "why":"a check fails","does":"Spool set it aside."});
    let look = json!({"as_of":now(),"began":now() - 600 * MINUTE,"events":[row]});
    fs::write(factory.state().join("still.json"), look.to_string()).unwrap();
    let table = String::from_utf8(factory.cli(&["status", "--table"]).stdout).unwrap();
    let first = "Nothing landed for 40 minutes: a check fails. Spool set it aside.\n\nSpool  ·";
    assert!(table.starts_with(first), "{table}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_crash_that_the_system_wrote_down_is_told_and_becomes_a_defect_once() {
    let factory = Factory::new();
    let reports = factory.dir.path().join("Library/Logs/DiagnosticReports");
    fs::create_dir_all(&reports).unwrap();
    let crash = |name: &str, program: &str, seconds: i64| {
        let frame = |symbol: &str| json!({"symbol":symbol});
        let data = json!({"procName":program, "parentProc":"launchd",
            "procPath":"/Users/somebody/spool", "exception":{"signal":"SIGSEGV"},
            "faultingThread":0, "threads":[{"frames":[frame("_platform_memmove"),
                frame("_RNvNtCscHMvH7jFKnv_5spool5queue4work")]}]});
        let path = reports.join(name);
        fs::write(&path, format!("{}\n{data}", json!({"app_name":program}))).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        let by = Duration::from_secs(seconds.unsigned_abs());
        let now = SystemTime::now();
        file.set_modified(if seconds < 0 { now - by } else { now + by })
            .unwrap();
    };
    // One from before the shift is no news, and neither is that of a stranger.
    crash("old.ips", "spool", -600);
    crash("other.ips", "Mail", 5);
    assert_eq!(factory.finds(), [] as [Value; 0]);
    crash("new.ips", "spool", 5);
    let found = factory.finds();
    let says = says(&found[0]);
    let line = " ago: SIGSEGV at spool::queue::work. Spool goes on without it.";
    assert!(
        says.starts_with("A process of Spool crashed ") && says.ends_with(line),
        "{says}"
    );
    assert_eq!((found.len(), &found[0]["turn"]), (1, &json!(true)));
    let defect = factory.state().join("defects/still-crash-queue.json");
    let idea: (String, String) = serde_json::from_slice(&fs::read(&defect).unwrap()).unwrap();
    assert_eq!(idea.0, "src/queue.rs");
    assert!(
        idea.1.contains("SIGSEGV") && !idea.1.contains("somebody"),
        "{}",
        idea.1
    );
    fs::remove_file(&defect).unwrap();
    factory.finds();
    assert!(!defect.exists());
}

#[test]
fn nothing_new_starts_while_macos_cannot_look_at_new_programs() {
    // It crashed twice within nine seconds and was held back. Every new program hung, and
    // after some minutes macOS ended the session, with all that worked in it.
    let factory = Factory::new();
    let root = factory.dir.path();
    fs::write(root.join("code"), "old").unwrap();
    let mission = json!({"version":1,"root":".","files":["code"],"writable":["code"],
        "family":"test","goal":"repair","timeout_ms":9000,"budget":1,"attempts":1,
        "verify":["false"]});
    fs::write(root.join("m.json"), mission.to_string()).unwrap();
    assert!(
        factory
            .cli(&["queue", "add", "m.json", "--id", "next"])
            .status
            .success()
    );
    let reports = root.join("reports");
    fs::create_dir(&reports).unwrap();
    let data = json!({"procName":"syspolicyd","procLaunch":"2026-12-23 02:07:49.9 -0500",
        "captureTime":"2026-12-23 02:07:58.6 -0500","throttleTimeout":15});
    let path = reports.join("syspolicyd-2026-12-23-020759.ips");
    fs::write(&path, format!("{{}}\n{data}")).unwrap();
    // It is back 67 seconds after that crash, which is 10 seconds from now.
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(57))
        .unwrap();

    let spool = |args: &[&str]| {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.current_dir(root).args(args);
        spool.env("HOME", root).env("SPOOL_TEST_REPORTS", &reports);
        spool
    };
    // A check starts programs as well, whoever asked for it.
    let app = root.join("app");
    fs::create_dir(&app).unwrap();
    let ran = root.join("ran");
    let checks = json!({"version":1,"groups":[{"id":"one","run":["touch",ran],"needs":["*"]}]});
    fs::write(app.join("checks.json"), checks.to_string()).unwrap();
    let init = Command::new("git").arg("-C").arg(&app).arg("init").output();
    assert!(init.unwrap().status.success());
    let mut check = spool(&["check"]);
    let check = check.current_dir(&app).stdin(Stdio::null());
    let mut check = check.stdout(Stdio::null()).spawn().unwrap();
    let status = || {
        let out = spool(&["queue", "status"]).output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let mut shift = spool(&["queue", "work", "--for-seconds", "60"]);
    let mut shift = shift.stdout(Stdio::null()).spawn().unwrap();
    thread::sleep(Duration::from_secs(3));
    let now = status();
    assert_eq!(now["consumer_active"], true);
    assert_eq!(now["jobs"][0]["status"], "queued");
    assert!(!ran.exists());
    assert_eq!(
        says(&now["still"][0]),
        "macOS could start no new program for 1 minute: the part of macOS that looks at each \
         of them has crashed. What runs goes on, and Spool starts nothing new for 1 minute."
    );
    // Nobody has to do anything for it to go on.
    let end = SystemTime::now() + Duration::from_secs(40);
    while status()["jobs"][0]["status"] == "queued" {
        assert!(SystemTime::now() < end, "it goes on");
        thread::sleep(Duration::from_millis(100));
    }
    assert!(status()["still"].is_null());
    assert!(check.wait().unwrap().success() && ran.exists());
    factory.cli(&["queue", "stop"]);
    assert!(shift.wait().unwrap().success());
}

//! Jobs that wait for others, with made-up workers. No network, and each queue has a folder and
//! a home of its own.
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };
/// Its goal says which text of a file it replaces. What it was asked and which files it saw
/// stays beside the pool.
const WORKER: &str = r#"
import json, sys, time
from pathlib import Path

root = Path(sys.argv[1])
request = json.load(sys.stdin)
ask = json.loads(request["goal"].split("\n")[0])
name, file = ask["name"], ask["file"]
other = root / ("other-" + name)
if other.exists():
    ask = json.loads(other.read_text())
    file = ask["file"]
with open(root / "calls", "a") as calls:
    calls.write(name + "\n")
(root / ("saw-" + name)).write_text(json.dumps(request["files"]))
together = (root / "together").read_text().split() if (root / "together").exists() else []
if name in together:
    (root / ("here-" + name)).touch()
    end = time.monotonic() + 20
    while not all((root / ("here-" + one)).exists() for one in together):
        assert time.monotonic() < end, "nobody else came"
        time.sleep(.01)
text = request["files"][file]
bad = (root / ("bad-" + name)).exists()
text = text + "wrong\n" if bad else text.replace(ask["from"], ask["to"])
print(json.dumps(dict(brief="Change " + file + ".", edits={file: text})))
"#;
/// Whether every file it is given has the text that comes after its name.
const HAS: &str = "import sys\nfrom pathlib import Path\nwords = sys.argv[1:]\nassert all(word in \
                   Path(name).read_text() for name, word in zip(words[::2], words[1::2]))";
const FILES: [&str; 4] = ["money.txt", "stock.txt", "orders.txt", "bills.txt"];
const START: &str = "one\ncents\ntwo\nthree\nfour\nfive\nend\n";

struct Shop(tempfile::TempDir);

impl Shop {
    fn new() -> Self {
        let shop = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(shop.project()).unwrap();
        for name in FILES {
            fs::write(shop.project().join(name), START).unwrap();
        }
        let worker = shop.root().join("worker.py");
        fs::write(&worker, WORKER).unwrap();
        let pool = json!({"version":1,"default":"a",
            "groups":{"local":{"slots":4,"limit":100,"billing":"local"}},
            "resources":{"a":{"group":"local","units":1,"context_bytes":65536,
                "command":[PYTHON,"-I","-S",worker,shop.root()]}},
            "actions":{"a":{"writer":"a"}}});
        fs::write(shop.root().join("pool.json"), pool.to_string()).unwrap();
        shop
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn project(&self) -> PathBuf {
        self.root().join("project")
    }

    fn job(&self, id: &str) -> PathBuf {
        self.root().join(".spool/queue/jobs").join(id)
    }

    fn mark(&self, name: &str, text: &str) {
        fs::write(self.root().join(name), text).unwrap();
    }

    fn spool(&self, args: &[&str]) -> Output {
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool
            .current_dir(self.root())
            .env("HOME", self.root())
            .args(["--pool", "pool.json", "--json"])
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Value {
        let out = self.spool(args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {said}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn refused(&self, args: &[&str]) -> String {
        let out = self.spool(args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        String::from_utf8(out.stderr).unwrap()
    }

    /// A mission that replaces a text of the first of these files. Its check looks for the last
    /// line of the new one there, and for what `needs` names in the others.
    fn mission(&self, name: &str, files: &[&str], [from, to]: [&str; 2], needs: &[&str]) {
        let goal = json!({"name":name,"file":files[0],"from":from,"to":to});
        let last = to.lines().next_back().unwrap();
        let mut verify = vec![PYTHON, "-c", HAS, files[0], last];
        verify.extend(needs);
        let mission = json!({"version":1,"family":"code","root":"project","goal":goal.to_string(),
            "files":files,"writable":[files[0]],"verify":verify,"budget":1,"attempts":1});
        self.mark(&format!("{name}.json"), &mission.to_string());
    }

    fn add(&self, name: &str, after: &str) -> Value {
        let mission = format!("{name}.json");
        let mut args = vec!["queue", "add", &mission, "--id", name];
        if !after.is_empty() {
            args.extend(["--after", after]);
        }
        self.run(&args)
    }

    /// First a new function, then three callers at once, then the old one goes.
    fn five(&self) {
        let new = ["cents\n", "cents\nminor\n"];
        self.mission("new", &["money.txt"], new, &[]);
        self.add("new", "");
        for name in ["stock", "orders", "bills"] {
            let own = format!("{name}.txt");
            let files = [own.as_str(), "money.txt"];
            self.mission(name, &files, ["cents", "units"], &["money.txt", "minor"]);
            self.add(name, "new");
        }
        let needs = [
            "stock.txt",
            "units",
            "orders.txt",
            "units",
            "bills.txt",
            "units",
        ];
        self.mission("old", &FILES, ["cents\nminor", "only-minor"], &needs);
        self.add("old", "stock,orders,bills");
    }

    fn work(&self) -> Value {
        self.run(&["queue", "work"])
    }

    fn row(&self, id: &str) -> Value {
        self.run(&["queue", "status", id])
    }

    /// How each of these stands now.
    fn states(&self, ids: &[&str]) -> Vec<String> {
        let row = |id: &&str| self.row(id)["status"].as_str().unwrap().to_owned();
        ids.iter().map(row).collect()
    }

    /// Who was asked, one name for each call.
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.root().join("calls")).unwrap_or_default();
        let mut calls: Vec<_> = calls.lines().map(str::to_owned).collect();
        calls.sort();
        calls
    }

    fn saw(&self, name: &str) -> Value {
        let path = self.root().join(format!("saw-{name}"));
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn receipt(&self, id: &str) -> Value {
        serde_json::from_slice(&fs::read(self.job(id).join("receipt.json")).unwrap()).unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(self.project())
            .env("HOME", self.root())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?} {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

const ALL: [&str; 5] = ["new", "stock", "orders", "bills", "old"];

#[test]
fn a_job_starts_from_the_changes_of_all_that_it_waits_for() {
    let shop = Shop::new();
    shop.five();
    let before = shop.run(&["queue", "status"]);
    let rows = before["jobs"].as_array().unwrap();
    let row = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
    assert!(row("new")["after"].is_null());
    assert_eq!(row("stock")["status"], "blocked");
    assert_eq!(row("stock")["reason"], "waits_for_jobs");
    assert_eq!(row("stock")["after"], json!(["new"]));
    assert_eq!(row("old")["after"], json!(["stock", "orders", "bills"]));
    let why = shop.row("old")["why"].take();
    assert_eq!(why, "It starts once stock, orders and bills have passed.");

    // Each of these three comes back only when all of them are at work.
    shop.mark("together", "stock orders bills");
    let work = shop.work();
    assert_eq!(work["counts"], json!({"verified":5}), "{work}");
    assert_eq!(shop.calls(), ["bills", "new", "old", "orders", "stock"]);
    let new = START.replace("cents", "cents\nminor");
    let units = START.replace("cents", "units");
    assert_eq!(
        shop.saw("stock"),
        json!({"money.txt":new,"stock.txt":START})
    );
    let all = json!({"money.txt":new,"stock.txt":units,"orders.txt":units,"bills.txt":units});
    assert_eq!(shop.saw("old"), all);
    // The files of the person stay as they are, and the change is only its own.
    assert_eq!(
        fs::read_to_string(shop.project().join("money.txt")).unwrap(),
        START
    );
    let patch = shop.run(&["queue", "patch", "old", "--json"]);
    let last = START.replace("cents", "only-minor");
    assert_eq!(patch["edits"], json!({"money.txt":last}));
    let row = shop.row("old");
    assert!(row["after"].is_null() && row["reason"].is_null(), "{row}");
    assert_eq!(row["started_from"], json!(["stock", "orders", "bills"]));
    assert!(!shop.job("old").join(".given").exists());
}

#[test]
fn a_failed_job_holds_those_behind_it_until_another_try_of_it_passed() {
    let shop = Shop::new();
    shop.five();
    shop.mark("bad-new", "");
    shop.work();
    assert_eq!(shop.calls(), ["new"]);
    assert_eq!(
        shop.states(&ALL),
        ["failed", "blocked", "blocked", "blocked", "blocked"]
    );
    let why = shop.row("stock")["why"].take();
    let why = why.as_str().unwrap();
    assert!(why.starts_with("It waits for new, which failed."), "{why}");
    assert!(why.contains("spool queue revise new --id new-r2"), "{why}");
    let inbox = shop.run(&["inbox"]);
    let entries = inbox["entries"].as_array().unwrap();
    let about: Vec<_> = entries.iter().filter(|e| e["job"].is_string()).collect();
    assert_eq!(about.len(), 1, "{inbox}");
    assert_eq!(about[0]["job"], "new");
    let why = about[0]["why"].as_str().unwrap();
    assert!(why.contains("4 jobs wait behind it"), "{why}");
    let ask = "No agent could finish “New”, and others need it. Try again?";
    assert_eq!(about[0]["ask"], ask);

    fs::remove_file(shop.root().join("bad-new")).unwrap();
    shop.run(&[
        "queue",
        "revise",
        "new",
        "--id",
        "new-r2",
        "Add it, and nothing else.",
    ]);
    assert_eq!(shop.row("stock")["after"], json!(["new-r2"]));
    let work = shop.work();
    assert_eq!(work["counts"], json!({"failed":1,"verified":5}), "{work}");
    assert_eq!(
        shop.calls(),
        ["bills", "new", "new", "old", "orders", "stock"]
    );
    assert_eq!(shop.row("stock")["started_from"], json!(["new-r2"]));
    // The same command again is still the same job.
    assert_eq!(shop.add("stock", "new")["duplicate"], true);
}

/// Whoever sent it back can have been cut off before the others heard of it.
#[test]
fn a_shift_finds_another_try_that_nobody_told_those_behind_of() {
    let shop = Shop::new();
    shop.five();
    shop.mark("bad-new", "");
    shop.work();
    let names = ["stock", "orders", "bills"];
    let before = names.map(|id| fs::read(shop.job(id).join("receipt.json")).unwrap());
    fs::remove_file(shop.root().join("bad-new")).unwrap();
    shop.run(&["queue", "revise", "new", "--id", "again", "Add it."]);
    for (id, receipt) in names.iter().zip(before) {
        fs::write(shop.job(id).join("receipt.json"), receipt).unwrap();
    }
    let work = shop.work();
    assert_eq!(work["counts"], json!({"failed":1,"verified":5}), "{work}");
    assert_eq!(shop.row("bills")["started_from"], json!(["again"]));
}

#[test]
fn changes_that_do_not_go_together_are_said_and_nobody_is_asked() {
    let shop = Shop::new();
    shop.mission("one", &["money.txt"], ["cents", "euros"], &[]);
    shop.mission("two", &["money.txt"], ["cents", "pounds"], &[]);
    shop.mission(
        "three",
        &["stock.txt", "money.txt"],
        ["cents", "units"],
        &[],
    );
    shop.add("one", "");
    shop.add("two", "");
    shop.add("three", "one,two");
    shop.work();
    assert_eq!(shop.calls(), ["one", "two"]);
    let row = shop.row("three");
    assert_eq!(
        (&row["status"], &row["reason"]),
        (&json!("blocked"), &json!("changes_do_not_fit"))
    );
    let why = row["why"].as_str().unwrap();
    assert!(
        why.starts_with("The changes of one and two do not go together in money.txt."),
        "{why}"
    );
    let inbox = shop.run(&["inbox"]);
    let entries = inbox["entries"].as_array().unwrap();
    let about = entries.iter().find(|e| e["job"] == "three").unwrap();
    assert_eq!(about["ask"], "Look at why “Three” cannot begin.");
    let first = shop.receipt("three");
    shop.work();
    assert_eq!(shop.receipt("three"), first, "a second look says the same");

    // The new try leaves the line alone that the other one changes.
    let other = json!({"file":"money.txt","from":"end","to":"end\npounds"});
    shop.mark("other-two", &other.to_string());
    shop.run(&[
        "queue",
        "revise",
        "two",
        "--id",
        "two-r2",
        "At the end of the file.",
    ]);
    let work = shop.work();
    assert_eq!(work["counts"], json!({"verified":4}), "{work}");
    let both = START
        .replace("cents", "euros")
        .replace("end", "end\npounds");
    assert_eq!(shop.saw("three")["money.txt"], both);
}

#[test]
fn a_file_that_changed_before_a_job_came_keeps_its_change_or_says_that_it_does_not_fit() {
    let shop = Shop::new();
    shop.mission("new", &["money.txt"], ["cents", "minor"], &[]);
    shop.add("new", "");
    shop.mission("near", &["stock.txt", "money.txt"], ["cents", "units"], &[]);
    shop.mission("far", &["orders.txt", "money.txt"], ["cents", "units"], &[]);
    let mine = |from: &str, to: &str| {
        fs::write(shop.project().join("money.txt"), START.replace(from, to)).unwrap();
    };
    mine("end", "the end");
    shop.add("far", "new");
    mine("cents", "dimes");
    shop.add("near", "new");
    shop.work();
    assert_eq!(shop.calls(), ["far", "new"]);
    assert_eq!(shop.states(&["far", "near"]), ["verified", "blocked"]);
    let both = START.replace("cents", "minor").replace("end", "the end");
    assert_eq!(shop.saw("far")["money.txt"], both);
    let why = shop.row("near")["why"].take();
    assert!(
        why.as_str()
            .unwrap()
            .starts_with("new changed money.txt, and that was another"),
        "{why}"
    );
}

#[test]
fn a_job_that_cannot_wait_is_refused() {
    let shop = Shop::new();
    shop.mission("one", &["money.txt"], ["cents", "euros"], &[]);
    shop.mission("two", &["stock.txt"], ["cents", "euros"], &[]);
    let add = |id: &str, after: &str| {
        let mission = format!("{id}.json");
        shop.refused(&["queue", "add", &mission, "--id", id, "--after", after])
    };
    assert!(add("one", "two").contains("there is no job called two"));
    assert!(add("one", "one").contains("one cannot wait for itself"));
    assert!(!shop.job("one").exists());
    shop.add("one", "");
    shop.add("two", "one");
    assert!(add("one", "two").contains("two waits for one already"));
    assert!(add("two", "one,two").contains("two cannot wait for itself"));
    // It is another job without what it waits for.
    let other = shop.refused(&["queue", "add", "two.json", "--id", "two"]);
    assert!(
        other.contains("ID belongs to a different submission"),
        "{other}"
    );
    // Nobody can start from a change in a folder that has none of its files.
    let elsewhere = shop.root().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("money.txt"), START).unwrap();
    let mission = fs::read_to_string(shop.root().join("one.json")).unwrap();
    shop.mark("far.json", &mission.replace("\"project\"", "\"elsewhere\""));
    assert!(add("far", "one").contains("cannot start from that change"));
    let missing = shop.refused(&["queue", "add", "--group", "x.json", "--after", "one"]);
    assert!(missing.contains("cannot be used with"), "{missing}");
}

#[test]
fn a_cancelled_job_says_who_waits_and_those_say_so_until_it_is_back() {
    let shop = Shop::new();
    shop.five();
    let told = shop.run(&["queue", "cancel", "new"]);
    assert_eq!(told["behind"], json!(["stock", "orders", "bills"]));
    assert!(shop.run(&["queue", "cancel", "old"])["behind"].is_null());
    shop.work();
    assert!(shop.calls().is_empty());
    let why = shop.row("stock")["why"].take();
    let said =
        "It waits for new, which was cancelled. `spool queue retry new` puts that back in line.";
    assert_eq!(why, said);
    // What waited goes back to that.
    let back = shop.run(&["queue", "retry", "old"]);
    assert_eq!(
        (&back["status"], &back["reason"]),
        (&json!("blocked"), &json!("waits_for_jobs"))
    );
    shop.run(&["queue", "retry", "new"]);
    let work = shop.work();
    assert_eq!(work["counts"], json!({"verified":5}), "{work}");
}

/// A shift can be killed after each step that gives a job its files.
#[test]
fn a_shift_that_was_killed_in_between_loses_no_job_and_does_none_twice() {
    for at in 0..4 {
        let shop = Shop::new();
        shop.mission("new", &["money.txt"], ["cents\n", "cents\nminor\n"], &[]);
        shop.mission(
            "old",
            &["money.txt", "stock.txt"],
            ["cents\nminor", "only-minor"],
            &[],
        );
        shop.add("new", "");
        shop.add("old", "new");
        let job = shop.job("old");
        let [source, given, next] = ["source", ".given", ".next"].map(|name| job.join(name));
        let half = |dir: &Path| {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("money.txt"), "half").unwrap();
        };
        match at {
            // While it wrote the new files.
            0 => half(&next),
            // Between the two moves.
            1 => {
                half(&next);
                fs::rename(&source, &given).unwrap();
            }
            // Before the receipt says it.
            2 => {
                fs::rename(&source, &given).unwrap();
                half(&source);
            }
            // While the ones from before go. By then it is a job like any other.
            _ => {}
        }
        // Whoever looks meanwhile sees the job, and a copy for a standby has its files.
        assert_eq!(
            shop.run(&["queue", "describe", "old"])["files"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let copy = shop.run(&["peer", "--checkpoint"]);
        let jobs = copy["jobs"].as_array().unwrap();
        let old = jobs.iter().find(|job| job["id"] == "old").unwrap();
        assert_eq!(old["files"]["source/money.txt"], START, "{at}");
        assert!(!old.to_string().contains(".given"));
        let work = shop.work();
        assert_eq!(work["counts"], json!({"verified":2}), "{at}: {work}");
        assert_eq!(shop.calls(), ["new", "old"], "{at}");
        let minor = START.replace("cents", "cents\nminor");
        assert_eq!(
            shop.saw("old"),
            json!({"money.txt":minor,"stock.txt":START}),
            "{at}"
        );
        assert!(!given.exists() && !next.exists());
        if at == 3 {
            fs::create_dir(&given).unwrap();
            fs::write(given.join("money.txt"), "half").unwrap();
            let copy = shop.run(&["peer", "--checkpoint"]);
            assert!(!copy.to_string().contains("half"));
            assert_eq!(shop.work()["counts"], json!({"verified":2}));
            assert_eq!(shop.run(&["queue", "describe", "old"])["id"], "old");
        }
    }
}

#[test]
fn a_job_lands_after_the_ones_whose_changes_it_began_with() {
    let shop = Shop::new();
    shop.git(&["init", "-q"]);
    shop.git(&["add", "."]);
    shop.git(&["commit", "-qm", "start"]);
    shop.five();
    shop.work();
    let landed = |branch: &str, jobs: &[&str]| {
        let args = [&["queue", "land"], jobs, &["--branch", branch]].concat();
        let answer = shop.run(&args);
        let rows = answer["landed"].as_array().unwrap().iter();
        let ids: Vec<_> = rows
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids.len(), 5, "{answer}");
        ids
    };
    // Its name alone brings them, and so does any order.
    assert_eq!(landed("ready/one", &["old"]), ALL);
    assert_eq!(
        landed("ready/two", &["old", "bills", "orders", "stock", "new"]),
        ALL
    );
    let money = shop.git(&["show", "ready/one:money.txt"]);
    assert_eq!(money, START.replace("cents", "only-minor"));
    let plan = shop.run(&["queue", "land", "stock", "--plan"]);
    assert_eq!(plan["base_check"].as_array().unwrap().len(), 2, "{plan}");
}

#[test]
fn putting_a_job_first_brings_what_it_waits_for() {
    let shop = Shop::new();
    shop.mission("other", &["orders.txt"], ["cents", "units"], &[]);
    shop.add("other", "");
    shop.mission("new", &["money.txt"], ["cents", "minor"], &[]);
    shop.add("new", "");
    shop.mission("old", &["stock.txt", "money.txt"], ["cents", "units"], &[]);
    shop.add("old", "new");
    let first = |id: &str| !shop.receipt(id)["first"].is_null();
    shop.run(&["queue", "first", "old"]);
    assert!(first("old") && first("new") && !first("other"));
    shop.run(&["queue", "first", "old", "--back"]);
    assert!(!first("old") && !first("new"));
    shop.run(&["queue", "first", "old"]);
    shop.run(&["queue", "work", "--jobs", "1"]);
    let calls = fs::read_to_string(shop.root().join("calls")).unwrap();
    assert_eq!(calls, "new\nold\nother\n");
}

/// A pool can change while a job waits, and its check can need a file that is gone by then.
#[test]
fn a_job_that_waited_takes_the_pool_of_now_and_says_when_its_check_changed() {
    let shop = Shop::new();
    shop.mission("new", &["money.txt"], ["cents", "minor"], &[]);
    shop.add("new", "");
    shop.mission("old", &["stock.txt", "money.txt"], ["cents", "units"], &[]);
    shop.mark("needed", "as it was");
    let mut mission: Value =
        serde_json::from_slice(&fs::read(shop.root().join("old.json")).unwrap()).unwrap();
    mission["verify_files"] = json!(["needed"]);
    shop.mark("old.json", &mission.to_string());
    shop.add("old", "new");
    let pool = fs::read_to_string(shop.root().join("pool.json")).unwrap();
    shop.mark("pool.json", &pool.replace("\"limit\":100", "\"limit\":90"));
    shop.mark("needed", "another text");
    shop.work();
    let row = shop.row("old");
    assert_eq!(
        (&row["status"], &row["reason"]),
        (&json!("held"), &json!("input_changed")),
        "{row}"
    );
    assert_eq!(shop.calls(), ["new"]);
    shop.mark("needed", "as it was");
    let back = shop.run(&["queue", "retry", "old"]);
    assert_eq!(back["status"], "blocked");
    let work = shop.work();
    assert_eq!(work["counts"], json!({"verified":2}), "{work}");
}

/// The same five jobs as one plan, and what it may use.
fn plan() -> [Value; 2] {
    let goal = |name: &str, file: &str, from: &str, to: &str| {
        json!({"name":name,"file":file,"from":from,"to":to}).to_string()
    };
    let has = |words: &[&str]| json!([&[PYTHON, "-c", HAS], words].concat());
    let caller = |name: &str| {
        let file = format!("{name}.txt");
        json!({"id":name,"family":"code","goal":goal(name, &file, "cents", "units"),
            "files":[file,"money.txt"],"writable":[file],"check":name,"budget":1,"after":["new"]})
    };
    let plan = json!({"version":1,"jobs":[
        {"id":"new","family":"code","goal":goal("new", "money.txt", "cents\n", "cents\nminor\n"),
            "files":["money.txt"],"writable":["money.txt"],"check":"new","budget":1},
        caller("stock"), caller("orders"), caller("bills"),
        {"id":"old","family":"code","goal":goal("old", "money.txt", "cents\nminor", "only-minor"),
            "writable":["money.txt"],"check":"all","budget":1,"after":["stock","orders","bills"]}]});
    let check = |name: &str| has(&[&format!("{name}.txt"), "units", "money.txt", "minor"]);
    let all = has(&[
        "money.txt",
        "only-minor",
        "stock.txt",
        "units",
        "orders.txt",
        "units",
        "bills.txt",
        "units",
    ]);
    let limits = json!({"version":1,"root":"project","budget":5,"full_check":"all","files":FILES,
        "writable":FILES,"checks":{"new":has(&["money.txt", "minor"]),"stock":check("stock"),
            "orders":check("orders"),"bills":check("bills"),"all":all}});
    [plan, limits]
}

const ADD: [&str; 7] = [
    "queue",
    "add",
    "plan.json",
    "--limits",
    "limits.json",
    "--id",
    "big",
];

impl Shop {
    fn planned([plan, limits]: &[Value; 2]) -> Self {
        let shop = Self::new();
        shop.mark("plan.json", &plan.to_string());
        shop.mark("limits.json", &limits.to_string());
        shop
    }

    fn queued(&self) -> usize {
        let jobs = fs::read_dir(self.root().join(".spool/queue/jobs"));
        jobs.map_or(0, Iterator::count)
    }
}

#[test]
fn a_whole_plan_is_added_with_one_command_and_lands_with_one() {
    let shop = Shop::planned(&plan());
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &["commit", "-qm", "start"],
    ] {
        shop.git(args);
    }
    let look = shop.run(&["queue", "inspect", "plan.json", "--limits", "limits.json"]);
    assert_eq!((&look["planned"], &look["allowed"]), (&json!(5), &json!(5)));
    assert_eq!(shop.queued(), 0);
    let all = ALL.map(|name| format!("big-{name}"));
    let all = all.each_ref().map(String::as_str);
    let said = shop.run(&ADD);
    assert_eq!(said["added"], json!(all));
    shop.mark("together", "stock orders bills");
    shop.work();
    assert_eq!(shop.states(&all), ["verified"; 5]);
    assert_eq!(shop.calls(), ["bills", "new", "old", "orders", "stock"]);
    assert_eq!(said["land"], "spool queue land big-old");
    let landed = shop.run(&["queue", "land", "big-old"]);
    assert_eq!(landed["landed"].as_array().unwrap().len(), 5, "{landed}");
}

#[test]
fn a_plan_that_was_added_in_part_gets_the_rest_and_nothing_twice() {
    let shop = Shop::planned(&plan());
    shop.run(&ADD);
    assert_eq!(shop.run(&ADD)["added"], json!([]));
    // Whoever added it was cut off before the last one.
    fs::remove_dir_all(shop.job("big-old")).unwrap();
    let _ = fs::remove_file(shop.root().join(".spool/queue/active/big-old"));
    assert_eq!(shop.run(&ADD)["added"], json!(["big-old"]));
    assert_eq!(shop.queued(), 5);
    // Another plan under the same name adds nothing, also not what it has beside that.
    let [mut other, limits] = plan();
    other["jobs"][0]["goal"] = json!("Something else.");
    let other = Shop::planned(&[other, limits]);
    fs::write(other.root().join("first.json"), "").unwrap();
    other.mission("taken", &["bills.txt"], ["cents", "units"], &[]);
    other.run(&["queue", "add", "taken.json", "--id", "big-bills"]);
    assert!(other.refused(&ADD).contains("another --id"));
    assert_eq!(other.queued(), 1);
}

#[test]
fn a_plan_can_use_only_what_the_limits_allow() {
    type Change = fn(&mut [Value; 2]);
    let cases: [(&str, Change); 15] = [
        ("new reads secret.txt", |p| {
            p[0]["jobs"][0]["files"] = json!(["money.txt", "secret.txt"])
        }),
        ("new writes stock.txt", |p| {
            p[0]["jobs"][0]["writable"] = json!(["stock.txt"]);
            p[1]["writable"] = json!(["money.txt", "orders.txt", "bills.txt"]);
        }),
        ("the check rm", |p| p[0]["jobs"][0]["check"] = json!("rm")),
        ("6 units together, and the limits allow 5", |p| {
            p[0]["jobs"][0]["budget"] = json!(2)
        }),
        ("does not know `verify`", |p| {
            p[0]["jobs"][0]["verify"] = json!(["true"])
        }),
        ("two jobs called stock", |p| {
            p[0]["jobs"][2]["id"] = json!("stock")
        }),
        ("waits for nobody", |p| {
            p[0]["jobs"][0]["after"] = json!(["nobody"])
        }),
        ("wait for each other: new, stock", |p| {
            p[0]["jobs"][0]["after"] = json!(["old"])
        }),
        ("stock and orders both write bills.txt", |p| {
            for at in [1, 2] {
                p[0]["jobs"][at]["files"] = json!(["bills.txt", "money.txt"]);
                p[0]["jobs"][at]["writable"] = json!(["bills.txt"]);
            }
            p[0]["jobs"][3]["after"] = json!(["stock", "orders"]);
        }),
        ("old does not wait for bills", |p| {
            p[0]["jobs"][4]["after"] = json!(["stock", "orders"])
        }),
        ("has to run your full check, all", |p| {
            p[0]["jobs"][4]["check"] = json!("new")
        }),
        ("old does not get stock.txt", |p| {
            p[0]["jobs"][4]["files"] = json!(["money.txt", "orders.txt", "bills.txt"]);
        }),
        ("1 to 32 jobs", |p| p[0]["jobs"] = json!([])),
        ("`full_check`", |p| p[1]["full_check"] = json!("none")),
        ("`writable` of the limits names other.txt", |p| {
            p[1]["writable"] = json!(["other.txt"])
        }),
    ];
    for (word, change) in cases {
        let mut both = plan();
        change(&mut both);
        let shop = Shop::planned(&both);
        let said = shop.refused(&ADD);
        assert!(said.contains(word), "{word}: {said}");
        assert_eq!(shop.queued(), 0, "{word}");
    }
}

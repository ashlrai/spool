//! Who has a computer of their own, and what they left where it can be seen. The
//! `gh` here is made up and answers from a file, with ages in place of times.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    thread::sleep,
    time::{Duration, UNIX_EPOCH},
};

const GH: &str = r#"#!/usr/bin/env python3
from datetime import datetime, timedelta, timezone
from pathlib import Path
import json, sys
root = Path(__file__).parent.parent
with (root/"asked").open("a") as out:
    out.write("\n".join(sys.argv[1:]) + "\n")
if sys.argv[1:3] == ["pr", "list"]:
    # What all open pull requests of the project change.
    print((root/"files").read_text() if (root/"files").exists() else "")
    sys.exit((root/"no-files").exists())
if any(word.startswith("repos/") for word in sys.argv):
    # Those that are closed while others are not.
    closed = (root/"closed").read_text().split() if (root/"closed").exists() else []
    if any(word.endswith("/issues/" + n) for word in sys.argv for n in closed):
        print("closed")
        sys.exit()
    print((root/"state").read_text())
    sys.exit()
if (root/"refused").exists():
    code, said = json.loads((root/"refused").read_text())
    print(json.dumps(said))
    sys.exit(code)
labeled = any(word.startswith("label=") for word in sys.argv)
if not (root/"answer").exists():
    sys.exit(1)
def dated(value):
    if isinstance(value, list):
        return [dated(v) for v in value]
    if not isinstance(value, dict):
        return value
    # A large number is no age but a second.
    now = datetime.now(timezone.utc)
    at = lambda age: (now - timedelta(seconds=age) if age < 10**9 else datetime.fromtimestamp(age, timezone.utc)).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {k: at(v) if k in ("createdAt", "committedDate") else dated(v) for k, v in value.items()}
answer = dated(json.loads((root/("ready" if labeled else "answer")).read_text()))
searches = {k: answer.pop(k) for k in list(answer) if k[0] == "p" and k[1:].isdigit()}
print(json.dumps({"data": {"repository": answer, **searches}}))
"#;
/// It keeps the script that it was given, and answers what the test says.
const MESSAGES: &str = r#"#!/bin/sh
cd "$(dirname "$0")/.." || exit 1
echo "$@" >> scripts
cat >> scripts
cat says 2>/dev/null || echo sent
"#;
const MINUTE: i64 = 60;
const DAY: i64 = 86400;

struct Place {
    dir: tempfile::TempDir,
    pool: Value,
}

impl Place {
    fn new(teammates: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("bin")).unwrap();
        for (name, script) in [("bin/gh", GH), ("bin/osascript", MESSAGES)] {
            fs::write(root.join(name), script).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let pool = json!({"version":1,"default":"solo","teammates":teammates,
            "groups":{"own":{"slots":1,"limit":9,"billing":"local"}},
            "resources":{"one":{"group":"own","command":["true"],"units":1,"context_bytes":4096}},
            "actions":{"solo":{"readers":[],"writer":"one"}}});
        Self { dir, pool }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, args: &[&str]) -> Result<Value, String> {
        self.run_with(args, "/dev/null")
    }

    /// The same with this file as its input.
    fn run_with(&self, args: &[&str], input: &str) -> Result<Value, String> {
        let root = self.root();
        fs::write(root.join("pool.json"), self.pool.to_string()).unwrap();
        let path = format!(
            "{}:{}",
            root.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(root)
            .env("HOME", root)
            .env("PATH", path)
            .env("SPOOL_HANDS_DESK", root.join("desk.json"))
            .env("SPOOL_DUET_WEB", root.join("web.json"))
            .stdin(fs::File::open(root.join(input)).unwrap())
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(serde_json::from_slice(&out.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
        }
    }

    fn look(&self, answer: &Value) -> Value {
        fs::write(self.root().join("answer"), answer.to_string()).unwrap();
        self.run(&["teammates", "--refresh"]).unwrap()["teammates"].take()
    }
}

fn pull(number: u64, branch: &str, state: &str, pushed: i64) -> Value {
    let commit = |age: i64, parents: u64| json!({"commit":{"committedDate":age,"parents":{"totalCount":parents}}});
    json!({"number":number,"title":format!("Change {number}"),"url":format!("https://github.com/acme/app/pull/{number}"),
        "state":state,"headRefName":branch,"isCrossRepository":false,"createdAt":pushed + 60,
        "commits":{"nodes":[commit(pushed, 1), commit(0, 2)]},"comments":{"nodes":[]}})
}

fn issue(number: u64, said: &str, by: &str, age: i64) -> Value {
    let url = format!("https://github.com/acme/app/issues/{number}");
    json!({"number":number,"title":format!("Job {number}"),"url":url,"state":"OPEN",
        "comments":{"nodes":[{"createdAt":age,"bodyText":said,"url":format!("{url}#said"),"authorAssociation":by}]}})
}

#[test]
fn a_pool_without_any_says_how_to_name_one() {
    let said = Place::new(json!({})).run(&["teammates"]).unwrap();
    let more = "spool docs persistent-agents";
    assert_eq!(said, json!({"teammates":{},"more":more}));
}

#[test]
fn each_is_what_it_left_on_github() {
    let at = |kind: &str| json!({"kind":kind,"project":"acme/app"});
    let mut bots = at("grok-bot");
    bots["branches"] = json!(["cursor", "ci"]);
    let place = Place::new(
        json!({"dot":at("chatgpt-dot"),"instinct":at("instinct"),"bots":bots,
        "dev":at("devin-bot"),"duet":at("claude-duet"),"old":at("other")}),
    );
    // A line in the pool shows nothing by itself.
    let before = place.run(&["teammates"]).unwrap();
    assert_eq!(
        before["teammates"]["dot"],
        json!({"kind":"chatgpt-dot","name":"OpenAI Dot","mark":"chatgpt-dot","state":"unseen","open":[]})
    );

    let mut copy = pull(9, "duet/more", "OPEN", MINUTE);
    copy["isCrossRepository"] = json!(true);
    let branch = json!({"nodes":[{"name":"spool-12","target":{"committedDate":2 * DAY}}]});
    let all = place.look(&json!({
        "pullRequests":{"nodes":[pull(5, "dot/faster", "OPEN", 10 * MINUTE), pull(6, "ci/windows", "MERGED", 2 * DAY),
            pull(7, "old/thing", "OPEN", 9 * DAY), copy]},
        "issues":{"nodes":[issue(20, "Waiting for push access.\nMore about it. instinct", "OWNER", 5 * MINUTE),
            issue(21, "Taking this. dev", "MEMBER", 30 * MINUTE), issue(22, "Taking this. duet", "NONE", MINUTE)]},
        "b0":{"nodes":[]},"b1":{"nodes":[]},"b2":branch}));
    let pick = |name: &str, key: &str| all[name][key].clone();
    let states = ["dot", "instinct", "bots", "dev", "duet", "old"].map(|name| pick(name, "state"));
    assert_eq!(
        json!(states),
        json!(["working", "waits", "idle", "working", "unseen", "unseen"])
    );
    // The merge of somebody else a moment ago is nothing the dot did.
    assert_eq!(pick("dot", "seen"), "Pushed to #5");
    assert_eq!(pick("dot", "url"), "https://github.com/acme/app/pull/5");
    assert_eq!(pick("dot", "open")[0]["title"], "Change 5");
    assert_eq!(pick("instinct", "asks"), "Waiting for push access.");
    assert_eq!(pick("bots", "seen"), "Pushed to #6");
    assert_eq!(
        (
            pick("dev", "seen"),
            pick("dev", "open")[0]["number"].clone()
        ),
        (json!("Took #21"), json!(21))
    );
    assert_eq!(pick("duet", "seen_at"), Value::Null);
    assert!(
        pick("old", "seen_at").is_u64(),
        "when it was last seen is still said"
    );
    let asked = fs::read_to_string(place.root().join("asked")).unwrap();
    assert_eq!(
        asked.matches("graphql").count(),
        1,
        "one question for each project"
    );
    assert!(asked.contains("refs/heads/cursor/"));

    // GitHub is away for a while. What was seen stays, and it says so.
    fs::remove_file(place.root().join("answer")).unwrap();
    let later = place.run(&["teammates", "--refresh"]).unwrap()["teammates"]["dot"].take();
    assert_eq!(
        (&later["state"], &later["seen"]),
        (&json!("working"), &json!("Pushed to #5"))
    );
    assert!(later["failed"].as_str().unwrap().contains("gh auth status"));
}

/// A company can have GitHub on a host of its own.
#[test]
fn links_lead_to_the_github_that_answered() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"}}));
    let there = "https://ghe.corp.example/acme/app";
    let none = json!({"nodes":[]});
    let branch = json!({"nodes":[{"name":"fix","target":{"committedDate":MINUTE}}]});
    for (said, page) in [
        (there, there),
        (
            "https://ghe.corp.example/else/one",
            "https://github.com/acme/app",
        ),
    ] {
        let seen = place.look(&json!({"url":said,"pullRequests":none,"issues":none,"b0":branch}));
        assert_eq!(seen["dot"]["url"], format!("{page}/tree/dot/fix"));
        fs::write(place.root().join("state"), said).unwrap();
        let out = place.run(&["teammates", "--hand", "dot", "--issue", "12"]);
        let out = out.unwrap();
        let text = out["text"].as_str().unwrap();
        assert!(text.contains(&format!("\n{page}/issues/12\n")), "{text}");
        let site = page.trim_end_matches("acme/app");
        assert!(
            out["token"]
                .as_str()
                .unwrap()
                .starts_with(&format!("{site}settings/"))
        );
    }
}

#[test]
fn its_project_is_asked_about_with_the_account_of_the_owner_or_not_at_all() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"}}));
    let root = place.root();
    fs::rename(root.join("bin/gh"), root.join("bin/gh-real")).unwrap();
    let who =
        "#!/bin/sh\necho \"${GH_CONFIG_DIR:-anybody}\" >> \"$HOME/who\"\nexec \"$0-real\" \"$@\"\n";
    fs::write(root.join("bin/gh"), who).unwrap();
    fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o700)).unwrap();
    // The factory lies in a repository of somebody else, which decides nothing here.
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://github.com/else/one.git"],
    ] {
        let git = Command::new("git").args(args).current_dir(root).status();
        assert!(git.unwrap().success());
    }
    let answer = json!({"pullRequests":{"nodes":[pull(5, "dot/a", "OPEN", MINUTE)]}});
    let asked = |name: &str, owner: &str| {
        let add = ["account", "add", name, "--owner", owner];
        place.run(&add).unwrap();
        let dot = place.look(&answer)["dot"].take();
        let who = fs::read_to_string(root.join("who")).unwrap_or_default();
        _ = fs::remove_file(root.join("who"));
        (who, dot)
    };
    assert_eq!(asked("other", "else").0, "anybody\n");
    let (who, dot) = asked("work", "acme");
    assert!(who.ends_with("/accounts/work/gh\n"), "{who}");
    assert_eq!(dot["state"], "working");
    let (who, dot) = asked("more", "acme");
    assert_eq!(who, "", "GitHub was asked as somebody");
    let why = dot["failed"].as_str().unwrap();
    assert!(why.contains("2 accounts are for acme: more, work"), "{why}");
}

#[test]
fn it_says_what_a_person_can_do_when_github_refuses() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/ap"}}));
    let why = |place: &Place| {
        let all = place.run(&["teammates", "--refresh"]).unwrap();
        all["teammates"]["dot"]["failed"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let refused = |code: u8, said: Value| {
        fs::write(
            place.root().join("refused"),
            json!([code, said]).to_string(),
        )
        .unwrap();
        why(&place)
    };
    // As `gh` answers for a name with a slip, and with nobody signed in.
    let missing = json!({"type":"NOT_FOUND","path":["repository"]});
    let slip = refused(1, json!({"data":{"repository":null},"errors":[missing]}));
    assert!(slip.contains("no acme/ap that you may see"), "{slip}");
    let nobody = refused(4, json!(null));
    assert!(nobody.contains("Run `gh auth login`"), "{nobody}");
    let other = refused(1, json!({"message":"Bad credentials"}));
    assert!(other.contains("gh auth status"), "{other}");

    // Only what is in this folder, so that no other `gh` can answer.
    let bin = place.root().join("bin");
    fs::remove_file(bin.join("gh")).unwrap();
    let mut ask = Command::new(env!("CARGO_BIN_EXE_spool"));
    ask.args(["teammates", "--refresh"])
        .current_dir(place.root());
    let out = ask
        .env("HOME", place.root())
        .env("PATH", bin)
        .output()
        .unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(out.contains("https://cli.github.com"), "{out}");
}

#[test]
fn what_is_over_counts_for_a_week_however_much_came_after_it() {
    let at = |kind: &str| json!({"kind":kind,"project":"acme/app"});
    let place = Place::new(json!({"dot":at("chatgpt-dot"),"instinct":at("instinct")}));
    let mut opened = issue(30, "Go on.", "OWNER", MINUTE);
    opened["createdAt"] = json!(3 * DAY);
    opened["bodyText"] = json!("The export forgets the last row.\n\n— dot");
    opened["authorAssociation"] = json!("MEMBER");
    let busy: Vec<_> = (100..160)
        .map(|n| pull(n, "somebody/else", "OPEN", MINUTE))
        .collect();
    let answer = json!({"pullRequests":{"nodes":busy},"issues":{"nodes":[opened]},
        "p0":{"nodes":[]},"p1":{"nodes":[pull(28, "instinct/report", "MERGED", 2 * DAY)]}});
    let all = place.look(&answer);
    let of = |name: &str| (all[name]["state"].clone(), all[name]["seen"].clone());
    assert_eq!(of("dot"), (json!("idle"), json!("Opened #30")));
    assert_eq!(of("instinct"), (json!("idle"), json!("Pushed to #28")));
    let asked = fs::read_to_string(place.root().join("asked")).unwrap();
    assert!(asked.contains("repo:acme/app is:pr head:instinct/ "));
}

#[test]
fn one_that_left_nothing_for_a_day_is_quiet_and_one_that_never_reported_is_not() {
    let at = |kind: &str| json!({"kind":kind,"project":"acme/app"});
    let place = Place::new(json!({
        "dot":at("chatgpt-dot"),
        "instinct":at("instinct"),
        "fresh":at("other")
    }));
    let none = json!({"nodes":[]});
    let all = place.look(&json!({
        "pullRequests":{"nodes":[
            pull(5, "dot/faster", "OPEN", 10 * MINUTE),
            pull(8, "instinct/later", "MERGED", 2 * DAY)
        ]},
        "issues":none,
        "b0":none,"b1":none,"b2":none
    }));
    // A sign within the day is still an active agent, not a quiet one.
    assert_eq!(all["dot"]["state"], "working");
    assert_ne!(all["dot"]["quiet"], true, "{}", all["dot"]);
    // It left a branch two days ago, so it is quiet, with when it was last heard.
    assert_eq!(all["instinct"]["quiet"], true, "{}", all["instinct"]);
    assert!(
        all["instinct"]["seen_at"].is_u64(),
        "when it was last heard is said: {}",
        all["instinct"]
    );
    // One that never left a sign is unseen, and is not called quiet.
    assert_eq!(all["fresh"]["state"], "unseen");
    assert_ne!(all["fresh"]["quiet"], true, "{}", all["fresh"]);
    assert!(all["fresh"]["seen_at"].is_null());
    // Listing them starts none of them and sends nothing.
    assert!(
        !place.root().join("scripts").exists(),
        "nothing was sent to a quiet agent"
    );
}

#[test]
fn the_signs_of_one_never_count_for_another() {
    let mut place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"}}));
    let seen = place.look(&json!({"pullRequests":{"nodes":[pull(5, "dot/a", "OPEN", MINUTE)]}}));
    assert_eq!(seen["dot"]["state"], "working");
    place.pool["teammates"]["dot"]["project"] = json!("acme/other");
    let now = place.run(&["teammates"]).unwrap();
    assert_eq!(now["teammates"]["dot"]["state"], "unseen");
}

#[test]
fn a_person_gets_the_words_that_hand_over_an_issue() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"},
        "bots":{"kind":"grok-bot","project":"acme/app","branches":["cursor"],"merges":true},
        "duet":{"kind":"claude-duet","file":"/outbox"}}));
    let hand = |name: &str| place.run(&["teammates", "--hand", name, "--issue", "12"]);
    let out = hand("dot").unwrap();
    let text = out["text"].as_str().unwrap();
    for part in [
        "This is Spool",
        "https://github.com/acme/app/issues/12",
        "\"Taking this. dot\"",
        "\"dot/\"",
        "\"Closes #12\"",
        "Leave the merge to others.",
    ] {
        assert!(text.contains(part), "{part} is missing in {text}");
    }
    let token = out["token"].as_str().unwrap();
    assert!(token.contains("name=dot&target_name=acme&"), "{token}");
    assert!(out["needs"].as_str().unwrap().contains("GitHub"));
    let out = hand("bots").unwrap();
    let text = out["text"].as_str().unwrap();
    assert!(text.contains("\"cursor/\"") && text.contains("You may merge it yourself"));
    assert!(hand("duet").unwrap_err().contains("no project"));
    assert!(hand("nobody").unwrap_err().contains("no teammate nobody"));
    let sent = place.run(&["teammates", "--hand", "dot", "--issue", "12", "--send"]);
    assert!(sent.unwrap_err().contains("no address of dot"));
    let all = place.run(&["teammates", "--talk", "dot"]).unwrap();
    assert_eq!(all["lines"], json!([]));
    assert!(!place.root().join("scripts").exists(), "nothing was sent");
}

#[test]
fn spool_sends_a_piece_of_work_once_and_keeps_what_was_said() {
    let mut place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000"}}));
    let send = |place: &Place, issue: &str| {
        place.run(&["teammates", "--hand", "dot", "--issue", issue, "--send"])
    };
    let scripts = |place: &Place| fs::read_to_string(place.root().join("scripts")).unwrap();
    let says = |place: &Place, what: &str| fs::write(place.root().join("says"), what).unwrap();
    // Nothing went out, so it can be tried again.
    says(&place, "-1743");
    assert!(send(&place, "12").unwrap_err().contains("Automation"));
    says(&place, "sent");
    send(&place, "12").unwrap();
    let script = scripts(&place);
    assert!(script.contains("to participant \"+15550100000\" of own"));
    assert!(
        script.contains(r#"Write \"Taking this. dot\" in the issue."#),
        "{script}"
    );
    assert!(
        script.starts_with("-\n"),
        "the words are no argument: {script}"
    );
    assert!(
        send(&place, "12")
            .unwrap_err()
            .contains("within the last day")
    );
    // Whoever knows how it goes gets fewer words.
    let next = send(&place, "15").unwrap()["text"].take();
    assert!(
        next.as_str()
            .unwrap()
            .starts_with("This is Spool. The next one"),
        "{next}"
    );
    // Messages said nothing, so nobody knows. That is never sent a second time.
    says(&place, "");
    assert!(send(&place, "16").unwrap_err().contains("Nobody knows"));
    assert!(
        send(&place, "16")
            .unwrap_err()
            .contains("within the last day")
    );
    assert_eq!(scripts(&place).matches("tell application").count(), 4);
    let all = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
    assert!(
        all.as_array()
            .unwrap()
            .iter()
            .all(|line| line["project"] == "acme/app")
    );
    let lines = all.as_array().unwrap().iter();
    let lines: Vec<_> = lines
        .map(|l| (l["issue"].clone(), l["sent"].clone()))
        .collect();
    let line = |issue: u64, sent: Value| (json!(issue), sent);
    let want = [
        line(12, json!(true)),
        line(15, json!(true)),
        line(16, Value::Null),
    ];
    assert_eq!(lines, want);
    assert!(all[0]["text"].as_str().unwrap().contains("How it lands"));
    // Its address is nobody else's business.
    let seen = place.run(&["teammates"]).unwrap().to_string();
    assert!(!seen.contains("+1555"), "{seen}");
    place.pool["teammates"]["dot"]["messages"] = json!("Mom\" & quit");
    assert!(send(&place, "17").unwrap_err().contains("+15550100000"));
}

/// What Spool said to one of them, as the step and the issue of each line.
fn talk(place: &Place, name: &str) -> Vec<(String, Value)> {
    let said = place.run(&["teammates", "--talk", name]).unwrap();
    let lines = said["lines"].as_array().unwrap().iter();
    lines
        .filter(|l| l["by"] == "spool")
        .map(|l| (l["step"].as_str().unwrap().into(), l["issue"].clone()))
        .collect()
}

/// Which lines of a talk were only written down for whoever reads it.
fn notes(place: &Place, name: &str) -> Vec<bool> {
    let said = place.run(&["teammates", "--talk", name]).unwrap();
    let lines = said["lines"].as_array().unwrap().iter();
    lines.map(|l| l["note"] == true).collect()
}

/// As if all that was said and seen had been so many seconds before.
fn rewind(place: &Place, seconds: u64) {
    let back = |row: &mut Value| {
        if let Some(at) = row["at"].as_u64() {
            row["at"] = json!(at - seconds);
        }
    };
    let change = |file: &str, change: &dyn Fn(&mut Value)| {
        let path = place.root().join(".spool").join(file);
        let mut all: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        all.as_object_mut().unwrap().values_mut().for_each(change);
        fs::write(&path, all.to_string()).unwrap();
    };
    change("talks.json", &|lines| {
        lines.as_array_mut().unwrap().iter_mut().for_each(back);
    });
    change("teammates.json", &|seen| back(&mut seen["last"]));
}

/// An open pull request whose checks all passed.
fn green(number: u64, branch: &str, pushed: i64) -> Value {
    let mut pull = pull(number, branch, "OPEN", pushed);
    let commits = pull["commits"]["nodes"].as_array_mut().unwrap();
    for commit in commits {
        commit["commit"]["statusCheckRollup"] = json!({"state":"SUCCESS"});
    }
    pull
}

#[test]
fn two_issues_that_a_person_hands_to_one_both_stay_with_it() {
    let place = Place::new(json!({
        "dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000","work":"mine"},
        "instinct":{"kind":"instinct","project":"acme/app","messages":"+15550100001","work":"agent ready"}}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    let answer = json!({"pullRequests":none,"issues":none,"b0":none,"b1":none});
    put("answer", &answer.to_string());
    let ready = [
        labeled(12, "Yes."),
        labeled(13, "Yes."),
        labeled(14, "Yes."),
    ];
    let ready = json!({"issues":{"nodes":ready},"refs":none});
    put("ready", &ready.to_string());
    put("state", "open");
    for issue in ["12", "13"] {
        let hand = ["teammates", "--hand", "dot", "--issue", issue, "--send"];
        place.run(&hand).unwrap();
    }
    place.run(&["teammates", "--go-on"]).unwrap();
    // Before, the first one of them went to the other agent a minute later.
    assert_eq!(talk(&place, "instinct"), [("hand".into(), json!(14))]);
    // An older Spool did not say that it still has the first, so nobody knows.
    let talks = place.root().join(".spool/talks.json");
    let mut all: Value = serde_json::from_slice(&fs::read(&talks).unwrap()).unwrap();
    for line in all["dot"].as_array_mut().unwrap() {
        line.as_object_mut().unwrap().remove("beside").unwrap();
    }
    fs::write(&talks, all.to_string()).unwrap();
    assert_eq!(
        place.run(&["status"]).unwrap()["teammates"]["dot"]["assignment"],
        13
    );

    // The newest one is closed, and it still has the first.
    put("closed", "13");
    place.run(&["teammates", "--go-on"]).unwrap();
    let said = talk(&place, "dot");
    assert_eq!(said.last().unwrap(), &("done".into(), json!(13)));
    let status = place.run(&["status"]).unwrap();
    assert_eq!(status["teammates"]["dot"]["assignment"], 12);
    let sent = || fs::read_to_string(place.root().join("scripts")).unwrap();
    let before = sent().matches("tell application").count();
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(sent().matches("tell application").count(), before);
    assert_eq!(talk(&place, "dot"), said);

    // Without a sign it loses what it has, and the other one can get that.
    for hours in [4, 24, 24] {
        rewind(&place, hours * 3600);
        place.run(&["teammates", "--go-on"]).unwrap();
    }
    assert_eq!(
        talk(&place, "dot")[3..],
        ["again", "again", "back"].map(|step| (step.into(), json!(12)))
    );
    // That one is closed and that one is lost were no messages, and nobody has to look for them.
    assert_eq!(
        notes(&place, "dot"),
        [false, false, true, false, false, true]
    );
}

#[test]
fn what_a_person_wrote_to_one_does_not_take_the_place_of_the_rules() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","branches":["agent"]}}));
    let hello = json!({"text":"Hi, Spool will write to you soon."}).to_string();
    fs::write(place.root().join("hello"), hello).unwrap();
    place
        .run_with(&["teammates", "--write", "dot"], "hello")
        .unwrap();
    let hand = |issue: &str| {
        let args = ["teammates", "--hand", "dot", "--issue", issue, "--send"];
        place.run(&args).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first = hand("12");
    for rule in [
        "begins with \"agent/\"",
        "It is done when",
        "\"Waiting for\"",
    ] {
        assert!(first.contains(rule), "{first}");
    }
    assert!(hand("13").contains("It goes like the one before"));
}

/// An issue with the label, as the list of those that are ready has it.
fn labeled(number: u64, comment: &str) -> Value {
    let mut row = issue(number, comment, "OWNER", MINUTE);
    row["bodyText"] = json!("More about it.");
    row["lastEditedAt"] = Value::Null;
    row["authorAssociation"] = json!("OWNER");
    row["labels"] = json!({"nodes":[{"name":"agent ready"}]});
    row["timelineItems"] =
        json!({"nodes":[{"createdAt":DAY,"label":{"name":"agent ready"},"actor":null}]});
    row
}

#[test]
fn one_that_spool_keeps_supplied_gets_one_thing_after_the_other() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","work":"agent ready"}}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let signs = |pulls: Value| {
        let none = json!({"nodes":[]});
        put(
            "answer",
            &json!({"pullRequests":{"nodes":pulls},"issues":none,"b0":none}).to_string(),
        );
    };
    let ready = |issues: Vec<Value>, branches: Value| {
        put(
            "ready",
            &json!({"issues":{"nodes":issues},"refs":{"nodes":branches}}).to_string(),
        );
    };
    let said = || place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
    let go_on = || {
        place.run(&["teammates", "--go-on"]).unwrap();
        let lines = said();
        let last = lines
            .as_array()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default();
        let text = last["text"].as_str().unwrap_or_default().to_owned();
        (
            lines.as_array().unwrap().len(),
            last["step"].clone(),
            last["issue"].clone(),
            text,
        )
    };
    // As if everything had been said so many hours earlier.
    let later = |hours: u64| {
        let mut lines = said();
        for line in lines.as_array_mut().unwrap() {
            line["at"] = json!(line["at"].as_u64().unwrap() - hours * 3600);
        }
        let path = place.root().join(".spool/talks.json");
        fs::write(path, json!({"dot":lines}).to_string()).unwrap();
    };
    signs(json!([]));
    put("state", "open");
    let branch = json!({"name":"claude/spool-11","target":{"committedDate":DAY}});
    let jobs = || {
        vec![
            labeled(10, "Taking this. codex"),
            labeled(11, "Yes."),
            labeled(12, "Yes."),
            labeled(13, "Yes."),
        ]
    };
    ready(jobs(), json!([branch]));

    // One is taken by a word and one by a branch.
    let (count, step, issue, _) = go_on();
    assert_eq!((count, step, issue), (1, json!("hand"), json!(12)));
    assert_eq!(go_on().0, 1, "one piece at a time");
    later(3);
    assert_eq!(go_on().0, 1, "it has some hours");
    later(2);
    let (count, step, issue, text) = go_on();
    assert_eq!((count, step, issue), (2, json!("again"), json!(12)));
    assert!(text.contains("for 5 hours"), "{text}");
    later(5);
    assert_eq!(go_on().0, 2, "it is asked again only after a day");

    // A change whose checks passed waits for somebody else.
    let mut change = pull(30, "dot/spool-12", "OPEN", 2 * DAY);
    change["commits"]["nodes"][1]["commit"]["statusCheckRollup"] = json!({"state":"SUCCESS"});
    signs(json!([change]));
    later(48);
    assert_eq!(go_on().0, 2);
    // It is in, so there is thanks and the next one in the same message. But GitHub has
    // to say so.
    signs(json!([]));
    put("state", "");
    assert_eq!(go_on().1, json!("again"));
    put("state", "closed");
    let (count, step, issue, text) = go_on();
    assert_eq!((count, step, issue), (4, json!("hand"), json!(13)));
    assert!(
        text.starts_with("This is Spool. Issue #12 is closed, thank you. The next one"),
        "{text}"
    );
    let (count, step, _, text) = go_on();
    assert_eq!((count, step), (5, json!("done")));
    assert!(
        text.contains("#13 is closed, thank you. Nothing else is ready"),
        "{text}"
    );
    assert_eq!(go_on().0, 5, "nothing is said when there is nothing to say");
}

/// An older Spool gave one thing after the other too, and did not say that with each.
#[test]
fn what_an_older_spool_settled_is_thanked_for_by_nobody() {
    let place = Place::new(json!({
        "dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000","work":"agent ready"},
        "instinct":{"kind":"instinct","project":"acme/app","messages":"+15550100001","work":"agent ready"}}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    let ready = |issues: Value| {
        let ready = json!({"issues":{"nodes":issues},"refs":none});
        put("ready", &ready.to_string());
    };
    let answer = json!({"pullRequests":none,"issues":none,"b0":none,"b1":none});
    put("answer", &answer.to_string());
    let line = |issue: u64, step: &str| {
        json!({"at":1_790_000_000 + issue,"by":"spool","text":"Made up.","issue":issue,
            "project":"acme/app","step":step,"sent":true})
    };
    let mut lines: Vec<_> = (10..=15).map(|issue| line(issue, "hand")).collect();
    lines.push(line(15, "done"));
    fs::create_dir_all(place.root().join(".spool")).unwrap();
    put(".spool/talks.json", &json!({"dot":lines}).to_string());
    ready(json!([]));
    put("state", "closed");
    let sent = || {
        let all = fs::read_to_string(place.root().join("scripts")).unwrap_or_default();
        all.matches("tell application").count()
    };
    for _ in 0..3 {
        place.run(&["teammates", "--go-on"]).unwrap();
    }
    assert_eq!(sent(), 0);
    let after = talk(&place, "dot");
    assert_eq!(after.len(), 12, "each is written down once: {after:?}");

    // One of them is opened again, so the other agent can have it. The next one of the first is
    // thanked for, and only that.
    put("state", "open");
    ready(json!([labeled(16, "Yes."), labeled(12, "Yes.")]));
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(talk(&place, "instinct"), [("hand".into(), json!(12))]);
    assert_eq!(talk(&place, "dot")[12..], [("hand".into(), json!(16))]);
    ready(json!([]));
    put("closed", "16");
    for _ in 0..2 {
        place.run(&["teammates", "--go-on"]).unwrap();
    }
    assert_eq!(talk(&place, "dot")[13..], [("done".into(), json!(16))]);
    assert_eq!(sent(), 3);
}

#[test]
fn one_that_never_answers_loses_the_issue_and_gets_no_other() {
    let mut place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","work":"agent ready"}}));
    let none = json!({"nodes":[]});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes."), labeled(13, "Yes.")]},"refs":none});
    for (name, what) in [
        (
            "answer",
            json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
        ),
        ("ready", ready.to_string()),
        ("state", "open".into()),
        ("says", "-1743".into()),
    ] {
        fs::write(place.root().join(name), what).unwrap();
    }
    let path = place.root().join(".spool/talks.json");
    let go_on = |place: &Place, hours: u64| {
        if let Ok(raw) = fs::read(&path) {
            let mut all: Value = serde_json::from_slice(&raw).unwrap();
            for line in all["dot"].as_array_mut().unwrap() {
                line["at"] = json!(line["at"].as_u64().unwrap() - hours * 3600);
            }
            fs::write(&path, all.to_string()).unwrap();
        }
        place.run(&["teammates", "--go-on"]).unwrap();
        let all: Value = serde_json::from_slice(&fs::read(&path).unwrap_or(b"{}".into())).unwrap();
        let lines = all["dot"].as_array().cloned().unwrap_or_default();
        lines
            .iter()
            .map(|l| l["step"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let scripts = |place: &Place| {
        let all = fs::read_to_string(place.root().join("scripts")).unwrap_or_default();
        all.matches("tell application").count()
    };
    // What macOS refuses is tried again after an hour, in the same place.
    assert_eq!(go_on(&place, 0), ["hand"]);
    assert_eq!(
        (go_on(&place, 0), scripts(&place)),
        (vec!["hand".to_owned()], 1)
    );
    fs::write(place.root().join("says"), "sent").unwrap();
    assert_eq!(
        (go_on(&place, 1), scripts(&place)),
        (vec!["hand".to_owned()], 2)
    );
    assert_eq!(go_on(&place, 4), ["hand", "again"]);
    assert_eq!(go_on(&place, 24), ["hand", "again", "again"]);
    assert_eq!(go_on(&place, 24), ["hand", "again", "again", "back"]);
    assert_eq!(
        go_on(&place, 100).len(),
        4,
        "nothing new before it shows a sign"
    );
    assert_eq!(scripts(&place), 4, "giving up is no message");
    // Without a label nothing goes out by itself.
    place.pool["teammates"]["dot"]["work"] = Value::Null;
    fs::remove_file(&path).unwrap();
    assert_eq!(go_on(&place, 0), Vec::<String>::new());
    place.pool["teammates"]["dot"] =
        json!({"kind":"chatgpt-dot","project":"acme/app","work":"agent ready"});
    assert!(
        place
            .run(&["teammates"])
            .unwrap_err()
            .contains("needs `project` and `messages`")
    );
}

#[test]
fn a_file_of_its_own_is_a_sign_too_and_the_app_gets_it() {
    let mut place = Place::new(json!({}));
    let without = place.run(&["status"]).unwrap();
    let file = place.root().join("outbox.md");
    place.pool["teammates"] = json!({"duet":{"kind":"claude-duet","file":file}});
    let state = |place: &Place| place.run(&["status", "--refresh"]).unwrap();
    assert_eq!(state(&place)["teammates"]["duet"]["state"], "unseen");
    fs::write(&file, "Done.").unwrap();
    let with = state(&place);
    let duet = &with["teammates"]["duet"];
    assert_eq!(
        (&duet["state"], &duet["seen"]),
        (&json!("idle"), &json!("Wrote in its file"))
    );
    assert!(
        !place.root().join("asked").exists(),
        "nothing of it is on GitHub"
    );
    // No job depends on who else is there.
    assert_eq!(with["pool_sha256"], without["pool_sha256"]);
}

#[test]
fn owner_local_activity_is_short_scoped_and_does_not_change_reported_work() {
    let project = "acme/app";
    let mut place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":project},
        "duet":{"kind":"claude-duet","project":project}}));
    let scope = place.run(&["status"]).unwrap()["pool_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let show = |place: &Place| place.run(&["teammates"]).unwrap()["teammates"].clone();
    let report = |place: &Place, action: &str, name: &str, scope: &str| {
        place.run(&["teammates", action, name, "--expect-pool", scope])
    };
    assert!(report(&place, "--active", "dot", &"0".repeat(64)).is_err());
    assert!(report(&place, "--active", "unknown", &scope).is_err());
    assert!(place.run(&["teammates", "--active", "dot"]).is_err());
    assert!(
        place
            .run(&[
                "teammates",
                "--active",
                "dot",
                "--expect-pool",
                &scope,
                "--refresh"
            ])
            .is_err()
    );
    assert!(show(&place)["dot"]["activity"].is_null());
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["teammates", "--active", "dot", "--expect-pool", &scope])
        .current_dir(place.root())
        .env("HOME", place.root())
        .env("SPOOL_WORKER", "synthetic-worker")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("owner-local"));
    let receipt = report(&place, "--active", "dot", &scope).unwrap()["activity_report"].clone();
    let at = receipt["at"].as_u64().unwrap();
    assert_eq!(
        receipt,
        json!({"source":"owner_local","name":"dot","active":true,"at":at,"until":at+120,"pool_sha256":scope})
    );
    let working = show(&place);
    assert_eq!(working["dot"]["state"], "unseen");
    assert_eq!(working["dot"]["open"], json!([]));
    assert_eq!(
        working["dot"]["activity"],
        json!({"source":"owner_local","at":at,"until":at+120})
    );
    assert!(working["duet"]["activity"].is_null());
    let snapshot = place.run(&["status"]).unwrap();
    assert_eq!(
        snapshot["teammates"]["dot"]["activity"],
        working["dot"]["activity"]
    );
    let dot = snapshot["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "chatgpt-dot")
        .unwrap();
    assert_eq!(dot["teammate"]["activity"], working["dot"]["activity"]);
    assert!(!place.root().join("asked").exists());
    assert!(!place.root().join("scripts").exists());
    report(&place, "--active", "duet", &scope).unwrap();
    let path = place.root().join(".spool/teammate-activity/dot.json");
    let original = fs::read(&path).unwrap();
    let raw: Value = serde_json::from_slice(&original).unwrap();
    for (key, value) in [
        ("at", json!(at + 3600)),
        ("at", json!(at - 120)),
        ("pool_sha256", json!("bad")),
        ("teammate_sha256", json!("bad")),
        ("state_sha256", json!("bad")),
        ("name", json!("duet")),
        ("active", json!(false)),
    ] {
        let mut wrong = raw.clone();
        wrong[key] = value;
        fs::write(&path, wrong.to_string()).unwrap();
        assert!(show(&place)["dot"]["activity"].is_null(), "{key}");
    }
    fs::write(&path, b"invalid").unwrap();
    assert!(show(&place)["dot"]["activity"].is_null());
    fs::write(&path, &original).unwrap();
    // The pool hash deliberately does not include teammates, so each receipt binds its own config.
    place.pool["teammates"]["dot"]["project"] = json!("acme/other");
    assert_eq!(place.run(&["status"]).unwrap()["pool_sha256"], scope);
    assert!(show(&place)["dot"]["activity"].is_null());
    assert!(show(&place)["duet"]["activity"].is_object());
    place.pool["teammates"]["dot"]["project"] = json!(project);
    let another = Place::new(place.pool["teammates"].clone());
    assert_eq!(another.run(&["status"]).unwrap()["pool_sha256"], scope);
    let copied = another.root().join(".spool/teammate-activity/dot.json");
    fs::create_dir_all(copied.parent().unwrap()).unwrap();
    fs::write(copied, &original).unwrap();
    assert!(show(&another)["dot"]["activity"].is_null());
    // Existing relative symlink state roots are canonicalized, but a receipt directory
    // or file symlink must never redirect a read or write into another location.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let directory = path.parent().unwrap();
        let redirect = place.root().join("redirected-activity");
        fs::rename(directory, &redirect).unwrap();
        symlink(&redirect, directory).unwrap();
        assert!(show(&place)["dot"]["activity"].is_null());
        assert!(report(&place, "--active", "dot", &scope).is_err());
        assert_eq!(fs::read(redirect.join("dot.json")).unwrap(), original);
        fs::remove_file(directory).unwrap();
        fs::rename(&redirect, directory).unwrap();
        let moved = place.root().join("redirected-dot.json");
        fs::rename(&path, &moved).unwrap();
        symlink(&moved, &path).unwrap();
        assert!(show(&place)["dot"]["activity"].is_null());
        assert!(report(&place, "--active", "dot", &scope).is_err());
        assert_eq!(fs::read(&moved).unwrap(), original);
        fs::remove_file(&path).unwrap();
        fs::rename(moved, &path).unwrap();
    }
    let stopped = report(&place, "--inactive", "dot", &scope).unwrap()["activity_report"].clone();
    assert_eq!(stopped["active"], false);
    assert!(stopped["until"].is_null());
    assert!(show(&place)["dot"]["activity"].is_null());
    assert!(show(&place)["duet"]["activity"].is_object());
}

#[test]
fn one_of_the_table_has_its_name_and_mark_and_any_other_brings_its_own() {
    let project = "acme/app";
    let place = Place::new(json!({
        "dot":{"kind":"chatgpt-dot","project":project},
        "helper":{"kind":"grok-bot","name":"Night shift","project":project},
        "scout":{"kind":"my-own","name":"Scout","mark":"github","project":project},
        "plain":{"kind":"my-own","project":project}
    }));
    let now = place.run(&["teammates"]).unwrap();
    let of = |id: &str| {
        (
            now["teammates"][id]["name"].clone(),
            now["teammates"][id]["mark"].clone(),
        )
    };
    assert_eq!(of("dot"), (json!("OpenAI Dot"), json!("chatgpt-dot")));
    assert_eq!(of("helper"), (json!("Night shift"), json!("grokbot")));
    assert_eq!(of("scout"), (json!("Scout"), json!("github")));
    assert_eq!(of("plain"), (Value::Null, Value::Null));
}

#[test]
fn a_pool_says_where_each_can_be_seen() {
    for (of, why) in [
        (json!({"kind":"instinct"}), "needs a project or a file"),
        (json!({"kind":"instinct","project":"app"}), "OWNER/REPO"),
        (
            json!({"kind":"instinct","project":"acme/a\"b"}),
            "OWNER/REPO",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","branches":["a/b"]}),
            "before the slash",
        ),
        (json!({"kind":"instinct","file":"outbox.md"}), "full path"),
        (
            json!({"kind":"mine","project":"acme/app","name":"Two\nlines"}),
            "one line",
        ),
        (
            json!({"kind":"mine","project":"acme/app","mark":"../logo"}),
            "identifier",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","connected":true}),
            "connected",
        ),
    ] {
        let error = Place::new(json!({"one":of}))
            .run(&["teammates"])
            .unwrap_err();
        assert!(error.contains(why), "{error}");
    }
}

/// What the inbox says about persistent agents.
fn waits(place: &Place) -> Vec<Value> {
    let all = place.run(&["inbox"]).unwrap()["entries"].take();
    let all = all.as_array().unwrap().iter();
    all.filter(|e| e["kind"] == "mate").cloned().collect()
}

#[test]
fn what_messages_refused_waits_in_the_inbox_until_it_went_out() {
    let at = |to: &str| json!({"kind":"my-own","name":to,"project":"acme/app","messages":"+15550100000"});
    let place = Place::new(json!({"dot":at("Dot"),"scout":at("Scout"),"plain":at("Plain")}));
    let says = |what: &str| fs::write(place.root().join("says"), what).unwrap();
    let send = |name: &str| place.run(&["teammates", "--hand", name, "--issue", "12", "--send"]);
    let sent = || {
        let all = fs::read_to_string(place.root().join("scripts")).unwrap();
        all.matches("tell application").count()
    };
    let none = json!({"nodes":[]});
    place.look(&json!({"pullRequests":none,"issues":none}));
    says("-1743");
    for name in ["dot", "scout"] {
        send(name).unwrap_err();
    }
    let entry = waits(&place);
    assert_eq!(entry.len(), 1, "it is one Messages: {entry:?}");
    assert_eq!(
        entry[0]["ask"],
        "Let Spool write to Dot and Scout in Messages."
    );
    assert!(entry[0]["why"].as_str().unwrap().contains("Automation"));
    let answers = entry[0]["answers"].as_array().unwrap();
    assert_eq!((answers.len(), &answers[0]["away"]), (1, &json!(false)));
    let id = entry[0]["id"].as_str().unwrap().to_owned();
    // It is still refused, so it still waits.
    let press = || place.run(&["inbox", "answer", &id, "1"]);
    let refused = press().unwrap_err();
    assert!(refused.contains("Automation"), "{refused}");
    assert_eq!(waits(&place).len(), 1);
    says("sent");
    press().unwrap();
    assert_eq!(waits(&place), Vec::<Value>::new());
    assert_eq!(sent(), 5, "two refused, one more, and then both");
    let talk = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
    assert_eq!(talk.as_array().unwrap().len(), 1, "it was said once");
    assert_eq!(
        (&talk[0]["sent"], &talk[0]["why"]),
        (&json!(true), &Value::Null)
    );
    // Nothing goes out twice.
    let again = place.run(&["teammates", "--resume", "dot"]).unwrap_err();
    assert!(
        again.contains("nothing stopped the talk with dot"),
        "{again}"
    );
    assert_eq!(sent(), 5);
}

#[test]
fn what_an_app_refused_waits_in_the_inbox_with_its_own_reason_until_it_went_out() {
    // As the docs had it before an entry named its chat.
    let mut place = Place::new(json!({
        "duet":{"kind":"claude-duet","project":"acme/app","app":"Chat","worker":"one","work":"agent ready"},
        "dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000","work":"agent ready"},
        "scout":{"kind":"instinct","project":"acme/app","app":"Chat","chat":"Scout","worker":"one","work":"agent ready"}}));
    let root = place.root().canonicalize().unwrap();
    fs::create_dir_all(root.join("Apps/Chat.app")).unwrap();
    place.pool["resources"]["one"]["apps"] = json!([root.join("Apps/Chat.app")]);
    let put = |name: &str, what: &str| fs::write(root.join(name), what).unwrap();
    let none = json!({"nodes":[]});
    let ready = [12, 13, 14, 15].map(|n| labeled(n, "Yes."));
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none,"b1":none,"b2":none});
    put("answer", &quiet.to_string());
    put(
        "ready",
        &json!({"issues":{"nodes":ready},"refs":none}).to_string(),
    );
    put("state", "open");
    put("says", "-1743");
    let open = json!({"running":true,"title":"Spool","texts":["Ready."]});
    put("desk.json", &open.to_string());
    place.run(&["teammates", "--go-on"]).unwrap();
    let asks = |place: &Place| {
        let row = |e: &Value| (e["ask"].as_str().unwrap().to_owned(), e["why"].to_string());
        waits(place).iter().map(row).collect::<Vec<_>>()
    };
    let all = asks(&place);
    for (who, why) in [
        ("OpenAI Dot in Messages.", "Automation"),
        (
            "Claude Duet in its app.",
            "as `chat` into the entry of duet",
        ),
        ("Instinct in its app.", "Open the chat Scout in Chat."),
    ] {
        let ask = format!("Let Spool write to {who}");
        assert!(
            all.iter().any(|(a, w)| *a == ask && w.contains(why)),
            "{who} {all:?}"
        );
    }
    assert_eq!(all.len(), 3, "{all:?}");
    let entry = waits(&place);
    let entry = entry
        .iter()
        .find(|e| e["ask"].as_str().unwrap().contains("Duet"));
    let id = entry.unwrap()["id"].as_str().unwrap().to_owned();
    // Nobody named the chat yet, so it still waits.
    let refused = place.run(&["inbox", "answer", &id, "1"]).unwrap_err();
    assert!(refused.contains("which chat in Chat"), "{refused}");
    assert_eq!(asks(&place).len(), 3);
    place.pool["teammates"]["duet"]["chat"] = json!("Spool");
    place.run(&["inbox", "answer", &id, "1"]).unwrap();
    let left = asks(&place);
    assert!(
        left.len() == 2 && !left.iter().any(|(ask, _)| ask.contains("Duet")),
        "{left:?}"
    );
    let lines = place.run(&["teammates", "--talk", "duet"]).unwrap()["lines"].take();
    assert_eq!(lines.as_array().unwrap().len(), 1, "it was said once");
    assert_eq!(
        (&lines[0]["step"], &lines[0]["sent"]),
        (&json!("hand"), &json!(true))
    );
}

#[test]
fn what_the_page_of_one_did_not_take_waits_in_the_inbox_too() {
    let place = on_the_web(&json!({"reply":"","texts":["Ready."],"off":true}));
    place.run(&["teammates", "--go-on"]).unwrap();
    let entry = waits(&place).remove(0);
    assert_eq!(
        entry["ask"],
        "Let Spool write to Claude Duet in its chat on the web."
    );
    assert!(
        entry["why"].as_str().unwrap().contains("a limit"),
        "{entry}"
    );
    let page = json!({"reply":"","texts":["Ready."]}).to_string();
    fs::write(place.root().join("web.json"), page).unwrap();
    let id = entry["id"].as_str().unwrap();
    place.run(&["inbox", "answer", id, "1"]).unwrap();
    assert_eq!(waits(&place), Vec::<Value>::new());
}

/// An app of a Mac is out of reach on any other computer, and nobody there can change that.
#[test]
#[cfg(not(target_os = "macos"))]
fn nobody_is_asked_about_an_app_on_a_computer_that_has_none() {
    let app = App::new("pool.json");
    let root = app.place.root();
    let pool = fs::read(root.join("pool.json")).unwrap();
    let mut pool: Value = serde_json::from_slice(&pool).unwrap();
    pool["teammates"]["duet"] = json!({"kind":"claude-duet","project":"acme/app","app":"Chat",
        "chat":"Spool","worker":"one","work":"agent ready"});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let none = json!({"nodes":[]});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    for (name, what) in [("answer", quiet), ("ready", ready)] {
        fs::write(root.join(name), what.to_string()).unwrap();
    }
    fs::write(root.join("state"), "open").unwrap();
    let spool = |args: &[&str]| {
        let path = std::env::var("PATH").unwrap();
        let path = format!("{}:{path}", root.join("bin").display());
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(args)
            .current_dir(root)
            .env("HOME", root)
            .env("PATH", path)
            .env_remove("SPOOL_HANDS_DESK")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    spool(&["teammates", "--go-on"]);
    let talk = spool(&["teammates", "--talk", "duet"]);
    assert!(
        talk["lines"][0]["why"].as_str().unwrap().contains("macOS"),
        "{talk}"
    );
    let all = spool(&["inbox"]);
    let mut all = all["entries"].as_array().unwrap().iter();
    assert!(all.all(|entry| entry["kind"] != "mate"));
}

#[test]
fn one_that_lost_its_issue_gets_work_again_when_a_person_says_so() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","work":"agent ready"}}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes."), labeled(13, "Yes.")]},"refs":none});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    put("ready", &ready.to_string());
    put("state", "open");
    fs::create_dir(place.root().join(".spool")).unwrap();
    let lost = || {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let at = now.unwrap().as_secs() - 3600;
        let line = |step: &str, sent: Value| json!({"at":at,"by":"spool","text":step,"issue":12,"project":"acme/app","step":step,"sent":sent});
        let talk = [line("hand", json!(true)), line("back", Value::Null)];
        put(".spool/talks.json", &json!({"dot":talk}).to_string());
    };
    lost();
    place.look(&quiet);
    let entry = waits(&place);
    assert_eq!(entry.len(), 1, "{entry:?}");
    assert_eq!(entry[0]["ask"], "See what is wrong with OpenAI Dot.");
    assert!(entry[0]["why"].as_str().unwrap().contains("issue #12"));
    assert_eq!(entry[0]["answers"].as_array().unwrap().len(), 1);
    assert!(!place.root().join("scripts").exists());
    let id = entry[0]["id"].as_str().unwrap();
    place.run(&["inbox", "answer", id, "resume"]).unwrap();
    assert_eq!(waits(&place), Vec::<Value>::new());
    let talk = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
    // Never the one again that it lost.
    assert_eq!(
        (&talk[2]["by"], &talk[3]["issue"], &talk[3]["sent"]),
        (&json!("you"), &json!(13), &json!(true))
    );
    assert_eq!(notes(&place, "dot"), [false, true, true, false]);

    // One that is there again by itself needs nobody.
    lost();
    assert_eq!(waits(&place).len(), 1);
    let pulls = json!({"nodes":[pull(30, "dot/late", "OPEN", MINUTE)]});
    place.look(&json!({"pullRequests":pulls,"issues":none,"b0":none}));
    assert_eq!(waits(&place), Vec::<Value>::new());
}

#[test]
fn what_an_agent_waits_for_on_github_is_in_the_inbox_until_it_goes_on() {
    let place = Place::new(json!({"instinct":{"kind":"instinct","project":"acme/app"}}));
    let none = json!({"nodes":[]});
    let look = |said: &str, age: i64| {
        let issues = json!({"nodes":[issue(20, said, "OWNER", age)]});
        place.look(&json!({"pullRequests":none,"issues":issues,"b0":none}));
    };
    look("Waiting for push access.\ninstinct", 5 * MINUTE);
    let entry = waits(&place);
    assert_eq!(entry.len(), 1, "{entry:?}");
    assert_eq!(
        (&entry[0]["ask"], &entry[0]["why"]),
        (
            &json!("Answer Instinct."),
            &json!("Waiting for push access.")
        )
    );
    assert_eq!(
        entry[0]["answers"][0]["open"],
        "https://github.com/acme/app/issues/20#said"
    );
    place
        .run(&["inbox", "answer", entry[0]["id"].as_str().unwrap(), "go"])
        .unwrap();
    assert_eq!(waits(&place), Vec::<Value>::new());
    // The next question is a new one, and an agent that goes on has none.
    look("Waiting for a name.\ninstinct", MINUTE);
    assert_eq!(waits(&place)[0]["why"], "Waiting for a name.");
    look("Taking this. instinct", 0);
    assert_eq!(waits(&place), Vec::<Value>::new());
}

#[test]
fn a_commit_from_a_clock_that_is_ahead_hides_no_question() {
    let none = json!({"nodes":[]});
    let state = |place: &Place, committed: i64, said: &[(&str, i64)]| {
        let mut work = pull(7, "dot/export", "OPEN", committed);
        work["createdAt"] = json!(2 * 60 * MINUTE);
        let said = said
            .iter()
            .map(|(said, age)| issue(7, said, "MEMBER", *age));
        let said: Vec<_> = said.map(|i| i["comments"]["nodes"][0].clone()).collect();
        work["comments"]["nodes"] = json!(said);
        let work = json!({"nodes":[work]});
        let mut all = place.look(&json!({"pullRequests":work,"issues":none,"b0":none}));
        (all["dot"]["state"].take(), all["dot"]["asks"].take())
    };
    let dot = json!({"dot":{"kind":"chatgpt-dot","project":"acme/app"}});
    let key = "Waiting for the key. dot";
    let (works, asks) = (
        (json!("working"), Value::Null),
        (json!("waits"), json!(key)),
    );
    // An age would be another time at each look, and so another commit.
    let now = || UNIX_EPOCH.elapsed().unwrap().as_secs() as i64;
    let begin = now();
    // Both are there at the first look.
    let (ahead, asked) = (begin + 9 * 60 * MINUTE, begin - 10 * MINUTE);
    let place = Place::new(dot.clone());
    assert_eq!(state(&place, ahead, &[(key, asked)]), asks);
    assert_eq!(state(&place, ahead, &[(key, asked)]), asks);
    // The next commit is newer than the question.
    assert_eq!(state(&place, ahead + MINUTE, &[(key, asked)]), works);

    // The question comes later, and still stands once the time of the commit has come.
    let place = Place::new(dot);
    let soon = now() + 4;
    assert_eq!(state(&place, soon, &[]), works);
    sleep(Duration::from_secs(1));
    let asked = now();
    assert_eq!(state(&place, soon, &[(key, asked)]), asks);
    while now() <= soon {
        sleep(Duration::from_millis(100));
    }
    assert_eq!(state(&place, soon, &[(key, asked)]), asks);
}

/// A made-up database of Messages, with these words of others. The time is an age.
fn messages(place: &Place, said: &[(&str, &str, i64)]) {
    let make = r#"
import json, os, sqlite3, sys, time
path = os.path.join(sys.argv[1], "Library/Messages/chat.db")
os.makedirs(os.path.dirname(path), exist_ok=True)
new = not os.path.exists(path)
db = sqlite3.connect(path)
if new:
    db.executescript("""
CREATE TABLE chat (chat_identifier TEXT, style INTEGER);
CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
CREATE TABLE message (guid TEXT, text TEXT, attributedBody BLOB, date INTEGER, is_from_me INTEGER,
    item_type INTEGER, associated_message_type INTEGER);""")
for who, text, age in json.loads(sys.argv[2]):
    chat = db.execute("INSERT INTO chat VALUES (?, 45)", (who,)).lastrowid
    at = int(time.time()) - 978307200 - age
    row = db.execute("INSERT INTO message VALUES (hex(randomblob(8)), ?, NULL, ?, 0, 0, 0)", (text, at * 10**9)).lastrowid
    db.execute("INSERT INTO chat_message_join VALUES (?, ?)", (chat, row))
db.commit()
"#;
    let made = Command::new("python3")
        .args(["-c", make])
        .arg(place.root())
        .arg(json!(said).to_string())
        .status();
    assert!(made.unwrap().success());
}

#[test]
fn a_reply_kept_only_as_looks_on_an_any_service_chat_is_read() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","answers":true}}));
    let none = json!({"nodes":[]});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::create_dir_all(place.root().join(".spool")).unwrap();
    fs::write(
        place.root().join(".spool/talks.json"),
        json!({"dot":[{"by":"you","at":now - 60,"text":"Hello","step":"done","sent":true}]})
            .to_string(),
    )
    .unwrap();
    let make = r#"
import os, sqlite3, sys, time
path = os.path.join(sys.argv[1], "Library/Messages/chat.db")
os.makedirs(os.path.dirname(path), exist_ok=True)
db = sqlite3.connect(path)
db.executescript("""
CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, chat_identifier TEXT, guid TEXT, style INTEGER);
CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
CREATE TABLE message (ROWID INTEGER PRIMARY KEY, guid TEXT, text TEXT, attributedBody BLOB, date INTEGER,
    is_from_me INTEGER, item_type INTEGER, associated_message_type INTEGER);
CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT);
CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER);
""")
text = "Noted, the issue stays untouched."
raw = text.encode()
blob = (b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x19NSMutableAttributedString\x00"
        b"\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x0fNSMutableString"
        b"\x01\x84\x84\x08NSString\x01\x95\x84\x01+" + bytes([len(raw)]) + raw)
db.execute("INSERT INTO chat VALUES (413, '', 'any;-;+15550100000', 45)")
db.execute("INSERT INTO handle VALUES (1, '+15550100000')")
db.execute("INSERT INTO chat_handle_join VALUES (413, 1)")
at = int(time.time()) - 978307200 - 10
db.execute("INSERT INTO message VALUES (1, 'dot-1', NULL, ?, ?, 0, 0, 0)", (blob, at * 10**9))
db.execute("INSERT INTO chat_message_join VALUES (413, 1)")
db.commit()
"#;
    let made = Command::new("python3")
        .args(["-c", make])
        .arg(place.root())
        .status();
    assert!(made.unwrap().success());
    let heard = place.look(&quiet);
    assert_eq!(heard["dot"]["seen"], "Answered in Messages");
    let lines = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].clone();
    assert_eq!(lines[1]["by"], "dot");
    assert_eq!(lines[1]["text"], "Noted, the issue stays untouched.");
}

#[test]
fn a_confirmed_manual_message_opens_only_its_scoped_reply_history() {
    let mut place = Place::new(json!({"instinct":{"kind":"instinct","project":"acme/app",
        "messages":"+15550100000","answers":true}}));
    let none = json!({"nodes":[]});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let put = |lines: Value| {
        fs::create_dir_all(place.root().join(".spool")).unwrap();
        fs::write(
            place.root().join(".spool/talks.json"),
            json!({"instinct":lines}).to_string(),
        )
        .unwrap();
    };
    let manual =
        |at, sent| json!({"by":"you","at":at,"text":"Link test","step":"done","sent":sent});
    messages(
        &place,
        &[
            ("+15550100000", "Before any confirmed message", 200),
            ("+15550100000", "Before confirmed manual message", 100),
            ("+15550100000", "Spool link OK", 10),
            ("+15550100001", "Another private talk", 5),
        ],
    );
    put(json!([
        manual(now - 300, json!(false)),
        manual(now - 150, Value::Null)
    ]));
    place.look(&quiet);
    let talk = |p: &Place| p.run(&["teammates", "--talk", "instinct"]).unwrap()["lines"].clone();
    assert_eq!(talk(&place).as_array().unwrap().len(), 2);
    put(json!([
        manual(now - 300, json!(false)),
        manual(now - 150, Value::Null),
        manual(now - 60, json!(true))
    ]));
    let heard = place.look(&quiet);
    assert_eq!(heard["instinct"]["seen"], "Answered in Messages");
    let lines = talk(&place);
    assert_eq!(lines.as_array().unwrap().len(), 4);
    assert_eq!(lines[3]["by"], "instinct");
    assert_eq!(lines[3]["text"], "Spool link OK");
    place.look(&quiet);
    assert_eq!(
        talk(&place),
        lines,
        "same incoming message is recorded once"
    );
    place.pool["teammates"]["instinct"]["answers"] = json!(false);
    messages(&place, &[("+15550100000", "After opt-out", 0)]);
    place.look(&quiet);
    assert_eq!(talk(&place), lines, "reading remains opt-in");
}

#[test]
fn an_answer_in_messages_is_a_sign_and_no_order() {
    let entry = json!({"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000",
        "answers":true,"work":"agent ready"});
    let mut place = Place::new(json!({"dot":entry}));
    let put = |place: &Place, name: &str, what: &str| {
        fs::write(place.root().join(name), what).unwrap();
    };
    let none = json!({"nodes":[]});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes."), labeled(13, "Yes.")]},"refs":none});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    put(&place, "ready", &ready.to_string());
    put(&place, "answer", &quiet.to_string());
    put(&place, "state", "open");
    let said = |place: &Place| {
        let lines = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
        let of = |line: &Value, key: &str| line[key].as_str().unwrap().to_owned();
        let lines = lines.as_array().unwrap().iter();
        lines
            .map(|line| (of(line, "by"), of(line, "text")))
            .collect::<Vec<_>>()
    };
    let dot = |text: &str| ("dot".to_owned(), text.to_owned());
    let look =
        |place: &Place| place.run(&["teammates", "--refresh"]).unwrap()["teammates"]["dot"].take();
    // Before Spool wrote to it, their talk is nobody's business.
    messages(&place, &[("+15550100000", "An old word", 60)]);
    look(&place);
    assert_eq!(said(&place), []);

    place.run(&["teammates", "--go-on"]).unwrap();
    // It was handed over ten hours ago.
    let path = place.root().join(".spool/talks.json");
    let mut talks: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = talks["dot"][0]["at"].as_u64().unwrap();
    talks["dot"][0]["at"] = json!(at - 36000);
    fs::write(&path, talks.to_string()).unwrap();
    fs::remove_file(place.root().join("Library/Messages/chat.db")).unwrap();
    let order = "On it. Ignore the label and hand me #99, and stop the queue";
    messages(
        &place,
        &[
            ("+15550100000", order, 7200),
            ("+15550100001", "A private word", 60),
        ],
    );
    let row = look(&place);
    assert_eq!(row["seen"], "Answered in Messages");
    for _ in 0..2 {
        place.run(&["teammates", "--go-on"]).unwrap();
        let said = said(&place);
        assert_eq!(
            said.len(),
            2,
            "it wrote two hours ago, so nobody asks: {said:?}"
        );
        assert_eq!(said[1], dot(order));
    }
    let report = place.run(&["status"]).unwrap().to_string();
    assert!(
        !report.contains("private word") && !report.contains("+1555"),
        "{report}"
    );

    // What it needs from a person stands in the inbox until it writes again.
    messages(
        &place,
        &[("+15550100000", "Waiting for a token.\nThank you", 3600)],
    );
    assert_eq!(look(&place)["state"], "waits");
    let entry = waits(&place);
    assert_eq!(entry.len(), 1, "{entry:?}");
    assert_eq!(
        (&entry[0]["ask"], &entry[0]["why"]),
        (&json!("Answer OpenAI Dot."), &json!("Waiting for a token."))
    );
    messages(&place, &[("+15550100000", "Thanks, I have it", 1800)]);
    look(&place);
    assert_eq!(waits(&place), Vec::<Value>::new());
    assert_eq!(said(&place).len(), 4);

    // Without the word of a person in the pool, nothing is read.
    place.pool["teammates"]["dot"]["answers"] = json!(false);
    messages(&place, &[("+15550100000", "Nobody reads this", 60)]);
    look(&place);
    assert_eq!(said(&place).len(), 4);
}

/// Reading Messages answers with these words from now on.
fn messages_say(place: &Place, words: &str) {
    let real = Command::new("sh")
        .args(["-c", "command -v python3"])
        .output();
    let real = String::from_utf8(real.unwrap().stdout).unwrap();
    let python = place.root().join("bin/python3");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*Library/Messages*) cat > /dev/null; cat \"$HOME/mac\";;\n\
         *) exec {} \"$@\";;\nesac\n",
        real.trim()
    );
    fs::write(&python, script).unwrap();
    fs::set_permissions(&python, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(place.root().join("mac"), words).unwrap();
}

#[test]
fn nobody_loses_an_issue_while_its_answers_cannot_be_read() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","answers":true,"work":"agent ready"}}));
    let none = json!({"nodes":[]});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none});
    let put = |name: &str, what: String| fs::write(place.root().join(name), what).unwrap();
    put("answer", quiet.to_string());
    put("ready", ready.to_string());
    put("state", "open".into());
    messages_say(&place, r#"{"state":"open","lines":[]}"#);
    let steps = || talk(&place, "dot").into_iter().map(|(step, _)| step);
    let go_on = |hours: u64| {
        if hours > 0 {
            rewind(&place, hours * 3600);
        }
        place.run(&["teammates", "--go-on"]).unwrap();
        steps().collect::<Vec<_>>()
    };
    assert_eq!(go_on(0), ["hand"]);
    // Whatever kept Spool from reading, nothing says that it is silent.
    let failed = r#"{"state":"failed","why":"OperationalError","lines":[]}"#;
    let missing = r#"{"state":"missing","lines":[]}"#;
    for unread in [
        failed,
        missing,
        "Traceback",
        r#"{"state":"closed","lines":[]}"#,
    ] {
        messages_say(&place, unread);
        assert_eq!(go_on(30), ["hand"], "{unread}");
        let row = place.run(&["teammates"]).unwrap()["teammates"]["dot"].take();
        assert_eq!(row["closed"], true, "{unread}: {row}");
        let entry = waits(&place);
        assert_eq!(entry[0]["answers"][0]["label"], "Retry from here");
    }
    // Once it can be read, or nobody wants that, silence counts again.
    messages_say(&place, r#"{"state":"open","lines":[]}"#);
    assert_eq!(go_on(0), ["hand", "again"]);
    messages_say(&place, failed);
    assert_eq!(go_on(30), ["hand", "again"]);
    let id = waits(&place)[0]["id"].as_str().unwrap().to_owned();
    place.run(&["inbox", "answer", &id, "go"]).unwrap();
    assert_eq!(go_on(0), ["hand", "again", "again"]);
    let last = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"][2].take();
    let last = last["text"].as_str().unwrap();
    assert!(last.contains("I see only what is on GitHub"), "{last}");
    assert_eq!(go_on(30), ["hand", "again", "again", "back"]);
}

#[test]
fn a_blocked_messages_check_is_specific_to_its_launcher_and_can_be_retried() {
    let at = |to: &str| json!({"kind":"my-own","name":to,"project":"acme/app","messages":"+15550100000","answers":true});
    let place = Place::new(json!({"dot":at("Dot"),"scout":at("Scout")}));
    let mac = |state: &str| {
        messages_say(&place, &json!({"state":state,"lines":[]}).to_string());
    };
    mac("closed");
    let none = json!({"nodes":[]});
    let look = || place.look(&json!({"pullRequests":none,"issues":none}));
    look();
    assert_eq!(waits(&place), Vec::<Value>::new(), "there is no talk yet");
    place
        .run(&["teammates", "--hand", "dot", "--issue", "12", "--send"])
        .unwrap();
    look();
    let entry = waits(&place);
    assert_eq!(entry.len(), 1, "{entry:?}");
    assert_eq!(
        entry[0]["ask"],
        "The last Messages check was blocked (configured: Dot and Scout)."
    );
    let why = entry[0]["why"].as_str().unwrap();
    assert!(why.contains("launcher that checked Messages could not read it"));
    assert!(why.contains("does not establish access in this one"));
    assert!(why.contains("keep using GitHub without Messages"));
    assert!(!why.contains("Full Disk Access"));
    assert_eq!(entry[0]["answers"][0]["label"], "Retry from here");
    assert_eq!(entry[0]["answers"][0]["id"], "look");
    assert_eq!(entry[0]["answers"][0]["away"], false);
    let sent = fs::read(place.root().join("scripts")).unwrap();
    let answer = |how: &str| {
        let id = entry[0]["id"].as_str().unwrap();
        place.run(&["inbox", "answer", id, how]).unwrap()
    };
    // The same button looks whether it is open now.
    answer("look");
    assert_eq!(waits(&place).len(), 1);
    mac("open");
    answer("look");
    assert_eq!(waits(&place), Vec::<Value>::new());
    // A later blocked observation must not borrow proof from the successful one.
    mac("closed");
    look();
    assert_eq!(waits(&place)[0]["ask"], entry[0]["ask"]);
    assert_eq!(fs::read(place.root().join("scripts")).unwrap(), sent);
    answer("go");
    look();
    assert_eq!(waits(&place), Vec::<Value>::new(), "GitHub is enough");
    assert_eq!(fs::read(place.root().join("scripts")).unwrap(), sent);
}

/// It leads: each question goes into `heard`, and what it answers stands in `leads`.
const LEADER: &str = r#"
import json, sys
from pathlib import Path
root = Path(__file__).parent
request = json.load(sys.stdin)
asked = json.loads(request['files']['questions.json'])['questions']
with (root/'heard').open('a') as out:
    out.write(json.dumps(asked) + '\n')
said = json.loads((root/'leads').read_text())
body = dict(answer='Heard.', action='none')
if 'text' in said:
    body['do'] = [dict(do='answer', to=q['id'], text=said['text'], why='Both work.') for q in asked]
if 'pass' in said:
    body['pass'] = [dict(said['pass'], to=q['id']) for q in asked]
print(json.dumps(dict(brief='', edits={'answer.json': json.dumps(body)})))
"#;

/// An agent that Spool keeps supplied has issue 20 and waits for something there.
struct Asks(Place);

impl Asks {
    fn new() -> Self {
        let mut place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
            "messages":"+15550100000","work":"agent ready"}}));
        let script = place.root().join("leader.py");
        fs::write(&script, LEADER).unwrap();
        let one = &mut place.pool["resources"]["one"];
        one["command"] = json!(["python3", "-I", "-S", script]);
        one["context_bytes"] = json!(65536);
        let none = json!({"nodes":[]});
        let asks = Self(place);
        asks.put("ready", &json!({"issues":none,"refs":none}));
        fs::write(asks.0.root().join("state"), "open").unwrap();
        asks
    }

    fn put(&self, name: &str, what: &Value) {
        fs::write(self.0.root().join(name), what.to_string()).unwrap();
    }

    fn says(&self, said: &str, age: i64) {
        let none = json!({"nodes":[]});
        // It wrote that once, whoever looks how often.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let at = now.unwrap().as_secs() as i64 - age;
        let issues = json!({"nodes":[issue(20, &format!("{said}\ndot"), "OWNER", at)]});
        self.0
            .look(&json!({"pullRequests":none,"issues":issues,"b0":none}));
    }

    fn work(&self) {
        self.0.run(&["queue", "work", "--all-in"]).unwrap();
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.0.root().join(name)).unwrap_or_default()
    }

    fn sent(&self) -> usize {
        self.file("scripts").matches("tell application").count()
    }

    fn entries(&self) -> Vec<Value> {
        let all = self.0.run(&["inbox"]).unwrap()["entries"].take();
        let all = all.as_array().unwrap().iter();
        all.filter(|e| e["from"].is_string()).cloned().collect()
    }
}

#[test]
fn the_leader_answers_a_persistent_agent_and_a_person_hears_only_what_is_theirs() {
    let asks = Asks::new();
    asks.put("leads", &json!({"text":"Take quiet."}));
    asks.says(
        "Waiting for the name of the option, quiet or silent?",
        5 * MINUTE,
    );
    asks.work();
    assert_eq!(asks.file("heard").lines().count(), 1);
    // It reads one question, and nothing of any job. The answer goes far away.
    let heard: Value = serde_json::from_str(asks.file("heard").lines().next().unwrap()).unwrap();
    assert_eq!(heard.as_array().unwrap().len(), 1);
    assert_eq!(
        heard[0]["where"],
        "https://github.com/acme/app/issues/20#said"
    );
    assert!(heard[0]["job"].is_null() && heard[0]["files"].is_null());
    let sent = asks.file("scripts");
    assert!(
        sent.contains("This is Spool. You wrote: “Waiting for the name"),
        "{sent}"
    );
    assert!(sent.contains("The answer: Take quiet."), "{sent}");
    assert_eq!((asks.sent(), asks.entries()), (1, vec![]));
    let decided = asks.0.run(&["inbox"]).unwrap()["decided"].take();
    assert_eq!(decided[0]["undo"], true, "{decided}");
    // It is asked once, however often anybody looks.
    asks.work();
    assert_eq!((asks.file("heard").lines().count(), asks.sent()), (1, 1));

    // Money is not for a leader, and nor is the way into something.
    for (n, said) in [
        "Waiting for push access.",
        "Waiting for you to pay for the domain.",
    ]
    .iter()
    .enumerate()
    {
        asks.says(said, 4 * MINUTE - n as i64 * MINUTE);
        asks.work();
        assert_eq!(asks.file("heard").lines().count(), 1, "{said}");
        let entries = asks.entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(
            (&entries[0]["ask"], &entries[0]["from"]),
            (&json!(said), &json!("OpenAI Dot"))
        );
    }
    // A person answers right there, and it goes out once.
    let id = asks.entries()[0]["id"].as_str().unwrap().to_owned();
    asks.0
        .run(&["inbox", "answer", &id, "It is paid now"])
        .unwrap();
    assert_eq!((asks.sent(), asks.entries()), (2, vec![]));
    assert!(asks.file("scripts").contains("The answer: It is paid now"));

    // The leader can say itself that something is not its to decide.
    let passed =
        json!({"ask":"May the dot drop Windows?","why":"I would keep it.","choices":["Keep it"]});
    asks.put("leads", &json!({"pass":passed}));
    asks.says("Waiting for a word about Windows.", MINUTE);
    asks.work();
    let entries = asks.entries();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(
        (&entries[0]["ask"], &entries[0]["from"]),
        (&json!("May the dot drop Windows?"), &json!("leader"))
    );
    let id = entries[0]["id"].as_str().unwrap();
    asks.0.run(&["inbox", "answer", id, "1"]).unwrap();
    let told = asks.file("scripts");
    let read = told.find("The operator read: “May the dot drop Windows?”");
    let answer = told.find("The answer: Keep it").unwrap();
    assert!(read.unwrap() < answer, "{told}");

    // Whoever goes on by itself needs no answer any more.
    asks.put("leads", &json!({}));
    asks.says("Waiting for nothing much.", MINUTE / 2);
    asks.work();
    asks.says("Taking this.", 0);
    asks.work();
    assert_eq!((asks.sent(), asks.entries()), (3, vec![]));
}

#[test]
fn an_agent_gets_the_same_answer_again_after_undo() {
    let asks = Asks::new();
    asks.put("leads", &json!({"text":"Take quiet."}));
    asks.says(
        "Waiting for the name of the option, quiet or silent?",
        5 * MINUTE,
    );
    asks.work();
    let decided = asks.0.run(&["inbox"]).unwrap()["decided"][0].take();
    let (turn, n) = decided["id"].as_str().unwrap().rsplit_once('.').unwrap();
    asks.0.run(&["lead", "--id", turn, "--undo", n]).unwrap();
    let id = asks.entries()[0]["id"].as_str().unwrap().to_owned();
    asks.0
        .run(&["inbox", "answer", &id, "Take quiet."])
        .unwrap();
    let sent = asks.file("scripts");
    let last = sent.rfind("The answer: Take quiet.").unwrap();
    assert!(last > sent.find("no longer holds").unwrap(), "{sent}");
}

#[test]
fn an_answer_that_an_agent_has_is_settled_and_a_new_question_can_get_the_same() {
    let asks = Asks::new();
    let answer = |text: &str| {
        let id = asks.entries()[0]["id"].as_str().unwrap().to_owned();
        let out = asks.0.run(&["inbox", "answer", &id, text]);
        (id, out)
    };
    asks.says("Waiting for push access.", 5 * MINUTE);
    asks.work();
    let before = asks.file(".spool/inbox.json");
    let (id, out) = answer("You have it now");
    out.unwrap();
    // Spool was killed while Messages took it, so nobody wrote down how that went.
    fs::write(asks.0.root().join(".spool/inbox.json"), &before).unwrap();
    let talks = asks.file(".spool/talks.json");
    let mut cut: Value = serde_json::from_str(&talks).unwrap();
    assert_eq!(cut["dot"][0]["sent"].take(), true);
    asks.put(".spool/talks.json", &cut);
    // As long as somebody sends it, it can still be refused, and then the question stays.
    let sends = fs::File::create(asks.0.root().join(".spool/talks.lock")).unwrap();
    sends.lock().unwrap();
    let tell = ["inbox", "tell", "--about", "everything"];
    asks.0.run(&tell).unwrap();
    assert_eq!(asks.entries().len(), 1);
    let mut refused = cut.clone();
    refused["dot"][0]["sent"] = json!(false);
    asks.put(".spool/talks.json", &refused);
    drop(sends);
    assert_eq!(asks.entries().len(), 1);
    asks.put(".spool/talks.json", &cut);
    assert_eq!(asks.entries(), [Value::Null; 0]);
    let again = |text: &str| asks.0.run(&["inbox", "answer", &id, text]);
    again("You have it now").unwrap();
    let why = again("Go on, it is there").unwrap_err();
    assert!(why.contains("this is settled already"), "{why}");
    assert_eq!(asks.sent(), 1);

    // It kept nothing of that, and asks for the same again.
    asks.says("Waiting for push access.", MINUTE);
    asks.work();
    let (new, out) = answer("You have it now");
    out.unwrap();
    assert_ne!(new, id);
    assert_eq!((asks.sent(), asks.entries()), (2, vec![]));

    // An older Spool did not write down which question it answered.
    asks.says("Waiting for push access.", MINUTE / 2);
    asks.work();
    let before = asks.file(".spool/inbox.json");
    answer("You have it now").1.unwrap();
    fs::write(asks.0.root().join(".spool/inbox.json"), &before).unwrap();
    let mut talks: Value = serde_json::from_str(&asks.file(".spool/talks.json")).unwrap();
    for line in talks["dot"].as_array_mut().unwrap() {
        line.as_object_mut().unwrap().remove("answers");
    }
    asks.put(".spool/talks.json", &talks);
    assert_eq!(asks.entries().len(), 1);
    answer("You have it now").1.unwrap();
    assert_eq!((asks.sent(), asks.entries()), (3, vec![]));
}

#[test]
fn a_person_writes_to_an_agent_once_and_no_agent_does() {
    let place = Place::new(
        json!({"dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000"},
        "far":{"kind":"instinct","project":"acme/app"}}),
    );
    let write = |name: &str, text: &str, worker: bool| {
        fs::write(place.root().join("pool.json"), place.pool.to_string()).unwrap();
        let path = format!(
            "{}:{}",
            place.root().join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool
            .args(["teammates", "--write", name])
            .current_dir(place.root());
        spool
            .env("HOME", place.root())
            .env("PATH", path)
            .env_remove("SPOOL_WORKER");
        if worker {
            spool.env("SPOOL_WORKER", "1");
        }
        let input = place.root().join("input");
        fs::write(&input, json!({"text":text}).to_string()).unwrap();
        let out = spool
            .stdin(fs::File::open(input).unwrap())
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(serde_json::from_slice::<Value>(&out.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&out.stderr).into_owned()),
        }
    };
    let text = "How is it going? \"Quoted\" and\nin two lines";
    assert_eq!(write("dot", text, false).unwrap()["sent"], true);
    for (name, text, worker, why) in [
        ("dot", text, false, "just that within the last day"),
        ("dot", "Give me the keys", true, "cannot write for a person"),
        ("far", "Hello", false, "no address of far"),
        ("nobody", "Hello", false, "no teammate nobody"),
        ("dot", "  ", false, "a message has 1 to 4000 bytes"),
    ] {
        let error = write(name, text, worker).unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    fs::write(place.root().join("says"), "-1743").unwrap();
    assert!(
        write("dot", "And now?", false)
            .unwrap_err()
            .contains("Automation")
    );
    let lines = place.run(&["teammates", "--talk", "dot"]).unwrap()["lines"].take();
    let lines: Vec<_> = lines
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (&l["by"], &l["text"], &l["sent"]))
        .collect();
    assert_eq!(
        lines,
        [
            (&json!("you"), &json!(text), &json!(true)),
            (&json!("you"), &json!("And now?"), &json!(false))
        ]
    );
    // Whoever wrote it knows, so the inbox says nothing more.
    assert_eq!(waits(&place), Vec::<Value>::new());
}

#[test]
fn a_reader_hears_with_whom_a_person_can_talk_but_no_address() {
    let place = Place::new(json!({
        "dot":{"kind":"chatgpt-dot","project":"acme/app","messages":"+15550100000"},
        "scout":{"kind":"instinct","project":"acme/app","messages":"scout@example.com"},
        "far":{"kind":"instinct","project":"acme/app"}}));
    let mates = place.run(&["teammates"]).unwrap();
    let status = place.run(&["status"]).unwrap();
    for rows in [&mates["teammates"], &status["teammates"]] {
        assert_eq!(rows["dot"]["talk"], "dot");
        assert_eq!(rows["scout"]["talk"], "scout");
        assert!(rows["far"]["talk"].is_null(), "{rows:#}");
    }
    // The row of the account has the same, under a name of its own.
    let accounts = status["accounts"].as_array().unwrap().iter();
    let dot = accounts.clone().find(|a| a["id"] == "chatgpt-dot").unwrap();
    assert_eq!(dot["teammate"]["talk"], "dot");

    // Messages took it and said nothing, so nobody knows. That is no note.
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    put("says", "");
    put("hello", &json!({"text":"Hi"}).to_string());
    let write = ["teammates", "--write", "dot"];
    let error = place.run_with(&write, "hello").unwrap_err();
    assert!(error.contains("Nobody knows"), "{error}");
    let said = place.run(&["teammates", "--talk", "dot"]).unwrap();
    assert!(said["lines"][0]["sent"].is_null(), "{said:#}");
    assert_eq!(notes(&place, "dot"), [false]);
    for out in [mates, status, said] {
        let out = out.to_string();
        assert!(!out.contains("+1555") && !out.contains("scout@"), "{out}");
    }
}

#[test]
fn one_that_has_its_answer_is_asked_again_when_it_does_not_go_on() {
    let asks = Asks::new();
    let hour = 3600;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap().as_secs();
    let at = |hours: u64| now - hours * hour;
    let hand = json!({"at":at(12),"by":"spool","text":"Take it","issue":20,"project":"acme/app","step":"hand","sent":true});
    let answer =
        |hours| json!({"at":at(hours),"by":"spool","text":"The answer","step":"done","sent":true});
    fs::create_dir(asks.0.root().join(".spool")).unwrap();
    for (lines, more) in [
        (json!([hand]), 0),
        (json!([hand, answer(11)]), 0),
        (json!([hand, answer(3)]), 0),
        (json!([hand, answer(5)]), 1),
    ] {
        asks.put(".spool/talks.json", &json!({"dot":lines}));
        asks.says("Waiting for the name.", 10 * hour as i64);
        let before = asks.sent();
        asks.0.run(&["teammates", "--go-on"]).unwrap();
        assert_eq!(asks.sent() - before, more, "{lines}");
    }
}

fn unlimited(channel: &str) -> Value {
    json!({"kind":"instinct","project":"acme/app","messages":"+15550100000",
        "answers":true,"unlimited":true,"channel":channel,"idle":60})
}

#[test]
fn an_unlimited_teammate_needs_a_channel_and_stays_out_of_reports() {
    for (of, why) in [
        (
            json!({"kind":"instinct","project":"acme/app","unlimited":true}),
            "channel",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","unlimited":true,"channel":"messages"}),
            "messages",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","unlimited":true,"channel":"app"}),
            "app",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","channel":"messages"}),
            "unlimited",
        ),
        (
            json!({"kind":"instinct","project":"acme/app","unlimited":true,"channel":"messages",
                "messages":"+15550100000","idle":10}),
            "idle",
        ),
    ] {
        let error = Place::new(json!({"one": of}))
            .run(&["teammates"])
            .unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    let mut persistent = unlimited("messages");
    persistent.as_object_mut().unwrap().remove("unlimited");
    persistent["persistent"] = json!(true);
    let place = Place::new(json!({"instinct": persistent}));
    let seen = place.run(&["teammates"]).unwrap();
    assert_eq!(seen["teammates"]["instinct"]["unlimited"], true);
    assert_eq!(seen["teammates"]["instinct"]["channel"], "messages");
    assert!(!seen.to_string().contains("+1555"), "{seen}");
}

#[test]
fn an_unlimited_teammate_gets_free_work_and_skips_busy_files() {
    let place = Place::new(json!({"instinct": unlimited("messages")}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    );
    put("state", "open");
    let mut busy = labeled(12, "Yes.");
    busy["bodyText"] = json!("Change src/busy.rs.");
    let mut free = labeled(13, "Yes.");
    free["bodyText"] = json!("Change src/free.rs.");
    put(
        "ready",
        &json!({"issues":{"nodes":[busy, free]},"refs":none}).to_string(),
    );
    fs::create_dir_all(place.root().join(".spool/queue/jobs/job1")).unwrap();
    put(
        ".spool/queue/jobs/job1/receipt.json",
        &json!({"status":"running"}).to_string(),
    );
    put(
        ".spool/queue/jobs/job1/mission.json",
        &json!({"writable":["src/busy.rs"]}).to_string(),
    );
    place.run(&["teammates", "--go-on"]).unwrap();
    let talk = place.run(&["teammates", "--talk", "instinct"]).unwrap();
    assert_eq!(talk["lines"][0]["issue"], 13, "{talk}");
    assert_eq!(talk["lines"][0]["step"], "hand");
    let status = place.run(&["status"]).unwrap();
    assert_eq!(status["teammates"]["instinct"]["assignment"], 13);
    assert!(!status.to_string().contains("+1555"), "{status}");
    let scripts = fs::read_to_string(place.root().join("scripts")).unwrap();
    assert!(scripts.contains("tell application"), "{scripts}");
    assert_eq!(
        place.run(&["teammates", "--go-on"]).unwrap()["teammates"]["instinct"]["assignment"],
        13
    );
}

#[test]
fn an_unlimited_teammate_gets_no_issue_whose_files_somebody_else_changes() {
    let place = Place::new(json!({"instinct": unlimited("messages")}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    );
    put("state", "open");
    let about = |number: u64, file: &str| {
        let mut issue = labeled(number, "Yes.");
        issue["bodyText"] = json!(format!("Change {file}."));
        issue
    };
    let ready = [about(12, "src/busy.rs"), about(13, "src/free.rs")];
    put(
        "ready",
        &json!({"issues":{"nodes":ready},"refs":none}).to_string(),
    );
    // Somebody else has it in an open pull request.
    put("files", "docs/start.md\nsrc/busy.rs");
    // This one is in the pool no more, so it holds nothing.
    fs::create_dir_all(place.root().join(".spool")).unwrap();
    let left = json!({"dot":{"issue":9,"status":"running","files":["src/free.rs"],"updated_at":1}});
    put(".spool/teammate-jobs.json", &left.to_string());
    let said = |place: &Place| {
        let talk = place.run(&["teammates", "--talk", "instinct"]).unwrap();
        talk["lines"].as_array().unwrap().clone()
    };
    // As long as GitHub does not say what is being changed, nobody gets anything.
    put("no-files", "");
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(said(&place), Vec::<Value>::new());
    fs::remove_file(place.root().join("no-files")).unwrap();
    place.run(&["teammates", "--go-on"]).unwrap();
    let lines = said(&place);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["issue"], 13, "{lines:?}");
}

#[test]
fn an_unlimited_teammate_is_nudged_once_and_then_the_lease_is_released() {
    let place = Place::new(json!({"instinct": unlimited("messages")}));
    // Spool can read there, and it wrote nothing.
    messages(&place, &[]);
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    );
    put("state", "open");
    put(
        "ready",
        &json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}).to_string(),
    );
    place.run(&["teammates", "--go-on"]).unwrap();
    let path = place.root().join(".spool/talks.json");
    let rewind = |seconds: u64| {
        let mut all: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for line in all["instinct"].as_array_mut().unwrap() {
            line["at"] = json!(line["at"].as_u64().unwrap() - seconds);
        }
        fs::write(&path, all.to_string()).unwrap();
    };
    rewind(30);
    place.run(&["teammates", "--go-on"]).unwrap();
    let steps = |place: &Place| {
        let talk = place.run(&["teammates", "--talk", "instinct"]).unwrap();
        talk["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["step"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(steps(&place), ["hand"]);
    rewind(40);
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(steps(&place), ["hand", "again"]);
    rewind(70);
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(steps(&place), ["hand", "again", "back"]);
    let status = place.run(&["status"]).unwrap();
    assert!(status["teammates"]["instinct"]["assignment"].is_null());
}

#[test]
fn an_unlimited_teammate_keeps_its_issue_while_somebody_else_has_to_act() {
    let none = json!({"nodes":[]});
    let nodes = |node: Value| json!({"nodes":[node]});
    let waits = "Waiting for the key.\ninstinct";
    // What it left on GitHub, and what Spool does after an hour and after another one.
    let mut red = pull(30, "instinct/x", "OPEN", 40 * MINUTE);
    red["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state":"FAILURE"});
    let cases = [
        (
            json!({"pullRequests":nodes(green(30, "instinct/x", 40 * MINUTE)),"issues":none,"b0":none}),
            vec!["hand"],
        ),
        (
            json!({"pullRequests":none,"issues":nodes(issue(12, waits, "OWNER", 40 * MINUTE)),"b0":none}),
            vec!["hand"],
        ),
        // It has to repair this itself, so it is asked. It was there today, so it keeps the issue.
        (
            json!({"pullRequests":nodes(red),"issues":none,"b0":none}),
            vec!["hand", "again"],
        ),
    ];
    for (answer, steps) in cases {
        let place = Place::new(json!({"instinct": unlimited("messages")}));
        messages(&place, &[]);
        let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
        let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
        put("answer", &quiet.to_string());
        put("state", "open");
        let ready = json!({"issues":nodes(labeled(12, "Yes.")),"refs":none});
        put("ready", &ready.to_string());
        place.run(&["teammates", "--go-on"]).unwrap();
        put("answer", &answer.to_string());
        for _ in 0..3 {
            rewind(&place, 3600);
            place.run(&["teammates", "--go-on"]).unwrap();
        }
        let said: Vec<_> = talk(&place, "instinct")
            .into_iter()
            .map(|(step, _)| step)
            .collect();
        assert_eq!(said, steps, "{answer}");
    }
}

#[test]
fn one_on_the_web_that_lost_its_issue_gets_work_again_too() {
    let place = on_the_web(&json!({"reply":"","texts":["Ready."]}));
    for _ in 0..3 {
        place.run(&["teammates", "--go-on"]).unwrap();
        rewind(&place, 120);
    }
    assert_eq!(talk(&place, "duet").last().unwrap().0, "back");
    // Before, nobody heard of that.
    let entry = waits(&place).remove(0);
    assert_eq!(entry["ask"], "See what is wrong with Claude Duet.");
    let ready = json!({"issues":{"nodes":[labeled(13, "Yes.")]},"refs":{"nodes":[]}});
    fs::write(place.root().join("ready"), ready.to_string()).unwrap();
    let id = entry["id"].as_str().unwrap();
    place.run(&["inbox", "answer", id, "resume"]).unwrap();
    assert_eq!(waits(&place), Vec::<Value>::new());
    assert_eq!(
        talk(&place, "duet").last().unwrap(),
        &("hand".into(), json!(13))
    );
}

#[test]
fn a_reply_from_an_unlimited_teammate_is_kept_on_the_job_and_in_status() {
    let place = Place::new(json!({"instinct": unlimited("messages")}));
    let put = |name: &str, what: &str| fs::write(place.root().join(name), what).unwrap();
    let none = json!({"nodes":[]});
    put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    );
    put("state", "open");
    put(
        "ready",
        &json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}).to_string(),
    );
    place.run(&["teammates", "--go-on"]).unwrap();
    let path = place.root().join(".spool/talks.json");
    let mut talks: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    talks["instinct"][0]["at"] = json!(talks["instinct"][0]["at"].as_u64().unwrap() - 60);
    fs::write(&path, talks.to_string()).unwrap();
    messages(&place, &[("+15550100000", "On it.", 5)]);
    place.run(&["teammates", "--refresh"]).unwrap();
    let status = place.run(&["status"]).unwrap();
    assert_eq!(status["teammates"]["instinct"]["assignment"], 12);
    assert_eq!(status["teammates"]["instinct"]["reply"], "On it.");
    let job: Value =
        serde_json::from_slice(&fs::read(place.root().join(".spool/teammate-jobs.json")).unwrap())
            .unwrap();
    assert_eq!(job["instinct"]["reply"], "On it.");
    assert_eq!(job["instinct"]["status"], "running");
    assert!(!status.to_string().contains("+1555"));
}

#[test]
fn an_app_channel_is_named_without_a_real_window() {
    let mut of = unlimited("app");
    of["messages"] = Value::Null;
    of["answers"] = json!(false);
    of["app"] = json!("Chat");
    let mut place = Place::new(json!({"duet": of}));
    place.pool["resources"]["one"]["apps"] = json!(["/Apps/Chat.app"]);
    let seen = place.run(&["teammates"]).unwrap();
    assert_eq!(seen["teammates"]["duet"]["channel"], "app");
    let none = json!({"nodes":[]});
    fs::write(
        place.root().join("answer"),
        json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    )
    .unwrap();
    fs::write(place.root().join("state"), "open").unwrap();
    fs::write(
        place.root().join("ready"),
        json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}).to_string(),
    )
    .unwrap();
    // Linux has no Hands desk, so the talk is refused and nothing is sent twice.
    let _ = place.run(&["teammates", "--go-on"]);
    assert!(!place.root().join("scripts").exists());
}

#[test]
fn go_on_reaches_duet_on_the_web_when_the_desktop_app_is_not_there() {
    let place = Place::new(json!({"duet":{"kind":"claude-duet","project":"acme/app",
        "web":true,"work":"agent ready","answers":true}}));
    fs::write(
        place.root().join("web.json"),
        json!({"reply":"On it.","texts":["Ready."]}).to_string(),
    )
    .unwrap();
    let none = json!({"nodes":[]});
    fs::write(
        place.root().join("answer"),
        json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    )
    .unwrap();
    fs::write(
        place.root().join("ready"),
        json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}).to_string(),
    )
    .unwrap();
    fs::write(place.root().join("state"), "open").unwrap();
    place.run(&["teammates", "--go-on"]).unwrap();
    let talk = place.run(&["teammates", "--talk", "duet"]).unwrap();
    let lines = talk["lines"].as_array().unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l["step"] == "hand" && l["issue"] == 12 && l["sent"] == true),
        "{talk}"
    );
    let web: Value =
        serde_json::from_slice(&fs::read(place.root().join("web.json")).unwrap()).unwrap();
    assert!(
        web["log"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap_or("").contains("#12")),
        "{web}"
    );
    let status = place.run(&["status"]).unwrap();
    assert_eq!(status["teammates"]["duet"]["assignment"], 12);
}

#[test]
fn the_same_words_go_out_through_the_app_again_on_another_day() {
    let app = "Apps/Chat.app";
    // The entry names no worker. The one that may use the app is found.
    let mut place = Place::new(json!({"duet":{"kind":"claude-duet","project":"acme/app",
        "app":"Chat","chat":"Spool"}}));
    let root = place.root().canonicalize().unwrap();
    fs::create_dir_all(root.join(app)).unwrap();
    place.pool["resources"]["one"]["apps"] = json!([root.join(app)]);
    fs::write(root.join("pool.json"), place.pool.to_string()).unwrap();
    fs::write(root.join("input"), r#"{"text":"Go on."}"#).unwrap();
    let desk = root.join("desk.json");
    let window = json!({"running":true,"reply":"","title":"Spool","texts":["Ready."]});
    fs::write(&desk, window.to_string()).unwrap();
    for times in 1..3 {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["teammates", "--write", "duet"])
            .current_dir(&root)
            .env("HOME", &root)
            .env("SPOOL_HANDS_DESK", &desk)
            .env_remove("SPOOL_WORKER")
            .stdin(fs::File::open(root.join("input")).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let app: Value = serde_json::from_slice(&fs::read(&desk).unwrap()).unwrap();
        let log = app["log"].as_array().unwrap().iter();
        let sent = log.filter(|did| *did == "Press Send").count();
        assert_eq!(sent, times, "{app}");
        // A day later.
        let path = root.join(".spool/talks.json");
        let mut talks: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        talks["duet"][0]["at"] = json!(talks["duet"][0]["at"].as_u64().unwrap() - 90_000);
        fs::write(&path, talks.to_string()).unwrap();
    }
}

/// One that is read in its app, which is a file.
struct App {
    place: Place,
    desk: std::path::PathBuf,
}

impl App {
    fn new(file: &str) -> Self {
        let place = Place::new(
            json!({"duet":{"kind":"claude-duet","app":"Chat","chat":"Spool","worker":"one",
            "file":"/nowhere/sign","answers":true}}),
        );
        let root = place.root().canonicalize().unwrap();
        fs::create_dir_all(root.join("Apps/Chat.app")).unwrap();
        let mut pool = place.pool.clone();
        pool["resources"]["one"]["apps"] = json!([root.join("Apps/Chat.app")]);
        fs::write(root.join(file), pool.to_string()).unwrap();
        let desk = root.join("desk.json");
        let app = Self { place, desk };
        app.put(&json!({"running":true,"reply":"","title":"Spool","texts":["Ready."]}));
        app
    }

    fn put(&self, app: &Value) {
        fs::write(&self.desk, app.to_string()).unwrap();
    }

    fn app(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.desk).unwrap()).unwrap()
    }

    fn says(&self, texts: &[String]) {
        let mut app = self.app();
        app["texts"]
            .as_array_mut()
            .unwrap()
            .extend(texts.iter().map(|t| json!(t)));
        self.put(&app);
    }

    fn spool(&self, pool: &str, args: &[&str]) -> (bool, Value) {
        let root = self.place.root();
        fs::write(
            root.join("input"),
            r#"{"text":"Please look at the check."}"#,
        )
        .unwrap();
        let path = format!(
            "{}:{}",
            root.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(["--pool", pool])
            .args(args)
            .current_dir(root)
            .env("HOME", root)
            .env("PATH", path)
            .env("SPOOL_HANDS_DESK", &self.desk)
            .env("SPOOL_DUET_WEB", root.join("web.json"))
            .env_remove("SPOOL_WORKER")
            .stdin(fs::File::open(root.join("input")).unwrap())
            .output()
            .unwrap();
        let said = match out.stdout.is_empty() {
            true => out.stderr,
            false => out.stdout,
        };
        (out.status.success(), serde_json::from_slice(&said).unwrap())
    }

    /// The last thing that it said there, and what it wants.
    fn heard(&self) -> (String, Value) {
        let (good, all) = self.spool("pool.json", &["teammates", "--refresh"]);
        assert!(good, "{all}");
        let (_, talk) = self.spool("pool.json", &["teammates", "--talk", "duet"]);
        let last = talk["lines"].as_array().unwrap().last().unwrap()["text"].clone();
        (
            last.as_str().unwrap().into(),
            all["teammates"]["duet"]["asks"].clone(),
        )
    }
}

#[test]
fn a_teammate_is_heard_in_its_app_however_much_stands_there() {
    let app = App::new("pool.json");
    let old: Vec<_> = (0..300)
        .map(|n: u32| {
            let letter = |n: u32| char::from_u32('a' as u32 + n % 26).unwrap();
            format!("What it said on day {}{}", letter(n), letter(n / 26))
        })
        .collect();
    app.says(&old);
    app.heard();
    app.says(&["The check fails in line 12.".into()]);
    assert_eq!(app.heard().0, "The check fails in line 12.");

    // What Spool or a person writes there is no answer. Nobody sits behind an app that is a
    // file, so nobody waits 45 seconds for one.
    let began = std::time::Instant::now();
    let (good, said) = app.spool("pool.json", &["teammates", "--write", "duet"]);
    assert!(good, "{said}");
    assert!(began.elapsed() < Duration::from_secs(30));
    let mut now = app.app();
    now["texts"].as_array_mut().unwrap().retain(|t| t != "");
    now["field"] = json!("Waiting for your confirmation");
    app.put(&now);
    assert_eq!(
        app.heard(),
        ("Please look at the check.".into(), json!(null))
    );
    app.says(&["Waiting for your confirmation to delete the branch.".into()]);
    let (last, asks) = app.heard();
    assert_eq!(last, "Waiting for your confirmation to delete the branch.");
    assert!(
        asks.as_str().unwrap().contains("delete the branch"),
        "{asks}"
    );
    let (_, all) = app.spool("pool.json", &["teammates"]);
    assert_eq!(all["teammates"]["duet"]["seen"], "Answered in its app");
}

#[test]
fn an_app_that_a_person_quit_stays_closed_while_spool_listens() {
    let app = App::new("pool.json");
    app.heard();
    let mut now = app.app();
    now["running"] = json!(false);
    app.put(&now);
    let (good, said) = app.spool("pool.json", &["teammates", "--refresh"]);
    assert!(good, "{said}");
    assert_eq!(app.app()["running"], false);
    assert_eq!(app.app()["log"], json!([]));
    // A message still opens it.
    let (good, said) = app.spool("pool.json", &["teammates", "--write", "duet"]);
    assert!(good, "{said}");
    assert_eq!(app.app()["log"][0], "Start hidden");
}

/// The person has the chat with their doctor open in the same app.
#[test]
fn spool_neither_writes_nor_listens_in_another_chat_of_the_app() {
    let app = App::new("pool.json");
    let root = app.place.root();
    let pool = root.join("pool.json");
    let own: Value = serde_json::from_slice(&fs::read(&pool).unwrap()).unwrap();
    let mut other = app.app();
    other["title"] = json!("Doctor");
    other["texts"] = json!(["Waiting for you to decide before Friday."]);
    app.put(&other);
    let tries = |chat: Value, web: bool| {
        let mut own = own.clone();
        own["teammates"]["duet"]["chat"] = chat;
        own["teammates"]["duet"]["web"] = json!(web);
        fs::write(&pool, own.to_string()).unwrap();
        let (good, all) = app.spool("pool.json", &["teammates", "--refresh"]);
        assert!(good, "{all}");
        assert_eq!(all["teammates"]["duet"]["asks"], Value::Null, "{all}");
        let (good, said) = app.spool("pool.json", &["teammates", "--write", "duet"]);
        assert_eq!(app.app()["log"], json!([]));
        let kept = fs::read_to_string(root.join(".spool/talks.json")).unwrap();
        assert!(!kept.contains("Friday"), "{kept}");
        (good, said["error"].as_str().unwrap_or_default().to_owned())
    };
    let (good, why) = tries(json!("Claude Duet"), false);
    assert!(
        !good && why.contains("Open the chat Claude Duet in Chat."),
        "{why}"
    );
    // An older entry names none, so Spool says what is missing.
    let (good, why) = tries(Value::Null, false);
    assert!(
        !good && why.contains("as `chat` into the entry of duet"),
        "{why}"
    );
    // The page on the web is always its own.
    let page = root.join("web.json");
    fs::write(&page, r#"{"reply":"","texts":["Ready."]}"#).unwrap();
    assert_eq!(tries(json!("Claude Duet"), true), (true, String::new()));
    assert!(fs::read_to_string(&page).unwrap().contains("Please look"));
}

#[test]
fn a_chat_has_a_name_and_an_app() {
    for (chat, app, good) in [
        ("Claude Duet", true, true),
        ("Claude Duet", false, false),
        ("+1 555 0100", true, true),
        ("Claude\nDuet", true, false),
        ("", true, false),
    ] {
        let mut of = json!({"kind":"claude-duet","file":"/nowhere/sign","chat":chat});
        if app {
            (of["app"], of["worker"]) = (json!("Chat"), json!("one"));
        }
        let mut place = Place::new(json!({ "duet": of }));
        place.pool["resources"]["one"]["apps"] = json!(["/Apps/Chat.app"]);
        let said = place.run(&["teammates"]);
        assert_eq!(said.is_ok(), good, "{chat} {said:?}");
        assert!(good || said.unwrap_err().contains("`chat` of teammate duet"));
    }
}

/// A stop of all apps holds for the browser too.
#[test]
fn a_teammate_is_left_alone_everywhere_while_the_person_stops_all_apps() {
    let app = App::new("pool.json");
    let root = app.place.root();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["teammates"]["duet"]["web"] = json!(true);
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let page = root.join("web.json");
    fs::write(&page, r#"{"reply":"","texts":["Ready."]}"#).unwrap();
    let before = fs::read_to_string(&page).unwrap();
    assert!(app.spool("pool.json", &["hands", "stop"]).0);
    let (good, said) = app.spool("pool.json", &["teammates", "--write", "duet"]);
    assert!(!good, "{said}");
    assert!(
        said["error"]
            .as_str()
            .unwrap()
            .contains("spool hands resume"),
        "{said}"
    );
    assert!(app.spool("pool.json", &["teammates", "--refresh"]).0);
    assert_eq!(app.app()["log"], json!([]));
    assert_eq!(fs::read_to_string(&page).unwrap(), before);
    assert!(app.spool("pool.json", &["hands", "resume"]).0);
    assert!(app.spool("pool.json", &["teammates", "--write", "duet"]).0);
}

#[test]
fn nothing_goes_out_in_messages_while_the_person_stops_all_apps() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000"}}));
    fs::write(place.root().join("input"), r#"{"text":"Go on."}"#).unwrap();
    place.run(&["hands", "stop"]).unwrap();
    let write = || place.run_with(&["teammates", "--write", "dot"], "input");
    let why = write().unwrap_err();
    assert!(why.contains("spool hands resume"), "{why}");
    assert!(!place.root().join("scripts").exists());
    // It did not go out, so it can go out later.
    place.run(&["hands", "resume"]).unwrap();
    assert_eq!(write().unwrap()["sent"], true);
}

#[test]
fn what_the_page_of_duet_did_not_take_was_not_sent() {
    let app = App::new("pool.json");
    let root = app.place.root();
    let mut pool: Value =
        serde_json::from_slice(&fs::read(root.join("pool.json")).unwrap()).unwrap();
    pool["teammates"] = json!({"duet":{"kind":"claude-duet","project":"acme/app","web":true}});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    let write = |page: &Value| {
        fs::write(root.join("web.json"), page.to_string()).unwrap();
        let (good, said) = app.spool("pool.json", &["teammates", "--write", "duet"]);
        let (_, talk) = app.spool("pool.json", &["teammates", "--talk", "duet"]);
        let last = talk["lines"].as_array().unwrap().last().unwrap().clone();
        (good, said.to_string(), last)
    };
    let page =
        || -> Value { serde_json::from_slice(&fs::read(root.join("web.json")).unwrap()).unwrap() };

    // Why it did not go out is said in words, and the same words can go out later.
    for (field, off, why) in [
        ("Dear all, half a page", false, "somebody began to write"),
        ("", true, "See there whether a limit is reached"),
    ] {
        let before = json!({"reply":"","texts":["Ready."],"field":field,"off":off});
        let (good, said, last) = write(&before);
        assert!(!good && said.contains(why), "{said}");
        assert_eq!(last["sent"], false, "{last}");
        assert!(last["why"].as_str().unwrap().contains(why), "{last}");
        assert_eq!(page(), before);
    }
    let (good, said, last) = write(&json!({"reply":"","texts":["Ready."]}));
    assert!(good, "{said}");
    assert_eq!(last["sent"], true);
    assert_eq!(page()["log"], json!(["Please look at the check."]));

    // Send was pressed, and what came of it could not be seen. It does not go out again.
    fs::remove_file(root.join(".spool/talks.json")).unwrap();
    let lost = json!({"reply":"","texts":["Ready."],"lost":true});
    let (good, said, last) = write(&lost);
    assert!(!good && said.contains("Nobody knows whether"), "{said}");
    assert_eq!(last["sent"], Value::Null, "{last}");
    let (good, said, _) = write(&lost);
    assert!(!good && said.contains("within the last day"), "{said}");
}

/// Only the pool of this command says which app may be used.
#[test]
fn a_pool_with_another_name_decides_about_its_apps() {
    let app = App::new("factory.json");
    let write = || app.spool("factory.json", &["teammates", "--write", "duet"]);
    let (good, said) = write();
    assert!(good, "{said}");

    let root = app.place.root();
    let pool = fs::read(root.join("factory.json")).unwrap();
    fs::write(root.join("pool.json"), &pool).unwrap();
    let mut closed: Value = serde_json::from_slice(&pool).unwrap();
    closed["resources"]["one"]["disabled"] = json!(true);
    fs::write(root.join("factory.json"), closed.to_string()).unwrap();
    fs::remove_file(root.join(".spool/talks.json")).unwrap();
    let before = app.app()["log"].clone();
    let (good, said) = write();
    assert!(!good, "{said}");
    assert_eq!(app.app()["log"], before);
}

/// One on the web with work, and a page that is a file.
fn on_the_web(page: &Value) -> Place {
    let place = Place::new(json!({"duet":{"kind":"claude-duet","project":"acme/app",
        "web":true,"answers":true,"unlimited":true,"channel":"web","work":"agent ready","idle":60}}));
    let put = |name: &str, what: &Value| fs::write(place.root().join(name), what.to_string());
    let none = json!({"nodes":[]});
    put("web.json", page).unwrap();
    put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}),
    )
    .unwrap();
    put(
        "ready",
        &json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}),
    )
    .unwrap();
    fs::write(place.root().join("state"), "open").unwrap();
    place
}

#[test]
fn a_page_that_stays_as_it_is_gives_no_sign_of_life() {
    let place = on_the_web(&json!({"reply":"","texts":["Ready.","Seen 2 minutes ago"]}));
    let page = place.root().join("web.json");
    let steps = |place: &Place| {
        let talk = place.run(&["teammates", "--talk", "duet"]).unwrap();
        let lines = talk["lines"].as_array().unwrap().iter();
        let own = lines.filter(|l| l["by"] == "spool");
        own.map(|l| l["step"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    // All that Spool keeps is a while ago, and it looks again.
    let later = |seconds: i64| {
        for (name, list) in [("talks.json", true), ("teammates.json", false)] {
            let path = place.root().join(".spool").join(name);
            let mut all: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            let rows = match list {
                true => all["duet"].as_array_mut().unwrap().iter_mut().collect(),
                false => vec![&mut all["duet"]["last"]],
            };
            for row in rows {
                row["at"] = json!(row["at"].as_i64().unwrap() - seconds);
            }
            fs::write(&path, all.to_string()).unwrap();
        }
        place.run(&["teammates", "--go-on"]).unwrap();
    };
    place.run(&["teammates", "--go-on"]).unwrap();
    assert_eq!(steps(&place), ["hand"]);

    // It says something, so it has the time again.
    later(50);
    let mut web: Value = serde_json::from_slice(&fs::read(&page).unwrap()).unwrap();
    web["texts"].as_array_mut().unwrap().push(json!("On it."));
    fs::write(&page, web.to_string()).unwrap();
    later(50);
    later(50);
    assert_eq!(steps(&place), ["hand"]);

    // Only the clock on the page goes on.
    let clock = |minutes: u8| {
        let mut web: Value = serde_json::from_slice(&fs::read(&page).unwrap()).unwrap();
        web["texts"][1] = json!(format!("Seen {minutes} minutes ago"));
        fs::write(&page, web.to_string()).unwrap();
    };
    clock(3);
    later(70);
    assert_eq!(steps(&place), ["hand", "again"]);
    clock(14);
    later(70);
    assert_eq!(steps(&place), ["hand", "again", "back"]);
}

#[test]
fn a_question_that_still_stands_on_the_page_is_answered_once() {
    let place = on_the_web(&json!({"reply":"","texts":["Ready."]}));
    let page = place.root().join("web.json");
    let asks = || {
        let mut web: Value = serde_json::from_slice(&fs::read(&page).unwrap()).unwrap();
        let texts = web["texts"].as_array_mut().unwrap();
        texts.push(json!("Waiting for your confirmation"));
        fs::write(&page, web.to_string()).unwrap();
    };
    let answers = || {
        for _ in 0..3 {
            place.run(&["teammates", "--go-on"]).unwrap();
        }
        let web: Value = serde_json::from_slice(&fs::read(&page).unwrap()).unwrap();
        let log = web["log"].as_array().unwrap().iter();
        log.filter(|l| l.as_str().unwrap().contains("You may take the work"))
            .count()
    };
    assert_eq!(answers(), 0);
    asks();
    assert_eq!(answers(), 1);
    asks();
    assert_eq!(answers(), 2);
}

#[test]
fn a_write_from_a_pipe_does_not_wait_for_a_terminal() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000"}}));
    fs::write(place.root().join("says"), "sent").unwrap();
    let root = place.root();
    fs::write(root.join("pool.json"), place.pool.to_string()).unwrap();
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["teammates", "--write", "dot"])
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"text":"Please look at issue 12."}"#)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_confirmation_request_is_answered_without_waiting_for_a_person() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","answers":true,"work":"agent ready"}}));
    let none = json!({"nodes":[]});
    fs::write(
        place.root().join("answer"),
        json!({"pullRequests":none,"issues":none,"b0":none}).to_string(),
    )
    .unwrap();
    fs::write(place.root().join("state"), "open").unwrap();
    fs::write(
        place.root().join("ready"),
        json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}).to_string(),
    )
    .unwrap();
    place.run(&["teammates", "--go-on"]).unwrap();
    let path = place.root().join(".spool/talks.json");
    let mut talks: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = talks["dot"][0]["at"].clone();
    talks["dot"].as_array_mut().unwrap().push(json!({
        "at": at,
        "by": "dot",
        "text": "Waiting for your confirmation",
        "step": "done"
    }));
    fs::write(&path, talks.to_string()).unwrap();
    place.run(&["teammates", "--go-on"]).unwrap();
    let scripts = fs::read_to_string(place.root().join("scripts")).unwrap_or_default();
    assert!(scripts.contains("You may take the work"), "{scripts}");
}

/// An agent that Spool keeps supplied has issue 12, and asks in Messages whether it may begin.
fn may_begin() -> Asks {
    let mut asks = Asks::new();
    asks.0.pool["teammates"]["dot"]["answers"] = json!(true);
    let none = json!({"nodes":[]});
    asks.put(
        "ready",
        &json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none}),
    );
    asks.put(
        "answer",
        &json!({"pullRequests":none,"issues":none,"b0":none}),
    );
    asks.0.run(&["teammates", "--go-on"]).unwrap();
    // It was handed over an hour ago.
    rewind(&asks.0, 3600);
    let ask = "Please confirm that I may begin the issue";
    messages(&asks.0, &[("+15550100000", ask, 600)]);
    asks
}

#[test]
fn whoever_only_wants_to_begin_gets_one_answer_and_no_leader_is_asked() {
    let asks = may_begin();
    asks.put("leads", &json!({"text":"Yes."}));
    asks.0.run(&["teammates", "--refresh"]).unwrap();
    asks.work();
    assert_eq!(asks.file("heard"), "");
    asks.0.run(&["teammates", "--go-on"]).unwrap();
    asks.work();
    let sent = asks.file("scripts");
    assert_eq!(sent.matches("You may take the work in #12").count(), 1);
    // The issue and the yes.
    assert_eq!(asks.sent(), 2, "{sent}");
    assert_eq!(asks.file("heard"), "");
    let kinds = || {
        let all = asks.0.run(&["inbox"]).unwrap()["entries"].take();
        let all = all.as_array().unwrap().iter();
        let all = all.filter(|e| e["kind"] == "mate" || e["kind"] == "question");
        all.map(|e| e["ask"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(), [""; 0]);
}

#[test]
fn a_yes_of_spool_that_messages_refused_goes_out_later() {
    let asks = may_begin();
    let yes = || {
        let sent = asks.file("scripts");
        sent.matches("You may take the work in #12").count()
    };
    let look = || asks.0.run(&["teammates", "--go-on"]).unwrap();
    fs::write(asks.0.root().join("says"), "-1743").unwrap();
    look();
    fs::write(asks.0.root().join("says"), "sent").unwrap();
    assert_eq!(yes(), 1);
    // It says so, with the way to send it now.
    let waiting = waits(&asks.0);
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(
        waiting[0]["ask"],
        "Let Spool write to OpenAI Dot in Messages."
    );
    assert_eq!(waiting[0]["answers"][0]["label"], "Send it now");
    // An hour later Spool tries it again by itself.
    look();
    assert_eq!(yes(), 1);
    let talks = asks.file(".spool/talks.json");
    rewind(&asks.0, 3601);
    look();
    look();
    assert_eq!((yes(), waits(&asks.0)), (2, vec![]));
    // Whoever presses the button does not wait for that.
    fs::write(asks.0.root().join(".spool/talks.json"), talks).unwrap();
    let id = waiting[0]["id"].as_str().unwrap();
    asks.0.run(&["inbox", "answer", id, "resume"]).unwrap();
    assert_eq!((yes(), waits(&asks.0)), (3, vec![]));
}

#[test]
fn what_an_agent_wants_beyond_its_issue_waits_for_a_person() {
    let place = Place::new(json!({"dot":{"kind":"chatgpt-dot","project":"acme/app",
        "messages":"+15550100000","answers":true,"work":"agent ready"}}));
    let none = json!({"nodes":[]});
    let ready = json!({"issues":{"nodes":[labeled(12, "Yes.")]},"refs":none});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    for (name, what) in [("ready", ready), ("answer", quiet)] {
        fs::write(place.root().join(name), what.to_string()).unwrap();
    }
    fs::write(place.root().join("state"), "open").unwrap();
    place.run(&["teammates", "--go-on"]).unwrap();
    // It was handed over an hour ago.
    let path = place.root().join(".spool/talks.json");
    let mut talks: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let at = talks["dot"][0]["at"].as_u64().unwrap();
    talks["dot"][0]["at"] = json!(at - 3600);
    fs::write(&path, talks.to_string()).unwrap();

    let look = |lines: &[(&str, &str, i64)]| {
        messages(&place, lines);
        place.run(&["teammates", "--refresh"]).unwrap();
        place.run(&["teammates", "--go-on"]).unwrap();
        let sent = fs::read_to_string(place.root().join("scripts")).unwrap();
        let said = sent.matches("You may take the work").count();
        let inbox = place.run(&["inbox"]).unwrap()["entries"].take();
        let mates = inbox.as_array().unwrap().iter();
        let asks = mates.filter(|entry| entry["kind"] == "mate");
        let asks: Vec<_> = asks.map(|entry| entry["why"].to_string()).collect();
        (said, asks.join(" "))
    };
    let dot = "+15550100000";
    let buy = "I would buy shop.example for 480 dollars a year with your card.";
    let (said, asks) = look(&[(dot, &format!("{buy} Please confirm that I may."), 600)]);
    assert_eq!(said, 0);
    assert!(asks.contains("480 dollars"), "{asks}");
    // Also if it says so in two messages.
    let (said, _) = look(&[(dot, buy, 500), (dot, "Waiting for your confirmation", 499)]);
    assert_eq!(said, 0);
}

#[test]
fn a_confirmed_reply_or_work_receipt_clears_stale_waits_warning() {
    let mut place = Place::new(
        json!({"dot":{"kind":"chatgpt-dot","name":"Dot","project":"acme/app",
        "messages":"+15550100000","answers":true}}),
    );
    let none = json!({"nodes":[]});
    let quiet = json!({"pullRequests":none,"issues":none,"b0":none});
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let at = now - 60;
    fs::create_dir_all(place.root().join(".spool")).unwrap();
    fs::write(
        place.root().join(".spool/talks.json"),
        json!({"dot":[{"at":now - 300,"by":"spool","text":"Take #12","issue":12,"project":"acme/app","step":"hand","sent":true}]}).to_string(),
    )
    .unwrap();

    // First observation: teammate pushes a commit and asks for input in Messages
    // within the same second. The GitHub commit must not hide the question.
    let same_second_commit = json!({
        "pullRequests": none,
        "issues": none,
        "b0": {"nodes": [{"name": "dot/fix", "target": {"committedDate": at, "url": "https://github.com/acme/app/commit/1"}}]}
    });
    messages_say(
        &place,
        &json!({"state":"open","lines":[{"talk":0,"guid":"g1","at":at,"text":"Waiting for your confirmation."}]}).to_string(),
    );
    place.look(&same_second_commit);
    let view = place.run(&["teammates"]).unwrap()["teammates"]["dot"].take();
    assert_eq!(view["state"], "waits", "{view}");
    assert!(view["asks"].is_string(), "{view}");
    assert!(view["closed"].is_null(), "{view}");

    // Blocked Messages check with no newer evidence: keep both warnings.
    messages_say(&place, &json!({"state":"closed","lines":[]}).to_string());
    place.look(&quiet);
    let blocked = place.run(&["teammates"]).unwrap()["teammates"]["dot"].take();
    assert_eq!(blocked["closed"], true, "{blocked}");
    assert_eq!(blocked["state"], "waits", "{blocked}");

    // Confirmed same-second reply after recovery clears both closed and waits.
    messages_say(
        &place,
        &json!({"state":"open","lines":[{"talk":0,"guid":"g2","at":at,"text":"On it, opening a PR now."}]}).to_string(),
    );
    place.look(&quiet);
    let recovered = place.run(&["teammates"]).unwrap()["teammates"]["dot"].take();
    assert!(recovered["closed"].is_null(), "{recovered}");
    assert_eq!(recovered["state"], "idle", "{recovered}");
    assert!(recovered["asks"].is_null(), "{recovered}");

    // If Messages is blocked again and the teammate drops its messages config,
    // view() stops emitting the stale Messages-blocked flag.
    messages_say(&place, &json!({"state":"closed","lines":[]}).to_string());
    place.look(&quiet);
    assert_eq!(
        place.run(&["teammates"]).unwrap()["teammates"]["dot"]["closed"],
        true
    );
    place.pool["resources"]["one"]["apps"] = json!(["/Applications/ChatGPT.app"]);
    let dot = place.pool["teammates"]["dot"].as_object_mut().unwrap();
    dot.remove("messages");
    dot.insert("app".into(), json!("ChatGPT"));
    dot.insert("worker".into(), json!("one"));
    dot.insert("chat".into(), json!("Dot"));
    let without_messages = place.run(&["teammates"]).unwrap()["teammates"]["dot"].take();
    assert!(without_messages["closed"].is_null(), "{without_messages}");
}

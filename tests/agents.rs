//! Connect agents from the table with one command. The programs are empty files
//! on a PATH of their own, and nothing here starts them.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Desk(tempfile::TempDir);

impl Desk {
    /// A computer with these programs and these settings folders.
    fn new(programs: &[&str], folders: &[&str]) -> Self {
        let desk = Self(tempfile::tempdir().unwrap());
        for folder in ["bin", "home", "repo"] {
            fs::create_dir_all(desk.0.path().join(folder)).unwrap();
        }
        desk.git("init -q");
        desk.git("commit -q --allow-empty -m Start");
        for name in programs {
            let path = desk.0.path().join("bin").join(name);
            fs::write(&path, "").unwrap();
            fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        }
        for name in folders {
            fs::create_dir_all(desk.0.path().join("home").join(name)).unwrap();
        }
        desk
    }

    /// In the project.
    fn git(&self, words: &str) {
        let git = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(words.split(' '))
            .current_dir(self.0.path().join("repo"))
            .status();
        assert!(git.unwrap().success(), "{words}");
    }

    /// What Spool said, and whether it did it.
    fn spool(&self, words: &str) -> (bool, String) {
        self.with(words, &[])
    }

    /// The same where these variables are set.
    fn with(&self, words: &str, keys: &[(&str, &str)]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(words.split(' '))
            .current_dir(self.0.path())
            .env_clear()
            .env("HOME", self.0.path().join("home"))
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin", self.0.path().display()),
            )
            .envs(keys.iter().copied())
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(said).unwrap())
    }

    fn pool(&self) -> Value {
        serde_json::from_slice(&fs::read(self.0.path().join("new/pool.json")).unwrap()).unwrap()
    }

    /// The pool file by the letter.
    fn text(&self) -> String {
        fs::read_to_string(self.0.path().join("new/pool.json")).unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.path().join(name), text).unwrap();
    }

    /// What a command on the pool said, once it is done.
    fn does(&self, words: &str) -> Value {
        let (done, said) = self.spool(&format!("--pool new/pool.json {words}"));
        assert!(done, "{words}: {said}");
        serde_json::from_str(&said).expect(&said)
    }

    /// It says why, and the pool stays by the letter.
    fn keeps(&self, words: &str, why: &str) {
        let before = self.text();
        self.refuses(&format!("--pool new/pool.json {words}"), why);
        assert_eq!(self.text(), before, "{words}");
    }

    fn refuses(&self, words: &str, why: &str) {
        let (done, said) = self.spool(words);
        assert!(!done && said.contains(why), "{words}: {said}");
    }
}

fn table() -> Vec<Value> {
    serde_json::from_str(include_str!("../adapters/agents.json")).unwrap()
}

const CONSOLE: &str = "--connect claude-console --anthropic-model claude-sonnet-5-6";

#[test]
fn a_project_is_a_repository_that_a_job_can_copy() {
    let desk = Desk::new(&["opencode"], &[".config/opencode"]);
    fs::create_dir_all(desk.0.path().join("repo/web/app")).unwrap();
    fs::create_dir(desk.0.path().join("plain")).unwrap();
    let connect =
        |project: &str| format!("init new --connect opencode --project {project} --may-cost-money");
    desk.refuses(&connect("plain"), "is in no Git repository");
    desk.refuses(&connect("bin/opencode"), "is no folder. Name the one of");
    // Git copies a repository only from its top folder.
    let (done, said) = desk.spool(&connect("repo/web/app"));
    assert!(done, "{said}");
    let pool = desk.pool();
    let command = pool["resources"]["opencode"]["command"].as_array().unwrap();
    let at = command.iter().position(|word| word == "--project").unwrap();
    let repo = desk.0.path().join("repo").canonicalize().unwrap();
    assert_eq!(command[at + 1], repo.to_str().unwrap());

    // It can also break later.
    fs::remove_dir_all(repo.join(".git")).unwrap();
    let doctor = "--pool new/pool.json doctor --live --allow subscription";
    let (_, said) = desk.spool(doctor);
    let said: Value = serde_json::from_str(&said).expect(&said);
    let seen = &said["resources"]["opencode"]["observation"];
    assert_eq!(
        (&seen["state"], &seen["evidence"]),
        (&json!("unavailable"), &json!("project_invalid")),
        "{said}"
    );

    let desk = Desk::new(&["opencode"], &[".config/opencode"]);
    fs::remove_dir_all(desk.0.path().join("repo/.git")).unwrap();
    desk.git("init -q");
    desk.refuses(&connect("repo"), "has no commit yet");
}

#[test]
fn a_new_or_existing_factory_can_prepare_its_own_console_sign_in() {
    for existing in [false, true] {
        let desk = Desk::new(&[], &[]);
        let (done, said) = if existing {
            assert!(desk.spool("init new").0);
            let mut pool = desk.pool();
            pool["groups"]["anthropic"]["limit"] = json!(3);
            fs::write(desk.0.path().join("new/pool.json"), pool.to_string()).unwrap();
            desk.spool(&format!("--pool new/pool.json pool {CONSOLE}"))
        } else {
            desk.spool(&format!("init new {CONSOLE}"))
        };
        assert!(done, "{said}");
        let receipt: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(receipt["contacted"], false);
        let pool = desk.pool();
        let worker = &pool["resources"]["claude-console"];
        let folder = desk
            .0
            .path()
            .join("new/.spool/claude-console")
            .canonicalize()
            .unwrap();
        assert!(fs::read_dir(&folder).unwrap().next().is_none());
        assert_eq!(
            folder.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            worker["command"].as_array().unwrap()[3..],
            [
                json!("claude"),
                json!("--console"),
                json!(folder),
                json!("--model"),
                json!("claude-sonnet-5-6"),
                json!("--allow-remote")
            ]
        );
        assert_eq!(worker["env"], json!(["HOME"]));
        assert_eq!(
            pool["actions"]["claude-console"]["writer"],
            "claude-console"
        );
        assert_eq!(
            pool["groups"]["anthropic"]["windows"],
            json!(["anthropic-grant"])
        );
        assert_eq!(pool["groups"]["anthropic"]["billing"], "credit");
        assert_eq!(pool["resources"]["anthropic"]["disabled"], true);
        if existing {
            assert_eq!(pool["groups"]["anthropic"]["limit"], 3);
        }
        let (done, said) =
            desk.spool("--pool new/pool.json credit anthropic --left 1 --of 2 --ends 2030-01-20");
        assert!(done, "{said}");
        desk.refuses(
            &format!("--pool new/pool.json pool {CONSOLE}"),
            "already in the pool",
        );
    }
}

#[test]
fn a_console_that_joins_an_all_in_factory_goes_as_far_as_its_credit() {
    let limits = |all_in: &str, own: Option<u64>| {
        let desk = Desk::new(&[], &[]);
        assert!(desk.spool(&format!("init new{all_in}")).0);
        if let Some(own) = own {
            let mut pool = desk.pool();
            pool["groups"]["anthropic"]["limit"] = json!(own);
            fs::write(desk.0.path().join("new/pool.json"), pool.to_string()).unwrap();
        }
        let (done, said) = desk.spool(&format!("--pool new/pool.json pool {CONSOLE}"));
        assert!(done, "{said}");
        let mut pool = desk.pool();
        let calls = pool["groups"]["anthropic"].get("limit").cloned();
        // Whoever has a limit of calls hears of it.
        match &calls {
            Some(calls) => assert!(said.contains(&format!("It stops after {calls} calls."))),
            None => assert!(!said.contains("It stops after"), "{said}"),
        }
        (calls, pool["windows"]["anthropic-grant"]["limit"].take())
    };
    let all_in = " --all-in --connect claude --track claude-cli";
    assert_eq!(limits(all_in, None), (None, json!(10_000)));
    assert_eq!(limits(all_in, Some(3)).0, Some(json!(3)));
    assert_eq!(limits("", None).0, Some(json!(5)));
}

#[test]
fn an_existing_console_folder_is_never_claimed() {
    let desk = Desk::new(&[], &[]);
    desk.refuses("init new --connect claude-console", "--anthropic-model");
    desk.refuses(
        "init new --connect claude-console --anthropic-model claude-latest",
        "pin an exact",
    );
    assert!(!desk.0.path().join("new").exists());
    assert!(desk.spool("init new").0);
    let folder = desk.0.path().join("new/.spool/claude-console");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("belongs-here"), b"untouched").unwrap();
    let before = fs::read(desk.0.path().join("new/pool.json")).unwrap();
    desk.refuses(
        &format!("--pool new/pool.json pool {CONSOLE}"),
        "needs a new sign-in folder",
    );
    assert_eq!(fs::read(folder.join("belongs-here")).unwrap(), b"untouched");
    assert_eq!(
        fs::read(desk.0.path().join("new/pool.json")).unwrap(),
        before
    );
}

#[test]
fn every_agent_of_the_table_is_connected_with_one_command() {
    for agent in table().iter().filter(|agent| agent["args"].is_array()) {
        let id = agent["id"].as_str().unwrap();
        let folder = agent["keep"][0].as_str().unwrap();
        let desk = Desk::new(
            &[agent["program"].as_str().unwrap()],
            &[folder.strip_prefix("~/").unwrap()],
        );
        let (done, said) = desk.spool(&format!("init new --connect {id} --project repo"));
        assert!(done, "{id}: {said}");
        assert!(said.contains(agent["name"].as_str().unwrap()), "{said}");
        assert_eq!(said.contains("not tried yet"), agent["tried"].is_null());
        let pool = desk.pool();
        let worker = &pool["resources"][id];
        assert_eq!(worker["disabled"], false);
        // Nobody was asked who pays, so it is not part of what all-in may use.
        assert_eq!(pool["groups"][id]["billing"], "api", "{said}");
        assert!(pool["groups"][id]["limit"].is_null());
        let words: Vec<_> = worker["command"].as_array().unwrap()[3..]
            .iter()
            .map(|word| word.as_str().unwrap())
            .collect();
        let repo = desk.0.path().join("repo").canonicalize().unwrap();
        let mut wanted = vec![
            agent["kind"].as_str().unwrap(),
            "--allow-remote",
            "--project",
            repo.to_str().unwrap(),
            "--keep",
            folder,
            "--",
            agent["program"].as_str().unwrap(),
        ];
        wanted.extend(
            agent["args"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str),
        );
        assert_eq!(words, wanted);
        // Every view calls it by its own name, with its own mark.
        let (_, said) = desk.spool("--pool new/pool.json status --json");
        let status: Value = serde_json::from_str(&said).expect(&said);
        let mut accounts = status["accounts"].as_array().unwrap().iter();
        let account = accounts.find(|a| a["workers"] == json!([id])).expect(&said);
        for part in ["name", "mark"] {
            assert_eq!(account[part], agent[part], "{id}");
        }
        assert_eq!(status["workers"][id]["provider"], id);
    }
}

#[test]
fn an_agent_joins_a_factory_that_is_already_there() {
    let desk = Desk::new(
        &["pi", "goose"],
        &[".pi", ".config/goose", ".local/share/goose"],
    );
    assert!(desk.spool("init new").0);
    // What a person set, also where no job depends on it.
    let mut before = desk.pool();
    let own = before["default"].as_str().unwrap().to_owned();
    let own = before["actions"][&own]["writer"]
        .as_str()
        .unwrap()
        .to_owned();
    let own = before["resources"][&own]["group"]
        .as_str()
        .unwrap()
        .to_owned();
    before["groups"][&own]["name"] = json!("Desk");
    before["groups"][&own]["limit"] = json!(7);
    fs::write(desk.0.path().join("new/pool.json"), before.to_string()).unwrap();
    let add = "--pool new/pool.json pool --connect pi,goose --project repo --may-cost-money";
    let (done, said) = desk.spool(add);
    assert!(done, "{said}");
    assert!(
        said.contains("Work goes to Pi, Goose until its provider"),
        "{said}"
    );
    let pool = desk.pool();
    for (part, old) in before.as_object().unwrap() {
        for (id, entry) in old.as_object().into_iter().flatten() {
            assert_eq!(&pool[part][id], entry, "{part}/{id}");
        }
    }
    let group = &pool["groups"]["pi"];
    assert_eq!(group["billing"], "subscription");
    assert!(group["limit"].is_null(), "{group}");
    let text = pool["resources"]["goose"]["command"].to_string();
    // It gets the folders that are there, of all that the table names.
    assert!(text.contains(r#""--keep","~/.config/goose","--keep","~/.local/share/goose","--""#));
    assert!(pool["resources"]["pi"].is_object());
    desk.refuses(add, "pi is already in the pool");
    assert_eq!(desk.pool(), pool);
}

#[test]
fn a_no_to_what_can_cost_money_can_become_a_yes() {
    let desk = Desk::new(&["pi", "goose"], &[".pi", ".config/goose"]);
    // Nobody is there to ask.
    let (done, said) = desk.spool("init new --connect pi,goose --project repo");
    assert!(done, "{said}");
    let later = "spool pool --connect pi,goose --may-cost-money";
    assert!(
        said.contains(later) && !said.contains("pool.json."),
        "{said}"
    );
    let (_, doctor) = desk.spool("--pool new/pool.json doctor --all-in");
    assert!(doctor.contains("requires --allow api"), "{doctor}");

    let before = desk.text();
    let told = desk.does("pool --connect pi --may-cost-money");
    let told = told["summary"].as_str().unwrap();
    assert!(
        told.contains("Work goes to Pi until its provider"),
        "{told}"
    );
    // One word is another one. Every other letter stays.
    let groups = before.find("\"groups\"").unwrap();
    let at = groups + before[groups..].find("\"pi\": {").unwrap();
    let after = before[at..].replacen("\"api\"", "\"subscription\"", 1);
    assert_eq!(desk.text(), before[..at].to_owned() + &after);
    assert_eq!(desk.pool()["groups"]["goose"]["billing"], "api");
    let (_, doctor) = desk.spool("--pool new/pool.json doctor --all-in");
    let doctor: Value = serde_json::from_str(&doctor).expect(&doctor);
    let blocked = |id: &str| doctor["resources"][id]["blocked"].clone();
    assert_eq!(blocked("goose"), "requires --allow api");
    assert!(!blocked("pi").to_string().contains("--allow"), "{doctor}");

    desk.does("pool --connect pi --may-cost-money");
    desk.keeps(
        "pool --connect goose --project repo",
        "goose is already in the pool. `spool pool --connect goose --may-cost-money` lets it",
    );
    desk.keeps(
        "pool --connect aider --may-cost-money",
        "aider is not in the pool yet, so name its --project too",
    );
    desk.keeps(
        "pool --connect codex --may-cost-money",
        "--may-cost-money is for agents whose bill nobody can see, not for codex",
    );
}

#[test]
fn all_in_asks_for_no_plan_where_none_is_read() {
    let desk = Desk::new(&["pi"], &[".pi"]);
    for more in ["", " --connect codex", " --connect codex,pi --project repo"] {
        desk.refuses(
            &format!("init new --all-in{more}"),
            "--all-in needs --track or --limit",
        );
    }
    desk.refuses(
        "init new --all-in --connect pi",
        "--connect pi needs --project REPOSITORY",
    );
    assert!(!desk.0.path().join("new").exists());
    let (done, said) = desk.spool("init new --all-in --connect pi --project repo");
    assert!(done, "{said}");
    assert_eq!(desk.pool()["groups"]["pi"]["billing"], "api");
}

/// The question can stand there for a while, and other windows change the pool.
#[test]
fn what_changed_in_the_pool_while_a_person_answers_stays() {
    let desk = Desk::new(&["goose"], &[".config/goose"]);
    assert!(desk.spool("init new").0);
    let script = r#"
import json, os, pty, sys
pid, screen = pty.fork()
if not pid:
    os.execv(sys.argv[1], sys.argv[1:])
said = b""
while b"[y/N]" not in said:
    said += os.read(screen, 4096)
pool = json.load(open("new/pool.json"))
name = sorted(pool["resources"])[0]
pool["resources"][name]["disabled"] = True
pool["groups"][pool["resources"][name]["group"]]["limit"] = 1
json.dump(pool, open("new/pool.json", "w"))
os.write(screen, b"y\n")
try:
    while more := os.read(screen, 4096):
        said += more
except OSError:
    pass  # So it ends on Linux.
print(name)
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) and said.decode())
"#;
    let root = desk.0.path();
    let out = Command::new("python3")
        .args(["-c", script, env!("CARGO_BIN_EXE_spool")])
        .args("--pool new/pool.json pool --connect goose --project repo".split(' '))
        .current_dir(root)
        .env("HOME", root.join("home"))
        .env("PATH", format!("{}/bin:/usr/bin:/bin", root.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let name = String::from_utf8(out.stdout).unwrap();
    let pool = desk.pool();
    let own = &pool["resources"][name.trim()];
    assert_eq!(own["disabled"], true, "{own}");
    let group = own["group"].as_str().unwrap();
    assert_eq!(pool["groups"][group]["limit"], 1);
    assert_eq!(pool["groups"]["goose"]["billing"], "subscription");
    assert!(pool["resources"]["goose"].is_object());
}

#[test]
fn who_changes_the_pool_while_an_agent_is_connected_loses_nothing() {
    let desk = Desk::new(
        &["pi", "goose"],
        &[".pi", ".config/goose", ".local/share/goose"],
    );
    assert!(desk.spool("init new").0);
    let root = desk.0.path();
    // Between reading the pool and writing it, Git is asked about the project.
    let at = root.display();
    let git = format!(
        "#!/bin/sh\ntouch '{at}/asked'\nfor i in $(seq 100); do\n[ -e '{at}/go' ] && break\n\
         sleep 0.1\ndone\nPATH=/usr/bin:/bin exec git \"$@\"\n"
    );
    fs::write(root.join("bin/git"), git).unwrap();
    fs::set_permissions(root.join("bin/git"), PermissionsExt::from_mode(0o755)).unwrap();
    let connect = |name: &str| {
        let add = format!("--pool new/pool.json pool --connect {name} --project repo");
        let mut spool = Command::new(env!("CARGO_BIN_EXE_spool"));
        spool.args(add.split(' ')).arg("--may-cost-money");
        spool.current_dir(root).env("HOME", root.join("home"));
        spool.env("PATH", format!("{}/bin:/usr/bin:/bin", root.display()));
        spool
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let both = ["pi", "goose"].map(connect);
    let end = Instant::now() + Duration::from_secs(15);
    while !root.join("asked").exists() {
        assert!(Instant::now() < end, "Git is not asked");
        thread::sleep(Duration::from_millis(20));
    }
    // The other one has read the pool by now, if nothing keeps it from that.
    thread::sleep(Duration::from_millis(500));
    // And a person saves it in an editor.
    let mut pool = desk.pool();
    let own = pool["resources"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    pool["resources"][&own]["disabled"] = json!(true);
    fs::write(root.join("new/pool.json"), pool.to_string()).unwrap();
    fs::write(root.join("go"), "").unwrap();
    for one in both {
        let out = one.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let pool = desk.pool();
    assert!(pool["resources"]["pi"].is_object() && pool["resources"]["goose"].is_object());
    assert_eq!(pool["resources"][&own]["disabled"], true);
}

#[test]
fn metas_plan_is_read_where_somebody_asks_for_it() {
    let folder = ".config/muse";
    let new = Desk::new(&["muse"], &[folder]);
    let (done, said) = new.spool("init new --track muse --connect muse --project repo");
    assert!(done && !said.contains("--allow api"), "{said}");
    assert!(said.contains("Work goes to Muse Code only while"), "{said}");
    let there = Desk::new(&["muse"], &[folder]);
    assert!(there.spool("init new").0);
    let add = "--pool new/pool.json pool --connect muse --track muse --project repo";
    let (done, said) = there.spool(add);
    assert!(done, "{said}");
    for desk in [new, there] {
        let pool = desk.pool();
        assert_eq!(
            pool["groups"]["muse"]["windows"],
            json!(["muse-short", "muse-week"])
        );
        let reader = pool["collectors"]["muse"]["command"].to_string();
        assert!(reader.contains(r#"new/usage.py","muse","--fetch","--map","window=muse-short","--map","weekly=muse-week"]"#), "{reader}");
        // Nothing was read yet, so it gets no work.
        let (_, said) = desk.spool("--pool new/pool.json doctor --json");
        let doctor: Value = serde_json::from_str(&said).expect(&said);
        assert_ne!(doctor["workers"]["muse"]["status"], "ready", "{said}");
    }
}

#[test]
fn it_says_what_is_missing_and_makes_nothing() {
    let desk = Desk::new(&["aider"], &[]);
    for (words, why) in [
        (
            "--connect muse --project repo",
            "Muse Code is not installed: there is no muse on your PATH. Get it at https://dev.meta.ai/",
        ),
        (
            "--connect aider --project repo",
            "Start aider once and sign in",
        ),
        ("--connect aider", "--connect aider needs --project"),
        (
            "--connect claude",
            "requires --track claude-cli and --all-in",
        ),
        (
            "--connect claude --project repo",
            "--project is for agents without --track or --limit",
        ),
        ("--connect nobody --project repo", "possible values: claude"),
    ] {
        desk.refuses(&format!("init new {words}"), why);
        assert!(!desk.0.path().join("new").exists(), "{words}");
    }
    desk.refuses(
        "init .",
        ". is there already, and a factory gets a new folder.",
    );
    assert!(desk.spool("init new").0);
    let pool = "--pool new/pool.json pool";
    for (words, why) in [
        (
            "--connect devin",
            "devin is connected when you make a factory",
        ),
        (
            "--connect codex --project repo",
            "with `spool pool --connect codex --track codex`",
        ),
        (
            "--connect codex",
            "`spool pool --connect codex --track codex`",
        ),
        ("--on codex", "`spool pool --connect codex --track codex`"),
        // With `--track grok` it would wait for a page in Chrome.
        ("--on grok", "`spool pool --connect grok --track grok-cli`"),
        (
            "--connect grok",
            "`spool pool --connect grok --track grok-cli`",
        ),
    ] {
        desk.refuses(&format!("{pool} {words}"), why);
    }
    // What it says is enough, for one that is there too.
    let again = "init new --all-in --track codex --connect codex";
    desk.refuses(again, "new is a factory already");
    assert!(
        desk.spool(&format!("{pool} --connect codex --track codex"))
            .0
    );
    desk.refuses(
        &format!("{pool} --connect codex --track codex"),
        "codex is connected already",
    );
}

#[test]
fn whoever_has_no_factory_yet_hears_what_makes_one_with_the_agents_that_are_here() {
    let desk = Desk::new(&["gemini", "cursor-agent"], &[]);
    let make = "spool init factory --connect cursor,gemini --project PATH";
    assert!(desk.spool("up").1.contains(make));
    desk.refuses("status", make);
    let desk = Desk::new(&["claude", "codex", "gemini"], &[]);
    let agents = "--track claude-cli,codex --connect claude,codex";
    desk.refuses("status", &format!("`spool init factory --all-in {agents}`"));
    let (done, said) = desk.spool("init new");
    let next = format!("spool pool {agents}");
    assert!(done && said.contains(&next), "{said}");
    let (_, said) = desk.spool("--pool new/pool.json doctor");
    assert!(said.contains(r#""resources":{}"#), "{said}");
    // What it says is enough.
    assert!(
        desk.spool(&format!("--pool new/pool.json {}", &next[6..]))
            .0
    );
    let (_, said) = desk.spool("--pool new/pool.json doctor --all-in");
    let why = "nobody has read yet how much is left of codex-short";
    assert!(said.contains(why), "{said}");

    // The first words of many people.
    for (typed, closest) in [
        ("connect codex", "spool pool --connect"),
        ("login", "spool access --sign-in"),
        ("sign-in", "spool access --sign-in"),
        ("version", "spool --version"),
        ("update", "spool upkeep self update"),
        ("work", "spool queue work"),
    ] {
        desk.refuses(typed, &format!(r#""closest":"{closest}""#));
    }
}

#[test]
fn a_factory_gets_a_plan_later_as_if_it_had_been_made_with_it() {
    let made = |words: &str| {
        let desk = Desk::new(&[], &[]);
        let (done, said) = desk.spool(&format!("init new {words}"));
        assert!(done, "{said}");
        desk
    };
    // Each has a path of its own in it.
    let read = |desk: &Desk| {
        let root = desk.0.path().canonicalize().unwrap();
        let pool = desk.pool().to_string();
        serde_json::from_str::<Value>(&pool.replace(root.to_str().unwrap(), "")).unwrap()
    };
    let both = "--all-in --track claude-cli,codex --connect claude,codex";
    let whole = made(both);
    let files = |desk: &Desk| {
        let root = desk.0.path().join("new");
        ["claude-usage/read.mjs", "claude-usage/package.json"]
            .map(|name| fs::read_to_string(root.join(name)).unwrap())
    };
    for (first, then, track) in [
        (
            "--all-in --track claude-cli --connect claude",
            "codex",
            "codex",
        ),
        (
            "--all-in --track codex --connect codex",
            "claude",
            "claude-cli",
        ),
        (
            "--track claude-cli,codex",
            "claude,codex",
            "claude-cli,codex",
        ),
    ] {
        let desk = made(first);
        let path = desk.0.path().join("new/pool.json");
        let mut own = desk.pool();
        own["resources"]["mini-codex"]["host"] = json!("other");
        fs::write(&path, own.to_string()).unwrap();
        let add = format!("--pool new/pool.json pool --connect {then} --track {track}");
        let (done, said) = desk.spool(&add);
        assert!(done && said.contains(r#""contacted":false"#), "{said}");
        assert_eq!(said.contains("npm ci"), first.contains("track codex"));

        let mut now = read(&desk);
        // What a person changed stays.
        assert_eq!(now["resources"]["mini-codex"]["host"], "other");
        now["resources"]["mini-codex"]["host"] = json!("spool-mini");
        // Nobody works with this one, so it is as `init` leaves it without `--all-in`.
        now["resources"]["glm"] = read(&whole)["resources"]["glm"].clone();
        assert_eq!(now, read(&whole), "{first}");
        assert_eq!(files(&desk), files(&whole));
    }
    // More models of a plan that works already, which goes on.
    let whole = made("--all-in --track claude-cli,fable --connect claude,opus,fable");
    let desk = made("--all-in --track claude-cli --connect claude");
    for add in [
        "--connect opus --track claude-cli",
        "--connect fable --track claude-cli,fable",
    ] {
        let (done, said) = desk.spool(&format!("--pool new/pool.json pool {add}"));
        assert!(done, "{said}");
    }
    assert_eq!(read(&desk), read(&whole));
    let (done, said) = desk.spool("--pool new/pool.json pool --connect opus --track claude-cli");
    assert!(
        !done && said.contains("opus is connected already"),
        "{said}"
    );
    // The new model keeps the folder of the plan that already works.
    let desk = made("--all-in --track claude-cli --connect claude");
    let path = desk.0.path().join("new/pool.json");
    let mut pool = desk.pool();
    pool["resources"]["claude"]["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    pool["collectors"]["claude"]["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    fs::write(&path, pool.to_string()).unwrap();
    let (done, said) = desk.spool("--pool new/pool.json pool --connect opus --track claude-cli");
    assert!(done, "{said}");
    let pool = desk.pool();
    assert_eq!(
        pool["resources"]["opus"]["env"],
        json!(["HOME", "CLAUDE_CONFIG_DIR"])
    );
    assert_eq!(
        pool["collectors"]["claude"]["env"],
        json!(["HOME", "CLAUDE_CONFIG_DIR"])
    );
    // An absolute `env` still names the folder of that plan.
    let desk = made("--all-in --track claude-cli --connect claude");
    let path = desk.0.path().join("new/pool.json");
    let mut pool = desk.pool();
    let folder = desk.0.path().join("home/second");
    fs::create_dir_all(&folder).unwrap();
    let mut command = vec![
        json!("/usr/bin/env"),
        json!(format!("CLAUDE_CONFIG_DIR={}", folder.display())),
    ];
    command.extend(
        pool["resources"]["claude"]["command"]
            .as_array()
            .unwrap()
            .clone(),
    );
    pool["resources"]["claude"]["command"] = json!(command);
    pool["resources"]["claude"]["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    pool["collectors"]["claude"]["env"] = json!(["HOME", "CLAUDE_CONFIG_DIR"]);
    fs::write(&path, pool.to_string()).unwrap();
    let (done, said) = desk.spool("--pool new/pool.json pool --connect opus --track claude-cli");
    assert!(done, "{said}");
    let pool = desk.pool();
    let command = pool["resources"]["opus"]["command"].as_array().unwrap();
    assert_eq!(command[0], "/usr/bin/env", "{command:?}");
    assert_eq!(
        command[1],
        format!("CLAUDE_CONFIG_DIR={}", folder.display()),
        "{command:?}"
    );
}

#[test]
fn a_factory_that_was_moved_says_so_until_its_file_has_the_new_place() {
    let desk = Desk::new(&[], &[]);
    let (done, said) = desk.spool("init new --all-in --track codex --connect codex");
    assert!(done, "{said}");
    let root = desk.0.path().canonicalize().unwrap();
    let mut own = desk.pool();
    own["groups"]["codex"]["name"] = json!("Mine");
    // Whatever another computer has there, and what a person wrote, stays.
    own["resources"]["mini-codex"]["command"][1] = json!(root.join("new/worker.py"));
    own["resources"]["ollama"]["command"][5] = json!(root.join("new/gone.gguf"));
    fs::write(root.join("new/pool.json"), own.to_string()).unwrap();
    fs::rename(root.join("new"), root.join("there")).unwrap();

    let why = format!(
        "This factory was moved from {}.",
        root.join("new").display()
    );
    let how = "`spool pool --moved`";
    let pool = "--pool there/pool.json";
    for asked in [
        "status",
        "doctor --all-in",
        "usage --refresh",
        "plan there/mission.json --all-in",
        "queue add there/mission.json --id first",
    ] {
        let (_, said) = desk.spool(&format!("{pool} {asked}"));
        assert!(said.contains(&why) && said.contains(how), "{asked}: {said}");
        assert!(!said.contains("did not say why"), "{asked}: {said}");
    }
    for asked in ["--on codex", "--connect claude --track claude-cli"] {
        desk.refuses(&format!("{pool} pool {asked}"), &why);
        assert!(!root.join("new").exists(), "{asked}");
    }

    let file = |name: &str| fs::read_to_string(root.join("there").join(name)).unwrap();
    let read = |text: String| serde_json::from_str::<Value>(&text).unwrap();
    let mission = read(file("mission.json"));
    let (done, said) = desk.spool(&format!("{pool} pool --moved"));
    assert!(done && said.contains("The app asks once"), "{said}");
    for id in ["codex", "claude", "ollama"] {
        own["resources"][id]["command"][2] = json!(root.join("there/worker.py"));
    }
    for name in [
        "local",
        "grok",
        "agy",
        "devin",
        "glm",
        "openai",
        "anthropic",
    ] {
        own["resources"][name]["command"][2] = json!(root.join("there/worker.py"));
    }
    own["collectors"]["codex"]["command"][2] = json!(root.join("there/usage.py"));
    assert_eq!(read(file("pool.json")), own);
    let mut settled = mission.clone();
    settled["verify"][3] = json!(root.join("there/check.py"));
    settled["verify_files"][0] = json!(root.join("there/check.py"));
    assert_eq!(read(file("mission.json")), settled);

    let (done, said) = desk.spool(&format!("{pool} pool --moved"));
    assert!(done && said.contains("Nothing was changed"), "{said}");
    let add = format!("{pool} pool --connect claude --track claude-cli");
    assert!(desk.spool(&add).0);
    assert!(root.join("there/claude-usage/read.mjs").exists() && !root.join("new").exists());
    assert!(!desk.spool(&format!("{pool} status")).1.contains(how));

    // What a file does not have is not put there, and one without such a path stays.
    let desk = Desk::new(&[], &[]);
    assert!(desk.spool("init new").0);
    let file = |name: &str| fs::read_to_string(desk.0.path().join(name)).unwrap();
    let mut mission = read(file("new/mission.json"));
    mission["verify"] = json!(["true"]);
    mission.as_object_mut().unwrap().remove("verify_files");
    fs::write(desk.0.path().join("new/mission.json"), mission.to_string()).unwrap();
    fs::rename(desk.0.path().join("new"), desk.0.path().join("there")).unwrap();
    assert!(desk.spool(&format!("{pool} pool --moved")).0);
    assert_eq!(file("there/mission.json"), mission.to_string());
    assert_eq!(read(file("there/pool.json")).get("collectors"), None);
    assert!(desk.spool(&format!("{pool} doctor")).0);
}

#[test]
fn a_mission_is_told_of_a_moved_factory_only_while_that_helps() {
    let desk = Desk::new(&[], &[]);
    assert!(desk.spool("init new").0);
    let root = desk.0.path().canonicalize().unwrap();
    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap()
    };
    let write = |name: &str, value: &Value| fs::write(root.join(name), value.to_string()).unwrap();
    // One of a person's own with the check of the factory, and one of a project that has a
    // check of this name itself.
    let mut mine = read("new/mission.json");
    mine["goal"] = json!("Fix free_slots.");
    write("new/mine.json", &mine);
    fs::create_dir(root.join("proj")).unwrap();
    fs::write(root.join("proj/check.py"), "").unwrap();
    let mut own = mine.clone();
    own.as_object_mut().unwrap().remove("verify_files");
    own["verify"] = json!(["python3", root.join("proj/check.py")]);
    write("new/own.json", &own);
    let (moved, how) = ("This factory was moved from", "`spool pool --moved`");
    let [new, there] = ["new", "there"].map(|at| format!("--pool {at}/pool.json"));

    // Only the project has another name now.
    fs::rename(root.join("proj"), root.join("project")).unwrap();
    let (done, said) = desk.spool(&format!("{new} queue add new/own.json --id first"));
    assert!(done, "{said}");
    // Nor does the mission of the factory get another check than its own.
    write("new/mission.json", &own);
    let (done, said) = desk.spool(&format!("{new} pool --moved"));
    assert!(done && said.contains("Nothing was changed"), "{said}");
    assert_eq!(read("new/mission.json"), own);

    fs::rename(root.join("new"), root.join("there")).unwrap();
    let why = format!("{moved} {}. {how}", root.join("new").display());
    desk.refuses(
        &format!("{there} queue add there/mine.json --id second"),
        &why,
    );
    let (done, said) = desk.spool(&format!("{there} queue add there/own.json --id third"));
    assert!(done, "{said}");
    assert!(desk.spool(&format!("{there} pool --moved")).0);
    assert_eq!(read("there/mission.json"), own);
    // The pool is right now. What is left to correct stands in that mission.
    let (done, said) = desk.spool(&format!("{there} queue add there/mine.json --id second"));
    let gone = format!("cannot find {}", root.join("new/check.py").display());
    assert!(
        !done && said.contains(&gone) && !said.contains(how),
        "{said}"
    );
    mine["verify"][3] = json!(root.join("there/check.py"));
    mine["verify_files"][0] = mine["verify"][3].clone();
    write("there/mine.json", &mine);
    let (done, said) = desk.spool(&format!("{there} queue add there/mine.json --id second"));
    assert!(done, "{said}");
}

#[test]
fn a_factory_that_was_moved_asks_for_its_new_place_and_not_to_start_the_agents() {
    let desk = Desk::new(&[], &[]);
    let root = desk.0.path().canonicalize().unwrap();
    assert!(
        desk.spool("init new --all-in --track codex --connect codex")
            .0
    );
    let add = "--pool new/pool.json queue add new/mission.json --id first";
    assert!(desk.spool(add).0);
    let asks = |pool: &str| {
        let (done, said) = desk.spool(&format!("--pool {pool} inbox"));
        assert!(done, "{said}");
        let all = serde_json::from_str::<Value>(&said).unwrap()["entries"].take();
        all.as_array().unwrap().clone()
    };
    let kinds = |pool: &str| -> Vec<String> {
        let kind = |e: &Value| e["kind"].as_str().unwrap().to_owned();
        asks(pool).iter().map(kind).collect()
    };
    assert_eq!(kinds("new/pool.json"), ["start"]);
    fs::rename(root.join("new"), root.join("there")).unwrap();
    let pool = "there/pool.json";
    // To start them, or to let them begin new jobs, helps nobody before that.
    assert_eq!(kinds(pool), ["moved"]);
    assert!(desk.spool(&format!("--pool {pool} queue pause")).0);
    assert_eq!(kinds(pool), ["moved"]);
    let entry = asks(pool).remove(0);
    assert_eq!(
        entry["ask"],
        "This factory was moved. Write its new place into its pool file?"
    );
    assert_eq!(
        (&entry["waiting"], &entry["answers"][0]["away"]),
        (&json!(1), &json!(false))
    );
    let id = entry["id"].as_str().unwrap();
    let (done, said) = desk.spool(&format!("--pool {pool} inbox answer {id} 1"));
    assert!(done && said.contains("names the new place"), "{said}");
    let own = fs::read_to_string(root.join(pool)).unwrap();
    assert!(!own.contains(root.join("new/").to_str().unwrap()), "{own}");
    assert_eq!(kinds(pool), ["paused"]);
}

/// Each worker in the cloud with what only a person knows, how it is paid, its key and
/// where that may go. Codex needs none.
const CLOUD: [[&str; 5]; 4] = [
    [
        "claude-cloud",
        "--routine trig_01Ab-c",
        "subscription",
        "CLAUDE_ROUTINE_TOKEN",
        "api.anthropic.com",
    ],
    [
        "codex-cloud",
        "--environment asenvcfg_7",
        "subscription",
        "HOME",
        "",
    ],
    [
        "devin-cloud",
        "--organization org-12ab --most-acus 5",
        "credit",
        "DEVIN_API_KEY",
        "api.devin.ai",
    ],
    [
        "grok-cloud",
        "",
        "credit",
        "GROK_BUILD_API_KEY",
        "api.cursor.com",
    ],
];

/// A computer with a `codex` that writes down each call, and a new factory.
fn cloudy(init: &str) -> Desk {
    let desk = Desk::new(&["codex"], &[]);
    let calls = desk.0.path().join("calls");
    let codex = format!(
        "#!/bin/sh\necho \"$@\" >> {}\ncat > /dev/null\necho '{}'\n",
        calls.display(),
        r#"{"type":"thread.started","thread_id":"task_1"}"#
    );
    desk.write("bin/codex", &codex);
    let (done, said) = desk.spool(&format!("init new{init}"));
    assert!(done, "{said}");
    desk
}

#[test]
fn a_session_in_the_cloud_of_each_maker_is_connected_with_one_command() {
    const SECRET: &str = "made-up-secret-0123";
    for [id, own, billing, key, host] in CLOUD {
        let desk = cloudy("");
        let before = desk.text();
        let connect = format!("pool --connect {id} {own} --limit 7").replace("  ", " ");
        let said = desk.does(&connect);
        assert_eq!(said["contacted"], false);
        let summary = said["summary"].as_str().unwrap();
        for part in [
            "Nothing has started or left this computer",
            "at most 7 sessions in all",
            &format!("\n  \"cloud\": [\"{id}\"]\n"),
            "\n  spool improve run improve.json --plan\n",
        ] {
            assert!(summary.contains(part), "{part} is missing in {summary}");
        }

        // All that was there is there, and nothing but one group and one worker is new.
        let (mut pool, old) = (desk.pool(), serde_json::from_str::<Value>(&before).unwrap());
        let group = pool["groups"].as_object_mut().unwrap().remove(id);
        let worker = pool["resources"].as_object_mut().unwrap().remove(id);
        assert_eq!(pool, old);
        assert_eq!(
            group.unwrap(),
            json!({"billing":billing,"slots":1,"limit":7})
        );
        let provider = id.strip_suffix("-cloud").unwrap();
        let script = desk.0.path().canonicalize().unwrap().join("new/hosted.py");
        let mut command = vec![json!("python3"), json!("-I"), json!("-S"), json!(script)];
        command.push(json!(provider));
        command.extend(own.split(' ').filter(|w| !w.is_empty()).map(|w| json!(w)));
        assert_eq!(
            worker.unwrap(),
            json!({"group":id,"units":1,"context_bytes":65536,"probe":true,
                "env":[key],
                "target":{"kind":"hosted_session","provider":provider},"command":command})
        );

        // The doctor says the same, and how to keep the key.
        let doctor = format!("doctor --live --allow {billing}");
        let seen = desk.does(&doctor)["sessions"][id].take();
        assert_eq!(
            (&seen["can_start"], &seen["why"]),
            (&said["can_start"], &said["why"])
        );
        if host.is_empty() {
            assert_eq!(seen["can_start"], true, "{seen}");
        } else {
            let how = format!("`spool vault set {key} --for {host}`");
            assert!(seen["why"].as_str().unwrap().contains(&how), "{seen}");
            assert!(summary.contains(&how), "{summary}");
        }
        // With the key its adapter agrees with all that was written.
        let keys: &[(&str, &str)] = if host.is_empty() {
            &[]
        } else {
            &[(key, SECRET)]
        };
        let words = format!("--pool new/pool.json {doctor}");
        let (_, ready) = desk.with(&words, keys);
        assert!(!ready.contains(SECRET), "{ready}");
        let ready: Value = serde_json::from_str(&ready).unwrap();
        assert_eq!(ready["sessions"][id]["can_start"], true, "{ready}");
        assert_eq!(
            ready["resources"][id]["observation"]["evidence"], "worker_ready",
            "{ready}"
        );

        // Twice is the same as once, also where the key is there.
        let after = desk.text();
        let words = format!("--pool new/pool.json {connect}");
        let (done, again) = desk.with(&words, keys);
        assert!(done && !again.contains(SECRET), "{again}");
        let again: Value = serde_json::from_str(&again).unwrap();
        assert_eq!(again["can_start"], true, "{again}");
        assert!(
            again["summary"]
                .as_str()
                .unwrap()
                .contains("nothing changed")
        );
        assert_eq!(desk.text(), after);
        desk.keeps(
            &connect.replace("--limit 7", "--limit 8"),
            "with another limit",
        );

        desk.does(&format!("pool --disconnect {id}"));
        assert_eq!(desk.text(), before);
        desk.keeps(
            &format!("pool --disconnect {id}"),
            &format!("unknown worker {id}"),
        );
        assert!(!desk.0.path().join("calls").exists(), "{id} was asked");
    }
}

#[test]
fn a_connected_session_is_started_with_the_words_in_the_pool() {
    let desk = cloudy("");
    desk.does("pool --connect codex-cloud --environment asenvcfg_7 --limit 7");
    let command = desk.pool()["resources"]["codex-cloud"]["command"].take();
    let words: Vec<String> = serde_json::from_value(command).unwrap();
    let job = json!({"folder":desk.0.path().join("jobs"),"job":"one","task":"Repair it.",
        "remote":"https://github.com/acme/app.git"});
    desk.write("job.json", &job.to_string());
    let out = Command::new(&words[0])
        .args(&words[1..])
        .arg("start")
        .stdin(fs::File::open(desk.0.path().join("job.json")).unwrap())
        .env(
            "PATH",
            format!("{}/bin:/usr/bin:/bin", desk.0.path().display()),
        )
        .output()
        .unwrap();
    let said: Value = serde_json::from_slice(&out.stdout).expect("an answer");
    assert_eq!(
        (&said["state"], &said["id"]),
        (&json!("started"), &json!("task_1"))
    );
    let calls = fs::read_to_string(desk.0.path().join("calls")).unwrap();
    assert!(calls.contains("--cloud --env asenvcfg_7"), "{calls}");
}

/// Written by a person, in an order and in lines of their own, with a session that they
/// connected by hand.
const BY_HAND: &str = r#"{
    "default": "solo",   "version": 1,

    "resources": {
        "small": {"command": ["/opt/tools/worker"], "group": "laptop", "units": 1, "context_bytes": 32768},
        "own-cloud": { "group": "own-cloud", "units": 1, "context_bytes": 9000, "probe": true,
            "target": {"provider": "grok", "kind": "hosted_session"}, "env": ["GROK_BUILD_API_KEY"],
            "command": ["python3", "/opt/tools/hosted.py", "grok", "--model", "own"] }
    },
    "groups": {
        "own-cloud": {"slots": 2, "billing": "credit", "limit": 40},
        "laptop": {"slots": 1, "billing": "local", "name": "My desk", "spare": false}
    },
    "actions": {"solo": {"writer": "small"}},
    "storage": {"local": {"caches": ["~/caches/mine"]}}
}
"#;

#[test]
fn a_pool_written_by_hand_keeps_every_letter() {
    let desk = Desk::new(&["pi"], &[".pi"]);
    fs::create_dir(desk.0.path().join("new")).unwrap();
    desk.write("new/pool.json", BY_HAND);
    let here = |name: &str| desk.0.path().join("new").join(name).exists();
    desk.keeps("pool --connect grok-cloud", "needs a `limit`");
    assert!(!here("hosted.py"), "a refusal writes nothing");
    desk.does("pool --connect grok-cloud --limit 3");
    // The adapter came along with what it needs, and works.
    assert!(here("hosted.py") && here("runtime.py") && !here("worker.py"));
    let (_, said) = desk.with(
        "--pool new/pool.json doctor --live --allow credit",
        &[("GROK_BUILD_API_KEY", "made-up-secret")],
    );
    let seen: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(seen["sessions"]["grok-cloud"]["can_start"], true, "{seen}");

    let text = desk.text();
    let mut rest = text.lines();
    for line in BY_HAND.lines() {
        let same = |new: &str| new.trim_end_matches(',') == line.trim_end_matches(',');
        assert!(rest.any(same), "{line} is gone or elsewhere in {text}");
    }
    desk.keeps("pool --disconnect small", "`spool pool --off small`");
    desk.does("pool --disconnect grok-cloud");
    assert_eq!(desk.text(), BY_HAND);
    // One that a person connected goes in the same way, by its own name.
    desk.does("pool --disconnect own-cloud");
    let left = desk.pool();
    assert_eq!(left["groups"].as_object().unwrap().len(), 1, "{left}");
    assert!(
        desk.text()
            .contains(r#""name": "My desk", "spare": false}"#)
    );

    // An agent of this computer is put in with the same care.
    let worker = r#""command": ["python3", "-I", "/opt/tools/worker.py", "codex"]"#;
    let text = BY_HAND.replace(r#""command": ["/opt/tools/worker"]"#, worker);
    desk.write("new/pool.json", &text);
    desk.does("pool --connect pi --project repo --may-cost-money");
    let new = desk.text();
    let start = text.find("\n    },\n    \"groups\"").unwrap();
    assert_eq!(new[..start], text[..start]);
    assert!(new.contains(r#""storage": {"local": {"caches": ["~/caches/mine"]}}"#));
}

#[test]
fn a_session_in_the_cloud_is_refused_until_a_person_said_all_of_it() {
    let desk = cloudy("");
    let limit = "It is paid for each use, so its group needs a `limit` in the pool. Say the most \
                 sessions that it may start in all, such as --limit";
    for (words, why) in [
        ("claude-cloud", "claude-cloud needs --routine trig_ID"),
        ("codex-cloud --limit 5", "needs --environment asenvcfg_ID"),
        ("devin-cloud --most-acus 5", "needs --organization org-ID"),
        (
            "devin-cloud --organization org-1 --limit 5",
            "needs --most-acus N",
        ),
        ("devin-cloud --organization org-1 --most-acus 5", limit),
        ("grok-cloud", limit),
        // The pool of this factory reads no plan, and then nothing else would end it.
        (
            "claude-cloud --routine trig_1",
            "nothing in the pool says what is left of this plan of Claude",
        ),
        ("grok-cloud --limit 0", "0 is not in 1.."),
        ("grok-cloud --limit 4294967295", "is not in 1.."),
        (
            "grok-cloud --limit 5 --routine trig_1",
            "--routine is not for grok-cloud",
        ),
        (
            "claude-cloud --routine trig_1 --limit 5 --account claude",
            "and the pool has none",
        ),
        (
            "claude-cloud,grok-cloud --limit 5",
            "one session in the cloud",
        ),
        ("pi --project repo --limit 5", "one session in the cloud"),
        (
            "grok-cloud --limit 5 --project repo",
            "grok-cloud takes no --project",
        ),
    ] {
        desk.keeps(&format!("pool --connect {words}"), why);
    }
    // A key in the place of an ID goes nowhere, and nobody reads it in the answer.
    for words in [
        "claude-cloud --limit 5 --routine",
        "codex-cloud --limit 5 --environment",
        "devin-cloud --limit 5 --most-acus 5 --organization",
    ] {
        for value in ["cog_made_up_secret", "trig_made/up?secret", "org-a.secret"] {
            let words = format!("--pool new/pool.json pool --connect {words} {value}");
            let (done, said) = desk.spool(&words);
            assert!(!done && said.contains("never a key"), "{words}: {said}");
            assert!(!said.contains("secret"), "{said}");
        }
    }
    // Without its program nothing could start one.
    fs::remove_file(desk.0.path().join("bin/codex")).unwrap();
    desk.keeps(
        "pool --connect codex-cloud --environment asenvcfg_7 --limit 5",
        "Codex is not installed",
    );

    // What a person calls so stays theirs.
    for part in ["resources", "groups"] {
        let desk = cloudy("");
        let mut pool = desk.pool();
        pool[part]["grok-cloud"] = pool[part]["grok"].clone();
        desk.write("new/pool.json", &pool.to_string());
        desk.keeps(
            "pool --connect grok-cloud --limit 5",
            "something else with the name grok-cloud",
        );
    }
    let desk = cloudy("");
    desk.does("pool --connect claude-cloud --routine trig_1 --limit 5");
    desk.keeps(
        "pool --connect claude-cloud --routine trig_2 --limit 5",
        "`spool pool --disconnect claude-cloud`",
    );
}

#[test]
fn a_session_on_a_plan_starts_only_while_something_is_left_of_it() {
    let desk = cloudy(" --all-in --track claude-cli,codex,grok-cli,devin-max-cli");
    for (words, windows) in [
        (
            "claude-cloud --routine trig_1",
            json!(["claude-short", "claude-week"]),
        ),
        (
            "codex-cloud --environment asenvcfg_7",
            json!(["codex-short", "codex-week"]),
        ),
        (
            "devin-cloud --organization org-1 --most-acus 5 --limit 5",
            json!(["devin-max-week"]),
        ),
        // Where it can cost money, an estimate is no limit.
        ("grok-cloud --limit 5", json!(null)),
    ] {
        let said = desk.does(&format!("pool --connect {words}"));
        let id = said["connected"][0].as_str().unwrap();
        let group = desk.pool()["groups"][id].take();
        assert_eq!(group["windows"], windows, "{group}");
        let limit = words.contains("--limit").then_some(5);
        assert_eq!(group["limit"], json!(limit), "{group}");
        let summary = said["summary"].as_str().unwrap();
        let left = summary.contains("only while something is left of `");
        assert_eq!(left, windows.is_array(), "{summary}");
        // Nobody read them yet, and there is no key, so it would start none.
        assert_eq!(said["can_start"], false, "{said}");
    }
    desk.does("pool --disconnect claude-cloud");

    // With two accounts nobody but the person knows whose plan it is.
    let mut pool = desk.pool();
    for part in ["groups", "resources", "actions"] {
        pool[part]["second"] = pool[part]["claude"].clone();
    }
    pool["resources"]["second"]["group"] = json!("second");
    pool["actions"]["second"]["writer"] = json!("second");
    pool["groups"]["second"]["windows"] = json!(["second-week"]);
    pool["windows"]["second-week"] = pool["windows"]["claude-week"].clone();
    desk.write("new/pool.json", &pool.to_string());
    let connect = "pool --connect claude-cloud --routine trig_1";
    desk.keeps(connect, "--account: claude or second");
    desk.keeps(
        &format!("{connect} --account codex"),
        "that Spool reads: claude or second",
    );
    desk.does(&format!("{connect} --account second"));
    let group = desk.pool()["groups"]["claude-cloud"].take();
    assert_eq!(group["windows"], json!(["second-week"]));
    let after = desk.text();
    for again in [connect, &format!("{connect} --account second")] {
        desk.does(again);
        assert_eq!(desk.text(), after);
    }
    desk.keeps(
        &format!("{connect} --account claude"),
        "another limit or account",
    );
}

#[test]
fn a_session_that_may_still_work_keeps_its_worker() {
    let desk = cloudy("");
    desk.does("pool --connect grok-cloud --limit 5");
    fs::create_dir_all(desk.0.path().join("new/.spool")).unwrap();
    let later = 4_000_000_000_u64;
    let open =
        json!({"spent":{"grok-cloud":5},"pending":{},"sessions":{"job":["grok-cloud", later]}});
    desk.write("new/.spool/capacity.json", &open.to_string());
    desk.keeps("pool --disconnect grok-cloud", "may still work");
    desk.does("pool --off grok-cloud");
    let ended = json!({"spent":{"grok-cloud":5},"pending":{}});
    desk.write("new/.spool/capacity.json", &ended.to_string());

    // The group stays with whoever else is in it, and so does what an action names.
    let mut pool = desk.pool();
    pool["resources"]["other-cloud"] = pool["resources"]["grok-cloud"].clone();
    pool["resources"]["other-cloud"]["command"][3] = json!("/opt/tools/hosted.py");
    pool["actions"]["far"] = json!({"writer":"grok-cloud"});
    desk.write("new/pool.json", &pool.to_string());
    desk.keeps(
        "pool --disconnect grok-cloud",
        "something else in the pool needs it",
    );
    pool["actions"].as_object_mut().unwrap().remove("far");
    desk.write("new/pool.json", &pool.to_string());
    desk.does("pool --disconnect grok-cloud");
    assert!(desk.pool()["groups"]["grok-cloud"].is_object());
    desk.does("pool --disconnect other-cloud");

    // What it has spent of the limit stays spent.
    let said = desk.does("pool --connect grok-cloud --limit 5");
    let (_, said_with_key) = desk.with(
        "--pool new/pool.json pool --connect grok-cloud --limit 5",
        &[("GROK_BUILD_API_KEY", "made-up-secret")],
    );
    assert_eq!(said["can_start"], false);
    assert!(said_with_key.contains("is used up"), "{said_with_key}");
}

/// Cloud session routes the factory can list. Jules is left out.
const ROUTES: [&str; 6] = ["codex", "claude", "devin", "grok", "antigravity", "gemini"];

fn local_command(route: &str) -> Value {
    match route {
        "antigravity" => json!(["python3", "worker.py", "agy", "--allow-remote"]),
        "gemini" => json!([
            "python3",
            "worker.py",
            "acp",
            "--allow-remote",
            "--",
            "gemini",
            "--acp"
        ]),
        other => json!(["python3", "worker.py", other, "--allow-remote"]),
    }
}

fn hosted_provider(route: &str) -> &str {
    if route == "antigravity" { "agy" } else { route }
}

/// A pool that starts a marker if any worker command runs.
fn session_pool(route: Option<&str>, state: Option<&str>) -> Value {
    let mut groups = json!({"here": {"billing": "local", "slots": 1}});
    let mut resources = json!({
        "here": {
            "group": "here",
            "units": 1,
            "context_bytes": 9,
            "command": ["python3", "worker.py", "ollama", "--model", "none"]
        }
    });
    if let (Some(route), Some(state)) = (route, state) {
        let billing = if state == "hosted_session" {
            "subscription"
        } else {
            "local"
        };
        groups[route] = json!({"billing": billing, "slots": 1});
        let mut worker = json!({
            "group": route,
            "units": 1,
            "context_bytes": 9,
            "command": if state == "hosted_session" {
                json!(["python3", "hosted.py", hosted_provider(route)])
            } else {
                local_command(route)
            }
        });
        if state == "hosted_session" {
            worker["probe"] = json!(true);
            worker["target"] = json!({
                "kind": "hosted_session",
                "provider": hosted_provider(route)
            });
        }
        resources[route] = worker;
    }
    json!({
        "version": 1,
        "default": "work",
        "actions": {"work": {"writer": "here"}},
        "groups": groups,
        "resources": resources
    })
}

fn write_starters(desk: &Desk) {
    for name in ["worker.py", "hosted.py"] {
        fs::write(
            desk.0.path().join(name),
            "from pathlib import Path\nPath('started').write_text('ran')\n",
        )
        .unwrap();
    }
}

fn listed(desk: &Desk) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["providers"])
        .current_dir(desk.0.path())
        .env_clear()
        .env("HOME", desk.0.path().join("home"))
        .env(
            "PATH",
            format!("{}/bin:/usr/bin:/bin", desk.0.path().display()),
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn every_cloud_session_route_says_whether_it_is_set_up() {
    for route in ROUTES {
        for state in ["hosted_session", "local", "none"] {
            let desk = Desk::new(&[], &[]);
            write_starters(&desk);
            let pool = if state == "none" {
                session_pool(None, None)
            } else {
                session_pool(Some(route), Some(state))
            };
            fs::write(desk.0.path().join("pool.json"), pool.to_string()).unwrap();
            let report = listed(&desk);
            let sessions = report["sessions"].as_object().expect("sessions");
            assert_eq!(sessions.len(), ROUTES.len(), "{report}");
            assert!(sessions.get("jules").is_none(), "{report}");
            for name in ROUTES {
                let want = if name == route { state } else { "none" };
                assert_eq!(sessions[name], want, "{route} {state}: {report}");
            }
            assert!(
                !desk.0.path().join("started").exists(),
                "{route} {state} started a command"
            );
        }
    }
}

#[test]
fn a_hosted_session_worker_outranks_a_local_one_and_jules_is_left_out() {
    let desk = Desk::new(&[], &[]);
    write_starters(&desk);
    let mut pool = session_pool(Some("claude"), Some("hosted_session"));
    pool["groups"]["claude-cli"] = json!({"billing": "local", "slots": 1});
    pool["resources"]["claude-cli"] = json!({
        "group": "claude-cli",
        "units": 1,
        "context_bytes": 9,
        "command": local_command("claude")
    });
    pool["groups"]["jules"] = json!({"billing": "subscription", "slots": 1});
    pool["resources"]["jules"] = json!({
        "group": "jules",
        "units": 1,
        "context_bytes": 9,
        "probe": true,
        "target": {"kind": "hosted_session", "provider": "jules"},
        "command": ["python3", "hosted.py", "jules"]
    });
    fs::write(desk.0.path().join("pool.json"), pool.to_string()).unwrap();
    let report = listed(&desk);
    assert_eq!(report["sessions"]["claude"], "hosted_session", "{report}");
    assert!(report["sessions"].get("jules").is_none(), "{report}");
    assert!(!desk.0.path().join("started").exists());
}

#[test]
fn a_loop_with_one_account_names_an_agent_that_is_here_to_judge() {
    let desk = Desk::new(&["pi", "goose"], &[".pi", ".config/goose"]);
    assert!(desk.spool("init new --connect pi --project repo").0);
    desk.write("repo/mean.py", "def mean(rows): return 0\n");
    desk.write("repo/check.py", "import mean\n");
    desk.git("add .");
    desk.git("commit -q -m More");
    let program = json!({"version":1,"repo":"../repo","aim":"Small, exact sums.","budget":9,
        "timeout_ms":30000,"areas":[{"id":"mean","files":["mean.py"],"tests":["check.py"],
        "test":["python3","check.py"]}]});
    desk.write("new/improve.json", &program.to_string());
    let plan = "--pool new/pool.json improve run new/improve.json --plan";
    let repo = desk.0.path().join("repo").canonicalize().unwrap();
    let goose = format!(
        "enable workers on at least two. `spool pool --connect goose --project {}` adds one",
        repo.display()
    );
    desk.refuses(plan, &goose);
    // One whose limits Spool can read comes first.
    for (name, track) in [("claude", "claude-cli"), ("codex", "codex")] {
        fs::copy(
            desk.0.path().join("bin/pi"),
            desk.0.path().join("bin").join(name),
        )
        .unwrap();
        let first = format!("`spool pool --connect {name} --track {track}` adds one");
        desk.refuses(plan, &first);
    }
    // With nothing else here, it says what most people can get.
    for name in ["claude", "codex", "goose"] {
        fs::remove_file(desk.0.path().join("bin").join(name)).unwrap();
    }
    desk.refuses(plan, "`spool pool --connect codex --track codex` adds one");
    // And what it named before is enough.
    desk.write("bin/goose", "");
    let goose_at = desk.0.path().join("bin/goose");
    fs::set_permissions(goose_at, PermissionsExt::from_mode(0o755)).unwrap();
    desk.does(&format!(
        "pool --connect goose --project {}",
        repo.display()
    ));
    let (_, said) = desk.spool(plan);
    assert!(
        said.contains("this repository has no checks.json"),
        "{said}"
    );
}

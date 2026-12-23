//! Connect agents from the table with one command. The programs are empty files
//! on a PATH of their own, and nothing here starts them.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

struct Desk(tempfile::TempDir);

impl Desk {
    /// A computer with these programs and these settings folders.
    fn new(programs: &[&str], folders: &[&str]) -> Self {
        let desk = Self(tempfile::tempdir().unwrap());
        for folder in ["bin", "home", "repo/.git"] {
            fs::create_dir_all(desk.0.path().join(folder)).unwrap();
        }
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

    /// What Spool said, and whether it did it.
    fn spool(&self, words: &str) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_spool"))
            .args(words.split(' '))
            .current_dir(self.0.path())
            .env_clear()
            .env("HOME", self.0.path().join("home"))
            .env(
                "PATH",
                format!("{}/bin:/usr/bin:/bin", self.0.path().display()),
            )
            .output()
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(said).unwrap())
    }

    fn pool(&self) -> Value {
        serde_json::from_slice(&fs::read(self.0.path().join("new/pool.json")).unwrap()).unwrap()
    }

    fn refuses(&self, words: &str, why: &str) {
        let (done, said) = self.spool(words);
        assert!(!done && said.contains(why), "{words}: {said}");
    }
}

fn table() -> Vec<Value> {
    serde_json::from_str(include_str!("../adapters/agents.json")).unwrap()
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
        ("--connect claude", "requires --track claude and --all-in"),
        (
            "--connect claude --project repo",
            "--project is for agents without --track",
        ),
        ("--connect nobody --project repo", "possible values: claude"),
    ] {
        desk.refuses(&format!("init new {words}"), why);
        assert!(!desk.0.path().join("new").exists(), "{words}");
    }
    assert!(desk.spool("init new").0);
    desk.refuses(
        "--pool new/pool.json pool --connect codex --project repo",
        "codex is connected when you make a factory",
    );
}

//! GitHub rate limits on reads are waited out. Writes and other failures are not.
#![cfg(unix)]
#[path = "support/worker.rs"]
mod worker;

use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Instant};

const WORKER: &str = r#"
import json, sys
print(json.dumps(dict(brief="Judged.", edits={})))
"#;

const GH: &str = r#"#!/usr/bin/env python3
import json, sys, time
from pathlib import Path
root = Path(sys.argv[0]).parent.parent
argv = sys.argv[1:]
with (root / "calls").open("a") as log:
    print(json.dumps(argv), file=log)
mode = (root / "mode").read_text().strip()
n = len((root / "calls").read_text().splitlines())
write = argv[:2] in (["issue", "create"], ["issue", "comment"], ["issue", "close"], ["pr", "merge"], ["pr", "review"])
if mode == "read" and not write and n <= 2:
    print("Retry-After: 2", file=sys.stderr)
    print("gh: API rate limit exceeded (HTTP 403)", file=sys.stderr)
    sys.exit(1)
if argv == ["api", "rate_limit"]:
    limit = lambda left, seconds: dict(limit=5000, remaining=left, reset=int(time.time()) + seconds)
    print(json.dumps(dict(resources=dict(core=limit(4000, 3000), graphql=limit(0, 40), search=limit(30, 60)))))
    sys.exit(0)
if mode in ("used-up", "too-fast") and n == 1:
    # What `gh api -i` prints has the names of the headers in another header first.
    print("Access-Control-Expose-Headers: ETag, Retry-After, X-RateLimit-Reset, X-Poll-Interval")
    said = "API rate limit exceeded" if mode == "used-up" else "You have exceeded a secondary rate limit"
    print(f"gh: {said} (HTTP 403)", file=sys.stderr)
    sys.exit(1)
if mode == "write" and write:
    print("gh: API rate limit exceeded (HTTP 403)", file=sys.stderr)
    sys.exit(1)
if mode == "other":
    print("gh: Not Found (HTTP 404)", file=sys.stderr)
    sys.exit(1)
if argv[:2] == ["api", "graphql"] or (argv[:1] == ["api"] and any("label=" in a for a in argv)):
    print(json.dumps(dict(data=dict(repository=dict(nameWithOwner="acme/app", issues=dict(nodes=[]))))))
elif argv[:2] == ["issue", "create"]:
    print("https://github.com/acme/app/issues/41")
elif argv[:1] == ["api"]:
    print("[]")
else:
    print("[]")
"#;

struct Factory(tempfile::TempDir);

impl Factory {
    fn new(mode: &str) -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        let root = f.root();
        fs::write(root.join("worker.py"), WORKER).unwrap();
        fs::write(root.join("mode"), mode).unwrap();
        let worker = |name: &str| {
            json!({"group":name,"units":1,"context_bytes":65536,"probe":true,
                "command":worker::command(&root.join("worker.py"), &[name])})
        };
        fs::write(
            root.join("pool.json"),
            json!({"version":1,"default":"ann","resources":{"ann":worker("ann"),"bob":worker("bob")},
                "groups":{"ann":{"billing":"local","slots":1,"limit":90},"bob":{"billing":"local","slots":1,"limit":90}},
                "actions":{"ann":{"writer":"ann"},"bob":{"writer":"bob"}}})
            .to_string(),
        )
        .unwrap();
        fs::create_dir(root.join("app")).unwrap();
        fs::write(root.join("app/a.py"), "x = 1\n").unwrap();
        fs::write(root.join("app/check.py"), "assert True\n").unwrap();
        fs::write(
            root.join("app/checks.json"),
            r#"{"version":1,"groups":[{"id":"whole","run":["python3","-B","check.py"],"needs":["*.py"]}]}"#,
        )
        .unwrap();
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["add", "-A"]);
        f.git(&["commit", "-qm", "Start"]);
        fs::create_dir(root.join("bin")).unwrap();
        fs::write(root.join("bin/gh"), GH).unwrap();
        fs::set_permissions(root.join("bin/gh"), fs::Permissions::from_mode(0o755)).unwrap();
        let hub = root.join("hub.git");
        f.git(&["clone", "-q", "--bare", ".", hub.to_str().unwrap()]);
        f.git(&["remote", "add", "origin", hub.to_str().unwrap()]);
        fs::write(
            root.join("improve.json"),
            json!({"version":1,"repo":"app","areas":[{"id":"a","files":["a.py"],"tests":["check.py"],"test":["python3","-B","check.py"]}],
                "budget":90,"timeout_ms":30000,"issues":"agent ready","offer":1,"ship":{"every_minutes":10080}})
            .to_string(),
        )
        .unwrap();
        f
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(self.root().join("app"))
            .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn run(&self) -> std::process::Output {
        let path = std::env::var("PATH").unwrap_or_default();
        Command::new(env!("CARGO_BIN_EXE_spool"))
            .current_dir(self.root())
            .env(
                "PATH",
                format!("{}:{path}", self.root().join("bin").display()),
            )
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .env("SPOOL_GH_CLOCK", self.root().join("waits"))
            .args(["improve", "run", "improve.json"])
            .output()
            .unwrap()
    }
    fn calls(&self) -> Vec<Value> {
        fs::read_to_string(self.root().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

#[test]
fn a_read_refused_twice_for_the_rate_limit_is_tried_again() {
    let f = Factory::new("read");
    let started = Instant::now();
    let out = f.run();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{err} {}",
        String::from_utf8_lossy(&out.stdout)
    );
    // Two waits of two seconds are four. A busy computer takes two for the rest.
    assert!(started.elapsed().as_secs() < 4, "the test slept for real");
    let waits = fs::read_to_string(f.root().join("waits")).unwrap_or_default();
    assert_eq!(waits.lines().collect::<Vec<_>>(), ["2", "2"]);
    assert!(err.contains("Waited 2 seconds on GitHub."), "{err}");
    assert!(f.calls().len() >= 3, "{:?}", f.calls());
}

#[test]
fn a_refusal_without_a_time_waits_for_the_limit_that_is_used_up() {
    for (mode, least, most) in [("used-up", 35, 40), ("too-fast", 60, 60)] {
        let f = Factory::new(mode);
        let out = f.run();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        let waits = fs::read_to_string(f.root().join("waits")).unwrap_or_default();
        let waits: Vec<u64> = waits.lines().map(|line| line.parse().unwrap()).collect();
        assert_eq!(waits.len(), 1, "{mode}: {waits:?}");
        assert!((least..=most).contains(&waits[0]), "{mode}: {waits:?}");
    }
}

#[test]
fn a_write_refused_for_the_rate_limit_is_not_tried_again() {
    let f = Factory::new("write");
    let out = f.run();
    let creates = f
        .calls()
        .iter()
        .filter(|c| c[0] == "issue" && c[1] == "create")
        .count();
    assert_eq!(creates, 1, "{:?}", f.calls());
    assert!(!f.root().join("waits").exists());
    let _ = out;
}

#[test]
fn a_failure_that_is_not_a_rate_limit_is_not_tried_again() {
    let f = Factory::new("other");
    let started = Instant::now();
    let out = f.run();
    // A wait without a time would be a minute.
    assert!(started.elapsed().as_secs() < 30);
    let calls = f.calls();
    let mut seen = calls.clone();
    seen.dedup();
    assert_eq!(calls, seen, "{calls:?}");
    assert!(!calls.is_empty());
    assert!(!f.root().join("waits").exists());
    let err = String::from_utf8_lossy(&out.stderr);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        !out.status.success()
            || said.contains("why")
            || err.contains("failed")
            || said.contains("failed"),
        "{said} {err}"
    );
}

//! `spool queue add --workspace` shows a project's working copy and makes it
//! only with the hash of that preview.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn invoke(dir: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .args(["--pool", "pool.json", "queue"])
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {err}");
    serde_json::from_slice(if code == 0 { &out.stdout } else { &out.stderr }).unwrap_or_else(|_| {
        Value::String(
            String::from_utf8_lossy(if code == 0 { &out.stdout } else { &out.stderr }).into(),
        )
    })
}

/// Runs the commands that a refusal names.
fn take_away(copy: &Path, lines: &str) {
    let done = Command::new("sh").args(["-ec", lines]).output().unwrap();
    assert!(done.status.success(), "{lines}: {done:?}");
    assert!(!copy.exists());
}

#[test]
fn queue_add_shows_a_workspace_and_makes_it_only_with_the_hash_it_printed() {
    let room = tempfile::tempdir().unwrap();
    let root = room.path();
    let repo = root.join("project");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(
        repo.join(".spool-workspace.json"),
        json!({"setup":["python3","-c","from pathlib import Path; Path('setup.done').write_text('ok')"],"copy":["fixtures"]})
            .to_string(),
    )
    .unwrap();
    fs::write(repo.join(".gitignore"), "fixtures/\n").unwrap();
    fs::write(repo.join("mean.py"), "def mean(rows):\n    return 0\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "First"]);
    fs::create_dir(repo.join("fixtures")).unwrap();
    fs::write(repo.join("fixtures/seed.json"), "{\"made\": true}\n").unwrap();
    fs::write(
        repo.join("mission.json"),
        json!({
            "version":1,"family":"math","root":".","goal":"Keep the mean.",
            "files":["mean.py"],"writable":["mean.py"],
            "verify":["python3","-c","from mean import mean; assert mean([]) == 0"],
            "budget":1
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("pool.json"),
        json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":8192,
                "command":["python3","-c","raise SystemExit(0)"]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}})
        .to_string(),
    )
    .unwrap();

    let preview_dir = root.join("preview");
    let shown = invoke(
        root,
        &[
            "add",
            "project/mission.json",
            "--id",
            "try",
            "--workspace",
            preview_dir.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(shown["workspace"]["status"], "preview");
    assert_eq!(shown["workspace"]["setup"][0], "python3");
    assert_eq!(shown["workspace"]["copies"][0]["path"], "fixtures");
    let hash = shown["workspace"]["preview_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!preview_dir.exists());
    // To look adds nothing, so the same command goes on with the hash.
    assert!(!root.join(".spool/jobs/try").exists());
    let words = shown["summary"].as_str().unwrap();
    for says in [
        "try is not in the queue",
        "\n  branch  spool/try\n",
        "\n  runs    python3 -c \"from pathlib import Path;",
        "\n  copies  fixtures, 15 bytes\n",
        &format!("\n  --expect-workspace {hash}"),
    ] {
        assert!(words.contains(says), "{says}\n{words}");
    }

    let work = root.join("work");
    let refused = invoke(
        root,
        &[
            "add",
            "project/mission.json",
            "--id",
            "copy",
            "--workspace",
            work.to_str().unwrap(),
            "--expect-workspace",
            &"0".repeat(64),
        ],
        2,
    );
    let text = refused["error"].as_str().unwrap_or("");
    assert!(
        text.contains("changed_since_preview") || text.contains("workspace was refused"),
        "{refused}"
    );
    assert!(!work.exists());
    assert!(!root.join(".spool/jobs/copy").exists());

    let made = invoke(
        root,
        &[
            "add",
            "project/mission.json",
            "--id",
            "copy",
            "--workspace",
            work.to_str().unwrap(),
            "--expect-workspace",
            &hash,
        ],
        0,
    );
    assert_eq!(made["workspace"]["status"], "ready");
    assert_eq!(made["id"], "copy");
    let words = made["summary"].as_str().unwrap();
    assert!(words.starts_with("copy is in the queue."), "{words}");
    assert!(words.contains("branch spool/copy"), "{words}");
    assert_eq!(fs::read_to_string(work.join("setup.done")).unwrap(), "ok");
    assert_eq!(
        fs::read_to_string(work.join("fixtures/seed.json")).unwrap(),
        "{\"made\": true}\n"
    );

    // The mission can lie beside the pool, also when that folder has a repository of its own.
    let mission = fs::read_to_string(repo.join("mission.json")).unwrap();
    let mut mission: Value = serde_json::from_str(&mission).unwrap();
    mission["root"] = json!("../project");
    let kit = root.join("kit");
    fs::create_dir(&kit).unwrap();
    fs::write(kit.join("mission.json"), mission.to_string()).unwrap();
    let copy = root.join("beside");
    let beside = || {
        let mission = "kit/mission.json";
        let copy = copy.to_str().unwrap();
        let args = ["add", mission, "--id", "beside", "--workspace", copy];
        invoke(root, &args, 0)["workspace"]["commit"].take()
    };
    assert_eq!(beside(), shown["workspace"]["commit"]);
    git(&kit, &["init", "-q"]);
    git(&kit, &["add", "-A"]);
    git(&kit, &["commit", "-qm", "Settings"]);
    assert_eq!(beside(), shown["workspace"]["commit"]);

    // A setup that fails says why, and where the working copy is.
    fs::write(
        repo.join(".spool-workspace.json"),
        json!({"setup":["sh","-c","echo first; echo no such package; exit 3"]}).to_string(),
    )
    .unwrap();
    git(&repo, &["commit", "-qam", "Second"]);
    let broken = root.join("broken");
    let mut args = vec![
        "add",
        "project/mission.json",
        "--id",
        "broken",
        "--workspace",
    ];
    args.push(broken.to_str().unwrap());
    let shown = invoke(root, &args, 0);
    let hash = shown["workspace"]["preview_sha256"].as_str().unwrap();
    args.extend(["--expect-workspace", hash]);
    let refused = invoke(root, &args, 2);
    let text = refused["error"].as_str().unwrap();
    assert!(text.contains("ended with 3: no such package"), "{text}");
    assert!(
        text.contains("broken, on the branch spool/broken"),
        "{text}"
    );
    let all = "\nThe end of what it said:\n  first\n  no such package\nTo try again";
    assert!(text.contains(all), "{text}");
    assert!(!root.join(".spool/jobs/broken").exists());
    // What it says to do makes room for another try.
    let (_, lines) = text.split_once("take it away first:\n").unwrap();
    take_away(&broken, lines);
    let again = invoke(root, &args, 2);
    let text = again["error"].as_str().unwrap();
    assert!(text.contains("ended with 3"), "{text}");

    // So does a hook that fails, as the one of Git LFS without its program. Git runs it
    // when everything is there.
    let hook = repo.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\necho git-lfs was not found. >&2\nexit 2\n",
    )
    .unwrap();
    let chmod = Command::new("chmod").arg("+x").arg(&hook).status();
    assert!(chmod.unwrap().success());
    take_away(&broken, lines);
    let refused = invoke(root, &args, 2);
    let text = refused["error"].as_str().unwrap();
    assert!(
        text.contains("was not finished: git-lfs was not found. The job was not added.\nThe working copy is in "),
        "{text}"
    );
    assert!(!root.join(".spool/jobs/broken").exists());
    let (_, lines) = text.split_once("take it away first:\n").unwrap();
    take_away(&broken, lines);

    // Without a program that writes the files, Git leaves only the branch behind.
    fs::remove_file(&hook).unwrap();
    git(&repo, &["config", "filter.big.smudge", "no-such-program"]);
    git(&repo, &["config", "filter.big.required", "true"]);
    fs::write(repo.join(".git/info/attributes"), "mean.py filter=big\n").unwrap();
    let refused = invoke(root, &args, 2);
    let text = refused["error"].as_str().unwrap();
    assert!(text.contains("the working copy was not made: "), "{text}");
    assert!(text.contains("no-such-program"), "{text}");
    let (_, lines) = text.split_once("take its branch away first:\n").unwrap();
    take_away(&broken, lines);
    git(&repo, &["config", "--unset", "filter.big.required"]);
    let again = invoke(root, &args, 2);
    let text = again["error"].as_str().unwrap();
    assert!(text.contains("ended with 3"), "{text}");

    // A job that Spool refuses leaves no working copy behind, and the look says so already.
    let unfit = json!({"version":1,"family":"unfit","goal":"No.","root":".","files":["mean.py"],"writable":["other.py"],
        "verify":["python3","-c","pass"],"budget":1});
    fs::write(repo.join("unfit.json"), unfit.to_string()).unwrap();
    for hash in [None, Some(hash)] {
        let work = root.join("unfit");
        let mut args = vec!["add", "project/unfit.json", "--id", "unfit"];
        args.extend(["--workspace", work.to_str().unwrap()]);
        args.extend(hash.iter().flat_map(|hash| ["--expect-workspace", hash]));
        let refused = invoke(root, &args, 2);
        assert!(
            refused["error"].as_str().unwrap().contains("other.py"),
            "{refused}"
        );
        assert!(!work.exists());
    }
}

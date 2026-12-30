//! Finding the change a failure points at stays with the batch, however long
//! the loop has already been running.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Op", "-c", "user.email=op@localhost"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {err}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn which_git() -> String {
    let out = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn install_git_log(f: &Factory) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
        f.root().join("git-calls").display(),
        which_git()
    );
    let path = f.root().join("bin/git");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn pointed_calls(f: &Factory) -> usize {
    let log = fs::read_to_string(f.root().join("git-calls")).unwrap_or_default();
    log.lines()
        .filter(|line| {
            let words: Vec<_> = line.split_whitespace().collect();
            words
                .iter()
                .any(|w| *w == "diff-tree" || *w == "show" || *w == "blame")
        })
        .count()
}

/// Earlier loop commits whose files are already on main, under other ids, then
/// one more change that fails. Delivery must not reread the earlier history.
fn history_then_batch(earlier: usize) -> Factory {
    let f = four_parts("import a, b, c, d");
    f.ships();
    f.pass();
    let app = f.root().join("app");
    let tree = f.root().join(".spool/improve/main/tree");
    let base_c = fs::read_to_string(app.join("c.py")).unwrap();
    let mut stream = Vec::new();
    for i in 0..earlier {
        let body = format!("{base_c}# loop {i} unique_word_{i:04}\n");
        let msg = format!("Earlier {i}\n\nSpool-Job: earlier{i}\n");
        stream.extend(b"commit refs/heads/loop-history\n");
        stream.extend(format!("mark :{}\n", i + 1).into_bytes());
        stream.extend(b"committer Spool <spool@localhost> 1000000000 +0000\n");
        stream.extend(format!("data {}\n", msg.len()).into_bytes());
        stream.extend(msg.into_bytes());
        if i == 0 {
            stream.extend(format!("from {}\n", git_in(&app, &["rev-parse", "HEAD"])).into_bytes());
        } else {
            stream.extend(format!("from :{i}\n").into_bytes());
        }
        stream.extend(b"M 100644 inline c.py\n");
        stream.extend(format!("data {}\n", body.len()).into_bytes());
        stream.extend(body.into_bytes());
        stream.extend(b"\n");
    }
    let mut child = Command::new("git")
        .current_dir(&app)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&stream).unwrap();
    assert!(child.wait().unwrap().success());
    let tip = git_in(&app, &["rev-parse", "refs/heads/loop-history"]);
    let landed = git_in(
        &app,
        &[
            "commit-tree",
            &format!("{tip}^{{tree}}"),
            "-p",
            "HEAD",
            "-m",
            "Land the earlier work",
        ],
    );
    git_in(&app, &["update-ref", "refs/heads/main", &landed]);
    git_in(&app, &["push", "-q", "origin", "main"]);
    git_in(&tree, &["update-ref", "refs/heads/spool/improve", &tip]);
    git_in(&tree, &["reset", "-q", "--hard", "spool/improve"]);
    git_in(
        &tree,
        &[
            "merge",
            "-q",
            "--no-ff",
            &landed,
            "-m",
            "Merge the project's latest commits",
        ],
    );
    fs::write(tree.join("c.py"), "def value():\n    return 1\n").unwrap();
    git_in(&tree, &["add", "c.py"]);
    git_in(
        &tree,
        &["commit", "-qm", "Return one from c\n\nSpool-Job: batchc"],
    );
    f.checks(json!([{"name":"Linux","with":["c.py","return 1"],
        "detailsUrl":"https://github.com/acme/app/actions/runs/1/job/22"}]));
    fs::write(
        f.root().join("said"),
        "File \"c.py\", line 2\nunique_batch_word return 1\n",
    )
    .unwrap();
    f
}

fn failing_delivery_calls(earlier: usize) -> usize {
    let f = history_then_batch(earlier);
    install_git_log(&f);
    let _ = f.pass();
    let _ = f.pass();
    pointed_calls(&f)
}

#[test]
fn finding_the_guilty_change_does_not_grow_with_earlier_history() {
    let short = failing_delivery_calls(20);
    let long = failing_delivery_calls(2000);
    assert!(short > 0, "pointed did not run");
    assert_eq!(short, long, "20 earlier: {short}, 2000 earlier: {long}");
}

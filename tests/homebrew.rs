//! A `spool` that Homebrew manages is left for `brew upgrade spool`.
use std::{fs, process::Command};

fn spool(program: &std::path::Path, dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(program)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn upkeep_self_leaves_a_homebrew_spool_alone() {
    let room = tempfile::tempdir().unwrap();
    let cellar = room.path().join("prefix/Cellar/spool/0.1.10/bin");
    fs::create_dir_all(&cellar).unwrap();
    let binary = cellar.join(if cfg!(windows) { "spool.exe" } else { "spool" });
    fs::copy(env!("CARGO_BIN_EXE_spool"), &binary).unwrap();
    let before = fs::read(&binary).unwrap();

    let init = spool(&binary, room.path(), &["init", "factory"]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    let out = spool(
        &binary,
        room.path(),
        &[
            "--pool",
            "factory/pool.json",
            "upkeep",
            "self",
            "install",
            "--tag",
            "v0.1.10",
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{stdout}{err}");
    assert!(
        err.contains("brew upgrade spool") || stdout.contains("brew upgrade spool"),
        "{stdout}{err}"
    );
    assert_eq!(fs::read(&binary).unwrap(), before);

    let link_dir = room.path().join("prefix/bin");
    fs::create_dir_all(&link_dir).unwrap();
    let link = link_dir.join(binary.file_name().unwrap());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&binary, &link).unwrap();
    #[cfg(windows)]
    fs::copy(&binary, &link).unwrap();
    #[cfg(unix)]
    {
        let via_link = spool(
            &link,
            room.path(),
            &["--pool", "factory/pool.json", "upkeep", "self", "rollback"],
        );
        let err = String::from_utf8_lossy(&via_link.stderr);
        assert!(!via_link.status.success(), "{err}");
        assert!(err.contains("brew upgrade spool"), "{err}");
        assert_eq!(fs::read(&binary).unwrap(), before);

        // The folder of this version goes with the next one, so no client gets its path.
        let pool = serde_json::json!({"version":1,"default":"solo",
            "resources":{"solo":{"group":"here","units":1,"context_bytes":8192,"command":["true"]}},
            "groups":{"here":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}});
        fs::write(room.path().join("team.json"), pool.to_string()).unwrap();
        let json = |args: &[&str]| {
            let all = [&["--pool", "team.json"], args].concat();
            let out = spool(&link, room.path(), &all);
            assert!(out.status.success(), "{args:?}: {out:?}");
            serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
        };
        json(&["team", "init", "--share-all"]);
        let config = json(&["mcp", "--agent", "solo", "--config"]);
        let stays = link_dir.canonicalize().unwrap().join("spool");
        assert_eq!(
            config["mcpServers"]["spool-team"]["command"],
            stays.to_str().unwrap()
        );
    }
}

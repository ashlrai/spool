//! End-to-end starter checks without a real Devin account or network.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str], expected: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
    #[cfg(unix)]
    if args[0] != "init" && dir.join("../.local/bin").is_dir() {
        let home = dir.parent().unwrap();
        cmd.env_clear()
            .env("HOME", home)
            .env("PATH", home.join(".local/bin"));
    }
    let out = cmd.current_dir(dir).args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(expected), "{args:?}: {out:?}");
    if expected == 2 {
        assert!(out.stdout.is_empty());
        return Value::String(String::from_utf8(out.stderr).unwrap());
    }
    if args[0] == "trace" {
        return Value::Array(
            String::from_utf8(out.stdout)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect(),
        );
    }
    serde_json::from_slice(&out.stdout).unwrap()
}

fn starter(home: &Path, plan: &str, extra: &[&str]) -> Value {
    let workspace = home.join("trusted empty");
    fs::create_dir(&workspace).unwrap();
    let mut args = vec![
        "init",
        "kit",
        "--track",
        plan,
        "--all-in",
        "--connect",
        "devin",
        "--devin-workspace",
        workspace.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    let kit = invoke(home, &args, 0);
    assert_eq!(kit["enabled"], json!(["devin"]));
    assert_eq!(kit["contacted"], false);
    assert!(fs::read_dir(&workspace).unwrap().next().is_none());
    assert!(!home.join("kit/.spool").exists());
    assert!(
        fs::read(home.join("kit/devin_inventory.py")).unwrap()
            == include_bytes!("../adapters/devin_inventory.py"),
        "the generated inventory helper must match the current adapter"
    );
    assert!(
        fs::read(home.join("kit/fence.py")).unwrap() == include_bytes!("../adapters/fence.py"),
        "the worker looks for its fence beside itself"
    );
    let pool: Value =
        serde_json::from_slice(&fs::read(home.join("kit/pool.json")).unwrap()).unwrap();
    let r = &pool["resources"]["devin"];
    assert_eq!(r["env"], json!(["HOME"]));
    assert_eq!(r["probe"], true);
    assert_eq!(pool["actions"]["devin"]["writer"], "devin");
    let argv = r["command"].as_array().unwrap();
    let trusted = workspace.canonicalize().unwrap();
    assert!(
        argv.windows(2)
            .any(|p| p == ["--devin-workspace", trusted.to_str().unwrap()])
    );
    assert!(argv.contains(&json!("--allow-remote")));
    pool
}

#[test]
fn included_worker_keeps_paid_windows_visible_without_spending_them() {
    for (plan, windows) in [
        ("devin-pro", json!(["devin-pro-day", "devin-pro-week"])),
        ("devin-max", json!(["devin-max-week"])),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let pool = starter(tmp.path(), plan, &["--replace"]);
        let r = &pool["resources"]["devin"];
        let argv = r["command"].as_array().unwrap();
        assert!(argv.windows(2).any(|p| p == ["--model", "swe-high"]));
        assert!(argv.contains(&json!("--devin-included")));
        assert!(argv.contains(&json!("--decline-events")));
        assert!(argv.contains(&json!("--replace")));
        assert_eq!(r["group"], "devin-included");
        assert!(r["windows"].is_null());
        let included = &pool["groups"]["devin-included"];
        assert!(included["windows"].is_null());
        assert_eq!(included["billing"], "subscription");
        assert_eq!(included["slots"], 1);
        assert!(included["limit"].is_null());
        assert_eq!(pool["groups"]["devin"]["windows"], windows);
        let kit = tmp.path().join("kit");
        let providers = invoke(&kit, &["providers"], 0);
        let map = &providers["accounts"];
        assert_eq!(
            map["devin-included"]["workers"]["devin"]["included_only"],
            true
        );
        for w in windows.as_array().unwrap() {
            assert!(map["devin"]["windows"][w.as_str().unwrap()].is_object());
        }
        let forecast = invoke(&kit, &["plan", "mission.json", "--forecast", "--all-in"], 0);
        assert_eq!(forecast["action"], "devin");
        assert_eq!(forecast["dispatched"], false);
    }
}

#[cfg(unix)]
#[test]
fn console_all_in_spends_the_whole_observed_credit_window() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = invoke(
        home,
        &[
            "init",
            "kit",
            "--track",
            "codex",
            "--all-in",
            "--connect",
            "claude-console",
            "--anthropic-model",
            "claude-sonnet-4-5",
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["claude-console"]));
    let pool: Value =
        serde_json::from_slice(&fs::read(home.join("kit/pool.json")).unwrap()).unwrap();
    assert!(pool["groups"]["anthropic"]["limit"].is_null(), "{pool}");
    assert_eq!(pool["windows"]["anthropic-grant"]["limit"], json!(10_000));
    let argv = pool["resources"]["claude-console"]["command"]
        .as_array()
        .unwrap();
    assert!(!argv.contains(&json!("--replace")));

    let opted_in = home.join("opted-in");
    fs::create_dir(&opted_in).unwrap();
    invoke(
        &opted_in,
        &[
            "init",
            "kit",
            "--track",
            "codex",
            "--all-in",
            "--connect",
            "claude-console",
            "--anthropic-model",
            "claude-sonnet-4-5",
            "--replace",
        ],
        0,
    );
    let pool: Value =
        serde_json::from_slice(&fs::read(opted_in.join("kit/pool.json")).unwrap()).unwrap();
    let argv = pool["resources"]["claude-console"]["command"]
        .as_array()
        .unwrap();
    assert_eq!(
        argv.iter()
            .filter(|arg| arg.as_str() == Some("--replace"))
            .count(),
        1
    );
    assert_eq!(argv.last().unwrap().as_str(), Some("--replace"));
}

#[cfg(unix)]
#[test]
fn console_all_in_setup_includes_the_forecast_step() {
    let tmp = tempfile::tempdir().unwrap();
    let kit = invoke(
        tmp.path(),
        &[
            "init",
            "kit",
            "--track",
            "codex",
            "--all-in",
            "--connect",
            "claude-console",
            "--anthropic-model",
            "claude-sonnet-4-5",
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["claude-console"]));
    let steps = kit["steps"].as_array().unwrap();
    let forecast = steps.iter().find(|step| step["id"] == "forecast").unwrap();
    assert_eq!(
        forecast["argv"],
        json!(["spool", "plan", "mission.json", "--all-in", "--forecast"])
    );
    assert_eq!(forecast["contacts"], json!([]));
}

#[test]
fn forecast_includes_connected_project_agents() {
    let source = include_str!("../src/init.rs");
    assert!(source.contains("all_in && (!own.is_empty() || !described.is_empty() || console)"));
}

#[cfg(unix)]
#[test]
fn a_new_pool_reads_grok_and_devin_on_their_own_screens() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = starter(tmp.path(), "devin-max-cli,grok-cli", &[]);
    let kit = tmp.path().join("kit");
    assert_eq!(
        fs::read(kit.join("screen_usage.py")).unwrap(),
        include_bytes!("../adapters/screen_usage.py")
    );
    let reader = |tool: &str, map: &str, more: &[&str]| {
        let script = kit.canonicalize().unwrap().join("screen_usage.py");
        let mut command = vec!["python3", "-I", script.to_str().unwrap(), tool];
        command.extend(more);
        command.extend(["--map", map]);
        let window = map.split_once('=').unwrap().1;
        json!({"command":command,"env":["HOME"],"windows":[window],"every_seconds":600})
    };
    let folder = tmp.path().join("trusted empty").canonicalize().unwrap();
    assert_eq!(
        pool["collectors"],
        json!({
            "grok":reader("grok", "weekly=grok-week", &[]),
            "devin":reader("devin", "weekly=devin-max-week", &["--folder", folder.to_str().unwrap()]),
        })
    );
    // Devin can charge for what goes beyond the week, so that one needs its reading.
    assert_eq!(pool["windows"]["grok-week"]["estimate"], true);
    assert!(pool["windows"]["devin-max-week"]["estimate"].is_null());
}

#[cfg(unix)]
#[test]
fn cli_devin_setup_omits_the_desktop_demo_step() {
    let tmp = tempfile::tempdir().unwrap();
    let kit = invoke(tmp.path(), &["init", "kit", "--track", "devin-max-cli"], 0);
    let demos = kit["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["id"] == "devin-demo")
        .count();
    assert_eq!(demos, 0, "{kit}");
}

#[test]
fn explicit_model_stays_on_its_own_meter_and_requires_observation() {
    for (plan, uid, first) in [
        ("devin-pro", "glm-5.3", "devin-pro-day"),
        ("devin-max", "swe-2-1-max-priority", "devin-max-week"),
        ("devin-max", "swe-2-1-high", "devin-max-week"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let pool = starter(tmp.path(), plan, &["--devin-model", uid]);
        let r = &pool["resources"]["devin"];
        let argv = r["command"].as_array().unwrap();
        assert!(argv.windows(2).any(|p| p == ["--model", uid]));
        assert!(!argv.contains(&json!("--devin-included")));
        assert!(!argv.contains(&json!("--decline-events")));
        assert_eq!(r["group"], "devin");
        assert!(pool["groups"]["devin-included"].is_null());
        let reason = invoke(
            &tmp.path().join("kit"),
            &["plan", "mission.json", "--forecast", "--all-in"],
            2,
        );
        assert!(
            reason
                .as_str()
                .unwrap()
                .contains(&format!("nobody has read yet how much is left of {first}"))
        );
    }
}

#[test]
fn invalid_flags_and_unusable_workspaces_leave_no_kit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let empty = root.join("trusted");
    fs::create_dir(&empty).unwrap();
    let valid = empty.to_str().unwrap();
    let flags = [
        "init",
        "kit",
        "--track",
        "devin-pro",
        "--all-in",
        "--connect",
        "devin",
    ];
    let reject = |args: &[&str]| {
        invoke(root, args, 2);
        assert!(!root.join("kit").exists());
    };
    reject(&flags);
    for path in [
        "trusted",
        root.to_str().unwrap(),
        root.join("missing").to_str().unwrap(),
    ] {
        reject(&[&flags[..], &["--devin-workspace", path]].concat());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&empty, root.join("link")).unwrap();
        for name in ["link", "link/", "link/."] {
            let path = root.join(name);
            let path = path.to_str().unwrap();
            reject(&[&flags[..], &["--devin-workspace", path]].concat());
        }
    }
    let setup = [&flags[..], &["--devin-workspace", valid]].concat();
    for (i, bad) in [
        (1, "trusted/kit"),
        (3, "codex"),
        (3, "devin-pro,devin-max"),
        (6, "devin,devin"),
        (6, "codex"),
    ] {
        let mut args = setup.clone();
        args[i] = bad;
        reject(&args);
    }
    for uid in [
        "",
        "-v",
        "glm..5",
        "a/b",
        "model name",
        "é",
        "A",
        "_bad",
        &"m".repeat(128),
    ] {
        reject(&[&setup[..], &["--devin-model", uid]].concat());
    }
    let both = ["--devin-preview", "glm-5.3", "--devin-model", "glm-5.3"];
    reject(&[&setup[..], &both].concat());
    for uid in [
        "",
        "glm..5",
        "a/b",
        "latest",
        "glm-latest",
        "glm-auto-5",
        "latest-glm-5.3",
        "glm-5-default-1",
        "auto",
        "swe-2-1-high",
        "swe-2-1-max-lightning",
    ] {
        reject(&[&setup[..], &["--devin-preview", uid]].concat());
    }
    assert!(fs::read_dir(&empty).unwrap().next().is_none());
}

#[test]
fn devin_workspace_errors_name_the_cause_and_next_step() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let empty = root.join("trusted");
    fs::create_dir(&empty).unwrap();
    let missing = root.join("missing");
    let check = |kit: &str, workspace: &str, expected: &str| {
        let err = invoke(
            root,
            &[
                "init",
                kit,
                "--track",
                "devin-pro",
                "--all-in",
                "--connect",
                "devin",
                "--devin-workspace",
                workspace,
            ],
            2,
        );
        let text = err.as_str().unwrap();
        assert!(text.contains(expected), "{kit} {workspace}: {text}");
        assert!(!root.join(kit).exists());
    };
    check("kit", "trusted", "must be an absolute path");
    check(
        "kit",
        missing.to_str().unwrap(),
        &format!(
            "--devin-workspace {} must be an existing directory",
            missing.display()
        ),
    );
    let file = root.join("workspace.txt");
    fs::write(&file, "keep me").unwrap();
    check(
        "kit",
        file.to_str().unwrap(),
        &format!(
            "{} is a file; choose an empty directory trusted by Devin",
            file.display()
        ),
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
    let nested = file.join("workspace");
    check(
        "kit",
        nested.to_str().unwrap(),
        "has a non-directory path component; choose an existing empty directory trusted by Devin",
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep me");
    check("kit", root.to_str().unwrap(), "must be empty");
    check(
        "kit",
        root.to_str().unwrap(),
        &format!("{} contains files or folders", root.display()),
    );
    check(
        "trusted/kit",
        empty.to_str().unwrap(),
        "cannot be inside --devin-workspace",
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&empty, root.join("link")).unwrap();
        for name in ["link", "link/", "link/."] {
            let link = root.join(name);
            check("kit", link.to_str().unwrap(), "cannot be a symlink");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_fifo_devin_workspace_is_reported_as_not_a_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let fifo = root.join("workspace");
    let status = Command::new("python3")
        .args(["-I", "-S", "-c", "import os, sys; os.mkfifo(sys.argv[1])"])
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--track",
            "devin-pro",
            "--all-in",
            "--connect",
            "devin",
            "--devin-workspace",
            fifo.to_str().unwrap(),
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(
        text.contains("is not a directory; choose an empty directory trusted by Devin"),
        "{text}"
    );
    assert!(!root.join("kit").exists());
}

#[cfg(unix)]
#[test]
fn a_linked_parent_cannot_redirect_the_devin_workspace_later() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let real = root.join("real");
    let empty = real.join("empty");
    fs::create_dir(&real).unwrap();
    fs::create_dir(&empty).unwrap();
    std::os::unix::fs::symlink(&real, root.join("alias")).unwrap();
    let indirect = root.join("alias/empty");
    let kit = invoke(
        root,
        &[
            "init",
            "kit",
            "--track",
            "devin-pro",
            "--all-in",
            "--connect",
            "devin",
            "--devin-workspace",
            indirect.to_str().unwrap(),
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["devin"]));
    let pool: Value =
        serde_json::from_slice(&fs::read(root.join("kit/pool.json")).unwrap()).unwrap();
    let argv = pool["resources"]["devin"]["command"].as_array().unwrap();
    let trusted = empty.canonicalize().unwrap();
    assert!(
        argv.windows(2)
            .any(|p| p == ["--devin-workspace", trusted.to_str().unwrap()])
    );
    assert!(!argv.contains(&json!(indirect.to_str().unwrap())));
}

#[test]
fn connect_without_matching_track_names_the_account_and_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let empty = root.join("trusted");
    fs::create_dir(&empty).unwrap();
    let workspace = empty.to_str().unwrap();
    for (args, expected) in [
        (
            vec![
                "init",
                "kit",
                "--track",
                "codex",
                "--all-in",
                "--connect",
                "claude",
            ],
            "--connect claude requires --track claude, claude-web, claude-cli or claude-cli-dual and --all-in",
        ),
        (
            vec![
                "init",
                "kit",
                "--track",
                "claude",
                "--all-in",
                "--connect",
                "codex",
            ],
            "--connect codex requires --track codex or codex-dual and --all-in",
        ),
        (
            vec![
                "init",
                "kit",
                "--track",
                "codex",
                "--all-in",
                "--connect",
                "devin",
                "--devin-workspace",
                workspace,
            ],
            "--connect devin requires --track devin-pro, devin-max or devin-max-cli",
        ),
        (
            vec![
                "init",
                "kit",
                "--track",
                "claude",
                "--all-in",
                "--connect",
                "opus",
            ],
            "--connect opus requires --track claude-cli or claude-cli-dual",
        ),
        (
            vec![
                "init",
                "kit",
                "--track",
                "claude,fable",
                "--all-in",
                "--connect",
                "fable",
            ],
            "--connect fable requires --track claude-cli or claude-cli-dual with fable",
        ),
    ] {
        let err = invoke(root, &args, 2);
        let text = err.as_str().unwrap();
        assert!(text.contains(expected), "{args:?}: {text}");
        assert!(!root.join("kit").exists());
    }
}

#[cfg(unix)]
#[test]
fn a_write_that_cannot_finish_leaves_no_partial_kit() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let limited = concat!(
        "import os,resource,signal,sys;",
        "signal.signal(signal.SIGXFSZ,signal.SIG_IGN);",
        "resource.setrlimit(resource.RLIMIT_FSIZE,(1024,1024));",
        "os.execv(sys.argv[1],sys.argv[1:])"
    );
    let out = Command::new("python3")
        .args([
            "-I",
            "-S",
            "-c",
            limited,
            env!("CARGO_BIN_EXE_spool"),
            "init",
            "kit",
            "--track",
            "claude-cli",
        ])
        .current_dir(home)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("cannot write") && stderr.contains("claude-usage/package"),
        "{stderr}"
    );
    assert!(!home.join("kit").exists());
    assert_eq!(invoke(home, &["init", "kit"], 0)["contacted"], false);
}

#[cfg(unix)]
#[test]
fn printed_cd_ignores_a_competing_kit_in_cdpath() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let other = home.join("other");
    fs::create_dir_all(other.join("kit")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["init", "kit"])
        .current_dir(&home)
        .env("CDPATH", &other)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let kit: Value = serde_json::from_slice(&out.stdout).unwrap();
    let cd = kit["summary"]
        .as_str()
        .unwrap()
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cd "))
        .unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("{cd} && pwd -P")])
        .current_dir(&home)
        .env("CDPATH", &other)
        .output()
        .unwrap();
    assert!(out.status.success(), "{cd}: {out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        home.join("kit").to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn printed_cd_survives_cdpath_set_after_init() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let other = home.join("other");
    fs::create_dir_all(other.join("kit")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["init", "kit"])
        .current_dir(&home)
        .env_remove("CDPATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let kit: Value = serde_json::from_slice(&out.stdout).unwrap();
    let cd = kit["summary"]
        .as_str()
        .unwrap()
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cd "))
        .unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("{cd} && pwd -P")])
        .current_dir(&home)
        .env("CDPATH", &other)
        .output()
        .unwrap();
    assert!(out.status.success(), "{cd}: {out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        home.join("kit").to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn printed_cd_prefixes_a_quoted_relative_kit_against_cdpath() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let other = home.join("other");
    fs::create_dir_all(other.join("my kit")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["init", "my kit"])
        .current_dir(&home)
        .env_remove("CDPATH")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let kit: Value = serde_json::from_slice(&out.stdout).unwrap();
    let cd = kit["summary"]
        .as_str()
        .unwrap()
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cd "))
        .unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("{cd} && pwd -P")])
        .current_dir(&home)
        .env("CDPATH", &other)
        .output()
        .unwrap();
    assert!(out.status.success(), "{cd}: {out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        home.join("my kit").to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn printed_cd_enters_a_kit_whose_name_starts_with_a_dash() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let kit = invoke(&home, &["init", "./-kit"], 0);
    let summary = kit["summary"].as_str().unwrap();
    let cd = summary
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cd "))
        .unwrap();
    let out = Command::new("/bin/sh")
        .args(["-c", &format!("{cd} && pwd -P")])
        .current_dir(&home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{cd}: {out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        home.join("-kit").to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn a_link_to_a_missing_folder_is_reported_as_already_there() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::os::unix::fs::symlink(root.join("unplugged"), root.join("kit")).unwrap();
    for name in ["kit", "kit/"] {
        let err = invoke(root, &["init", name], 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("is already there. Delete it"), "{text}");
        assert!(root.join("kit").is_symlink());
        assert!(!root.join("unplugged").exists());
    }
}

#[test]
fn a_file_with_a_trailing_slash_is_reported_as_already_there() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("kit"), "taken").unwrap();
    let err = invoke(root, &["init", "kit/"], 2);
    let text = err.as_str().unwrap();
    assert!(text.contains("is already there. Delete it"), "{text}");
    assert_eq!(fs::read_to_string(root.join("kit")).unwrap(), "taken");
}

#[test]
fn missing_or_file_parent_reports_the_parent_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(root, &["init", "missing/kit"], 2);
    let text = err.as_str().unwrap();
    assert!(
        text.contains("parent directory missing does not exist or cannot be accessed; create it or choose an accessible parent"),
        "{text}"
    );
    assert!(!root.join("missing").exists());

    fs::write(root.join("taken"), "not a dir").unwrap();
    let err = invoke(root, &["init", "taken/kit"], 2);
    let text = err.as_str().unwrap();
    assert!(
        text.contains("parent taken is not a directory; choose a directory as the parent"),
        "{text}"
    );
    assert_eq!(fs::read_to_string(root.join("taken")).unwrap(), "not a dir");
}

#[test]
fn one_attempt_reports_every_invalid_peer_model() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let peers = (1..=16)
        .map(|n| format!("host-{n}=reader:cloud"))
        .collect::<Vec<_>>()
        .join(",");
    let err = invoke(
        root,
        &["init", "kit", "--model", "writer", "--peer", &peers],
        2,
    );
    let text = err.as_str().unwrap();
    assert_eq!(
        text.matches("choose a local Ollama model").count(),
        16,
        "{text}"
    );
    for n in 1..=16 {
        assert!(text.contains(&format!("--peer host-{n}:")), "{text}");
    }
    assert!(!root.join("kit").exists());
}

#[test]
fn one_attempt_reports_every_invalid_peer_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let specs = [
        ("alpha", "missing '=' in alpha;"),
        ("beta", "missing '=' in beta;"),
        ("port1@0=reader", "invalid peer port in port1@0=reader;"),
        (
            "port2@65536=reader",
            "invalid peer port in port2@65536=reader;",
        ),
        ("port3@abc=reader", "invalid peer port in port3@abc=reader;"),
        ("port4@=reader", "invalid peer port in port4@=reader;"),
        ("bad alias=reader", "--peer bad alias=reader:"),
        ("-leading=reader", "-leading"),
        (
            "empty1=",
            "missing model for peer empty1; use --peer empty1=MODEL",
        ),
        (
            "empty2@8000=",
            "missing model for peer empty2; use --peer empty2@8000=MODEL",
        ),
        (
            "empty3=",
            "missing model for peer empty3; use --peer empty3=MODEL",
        ),
        (
            "empty4@9000=",
            "missing model for peer empty4; use --peer empty4@9000=MODEL",
        ),
        (
            "dup=reader:cloud",
            "--peer dup: choose a local Ollama model",
        ),
        ("dup=reader", "duplicate SSH alias dup;"),
        ("DUP@8000=reader", "duplicate SSH alias DUP;"),
        ("abs=/models/reader", "--peer abs: an absolute model path"),
    ];
    let peers = specs
        .iter()
        .map(|(spec, _)| *spec)
        .collect::<Vec<_>>()
        .join(",");
    let err = invoke(
        root,
        &["init", "kit", "--model", "writer", "--peer", &peers],
        2,
    );
    let text = err.as_str().unwrap();
    let reported = specs
        .iter()
        .filter(|(_, expected)| text.contains(expected))
        .count();
    assert_eq!(reported, 16, "{text}");
    assert!(!root.join("kit").exists());
}

#[test]
fn long_local_model_names_need_no_lowercase_copy() {
    let source = include_str!("../src/init.rs");
    assert_eq!(
        source
            .matches("let lower = name.to_ascii_lowercase();")
            .count(),
        0
    );
    let tmp = tempfile::tempdir().unwrap();
    let model = "m".repeat(10_000);
    let kit = invoke(tmp.path(), &["init", "kit", "--model", &model], 0);
    assert_eq!(kit["enabled"], json!(["ollama"]));
}

#[test]
fn a_port_does_not_make_a_cloud_model_local() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let base = ["init", "kit", "--port", "11434", "--model"];
    for extra in [
        &["gpt-oss:120b-cloud"][..],
        &["glm-5:Cloud"],
        &["writer", "--peer", "cedar@11434=gpt-oss:120b-cloud"],
    ] {
        let err = invoke(root, &[&base[..], extra].concat(), 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("choose a local Ollama model"), "{text}");
        assert!(!root.join("kit").exists());
    }
    let kit = invoke(root, &[&base[..], &["/models/my-cloud"]].concat(), 0);
    assert_eq!(kit["enabled"], json!(["local"]));
}

#[test]
fn glm_model_validation_does_not_copy_the_name() {
    let source = include_str!("../src/init.rs");
    assert_eq!(source.matches(".to_ascii_lowercase()").count(), 0);
    let tmp = tempfile::tempdir().unwrap();
    let model = format!("GlM-{}", "1".repeat(124));
    let kit = invoke(
        tmp.path(),
        &[
            "init",
            "kit",
            "--track",
            "glm",
            "--all-in",
            "--connect",
            "glm",
            "--glm-model",
            &model,
        ],
        0,
    );
    assert_eq!(kit["enabled"], json!(["glm"]));
    let err = invoke(
        tmp.path(),
        &[
            "init",
            "other",
            "--track",
            "glm",
            "--all-in",
            "--connect",
            "glm",
            "--glm-model",
            "GlM-4..7",
        ],
        2,
    );
    assert!(err.as_str().unwrap().contains("expected a GLM model ID"));
}

#[test]
fn a_pinned_model_cannot_be_a_name_that_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let connect = |id: &str, model: &str, code| {
        let flag = format!("--{id}-model");
        let args = [
            "init",
            "kit",
            "--track",
            id,
            "--all-in",
            "--connect",
            id,
            &flag,
            model,
        ];
        invoke(root, &args, code)
    };
    for (id, model) in [
        ("openai", "gpt-5-chat-latest"),
        ("anthropic", "claude-sonnet-latest"),
        ("glm", "GLM-latest"),
    ] {
        let err = connect(id, model, 2);
        let text = err.as_str().unwrap();
        assert!(text.contains("pin an exact model"), "{model}: {text}");
        assert!(!root.join("kit").exists());
    }
    let empty = root.join("trusted");
    fs::create_dir(&empty).unwrap();
    let workspace = empty.to_str().unwrap();
    for model in ["latest", "glm-latest", "swe-auto", "swe-default"] {
        let err = invoke(
            root,
            &[
                "init",
                "kit",
                "--track",
                "devin-pro",
                "--all-in",
                "--connect",
                "devin",
                "--devin-workspace",
                workspace,
                "--devin-model",
                model,
            ],
            2,
        );
        let text = err.as_str().unwrap();
        assert!(text.contains("pin an exact model"), "{model}: {text}");
        assert!(!root.join("kit").exists());
    }
    assert_eq!(connect("glm", "glm-4.7", 0)["enabled"], json!(["glm"]));
}

#[test]
fn setup_contacts_the_local_model_once_with_or_without_a_team() {
    let tmp = tempfile::tempdir().unwrap();
    for (dir, peers, action) in [
        ("solo", None, "ollama"),
        ("pair", Some("cedar=reader"), "team"),
        ("trio", Some("cedar=reader,birch=reader"), "team"),
    ] {
        let mut args = vec!["init", dir, "--model", "writer"];
        if let Some(peers) = peers {
            args.extend(["--peer", peers]);
        }
        let kit = invoke(tmp.path(), &args, 0);
        let calls: Vec<_> = kit["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| {
                let contacts = step["contacts"].as_array().unwrap();
                contacts.contains(&json!("loopback"))
            })
            .collect();
        assert_eq!(calls.len(), 1, "{dir}: {calls:?}");
        let argv = calls[0]["argv"].as_array().unwrap();
        assert!(argv.windows(2).any(|p| p == ["--action", action]));
    }
}

#[test]
fn setup_quotes_the_kit_directory_once_for_several_steps() {
    let source = include_str!("../src/init.rs");
    assert_eq!(source.matches("quoted(root)").count(), 1);
    let tmp = tempfile::tempdir().unwrap();
    let kit = invoke(
        tmp.path(),
        &["init", "kit", "--track", "claude-cli,codex"],
        0,
    );
    assert_eq!(kit["steps"].as_array().unwrap().len(), 3);
}

#[test]
fn empty_kit_says_how_to_enable_a_local_model() {
    let tmp = tempfile::tempdir().unwrap();
    let kit = invoke(tmp.path(), &["init", "kit"], 0);
    let summary = kit["summary"].as_str().unwrap();
    assert!(summary.contains("No agent may work yet."), "{summary}");
    assert!(
        summary.contains("spool init NEW-DIR --model MODEL"),
        "{summary}"
    );
    assert!(
        summary.contains("with a new directory and its model name"),
        "{summary}"
    );
}

#[cfg(unix)]
fn install_devin_double(home: &Path) {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    let py = Command::new("python3")
        .args(["-I", "-S", "-c", "import sys; print(sys.executable)"])
        .output()
        .unwrap();
    assert!(py.status.success());
    symlink(
        String::from_utf8(py.stdout).unwrap().trim(),
        bin.join("python3"),
    )
    .unwrap();
    let cli = bin.join("devin");
    fs::write(
        &cli,
        "#!/bin/sh\nexec python3 -I -S \"$HOME/double.py\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.join("double.py"),r#"
import json, sys
from pathlib import Path
args = sys.argv[1:]
home = Path.home()
if args == ["--help"]:
    print("--process-model")
    sys.exit(0)
mode = ["--process-model", "in-process"]
if args == ["auth", "status", *mode]:
    print("Logged in\n  Plan:              Max\n")
elif args == ["models", "list", "--format", "json", *mode]:
    if (home / "invalid").exists():
        print("{}")
        sys.exit(0)
    price = "Low cost" if (home / "changed").exists() else "Free"
    variants = [dict(model_uid=uid, cost_tier=tier) for uid,tier in [
        ("swe-2-1-high","Free"), ("swe-2-2-high",price), ("swe-2-1-max","Free"),
        ("swe-2-1-max-priority","Med cost"), ("swe-2-1-max-lightning","High cost")]]
    preview = [dict(model_uid="glm-5.3",cost_tier=price), dict(model_uid="glm-5.4",cost_tier="Free")]
    print(json.dumps(dict(families=[dict(slug="swe",variants=variants),dict(slug="glm",variants=preview)])))
elif "--print" in args:
    assert Path.cwd() == (home / "trusted empty").resolve()
    assert args[args.index("--permission-mode")+1] == "normal"
    uid = args[args.index("--model")+1]
    with (home / "calls").open("a") as log:
        print(uid,file=log)
    if (home / "broken").exists():
        sys.exit("PRIVATE")
    print(json.dumps(dict(brief="fixed", edits={"slots.py":"def free_slots(total, busy):\n    return max(0, total - busy)\n"})))
else:
    sys.exit(2)
"#).unwrap();
}

#[cfg(unix)]
#[test]
fn a_first_job_without_an_answer_waits_and_frees_the_account() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    fs::write(home.join("broken"), "").unwrap();
    let run = ["run", "mission.json", "--live", "--all-in", "--id", "first"];
    assert_eq!(invoke(&kit, &run, 1)["status"], "held");
    assert_eq!(invoke(&kit, &["usage"], 0)["pending"], json!({}));
}

#[cfg(unix)]
#[test]
fn a_family_moves_to_the_newest_model_that_is_still_free() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    let run = |id| {
        let run = ["run", "mission.json", "--live", "--all-in", "--id", id];
        invoke(&kit, &run, 0)["status"].clone()
    };
    assert_eq!(run("newest"), "verified");
    fs::write(home.join("changed"), "").unwrap();
    assert_eq!(run("changed"), "verified");
    assert_eq!(
        fs::read_to_string(home.join("calls")).unwrap(),
        "swe-2-2-high\nswe-2-1-high\n"
    );
}

#[cfg(unix)]
#[test]
fn a_preview_is_exact_and_declined_once_it_costs_something() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    let pool = starter(home, "devin-max", &["--devin-preview", "glm-5.3"]);
    let worker = &pool["resources"]["devin"];
    assert_eq!(worker["group"], "devin-included");
    let command = worker["command"].as_array().unwrap();
    for pair in [["--devin-preview", "glm-5.3"], ["--model", "glm-5.3"]] {
        assert!(command.windows(2).any(|p| p == pair), "{pair:?}");
    }
    assert!(command.contains(&json!("--decline-events")));
    install_devin_double(home);
    let run = |id, code| {
        let run = ["run", "mission.json", "--live", "--all-in", "--id", id];
        invoke(&kit, &run, code)["status"].clone()
    };
    assert_eq!(run("included", 0), "verified");
    // The newer 5.4 remains free. It is never allowed to substitute for the pin.
    fs::write(home.join("changed"), "").unwrap();
    assert_eq!(run("withdrawn", 1), "failed");
    assert_eq!(invoke(&kit, &["usage"], 0)["pending"], json!({}));
    let events = invoke(&kit, &["trace", "withdrawn"], 0);
    let declined = |e: &Value| e["event"] == "dispatch_declined";
    assert!(events.as_array().unwrap().iter().any(declined));
    let calls = fs::read_to_string(home.join("calls")).unwrap();
    assert_eq!(calls, "glm-5.3\n");
}

/// The models of the kit's accounts: what each costs and whether it may be asked for.
#[cfg(unix)]
fn listed(kit: &Path) -> Vec<String> {
    let models = invoke(kit, &["models"], 0);
    let rows = models["offered"].as_array().unwrap().iter();
    let rows = rows.filter(|row| row["account"] == "devin-included");
    let text = |row: &Value| {
        let (model, price) = (&row["model"], &row["price"]);
        format!("{model} {} {price} {}", row["efforts"], row["allowed"]).replace('"', "")
    };
    rows.map(text).collect()
}

#[cfg(unix)]
#[test]
fn every_model_that_devin_lists_is_shown_with_its_price() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    assert_eq!(listed(&kit).len(), 1, "nobody asked Devin yet");
    invoke(&kit, &["providers", "--refresh"], 0);
    let mut rows = listed(&kit);
    rows.sort();
    let wanted = [
        "GLM 5.3 [] free false",
        "GLM 5.4 [] free false",
        "SWE 2.1 Max Lightning [] high false",
        "SWE 2.1 Max Priority [] medium false",
        "SWE 2.1 [high,max] free true",
        "SWE 2.2 [high] free true",
        // What the pool says, until the worker has said which one that is.
        "SWE [high] null null",
    ];
    assert_eq!(rows, wanted);
    // On the map, those that nobody here may use would only hide the others.
    let map = invoke(&kit, &["map", "models"], 0).to_string();
    assert!(map.contains("SWE 2.2") && !map.contains("Lightning") && !map.contains("GLM"));
    // What costs something from now on is no longer offered to a worker for free ones.
    fs::write(home.join("changed"), "").unwrap();
    invoke(&kit, &["providers", "--refresh"], 0);
    let rows = listed(&kit);
    assert!(
        rows.contains(&"SWE 2.2 [high] low false".into()),
        "{rows:?}"
    );
}

#[cfg(unix)]
#[test]
fn with_devin_free_jobs_also_go_to_free_models_of_others() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    let pool = starter(home, "devin-max", &["--devin-free"]);
    let command = pool["resources"]["devin"]["command"].as_array().unwrap();
    assert!(command.contains(&json!("--devin-free")));
    install_devin_double(home);
    invoke(&kit, &["providers", "--refresh"], 0);
    let rows = listed(&kit);
    for model in ["GLM 5.3", "GLM 5.4", "SWE 2.2"] {
        let own = |row: &&String| row.starts_with(model) && row.ends_with("free true");
        assert_eq!(rows.iter().filter(own).count(), 1, "{model}: {rows:?}");
    }
    let mut calls = String::new();
    for n in 0..12 {
        let id = format!("job-{n}");
        invoke(&kit, &["queue", "add", "mission.json", "--id", &id], 0);
        let work = ["queue", "work", "--live", "--all-in", "--learn"];
        invoke(&kit, &work, 0);
        calls = fs::read_to_string(home.join("calls")).unwrap();
        if calls.contains("glm-") {
            break;
        }
    }
    assert!(calls.contains("glm-5."), "{calls}");
    // It asks before every call, so a price that changed after the list counts at once.
    assert!(calls.starts_with("swe-2-2-high\n"), "{calls}");
}

#[cfg(unix)]
#[test]
fn a_removed_subdirectory_does_not_block_script_renewal() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    let kit = home.join("kit");
    let reader = kit.join("claude-usage/read.mjs");
    fs::create_dir(reader.parent().unwrap()).unwrap();
    fs::write(&reader, include_bytes!("../adapters/claude-usage/read.mjs")).unwrap();
    invoke(
        &kit,
        &["run", "mission.json", "--live", "--all-in", "--id", "first"],
        0,
    );
    fs::remove_dir_all(reader.parent().unwrap()).unwrap();
    invoke(
        &kit,
        &[
            "run",
            "mission.json",
            "--live",
            "--all-in",
            "--id",
            "second",
        ],
        0,
    );
    assert_eq!(
        fs::read(&reader).unwrap(),
        include_bytes!("../adapters/claude-usage/read.mjs")
    );
}

#[cfg(unix)]
#[test]
fn removing_all_scripts_still_renews_a_noted_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    let kit = home.join("kit");
    let notes: Value =
        serde_json::from_slice(&fs::read(kit.join(".scripts.json")).unwrap()).unwrap();
    for name in notes.as_object().unwrap().keys() {
        fs::remove_file(kit.join(name)).unwrap();
    }
    let out = invoke(
        &kit,
        &["run", "mission.json", "--live", "--all-in", "--id", "first"],
        0,
    );
    assert_eq!(out["status"], "verified");
    assert_eq!(
        fs::read(kit.join("worker.py")).unwrap(),
        include_bytes!("../adapters/worker.py")
    );
}

#[cfg(unix)]
#[test]
fn a_corrupt_scripts_note_does_not_block_script_renewal() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    let kit = home.join("kit");
    fs::write(kit.join(".scripts.json"), "{broken").unwrap();
    fs::remove_file(kit.join("fence.py")).unwrap();
    let out = invoke(
        &kit,
        &["run", "mission.json", "--live", "--all-in", "--id", "first"],
        0,
    );
    assert_eq!(out["status"], "verified");
    assert_eq!(
        fs::read(kit.join("fence.py")).unwrap(),
        include_bytes!("../adapters/fence.py")
    );
    assert!(serde_json::from_slice::<Value>(&fs::read(kit.join(".scripts.json")).unwrap()).is_ok());
}

#[test]
fn peer_aliases_need_no_lowercase_copies() {
    let source = include_str!("../src/init.rs");
    assert_eq!(source.matches("host.to_ascii_lowercase()").count(), 0);
    let tmp = tempfile::tempdir().unwrap();
    let peers = (1..=16)
        .map(|n| format!("host-{n}=reader"))
        .collect::<Vec<_>>()
        .join(",");
    let kit = invoke(
        tmp.path(),
        &["init", "kit", "--model", "writer", "--peer", &peers],
        0,
    );
    assert_eq!(kit["peers"].as_array().unwrap().len(), 16);
    let err = invoke(
        tmp.path(),
        &[
            "init",
            "other",
            "--model",
            "writer",
            "--peer",
            "Mini=reader,mini=reader",
        ],
        2,
    );
    assert!(err.as_str().unwrap().contains("duplicate SSH alias mini"));
}

#[test]
fn duplicate_ssh_alias_names_the_alias_and_how_to_fix_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "mini=reader,mini=reader",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(
        text.contains("duplicate SSH alias mini; remove or rename one --peer"),
        "{text}"
    );
    assert!(!root.join("kit").exists());
}

#[test]
fn duplicate_claude_console_reports_the_duplicate_account() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--connect",
            "claude-console,claude-console",
            "--anthropic-model",
            "claude-sonnet-4-5",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(
        text.contains("duplicate connected account: claude-console"),
        "{text}"
    );
    assert!(!root.join("kit").exists());
}

#[cfg(unix)]
#[test]
fn starter_check_does_not_follow_a_symlinked_slots_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let outside = root.join("outside.py");
    fs::write(
        &outside,
        "def free_slots(total, busy):\n    return max(0, total - busy)\n",
    )
    .unwrap();
    fs::remove_file(kit.join("slots.py")).unwrap();
    std::os::unix::fs::symlink(&outside, kit.join("slots.py")).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<_> = mission["verify"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let status = Command::new(verify[0])
        .args(&verify[1..])
        .current_dir(&kit)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));

    fs::remove_file(kit.join("slots.py")).unwrap();
    fs::hard_link(&outside, kit.join("slots.py")).unwrap();
    let status = Command::new(verify[0])
        .args(&verify[1..])
        .current_dir(&kit)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
}

#[test]
fn starter_check_requires_the_original_final_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    for (text, code) in [(fixed.trim_end(), 1), (fixed.as_str(), 0)] {
        fs::write(&path, text).unwrap();
        let status = Command::new(verify[0].as_str().unwrap())
            .args(verify[1..].iter().map(|arg| arg.as_str().unwrap()))
            .current_dir(&kit)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(code), "{text:?}");
    }
}

#[test]
fn starter_check_explains_a_wrong_repair() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let mut wrong = fs::read(&path).unwrap();
    wrong[0] = b'x';
    fs::write(path, wrong).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let out = Command::new(verify[0].as_str().unwrap())
        .args(verify[1..].iter().map(|arg| arg.as_str().unwrap()))
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("slots.py does not match the requested repair"),
        "{stderr}"
    );
    assert!(
        stderr.contains("change total + busy to total - busy"),
        "{stderr}"
    );
}

#[test]
fn starter_check_explains_a_missing_slots_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::remove_file(kit.join("slots.py")).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let out = Command::new(verify[0].as_str().unwrap())
        .args(verify[1..].iter().map(|arg| arg.as_str().unwrap()))
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot read slots.py"));
    assert!(
        stderr
            .contains("restore slots.py or check its permissions, then apply the requested repair")
    );
}

#[test]
fn starter_check_rejects_a_directory_in_place_of_slots() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::remove_file(kit.join("slots.py")).unwrap();
    fs::create_dir(kit.join("slots.py")).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let status = Command::new(verify[0].as_str().unwrap())
        .args(verify[1..].iter().map(|arg| arg.as_str().unwrap()))
        .current_dir(&kit)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
}

#[test]
fn the_starter_mission_bounds_a_silent_worker_to_two_minutes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let mission: Value =
        serde_json::from_slice(&fs::read(root.join("kit/mission.json")).unwrap()).unwrap();
    assert_eq!(mission["timeout_ms"], json!(120_000));
}

#[cfg(unix)]
#[test]
fn starter_check_rejects_a_non_regular_slots_file_without_blocking() {
    use std::time::{Duration, Instant};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::remove_file(kit.join("slots.py")).unwrap();
    let fifo = Command::new("python3")
        .args(["-I", "-S", "-c", "import os, sys; os.mkfifo(sys.argv[1])"])
        .arg(kit.join("slots.py"))
        .status()
        .unwrap();
    assert!(fifo.success());
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<_> = mission["verify"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let mut child = Command::new(verify[0])
        .args(&verify[1..])
        .current_dir(&kit)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("starter check blocked on a FIFO slots.py");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(1));
}

#[cfg(unix)]
#[test]
fn unreadable_devin_workspace_names_the_flag_and_path() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let unreadable = root.join("unreadable");
    fs::create_dir(&unreadable).unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--track",
            "devin-pro",
            "--all-in",
            "--connect",
            "devin",
            "--devin-workspace",
            unreadable.to_str().unwrap(),
        ],
        2,
    );
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o700)).unwrap();
    let text = err.as_str().unwrap();
    assert!(
        text.contains("--devin-workspace") && text.contains("cannot be read"),
        "{text}"
    );
    assert!(!root.join("kit").exists());
}

#[cfg(unix)]
#[test]
fn inaccessible_devin_workspace_reports_a_permission_error() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let locked = root.join("locked");
    let nested = locked.join("trusted");
    fs::create_dir_all(&nested).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--track",
            "devin-pro",
            "--all-in",
            "--connect",
            "devin",
            "--devin-workspace",
            nested.to_str().unwrap(),
        ],
        2,
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let text = err.as_str().unwrap();
    assert!(
        text.contains("--devin-workspace") && text.contains("cannot be accessed"),
        "{text}"
    );
    assert!(!text.contains("must be an existing directory"), "{text}");
    assert!(!root.join("kit").exists());
}

#[test]
fn opus_and_fable_without_track_also_name_all_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (worker, expected) in [
        (
            "opus",
            "--connect opus requires --track claude-cli or claude-cli-dual and --all-in",
        ),
        (
            "fable",
            "--connect fable requires --track claude-cli or claude-cli-dual with fable and --all-in",
        ),
    ] {
        let err = invoke(root, &["init", "kit", "--connect", worker], 2);
        let text = err.as_str().unwrap();
        assert!(text.contains(expected), "{worker}: {text}");
        assert!(!root.join("kit").exists());
    }
}

#[test]
fn starter_check_skips_pathlib_import() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify: Vec<_> = mission["verify"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    let check = *verify.last().unwrap();
    let probe = concat!(
        "import io, os, stat, sys\n",
        "with open(sys.argv[1], 'rb') as f:\n",
        "    code = f.read()\n",
        "before = set(sys.modules)\n",
        "status = None\n",
        "try:\n",
        "    exec(compile(code, sys.argv[1], 'exec'), {'__name__': '__main__'})
",
        "except SystemExit as e:\n",
        "    status = e.code\n",
        "extra = sorted(set(sys.modules) - before)\n",
        "print(status, len(extra), *extra)\n",
    );
    let out = Command::new(verify[0])
        .args(["-I", "-S", "-c", probe, check])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), "1 0", "loaded extra modules: {stdout}");
}

#[test]
fn starter_check_does_not_read_a_replaced_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(&path, &fixed).unwrap();
    fs::write(kit.join("replacement.py"), &fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "original_open, original_read = os.open, os.read\n",
        "reads = []\n",
        "def swapped(path, *args, **kwargs):\n",
        "    os.replace('replacement.py', path)\n",
        "    return original_open(path, *args, **kwargs)\n",
        "def counted(fd, size):\n",
        "    reads.append(size)\n",
        "    return original_read(fd, size)\n",
        "os.open, os.read = swapped, counted\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(reads))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 0");
}

#[cfg(unix)]
#[test]
fn starter_check_rejects_a_file_replaced_during_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(&path, &fixed).unwrap();
    fs::write(kit.join("replacement.py"), &fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def replaced(fd, size):\n",
        "    data = read(fd, size)\n",
        "    os.rename('slots.py', 'old.py')\n",
        "    os.replace('replacement.py', 'slots.py')\n",
        "    return data\n",
        "os.read = replaced\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[cfg(unix)]
#[test]
fn starter_check_rejects_a_same_size_edit_that_restores_the_timestamp() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(&path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def changed(fd, size):\n",
        "    data = read(fd, size)\n",
        "    before = os.fstat(fd)\n",
        "    with open('slots.py', 'r+b') as f: f.write(b'x')\n",
        "    os.utime('slots.py', ns=(before.st_atime_ns, before.st_mtime_ns))\n",
        "    return data\n",
        "os.read = changed\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn starter_check_accepts_distinct_path_and_descriptor_ctimes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let check = verify.last().unwrap().as_str().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "lstat = os.lstat\n",
        "class PathStat:\n",
        "    st_ctime_ns = 0\n",
        "    def __init__(self, path):\n",
        "        self.info = lstat(path)\n",
        "    def __getattr__(self, name):\n",
        "        return getattr(self.info, name)\n",
        "os.lstat = PathStat\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args(["-I", "-S", "-c", probe, check])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn starter_check_rejects_a_file_grown_at_the_final_path_check() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "lstat = os.lstat\n",
        "calls = 0\n",
        "def grown(path):\n",
        "    global calls\n",
        "    calls += 1\n",
        "    if calls == 2:\n",
        "        with open(path, 'ab') as f: f.write(b'x')\n",
        "    return lstat(path)\n",
        "os.lstat = grown\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn starter_check_rejects_a_same_size_edit_during_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(&path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def changed(fd, size):\n",
        "    data = read(fd, size)\n",
        "    with open('slots.py', 'r+b') as f: f.write(b'x')\n",
        "    os.utime('slots.py', ns=(0, 0))\n",
        "    return data\n",
        "os.read = changed\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn starter_check_does_not_open_a_truncated_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::write(kit.join("slots.py"), "def free_slots(total, busy):\n").unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "original = os.open\n",
        "opens = []\n",
        "def counted(path, *args, **kwargs):\n",
        "    opens.append(path)\n",
        "    return original(path, *args, **kwargs)\n",
        "os.open = counted\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(opens))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 0");
}

#[test]
fn starter_check_reads_a_repair_once_without_a_buffered_wrapper() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read, fdopen = os.read, os.fdopen\n",
        "reads, wrappers = [], []\n",
        "def counted(fd, size):\n",
        "    reads.append(size)\n",
        "    return read(fd, size)\n",
        "def wrapped(*args, **kwargs):\n",
        "    wrappers.append(1)\n",
        "    return fdopen(*args, **kwargs)\n",
        "os.read, os.fdopen = counted, wrapped\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(reads), len(wrappers))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0 1 0");
}

#[test]
fn starter_check_counts_the_expected_length_once_for_short_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import builtins, os, sys\n",
        "code = open(sys.argv[1], 'rb').read()\n",
        "read = os.read\n",
        "os.read = lambda fd, size: read(fd, 1)\n",
        "counts = []\n",
        "def counted(value):\n",
        "    if isinstance(value, bytes) and value.startswith(b'def free_slots'):\n",
        "        counts.append(1)\n",
        "    return builtins.len(value)\n",
        "try:\n",
        "    exec(compile(code, sys.argv[1], 'exec'), {'len': counted})\n",
        "except SystemExit as e:\n",
        "    print(e.code, builtins.len(counts))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0 1");
}

#[test]
fn starter_check_retries_an_interrupted_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "code = open(sys.argv[1], 'rb').read()\n",
        "read = os.read\n",
        "calls = []\n",
        "def interrupted(fd, size):\n",
        "    calls.append(size)\n",
        "    if len(calls) == 1: raise InterruptedError()\n",
        "    return read(fd, size)\n",
        "os.read = interrupted\n",
        "try:\n",
        "    exec(compile(code, sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(calls))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0 2");
}

#[test]
fn starter_check_accepts_a_complete_repair_after_a_short_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def short(fd, size):\n",
        "    os.read = read\n",
        "    return read(fd, 8)\n",
        "os.read = short\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn starter_check_rejects_a_file_that_grows_during_short_reads() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def short(fd, size):\n",
        "    if os.fstat(fd).st_size == ",
        "os.stat('slots.py').st_size:\n",
        "        with open('slots.py', 'ab') as f: f.write(b'x')\n",
        "    return read(fd, 1)\n",
        "os.read = short\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[cfg(unix)]
#[test]
fn starter_check_rejects_a_link_created_during_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "def linked(fd, size):\n",
        "    data = read(fd, size)\n",
        "    os.link('slots.py', 'linked.py')\n",
        "    return data\n",
        "os.read = linked\n",
        "exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn starter_check_copies_each_short_read_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, &fixed).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "copied = []\n",
        "class Part(bytes):\n",
        "    def __add__(self, other):\n",
        "        copied.append(len(self) + len(other))\n",
        "        return Part(super().__add__(other))\n",
        "def short(fd, size):\n",
        "    return Part(read(fd, 1))\n",
        "os.read = short\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, sum(copied))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "0 0");
}

#[test]
fn starter_check_stops_at_the_first_empty_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "reads = []\n",
        "def empty(fd, size):\n",
        "    reads.append(size)\n",
        "    return b''\n",
        "os.read = empty\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(reads))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 1");
}

#[test]
fn starter_check_stops_after_a_wrong_short_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let path = kit.join("slots.py");
    let mut wrong = fs::read(&path).unwrap();
    wrong[0] = b'x';
    fs::write(path, wrong).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "read = os.read\n",
        "reads = []\n",
        "def short(fd, size):\n",
        "    reads.append(size)\n",
        "    return read(fd, 1)\n",
        "os.read = short\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(reads))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 1");
}

#[test]
fn starter_check_does_not_read_an_oversized_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::write(kit.join("slots.py"), vec![b'x'; 4096]).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "original = os.read\n",
        "reads = []\n",
        "def counted(fd, size):\n",
        "    reads.append(size)\n",
        "    return original(fd, size)\n",
        "os.read = counted\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(reads))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 0");
}

#[test]
fn starter_check_does_not_open_an_oversized_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    fs::write(kit.join("slots.py"), vec![b'x'; 4096]).unwrap();
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "original = os.open\n",
        "opens = []\n",
        "def counted(path, *args, **kwargs):\n",
        "    opens.append(path)\n",
        "    return original(path, *args, **kwargs)\n",
        "os.open = counted\n",
        "try:\n",
        "    exec(compile(open(sys.argv[1], 'rb').read(), sys.argv[1], 'exec'))\n",
        "except SystemExit as e:\n",
        "    print(e.code, len(opens))\n",
    );
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            probe,
            verify.last().unwrap().as_str().unwrap(),
        ])
        .current_dir(&kit)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "1 0");
}

#[test]
fn peer_errors_do_not_include_control_characters() {
    let tmp = tempfile::tempdir().unwrap();
    for peer in ["bad\nforged", "host@bad\nforged=model", "bad\nforged=model"] {
        let err = invoke(
            tmp.path(),
            &["init", "kit", "--model", "writer", "--peer", peer],
            2,
        );
        let text = err.as_str().unwrap();
        assert!(
            text.contains("--peer cannot contain control characters"),
            "{text}"
        );
        assert!(!text.contains("forged"), "{text}");
        assert!(!tmp.path().join("kit").exists());
    }
}

#[test]
fn missing_peer_assignment_names_the_bad_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar=reader,mini",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(
        text.contains("missing '=' in mini; use --peer ALIAS=MODEL or ALIAS@PORT=MODEL"),
        "{text}"
    );
    assert!(!root.join("kit").exists());
}

#[test]
fn missing_peer_model_names_the_peer_and_preserves_the_port() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for alias in ["mini", "mini@8000"] {
        let spec = format!("cedar=reader,{alias}=");
        let err = invoke(
            root,
            &["init", "kit", "--model", "writer", "--peer", &spec],
            2,
        );
        let text = err.as_str().unwrap();
        let expected = format!("missing model for peer mini; use --peer {alias}=MODEL");
        assert!(text.contains(&expected), "{spec}: {text}");
        assert!(!root.join("kit").exists());
    }
}

#[test]
fn absolute_peer_model_path_names_the_missing_peer_port() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar=/models/reader",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(text.contains("use --peer cedar@PORT=MODEL"), "{text}");
    assert!(!text.contains("--port"), "{text}");
    assert!(!root.join("kit").exists());
}

#[test]
fn invalid_peer_model_preserves_the_peer_port() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar@8000=bad!",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    assert!(text.contains("--peer cedar@8000=MODEL"), "{text}");
    assert!(!text.contains("--port"), "{text}");
    assert!(!root.join("kit").exists());
}

#[test]
fn invalid_peer_port_names_the_peer_and_valid_range() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for spec in [
        "mini@=reader",
        "mini@0=reader",
        "mini@abc=reader",
        "mini@65536=reader",
    ] {
        let err = invoke(
            root,
            &["init", "kit", "--model", "writer", "--peer", spec],
            2,
        );
        let text = err.as_str().unwrap();
        let expected =
            format!("invalid peer port in {spec}; use ALIAS@PORT=MODEL with port 1 through 65535");
        assert!(text.contains(&expected), "{spec}: {text}");
        assert!(!root.join("kit").exists());
    }
}

#[test]
fn model_names_and_paths_cannot_traverse_parent_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for args in [
        &["init", "kit", "--model", "org/../secret"][..],
        &[
            "init",
            "kit",
            "--port",
            "8000",
            "--model",
            "/models/../../etc/passwd",
        ],
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar@8000=/models/../secret",
        ],
    ] {
        let err = invoke(root, args, 2);
        let text = err.as_str().unwrap();
        assert!(
            text.contains("model ID or path cannot contain .. segments"),
            "{args:?}: {text}"
        );
        assert!(!root.join("kit").exists());
    }
}

#[test]
fn model_names_and_paths_cannot_be_urls_or_network_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for args in [
        &["init", "kit", "--model", "https://evil.invalid/model"][..],
        &["init", "kit", "--model", "file:///etc/passwd"],
        &["init", "kit", "--model", "//server/share/model"],
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar=//server/share/model",
        ],
        &[
            "init",
            "kit",
            "--port",
            "8000",
            "--model",
            "//server/share/model",
        ],
        &[
            "init",
            "kit",
            "--model",
            "writer",
            "--peer",
            "cedar@8000=//server/share/model",
        ],
    ] {
        let err = invoke(root, args, 2);
        let text = err.as_str().unwrap();
        assert!(
            text.contains("model ID or path cannot be a URL or network path"),
            "{args:?}: {text}"
        );
        assert!(!root.join("kit").exists());
    }
}

#[test]
fn starter_check_skips_buffering_and_extra_fstat_on_mismatch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    invoke(root, &["init", "kit"], 0);
    let kit = root.join("kit");
    let mission: Value =
        serde_json::from_slice(&fs::read(kit.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let probe = concat!(
        "import os, sys\n",
        "with open(sys.argv[1], 'rb') as f:\n",
        "    code = f.read()\n",
        "fstat = os.fstat\n",
        "fstats, buffers = 0, 0\n",
        "def counted_fstat(fd):\n",
        "    global fstats\n",
        "    fstats += 1\n",
        "    return fstat(fd)\n",
        "def counted_bytearray(*args, **kwargs):\n",
        "    global buffers\n",
        "    buffers += 1\n",
        "    return bytearray(*args, **kwargs)\n",
        "os.fstat = counted_fstat\n",
        "try:\n",
        "    exec(\n",
        "        compile(code, sys.argv[1], 'exec'),\n",
        "        {'__name__': '__main__', 'bytearray': counted_bytearray},\n",
        "    )\n",
        "except SystemExit as e:\n",
        "    print(e.code, fstats, buffers)\n",
    );
    let run = || {
        let out = Command::new(verify[0].as_str().unwrap())
            .args([
                "-I",
                "-S",
                "-c",
                probe,
                verify.last().unwrap().as_str().unwrap(),
            ])
            .current_dir(&kit)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(run(), "1 1 0");
    let path = kit.join("slots.py");
    let fixed = fs::read_to_string(&path).unwrap().replace('+', "-");
    fs::write(path, fixed).unwrap();
    assert_eq!(run(), "0 2 0");
}

#[test]
fn one_attempt_reports_every_invalid_connected_account() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let err = invoke(
        root,
        &[
            "init",
            "kit",
            "--track",
            "codex",
            "--all-in",
            "--connect",
            "codex,codex,claude,grok,agy,opus,fable",
        ],
        2,
    );
    let text = err.as_str().unwrap();
    let expected = [
        "duplicate connected account: codex",
        "--connect claude requires --track claude, claude-web, claude-cli or claude-cli-dual and --all-in",
        "--connect grok requires --track grok or grok-cli and --all-in",
        "--connect agy requires --track agy and --all-in",
        "--connect opus requires --track claude-cli or claude-cli-dual and --all-in",
        "--connect fable requires --track claude-cli or claude-cli-dual with fable and --all-in",
    ];
    let reported = expected
        .iter()
        .filter(|message| text.contains(*message))
        .count();
    assert_eq!(reported, expected.len(), "{text}");
    assert!(!root.join("kit").exists());
}

#[test]
fn init_hashes_worker_from_memory_without_rereading_it() {
    let source = include_str!("../src/init.rs");
    assert_eq!(source.matches("fs::read(&script)").count(), 0);
    let tmp = tempfile::tempdir().unwrap();
    let kit = invoke(tmp.path(), &["init", "kit"], 0);
    let root = tmp.path().join("kit");
    let mission: Value =
        serde_json::from_slice(&fs::read(root.join("mission.json")).unwrap()).unwrap();
    let verify = mission["verify"].as_array().unwrap();
    let out = Command::new(verify[0].as_str().unwrap())
        .args([
            "-I",
            "-S",
            "-c",
            "import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], 'rb').read()).hexdigest())",
        ])
        .arg(root.join("worker.py"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        kit["worker_sha256"].as_str().unwrap(),
        String::from_utf8(out.stdout).unwrap().trim()
    );
}

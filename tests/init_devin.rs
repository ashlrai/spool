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
    assert!(
        argv.windows(2)
            .any(|p| p == ["--devin-workspace", workspace.to_str().unwrap()])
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
        assert!(r["windows"].is_null() && r["follow"].is_null());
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
    let folder = tmp.path().join("trusted empty");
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
        assert!(r["follow"].is_null());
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
                .contains(&format!("missing observation for {first}"))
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
    let follow = [&setup[..], &["--follow-models"]].concat();
    reject(&[&setup[..], &["--devin-preview", "glm-5.3"]].concat());
    reject(
        &[
            &follow[..],
            &["--devin-preview", "glm-5.3", "--devin-model", "glm-5.3"],
        ]
        .concat(),
    );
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
        reject(&[&follow[..], &["--devin-preview", uid]].concat());
    }
    assert!(fs::read_dir(&empty).unwrap().next().is_none());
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
        ])
        .current_dir(home)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!home.join("kit").exists());
    assert_eq!(invoke(home, &["init", "kit"], 0)["contacted"], false);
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
fn a_first_job_without_an_answer_ends_and_frees_the_account() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    starter(home, "devin-max", &[]);
    install_devin_double(home);
    fs::write(home.join("broken"), "").unwrap();
    let run = ["run", "mission.json", "--live", "--all-in", "--id", "first"];
    assert_eq!(invoke(&kit, &run, 1)["status"], "failed");
    assert_eq!(invoke(&kit, &["usage"], 0)["pending"], json!({}));
}

#[cfg(unix)]
#[test]
fn signed_in_high_channel_qualifies_solo_and_stops_when_price_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    let pool = starter(home, "devin-max", &["--follow-models"]);
    assert_eq!(
        pool["resources"]["devin"]["follow"],
        json!({"source":"devin","channel":"swe-high","prefix":"swe-"})
    );
    assert_eq!(pool["model_sources"]["devin"]["command"][4], "--channels");
    install_devin_double(home);
    let loaded = invoke(&kit, &["models", "--refresh"], 0);
    assert_eq!(
        loaded["tracks"]["devin"]["candidate"], "swe-2-2-high",
        "{loaded}"
    );
    assert!(loaded["tracks"]["devin"]["model"].is_null());
    let good = invoke(&kit, &["models", "--qualify", "--all-in", "--live"], 0);
    assert_eq!(good["checks"]["devin"]["status"], "verified", "{good}");
    assert_eq!(good["tracks"]["devin"]["model"], "swe-2-2-high", "{good}");
    let run = |id, expected| {
        invoke(
            &kit,
            &["run", "mission.json", "--live", "--all-in", "--id", id],
            expected,
        )
    };
    assert_eq!(run("approved", 0)["status"], "verified");
    fs::write(home.join("changed"), "").unwrap();
    let denied = run("changed", 1);
    assert_eq!(denied["status"], "failed");
    assert_eq!(invoke(&kit, &["usage"], 0)["pending"], json!({}));
    let events = invoke(&kit, &["trace", "changed"], 0);
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"] == "dispatch_declined")
    );
    assert_eq!(
        fs::read_to_string(home.join("calls")).unwrap(),
        "swe-2-2-high\nswe-2-2-high\n"
    );
    let next = invoke(&kit, &["models", "--refresh"], 0);
    assert_eq!(next["tracks"]["devin"]["candidate"], "swe-2-1-high");
    assert!(next["tracks"]["devin"]["model"].is_null());
}

#[cfg(unix)]
#[test]
fn preview_is_exact_and_a_failed_refresh_cannot_retain_a_paid_variant() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let kit = home.join("kit");
    let pool = starter(
        home,
        "devin-max",
        &["--follow-models", "--devin-preview", "glm-5.3"],
    );
    let worker = &pool["resources"]["devin"];
    assert_eq!(worker["group"], "devin-included");
    assert_eq!(
        worker["follow"],
        json!({"source":"devin","channel":"preview","prefix":"glm-5.3"})
    );
    let command = worker["command"].as_array().unwrap();
    assert!(
        command
            .windows(2)
            .any(|p| p == ["--devin-preview", "glm-5.3"])
    );
    assert!(command.windows(2).any(|p| p == ["--model", "glm-5.3"]));
    assert!(command.contains(&json!("--decline-events")));
    let source = pool["model_sources"]["devin"]["command"]
        .as_array()
        .unwrap();
    assert_eq!(&source[4..], ["--channels", "--devin-preview", "glm-5.3"]);
    install_devin_double(home);
    let refresh = || invoke(&kit, &["models", "--refresh"], 0);
    let before = refresh();
    assert_eq!(before["tracks"]["devin"]["candidate"], "glm-5.3");
    assert!(before["tracks"]["devin"]["model"].is_null());
    invoke(
        &kit,
        &[
            "models",
            "--qualify",
            "--resource",
            "devin",
            "--expect-model",
            "glm-5.4",
            "--live",
            "--all-in",
        ],
        2,
    );
    assert!(!home.join("calls").exists());
    let qualified = invoke(
        &kit,
        &[
            "models",
            "--qualify",
            "--resource",
            "devin",
            "--expect-model",
            "glm-5.3",
            "--live",
            "--all-in",
        ],
        0,
    );
    assert_eq!(
        qualified["tracks"]["devin"]["model"], "glm-5.3",
        "{qualified}"
    );
    let run = |id, code| {
        invoke(
            &kit,
            &["run", "mission.json", "--live", "--all-in", "--id", id],
            code,
        )
    };
    assert_eq!(run("included", 0)["status"], "verified");
    // The newer 5.4 remains free. It is never allowed to substitute for the pin.
    fs::write(home.join("changed"), "").unwrap();
    assert_eq!(run("withdrawn", 1)["status"], "failed");
    let lost = refresh();
    assert!(lost["tracks"]["devin"]["candidate"].is_null());
    assert!(lost["tracks"]["devin"]["model"].is_null());
    assert_eq!(lost["sources"]["devin"]["failed"], true);
    fs::remove_file(home.join("changed")).unwrap();
    assert_eq!(refresh()["tracks"]["devin"]["candidate"], "glm-5.3");
    fs::write(home.join("invalid"), "").unwrap();
    let malformed = refresh();
    assert!(malformed["tracks"]["devin"]["model"].is_null());
    assert!(malformed["tracks"]["devin"]["candidate"].is_null());
    assert_eq!(
        fs::read_to_string(home.join("calls")).unwrap(),
        "glm-5.3\nglm-5.3\n"
    );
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

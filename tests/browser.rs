//! Launch the real registered host with synthetic Chrome frames. All subprocesses
//! use an isolated home, including the two browser registration directories.
#![cfg(any(target_os = "macos", target_os = "linux"))]
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const ID: &str = "abcdefghijklmnopabcdefghijklmnop";
const OTHER: &str = "baaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const READER: &str = "Operator's private reader";
const PREPARE: &[&str] = &["browser", "prepare", "profile.json", "--out", READER];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn save(path: &Path, data: Value) {
    fs::write(path, data.to_string()).unwrap();
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn permissions(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

struct Reader {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Reader {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("home")).unwrap();
        let observed = json!({"kind":"observed","max_age_seconds":300,"limit":100});
        let pool = json!({
            "version":1,"default":"local",
            "windows":{"g-week":observed,"c-week":observed,"c-day":observed,
                "o-grant":observed,"a-grant":observed,"unbound":observed,
                "month":{"kind":"monthly","limit":1}},
            "groups":{"local":{"billing":"local","slots":1,"limit":100},
                      "subscription":{"billing":"subscription","slots":1,"limit":100,"windows":["g-week"]}},
            "resources":{
                "local":{"group":"local","units":1,"context_bytes":4096,"command":["never-dispatch"]},
                "grok":{"group":"subscription","units":1,"context_bytes":4096,"command":["never-dispatch"]}
            },
            "actions":{"local":{"writer":"local"},"grok":{"writer":"grok"}}
        });
        let profile = json!({"version":1,"timezone":"UTC","interval":2,"sources":{
            "grok":{"account":"PRIVATE_ACCOUNT","windows":{"weekly":"g-week"}},
            "openai":{"account":"PRIVATE_ORG","windows":{"credit":"o-grant"}},
            "anthropic":{"account":"PRIVATE_TEAM","grant":"PRIVATE_GRANT","windows":{"credit":"a-grant"}},
            "claude":{"windows":{"This week":"c-week","24-hour limit":"c-day"}}
        }});
        save(&root.join("pool.json"), pool);
        save(&root.join("profile.json"), profile);
        Self { _dir: dir, root }
    }

    fn command(&self, path: &Path) -> Command {
        let mut cmd = Command::new(path);
        cmd.current_dir(&self.root)
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("TZ", "UTC")
            .env("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin");
        cmd
    }

    fn cli(&self, args: &[&str], expected: i32) -> Value {
        let out = self
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .args(args)
            .output()
            .unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE_"));
        }
        assert_eq!(out.status.code(), Some(expected), "{args:?} {out:?}");
        if expected == 0 {
            assert!(out.stderr.is_empty());
            serde_json::from_slice(&out.stdout).unwrap()
        } else {
            assert!(out.stdout.is_empty());
            assert!(serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"].is_string());
            Value::Null
        }
    }

    fn registry(&self, browser: &str) -> PathBuf {
        let subdir = match (std::env::consts::OS, browser) {
            ("macos", "chrome") => "Library/Application Support/Google/Chrome",
            ("macos", "chromium") => "Library/Application Support/Chromium",
            ("linux", "chrome") => ".config/google-chrome",
            ("linux", "chromium") => ".config/chromium",
            _ => unreachable!(),
        };
        self.root
            .join("home")
            .join(subdir)
            .join("NativeMessagingHosts/ai.ashlr.spool.json")
    }

    fn link(&self, operation: &str, browser: &str, id: &str, code: i32) -> Value {
        self.cli(
            &[
                "browser",
                operation,
                READER,
                "--extension-id",
                id,
                "--browser",
                browser,
            ],
            code,
        )
    }

    fn registered() -> Self {
        let f = Self::new();
        f.cli(PREPARE, 0);
        f.link("register", "chrome", ID, 0);
        f
    }

    fn send(&self, id: &str, wire: &[u8], expected: bool) {
        let path = read(&self.registry("chrome"))["path"]
            .as_str()
            .unwrap()
            .to_owned();
        let launcher = Path::new(&path);
        assert_eq!(
            launcher,
            self.root.join(READER).join(format!("host-chrome-{ID}"))
        );
        let mut child = self
            .command(launcher)
            .arg(format!("chrome-extension://{id}/"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(wire).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty());
        let (prefix, body) = out.stdout.split_at(4);
        let size = u32::from_ne_bytes(prefix.try_into().unwrap()) as usize;
        assert_eq!(size, body.len());
        assert!(size <= 32);
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            json!({"ok":expected})
        );
    }

    fn message(&self, data: Value, ok: bool) {
        self.send(ID, &frame(data.to_string().as_bytes()), ok);
    }

    fn ledger(&self) -> PathBuf {
        self.root.join(".spool/capacity.json")
    }
}

fn frame(bytes: &[u8]) -> Vec<u8> {
    let mut wire = (bytes.len() as u32).to_ne_bytes().to_vec();
    wire.extend(bytes);
    wire
}

fn report(source: &str, at: u64, rows: Value) -> Value {
    json!({"version":1,"observed_at":at,"source":source,"rows":rows})
}

fn grok(at: u64) -> Value {
    // Choose a UTC boundary two calendar days ahead, independent of test date.
    let mut days = at / 86400 + 2;
    let mut year = 1970u64;
    loop {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let feb = if leap { 29 } else { 28 };
        for (month, length) in [
            ("Jan", 31),
            ("Feb", feb),
            ("Mar", 31),
            ("Apr", 30),
            ("May", 31),
            ("Jun", 30),
            ("Jul", 31),
            ("Aug", 31),
            ("Sep", 30),
            ("Oct", 31),
            ("Nov", 30),
            ("Dec", 31),
        ] {
            if days < length {
                let reset = format!("Resets {month} {}, {year} (UTC)", days + 1);
                return report("grok", at, json!([["weekly", "25% used", reset]]));
            }
            days -= length;
        }
        year += 1;
    }
}

#[test]
fn private_prepare_and_reversible_registration_are_scoped_to_the_temp_home() {
    let f = Reader::new();
    let ready = f.cli(PREPARE, 0);
    assert_eq!(ready["registered"], false);
    assert_eq!(ready["enabled"], false);
    assert_eq!(
        ready["sources"],
        json!(["anthropic", "claude", "grok", "openai"])
    );
    let reader = f.root.join(READER);
    assert_eq!(permissions(&reader), 0o700);
    assert_eq!(permissions(&reader.join("binding.json")), 0o600);
    assert_eq!(
        fs::read_to_string(reader.join(".gitignore")).unwrap(),
        "*\n"
    );
    let manifest = read(&reader.join("extension/manifest.json"));
    assert_eq!(manifest["manifest_version"], 3);
    assert_eq!(manifest["incognito"], "not_allowed");
    assert_eq!(
        manifest["host_permissions"],
        json!([
            "https://platform.claude.com/*",
            "https://claude.ai/*",
            "https://grok.com/*",
            "https://platform.openai.com/*"
        ])
    );
    let config = fs::read_to_string(reader.join("extension/config.js")).unwrap();
    for private in ["PRIVATE_GRANT", "g-week", "pool.json", "pool_sha256"] {
        assert!(!config.contains(private));
    }
    f.cli(PREPARE, 2);
    f.link("register", "chrome", "invalid", 2);
    for browser in ["chrome", "chromium"] {
        let path = f.registry(browser);
        assert!(!path.exists());
        let receipt = f.link("register", browser, ID, 0);
        assert_eq!(receipt["manifest"], json!(path));
        assert!(
            path.canonicalize()
                .unwrap()
                .starts_with(f.root.join("home"))
        );
        let entry = read(&path);
        let host = reader.join(format!("host-{browser}-{ID}"));
        assert_eq!(entry["path"], json!(host));
        assert_eq!(
            entry["allowed_origins"],
            json!([format!("chrome-extension://{ID}/")])
        );
        assert_eq!(permissions(&host), 0o700);
        assert_eq!(permissions(&path), 0o600);
        f.link("register", browser, OTHER, 2);
        f.link("unregister", browser, OTHER, 2);
        assert_eq!(read(&path), entry);
        assert!(!reader.join(format!("host-{browser}-{OTHER}")).exists());
        f.link("unregister", browser, ID, 0);
        assert!(!path.exists() && !host.exists());
    }
}

#[test]
fn repeated_prepare_is_refused_without_starting_python() {
    let f = Reader::new();
    let system = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";
    let bin = f.root.join("bin");
    let log = f.root.join("python-starts");
    let shim = bin.join("python3");
    fs::create_dir(&bin).unwrap();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho start >> '{}'\nPATH={system}\nexport PATH\nexec python3 \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str], expected: i32, starts: usize| {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("PATH", format!("{}:{system}", bin.display()))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(expected), "{out:?}");
        let seen = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen.lines().count(), starts, "{args:?}");
    };
    // These intervals are too long for the pool's window lifetime.
    let path = f.root.join("profile.json");
    let good = read(&path);
    for interval in 5..15 {
        let mut bad = good.clone();
        bad["interval"] = json!(interval);
        save(&path, bad);
        run(PREPARE, 2, 0);
    }
    save(&path, good);
    // Only the first call can succeed, so only it may start Python.
    for expected in [0, 2, 2] {
        run(PREPARE, expected, 1);
    }
    let path = f.root.join("pool.json");
    let mut pool = read(&path);
    pool["groups"]["subscription"]["limit"] = json!(200);
    save(&path, pool);
    let register = ["browser", "register", READER, "--extension-id", ID];
    run(&register, 2, 1);
}

#[test]
fn prepare_refuses_a_linked_profile_and_does_not_quote_it() {
    let f = Reader::new();
    let profile = f.root.join("profile.json");
    std::os::unix::fs::symlink(&profile, f.root.join("linked.json")).unwrap();
    f.cli(&["browser", "prepare", "linked.json", "--out", READER], 2);
    assert!(!f.root.join(READER).exists());

    fs::write(&profile, br#""PRIVATE_PROFILE""#).unwrap();
    f.cli(PREPARE, 2);
    assert!(!f.root.join(READER).exists());
}

#[test]
fn prepare_names_a_missing_profile() {
    let f = Reader::new();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "prepare", "missing.json", "--out", READER])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("No browser profile at"), "{error}");
    assert!(error.contains("missing.json"), "{error}");
    assert!(!f.root.join(READER).exists());
}

#[test]
fn status_is_a_private_read_only_check_and_never_guesses_extension_state() {
    let f = Reader::new();
    let status = || f.cli(&["browser", "status"], 0);
    for browser in ["chrome", "chromium"] {
        let report = f.cli(&["browser", "status", "--browser", browser], 0);
        assert_eq!(
            report,
            json!({
                "version":1, "browser":browser, "state":"not_registered", "registered":false,
                "extension_installed":null, "enabled":null, "pool_matches":null, "sources":[], "activity":null
            })
        );
        assert!(!f.registry(browser).parent().unwrap().exists());
    }
    f.cli(PREPARE, 0);
    f.link("register", "chromium", ID, 0);
    assert_eq!(status()["registered"], false);
    assert_eq!(
        f.cli(&["browser", "status", "--browser", "chromium"], 0)["state"],
        "registered"
    );
    f.link("register", "chrome", ID, 0);
    let before = fs::read(f.registry("chrome")).unwrap();
    let fresh = status();
    assert_eq!(fresh["state"], "registered");
    assert_eq!(fresh["registered"], true);
    assert_eq!(fresh["pool_matches"], true);
    assert_eq!(
        fresh["sources"],
        json!(["anthropic", "claude", "grok", "openai"])
    );
    assert_eq!(fresh["activity"]["claude"]["mapped"], 2);
    assert_eq!(fresh["activity"]["grok"]["fresh"], 0);
    assert!(fresh["activity"]["grok"]["last_observed_at"].is_null());
    assert!(!f.root.join(".spool").exists());

    let at = now() - 3;
    f.message(grok(at), true);
    let ledger = fs::read(f.ledger()).unwrap();
    let observed = status();
    assert_eq!(observed["activity"]["grok"]["fresh"], 1);
    assert_eq!(observed["activity"]["grok"]["last_observed_at"], at);
    assert_eq!(fs::read(f.ledger()).unwrap(), ledger);
    assert_eq!(fs::read(f.registry("chrome")).unwrap(), before);
    f.message(report("grok", at + 1, json!([])), false);
    let withdrawn = status();
    assert_eq!(withdrawn["activity"]["grok"]["fresh"], 0);
    assert_eq!(withdrawn["activity"]["grok"]["unavailable_at"], at + 1);
    fs::write(f.ledger(), b"PRIVATE_MALFORMED_LEDGER").unwrap();
    let unreadable = status();
    assert_eq!(unreadable["state"], "registered");
    assert!(unreadable["activity"].is_null());
    assert_eq!(fs::read(f.ledger()).unwrap(), b"PRIVATE_MALFORMED_LEDGER");
    for value in [fresh, observed, withdrawn] {
        assert_eq!(value.get("enabled"), Some(&Value::Null));
        assert_eq!(value.get("extension_installed"), Some(&Value::Null));
        for private in [
            READER,
            "PRIVATE_",
            "g-week",
            ID,
            "pool.json",
            "remaining_bps",
        ] {
            assert!(!value.to_string().contains(private));
        }
    }
}

#[test]
fn status_rejects_modified_native_manifests_without_following_redirects() {
    let f = Reader::registered();
    let path = f.registry("chrome");
    let good = fs::read(&path).unwrap();
    let before = read(&path);
    let check = || {
        let report = f.cli(&["browser", "status"], 0);
        assert_eq!(report["state"], "invalid_registration");
        assert!(report["registered"].is_null());
        assert!(report["enabled"].is_null());
        assert!(report["activity"].is_null());
        assert_eq!(report["sources"], json!([]));
    };
    for (key, change) in [
        ("type", json!("PRIVATE_PIPE")),
        (
            "allowed_origins",
            json!([format!("chrome-extension://{ID}/"), "*"]),
        ),
        (
            "allowed_origins",
            json!([format!("chrome-extension://{OTHER}/")]),
        ),
        ("path", json!("relative/PRIVATE_SCRIPT")),
        ("extra", json!(true)),
    ] {
        let mut changed = before.clone();
        changed[key] = change;
        fs::write(&path, serde_json::to_vec_pretty(&changed).unwrap()).unwrap();
        check();
    }
    let duplicate =
        String::from_utf8(good.clone())
            .unwrap()
            .replacen('{', "{\"path\":\"PRIVATE_SCRIPT\",", 1);
    fs::write(&path, duplicate).unwrap();
    check();
    fs::write(&path, vec![b' '; 16 * 1024 + 1]).unwrap();
    check();
    fs::write(&path, good).unwrap();
    let alias = path.with_extension("copy");
    fs::hard_link(&path, &alias).unwrap();
    check();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&alias, &path).unwrap();
    check();
    assert!(path.is_symlink());
}

#[test]
fn status_reports_stale_or_unusable_readers_without_running_them() {
    let f = Reader::registered();
    let status = || f.cli(&["browser", "status"], 0);
    let reader = f.root.join(READER);
    let path = f.root.join("pool.json");
    let pool = read(&path);
    let mut changed = pool.clone();
    changed["groups"]["subscription"]["limit"] = json!(200);
    save(&path, changed);
    let mismatch = status();
    assert_eq!(mismatch["registered"], true);
    assert_eq!(mismatch["state"], "pool_mismatch");
    assert_eq!(mismatch["pool_matches"], false);
    assert!(mismatch["activity"].is_null());
    fs::write(&path, "PRIVATE_MALFORMED_POOL").unwrap();
    let broken = status();
    assert_eq!(broken["state"], "pool_unavailable");
    assert!(broken["pool_matches"].is_null());
    save(&path, pool);
    fs::copy(&path, f.root.join("second.json")).unwrap();
    assert_eq!(
        f.cli(&["browser", "status", "--pool", "second.json"], 0)["state"],
        "pool_mismatch"
    );
    fs::rename(&path, f.root.join("moved.json")).unwrap();
    assert_eq!(status()["state"], "pool_unavailable");
    fs::rename(f.root.join("moved.json"), &path).unwrap();
    assert_eq!(status()["state"], "registered");

    let marker = f.root.join("unexpected");
    for file in [
        "host.py",
        "binding.json",
        "extension/config.js",
        &format!("host-chrome-{ID}"),
    ] {
        let file = reader.join(file);
        let expected = fs::read(&file).unwrap();
        fs::write(&file, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        let report = status();
        assert_eq!(report["state"], "invalid_reader");
        assert_eq!(report["registered"], true);
        assert!(report["activity"].is_null());
        assert!(!marker.exists());
        fs::write(&file, expected).unwrap();
    }
    fs::write(reader.join("extension/unrecognized"), "").unwrap();
    assert_eq!(status()["state"], "invalid_reader");
    fs::remove_dir_all(&reader).unwrap();
    assert_eq!(status()["state"], "invalid_reader");
    assert!(f.registry("chrome").exists());
}

#[test]
fn register_recovers_an_exact_launcher_left_without_a_manifest() {
    let f = Reader::registered();
    let path = f.registry("chrome");
    let host = f.root.join(READER).join(format!("host-chrome-{ID}"));
    fs::remove_file(&path).unwrap();
    assert!(host.exists());
    f.link("register", "chrome", ID, 0);
    assert_eq!(f.cli(&["browser", "status"], 0)["state"], "registered");

    // A repeated registration is refused and leaves the working host alone.
    f.link("register", "chrome", ID, 2);
    assert_eq!(f.cli(&["browser", "status"], 0)["state"], "registered");

    fs::remove_file(&path).unwrap();
    fs::write(&host, "changed").unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(&host).unwrap(), "changed");
}

#[test]
fn unregister_can_retry_after_the_launcher_could_not_be_removed() {
    let f = Reader::registered();
    let path = f.registry("chrome");
    let host = f.root.join(READER).join(format!("host-chrome-{ID}"));
    // A directory here makes file removal fail, even for root.
    fs::remove_file(&host).unwrap();
    fs::create_dir(&host).unwrap();
    f.link("unregister", "chrome", ID, 2);
    assert!(path.exists());

    // The launcher is gone but its manifest remains, as after an interruption.
    fs::remove_dir(&host).unwrap();
    f.link("unregister", "chrome", ID, 0);
    assert!(!path.exists() && !host.exists());
}

#[test]
fn deleted_reader_can_only_unregister_the_original_host() {
    let f = Reader::registered();
    fs::remove_dir_all(f.root.join(READER)).unwrap();
    f.link("unregister", "chrome", OTHER, 2);
    assert!(f.registry("chrome").exists());
    f.link("unregister", "chrome", ID, 0);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn deleted_reader_unregisters_through_a_linked_parent() {
    let f = Reader::registered();
    fs::remove_dir_all(f.root.join(READER)).unwrap();
    std::os::unix::fs::symlink(&f.root, f.root.join("alias")).unwrap();
    let reader = format!("alias/{READER}");
    let args = ["browser", "unregister", &reader, "--extension-id", ID];
    f.cli(&args, 0);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn deleted_reader_unregisters_when_its_parent_was_also_removed() {
    let f = Reader::new();
    let nested = format!("nested/{READER}");
    fs::create_dir(f.root.join("nested")).unwrap();
    f.cli(&["browser", "prepare", "profile.json", "--out", &nested], 0);
    f.cli(&["browser", "register", &nested, "--extension-id", ID], 0);
    fs::remove_dir_all(f.root.join("nested")).unwrap();
    std::os::unix::fs::symlink(&f.root, f.root.join("alias")).unwrap();
    let reader = format!("alias/{nested}");
    f.cli(&["browser", "unregister", &reader, "--extension-id", ID], 0);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn status_accepts_registration_under_a_symlinked_home() {
    let f = Reader::new();
    let alias = f.root.join("home-link");
    std::os::unix::fs::symlink(f.root.join("home"), &alias).unwrap();
    let cli = |args: &[&str]| {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("HOME", &alias)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?} {out:?}");
        assert!(out.stderr.is_empty());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    cli(PREPARE);
    cli(&["browser", "register", READER, "--extension-id", ID]);
    let report = cli(&["browser", "status"]);
    assert_eq!(report["state"], "registered");
    assert_eq!(report["registered"], true);
    cli(&["browser", "unregister", READER, "--extension-id", ID]);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn unregister_reports_when_no_host_is_registered() {
    let f = Reader::new();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args([
            "browser",
            "unregister",
            READER,
            "--extension-id",
            ID,
            "--browser",
            "chromium",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("no chromium host is registered"), "{error}");
    assert!(
        error.contains("spool browser status --browser chromium"),
        "{error}"
    );
}

#[test]
fn register_reports_when_a_host_is_already_registered() {
    let f = Reader::registered();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args([
            "browser",
            "register",
            READER,
            "--extension-id",
            OTHER,
            "--browser",
            "chrome",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(
        error.contains("a chrome host is already registered"),
        "{error}"
    );
    assert!(
        error.contains("spool browser status --browser chrome"),
        "{error}"
    );
}

#[test]
fn register_names_a_missing_reader_and_the_prepare_step() {
    let f = Reader::new();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args([
            "browser",
            "register",
            "missing-reader",
            "--extension-id",
            ID,
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(
        error.contains("no prepared reader at missing-reader"),
        "{error}"
    );
    assert!(error.contains("spool browser prepare"), "{error}");
    assert!(!f.registry("chrome").exists());
}

#[test]
fn successful_register_reuses_the_python_checked_during_prepare() {
    let f = Reader::new();
    let system = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";
    let bin = f.root.join("bin");
    let log = f.root.join("python-starts");
    let shim = bin.join("python3");
    fs::create_dir(&bin).unwrap();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho start >> '{}'\nPATH={system}\nexport PATH\nexec python3 \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str], starts: usize| {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("PATH", format!("{}:{system}", bin.display()))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?} {out:?}");
        assert!(out.stderr.is_empty());
        let seen = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen.lines().count(), starts, "{args:?}");
    };
    run(PREPARE, 1);
    run(&["browser", "register", READER, "--extension-id", ID], 1);
}

#[test]
fn repeated_register_is_refused_without_starting_python() {
    let f = Reader::registered();
    let system = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";
    let bin = f.root.join("bin");
    let log = f.root.join("python-starts");
    let shim = bin.join("python3");
    fs::create_dir(&bin).unwrap();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho start >> '{}'\nPATH={system}\nexport PATH\nexec python3 \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    for id in [ID, OTHER] {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("PATH", format!("{}:{system}", bin.display()))
            .args([
                "browser",
                "register",
                READER,
                "--extension-id",
                id,
                "--browser",
                "chrome",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let seen = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen.lines().count(), 0, "{id}");
    }
}

#[test]
fn a_reading_with_another_end_that_leaves_less_counts_at_once() {
    let f = Reader::registered();
    let at = now() - 5;
    f.message(grok(at), true);
    let mut changed = grok(at + 86400);
    changed["observed_at"] = json!(at + 1);
    changed["rows"][0][1] = json!("100% used");
    f.message(changed, true);
    let usage = f.cli(&["usage"], 0);
    assert_eq!(usage["windows"]["g-week"]["remaining"], 0);
    assert_eq!(usage["windows"]["g-week"]["doubt"], true);
    assert!(usage["windows"]["unbound"]["unavailable_at"].is_null());
    f.message(grok(at + 2), true);
    f.message(grok(at), false);
    assert_eq!(f.cli(&["usage"], 0)["windows"]["g-week"]["remaining"], 75);
}

#[test]
fn a_profile_hears_which_window_is_missing_and_why_another_does_not_do() {
    let f = Reader::new();
    let original = read(&f.root.join("profile.json"));
    let error = |window: &str| {
        let mut profile = original.clone();
        profile["sources"]["grok"]["windows"]["weekly"] = json!(window);
        save(&f.root.join("profile.json"), profile);
        let spool = Path::new(env!("CARGO_BIN_EXE_spool"));
        let out = f.command(spool).args(PREPARE).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let body: Value = serde_json::from_slice(&out.stderr).unwrap();
        body["error"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        error("g-weeks"),
        "grok names window g-weeks, which is not in the pool"
    );
    // This one is there, but nobody can read it.
    let says = "set an observed window lifetime longer than the poll interval for month";
    assert_eq!(error("month"), says);
}

#[test]
fn a_reader_works_with_a_pool_that_begins_with_a_byte_order_mark() {
    let f = Reader::new();
    let pool = fs::read(f.root.join("pool.json")).unwrap();
    fs::write(
        f.root.join("pool.json"),
        [b"\xef\xbb\xbf", &pool[..]].concat(),
    )
    .unwrap();
    f.cli(PREPARE, 0);
    f.link("register", "chrome", ID, 0);
    let status = f.cli(&["browser", "status"], 0);
    assert_eq!(status["state"], "registered", "{status}");
}

#[test]
fn conflicting_profiles_and_changed_artifacts_cannot_be_registered() {
    let f = Reader::new();
    let original = read(&f.root.join("profile.json"));
    for (name, value) in [
        ("grok", &original["sources"]["grok"]),
        ("weekly", &original["sources"]["grok"]["windows"]["weekly"]),
    ] {
        let key = format!("\"{name}\":");
        let duplicate = original
            .to_string()
            .replacen(&key, &format!("{key}{value},{key}"), 1);
        fs::write(f.root.join("profile.json"), duplicate).unwrap();
        f.cli(PREPARE, 2);
        assert!(!f.root.join(READER).exists());
    }
    for (pointer, value) in [
        ("/sources/grok/windows/weekly", json!("o-grant")),
        ("/sources/grok/windows/weekly", json!("month")),
        ("/sources/grok/windows/weekly", json!("unknown")),
        ("/sources/grok/account", Value::Null),
        ("/sources/anthropic/grant", Value::Null),
        ("/sources/claude/windows", json!({"unknown":"c-week"})),
        ("/interval", json!(5)),
    ] {
        let mut invalid = original.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        save(&f.root.join("profile.json"), invalid);
        f.cli(PREPARE, 2);
        assert!(!f.root.join(READER).exists());
    }
    save(&f.root.join("profile.json"), original);
    let pool = read(&f.root.join("pool.json"));
    let mut conflict = pool.clone();
    conflict["collectors"] = json!({"poll":{"command":["never-dispatch"],"windows":["g-week"]}});
    save(&f.root.join("pool.json"), conflict);
    f.cli(PREPARE, 2);
    save(&f.root.join("pool.json"), pool);
    f.cli(PREPARE, 0);
    fs::write(f.root.join(READER).join("extension/read.js"), "changed").unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn register_rejects_shared_reader_files_and_directories() {
    let f = Reader::new();
    f.cli(PREPARE, 0);
    let reader = f.root.join(READER);
    let host = reader.join("host.py");

    let alias = f.root.join("host-alias.py");
    fs::hard_link(&host, &alias).unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
    fs::remove_file(&alias).unwrap();

    fs::set_permissions(&host, fs::Permissions::from_mode(0o644)).unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
    fs::set_permissions(&host, fs::Permissions::from_mode(0o600)).unwrap();

    fs::set_permissions(&reader, fs::Permissions::from_mode(0o755)).unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
    fs::set_permissions(&reader, fs::Permissions::from_mode(0o700)).unwrap();

    f.link("register", "chrome", ID, 0);
    assert!(f.registry("chrome").exists());
}

#[test]
fn native_host_rejects_untrusted_frames_and_wrong_pool_without_writing() {
    let f = Reader::registered();
    let at = now();
    let raw = grok(at).to_string();
    f.send(OTHER, &frame(raw.as_bytes()), false);
    for bad in [
        vec![1, 0],
        0u32.to_ne_bytes().to_vec(),
        32769u32.to_ne_bytes().to_vec(),
        u32::MAX.to_ne_bytes().to_vec(),
        frame(&[0xff]),
        frame(br#"{"source":"PRIVATE_ROW"}"#),
        frame(raw.replacen('{', r#"{"source":"grok","#, 1).as_bytes()),
        {
            let mut short = frame(raw.as_bytes());
            short.pop();
            short
        },
    ] {
        f.send(ID, &bad, false);
    }
    f.message(grok(at - 60), false);
    f.message(grok(at + 600), false);
    f.message(report("unbound", at, json!([])), false);
    let mut redirected = grok(at);
    redirected["windows"] = json!({"weekly":"unbound"});
    f.message(redirected, false);
    assert!(!f.ledger().exists());

    let mut changed = read(&f.root.join("pool.json"));
    changed["groups"]["subscription"]["limit"] = json!(200);
    save(&f.root.join("pool.json"), changed);
    f.message(grok(now()), false);
    f.message(report("grok", now(), json!([])), false);
    assert!(!f.ledger().exists());
}

#[test]
fn native_rows_update_only_bound_windows_and_withdraw_unreliable_readings() {
    let f = Reader::registered();
    let at = now() - 8;
    let mut at_limit = grok(at).to_string().into_bytes();
    at_limit.resize(32768, b' ');
    f.send(ID, &frame(&at_limit), true);
    f.message(
        report(
            "openai",
            at,
            json!([["Jan 1, 2020", "Active", "$12.34 / $100.00", "Jan 3, 2099"]]),
        ),
        true,
    );
    f.message(
        report(
            "anthropic",
            at,
            json!([[
                "PRIVATE_GRANT",
                "$125.00 of $200.00",
                "API",
                "Jan 3, 2099",
                "Jan 1, 2020"
            ]]),
        ),
        true,
    );
    let reset = if at % 86400 < 43200 {
        "Resets at 6:00 PM"
    } else {
        "Resets at 6:00 AM"
    };
    f.message(
        report(
            "claude",
            at,
            json!([
                ["This week", "38% used", reset],
                ["24-hour limit", "$3.00 / $10.00 USD used", reset]
            ]),
        ),
        true,
    );
    let usage = f.cli(&["usage"], 0);
    for (id, bps) in [
        ("g-week", 7500),
        ("o-grant", 1234),
        ("a-grant", 6250),
        ("c-week", 6200),
        ("c-day", 7000),
    ] {
        assert_eq!(usage["windows"][id]["observed_remaining_bps"], bps);
    }
    assert!(!fs::read_to_string(f.ledger()).unwrap().contains("PRIVATE_"));
    f.message(
        report(
            "grok",
            at + 1,
            json!([["unbound", "10% used", "PRIVATE_ROW"]]),
        ),
        false,
    );
    let blocked = f.cli(&["usage"], 0);
    assert_eq!(blocked["windows"]["g-week"]["unavailable_at"], at + 1);
    assert_eq!(blocked["windows"]["g-week"]["remaining"], 0);
    assert!(blocked["windows"]["unbound"]["unavailable_at"].is_null());
    assert!(blocked["windows"]["unbound"]["observed_at"].is_null());
    assert_eq!(blocked["windows"]["o-grant"]["remaining"], 12);
    f.message(grok(at + 1), false);
    f.message(grok(at + 2), true);
    assert_eq!(f.cli(&["usage"], 0)["windows"]["g-week"]["remaining"], 75);
    f.message(report("claude", at + 3, json!([])), false);
    let missing = f.cli(&["usage"], 0);
    for id in ["c-day", "c-week"] {
        assert_eq!(missing["windows"][id]["remaining"], 0);
        assert_eq!(missing["windows"][id]["unavailable_at"], at + 3);
    }
    assert_eq!(missing["windows"]["g-week"]["remaining"], 75);
    assert!(!fs::read_to_string(f.ledger()).unwrap().contains("PRIVATE_"));
}

/// Claude Duet's 24 hours start with the first use. Until then the page names no end for
/// them, and the week beside them still counts.
#[test]
fn a_day_of_duet_that_nobody_used_yet_leaves_claude_its_week() {
    let f = Reader::registered();
    let at = now() - 8;
    let reset = if at % 86400 < 43200 {
        "Resets at 6:00 PM"
    } else {
        "Resets at 6:00 AM"
    };
    let page = |at, used, end| {
        let day = [json!("24-hour limit"), json!(used), json!(end)];
        report("claude", at, json!([["This week", "38% used", reset], day]))
    };
    for (seconds, used, end, left) in [
        (0, "$0.00 / $10.00 USD used", "", 100),
        // The end that stands in moves along until somebody uses it.
        (2, "$0.00 / $10.00 USD used", "", 100),
        (4, "$3.00 / $10.00 USD used", reset, 70),
    ] {
        f.message(page(at + seconds, used, end), true);
        let windows = &f.cli(&["usage"], 0)["windows"];
        assert_eq!(windows["c-week"]["remaining"], 62);
        assert_eq!(windows["c-day"]["remaining"], left);
    }
    // One that was used has an end, so this page was not read right.
    f.message(page(at + 6, "$3.00 / $10.00 USD used", ""), false);
    assert_eq!(f.cli(&["usage"], 0)["windows"]["c-day"]["remaining"], 0);
}

#[test]
fn offers_of_an_account_that_spool_does_not_keep_them_for_are_refused_at_once() {
    let f = Reader::new();
    let mut profile = read(&f.root.join("profile.json"));
    profile["sources"] = json!({"claude":{"windows":{"This week":"claude-week"},"offers":true}});
    save(&f.root.join("profile.json"), profile);
    let mut pool = read(&f.root.join("pool.json"));
    pool["windows"]["claude-week"] = pool["windows"]["c-week"].clone();
    // Every reading of the other one would be rejected later.
    for (group, code) in [("claude-max", 2), ("claude", 0)] {
        let mut pool = pool.clone();
        pool["groups"][group] =
            json!({"billing":"subscription","slots":1,"limit":100,"windows":["claude-week"]});
        save(&f.root.join("pool.json"), pool);
        f.cli(PREPARE, code);
    }
}

/// Claude can take a card of Duet away. The week stands there as always.
#[test]
fn a_card_that_is_gone_from_claudes_page_takes_only_its_own_limit_with_it() {
    let f = Reader::registered();
    let at = now() - 8;
    let reset = if at % 86400 < 43200 {
        "Resets at 6:00 PM"
    } else {
        "Resets at 6:00 AM"
    };
    let (week, day) = (
        json!(["This week", "38% used", reset]),
        json!(["24-hour limit", "$3.00 / $10.00 USD used", reset]),
    );
    f.message(report("claude", at, json!([week, day])), true);
    f.message(report("claude", at + 2, json!([week])), true);
    let windows = &f.cli(&["usage"], 0)["windows"];
    assert_eq!(windows["c-week"]["remaining"], 62);
    assert_eq!(windows["c-day"]["remaining"], 0);
    assert_eq!(windows["c-day"]["unavailable_at"], at + 2);
    // Without the week this may be another page.
    f.message(report("claude", at + 4, json!([day])), false);
    let windows = &f.cli(&["usage"], 0)["windows"];
    assert_eq!(windows["c-week"]["remaining"], 0);
}

#[test]
fn a_reset_without_a_zone_needs_the_time_zone_of_this_computer() {
    let f = Reader::new();
    let mut profile = read(&f.root.join("profile.json"));
    profile["timezone"] = json!("Asia/Kolkata");
    save(&f.root.join("profile.json"), profile);
    f.cli(PREPARE, 0);
    f.link("register", "chrome", ID, 0);
    let rows = json!([
        ["This week", "38% used", "Resets at 6:00 PM"],
        [
            "24-hour limit",
            "$3.00 / $10.00 USD used",
            "Resets at 6:00 PM"
        ]
    ]);
    f.message(report("claude", now(), rows), false);
    assert_eq!(f.cli(&["usage"], 0)["windows"]["c-week"]["remaining"], 0);
    // Grok's page names UTC, so it stays readable.
    f.message(grok(now()), true);
}

#[test]
fn reset_needs_fresh_grok_evidence_and_grant_before_automatic_placement() {
    let f = Reader::registered();
    fs::write(f.root.join("code"), "broken").unwrap();
    save(
        &f.root.join("mission.json"),
        json!({
            "version":1,"family":"repair","root":".","goal":"repair","files":["code"],
            "writable":["code"],"verify":["never-dispatch"],"budget":1,"timeout_ms":5000
        }),
    );
    // Seed a short synthetic period through the CLI. Only the test clock
    // interval is shortened. The next reading uses the normal weekly parser.
    let at = now();
    let sample = f.root.join("empty.json");
    save(
        &sample,
        json!({"version":1,"observed_at":at,
        "windows":{"g-week":{"remaining_bps":0,"reset_at":at+2}}}),
    );
    let result = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .arg("observe")
        .stdin(fs::File::open(sample).unwrap())
        .output()
        .unwrap();
    assert!(result.status.success());
    let plan = ["plan", "mission.json", "--allow", "subscription"];
    assert_eq!(f.cli(&plan, 0)["action"], "local");
    while now() < at + 2 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(f.cli(&plan, 0)["action"], "local");
    f.message(grok(now()), true);
    assert_eq!(f.cli(&["plan", "mission.json"], 0)["action"], "local");
    let choice = f.cli(&plan, 0);
    assert_eq!(choice["action"], "grok");
    assert_eq!(choice["dispatched"], false);
    f.message(report("grok", now(), json!([])), false);
    assert_eq!(f.cli(&plan, 0)["action"], "local");
    assert_eq!(f.cli(&["usage"], 0)["spent"], json!({}));
    assert!(!f.root.join(".spool/runs").exists());
}

#[test]
fn access_permission_requests_require_a_pool_pin() {
    let f = Reader::new();
    for action in ["accessibility", "automation"] {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .args(["browser", "access", "--request", action])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{action}");
        assert!(out.stdout.is_empty());
        let wrong: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(wrong["help"], "spool browser access --help", "{action}");
    }
}

#[test]
fn access_rejects_malformed_pool_pins_as_command_mistakes() {
    let f = Reader::new();
    for pin in ["0".repeat(63), "A".repeat(64), "g".repeat(64)] {
        for request in [false, true] {
            let mut command = f.command(Path::new(env!("CARGO_BIN_EXE_spool")));
            command.args(["browser", "access", "--expect-pool", pin.as_str()]);
            if request {
                command.args(["--request", "automation"]);
            }
            let out = command.output().unwrap();
            assert_eq!(out.status.code(), Some(2), "{pin} request={request}");
            assert!(out.stdout.is_empty());
            let wrong: Value = serde_json::from_slice(&out.stderr).unwrap();
            assert_eq!(
                wrong["help"], "spool browser access --help",
                "{pin} request={request}"
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn access_errors_never_quote_the_pool() {
    let f = Reader::new();
    let path = f.root.join("pool.json");
    let mut pool = read(&path);
    pool["version"] = json!("PRIVATE_TOKEN");
    save(&path, pool);
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("PRIVATE_"));
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("Cannot read a valid pool"), "{error}");
    assert!(error.contains("pool.json"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_pin_mismatch_names_the_pool_and_next_step() {
    let f = Reader::new();
    let pin = "0".repeat(64);
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args([
            "browser",
            "access",
            "--request",
            "automation",
            "--expect-pool",
            pin.as_str(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("does not match the current pool"), "{error}");
    assert!(error.contains("spool browser access"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_names_a_missing_pool() {
    let f = Reader::new();
    fs::remove_file(f.root.join("pool.json")).unwrap();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("No pool file at"), "{error}");
    assert!(error.contains("pool.json"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_says_when_the_pool_cannot_be_opened() {
    let f = Reader::new();
    let path = f.root.join("pool.json");
    let check = || {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .args(["browser", "access"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let body: Value = serde_json::from_slice(&out.stderr).unwrap();
        let error = body["error"].as_str().unwrap();
        assert!(error.contains("Cannot open the pool file at"), "{error}");
        assert!(error.contains("pool.json"), "{error}");
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    check();
    // A link to itself exists but can never be opened.
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&path, &path).unwrap();
    check();
    // A link whose target is gone is still there to repair.
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(f.root.join("moved.json"), &path).unwrap();
    check();
}

#[cfg(target_os = "macos")]
#[test]
fn access_says_when_the_pool_path_is_a_folder() {
    let f = Reader::new();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access", "--pool", "."])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("is a folder, not a pool file"), "{error}");
    assert!(error.contains("--pool"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_rejects_non_regular_pool_files() {
    let f = Reader::new();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access", "--pool", "/dev/null"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("is not a regular file"), "{error}");
    assert!(error.contains("--pool"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_says_when_the_pool_file_is_empty() {
    let f = Reader::new();
    fs::write(f.root.join("pool.json"), "").unwrap();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("is empty"), "{error}");
    assert!(error.contains("pool.json"), "{error}");
    assert!(error.contains("--pool"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_treats_a_whitespace_pool_file_as_empty() {
    let f = Reader::new();
    fs::write(f.root.join("pool.json"), " \n\t\r\n").unwrap();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("is empty"), "{error}");
    assert!(error.contains("pool.json"), "{error}");
    assert!(error.contains("--pool"), "{error}");
}

#[cfg(target_os = "macos")]
#[test]
fn access_rejects_an_oversized_pool_file() {
    let f = Reader::new();
    let path = f.root.join("pool.json");
    fs::File::create(&path)
        .unwrap()
        .set_len(1024 * 1024 + 1)
        .unwrap();
    let out = f
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "access"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(error.contains("is too large"), "{error}");
    assert!(error.contains("pool.json"), "{error}");
    assert!(error.contains("--pool"), "{error}");
}

#[test]
fn grok_review_is_offline_and_pins_a_private_mapping_and_the_pool() {
    let r = Reader::new();
    let path = r.root.join("profile.json");
    let review = ["browser", "grok", "--profile", "profile.json"];
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    r.cli(&review, 2);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let plan = r.cli(&review, 0);
    assert_eq!(plan["status"], "ready");
    assert_eq!(plan["window"], "g-week");
    assert_eq!(plan["interval_seconds"], 120);
    assert_eq!(plan["native"], cfg!(target_os = "macos"));
    assert!(!plan["available"].as_bool().unwrap());
    assert!(plan["remaining_bps"].is_null());
    let pin = plan["binding_sha256"].as_str().unwrap();
    assert_eq!(pin.len(), 64);
    let mut profile = read(&path);
    profile["sources"]["grok"]["account"] = json!("PRIVATE_DIFFERENT");
    save(&path, profile);
    let pinned = [&review[..], &["--refresh", "--expect", pin]].concat();
    r.cli(&pinned, 2);
    assert_ne!(r.cli(&review, 0)["binding_sha256"], pin);
    std::os::unix::fs::symlink(&path, r.root.join("browser.json")).unwrap();
    r.cli(&["browser", "grok"], 2);
    assert!(!r.root.join(".spool").exists());
}

#[test]
fn grok_review_explains_the_mapping_repair_needed() {
    let r = Reader::new();
    let path = r.root.join("profile.json");
    let mut profile = read(&path);
    profile["interval"] = json!(5);
    save(&path, profile);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let out = r
        .command(Path::new(env!("CARGO_BIN_EXE_spool")))
        .args(["browser", "grok", "--profile", "profile.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(out.stdout.is_empty());
    let body: Value = serde_json::from_slice(&out.stderr).unwrap();
    let error = body["error"].as_str().unwrap();
    assert!(
        error.contains("set an observed window lifetime longer than the poll interval"),
        "{error}"
    );
    assert!(!r.root.join(".spool").exists());
}

#[test]
fn grok_review_names_a_missing_profile() {
    let r = Reader::new();
    let spool = Path::new(env!("CARGO_BIN_EXE_spool"));
    let error = |profile: &str| {
        let out = r
            .command(spool)
            .args(["browser", "grok", "--profile", profile])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(out.stdout.is_empty());
        let body: Value = serde_json::from_slice(&out.stderr).unwrap();
        body["error"].as_str().unwrap().to_owned()
    };
    let path = r.root.join("profile.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(error("profile.json").contains("mode 600"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let missing = error("missing.json");
    assert!(missing.contains("missing.json"), "{missing}");
    assert!(!missing.contains("mode 600"));
    assert!(!r.root.join(".spool").exists());
}

#[test]
fn grant_review_never_opens_a_tab_and_separates_provider_consent() {
    let r = Reader::new();
    let path = r.root.join("profile.json");
    let inspect = |source| {
        r.cli(
            &["browser", "grants", source, "--profile", "profile.json"],
            0,
        )
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let openai = inspect("openai");
    let anthropic = inspect("anthropic");
    for (report, site, window) in [
        (&openai, "openai", "o-grant"),
        (&anthropic, "anthropic", "a-grant"),
    ] {
        assert_eq!(report["source"], site);
        assert_eq!(report["window"], window);
        assert_eq!(report["status"], "ready");
        assert_eq!(report["native"], cfg!(target_os = "macos"));
        assert!(!report.to_string().contains("PRIVATE_"));
        assert_eq!(report["interval_seconds"], 120);
    }
    let pin = anthropic["binding_sha256"].as_str().unwrap();
    assert_ne!(openai["binding_sha256"], pin);
    let review = ["browser", "grants", "openai", "--profile", "profile.json"];
    r.cli(&[&review[..], &["--expect", pin, "--refresh"]].concat(), 2);
    // Invalid verbs and mutually exclusive modes are mistakes in the command.
    // It never runs.
    for args in [
        &["browser", "grants", "claude"][..],
        &["browser", "grants", "openai", "--if-due", "--refresh"],
        &[
            "browser",
            "grants",
            "openai",
            "--open-usage",
            "--refresh",
            "--if-due",
            "--expect",
            pin,
        ],
    ] {
        let out = r
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let wrong: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(wrong["help"], "spool browser grants --help");
    }
    assert!(!r.root.join(".spool").exists());
}

#[test]
fn unregister_refuses_a_modified_manifest_with_duplicate_keys() {
    let f = Reader::registered();
    let path = f.registry("chrome");
    let good = fs::read_to_string(&path).unwrap();
    let duplicate = good.replacen('{', "{\"path\":\"PRIVATE_SCRIPT\",", 1);
    fs::write(&path, &duplicate).unwrap();
    f.link("unregister", "chrome", ID, 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), duplicate);
    assert!(
        f.root
            .join(READER)
            .join(format!("host-chrome-{ID}"))
            .exists()
    );
}

#[test]
fn changed_reader_registration_is_refused_without_starting_python() {
    let f = Reader::new();
    f.cli(PREPARE, 0);
    let reader = f.root.join(READER);
    let system = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";
    let bin = f.root.join("bin");
    let log = f.root.join("python-starts");
    let shim = bin.join("python3");
    fs::create_dir(&bin).unwrap();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho start >> '{}'\nPATH={system}\nexport PATH\nexec python3 \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |expected: i32, starts: usize| {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("PATH", format!("{}:{system}", bin.display()))
            .args([
                "browser",
                "register",
                READER,
                "--extension-id",
                ID,
                "--browser",
                "chrome",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(expected), "{out:?}");
        let seen = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen.lines().count(), starts);
    };
    for name in ["host.py", "extension/read.js"] {
        let file = reader.join(name);
        let original = fs::read(&file).unwrap();
        fs::write(&file, "changed").unwrap();
        run(2, 0);
        fs::write(&file, original).unwrap();
    }
    let extra = reader.join("extension/extra");
    fs::write(&extra, "").unwrap();
    run(2, 0);
    fs::remove_file(&extra).unwrap();
    run(0, 0);
}

#[test]
fn register_does_not_quote_a_corrupted_binding() {
    let f = Reader::new();
    f.cli(PREPARE, 0);
    let binding = f.root.join(READER).join("binding.json");
    fs::write(&binding, br#""PRIVATE_BINDING""#).unwrap();
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
}

#[test]
fn prepare_refuses_an_unusable_output_parent_without_starting_python() {
    let f = Reader::new();
    let system = "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin";
    let bin = f.root.join("bin");
    let log = f.root.join("python-starts");
    let shim = bin.join("python3");
    fs::create_dir(&bin).unwrap();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\necho start >> '{}'\nPATH={system}\nexport PATH\nexec python3 \"$@\"\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    let mut bad_outs: Vec<String> = (0..10).map(|i| format!("missing-{i}/reader")).collect();
    bad_outs.push("profile.json/reader".into());
    for target in bad_outs {
        let out = f
            .command(Path::new(env!("CARGO_BIN_EXE_spool")))
            .env("PATH", format!("{}:{system}", bin.display()))
            .args(["browser", "prepare", "profile.json", "--out", &target])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{target} {out:?}");
        let seen = fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(seen.lines().count(), 0, "{target}");
    }
}

#[test]
fn prepare_register_and_native_review_never_quote_a_corrupted_pool() {
    let f = Reader::new();
    f.cli(PREPARE, 0);
    let path = f.root.join("pool.json");
    let mut pool = read(&path);
    pool["version"] = json!("PRIVATE_POOL_TOKEN");
    save(&path, pool);
    fs::set_permissions(
        f.root.join("profile.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    f.cli(
        &["browser", "prepare", "profile.json", "--out", "second"],
        2,
    );
    assert!(!f.root.join("second").exists());
    f.link("register", "chrome", ID, 2);
    assert!(!f.registry("chrome").exists());
    f.cli(&["browser", "grok", "--profile", "profile.json"], 2);
    assert!(!f.root.join(".spool").exists());
}

#[test]
fn prepare_counts_display_label_characters_not_bytes() {
    let f = Reader::new();
    let path = f.root.join("profile.json");
    let mut profile = read(&path);
    profile["sources"]["grok"]["account"] = json!("é".repeat(100));
    save(&path, profile);
    f.cli(PREPARE, 0);
    assert!(f.root.join(READER).exists());
}

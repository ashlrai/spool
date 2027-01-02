//! Offline inventory and machine-maintenance behavior through the public CLI.
//! All state, configuration and account values live in a disposable home.
//! No embedded reader, update, SSH client, worker, provider adapter or machine
//! sampler is ever launched. Stand-ins answer for them.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::{
    io::Read,
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

const DAY: u64 = 86_400;
const PEER: &str = "peer.invalid";
const DISABLED: &str = "disabled.invalid";

// The catalog itself, with stand-ins for what it calls, so that a test can
// count how often it reads a saved inventory.
#[allow(dead_code)]
#[path = "../src/integrations.rs"]
mod catalog;

mod integrations {
    use crate::{catalog, spec::Resource};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub static ADAPTER_CALLS: AtomicUsize = AtomicUsize::new(0);

    pub fn adapter<'a>(resource: &'a Resource, billing: &'a str) -> (&'a str, Option<&'a str>) {
        ADAPTER_CALLS.fetch_add(1, Ordering::SeqCst);
        catalog::adapter(resource, billing)
    }
}

// The sign-in report, with the same stand-ins.
#[allow(dead_code)]
#[path = "../src/access.rs"]
mod access;

mod agents {
    pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
        [("claude", "claude"), ("devin", "devin")].into_iter()
    }
}

// Nobody has a second account here.
mod sign_ins {
    use crate::spec::{Map, Pool, Resource};

    #[allow(dead_code)]
    pub struct Account {
        pub tool: String,
        pub env: Option<Map<String>>,
        pub workers: Vec<String>,
    }

    pub fn named(_: &Resource, tool: &str) -> String {
        tool.into()
    }

    pub fn kept<'a>(_: &'a Pool, _: &str) -> Option<(&'a str, String)> {
        None
    }

    pub fn accounts(_: &Pool, _: &str) -> Map<Account> {
        Map::new()
    }

    pub fn in_report(name: &str) -> String {
        name.into()
    }
}

#[allow(dead_code)]
mod store {
    use anyhow::Result;
    use std::{fs::File, path::Path};

    pub fn lock(_: &Path) -> Result<File> {
        Ok(tempfile::tempfile()?)
    }

    pub fn held(_: &Path) -> bool {
        false
    }

    pub fn save<T>(_: &Path, _: &T) -> Result<()> {
        Ok(())
    }

    pub fn now() -> u64 {
        0
    }
}

mod upkeep {
    pub mod tools {
        use crate::spec::Pool;
        use serde_json::Value;
        use std::path::Path;

        pub fn inventory(_: &Path, _: &Pool, _: &str, _: bool) -> Value {
            Value::Null
        }
    }
}

#[allow(dead_code)]
mod spec {
    use serde::{Deserialize, Deserializer, Serialize};
    use std::collections::BTreeMap;

    pub type Map<T> = BTreeMap<String, T>;

    #[derive(Default)]
    pub struct Pool {
        pub groups: Map<Group>,
        pub resources: Map<Resource>,
        pub checks: Vec<String>,
    }

    pub struct Group {
        pub billing: String,
        pub windows: Vec<String>,
    }

    pub struct Resource {
        pub group: String,
        pub host: Option<String>,
        pub command: Vec<String>,
        pub target: Option<Target>,
        pub disabled: bool,
        pub probe: bool,
        pub capabilities: Vec<String>,
        pub windows: Vec<String>,
    }

    impl Resource {
        pub fn argument(&self, after: impl Fn(&str) -> bool) -> Option<&str> {
            let at = self.command.iter().position(|a| after(a))?;
            self.command.get(at + 1).map(String::as_str)
        }
    }

    #[derive(Serialize)]
    pub struct Target {
        pub provider: String,
    }

    pub static HASH_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    pub fn digest(_: &[u8]) -> String {
        String::new()
    }

    pub fn hash(_: &Pool) -> anyhow::Result<String> {
        HASH_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(String::new())
    }

    pub fn read<T: serde::de::DeserializeOwned>(_: &std::path::Path) -> anyhow::Result<T> {
        anyhow::bail!("offline")
    }

    pub fn unique_map<'de, D, T>(data: D) -> Result<Map<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Map::deserialize(data)
    }
}

#[allow(dead_code)]
mod fleet {
    use crate::spec::{Map, Pool};
    use anyhow::{Result, bail};
    use std::{
        path::{Path, PathBuf},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    pub const LOCAL: &str = "local";
    pub static READS: AtomicUsize = AtomicUsize::new(0);
    pub static ALLOWED_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static CHECK_DIR_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static CHECK_DIR_ERROR: Mutex<Option<&'static str>> = Mutex::new(None);
    pub static LOCK: Mutex<()> = Mutex::new(());

    #[derive(clap::Args, Default)]
    pub struct Scope {}

    impl Scope {
        pub fn select(&self, _: &Pool) -> Result<Vec<String>> {
            Ok(vec![])
        }
    }

    pub fn allowed(_: &Pool, _: &str) -> Result<()> {
        ALLOWED_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    pub fn check_dir(_: &Path) -> Result<bool> {
        CHECK_DIR_CALLS.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = *CHECK_DIR_ERROR.lock().unwrap_or_else(|e| e.into_inner()) {
            bail!("{error}");
        }
        Ok(true)
    }

    pub fn ensure_dir(_: &Path) -> Result<()> {
        Ok(())
    }

    pub fn check_file(_: &Path) -> Result<()> {
        Ok(())
    }

    pub trait Snapshot: Sized {
        const NAME: &'static str;
        fn observed_at(&self) -> u64;
        fn validate(&self) -> Result<()>;
        fn path(state: &Path, pool: &Pool, host: &str) -> Result<PathBuf> {
            crate::spec::hash(pool)?;
            Ok(state.join(host))
        }
        fn place(state: &Path, _: &str, host: &str) -> PathBuf {
            state.join(host)
        }
        fn cached(state: &Path, pool: &Pool, host: &str) -> Result<Option<Self>> {
            let path = Self::path(state, pool, host)?;
            Self::open(&path)
        }
        fn open(_: &Path) -> Result<Option<Self>> {
            READS.fetch_add(1, Ordering::SeqCst);
            bail!("unreadable")
        }
        fn store_at(&self, _: &Path) -> Result<()> {
            Ok(())
        }
        fn store(&self, _: &Path, _: &Pool, _: &str) -> Result<()> {
            Ok(())
        }
    }

    pub fn invoke_script<T>(_: &Pool, _: &str, _: &[u8], _: &[String], _: u64) -> Result<T> {
        bail!("offline")
    }

    pub fn machines(_: &Pool) -> Vec<String> {
        vec![]
    }

    pub fn parallel<T>(hosts: &[String], read: impl Fn(&str) -> T) -> Map<T> {
        hosts.iter().map(|h| (h.clone(), read(h))).collect()
    }
}

mod storage {
    pub fn temp() -> std::path::PathBuf {
        std::env::temp_dir()
    }
}

#[allow(dead_code)]
mod transport {
    use anyhow::Result;
    use serde::de::DeserializeOwned;
    use serde_json::json;
    use std::path::Path;

    pub const PYTHON: &str = "python3";

    pub fn after_greeting(said: Vec<u8>) -> Vec<u8> {
        said
    }

    pub fn hidden(host: &str) -> String {
        host.to_owned()
    }

    pub fn beside<'scope, 'env, T: Send + 'scope>(
        scope: &'scope std::thread::Scope<'scope, 'env>,
        work: impl FnOnce() -> T + Send + 'scope,
    ) -> std::thread::ScopedJoinHandle<'scope, T> {
        scope.spawn(work)
    }

    pub struct Output {
        pub success: bool,
        pub stdout: Vec<u8>,
    }

    pub fn with_runtime_bytes(body: &[u8]) -> Vec<u8> {
        body.to_vec()
    }

    pub fn invoke(
        argv: &[String],
        _: &Path,
        stdin: &[u8],
        _: u64,
        _: usize,
        _: &[String],
    ) -> Result<Output> {
        Ok(Output {
            success: true,
            stdout: json!({"argv": argv, "stdin": String::from_utf8_lossy(stdin)})
                .to_string()
                .into_bytes(),
        })
    }

    pub fn object<T: DeserializeOwned>(stdout: &[u8]) -> Result<T> {
        Ok(serde_json::from_slice(stdout)?)
    }
}

#[allow(dead_code)]
#[path = "../src/fleet.rs"]
mod fleet_transport;

fn private(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn write(path: &Path, body: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
    private(path, 0o600);
}

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

struct Pool {
    home: tempfile::TempDir,
    config: Value,
    now: u64,
    revision: String,
}

impl Pool {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = json!({
            "version":1, "default":"solo",
            "groups":{
                "cpu":{"billing":"local","slots":1,"limit":10},
                "plan":{"billing":"subscription","slots":2,"limit":100,"windows":["week"]},
                "credits":{"billing":"credit","slots":1,"limit":50}
            },
            "windows":{
                "week":{"kind":"periodic","limit":100,"seconds":7*DAY},
                "short":{"kind":"rolling","limit":30,"seconds":18000}
            },
            "resources":{
                "local":{"group":"cpu","command":["PRIVATE_worker"],"units":1,"context_bytes":4096},
                "cli":{"group":"plan","command":["python3","PRIVATE_path/worker.py","devin","--devin-included"],
                    "env":["PRIVATE_NAME"],"units":1,"context_bytes":4096,"probe":true,"windows":["short"]},
                "remote":{"group":"credits","host":PEER,
                    "command":["python3","PRIVATE_path/worker.py","openai"],"units":2,"context_bytes":4096},
                "off":{"group":"plan","host":DISABLED,"disabled":true,
                    "command":["PRIVATE_worker"],"units":1,"context_bytes":4096}
            },
            "actions":{"solo":{"writer":"local"}}
        });
        let mut pool = Self {
            home,
            config,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            revision: String::new(),
        };
        fs::create_dir(pool.root().join("bin")).unwrap();
        #[cfg(unix)]
        for command in ["python3", "ssh", "PRIVATE_worker"] {
            let bin = pool.root().join("bin").join(command);
            write(
                &bin,
                "#!/bin/sh\nprintf 'unexpected\\n' >> \"$HOME/invoked\"\nexit 99\n",
            );
            private(&bin, 0o700);
        }
        pool.save();
        pool.revision = pool.ok(&["compute"])["pool_sha256"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!pool.state().exists());
        pool
    }

    fn root(&self) -> &Path {
        self.home.path()
    }

    fn state(&self) -> PathBuf {
        self.root().join(".spool")
    }

    fn save(&self) {
        write(&self.root().join("pool.json"), self.config.to_string());
    }

    fn command(&self, args: &[&str]) -> Output {
        let root = self.root();
        // macOS commonly puts temporary homes beneath the /var symlink.
        #[cfg(unix)]
        let root = &root.canonicalize().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(root)
            .args(args)
            .env_clear()
            .env("OPENAI_API_KEY", "PRIVATE_API_KEY")
            .env("ANTHROPIC_WORKSPACE_ID", "PRIVATE_ORGANIZATION")
            .env("ZAI_CODING_PLAN_KEY", "PRIVATE_PLAN")
            .env("PATH", root.join("bin"));
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TMP",
            "TEMP",
            "TMPDIR",
        ] {
            cmd.env(name, root);
        }
        #[cfg(windows)]
        cmd.env("SystemRoot", env::var_os("SystemRoot").unwrap());
        let out = cmd.output().unwrap();
        assert!(
            !root.join("invoked").exists(),
            "unexpected host access for {args:?}"
        );
        for bytes in [&out.stdout, &out.stderr] {
            assert!(
                !String::from_utf8_lossy(bytes).contains("PRIVATE_"),
                "sensitive output for {args:?}"
            );
        }
        out
    }

    fn ok(&self, args: &[&str]) -> Value {
        let out = self.command(args);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{args:?} {out:?}"
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    #[cfg(unix)]
    fn spawn(&self, args: &[&str]) -> Child {
        let root = self.root();
        #[cfg(unix)]
        let root = &root.canonicalize().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
        cmd.current_dir(root)
            .args(args)
            .env_clear()
            .env("OPENAI_API_KEY", "PRIVATE_API_KEY")
            .env("ANTHROPIC_WORKSPACE_ID", "PRIVATE_ORGANIZATION")
            .env("ZAI_CODING_PLAN_KEY", "PRIVATE_PLAN")
            .env("PATH", root.join("bin"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in [
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TMP",
            "TEMP",
            "TMPDIR",
        ] {
            cmd.env(name, root);
        }
        cmd.spawn().unwrap()
    }

    fn reject(&self, args: &[&str], expected: &str) {
        let out = self.command(args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {out:?}");
        assert!(out.stdout.is_empty(), "{args:?} {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{args:?} {out:?}"
        );
    }

    fn cache(&self, kind: &str, host: &str) -> PathBuf {
        let (pool, host) = (&self.revision, sha(host.as_bytes()));
        self.state().join("inventory").join(match kind {
            "compute" => format!("{kind}-{pool}.json"),
            // What is installed on a computer is so whatever the pool is.
            "software" => format!("{kind}-{host}.json"),
            _ => format!("{kind}-{pool}-{host}.json"),
        })
    }

    fn ledger(&self) -> Value {
        json!({"spent":{"plan":8},"pending":{"pending":{"role":"writer","step":1,
            "total_units":1,"groups":["plan"]}}})
    }

    #[cfg(unix)]
    fn stub(&self, command: &str, response: &Value) {
        let bin = self.root().join("bin").join(command);
        let body = response.to_string();
        assert!(!body.contains('\''));
        write(
            &bin,
            format!(
                "#!/bin/sh\nwhile IFS= read -r line; do :; done\n\
            printf '%s\\n' \"$*\" >> \"$HOME/calls\"\nprintf '%s\\n' '{body}'\n"
            ),
        );
        private(&bin, 0o700);
    }
}

fn providers(time: u64) -> Value {
    json!({"version":1,"observed_at":time,
        "devin":{"version":1,"observed_at":time,"plan":"pro","other":0,
            "families":[{"id":"example","tiers":{"low":["example-small"],"high":["example-pro"]}}]},
        "grok":{"version":1,"observed_at":time,"cli":"ok","cli_version":"1.2.3","usage":"offline",
            "used_percent":null,"reset_at":null,"cloud_key":false,"billing":"unknown"},
        "cloud":null})
}

fn software(time: u64) -> Value {
    json!({"version":1,"platform":"linux","observed_at":time,"tools":{"codex":{
        "state":"available","detail":"ready","manager":"npm","current":"1.0.0",
        "available":"1.1.0","observed_at":time}}})
}

fn integrations(time: u64) -> Value {
    let mut data = json!({"version":1,"observed_at":time,"refresh":true,"sources":{}});
    for key in [
        "codex_mcp",
        "codex_apps",
        "codex_plugins",
        "claude_plugins",
        "python_sdks",
        "node_sdks",
    ] {
        data["sources"][key] = json!({"state":"ok","items":[],"other":0});
    }
    data["sources"]["python_sdks"]["items"] = json!([{"id":"openai","enabled":null,
        "reachable":null,"callable":null,"auth":"unknown","tools":null}]);
    data
}

fn sample(time: u64) -> Value {
    json!({"version":1,"platform":"linux","observed_at":time,"sample_ms":100,
        "cpu_threads":4,"cpu_busy_bps":10000,"load_1m":1.25,"ram_total_bytes":1024,
        "ram_available_bytes":256,"swap_total_bytes":0,"swap_used_bytes":0,
        "compressed_bytes":null,"commit_limit_bytes":null,"commit_used_bytes":null,
        "swap_in_bytes_per_sec":0,"swap_out_bytes_per_sec":0,"pressure":"normal",
        "memory_pressure":"normal","disk_total_bytes":10000,"disk_free_bytes":500,
        "disk_pressure":"critical"})
}

#[test]
fn reports_are_offline_and_redact_environment_command_and_disabled_routes() {
    let p = Pool::new();
    for command in [
        &["providers"][..],
        &["compute"],
        &["integrations"],
        &["upkeep", "status"],
    ] {
        let row = p.ok(command);
        assert_eq!(row["version"], 1);
        assert_eq!(row["pool_sha256"], p.revision);
        assert_eq!(row["machines"].as_object().unwrap().len(), 1);
        assert!(row["machines"].get("local").is_some());
        let fleet = p.ok(&[command, &["--fleet"]].concat());
        assert_eq!(fleet["machines"].as_object().unwrap().len(), 2);
        assert!(fleet["machines"].get(PEER).is_some());
        assert!(fleet["machines"].get(DISABLED).is_none());
        let peer = p.ok(&[command, &["--host", PEER]].concat());
        assert_eq!(peer["machines"].as_object().unwrap().len(), 1);
        assert!(peer["machines"].get(PEER).is_some());
    }
    let routes = p.ok(&["integrations", "--fleet"]);
    assert_eq!(routes["routes"]["cli"]["provider"], "devin");
    assert_eq!(routes["routes"]["cli"]["kind"], "cli");
    assert_eq!(routes["routes"]["cli"]["probe"], true);
    assert_eq!(routes["routes"]["cli"]["windows"], json!(["short", "week"]));
    assert_eq!(routes["routes"]["remote"]["kind"], "api");
    assert_eq!(routes["routes"]["remote"]["provider"], "openai");
    assert!(routes["routes"].get("off").is_none());
    assert!(routes["machines"]["local"]["connectors"].is_null());
    assert!(routes["machines"]["local"]["software"].is_null());
    let machines = p.ok(&["compute", "--fleet"]);
    assert_eq!(
        machines["machines"]["local"]["workers"],
        json!(["cli", "local"])
    );
    assert_eq!(machines["machines"][PEER]["workers"], json!(["remote"]));
    assert_eq!(machines["machines"][PEER]["fresh"], false);
    assert!(machines["machines"][PEER]["sample"].is_null());
    assert!(!p.state().exists());
    write(&p.state().join("capacity.json"), p.ledger().to_string());
    let report = p.ok(&["providers"]);
    assert_eq!(
        report["settings"]["openai"],
        json!({"configured":true,"scoped":false})
    );
    assert_eq!(
        report["settings"]["anthropic"],
        json!({"configured":false,"scoped":true})
    );
    assert_eq!(report["settings"]["glm"]["configured"], true);
    assert!(report["machines"]["local"].is_null());
    assert!(report["accounts"].get("cpu").is_none());
    let account = &report["accounts"]["plan"];
    assert_eq!(account["spent"], 8);
    assert_eq!(account["active"], 1);
    assert_eq!(account["workers"]["cli"]["included_only"], true);
    assert_eq!(account["workers"]["off"]["enabled"], false);
    assert_eq!(account["windows"].as_object().unwrap().len(), 2);
}

#[test]
fn caches_are_exactly_scoped_to_pool_host_and_registry() {
    let mut p = Pool::new();
    for (kind, data) in [
        ("providers", providers(p.now)),
        ("software", software(p.now)),
        ("integrations", integrations(p.now)),
    ] {
        write(&p.cache(kind, PEER), data.to_string());
    }
    let accounts = p.ok(&["providers", "--fleet"]);
    assert_eq!(accounts["machines"][PEER], providers(p.now));
    assert!(accounts["machines"]["local"].is_null());
    let hosts = p.ok(&["integrations", "--fleet"]);
    let remote = &hosts["machines"][PEER];
    assert_eq!(remote["connectors"], integrations(p.now));
    assert_eq!(remote["software"], software(p.now));
    assert_eq!(remote["scan_failed"], false);
    assert!(hosts["machines"]["local"]["software"].is_null());
    assert_eq!(
        p.ok(&["upkeep", "status", "--host", PEER])["machines"][PEER],
        software(p.now)
    );
    p.config["groups"]["plan"]["limit"] = json!(12);
    p.save();
    let current = p.ok(&["providers", "--fleet"]);
    assert_ne!(current["pool_sha256"], p.revision);
    assert!(current["machines"][PEER].is_null());
    let integrations = p.ok(&["integrations", "--host", PEER]);
    assert!(integrations["machines"][PEER]["connectors"].is_null());
    assert_eq!(
        integrations["machines"][PEER]["software"],
        software(p.now),
        "a new pool installs nothing"
    );
    assert!(p.cache("providers", PEER).is_file());
}

#[test]
fn invalid_reports_never_supply_authority_or_return_private_cache_contents() {
    let p = Pool::new();
    let mut provider = providers(p.now);
    provider["grok"]["used_percent"] = json!(100);
    write(&p.cache("providers", "local"), provider.to_string());
    assert_eq!(
        p.ok(&["providers"])["machines"]["local"],
        json!({"scan_failed":true})
    );
    let mut connector = integrations(p.now);
    connector["sources"]["python_sdks"]["items"][0]["id"] = json!("PRIVATE_company_sdk");
    write(&p.cache("integrations", "local"), connector.to_string());
    let mut bad = software(p.now);
    bad["tools"]["codex"]["detail"] = json!("PRIVATE_detail");
    write(&p.cache("software", "local"), bad.to_string());
    let view = p.ok(&["integrations"]);
    let local = &view["machines"]["local"];
    assert_eq!(local["scan_failed"], true);
    assert!(local["connectors"].is_null());
    assert_eq!(local["software"], json!({"scan_failed":true}));
    assert_eq!(
        p.ok(&["upkeep", "status"])["machines"]["local"],
        json!({"scan_failed":true})
    );
    for kind in ["software", "providers", "integrations"] {
        File::create(p.cache(kind, "local"))
            .unwrap()
            .set_len(1024 * 1024 + 1)
            .unwrap();
    }
    assert_eq!(
        p.ok(&["upkeep", "status"])["machines"]["local"]["scan_failed"],
        true
    );
    assert_eq!(
        p.ok(&["providers"])["machines"]["local"]["scan_failed"],
        true
    );
    assert_eq!(
        p.ok(&["integrations"])["machines"]["local"]["scan_failed"],
        true
    );
}

#[test]
fn an_invalid_machine_history_is_never_quoted_in_the_error() {
    let p = Pool::new();
    for field in ["PRIVATE_field", "pressure", "cpu_threads"] {
        let mut row = sample(p.now);
        row[field] = json!("PRIVATE_text");
        let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
        write(&p.cache("compute", "local"), history.to_string());
        // Every command also checks that nothing private is printed.
        p.reject(&["compute"], "invalid machine history");
        p.reject(&["compute"], "run compute --refresh");
    }
}

#[test]
fn compute_rejects_impossible_uncapped_and_unfresh_machine_samples() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    let mut legacy = sample(p.now - 1000);
    for field in ["disk_free_bytes", "disk_total_bytes", "disk_pressure"] {
        legacy.as_object_mut().unwrap().remove(field);
    }
    let mut history = json!({"machines":{
        "local":{"trend":[legacy],"scan_failed":false},
        (PEER):{"trend":[sample(p.now)],"scan_failed":false},
        (DISABLED):{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&path, history.to_string());
    let machines = &p.ok(&["compute", "--fleet"])["machines"];
    assert!(machines.get(DISABLED).is_none());
    assert_eq!(machines["local"]["fresh"], false);
    assert!(machines["local"]["sample"]["disk_total_bytes"].is_null());
    assert_eq!(machines[PEER]["sample"]["disk_pressure"], "critical");
    assert_eq!(machines[PEER]["fresh"], true);
    history["machines"][PEER]["scan_failed"] = json!(true);
    write(&path, history.to_string());
    let report = p.ok(&["compute", "--host", PEER]);
    let remote = &report["machines"][PEER];
    assert!(remote.get("trend").is_none() && report["more"] == "trend with --all");
    assert_eq!(remote["fresh"], false);
    assert_eq!(remote["sample"]["cpu_busy_bps"], 10000);
    history["machines"]["local"]["trend"] = json!(vec![sample(p.now + 3600); 30]);
    write(&path, history.to_string());
    let local = &p.ok(&["compute", "--all"])["machines"]["local"];
    assert_eq!(local["trend"].as_array().unwrap().len(), 30);
    assert_eq!(local["fresh"], false);
    history["machines"]["local"]["trend"] = json!(vec![sample(p.now); 31]);
    write(&path, history.to_string());
    p.reject(&["compute"], "invalid machine history");
    for (field, bad) in [
        ("sample_ms", json!(0)),
        ("cpu_busy_bps", json!(10001)),
        ("ram_available_bytes", json!(1025)),
        ("disk_free_bytes", json!(10001)),
        ("disk_total_bytes", Value::Null),
        ("disk_total_bytes", json!(0)),
    ] {
        let mut row = sample(p.now);
        row[field] = bad;
        history["machines"]["local"]["trend"] = json!([row]);
        write(&path, history.to_string());
        p.reject(&["compute"], "invalid machine history");
    }
    write(
        &path,
        r#"{"machines":{"local":{"trend":[],"scan_failed":false},"local":{"trend":[],"scan_failed":true}}}"#,
    );
    p.reject(&["compute"], "duplicate");
    File::create(&path)
        .unwrap()
        .set_len(4 * 1024 * 1024 + 1)
        .unwrap();
    p.reject(&["compute"], "invalid machine history");
}

#[cfg(unix)]
#[test]
fn new_machine_readings_are_reported_when_history_cannot_be_saved() {
    let p = Pool::new();
    p.stub("ssh", &sample(p.now));
    let refresh = ["compute", "--host", PEER, "--refresh"];
    // A directory in its place keeps the history from being written.
    let path = p.cache("compute", PEER);
    fs::create_dir_all(&path).unwrap();
    let report = p.ok(&refresh);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert_eq!(
        report["machines"][PEER]["sample"]["disk_pressure"],
        "critical"
    );
    let error = report["history_error"].as_str().unwrap();
    assert!(error.contains("could not be saved"), "{error}");
    assert!(error.contains("were not kept"), "{error}");
    assert!(error.contains("run the same command again"), "{error}");
    fs::remove_dir(&path).unwrap();
    let report = p.ok(&refresh);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert!(report.get("history_error").is_none());
    assert!(path.is_file());
}

#[cfg(unix)]
#[test]
fn what_a_computer_prints_at_login_hides_no_reading() {
    let p = Pool::new();
    p.stub("ssh", &sample(p.now));
    let ssh = p.root().join("bin/ssh");
    let quiet = fs::read_to_string(&ssh).unwrap();
    let greets = |text: &str| {
        let greeting = format!("\nprintf '{text}'\n");
        write(&ssh, quiet.replacen('\n', &greeting, 1));
        private(&ssh, 0o700);
        p.ok(&["compute", "--host", PEER, "--refresh"])["machines"][PEER].clone()
    };
    assert_eq!(greets(r"Welcome\n\n* Ask us first.\n")["fresh"], true);
    // In one line with its answer, nobody can tell where that begins.
    let peer = greets("Welcome ");
    assert_eq!(peer["scan_failed"], true);
    let error = peer["scan_error"].as_str().unwrap();
    let expected = format!("Text that {PEER} prints at login");
    assert!(error.contains(&expected), "{error}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_machine_history_says_how_to_replace_it() {
    let p = Pool::new();
    p.stub("ssh", &sample(p.now));
    let path = p.cache("compute", PEER);
    let offline = ["compute", "--host", PEER];
    let mut bad = sample(p.now);
    bad["sample_ms"] = json!(0);
    let invalid = json!({"machines":{(PEER):{"trend":[bad],"scan_failed":false}}});
    // An interrupted write leaves only the start of the file.
    for damaged in [r#"{"machines":{"local":"#.to_owned(), invalid.to_string()] {
        write(&path, damaged);
        p.reject(&offline, "run compute --refresh");
        p.ok(&[&offline[..], &["--refresh"]].concat());
        assert_eq!(p.ok(&offline)["machines"][PEER]["fresh"], true);
    }
}

#[cfg(unix)]
#[test]
fn machine_history_is_saved_only_when_a_reading_changes_it() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let history = json!({"machines":{(PEER):{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&path, history.to_string());
    let saves = |answer: &Value, failed: bool| {
        p.stub("ssh", answer);
        // Saving the history drops the blank lines at its end.
        let marked = fs::read_to_string(&path).unwrap() + "\n\n\n";
        write(&path, &marked);
        let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
        assert_eq!(report["machines"][PEER]["scan_failed"], failed);
        assert_eq!(report["machines"][PEER]["sample"]["observed_at"], p.now);
        usize::from(fs::read_to_string(&path).unwrap() != marked)
    };
    let away = json!({"unexpected":"output"});
    assert_eq!(saves(&away, true), 1);
    assert_eq!(saves(&away, true) + saves(&away, true), 0);
    assert_eq!(saves(&sample(p.now), false), 1);
    // Somebody else already kept a later reading.
    assert_eq!(saves(&sample(p.now - 2), false), 0);
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 5);
}

#[cfg(unix)]
#[test]
fn new_connector_readings_are_reported_when_they_cannot_be_saved() {
    let p = Pool::new();
    p.stub("ssh", &integrations(p.now));
    let refresh = ["integrations", "--host", PEER, "--refresh"];
    // A directory in its place keeps the reading from being written.
    let path = p.cache("integrations", PEER);
    fs::create_dir_all(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["connectors"], integrations(p.now));
    assert!(peer["cache_error"].is_string());
    fs::remove_dir(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["connectors"], integrations(p.now));
    assert!(peer.get("cache_error").is_none());
    assert!(path.is_file());
}

#[cfg(unix)]
#[test]
fn a_connector_reading_from_the_future_never_replaces_the_saved_one() {
    let p = Pool::new();
    let path = p.cache("integrations", PEER);
    let saved = integrations(p.now);
    write(&path, saved.to_string());
    let refresh = ["integrations", "--host", PEER, "--refresh"];
    p.stub("ssh", &integrations(p.now + 3600));
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], true);
    assert_eq!(peer["connectors"], saved);
    // It answered, so nobody has to look at the network.
    let error = peer["scan_error"].as_str().unwrap();
    assert!(
        error.contains("clock") && !error.contains("online"),
        "{error}"
    );
    p.stub("ssh", &integrations(p.now + 10));
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["connectors"]["observed_at"], p.now + 10);
}

#[cfg(unix)]
#[test]
fn a_failed_connector_scan_says_how_to_recover() {
    let p = Pool::new();
    let offline = ["integrations", "--host", PEER];
    let refresh = [&offline[..], &["--refresh"]].concat();
    let next = format!("run integrations --host {PEER} --refresh");
    // An interrupted write leaves only the start of the file.
    write(&p.cache("integrations", PEER), r#"{"version":1,"#);
    let report = p.ok(&offline);
    let error = report["machines"][PEER]["scan_error"].as_str().unwrap();
    assert!(error.contains("could not be read"), "{error}");
    assert!(error.contains(&next), "{error}");
    p.stub("ssh", &integrations(p.now));
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["connectors"], integrations(p.now));
    assert!(peer.get("scan_error").is_none());
    p.stub("ssh", &json!({"unexpected":"output"}));
    let report = p.ok(&refresh);
    let error = report["machines"][PEER]["scan_error"].as_str().unwrap();
    assert!(error.contains("scan failed"), "{error}");
    assert!(error.contains(&next), "{error}");
}

#[test]
fn an_unreadable_connector_inventory_is_read_once_for_each_machine() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    fleet::READS.store(0, std::sync::atomic::Ordering::SeqCst);
    let hosts = ["local", PEER].map(String::from);
    let pool = spec::Pool::default();
    let reads = |refresh: bool| {
        let view = catalog::observe(&pool, Path::new(""), &hosts, refresh).unwrap();
        for host in &hosts {
            assert_eq!(view["machines"][host]["scan_failed"], true);
            assert!(view["machines"][host]["connectors"].is_null());
        }
        fleet::READS.swap(0, std::sync::atomic::Ordering::SeqCst)
    };
    assert_eq!(reads(false), 2);
    // A failed scan still looks for the saved reading.
    assert_eq!(reads(true), 2);
    // The sign-in report explains the failure from that one reading too.
    for row in access::scan(&pool, Path::new(""), &hosts, false).values() {
        let error = row["scan_error"].as_str().unwrap();
        assert!(error.contains("could not be read"), "{error}");
    }
    let count = fleet::READS.swap(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(count, 2);
}

#[test]
fn sign_in_scan_classifies_each_selected_worker_once() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut pool = spec::Pool::default();
    pool.groups.insert(
        "plan".into(),
        spec::Group {
            billing: "subscription".into(),
            windows: vec![],
        },
    );
    let worker = |host: Option<&str>, disabled: bool| spec::Resource {
        group: "plan".into(),
        host: host.map(str::to_owned),
        command: vec!["python3".into(), "worker.py".into(), "devin".into()],
        target: None,
        disabled,
        probe: false,
        capabilities: vec![],
        windows: vec![],
    };
    pool.resources.insert("a".into(), worker(None, false));
    pool.resources.insert("b".into(), worker(Some(PEER), false));
    pool.resources
        .insert("c".into(), worker(Some("peer2.invalid"), false));
    pool.resources
        .insert("other".into(), worker(Some("elsewhere.invalid"), false));
    pool.resources.insert("off".into(), worker(None, true));
    let hosts = ["local", PEER, "peer2.invalid"].map(String::from);
    integrations::ADAPTER_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let view = access::scan(&pool, Path::new(""), &hosts, false);
    assert_eq!(
        integrations::ADAPTER_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        3
    );
    assert_eq!(view["local"]["providers"]["devin"]["workers"], json!(["a"]));
    assert_eq!(view["local"]["providers"]["claude"]["workers"], json!([]));
    assert_eq!(view[PEER]["providers"]["devin"]["workers"], json!(["b"]));
    assert_eq!(
        view["peer2.invalid"]["providers"]["devin"]["workers"],
        json!(["c"])
    );
}

#[test]
fn a_sign_in_scan_hashes_the_pool_once_for_the_whole_fleet() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pool = spec::Pool::default();
    let hosts = ["local", PEER, "peer2.invalid"].map(String::from);
    spec::HASH_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let view = access::scan(&pool, Path::new(""), &hosts, false);
    assert_eq!(view.len(), 3);
    assert_eq!(
        spec::HASH_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[test]
fn a_sign_in_scan_checks_the_inventory_directory_once_for_the_fleet() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pool = spec::Pool::default();
    let hosts = ["local", PEER, "peer2.invalid"].map(String::from);
    fleet::CHECK_DIR_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let view = access::scan(&pool, Path::new(""), &hosts, false);
    assert_eq!(view.len(), 3);
    assert_eq!(
        fleet::CHECK_DIR_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    fleet::CHECK_DIR_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let empty = access::scan(&pool, Path::new(""), &[], false);
    assert!(empty.is_empty());
    assert_eq!(
        fleet::CHECK_DIR_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

#[test]
fn a_sign_in_scan_propagates_the_inventory_directory_error_across_the_fleet() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pool = spec::Pool::default();
    let hosts = ["local", PEER, "peer2.invalid"].map(String::from);
    fleet::CHECK_DIR_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    *fleet::CHECK_DIR_ERROR
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some("inventory metadata unreadable");
    let view = access::scan(&pool, Path::new(""), &hosts, false);
    *fleet::CHECK_DIR_ERROR
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    assert_eq!(
        fleet::CHECK_DIR_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    for host in &hosts {
        let row = &view[host];
        assert_eq!(row["scan_failed"], true);
        let error = row["scan_error"].as_str().unwrap();
        assert!(error.contains("inventory metadata unreadable"), "{error}");
        assert!(!error.contains("invalid inventory directory"), "{error}");
    }
}

#[test]
fn a_sign_in_report_hashes_the_pool_once() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pool = spec::Pool::default();
    let opts = access::Options {
        refresh: false,
        if_idle: false,
        sign_in: None,
        code: false,
        scope: fleet::Scope::default(),
    };
    spec::HASH_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let report = access::run(&pool, Path::new(""), opts).unwrap();
    assert_eq!(report["version"], 1);
    assert_eq!(
        spec::HASH_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[test]
fn a_sign_in_scan_checks_enabled_hosts_once_for_the_fleet() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut pool = spec::Pool::default();
    pool.groups.insert(
        "plan".into(),
        spec::Group {
            billing: "subscription".into(),
            windows: vec![],
        },
    );
    let worker =
        |host: Option<String>, target: Option<spec::Target>, disabled: bool| spec::Resource {
            group: "plan".into(),
            host,
            command: vec!["python3".into(), "worker.py".into(), "devin".into()],
            target,
            disabled,
            probe: false,
            capabilities: vec![],
            windows: vec![],
        };
    pool.resources
        .insert("local".into(), worker(None, None, false));
    let mut hosts = vec!["local".to_owned()];
    for n in 1..=64 {
        let host = format!("host-{n}.invalid");
        let target = (n == 1).then(|| spec::Target {
            provider: "openai".into(),
        });
        pool.resources.insert(
            format!("worker-{n}"),
            worker(Some(host.clone()), target, false),
        );
        hosts.push(host);
    }
    pool.resources
        .insert("off".into(), worker(Some(DISABLED.into()), None, true));
    fleet::ALLOWED_CALLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let view = access::scan(&pool, Path::new(""), &hosts, false);
    assert_eq!(view.len(), 65);
    assert_eq!(
        fleet::ALLOWED_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    let _ = access::scan(&pool, Path::new(""), &[DISABLED.to_owned()], false);
    assert_eq!(
        fleet::ALLOWED_CALLS.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[test]
fn a_failed_sign_in_refresh_reads_each_saved_report_once() {
    let _guard = fleet::LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pool = spec::Pool::default();
    let hosts = ["local", PEER, "peer2.invalid"].map(String::from);
    fleet::READS.store(0, std::sync::atomic::Ordering::SeqCst);
    let view = access::scan(&pool, Path::new(""), &hosts, true);
    assert_eq!(view.len(), 3);
    for host in &hosts {
        assert_eq!(view[host]["scan_failed"], true);
        let error = view[host]["scan_error"].as_str().unwrap();
        assert!(error.contains("sign-in scan failed: offline"), "{error}");
    }
    assert_eq!(
        fleet::READS.load(std::sync::atomic::Ordering::SeqCst),
        hosts.len()
    );
}

fn connector_labels() -> Vec<&'static str> {
    let script = include_str!("../adapters/integrations.py");
    let (_, rest) = script.split_once("LABELS = \"\"\"").unwrap();
    let (ids, _) = rest.split_once("\"\"\"").unwrap();
    let mut names = ids.split_ascii_whitespace().collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

#[test]
fn one_allowlist_reading_checks_every_connector_name() {
    let names = connector_labels();
    assert!(!names.is_empty(), "the adapter published no names");
    let goal = names.len().max(10);
    for step in 0..goal {
        let name = names[step % names.len()];
        assert!(catalog::known_connector(name), "{name}");
    }
    assert!(goal >= 10, "{goal}");
    assert!(!catalog::known_connector("my-private-project"));
    assert_eq!(
        catalog::LABEL_PARSES.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[test]
fn disk_forecast_never_compares_free_with_available_bytes() {
    let p = Pool::new();
    let forecast = |before: Value, left: Value| {
        let mut trend = [sample(p.now - 600), sample(p.now)];
        trend[0]["disk_available_bytes"] = before;
        trend[1]["disk_available_bytes"] = left;
        let history = json!({"machines":{"local":{"trend":trend,"scan_failed":false}}});
        write(&p.cache("compute", "local"), history.to_string());
        p.ok(&["compute"])["machines"]["local"]["disk_forecast"].clone()
    };
    // The free bytes are the same in both samples.
    let steady = json!({"bytes_per_hour":0,"full_at":null});
    assert_eq!(forecast(json!(9000), Value::Null), steady);
    assert_eq!(forecast(Value::Null, json!(9000)), steady);
    assert_eq!(
        forecast(json!(9000), json!(8400)),
        json!({"bytes_per_hour":3600,"full_at":p.now + 8400})
    );
}

#[test]
fn an_unrepresentable_disk_full_time_is_left_out_of_the_forecast() {
    let p = Pool::new();
    let mut trend = [sample(u64::MAX - 300), sample(u64::MAX)];
    trend[0]["disk_available_bytes"] = json!(10000);
    trend[1]["disk_available_bytes"] = json!(9400);
    let history = json!({"machines":{"local":{"trend":trend,"scan_failed":false}}});
    write(&p.cache("compute", "local"), history.to_string());
    let forecast = &p.ok(&["compute"])["machines"]["local"]["disk_forecast"];
    assert_eq!(forecast["bytes_per_hour"], 7200);
    assert!(forecast["full_at"].is_null());
}

#[test]
fn local_is_reserved_for_the_coordinator_before_peer_setup_or_inventory() {
    let mut p = Pool::new();
    for alias in ["local", "LOCAL", "LoCaL"] {
        let reason = "reserved for the coordinator";
        // Even resolving the nonexistent parent would mask this setup error.
        p.reject(
            &[
                "init",
                "missing/kit",
                "--model",
                "writer",
                "--peer",
                &format!("{alias}@8000=reader"),
            ],
            reason,
        );
        assert!(!p.root().join("missing").exists());
        p.config["resources"]["remote"]["host"] = json!(alias);
        p.save();
        p.reject(&["access", "--fleet"], reason);
        assert!(!p.state().exists());
    }
    p.config["resources"]["remote"]["host"] = json!("local-2");
    p.save();
    let inventory = p.ok(&["access", "--fleet"]);
    assert!(inventory["machines"]["local"].is_object());
    assert!(inventory["machines"]["local-2"].is_object());
}

#[test]
fn only_enabled_peers_are_selectable_and_fleet_stays_bounded() {
    let mut p = Pool::new();
    for command in [
        &["providers"][..],
        &["compute"],
        &["storage"],
        &["integrations"],
        &["upkeep", "status"],
    ] {
        for unknown in [DISABLED, "missing.invalid"] {
            p.reject(
                &[command, &["--host", unknown]].concat(),
                &format!(
                    "{unknown} is not local or an enabled SSH alias; use one of: local, peer.invalid"
                ),
            );
        }
        p.reject(
            &[command, &["--host", "local", "--fleet"]].concat(),
            "cannot be used",
        );
    }
    p.reject(&["providers", "--cloud"], "--refresh");
    p.reject(
        &["providers", "--refresh", "--cloud", "--host", PEER],
        "coordinator only",
    );
    for n in 1..=63 {
        let mut row = p.config["resources"]["remote"].clone();
        row["host"] = json!(format!("host-{n}.invalid"));
        p.config["resources"][format!("worker-{n}")] = row;
    }
    p.save();
    assert_eq!(
        p.ok(&["compute", "--fleet"])["machines"]
            .as_object()
            .unwrap()
            .len(),
        65
    );
    p.config["resources"]["off"]["disabled"] = json!(false);
    p.save();
    for command in [
        &["providers"][..],
        &["compute"],
        &["storage"],
        &["integrations"],
        &["upkeep", "status"],
    ] {
        p.reject(&[command, &["--fleet"]].concat(), "64 peers");
    }
    assert_eq!(
        p.ok(&["compute", "--host", PEER])["machines"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn upkeep_is_disabled_until_an_exact_valid_policy_is_saved_and_can_be_revoked() {
    let p = Pool::new();
    let status = p.ok(&["upkeep", "status"]);
    assert!(status["policy"].is_null() && status["last"].is_null());
    assert_eq!(p.ok(&["upkeep", "maintain"])["status"], "disabled");
    p.reject(&["upkeep", "configure"], "invalid or empty");
    for hours in ["0", "25"] {
        p.reject(
            &[
                "upkeep",
                "configure",
                "--cleanup",
                "--interval-hours",
                hours,
            ],
            "invalid value",
        );
    }
    p.reject(
        &["upkeep", "configure", "--tool", "foo"],
        "unknown or repeated",
    );
    p.reject(
        &["upkeep", "configure", "--tool", "codex,codex"],
        "unknown or repeated",
    );
    p.reject(
        &["upkeep", "configure", "--spool-cli", "--host", PEER],
        "invalid or empty",
    );
    p.reject(&["upkeep", "configure", "--spool-desktop"], "--spool-cli");
    p.reject(&["upkeep", "configure", "--source"], "--spool-desktop");
    p.reject(
        &["upkeep", "check", "--tool", "codex,codex"],
        "unknown or repeated",
    );
    let first = p.ok(&[
        "upkeep",
        "configure",
        "--cleanup",
        "--fleet",
        "--interval-hours",
        "1",
    ]);
    assert_eq!(first["policy"]["hosts"], json!(["local", PEER]));
    assert_eq!(first["policy"]["cleanup"], true);
    let second = p.ok(&[
        "upkeep",
        "configure",
        "--tool",
        "codex",
        "--interval-hours",
        "24",
    ]);
    assert_eq!(second["policy"]["hosts"], json!(["local"]));
    assert_eq!(second["policy"]["tools"], json!(["codex"]));
    assert_ne!(second["policy_sha256"], first["policy_sha256"]);
    p.reject(
        &[
            "upkeep",
            "maintain",
            "--expect-policy",
            first["policy_sha256"].as_str().unwrap(),
        ],
        "permissions changed",
    );
    let saved = p.ok(&["upkeep", "status"]);
    assert_eq!(saved["policy"], second["policy"]);
    assert_eq!(saved["next_at"], 0);
    assert!(saved["last"].is_null());
    assert_eq!(p.ok(&["upkeep", "disable"])["status"], "disabled");
    assert_eq!(
        p.ok(&["upkeep", "maintain", "--if-due"])["status"],
        "disabled"
    );
    assert!(!p.state().join("updates").exists());
}

#[test]
fn invalid_tool_or_versions_never_start_an_update_attempt() {
    let p = Pool::new();
    for (tool, a, b, error) in [
        ("unknown", "1.0.0", "2.0.0", "unknown or repeated"),
        ("codex", "1.0.0", "1.0.0", "exact current"),
        ("codex", "1.0", "latest", "exact current"),
        ("codex", "1.0.0", "2.0.0/other", "exact current"),
    ] {
        p.reject(
            &[
                "upkeep",
                "apply",
                "--tool",
                tool,
                "--expect-current",
                a,
                "--expect-available",
                b,
            ],
            error,
        );
    }
    p.reject(
        &[
            "upkeep",
            "apply",
            "--host",
            DISABLED,
            "--tool",
            "codex",
            "--expect-current",
            "1.0.0",
            "--expect-available",
            "2.0.0",
        ],
        "enabled SSH alias",
    );
    assert!(!p.state().join("updates").exists());
}

#[cfg(unix)]
#[test]
fn cleanup_only_policy_defers_while_busy_and_then_records_what_it_freed() {
    let p = Pool::new();
    let policy = p.ok(&[
        "upkeep",
        "configure",
        "--cleanup",
        "--host",
        "local",
        "--interval-hours",
        "3",
    ]);
    let expected = policy["policy_sha256"].as_str().unwrap();
    let args = [
        "upkeep",
        "maintain",
        "--if-due",
        "--expect-policy",
        expected,
    ];
    let lock = File::create(p.state().join("software.lock")).unwrap();
    lock.try_lock().unwrap();
    let held = p.ok(&args);
    assert_eq!(held["status"], "deferred");
    assert_eq!(held["reason"], "busy");
    drop(lock);
    p.stub(
        "python3",
        &json!({"version":1,"observed_at":p.now,"complete":false,"busy":false,"refused":{},
            "kinds":{"checks":{"items":2,"bytes":50,"removable":30,"freed":30}}}),
    );
    let receipt = p.ok(&args);
    assert_eq!(receipt["status"], "complete");
    assert_eq!(
        receipt["last"]["storage"]["local"],
        json!({"freed_bytes":30,"busy":false,"complete":false,"observed_at":p.now,"refused_count":0})
    );
    // Without a reading of the disk only what can never be used again may go.
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert!(
        calls.ends_with("-I -S - --seconds 120 --free 0\n"),
        "{calls}"
    );
    assert_eq!(
        receipt["next_at"],
        receipt["last"]["at"].as_u64().unwrap() + 3 * 3600
    );
    assert_eq!(p.ok(&["upkeep", "status"])["last"], receipt["last"]);
    assert_eq!(p.ok(&args)["status"], "not_due");
}

#[cfg(unix)]
#[test]
fn work_begins_while_maintenance_looks_for_updates_and_puts_them_off() {
    let p = Pool::new();
    p.ok(&[
        "upkeep",
        "configure",
        "--tool",
        "codex",
        "--host",
        PEER,
        "--interval-hours",
        "3",
    ]);
    p.stub("ssh", &software(p.now));
    let bin = p.root().join("bin/ssh");
    let slow =
        fs::read_to_string(&bin).unwrap() + "until [ -e \"$HOME/go\" ]; do /bin/sleep 0.01; done\n";
    write(&bin, slow);
    private(&bin, 0o700);
    let calls = || fs::read_to_string(p.root().join("calls")).unwrap_or_default();
    let receipt = std::thread::scope(|s| {
        let pass = s.spawn(|| p.ok(&["upkeep", "maintain"]));
        while calls().is_empty() && !pass.is_finished() {
            std::thread::yield_now();
        }
        assert_eq!(p.ok(&["queue", "work", "--jobs", "1"])["finished"], 0);
        // A shift that goes on holds the lock together with others.
        let shift = File::open(p.state().join("software.lock")).unwrap();
        shift.lock_shared().unwrap();
        fs::write(p.root().join("go"), "").unwrap();
        pass.join().unwrap()
    });
    let last = &receipt["last"];
    assert_eq!(
        last["updates"][PEER]["actions"],
        json!([{"status":"deferred","tool":"codex","host":PEER}])
    );
    assert_eq!(calls().lines().count(), 1, "the update was tried");
    // It looks again soon.
    assert_eq!(receipt["next_at"], last["at"].as_u64().unwrap() + 900);
}

#[test]
fn work_waits_until_an_update_is_in_place() {
    let p = Pool::new();
    fs::create_dir(p.state()).unwrap();
    let install = File::create(p.state().join("software.lock")).unwrap();
    install.lock().unwrap();
    std::thread::scope(|s| {
        let shift = s.spawn(|| p.ok(&["queue", "work", "--jobs", "1"]));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!shift.is_finished());
        drop(install);
        assert_eq!(shift.join().unwrap()["finished"], 0);
    });
}

#[cfg(unix)]
#[test]
fn ambiguous_tool_update_holds_until_observed_and_is_never_replayed() {
    let p = Pool::new();
    let attempt = [
        "upkeep",
        "apply",
        "--host",
        PEER,
        "--tool",
        "codex",
        "--expect-current",
        "1.0.0",
        "--expect-available",
        "1.1.0",
    ];
    let mut bad = software(p.now);
    bad["tools"]["codex"]["state"] = json!("updated");
    bad["tools"]["codex"]["available"] = json!("1.0.0");
    p.stub("ssh", &bad);
    p.reject(&attempt, "unexpected update result");
    p.stub("ssh", &software(p.now));
    assert_eq!(p.ok(&attempt)["status"], "held");
    let mut installed = software(p.now);
    installed["tools"]["codex"]["state"] = json!("current");
    installed["tools"]["codex"]["current"] = json!("1.1.0");
    p.stub("ssh", &installed);
    assert_eq!(p.ok(&attempt)["status"], "observed");
    assert_eq!(p.ok(&attempt)["status"], "already_attempted");
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 3);
    assert_eq!(calls.matches("--apply").count(), 1);
    assert_eq!(calls.matches("--check").count(), 2);
    assert!(calls.contains("--expect-current 1.0.0 --expect-available 1.1.0 --tool codex"));
    assert_eq!(
        p.ok(&["upkeep", "status", "--host", PEER])["machines"][PEER],
        installed
    );
}

#[cfg(unix)]
#[test]
fn an_update_that_never_began_is_tried_again() {
    let p = Pool::new();
    let attempt = |state: &str, current: &str| {
        let mut said = software(p.now);
        let row = &mut said["tools"]["codex"];
        (row["state"], row["current"]) = (json!(state), json!(current));
        p.stub("ssh", &said);
        let args = "upkeep apply --tool codex --expect-current 1.0.0 --expect-available 1.1.0";
        let args: Vec<_> = args.split(' ').chain(["--host", PEER]).collect();
        let said: Value = serde_json::from_slice(&p.command(&args).stdout).unwrap();
        said["status"].clone()
    };
    // Its start took too long, and an older Spool called that unknown.
    assert_eq!(attempt("unknown", "1.0.0"), "unknown");
    assert_eq!(attempt("blocked", "1.0.0"), "blocked");
    assert_eq!(attempt("updated", "1.1.0"), "updated");
}

#[cfg(unix)]
#[test]
fn an_update_that_a_person_took_back_is_done_again_when_they_ask() {
    let p = Pool::new();
    let mut done = software(p.now);
    let row = &mut done["tools"]["codex"];
    (row["state"], row["current"]) = (json!("updated"), json!("1.1.0"));
    p.stub("ssh", &done);
    let args = "upkeep apply --tool codex --expect-current 1.0.0 --expect-available 1.1.0";
    let args: Vec<_> = args.split(' ').chain(["--host", PEER]).collect();
    assert_eq!(p.ok(&args)["status"], "updated");
    // The person went back to 1.0.0. Nothing undoes that by itself.
    let left = p.ok(&args);
    assert_eq!(left["status"], "already_attempted");
    assert!(left["next"].as_str().unwrap().contains("--now"), "{left}");
    assert_eq!(p.ok(&[&args[..], &["--now"]].concat())["status"], "updated");
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert_eq!(calls.matches("--apply").count(), 2, "{calls}");
}

#[cfg(unix)]
#[test]
fn a_tool_that_is_held_back_keeps_no_other_from_its_update() {
    let p = Pool::new();
    let ready = &software(p.now)["tools"]["codex"];
    let told = |tools: Value| {
        let mut said = software(p.now);
        said["tools"] = tools;
        said.to_string()
    };
    let (mut lost, mut done) = (ready.clone(), ready.clone());
    lost["state"] = json!("failed");
    (done["state"], done["current"]) = (json!("updated"), json!("1.1.0"));
    // The update of codex ends in nobody knows what. The one of gemini would work.
    let ssh = p.root().join("bin/ssh");
    write(
        &ssh,
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\nprintf '%s\\n' \"$*\" >> \"$HOME/calls\"\n\
            case \"$*\" in\n*--apply*codex) echo '{}';;\n*--apply*gemini) echo '{}';;\n*) echo '{}';;\nesac\n",
            told(json!({"codex":lost})),
            told(json!({"gemini":done})),
            told(json!({"codex":ready,"gemini":ready})),
        ),
    );
    private(&ssh, 0o700);
    let tools = ["--tool", "codex", "--tool", "gemini"];
    p.ok(&[&["upkeep", "configure", "--host", PEER][..], &tools].concat());
    let pass = || {
        let last = p.ok(&["upkeep", "maintain"])["last"].clone();
        let actions = last["updates"][PEER]["actions"].as_array().unwrap().clone();
        let said = |row: &Value| format!("{} {}", row["tool"], row["status"]).replace('"', "");
        actions.iter().map(said).collect::<Vec<_>>()
    };
    // What just went wrong can go wrong for the next one too.
    assert_eq!(pass(), ["codex failed"]);
    assert_eq!(pass(), ["codex held", "gemini updated"]);
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert_eq!(calls.matches("--apply").count(), 2, "{calls}");
}

#[cfg(unix)]
#[test]
fn an_update_that_broke_off_holds_back_only_its_own_version() {
    let p = Pool::new();
    let says = |state: &str, current: &str, available: &str| {
        let mut said = software(p.now);
        let row = &mut said["tools"]["codex"];
        (row["state"], row["current"], row["available"]) =
            (json!(state), json!(current), json!(available));
        said
    };
    p.ok(&["upkeep", "configure", "--host", PEER, "--tool", "codex"]);
    // It looks first, and only then updates.
    let pass = |look: Value, apply: Value| {
        let ssh = p.root().join("bin/ssh");
        let text = format!(
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\nprintf '%s\\n' \"$*\" >> \"$HOME/calls\"\n\
             case \"$*\" in\n*--apply*) echo '{apply}';;\n*) echo '{look}';;\nesac\n"
        );
        write(&ssh, text);
        private(&ssh, 0o700);
        let last = p.ok(&["upkeep", "maintain"])["last"].clone();
        let status = last["updates"][PEER]["actions"][0]["status"].as_str();
        let calls = fs::read_to_string(p.root().join("calls")).unwrap();
        let applied = calls.lines().rfind(|line| line.contains("--apply"));
        let to = applied
            .unwrap()
            .split("--expect-available ")
            .nth(1)
            .unwrap();
        let to = to.split(' ').next().unwrap().to_owned();
        (status.unwrap().to_owned(), to)
    };
    let asks = || {
        let entries = p.ok(&["inbox"])["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == "updater");
        entries
    };
    let ready = |to: &str| says("available", "1.0.0", to);
    let done = pass(ready("1.1.0"), says("failed", "1.0.0", "1.1.0"));
    assert_eq!(done, ("failed".into(), "1.1.0".into()));
    let done = pass(ready("1.1.0"), says("updated", "1.1.0", "1.1.0"));
    assert_eq!(done, ("held".into(), "1.1.0".into()), "not a second time");
    let [entry] = &asks()[..] else {
        panic!("nobody says so")
    };
    assert_eq!(
        entry["ask"],
        format!("Update Codex on {PEER} by hand, because an update by Spool broke off.")
    );

    let done = pass(ready("1.2.0"), says("updated", "1.2.0", "1.2.0"));
    assert_eq!(done, ("updated".into(), "1.2.0".into()));
    assert_eq!(asks(), [Value::Null; 0]);
}

#[cfg(unix)]
#[test]
fn the_inbox_says_what_keeps_a_tool_from_its_updates() {
    let p = Pool::new();
    let look = |state: &str, detail: &str, current: &str| {
        let mut said = software(p.now);
        let row = &mut said["tools"]["codex"];
        (row["state"], row["detail"]) = (json!(state), json!(detail));
        (row["current"], row["available"]) = (json!(current), json!("1.1.0"));
        p.stub("ssh", &said);
        p.ok(&["upkeep", "check", "--host", PEER, "--tool", "codex"]);
        let entries = p.ok(&["inbox"])["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == "updater");
        let text = |entry: &Value| {
            let of = |key: &str| entry[key].as_str().unwrap().to_owned();
            (of("ask"), of("why"))
        };
        entries.iter().map(text).collect::<Vec<_>>()
    };
    // Nobody asked Spool to update it.
    assert_eq!(look("manual", "npm_too_old", "1.0.0"), []);
    p.ok(&["upkeep", "configure", "--host", PEER, "--tool", "codex"]);
    for (state, detail, current, ask, why) in [
        (
            "manual",
            "npm_too_old",
            "1.0.0",
            format!("Update npm on {PEER}, so that Spool can update Codex."),
            "npm install --global npm@11",
        ),
        (
            "manual",
            "npm_not_found",
            "1.0.0",
            format!("Update Codex on {PEER} by hand, because Spool finds no npm there."),
            "Codex is 1.0.0, and 1.1.0 is out.",
        ),
        (
            "manual",
            "not_writable",
            "1.0.0",
            format!("Update Codex on {PEER} by hand, because Spool may not write there."),
            "as with sudo",
        ),
        (
            "failed",
            "does_not_start",
            "1.1.0",
            format!("Install Codex on {PEER} again, because it does not start."),
            "npm put 1.1.0 there",
        ),
    ] {
        let [(said, reason)] = &look(state, detail, current)[..] else {
            panic!("nobody says {detail}")
        };
        assert_eq!(*said, ask);
        assert!(reason.contains(why), "{reason}");
        // It holds nobody up for an update that cannot come.
        let last = p.ok(&["upkeep", "maintain"])["last"].clone();
        assert_eq!(last["updates"][PEER]["actions"], json!([]), "{last}");
    }
    assert_eq!(look("current", "matches_release", "1.1.0"), []);
}

#[cfg(unix)]
#[test]
fn an_update_waits_since_it_was_first_seen() {
    let p = Pool::new();
    let row = |current: &str, available: &str, more: Value| {
        let mut said = software(p.now);
        let row = &mut said["tools"]["codex"];
        (row["current"], row["available"]) = (json!(current), json!(available));
        for (key, value) in more.as_object().unwrap() {
            row[key] = value.clone();
        }
        said
    };
    let check = |said: &Value| {
        p.stub("ssh", said);
        let args = ["upkeep", "check", "--host", PEER, "--tool", "codex"];
        p.ok(&args)["machines"][PEER]["tools"]["codex"]["since"].clone()
    };
    // Its own updater says since when.
    let fetched = json!({"detail":"restart_to_update","since":p.now - 500});
    assert_eq!(check(&row("1.0.0", "1.1.0", fetched)), p.now - 500);
    // Somebody uses it. It still waits as long.
    let used = json!({"state":"running","detail":"process_running"});
    assert_eq!(check(&row("1.0.0", "1.1.0", used.clone())), p.now - 500);
    // That is another one.
    assert_eq!(check(&row("1.0.0", "1.2.0", used)), p.now);
    let done = json!({"state":"current"});
    assert_eq!(check(&row("1.2.0", "1.2.0", done)), Value::Null);
}

#[cfg(unix)]
#[test]
fn what_waits_stays_known_through_looks_that_cannot_tell_and_a_new_pool() {
    let mut p = Pool::new();
    let since = p.now - 2 * DAY;
    let mut old = software(p.now - 7200);
    old["tools"]["codex"]["since"] = json!(since);
    write(&p.cache("software", PEER), old.to_string());
    let knows = |p: &Pool| {
        let row =
            p.ok(&["upkeep", "status", "--host", PEER])["machines"][PEER]["tools"]["codex"].take();
        (row, p.ok(&["status"])["updates"].clone())
    };
    let before = knows(&p);
    assert_eq!(before.0["since"], since);
    assert_eq!(before.1, 1);

    // Refresh in Resources only looks at what is installed.
    let installed = |p: &Pool, current: &str| {
        let row = json!({"state":"installed","detail":"inventory","manager":"npm",
            "current":current,"available":null});
        let gone = json!({"state":"missing","detail":"not_found","manager":"none",
            "current":null,"available":null});
        let tools = p.ok(&["upkeep", "status"])["tools"].clone();
        let tools = tools.as_array().unwrap().iter().map(|id| {
            let id = id.as_str().unwrap().to_owned();
            let row = if id == "codex" { &row } else { &gone };
            (id, row.clone())
        });
        json!({"version":1,"platform":"linux","observed_at":p.now,
            "tools":tools.collect::<serde_json::Map<_, _>>()})
    };
    let refresh = ["integrations", "--host", PEER, "--refresh"];
    p.stub("ssh", &installed(&p, "1.0.0"));
    let seen = p.ok(&refresh)["machines"][PEER]["software"].take();
    assert_eq!(seen["tools"]["codex"], before.0, "{seen}");
    assert_eq!(knows(&p), before);

    // So does a look that the network or a busy computer cut short, whatever it says.
    for (detail, current) in [
        ("release_unavailable", json!("1.0.0")),
        ("check_incomplete", Value::Null),
    ] {
        let mut lost = software(p.now);
        lost["tools"]["codex"] = json!({"state":"blocked","detail":detail,"manager":"npm",
            "current":current,"available":null});
        p.stub("ssh", &lost);
        let check = ["upkeep", "check", "--host", PEER, "--tool", "codex"];
        p.ok(&check);
        let row = knows(&p).0;
        assert_eq!(
            json!([
                row["state"],
                row["detail"],
                row["current"],
                row["available"],
                row["since"]
            ]),
            json!(["blocked", detail, "1.0.0", "1.1.0", since])
        );
        p.stub("ssh", &software(p.now));
        p.ok(&check);
        assert_eq!(knows(&p).0["since"], since);
    }

    // An edit of the pool changes nothing on a computer.
    p.config["groups"]["plan"]["limit"] = json!(12);
    p.save();
    assert_eq!(knows(&p).1, 1);

    // Somebody installed another one. That look knows better.
    write(&p.cache("software", PEER), old.to_string());
    p.stub("ssh", &installed(&p, "1.1.0"));
    p.ok(&refresh);
    let (row, waits) = knows(&p);
    assert_eq!(
        json!([row["current"], row["since"]]),
        json!(["1.1.0", null])
    );
    assert_eq!(waits, 0);
}

#[cfg(unix)]
#[test]
fn a_look_while_the_clock_was_ahead_stops_no_later_one() {
    let p = Pool::new();
    let ahead = p.now + 30 * DAY;
    let mut old = software(ahead);
    old["tools"]["codex"]["since"] = json!(ahead);
    old["tools"]["gemini"] = old["tools"]["codex"].clone();
    write(&p.cache("software", PEER), old.to_string());
    p.stub("ssh", &software(p.now));
    let check = ["upkeep", "check", "--host", PEER, "--tool", "codex"];
    let row = p.ok(&check)["machines"][PEER]["tools"]["codex"].take();
    assert_eq!(row["since"], p.now, "{row}");
    let seen = p.ok(&["upkeep", "status", "--host", PEER])["machines"][PEER].take();
    assert_eq!(seen["observed_at"], p.now);
    // The other one is still installed, and nobody knows when somebody saw that.
    let other = &seen["tools"]["gemini"];
    assert_eq!(
        json!([other["current"], other["observed_at"], other["since"]]),
        json!(["1.0.0", 0, null])
    );
}

#[cfg(unix)]
#[test]
fn an_update_that_went_in_counts_also_when_the_reading_cannot_be_saved() {
    let p = Pool::new();
    let mut done = software(p.now);
    let row = &mut done["tools"]["codex"];
    (row["state"], row["current"]) = (json!("updated"), json!("1.1.0"));
    p.stub("ssh", &done);
    let lock = p.cache("software", PEER).with_extension("lock");
    write(&lock, "");
    let lock = File::open(&lock).unwrap();
    lock.lock().unwrap();
    let attempt = [
        ["upkeep", "apply", "--host", PEER],
        ["--tool", "codex", "--expect-current", "1.0.0"],
    ];
    let attempt = [&attempt.concat()[..], &["--expect-available", "1.1.0"]].concat();
    assert_eq!(p.ok(&attempt)["status"], "updated");
    drop(lock);
    assert_eq!(p.ok(&attempt)["status"], "already_attempted");
}

#[cfg(unix)]
#[test]
fn maintenance_leaves_an_app_alone_that_waits_for_its_restart() {
    let p = Pool::new();
    let args = ["upkeep", "configure", "--host", PEER, "--tool", "grok-bot"];
    p.ok(&args);
    let mut said = software(p.now);
    let mut row = said["tools"]["codex"].take();
    row["detail"] = json!("restart_to_update");
    row["manager"] = json!("app");
    said["tools"] = json!({"grok-bot":row});
    p.stub("ssh", &said);
    let done = p.ok(&["upkeep", "maintain"]);
    let machine = &done["last"]["updates"][PEER];
    assert_eq!(machine, &json!({"status":"checked","actions":[]}));
}

#[cfg(unix)]
#[test]
fn an_app_here_restarts_for_its_update_or_a_person_hears_why_not() {
    let p = Pool::new();
    p.ok(&["upkeep", "configure", "--tool", "grok-bot"]);
    let says = |state: &str, detail: &str, current: &str, since: u64| {
        p.stub(
            "python3",
            &json!({"version":1,"platform":"macos","observed_at":p.now,"tools":{
            "grok-bot":{"state":state,"detail":detail,"manager":"app","current":current,
                "available":"1.1.0","since":since}}}),
        );
    };
    let calls = || {
        let path = p.root().join("calls");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        let words = |line: &str| {
            line.split("--apply")
                .nth(1)
                .map(|rest| rest.trim().to_owned())
        };
        text.lines().filter_map(words).collect::<Vec<_>>()
    };
    let pass = || {
        let _ = fs::remove_file(p.state().join("software-restarted"));
        p.ok(&["upkeep", "maintain", "--if-due"]);
        calls()
    };
    let asks = || {
        let entries = p.ok(&["inbox"])["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == "restart");
        entries
    };
    let plain = "--expect-current 1.0.0 --expect-available 1.1.0 --tool grok-bot";
    says("available", "restart_to_update", "1.0.0", p.now - 7200);
    assert_eq!(pass(), [""; 0], "the first pass only looks");
    says("available", "busy_inside", "1.0.0", p.now - 7200);
    assert_eq!(pass(), [plain], "between two passes, too");
    p.ok(&["upkeep", "maintain", "--if-due"]);
    assert_eq!(calls(), [""; 0], "each five minutes is enough");
    assert_eq!(asks(), [json!(null); 0]);

    // It does not end. Nobody asks it again, but a person can.
    says("failed", "app_stays_open", "1.0.0", p.now - 7200);
    assert_eq!(pass(), [plain]);
    says("available", "restart_to_update", "1.0.0", p.now - 7200);
    p.ok(&["upkeep", "check", "--tool", "grok-bot"]);
    assert_eq!(pass(), [""; 0]);
    let [entry] = &asks()[..] else {
        panic!("no entry")
    };
    assert_eq!(
        entry["ask"],
        "Restart Grok Bot, so that its update to 1.1.0 goes in."
    );
    assert!(entry["why"].as_str().unwrap().contains("without success"));
    says("updated", "verified", "1.1.0", p.now);
    p.ok(&["inbox", "answer", "restart-grok-bot-1.1.0", "restart"]);
    let now = "--expect-current 1.0.0 --expect-available 1.1.0 --now --tool grok-bot";
    assert_eq!(calls(), [now]);
    assert_eq!(asks(), [json!(null); 0]);

    // The next one waits for a day.
    let later = |since| {
        p.stub(
            "python3",
            &json!({"version":1,"platform":"macos","observed_at":p.now,"tools":{
            "grok-bot":{"state":"available","detail":"restart_to_update","manager":"app",
                "current":"1.1.0","available":"1.2.0","since":since}}}),
        );
        p.ok(&["upkeep", "check", "--tool", "grok-bot"]);
        asks().len()
    };
    assert_eq!((later(p.now - DAY + 600), later(p.now - DAY)), (0, 1));
}

#[cfg(unix)]
#[test]
fn an_app_behind_for_a_day_with_nothing_fetched_says_so_in_the_list_and_inbox() {
    let p = Pool::new();
    let says = |detail: &str, state: &str, since: u64, available: &str| {
        p.stub(
            "python3",
            &json!({"version":1,"platform":"macos","observed_at":p.now,"tools":{
            "cursor":{"state":state,"detail":detail,"manager":"app","current":"1.0.0",
                "available":available,"since":since}}}),
        );
        p.ok(&["upkeep", "check", "--tool", "cursor"]);
    };
    let listed = || p.ok(&["upkeep", "status"])["machines"]["local"]["tools"]["cursor"].clone();
    let asks = || {
        let entries = p.ok(&["inbox"])["entries"].take();
        let mut entries = entries.as_array().unwrap().clone();
        entries.retain(|entry| entry["kind"] == "updater" || entry["kind"] == "restart");
        entries
    };

    says("use_vendor_updater", "manual", p.now - DAY + 600, "1.1.0");
    let row = listed();
    assert_eq!(row["available"], "1.1.0");
    assert_eq!(row["since"], p.now - DAY + 600);
    assert_eq!(asks(), [json!(null); 0], "not before a day");

    says("use_vendor_updater", "manual", p.now - DAY, "1.1.0");
    let row = listed();
    assert_eq!(
        (&row["current"], &row["available"], &row["since"]),
        (&json!("1.0.0"), &json!("1.1.0"), &json!(p.now - DAY))
    );
    let [entry] = &asks()[..] else {
        panic!("no entry")
    };
    assert_eq!(entry["kind"], "updater");
    assert!(
        entry["ask"].as_str().unwrap().contains("nothing fetched"),
        "{entry}"
    );

    says("restart_to_update", "available", p.now - DAY, "1.1.0");
    let kinds: Vec<_> = asks()
        .iter()
        .map(|entry| entry["kind"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["restart"], "a fetched update is not this case");
}

#[cfg(unix)]
#[test]
fn a_failed_provider_scan_keeps_the_last_catalog() {
    let p = Pool::new();
    let known = providers(p.now);
    write(&p.cache("providers", PEER), known.to_string());
    let refresh = ["providers", "--host", PEER, "--refresh"];
    p.stub("ssh", &json!({"unexpected":"output"}));
    assert_eq!(
        p.ok(&refresh)["machines"][PEER],
        json!({"scan_failed":true})
    );
    let cached = p.ok(&["providers", "--host", PEER]);
    assert_eq!(cached["machines"][PEER], known);
    // One reader that answers is enough to replace the catalog.
    let mut devin = known["devin"].clone();
    devin["plan"] = json!("max");
    p.stub("ssh", &devin);
    assert_eq!(p.ok(&refresh)["machines"][PEER]["devin"], devin);
    let cached = p.ok(&["providers", "--host", PEER]);
    assert_eq!(cached["machines"][PEER]["devin"], devin);
}

#[cfg(unix)]
#[test]
fn new_account_readings_are_reported_when_they_cannot_be_saved() {
    let p = Pool::new();
    let devin = providers(p.now)["devin"].clone();
    p.stub("ssh", &devin);
    let refresh = ["providers", "--host", PEER, "--refresh"];
    // A directory in its place keeps the reading from being written.
    let path = p.cache("providers", PEER);
    fs::create_dir_all(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["devin"], devin);
    assert!(peer.get("scan_failed").is_none());
    let error = peer["cache_error"].as_str().unwrap();
    assert!(error.contains("refresh again"), "{error}");
    fs::remove_dir(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["devin"], devin);
    assert!(peer.get("cache_error").is_none());
    assert!(path.is_file());
}

#[cfg(unix)]
#[test]
fn a_failed_account_reader_keeps_its_last_answer() {
    let p = Pool::new();
    let known = providers(p.now);
    write(&p.cache("providers", PEER), known.to_string());
    let mut devin = known["devin"].clone();
    devin["plan"] = json!("max");
    let mut grok = known["grok"].clone();
    grok["cli_version"] = json!("1.2.4");
    // Each answer is valid for one reader and malformed for the other.
    for (answer, expected) in [(&devin, [&devin, &known["grok"]]), (&grok, [&devin, &grok])] {
        p.stub("ssh", answer);
        let fresh = p.ok(&["providers", "--host", PEER, "--refresh"]);
        let cached = p.ok(&["providers", "--host", PEER]);
        for report in [&fresh, &cached] {
            let peer = &report["machines"][PEER];
            assert_eq!([&peer["devin"], &peer["grok"]], expected);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_grok_that_is_slow_or_says_nothing_readable_is_told_as_that() {
    let p = Pool::new();
    let known = providers(p.now);
    write(&p.cache("providers", "local"), known.to_string());
    let read = |said: &Value| {
        p.stub("python3", said);
        let mut report = p.ok(&["providers", "--refresh", "--cloud"]);
        report["machines"]["local"].take()
    };
    for (cli, usage) in [
        ("timeout", "timeout"),
        ("ok", "timeout"),
        ("ok", "invalid_response"),
        ("ok", "missing_home"),
    ] {
        let mut grok = known["grok"].clone();
        (grok["cli"], grok["usage"]) = (json!(cli), json!(usage));
        assert_eq!(read(&grok)["grok"], grok);
    }
    for state in ["timeout", "invalid_response", "offline"] {
        let cloud = json!({"version":1,"observed_at":p.now,"cloud_key":true,"state":state,
            "models":[],"billing":"unknown"});
        assert_eq!(read(&cloud)["cloud"], cloud);
    }
}

#[cfg(unix)]
#[test]
fn a_cloud_list_outside_the_reading_window_keeps_the_saved_models() {
    let p = Pool::new();
    let mut known = providers(p.now);
    let saved = json!({"version":1,"observed_at":p.now,"cloud_key":true,"state":"ok",
        "models":["grok-1"],"billing":"unknown"});
    known["cloud"] = saved.clone();
    write(&p.cache("providers", "local"), known.to_string());
    let refresh = ["providers", "--refresh", "--cloud"];
    for (when, models) in [
        (p.now - 1000, json!(["grok-2"])),
        (p.now + 1000, json!(["grok-3"])),
    ] {
        let mut stale = saved.clone();
        stale["observed_at"] = json!(when);
        stale["models"] = models;
        p.stub("python3", &stale);
        p.stub("ssh", &stale);
        assert_eq!(p.ok(&refresh)["machines"]["local"]["scan_failed"], true);
        assert_eq!(p.ok(&["providers"])["machines"]["local"]["cloud"], saved);
    }
    let mut current = saved;
    current["models"] = json!(["grok-2"]);
    p.stub("python3", &current);
    p.stub("ssh", &current);
    let fresh = p.ok(&refresh);
    assert_eq!(
        fresh["machines"]["local"]["cloud"]["models"],
        json!(["grok-2"])
    );
    assert_eq!(fresh["machines"]["local"]["devin"], known["devin"]);
}

#[cfg(unix)]
#[test]
fn an_older_account_reading_keeps_the_newer_saved_answer() {
    let p = Pool::new();
    let known = providers(p.now + 10);
    write(&p.cache("providers", PEER), known.to_string());
    let refresh = ["providers", "--host", PEER, "--refresh"];
    let mut older = known["devin"].clone();
    older["observed_at"] = json!(p.now + 5);
    older["plan"] = json!("max");
    p.stub("ssh", &older);
    assert_eq!(
        p.ok(&refresh)["machines"][PEER],
        json!({"scan_failed":true})
    );
    assert_eq!(
        p.ok(&["providers", "--host", PEER])["machines"][PEER],
        known
    );
    let mut current = known["devin"].clone();
    current["plan"] = json!("max");
    p.stub("ssh", &current);
    let fresh = p.ok(&refresh);
    assert_eq!(fresh["machines"][PEER]["devin"], current);
    assert_eq!(fresh["machines"][PEER]["grok"], known["grok"]);
}

fn client_caps(time: u64) -> Value {
    let absent = json!({"state":"missing","cli_version":null,"local":false,"cloud":false,"evidence":[],"active_local":null});
    json!({"version":1,"observed_at":time,"computer_use":{"freefall":true,"noca":false,"chatgpt_desktop":true},
        "providers":{"devin":absent,"grok":absent,
        "codex":{"state":"ok","cli_version":"2.1.0","local":true,"cloud":true,"evidence":["codex_env","codex_exec","codex_exec_cloud"],"active_local":null},
        "claude":{"state":"ok","cli_version":"2.2.0","local":true,"cloud":false,"evidence":["claude_agents_json","claude_print","claude_remote_control"],"active_local":3}
    }})
}
fn node<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == id)
        .unwrap_or(&Value::Null)
}

#[test]
fn topology_is_an_offline_scoped_projection_not_an_authorization() {
    let p = Pool::new();
    let base = p.ok(&["topology"]);
    assert_eq!(base["pool_sha256"], p.revision);
    assert!(!p.state().exists());
    assert_eq!(node(&base, "cloud:codex")["state"], "documented");
    assert!(node(&base, "worker:remote").is_null());
    p.reject(&["topology", "--focus", "missing"], "unknown topology node");
    write(
        &p.cache("integrations", "local"),
        integrations(p.now).to_string(),
    );
    write(
        &p.cache("cloud-inventory", "local"),
        client_caps(p.now).to_string(),
    );
    write(&p.cache("providers", "local"), providers(p.now).to_string());
    let mut ledger = p.ledger();
    ledger["pending"] =
        json!({"PRIVATE_ID":{"role":"writer","step":1,"total_units":1,"groups":["plan"]}});
    write(&p.state().join("capacity.json"), ledger.to_string());
    let map = p.ok(&["topology", "--fleet"]);
    assert_eq!(node(&map, "cloud:codex")["state"], "detected");
    assert_eq!(node(&map, "cloud:claude")["state"], "documented");
    assert_eq!(node(&map, "tool:local:claude")["active"], 3);
    assert_eq!(node(&map, "computer:local:skydive")["state"], "unverified");
    assert_eq!(node(&map, "computer:local:freefall")["state"], "detected");
    assert_eq!(
        node(&map, "tool:local:python_sdks:openai")["state"],
        "detected"
    );
    for (id, surface) in [
        ("tool:local:claude", "cli"),
        ("tool:local:python_sdks:openai", "sdk"),
        ("key:local:OPENAI_API_KEY", "api"),
    ] {
        assert_eq!(node(&map, id)["surface"], surface, "{id}");
    }
    let key = node(&map, "key:local:OPENAI_API_KEY");
    assert_eq!(key["provider"], "openai");
    assert_eq!(
        key["evidence"],
        json!(["Set where Spool was started", "Organization not set"])
    );
    assert!(node(&map, "key:local:ANTHROPIC_API_KEY").is_null());
    assert_eq!(node(&map, "worker:remote")["provider"], "openai");
    assert_eq!(node(&map, "account:plan")["active"], 1);
    let pending = map["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["label"] == "Pending reservation 1")
        .unwrap();
    assert_eq!(pending["state"], "reserved");
    for e in map["edges"].as_array().unwrap() {
        assert!(node(&map, e["from"].as_str().unwrap()).is_object());
        assert!(node(&map, e["to"].as_str().unwrap()).is_object());
    }
    let access = p.cache("access", "local");
    write(&access, sign_ins(p.now).to_string());
    let known = p.ok(&["topology"]);
    assert_eq!(node(&known, "tool:local:claude")["state"], "signed_out");
    fs::remove_file(access).unwrap();
    let nearby = p.ok(&["topology", "--focus", "account:plan"]);
    assert_eq!(
        node(&nearby, "account:plan")["evidence"],
        json!(["subscription · 2 slots", "8 of 100 units reserved or spent"])
    );
    assert!(node(&nearby, "worker:cli").is_object());
    assert!(node(&nearby, "worker:local").is_null());
    assert!(
        nearby["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["from"] == "account:plan" || r["to"] == "account:plan")
    );
    let path = p.cache("cloud-inventory", "local");
    write(&path, client_caps(p.now - 2 * DAY).to_string());
    let stale = p.ok(&["topology"]);
    assert_eq!(node(&stale, "cloud:codex")["state"], "documented");
    assert_eq!(node(&stale, "tool:local:claude")["state"], "stale");
    assert!(node(&stale, "tool:local:claude")["active"].is_null());
    let mut bad = client_caps(p.now);
    bad["providers"]["codex"]["evidence"] = json!(["PRIVATE_DIAGNOSTIC"]);
    write(&path, bad.to_string());
    let invalid = p.ok(&["topology"]);
    assert_eq!(node(&invalid, "cloud:codex")["state"], "documented");
    assert!(node(&invalid, "tool:local:codex").is_null());
}

#[cfg(unix)]
#[test]
fn new_capability_readings_are_reported_when_they_cannot_be_saved() {
    let p = Pool::new();
    p.stub("ssh", &client_caps(p.now));
    let refresh = ["topology", "--host", PEER, "--refresh"];
    // A directory in its place keeps the reading from being written.
    let path = p.cache("cloud-inventory", PEER);
    fs::create_dir_all(&path).unwrap();
    let map = p.ok(&refresh);
    assert_eq!(node(&map, &format!("host:{PEER}"))["state"], "observed");
    assert_eq!(
        node(&map, &format!("tool:{PEER}:codex"))["state"],
        "detected"
    );
    assert!(
        node(&map, &format!("host:{PEER}"))["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!("Capability cache could not be saved"))
    );
    fs::remove_dir(&path).unwrap();
    let map = p.ok(&refresh);
    assert_eq!(
        node(&map, &format!("tool:{PEER}:codex"))["state"],
        "detected"
    );
    assert!(
        !node(&map, &format!("host:{PEER}"))["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!("Capability cache could not be saved"))
    );
    assert!(path.is_file());
}

#[cfg(unix)]
#[test]
fn a_tool_that_is_slow_once_stays_on_the_map_with_the_time_it_was_read() {
    let p = Pool::new();
    let refresh = ["topology", "--host", PEER, "--refresh"];
    write(
        &p.cache("cloud-inventory", PEER),
        client_caps(p.now - 100).to_string(),
    );
    let mut busy = client_caps(p.now);
    let mut unread = busy["providers"]["devin"].clone();
    unread["state"] = json!("failed");
    busy["providers"]["claude"] = unread.clone();
    busy["providers"]["devin"] = unread.clone();
    unread["state"] = json!("unrecognized");
    busy["providers"]["codex"] = unread;
    p.stub("ssh", &busy);
    let has = |n: &Value, words: &str| {
        let all = n["evidence"].as_array().unwrap();
        all.iter().any(|e| e.as_str().unwrap().contains(words))
    };
    // Also when it fails once more, and from what is kept.
    for args in [&refresh[..], &refresh[..], &refresh[..3]] {
        let map = p.ok(args);
        let tool = |name: &str| node(&map, &format!("tool:{PEER}:{name}"));
        let claude = tool("claude");
        assert_eq!(claude["state"], "detected", "{claude}");
        assert_eq!(claude["observed_at"], p.now - 100);
        assert!(has(claude, "CLI 2.2.0") && has(claude, "Last look at its features failed"));
        // One that nobody knew before, and one that is another program now.
        assert_eq!(tool("devin")["state"], "unverified");
        assert!(has(tool("devin"), "Last look at its features failed"));
        assert_eq!(tool("codex")["state"], "unverified");
        assert!(has(tool("codex"), "are not known here"));
        assert!(!has(tool("codex"), "CLI"));
        assert!(tool("grok").is_null(), "it is not there");
    }
    p.stub("ssh", &client_caps(p.now));
    let map = p.ok(&refresh);
    let claude = node(&map, &format!("tool:{PEER}:claude"));
    assert_eq!(claude["observed_at"], p.now);
    assert!(!has(claude, "Last look"));
}

#[cfg(unix)]
#[test]
fn a_capability_reading_from_the_future_keeps_the_saved_one() {
    let p = Pool::new();
    let path = p.cache("cloud-inventory", PEER);
    write(&path, client_caps(p.now).to_string());
    let offline = ["topology", "--host", PEER];
    let refresh = [&offline[..], &["--refresh"]].concat();
    let host = format!("host:{PEER}");
    let failed = |map: &Value| {
        node(map, &host)["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!("Last capability scan failed"))
    };
    p.stub("ssh", &client_caps(p.now + 3600));
    let map = p.ok(&refresh);
    assert!(failed(&map));
    assert_eq!(node(&map, &host)["observed_at"], p.now);
    let map = p.ok(&offline);
    assert_eq!(node(&map, &host)["observed_at"], p.now);
    assert_eq!(
        node(&map, &format!("tool:{PEER}:codex"))["state"],
        "detected"
    );
    // A small clock lead is ordinary.
    p.stub("ssh", &client_caps(p.now + 10));
    let map = p.ok(&refresh);
    assert!(!failed(&map));
    assert_eq!(node(&map, &host)["observed_at"], p.now + 10);
    assert_eq!(node(&map, &host)["state"], "observed");
    assert_eq!(
        node(&map, &format!("tool:{PEER}:codex"))["state"],
        "detected"
    );
}

fn sign_ins(at: u64) -> Value {
    json!({
        "version":1,"observed_at":at,"platform":"linux",
        "providers":{
            "devin":{"state":"signed_in","evidence":"status"},
            "claude":{"state":"signed_out","evidence":"status"},
            "codex":{"state":"unknown","evidence":"unavailable"},
            "grok":{"state":"missing","evidence":"missing"},
            "gemini":{"state":"unknown","evidence":"unsupported"},
            "agy":{"state":"unknown","evidence":"unsupported"}
        }
    })
}

#[test]
fn status_tells_how_many_updates_wait() {
    let p = Pool::new();
    let status = p.ok(&["status"]);
    assert_eq!(status["updates"], 0);
    assert_eq!(status["workers"]["cli"]["signed_out"], false);
    write(&p.cache("software", "local"), software(p.now).to_string());
    write(&p.cache("software", PEER), software(p.now).to_string());
    assert_eq!(p.ok(&["status"])["updates"], 2);
}

#[cfg(unix)]
#[test]
fn status_tells_who_must_sign_in_until_the_tool_says_that_somebody_did() {
    let p = Pool::new();
    let mut data = sign_ins(p.now);
    for (state, out) in [
        ("signed_out", true),
        ("unknown", true),
        ("signed_in", false),
    ] {
        let evidence = if state == "unknown" {
            "unavailable"
        } else {
            "status"
        };
        data["providers"]["devin"] = json!({"state":state,"evidence":evidence});
        p.stub("python3", &data);
        p.ok(&["access", "--refresh"]);
        // It is known without the report, which counts for a quarter of an hour.
        fs::remove_file(p.cache("access", "local")).unwrap();
        let workers = &p.ok(&["status"])["workers"];
        assert_eq!(workers["cli"]["signed_out"], out, "{state}");
        assert_eq!(workers["remote"]["signed_out"], false);
    }
}

#[cfg(unix)]
#[test]
fn a_failed_peer_sign_in_scan_stays_failed_until_a_current_replacement() {
    let p = Pool::new();
    let data = sign_ins(p.now);
    write(&p.cache("access", "local"), data.to_string());
    p.stub("ssh", &data);
    let refresh = ["access", "--host", PEER, "--refresh"];
    assert_eq!(p.ok(&refresh)["machines"][PEER]["fresh"], true);
    for bad in [json!({"unexpected":"output"}), sign_ins(p.now - 1)] {
        p.stub("ssh", &bad);
        let failure = p.ok(&refresh);
        let cached = p.ok(&["access", "--fleet"]);
        for result in [&failure, &cached] {
            let peer = &result["machines"][PEER];
            assert_eq!(peer["scan_failed"], true);
            assert_eq!(peer["fresh"], false);
            assert_eq!(peer["observed_at"], p.now);
            assert_eq!(peer["providers"]["devin"]["state"], "signed_in");
        }
        assert_eq!(cached["machines"]["local"]["fresh"], true);
    }
    let mut valid = data;
    valid["providers"]["devin"]["state"] = json!("signed_out");
    p.stub("ssh", &valid);
    assert_eq!(p.ok(&refresh)["machines"][PEER]["fresh"], true);
    let after = p.ok(&["access", "--fleet"]);
    let peer = &after["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["fresh"], true);
    assert_eq!(peer["providers"]["devin"]["state"], "signed_out");
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 4);
    // Match the executable order exercised by the SSH worker fixture.
    assert!(calls.lines().all(|line| line.contains(
        r#"export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$HOME/.lmstudio/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"; exec python3 -I -S -"#
    )));
}

#[test]
fn sign_in_inventory_is_private_fresh_and_independent_of_worker_admission() {
    let p = Pool::new();
    let path = p.cache("access", "local");
    let mut data = sign_ins(p.now);
    let before = p.ok(&["access", "--fleet"]);
    assert_eq!(before["machines"]["local"]["fresh"], false);
    assert_eq!(
        before["machines"][PEER]["providers"]["devin"]["state"],
        "unknown"
    );
    assert!(before["machines"].get(DISABLED).is_none());
    assert!(!p.state().exists());
    let soon = p.now + 5 * DAY;
    data["providers"]["devin"]["ends_at"] = json!(soon);
    write(&path, data.to_string());
    let after = p.ok(&["access", "--fleet"]);
    let home = &after["machines"]["local"];
    assert_eq!(home["fresh"], true);
    assert_eq!(
        home["providers"]["devin"],
        json!({"state":"signed_in","evidence":"status","ends_at":soon,"workers":["cli"]})
    );
    assert_eq!(home["providers"]["claude"]["workers"], json!([]));
    assert_eq!(
        after["machines"][PEER]["providers"]["devin"]["workers"],
        json!([])
    );
    assert!(home["providers"]["devin"].get("callable").is_none());
    data["observed_at"] = json!(p.now - 900);
    write(&path, data.to_string());
    let out = p.ok(&["access"]);
    assert_eq!(out["machines"]["local"]["fresh"], false);
    assert_eq!(
        out["machines"]["local"]["providers"]["devin"]["state"],
        "signed_in"
    );
    data["observed_at"] = json!(p.now);
    data["providers"]["devin"]["version"] = json!("2.1.0");
    write(&path, data.to_string());
    let good = p.ok(&["access"]);
    assert_eq!(good["machines"]["local"]["scan_failed"], false);
    assert_eq!(
        good["machines"]["local"]["providers"]["devin"]["version"],
        "2.1.0"
    );
    for corrupt in [
        json!({"state":"signed_in","evidence":"status","email":"PRIVATE_email"}),
        json!({"state":"signed_in","evidence":"missing"}),
        json!({"state":"signed_in","evidence":"status","ends_at":"PRIVATE_day"}),
        json!({"state":"signed_out","evidence":"status","ends_at":soon}),
        json!({"state":"PRIVATE_output","evidence":"status"}),
        json!({"state":"signed_in","evidence":"status","version":""}),
        json!({"state":"signed_in","evidence":"status","version":"1..2"}),
        Value::Null,
    ] {
        data["providers"]["devin"] = corrupt;
        write(&path, data.to_string());
        let bad = p.ok(&["access"]);
        assert_eq!(bad["machines"]["local"]["scan_failed"], true);
        assert_eq!(
            bad["machines"]["local"]["providers"]["devin"]["state"],
            "unknown"
        );
    }
    assert!(!p.state().join("ledger.json").exists());
}

#[test]
fn an_interrupted_sign_in_clear_keeps_a_newer_saved_report() {
    let p = Pool::new();
    let path = p.cache("access", "local");
    let marker = path.with_extension("failed");
    // The scan recorded that nothing was saved yet, then stopped.
    write(&marker, json!(0).to_string());
    let missing = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(missing["scan_failed"], true);
    assert_eq!(missing["fresh"], false);
    assert_eq!(missing["providers"]["devin"]["state"], "unknown");
    write(&path, sign_ins(p.now).to_string());
    let home = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(home["scan_failed"], false);
    assert_eq!(home["fresh"], true);
    assert_eq!(home["observed_at"], p.now);
    assert_eq!(home["providers"]["devin"]["state"], "signed_in");
    // A later scan recorded the previous observation, then saved this one.
    write(&marker, json!(p.now - 5).to_string());
    assert_eq!(p.ok(&["access"])["machines"]["local"]["fresh"], true);
    // That same observation has not been replaced.
    write(&marker, json!(p.now).to_string());
    let held = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(held["scan_failed"], true);
    assert_eq!(held["fresh"], false);
    assert_eq!(held["providers"]["devin"]["state"], "signed_in");
    write(&marker, json!(true).to_string());
    assert_eq!(p.ok(&["access"])["machines"]["local"]["scan_failed"], true);
}

#[test]
fn a_same_second_sign_in_replacement_counts_when_its_file_follows_the_marker() {
    let p = Pool::new();
    let path = p.cache("access", "local");
    let marker = path.with_extension("failed");
    let stamp = |file: &Path, secs: u64| {
        File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    write(&path, sign_ins(p.now).to_string());
    write(&marker, json!(p.now).to_string());
    write(&path, sign_ins(p.now).to_string());
    stamp(&marker, 1_700_000_000);
    stamp(&path, 1_700_000_010);
    let home = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(home["scan_failed"], false);
    assert_eq!(home["fresh"], true);
    assert_eq!(home["observed_at"], p.now);
    stamp(&path, 1_700_000_000);
    stamp(&marker, 1_700_000_020);
    let held = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(held["scan_failed"], true);
    assert_eq!(held["fresh"], false);
}

#[test]
fn an_unreadable_sign_in_predecessor_keeps_only_its_replacement() {
    let p = Pool::new();
    let path = p.cache("access", "local");
    let marker = path.with_extension("failed");
    let stamp = |file: &Path, secs: u64| {
        File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    // The same bytes became readable again after the scan had already failed.
    write(&path, sign_ins(p.now).to_string());
    write(&marker, json!(u64::MAX).to_string());
    stamp(&path, 1_700_000_000);
    stamp(&marker, 1_700_000_010);
    let same = &p.ok(&["access"])["machines"]["local"];
    assert_eq!(same["scan_failed"], true);
    assert_eq!(same["fresh"], false);
    assert_eq!(same["providers"]["devin"]["state"], "signed_in");
    // Removal of the marker was interrupted after the replacement was saved.
    stamp(&path, 1_700_000_020);
    let home = &p.ok(&["access"])["machines"]["local"];
    assert!(marker.is_file());
    assert_eq!(home["scan_failed"], false);
    assert_eq!(home["fresh"], true);
    assert_eq!(home["observed_at"], p.now);
    assert_eq!(home["providers"]["devin"]["state"], "signed_in");
}

#[cfg(unix)]
#[test]
fn a_future_sign_in_predecessor_does_not_mask_a_current_replacement() {
    let p = Pool::new();
    let path = p.cache("access", PEER);
    let marker = path.with_extension("failed");
    let stamp = |file: &Path, secs: u64| {
        File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    write(&path, sign_ins(p.now + 3600).to_string());
    p.stub("ssh", &json!({"unexpected": "output"}));
    let failed = p.ok(&["access", "--host", PEER, "--refresh"]);
    assert_eq!(failed["machines"][PEER]["scan_failed"], true);
    assert!(marker.is_file());
    stamp(&path, 1_700_000_000);
    stamp(&marker, 1_700_000_010);
    let before = &p.ok(&["access", "--host", PEER])["machines"][PEER];
    assert_eq!(before["scan_failed"], true);
    assert_eq!(before["fresh"], false);
    // Removal of the marker was interrupted after a current replacement was saved.
    write(&path, sign_ins(p.now).to_string());
    stamp(&path, 1_700_000_020);
    let after = &p.ok(&["access", "--host", PEER])["machines"][PEER];
    assert_eq!(after["scan_failed"], false);
    assert_eq!(after["fresh"], true);
    assert_eq!(after["observed_at"], p.now);
}

#[test]
fn a_windows_program_suffix_does_not_hide_the_provider() {
    let mut p = Pool::new();
    for (program, provider) in [
        ("/usr/local/bin/goose", json!("goose")),
        ("C:\\tools\\goose.exe", json!("goose")),
        ("C:\\tools\\cursor-agent.cmd", json!("cursor")),
        ("C:\\tools\\other.exe", Value::Null),
    ] {
        p.config["resources"]["local"]["command"] =
            json!(["python3", "PRIVATE_path/worker.py", "acp", "--", program]);
        p.save();
        let route = &p.ok(&["integrations"])["routes"]["local"];
        assert_eq!(route["kind"], "cli", "{program}");
        assert_eq!(route["provider"], provider, "{program}");
    }
}

#[test]
fn a_launcher_separator_does_not_hide_the_provider() {
    let mut p = Pool::new();
    for program in [&["goose"][..], &["goose", "--", "other"]] {
        let launcher = ["uv", "run", "--", "python3"];
        let adapter = ["PRIVATE_path/worker.py", "acp", "--"];
        p.config["resources"]["local"]["command"] =
            json!([&launcher[..], &adapter, program].concat());
        p.save();
        let route = &p.ok(&["integrations"])["routes"]["local"];
        assert_eq!(route["kind"], "cli", "{program:?}");
        assert_eq!(route["provider"], "goose", "{program:?}");
    }
}

#[test]
fn topology_focus_says_how_to_reach_a_node_on_another_computer() {
    let p = Pool::new();
    let focus = ["topology", "--focus", "worker:remote"];
    p.reject(&focus, "run topology --fleet");
    let map = p.ok(&[&focus[..], &["--fleet"]].concat());
    assert!(node(&map, "worker:remote").is_object());
}

#[test]
fn topology_says_when_machine_history_cannot_be_read() {
    let p = Pool::new();
    let unreadable = || {
        node(&p.ok(&["topology"]), "host:local")["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!("Machine history could not be read"))
    };
    assert!(!unreadable());
    // An interrupted write leaves only the start of the file.
    let path = p.cache("compute", "local");
    write(&path, r#"{"machines":{"local":"#);
    assert!(unreadable());
    let history = json!({"machines":{"local":{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&path, history.to_string());
    assert!(!unreadable());
}

#[test]
fn shared_topology_windows_do_not_keep_one_workers_provider() {
    let mut p = Pool::new();
    let single = p.ok(&["topology"]);
    assert_eq!(node(&single, "account:plan")["provider"], "devin");
    assert_eq!(node(&single, "window:week")["provider"], "devin");
    p.config["resources"]["remote"]["group"] = json!("plan");
    p.save();
    let shared = p.ok(&["topology", "--fleet"]);
    assert!(node(&shared, "account:plan")["provider"].is_null());
    assert!(node(&shared, "window:week")["provider"].is_null());
}

#[cfg(unix)]
#[test]
fn small_peer_clock_lead_stays_fresh_and_rejects_older_reports() {
    let p = Pool::new();
    let ahead = p.now + 10;
    p.stub("ssh", &sign_ins(ahead));
    let refresh = ["access", "--host", PEER, "--refresh"];
    let first = p.ok(&refresh);
    assert_eq!(first["machines"][PEER]["scan_failed"], false);
    assert_eq!(first["machines"][PEER]["fresh"], true);
    assert_eq!(first["machines"][PEER]["observed_at"], ahead);
    p.stub("ssh", &sign_ins(ahead - 5));
    let older = p.ok(&refresh);
    assert_eq!(older["machines"][PEER]["scan_failed"], true);
    assert_eq!(older["machines"][PEER]["fresh"], false);
    assert_eq!(older["machines"][PEER]["observed_at"], ahead);
    write(&p.cache("access", PEER), sign_ins(p.now + 3600).to_string());
    let _ = fs::remove_file(p.cache("access", PEER).with_extension("failed"));
    assert_eq!(
        p.ok(&["access", "--host", PEER])["machines"][PEER]["fresh"],
        false
    );
}

#[cfg(unix)]
#[test]
fn a_failed_sign_in_scan_says_how_to_recover() {
    let p = Pool::new();
    let offline = ["access", "--host", PEER];
    let refresh = [&offline[..], &["--refresh"]].concat();
    let next = format!("run access --host {PEER} --refresh");
    let path = p.cache("access", PEER);
    let explains = |args: &[&str], reason: &str| {
        let report = p.ok(args);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["scan_failed"], true);
        let error = peer["scan_error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(error.contains(&next), "{error}");
    };
    // An interrupted write leaves only the start of the file.
    write(&path, r#"{"version":1,"#);
    explains(&offline, "could not be read");
    p.stub("ssh", &json!({"unexpected":"output"}));
    explains(&refresh, "scan failed: invalid inventory response");
    // The failed scan left its marker, and no report is saved.
    fs::remove_file(&path).unwrap();
    explains(&offline, "did not finish");
    p.stub("ssh", &sign_ins(p.now));
    for args in [&refresh[..], &offline] {
        let report = p.ok(args);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["fresh"], true);
        assert!(peer.get("scan_error").is_none());
    }
}

#[cfg(unix)]
#[test]
fn new_sign_in_readings_are_reported_when_they_cannot_be_saved() {
    let p = Pool::new();
    p.stub("ssh", &sign_ins(p.now));
    let refresh = ["access", "--host", PEER, "--refresh"];
    // A directory in its place keeps the reading from being written.
    let path = p.cache("access", PEER);
    fs::create_dir_all(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["fresh"], true);
    assert_eq!(peer["providers"]["devin"]["state"], "signed_in");
    let error = peer["cache_error"].as_str().unwrap();
    let next = format!("run access --host {PEER} --refresh");
    assert!(error.contains("could not be saved"), "{error}");
    assert!(error.contains(&next), "{error}");
    fs::remove_dir(&path).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["providers"]["devin"]["state"], "signed_in");
    assert!(peer.get("cache_error").is_none());
    assert!(path.is_file());
}

#[cfg(unix)]
fn wait_until(limit: Duration, mut ready: impl FnMut() -> bool) {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if ready() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("waited too long");
}

#[cfg(unix)]
fn finish(child: &mut Child, limit: Duration) -> Value {
    wait_until(limit, || child.try_wait().unwrap().is_some());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_end(&mut stderr)
        .unwrap();
    let out = child.wait().unwrap();
    assert!(
        out.success() && stderr.is_empty(),
        "{out:?} {stderr:?} {stdout:?}"
    );
    serde_json::from_slice(&stdout).unwrap()
}

#[cfg(unix)]
fn shop(p: &Pool) {
    p.ok(&[
        "upkeep",
        "configure",
        "--tool",
        "codex",
        "--host",
        PEER,
        "--interval-hours",
        "3",
    ]);
    let available = software(p.now).to_string();
    let mut updated = software(p.now);
    updated["tools"]["codex"]["state"] = json!("updated");
    updated["tools"]["codex"]["current"] = json!("1.1.0");
    updated["tools"]["codex"]["available"] = json!("1.1.0");
    let updated = updated.to_string();
    assert!(!available.contains('\'') && !updated.contains('\''));
    let bin = p.root().join("bin/ssh");
    write(
        &bin,
        format!(
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\n\
             printf '%s\\n' \"$*\" >> \"$HOME/calls\"\n\
             case \" $* \" in *\" --apply \"*) printf 'update\\n' >> \"$HOME/order\"; \
             printf '%s\\n' '{updated}';; *) printf '%s\\n' '{available}';; esac\n"
        ),
    );
    private(&bin, 0o700);
    let worker = p.root().join("bin/PRIVATE_worker");
    let home = p.root().canonicalize().unwrap();
    write(
        &worker,
        format!(
            "#!/bin/sh\ncat >/dev/null\n\
             n=$(cat \"{home}/calls-n\" 2>/dev/null || echo 0)\n\
             n=$((n+1))\n\
             echo \"$n\" > \"{home}/calls-n\"\n\
             printf 'job%s\\n' \"$n\" >> \"{home}/order\"\n\
             if [ \"$n\" = 1 ] && [ -e \"{home}/slow\" ]; then\n\
               touch \"{home}/first.started\"\n\
               while [ ! -e \"{home}/go\" ]; do /bin/sleep 0.02; done\n\
             fi\n\
             printf 'done%s\\n' \"$n\" >> \"{home}/order\"\n\
             printf '%s\\n' '{{\"brief\":\"ok\",\"edits\":{{\"code\":\"fixed\\n\"}}}}'\n",
            home = home.display()
        ),
    );
    private(&worker, 0o700);
    fs::write(p.root().join("slow"), "").unwrap();
    #[cfg(unix)]
    for name in ["sh", "cat", "grep", "touch", "sleep"] {
        let to = p.root().join("bin").join(name);
        let _ = fs::remove_file(&to);
        // A Mac keeps some of them in the second folder.
        let from = ["/bin", "/usr/bin"].map(|dir| Path::new(dir).join(name));
        let from = from.iter().find(|path| path.exists()).unwrap();
        std::os::unix::fs::symlink(from, &to).unwrap();
    }
    for (id, priority) in [("first", "2"), ("second", "1")] {
        let dir = p.root().join(id);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("code"), "open\n").unwrap();
        let mission = json!({"version":1,"family":"repair","goal":id,"root":".",
            "files":["code"],"writable":["code"],"budget":2,"timeout_ms":40000,
            "verify":["sh","-c","grep -qx fixed code"]});
        fs::write(dir.join("m.json"), mission.to_string()).unwrap();
        p.ok(&[
            "queue",
            "add",
            &format!("{id}/m.json"),
            "--id",
            id,
            "--priority",
            priority,
        ]);
    }
}

#[cfg(unix)]
fn order(p: &Pool) -> String {
    fs::read_to_string(p.root().join("order")).unwrap_or_default()
}

#[cfg(unix)]
#[test]
fn a_busy_shift_holds_new_jobs_until_an_update_is_in_place() {
    let p = Pool::new();
    shop(&p);
    let mut shift = p.spawn(&["queue", "work", "--jobs", "1", "--for-seconds", "40"]);
    wait_until(Duration::from_secs(10), || {
        p.root().join("first.started").exists()
    });
    let mut pass = p.spawn(&["upkeep", "maintain"]);
    wait_until(Duration::from_secs(10), || {
        p.ok(&["queue", "status"])["hold"]["reason"] == "update"
    });
    let status = p.ok(&["queue", "status"]);
    let until = status["hold"]["until"].as_u64().unwrap();
    assert!(until > p.now, "{status}");
    let job = |id: &str| {
        status["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|job| job["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(job("first")["status"], "running");
    assert_eq!(job("second")["status"], "queued");
    assert_eq!(status["counts"]["held"].as_u64().unwrap_or(0), 0);
    let report = p.ok(&["status", "--jobs"]);
    assert_eq!(report["next"], "holding");
    let hold = &report["queue"]["hold"];
    assert_eq!(hold["reason"], "update");
    // The pass puts the end off for as long as it waits, so it can be another second by now.
    let after = p.ok(&["queue", "status"])["hold"]["until"].as_u64();
    let told = hold["until"].as_u64();
    assert!(
        Some(until) <= told && told <= after,
        "{until} {hold} {after:?}"
    );
    // The running call still holds the software lock with the shift.
    let lock = File::open(p.state().join("software.lock")).unwrap();
    assert!(lock.try_lock().is_err());
    fs::write(p.root().join("go"), "").unwrap();
    wait_until(Duration::from_secs(15), || order(&p).contains("update"));
    wait_until(Duration::from_secs(10), || order(&p).contains("job2"));
    let seen = order(&p);
    let done1 = seen.find("done1").unwrap();
    let update = seen.find("update").unwrap();
    let job2 = seen.find("job2").unwrap();
    assert!(done1 < update && update < job2, "{seen}");
    wait_until(Duration::from_secs(10), || order(&p).contains("done2"));
    // The same shift took the lock again before the second job.
    assert!(lock.try_lock().is_err());
    let receipt = finish(&mut pass, Duration::from_secs(10));
    assert_eq!(
        receipt["last"]["updates"][PEER]["actions"][0]["status"],
        "updated"
    );
    p.ok(&["queue", "stop"]);
    let done = finish(&mut shift, Duration::from_secs(10));
    assert_eq!(done["finished"], 2);
    assert!(p.ok(&["queue", "status"]).get("hold").is_none());
}

#[cfg(unix)]
#[test]
fn a_pass_that_dies_lets_the_queue_go_on_at_once() {
    let mut p = Pool::new();
    // Models of one's own work one at a time here, whatever their places.
    p.config["groups"]["cpu"]["billing"] = json!("subscription");
    p.save();
    shop(&p);
    let mut shift = p.spawn(&[
        "queue",
        "work",
        "--jobs",
        "2",
        "--for-seconds",
        "50",
        "--allow",
        "subscription",
    ]);
    wait_until(Duration::from_secs(10), || {
        p.root().join("first.started").exists()
    });
    let mut pass = p.spawn(&["upkeep", "maintain"]);
    wait_until(Duration::from_secs(10), || {
        p.ok(&["queue", "status"])["hold"]["until"]
            .as_u64()
            .is_some()
    });
    // From here on the second job waits for the hold alone, and not for the first one.
    p.config["groups"]["cpu"]["slots"] = json!(2);
    p.save();
    assert!(!order(&p).contains("job2"));
    pass.kill().unwrap();
    let _ = pass.wait();
    wait_until(Duration::from_secs(10), || {
        p.ok(&["queue", "status"]).get("hold").is_none() && order(&p).contains("job2")
    });
    assert!(p.root().join("first.started").exists());
    assert!(!p.root().join("go").exists());
    fs::write(p.root().join("go"), "").unwrap();
    wait_until(Duration::from_secs(10), || order(&p).contains("done2"));
    p.ok(&["queue", "stop"]);
    let done = finish(&mut shift, Duration::from_secs(10));
    assert_eq!(done["finished"], 2);
}

#[cfg(unix)]
#[test]
fn a_hold_that_nobody_keeps_does_not_keep_the_queue_waiting() {
    let p = Pool::new();
    shop(&p);
    fs::create_dir_all(p.state().join("queue")).unwrap();
    fs::write(
        p.state().join("queue/hold.json"),
        // From a pass that died while the clock was ahead.
        json!({"reason":"update","until":p.now + 3 * 86400}).to_string(),
    )
    .unwrap();
    fs::write(p.root().join("go"), "").unwrap();
    let mut shift = p.spawn(&["queue", "work", "--jobs", "1"]);
    let done = finish(&mut shift, Duration::from_secs(20));
    assert_eq!(done["finished"], 2);
    assert!(p.ok(&["queue", "status"]).get("hold").is_none());
}

#[cfg(unix)]
#[test]
fn cached_inventory_never_follows_a_symlink_to_another_file() {
    let p = Pool::new();
    let target = p.root().join("outside.json");
    write(&target, sign_ins(p.now).to_string());
    let path = p.cache("access", "local");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let report = p.ok(&["access"]);
    let local = &report["machines"]["local"];
    assert_eq!(local["scan_failed"], true);
    assert_eq!(local["fresh"], false);
    assert_eq!(local["providers"]["devin"]["state"], "unknown");
}

#[cfg(unix)]
#[test]
fn inventory_rejects_a_symlinked_state_directory() {
    let home = tempfile::tempdir().unwrap();
    let outside = home.path().join("outside");
    fs::create_dir_all(outside.join("inventory")).unwrap();
    let state = home.path().join(".spool");
    std::os::unix::fs::symlink(&outside, &state).unwrap();
    let path = state.join("inventory/access.json");
    let error = fleet_transport::check_dir(&path).unwrap_err().to_string();
    assert!(error.contains(".spool is a symlink"), "{error}");
    assert!(fleet_transport::ensure_dir(&path).is_err());
}

#[cfg(unix)]
#[test]
fn cached_inventory_never_follows_a_symlinked_inventory_directory() {
    let p = Pool::new();
    let outside = p.root().join("outside");
    let access = p.cache("access", "local");
    let providers_path = p.cache("providers", "local");
    write(
        &outside.join(access.file_name().unwrap()),
        sign_ins(p.now).to_string(),
    );
    write(
        &outside.join(providers_path.file_name().unwrap()),
        providers(p.now).to_string(),
    );
    fs::create_dir_all(p.state()).unwrap();
    std::os::unix::fs::symlink(&outside, p.state().join("inventory")).unwrap();
    let report = p.ok(&["access"]);
    let local = &report["machines"]["local"];
    assert_eq!(local["scan_failed"], true);
    assert_eq!(local["fresh"], false);
    assert_eq!(local["providers"]["devin"]["state"], "unknown");
    assert_eq!(
        p.ok(&["providers"])["machines"]["local"],
        json!({"scan_failed":true})
    );
    p.stub("ssh", &sign_ins(p.now));
    let refreshed = p.ok(&["access", "--host", PEER, "--refresh"]);
    let peer = &refreshed["machines"][PEER];
    assert_eq!(peer["scan_failed"], true);
    assert!(
        peer["scan_error"]
            .as_str()
            .unwrap()
            .contains("invalid inventory directory")
    );
    let peer_access = p.cache("access", PEER);
    for ext in ["json", "lock", "scan.lock", "failed"] {
        assert!(
            !outside
                .join(peer_access.with_extension(ext).file_name().unwrap())
                .exists()
        );
    }
    p.stub("ssh", &integrations(p.now));
    let refreshed = p.ok(&["integrations", "--host", PEER, "--refresh"]);
    let peer = &refreshed["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert!(peer["cache_error"].is_string());
    let peer_integrations = p.cache("integrations", PEER);
    for ext in ["json", "lock"] {
        assert!(
            !outside
                .join(peer_integrations.with_extension(ext).file_name().unwrap())
                .exists()
        );
    }
    let p2 = Pool::new();
    let target = p2.root().join("outside.txt");
    write(&target, "0");
    let failed = p2.cache("access", "local").with_extension("failed");
    fs::create_dir_all(failed.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &failed).unwrap();
    write(&p2.cache("access", "local"), sign_ins(p2.now).to_string());
    let local = &p2.ok(&["access"])["machines"]["local"];
    assert_eq!(local["scan_failed"], true);
    assert_eq!(local["fresh"], false);
    assert_eq!(local["providers"]["devin"]["state"], "unknown");
}

#[cfg(unix)]
#[test]
fn machine_history_never_follows_a_symlink_to_another_file() {
    let p = Pool::new();
    let target = p.root().join("outside.json");
    let history = json!({"machines":{"local":{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&target, history.to_string());
    let path = p.cache("compute", "local");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    p.reject(&["compute"], "invalid machine history");
}

#[cfg(unix)]
#[test]
fn machine_history_never_follows_a_symlinked_inventory_directory() {
    let p = Pool::new();
    let outside = p.root().join("outside");
    let path = p.cache("compute", "local");
    let target = outside.join(path.file_name().unwrap());
    let history = json!({"machines":{"local":{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&target, history.to_string());
    fs::create_dir_all(p.state()).unwrap();
    std::os::unix::fs::symlink(&outside, p.state().join("inventory")).unwrap();
    p.reject(&["compute"], "invalid machine history");
    p.stub("ssh", &sample(p.now));
    let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    let error = report["history_error"].as_str().unwrap();
    assert!(error.contains("invalid machine history"), "{error}");
    assert_eq!(fs::read_to_string(&target).unwrap(), history.to_string());
    assert!(
        !outside
            .join(format!("routing-{}.json", p.revision))
            .exists()
    );
    assert!(
        !outside
            .join(format!("compute-{}.lock", p.revision))
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn routing_pressure_keeps_one_sample_for_each_machine() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let trend = vec![sample(p.now); 30];
    let history = json!({"machines":{(PEER):{"trend":trend,"scan_failed":false}}});
    write(&path, history.to_string());
    p.stub("ssh", &sample(p.now));
    p.ok(&["compute", "--host", PEER, "--refresh"]);
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    assert!(routing.is_file());
    let history_len = fs::metadata(&path).unwrap().len();
    let routing_len = fs::metadata(&routing).unwrap().len();
    assert!(
        routing_len * 10 <= history_len,
        "routing cache {routing_len}, machine history {history_len}"
    );
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"][PEER]["observed_at"], p.now);
    assert!(cached["machines"][PEER].get("trend").is_none());
}

#[cfg(unix)]
#[test]
fn machine_scans_reject_model_server_names_that_are_not_plain_labels() {
    let p = Pool::new();
    for name in ["PRIVATE_username", "line\nbreak"] {
        let mut row = sample(p.now);
        row["model_servers"] = json!([{"name":name,"memory_bytes":0,"cpu_ms":0}]);
        p.stub("ssh", &row);
        let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["scan_failed"], true);
        assert!(peer["sample"].is_null());
        assert!(
            peer["scan_error"]
                .as_str()
                .unwrap()
                .contains("invalid machine sample")
        );
    }
}

#[cfg(unix)]
#[test]
fn a_peer_scan_opens_no_configured_port_forwards() {
    let p = Pool::new();
    p.stub("ssh", &sign_ins(p.now));
    p.ok(&["access", "--host", PEER, "--refresh"]);
    let calls = fs::read_to_string(p.root().join("calls")).unwrap();
    assert!(calls.contains("-oClearAllForwardings=yes"), "{calls}");
    assert!(calls.contains("-oPermitLocalCommand=no"), "{calls}");
}

/// The stand-in is ssh that carries the calls of others too and stays for them, and then with
/// a line that dies during the call. In both it waits as long as ssh would, unless it was
/// told better.
#[cfg(unix)]
#[test]
fn a_peer_scan_carries_no_other_call_and_notices_when_its_line_is_dead() {
    let p = Pool::new();
    let answer = sign_ins(p.now).to_string();
    let ssh = |name: &str, body: &str| {
        let bin = p.root().join("bin/ssh");
        write(
            &bin,
            format!(
                "#!/bin/sh\ncase \" $* \" in *' {name} '*) {body};; esac\nexec /bin/sleep 100\n"
            ),
        );
        private(&bin, 0o700);
        let said = p.ok(&["access", "--host", PEER, "--refresh"]);
        said["machines"][PEER].clone()
    };
    let own = ssh(
        "-oControlMaster=no",
        &format!("while IFS= read -r line; do :; done; echo '{answer}'; exit"),
    );
    assert_eq!(own["scan_failed"], false, "{own}");
    let dead = ssh(
        "-oServerAliveInterval=15 -oServerAliveCountMax=4",
        "exit 255",
    );
    let error = dead["scan_error"].as_str().unwrap();
    assert!(error.contains("SSH or python3 failed"), "{error}");
}

#[cfg(unix)]
#[test]
fn a_failed_machine_scan_says_how_to_recover() {
    let p = Pool::new();
    let offline = ["compute", "--host", PEER];
    let refresh = [&offline[..], &["--refresh"]].concat();
    let next = format!("run compute --host {PEER} --refresh");
    let explains = |args: &[&str], reason: &str| {
        let report = p.ok(args);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["scan_failed"], true);
        let error = peer["scan_error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(error.contains(&next), "{error}");
    };
    p.stub("ssh", &json!({"unexpected":"output"}));
    explains(&refresh, "machine scan failed: invalid inventory response");
    explains(&offline, "last machine scan did not finish");
    p.stub("ssh", &sample(p.now + 3600));
    explains(
        &refresh,
        "machine scan failed: machine clock is out of range",
    );
    p.stub("ssh", &sample(p.now));
    for args in [&refresh[..], &offline] {
        let report = p.ok(args);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["fresh"], true);
        assert!(peer.get("scan_error").is_none());
    }
}

#[test]
fn future_machine_samples_are_not_treated_as_recent() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    let history = json!({"machines":{
        "local":{"trend":[sample(p.now + 3600)],"scan_failed":false},
        (PEER):{"trend":[sample(p.now - 80)],"scan_failed":false}}});
    write(&path, history.to_string());
    let machines = &p.ok(&["compute", "--fleet"])["machines"];
    assert_eq!(machines["local"]["fresh"], false);
    assert!(machines["local"]["cpu_busy_bps"].is_null());
    assert_eq!(machines[PEER]["fresh"], false);
    assert_eq!(machines[PEER]["cpu_busy_bps"], 10000);
}

#[cfg(unix)]
#[test]
fn routing_cache_skips_quiet_machines_and_avoids_rewrites() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let quiet = |busy: u64| {
        let mut row = sample(p.now);
        row["cpu_busy_bps"] = json!(busy);
        row
    };
    let mut machines = serde_json::Map::new();
    machines.insert(
        PEER.to_owned(),
        json!({"trend":[quiet(500)],"scan_failed":false}),
    );
    for n in 1..=19 {
        machines.insert(
            format!("host-{n}.invalid"),
            json!({"trend":[quiet(500)],"scan_failed":false}),
        );
    }
    write(&path, json!({"machines":machines}).to_string());
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    let refresh = ["compute", "--host", PEER, "--refresh"];
    p.stub("ssh", &quiet(1000));
    p.ok(&refresh);
    assert!(routing.is_file());
    let history_len = fs::metadata(&path).unwrap().len();
    let routing_len = fs::metadata(&routing).unwrap().len();
    assert!(
        routing_len * 100 <= history_len,
        "routing cache {routing_len}, machine history {history_len}"
    );
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert!(cached["machines"].as_object().unwrap().is_empty());
    let mut rewrites = 0;
    for step in 1..=10 {
        let busy = 1000 + step * 100;
        p.stub("ssh", &quiet(busy));
        let marked = fs::read_to_string(&routing).unwrap() + "\n\n\n";
        write(&routing, &marked);
        let report = p.ok(&refresh);
        assert_eq!(report["machines"][PEER]["sample"]["cpu_busy_bps"], busy);
        if fs::read_to_string(&routing).unwrap() != marked {
            rewrites += 1;
        }
    }
    assert_eq!(rewrites, 0);
    p.stub("ssh", &sample(p.now));
    p.ok(&refresh);
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"].as_object().unwrap().len(), 1);
    assert_eq!(cached["machines"][PEER]["cpu_busy_bps"], 10000);
    assert!(fs::metadata(&routing).unwrap().len() * 10 <= history_len);
    p.stub("ssh", &quiet(1000));
    p.ok(&refresh);
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert!(cached["machines"].as_object().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn first_machine_sample_never_trusts_reported_model_server_idle_time() {
    let p = Pool::new();
    let mut row = sample(p.now);
    row["model_servers"] = json!([{
        "name": "Ollama",
        "memory_bytes": 4_u64 << 30,
        "cpu_ms": 100,
        "idle_since": p.now - 3 * 3600
    }]);
    p.stub("ssh", &row);
    let refresh = ["compute", "--host", PEER, "--refresh"];
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["fresh"], true);
    assert_eq!(peer["idle_models"], json!([]));
    assert!(peer["sample"]["model_servers"][0]["idle_since"].is_null());
    // A second reading after a long gap starts a fresh trend too.
    let mut old = sample(p.now - 1000);
    old["model_servers"] = json!([{
        "name": "Ollama",
        "memory_bytes": 4_u64 << 30,
        "cpu_ms": 100,
        "idle_since": p.now - 3 * 3600
    }]);
    let history = json!({"machines":{(PEER):{"trend":[old],"scan_failed":false}}});
    write(&p.cache("compute", PEER), history.to_string());
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["idle_models"], json!([]));
    assert!(peer["sample"]["model_servers"][0]["idle_since"].is_null());
}

#[test]
fn local_delivery_with_files_stops_reading_the_script_before_the_payload() {
    let pool = spec::Pool::default();
    let body = b"print(1)\n";
    let files = b"payload";
    let args = vec!["--flag".to_owned()];

    let plain: Value = fleet_transport::deliver(&pool, "local", body, &[], &args, 1_000).unwrap();
    assert_eq!(plain["argv"], json!(["python3", "-I", "-S", "-", "--flag"]));
    assert_eq!(plain["stdin"], "print(1)\n");

    let with_files: Value =
        fleet_transport::deliver(&pool, "local", body, files, &args, 1_000).unwrap();
    assert_eq!(
        with_files["argv"],
        json!([
            "python3",
            "-I",
            "-S",
            "-c",
            format!("import sys;exec(sys.stdin.buffer.read({}))", body.len()),
            "--flag"
        ])
    );
    assert_eq!(with_files["stdin"], "print(1)\npayload");
}

#[test]
fn compute_rejects_impossible_model_server_idle_times() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    for idle_since in [0, p.now + 1] {
        let mut row = sample(p.now);
        row["model_servers"] = json!([{
            "name": "Ollama",
            "memory_bytes": 4_u64 << 30,
            "cpu_ms": 100,
            "idle_since": idle_since
        }]);
        let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
        write(&path, history.to_string());
        p.reject(&["compute"], "invalid machine history");
    }
    let mut row = sample(p.now);
    row["model_servers"] = json!([{
        "name": "Ollama",
        "memory_bytes": 4_u64 << 30,
        "cpu_ms": 100,
        "idle_since": p.now - 3 * 3600
    }]);
    let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
    write(&path, history.to_string());
    let local = &p.ok(&["compute"])["machines"]["local"];
    assert_eq!(local["idle_models"].as_array().unwrap().len(), 1);
}

#[test]
fn sign_in_reports_reject_a_zero_end_time() {
    let p = Pool::new();
    let path = p.cache("access", "local");
    let mut data = sign_ins(p.now);
    data["providers"]["devin"]["ends_at"] = json!(0);
    write(&path, data.to_string());
    let bad = p.ok(&["access"]);
    let local = &bad["machines"]["local"];
    assert_eq!(local["scan_failed"], true);
    assert_eq!(local["fresh"], false);
    assert_eq!(local["providers"]["devin"]["state"], "unknown");
    assert!(
        local["scan_error"]
            .as_str()
            .unwrap()
            .contains("could not be read")
    );
}

#[cfg(unix)]
#[test]
fn saved_machine_history_never_keeps_momentary_idle_seconds() {
    let mut p = Pool::new();
    p.config["checks"] = json!([PEER]);
    p.save();
    p.revision = p.ok(&["compute"])["pool_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut row = sample(p.now);
    row["cpu_busy_bps"] = json!(0);
    row["disk_total_bytes"] = json!(20_u64 << 30);
    row["disk_free_bytes"] = json!(10_u64 << 30);
    row["disk_pressure"] = json!("normal");
    row["idle_seconds"] = json!(10);
    let history = json!({"machines":{(PEER):{"trend":[row.clone()],"scan_failed":false}}});
    write(&p.cache("compute", PEER), history.to_string());
    let offline = ["compute", "--host", PEER];
    assert_eq!(p.ok(&offline)["machines"][PEER]["could_take"], "3 cores");
    p.stub("ssh", &row);
    let refresh = [&offline[..], &["--refresh"]].concat();
    assert_eq!(
        p.ok(&refresh)["machines"][PEER]["could_take"],
        "nothing, somebody is using it"
    );
    assert_eq!(p.ok(&offline)["machines"][PEER]["could_take"], "3 cores");
}

#[cfg(unix)]
#[test]
fn routing_cache_drops_stale_overloaded_machines() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let mut quiet = sample(p.now);
    quiet["cpu_busy_bps"] = json!(500);
    let mut machines = serde_json::Map::new();
    machines.insert(
        PEER.to_owned(),
        json!({"trend":[quiet.clone()],"scan_failed":false}),
    );
    for n in 1..=19 {
        machines.insert(
            format!("host-{n}.invalid"),
            json!({"trend":[sample(p.now - 300)],"scan_failed":false}),
        );
    }
    machines.insert(
        "future.invalid".to_owned(),
        json!({"trend":[sample(p.now + 3600)],"scan_failed":false}),
    );
    write(&path, json!({"machines":machines}).to_string());
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    let refresh = ["compute", "--host", PEER, "--refresh"];
    p.stub("ssh", &quiet);
    p.ok(&refresh);
    assert!(routing.is_file());
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"].as_object().unwrap().len(), 0);
    let history_len = fs::metadata(&path).unwrap().len();
    let routing_len = fs::metadata(&routing).unwrap().len();
    assert!(
        routing_len * 100 <= history_len,
        "routing cache {routing_len}, machine history {history_len}"
    );
    p.stub("ssh", &sample(p.now));
    p.ok(&refresh);
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"].as_object().unwrap().len(), 1);
    assert_eq!(cached["machines"][PEER]["cpu_busy_bps"], 10000);
}

#[test]
fn compute_cores_rejects_remote_and_fleet_scopes_before_changing_local_limit() {
    let p = Pool::new();
    let before = p.ok(&["compute"])["spool"]["cores_allowed"].clone();
    for args in [
        &["compute", "--cores", "1", "--host", PEER][..],
        &["compute", "--cores", "1", "--fleet"],
    ] {
        p.reject(args, "--cores only sets this computer");
    }
    p.reject(
        &["compute", "--cores", "1", "--host", "missing.invalid"],
        "enabled SSH alias",
    );
    assert_eq!(p.ok(&["compute"])["spool"]["cores_allowed"], before);
    assert_eq!(
        p.ok(&["compute", "--cores", "1"])["spool"]["cores_allowed"],
        1
    );
    assert_eq!(
        p.ok(&["compute", "--cores", "1", "--host", "local"])["spool"]["cores_allowed"],
        1
    );
}

#[cfg(unix)]
#[test]
fn unavailable_inventory_says_whether_local_python_or_peer_ssh_failed() {
    let p = Pool::new();
    for command in ["python3", "ssh"] {
        let bin = p.root().join("bin").join(command);
        write(
            &bin,
            "#!/bin/sh\nwhile IFS= read -r line; do :; done\nexit 1\n",
        );
        private(&bin, 0o700);
    }
    let local = p.ok(&["access", "--refresh"]);
    let error = local["machines"]["local"]["scan_error"].as_str().unwrap();
    assert!(error.contains("machine inventory unavailable"), "{error}");
    assert!(error.contains("failed on local"), "{error}");
    assert!(error.contains("--version"), "{error}");

    let peer = p.ok(&["access", "--host", PEER, "--refresh"]);
    let error = peer["machines"][PEER]["scan_error"].as_str().unwrap();
    assert!(error.contains("machine inventory unavailable"), "{error}");
    assert!(
        error.contains(&format!("SSH or python3 failed on {PEER}")),
        "{error}"
    );
    assert!(
        error.contains(&format!(
            "check ssh -oBatchMode=yes {PEER} python3 --version"
        )),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn machine_refresh_never_writes_to_a_symlinked_history_or_routing_cache() {
    let p = Pool::new();
    let target = p.root().join("outside.json");
    let history = json!({"machines":{"local":{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&target, history.to_string());
    let path = p.cache("compute", PEER);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    p.stub("ssh", &sample(p.now));
    let refresh = ["compute", "--host", PEER, "--refresh"];
    let report = p.ok(&refresh);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    let error = report["history_error"].as_str().unwrap();
    assert!(error.contains("invalid machine history"), "{error}");
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), history.to_string());
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    assert!(!routing.exists());
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &routing).unwrap();
    let report = p.ok(&refresh);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert!(report.get("history_error").is_none());
    assert!(path.is_file());
    assert!(
        fs::symlink_metadata(&routing)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), history.to_string());
}

#[cfg(unix)]
#[test]
fn inventory_refresh_never_writes_or_locks_a_symlinked_cache_file() {
    let p = Pool::new();
    let target = p.root().join("outside.json");
    write(&target, "keep");
    let path = p.cache("access", PEER);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    p.stub("ssh", &sign_ins(p.now));
    let refresh = ["access", "--host", PEER, "--refresh"];
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["fresh"], true);
    let error = peer["cache_error"].as_str().unwrap();
    assert!(error.contains("invalid inventory file"), "{error}");
    assert!(
        fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
    fs::remove_file(&path).unwrap();

    let lock_target = p.root().join("outside.lock");
    let lock = path.with_extension("lock");
    let _ = fs::remove_file(&lock);
    std::os::unix::fs::symlink(&lock_target, &lock).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert!(
        peer["cache_error"]
            .as_str()
            .unwrap()
            .contains("invalid inventory file")
    );
    assert!(!lock_target.exists());
    fs::remove_file(&lock).unwrap();

    let scan_lock = path.with_extension("scan.lock");
    let _ = fs::remove_file(&scan_lock);
    std::os::unix::fs::symlink(&lock_target, &scan_lock).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], true);
    assert!(
        peer["scan_error"]
            .as_str()
            .unwrap()
            .contains("invalid inventory file")
    );
    assert!(!lock_target.exists());
    fs::remove_file(&scan_lock).unwrap();

    let failed = path.with_extension("failed");
    let _ = fs::remove_file(&failed);
    std::os::unix::fs::symlink(&target, &failed).unwrap();
    let report = p.ok(&refresh);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], true);
    assert!(
        peer["scan_error"]
            .as_str()
            .unwrap()
            .contains("invalid inventory file")
    );
    assert!(
        fs::symlink_metadata(&failed)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
}

#[cfg(unix)]
#[test]
fn compute_rejects_duplicate_model_server_names() {
    let p = Pool::new();
    let mut row = sample(p.now);
    row["model_servers"] = json!([
        {"name": "Ollama", "memory_bytes": 4_u64 << 30, "cpu_ms": 100},
        {"name": "Ollama", "memory_bytes": 2_u64 << 30, "cpu_ms": 200}
    ]);
    p.stub("ssh", &row);
    let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], true);
    assert!(peer["sample"].is_null());
    assert!(
        peer["scan_error"]
            .as_str()
            .unwrap()
            .contains("invalid machine sample")
    );
    let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
    write(&p.cache("compute", "local"), history.to_string());
    p.reject(&["compute"], "invalid machine history");
    let mut distinct = sample(p.now);
    distinct["model_servers"] = json!([
        {"name": "Ollama", "memory_bytes": 4_u64 << 30, "cpu_ms": 100},
        {"name": "LM Studio", "memory_bytes": 2_u64 << 30, "cpu_ms": 200}
    ]);
    p.stub("ssh", &distinct);
    let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
    let peer = &report["machines"][PEER];
    assert_eq!(peer["scan_failed"], false);
    assert_eq!(peer["fresh"], true);
    assert_eq!(peer["sample"]["model_servers"].as_array().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn compute_rejects_out_of_order_machine_history_trends() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let reversed = json!({"machines":{
        (PEER):{"trend":[sample(p.now), sample(p.now - 60)],"scan_failed":false}
    }});
    write(&path, reversed.to_string());
    let offline = ["compute", "--host", PEER];
    p.reject(&offline, "invalid machine history");
    p.reject(&offline, "run compute --refresh");
    p.stub("ssh", &sample(p.now));
    let report = p.ok(&[&offline[..], &["--refresh"]].concat());
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert_eq!(p.ok(&offline)["machines"][PEER]["fresh"], true);
    let ordered = json!({"machines":{
        (PEER):{"trend":[sample(p.now - 60), sample(p.now)],"scan_failed":false}
    }});
    write(&path, ordered.to_string());
    let report = p.ok(&[&offline[..], &["--all"]].concat());
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert_eq!(
        report["machines"][PEER]["trend"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn compute_rejects_malformed_spool_versions() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    for bad in ["", ".", ".1", "1.", "1..2"] {
        let mut row = sample(p.now);
        row["spool"] = json!(bad);
        let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
        write(&path, history.to_string());
        p.reject(&["compute"], "invalid machine history");
    }
    let mut good = sample(p.now);
    good["spool"] = json!("1.2.3");
    let history = json!({"machines":{"local":{"trend":[good],"scan_failed":false}}});
    write(&path, history.to_string());
    let local = &p.ok(&["compute"])["machines"]["local"];
    assert_eq!(local["sample"]["spool"], "1.2.3");
}

#[test]
fn invalid_machine_history_path_names_the_path_type_and_fix() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    let name = format!("compute-{}.json", p.revision);
    fs::create_dir_all(&path).unwrap();
    p.reject(
        &["compute"],
        &format!("{name} is a directory, expected a regular file; remove or replace it"),
    );
    fs::remove_dir(&path).unwrap();
    #[cfg(unix)]
    {
        let target = p.root().join("outside.json");
        write(&target, "{}");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        p.reject(
            &["compute"],
            &format!("{name} is a symlink, expected a regular file; remove or replace it"),
        );
        fs::remove_file(&path).unwrap();
    }
    let dir = p.state().join("inventory");
    fs::remove_dir(&dir).unwrap();
    write(&dir, "not a directory");
    p.reject(
        &["compute"],
        "inventory is a regular file, expected a directory; remove or replace it",
    );
}

#[cfg(unix)]
#[test]
fn machine_history_never_follows_a_symlinked_state_directory() {
    let p = Pool::new();
    let outside = p.root().join("outside");
    let path = p.cache("compute", "local");
    let target = outside.join("inventory").join(path.file_name().unwrap());
    let history = json!({"machines":{"local":{"trend":[sample(p.now)],"scan_failed":false}}});
    write(&target, history.to_string());
    std::os::unix::fs::symlink(&outside, p.state()).unwrap();
    p.reject(
        &["compute"],
        ".spool is a symlink, expected a directory; remove or replace it",
    );
    p.stub("ssh", &sample(p.now));
    let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    let error = report["history_error"].as_str().unwrap();
    assert!(
        error.contains(".spool is a symlink, expected a directory"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), history.to_string());
    assert!(
        !outside
            .join("inventory")
            .join(format!("routing-{}.json", p.revision))
            .exists()
    );
    assert!(
        !outside
            .join("inventory")
            .join(format!("compute-{}.lock", p.revision))
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn compute_rejects_whitespace_only_machine_labels() {
    let p = Pool::new();
    let path = p.cache("compute", "local");
    for (field, value) in [
        ("model", json!("   ")),
        ("processor", json!("   ")),
        (
            "model_servers",
            json!([{"name": "   ", "memory_bytes": 0, "cpu_ms": 0}]),
        ),
    ] {
        let mut row = sample(p.now);
        row[field] = value;
        p.stub("ssh", &row);
        let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
        let peer = &report["machines"][PEER];
        assert_eq!(peer["scan_failed"], true);
        assert!(peer["sample"].is_null());
        assert!(
            peer["scan_error"]
                .as_str()
                .unwrap()
                .contains("invalid machine sample")
        );
        let history = json!({"machines":{"local":{"trend":[row],"scan_failed":false}}});
        write(&path, history.to_string());
        p.reject(&["compute"], "invalid machine history");
    }
    let mut good = sample(p.now);
    good["model"] = json!("MacBook Pro, M5 Max");
    good["processor"] = json!("Apple M5 Max");
    good["model_servers"] = json!([{"name": "LM Studio", "memory_bytes": 0, "cpu_ms": 0}]);
    let history = json!({"machines":{"local":{"trend":[good],"scan_failed":false}}});
    write(&path, history.to_string());
    let local = &p.ok(&["compute"])["machines"]["local"];
    assert_eq!(local["sample"]["model"], "MacBook Pro, M5 Max");
    assert_eq!(local["sample"]["processor"], "Apple M5 Max");
    assert_eq!(local["sample"]["model_servers"][0]["name"], "LM Studio");
}

#[test]
fn invalid_inventory_path_names_the_path_type_and_fix() {
    let p = Pool::new();
    let dir = p.state().join("inventory");
    write(&dir, "not a directory");
    let report = p.ok(&["access"]);
    let error = report["machines"]["local"]["scan_error"].as_str().unwrap();
    assert!(
        error.contains(
            "invalid inventory directory: inventory is a regular file, expected a directory; remove or replace it"
        ),
        "{error}"
    );
    fs::remove_file(&dir).unwrap();
    #[cfg(unix)]
    {
        let outside = p.root().join("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, &dir).unwrap();
        let report = p.ok(&["access"]);
        let error = report["machines"]["local"]["scan_error"].as_str().unwrap();
        assert!(
            error.contains(
                "invalid inventory directory: inventory is a symlink, expected a directory; remove or replace it"
            ),
            "{error}"
        );
        fs::remove_file(&dir).unwrap();

        p.stub("ssh", &sign_ins(p.now));
        let refresh = ["access", "--host", PEER, "--refresh"];
        let path = p.cache("access", PEER);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        fs::create_dir_all(&path).unwrap();
        let report = p.ok(&refresh);
        let error = report["machines"][PEER]["cache_error"].as_str().unwrap();
        assert!(
            error.contains(&format!(
                "invalid inventory file: {name} is a directory, expected a regular file; remove or replace it"
            )),
            "{error}"
        );
        fs::remove_dir(&path).unwrap();

        let scan_lock = path.with_extension("scan.lock");
        let lock_name = scan_lock
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let _ = fs::remove_file(&scan_lock);
        std::os::unix::fs::symlink(p.root().join("outside.lock"), &scan_lock).unwrap();
        let report = p.ok(&refresh);
        let error = report["machines"][PEER]["scan_error"].as_str().unwrap();
        assert!(
            error.contains(&format!(
                "invalid inventory file: {lock_name} is a symlink, expected a regular file; remove or replace it"
            )),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn routing_cache_keeps_only_routing_hints_for_crowded_machines() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let crowded = |ram: u64| {
        let mut row = sample(p.now);
        row["ram_available_bytes"] = json!(ram);
        row["model"] = json!("MacBook Pro, M5 Max");
        row["processor"] = json!("Apple M5 Max");
        row["model_servers"] = json!([
            {"name": "Ollama", "memory_bytes": 4_u64 << 30, "cpu_ms": 100},
            {"name": "LM Studio", "memory_bytes": 2_u64 << 30, "cpu_ms": 200}
        ]);
        row
    };
    let mut machines = serde_json::Map::new();
    machines.insert(
        PEER.to_owned(),
        json!({"trend": [crowded(256)], "scan_failed": false}),
    );
    for n in 1..=19 {
        machines.insert(
            format!("host-{n}.invalid"),
            json!({"trend": [crowded(256)], "scan_failed": false}),
        );
    }
    write(&path, json!({"machines": machines}).to_string());
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    let refresh = ["compute", "--host", PEER, "--refresh"];
    p.stub("ssh", &crowded(256));
    p.ok(&refresh);
    assert!(routing.is_file());
    let history_len = fs::metadata(&path).unwrap().len();
    let routing_len = fs::metadata(&routing).unwrap().len();
    assert!(
        routing_len * 10 <= history_len,
        "routing cache {routing_len}, machine history {history_len}"
    );
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"].as_object().unwrap().len(), 20);
    assert_eq!(cached["machines"][PEER]["observed_at"], p.now);
    assert_eq!(cached["machines"][PEER]["cpu_busy_bps"], 10000);
    assert!(cached["machines"][PEER].get("model_servers").is_none());
    let mut rewrites = 0;
    for step in 1..=10 {
        p.stub("ssh", &crowded(256 + step));
        let marked = fs::read_to_string(&routing).unwrap() + "\n\n\n";
        write(&routing, &marked);
        let report = p.ok(&refresh);
        assert_eq!(
            report["machines"][PEER]["sample"]["ram_available_bytes"],
            256 + step
        );
        if fs::read_to_string(&routing).unwrap() != marked {
            rewrites += 1;
        }
    }
    assert_eq!(rewrites, 0);
}

#[test]
fn invalid_machine_history_path_errors_omit_parent_directories() {
    let p = Pool::new();
    let home = p.root().file_name().unwrap().to_str().unwrap();
    let path = p.cache("compute", "local");
    let name = format!("compute-{}.json", p.revision);
    fs::create_dir_all(&path).unwrap();
    let out = p.command(&["compute"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&format!(
            "invalid machine history: {name} is a directory, expected a regular file; remove or replace it"
        )),
        "{stderr}"
    );
    assert!(!stderr.contains(home), "{stderr}");
    #[cfg(unix)]
    {
        p.stub("ssh", &sample(p.now));
        let report = p.ok(&["compute", "--host", PEER, "--refresh"]);
        let error = report["history_error"].as_str().unwrap();
        assert!(
            error.contains(&format!(
                "invalid machine history: {name} is a directory, expected a regular file; remove or replace it"
            )),
            "{error}"
        );
        assert!(!error.contains(home), "{error}");
    }
    let dir = p.state().join("inventory");
    fs::remove_dir_all(&dir).unwrap();
    write(&dir, "not a directory");
    let out = p.command(&["compute"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "invalid machine history: inventory is a regular file, expected a directory; remove or replace it"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains(home), "{stderr}");
}

#[cfg(unix)]
#[test]
fn routing_cache_reads_legacy_full_sample_entries() {
    let p = Pool::new();
    let path = p.cache("compute", PEER);
    let legacy = sample(p.now);
    let history = json!({"machines": {(PEER): {"trend": [legacy.clone()], "scan_failed": false}}});
    write(&path, history.to_string());
    let routing = p
        .state()
        .join("inventory")
        .join(format!("routing-{}.json", p.revision));
    let before = json!({"machines": {(PEER): legacy}}).to_string();
    write(&routing, &before);
    p.stub("ssh", &legacy);
    let refresh = ["compute", "--host", PEER, "--refresh"];
    let report = p.ok(&refresh);
    assert_eq!(report["machines"][PEER]["fresh"], true);
    assert_eq!(fs::read_to_string(&routing).unwrap(), before);
    let mut updated = sample(p.now);
    updated["cpu_busy_bps"] = json!(9500);
    p.stub("ssh", &updated);
    p.ok(&refresh);
    let cached: Value = serde_json::from_slice(&fs::read(&routing).unwrap()).unwrap();
    assert_eq!(cached["machines"][PEER]["observed_at"], p.now);
    assert_eq!(cached["machines"][PEER]["cpu_busy_bps"], 9500);
    assert!(cached["machines"][PEER].get("platform").is_none());
}

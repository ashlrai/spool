//! Spool keeps itself up to date: the real engine, the real installer and a
//! release that is made here. GitHub, `gh`, `open` and `ssh` are stand-ins that
//! are found first. No network, no account and no home folder of a person.
#![cfg(unix)]
mod support;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::OnceLock,
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

const OLD: &str = env!("CARGO_PKG_VERSION");

/// Python as the engine and an SSH computer find it. It takes install.py as they
/// send it, and answers for GitHub from a folder.
const PYTHON: &str = r#"
import hashlib, json, os, pathlib, sys, time
root, real, words = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3:]
if words[2:3] == ["-"]:
    source = sys.stdin.buffer.read()
elif words[2:3] == ["-c"] and "sys.stdin.buffer.read" in words[3]:
    source = sys.stdin.buffer.read(int(words[3].rpartition("read(")[2].partition(")")[0]))
    del words[3]
else:
    os.execv(real, [real, *words])
sys.argv = words[2:]
if b"\ndef downloaded(" in source:
    tools = vars(sys.modules.setdefault("tools", type(sys)("tools")))
    exec(compile(source, "upkeep.py", "exec"), tools)
    # The agents of whoever runs this test are none of its business.
    os.environ["PATH"] = str(root / "bin")
    tools.update(MAC_APPS=root / "Applications", BREW_ROOTS=(), release=None)
    with (root / "looks").open("a") as log:
        print(pathlib.Path(os.environ["HOME"]).name, *sys.argv[1:], file=log)
    tools["main"]()
    sys.exit()
if b"class Keeper" not in source:
    exec(compile(source, "sent", "exec"), {"__name__": "__main__"})
    sys.exit()
spool = {"__name__": "spool"}
exec(compile(source, "install.py", "exec"), spool)
(root / "asked").open("a").write(" ".join(sys.argv[1:3]) + "\n")
if os.environ["HOME"].endswith("there"):
    if (root / "old").exists():
        sys.version_info = (3, 8, 20)
    if (root / "full").exists():
        spool["shutil"].disk_usage = lambda folder: type("Disk", (), {"free": 0})
while (root / "hold").exists():
    time.sleep(0.02)
sent, swap = spool["fetch"], spool["mac_replace"]

def github(url, limit, file=None):
    if spool["PARCEL"]:
        return sent(url, limit, file)
    if (root / "offline").exists():
        raise spool["Stop"]("network_error")
    with (root / "github").open("a") as log:
        print(url, file=log)
    path = url.partition("/repos/" + spool["REPO"])[2]
    if file:
        tag, name = url.split("/")[-2:]
        kind = {"spool": "cli", "Spool": "desktop"}[name[:5]] if "intoto" not in name else "proof"
        return file.write((root / "releases" / tag / kind).read_bytes())
    if "/releases" not in path and "/git/" not in path:
        return {"id": spool["REPO_ID"], "full_name": spool["REPO"], "private": False, "default_branch": "main"}
    tag = path.rpartition("/")[2]
    if tag == "latest":
        tag = max((f.name for f in (root / "releases").iterdir()), key=spool["tag_version"])
    if "/git/" in path:
        return {"ref": "refs/tags/" + tag, "object": {"type": "commit", "sha": hashlib.sha1(tag.encode()).hexdigest()}}
    files = root / "releases" / tag
    if not files.exists():
        return None
    assets, target = [], spool["host"]()
    for kind in ("cli", "desktop"):
        names = zip(spool["names"](kind, target, tag), (kind, "proof"))
        assets += [(n, files / f) for n, f in names if (files / f).exists() and n not in dict(assets)]
    return {"draft": False, "prerelease": False, "published_at": "now", "tag_name": tag, "body": "- Something new",
            "assets": [{"name": n, "state": "uploaded", "size": f.stat().st_size,
                        "digest": "sha256:" + hashlib.sha256(f.read_bytes()).hexdigest()} for n, f in assets]}

def replace(*args):
    if (root / "stuck").exists():
        raise spool["Stop"]("swap_failed")
    return swap(*args)

spool.update(fetch=github, mac_replace=replace, APPLICATIONS=root / "Applications")
# This engine is not optimized, so it is larger than a release may be.
spool["MIB"] *= 4
spool["Keeper"].BRIEF = 1
report = spool["main"]()
print(json.dumps(report))
sys.exit(2 if report["status"] == "error" else 0)
"#;

/// GitHub's command line, which says yes to every file of a release. Without a
/// network it cannot say anything, and ends as it does for a wrong proof.
const GH: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo "gh version 2.88.1 (2026-03-12)"; exit; }
[ -e ROOT/cut ] && { echo "Failed to verify the TUF repository: no such host" >&2; exit 1; }
[ "$2" = trusted-root ] && { echo '{"mediaType":"a root"}'; exit; }
[ -e ROOT/forged ] && exit 1
sum=$(shasum -a 256 "$3" 2>/dev/null || sha256sum "$3")
cat <<END
[{"verificationResult":{"statement":{"predicateType":"https://slsa.dev/provenance/v1",
"subject":[{"name":"$(basename "$3")","digest":{"sha256":"${sum%% *}"}}]}}}]
END
"#;

/// The list of processes without those of whoever runs this test.
const PS: &str = r#"#!/bin/sh
cat ROOT/processes 2>/dev/null
exit 0
"#;

const SSH: &str = r#"#!/bin/sh
for last; do :; done
echo call >> ROOT/calls
[ -e ROOT/away ] && exit 255
HOME=ROOT/there exec /bin/sh -c "$last"
"#;

/// Opens nothing. A page that stands where it was takes the note away.
const OPEN: &str = r#"#!/bin/sh
echo "$@" >> ROOT/opened
ROOT/home/Applications/Spool.app/Contents/MacOS/spool --version >> ROOT/opened
[ -e ROOT/broken ] || rm -f ROOT/saved.json
[ -e ROOT/empty ] || exit 0
exec > /dev/null 2>&1
sleep 60 | ROOT/home/Applications/Spool.app/Contents/MacOS/spool-desktop &
echo $! > ROOT/empty
"#;

const WORKER: &str = r#"
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
asked = json.load(sys.stdin)
(root / "started").touch()
deadline = time.monotonic() + 60
while not (root / "release").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
if (root / "twice").exists():
    again = "wrong" in asked["feedback"]
    if again:
        (root / "again").touch()
    while again and not (root / "release-again").exists() and time.monotonic() < deadline:
        time.sleep(0.02)
    print(json.dumps(dict(brief="done", edits={"code":"fixed\n" if again else "wrong\n"})))
    sys.exit(0)
print(json.dumps(dict(brief="done", edits={"code":"fixed\n"})))
"#;

/// The next version that is as long as this one, so that it fits into its place.
fn newer() -> String {
    let mut parts: Vec<u32> = OLD.split('.').map(|part| part.parse().unwrap()).collect();
    let grows = |part: &u32| part.to_string().len() == (part + 1).to_string().len();
    *parts.iter_mut().rfind(|part| grows(part)).unwrap() += 1;
    parts
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

fn sign(path: &Path) {
    if cfg!(target_os = "macos") {
        let mut sign = Command::new("/usr/bin/codesign");
        let done = sign.args(["--force", "--sign", "-"]).arg(path).output();
        assert!(done.unwrap().status.success());
    }
}

#[cfg(target_os = "linux")]
fn release_engine() -> &'static Path {
    static ENGINE: OnceLock<PathBuf> = OnceLock::new();
    ENGINE.get_or_init(|| {
        // A development build can be larger than the installer's CLI asset limit.
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("release-engine");
        let stripped = Command::new("strip")
            .arg("-o")
            .arg(&path)
            .arg(env!("CARGO_BIN_EXE_spool"))
            .output()
            .unwrap();
        assert!(
            stripped.status.success(),
            "{}",
            String::from_utf8_lossy(&stripped.stderr)
        );
        path
    })
}

#[cfg(not(target_os = "linux"))]
fn release_engine() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_spool"))
}

/// This engine as the next release would have it.
fn next_engine() -> &'static Path {
    static ENGINE: OnceLock<PathBuf> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut data = fs::read(release_engine()).unwrap();
        let (old, new) = (OLD.as_bytes(), newer());
        for at in 0..data.len() - old.len() {
            if &data[at..at + old.len()] == old {
                data[at..at + old.len()].copy_from_slice(new.as_bytes());
            }
        }
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("next-engine");
        fs::write(&path, data).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        sign(&path);
        path
    })
}

struct Computer(tempfile::TempDir);

#[cfg(target_os = "macos")]
impl Drop for Computer {
    fn drop(&mut self) {
        // macOS looks through a new app while that starts. If the app goes away
        // meanwhile, the service that looks can crash, and if that happens often, no
        // program starts any more. These apps are too large to leave them here.
        if self.app().exists() {
            sleep(Duration::from_secs(3));
        }
    }
}

impl Computer {
    fn new() -> Self {
        let computer = Self(tempfile::tempdir().unwrap());
        for folder in ["bin", "home", "there/.local/bin", "Applications"] {
            fs::create_dir_all(computer.path(folder)).unwrap();
        }
        let root = computer.path("");
        let root = root.to_str().unwrap().trim_end_matches('/');
        let real = Command::new("python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let real = real.trim();
        fs::write(computer.path("python.py"), PYTHON).unwrap();
        let python =
            format!("#!/bin/sh\nexec {real} -I -S -X utf8 {root}/python.py {root} {real} \"$@\"\n");
        for (name, text) in [
            ("bin/python3", &*python),
            ("there/.local/bin/python3", &*python),
            ("bin/gh", GH),
            ("bin/ps", PS),
            ("there/.local/bin/ps", PS),
            ("bin/ssh", SSH),
            ("bin/open", OPEN),
        ] {
            let path = computer.path(name);
            fs::write(&path, text.replace("ROOT", root)).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        computer.publish(OLD, release_engine());
        computer
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    fn publish(&self, version: &str, engine: &Path) {
        let folder = self.path("releases").join(format!("v{version}"));
        fs::create_dir_all(&folder).unwrap();
        fs::copy(engine, folder.join("cli")).unwrap();
        fs::write(folder.join("proof"), format!("proof of {version}")).unwrap();
    }

    fn release(&self) {
        self.publish(&newer(), next_engine());
    }

    /// What the one-line installer leaves behind.
    fn tool(&self, home: &str) -> PathBuf {
        let path = self.path(home).join(".local/bin/spool");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Another test that starts a program meanwhile would inherit a copy that this
        // process still writes, and Linux starts no program that is open for writing.
        let mut copy = Command::new("cp");
        assert!(
            copy.arg(release_engine())
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        path
    }

    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        let path = std::env::var("PATH").unwrap();
        command
            .current_dir(self.path(""))
            .env("HOME", self.path("home"))
            .env("PATH", format!("{}:{path}", self.path("bin").display()))
            // How long the new app may take until it stands where it was, and a
            // shift until its first pause.
            .env("SPOOL_TEST_UPDATES", "2")
            .env_remove("DISABLE_UPDATES")
            .env_remove("XDG_CONFIG_HOME")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, program: &Path, args: &[&str]) -> Output {
        self.command(program, args).output().unwrap()
    }

    fn json(&self, program: &Path, args: &[&str]) -> Value {
        let out = self.run(program, args);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} {said}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn update(&self, program: &Path) -> Value {
        self.json(program, &["upkeep", "self", "update"])["spool"].clone()
    }

    fn record(&self) -> PathBuf {
        self.path("home/.local/share/spool/updates/auto.json")
    }

    /// As if six hours had passed.
    fn later(&self) {
        let mut record: Value = serde_json::from_slice(&fs::read(self.record()).unwrap()).unwrap();
        record["next_at"] = json!(0);
        fs::write(self.record(), record.to_string()).unwrap();
        let _ = fs::remove_file(self.record().with_file_name("begun"));
    }

    fn factory(&self, host: Option<&str>) {
        fs::write(self.path("worker.py"), WORKER).unwrap();
        fs::write(self.path("code"), "broken\n").unwrap();
        let mut worker = json!({"group":"shared","units":1,"context_bytes":8192,"probe":true,
            "command":["python3","-I","-S",self.path("worker.py"),self.path("")]});
        if let Some(host) = host {
            worker["host"] = json!(host);
            worker["command"] = json!(["python3", "-I", "-S", "spool-home/worker.py", "ollama"]);
        }
        let pool = json!({"version":1,"default":"solo","resources":{"solo":worker},
            "groups":{"shared":{"billing":"local","slots":1,"limit":30}},
            "actions":{"solo":{"writer":"solo"}}});
        fs::write(self.path("pool.json"), pool.to_string()).unwrap();
        let mission = json!({"version":1,"family":"repair","goal":"fix","root":".","files":["code"],
            "writable":["code"],"verify":["grep","-qx","fixed","code"],"budget":2,"timeout_ms":60000});
        fs::write(self.path("m.json"), mission.to_string()).unwrap();
        fs::create_dir_all(self.path(".spool")).unwrap();
        // Only one test is about the agents' own programs.
        fs::write(self.looked(), "").unwrap();
    }

    fn looked(&self) -> PathBuf {
        self.path(".spool/software-looked")
    }
}

/// An app as small as one can be: the engine beside a program that runs until its
/// input ends.
#[cfg(target_os = "macos")]
impl Computer {
    fn app(&self) -> PathBuf {
        self.path("home/Applications/Spool.app")
    }

    fn publish_app(&self, version: &str, engine: &Path) {
        static SHELL: OnceLock<PathBuf> = OnceLock::new();
        let shell = SHELL.get_or_init(|| {
            let shell = Path::new(env!("CARGO_TARGET_TMPDIR")).join("shell");
            let code = shell.with_extension("c");
            fs::write(
                &code,
                "#include <stdio.h>\nint main(void) { while (getchar() != EOF); }\n",
            )
            .unwrap();
            let mut build = Command::new("cc");
            assert!(
                build
                    .arg("-o")
                    .arg(&shell)
                    .arg(code)
                    .status()
                    .unwrap()
                    .success()
            );
            shell
        });
        let app = self.path("made").join(version).join("Spool.app");
        let programs = app.join("Contents/MacOS");
        fs::create_dir_all(&programs).unwrap();
        fs::copy(engine, programs.join("spool")).unwrap();
        fs::copy(shell, programs.join("spool-desktop")).unwrap();
        let entries: String = [
            ("CFBundleIdentifier", "ai.ashlr.spool"),
            ("CFBundleExecutable", "spool-desktop"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", version),
        ]
        .iter()
        .map(|(key, value)| format!("<key>{key}</key><string>{value}</string>"))
        .collect();
        let list = format!("<plist version=\"1.0\"><dict>{entries}</dict></plist>");
        fs::write(app.join("Contents/Info.plist"), list).unwrap();
        sign(&programs.join("spool-desktop"));
        sign(&app);
        let mut pack = Command::new("/usr/bin/ditto");
        pack.args(["-c", "-k", "--keepParent"]).arg(&app);
        let file = self.path("releases").join(format!("v{version}/desktop"));
        assert!(pack.arg(file).status().unwrap().success());
    }

    /// The app of this version, open, and the next one released.
    fn open_app(&self) -> Ended {
        self.publish_app(OLD, Path::new(env!("CARGO_BIN_EXE_spool")));
        let mut unpack = Command::new("/usr/bin/ditto");
        unpack
            .args(["-x", "-k"])
            .arg(self.path("releases").join(format!("v{OLD}/desktop")));
        assert!(
            unpack
                .arg(self.path("home/Applications"))
                .status()
                .unwrap()
                .success()
        );
        self.release();
        self.publish_app(&newer(), next_engine());
        self.start_app()
    }

    fn start_app(&self) -> Ended {
        let mut app = Command::new(self.app().join("Contents/MacOS/spool-desktop"));
        Ended(app.stdin(Stdio::piped()).spawn().unwrap())
    }

    fn engine(&self) -> PathBuf {
        self.app().join("Contents/MacOS/spool")
    }

    /// The app writes down where it stands, hands over and ends.
    fn restart(&self, app: Ended) -> Vec<String> {
        fs::write(self.path("saved.json"), "{}").unwrap();
        let _ = fs::remove_file(self.path("opened"));
        let bundle = self.app();
        let saved = self.path("saved.json");
        let words = [
            "upkeep",
            "finish-desktop",
            "--reopen",
            bundle.to_str().unwrap(),
        ];
        let words = [&words[..], &["--saved", saved.to_str().unwrap()]].concat();
        let mut helper = Ended(self.command(&self.engine(), &words).spawn().unwrap());
        wait("the helper", || self.path("asked").exists());
        assert_eq!(version(&self.engine()), OLD);
        assert!(!self.path("opened").exists());
        drop(app);
        assert!(helper.0.wait().unwrap().success());
        let opened = fs::read_to_string(self.path("opened")).unwrap();
        let mut lines = opened.lines();
        let mut versions = vec![];
        while let (Some(how), Some(version)) = (lines.next(), lines.next()) {
            assert_eq!(how, format!("-g {}", bundle.display()));
            versions.push(version.trim_start_matches("spool ").to_owned());
        }
        versions
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_app_is_exchanged_once_it_has_ended_and_opens_again_behind_the_others() {
    let computer = Computer::new();
    let app = computer.open_app();
    computer.factory(None);
    // No certificate signed these two, so macOS takes the new one for a stranger
    // and asks a person. Nothing happens until there is one.
    let engine = computer.engine();
    let look = ["upkeep", "self", "update", "--unasked"];
    let said = &computer.json(&engine, &look)["spool"];
    assert!(said["ready"].is_null() && said["asks"] == true, "{said}");
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("macOS asks once more"), "{answer}");
    let inbox = ["--pool", "pool.json", "inbox"];
    let id = format!("install-{}", newer());
    assert_eq!(computer.json(&engine, &inbox)["entries"][0]["id"], id);
    computer.json(&engine, &[&inbox[..], &["answer", &id, "install"]].concat());
    let left = &computer.json(&engine, &inbox)["entries"];
    assert_eq!(left, &json!([]));
    let said = &computer.json(&engine, &["upkeep", "status"])["spool"];
    assert!(said["agreed"] == true && said["asks"] == false, "{said}");

    let tool = computer.tool("home");
    let said = computer.update(&engine);
    assert_eq!(said["ready"], json!(newer()), "{said}");
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("once nobody uses the old one"), "{answer}");
    // Agents at work hold it up too, and one of both is enough to say.
    let shift = ["--pool", "pool.json", "queue", "work"];
    computer.json(&computer.engine(), &shift);
    let lease = fs::File::create(computer.path(".spool/software.lock")).unwrap();
    lease.lock().unwrap();
    let said = &computer.json(&computer.engine(), &["upkeep", "status"])["spool"];
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("once the agents make a pause"), "{answer}");
    assert_eq!(said["works"], true);
    drop(lease);
    let _ = fs::remove_file(computer.path("asked"));
    assert_eq!(computer.restart(app), [newer()]);
    // The command line reads the same files, so it came with the app.
    assert_eq!(version(&tool), newer());
    assert!(!computer.path("saved.json").exists());
    let said = &computer.json(&computer.engine(), &["upkeep", "status"])["spool"];
    assert_eq!(said["updated"]["from"], OLD, "{said}");
    assert!(said["ready"].is_null() && said["failed"].is_null());
}

#[cfg(target_os = "macos")]
#[test]
fn an_exchange_that_fails_opens_the_old_app_and_is_not_tried_for_ever() {
    let computer = Computer::new();
    let mut app = computer.open_app();
    fs::write(computer.path("stuck"), "").unwrap();
    let said = || computer.json(&computer.engine(), &["upkeep", "status"])["spool"].clone();
    computer.update(&computer.engine());
    for failed in [false, true] {
        assert_eq!(said()["ready"], json!(newer()));
        let _ = fs::remove_file(computer.path("asked"));
        assert_eq!(computer.restart(app), [OLD]);
        app = computer.start_app();
        let answer = said()["answer"].as_str().unwrap().to_owned();
        assert!(answer.contains("could not take its place"), "{answer}");
        assert_eq!(said()["failed"].is_string(), failed, "{}", said());
        computer.later();
        computer.json(&computer.engine(), &["upkeep", "keep"]);
    }
    assert!(said()["ready"].is_null(), "it would end the app for ever");
    // A click tries again.
    fs::remove_file(computer.path("stuck")).unwrap();
    assert_eq!(computer.update(&computer.engine())["ready"], json!(newer()));
    let _ = fs::remove_file(computer.path("asked"));
    assert_eq!(computer.restart(app), [newer()]);
}

#[cfg(target_os = "macos")]
#[test]
fn an_app_that_does_not_open_gives_way_to_the_one_before() {
    let computer = Computer::new();
    let app = computer.open_app();
    computer.update(&computer.engine());
    fs::write(computer.path("broken"), "").unwrap();
    let _ = fs::remove_file(computer.path("asked"));
    assert_eq!(computer.restart(app), [newer(), OLD.into()]);
    let _app = computer.start_app();
    computer.later();
    computer.json(&computer.engine(), &["upkeep", "keep"]);
    let said = &computer.json(&computer.engine(), &["upkeep", "status"])["spool"];
    let failed = said["failed"].as_str().unwrap();
    assert!(failed.contains("did not open"), "{failed}");
    assert!(said["ready"].is_null());
}

#[cfg(target_os = "macos")]
#[test]
fn a_new_app_whose_window_stays_empty_gives_way_once_somebody_closes_it() {
    let computer = Computer::new();
    let app = computer.open_app();
    computer.update(&computer.engine());
    for name in ["broken", "empty"] {
        fs::write(computer.path(name), "").unwrap();
    }
    let _ = fs::remove_file(computer.path("asked"));
    // It runs and may only take its time, so nobody takes it away.
    assert_eq!(computer.restart(app), [newer()]);
    assert_eq!(version(&computer.engine()), newer());
    let number = fs::read_to_string(computer.path("empty")).unwrap();
    fs::remove_file(computer.path("empty")).unwrap();

    let (app, saved) = (computer.app(), computer.path("saved.json"));
    let words = ["upkeep", "finish-desktop", "--failed", "--reopen"];
    let words = [&words[..], &[app.to_str().unwrap()]].concat();
    let words = [&words[..], &["--saved", saved.to_str().unwrap()]].concat();
    let mut helper = Ended(
        computer
            .command(&computer.engine(), &words)
            .spawn()
            .unwrap(),
    );
    let tries = || fs::read_to_string(computer.path("asked")).unwrap();
    let before = tries().matches("rollback").count();
    wait("a try", || tries().matches("rollback").count() > before);
    let mut close = Command::new("kill");
    assert!(close.arg(number.trim()).status().unwrap().success());
    assert!(helper.0.wait().unwrap().success());
    assert_eq!(version(&computer.engine()), OLD);
    let opened = fs::read_to_string(computer.path("opened")).unwrap();
    assert!(opened.ends_with(&format!("spool {OLD}\n")), "{opened}");
}

fn version(program: &Path) -> String {
    let out = Command::new(program).arg("--version").output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    said.trim().trim_start_matches("spool ").into()
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        sleep(Duration::from_millis(20));
    }
}

struct Ended(Child);
impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn any_command_brings_the_next_release_and_nobody_waits_for_it() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    // Whoever just installed it has the newest one.
    let quick = ["schema", "pool"];
    computer.json(&tool, &quick);
    assert!(computer.record().exists() && !computer.path("asked").exists());

    computer.release();
    computer.later();
    fs::write(computer.path("hold"), "").unwrap();
    computer.json(&tool, &quick);
    computer.json(&tool, &quick);
    wait("a pass", || computer.path("asked").exists());
    assert_eq!(version(&tool), OLD);
    fs::remove_file(computer.path("hold")).unwrap();
    wait("the exchange", || version(&tool) == newer());
    let status = || computer.json(&tool, &["upkeep", "status"])["spool"].clone();
    wait("its record", || status()["updated"]["to"] == json!(newer()));
    assert_eq!(status()["notes"], json!(["Something new"]));
    assert_eq!(
        fs::read_to_string(computer.path("asked")).unwrap(),
        "keep --when\n",
        "two commands start one pass"
    );
    assert_eq!(fs::read_dir(tool.parent().unwrap()).unwrap().count(), 1);
    // At its end, a pass writes when it is time for the next one, six hours on.
    wait("the end of the pass", || {
        let record = fs::read(computer.record()).unwrap();
        let record: Value = serde_json::from_slice(&record).unwrap();
        let hour = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs() + 3600;
        record["next_at"].as_u64() > Some(hour)
    });

    // Somebody may never run anything but this.
    computer.later();
    fs::remove_file(computer.path("asked")).unwrap();
    status();
    wait("the next pass", || computer.path("asked").exists());
}

#[test]
fn a_pool_from_a_newer_spool_says_so_and_does_not_hold_the_update_up() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    let path = computer.path("pool.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["from_later"] = json!({});
    fs::write(&path, pool.to_string()).unwrap();
    computer.release();
    let said = computer.run(&tool, &["--pool", "pool.json", "status"]);
    let said = String::from_utf8(said.stderr).unwrap();
    let why = format!("Spool {OLD} does not know `from_later` in line 1.");
    assert!(said.contains(&why), "{said}");
    assert!(said.contains("with `spool upkeep self update`"), "{said}");
    computer.json(&tool, &["--pool", "pool.json", "upkeep", "self", "update"]);
    assert_eq!(version(&tool), newer());
}

#[test]
fn whoever_turns_it_off_is_left_alone_for_good() {
    for by_variable in [true, false] {
        let computer = Computer::new();
        let tool = computer.tool("home");
        computer.release();
        if by_variable {
            let mut any = computer.command(&tool, &["schema", "pool"]);
            assert!(any.env("DISABLE_UPDATES", "1").status().unwrap().success());
        } else {
            let off = computer.json(&tool, &["upkeep", "self", "off"]);
            assert_eq!(off["status"], "off");
        }
        for args in [
            &["schema", "pool"][..],
            &["upkeep", "keep"],
            &["upkeep", "self", "update"],
        ] {
            computer.run(&tool, args);
        }
        assert_eq!(version(&tool), OLD);
        assert!(!computer.path("asked").exists());
        let status = computer.json(&tool, &["upkeep", "status"]);
        assert_eq!(status["spool"]["on"], false, "{status}");
        let answer = status["spool"]["answer"].as_str().unwrap();
        let why = if by_variable {
            "DISABLE_UPDATES=1"
        } else {
            "You turned"
        };
        assert!(answer.contains(why), "{answer}");
        assert_eq!(
            computer.json(&tool, &["upkeep", "self", "on"])["status"],
            "on"
        );
        assert_eq!(computer.update(&tool)["updated"]["to"], json!(newer()));
        assert_eq!(version(&tool), newer());
    }
}

#[test]
fn a_build_of_ones_own_and_a_forged_release_change_nothing() {
    let computer = Computer::new();
    computer.release();
    // The checkout itself, and a release whose proof does not hold.
    let own = Path::new(env!("CARGO_BIN_EXE_spool"));
    let without = Command::new(own)
        .env("HOME", computer.path("home"))
        .env_remove("SPOOL_TEST_UPDATES")
        .args(["upkeep", "self", "update"])
        .output()
        .unwrap();
    let said: Value = serde_json::from_slice(&without.stdout).unwrap();
    assert_eq!(said["spool"]["on"], Value::Null, "{said}");
    assert!(!computer.record().exists());

    let tool = computer.tool("home");
    fs::write(computer.path("forged"), "").unwrap();
    let said = computer.update(&tool);
    assert_eq!(version(&tool), OLD, "{said}");
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("does not carry the proof"), "{answer}");
    // Nobody could say. That is no reason to take it, and none to call it forged.
    fs::rename(computer.path("forged"), computer.path("cut")).unwrap();
    let said = computer.update(&tool);
    assert_eq!(version(&tool), OLD, "{said}");
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("proof cannot be checked"), "{answer}");
}

#[test]
fn an_updater_that_cannot_run_says_why_and_is_not_tried_with_every_command() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.release();
    let python = computer.path("bin/python3");
    let works = fs::read(&python).unwrap();
    fs::write(&python, "#!/bin/sh\necho run >> starts\nexit 1\n").unwrap();
    // The very first command, so nothing is there to write it into.
    let first = computer.run(&tool, &["upkeep", "self", "update"]);
    assert!(!first.status.success());
    let said = computer.json(&tool, &["upkeep", "status"])["spool"].clone();
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("Python 3.9"), "{answer}");
    let record: Value = serde_json::from_slice(&fs::read(computer.record()).unwrap()).unwrap();
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let next = record["next_at"].as_u64().unwrap();
    assert!((now + 600..now + 1200).contains(&next), "{record}");

    // Whoever looks closer sees what happened and what to do.
    let look = [
        "--pool",
        "pool.json",
        "upkeep",
        "check",
        "--tool",
        "codex",
        "--spool",
    ];
    let releases = computer.json(&tool, &look)["releases"].clone();
    for kind in ["cli", "desktop"] {
        let half = &releases[kind];
        assert_eq!(half["reason"], "installer_unavailable", "{releases}");
        assert_eq!(half["detail"], "invalid release response", "{releases}");
        let next = half["next"].as_str().unwrap();
        assert!(next.contains(&format!("spool upkeep self status --kind {kind}")));
    }
    fs::write(&python, works).unwrap();
    assert_eq!(computer.update(&tool)["updated"]["to"], json!(newer()));
}

#[test]
fn a_look_that_failed_is_no_success_and_says_when_the_next_one_is() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.release();
    fs::write(computer.path("offline"), "").unwrap();
    let out = computer.run(&tool, &["upkeep", "self", "update"]);
    assert_eq!(out.status.code(), Some(2));
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(said["reason"], "GitHub cannot be reached", "{said}");
    let answer = said["spool"]["answer"].as_str().unwrap();
    assert!(answer.contains("It looks again in 1"), "{answer}");
    fs::remove_file(computer.path("offline")).unwrap();
    assert_eq!(computer.update(&tool)["updated"]["to"], json!(newer()));
}

#[test]
fn a_link_that_stops_the_update_is_named_and_not_looked_at_every_quarter_of_an_hour() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.release();
    let long = || {
        let record: Value = serde_json::from_slice(&fs::read(computer.record()).unwrap()).unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        assert!(
            record["next_at"].as_u64().unwrap() > now + 5 * 3600,
            "{record}"
        );
    };
    for (path, says) in [
        (
            ".local/share",
            "~/.local/share is a link, and Spool updates itself only",
        ),
        (
            ".config/spool",
            "~/.config/spool is a link, so Spool cannot see",
        ),
    ] {
        let (path, disk) = (computer.path("home").join(path), computer.path("disk"));
        fs::create_dir_all(&disk).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&disk, &path).unwrap();
        computer.run(&tool, &["upkeep", "self", "update"]);
        let said = computer.json(&tool, &["upkeep", "status"])["spool"].take();
        assert!(said["answer"].as_str().unwrap().contains(says), "{said}");
        long();
        assert_eq!(version(&tool), OLD);
        fs::remove_file(&path).unwrap();
        fs::remove_dir_all(&disk).unwrap();
    }
    assert_eq!(computer.update(&tool)["updated"]["to"], json!(newer()));
}

#[test]
fn a_factory_that_nobody_can_open_is_named() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.json(&tool, &["--pool", "pool.json", "queue", "work"]);
    computer.release();
    let state = computer.path(".spool");
    let allow = |mode| fs::set_permissions(&state, fs::Permissions::from_mode(mode)).unwrap();
    let ask = |args: &[&str]| {
        let mut command = computer.command(&tool, args);
        support::like_anyone(&mut command);
        let out = command.current_dir(computer.path("home")).output().unwrap();
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        said["spool"]["answer"].as_str().unwrap().to_owned()
    };
    allow(0);
    for args in [&["upkeep", "self", "update"][..], &["upkeep", "status"]] {
        let said = ask(args);
        let says = format!("{} cannot be opened", state.display());
        assert!(said.contains(&says), "{said}");
    }
    assert_eq!(version(&tool), OLD);
    allow(0o700);
    ask(&["upkeep", "self", "update"]);
    assert_eq!(version(&tool), newer());
}

#[test]
fn what_sudo_left_to_root_is_named() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.update(&tool);
    let folder = computer.record().parent().unwrap().to_owned();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0);
    // Root may still read it.
    if fs::read(computer.record()).is_err() {
        let says = "~/.local/share/spool belongs to somebody else";
        let said = computer.json(&tool, &["upkeep", "status"])["spool"].take();
        assert!(said["answer"].as_str().unwrap().contains(says), "{said}");
        for word in ["update", "off"] {
            let out = computer.run(&tool, &["upkeep", "self", word]);
            assert_eq!(out.status.code(), Some(2));
            let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
            assert!(said.contains(says), "{word}: {said}");
        }
    }
    allow(0o700);
}

#[test]
fn a_rollback_stays_until_the_next_version() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.release();
    computer.update(&tool);
    let back = computer.json(
        &tool,
        &["--pool", "pool.json", "upkeep", "self", "rollback"],
    );
    assert_eq!(back["status"], "rolled_back", "{back}");
    assert_eq!(version(&tool), OLD);
    computer.later();
    // The service asks like this between two rounds.
    let args = ["--pool", "pool.json", "upkeep", "maintain", "--if-due"];
    let kept = computer.json(&tool, &args);
    assert_eq!(kept["status"], "disabled");
    assert_eq!(kept["spool"]["status"], "complete", "{kept}");
    assert_eq!(version(&tool), OLD);
    // The button Check for updates does this.
    computer.json(&tool, &["upkeep", "self", "update", "--unasked"]);
    assert_eq!(version(&tool), OLD);
    let status = computer.json(&tool, &["--pool", "pool.json", "upkeep", "status"]);
    let answer = status["spool"]["answer"].as_str().unwrap();
    assert!(answer.contains("You went back"), "{answer}");
}

#[test]
fn going_back_while_agents_work_says_what_to_end_first() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.json(&tool, &["--pool", "pool.json", "queue", "work"]);
    computer.release();
    computer.update(&tool);
    let shift = fs::File::open(computer.path(".spool/queue/worker.lock")).unwrap();
    shift.lock().unwrap();
    let back = ["--pool", "pool.json", "upkeep", "self", "rollback"];
    let out = computer.run(&tool, &back);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said: Value = serde_json::from_slice(&out.stdout).unwrap();
    let why = said["why"].as_str().unwrap();
    assert!(
        why.contains("end that first with spool queue stop"),
        "{said}"
    );
    assert_eq!(version(&tool), newer());
    drop(shift);
    assert_eq!(computer.json(&tool, &back)["status"], "rolled_back");
    assert_eq!(version(&tool), OLD);
}

#[test]
fn the_line_for_the_app_on_linux_can_be_pasted_whatever_the_folder_is_called() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    let at = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let record = json!({"version":1,"checked_at":at,"next_at":at + 3600,"latest":newer(),
        "places":{tool.to_str().unwrap():{"kind":"desktop","version":OLD,"state":"manual",
            "reason":"package","to":newer(),"package":"/home/my files/Spool.deb"}}});
    fs::create_dir_all(computer.record().parent().unwrap()).unwrap();
    fs::write(computer.record(), record.to_string()).unwrap();
    let said = computer.json(&tool, &["upkeep", "status"])["spool"].take();
    let answer = said["answer"].as_str().unwrap();
    assert!(
        answer.contains("sudo apt install '/home/my files/Spool.deb'"),
        "{said}"
    );
}

#[test]
fn the_status_takes_what_a_person_did_since_the_last_look_for_done() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    let gone = computer.path("prefix/Cellar/spool/1/bin/spool");
    let waits = |reason: &str| json!({"kind":"cli","version":OLD,"state":"manual","reason":reason,"to":newer()});
    let at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let at = at.unwrap().as_secs();
    let record = json!({"version":1,"checked_at":at,"next_at":at + 3600,
        "places":{gone.to_str().unwrap():waits("homebrew"),
            tool.to_str().unwrap():waits("not_writable")}});
    fs::create_dir_all(computer.record().parent().unwrap()).unwrap();
    fs::write(computer.record(), record.to_string()).unwrap();
    let status =
        || computer.json(&tool, &["--pool", "pool.json", "upkeep", "status"])["spool"].take();
    let said = status();
    let answer = said["answer"].as_str().unwrap();
    // Homebrew deleted that one when it brought the next.
    assert!(!answer.contains("brew"), "{said}");
    assert!(
        answer.contains(&format!("needs you for {}", newer())),
        "{said}"
    );

    fs::remove_file(&tool).unwrap();
    // As for the first one, no other test may inherit a file that is still written.
    let copied = Command::new("cp").arg(next_engine()).arg(&tool).status();
    assert!(copied.unwrap().success());
    let said = status();
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.starts_with("Everything is current"), "{said}");
    assert_eq!(
        said["computers"][0]["has"],
        format!("Command line {}", newer())
    );
}

#[test]
fn a_program_that_a_newer_version_does_not_reach_is_not_called_current() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    let at = SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    fs::create_dir_all(computer.record().parent().unwrap()).unwrap();
    let answer = |places: Value| {
        let record = json!({"version":1,"checked_at":at,"next_at":at + 3600,
            "latest":newer(),"places":places});
        fs::write(computer.record(), record.to_string()).unwrap();
        let said = &computer.json(&tool, &["upkeep", "status"])["spool"];
        said["answer"].as_str().unwrap().to_owned()
    };
    // An older Spool wrote nothing about one that is made for another chip.
    let said = answer(json!({}));
    let out = format!("Spool {} is out, and this is {OLD}.", newer());
    assert!(said.starts_with(&out), "{said}");
    let path = tool.to_str().unwrap();
    let said = answer(json!({path:{"kind":"cli","version":OLD,"state":"manual",
        "reason":"other_chip","to":newer()}}));
    assert!(said.contains("made for another chip"), "{said}");
    assert!(said.contains("install line"), "{said}");
    // The one that just brought the next version is itself the old one.
    let said = answer(json!({path:{"kind":"cli","version":newer(),"state":"current"}}));
    assert!(said.starts_with("Everything is current"), "{said}");
}

#[test]
fn what_waits_on_each_computer_is_known_without_anybody_asking() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(Some("reader.invalid"));
    computer.json(&tool, &["--pool", "pool.json", "status"]);
    let looks = || fs::read_to_string(computer.path("looks")).unwrap_or_default();
    let hour = SystemTime::now() - Duration::from_secs(3700);
    let file = fs::File::open(computer.looked()).unwrap();
    file.set_modified(hour).unwrap();
    // Any command finds that it is time.
    computer.json(&tool, &["--pool", "pool.json", "status"]);
    wait("both looks", || looks().lines().count() == 2);
    let mut seen: Vec<_> = looks().lines().map(str::to_owned).collect();
    seen.sort();
    assert_eq!(seen, ["home --check", "there --check"]);
    let known = || {
        let status = computer.json(
            &tool,
            &["--pool", "pool.json", "upkeep", "status", "--fleet"],
        );
        let here = |id: &str| status["machines"][id]["tools"]["codex"]["state"] == "missing";
        here("local") && here("reader.invalid")
    };
    wait("the answer", known);
    computer.json(&tool, &["--pool", "pool.json", "upkeep", "keep"]);
    assert_eq!(looks().lines().count(), 2);
}

#[test]
fn whoever_has_only_the_command_line_can_go_back() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.release();
    computer.update(&tool);
    assert_eq!(version(&tool), newer());
    // A pool that somebody named is not left out, because agents may work there.
    let named = ["--pool", "other.json", "upkeep", "self", "rollback"];
    assert!(!computer.run(&tool, &named).status.success());
    assert_eq!(version(&tool), newer());
    let back = ["upkeep", "self", "rollback"];
    fs::write(computer.path("forged"), "").unwrap();
    let refused = computer.run(&tool, &back);
    assert_eq!(refused.status.code(), Some(2));
    let refused: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refused["reason"], "attestation_failed", "{refused}");
    assert_eq!(version(&tool), newer());
    // The copy was checked when it came, so without a network it is still the way back.
    fs::rename(computer.path("forged"), computer.path("cut")).unwrap();
    fs::write(computer.path("offline"), "").unwrap();
    let back = computer.json(&tool, &back);
    assert_eq!(back["status"], "rolled_back", "{back}");
    assert_eq!(version(&tool), OLD);
}

#[test]
fn a_moved_pool_does_not_hide_a_live_lease_from_the_updater() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.json(&tool, &["--pool", "pool.json", "queue", "work"]);
    let lease = fs::File::open(computer.path(".spool/software.lock")).unwrap();
    lease.lock_shared().unwrap();
    fs::rename(computer.path("pool.json"), computer.path("moved.json")).unwrap();
    computer.release();
    let check = || {
        computer.later();
        computer.json(&tool, &["upkeep", "keep"]);
    };
    check();
    let status = || computer.json(&tool, &["upkeep", "status"])["spool"].clone();
    assert_eq!(status()["ready"], json!(newer()));
    assert_eq!(status()["works"], true);
    // The app also refreshes the factory list between passes.
    let refresh = || {
        assert_eq!(computer.json(&tool, &["factories"])["factories"], json!([]));
        assert_eq!(status()["works"], true);
    };
    refresh();
    check();
    assert_eq!(version(&tool), OLD);
    drop(lease);

    let worker = computer.path(".spool/queue/worker.lock");
    let shift = fs::File::open(&worker).unwrap();
    shift.lock().unwrap();
    refresh();
    drop(shift);
    fs::remove_file(&worker).unwrap();
    std::os::unix::fs::symlink("missing", &worker).unwrap();
    refresh();
    fs::remove_file(&worker).unwrap();
    assert_eq!(status()["works"], false);
    check();
    assert_eq!(version(&tool), newer());
}

#[test]
fn a_long_shift_makes_a_pause_for_an_update_and_goes_on_with_its_time() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    let pool = |args: &[&str]| computer.json(&tool, &[&["--pool", "pool.json"], args].concat());
    let add = |id: &str| pool(&["queue", "add", "m.json", "--id", id]);
    add("first");
    let work = ["--pool", "pool.json", "queue", "work", "--for-seconds=900"];
    let mut shift = computer.command(&tool, &work);
    let mut shift = Ended(shift.spawn().unwrap());
    wait("an agent at work", || computer.path("started").exists());
    computer.release();
    computer.later();
    // Nobody runs another command, so the shift itself looks for it. The agent
    // that works holds it up.
    let known = || fs::read_to_string(computer.record()).unwrap();
    wait("the new version", || known().contains("at_work"));
    let said = &pool(&["upkeep", "status"])["spool"];
    let answer = said["answer"].as_str().unwrap();
    assert!(answer.contains("once the agents make a pause"), "{answer}");
    assert_eq!(
        (&said["ready"], &said["works"]),
        (&json!(newer()), &json!(true))
    );
    assert_eq!(version(&tool), OLD);
    fs::write(computer.path("release"), "").unwrap();
    wait("the exchange", || version(&tool) == newer());

    add("second");
    let done = || pool(&["queue", "status"])["counts"]["verified"] == 2;
    wait("the second job", done);
    assert!(shift.0.try_wait().unwrap().is_none());
    let mut list = Command::new("/bin/ps");
    list.args(["-ww", "-o", "args=", "-p", &shift.0.id().to_string()]);
    let args = String::from_utf8(list.output().unwrap().stdout).unwrap();
    let left = args.rsplit_once("--for-seconds ").expect(&args).1;
    let left: u64 = left.split(' ').next().unwrap().parse().unwrap();
    assert!((600..900).contains(&left), "{args}");
    assert!(args.ends_with("--stops-before 0\n"), "{args}");
    pool(&["queue", "stop"]);
    assert!(shift.0.wait().unwrap().success());
    let report: Value = serde_json::from_reader(shift.0.stdout.take().unwrap()).unwrap();
    // It is one shift for whoever started it.
    let stopped = (&json!(2), &json!("stopped"));
    assert_eq!((&report["finished"], &report["status"]), stopped);
    // A stop that came in its pause goes for what follows, too.
    add("third");
    let next = "queue work --for-seconds 900 --finished-before 2 --stops-before 0";
    let report = pool(&next.split(' ').collect::<Vec<_>>());
    assert_eq!((&report["finished"], &report["status"]), stopped);
}

#[test]
fn a_pause_for_an_update_waits_for_one_call_and_not_for_the_whole_job() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    let mut mission: Value =
        serde_json::from_slice(&fs::read(computer.path("m.json")).unwrap()).unwrap();
    mission["attempts"] = json!(2);
    fs::write(computer.path("m.json"), mission.to_string()).unwrap();
    fs::write(computer.path("twice"), "").unwrap();
    let pool = |args: &[&str]| computer.json(&tool, &[&["--pool", "pool.json"], args].concat());
    pool(&["queue", "add", "m.json", "--id", "long"]);
    pool(&["queue", "add", "m.json", "--id", "next"]);
    let work = ["--pool", "pool.json", "queue", "work", "--for-seconds=900"];
    let mut shift = computer.command(&tool, &work);
    let mut shift = Ended(shift.spawn().unwrap());
    wait("an agent at work", || computer.path("started").exists());
    computer.release();
    computer.later();
    let known = || fs::read_to_string(computer.record()).unwrap();
    wait("the new version", || known().contains("at_work"));
    // The shift reads that a moment later.
    sleep(Duration::from_secs(2));
    // The answer is wrong, so the job needs another call. The new version makes it.
    fs::write(computer.path("release"), "").unwrap();
    wait("the exchange", || version(&tool) == newer());
    wait("the second call", || computer.path("again").exists());
    let long = pool(&["queue", "status", "long"]);
    assert_eq!(
        (&long["status"], &long["units"]),
        (&json!("running"), &json!(2))
    );
    assert_eq!(pool(&["queue", "status", "next"])["units"], 0);
    fs::write(computer.path("release-again"), "").unwrap();
    wait("both jobs", || {
        pool(&["queue", "status"])["counts"]["verified"] == 2
    });
    assert!(shift.0.try_wait().unwrap().is_none());
    pool(&["queue", "stop"]);
    assert!(shift.0.wait().unwrap().success());
    // The account was free while a job waited, and only the version was the reason.
    let places = &pool(&["analytics", "--json"])["places"]["places"];
    let does: Vec<_> = places
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["does"].as_str().unwrap())
        .collect();
    assert!(
        does.contains(&"works") && !does.contains(&"other"),
        "{places}"
    );
}

/// The calls of the account `slow` last until the file `release` is there.
const TWO: &str = r#"
import json, sys, time
from pathlib import Path
root, who = Path(sys.argv[1]), sys.argv[2]
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
json.load(sys.stdin)
with (root / "calls").open("a") as log:
    print(who, file=log)
deadline = time.monotonic() + 100
while who == "slow" and not (root / "release").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
# As an adapter starts another one only when it needs that.
script = Path(sys.argv[3])
with (root / "read").open("a") as log:
    print(who, script, script.exists() and script.read_bytes() == b"earlier\n", file=log)
print(json.dumps(dict(brief="done", edits={"code":"fixed\n"})))
"#;

/// A factory of two accounts with one place each. `spool service` keeps its queue in short
/// rounds, and this test stands in for the system that would start it.
struct Kept {
    // Before the folder goes, all of it has ended.
    supervisor: Ended,
    tool: PathBuf,
    computer: Computer,
}

impl Kept {
    const FOLDER: &str = "my factory";

    fn new(round: u64) -> Self {
        let computer = Computer::new();
        let tool = computer.tool("home");
        let dir = computer.path(Self::FOLDER);
        fs::create_dir_all(dir.join(".spool")).unwrap();
        // Only one test is about the agents' own programs.
        fs::write(dir.join(".spool/software-looked"), "").unwrap();
        fs::write(dir.join("agent.py"), TWO).unwrap();
        fs::write(dir.join("code"), "broken\n").unwrap();
        let worker = |who: &str| {
            json!({"group":who,"units":1,"context_bytes":8192,"probe":true,
                "command":["python3","-I","-S",dir.join("agent.py"),dir,who,dir.join("visible.py")]})
        };
        let account = json!({"billing":"local","slots":1,"limit":30});
        let pool = json!({"version":1,"default":"slow",
            "resources":{"slow":worker("slow"),"quick":worker("quick")},
            "groups":{"slow":account,"quick":account},
            "actions":{"slow":{"writer":"slow"},"quick":{"writer":"quick"}}});
        fs::write(dir.join("pool.json"), pool.to_string()).unwrap();
        // What `spool service start` writes down.
        let path = std::env::var("PATH").unwrap();
        let path = format!("{}:{path}", computer.path("bin").display());
        let order = json!({"args":["queue","work"],"seconds":round,"folder":dir,
            "pool":dir.join("pool.json"),"path":path,"stops":0,"turn":1});
        let book = json!({"version":1,"program":tool,"commands":{"queue":order}});
        fs::write(dir.join(".spool/service.json"), book.to_string()).unwrap();
        let supervisor = Self::supervise(&computer, &tool);
        Self {
            supervisor,
            tool,
            computer,
        }
    }

    fn supervise(computer: &Computer, tool: &Path) -> Ended {
        let mut run = Self::command(computer, tool, &["service", "run"]);
        run.stdout(Stdio::null()).stderr(Stdio::null());
        Ended(run.spawn().unwrap())
    }

    fn command(computer: &Computer, tool: &Path, args: &[&str]) -> Command {
        let pool = computer.path(Self::FOLDER).join("pool.json");
        let mut command = computer.command(tool, &["--pool", pool.to_str().unwrap()]);
        // A round is over long before a shift makes a pause by itself.
        command.args(args).env("SPOOL_TEST_UPDATES", "600");
        command
    }

    fn at(&self, name: &str) -> PathBuf {
        self.computer.path(Self::FOLDER).join(name)
    }

    fn json(&self, args: &[&str]) -> Value {
        let out = Self::command(&self.computer, &self.tool, args);
        let out = { out }.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} {said}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A job that only this account may do.
    fn add(&self, id: &str, who: &str) {
        let mission = json!({"version":1,"family":"repair","goal":"fix","root":".","files":["code"],
            "writable":["code"],"verify":["grep","-qx","fixed","code"],"budget":2,
            "timeout_ms":120_000,"allow_resources":[who]});
        let file = self.at(&format!("{id}.json"));
        fs::write(&file, mission.to_string()).unwrap();
        self.json(&["queue", "add", file.to_str().unwrap(), "--id", id]);
    }

    fn job(&self, id: &str) -> (String, u64) {
        let job = self.json(&["queue", "status", id]);
        let status = job["status"].as_str().unwrap().to_owned();
        (status, job["units"].as_u64().unwrap())
    }

    /// How often this account was asked to work.
    fn calls(&self, who: &str) -> usize {
        let calls = fs::read_to_string(self.at("calls")).unwrap_or_default();
        calls.lines().filter(|line| *line == who).count()
    }

    /// The version that gives out jobs now.
    fn gives(&self) -> Option<String> {
        let raw = fs::read(self.at(".spool/queue/worker.json")).ok()?;
        let said: Value = serde_json::from_slice(&raw).ok()?;
        Some(said["version"].as_str()?.to_owned())
    }

    /// The programs that older shifts still go on with.
    fn older(&self) -> Vec<PathBuf> {
        let files = fs::read_dir(self.at(".spool/queue/older"));
        let files = files.into_iter().flatten().flatten().map(|f| f.path());
        files.filter(|file| file.extension().is_none()).collect()
    }

    /// The scripts beside the pool are those of the version that works.
    fn scripts_of_an_earlier_version(&self) {
        let digest = format!("{:x}", Sha256::digest(b"earlier\n"));
        fs::write(self.at("visible.py"), "earlier\n").unwrap();
        fs::write(
            self.at(".scripts.json"),
            json!({"visible.py":[digest]}).to_string(),
        )
        .unwrap();
    }

    /// For each call that ended the script that it read, and whether that was the earlier one.
    fn read(&self, who: &str) -> Vec<(PathBuf, bool)> {
        let read = fs::read_to_string(self.at("read")).unwrap_or_default();
        let read = read.lines().filter_map(|line| line.strip_prefix(who));
        read.map(|line| {
            let (path, earlier) = line.trim().rsplit_once(' ').unwrap();
            (path.into(), earlier == "True")
        })
        .collect()
    }

    /// The same as `wait`, and says how things stand if it was in vain.
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            let read = |file: PathBuf| fs::read_to_string(file).unwrap_or_default();
            assert!(
                start.elapsed() < Duration::from_secs(90),
                "no {what}\n{}\n{}",
                read(self.computer.record()),
                read(self.at(".spool/service.log"))
            );
            sleep(Duration::from_millis(20));
        }
    }

    fn look(&self) {
        self.computer.later();
        self.json(&["status"]);
    }

    fn end(mut self) {
        self.json(&["service", "stop"]);
        assert!(self.supervisor.0.wait().unwrap().success());
        assert_eq!(self.older(), [""; 0].map(PathBuf::from));
        let left = fs::read_dir(self.at(".spool/queue/finishing"));
        assert_eq!(left.into_iter().flatten().count(), 0);
    }
}

/// #767
#[test]
fn the_next_version_gives_out_jobs_while_the_old_one_ends_a_long_call() {
    let kept = Kept::new(6);
    kept.add("long", "slow");
    kept.add("short", "quick");
    // The same account has only one place, whoever gives out its jobs.
    kept.add("after", "slow");
    kept.until("the long call", || kept.calls("slow") == 1);
    kept.until("the short job", || {
        kept.job("short") == ("verified".into(), 1)
    });
    kept.scripts_of_an_earlier_version();
    kept.computer.release();
    kept.look();
    kept.until("the exchange", || version(&kept.tool) == newer());
    kept.add("other", "quick");
    kept.until("a job of the new version", || {
        kept.job("other") == ("verified".into(), 1)
    });
    // Between two rounds nobody does for a moment.
    kept.until("the new version", || kept.gives() == Some(newer()));
    // The older one still has its call, and its own program for what comes after that.
    assert_eq!(kept.job("long").0, "running");
    kept.until(
        "the program of the older one",
        || matches!(&kept.older()[..], [only] if version(only) == OLD),
    );
    // Rounds come and go meanwhile.
    sleep(Duration::from_secs(8));
    assert_eq!((kept.calls("slow"), kept.job("after").1), (1, 0));
    fs::write(kept.at("release"), "").unwrap();
    for id in ["long", "after"] {
        kept.until(id, || kept.job(id) == ("verified".into(), 1));
    }
    assert_eq!((kept.calls("slow"), kept.calls("quick")), (2, 2));
    // Each version reads its own scripts, and nobody replaced one that a call still needed.
    let beside = (kept.at("visible.py"), true);
    assert_eq!(kept.read("slow")[0], beside);
    let own = [kept.read("slow").remove(1), kept.read("quick").remove(1)];
    for (script, earlier) in own {
        assert!(
            script.starts_with(kept.at(".spool/kit")) && !earlier,
            "{script:?}"
        );
    }
    kept.end();
}

/// The power goes, or somebody ends the supervisor, just as the older shift has let go. The
/// next supervisor puts the version in place that waited, and no job is done twice.
#[test]
fn an_update_goes_on_after_the_supervisor_was_killed_beside_an_older_shift() {
    let mut kept = Kept::new(5);
    kept.add("long", "slow");
    kept.until("the long call", || kept.calls("slow") == 1);
    // The installer waits here, so the supervisor dies in the middle of the exchange.
    fs::write(kept.computer.path("hold"), "").unwrap();
    kept.computer.release();
    kept.computer.later();
    let _ = fs::remove_file(kept.computer.path("asked"));
    kept.until("the older shift", || kept.older().len() == 1);
    kept.until("the installer", || kept.computer.path("asked").exists());
    kept.supervisor = Kept::supervise(&kept.computer, &kept.tool);
    fs::remove_file(kept.computer.path("hold")).unwrap();
    kept.add("other", "quick");
    kept.until("another job", || {
        kept.job("other") == ("verified".into(), 1)
    });
    assert_eq!(
        (kept.job("long").0, kept.calls("slow")),
        ("running".into(), 1)
    );
    kept.look();
    kept.until("the exchange", || version(&kept.tool) == newer());
    kept.until("the new version", || kept.gives() == Some(newer()));
    fs::write(kept.at("release"), "").unwrap();
    kept.until("the long job", || {
        kept.job("long") == ("verified".into(), 1)
    });
    assert_eq!(kept.calls("slow"), 1);
    kept.end();
}

/// A client keeps such a bridge for days.
#[test]
fn a_bridge_serves_on_and_its_settings_name_the_installed_program() {
    let computer = Computer::new();
    let tool = computer.tool("home");
    computer.factory(None);
    computer.json(
        &tool,
        &["--pool", "pool.json", "team", "init", "--share-all"],
    );
    let config = ["--pool", "pool.json", "mcp", "--agent", "solo", "--config"];
    let config = computer.json(&tool, &config)["mcpServers"]["spool-team"].clone();
    assert_eq!(config["command"], json!(tool));
    let args = config["args"].as_array().unwrap();
    let args: Vec<_> = args.iter().map(|arg| arg.as_str().unwrap()).collect();
    let mut bridge = computer.command(&tool, &args);
    let mut bridge = Ended(bridge.stdin(Stdio::piped()).spawn().unwrap());
    let mut answers = BufReader::new(bridge.0.stdout.take().unwrap()).lines();
    let mut inbox = || {
        let about = json!({"io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{}});
        let ask = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":"spool_team_inbox","arguments":{},"_meta":about}});
        writeln!(bridge.0.stdin.as_mut().unwrap(), "{ask}").unwrap();
        let said: Value = serde_json::from_str(&answers.next().unwrap().unwrap()).unwrap();
        said["result"]["isError"].clone()
    };
    assert_eq!(inbox(), false);
    computer.release();
    computer.update(&tool);
    assert_eq!(version(&tool), newer());
    assert_eq!(inbox(), false);
}

#[test]
fn the_other_computers_follow_once_this_one_has_the_new_version() {
    let computer = Computer::new();
    let (tool, there) = (computer.tool("home"), computer.tool("there"));
    computer.factory(Some("reader.invalid"));
    let home = computer.path("there/spool-home");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("worker.py"),
        include_bytes!("../adapters/worker.py"),
    )
    .unwrap();
    computer.release();
    let keep = || computer.json(&tool, &["--pool", "pool.json", "upkeep", "keep"]);
    let row = || {
        // The app asks like this, and it decides itself when to look.
        let mut ask = computer.command(&tool, &["--pool", "pool.json", "upkeep", "status"]);
        let said = ask.env("SPOOL_FROM_APP", "1").output().unwrap().stdout;
        let status: Value = serde_json::from_slice(&said).unwrap();
        status["spool"]["computers"][1].clone()
    };
    assert_eq!(row()["has"], "Not looked at yet");

    // This computer comes first. The one that asks is still the old program.
    fs::write(
        computer.path("processes"),
        "python3 spool-home/worker.py codex\n",
    )
    .unwrap();
    // Linux is asked without `ps`, so the agent there is a real process.
    let mut agent = Command::new("python3");
    agent.args(["-c", "import time; time.sleep(600)", "spool-home/worker.py"]);
    let agent = Ended(agent.spawn().unwrap());
    assert_eq!(keep()["computers"]["status"], "waiting");
    assert_eq!(version(&tool), newer());
    assert!(!computer.path("calls").exists());

    // An agent works there. Then nobody can reach it.
    computer.later();
    assert_eq!(keep()["computers"]["status"], "complete");
    assert_eq!(row()["waits"], "An agent works there");
    drop(agent);
    fs::remove_file(computer.path("processes")).unwrap();
    fs::write(computer.path("away"), "").unwrap();
    let pause = ["--pool", "pool.json", "upkeep", "maintain", "--if-due"];
    let calls = || fs::read_to_string(computer.path("calls")).unwrap();
    // The app asks for this each minute, and only its own look may go elsewhere.
    let before = calls();
    let mut asks = computer.command(&tool, &pause);
    assert!(asks.env("SPOOL_FROM_APP", "1").status().unwrap().success());
    assert_eq!(calls(), before);
    computer.json(&tool, &pause);
    assert_eq!(row()["waits"], "It does not answer");
    // No agent was in the way, so the next pause does not wait for it again.
    let before = calls();
    computer.json(&tool, &pause);
    assert_eq!(calls(), before);
    let record = computer.path(".spool/hosts.json");
    let look = || {
        let mut hosts: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
        hosts["next_at"] = json!(0);
        fs::write(&record, hosts.to_string()).unwrap();
        computer.json(&tool, &pause);
    };
    assert_eq!(version(&there), OLD);
    assert!(!home.join("fence.py").exists());

    fs::remove_file(computer.path("away")).unwrap();
    fs::write(computer.path("old"), "").unwrap();
    look();
    let waits = row()["waits"].as_str().unwrap().to_owned();
    assert!(waits.contains("needs Python 3.9"), "{waits}");
    fs::remove_file(computer.path("old")).unwrap();
    fs::write(computer.path("offline"), "").unwrap();
    look();
    // Only this computer asks GitHub, so nothing can be fetched now.
    assert_eq!(row()["waits"], "GitHub cannot be reached");
    assert!(home.join("fence.py").exists());
    fs::remove_file(computer.path("offline")).unwrap();
    fs::write(computer.path("full"), "").unwrap();
    look();
    assert_eq!(row()["waits"], "The disk has too little room");
    assert_eq!(version(&there), OLD);
    fs::remove_file(computer.path("full")).unwrap();
    look();
    assert_eq!(row()["waits"], Value::Null, "{}", row());
    assert_eq!(version(&there), newer());
    let has = row()["has"].as_str().unwrap().to_owned();
    assert_eq!(has, format!("Worker {0}, command line {0}", newer()));

    // Everything is there, so nobody asks again.
    let before = calls();
    computer.json(&tool, &pause);
    assert_eq!(calls(), before);

    // A newer Spool that does not get there yet does not say that its worker did.
    fs::write(computer.path("away"), "").unwrap();
    let old = fs::read_to_string(&record).unwrap();
    fs::write(&record, old.replace(&newer(), "0.0.1")).unwrap();
    computer.json(&tool, &pause);
    assert_eq!(row()["has"], "Worker 0.0.1, command line 0.0.1");
    fs::remove_file(computer.path("away")).unwrap();

    // Whoever turned it off there is left alone, and so is the worker.
    fs::write(computer.path("there/.local/share/spool/updates/off"), "").unwrap();
    fs::remove_file(home.join("fence.py")).unwrap();
    fs::remove_file(&record).unwrap();
    computer.json(&tool, &pause);
    assert_eq!(row()["has"], "Updates are turned off there");
    assert_eq!(row()["waits"], Value::Null);
    assert!(!home.join("fence.py").exists());
}

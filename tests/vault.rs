//! Keys and accounts, end to end, in a folder of their own.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    os::unix::{
        fs::{MetadataExt, PermissionsExt, symlink},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

mod support;

const KEY: &str = "sk-real-0123456789";

fn spool(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    command
        .args(args)
        .current_dir(home)
        .env("XDG_CONFIG_HOME", home.join("config"));
    support::like_anyone(&mut command);
    command
}

fn feed(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn good(out: Output) -> Value {
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn text(out: Output) -> String {
    String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap()
}

fn keep(home: &Path, args: &[&str], value: &str) -> Value {
    good(feed(
        spool(home, &[&["vault", "set"], args].concat()),
        value,
    ))
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// In a group of its own, away from the terminal the tests may run in.
fn start(mut command: Command) -> (Child, impl Iterator<Item = String>) {
    let mut child = command
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    (child, lines.map(Result::unwrap))
}

fn soon(mut done: impl FnMut() -> bool) -> bool {
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        done()
    })
}

/// Everything below the folder, to show that a value is nowhere it should not be.
fn holding(dir: &Path, needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    for item in fs::read_dir(dir).unwrap().map(Result::unwrap) {
        if item.file_type().unwrap().is_dir() {
            found.extend(holding(&item.path(), needle));
        } else if String::from_utf8_lossy(&fs::read(item.path()).unwrap()).contains(needle) {
            found.push(item.file_name().into_string().unwrap());
        }
    }
    found
}

#[test]
fn a_program_uses_a_key_it_cannot_read() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    // A service on this computer that says which key it was given.
    let service = home.join("service.py");
    fs::write(
        &service,
        format!(
            r#"
import socketserver
from http.server import *
class S(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        ok = self.headers["Authorization"] == "Bearer {KEY}"
        self.send_response(200 if ok else 403); self.end_headers()
        self.wfile.write(b"welcome {KEY}" if ok else b"who are you")
s = socketserver.TCPServer(("127.0.0.1", 0), S); print(s.server_address[1], flush=True); s.serve_forever()
"#
        ),
    )
    .unwrap();
    let mut server = Command::new("python3")
        .arg(&service)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut port = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(server.stdout.take().unwrap()),
        &mut port,
    )
    .unwrap();
    let host = format!("127.0.0.1:{}", port.trim());

    let added = feed(
        spool(home, &["vault", "set", "MY_KEY", "--for", &host]),
        KEY,
    );
    assert!(!text(added).contains(KEY));
    let list = || good(spool(home, &["vault", "list"]).output().unwrap())["keys"][0].take();
    assert_eq!(list()["hosts"], json!([host]));
    assert_eq!(list()["given"], "stand_in");
    // A program that only could have used it did not.
    let run = ["vault", "run", "--", "true"];
    assert!(spool(home, &run).status().unwrap().success());
    assert_eq!(list()["used_at"], Value::Null);
    assert_eq!(holding(&home.join("config"), KEY), ["MY_KEY"]);

    let ask = r#"
import os, urllib.request
print(sorted(k for k, v in os.environ.items() if "sk-real" in v))
r = urllib.request.Request(os.environ["MY_KEY_URL"] + "/x", headers={"Authorization": "Bearer " + os.environ["MY_KEY"]})
print(urllib.request.urlopen(r).read().decode())
raise SystemExit(7)
"#;
    let out = spool(home, &["vault", "run", "--", "python3", "-c", ask])
        .output()
        .unwrap();
    server.kill().unwrap();
    server.wait().unwrap();
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(text(out), "[]\nwelcome [MY_KEY]\n");
    let (since, used) = (list()["since"].as_u64(), list()["used_at"].as_u64());
    assert!(since.is_some() && used >= since, "{used:?}");

    good(
        spool(home, &["vault", "remove", "MY_KEY"])
            .output()
            .unwrap(),
    );
    assert!(holding(&home.join("config"), KEY).is_empty());
    let gone = spool(home, &["vault", "run", "--with", "MY_KEY", "--", "true"])
        .output()
        .unwrap();
    let gone = text(gone);
    assert!(gone.contains("there is no key called MY_KEY"));
    assert!(gone.contains("spool vault set MY_KEY --for HOST"));
    // A new key under the old name was not used yet.
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    assert_eq!(list()["used_at"], Value::Null);
}

#[test]
fn a_key_handed_over_as_it_is_never_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let refused = feed(spool(home, &["vault", "set", "DEPLOY_KEY"]), KEY);
    assert!(text(refused).contains("--for api.example.com"));
    good(feed(
        spool(home, &["vault", "set", "DEPLOY_KEY", "--open"]),
        KEY,
    ));
    let show = [
        "sh",
        "-c",
        "umask; echo a $DEPLOY_KEY b; echo $DEPLOY_KEY >&2",
    ];
    let run = |with: &[&str]| {
        let args = [&["vault", "run"], with, &["--"], &show].concat();
        let mut command = spool(home, &args);
        command.env_remove("DEPLOY_KEY");
        // SAFETY: umask is async-signal-safe.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, || {
                libc::umask(0o027);
                Ok(())
            })
        };
        text(command.output().unwrap())
    };
    let used = || {
        let list = good(spool(home, &["vault", "list"]).output().unwrap());
        list["keys"][0]["used_at"].is_u64()
    };
    // Only by name, because a program can do anything with it.
    assert_eq!(run(&[]), "0027\na b\n\n");
    assert!(!used());
    assert_eq!(
        run(&["--with", "DEPLOY_KEY"]),
        "0027\na [DEPLOY_KEY] b\n[DEPLOY_KEY]\n"
    );
    assert!(used());
}

#[test]
fn a_worker_gets_the_key_its_pool_names_and_that_is_a_use() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    let probe = format!(
        "import json, os\nassert os.environ['MY_KEY'] == '{KEY}'\n\
         print(json.dumps(dict(version=1, state='available', evidence='worker_ready')))"
    );
    let worker = json!({"group": "a", "units": 1, "context_bytes": 8192, "probe": true,
        "env": ["MY_KEY"], "command": ["python3", "-c", probe]});
    let pool = json!({"version": 1, "default": "a", "resources": {"a": worker},
        "groups": {"a": {"billing": "local", "slots": 1, "limit": 9}}, "actions": {"a": {"writer": "a"}}});
    fs::write(home.join("pool.json"), pool.to_string()).unwrap();
    let state = |given: Option<&str>| {
        let mut status = spool(home, &["status", "--refresh", "--live"]);
        status.env("XDG_CACHE_HOME", home.join("cache"));
        status.envs(given.map(|value| ("MY_KEY", value)));
        good(status.output().unwrap())["workers"]["a"]["observation"]["state"].clone()
    };
    assert_eq!(state(None), "available");
    let list = good(spool(home, &["vault", "list"]).output().unwrap());
    assert!(list["keys"][0]["used_at"].is_u64(), "{list}");
    // What a shell has from a cleaned .env file is no key, and neither is nothing.
    assert_eq!(state(Some("kept-in-spool-vault")), "available");
    assert_eq!(state(Some("")), "available");
    assert_ne!(state(Some("another-key-of-this-shell")), "available");
}

#[test]
fn a_key_that_a_cleaned_file_stands_in_front_of_stays_out_of_the_trace() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    let say = "import json, os, sys; key = os.environ.get('MY_KEY', 'not set')\n\
        print(json.dumps(dict(n=1, kind='command', at=0, end=1, target='curl ' + key)), file=sys.stderr)\n\
        print(json.dumps(dict(brief='Done.', edits={'code': 'new' if key == sys.argv[1] else key})))";
    let run = |id: &str, name: &str, given: &str, wants: &str| {
        let worker = json!({"group": "a", "units": 1, "context_bytes": 8192,
            "env": [name], "command": ["python3", "-c", say.replace("MY_KEY", name), wants]});
        let pool = json!({"version": 1, "default": "a", "resources": {"a": worker},
            "groups": {"a": {"billing": "local", "slots": 1, "limit": 9}}, "actions": {"a": {"writer": "a"}}});
        fs::write(home.join("pool.json"), pool.to_string()).unwrap();
        fs::write(home.join("code"), "old").unwrap();
        let mission = json!({"version": 1, "family": "repair", "goal": "Fix it.", "root": ".", "files": ["code"],
            "writable": ["code"], "verify": ["grep", "-q", "new", "code"], "budget": 1, "attempts": 1,
            "timeout_ms": 20000});
        fs::write(home.join("m.json"), mission.to_string()).unwrap();
        let mut command = spool(home, &["run", "m.json", "--id", id]);
        good(command.env(name, given).output().unwrap());
        text(spool(home, &["trace", id]).output().unwrap())
    };
    for (id, given) in [("cleaned", "kept-in-spool-vault"), ("empty", "")] {
        let trace = run(id, "MY_KEY", given, KEY);
        assert!(trace.contains("curl [MY_KEY]"), "{trace}");
        assert_eq!(holding(&home.join(".spool"), KEY), Vec::<String>::new());
    }
    // The vault has no such key. A provider would only turn those words down.
    let trace = run("gone", "OTHER_KEY", "kept-in-spool-vault", "not set");
    assert!(trace.contains("curl not set"), "{trace}");
}

#[test]
fn a_stand_in_works_until_its_program_ends_and_no_longer() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["MY_KEY", "--for", "localhost:9"], KEY);
    keep(home, &["OPEN_KEY", "--open"], "open-key-12345");
    // Ctrl-C reaches every process in front. This program goes on after it, and
    // leaves another one behind that holds on to its output.
    let program = r#"
import os, signal, subprocess, time, urllib.error, urllib.request
signal.signal(signal.SIGINT, lambda *_: None)
os.killpg(0, signal.SIGINT)
time.sleep(0.5)
try: urllib.request.urlopen(os.environ["MY_KEY_URL"])
except urllib.error.HTTPError as error: print(error.code)
subprocess.Popen(["sleep", "30"])
print(os.environ["SPOOL_VAULT_URL"].split(":")[-1], flush=True)
"#;
    let args = [
        "vault", "run", "--with", "MY_KEY", "--with", "OPEN_KEY", "--", "python3", "-c", program,
    ];
    let (mut child, mut lines) = start(spool(home, &args));
    let group = child.id() as i32;
    let first = lines.next();
    let port = lines.next().and_then(|l| l.parse::<u16>().ok());
    let closed = port.is_some_and(|p| soon(|| TcpStream::connect(("127.0.0.1", p)).is_err()));
    // SAFETY: neither call has a pointer, and the child is not reaped yet.
    unsafe { libc::kill(group, libc::SIGTERM) };
    let ended = soon(|| child.try_wait().unwrap().is_some());
    unsafe { libc::killpg(group, libc::SIGKILL) };
    child.wait().unwrap();
    assert_eq!(first.as_deref(), Some("401"));
    assert!(closed, "the proxy is still there");
    assert!(ended, "Spool cannot be ended");
}

#[test]
fn a_signal_sent_to_spool_alone_is_for_the_program() {
    let dir = tempfile::tempdir().unwrap();
    // A shell makes what it starts in the background ignore Ctrl-C, and Python
    // then never hears it. These checks may run there.
    let program = "import signal, time\nsignal.signal(signal.SIGINT, signal.default_int_handler)\ntry: print('ready', flush=True); time.sleep(10)\nexcept KeyboardInterrupt: raise SystemExit(9)";
    let run = ["vault", "run", "--", "python3", "-c", program];
    let (mut child, mut lines) = start(spool(dir.path(), &run));
    assert_eq!(lines.next().as_deref(), Some("ready"));
    // SAFETY: no pointer, and the child is not reaped yet.
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(child.wait().unwrap().code(), Some(9));
}

#[test]
fn a_terminal_gets_nothing_of_a_key_and_keeps_its_echo() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let script = r#"
import json, os, pty, sys, termios, time
spool, keys, source, then = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    os.execv("/bin/sh", ["sh", "-c", f'trap : INT; "$0" vault set A_KEY --open {source}; {then}', spool])
out = b""
while b"Return: " not in out: out += os.read(fd, 4096)
while termios.tcgetattr(fd)[3] & termios.ECHO: time.sleep(0.01)
# A paste arrives in parts, slowly over a slow connection. Spool waits a second for the next one
# once there was more than a line, and 0.3 seconds otherwise.
for part in json.loads(keys):
    part = part.encode()
    while part: part = part[os.write(fd, part[:512]):]
    time.sleep(0.4)
try:
    while got := os.read(fd, 4096): out += got
except OSError: pass
os.waitpid(pid, 0)
print(out.decode())
"#;
    // What a shell would read next, and run.
    let rest = r#"stty -icanon min 0 time 5; echo "left [$(dd bs=99 count=1 2>/dev/null)]""#;
    let echo = r#"stty -a | tr " ;" "\n\n" | grep -x -e echo -e -echo"#;
    let cases = [
        // Taken back with Ctrl-U and with Backspace, also a letter of more than one byte.
        (
            json!(["TOPSECRET\u{15}one-line-keZé\u{7f}\u{7f}y\n"]),
            "",
            rest,
        ),
        (json!(["-----BEGIN KEY-----\nTOPSECRET\n", "END"]), "", rest),
        (json!(["first-line\nTOPSECRET"]), "", rest),
        (json!(["first-line\nTOPSECRET"]), "< /dev/tty", rest),
        (json!(["\u{3}"]), "", echo),
    ]
    .map(|(keys, source, then)| {
        Command::new("python3")
            .args(["-c", script, env!("CARGO_BIN_EXE_spool")])
            .args([&keys.to_string(), source, then])
            .env("XDG_CONFIG_HOME", home.join("config"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    });
    let shown = cases.map(|child| text(child.wait_with_output().unwrap()));
    let shown = shown.concat();
    assert_eq!(shown.matches("left []").count(), 4, "{shown}");
    assert_eq!(shown.matches("more than one line").count(), 3, "{shown}");
    assert!(!shown.contains("TOPSECRET") && !shown.contains("one-line-key"));
    assert!(!shown.contains("-echo"), "{shown}");
    assert_eq!(holding(&home.join("config"), "one-line-key"), ["A_KEY"]);
    // One that is longer than a line of a terminal is kept whole. Before it, a letter of
    // more than one byte is taken back at once.
    let whole = "0123456789".repeat(700);
    for (long, kept) in [(whole.clone(), true), ("y".repeat(20_000), false)] {
        let mut run = Command::new("python3");
        run.args(["-c", script, env!("CARGO_BIN_EXE_spool")])
            .args([&json!([format!("é\u{7f}{long}\n")]).to_string(), "", echo])
            .env("XDG_CONFIG_HOME", home.join("config"));
        let shown = text(run.output().unwrap());
        assert!(shown.contains("16 KB") != kept, "{shown}");
        assert!(
            !shown.contains("-echo") && !shown.contains("0123"),
            "{shown}"
        );
        assert_eq!(holding(&home.join("config"), &whole), ["A_KEY"]);
    }
    // A long one is refused as well, because a part of a key is of no use.
    let long = feed(
        spool(home, &["vault", "set", "A_KEY", "--open"]),
        &"x".repeat(20_000),
    );
    assert!(text(long).contains("16 KB"));
}

#[test]
fn a_key_stays_hidden_after_ctrl_z() {
    let dir = tempfile::tempdir().unwrap();
    // A shell takes the terminal back when its command stops, and shows what is typed again.
    let script = r#"
import os, pty, sys, termios, time
pid, fd = pty.fork()
if pid == 0:
    os.execv("/bin/sh", ["sh", "-c", 'set -m; "$0" vault set A_KEY --open; stty echo icanon; fg', sys.argv[1]])
out = b""
while b"Return: " not in out: out += os.read(fd, 4096)
while termios.tcgetattr(fd)[3] & termios.ECHO: time.sleep(0.01)
for part in (b"\x1a", b"TOPSECRET\n"):
    os.write(fd, part)
    time.sleep(1)
try:
    while got := os.read(fd, 4096): out += got
except OSError: pass
os.waitpid(pid, 0)
print(out.decode())
"#;
    let mut run = Command::new("python3");
    run.args(["-c", script, env!("CARGO_BIN_EXE_spool")])
        .env("XDG_CONFIG_HOME", dir.path().join("config"));
    let shown = text(run.output().unwrap());
    assert!(!shown.contains("TOPSECRET"), "{shown}");
    assert_eq!(holding(dir.path(), "TOPSECRET"), ["A_KEY"], "{shown}");
}

#[test]
fn a_change_that_fails_half_way_mixes_nothing_up() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let list = || good(spool(home, &["vault", "list"]).output().unwrap());
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    let (state, values) = (home.join("config/spool"), home.join("config/spool/vault"));
    // The list cannot be written, but the value beside it can.
    mode(&state, 0o500);
    let out = feed(
        spool(home, &["vault", "set", "MY_KEY", "--for", "b.dev"]),
        "sk-for-b-only",
    );
    mode(&state, 0o700);
    assert!(!out.status.success());
    assert!(holding(&state, "sk-for-b-only").is_empty());
    assert_eq!(list()["keys"][0]["hosts"], json!(["a.dev"]));
    // A key that is still there is not called removed.
    mode(&values, 0o500);
    let out = spool(home, &["vault", "remove", "MY_KEY"])
        .output()
        .unwrap();
    mode(&values, 0o700);
    assert!(!out.status.success());
    assert_eq!(list()["keys"][0]["name"], "MY_KEY");
    // No key is left where the list does not show it.
    fs::remove_file(values.join("MY_KEY")).unwrap();
    keep(home, &["GROQ_API_KEY"], "gsk-0123456789");
    fs::remove_file(values.join("GROQ_API_KEY")).unwrap();
    let file = home.join(".env");
    fs::write(
        &file,
        format!("XAI_API_KEY={KEY}\nGROQ_API_KEY=gsk-other-one\n"),
    )
    .unwrap();
    let out = spool(home, &["vault", "import", ".env"]).output().unwrap();
    assert!(!out.status.success());
    assert!(holding(&state, KEY).is_empty());
}

#[test]
fn a_name_that_differs_only_in_capitals_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    keep(home, &["work/OPENAI_API_KEY"], "sk-of-work-1234");
    let set = |name: &str| spool(home, &["vault", "set", name]);
    let out = feed(set("Work/OPENAI_API_KEY"), "sk-of-another-1234");
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success());
    let why = "there is a key called work/OPENAI_API_KEY already";
    assert!(said.contains(why), "{said}");
    let all = good(spool(home, &["vault", "list"]).output().unwrap()).to_string();
    assert!(!all.contains("Work/"), "{all}");
    // The same name again is a new value for it.
    keep(home, &["work/OPENAI_API_KEY"], "sk-of-work-5678");
}

#[test]
fn a_key_that_cannot_be_replaced_stays_listed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    let values = home.join("config/spool/vault");
    let stored = values.join("MY_KEY");
    mode(&stored, 0o400);
    mode(&values, 0o500);
    let out = feed(
        spool(home, &["vault", "set", "MY_KEY", "--for", "b.dev"]),
        "sk-for-b-only",
    );
    mode(&values, 0o700);
    assert!(!out.status.success());
    let list = good(spool(home, &["vault", "list"]).output().unwrap());
    assert_eq!(list["keys"][0]["hosts"], json!(["a.dev"]));
    assert!(holding(&home.join("config"), "sk-for-b-only").is_empty());
    assert_eq!(holding(&home.join("config"), KEY), ["MY_KEY"]);
}

#[test]
fn a_cleaned_file_loses_only_what_the_vault_holds() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let (file, link) = (home.join("real.env"), home.join(".env"));
    symlink("real.env", &link).unwrap();
    let import = || {
        good(
            spool(home, &["vault", "import", ".env", "--clean"])
                .output()
                .unwrap(),
        )
    };
    // Programs use the last of two lines. A reference is not a key, and neither
    // is one line of a longer value.
    let before = "OPENAI_API_KEY=sk-old-old-old\r\nexport OPENAI_API_KEY='sk-new-new-new'\r\nGROQ_API_KEY=${OTHER_KEY}\r\nMISTRAL_API_KEY=op://work/mistral/key\r\nXAI_API_KEY=\"xai-abcdefg\r\nrest\"\r\nHF_TOKEN=HF_TOKEN\r\n";
    fs::write(&file, before).unwrap();
    mode(&file, 0o640);
    let out = import();
    assert_eq!(out["kept"], json!(["HF_TOKEN", "OPENAI_API_KEY"]));
    assert_eq!(out["already_different"], json!(["OPENAI_API_KEY"]));
    assert_eq!(
        fs::read_to_string(&link).unwrap(),
        before
            .replace("sk-new-new-new", "kept-in-spool-vault")
            .replace("=HF_TOKEN", "=kept-in-spool-vault")
    );
    assert_eq!(
        holding(&home.join("config"), "sk-new-new-new"),
        ["OPENAI_API_KEY"]
    );
    assert!(link.is_symlink());
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );

    // Where a person said a key may go stays as it is.
    keep(home, &["XAI_API_KEY", "--for", "eu.x.dev"], KEY);
    fs::write(&file, format!("XAI_API_KEY={KEY}\n")).unwrap();
    assert_eq!(import()["kept"], json!(["XAI_API_KEY"]));
    let list = good(spool(home, &["vault", "list"]).output().unwrap());
    let hosts = |name: &str| {
        let keys = list["keys"].as_array().unwrap();
        keys.iter().find(|k| k["name"] == name).unwrap()["hosts"].clone()
    };
    assert_eq!(hosts("XAI_API_KEY"), json!(["eu.x.dev"]));

    // A full disk stops the write half way.
    let before = format!("XAI_API_KEY={KEY}\n{}", "# a note\n".repeat(500));
    fs::write(&file, &before).unwrap();
    let mut full = Command::new("sh");
    full.args(["-c", r#"ulimit -f 1; "$0" vault import .env --clean"#])
        .arg(env!("CARGO_BIN_EXE_spool"))
        .current_dir(home)
        .env("XDG_CONFIG_HOME", home.join("config"));
    assert!(!full.output().unwrap().status.success());
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
}

#[test]
fn an_env_file_moves_into_the_vault() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!(
        "# mine\nDEBUG=1\nexport OPENAI_API_KEY=\"{KEY}\" # real\nACME_TOKEN=abcdefgh1\nXAI_API_KEY=\n"
    );
    fs::write(&file, &before).unwrap();
    let path = file.to_str().unwrap();
    let out = good(spool(home, &["vault", "import", path]).output().unwrap());
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": ["ACME_TOKEN"], "cleaned": false})
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    good(
        spool(home, &["vault", "import", path, "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
    // Another value under the same name is never replaced without a word.
    fs::write(&file, "OPENAI_API_KEY=sk-another-one\n").unwrap();
    let out = good(
        spool(home, &["vault", "import", path, "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        (&out["already_different"], &out["cleaned"]),
        (&json!(["OPENAI_API_KEY"]), &json!(false))
    );
    let show =
        r#"case $OPENAI_API_KEY in spool-*) echo "${OPENAI_BASE_URL#http://127.0.0.1:*/}";; esac"#;
    let out = spool(home, &["vault", "run", "--", "sh", "-c", show])
        .output()
        .unwrap();
    assert_eq!(text(out), "api.openai.com/v1\n");
}

#[test]
fn a_value_with_a_dollar_sign_is_listed_and_a_reference_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let before = format!(
        "OPENAI_API_KEY={KEY}\nDB_PASSWORD='S3cret$Winter!26'\nADMIN_PASSWORD='$2b$12$KIXabcdef'\nACME_API_KEY=ak$live$0123456789\nXAI_API_KEY='$abc-012345678'\n\
         A_TOKEN=${{B_TOKEN}}\nC_TOKEN=$B_TOKEN\nD_TOKEN=\"$(cat token)\"\nE_TOKEN=op://vault/key\n"
    );
    fs::write(home.join(".env"), &before).unwrap();
    let import = ["vault", "import", ".env", "--clean"];
    let out = good(spool(home, &import).output().unwrap());
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": ["DB_PASSWORD", "ADMIN_PASSWORD", "ACME_API_KEY", "XAI_API_KEY"], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(home.join(".env")).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
}

#[test]
fn a_comment_after_an_empty_value_is_not_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!(
        "OPENAI_API_KEY={KEY}\nOPENAI_API_KEY= #required\nXAI_API_KEY= #required\nACME_TOKEN= # ask Ann\n"
    );
    fs::write(&file, &before).unwrap();
    let out = good(
        spool(home, &["vault", "import", ".env", "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": [], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
    assert!(holding(&home.join("config"), "#required").is_empty());
}

#[test]
fn a_comment_after_a_tab_is_not_part_of_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!("OPENAI_API_KEY={KEY}\t# real\nXAI_API_KEY=\t#required\n");
    fs::write(&file, &before).unwrap();
    let out = good(
        spool(home, &["vault", "import", ".env", "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": [], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
    assert!(holding(&home.join("config"), "#required").is_empty());
}

#[test]
fn a_key_is_kept_without_what_the_file_puts_around_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let import = || {
        good(
            spool(home, &["vault", "import", ".env", "--clean"])
                .output()
                .unwrap(),
        )
    };
    // An editor on Windows puts a mark first, and Node takes a backtick as a quote.
    let before = format!("\u{feff}OPENAI_API_KEY={KEY}\nGROQ_API_KEY=`{KEY}-2` # mine\n");
    fs::write(&file, &before).unwrap();
    assert_eq!(
        import(),
        json!({"kept": ["GROQ_API_KEY", "OPENAI_API_KEY"], "already_different": [], "needs_a_host": [], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "\u{feff}OPENAI_API_KEY=kept-in-spool-vault\nGROQ_API_KEY=`kept-in-spool-vault` # mine\n"
    );
    let config = home.join("config");
    assert!(holding(&config, "`").is_empty());
    assert_eq!(holding(&config, &format!("{KEY}-2")), ["GROQ_API_KEY"]);

    // Where a shell and dotenv read two different values, a person has to say which one it is.
    // The line may also hold a second key.
    let before = format!(
        "export XAI_API_KEY={KEY}-3;\nMISTRAL_API_KEY={KEY}-4\nMISTRAL_API_KEY=`{KEY}-5\n\
         export HF_TOKEN=`get-the-token`\nLINEAR_API_KEY=$(op read linear)\n\
         export RESEND_API_KEY={KEY}-6; export STRIPE_SECRET_KEY={KEY}-7 ACME_TOKEN=abcdefgh1\n\
         export DEBUG=1; export SENTRY_AUTH_TOKEN={KEY}-7\nNOTION_API_KEY={KEY}-8;\nNOTION_API_KEY={KEY}-9\n"
    );
    fs::write(&file, &before).unwrap();
    assert_eq!(
        import(),
        json!({"kept": ["NOTION_API_KEY"], "already_different": [], "needs_a_host":
            ["XAI_API_KEY", "MISTRAL_API_KEY", "HF_TOKEN", "RESEND_API_KEY", "STRIPE_SECRET_KEY",
                "ACME_TOKEN", "SENTRY_AUTH_TOKEN", "NOTION_API_KEY"], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(&format!("{KEY}-9"), "kept-in-spool-vault")
    );
    for part in ["-3", "-4", "-5", "-6", "-7", "-8"] {
        assert!(
            holding(&config, &format!("{KEY}{part}")).is_empty(),
            "{part}"
        );
    }
}

#[test]
fn an_import_that_changes_nothing_writes_no_list() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let (file, list) = (home.join(".env"), home.join("config/spool/vault.json"));
    // Each write puts a new file in place of the old one.
    let inode = || fs::metadata(&list).map(|m| m.ino()).ok();
    let writes = || {
        let before = inode();
        good(spool(home, &["vault", "import", ".env"]).output().unwrap());
        inode() != before
    };
    let line = format!("OPENAI_API_KEY={KEY}\n");
    fs::write(&file, &line).unwrap();
    assert_eq!([writes(), writes(), writes()], [true, false, false]);
    // A new key is still listed.
    fs::write(&file, format!("{line}XAI_API_KEY={KEY}\n")).unwrap();
    assert!(writes());
    let keys = good(spool(home, &["vault", "list"]).output().unwrap());
    assert_eq!(keys["keys"].as_array().unwrap().len(), 2);
}

#[test]
fn a_stand_in_never_takes_the_place_of_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["MY_KEY", "--for", "a.dev"], KEY);
    // A program that saves the key it was given has only the stand-in.
    let script = r#"printf %s "$MY_KEY" | "$0" vault set MY_KEY --for a.dev"#;
    let bin = env!("CARGO_BIN_EXE_spool");
    let out = spool(home, &["vault", "run", "--", "sh", "-c", script, bin])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(out).contains("stand-in"));
    // So does a person who copies from a cleaned file.
    let out = feed(
        spool(home, &["vault", "set", "MY_KEY", "--for", "a.dev"]),
        "kept-in-spool-vault\n",
    );
    assert!(!out.status.success());
    assert!(text(out).contains("stand-in"));
    assert_eq!(holding(&home.join("config"), KEY), ["MY_KEY"]);
    let line = format!("XAI_API_KEY=spool-{}\n", "0a".repeat(24));
    fs::write(home.join(".env"), line).unwrap();
    let out = good(spool(home, &["vault", "import", ".env"]).output().unwrap());
    assert_eq!(out["kept"], json!([]));
}

#[test]
fn a_key_in_a_comment_is_not_imported() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!(
        "# OPENAI_API_KEY=sk-old-old-old\n  #ACME_OLD_KEY=abcdefgh1\nOPENAI_API_KEY={KEY}\n"
    );
    fs::write(&file, &before).unwrap();
    let out = good(
        spool(home, &["vault", "import", ".env", "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": [], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
}

#[test]
fn a_reference_under_an_unknown_name_is_not_listed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!(
        "ACME_PASSWORD=pa:ssword123\nACME_TOKEN=${{OTHER_TOKEN}}\nBACKUP_KEY=op://work/backup/key\nOPENAI_API_KEY={KEY}\n"
    );
    fs::write(&file, &before).unwrap();
    let out = good(spool(home, &["vault", "import", ".env"]).output().unwrap());
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": ["ACME_PASSWORD"], "cleaned": false})
    );
}

#[test]
fn the_repository_decides_whose_sign_ins_a_program_gets() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(home)
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "git@github.com:Acme/site.git"]);
    let acting = |args: &[&str]| {
        let mut command = spool(home, &[&["as"], args].concat());
        command
            .env("GH_TOKEN", "ambient-token")
            .env("AWS_PROFILE", "ambient");
        command.output().unwrap()
    };
    assert!(text(acting(&["--", "true"])).contains("no account is for acme"));
    good(
        spool(
            home,
            &[
                "account",
                "add",
                "work",
                "--owner",
                "acme",
                "--email",
                "a@acme.dev",
            ],
        )
        .output()
        .unwrap(),
    );
    good(
        spool(home, &["account", "add", "home", "--owner", "me"])
            .output()
            .unwrap(),
    );
    good(feed(
        spool(home, &["vault", "set", "work/GH_TOKEN", "--open"]),
        "work-token-1",
    ));
    good(feed(
        spool(home, &["vault", "set", "home/GH_TOKEN", "--open"]),
        "home-token-1",
    ));
    assert_eq!(good(acting(&[]))["account"], "work");
    let show = r#"echo "$SPOOL_ACCOUNT ${GH_CONFIG_DIR##*/accounts/} [$AWS_PROFILE] ${#GH_TOKEN}"; git config user.email; test "$GH_TOKEN" = work-token-1"#;
    let out = acting(&["--", "sh", "-c", show]);
    assert!(out.status.success());
    assert_eq!(text(out), "work work/gh [] 12\na@acme.dev\n");
    assert!(text(acting(&["home", "--", "true"])).contains("for the account work"));
    good(
        spool(home, &["account", "remove", "work"])
            .output()
            .unwrap(),
    );
    assert!(!home.join("config/spool/accounts/work").exists());
}

#[test]
fn nobody_elses_sign_in_gets_through() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let account = |args: &[&str]| {
        spool(home, &[&["account"], args].concat())
            .output()
            .unwrap()
    };
    good(account(&[
        "add",
        "work",
        "--owner",
        "acme",
        "--email",
        "a@acme.dev",
    ]));
    // A change to one thing leaves the others alone.
    good(account(&[
        "add", "work", "--owner", "acme", "--owner", "acme2",
    ]));
    // Where names differ only by case, folders would be shared.
    assert!(text(account(&["add", "Work", "--owner", "x"])).contains("work"));

    // Stands in for gh, which on a Mac falls back to the keychain, and so to
    // whoever signed in last on the whole computer. It does know its own user.
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    for (name, says) in [
        (
            "gh",
            "case $1 in config) grep -qs '^github.com:' \"$GH_CONFIG_DIR/hosts.yml\";; \
             auth) printf 'username=someone\\npassword=from-gh\\n';; esac",
        ),
        ("askpass", "echo from-askpass"),
    ] {
        fs::write(bin.join(name), format!("#!/bin/sh\n{says}\n")).unwrap();
        mode(&bin.join(name), 0o755);
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let acting = |program: &[&str]| {
        let mut command = spool(home, &[&["as", "work", "--"], program].concat());
        // Nothing of the person who runs the tests, since a failure prints it.
        command
            .env_clear()
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("PATH", &path)
            .env("HOME", home)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", bin.join("askpass"))
            .env("GIT_AUTHOR_EMAIL", "me@home.dev")
            .env("GIT_COMMITTER_EMAIL", "me@home.dev")
            .env("GIT_CONFIG_PARAMETERS", "'user.email=me@home.dev'")
            .env("npm_config_userconfig", "/home/me/.npmrc")
            .env("npm_config_//registry.npmjs.org/:_authToken", "npm-mine")
            .env("DOCKER_AUTH_CONFIG", "mine")
            .env("DOCKER_HOST", "unix:///my.sock");
        command
    };
    let show = |script: &str| text(acting(&["sh", "-c", script]).output().unwrap());
    assert!(
        show("git var GIT_AUTHOR_IDENT; git var GIT_COMMITTER_IDENT")
            .matches("<a@acme.dev>")
            .count()
            == 2
    );

    let password = |host: &str| {
        let ask = format!("protocol=https\nhost={host}\n\n");
        text(feed(acting(&["git", "credential", "fill"]), &ask))
    };
    let before = [password("github.com"), password("example.com")].concat();
    assert!(!before.contains("password="), "{before}");
    let state = home.join("config/spool/accounts/work");
    fs::write(
        state.join("gh/hosts.yml"),
        "github.com:\n    user: someone\n",
    )
    .unwrap();
    assert!(password("github.com").contains("password=from-gh"));
    // `gh auth login` sets Git up for the whole computer unless Git asks gh.
    assert!(show("git config credential.https://github.com.helper").starts_with("!gh "));

    // Shared keys of other services come along, but not a sign-in to a tool.
    keep(home, &["GITHUB_TOKEN"], "ghp-of-somebody");
    keep(home, &["XAI_API_KEY"], KEY);
    let seen = show("env");
    assert!(seen.contains("XAI_API_KEY=spool-"));
    assert!(seen.contains("DOCKER_HOST=unix:///my.sock"));
    assert!(!seen.contains("GITHUB_TOKEN="), "{seen}");
    assert!(!seen.contains("npm-mine") && !seen.contains("/home/me/.npmrc"));
    assert!(!seen.contains("DOCKER_AUTH_CONFIG"));
    let google = "GOOGLE_APPLICATION_CREDENTIALS=";
    let google = seen.lines().find_map(|l| l.strip_prefix(google)).unwrap();
    assert!(Path::new(google).starts_with(&state) && !Path::new(google).exists());
    // Without an entry of its own docker uses the keychain, for everybody.
    let docker: Value =
        serde_json::from_slice(&fs::read(state.join("docker/config.json")).unwrap()).unwrap();
    assert!(!docker["auths"].as_object().unwrap().is_empty());
    assert_eq!(
        docker["cliPluginsExtraDirs"],
        json!([home.join(".docker/cli-plugins")])
    );
}

/// A server that lets nobody in and writes down who asked.
fn doorkeeper() -> (u16, std::sync::mpsc::Receiver<String>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let (says, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for client in server.incoming() {
            let mut client = client.unwrap();
            let lines = BufReader::new(&client).lines().map_while(Result::ok);
            let head: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
            // Before the answer, because whoever asked ends with that.
            if says.send(head.join("\n")).is_err() {
                return;
            }
            let _ = client.write_all(
                b"HTTP/1.1 401 No\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (port, heard)
}

#[test]
fn git_takes_no_password_from_files_and_settings_outside_the_account() {
    let (port, heard) = doorkeeper();
    let place = format!("http://localhost:{port}/");
    let (mine, work) = ("Basic bWU6bWluZQ==", "Basic d29yazp3b3Jr");
    // Each has the password of somebody else, in one of the ways Git knows.
    for (way, settings) in [
        ("a netrc file", String::new()),
        (
            "a netrc file and a setting for one address",
            format!("[http \"{place}\"]\n emptyAuth = false\n"),
        ),
        (
            "an address in place of another",
            format!(
                "[url \"http://me:mine@localhost:{port}/\"]\n insteadOf = {place}\n insteadOf = \"mine:\"\n pushInsteadOf = {place}\n"
            ),
        ),
        (
            "a header for one address",
            format!("[http \"{place}\"]\n extraHeader = Authorization: {mine}\n"),
        ),
        (
            "a header for all",
            format!("[http]\n extraHeader = Authorization: {mine}\n"),
        ),
        ("a cookie", "[http]\n cookieFile = ~/cookies\n".to_owned()),
        (
            "a helper for one address",
            format!(
                "[credential \"{place}\"]\n helper = \"!echo username=me; echo password=mine;:\"\n"
            ),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::write(home.join(".gitconfig"), settings).unwrap();
        fs::write(
            home.join("cookies"),
            "localhost\tFALSE\t/\tFALSE\t0\tid\tmine\n",
        )
        .unwrap();
        if way.starts_with("a netrc") {
            let netrc = "machine localhost login me password mine\n";
            fs::write(home.join(".netrc"), netrc).unwrap();
        }
        let asked = |mut command: Command| {
            command
                .current_dir(home)
                .env_clear()
                .env("XDG_CONFIG_HOME", home.join("config"))
                .env("PATH", std::env::var("PATH").unwrap())
                .env("HOME", home)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0");
            let said = text(command.output().unwrap());
            (heard.try_iter().collect::<Vec<_>>().join("\n"), said)
        };
        let git = |args: &[&str]| {
            let mut command = Command::new("git");
            command.args(args);
            command
        };
        let origin = format!("{place}acme/site.git");
        asked(git(&["init", "-q"]));
        asked(git(&["remote", "add", "origin", &origin]));
        asked(spool(home, &["account", "add", "work", "--owner", "acme"]));
        let is_mine = |seen: &str| seen.contains(mine) || seen.contains("id=mine");
        // Without an account it goes there, so this test would see it.
        let (seen, said) = asked(git(&["fetch"]));
        assert!(is_mine(&seen), "{way}: {seen}\n{said}");
        let (seen, said) = asked(spool(home, &["as", "--", "git", "fetch"]));
        assert!(seen.contains("GET /acme/site.git"), "{way}: {seen}\n{said}");
        assert!(!is_mine(&seen), "{way}: {seen}\n{said}");
        assert!(!said.contains("mine"), "{way}: {said}");
        let (_, said) = asked(spool(
            home,
            &["as", "--", "git", "remote", "get-url", "--push", "origin"],
        ));
        assert_eq!(said.trim(), origin, "{way}");
        // The one of the account still does.
        let helper = "credential.helper=!echo username=work; echo password=work;:";
        let mut fetch = vec!["as", "--", "git", "-c", helper, "fetch", &origin];
        if way.starts_with("an address") {
            // A short name for the place goes on to work, without the password.
            fetch[6] = "mine:acme/site.git";
        }
        let (seen, said) = asked(spool(home, &fetch));
        assert!(seen.contains("GET /acme/site.git"), "{way}: {seen}\n{said}");
        assert!(
            seen.contains(work) && !is_mine(&seen),
            "{way}: {seen}\n{said}"
        );
    }
}

#[test]
fn an_account_works_on_a_computer_without_git() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let add = ["account", "add", "work", "--owner", "acme"];
    good(spool(home, &add).output().unwrap());
    let mut command = spool(home, &["as", "work", "--", "/bin/sh", "-c", "echo here"]);
    command.env("PATH", home).env("HOME", home);
    assert_eq!(text(command.output().unwrap()), "here\n");
}

#[test]
fn an_account_added_again_unchanged_writes_no_list() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let list = home.join("config/spool/accounts.json");
    // Each write puts a new file in place of the old one.
    let inode = || fs::metadata(&list).map(|m| m.ino()).ok();
    let writes = |owner: &str| {
        let before = inode();
        let add = ["account", "add", "work", "--owner", owner];
        good(spool(home, &add).output().unwrap());
        inode() != before
    };
    assert_eq!(
        [writes("acme"), writes("acme"), writes("acme")],
        [true, false, false]
    );
    // A real change is still kept.
    assert!(writes("acme2"));
    let all = good(spool(home, &["account", "list"]).output().unwrap());
    assert_eq!(all["accounts"][0]["owners"], json!(["acme2"]));
}

#[test]
fn an_account_says_which_tools_have_a_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    good(
        spool(home, &["account", "add", "work", "--owner", "acme"])
            .output()
            .unwrap(),
    );
    let signed_in = || {
        let list = good(spool(home, &["account", "list"]).output().unwrap());
        list["accounts"][0]["signed_in"].clone()
    };
    assert_eq!(signed_in(), json!([]));
    // What is there before anybody signs in, or after they signed out.
    let run = ["as", "work", "--", "true"];
    assert!(spool(home, &run).status().unwrap().success());
    let state = home.join("config/spool/accounts/work");
    let write = |file: &str, text: &str| {
        let file = state.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let gcloud = "gcloud/configurations/config_default";
    write("gh/hosts.yml", "{}\n");
    write("aws/config", "[default]\nregion = eu-west-1\n");
    write("azure/azureProfile.json", r#"{"subscriptions": []}"#);
    write(gcloud, "[auth]\nimpersonate_service_account = a@b.dev\n");
    write("kube/config", "contexts: null\ncurrent-context: \"\"\n");
    write("npm/npmrc", "registry=https://npm.acme.dev/\n");
    assert_eq!(signed_in(), json!([]));
    write(
        "gh/hosts.yml",
        "github.com:\n    users:\n        a:\n    user: a\n",
    );
    write(
        "aws/config",
        "[default]\nlogin_session = arn:aws:iam::1:user/a\n",
    );
    write("aws/credentials", "[default]\naws_access_key_id = AKIA\n");
    write(
        "azure/azureProfile.json",
        r#"{"subscriptions": [{"tenantId": "1"}]}"#,
    );
    write(
        "docker/config.json",
        r#"{"auths": {"ghcr.io": {"auth": "YTpi"}}}"#,
    );
    write(gcloud, "[core]\naccount = a@b.dev\n");
    write(
        "kube/config",
        "contexts:\n- context:\n    cluster: a\n  name: a\n",
    );
    write("npm/npmrc", "//registry.npmjs.org/:_authToken=npm_a\n");
    assert_eq!(
        signed_in(),
        json!(["gh", "aws", "az", "docker", "gcloud", "kubectl", "npm"])
    );
}

#[test]
fn a_repository_that_is_unclear_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(home).output();
        assert!(out.unwrap().status.success());
    };
    for (name, owner) in [("work", "acme"), ("home", "me")] {
        let add = ["account", "add", name, "--owner", owner];
        good(spool(home, &add).output().unwrap());
    }
    let acting = |args: &[&str]| spool(home, &[&["as"], args].concat()).output().unwrap();
    // Not a repository, so there is nothing to be wrong about.
    assert!(acting(&["home", "--", "true"]).status.success());
    // The remote may have another name than origin.
    git(&["init", "-q"]);
    git(&["remote", "add", "upstream", "git@github.com:acme/site.git"]);
    assert_eq!(good(acting(&[]))["account"], "work");
    assert!(text(acting(&["home", "--", "true"])).contains("for the account work"));
    git(&["remote", "add", "fork", "git@github.com:me/site.git"]);
    assert!(text(acting(&["home", "--", "true"])).contains("called origin"));
    git(&["remote", "rename", "fork", "origin"]);
    assert_eq!(good(acting(&[]))["account"], "home");
    // Git cannot read it, so nobody knows whose it is.
    fs::write(home.join(".git/config"), "[broken").unwrap();
    assert!(text(acting(&["home", "--", "true"])).contains("cannot read"));
}

#[test]
fn an_ssh_key_that_is_gone_is_not_replaced_by_another() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let key = home.join("work key");
    fs::write(&key, "").unwrap();
    let path = key.to_str().unwrap();
    let add = [
        "account",
        "add",
        "work",
        "--owner",
        "acme",
        "--ssh-key",
        path,
    ];
    good(spool(home, &add).output().unwrap());
    let run = ["as", "work", "--", "sh", "-c", "echo $GIT_SSH_COMMAND"];
    let run = || text(spool(home, &run).output().unwrap());
    // A connection that is still open belongs to whoever opened it.
    assert!(run().contains("ControlPath=none"));
    let account = || {
        let list = good(spool(home, &["account", "list"]).output().unwrap());
        list["accounts"][0].clone()
    };
    assert_eq!(account()["problem"], Value::Null);
    fs::remove_file(&key).unwrap();
    assert!(run().contains("cannot find"));
    let problem = account()["problem"].as_str().unwrap().to_owned();
    assert!(problem.starts_with("cannot find ") && problem.ends_with("work key"));
    // A change to one thing leaves the others alone. An empty one goes away.
    let change = |more: &[&str]| {
        let add = [&["account", "add", "work", "--owner", "acme"], more].concat();
        good(spool(home, &add).output().unwrap());
        (account()["email"].clone(), account()["ssh_key"].is_null())
    };
    assert_eq!(change(&["--email", "a@b.dev"]), (json!("a@b.dev"), false));
    assert_eq!(change(&["--ssh-key", ""]), (json!("a@b.dev"), true));
    assert_eq!(change(&["--email", ""]), (Value::Null, true));
    assert_eq!(account()["problem"], Value::Null);
}

#[test]
fn a_pasted_http_address_keeps_only_its_host() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let added = keep(
        home,
        &["LOCAL_KEY", "--for", "http://localhost:8124/v1"],
        KEY,
    );
    assert_eq!(added["hosts"], json!(["localhost:8124"]));
}

#[test]
fn an_author_email_in_git_settings_does_not_replace_the_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    for args in [
        &["init", "-q"][..],
        &["config", "user.name", "Me"],
        &["config", "author.email", "me@home.dev"],
        &["config", "committer.email", "me@home.dev"],
    ] {
        let out = Command::new("git").args(args).current_dir(home).output();
        assert!(out.unwrap().status.success());
    }
    let add = [
        "account",
        "add",
        "work",
        "--owner",
        "acme",
        "--email",
        "a@acme.dev",
    ];
    good(spool(home, &add).output().unwrap());
    let show = "git var GIT_AUTHOR_IDENT; git var GIT_COMMITTER_IDENT";
    let run = ["as", "work", "--", "sh", "-c", show];
    let shown = text(spool(home, &run).output().unwrap());
    assert_eq!(shown.matches("<a@acme.dev>").count(), 2, "{shown}");
}

#[test]
fn an_ambient_git_ssh_command_does_not_reach_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    good(
        spool(home, &["account", "add", "work", "--owner", "acme"])
            .output()
            .unwrap(),
    );
    let mut command = spool(
        home,
        &[
            "as",
            "work",
            "--",
            "sh",
            "-c",
            "echo \"[$GIT_SSH][$GIT_SSH_COMMAND]\"",
        ],
    );
    command
        .env("GIT_SSH", "/tmp/other-ssh")
        .env("GIT_SSH_COMMAND", "ssh -i /tmp/other-key");
    assert_eq!(text(command.output().unwrap()), "[][]\n");
}

#[test]
fn ambient_git_config_entries_do_not_reach_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    good(
        spool(home, &["account", "add", "work", "--owner", "acme"])
            .output()
            .unwrap(),
    );
    let mut command = spool(
        home,
        &[
            "as",
            "work",
            "--",
            "sh",
            "-c",
            "echo \"[$GIT_CONFIG_KEY_2][$GIT_CONFIG_VALUE_2]\"",
        ],
    );
    command
        .env("HOME", home)
        .env("GIT_CONFIG_COUNT", "3")
        .env("GIT_CONFIG_KEY_2", "http.extraHeader")
        .env("GIT_CONFIG_VALUE_2", "Authorization: Basic secret");
    assert_eq!(text(command.output().unwrap()), "[][]\n");
}

#[test]
fn a_folder_is_not_accepted_as_an_ssh_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let add = [
        "account",
        "add",
        "work",
        "--owner",
        "acme",
        "--ssh-key",
        home.to_str().unwrap(),
    ];
    let out = spool(home, &add).output().unwrap();
    assert!(!out.status.success());
    assert!(text(out).contains("expected an SSH key file"));
}

#[test]
fn a_repeated_unknown_key_is_listed_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let lines: String = (0..20).map(|i| format!("ACME_TOKEN=val-{i}\n")).collect();
    fs::write(&file, lines).unwrap();
    let out = good(spool(home, &["vault", "import", ".env"]).output().unwrap());
    assert_eq!(out["needs_a_host"], json!(["ACME_TOKEN"]));
}

#[test]
fn a_comment_right_after_equals_is_not_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let file = home.join(".env");
    let before = format!(
        "OPENAI_API_KEY={KEY}\nOPENAI_API_KEY=#required\nXAI_API_KEY=#required\nACME_TOKEN=# ask Ann\n"
    );
    fs::write(&file, &before).unwrap();
    let out = good(
        spool(home, &["vault", "import", ".env", "--clean"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        out,
        json!({"kept": ["OPENAI_API_KEY"], "already_different": [], "needs_a_host": [], "cleaned": true})
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        before.replace(KEY, "kept-in-spool-vault")
    );
    assert!(holding(&home.join("config"), "#required").is_empty());
}

#[test]
fn a_repository_of_somebody_else_is_read_when_this_person_trusts_it() {
    let dir = tempfile::tempdir().unwrap();
    let home = &dir.path().canonicalize().unwrap();
    let site = home.join("site");
    fs::create_dir(&site).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(&site).output();
        assert!(out.unwrap().status.success());
    };
    git(&["init", "-q"]);
    // Behind a link it can belong to somebody else, whoever owns the link.
    fs::rename(site.join(".git"), home.join("data")).unwrap();
    symlink("../data", site.join(".git")).unwrap();
    git(&["remote", "add", "origin", "git@github.com:Acme/site.git"]);
    let add = ["account", "add", "work", "--owner", "acme"];
    good(spool(home, &add).output().unwrap());

    // Git's own tests say with this that a folder belongs to somebody else.
    let real = Command::new("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.unwrap().stdout).unwrap();
    let other = format!(
        "#!/bin/sh\nGIT_TEST_ASSUME_DIFFERENT_OWNER=1 exec {} \"$@\"\n",
        real.trim()
    );
    fs::create_dir(home.join("bin")).unwrap();
    fs::write(home.join("bin/git"), other).unwrap();
    fs::set_permissions(home.join("bin/git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        home.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let asked = |trusts: &str| {
        fs::write(home.join(".gitconfig"), trusts).unwrap();
        let mut command = spool(home, &["as", "--", "echo", "it is read"]);
        command
            .current_dir(&site)
            .env("HOME", home)
            .env("PATH", &path)
            // Those of the computer that runs this test say nothing here.
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL");
        text(command.output().unwrap())
    };
    let refused = "Git cannot read this repository";
    assert!(asked("").contains(refused));
    // A repository cannot say so of itself, and another folder is not this one.
    git(&["config", "safe.directory", "*"]);
    assert!(asked("[safe]\n\tdirectory = ~/other\n").contains(refused));
    for trusts in ["~/site", "*"] {
        let said = asked(&format!("[safe]\n\tdirectory = {trusts}\n"));
        assert_eq!(said, "it is read\n", "{trusts}");
    }
    // Whoever takes it back means it.
    let back = "[safe]\n\tdirectory = *\n\tdirectory =\n";
    assert!(asked(back).contains(refused));

    // Only root can give a folder to somebody else.
    fs::remove_file(site.join(".git")).unwrap();
    fs::rename(home.join("data"), site.join(".git")).unwrap();
    if std::os::unix::fs::chown(&site, Some(65534), None).is_ok() {
        fs::remove_file(home.join("bin/git")).unwrap();
        assert!(asked("").contains(refused));
        assert_eq!(asked("[safe]\n\tdirectory = ~/site\n"), "it is read\n");
    }
}

/// A version manager is one program behind many links, and the name of the link says
/// which of its tools is meant.
#[test]
fn python_can_be_a_link_of_a_version_manager() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    keep(home, &["OPENAI_API_KEY"], KEY);
    let real = Command::new("sh")
        .args(["-c", "command -v python3"])
        .output();
    let real = String::from_utf8(real.unwrap().stdout).unwrap();
    let manager = format!(
        "#!/bin/sh\n[ \"${{0##*/}}\" = python3 ] && exec {} \"$@\"\nexit 2\n",
        real.trim()
    );
    let tool = home.join("manager");
    fs::write(&tool, manager).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let shims = home.join("shims");
    fs::create_dir(&shims).unwrap();
    symlink("../manager", shims.join("python3")).unwrap();
    let path = format!("{}:{}", shims.display(), std::env::var("PATH").unwrap());
    let run = || {
        let mut command = spool(home, &["vault", "run", "--", "echo", "it runs"]);
        text(command.env("PATH", &path).output().unwrap())
    };
    assert_eq!(run(), "it runs\n");
    // One that is no Python is named.
    fs::write(&tool, "#!/bin/sh\nexit 2\n").unwrap();
    let said = run();
    let named = format!("did not start with {}", shims.join("python3").display());
    assert!(said.contains(&named), "{said}");
}

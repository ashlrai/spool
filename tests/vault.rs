//! Keys and accounts, end to end, in a folder of their own.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const KEY: &str = "sk-real-0123456789";

fn spool(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_spool"));
    command
        .args(args)
        .current_dir(home)
        .env("XDG_CONFIG_HOME", home.join("config"));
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
from http.server import *
class S(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        ok = self.headers["Authorization"] == "Bearer {KEY}"
        self.send_response(200 if ok else 403); self.end_headers()
        self.wfile.write(b"welcome {KEY}" if ok else b"who are you")
s = HTTPServer(("127.0.0.1", 0), S); print(s.server_port, flush=True); s.serve_forever()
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
    let list = good(spool(home, &["vault", "list"]).output().unwrap());
    assert_eq!(list["keys"][0]["hosts"], json!([host]));
    assert_eq!(list["keys"][0]["given"], "stand_in");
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

    good(
        spool(home, &["vault", "remove", "MY_KEY"])
            .output()
            .unwrap(),
    );
    assert!(holding(&home.join("config"), KEY).is_empty());
    let gone = spool(home, &["vault", "run", "--with", "MY_KEY", "--", "true"])
        .output()
        .unwrap();
    assert!(text(gone).contains("there is no key called MY_KEY"));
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
    // Only by name, because a program can do anything with it.
    assert_eq!(run(&[]), "0027\na b\n\n");
    assert_eq!(
        run(&["--with", "DEPLOY_KEY"]),
        "0027\na [DEPLOY_KEY] b\n[DEPLOY_KEY]\n"
    );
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

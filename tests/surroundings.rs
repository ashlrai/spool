#![cfg(unix)]
//! What Spool gets from whoever starts it: a web proxy, a low limit, an empty variable or a
//! temporary folder that goes away. None of it is rare, and each once stopped a check or a shift.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, SystemTime},
};

struct Place(tempfile::TempDir);

impl Place {
    /// A project with one check, and a factory with one agent and two jobs.
    fn new(project: &str, check: &str, agent: &str) -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        for name in ["home", "tmp", "bin", "pool", project] {
            fs::create_dir(place.path(name)).unwrap();
        }
        let app = place.path(project);
        let group = json!({"id":"c","run":["sh","-c",check],"needs":["*.txt"],"env":["LOG"]});
        let checks = json!({"version":1,"groups":[group]}).to_string();
        fs::write(app.join("checks.json"), checks).unwrap();
        fs::write(app.join("a.txt"), "a").unwrap();
        let git = |args: &[&str]| {
            let own = ["-c", "user.name=T", "-c", "user.email=t@localhost"];
            let git = Command::new("git")
                .current_dir(&app)
                .args(own)
                .args(args)
                .output();
            assert!(git.unwrap().status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "Start"]);

        let answer = r#"cat > /dev/null; echo '{"brief":"","edits":{"code":"fixed"}}'; "#;
        let pool = json!({"version":1,"default":"only","actions":{"only":{"writer":"only"}},
            "groups":{"plan":{"billing":"subscription","slots":1,"limit":9}},
            "resources":{"only":{"group":"plan","units":1,"context_bytes":8192,"env":["LOG"],
                "command":["sh","-c",format!("{answer}{agent}")]}}});
        fs::write(place.path("pool/pool.json"), pool.to_string()).unwrap();
        fs::write(place.path("pool/code"), "broken").unwrap();
        let mission = json!({"version":1,"family":"fix","goal":"fix it","root":".","files":["code"],
            "writable":["code"],"verify":["grep","-qx","fixed","code"],"budget":1,"timeout_ms":20000});
        fs::write(place.path("pool/job.json"), mission.to_string()).unwrap();
        place
    }

    /// The real path. On a Mac it starts with /private.
    fn path(&self, name: &str) -> PathBuf {
        self.0.path().canonicalize().unwrap().join(name)
    }

    fn command(&self, program: &str, dir: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(self.path(dir))
            .env("HOME", self.path("home"))
            .env("TMPDIR", self.path("tmp"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("LOG", self.path("log"))
            .stdin(Stdio::null());
        command
    }

    fn spool(&self, dir: &str, args: &[&str]) -> Command {
        self.command(env!("CARGO_BIN_EXE_spool"), dir, args)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.path("log")).unwrap_or_default()
    }

    fn script(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn said(out: Output) -> Value {
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{told}");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{told}"))
}

#[test]
fn an_empty_or_relative_settings_folder_is_none() {
    for value in ["", "cache"] {
        let place = Place::new("app", "true", "");
        let mut check = place.spool("app", &["check"]);
        check
            .env("XDG_CONFIG_HOME", value)
            .env("XDG_CACHE_HOME", value);
        assert_eq!(said(check.output().unwrap())["status"], "passed");
        let usual = match cfg!(target_os = "macos") {
            true => "home/Library/Caches/spool",
            false => "home/.cache/spool",
        };
        assert!(place.path(usual).is_dir());
        // Spool's own folder would be the project, and what is in there would be committed.
        let left: Vec<_> = fs::read_dir(place.path("app")).unwrap().flatten().collect();
        let mut left: Vec<_> = left.iter().map(|item| item.file_name()).collect();
        left.sort();
        assert_eq!(left, [".git", "a.txt", "checks.json"]);
    }
}

#[test]
fn a_low_limit_and_an_ignored_signal_of_whoever_starts_it_do_not_count() {
    let place = Place::new("app", "ulimit -Sn > \"$LOG\"", "");
    // The first of them goes on to all that the shell starts.
    let script = "trap '' CHLD; ulimit -Sn 200; exec \"$0\" check";
    let mut shell = place.command("sh", "app", &["-c", script, env!("CARGO_BIN_EXE_spool")]);
    assert_eq!(said(shell.output().unwrap())["status"], "passed");
    let limit = place.log().trim().parse();
    assert!(
        limit.is_ok_and(|files: u64| files > 1000),
        "{}",
        place.log()
    );
}

#[test]
fn a_folder_with_a_colon_in_its_name_is_one_folder() {
    let place = Place::new("Shop:\"2026", "true", "");
    let app = "Shop:\"2026";
    // Files that Git has known for long are not read again, so they have to be found in there.
    let before = SystemTime::now() - Duration::from_secs(3600);
    for file in ["a.txt", "checks.json"] {
        let file = fs::File::options()
            .append(true)
            .open(place.path(app).join(file));
        file.unwrap().set_modified(before).unwrap();
    }
    let mut git = place.command("git", app, &["update-index", "-q", "--refresh"]);
    assert!(git.status().unwrap().success());
    let done = said(place.spool(app, &["check"]).output().unwrap());
    assert_eq!(
        (&done["status"], &done["ran"]),
        (&json!("passed"), &json!(1))
    );
    let since = said(
        place
            .spool(app, &["check", "--since", "HEAD"])
            .output()
            .unwrap(),
    );
    assert_eq!(since["status"], "passed");
}

#[test]
fn a_shift_goes_on_when_its_temporary_folder_is_gone() {
    // The first call takes it along, as the end of a nix-shell or of a job on a cluster does.
    let agent = "echo call >> \"$LOG\"; rm -rf \"$(dirname \"$LOG\")/tmp\"";
    let place = Place::new("app", "true", agent);
    for id in ["one", "two"] {
        said(
            place
                .spool("pool", &["queue", "add", "job.json", "--id", id])
                .output()
                .unwrap(),
        );
    }
    let work = ["queue", "work", "--all-in", "--allow-sleep"];
    let done = said(place.spool("pool", &work).output().unwrap());
    assert!(!place.path("tmp").exists());
    assert_eq!(done["counts"], json!({"verified":2}), "{done}");
    assert_eq!(place.log().lines().count(), 2);
}

#[test]
fn an_agent_hears_how_this_computer_reaches_the_internet() {
    let agent =
        "echo \"$HTTPS_PROXY|$NO_PROXY|$NODE_EXTRA_CA_CERTS|$HTTP_PROXY|$OTHER\" > \"$LOG\"";
    let place = Place::new("app", "true", agent);
    let mut run = place.spool(
        "pool",
        &["run", "job.json", "--id", "one", "--allow", "subscription"],
    );
    run.env("HTTPS_PROXY", "http://proxy.example:3128")
        .env("NO_PROXY", "localhost")
        .env("NODE_EXTRA_CA_CERTS", "/etc/company.pem")
        .env("HTTP_PROXY", "http://proxy.example:3128")
        .env("OTHER", "stays here");
    assert_eq!(said(run.output().unwrap())["status"], "verified");
    let told = "http://proxy.example:3128|localhost|/etc/company.pem||\n";
    assert_eq!(place.log(), told, "only what it needs for that");
}

/// A check can install packages first. Behind a proxy it then refused each right answer.
#[test]
fn a_check_hears_it_too_unless_it_runs_in_a_sandbox() {
    for (inside, told) in [
        (
            None,
            "http://proxy.example:3128|localhost|/etc/company.pem|/etc/pip.pem||",
        ),
        (Some(json!(["env"])), "|||||"),
    ] {
        let place = Place::new("app", "true", "");
        let log = place.path("log");
        let asks = "$HTTPS_PROXY|$NO_PROXY|$NODE_EXTRA_CA_CERTS|$PIP_CERT|$HTTP_PROXY|$OTHER";
        let check = format!("echo \"{asks}\" > {log:?}; grep -qx fixed code");
        let edit = |name: &str, key: &str, value: Value| {
            let file = place.path("pool").join(name);
            let mut all: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            all[key] = value;
            fs::write(file, all.to_string()).unwrap();
        };
        edit("job.json", "verify", json!(["sh", "-c", check]));
        if let Some(inside) = inside {
            edit("pool.json", "check_inside", inside);
        }
        let mut run = place.spool(
            "pool",
            &["run", "job.json", "--id", "one", "--allow", "subscription"],
        );
        run.env("HTTPS_PROXY", "http://proxy.example:3128")
            .env("NO_PROXY", "localhost")
            .env("NODE_EXTRA_CA_CERTS", "/etc/company.pem")
            .env("PIP_CERT", "/etc/pip.pem")
            .env("HTTP_PROXY", "http://proxy.example:3128")
            .env("OTHER", "stays here");
        assert_eq!(said(run.output().unwrap())["status"], "verified");
        assert_eq!(place.log().trim(), told);
    }
}

#[test]
fn the_list_of_models_of_a_provider_comes_through_the_proxy() {
    let place = Place::new("app", "true", "");
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let here = proxy.local_addr().unwrap();
    let asked = std::thread::spawn(move || {
        let (line, _) = proxy.accept().unwrap();
        let mut first = String::new();
        BufReader::new(line).read_line(&mut first).unwrap();
        first
    });
    let path = std::env::var_os("PATH").unwrap();
    let python = std::env::split_paths(&path).map(|dir| dir.join("python3"));
    let python = python.into_iter().find(|file| file.is_file()).unwrap();
    std::os::unix::fs::symlink(python, place.path("bin/python3")).unwrap();
    // No tool of whoever runs this is asked.
    let mut run = place.spool("pool", &["providers", "--refresh", "--cloud"]);
    run.env("PATH", place.path("bin"))
        .env("GROK_BUILD_API_KEY", "made-up-secret")
        .env("HTTPS_PROXY", format!("http://{here}"))
        .env_remove("https_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    said(run.output().unwrap());
    // If nobody has asked it, this ends the wait.
    let _ = TcpStream::connect(here);
    assert!(asked.join().unwrap().starts_with("CONNECT "));
}

#[test]
fn a_python_of_a_version_manager_finds_its_real_one() {
    let place = Place::new("app", "true", "");
    let path = std::env::var_os("PATH").unwrap();
    let python = std::env::split_paths(&path).map(|dir| dir.join("python3"));
    let python = python.into_iter().find(|file| file.is_file()).unwrap();
    place.script("bin/python3", "#!/bin/sh\nexec the-real-python \"$@\"\n");
    let real = format!(
        "#!/bin/sh\n[ -d \"$HOME\" ] && exec '{}' \"$@\"\n",
        python.display()
    );
    place.script("bin/the-real-python", &real);
    fs::write(
        place.path("plan"),
        json!({"name":"subscription","tier":"SUBSCRIPTION_TIER_PRO"}).to_string(),
    )
    .unwrap();
    let mut asks = place.spool("pool", &["integrations", "--colab-stdin"]);
    let dirs = std::iter::once(place.path("bin")).chain(std::env::split_paths(&path));
    asks.env("PATH", std::env::join_paths(dirs).unwrap())
        .stdin(fs::File::open(place.path("plan")).unwrap());
    let told = said(asks.output().unwrap()).to_string();
    assert!(told.contains("SUBSCRIPTION_TIER_PRO"), "{told}");
}

/// Only such a file names the certificate of a company.
#[test]
fn spools_own_programs_hear_which_certificates_count_and_nothing_else() {
    let place = Place::new("app", "true", "");
    let path = std::env::var_os("PATH").unwrap();
    let python = std::env::split_paths(&path).map(|dir| dir.join("python3"));
    let python = python.into_iter().find(|file| file.is_file()).unwrap();
    let asks = "$SSL_CERT_FILE|$SSL_CERT_DIR|$HTTPS_PROXY|$SSLKEYLOGFILE|$OTHER";
    let script = format!(
        "#!/bin/sh\necho \"{asks}\" > {:?}\nexec {python:?} \"$@\"\n",
        place.path("log")
    );
    place.script("bin/python3", &script);
    fs::write(place.path("plan"), r#"{"name":"subscription"}"#).unwrap();
    let mut asks = place.spool("pool", &["integrations", "--colab-stdin"]);
    let dirs = std::iter::once(place.path("bin")).chain(std::env::split_paths(&path));
    asks.env("PATH", std::env::join_paths(dirs).unwrap())
        .env("SSL_CERT_FILE", "/etc/company.pem")
        .env("SSL_CERT_DIR", "/etc/company")
        .env("HTTPS_PROXY", "http://ann:secret@proxy.example:3128")
        .env("SSLKEYLOGFILE", "/tmp/keys")
        .env("OTHER", "stays here")
        .stdin(fs::File::open(place.path("plan")).unwrap());
    asks.output().unwrap();
    assert_eq!(place.log(), "/etc/company.pem|/etc/company|||\n");
}

#[test]
fn a_reader_that_leaves_early_is_no_error_of_a_trace() {
    let place = Place::new("app", "true", "");
    let mut run = place.spool(
        "pool",
        &["run", "job.json", "--id", "one", "--allow", "subscription"],
    );
    said(run.output().unwrap());
    let mut trace = place.spool("pool", &["trace", "one"]);
    let mut trace = trace.stdout(Stdio::piped()).stderr(Stdio::piped());
    // Nobody reads from this end, so the first line finds a broken pipe.
    let (gone, end) = std::io::pipe().unwrap();
    drop(gone);
    trace = trace.stdout(end);
    let out = trace.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

//! The right account for the repository you are in.
//!
//! Tools like gh, aws and docker act as whoever signed in last on the whole
//! computer. An account here has sign-ins of its own, and the owner of the
//! repository's Git remote decides which account may be used. Nothing has to
//! be switched, and nothing signed in elsewhere leaks in.
use crate::{spec::*, store::*, transport, vault};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Subcommand)]
pub enum Action {
    /// Add an account, or change one.
    Add(Add),
    /// Show your accounts and the repository owners each is for.
    List,
    /// Forget an account and its sign-ins on this computer.
    Remove { name: String },
}

#[derive(Args)]
pub struct Add {
    /// Your name for it, such as work.
    name: String,
    /// A GitHub or GitLab owner this account is for. Repeat for more. Put a
    /// host before it to tell two apart: gitlab.com/acme.
    #[arg(long = "owner", required = true)]
    owners: Vec<String>,
    /// Commit with this address.
    #[arg(long)]
    email: Option<String>,
    /// Reach Git with this SSH key only.
    #[arg(long)]
    ssh_key: Option<PathBuf>,
}

#[derive(Args)]
pub struct As {
    /// The account. Without it, the repository decides.
    name: Option<String>,
    /// The program to run. Without one, shows which account would be used.
    #[arg(last = true)]
    command: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Account {
    owners: Vec<String>,
    email: Option<String>,
    ssh_key: Option<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Accounts {
    version: u8,
    accounts: BTreeMap<String, Account>,
}

/// Where each tool documents that its sign-in can live, below the account.
const TOOLS: &[(&str, &str)] = &[
    ("AWS_CONFIG_FILE", "aws/config"),
    ("AWS_SHARED_CREDENTIALS_FILE", "aws/credentials"),
    ("AZURE_CONFIG_DIR", "azure"),
    ("CLOUDSDK_CONFIG", "gcloud"),
    ("DOCKER_CONFIG", "docker"),
    ("GH_CONFIG_DIR", "gh"),
    ("GLAB_CONFIG_DIR", "glab"),
    ("KUBECONFIG", "kube/config"),
    ("NPM_CONFIG_USERCONFIG", "npm/npmrc"),
];

/// Variables that would quietly sign a tool in as somebody else.
fn ambient(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    vault::secretive(&name)
        || [
            "AWS_",
            "AZURE_",
            "CLOUDSDK_",
            "DOCKER_",
            "GH_",
            "GITHUB_",
            "GITLAB_",
            "GOOGLE_",
            "SUPABASE_",
            "VERCEL_",
        ]
        .iter()
        .any(|start| name.starts_with(start))
        || name == "KUBECONFIG"
}

/// The host and owner in a Git address, such as github.com and ashlrai.
fn owner(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some(("file", _)) => return None,
        Some((_, rest)) => rest.to_owned(),
        // git@host:owner/repo. A plain folder has no colon before its slash.
        None => {
            let (host, path) = url.split_once(':')?;
            (!host.contains('/')).then(|| format!("{host}/{path}"))?
        }
    };
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = parts.next()?.rsplit('@').next()?.split(':').next()?;
    let owner = parts.next()?;
    parts.next()?;
    Some((host.to_ascii_lowercase(), owner.to_ascii_lowercase()))
}

impl Account {
    fn covers(&self, (host, owner): &(String, String)) -> bool {
        self.owners.iter().any(|o| match o.split_once('/') {
            Some((h, o)) => h == host && o == owner,
            None => o == owner,
        })
    }
}

fn load() -> Result<Accounts> {
    let path = home()?.join("accounts.json");
    if !path.exists() {
        return Ok(Accounts {
            version: 1,
            ..Accounts::default()
        });
    }
    let accounts: Accounts = read(&path)?;
    ensure!(
        accounts.version == 1,
        "a newer Spool made these accounts. Update Spool to use them"
    );
    Ok(accounts)
}

fn edit<T>(change: impl FnOnce(&mut Accounts, &Path) -> Result<T>) -> Result<T> {
    let home = home()?;
    fs::create_dir_all(&home)?;
    let _held = lock(&home.join("accounts.lock"))?;
    let mut accounts = load()?;
    let done = change(&mut accounts, &home.join("accounts"))?;
    save(&home.join("accounts.json"), &accounts)?;
    Ok(done)
}

/// The owner of this repository's origin, if there is one.
fn here() -> Option<(String, String)> {
    at(&std::env::current_dir().ok()?)
}
fn at(dir: &Path) -> Option<(String, String)> {
    let command = transport::project_command(dir, &["remote", "get-url", "origin"]).ok()?;
    let out = transport::run(command, &[], 10_000, 1 << 14).ok()?;
    owner(std::str::from_utf8(&out.stdout).ok()?)
}

/// Whether an account was added for the owner of this repository.
pub(crate) fn covers(dir: &Path) -> bool {
    let owner = at(dir);
    load().is_ok_and(|a| choose(&a, None, owner.as_ref()).is_ok())
}

/// The account to use. Anything unclear is refused, never guessed.
fn choose<'a>(
    accounts: &'a Accounts,
    name: Option<&'a str>,
    repo: Option<&(String, String)>,
) -> Result<&'a str> {
    let covering: Vec<&str> = accounts
        .accounts
        .iter()
        .filter(|(_, a)| repo.is_some_and(|r| a.covers(r)))
        .map(|(n, _)| n.as_str())
        .collect();
    if let Some(name) = name {
        let account = accounts.accounts.get(name);
        let account = account.with_context(|| {
            format!("there is no account called {name}. Add it with: spool account add {name} --owner OWNER")
        })?;
        if let Some(repo) = repo.filter(|r| !account.covers(r)) {
            let whose = match covering.first() {
                Some(other) => format!(" That is for the account {other}."),
                None => String::new(),
            };
            bail!(
                "this repository belongs to {}, and the account {name} is not for it.{whose}",
                repo.1
            );
        }
        return Ok(name);
    }
    match (covering.as_slice(), repo) {
        ([one], _) => Ok(one),
        (_, None) => bail!(
            "this folder has no Git remote to choose an account by. Name one: spool as NAME -- COMMAND"
        ),
        ([], Some(repo)) => bail!(
            "no account is for {}. Add one with: spool account add NAME --owner {}",
            repo.1,
            repo.1
        ),
        (many, Some(repo)) => bail!(
            "{} accounts are for {}. Name one: {}",
            many.len(),
            repo.1,
            many.join(", ")
        ),
    }
}

pub fn act(options: As) -> Result<Value> {
    let accounts = load()?;
    let repo = here();
    let name = choose(&accounts, options.name.as_deref(), repo.as_ref())?;
    let account = &accounts.accounts[name];
    let Some(program) = options.command.first() else {
        return Ok(json!({"account": name, "owners": account.owners,
            "repository_owner": repo.map(|r| r.1)}));
    };
    let base = home()?.join("accounts").join(name);
    let mut command = Command::new(program);
    command.args(&options.command[1..]);
    for (key, _) in std::env::vars_os() {
        if key.to_str().is_none_or(ambient) {
            command.env_remove(key);
        }
    }
    for (variable, path) in TOOLS {
        let path = base.join(path);
        // A path with a file name needs its folder first.
        let dir = if path
            .file_name()
            .is_some_and(|n| n != "config" && n != "credentials" && n != "npmrc")
        {
            &path
        } else {
            path.parent().unwrap()
        };
        fs::create_dir_all(dir)?;
        command.env(variable, path);
    }
    // Git asks this account's gh for a password, not the computer's keychain.
    let mut git = vec![
        ("credential.helper", String::new()),
        (
            "credential.https://github.com.helper",
            "!gh auth git-credential".to_owned(),
        ),
    ];
    if let Some(email) = &account.email {
        git.push(("user.email", email.clone()));
    }
    command.env("GIT_CONFIG_COUNT", git.len().to_string());
    for (i, (key, value)) in git.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{i}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    if let Some(key) = &account.ssh_key {
        let key = key.to_str().context("expected a UTF-8 path")?;
        command.env(
            "GIT_SSH_COMMAND",
            format!("ssh -o IdentitiesOnly=yes -o IdentityAgent=none -i '{key}'"),
        );
    }
    command.env("SPOOL_ACCOUNT", name);
    vault::Loan::new(&[], Some(name))?.run(command)
}

pub fn run(action: Action) -> Result<Value> {
    match action {
        Action::Add(add) => {
            identifier(&add.name)?;
            let owners: Vec<String> = add
                .owners
                .iter()
                .map(|o| o.trim().to_ascii_lowercase())
                .collect();
            ensure!(
                owners.iter().all(|o| !o.is_empty()
                    && o.split('/').count() <= 2
                    && o.split('/').all(|p| !p.is_empty()
                        && p.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))),
                "expected an owner, such as ashlrai or gitlab.com/acme"
            );
            let ssh_key = add
                .ssh_key
                .map(|key| {
                    key.canonicalize()
                        .with_context(|| format!("cannot find {}", key.display()))
                })
                .transpose()?;
            ensure!(
                ssh_key
                    .as_ref()
                    .is_none_or(|k| k.to_str().is_some_and(|k| !k.contains('\''))),
                "move the SSH key to a path without quotes"
            );
            let account = Account {
                owners,
                email: add.email,
                ssh_key,
            };
            let shown = json!({"account": add.name, "owners": account.owners, "email": account.email,
                "next": format!("sign in with: spool as {} -- gh auth login", add.name)});
            edit(|all, _| {
                all.accounts.insert(add.name, account);
                Ok(())
            })?;
            Ok(shown)
        }
        Action::List => {
            let all = load()?;
            let list: Vec<_> = all
                .accounts
                .iter()
                .map(|(n, a)| json!({"account": n, "owners": a.owners, "email": a.email, "ssh_key": a.ssh_key}))
                .collect();
            Ok(json!({"accounts": list}))
        }
        Action::Remove { name } => {
            identifier(&name)?;
            edit(|all, dir| {
                all.accounts
                    .remove(&name)
                    .with_context(|| format!("there is no account called {name}"))?;
                match fs::remove_dir_all(dir.join(&name)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                }
            })?;
            Ok(json!({"removed": name}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_decides_the_account() {
        let of = |url: &str| owner(url).map(|(h, o)| format!("{h} {o}"));
        for url in [
            "https://github.com/AshlrAI/spool.git",
            "https://user:pw@github.com/ashlrai/spool",
            "git@github.com:ashlrai/spool.git",
            "ssh://git@github.com:22/ashlrai/spool.git",
        ] {
            assert_eq!(of(url).as_deref(), Some("github.com ashlrai"), "{url}");
        }
        for none in [
            "/tmp/a/b",
            "../x/y",
            "file:///tmp/a/b",
            "https://github.com/",
            "https://github.com/a",
            "",
        ] {
            assert_eq!(of(none), None, "{none}");
        }
        let account = |owners: &[&str]| Account {
            owners: owners.iter().map(|o| o.to_string()).collect(),
            email: None,
            ssh_key: None,
        };
        let all = Accounts {
            version: 1,
            accounts: [
                ("home".to_owned(), account(&["mason"])),
                ("lab".to_owned(), account(&["gitlab.com/acme"])),
                ("work".to_owned(), account(&["ashlrai", "acme"])),
            ]
            .into(),
        };
        let at = |host: &str, owner: &str| Some((host.to_owned(), owner.to_owned()));
        let pick = |name, repo: Option<(String, String)>| {
            choose(&all, name, repo.as_ref())
                .map(str::to_owned)
                .map_err(|e| e.to_string())
        };
        assert_eq!(pick(None, at("github.com", "ashlrai")).unwrap(), "work");
        assert_eq!(pick(None, at("github.com", "acme")).unwrap(), "work");
        assert!(
            pick(None, at("gitlab.com", "acme"))
                .unwrap_err()
                .contains("lab, work")
        );
        assert_eq!(pick(Some("lab"), at("gitlab.com", "acme")).unwrap(), "lab");
        assert!(
            pick(Some("home"), at("github.com", "ashlrai"))
                .unwrap_err()
                .contains("for the account work")
        );
        assert!(pick(Some("work"), at("github.com", "stranger")).is_err());
        assert!(
            pick(None, at("github.com", "stranger"))
                .unwrap_err()
                .contains("--owner stranger")
        );
        assert_eq!(pick(Some("home"), None).unwrap(), "home");
        assert!(pick(None, None).is_err() && pick(Some("nobody"), None).is_err());
    }

    #[test]
    fn sign_ins_from_elsewhere_do_not_come_along() {
        for name in [
            "GH_TOKEN",
            "AWS_PROFILE",
            "aws_region",
            "OPENAI_API_KEY",
            "KUBECONFIG",
            "DB_PASSWORD",
        ] {
            assert!(ambient(name), "{name}");
        }
        for name in ["PATH", "HOME", "LANG", "TERM", "SSH_AUTH_SOCK", "EDITOR"] {
            assert!(!ambient(name), "{name}");
        }
    }
}

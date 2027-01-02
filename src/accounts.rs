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
    #[arg(long = "owner", required = true, value_delimiter = ',')]
    owners: Vec<String>,
    /// Commit with this address. An empty one takes it away.
    #[arg(long)]
    email: Option<String>,
    /// Reach Git with this SSH key. An empty path takes it away.
    #[arg(long)]
    ssh_key: Option<String>,
}

#[derive(Args)]
pub struct As {
    /// The account. Without it, the repository decides.
    name: Option<String>,
    /// Go by the owner of this Git remote, and not by that of origin.
    #[arg(long)]
    remote: Option<String>,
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
    // Not every Google library follows CLOUDSDK_CONFIG to this file.
    (
        "GOOGLE_APPLICATION_CREDENTIALS",
        "gcloud/application_default_credentials.json",
    ),
    ("KUBECONFIG", "kube/config"),
    ("NPM_CONFIG_USERCONFIG", "npm/npmrc"),
];

/// What a tool writes below the account when somebody signs in. glab is not
/// here, because it has one sign-in for the whole computer.
#[rustfmt::skip]
const SIGN_INS: &[(&str, &str, &str)] = &[
    ("gh", "gh/hosts.yml", "user: "),
    ("aws", "aws/config", "login_session"),
    ("aws", "aws/config", "sso_start_url"),
    ("aws", "aws/credentials", "aws_access_key_id"),
    ("az", "azure/azureProfile.json", "\"tenantId\""),
    ("docker", "docker/config.json", "\"auth\""),
    ("gcloud", "gcloud/configurations/config_default", "\naccount = "),
    ("kubectl", "kube/config", " context:"),
    ("npm", "npm/npmrc", ":_auth"),
];

/// The tools with a sign-in below this account. Nobody is asked, so a sign-in
/// that has ended since can be among them.
fn signed_in(base: &Path) -> Vec<&'static str> {
    let says = |file, word| fs::read_to_string(base.join(file)).is_ok_and(|t| t.contains(word));
    let found = SIGN_INS.iter().filter(|(_, file, word)| says(file, *word));
    let mut tools: Vec<_> = found.map(|(tool, ..)| *tool).collect();
    tools.dedup();
    tools
}

/// Variables a tool takes a sign-in from, ahead of the account's own.
pub(crate) fn signs_in(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "AWS_",
        "AZURE_",
        "CLOUDSDK_",
        "GH_",
        "GITHUB_",
        "GITLAB_",
        "GOOGLE_",
        "SUPABASE_",
        "VERCEL_",
    ]
    .iter()
    .any(|start| name.starts_with(start))
        // npm reads its variables in any case, and `npm run` sets them.
        || TOOLS.iter().any(|(variable, _)| name == *variable)
        || name.starts_with("NPM_CONFIG_") && name.contains("_AUTH")
        // DOCKER_HOST stays. It says where docker runs, not who asks.
        || ["DOCKER_AUTH_CONFIG", "DOCKER_CONTEXT"].contains(&name.as_str())
}

/// Variables that would quietly sign a tool in as somebody else.
fn ambient(name: &str) -> bool {
    // These stay. They say which project on which GitHub gh asks about, not who asks.
    let place = ["GH_HOST", "GH_REPO"].iter();
    vault::secretive(name) || signs_in(name) && !place.clone().any(|p| name.eq_ignore_ascii_case(p))
}

/// An address in Git's settings without the name and password in front of its
/// host, or nothing if it has none. Git over SSH takes no password from there.
fn bare(base: &str) -> Option<String> {
    let (scheme, rest) = base.split_once("://")?;
    if !scheme.to_ascii_lowercase().starts_with("http") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let (user, _) = host.rsplit_once('@')?;
    Some(format!("{scheme}://{}", &rest[user.len() + 1..]))
}

/// Settings that make Git forget the sign-ins that it would take from the person's
/// own settings and files, ahead of a credential helper. A setting for one address
/// counts more than one for all, so each that is there gets an answer of its own.
fn forget(dir: &Path) -> Result<Vec<(String, String)>> {
    let homes = std::env::var_os("HOME").map(PathBuf::from);
    let homes: Vec<_> = homes.into_iter().chain(std::env::home_dir()).collect();
    let mut names = [".netrc", "_netrc"].iter();
    let netrc = names.any(|name| homes.iter().any(|home| home.join(name).exists()));
    let mut told = vec![];
    if netrc {
        // Git has no setting against ~/.netrc. But it is only read while there is no
        // name, and with this there is an empty one until a helper gives another.
        told.push(("http.emptyAuth".to_owned(), "true".to_owned()));
    }
    let ask = [
        "git",
        "config",
        "-z",
        "--get-regexp",
        r"^(url\..*\.(push)?insteadof|http\.(.*\.)?(extraheader|cookiefile|emptyauth))$",
    ];
    // The program's Git finds its settings with these.
    let env = [
        "HOME",
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_SYSTEM",
        "GIT_DIR",
    ];
    let out = transport::invoke(
        &ask.map(String::from),
        dir,
        &[],
        10_000,
        1 << 20,
        &env.map(String::from),
    );
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let out = match out {
        Ok(out) => out.stdout,
        // Without Git, nobody uses its settings.
        Err(error) if error.downcast_ref().is_some_and(gone) => vec![],
        Err(error) => return Err(error.context("cannot read Git's settings")),
    };
    let out = String::from_utf8(out).context("Git's settings are not UTF-8")?;
    for setting in out.split_terminator('\0') {
        let (key, start) = setting.split_once('\n').unwrap_or((setting, ""));
        let (place, name) = key.rsplit_once('.').context("unexpected Git setting")?;
        match name {
            "emptyauth" if !netrc => {}
            "emptyauth" => told.push((key.to_owned(), "true".to_owned())),
            "extraheader" | "cookiefile" => told.push((key.to_owned(), String::new())),
            // An address that Git writes in place of another can hold a password.
            // The longest start wins, so one more character, whichever it is,
            // leads to the same address without it.
            _ => {
                if let Some(base) = place.strip_prefix("url.").and_then(bare) {
                    told.extend(
                        ('!'..='~')
                            .map(|c| (format!("url.{base}{c}.{name}"), format!("{start}{c}"))),
                    );
                }
            }
        }
    }
    Ok(told)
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

pub(crate) const GITHUB: &str = "github.com";

/// A project and the host that has it, as `gh` takes both.
#[derive(Clone)]
pub(crate) struct Place {
    pub(crate) host: String,
    pub(crate) name: String,
}

/// Where a Git address leads. None for a folder, and for a name that no host on a network has.
pub(crate) fn place(url: &str) -> Option<Place> {
    let (host, _) = owner(url)?;
    let by_ssh = url
        .split_once("://")
        .is_none_or(|(way, _)| way.contains("ssh"));
    let host = match known(&host) {
        None if by_ssh => behind(&host)?,
        None => host,
        Some(known) => known.into(),
    };
    let mut parts = url.trim().trim_end_matches('/').rsplit(['/', ':']);
    let name = parts.next()?;
    let (name, owner) = (name.strip_suffix(".git").unwrap_or(name), parts.next()?);
    let whole = !name.is_empty() && !owner.is_empty();
    whole.then(|| Place {
        host,
        name: format!("{owner}/{name}"),
    })
}

/// Whoever has two accounts often calls the host github.com-work or the like in the settings of
/// ssh.
fn known(host: &str) -> Option<&'static str> {
    let same = [GITHUB, "www.github.com", "ssh.github.com"].contains(&host);
    (same || host.starts_with("github.com-")).then_some(GITHUB)
}

/// The host that ssh goes to for any other name, which can stand in its settings too. `gh` asks
/// it the same way.
fn behind(name: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    if name.starts_with('-') || !name.bytes().all(plain) {
        return None;
    }
    let ask = ["ssh", "-G", name].map(String::from);
    let home = ["HOME".to_owned()];
    let said = transport::invoke(&ask, &crate::storage::temp(), &[], 10_000, 1 << 16, &home);
    let said = String::from_utf8(said.ok()?.stdout).ok()?;
    let host = said
        .lines()
        .find_map(|line| line.strip_prefix("hostname "))?;
    let host = host.trim().to_ascii_lowercase();
    match known(&host) {
        Some(known) => Some(known.into()),
        None => host.contains('.').then_some(host),
    }
}

impl Account {
    fn covers(&self, (host, owner): &(String, String)) -> bool {
        self.owners.iter().any(|o| match o.split_once('/') {
            Some((h, o)) => h == host && o == owner,
            None => o == owner,
        })
    }

    /// Why no program can act as this account. Without its key, ssh would go
    /// on and offer another one.
    fn problem(&self) -> Option<String> {
        let gone = self.ssh_key.as_ref().filter(|k| !k.is_file())?;
        Some(format!("cannot find {}", gone.display()))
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

/// Change the list while nobody else can. Written only if it did change.
fn edit<T>(change: impl FnOnce(&mut Accounts, &Path) -> Result<T>) -> Result<T> {
    let home = home()?;
    fs::create_dir_all(&home)?;
    let _held = lock(&home.join("accounts.lock"))?;
    let mut accounts = load()?;
    let before = json!(accounts);
    let done = change(&mut accounts, &home.join("accounts"))?;
    if json!(accounts) != before {
        save(&home.join("accounts.json"), &accounts)?;
    }
    Ok(done)
}

/// The owner of this repository's origin, or of its only remote, unless one is named.
fn at(dir: &Path, named: Option<&str>) -> Result<Option<(String, String)>> {
    let git = |args: &[&str]| {
        let out = transport::project_command(dir, args)
            .and_then(|command| transport::run(command, &[], 10_000, 1 << 14));
        let out = out.ok().filter(|o| o.success)?;
        String::from_utf8(out.stdout).ok()
    };
    let Some(remotes) = git(&["remote"]) else {
        // Git may refuse a folder of another user, or a damaged one.
        ensure!(
            !dir.ancestors().any(|d| d.join(".git").exists()),
            "Git cannot read this repository, so it is not clear whose it is. Try: git remote"
        );
        return Ok(None);
    };
    let remotes: Vec<&str> = remotes.lines().collect();
    let name = match (named, remotes.as_slice()) {
        (Some(named), all) if all.contains(&named) => named,
        // Git takes an address in its place.
        (Some(named), _) => {
            ensure!(
                named.contains(['/', ':', '\\']),
                "this repository has no Git remote called {named}"
            );
            return Ok(owner(named));
        }
        (None, []) => return Ok(None),
        (None, [only]) => only,
        (None, many) => {
            ensure!(
                many.contains(&"origin"),
                "this repository has several Git remotes and none is called origin, so it is not clear whose it is. Say so with: git remote rename NAME origin"
            );
            "origin"
        }
    };
    let url = git(&["remote", "get-url", name]);
    Ok(owner(
        &url.context("cannot read this repository's Git remote")?,
    ))
}

/// Whose account a program of Spool acts with: that of the repository in this folder, where
/// it runs, or that of a project on GitHub, which can be in no folder here.
#[derive(Clone, Copy)]
pub enum Whose<'a> {
    Folder(&'a Path),
    /// The same folder, and the Git remote there that it is about.
    Remote(&'a Path, &'a str),
    Project(&'a str),
}
impl<'a> From<&'a Path> for Whose<'a> {
    fn from(dir: &'a Path) -> Self {
        Self::Folder(dir)
    }
}
impl<'a> From<&'a PathBuf> for Whose<'a> {
    fn from(dir: &'a PathBuf) -> Self {
        Self::Folder(dir)
    }
}
impl<'a> Whose<'a> {
    /// Where it runs. A project needs a place that belongs to no other repository.
    pub fn dir(self) -> &'a Path {
        match self {
            Self::Folder(dir) | Self::Remote(dir, _) => dir,
            Self::Project(_) => Path::new("/"),
        }
    }

    /// The account that was added for the owner. None only if none was. Whatever is unclear
    /// is an error, because the program would act as whoever signed in last.
    pub fn account(self) -> Result<Option<String>> {
        // Without a home folder, as in a check, nobody can have added one.
        if home().is_err() {
            return Ok(None);
        }
        let all = load()?;
        if all.accounts.is_empty() {
            return Ok(None);
        }
        let owner = match self {
            Self::Folder(dir) => at(dir, None)?,
            Self::Remote(dir, remote) => at(dir, Some(remote))?,
            Self::Project(name) => owner(&format!("https://github.com/{name}")),
        };
        let covered = |a: &Account| owner.as_ref().is_some_and(|owner| a.covers(owner));
        if !all.accounts.values().any(covered) {
            return Ok(None);
        }
        choose(&all, None, owner.as_ref()).map(|name| Some(name.into()))
    }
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
            "{} accounts are for {}: {}. Name one, or say whose the others are with: spool account add NAME --owner OWNER",
            many.len(),
            repo.1,
            many.join(", ")
        ),
    }
}

pub fn act(options: As) -> Result<Value> {
    let accounts = load()?;
    let repo = at(&std::env::current_dir()?, options.remote.as_deref())?;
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
        if key.to_str().is_none_or(|k| {
            ambient(k) || k.starts_with("GIT_CONFIG_KEY_") || k.starts_with("GIT_CONFIG_VALUE_")
        }) {
            command.env_remove(key);
        }
    }
    for (variable, path) in TOOLS {
        // The first part is the tool's folder, which has to be there.
        let folder = path.split('/').next().unwrap();
        fs::create_dir_all(base.join(folder))?;
        command.env(variable, base.join(path));
    }
    // While its configuration names no sign-in, docker uses the one of the whole
    // computer. This entry keeps it here. Docker Desktop puts compose in HOME.
    let docker = base.join("docker/config.json");
    if !docker.exists() {
        let plugins = std::env::home_dir().map(|h| h.join(".docker/cli-plugins"));
        save(
            &docker,
            &json!({"auths": {"spool.invalid": {}}, "cliPluginsExtraDirs": plugins.as_slice()}),
        )?;
    }
    // Git asks this account's gh for a password, not the computer's keychain.
    // Before it is signed in, gh answers for whoever signed in last elsewhere,
    // so ask who that is first. `gh auth login` knows its own by the first word.
    let mut git = forget(&std::env::current_dir()?)?;
    git.push(("credential.helper".to_owned(), String::new()));
    git.push((
        "credential.https://github.com.helper".to_owned(),
        "!gh config get -h github.com user >/dev/null 2>&1 || \
         test -n \"$GH_TOKEN$GITHUB_TOKEN\" && gh auth git-credential"
            .to_owned(),
    ));
    if let Some(email) = &account.email {
        // Git prefers the last two to user.email, wherever they are set.
        for setting in ["user.email", "author.email", "committer.email"] {
            git.push((setting.to_owned(), email.clone()));
        }
        // These come before the setting.
        command.env_remove("GIT_AUTHOR_EMAIL");
        command.env_remove("GIT_COMMITTER_EMAIL");
    }
    // An editor's terminal answers here with the editor's own GitHub sign-in.
    command.env("GIT_ASKPASS", "");
    command.env_remove("GIT_CONFIG_PARAMETERS");
    command.env("GIT_CONFIG_COUNT", git.len().to_string());
    for (i, (key, value)) in git.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{i}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
    if let Some(problem) = account.problem() {
        bail!(problem);
    }
    command.env_remove("GIT_SSH");
    command.env_remove("GIT_SSH_COMMAND");
    if let Some(key) = &account.ssh_key {
        let key = key.to_str().context("expected a UTF-8 path")?;
        // An open connection to share was made with another key.
        command.env(
            "GIT_SSH_COMMAND",
            format!(
                "ssh -o IdentitiesOnly=yes -o IdentityAgent=none -o ControlPath=none \
                 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 -i '{key}'"
            ),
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
                .map(|key| match key.as_str() {
                    "" => Ok(PathBuf::new()),
                    key => {
                        let path =
                            fs::canonicalize(key).with_context(|| format!("cannot find {key}"))?;
                        ensure!(path.is_file(), "expected an SSH key file, not {key}");
                        Ok(path)
                    }
                })
                .transpose()?;
            ensure!(
                ssh_key
                    .as_ref()
                    .is_none_or(|k| k.to_str().is_some_and(|k| !k.contains('\''))),
                "move the SSH key to a path without quotes"
            );
            edit(|all, _| {
                // Their folders would be one and the same on most Macs.
                let same = |n: &&String| **n != add.name && n.eq_ignore_ascii_case(&add.name);
                if let Some(other) = all.accounts.keys().find(same) {
                    bail!("there is an account called {other} already");
                }
                // A change of owner must not quietly bring back another address.
                let old = all.accounts.remove(&add.name);
                let (email, key) = old.map(|a| (a.email, a.ssh_key)).unwrap_or_default();
                let account = Account {
                    owners,
                    email: add.email.or(email).filter(|e| !e.is_empty()),
                    ssh_key: ssh_key.or(key).filter(|k| k != Path::new("")),
                };
                let shown = json!({"account": add.name, "owners": account.owners, "email": account.email,
                    "next": format!("sign in with: spool as {} -- gh auth login", add.name)});
                all.accounts.insert(add.name, account);
                Ok(shown)
            })
        }
        Action::List => {
            let (all, dir) = (load()?, home()?.join("accounts"));
            let list: Vec<_> = all
                .accounts
                .iter()
                .map(|(n, a)| {
                    json!({"account": n, "owners": a.owners, "email": a.email, "ssh_key": a.ssh_key,
                    "signed_in": signed_in(&dir.join(n)), "problem": a.problem()})
                })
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
        let leads = |url: &str| place(url).map(|place| format!("{} {}", place.host, place.name));
        for (url, there) in [
            (
                "git@github.com-work:AshlrAI/spool.git",
                "github.com AshlrAI/spool",
            ),
            (
                "ssh://git@ssh.github.com:443/ashlrai/spool",
                "github.com ashlrai/spool",
            ),
            (
                "https://ghe.corp.example/acme/app/",
                "ghe.corp.example acme/app",
            ),
        ] {
            assert_eq!(leads(url).as_deref(), Some(there));
        }
        // No name may be taken for an option of ssh.
        for none in [
            "../x/y",
            "-oProxyCommand=x:acme/app",
            "https://github.com/a",
        ] {
            assert_eq!(leads(none), None, "{none}");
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
            "GH_ENTERPRISE_TOKEN",
            "GH_CONFIG_DIR",
            "AWS_PROFILE",
            "aws_region",
            "OPENAI_API_KEY",
            "KUBECONFIG",
            "DB_PASSWORD",
            "PGPASSWORD",
            "npm_config_userconfig",
            "npm_config_//registry.npmjs.org/:_authToken",
        ] {
            assert!(ambient(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "LANG",
            "TERM",
            "SSH_AUTH_SOCK",
            "EDITOR",
            "DOCKER_HOST",
            "GH_HOST",
            "GH_REPO",
            "npm_config_registry",
        ] {
            assert!(!ambient(name), "{name}");
        }
    }
}

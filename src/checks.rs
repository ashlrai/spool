//! Run the checks a change needs, side by side, and never the same one twice.
//!
//! A check runs in a folder that holds only the files it is said to need. A
//! missing file makes it fail, so a pass is a fact about exactly those files
//! and can be remembered for as long as they stay the same. Every agent,
//! worktree and branch shares that memory.
use crate::{
    cores, show,
    spec::{self, Map, command_ok, hash, read, source_path},
    storage::{Folder, reopen, wipe},
    store::{cache, held, lock, lock_file, now, save, wait},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env::var_os,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Instant, SystemTime},
};

mod alone;
mod away;
mod draft;
pub(crate) use alone::alone;
pub(crate) use away::{Said, There, elsewhere, serve, there};
pub(crate) use draft::{aside, begins, language, one_of, page, tests};

pub(crate) const FILE: &str = "checks.json";
const DAY: u64 = 86_400;
/// Seconds for one of many tests in a quick look.
const BRIEF: u64 = if cfg!(test) { 1 } else { 15 };
const NAME: &str = "{name}";
/// Written into what `first` made: what it was made from.
const NOTE: &str = ".spool-first";
/// These can be used in another folder than the one they were installed in. A
/// Python environment, for one, cannot.
const PACKAGES: &str = "node_modules";
const MODULES: &str = "No check gets the files of a submodule, only its commit counts";

#[derive(clap::Args)]
pub struct Options {
    /// A folder inside the Git repository to check.
    #[arg(default_value = ".")]
    repo: PathBuf,
    /// Check one commit instead of the files as they are now.
    #[arg(long)]
    commit: Option<String>,
    /// Leave out each check that finds all of its files as they are in this commit, such as
    /// the one a change begins at. Whoever checks that commit runs those.
    #[arg(long, value_name = "COMMIT")]
    since: Option<String>,
    /// Say what would run, and what is already known to pass.
    #[arg(long)]
    list: bool,
    /// Run everything again, whatever is remembered.
    #[arg(long)]
    all: bool,
    /// First repair what can be repaired, in your files. A group's `fix` says how.
    #[arg(long, conflicts_with_all = ["commit", "list"])]
    fix: bool,
    /// Write a first `checks.json` from what the project runs as a check. Each
    /// one is run a few times to see which files it needs. With `--list`, say
    /// what that would run and run nothing.
    #[arg(long, conflicts_with_all = ["commit", "since", "all", "fix", "only", "except", "part"])]
    write: bool,
    /// Only these groups, or checks such as `engine/vault`.
    #[arg(
        long,
        value_name = "GROUP",
        conflicts_with = "except",
        value_delimiter = ','
    )]
    only: Vec<String>,
    /// Everything but these.
    #[arg(long, value_name = "GROUP", value_delimiter = ',')]
    except: Vec<String>,
    /// One share of the checks, such as `2/3`, for computers that split them.
    #[arg(long, value_name = "K/N", value_parser = share)]
    part: Option<(usize, usize)>,
    /// The slowest checks, the longest first. `--part` deals them out in turn, so that no
    /// computer gets most of them. The others go by their name. Give each computer the same list.
    #[arg(long, value_name = "CHECK", requires = "part", value_delimiter = ',')]
    long: Vec<String>,
    /// Processor cores to use, whatever else runs here. Without this, checks that nobody
    /// watches in a terminal take turns with the other Spool programs here. With it, and
    /// without `--pool`, none goes to another computer.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..=256))]
    jobs: Option<u16>,
    /// Leave all that the computers under `checks` in the pool can do to them, also
    /// when there is room here.
    #[arg(long)]
    away: bool,
    /// Where passes, logs and build output are kept.
    #[arg(long)]
    memory: Option<PathBuf>,
}

fn share(text: &str) -> Result<(usize, usize), String> {
    let part = text
        .split_once('/')
        .and_then(|(k, n)| Some((k.parse().ok()?, n.parse().ok()?)));
    part.filter(|(k, n)| (1..=*n).contains(k))
        .ok_or_else(|| "write it as 2/3".into())
}

/// Which checks to look at. The default is all of them.
#[derive(Clone, Copy, Default)]
pub(crate) struct Choice<'a> {
    pub(crate) again: bool,
    /// Only what is not the same in this commit.
    pub(crate) since: Option<&'a str>,
    /// Confirm a named check's own pass once, on the same files, without retries.
    pub(crate) confirm: bool,
    pub(crate) list: bool,
    pub(crate) only: &'a [String],
    pub(crate) except: &'a [String],
    pub(crate) part: Option<(usize, usize)>,
    /// What `part` deals out in turn, the longest first.
    pub(crate) long: &'a [String],
    /// One failure is enough. A check in `only` that is not there cannot fail.
    pub(crate) quick: bool,
    /// A named check may only run on another platform or on GitHub.
    pub(crate) allow_missing: bool,
    /// Only a look that ends then, because somebody else runs them all. It leaves
    /// out what waits for a shared build and what is known to take long. Whose
    /// time is up does not count, and it is not started the next time.
    pub(crate) until: Option<Instant>,
    /// Other computers that may do some of it, by their SSH alias.
    pub(crate) hosts: &'a [String],
    /// They get all they can do, however long that takes.
    pub(crate) away: bool,
    /// Hears how each check and build went, on a computer that does it for another.
    /// That one tries again itself what failed.
    pub(crate) hear: Option<&'a (dyn Fn(Value) + Sync)>,
}

/// Says what is wrong with a `checks.json` that Spool cannot use.
pub(crate) fn readable(raw: &[u8]) -> Result<()> {
    Plan::parse(raw).map(drop)
}

/// `checks.json`, at the top of the repository.
#[derive(schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[schemars(range(min = 1, max = 1))]
    version: u8,
    /// Commands whose output says which tools are installed, such as
    /// `rustc --version`. A new tool version means every pass is earned again.
    #[serde(default)]
    pub(crate) tools: Vec<Vec<String>>,
    #[schemars(length(min = 1, max = 64))]
    groups: Vec<Group>,
}

#[derive(Clone, Copy, PartialEq, schemars::JsonSchema, Serialize)]
#[serde(rename_all = "lowercase")]
enum System {
    Linux,
    Macos,
    Windows,
    /// One that Spool does not know.
    #[schemars(skip)]
    Other,
}

/// By the names that people and other programs give them.
fn systems<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Vec<System>, D::Error> {
    let names = Vec::<String>::deserialize(from)?;
    let system = |name: &String| match name.to_lowercase().as_str() {
        "linux" => System::Linux,
        "macos" | "darwin" | "osx" | "mac" => System::Macos,
        "windows" | "win32" | "win" => System::Windows,
        _ => System::Other,
    };
    Ok(names.iter().map(system).collect())
}

#[derive(Clone, schemars::JsonSchema, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    /// The command. `{name}` stands for the part of `each` that varies.
    run: Vec<String>,
    /// Repairs what these checks find, such as a formatter. It runs in the
    /// project itself, with `--fix` and on each change that Spool lands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fix: Vec<String>,
    /// One check for every file like this one, such as `tests/test_{name}.py`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    each: Option<String>,
    /// Of the files like `each` only those that name this one, such as a helper that
    /// starts a server. With a leading `!` only the others. It has to stand in the
    /// file itself, so what a file leads to through others does not count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    naming: Option<String>,
    /// Files the check can use. `*` matches inside a folder, `**` through
    /// folders, and a leading `!` leaves files out again. With `each`, only the check of that
    /// name gets what has `{name}` in it, such as `packages/{name}/**`.
    needs: Vec<String>,
    /// Systems the group is for. The default is all of them.
    #[serde(
        default,
        deserialize_with = "systems",
        skip_serializing_if = "Vec::is_empty"
    )]
    on: Vec<System>,
    /// A build the whole group shares. It runs once, before the checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    first: Vec<String>,
    /// The files that `first` is made from, such as the lock file of a package
    /// manager. As long as these and the `tools` stay the same, what is in `keep`
    /// is used again and `first` does not run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    first_needs: Vec<String>,
    /// Build output to keep between runs, such as `target`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keep: Vec<String>,
    /// Another group, whose build these checks use. What it keeps is there too,
    /// and `needs` lists only the files that these checks read themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    /// Environment variables to pass on. Everything but the path is withheld. With
    /// another value a pass is earned again, unless that is the path of something or a
    /// proxy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    env: Vec<String>,
    /// Processor cores one of these checks keeps busy.
    #[serde(default = "one")]
    #[schemars(range(min = 1, max = 64))]
    cores: usize,
    /// How long one of these checks may take. One that takes ten times as long
    /// as it used to is stopped sooner. A shared build has an hour.
    #[serde(default = "seconds")]
    #[schemars(range(min = 1, max = 7200))]
    seconds: u64,
}
fn one() -> usize {
    1
}
fn seconds() -> u64 {
    300
}

/// The mode of a symbolic link.
const LINK: &str = "120000";
/// That of a submodule. Git only knows its commit here, and no content.
const MODULE: &str = "160000";

/// Git's name for a file's content, and its mode.
pub(crate) type Files = Map<(String, String)>;

/// `*` stays inside one folder. `**` does not.
pub(crate) fn matches(pattern: &[u8], path: &[u8]) -> bool {
    fits(pattern, path, false)
}

/// The same. With `into`, something below a folder can also be what is meant.
fn fits(pattern: &[u8], path: &[u8], into: bool) -> bool {
    match pattern {
        _ if into && path.is_empty() => true,
        [] => path.is_empty(),
        [b'*', b'*', b'/', rest @ ..] => {
            fits(rest, path, into)
                || (0..path.len()).any(|i| path[i] == b'/' && fits(rest, &path[i + 1..], into))
        }
        [b'*', b'*', rest @ ..] => (0..=path.len()).any(|i| fits(rest, &path[i..], into)),
        // Where nobody asks for one of them, any will do.
        [b'{', b'n', b'a', b'm', b'e', b'}', rest @ ..] | [b'*', rest @ ..] => {
            let end = path.iter().position(|c| *c == b'/').unwrap_or(path.len());
            (0..=end).any(|i| fits(rest, &path[i..], into))
        }
        [c, rest @ ..] => path.first() == Some(c) && fits(rest, &path[1..], into),
    }
}

fn select(files: &Files, patterns: &[String]) -> Files {
    files
        .iter()
        .filter(|(path, (_, mode))| {
            // Nobody knows what is in a submodule, so it counts where a file of it could.
            let inside = (mode == MODULE).then(|| format!("{path}/"));
            let hits = |p: &str, into: bool| {
                let folder = inside.as_ref();
                matches(p.as_bytes(), path.as_bytes())
                    || folder.is_some_and(|at| fits(p.as_bytes(), at.as_bytes(), into))
            };
            patterns
                .iter()
                .fold(false, |in_, p| match p.strip_prefix('!') {
                    Some(p) => in_ && !hits(p, false),
                    None => in_ || hits(p, true),
                })
        })
        .map(|(path, id)| (path.clone(), id.clone()))
        .collect()
}

fn varying<'a>(each: &str, path: &'a str) -> Option<&'a str> {
    let (before, after) = each.split_once(NAME)?;
    let name = path.strip_prefix(before)?.strip_suffix(after)?;
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

impl Group {
    fn here(&self) -> bool {
        let here = |on: &System| match on {
            System::Linux => cfg!(target_os = "linux"),
            System::Macos => cfg!(target_os = "macos"),
            System::Windows => cfg!(windows),
            System::Other => false,
        };
        self.on.is_empty() || self.on.iter().any(here)
    }
    /// It is for a system that Spool does not know, so nobody can say whether it runs here.
    fn astray(&self) -> bool {
        self.on.contains(&System::Other) && !self.here()
    }
    /// Its checks share one folder that outlives them.
    fn built(&self) -> bool {
        !self.first.is_empty() || !self.keep.is_empty()
    }
    fn shares(&self, other: &Self) -> bool {
        self.built()
            && self.first == other.first
            && self.first_needs == other.first_needs
            && self.keep == other.keep
            && self.needs == other.needs
    }
    /// Whether each of its checks has files of its own in `needs`, such as a package.
    fn apart(&self) -> bool {
        self.needs.iter().any(|p| p.contains(NAME))
    }
    /// The files that all its checks get.
    fn common(&self, files: &Files) -> Files {
        let all = self.needs.iter().filter(|p| !p.contains(NAME)).cloned();
        let mut all = select(files, &all.collect::<Vec<_>>());
        if let Some(each) = &self.each {
            all.retain(|path, _| varying(each, path).is_none());
        }
        all
    }
    /// What one of its checks gets, where `needs` has files of its own for each of them.
    fn own(&self, name: &str, files: &Files, common: &Files) -> Files {
        let needs: Vec<_> = self.needs.iter().map(|p| p.replace(NAME, name)).collect();
        let mut all = common.clone();
        for (own, _) in needs
            .iter()
            .zip(&self.needs)
            .filter(|(_, p)| p.contains(NAME))
        {
            // To go through all files for each package takes long where there are many.
            let own = own.strip_prefix('!').unwrap_or(own);
            let start = own.split('*').next().unwrap_or_default();
            let near = files.range(start.to_owned()..);
            let near = near.take_while(|(path, _)| path.starts_with(start));
            let near: Files = near.map(|(path, id)| (path.clone(), id.clone())).collect();
            all.retain(|path, _| !near.contains_key(path));
            all.extend(select(&near, &needs));
        }
        all
    }
    /// The one of its checks that has this file as its own, as a group by itself.
    fn of(&self, path: &str) -> Option<Self> {
        let name = self.needs.iter().find_map(|p| {
            let (before, after) = p.trim_start_matches('!').split_once(NAME)?;
            let own = path.strip_prefix(before)?.split_once('/');
            own.filter(|_| after.starts_with('/'))
        });
        let (name, _) = name?;
        let it = |all: &[String]| all.iter().map(|a| a.replace(NAME, name)).collect();
        Some(Self {
            id: format!("{}/{name}", self.id),
            run: it(&self.run),
            needs: it(&self.needs),
            each: None,
            ..self.clone()
        })
    }
    /// Those of its files that name the one it asks for, or those that do not.
    fn naming<'a>(
        &self,
        naming: &str,
        mut names: Vec<(&'a String, &'a str)>,
        files: &'a Files,
        text: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Vec<(&'a String, &'a str)>> {
        let file = naming.strip_prefix('!').unwrap_or(naming);
        let there = files.get_key_value(file);
        let there = there.with_context(|| format!("no file {file}, which {} names", self.id))?;
        let among = names.iter().map(|(p, _)| (*p, &files[*p])).chain([there]);
        let among: Files = among.map(|(p, id)| (p.clone(), id.clone())).collect();
        let links = links(&among, text);
        let says = |path: &str| links.get(path).is_some_and(|near| near.contains(file));
        names.retain(|(path, _)| says(path) == (file == naming));
        Ok(names)
    }
}

impl Plan {
    fn from(&self, group: &Group) -> Option<&Group> {
        let from = group.from.as_ref()?;
        self.groups.iter().find(|g| g.id == *from)
    }
    /// The group whose build its checks use. All with the same build have one.
    fn builder(&self, group: &Group) -> Option<&Group> {
        let from = self.from(group).unwrap_or(group);
        self.groups.iter().find(|g| g.shares(from))
    }

    pub(crate) fn proof_keep(&self) -> Vec<String> {
        let keep: BTreeSet<_> = self
            .groups
            .iter()
            .flat_map(|g| g.keep.iter().cloned())
            .collect();
        keep.into_iter().collect()
    }

    pub(crate) fn proof_packages(&self, command: &[String]) -> Option<ProofPackages> {
        let [shell, flag, line] = command else {
            return None;
        };
        if shell != "sh" || flag != "-c" {
            return None;
        }
        let literal = |word: &String| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"./_:@=-".contains(&c))
        };
        let mut matching = self.groups.iter().filter_map(|check| {
            let build = self.builder(check)?;
            if !check.here()
                || !build.here()
                || check.each.is_some()
                || build.first_needs.is_empty()
                || !Shelf::packages(build)
                || !build.first.iter().chain(&check.run).all(literal)
                || *line != format!("{} && {}", build.first.join(" "), check.run.join(" "))
            {
                return None;
            }
            Some((build, &check.run))
        });
        let (build, test) = matching.next()?;
        if matching.any(|(other, _)| !build.shares(other) || build.env != other.env) {
            return None;
        }
        Some(ProofPackages {
            build: build.clone(),
            test: vec![shell.clone(), flag.clone(), test.join(" ")],
            tools: self.tools.clone(),
        })
    }
    pub(crate) fn parse(raw: &[u8]) -> Result<Self> {
        let raw = crate::spec::unmarked(raw).context("invalid checks.json")?;
        let plan: Self = serde_json::from_slice(raw).context("invalid checks.json")?;
        let ids: BTreeSet<_> = plan.groups.iter().map(|g| &g.id).collect();
        ensure!(
            plan.version == 1
                && (1..=64).contains(&plan.groups.len())
                && ids.len() == plan.groups.len()
                && plan.tools.iter().all(|t| command_ok(t)),
            "checks.json needs version 1 and 1–64 groups with distinct names"
        );
        for g in &plan.groups {
            crate::spec::identifier(&g.id)?;
            ensure!(
                command_ok(&g.run)
                    && [&g.first, &g.fix]
                        .iter()
                        .all(|c| c.is_empty() || command_ok(c))
                    && !g.needs.is_empty()
                    && (1..=7200).contains(&g.seconds)
                    && (1..=64).contains(&g.cores)
                    && g.keep.iter().all(|k| source_path(k))
                    && g.each.as_ref().is_none_or(|e| e.matches(NAME).count() == 1),
                "group {} needs a command, the files it uses, and one {NAME} in `each`",
                g.id
            );
            ensure!(
                g.naming.is_none() || g.each.is_some(),
                "group {} chooses files with `naming`, so it needs `each`",
                g.id
            );
            ensure!(
                !g.apart() || g.each.is_some(),
                "group {} has {NAME} in `needs`, so it needs `each`",
                g.id
            );
            ensure!(
                g.first_needs.is_empty() || !g.first.is_empty() && !g.keep.is_empty(),
                "group {} names files in `first_needs`, so it needs a command in `first` and what that makes in `keep`",
                g.id
            );
            ensure!(
                g.from.is_none() || !g.built() && plan.from(g).is_some_and(Group::built),
                "group {} needs a group that builds something in `from`, and no build of its own",
                g.id
            );
        }
        Ok(plan)
    }
}

/// A file of a check with what it holds and its mode.
type Laid<'a> = (&'a String, &'a (String, String));

/// How many bytes of files are in memory at once. A project can have more than fit.
const PART: u64 = 64 << 20;

/// One repository, read through Git and never written to. What Git has to
/// store about files not committed yet goes to the memory folder.
pub(crate) struct Source<'a> {
    repo: PathBuf,
    /// Where Git keeps what this repository and its worktrees share.
    objects: PathBuf,
    memory: &'a Path,
    /// Files that Git keeps in another form: its name for that, and the one for what lies
    /// in the folder.
    filtered: Files,
    /// While it is held, nobody takes away what is stored there.
    _uses: File,
}

/// The name that Git LFS has for the contents that a note of it stands for.
fn noted(text: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(text).ok()?;
    if !text.starts_with("version https://git-lfs.github.com/spec/") {
        return None;
    }
    let name = text.lines().find_map(|l| l.strip_prefix("oid sha256:"))?;
    let hex = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
    (name.len() == 64 && name.bytes().all(hex)).then_some(name)
}

/// Where Git keeps something of this worktree.
fn place(repo: &Path, what: &[&str]) -> Result<PathBuf> {
    let cmd = transport::project_command(repo, &[&["rev-parse"], what].concat())?;
    let out = transport::run(cmd, &[], 10_000, 1 << 16)?;
    ensure!(out.success, "not a Git repository");
    Ok(repo.join(String::from_utf8(out.stdout)?.trim()))
}

/// Where Git keeps what this repository and its worktrees share.
pub(crate) fn objects(repo: &Path) -> Result<PathBuf> {
    let dir = place(repo, &["--git-common-dir"])?;
    Ok(dir.canonicalize()?.join("objects"))
}

/// This text, with `\xe9` for a byte that is no letter in UTF-8. No check takes a file with
/// a backslash in its name, so such a name stands in the way only of those that need it.
fn legible(raw: &[u8]) -> String {
    let mut text = String::new();
    for part in raw.utf8_chunks() {
        text.push_str(part.valid());
        text.extend(part.invalid().iter().map(|byte| format!("\\x{byte:02x}")));
    }
    text
}

/// The file with what this person ignores in every project. Only this one of their own
/// settings has a say here: what they keep out of a commit can be a secret.
fn ignored(repo: &Path) -> Result<Option<PathBuf>> {
    let ask = ["git", "config", "--type=path", "--get", "core.excludesFile"];
    let mut cmd = transport::command(&ask.map(str::to_owned), &transport::for_git(repo), &[])?;
    let own = [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_NOSYSTEM",
    ];
    cmd.envs(own.iter().filter_map(|key| Some((key, var_os(key)?))));
    let said = transport::run(cmd, &[], 10_000, 1 << 16)?;
    if said.success {
        let at = String::from_utf8(said.stdout)?;
        return Ok(Some(at.trim_end_matches(['\r', '\n']).into()));
    }
    // Without a setting Git looks here.
    let folder = |key| var_os(key).filter(|at| !at.is_empty()).map(PathBuf::from);
    let home = || folder("HOME").or_else(|| folder("USERPROFILE"));
    let config = folder("XDG_CONFIG_HOME").or_else(|| Some(home()?.join(".config")));
    Ok(config.map(|at| at.join("git").join("ignore")))
}

/// This one folder, where Git reads a list of them. In its name can stand what parts such a list,
/// as in `Shop:2026`, which the Finder shows as `Shop/2026`.
fn in_list(folder: &Path) -> std::ffi::OsString {
    let folder = transport::for_git(folder);
    let parts = if cfg!(windows) { ';' } else { ':' };
    match folder.to_str() {
        Some(name) if name.contains(parts) || name.starts_with('"') => {
            let name = name.replace('\\', r"\\").replace('"', r#"\""#);
            format!("\"{name}\"").into()
        }
        _ => folder.into(),
    }
}

/// What Git says when this fails, to put behind a sentence.
fn complaint(command: std::process::Command) -> Option<String> {
    let mut log = tempfile::tempfile().ok()?;
    if transport::run_logged(command, 300_000, log.try_clone().ok()?).ok()? {
        return None;
    }
    let mut said = vec![];
    log.rewind().ok()?;
    log.take(1 << 16).read_to_end(&mut said).ok()?;
    gist(&String::from_utf8_lossy(&said))
}

/// What matters in that, or nothing if it gives no reason.
pub(crate) fn gist(said: &str) -> Option<String> {
    // With an error of a file, the last word only says that it stopped.
    let lines = |begin: &str| {
        let lines = said.lines().filter_map(|line| line.strip_prefix(begin));
        lines.take(3).collect::<Vec<_>>().join(". ")
    };
    let [error, fatal] = [lines("error: "), lines("fatal: ")];
    let why = if error.is_empty() { fatal } else { error };
    (!why.is_empty()).then(|| format!(": {why}"))
}

/// What makes Git write a file in another form than it keeps it in, besides a filter.
const OTHER_FORM: &[&str] = &["eol=crlf", "working-tree-encoding=", "ident"];

impl Source<'_> {
    fn git(&self, args: &[&str], input: &[u8], limit: usize) -> Result<Vec<u8>> {
        self.git_on(&self.memory.join("index"), &[], args, input, limit)
    }

    /// The same with another index and settings such as `-c`, `name=value`.
    fn git_on(
        &self,
        index: &Path,
        set: &[&str],
        args: &[&str],
        input: &[u8],
        limit: usize,
    ) -> Result<Vec<u8>> {
        let command = || {
            let mut cmd = transport::project_command(&self.repo, &[set, args].concat())?;
            cmd.env("GIT_INDEX_FILE", transport::for_git(index)).env(
                "GIT_OBJECT_DIRECTORY",
                transport::for_git(&self.memory.join("objects")),
            );
            cmd.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", in_list(&self.objects));
            Ok::<_, anyhow::Error>(cmd)
        };
        let out = transport::run(command()?, input, 300_000, limit)?;
        if !out.success {
            // Its reason names the file, and is only read when there is one.
            let why = if input.is_empty() {
                complaint(command()?)
            } else {
                None
            };
            anyhow::bail!("git {} failed{}", args[0], why.unwrap_or_default());
        }
        Ok(out.stdout)
    }

    fn tree(&self, commit: Option<&str>) -> Result<String> {
        if let Some(commit) = commit {
            let name = format!("{commit}^{{commit}}");
            let there = self.git(&["rev-parse", "--verify", "--quiet", &name], &[], 1 << 16);
            ensure!(
                there.is_ok(),
                "there is no commit {commit} here. A checkout in CI often has only its newest \
                 one. `git fetch origin` brings the others, or `fetch-depth: 0` in actions/checkout"
            );
            return Ok(format!("{commit}^{{tree}}"));
        }
        // The files as they are: those that the project tracks, whatever ignores them now,
        // and new ones that nothing ignores. The operator's own index knows the first ones,
        // also those that a sparse checkout left out, and which did not change. Each look
        // has a copy to itself, so none waits for another or sees its files.
        fs::create_dir_all(self.memory.join("objects"))?;
        let dir = Folder::new()?;
        let index = dir.path().join("index");
        self.copy_index(&index)?;
        let mut set = vec![
            // Git would not add what lies where a sparse checkout has nothing.
            "core.sparseCheckout=false".to_owned(),
            // It would put half of the copy beside the operator's index.
            "core.splitIndex=false".to_owned(),
        ];
        if let Some(at) = ignored(&self.repo)? {
            let at = transport::for_git(&at);
            let at = at.to_str().context("expected a UTF-8 path")?;
            set.push(format!("core.excludesFile={at}"));
        }
        let inner = transport::guard_inner(&self.repo, &index)?;
        let set = set.iter().flat_map(|one| ["-c", one]);
        let set: Vec<_> = set.chain(inner.iter().map(String::as_str)).collect();
        let git = |args: &[&str]| self.git_on(&index, &set, args, &[], 1 << 20);
        // What a build or an editor writes for a moment can be gone before Git reads it.
        let look = || git(&["add", "--all", "--", ":/"]);
        look().or_else(|_| look()).or_else(|_| look())?;
        Ok(String::from_utf8(git(&["write-tree"])?)?.trim().to_owned())
    }

    fn copy_index(&self, to: &Path) -> Result<()> {
        let mut own = match File::open(place(&self.repo, &["--git-path", "index"])?) {
            Ok(own) => own,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let written = own.metadata()?.modified()?;
        let mut copy = File::create(to)?;
        std::io::copy(&mut own, &mut copy)?;
        // Git looks again at files as young as its index, because they can have changed
        // since. With a younger copy it would miss that.
        copy.set_modified(written)?;
        Ok(())
    }

    pub(crate) fn files(&self, tree: &str) -> Result<Files> {
        let raw = self.git(
            &["ls-tree", "-r", "-z", "--full-tree", tree],
            &[],
            256 << 20,
        )?;
        let (mut files, mut modules) = (Files::new(), Files::new());
        for row in raw.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let row = legible(row);
            let (about, path) = row.split_once('\t').context("unexpected Git output")?;
            let mut about = about.split(' ');
            let (mode, kind, id) = (about.next(), about.next(), about.next());
            let entry = (id.unwrap_or_default(), mode.unwrap_or_default());
            let to = match kind {
                Some("blob") => &mut files,
                _ => &mut modules,
            };
            to.insert(path.to_owned(), (entry.0.into(), entry.1.into()));
        }
        // Git also calls it one when somebody only cloned another project into this one.
        if let Some((list, _)) = files.get(".gitmodules").filter(|_| !modules.is_empty()) {
            let list = self.contents(BTreeSet::from([list.as_str()]))?;
            let list = list.values().map(|text| String::from_utf8_lossy(text));
            let list = list.collect::<String>();
            let paths = list
                .lines()
                .filter_map(|line| line.trim().strip_prefix("path"));
            let paths = paths.filter_map(|rest| rest.trim_start().strip_prefix('='));
            let paths: BTreeSet<_> = paths.map(|path| path.trim().trim_matches('"')).collect();
            modules.retain(|path, _| paths.contains(&**path));
            files.append(&mut modules);
        }
        Ok(files)
    }

    /// The same files as they lie in the folder. What a filter keeps in another form, such as
    /// Git LFS, Git gives in that form for as long as nobody touches it.
    fn as_they_lie(&mut self, files: Files) -> Result<Files> {
        let info = self.objects.with_file_name("info").join("attributes");
        let lists = files.keys().filter(|path| path.ends_with(".gitattributes"));
        let mut lists = lists.map(|path| self.repo.join(path)).chain([info]);
        let words = [&["filter="], OTHER_FORM].concat();
        let odd = |text: String| words.iter().any(|word| text.contains(word));
        if !lists.any(|at| fs::read_to_string(at).is_ok_and(odd)) {
            return Ok(files);
        }
        let mut own = BTreeMap::new();
        for path in self.in_another_form(&files, None)? {
            let at = self.repo.join(&path);
            if at.symlink_metadata().is_ok_and(|about| about.is_file()) {
                own.insert(path, at);
            }
        }
        let new = self.with(&files, &own)?;
        self.remember(&files, &new, own);
        Ok(new)
    }

    /// The files that Git writes into a folder in another form than it keeps them in. With an
    /// index only by what that says, and without those of a filter, which is a program.
    fn in_another_form(&self, files: &Files, index: Option<&Path>) -> Result<BTreeSet<String>> {
        let asked: String = files.keys().map(|path| format!("{path}\0")).collect();
        let mut args = vec!["check-attr", "-z", "--stdin"];
        args.extend(index.map(|_| "--cached"));
        args.extend(["eol", "working-tree-encoding", "ident"]);
        args.extend(index.is_none().then_some("filter"));
        let own = self.memory.join("index");
        let index = index.unwrap_or(&own);
        let said = self.git_on(index, &[], &args, asked.as_bytes(), 1 << 30)?;
        let said = String::from_utf8(said)?;
        let said: Vec<_> = said.split('\0').collect();
        let mut all = BTreeSet::new();
        for [path, name, value] in said.as_chunks::<3>().0 {
            let other = match *name {
                "eol" => *value == "crlf",
                "ident" => *value == "set",
                _ => !["unspecified", "unset", "set"].contains(value),
            };
            if other && source_path(path) {
                all.insert((*path).to_owned());
            }
        }
        Ok(all)
    }

    /// The files of a commit as Git writes them into a new folder.
    fn as_written(&mut self, files: Files, tree: &str) -> Result<Files> {
        let lists = files.iter().filter(|(path, _)| {
            let name = path.rsplit('/').next();
            name == Some(".gitattributes")
        });
        let lists = lists.map(|(_, file)| file.0.as_str()).collect();
        let odd = |text: &Vec<u8>| {
            let text = String::from_utf8_lossy(text);
            OTHER_FORM.iter().any(|word| text.contains(word))
        };
        if !self.contents(lists)?.values().any(odd) {
            return Ok(files);
        }
        let room = Folder::new()?;
        let index = room.path().join("index");
        self.git_on(&index, &[], &["read-tree", tree], &[], 1 << 16)?;
        let own = self.in_another_form(&files, Some(&index))?;
        let folder = room.path().join("files");
        let folder = transport::for_git(&folder);
        let folder = folder.to_str().context("expected a UTF-8 path")?;
        let prefix = format!("--prefix={folder}/");
        let asked: String = own.iter().map(|path| format!("{path}\0")).collect();
        let args = ["checkout-index", "-q", "-z", "--stdin", &prefix];
        self.git_on(&index, &[], &args, asked.as_bytes(), 1 << 16)?;
        let own = own.into_iter().map(|path| {
            let at = Path::new(folder).join(&path);
            (path, at)
        });
        let own = own.filter(|(_, at)| at.symlink_metadata().is_ok_and(|about| about.is_file()));
        let own = own.collect();
        let new = self.with(&files, &own)?;
        self.remember(&files, &new, own);
        Ok(new)
    }

    fn remember(&mut self, files: &Files, new: &Files, own: BTreeMap<String, PathBuf>) {
        for path in own.into_keys() {
            let names = (files[&path].0.clone(), new[&path].0.clone());
            self.filtered.insert(path, names);
        }
    }

    /// The files of a commit, with what Git LFS has here for its notes in them. What it
    /// has not fetched stays a note, and most checks fail with one.
    fn fetched_by_lfs(&mut self, files: Files) -> Result<Files> {
        let lists = files.iter().filter(|(path, _)| {
            let name = path.rsplit('/').next();
            name == Some(".gitattributes")
        });
        let lists = lists.map(|(_, file)| file.0.as_str()).collect();
        let marks = |text: &Vec<u8>| String::from_utf8_lossy(text).contains("filter=lfs");
        if !self.contents(lists)?.values().any(marks) {
            return Ok(files);
        }
        let mut asked: Vec<_> = files.values().filter(|f| f.1 != MODULE).collect();
        asked.sort();
        asked.dedup();
        let asked: String = asked.iter().map(|file| format!("{}\n", file.0)).collect();
        let said = self.git(&["cat-file", "--batch-check"], asked.as_bytes(), 64 << 20)?;
        let said = String::from_utf8(said)?;
        // A note has three lines, and seldom one more for each extension.
        let short = said.lines().filter_map(|row| {
            let (id, size) = row.split_once(" blob ")?;
            (size.parse::<u64>().ok()? <= 1024).then_some(id)
        });
        let short = self.contents(short.collect())?;
        let kept = self.objects.with_file_name("lfs").join("objects");
        let at = |file: &(String, String)| {
            let name = noted(short.get(&file.0)?)?;
            Some(kept.join(&name[..2]).join(&name[2..4]).join(name))
        };
        let notes = files
            .iter()
            .filter_map(|(path, file)| Some((path.clone(), at(file)?)));
        let (own, away): (BTreeMap<_, _>, BTreeMap<_, _>) =
            notes.partition(|(path, at)| source_path(path) && at.is_file());
        if let Some(first) = away.keys().next() {
            let all = away.len();
            eprintln!(
                "Git LFS has not fetched {all} of the files of this commit, such as {first}. \
                 The checks get its notes about them. Fetch them with `git lfs fetch`"
            );
        }
        let new = self.with(&files, &own)?;
        self.remember(&files, &new, own);
        Ok(new)
    }

    /// Which of these contents are not here.
    fn missing(&self, ids: &BTreeSet<&str>) -> Result<Vec<String>> {
        let asked = Vec::from_iter(ids.iter().copied()).join("\n") + "\n";
        let said = self.git(&["cat-file", "--batch-check"], asked.as_bytes(), 64 << 20)?;
        let said = String::from_utf8(said)?;
        let missing = said.lines().filter_map(|row| row.strip_suffix(" missing"));
        Ok(missing.map(str::to_owned).collect())
    }

    /// These files of a commit with others in place of some of them. Each has its
    /// name in the project and the place where it lies now.
    pub(crate) fn with(&self, files: &Files, own: &BTreeMap<String, PathBuf>) -> Result<Files> {
        fs::create_dir_all(self.memory.join("objects"))?;
        let mut paths = String::new();
        for (name, at) in own {
            ensure!(source_path(name), "unsupported file name: {name}");
            let at = transport::for_git(at);
            paths += at.to_str().context("expected a UTF-8 path")?;
            paths.push('\n');
        }
        let args = ["hash-object", "-w", "--no-filters", "--stdin-paths"];
        let ids = String::from_utf8(self.git(&args, paths.as_bytes(), 1 << 20)?)?;
        ensure!(ids.lines().count() == own.len(), "unsupported file name");
        let mut all = files.clone();
        for (name, id) in own.keys().zip(ids.lines()) {
            let file = all.entry(name.clone());
            file.or_insert((String::new(), "100644".into())).0 = id.into();
        }
        Ok(all)
    }

    /// What `checks.json` says in a commit or as it was looked at.
    fn plan(&self, id: &str) -> Result<Vec<u8>> {
        let text = self.git(&["cat-file", "blob", id], &[], spec::MAX);
        text.map_err(|error| match error.to_string().as_str() {
            "command output exceeds limit" => anyhow::anyhow!(TOO_LONG),
            _ => error,
        })
    }

    /// Contents on their way to another computer, as Git sends them.
    fn pack(&self, ids: &[String]) -> Result<Vec<u8>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let asked = ids.join("\n") + "\n";
        self.git(
            &["pack-objects", "-q", "--stdout"],
            asked.as_bytes(),
            2 << 30,
        )
    }

    fn unpack(&self, pack: &[u8]) -> Result<()> {
        self.git(&["unpack-objects", "-q"], pack, 1 << 16).map(drop)
    }

    fn contents(&self, ids: BTreeSet<&str>) -> Result<BTreeMap<String, Vec<u8>>> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut asked = String::new();
        for id in &ids {
            asked.push_str(id);
            asked.push('\n');
        }
        let raw = self.git(&["cat-file", "--batch"], asked.as_bytes(), 2 << 30)?;
        let mut rest = &raw[..];
        let mut out = BTreeMap::new();
        for id in ids {
            let end = rest.iter().position(|b| *b == b'\n');
            let (head, body) = rest.split_at(end.context("unexpected Git output")? + 1);
            let size = std::str::from_utf8(head)?.trim().rsplit(' ').next();
            let size: usize = size.unwrap_or_default().parse().context("missing file")?;
            ensure!(body.len() > size, "unexpected Git output");
            out.insert(id.to_owned(), body[..size].to_vec());
            rest = &body[size + 1..];
        }
        Ok(out)
    }

    /// Make a folder hold exactly these files. Files already right are left
    /// alone, so a build tool sees only what really changed.
    pub(crate) fn lay(&self, dir: &Path, was: &Files, files: &Files) -> Result<()> {
        for path in was.keys().filter(|p| !files.contains_key(*p)) {
            let _ = fs::remove_file(dir.join(path));
            // A file can have the name of its folder now.
            let folders = Path::new(path).ancestors().skip(1);
            let mut folders = folders.take_while(|at| at.file_name().is_some());
            while folders
                .next()
                .is_some_and(|at| fs::remove_dir(dir.join(at)).is_ok())
            {}
        }
        let changed: Vec<_> = files
            .iter()
            .filter(|(path, id)| was.get(*path) != Some(id) && id.1 != MODULE)
            .collect();
        for part in self.parts(changed, PART)? {
            self.lay_part(dir, part)?;
        }
        Ok(())
    }

    /// These files in parts, each with about as many bytes as may be in memory at once.
    fn parts<'f>(&self, files: Vec<Laid<'f>>, most: u64) -> Result<Vec<Vec<Laid<'f>>>> {
        if files.is_empty() {
            return Ok(vec![]);
        }
        let ids: BTreeSet<_> = files.iter().map(|(_, id)| id.0.as_str()).collect();
        let asked = Vec::from_iter(ids).join("\n") + "\n";
        let said = self.git(&["cat-file", "--batch-check"], asked.as_bytes(), 256 << 20)?;
        let said = String::from_utf8(said)?;
        let sizes = said.lines().filter_map(|row| {
            let (id, about) = row.split_once(' ')?;
            Some((id, about.rsplit(' ').next()?.parse::<u64>().ok()?))
        });
        let sizes: BTreeMap<_, _> = sizes.collect();
        let (mut parts, mut bytes) = (vec![vec![]], 0);
        for file in files {
            let size = sizes.get(file.1.0.as_str()).copied().unwrap_or_default();
            // One that is too large by itself is alone, so that a failure names it.
            if bytes + size > most && !parts[parts.len() - 1].is_empty() {
                parts.push(vec![]);
                bytes = 0;
            }
            bytes += size;
            parts.last_mut().expect("a part").push(file);
        }
        Ok(parts)
    }

    fn lay_part(&self, dir: &Path, files: Vec<Laid>) -> Result<()> {
        let ids = files.iter().map(|(_, id)| id.0.as_str()).collect();
        let first = files.first().map_or("", |(path, _)| path);
        let bodies = self.contents(ids);
        let bodies = bodies.with_context(|| format!("cannot copy {first} for a check"))?;
        for (path, (id, mode)) in files {
            ensure!(source_path(path), "unsupported file name: {path}");
            let to = dir.join(path);
            let parent = to.parent().context("missing parent")?;
            fs::create_dir_all(parent)?;
            reopen(parent);
            let _ = fs::remove_file(&to);
            let body = &bodies[id];
            #[cfg(unix)]
            if mode == LINK {
                use std::os::unix::ffi::OsStrExt;
                let target = Path::new(std::ffi::OsStr::from_bytes(body));
                ensure!(
                    stays_inside(dir, &to, target),
                    "the link {path} leads out of the project. Leave it out of `needs` with \"!{path}\""
                );
                std::os::unix::fs::symlink(target, &to)?;
                continue;
            }
            fs::write(&to, body)?;
            #[cfg(unix)]
            if mode == "100755" {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&to, fs::Permissions::from_mode(0o755))?;
            }
            #[cfg(not(unix))]
            let _ = mode;
        }
        Ok(())
    }
}

/// The links of a project that lead out of it. No check can have one.
fn ways_out(source: &Source, files: &Files) -> Result<Vec<String>> {
    #[cfg(unix)]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let links = files.iter().filter(|(_, id)| id.1 == LINK);
        let bodies = source.contents(links.clone().map(|(_, id)| id.0.as_str()).collect())?;
        let top = Path::new("/project");
        let inside = |path: &str, id: &str| {
            let target = Path::new(OsStr::from_bytes(&bodies[id]));
            stays_inside(top, &top.join(path), target)
        };
        let out = links.filter(|(path, id)| !inside(path, &id.0));
        Ok(out.map(|(path, _)| path.clone()).collect())
    }
    #[cfg(windows)]
    {
        let _ = (source, files);
        Ok(vec![])
    }
}

/// A link in a check folder may only name a place still inside that folder.
#[cfg(unix)]
fn stays_inside(root: &Path, link: &Path, target: &Path) -> bool {
    if target.is_absolute() {
        return false;
    }
    let mut held = Vec::new();
    let Some(parent) = link.parent() else {
        return false;
    };
    let Ok(rel) = parent.strip_prefix(root) else {
        return false;
    };
    held.extend(rel.components());
    for part in target.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if held.pop().is_none() {
                    return false;
                }
            }
            std::path::Component::Normal(name) => held.push(std::path::Component::Normal(name)),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return false,
        }
    }
    true
}

/// The files each file names. A name counts where it is written in full, or on
/// a line that imports it. Missing one is safe: the check fails in its small
/// folder and gets the whole set instead. A pattern such as `*.py` is different: a
/// test that looks at all it finds passes without the file that is missing. So it
/// names every file with that ending.
type Links<'a> = HashMap<&'a str, BTreeSet<&'a str>>;

pub(crate) fn links<'a>(among: &'a Files, text: &BTreeMap<String, Vec<u8>>) -> Links<'a> {
    let (mut names, mut stems) = (Links::new(), Links::new());
    for path in among.keys() {
        let base = path.rsplit('/').next().unwrap_or(path);
        names.entry(base).or_default().insert(path);
        let stem = base.split('.').next().unwrap_or(base);
        stems.entry(stem).or_default().insert(path);
        // A Python package goes by the name of its folder.
        if let Some(folder) = path.strip_suffix("/__init__.py") {
            let name = folder.rsplit('/').next().unwrap_or(folder);
            stems.entry(name).or_default().insert(path);
        }
    }
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut out = Links::new();
    for (path, (id, _)) in among {
        // A document may be read by a test, but it uses none of what it names.
        let prose = [".md", ".txt", ".html", ".css", ".svg"];
        let Some(body) = text
            .get(id)
            .filter(|_| !prose.iter().any(|end| path.ends_with(end)))
        else {
            continue;
        };
        let near = out.entry(path).or_default();
        if path.ends_with(".py") {
            // Python and pytest read these on the way to it, and nobody names them.
            let above = path.match_indices('/').map(|(n, _)| &path[..=n]);
            for folder in std::iter::once("").chain(above) {
                let own = ["__init__.py", "conftest.py"].map(|name| format!("{folder}{name}"));
                near.extend(
                    own.iter()
                        .filter_map(|p| Some(among.get_key_value(p)?.0.as_str())),
                );
            }
        }
        for line in String::from_utf8_lossy(body).lines() {
            for end in line.split('*').skip(1) {
                let end = end.split(|c| !part(c)).next().unwrap_or_default();
                if end.starts_with('.') && end.ends_with(char::is_alphanumeric) {
                    let found = among.keys().filter(|path| path.ends_with(end));
                    near.extend(found.map(String::as_str));
                }
            }
            let start = line.trim_start();
            let import = ["import ", "from ", "mod ", "use ", "export ", "require"]
                .iter()
                .any(|k| start.starts_with(k))
                || line.contains("import(")
                || line.contains("import_module(")
                || line.contains("require(");
            for word in line.split(|c| !part(c)) {
                near.extend(names.get(word.trim_matches('.')).into_iter().flatten());
                if import {
                    near.extend(word.split('.').filter_map(|w| stems.get(w)).flatten());
                }
            }
        }
    }
    out
}

/// A file, the files it names, and the files those name in turn.
pub(crate) fn follow<'a>(start: &'a str, links: &Links<'a>) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::from([start]);
    let mut open = vec![start];
    while let Some(path) = open.pop() {
        for near in links.get(path).into_iter().flatten() {
            if found.insert(near) {
                open.push(near);
            }
        }
    }
    found
}

/// What earlier runs taught about one check.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Habit {
    seconds: f64,
    /// It uses files that nothing it names leads to.
    #[serde(default)]
    wide: bool,
    /// The versions of the tools with which it failed since it last passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
}

/// Keep what this run learned beside what others learned at the same time.
fn learn(memory: &Path, new: Map<Habit>) -> Result<()> {
    let _guard = wait(&memory.join("habits.lock"))?;
    let at = memory.join("habits.json");
    // They only save time. Damaged ones are learned again.
    let mut all: Map<Habit> = read(&at).unwrap_or_default();
    all.extend(new);
    save(&at, &all)
}

struct Check<'a> {
    id: String,
    group: &'a Group,
    run: Vec<String>,
    files: Files,
    /// Everything the group allows, when `files` is a smaller guess.
    all: Option<Files>,
    /// The group whose build it uses.
    build: Option<&'a Group>,
    /// What that build is made of, when it belongs to another group. The check
    /// then has a folder of its own.
    base: Option<Files>,
    /// What `first` reads, so a pass ends when those files change.
    made_of: Files,
    key: String,
    known: bool,
    /// Seconds it may take.
    limit: u64,
    /// Why it would pass without having looked at anything. It fails then.
    idle: Option<String>,
}

struct Outcome {
    id: String,
    seconds: f64,
    passed: bool,
    /// With everything the group allows.
    wide: bool,
    /// It was stopped, because its time was up.
    late: bool,
    /// What the first try said, when there was a second.
    first: Option<String>,
    /// What went wrong on this computer, so the check itself said nothing.
    error: Option<String>,
    log: PathBuf,
}

/// What a group's build is called where checks are listed.
fn first(group: &Group) -> String {
    format!("{}: first", group.id)
}

/// The checks that failed in what `spool check` said, here or on another
/// computer. The last try of each one counts.
pub(crate) fn failed(said: &str) -> Vec<String> {
    let mut failed = BTreeSet::new();
    for line in said.lines() {
        let passed = line.contains("✓ ");
        let after = line.split_once(if passed { "✓ " } else { "✗ " });
        // Its name, and then how long it took.
        let id = after.and_then(|(_, row)| row.trim_end().rsplitn(3, ' ').nth(2));
        match id {
            Some(id) if passed => _ = failed.remove(id),
            Some(id) => _ = failed.insert(id.to_owned()),
            None => {}
        }
    }
    failed.into_iter().collect()
}

/// How test programs and compilers begin the line that says what failed.
const FAILS: &[&str] = &[
    "not ok ",
    "FAIL: ",
    "ERROR: ",
    "--- FAIL: ",
    "FAILED ",
    "✘ ",
    "✖ ",
    "error: ",
    "error[",
];

/// Whether this line says what failed. Cargo names the test first.
pub(crate) fn fails(line: &str) -> bool {
    let line = line.trim();
    FAILS.iter().any(|begin| line.starts_with(begin))
        || line.ends_with(" FAILED")
        || line.contains(" panicked at ")
}

/// What a log says, without the middle of a very long one.
fn read_log(log: &Path) -> std::io::Result<String> {
    const PART: u64 = 4 << 20;
    let mut file = File::open(log)?;
    let mut text = vec![];
    (&mut file).take(PART).read_to_end(&mut text)?;
    let rest = file.metadata()?.len().saturating_sub(PART);
    if rest > PART {
        text.extend("\n…\n".bytes());
        file.seek(SeekFrom::End(-(PART as i64)))?;
    }
    file.take(PART).read_to_end(&mut text)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The last line of a log that says something, or that says what failed.
pub(crate) fn last_line(log: &Path) -> Result<String> {
    let text = read_log(log)?;
    let said = || text.lines().rev().filter(|line| !line.trim().is_empty());
    let line = said().find(|line| fails(line)).or_else(|| said().next());
    Ok(line.unwrap_or_default().trim().chars().take(300).collect())
}

fn tail(log: &Path) -> String {
    reason(&read_log(log).unwrap_or_default(), 30)
}

/// The lines of a log that have the reason, at most so many. They begin with the
/// first one that says what failed. If none does, they are the end.
fn reason(text: &str, most: usize) -> String {
    let lines: Vec<_> = text.lines().collect();
    let last = lines.len().saturating_sub(most);
    let from = lines.iter().position(|line| fails(line)).unwrap_or(last);
    if from >= last {
        return lines[from..].join("\n");
    }
    // It can fail again later, or say at the end how many did.
    let head = most * 2 / 3;
    let (start, rest) = (&lines[from..from + head], &lines[last + head + 1..]);
    [start, &["…"], rest].concat().join("\n")
}

/// The files of a project that a text names, also from another folder or through one.
fn named<'a>(text: &str, files: &'a Files) -> BTreeSet<&'a str> {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/');
    let mut found = BTreeSet::new();
    for line in text.lines() {
        // Python tells the name of a module, and not where it looked.
        let module = line.contains("No module named");
        for word in line.split(|c| !part(c)) {
            let word = match module {
                true => format!("{}.py", word.replace('.', "/")),
                false => word.trim_end_matches('.').to_owned(),
            };
            let mut at = vec![];
            for step in word.split('/') {
                match step {
                    "" | "." => {}
                    ".." => drop(at.pop()),
                    step => at.push(step),
                }
            }
            let ends = (0..at.len()).map(|n| at[n..].join("/"));
            // One name alone can be a file of something else.
            let mut ends = ends.filter(|end| end.contains('/') || *end == word);
            found.extend(ends.find_map(|end| Some(files.get_key_value(&end)?.0.as_str())));
            if module {
                let end = format!("/{word}");
                let there = files.keys().filter(|path| path.ends_with(&end));
                found.extend(there.map(String::as_str));
            }
        }
    }
    found
}

struct Room<'a> {
    source: Source<'a>,
    memory: &'a Path,
    /// Each tool that the plan names, and its version.
    tools: Vec<(String, String)>,
}

/// The same folder or file in two places.
fn unlink(here: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::remove_file(here)?;
    #[cfg(windows)]
    fs::remove_dir(here)?;
    Ok(())
}

fn link(there: &Path, here: &Path) -> Result<()> {
    fs::create_dir_all(here.parent().context("missing parent")?)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(there, here)?;
    #[cfg(windows)]
    if there.is_dir() {
        std::os::windows::fs::symlink_dir(there, here)?;
    } else {
        std::os::windows::fs::symlink_file(there, here)?;
    }
    Ok(())
}

/// A name for these versions of the tools.
fn versions(tools: &[String]) -> String {
    hash(&tools).expect("they are texts")[..16].into()
}

/// What was built, also where the project has files of its own in the same folder.
fn lend(there: &Path, here: &Path) -> Result<()> {
    match here.symlink_metadata() {
        Ok(own) if own.is_dir() && there.is_dir() => {
            for item in fs::read_dir(there)? {
                let item = item?;
                lend(&item.path(), &here.join(item.file_name()))?;
            }
            return Ok(());
        }
        Ok(own) if own.is_dir() => wipe(here)?,
        Ok(_) => fs::remove_file(here)?,
        Err(_) => {}
    }
    link(there, here)
}

impl Room<'_> {
    fn said(&self) -> Vec<String> {
        self.tools.iter().map(|(_, said)| said.clone()).collect()
    }

    fn key(&self, check: &Check, files: &Files) -> Result<String> {
        self.key_of(&self.said(), check, files)
    }

    /// The name of a pass that was earned with these tools, here or on another
    /// computer with the same system.
    fn key_of(&self, tools: &[String], check: &Check, files: &Files) -> Result<String> {
        let place = (std::env::consts::OS, std::env::consts::ARCH);
        let (run, group) = (&check.run, check.group);
        let (first, env) = (&group.first, &group.env);
        let own = hash(&("check-v1", place, tools, run, first, env, files))?;
        let own = if check.made_of.keys().any(|path| !files.contains_key(path)) {
            hash(&(own, &check.made_of))?
        } else {
            own
        };
        let own = match (check.build, &check.base) {
            (Some(build), Some(base)) => hash(&(own, &build.first, base))?,
            _ => own,
        };
        let built = check.build.map_or(&[][..], |build| &build.env);
        with_values(own, group.env.iter().chain(built))
    }

    /// The checks of which nobody knows how they do with any of these versions of the tools,
    /// only with others. Those that never ran here are not among them.
    fn outdated(&self, now: &[String], habits: &Map<Habit>) -> Result<BTreeSet<String>> {
        let mut old = BTreeMap::new();
        for item in fs::read_dir(self.memory.join("passed"))?.flatten() {
            // Another run can take it back in this moment.
            let pass = fs::read_to_string(item.path()).unwrap_or_default();
            let mut lines = pass.lines();
            if let Some(id) = lines.next() {
                // An older Spool did not write down the versions.
                let other = lines
                    .next()
                    .is_some_and(|with| !now.iter().any(|n| n == with));
                *old.entry(id.to_owned()).or_insert(true) &= other;
            }
        }
        let failed = |id: &String| habits.get(id).and_then(|h| h.failed.as_ref());
        old.retain(|id, old| *old && !failed(id).is_some_and(|with| now.contains(with)));
        Ok(old.into_keys().collect())
    }

    /// Take away what a commit has just like this, and say how many that were.
    fn same(
        &self,
        plan: &Plan,
        chosen: &[&Group],
        checks: &mut Vec<Check>,
        commit: &str,
        habits: &Map<Habit>,
        now: &[String],
    ) -> Result<usize> {
        let mut files = self.source.files(&self.source.tree(Some(commit))?)?;
        for (path, (git, own)) in &self.source.filtered {
            // Git says that it is the same there.
            if let Some(file) = files.get_mut(path).filter(|file| file.0 == *git) {
                file.0.clone_from(own);
            }
        }
        // A commit whose `checks.json` cannot be used checks nothing.
        let Ok(Some(was)) = committed_plan(&self.source, &files) else {
            return Ok(0);
        };
        if was.tools != plan.tools {
            return Ok(0);
        }
        let groups = was.groups.iter();
        let groups: Vec<_> = groups
            .filter(|g| chosen.iter().any(|c| c.id == g.id))
            .collect();
        let Ok(before) = plan_checks(self, &was, &groups, &files, habits) else {
            return Ok(0);
        };
        let before: BTreeMap<_, _> = before.iter().map(|c| (c.id.as_str(), c)).collect();
        let all = checks.len();
        // The files alone do not say that a change brings another version of a tool.
        let old = self.outdated(now, habits)?;
        checks.retain(|c| {
            let same = !old.contains(&c.id)
                && before.get(c.id.as_str()).is_some_and(|was| {
                    // Nobody knows yet whether a new one also reads what it does not name.
                    was.key == c.key && (habits.contains_key(&c.id) || was.all == c.all)
                });
            !same
        });
        Ok(all - checks.len())
    }

    fn pass(&self, key: &str) -> PathBuf {
        self.memory.join("passed").join(key)
    }

    /// Remember a pass with these versions of the tools.
    fn passed(&self, key: &str, id: &str, tools: &[String]) -> Result<()> {
        // A half-written pass must not count on the next run.
        let mut temp = tempfile::NamedTempFile::new_in(self.memory.join("passed"))?;
        writeln!(temp, "{id}\n{}", versions(tools))?;
        crate::store::replace(temp, &self.pass(key))
    }

    /// It failed, so an earlier pass on the same files says nothing more, wherever it
    /// was earned.
    fn unlearn(&self, check: &Check, elsewhere: &[Vec<String>]) -> Result<()> {
        for files in [Some(&check.files), check.all.as_ref()]
            .into_iter()
            .flatten()
        {
            let there = elsewhere
                .iter()
                .map(|tools| self.key_of(tools, check, files));
            for key in there.chain([self.key(check, files)]) {
                let _ = fs::remove_file(self.pass(&key?));
            }
        }
        Ok(())
    }

    /// Whether it ends well, and if not, whether only its time was up.
    fn command(
        &self,
        id: &str,
        argv: &[String],
        env: &[String],
        extra: &[(&str, &str)],
        limit: u64,
        dir: &Path,
    ) -> Result<(bool, bool)> {
        let (log, began) = (&self.log(id), Instant::now());
        let file = File::create(log)?;
        // A shell gives it back the person's umask. Rust could do that only in a
        // copy of this process, which macOS may kill while others run beside it.
        #[cfg(unix)]
        let argv = &{
            let start = format!("umask {:o} && exec \"$0\" \"$@\"", crate::umask());
            [&["/bin/sh".into(), "-c".into(), start], argv].concat()
        };
        let mut command = transport::command(argv, dir, env)?;
        command.envs(transport::own_python(dir));
        for (key, value) in extra {
            command.env(key, value);
        }
        // Too slow counts as a failure of the check, not of Spool.
        let run = || transport::run_check(command, limit * 1000, file);
        let out = transport::ends_with_spool(run);
        transport::leave_if_interrupted();
        // For whoever watches. The report follows on stdout.
        let mark = if matches!(out, Ok(true)) {
            "✓"
        } else {
            "✗"
        };
        // It can be the name of a file that somebody else sent.
        let (id, seconds) = (show::plain(id), began.elapsed().as_secs_f64());
        eprintln!("{mark} {id} {seconds:.1} s");
        if let Err(error) = &out {
            let mut file = File::options().append(true).open(log)?;
            writeln!(file, "\nspool: {error}")?;
        }
        let late = out.as_ref().is_err_and(transport::late);
        Ok((out.unwrap_or(false), late))
    }

    /// What the group builds before its checks run. If it is still there, or
    /// another folder of this project has it, nothing runs.
    fn first(&self, group: &Group, files: &Files, dir: &Path, own: &[&Check]) -> Result<bool> {
        if group.first.is_empty() {
            return Ok(true);
        }
        let Some(made) = self.made(group, files)? else {
            return self.build(group, dir, own);
        };
        let note = dir.join(&group.keep[0]).join(NOTE);
        if fs::read_to_string(&note).is_ok_and(|was| was == made) {
            return Ok(true);
        }
        // Whoever comes second waits here, and does not install the same again.
        let shelf = Shelf::open(self.memory, group, &made)?;
        if !shelf.as_ref().is_some_and(|shelf| shelf.fill(group, dir)) {
            // It is about what was there before.
            let _ = fs::remove_file(&note);
            if !self.build(group, dir, own)? {
                return Ok(false);
            }
            let mut loose = vec![];
            unkept(dir, "", group, files, &mut loose)?;
            if loose.is_empty() {
                return self.hold(group, &made, dir, shelf).map(|()| true);
            }
            // These are gone before the next run, so it has to install again.
            eprintln!(
                "{}: it also makes {}. Add that to `keep` in {FILE}, or it runs each time",
                first(group),
                loose.join(", ")
            );
            return Ok(true);
        }
        fs::write(&note, &made)?;
        Ok(true)
    }

    /// What `first` just made in this folder is good until its files change.
    fn hold(&self, group: &Group, made: &str, dir: &Path, shelf: Option<Shelf>) -> Result<()> {
        if let Some(shelf) = shelf {
            shelf.take(group, dir)?;
        }
        // Without anything to install there may be no folder.
        let at = dir.join(&group.keep[0]);
        fs::create_dir_all(&at)?;
        Ok(fs::write(at.join(NOTE), made)?)
    }

    /// A name for what `first` makes of these files. Nothing if it has to run each time.
    fn made(&self, group: &Group, files: &Files) -> Result<Option<String>> {
        made(group, files, &self.tools)
    }

    /// A check failed. That can come from what `first` made, so it is made anew.
    fn forget(&self, check: &Check, kept: Option<&Shared>) {
        let (Some(keep), Some(kept)) = (check.build.and_then(|b| b.keep.first()), kept) else {
            return;
        };
        let note = kept.dir.join(keep).join(NOTE);
        if let Ok(made) = fs::read_to_string(&note) {
            let _ = fs::remove_file(note);
            let _ = fs::remove_file(Shelf::at(self.memory, &made).with_extension("json"));
        }
    }

    fn build(&self, group: &Group, dir: &Path, own: &[&Check]) -> Result<bool> {
        let (argv, env) = (&group.first, &group.env);
        let ids = own
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let ids = [("SPOOL_CHECK_IDS", ids.as_str())];
        Ok(self.command(&first(group), argv, env, &ids, 3600, dir)?.0)
    }

    /// How much disk a group's build takes, as far as this computer knows.
    fn size(&self, group: &Group) -> u64 {
        let known = self.memory.join("built").join(&group.id).join("0.size");
        read(&known).unwrap_or(away::BUILD)
    }

    /// Where its group was built, or in a fresh folder with a few files and what
    /// another group built. Says whether it passes, and if not, whether only its time was up.
    /// To lay out that folder can take long, and is none of its time.
    fn check(
        &self,
        check: &Check,
        files: &Files,
        kept: Option<&Shared>,
        limit: u64,
    ) -> Result<(bool, bool)> {
        let (id, env) = (&check.id, &check.group.env);
        let run = |dir: &Path| self.command(id, &check.run, env, &[], limit, dir);
        if let Some(kept) = kept.filter(|_| check.group.built()) {
            return run(&kept.dir);
        }
        let dir = Folder::new()?;
        // Without links on the way, as a real checkout would be.
        let path = dir.path().canonicalize()?;
        self.source.lay(&path, &Files::new(), files)?;
        if let (Some(kept), Some(build)) = (kept, check.build) {
            for name in build.keep.iter().filter(|n| kept.dir.join(n).exists()) {
                lend(&kept.dir.join(name), &path.join(name))?;
            }
        }
        run(&path)
    }

    /// The computer stood in its way, such as with a full disk, so it could not even begin or
    /// was not brought to its end.
    fn broke(&self, id: String, why: &anyhow::Error, second: bool, began: Instant) -> Outcome {
        let (log, seconds) = (self.log(&id), began.elapsed().as_secs_f64());
        eprintln!("✗ {} {seconds:.1} s", show::plain(&id));
        // Before a second try, it has what the first one said.
        let file = File::options()
            .create(true)
            .append(second)
            .write(true)
            .truncate(!second)
            .open(&log);
        let error = format!("{why:#}");
        let _ = file.and_then(|mut file| writeln!(file, "\nspool: {error}"));
        Outcome {
            id,
            seconds,
            passed: false,
            wide: false,
            late: false,
            first: None,
            error: Some(error),
            log,
        }
    }

    /// The same for one that has nothing to look at. Here the project is to blame.
    fn idle(&self, check: &Check, why: &str) -> Outcome {
        let why = anyhow::anyhow!("{why}");
        let outcome = self.broke(check.id.clone(), &why, false, Instant::now());
        Outcome {
            error: None,
            ..outcome
        }
    }

    /// The file is there, and the check says that it is not. Whoever reads that needs a hint.
    fn hint(&self, id: &str, gets: &Files, project: &Files) -> Result<()> {
        let log = self.log(id);
        let text = tail(&log);
        let missing = named(&text, project).into_iter();
        let missing: Vec<_> = missing.filter(|f| !gets.contains_key(*f)).take(5).collect();
        if !missing.is_empty() {
            let mut log = File::options().append(true).open(log)?;
            writeln!(
                log,
                "\nThe project has {}, but this check does not get it. If it needs that, add it to `needs` in {FILE}.",
                missing.join(", ")
            )?;
        }
        Ok(())
    }

    fn log(&self, id: &str) -> PathBuf {
        let name: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '.'
                }
            })
            .collect();
        self.memory.join("logs").join(name + ".log")
    }
}

/// A name that also depends on the values of these variables. It is a digest, so none of
/// them is written down. Where this computer has a tool, a cache or a home, and how it
/// reaches the network, would make a pass worth nothing for anybody else, and rarely
/// decides one.
fn with_values<'a>(name: String, env: impl Iterator<Item = &'a String>) -> Result<String> {
    let mut values = BTreeMap::new();
    for key in env.filter(|key| !key.to_ascii_uppercase().ends_with("_PROXY")) {
        if let Some(value) = std::env::var_os(key) {
            let place = Path::new(&value).is_absolute();
            let value = (!place).then(|| value.as_encoded_bytes().to_vec());
            values.insert(key, value);
        }
    }
    match values.is_empty() {
        true => Ok(name),
        false => hash(&(name, values)),
    }
}

fn made(group: &Group, files: &Files, tools: &[(String, String)]) -> Result<Option<String>> {
    let from = select(files, &group.first_needs);
    if from.is_empty() {
        return Ok(None);
    }
    let place = (std::env::consts::OS, std::env::consts::ARCH);
    let uses = |name: &String| name == "node" || *name == group.first[0];
    let tools: Vec<_> = tools.iter().filter(|(name, _)| uses(name)).collect();
    let how = (&group.first, &group.keep, &group.env);
    if SHARED && Shelf::packages(group) {
        let env = package_env(group)?;
        let env: Vec<_> = env
            .iter()
            .map(|(key, value)| (key.as_encoded_bytes(), value.as_encoded_bytes()))
            .collect();
        return hash(&("first-package-v2", place, tools, how, from, env)).map(Some);
    }
    let name = hash(&("first-v1", place, tools, how, from))?;
    with_values(name, group.env.iter()).map(Some)
}

fn package_setting(group: &Group, key: &std::ffi::OsStr) -> bool {
    let Some(key) = key.to_str() else {
        return false;
    };
    let upper = key.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "PATH"
            | "HOME"
            | "CI"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "ALL_PROXY"
            | "NO_PROXY"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "XDG_CONFIG_HOME"
            | "XDG_DATA_HOME"
    ) || ["NODE_", "NPM_", "PNPM_", "YARN_", "BUN_", "COREPACK_"]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        || group.env.iter().any(|name| name == key)
}

type PackageEnv = BTreeMap<std::ffi::OsString, std::ffi::OsString>;

fn package_env(group: &Group) -> Result<PackageEnv> {
    let installer = transport::command(&group.first, Path::new("."), &group.env)?;
    Ok(installer
        .get_envs()
        .filter(|(key, _)| package_setting(group, key))
        .filter_map(|(key, value)| Some((key.to_owned(), value?.to_owned())))
        .collect())
}

fn same_package_env(group: &Group) -> Option<()> {
    let check = package_env(group).ok()?;
    let mut proof: PackageEnv = std::env::vars_os()
        .filter(|(key, _)| package_setting(group, key))
        .collect();
    if !check.contains_key(std::ffi::OsStr::new("HOME"))
        && let Some(home) = proof.remove(std::ffi::OsStr::new("HOME"))
    {
        // The shell and package managers fall back to the account's home.
        let default = std::process::Command::new("/bin/bash")
            .args(["--posix", "-c", "printf %s ~"])
            .env_clear()
            .output()
            .ok()?;
        if !default.status.success() || default.stdout != home.as_encoded_bytes() {
            return None;
        }
    }
    (check == proof).then_some(())
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ProofPackages {
    build: Group,
    pub(crate) test: Vec<String>,
    tools: Vec<Vec<String>>,
}

impl ProofPackages {
    /// Restore each copy before running either test, or use the original command.
    pub(crate) fn stage<'a>(
        &self,
        source: &Source,
        kept: &Kept,
        trees: impl IntoIterator<Item = &'a Files>,
    ) -> Option<Vec<tempfile::TempDir>> {
        if !SHARED || !Shelf::packages(&self.build) {
            return None;
        }
        same_package_env(&self.build)?;
        let mut trees = trees.into_iter().peekable();
        // As `spool check` asks, or the packages that it installed would not be found.
        let asked = outside(source, &self.tools, &[&self.build.needs], trees.peek()?).ok()?;
        let tools = self
            .tools
            .iter()
            .zip(asked)
            .map(|(tool, said)| {
                let said = said.or_else(|| version(tool, &source.repo))?;
                Some((tool.first()?.clone(), said))
            })
            .collect::<Option<Vec<_>>>()?;
        trees
            .map(|files| {
                let key = made(&self.build, files, &tools).ok()??;
                let memory = source.memory;
                if !Shelf::at(memory, &key).with_extension("json").exists()
                    || self
                        .build
                        .keep
                        .iter()
                        .any(|name| files.keys().any(|path| Path::new(path).starts_with(name)))
                {
                    return None;
                }
                let folder = kept.stage_proof(source, files).ok()?;
                let shelf = Shelf::open(memory, &self.build, &key).ok()??;
                shelf.fill(&self.build, folder.path()).then_some(folder)
            })
            .collect()
    }
}

/// Whether folders share packages. On Windows links between folders need more care.
const SHARED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

/// Installed packages that every folder of this project can have. To install them
/// takes a minute on a busy computer, and a copy of all of them a second.
struct Shelf {
    at: PathBuf,
    _guard: File,
}

impl Shelf {
    /// It looks like any other build, so it goes when nobody used it for two days.
    fn at(memory: &Path, made: &str) -> PathBuf {
        let name = format!("first-{}", &made[..made.len().min(16)]);
        memory.join("built").join(name).join("0")
    }

    fn packages(group: &Group) -> bool {
        !group.keep.is_empty()
            && group
                .keep
                .iter()
                .all(|k| source_path(k) && Path::new(k).ends_with(PACKAGES))
    }

    fn open(memory: &Path, group: &Group, made: &str) -> Result<Option<Self>> {
        if !SHARED || !Self::packages(group) {
            return Ok(None);
        }
        let at = Self::at(memory, made);
        fs::create_dir_all(at.parent().context("missing parent")?)?;
        let _guard = wait(&at.with_extension("lock"))?;
        Ok(Some(Self { at, _guard }))
    }

    /// Put what is here into a folder. False if it has to be installed.
    fn fill(&self, group: &Group, dir: &Path) -> bool {
        // The list is written last, so what has one is whole. It also tells when this
        // was last of use.
        let list = self.at.with_extension("json");
        list.exists()
            && group.keep.iter().enumerate().all(|(n, name)| {
                let (from, to) = (self.at.join(n.to_string()), dir.join(name));
                (!to.exists() || wipe(&to).is_ok())
                    && to.parent().is_some_and(|at| fs::create_dir_all(at).is_ok())
                    && twin(&from, &to)
            })
            && save(&list, &group.first).is_ok()
    }

    /// Keep what was just installed in a folder.
    fn take(&self, group: &Group, dir: &Path) -> Result<()> {
        // What is there may be from before a check failed with it.
        let _ = Kept::remove(&self.at);
        fs::create_dir_all(&self.at)?;
        let mut all = group.keep.iter().enumerate();
        if all.all(|(n, name)| twin(&dir.join(name), &self.at.join(n.to_string()))) {
            save(&self.at.with_extension("json"), &group.first)?;
        }
        Ok(())
    }
}

/// A folder once more, with all it holds. It is one step and takes no room until
/// one of the two changes. False where the disk cannot do that.
#[cfg(target_os = "macos")]
fn twin(from: &Path, to: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let path = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let (Ok(from), Ok(to)) = (path(from), path(to)) else {
        return false;
    };
    // SAFETY: both are texts that end with a zero and live until it returns.
    unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) == 0 }
}
/// A folder once more, with all it holds. A disk that can share the content of files
/// does so. Nothing stays of a copy that broke off.
#[cfg(target_os = "linux")]
fn twin(from: &Path, to: &Path) -> bool {
    let done = replicate(from, to).is_ok();
    if !done {
        let _ = wipe(to);
    }
    done
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn twin(_: &Path, _: &Path) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn replicate(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let (at, copy, kind) = (item.path(), to.join(item.file_name()), item.file_type()?);
        if kind.is_dir() {
            replicate(&at, &copy)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&at)?, copy)?;
        } else if kind.is_file() {
            fs::copy(&at, &copy)?;
            // A tool can take what looks new for something that has to be built.
            let file = File::open(&copy)?;
            file.set_modified(item.metadata()?.modified()?)?;
        } else {
            return Err(std::io::ErrorKind::Unsupported.into());
        }
    }
    // Last, because nobody can write into some of them.
    fs::set_permissions(to, from.metadata()?.permissions())
}

/// Folders with packages that `first` made and `keep` does not name, such as that of a
/// new member of a workspace.
fn unkept(top: &Path, at: &str, group: &Group, files: &Files, out: &mut Vec<String>) -> Result<()> {
    for item in fs::read_dir(top.join(at))? {
        let item = item?;
        let name = format!("{at}{}", item.file_name().to_string_lossy());
        if !item.file_type()?.is_dir() || group.keep.contains(&name) {
            continue;
        }
        let inside = format!("{name}/");
        if item.file_name() != PACKAGES {
            unkept(top, &inside, group, files, out)?;
        } else if !files.keys().any(|path| path.starts_with(&inside)) {
            out.push(name);
        }
    }
    Ok(())
}

/// Bytes of all files in a folder and below.
fn weight(dir: &Path) -> u64 {
    let items = fs::read_dir(dir).into_iter().flatten().flatten();
    items
        .map(|item| match item.metadata() {
            Ok(m) if m.is_dir() => weight(&item.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// When a file last changed, and its size. Nothing if it is not there.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(at: &Path) -> Stamp {
    let about = at.symlink_metadata().ok()?;
    // Unlike the time of the last write, nobody can set this one back. It also
    // tells of a new mode.
    #[cfg(unix)]
    let time = {
        use std::os::unix::fs::MetadataExt;
        let seconds = about.ctime().try_into().ok()?;
        SystemTime::UNIX_EPOCH + std::time::Duration::new(seconds, about.ctime_nsec() as u32)
    };
    #[cfg(not(unix))]
    let time = about.modified().ok()?;
    Some((time, about.len()))
}

/// A folder kept between runs, for a group that builds something first.
pub(crate) struct Kept {
    pub(crate) dir: PathBuf,
    list: PathBuf,
    keep: Vec<String>,
    /// All that was laid out here the last time. Nothing if nobody knows.
    last: Option<BTreeSet<String>>,
    was: Files,
    /// When each of these was laid out.
    laid: Map<Stamp>,
    /// What `first` made outside of `keep`, and each file of the project that it changed.
    /// A folder has a slash at its end.
    made: Map<Stamp>,
    _guard: File,
}

const PROOF_BUILD: &str = ".proof-tree";

impl Kept {
    fn proof_copy(&self) -> std::io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(self.list.with_extension(""))
    }

    pub(crate) fn stage_proof(&self, source: &Source, files: &Files) -> Result<tempfile::TempDir> {
        let dir = self.proof_copy()?;
        source.lay(dir.path(), &Files::new(), files)?;
        Ok(dir)
    }

    pub(crate) fn take_proof(memory: &Path, keep: &[String]) -> Result<Self> {
        Self::take_slot(memory, PROOF_BUILD, keep, Some("checkout"))
    }

    pub(crate) fn proof_time(&self, name: String) -> PathBuf {
        self.list.with_file_name(name + ".time")
    }

    /// The first folder nobody else is using, cleared of what earlier checks
    /// left behind. Only `keep` survives.
    pub(crate) fn take(memory: &Path, name: &str, keep: &[String]) -> Result<Self> {
        Self::take_slot(memory, name, keep, None)
    }

    fn take_slot(
        memory: &Path,
        name: &str,
        keep: &[String],
        checkout: Option<&str>,
    ) -> Result<Self> {
        let base = memory.join("built").join(name);
        fs::create_dir_all(&base)?;
        for n in 0.. {
            ensure!(n < 32, "too many builds of {name} at once");
            let Ok(guard) = lock(&base.join(format!("{n}.lock"))) else {
                continue;
            };
            let slot = base.join(n.to_string());
            let dir = checkout.map_or_else(|| slot.clone(), |name| slot.join(name));
            let list = base.join(format!("{n}.json"));
            let blocked = |why: anyhow::Error| {
                // Files of somebody else, as a container leaves them.
                let dir = dir.display();
                eprintln!("{dir} cannot be cleared: {why:#}. Another folder takes its place");
            };
            // A build tool adds files for every change and rarely takes any
            // away. Grown to several times its first size, it starts again.
            let (size, size_at) = (weight(&dir), slot.with_extension("size"));
            match read::<u64>(&size_at) {
                Ok(first) if size > 3 * first.max(1 << 30) => {
                    if let Err(why) = Self::remove(&slot) {
                        blocked(why);
                        continue;
                    }
                }
                Err(_) if size > 0 => save(&size_at, &size)?,
                _ => {}
            }
            fs::create_dir_all(&dir)?;
            // Without a list that can be read, it is laid out again from nothing.
            let known: Option<(Files, Map<Stamp>)> = read(&list).ok();
            let last = known.as_ref().map(|(was, _)| was.keys().cloned().collect());
            let (mut was, laid) = known.unwrap_or_default();
            // So is a file that a check changed or took away since.
            was.retain(|path, _| {
                let at = stamp(&dir.join(path));
                at.is_some() && laid.get(path) == Some(&at)
            });
            let stays = &mut |name: &str| was.contains_key(name);
            if let Err(why) = Self::clear(&dir, Path::new(""), keep, stays) {
                blocked(why);
                continue;
            }
            return Ok(Self {
                dir,
                list,
                keep: keep.to_vec(),
                last,
                was,
                laid,
                made: Map::new(),
                _guard: guard,
            });
        }
        unreachable!()
    }

    /// Whether the next one to take a folder finds a build in it.
    fn ready(memory: &Path, name: &str) -> bool {
        let base = memory.join("built").join(name);
        let next = (0..32).find(|n| !held(&base.join(format!("{n}.lock"))));
        next.is_some_and(|n| base.join(format!("{n}.json")).exists())
    }

    /// The folders nobody laid out for two days. All but the first of a group are from a
    /// time when several were in use at once, and go after two hours, as in
    /// adapters/storage.py.
    fn unused(memory: &Path) -> Vec<PathBuf> {
        let inside = |at: &Path| -> Vec<PathBuf> {
            let items = fs::read_dir(at).into_iter().flatten().flatten();
            items.map(|item| item.path()).collect()
        };
        let groups = inside(&memory.join("built"));
        let mut found: Vec<_> = groups.iter().flat_map(|at| inside(at)).collect();
        found.retain(|dir| {
            // Without a list, it was interrupted.
            let [list, lock] = ["json", "lock"].map(|of| dir.with_extension(of));
            let last = if list.exists() { list } else { lock };
            let at = last.metadata().and_then(|m| m.modified()).ok();
            let age = at.and_then(|at| at.elapsed().ok()).unwrap_or_default();
            let first = dir.ends_with("0");
            dir.is_dir() && age.as_secs() > if first { 2 * DAY } else { 2 * 3600 }
        });
        found
    }

    /// What is left when this is interrupted counts as nothing.
    fn remove(dir: &Path) -> Result<()> {
        for of in ["json", "size"] {
            let _ = fs::remove_file(dir.with_extension(of));
        }
        Ok(wipe(dir)?)
    }

    /// What was made from a file that is gone since stays in `keep`, and a check that still
    /// needs it would pass. So then `keep` starts from nothing. What a package manager or
    /// Cargo keeps is their own to look after, and `first_needs` says what the rest is
    /// made from.
    fn renew(&mut self, group: &Group, there: impl Fn(&String) -> bool) -> Result<()> {
        let whole = self.last.as_ref().is_some_and(|l| l.iter().all(there));
        if whole || !group.first_needs.is_empty() {
            return Ok(());
        }
        // Interrupted halfway, it starts from nothing the next time too.
        let _ = fs::remove_file(&self.list);
        let theirs = ["target", PACKAGES, "Cargo.lock"];
        for name in &group.keep {
            let at = self.dir.join(name);
            if name.split('/').any(|part| theirs.contains(&part)) || at.symlink_metadata().is_err()
            {
                continue;
            }
            wipe(&at).or_else(|_| fs::remove_file(&at))?;
            self.was
                .retain(|path, _| !Path::new(path).starts_with(name));
        }
        Ok(())
    }

    pub(crate) fn lay(&mut self, source: &Source, files: &Files) -> Result<()> {
        // Interrupted halfway, the folder is laid out again from nothing.
        let _ = fs::remove_file(&self.list);
        let inside = |path| self.keep.iter().any(|k| Path::new(path).starts_with(k));
        let mut new = files.iter().filter(|(p, id)| self.was.get(*p) != Some(id));
        if new.any(|(path, id)| inside(path) && id.1 != MODULE) {
            // `first` can have made that one too, so it has to do so again.
            let _ = fs::remove_file(self.dir.join(&self.keep[0]).join(NOTE));
        }
        source.lay(&self.dir, &self.was, files)?;
        let stamps = files.iter().map(|(path, id)| {
            // One that lay there already keeps its time, because `first` can have changed it.
            let known = self.laid.get(path);
            let known = known.filter(|_| self.was.get(path) == Some(id)).copied();
            let at = || stamp(&self.dir.join(path));
            (path.clone(), known.unwrap_or_else(at))
        });
        self.laid = stamps.collect();
        save(&self.list, &(files, &self.laid))?;
        self.was = files.clone();
        Ok(())
    }

    /// The same for one more run of the same tests. What the one before left here would decide
    /// how this one ends: Python keeps what it made of a file, and `mkdir` fails the second time.
    /// What a build tool marked as its cache stays, because it knows when that is too old.
    pub(crate) fn lay_again(&mut self, source: &Source, files: &Files) -> Result<()> {
        let (dir, laid) = (&self.dir, &self.laid);
        self.was.retain(|path, _| {
            let at = stamp(&dir.join(path));
            at.is_some() && laid.get(path) == Some(&at)
        });
        let mut keep = self.keep.clone();
        caches(dir, Path::new(""), &mut keep)?;
        let was = &self.was;
        Self::clear(dir, Path::new(""), &keep, &mut |name| {
            was.contains_key(name)
        })?;
        self.lay(source, files)
    }

    /// Take note of all that `first` made here, so that it can stay.
    fn note(&mut self) -> Result<()> {
        let mut made = Map::new();
        for (path, laid) in &self.laid {
            let now = stamp(&self.dir.join(path));
            if now != *laid {
                made.insert(path.clone(), now);
            }
        }
        Self::clear(&self.dir, Path::new(""), &self.keep, &mut |name| {
            if !self.was.contains_key(name) {
                let folder = name.ends_with('/');
                let at = (!folder).then(|| stamp(&self.dir.join(name))).flatten();
                made.insert(name.to_owned(), at);
            }
            true
        })?;
        self.made = made;
        Ok(())
    }

    /// Bring all but `keep` back to what it was after `first`. False if some of what that
    /// made is not there any more, so that it has to run again.
    fn restore(&mut self, source: &Source, files: &Files) -> Result<bool> {
        let dir = &self.dir;
        let whole = self
            .made
            .iter()
            .all(|(name, at)| match name.ends_with('/') {
                true => dir.join(name).is_dir(),
                false => stamp(&dir.join(name)) == *at,
            });
        let made = match whole {
            true => self.made.clone(),
            false => Map::new(),
        };
        let laid = &self.laid;
        self.was.retain(|path, _| {
            let at = stamp(&dir.join(path));
            made.contains_key(path) || at.is_some() && laid.get(path) == Some(&at)
        });
        let was = &self.was;
        Self::clear(dir, Path::new(""), &self.keep, &mut |name| {
            was.contains_key(name) || made.contains_key(name)
        })?;
        self.lay(source, files)?;
        Ok(whole)
    }

    /// Take away what is not to stay here. A folder has a slash at its end, and goes only
    /// when it is empty.
    fn clear(
        top: &Path,
        at: &Path,
        keep: &[String],
        stays: &mut dyn FnMut(&str) -> bool,
    ) -> Result<()> {
        let here = top.join(at);
        let again = |_| {
            reopen(&here);
            fs::read_dir(&here)
        };
        for item in fs::read_dir(&here).or_else(again)? {
            let item = item?;
            let path = at.join(item.file_name());
            let name = path.to_string_lossy().replace('\\', "/");
            if keep.contains(&name) {
                continue;
            }
            if item.file_type()?.is_dir() {
                Self::clear(top, &path, keep, stays)?;
                if !stays(&format!("{name}/")) {
                    reopen(&here);
                    // Fails unless empty, which is the point.
                    let _ = fs::remove_dir(item.path());
                }
            } else if !stays(&name) {
                reopen(&here);
                fs::remove_file(item.path())?;
            }
        }
        Ok(())
    }
}

/// Whether a tool such as Cargo marked this folder as its own.
pub(crate) fn built(at: &Path) -> bool {
    const TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    fs::read(at.join("CACHEDIR.TAG")).is_ok_and(|text| text.starts_with(TAG))
}

/// The folders below this one that a build tool filled, beside those that are known already.
fn caches(top: &Path, at: &Path, known: &mut Vec<String>) -> Result<()> {
    for item in fs::read_dir(top.join(at))? {
        let item = item?;
        let path = at.join(item.file_name());
        let name = path.to_string_lossy().replace('\\', "/");
        if !item.file_type()?.is_dir() || known.contains(&name) {
            continue;
        }
        if built(&item.path()) {
            known.push(name);
        } else {
            caches(top, &path, known)?;
        }
    }
    Ok(())
}

/// A folder in which `first` ran once for several checks.
struct Shared<'a, 'b> {
    dir: PathBuf,
    group: &'a Group,
    gets: Files,
    own: Vec<&'b Check<'a>>,
    /// The group whose checks were here last.
    kept: Mutex<(Kept, Option<&'a str>)>,
}

impl<'a> Shared<'a, '_> {
    /// Ready for a check: without what one of another group left or changed here, or for a
    /// second try whatever was here before. Checks of one group are here side by side.
    fn ready(&self, room: &Room, group: &'a Group, again: bool) -> Result<()> {
        let mut now = self.kept.lock().expect("folder");
        let (kept, last) = &mut *now;
        let same = last.replace(&group.id).is_none_or(|last| last == group.id);
        if same && !again {
            return Ok(());
        }
        if !kept.restore(&room.source, &self.gets)? {
            let works = room.first(self.group, &self.gets, &self.dir, &self.own)?;
            ensure!(works, "{} failed when it ran once more", first(self.group));
            kept.note()?;
        }
        Ok(())
    }
}

/// What looks at nothing would pass. That is wrong with this check and with no other.
fn idle(checks: &mut [Check], why: &str) {
    let check = checks.last_mut().expect("it was just added");
    (check.build, check.base, check.known) = (None, None, false);
    check.idle = Some(format!("{why} in {}", check.group.id));
}

fn plan_checks<'a>(
    room: &Room,
    plan: &'a Plan,
    chosen: &[&'a Group],
    files: &Files,
    habits: &Map<Habit>,
) -> Result<Vec<Check<'a>>> {
    let mut checks = vec![];
    // Groups often share files. Each is read once.
    let mut seen: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for &group in chosen {
        let (build, from) = (plan.builder(group), plan.from(group));
        let base = from.map(|g| g.common(files));
        let made_of = build
            .map(|b| select(files, &b.first_needs))
            .unwrap_or_default();
        let mut add = |id: String, run: Vec<String>, files: Files, all: Option<Files>| {
            let usual = habits.get(&id).map_or(f64::MAX, |h| h.seconds);
            let limit = ((usual * 10.0) as u64).saturating_add(60);
            let mut check = Check {
                limit: limit.min(group.seconds),
                id,
                group,
                run,
                files,
                all,
                build,
                base: base.clone(),
                made_of: made_of.clone(),
                key: String::new(),
                known: false,
                idle: None,
            };
            check.key = room.key(&check, &check.files)?;
            check.known = room.pass(&check.key).exists();
            checks.push(check);
            Ok::<_, anyhow::Error>(())
        };
        if group.astray() {
            add(group.id.clone(), group.run.clone(), Files::new(), None)?;
            let why = "`on` names no system that Spool knows, which are linux, macos and windows,";
            idle(&mut checks, why);
            continue;
        }
        // Tests of the same kind need each other only where one names another.
        let shared = group.common(files);
        let Some(each) = &group.each else {
            let any = |gets: &Files| gets.values().any(|id| id.1 != MODULE);
            if any(&shared) || base.as_ref().is_some_and(any) {
                add(group.id.clone(), group.run.clone(), shared, None)?;
            } else {
                add(group.id.clone(), group.run.clone(), Files::new(), None)?;
                idle(&mut checks, "no file matches `needs`");
            }
            continue;
        };
        let names: Vec<_> = files
            .iter()
            .filter(|(_, id)| id.1 != MODULE)
            .filter_map(|(p, _)| Some((p, varying(each, p)?)))
            .collect();
        if names.is_empty() {
            add(group.id.clone(), group.run.clone(), Files::new(), None)?;
            idle(&mut checks, "no file matches `each`");
            continue;
        }
        // With a build, each of them gets all that is shared anyway, and a package all of its own.
        let whole = group.built() || group.apart();
        let ids = shared.values().filter(|id| !whole && id.1 != MODULE);
        let ids = ids.chain(names.iter().map(|(p, _)| &files[*p]));
        let ids: BTreeSet<&str> = ids.map(|id| id.0.as_str()).collect();
        let new = ids.iter().copied();
        let new: BTreeSet<&str> = new.filter(|id| !seen.contains_key(*id)).collect();
        seen.extend(room.source.contents(new)?);
        // Only its own, so that no other group changes what leads where.
        let text: BTreeMap<String, Vec<u8>> = ids
            .iter()
            .map(|id| ((*id).to_owned(), seen[*id].clone()))
            .collect();
        let names = match &group.naming {
            Some(naming) => group.naming(naming, names, files, &text)?,
            None => names,
        };
        if group.apart() {
            // One that `needs` leaves out has no check.
            let own = |(path, name): (&String, _)| {
                let own = group.own(name, files, &shared);
                own.contains_key(path).then_some((name, own))
            };
            let own: Vec<_> = names.into_iter().filter_map(own).collect();
            let none = own.is_empty();
            for (name, own) in own {
                let run = group.run.iter().map(|a| a.replace(NAME, name)).collect();
                add(format!("{}/{name}", group.id), run, own, None)?;
            }
            if none {
                add(group.id.clone(), group.run.clone(), Files::new(), None)?;
                idle(&mut checks, "`needs` leaves out each file that fits `each`");
            }
            continue;
        }
        let mut every = shared.clone();
        every.extend(names.iter().map(|(p, _)| ((*p).clone(), files[*p].clone())));
        let links = links(&every, &text);
        // What nobody names but the list itself, such as `pyproject.toml`, is read by the
        // program that runs the tests. Without it they would pass on other settings.
        let settings = group.needs.iter().filter(|file| {
            let named =
                |(from, near): (&&str, &BTreeSet<&str>)| from != file && near.contains(&***file);
            every.contains_key(*file) && varying(each, file).is_none() && !links.iter().any(named)
        });
        let settings: Vec<_> = settings.collect();
        for (path, name) in names {
            // Also what the command itself names, such as its settings.
            let named = group.run.iter().chain(settings.iter().copied());
            let named = named.filter_map(|a| every.get_key_value(a));
            let few = named.flat_map(|(p, _)| follow(p, &links));
            let few: Files = few
                .chain(follow(path, &links))
                .map(|p| (p.to_owned(), every[p].clone()))
                .collect();
            let mut all = shared.clone();
            all.extend(few.clone());
            let id = format!("{}/{name}", group.id);
            let run = group.run.iter().map(|a| a.replace(NAME, name)).collect();
            let wide = group.built() || habits.get(&id).is_some_and(|h| h.wide);
            if wide {
                add(id, run, all, None)?;
                continue;
            }
            add(id, run, few, Some(all))?;
        }
    }
    Ok(checks)
}

enum Task<'a, 'b> {
    Build(&'a Group, Vec<&'b Check<'a>>),
    Check(&'b Check<'a>, Option<Arc<Shared<'a, 'b>>>),
    /// A busy computer can fail a good check. Once more, with nothing beside
    /// it. A pass is reported, but not remembered: it has to be earned cleanly.
    Again(&'b Check<'a>, Option<Arc<Shared<'a, 'b>>>, Outcome),
}

impl<'a> Task<'a, '_> {
    fn id(&self) -> String {
        match self {
            Self::Build(group, _) if group.first.is_empty() => group.id.clone(),
            Self::Build(group, _) => first(group),
            Self::Check(check, _) | Self::Again(check, ..) => check.id.clone(),
        }
    }
    /// The folder that it shares with other groups, and its own group.
    fn place(&self) -> Option<(&'a str, &'a str)> {
        match self {
            Self::Check(check, Some(kept)) if check.group.built() => {
                Some((&kept.group.id, &check.group.id))
            }
            _ => None,
        }
    }
    /// A build uses every core it can get, so nothing should start beside it
    /// that measures time. It still leaves some for the shorter checks.
    fn cores(&self, all: usize) -> usize {
        match self {
            Self::Build(..) => all.div_ceil(2),
            Self::Check(check, _) => check.group.cores.min(all),
            Self::Again(..) => all,
        }
    }
}

/// What each tool says about its version in a folder as checks get it. A file at the top of
/// the project can choose one, such as `rust-toolchain.toml`, and counts if a group needs
/// it. What the project's own folder has set reaches no check.
fn outside(
    source: &Source,
    tools: &[Vec<String>],
    needs: &[&Vec<String>],
    files: &Files,
) -> Result<Vec<Option<String>>> {
    if tools.is_empty() {
        return Ok(vec![]);
    }
    let mut top = files.clone();
    top.retain(|path, (_, mode)| !path.contains('/') && mode != LINK && source_path(path));
    let some = needs.iter().flat_map(|n| select(&top, n)).collect();
    let folder = Folder::new()?;
    source.lay(folder.path(), &Files::new(), &some)?;
    Ok(tools.iter().map(|t| version(t, folder.path())).collect())
}

/// What a tool says about its version, if it works here.
fn version(tool: &[String], at: &Path) -> Option<String> {
    let mut out = transport::invoke(tool, at, &[], 30_000, 1 << 16, &[]).ok()?;
    if out.success && out.stdout.trim_ascii().is_empty() {
        // Java, for one, says it where others put their errors. From those it does not
        // count, because a warning can be new each time.
        let mut log = tempfile::tempfile().ok()?;
        let command = transport::command(tool, at, &[]).ok()?;
        out.success = transport::run_logged(command, 30_000, log.try_clone().ok()?).ok()?;
        log.rewind().ok()?;
        log.take(1 << 16).read_to_end(&mut out.stdout).ok()?;
    }
    (out.success).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Say where a person who runs a tool in the project gets another version than the checks.
fn differs(plan: &Plan, room: &Room) {
    for (tool, (_, said)) in plan.tools.iter().zip(&room.tools) {
        let own = version(tool, &room.source.repo).filter(|own| own != said);
        if let Some(own) = own {
            let [own, said] = [&own, said].map(|said| said.lines().next().unwrap_or_default());
            eprintln!(
                "`{}` says {own} in the project and {said} where checks run. If a file at the top chooses the version, name it in `needs`",
                tool.join(" ")
            );
        }
    }
}

/// Is there a program of this name? One with a folder in it may be built first.
fn found(program: &str) -> bool {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    program.contains('/')
        || std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path)
                .any(|d| d.join(program).is_file() || d.join(&name).is_file())
        })
}

/// Whether a command of this group names the program, also inside of a longer word such as
/// in `sh -c "go test"`.
fn starts(plan: &Plan, group: &Group, program: &str) -> bool {
    let first = plan.builder(group).into_iter().flat_map(|b| &b.first);
    let apart = |c: char| !c.is_alphanumeric() && !"._+-/".contains(c);
    let mut words = group.run.iter().chain(first).flat_map(|w| w.split(apart));
    words.any(|word| word == program)
}

/// What to say about a command that does not work here.
fn lacks(tool: &[String]) -> String {
    let there = found(&tool[0]);
    let words: Vec<_> = tool.iter().map(String::as_str).collect();
    let words = if there { &words[..] } else { &words[..1] };
    let what = if there {
        format!("`{}` does not work here.", words.join(" "))
    } else {
        format!("{} is missing.", tool[0])
    };
    match install(words) {
        Some(how) => format!("{what} Install it with: {how}"),
        None => what,
    }
}

/// How to get what a new computer often lacks. Only shown, never run.
fn install(tool: &[&str]) -> Option<&'static str> {
    let (mac, windows) = (cfg!(target_os = "macos"), cfg!(windows));
    // Other Linux systems have other names for these.
    let apt = !mac && !windows && found("apt-get");
    Some(match tool {
        ["cargo", "clippy", ..] => "rustup component add clippy",
        ["cargo", "fmt", ..] => "rustup component add rustfmt",
        ["cargo" | "rustc", ..] if windows => "winget install Rustlang.Rustup",
        ["cargo" | "rustc", ..] => "curl -sSf https://sh.rustup.rs | sh",
        ["node" | "npm" | "npx", ..] if mac => "brew install node",
        ["node" | "npm" | "npx", ..] if windows => "winget install OpenJS.NodeJS.LTS",
        // Its own packages are too old in Ubuntu 24.04 and Debian 12.
        ["node" | "npm" | "npx", ..] if apt => {
            "curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash - && sudo apt-get install -y nodejs"
        }
        ["python3", ..] if mac => "brew install python",
        ["python3", ..] if apt => "sudo apt-get install -y python3",
        ["python", ..] if windows => "winget install Python.Python.3.13",
        _ => return None,
    })
}

#[derive(Default)]
struct Board<'a, 'b> {
    open: Vec<Task<'a, 'b>>,
    running: usize,
    busy: usize,
    /// Which group works in a folder that several share, and how many of its checks do.
    places: HashMap<&'a str, (&'a str, usize)>,
    /// How many failed their first try.
    failed: usize,
    done: Vec<Outcome>,
    /// Nothing new starts, because one failure was enough.
    over: bool,
    away: away::Away<'a, 'b>,
}

impl<'a> Board<'a, '_> {
    /// Whether no other group works in its folder. It could pass on what that one leaves.
    fn free(&self, task: &Task) -> bool {
        let Some((at, group)) = task.place() else {
            return true;
        };
        self.places.get(at).is_none_or(|(now, _)| *now == group)
    }
    fn enter(&mut self, (at, group): (&'a str, &'a str)) {
        self.places.entry(at).or_insert((group, 0)).1 += 1;
    }
    fn leave(&mut self, at: &str) {
        if let Some((_, checks)) = self.places.get_mut(at) {
            *checks -= 1;
            if *checks == 0 {
                self.places.remove(at);
            }
        }
    }
    fn finished(&self) -> bool {
        !(self.running > 0 || !self.open.is_empty() || self.away.works())
    }
}

/// Every pass this repository still needs, with nothing repeated.
pub(crate) fn run_all(
    repo: &Path,
    commit: Option<&str>,
    plan: Option<&[u8]>,
    memory: &Path,
    jobs: usize,
    choice: Choice,
) -> Result<Value> {
    for dir in ["passed", "logs", "objects"] {
        fs::create_dir_all(memory.join(dir))?;
    }
    let memory = &memory.canonicalize()?;
    let mut source = source(repo, memory)?;
    let tree = source.tree(commit)?;
    let mut files = source.files(&tree)?;
    files = match commit {
        None => source.as_they_lie(files)?,
        Some(_) => {
            let files = source.as_written(files, &tree)?;
            source.fetched_by_lfs(files)?
        }
    };
    let own;
    let plan = match plan {
        Some(plan) => plan,
        None => {
            let how = match commit {
                Some(_) => "Write one with `spool check --write`, then commit it",
                None => "Write one with `spool check --write`",
            };
            let id = &files
                .get(FILE)
                .with_context(|| format!("this repository has no checks.json. {how}"))?
                .0;
            own = source.plan(id)?;
            &own
        }
    };
    run_on(source, &files, plan, jobs, choice)
}

/// The same for files that need no repository, only their contents.
fn run_on(
    source: Source,
    files: &Files,
    text: &[u8],
    jobs: usize,
    choice: Choice,
) -> Result<Value> {
    let start = Instant::now();
    let jobs = jobs.max(1);
    let memory = source.memory;
    let plan = Plan::parse(text)?;
    let Choice {
        only,
        except,
        quick,
        allow_missing,
        until,
        hear,
        ..
    } = choice;
    let light = until.is_some();
    let left = |end: Instant| end.saturating_duration_since(Instant::now()).as_secs();
    let built = |id: &String, build: Option<&Group>| build.is_some_and(|b| first(b) == *id);
    let of = |id: &String, g: &Group| {
        id.split('/').next() == Some(g.id.as_str()) || built(id, plan.builder(g))
    };
    for id in only.iter().chain(except) {
        let known = quick || allow_missing || plan.groups.iter().any(|g| of(id, g));
        ensure!(known, "no group {id}");
    }
    let mut chosen: Vec<_> = plan.groups.iter().collect();
    chosen.retain(|g| {
        (g.here() || g.astray())
            && (only.is_empty() || only.iter().any(|id| of(id, g)))
            && !except.contains(&g.id)
            && !(light && (g.from.is_some() || !g.first.is_empty()))
    });
    let (mut tools, mut missing) = (vec![], BTreeSet::new());
    let needs: Vec<_> = plan.groups.iter().map(|g| &g.needs).collect();
    let asked = outside(&source, &plan.tools, &needs, files)?;
    for (tool, said) in plan.tools.iter().zip(asked) {
        // One that lies deeper in the project works only there.
        let said = match said.or_else(|| version(tool, &source.repo)) {
            Some(said) => said,
            // The other computer knows that, and wants what works without it.
            None if hear.is_some() => String::new(),
            // Only checks that do not run now start it, such as those of another system.
            None if !found(&tool[0])
                && !chosen.iter().any(|g| starts(&plan, g, &tool[0]))
                && plan.groups.iter().any(|g| starts(&plan, g, &tool[0])) =>
            {
                String::new()
            }
            None => {
                missing.insert(lacks(tool));
                continue;
            }
        };
        tools.push((tool[0].clone(), said));
    }
    if !choice.list {
        let first = chosen.iter().filter_map(|g| Some(&plan.builder(g)?.first));
        let runs = first.chain(chosen.iter().map(|g| &g.run));
        let programs = runs.filter_map(|r| r.first()).filter(|p| !found(p));
        missing.extend(programs.map(|p| lacks(std::slice::from_ref(p))));
    }
    // All of them at once, before anything is built.
    ensure!(missing.is_empty(), "{}", Vec::from_iter(missing).join("\n"));
    let room = Room {
        source,
        memory,
        tools,
    };
    let habits: Map<Habit> = read(&memory.join("habits.json")).unwrap_or_default();
    let mut checks = plan_checks(&room, &plan, &chosen, files, &habits)?;
    for id in only.iter().chain(except).filter(|id| id.contains('/')) {
        let known = quick || allow_missing || checks.iter().any(|c| c.id == *id);
        ensure!(known, "no check {id}");
    }
    let named = |ids: &[String], c: &Check| ids.contains(&c.id) || ids.contains(&c.group.id);
    let wanted = |c: &Check| only.is_empty() || named(only, c);
    // A build by itself still needs the files of its checks.
    let needed = |c: &Check| only.iter().any(|id| built(id, c.build));
    checks.retain(|c| (wanted(c) || needed(c)) && !named(except, c));
    // By name, so that a new check moves no other away from the computer that
    // remembers it.
    if let Some((k, n)) = choice.part {
        let any = !checks.is_empty();
        // It may belong to an older list, or be a slip that leaves its check where it was.
        let vain = |id: &&String| !checks.iter().any(|c| c.id == **id);
        let vain: Vec<_> = choice
            .long
            .iter()
            .filter(vain)
            .map(String::as_str)
            .collect();
        if !vain.is_empty() {
            eprintln!(
                "No check here is called {}, so `--long` moves none",
                vain.join(", ")
            );
        }
        checks.retain(|c| {
            let share = match choice.long.iter().position(|id| *id == c.id) {
                // There and back again. Otherwise the first would get the longer one each time.
                Some(at) if at / n % 2 == 1 => n - 1 - at % n,
                Some(at) => at % n,
                None => {
                    let name = hash(&c.id).expect("a name is text");
                    name.bytes().map(usize::from).sum::<usize>() % n
                }
            };
            share == k - 1
        });
        if checks.is_empty() && any {
            eprintln!(
                "{k}/{n} has no check, because their names decide where each goes. `--long` deals \
                 out those that you name in turn"
            );
        }
    }
    if let Some(end) = until {
        for check in &mut checks {
            let most = check.group.each.as_ref().map_or(u64::MAX, |_| BRIEF);
            check.limit = check.limit.min(most).min(left(end));
        }
        let short = |c: &Check| habits.get(&c.id).is_none_or(|h| h.seconds < c.limit as f64);
        checks.retain(short);
    }
    let peers = away::peers(memory, choice.hosts);
    let said = room.said();
    let same = match choice.since {
        Some(commit) => {
            let now = peers.iter().filter_map(|p| p.tools()).chain([&said[..]]);
            let now: Vec<_> = now.map(versions).collect();
            Some(room.same(&plan, &chosen, &mut checks, commit, &habits, &now)?)
        }
        None => None,
    };
    for check in checks.iter_mut().filter(|c| !c.known) {
        for tools in peers.iter().filter_map(|p| p.tools()) {
            let key = room.key_of(tools, check, &check.files)?;
            check.known |= room.pass(&key).exists();
        }
    }
    let elsewhere: Vec<_> = peers
        .iter()
        .filter_map(|p| Some(p.tools()?.to_vec()))
        .collect();
    if choice.confirm {
        // Two names can share a key. Only the check that earned the pass counts.
        checks.retain(|c| {
            only.contains(&c.id)
                && fs::read_to_string(room.pass(&c.key))
                    .is_ok_and(|pass| pass.lines().next() == Some(&c.id))
        });
    }
    if choice.again || choice.confirm {
        checks.iter_mut().for_each(|c| c.known = false);
    }
    for check in checks.iter().filter(|c| c.known) {
        if let Some(hear) = hear {
            hear(json!({"id":check.id,"passed":true,"wide":check.all.is_none()}));
        }
    }
    let time = |id: &str| habits.get(id).map_or(f64::MAX, |h| h.seconds);
    let saved: f64 = checks
        .iter()
        .filter(|c| c.known)
        .filter_map(|c| habits.get(&c.id).map(|h| h.seconds))
        .sum();
    let known = checks.iter().filter(|c| c.known).count();
    let mut todo: Vec<&Check> = checks.iter().filter(|c| !c.known).collect();
    let mut out = json!({"version":1,"checks":checks.len(),"known":known,"saved_seconds":saved.round() as u64});
    if let Some(same) = same {
        out["same"] = json!(same);
    }
    if choice.list {
        out["status"] = json!("listed");
        out["run"] = json!(
            todo.iter()
                .map(|c| json!({"id":c.id,"files":c.files.len()}))
                .collect::<Vec<_>>()
        );
        return Ok(out);
    }

    let gets = todo
        .iter()
        .flat_map(|c| [Some(&c.files), c.all.as_ref(), c.base.as_ref()]);
    let gets = gets.flatten().flatten();
    let modules = gets
        .filter(|(_, id)| id.1 == MODULE)
        .map(|(p, _)| p.as_str());
    let modules = Vec::from_iter(modules.collect::<BTreeSet<_>>()).join(", ");
    if !modules.is_empty() && hear.is_none() {
        eprintln!("{MODULES}: {}", show::plain(&modules));
    }

    // Longest first, so nothing long is left for the end. New ones count as long.
    todo.sort_by(|a, b| time(&a.id).total_cmp(&time(&b.id)));
    let mut open: Vec<Task> = vec![];
    for check in todo.iter().filter(|c| c.build.is_none()) {
        open.push(Task::Check(check, None));
    }
    for group in &plan.groups {
        let same = |c: &&Check| c.build.is_some_and(|b| b.id == group.id);
        let own: Vec<_> = todo.iter().copied().filter(same).collect();
        if !own.is_empty() {
            open.push(Task::Build(group, own));
        }
    }
    // By itself, a build that nobody waits for has no result to bring back.
    let whole = checks.iter().all(wanted);
    let peers = if whole { peers } else { vec![] };
    let board = Mutex::new(Board {
        open,
        away: away::Away::new(peers, &habits, &room, &plan, jobs, choice.away),
        ..Board::default()
    });
    let changed = Condvar::new();
    let (before, habits) = (habits.clone(), Mutex::new(habits));
    // The higher, the sooner. What was tried once waits, and nothing can begin without a build.
    let turn = |task: &Task| match task {
        Task::Again(..) => -1.0,
        Task::Check(check, _) => before.get(&check.id).map_or(f64::MAX, |h| h.seconds),
        Task::Build(..) => f64::INFINITY,
    };
    let builds = Mutex::new(vec![]);
    let run = |check: &Check, gets: &Files, kept: Option<&Shared>, limit: u64| {
        let limit = until.map_or(limit, |end| limit.min(left(end)).max(1));
        let (passed, late) = room.check(check, gets, kept, limit)?;
        if !passed && !late {
            room.hint(&check.id, gets, files)?;
        }
        Ok::<_, anyhow::Error>((passed, late))
    };
    let one = |check: &Check, kept: Option<&Shared>| -> Result<Outcome> {
        let began = Instant::now();
        let mut key = check.key.clone();
        let (mut passed, mut late) = run(check, &check.files, kept, check.limit)?;
        let mut wide = check.all.is_none();
        // With no other file to add, it would only repeat the same run.
        let more = check.all.as_ref().filter(|all| **all != check.files);
        if !choice.confirm
            && let (false, Some(all)) = (passed, more)
        {
            (passed, late) = run(check, all, kept, check.limit)?;
            key = room.key(check, all)?;
            wide = passed;
        }
        let seconds = began.elapsed().as_secs_f64();
        if !passed && !(light && late) {
            room.unlearn(check, &elsewhere)?;
            if let Some(habit) = habits.lock().expect("habits").get_mut(&check.id) {
                habit.failed = Some(versions(&said));
            }
        }
        if passed {
            room.passed(&key, &check.id, &said)?;
            let habit = Habit {
                seconds,
                wide: wide && !check.group.built(),
                failed: None,
            };
            habits
                .lock()
                .expect("habits")
                .insert(check.id.clone(), habit);
        } else if light && late && seconds >= BRIEF as f64 {
            // How long it takes is not known, only that it is too long.
            let mut habits = habits.lock().expect("habits");
            habits.entry(check.id.clone()).or_default().seconds = check.group.seconds as f64;
        }
        Ok(Outcome {
            id: check.id.clone(),
            seconds,
            passed,
            wide,
            late,
            first: None,
            error: None,
            log: room.log(&check.id),
        })
    };
    let loan = away::Loan {
        board: &board,
        changed: &changed,
        room: &room,
        habits: &habits,
        checks: &checks,
        text,
        plan: &plan,
        choice,
    };
    std::thread::scope(|scope| {
        for n in 0..choice.hosts.len() {
            let loan = &loan;
            scope.spawn(move || loan.lend(n));
        }
        // For a person, and not for a landing, which has no use for it.
        if hear.is_none() && !quick && !light && !todo.is_empty() {
            scope.spawn(|| differs(&plan, &room));
        }
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let mut b = board.lock().expect("checks");
                    let task = loop {
                        if until.is_some_and(|end| Instant::now() >= end) {
                            b.open.clear();
                            b.away.end();
                        }
                        if transport::interrupted() || b.finished() {
                            return;
                        }
                        let free = jobs - b.busy;
                        let again = |t: &Task| matches!(t, Task::Again(..));
                        // Where one failure is enough, its second try is next.
                        let hold = quick && b.open.iter().any(again);
                        let fits = |t: &Task| t.cores(jobs) <= free && (!hold || again(t));
                        let here = |t: &Task| fits(t) && b.free(t) && !b.away.leaves(t);
                        // The last that fits. Alone, anything fits.
                        if let Some(n) = b.open.iter().rposition(here) {
                            break b.open.remove(n);
                        }
                        // With nothing else to do, what another computer is late with.
                        if let Some(task) = b.away.back(fits) {
                            break task;
                        }
                        b = away::wait(&changed, b);
                        if transport::interrupted() {
                            return;
                        }
                    };
                    let cores = task.cores(jobs);
                    b.running += 1;
                    b.busy += cores;
                    let place = task.place();
                    if let Some(place) = place {
                        b.enter(place);
                    }
                    // So many are no coincidence.
                    let many = b.failed > 8 && matches!(&task, Task::Again(_, _, o) if !o.late);
                    // A look has no time to wait for the work of others.
                    let (task, _turn) = if many || light {
                        drop(b);
                        (task, None)
                    } else if let Some((task, turn)) = loan.turn(b, task, cores) {
                        (task, Some(turn))
                    } else {
                        continue;
                    };
                    let (id, began) = (task.id(), Instant::now());
                    let second = matches!(task, Task::Again(..));
                    let done: Result<(Vec<Outcome>, Vec<Task>)> = match task {
                        Task::Check(
                            check @ Check {
                                idle: Some(why), ..
                            },
                            _,
                        ) => Ok((vec![room.idle(check, why)], vec![])),
                        Task::Check(check, kept) => {
                            let ready = match kept.as_deref().filter(|_| check.group.built()) {
                                Some(kept) => kept.ready(&room, check.group, false),
                                None => Ok(()),
                            };
                            ready.and_then(|()| one(check, kept.as_deref())).map(|o| {
                                if o.passed || hear.is_some() || choice.confirm {
                                    if !o.passed {
                                        room.forget(check, kept.as_deref());
                                    }
                                    (vec![o], vec![])
                                } else if light && o.late {
                                    (vec![], vec![])
                                } else {
                                    (vec![], vec![Task::Again(check, kept, o)])
                                }
                            })
                        }
                        Task::Again(check, kept, outcome) if many => {
                            room.forget(check, kept.as_deref());
                            Ok((vec![outcome], vec![]))
                        }
                        Task::Again(check, kept, mut outcome) => (|| {
                            outcome.first = Some(tail(&outcome.log));
                            let all = check.all.as_ref().unwrap_or(&check.files);
                            // Other work on this computer can slow it down.
                            let limit = match outcome.late {
                                true => 2 * check.group.seconds,
                                false => check.limit,
                            };
                            // The first try can have repaired what it found, as a formatter does.
                            if let Some(kept) = kept.as_deref().filter(|_| check.group.built()) {
                                kept.ready(&room, check.group, true)?;
                            }
                            (outcome.passed, outcome.late) =
                                run(check, all, kept.as_deref(), limit)?;
                            if !outcome.passed {
                                room.forget(check, kept.as_deref());
                            }
                            let counts = !(light && outcome.late);
                            Ok((counts.then_some(outcome).into_iter().collect(), vec![]))
                        })(),
                        Task::Build(group, own) => (|| {
                            let began = Instant::now();
                            let mut gets = Files::new();
                            for check in &own {
                                gets.extend(check.base.as_ref().unwrap_or(&check.files).clone());
                                gets.extend(check.made_of.clone());
                            }
                            let mut kept = Kept::take(memory, &group.id, &group.keep)?;
                            kept.renew(group, |path| {
                                // For another computer, this one only has the tests to run.
                                let each = || plan.groups.iter().filter_map(|g| g.each.as_ref());
                                files.contains_key(path)
                                    || hear.is_some()
                                        && each().any(|each| varying(each, path).is_some())
                            })?;
                            kept.lay(&room.source, &gets)?;
                            if room.first(group, &gets, &kept.dir, &own)? {
                                let seconds = began.elapsed().as_secs();
                                let row = json!({"id":group.id,"seconds":seconds});
                                builds.lock().expect("builds").push(row);
                                loan.built(group, began.elapsed().as_secs_f64());
                                if !group.first.is_empty() {
                                    kept.note()?;
                                }
                                let dir = kept.dir.clone();
                                let kept = Arc::new(Shared {
                                    dir,
                                    group,
                                    gets,
                                    own: own.clone(),
                                    kept: Mutex::new((kept, None)),
                                });
                                let own = own.iter().filter(|c| wanted(c));
                                let next = own.map(|c| Task::Check(c, Some(kept.clone())));
                                return Ok((vec![], next.collect()));
                            }
                            let seconds = began.elapsed().as_secs_f64();
                            let id = first(group);
                            room.hint(&id, &gets, files)?;
                            Ok((
                                vec![Outcome {
                                    log: room.log(&id),
                                    id,
                                    seconds,
                                    passed: false,
                                    wide: false,
                                    late: false,
                                    first: None,
                                    error: None,
                                }],
                                vec![],
                            ))
                        })(),
                    };
                    // What goes wrong with one says nothing about the others.
                    let (outcomes, next) = done
                        .unwrap_or_else(|why| (vec![room.broke(id, &why, second, began)], vec![]));
                    let mut b = board.lock().expect("checks");
                    b.running -= 1;
                    b.busy -= cores;
                    if let Some((at, _)) = place {
                        b.leave(at);
                    }
                    for o in &outcomes {
                        loan.tell(o);
                        if o.passed && o.first.is_none() {
                            b.away.works_here(&o.id);
                        }
                    }
                    let over = quick && outcomes.iter().any(|o| !o.passed);
                    b.done.extend(outcomes);
                    for task in next {
                        // The first in the list comes last.
                        let again = matches!(task, Task::Again(..));
                        let late = matches!(&task, Task::Again(_, _, o) if o.late);
                        b.failed += usize::from(again && !late);
                        let at = if again { 0 } else { b.open.len() };
                        b.open.insert(at, task);
                    }
                    // What another build lets begin can take longer than these.
                    b.open.sort_by(|a, b| turn(a).total_cmp(&turn(b)));
                    if over || b.over {
                        b.end();
                    }
                    drop(b);
                    changed.notify_all();
                }
            });
        }
    });
    let board = board.into_inner().expect("checks");
    transport::leave_if_interrupted();
    let mut outcomes = board.done;
    let elsewhere = board.away.report()?;
    if !elsewhere.is_empty() {
        out["elsewhere"] = json!(elsewhere);
    }
    let mut habits = habits.into_inner().expect("habits");
    habits.retain(|id, habit| before.get(id) != Some(habit));
    learn(memory, habits)?;
    for item in fs::read_dir(memory.join("passed"))?.flatten() {
        // Another run can put one down in this moment, and then its first name is gone.
        let at = item.metadata().and_then(|about| about.modified()).ok();
        let age = at.and_then(|at| at.elapsed().ok()).unwrap_or_default();
        if age.as_secs() > 30 * DAY {
            let _ = fs::remove_file(item.path());
        }
    }
    // A kept build nobody uses belongs to an older plan, or to a repository
    // that is gone. In Spool's own folder, those of all others lie beside it.
    let ours = |at: &&Path| at.ends_with("spool/checks") || at.ends_with(away::FOLDER);
    let beside = memory.parent().filter(ours);
    let memories = match beside {
        Some(at) => fs::read_dir(at)?.flatten().map(|e| e.path()).collect(),
        None => vec![memory.to_path_buf()],
    };
    for dir in memories.iter().flat_map(|at| Kept::unused(at)) {
        // The lock stays. Another run may be about to take it.
        if let Ok(_guard) = lock(&dir.with_extension("lock"))
            && dir.exists()
            && let Err(why) = Kept::remove(&dir)
        {
            eprintln!("{} cannot be removed: {why:#}", dir.display());
        }
    }
    outcomes.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
    let failed: Vec<_> = outcomes
        .iter()
        .filter(|o| !o.passed)
        .map(|o| {
            let mut row = json!({"id":o.id,"log":o.log,"end":tail(&o.log),"first":o.first});
            if let Some(error) = &o.error {
                row["error"] = json!(error);
            }
            row
        })
        .collect();
    let unsteady: Vec<_> = outcomes
        .iter()
        .filter(|o| o.passed)
        .filter_map(|o| Some(json!({"id":o.id,"end":o.first.as_ref()?})))
        .collect();
    out["status"] = json!(if failed.is_empty() {
        "passed"
    } else {
        "failed"
    });
    out["ran"] = json!(outcomes.len());
    out["seconds"] = json!((start.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    out["unsteady"] = json!(unsteady);
    out["builds"] = json!(builds.into_inner().expect("builds"));
    out["slowest"] = json!(
        outcomes
            .iter()
            .take(3)
            .map(|o| json!({"id":o.id,"seconds":(o.seconds * 10.0).round() / 10.0}))
            .collect::<Vec<_>>()
    );
    out["failed"] = json!(failed);
    out["at"] = json!(now());
    Ok(out)
}

/// Take away what a repair left in the project that was killed while it had something of a
/// build there. Git would take such a link for a new file.
fn unlend(repo: &Path, plan: &Plan) -> Result<()> {
    for name in plan.groups.iter().flat_map(|g| &g.keep) {
        let here = repo.join(name);
        let Ok(there) = fs::read_link(&here) else {
            continue;
        };
        let slot = there.ancestors().nth(name.split('/').count());
        let slot = slot.filter(|_| there.ends_with(name));
        // Another repair can be at work with it.
        let ours = slot.is_some_and(|slot| {
            let n = slot.file_name().and_then(|n| n.to_str());
            let built = slot.ancestors().nth(2);
            n.is_some_and(|n| n.parse::<u8>().is_ok())
                && built.is_some_and(|at| at.ends_with("built"))
                && !held(&slot.with_extension("lock"))
        });
        if ours {
            unlink(&here)?;
            eprintln!("{name} was a link that a stopped repair left here, so it is gone");
        }
    }
    Ok(())
}

/// The plan of a project can be somebody else's. One without an end would take all memory.
const TOO_LONG: &str = "checks.json is longer than 2 MB";

/// What `checks.json` says in the project's folder now.
fn written(repo: &Path) -> Result<Vec<u8>> {
    let file = File::open(repo.join(FILE)).context("this project has no checks.json")?;
    let mut text = vec![];
    file.take(spec::MAX as u64 + 1).read_to_end(&mut text)?;
    ensure!(text.len() <= spec::MAX, TOO_LONG);
    Ok(text)
}

/// Run the repairs of some groups in the project itself. One that fails has
/// repaired nothing, and the check will tell.
fn repair(repo: &Path, memory: &Path, wanted: impl Fn(&Group) -> bool) -> Result<()> {
    let plan = Plan::parse(&written(repo)?)?;
    fs::create_dir_all(memory.join("logs"))?;
    unlend(repo, &plan)?;
    let room = Room {
        source: source(repo, memory)?,
        memory,
        tools: vec![],
    };
    let can = plan.groups.iter().filter(|g| !g.fix.is_empty() && g.here());
    let can = can.filter(|g| wanted(g));
    let mend = |g: &Group| {
        let id = format!("{}: fix", g.id);
        // Without what the check keeps, it would build everything first. It waits
        // for no turn, because more waits for it. Of groups that share a build, one has it.
        let build = plan.builder(g).unwrap_or(g);
        let kept = Kept::take(memory, &build.id, &build.keep)?;
        let lent = build.keep.iter().filter(|name| {
            let there = kept.dir.join(name);
            // A file, such as a `Cargo.lock`, is the repair's own to make.
            let folder = there.is_dir() || !there.exists() && there.extension().is_none();
            folder && repo.join(name).symlink_metadata().is_err()
        });
        let lent: Vec<_> = lent
            .map(|name| (kept.dir.join(name), repo.join(name)))
            .collect();
        let put = lent.iter().try_for_each(|(there, here)| {
            fs::create_dir_all(there)?;
            link(there, here)
        });
        let done = put.and_then(|()| room.command(&id, &g.fix, &g.env, &[], g.seconds, repo));
        // The repair can have put a folder of its own there.
        for (_, here) in lent.iter().filter(|(_, here)| here.is_symlink()) {
            unlink(here)?;
        }
        done
    };
    // An interrupt waits until the links are gone.
    transport::takes_back(|| {
        for g in can {
            if transport::interrupted() {
                break;
            }
            mend(g)?;
        }
        Ok(())
    })
}

/// Which of these checks can repair what they find.
pub(crate) fn mends(repo: &Path, ids: &[String]) -> Result<Vec<String>> {
    let Ok(plan) = written(repo) else {
        return Ok(vec![]);
    };
    let groups = Plan::parse(&plan)?.groups.into_iter();
    let can = groups.filter(|g| !g.fix.is_empty() && ids.contains(&g.id));
    Ok(can.map(|g| g.id).collect())
}

/// Which of these `spool check` can run there. GitHub has checks of its own.
pub(crate) fn known(repo: &Path, ids: &[String]) -> Vec<String> {
    let plan = written(repo).ok();
    let plan = plan.and_then(|plan| Plan::parse(&plan).ok());
    let groups = plan.map_or_else(Vec::new, |plan| plan.groups);
    let has = |id: &&String| {
        groups.iter().any(|g| match id.split_once('/') {
            Some((group, _)) => g.id == group && g.each.is_some(),
            None => g.id == **id,
        })
    };
    ids.iter().filter(has).cloned().collect()
}

/// Which checks another list no longer runs on this computer, and which it runs in another way.
/// `files` are those of the project. A list that cannot be read has no checks.
pub(crate) fn compared(old: &[u8], new: &[u8], files: &[&str]) -> (Vec<String>, Vec<String>) {
    let [old, new] = [old, new].map(|plan| Plan::parse(plan).map_or_else(|_| vec![], |p| p.groups));
    let (mut gone, mut other) = (vec![], vec![]);
    let runs = |group: &Group| -> BTreeSet<String> {
        let id = &group.id;
        match &group.each {
            Some(each) => {
                let names = files.iter().filter_map(|file| varying(each, file));
                names.map(|name| format!("{id}/{name}")).collect()
            }
            None => BTreeSet::from([id.clone()]),
        }
    };
    for group in old.iter().filter(|group| group.here()) {
        let now = new.iter().find(|new| new.id == group.id && new.here());
        let Some(now) = now else {
            gone.push(group.id.clone());
            continue;
        };
        gone.extend(runs(group).difference(&runs(now)).cloned());
        let how = |group: &Group| {
            let own = (&group.run, &group.first, &group.naming, &group.from);
            json!([own, &group.needs]).to_string()
        };
        if how(group) != how(now) {
            other.push(group.id.clone());
        }
    }
    (gone, other)
}

/// The commands of all checks, in which a project names the tests that it runs.
pub(crate) fn commands(plan: &[u8]) -> String {
    let groups = Plan::parse(plan).map_or_else(|_| vec![], |plan| plan.groups);
    let all: Vec<_> = groups.iter().map(|g| g.run.join(" ")).collect();
    all.join("\n")
}

/// The checks that run these test files: one for that file alone, or whose command names it.
/// Where there is none, the test is one of many in a check without `each`, and all of those
/// count that can read it.
pub(crate) fn of_tests(plan: &[u8], tests: &BTreeSet<String>) -> Vec<String> {
    let groups = Plan::parse(plan).map_or_else(|_| vec![], |plan| plan.groups);
    let mut ids = BTreeSet::new();
    for test in tests {
        let file = Files::from([(test.clone(), Default::default())]);
        let own = |g: &Group| g.of(test).unwrap_or_else(|| g.clone());
        let groups: Vec<_> = groups.iter().map(own).collect();
        let alone = groups.iter().filter_map(|g| match &g.each {
            Some(each) => Some(format!("{}/{}", g.id, varying(each, test)?)),
            None => (!named(&g.run.join(" "), &file).is_empty()).then(|| g.id.clone()),
        });
        let alone: Vec<_> = alone.collect();
        if alone.is_empty() {
            let many = groups.iter().filter(|g| g.each.is_none());
            let many = many.filter(|g| !select(&file, &g.needs).is_empty());
            ids.extend(many.map(|g| g.id.clone()));
        }
        ids.extend(alone);
    }
    ids.into_iter().collect()
}

/// Let these checks repair what they find.
pub(crate) fn mend(repo: &Path, ids: &[String]) -> Result<()> {
    repair(repo, &home(repo)?, |g| ids.contains(&g.id))
}

/// Put these files in order before anything is checked, with what needs no build
/// for it. A project without checks has no say in it.
pub(crate) fn tidy(repo: &Path, changed: &Files) -> Result<()> {
    if changed.is_empty() || !repo.join(FILE).is_file() {
        return Ok(());
    }
    repair(repo, &home(repo)?, |g| {
        g.keep.is_empty() && !select(changed, &g.needs).is_empty()
    })
}

/// A source for one commit of a repository, for callers with a memory of
/// their own to lay files from.
pub(crate) fn source<'a>(repo: &Path, memory: &'a Path) -> Result<Source<'a>> {
    let stored = memory.join("objects");
    fs::create_dir_all(&stored)?;
    let repo = repo.canonicalize()?;
    let objects = objects(&repo)?;
    let uses = memory.join("objects.lock");
    // Git stores each state of a file that no commit has, and nobody needs an earlier one.
    // Whoever named another folder may keep something else in it.
    let own = fs::read_to_string(memory.join("repository"));
    if own.is_ok_and(|own| Path::new(&own) == objects) {
        let old = unused(&stored, away::CONTENTS);
        if !old.is_empty()
            && let Ok(_alone) = lock(&uses)
        {
            for file in old {
                let _ = fs::remove_file(file);
            }
        }
    }
    let uses = lock_file(&uses)?;
    uses.lock_shared()?;
    // A cleaning can have taken it just now.
    fs::create_dir_all(stored)?;
    Ok(Source {
        objects,
        repo,
        memory,
        filtered: Files::new(),
        _uses: uses,
    })
}

/// The files of a folder that nobody wrote or needed for a day, or all of them if they
/// take more than this. Git sets the time of what it would store again.
fn unused(dir: &Path, most: u64) -> Vec<PathBuf> {
    let real = dir.symlink_metadata().is_ok_and(|about| about.is_dir());
    let mut folders = Vec::from_iter(real.then(|| dir.to_owned()));
    let (mut all, mut bytes) = (vec![], 0);
    while let Some(folder) = folders.pop() {
        for item in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(about) = item.metadata() else { continue };
            if about.is_dir() {
                folders.push(item.path());
                continue;
            }
            bytes += about.len();
            let age = about.modified().ok().and_then(|at| at.elapsed().ok());
            all.push((item.path(), age.is_some_and(|age| age.as_secs() > DAY)));
        }
    }
    all.retain(|(_, old)| *old || bytes > most);
    all.into_iter().map(|(path, _)| path).collect()
}

pub(crate) fn committed_plan(source: &Source, files: &Files) -> Result<Option<Plan>> {
    let Some((id, _)) = files.get(FILE) else {
        return Ok(None);
    };
    Plan::parse(&source.plan(id)?).map(Some)
}

/// The variables that the checks of this project get, as far as they read one of these files.
pub(crate) fn variables<'a>(
    repo: &Path,
    files: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    // Without readable checks nothing is promised, and whoever runs them says what is wrong.
    let plan = std::fs::read(repo.join(FILE)).ok();
    let Some(plan) = plan.and_then(|raw| Plan::parse(&raw).ok()) else {
        return vec![];
    };
    let files = files.into_iter().map(|name| (name.clone(), <_>::default()));
    let files: Files = files.collect();
    let reads = |group: &&Group| !select(&files, &group.needs).is_empty();
    let names: BTreeSet<_> = plan
        .groups
        .iter()
        .filter(reads)
        .flat_map(|g| &g.env)
        .collect();
    names.into_iter().cloned().collect()
}

/// One memory per repository, shared by all of its worktrees.
pub(crate) fn home(repo: &Path) -> Result<PathBuf> {
    let objects = objects(&repo.canonicalize()?)?;
    let name = hash(&objects.to_string_lossy())?;
    let cache = cache().context("use --memory")?;
    let cache = cache.join("checks").join(&name[..16]);
    crate::storage::belongs(&cache, &objects)?;
    Ok(cache)
}

/// What failed comes last, because a person sees the end of a long report first.
pub(crate) fn text(out: &Value) -> String {
    let mut rest = out.clone();
    let failed = rest["failed"].take();
    let mut text = crate::show::text(&rest);
    for row in failed.as_array().into_iter().flatten() {
        let said = |key: &str| row[key].as_str().unwrap_or_default();
        text += &format!("\n\n{} failed:\n\n", said("id"));
        for line in said("end").lines() {
            text += &format!("  {line}\n");
        }
        text += &format!("\nAll that it said is in {}", said("log"));
    }
    text
}

pub fn run(opts: Options, pool: &Path, person: bool) -> Result<Value> {
    let _watch = transport::Watch::begin();
    let out = run_now(opts, pool);
    transport::leave_if_interrupted();
    let out = out?;
    // In a terminal it goes to `text`.
    if out["status"] == "failed" && !person {
        // A reader such as `head` may leave early. The answer is the same.
        let said = writeln!(std::io::stdout(), "{}", serde_json::to_string_pretty(&out)?);
        said.or_else(|err| match err.kind() {
            std::io::ErrorKind::BrokenPipe => Ok(()),
            _ => Err(err),
        })?;
        std::process::exit(1);
    }
    Ok(out)
}

/// Why Git shows no project here.
fn no_repository(repo: &Path) -> Result<String> {
    let why = unreadable(repo)?;
    Ok(why.unwrap_or_else(|| "not inside a Git repository".into()))
}

/// Why Git shows nothing of the project that is here: it belongs to another user, or its settings
/// cannot be read. Git names the way out. None if there is no project.
pub(crate) fn unreadable(repo: &Path) -> Result<Option<String>> {
    let mut log = tempfile::tempfile()?;
    let ask = transport::project_command(repo, &["rev-parse", "--show-toplevel"])?;
    if transport::run_logged(ask, 10_000, log.try_clone()?)? {
        return Ok(None);
    }
    log.rewind()?;
    let mut said = vec![];
    log.take(1 << 12).read_to_end(&mut said)?;
    let said = String::from_utf8_lossy(&said);
    let said = said.trim().trim_start_matches("fatal: ");
    if said.is_empty() || said.starts_with("not a git repository") {
        return Ok(None);
    }
    Ok(Some(format!("Git cannot read this project: {said}")))
}

fn run_now(opts: Options, pool: &Path) -> Result<Value> {
    let top = transport::project_command(&opts.repo, &["rev-parse", "--show-toplevel"])?;
    let top = transport::run(top, &[], 10_000, 1 << 16)?;
    ensure!(top.success, "{}", no_repository(&opts.repo)?);
    let repo = PathBuf::from(String::from_utf8(top.stdout)?.trim());
    let memory = match opts.memory {
        Some(dir) => dir,
        None => home(&repo)?,
    };
    if let Some(jobs) = opts.jobs {
        cores::own(jobs.into());
    }
    let jobs = cores::jobs();
    if let Some(plan) = written(&repo).ok().and_then(|p| Plan::parse(&p).ok()) {
        unlend(&repo, &plan)?;
    }
    if opts.write {
        return draft::write(&repo, &memory, jobs, opts.list);
    }
    // An agent could take the silence for a hang.
    if let Some(said) = cores::others().filter(|_| !opts.list) {
        eprintln!("{said}");
    }
    // A pool that only lies in the folder can belong to a project of somebody else.
    let hosts = if pool != Path::new("pool.json") {
        let pool: crate::spec::Pool = read(pool)?;
        pool.validate()?;
        crate::fleet::checkers(&pool)
    } else if opts.away || opts.jobs.is_none() {
        let hosts = crate::factories::checkers(&repo);
        ensure!(
            !opts.away || !hosts.is_empty(),
            "no other computer may check this: `spool docs checks#use-another-computer` says when one does"
        );
        hosts
    } else {
        vec![]
    };
    let choice = Choice {
        hosts: &hosts,
        away: opts.away,
        again: opts.all,
        since: opts.since.as_deref(),
        list: opts.list,
        only: &opts.only,
        except: &opts.except,
        part: opts.part,
        long: &opts.long,
        ..Choice::default()
    };
    if opts.fix {
        // What passed on these very files needs no repair.
        let list = Choice {
            list: true,
            ..choice
        };
        let open = run_all(&repo, None, None, &memory, jobs, list)?;
        let ids = open["run"].as_array().context("missing list")?.iter();
        let ids: BTreeSet<_> = ids
            .filter_map(|c| c["id"].as_str()?.split('/').next())
            .collect();
        repair(&repo, &memory, |g| ids.contains(g.id.as_str()))?;
    }
    run_all(&repo, opts.commit.as_deref(), None, &memory, jobs, choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_copied_in_parts_that_fit_in_memory() {
        let room = tempfile::tempdir().unwrap();
        let (repo, memory, to) = (
            room.path().join("app"),
            room.path().join("kept"),
            room.path().join("to"),
        );
        let git = |args: &[&str]| {
            let done = transport::project_git(&repo, args, &[], None).unwrap();
            assert!(done.success, "{args:?}");
        };
        fs::create_dir(&repo).unwrap();
        for (name, size) in [
            ("a", 0),
            ("b", 200),
            ("c", 30),
            ("d", 30),
            ("e", 30),
            ("f", 7),
        ] {
            fs::write(repo.join(name), name.repeat(size)).unwrap();
        }
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "Start"]);
        let source = source(&repo, &memory).unwrap();
        let files = source.files("HEAD").unwrap();
        let parts = source.parts(files.iter().collect(), 64).unwrap();
        let names = parts
            .iter()
            .map(|part| part.iter().map(|(name, _)| &***name));
        let names: Vec<_> = names.map(Vec::from_iter).collect();
        assert_eq!(
            names,
            [vec!["a"], vec!["b"], vec!["c", "d"], vec!["e", "f"]]
        );
        source.lay(&to, &Files::new(), &files).unwrap();
        for name in ["a", "b", "c", "d", "e", "f"] {
            let read = |dir: &Path| fs::read(dir.join(name)).unwrap();
            assert_eq!(read(&to), read(&repo), "{name}");
        }
    }

    #[test]
    fn what_was_stored_goes_after_a_day_or_when_it_is_too_much() {
        let room = tempfile::tempdir().unwrap();
        fs::create_dir(room.path().join("ab")).unwrap();
        let (new, old) = (room.path().join("ab/new"), room.path().join("ab/old"));
        for path in [&new, &old] {
            fs::write(path, "0123456789").unwrap();
        }
        let yesterday = SystemTime::now() - std::time::Duration::from_secs(DAY + 60);
        let file = File::options().write(true).open(&old).unwrap();
        file.set_modified(yesterday).unwrap();
        assert_eq!(unused(room.path(), 20), std::slice::from_ref(&old));
        let all: BTreeSet<_> = unused(room.path(), 19).into_iter().collect();
        assert_eq!(all, BTreeSet::from([new, old]));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn packages_are_copied_as_they_are_or_not_at_all() {
        use std::os::unix::fs::PermissionsExt;
        let top = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| top.path().join(name));
        let long_ago = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(499_162_500);
        fs::create_dir_all(from.join("tool/shut")).unwrap();
        fs::create_dir(from.join(".bin")).unwrap();
        fs::write(from.join("tool/run.js"), "1").unwrap();
        fs::write(from.join("tool/shut/data"), "2").unwrap();
        let mode = |at: &Path, mode| fs::set_permissions(at, fs::Permissions::from_mode(mode));
        mode(&from.join("tool/run.js"), 0o555).unwrap();
        mode(&from.join("tool/shut"), 0o555).unwrap();
        std::os::unix::fs::symlink("../tool/run.js", from.join(".bin/tool")).unwrap();
        let file = File::open(from.join("tool/run.js")).unwrap();
        file.set_modified(long_ago).unwrap();

        assert!(twin(&from, &to));
        let run = to.join("tool/run.js").metadata().unwrap();
        assert_eq!(run.modified().unwrap(), long_ago);
        assert_eq!(run.permissions().mode() & 0o777, 0o555);
        let shut = to.join("tool/shut").metadata().unwrap();
        assert_eq!(shut.permissions().mode() & 0o777, 0o555);
        let link = fs::read_link(to.join(".bin/tool")).unwrap();
        assert_eq!(link, Path::new("../tool/run.js"));
        // A write into one of them stays there.
        fs::remove_file(to.join("tool/run.js")).unwrap();
        fs::write(to.join(".bin/new"), "").unwrap();
        assert_eq!(fs::read_to_string(from.join("tool/run.js")).unwrap(), "1");
        assert!(!from.join(".bin/new").exists());
        for shut in [&from, &to] {
            mode(&shut.join("tool/shut"), 0o755).unwrap();
        }

        fs::remove_dir_all(&to).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(from.join("socket")).unwrap();
        assert!(!twin(&from, &to));
        assert!(!to.exists());
        assert!(from.join("tool/run.js").exists());
    }

    #[test]
    fn proof_build_slots_are_separate_from_check_groups() {
        let memory = tempfile::tempdir().unwrap();
        let group = "proof-tree";
        crate::spec::identifier(group).unwrap();
        let kept = Kept::take(memory.path(), group, &[]).unwrap();
        let checkout = kept.dir.join("checkout");
        fs::write(&checkout, "a check's output").unwrap();
        drop(kept);

        let proof = Kept::take_proof(memory.path(), &[]).unwrap();
        assert!(proof.dir.is_dir());
        assert_eq!(fs::read_to_string(checkout).unwrap(), "a check's output");
        assert!(crate::spec::identifier(PROOF_BUILD).is_err());
    }

    #[test]
    fn a_proof_copy_cannot_resolve_packages_from_a_previous_checkout() {
        let memory = tempfile::tempdir().unwrap();
        let kept = Kept::take_proof(memory.path(), &[PACKAGES.into()]).unwrap();
        let package = Path::new(PACKAGES).join("undeclared-fixture");
        fs::create_dir_all(kept.dir.join(&package)).unwrap();
        drop(kept);

        let kept = Kept::take_proof(memory.path(), &[PACKAGES.into()]).unwrap();
        assert!(kept.dir.join(&package).is_dir());
        let copy = kept.proof_copy().unwrap();
        assert_eq!(copy.path().parent(), kept.dir.parent());
        assert!(
            !copy
                .path()
                .ancestors()
                .any(|dir| dir.join(&package).exists())
        );
    }

    #[test]
    fn an_interrupted_proof_copy_goes_with_its_old_build() {
        let memory = tempfile::tempdir().unwrap();
        let kept = Kept::take_proof(memory.path(), &[]).unwrap();
        let copy = kept.proof_copy().unwrap().keep();
        let build = kept.list.with_extension("");
        fs::File::options()
            .write(true)
            .open(build.with_extension("lock"))
            .unwrap()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(3 * DAY))
            .unwrap();
        drop(kept);
        let old = Kept::unused(memory.path());
        assert!(
            old.iter().any(|dir| copy.starts_with(dir)),
            "{copy:?}: {old:?}"
        );
    }

    #[test]
    fn git_is_given_a_path_it_can_open() {
        assert_eq!(transport::for_git(Path::new("repo")), Path::new("repo"));
        #[cfg(windows)]
        {
            assert_eq!(
                transport::for_git(Path::new(r"\\?\C:\work\repo")),
                Path::new(r"C:\work\repo")
            );
            assert_eq!(
                transport::for_git(Path::new(r"\\?\UNC\host\share\repo")),
                Path::new(r"\\host\share\repo")
            );
        }
    }

    #[test]
    fn the_worktree_can_be_read_after_its_path_is_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("app");
        let memory = dir.path().join("memory");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&repo)
                .args([
                    "-c",
                    "user.name=Op",
                    "-c",
                    "user.email=op@localhost",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "Start"]);
        let tree = source(&repo, &memory).unwrap().tree(None).unwrap();
        assert_eq!(tree.len(), 40);
    }

    #[test]
    fn patterns_stay_inside_folders_unless_told_otherwise() {
        let hit = |p: &str, f: &str| matches(p.as_bytes(), f.as_bytes());
        assert!(hit("src/*.rs", "src/main.rs") && !hit("src/*.rs", "src/a/b.rs"));
        assert!(hit("src/**", "src/a/b.rs") && hit("**/b.rs", "src/a/b.rs"));
        assert!(hit("**/b.rs", "b.rs") && !hit("**/b.rs", "src/ab.rs"));
        let files: Files = ["a/x.py", "a/test_x.py", "docs/y.md"]
            .map(|p| (p.to_owned(), Default::default()))
            .into();
        let some = select(&files, &["a/**".into(), "!a/test_*".into()]);
        assert_eq!(some.keys().collect::<Vec<_>>(), ["a/x.py"]);
        assert_eq!(varying("a/test_{name}.py", "a/test_x.py"), Some("x"));
        assert_eq!(varying("a/test_{name}.py", "a/x.py"), None);
    }

    #[test]
    fn a_submodule_counts_where_one_of_its_files_could() {
        let files: Files = [("lib", MODULE), ("lib.sh", "100644")]
            .map(|(path, mode)| (path.to_owned(), (String::new(), mode.to_owned())))
            .into();
        let there = |needs: &[&str]| {
            let needs: Vec<_> = needs.iter().map(|p| (*p).to_owned()).collect();
            select(&files, &needs).contains_key("lib")
        };
        for needs in [
            "**",
            "*",
            "lib",
            "lib/**",
            "lib/a/b.sh",
            "**/*.sh",
            "l*/*.sh",
        ] {
            assert!(there(&[needs]), "{needs}");
        }
        for needs in ["*.sh", "src/**", "lib.sh", "library/**"] {
            assert!(!there(&[needs]), "{needs}");
        }
        assert!(!there(&["**", "!lib/**"]) && !there(&["**", "!lib"]));
        assert!(there(&["**", "!**/*.md", "!lib/docs/**"]));
    }

    #[test]
    fn a_reason_begins_with_the_line_that_says_what_failed() {
        let many = |line: &str| format!("{line}\n").repeat(40);
        for (before, says, after) in [
            ("ok 1 - one\n", "not ok 2 - two", "  error: 1 !== 2\n"),
            ("..F\n", "FAIL: test_a (test_b.C.test_a)", "Traceback\n"),
            (".E\n", "ERROR: test_a (test_b.C.test_a)", "KeyError: 'a'\n"),
            ("test a ... ok\n", "test b ... FAILED", "failures:\n"),
            (". 1/2\n", "b --- FAILED", "failures:\n"),
            ("", "thread 'b' (7) panicked at src/a.rs:1:2:", "left: 1\n"),
            ("  ✓  1 a.spec.ts\n", "  ✘  2 b.spec.ts:3:1 › b", "Error\n"),
            (
                "   Compiling a\n",
                "error[E0425]: cannot find `b`",
                "--> src/a.rs\n",
            ),
            (
                "   Checking a\n",
                "error: for loop on unbounded range",
                "--> a.rs\n",
            ),
        ] {
            let short = reason(&format!("{}{says}\n{after}", many(before.trim())), 30);
            assert_eq!(short, format!("{says}\n{}", after.trim_end()));
            // What comes later is cut in the middle, and its end stays.
            let long = format!("{before}{says}\n{after}{}# fail 1\n", many("ok"));
            let long = reason(&long, 30);
            assert!(long.starts_with(&format!("{says}\n{after}")), "{long}");
            assert!(long.ends_with("ok\n# fail 1") && long.lines().count() == 30);
        }
        // Another program is not known, and then the end has to do.
        let other = reason(&format!("Nothing here.\n{}Oh no.", many("Reading")), 30);
        assert!(other.ends_with("Reading\nOh no.") && other.lines().count() == 30);
    }

    #[test]
    fn a_very_long_log_is_read_at_its_beginning_and_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let more = |bytes: usize| "a line\n".repeat(bytes / 7);
        fs::write(&log, format!("FAIL: one\n{}the end", more(20 << 20))).unwrap();
        assert!(read_log(&log).unwrap().len() < 9 << 20);
        let short = tail(&log);
        assert!(short.starts_with("FAIL: one\n") && short.ends_with("\nthe end"));
        // One that is not that long stays whole.
        for bytes in [0, 100, 5 << 20, 8 << 20] {
            let whole = more(bytes);
            fs::write(&log, &whole).unwrap();
            assert!(read_log(&log).unwrap() == whole, "{bytes}");
        }
        assert_eq!(tail(&dir.path().join("none")), "");
    }

    #[test]
    fn a_ui_report_keeps_bounded_assertion_coordinates_after_a_long_run() {
        let rows = (1..=6)
            .map(|line| format!("UI failure: tests/a.spec.ts:{line}:1; toContainText at tests/a.spec.ts:{line}:2"))
            .collect::<Vec<_>>();
        let log = format!(
            "  ✘  1 tests/a.spec.ts:1:1 › a\n{}\n8 failed\n42 passed\n{}\nUI failures omitted: 2\n",
            "  ✓  another test\n".repeat(42),
            rows.join("\n")
        );
        let short = reason(&log, 30);
        assert_eq!(short.lines().count(), 30);
        for row in rows {
            assert!(short.contains(&row), "{short}");
        }
        assert!(short.ends_with("UI failures omitted: 2"));
    }

    #[test]
    fn a_log_names_the_checks_that_failed_in_the_end() {
        let said = "job\tstep\t2026-01-01T12:00:00.1Z ✗ engine/a 1.0 s\n✗ engine/b 2.0 s\r\n\
            ✓ docs 0.1 s\n✓ engine/b 2.1 s\n✗ ui: first 60.0 s\n ✗ \nIt failed.";
        assert_eq!(failed(said), ["engine/a", "ui: first"]);
    }

    #[test]
    fn one_failure_is_enough_and_what_is_not_there_cannot_fail() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, memory) = (dir.path().join("app"), dir.path().join("memory"));
        fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let mut git = std::process::Command::new("git");
            git.current_dir(&repo).args(["-c", "user.name=Op"]);
            git.args([
                "-c",
                "user.email=op@localhost",
                "-c",
                "commit.gpgsign=false",
            ]);
            assert!(git.args(args).output().unwrap().status.success());
        };
        let check = |id, run| json!({"id":id,"run":["git",run],"needs":["*"]});
        let groups = [check("good", "version"), check("bad", "no-such-command")];
        let plan = json!({"version":1,"groups":groups});
        fs::write(repo.join(FILE), plan.to_string()).unwrap();
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "Start"]);
        let run = |only: &[&str]| {
            let only: Vec<_> = only.iter().map(|id| (*id).to_owned()).collect();
            let choice = Choice {
                only: &only,
                quick: true,
                ..Choice::default()
            };
            run_all(&repo, Some("HEAD"), None, &memory, 1, choice).unwrap()
        };
        // One at a time, the last in the list first.
        let said = run(&[]);
        assert_eq!(
            (&said["status"], &said["ran"]),
            (&json!("failed"), &json!(1))
        );
        let said = run(&["good", "gone", "good/gone"]);
        assert_eq!(
            (&said["status"], &said["ran"]),
            (&json!("passed"), &json!(1))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_quick_look_waits_only_once_for_what_takes_too_long() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, memory) = (dir.path().join("app"), dir.path().join("memory"));
        fs::create_dir(&repo).unwrap();
        let group =
            json!({"id":"many","each":"{name}.sh","run":["sh","{name}.sh"],"needs":["*.sh"]});
        fs::write(
            repo.join(FILE),
            json!({"version":1,"groups":[group]}).to_string(),
        )
        .unwrap();
        fs::write(repo.join("long.sh"), "sleep 3").unwrap();
        fs::write(repo.join("short.sh"), "exit 1").unwrap();
        assert!(
            transport::project_git(&repo, &["init", "-q"], &[], None)
                .unwrap()
                .success
        );
        let look = |until: Option<u64>| {
            let choice = Choice {
                until: until.map(|s| Instant::now() + std::time::Duration::from_secs(s)),
                ..Choice::default()
            };
            let said = run_all(&repo, None, None, &memory, 2, choice).unwrap();
            (said["checks"].clone(), said["status"].clone())
        };
        assert_eq!(look(Some(60)), (json!(2), json!("failed")));
        assert_eq!(look(Some(60)), (json!(1), json!("failed")));
        // Without time nothing starts, and a real run has as much as it needs.
        assert_eq!(look(Some(0)), (json!(1), json!("passed")));
        fs::write(repo.join("short.sh"), "exit 0").unwrap();
        assert_eq!(look(None), (json!(2), json!("passed")));
    }

    #[cfg(unix)]
    #[test]
    fn a_check_that_fails_by_itself_counts_also_when_the_computer_was_slow_to_begin_it() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, memory) = (dir.path().join("app"), dir.path().join("memory"));
        fs::create_dir(&repo).unwrap();
        let group = json!({"id":"one","each":"{name}.sh","run":["false"],"needs":["*.sh"]});
        let plan = json!({"version":1,"groups":[group]});
        fs::write(repo.join(FILE), plan.to_string()).unwrap();
        fs::write(repo.join("a.sh"), "").unwrap();
        let made = transport::project_git(&repo, &["init", "-q"], &[], None);
        assert!(made.unwrap().success);
        // Its log is a pipe, so it does not begin before somebody reads there. That is after more
        // than all the time that a check has in a quick look.
        let log = memory.join("logs/one.a.log");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let pipe = std::process::Command::new("mkfifo").arg(&log).status();
        assert!(pipe.unwrap().success());
        let said = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(1000 * BRIEF + 200));
                let read = File::open(&log).unwrap();
                fs::remove_file(&log).unwrap();
                read
            });
            let choice = Choice {
                until: Some(Instant::now() + std::time::Duration::from_secs(60)),
                ..Choice::default()
            };
            run_all(&repo, None, None, &memory, 1, choice).unwrap()
        });
        assert_eq!(
            (&said["ran"], &said["status"]),
            (&json!(1), &json!("failed"))
        );
    }

    #[test]
    fn a_text_names_a_file_from_another_folder_too() {
        let paths = ["README.md", "app/bus.py", "app/ways/bus.py", "src/lib.rs"];
        let entry = |path: &str| (path.to_owned(), (String::new(), String::new()));
        let files: Files = paths.map(entry).into();
        let names = |text: &str| Vec::from_iter(named(text, &files));
        let rust = "error: couldn't read `src/team/../../app/bus.py`: No such file";
        assert_eq!(names(rust), ["app/bus.py"]);
        assert_eq!(names("cat: /tmp/x1/src/lib.rs: gone"), ["src/lib.rs"]);
        assert_eq!(
            names("Cannot find ../app/ways/bus.py."),
            ["app/ways/bus.py"]
        );
        assert_eq!(names("open README.md: no such file"), ["README.md"]);
        assert_eq!(
            names("ModuleNotFoundError: No module named 'bus'"),
            ["app/bus.py", "app/ways/bus.py"]
        );
        assert_eq!(names("No module named 'ways.bus'"), ["app/ways/bus.py"]);
        // These can be files of something else.
        for other in ["/usr/share/README.md", "bus.py:3: lib.rs", "The bus. No."] {
            assert_eq!(names(other), [""; 0], "{other}");
        }
    }

    #[test]
    fn a_test_file_has_a_check_of_its_own_or_is_one_of_many() {
        let plan = json!({"version":1,"groups":[
            {"id":"engine","each":"tests/{name}.rs","run":["cargo","test","--test","{name}"],"needs":["src/**"]},
            {"id":"smoke","run":["sh","-c","python3 tests/smoke.py"],"needs":["tests/*.py"]},
            {"id":"rest","run":["python3","-m","unittest"],"needs":["**/*.py"]},
            {"id":"pages","run":["node","--test"],"needs":["site/**"]}
        ]});
        let checks = |tests: &[&str]| {
            let tests = tests.iter().map(|test| (*test).to_owned()).collect();
            of_tests(plan.to_string().as_bytes(), &tests)
        };
        assert_eq!(checks(&["tests/mcp.rs"]), ["engine/mcp"]);
        assert_eq!(checks(&["tests/smoke.py"]), ["smoke"]);
        assert_eq!(checks(&["tests/test_a.py"]), ["rest", "smoke"]);
        let both = checks(&["site/page.mjs", "tests/mcp.rs"]);
        assert_eq!(both, ["engine/mcp", "pages"]);
        assert!(checks(&["notes/of_nobody.txt"]).is_empty() && checks(&[]).is_empty());
    }

    #[test]
    fn a_test_leads_to_the_files_it_names_and_no_others() {
        let body = [
            ("test_a.py", "import a\nfrom b import thing\n"),
            ("a.py", "# talks about c and models\nRUN = 'tool.sh'\n"),
            ("b.py", ""),
            ("c.py", ""),
            ("models.py", ""),
            ("tool.sh", "python3 deep.py"),
            ("deep.py", ""),
            ("conftest.py", ""),
            ("test_d.py", "from kit import part\n"),
            ("kit/__init__.py", ""),
            ("kit/part.py", ""),
            ("kit/other.py", ""),
            ("test_e.py", "ALL = HERE.glob('*.sh')\nTEXT = r'(.*?)*.'\n"),
            ("new.sh", ""),
        ];
        let files: Files = body
            .map(|(p, _)| (p.into(), (p.into(), String::new())))
            .into();
        let text = body
            .map(|(p, t)| (p.to_owned(), t.as_bytes().to_vec()))
            .into();
        let links = links(&files, &text);
        let found = |from| Vec::from_iter(follow(from, &links));
        let own = [
            "a.py",
            "b.py",
            "conftest.py",
            "deep.py",
            "test_a.py",
            "tool.sh",
        ];
        assert_eq!(found("test_a.py"), own);
        // A package goes by its folder.
        let own = ["conftest.py", "kit/__init__.py", "kit/part.py", "test_d.py"];
        assert_eq!(found("test_d.py"), own);
        // Nobody names `new.sh`, and without it that test would pass.
        let own = ["conftest.py", "deep.py", "new.sh", "test_e.py", "tool.sh"];
        assert_eq!(found("test_e.py"), own);
    }

    #[test]
    fn first_receives_only_the_checks_being_built() {
        let dir = tempfile::tempdir().unwrap();
        let (repo, memory) = (dir.path().join("app"), dir.path().join("memory"));
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("a.txt"), "a").unwrap();
        fs::write(repo.join("b.txt"), "b").unwrap();
        let seen = dir.path().join("seen.txt");
        let plan = json!({
            "version": 1,
            "groups": [{
                "id": "g",
                "each": "{name}.txt",
                "needs": ["*.txt"],
                "first": ["sh", "-c", format!("printf '%s' \"$SPOOL_CHECK_IDS\" > '{}'", seen.display())],
                "run": ["true"],
                "keep": ["out"]
            }]
        });
        fs::write(repo.join(FILE), plan.to_string()).unwrap();
        let git = |args: &[&str]| {
            let mut git = std::process::Command::new("git");
            git.current_dir(&repo).args([
                "-c",
                "user.name=Op",
                "-c",
                "user.email=op@localhost",
                "-c",
                "commit.gpgsign=false",
            ]);
            assert!(git.args(args).output().unwrap().status.success());
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "Start"]);
        let only = vec!["g/a".to_owned()];
        let choice = Choice {
            only: &only,
            ..Choice::default()
        };
        let said = run_all(&repo, Some("HEAD"), None, &memory, 1, choice).unwrap();
        assert_eq!(said["status"], json!("passed"));
        assert_eq!(fs::read_to_string(&seen).unwrap(), "g/a");
    }
}

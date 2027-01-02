//! What the check of a project needs from outside. The check itself has no network, so this comes
//! before it.
//!
//! Nothing of a stranger runs here. A package manager works away from the folder of the project,
//! because settings there can name programs. It loads only what its usual registry has, and starts
//! nothing that came along. What it loaded lies in each copy of the project, so that no check can
//! change it for the next one, and so that a container has it too.
use super::*;
use crate::prove;

mod npm;

/// Where it lies in a copy. Cargo, Go and pytest look into no folder with a dot before its name.
const FOLDER: &str = ".spool-packages";
const GET_MS: u64 = 10 * 60_000;
/// The registry of Cargo, as a lock file names it.
const CRATES: [&str; 2] = [
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
];

/// The tools beside Cargo and Go whose packages Spool can load. A yes names each of them, and
/// one from before Spool knew a tool does not cover it.
pub(super) const MORE: [&str; 1] = ["npm"];

pub(super) struct Packages {
    dir: tempfile::TempDir,
    /// Whether a file of this name says which ones they are. Cargo and Go read theirs again in
    /// the check, and end if one is not there. Node takes what lies there.
    of: fn(&str) -> bool,
    /// What tells its tool where they are, in the words of a shell.
    env: &'static str,
}

/// In the folder of these packages: what goes over each copy of the project.
const OVER: &str = "over";

impl Packages {
    /// What this check needs, if it needs something and all of it could be loaded.
    pub(super) fn get(
        clone: &Path,
        names: &[String],
        check: &[String],
        never: &[&str],
    ) -> Result<Option<Self>> {
        let tool = match check.first().map_or("", String::as_str) {
            "npx" | "node" => "npm",
            tool => tool,
        };
        let here = names.iter().any(|name| Path::new(name).starts_with(FOLDER));
        if here || never.contains(&tool) {
            return Ok(None);
        }
        let dir = tempfile::tempdir()?;
        let (of, env): (fn(&str) -> bool, _) = match tool {
            "cargo" => (|_| false, cargo(dir.path(), clone, names)?),
            "go" => (|_| false, go(dir.path(), clone, names)?),
            "npm" => (npm::says, npm::load(dir.path(), clone, names)?),
            _ => return Ok(None),
        };
        let fine = env.is_some() && stays(&dir.path().join(OVER), names)?;
        Ok(env.filter(|_| fine).map(|env| Self { dir, of, env }))
    }

    /// Whether they are also the ones of the project with this change.
    pub(super) fn fit(&self, edits: &Map<Option<String>>) -> bool {
        let file = |name: &str| (self.of)(name.rsplit('/').next().unwrap_or(name));
        !edits.keys().any(|name| file(name))
    }

    /// Put them into a copy of the project. Returns the command that has the check use them.
    pub(super) fn put(&self, copy: &Path, check: &[String]) -> Result<Vec<String>> {
        prove::copy(&self.dir.path().join(OVER), copy)?;
        let script = format!("{}; exec \"$@\"", self.env);
        let start = ["sh", "-c", &script, "spool-packages"].map(str::to_owned);
        Ok(start.into_iter().chain(check.iter().cloned()).collect())
    }
}

type Found = Option<&'static str>;

/// The tools that a yes leaves out.
pub(super) fn never(cargo_and_go: bool, loads: &[String]) -> Vec<&'static str> {
    let more = MORE.into_iter();
    let more = more.filter(|tool| !loads.iter().any(|one| one == tool));
    let first = ["cargo", "go"].into_iter().filter(|_| !cargo_and_go);
    first.chain(more).collect()
}

/// Whether all that was loaded lies in folders of its own, in which the project has nothing, and
/// each link there stays in the project.
fn stays(over: &Path, names: &[String]) -> Result<bool> {
    let mut look = vec![(PathBuf::new(), false)];
    while let Some((folder, own)) = look.pop() {
        for item in fs::read_dir(over.join(&folder))? {
            let item = item?;
            let (kind, at) = (item.file_type()?, folder.join(item.file_name()));
            let first = !own && (at.ends_with("node_modules") || at == Path::new(FOLDER));
            let fine = if kind.is_dir() {
                look.push((at.clone(), own || first));
                !first || !names.iter().any(|name| Path::new(name).starts_with(&at))
            } else if kind.is_symlink() {
                own && leads_inside(&folder, &fs::read_link(item.path())?)
            } else {
                own || at == Path::new("Cargo.lock")
            };
            if !fine {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether a link in this folder of the project leads to something in the project. The way up
/// has to come first: behind the name of another link, nobody knows where it goes.
fn leads_inside(folder: &Path, to: &Path) -> bool {
    use std::path::Component;
    let (mut above, mut down) = (folder.components().count(), false);
    to.components().all(|part| match part {
        Component::ParentDir if !down && above > 0 => {
            above -= 1;
            true
        }
        Component::Normal(_) => {
            down = true;
            true
        }
        _ => false,
    })
}

/// Each file of the project with such a name, and what is in it.
fn texts(clone: &Path, names: &[String], file: &str) -> Result<Vec<String>> {
    let named = names
        .iter()
        .filter(|name| name.rsplit('/').next() == Some(file));
    let text = |name: &String| Ok(fs::read_to_string(clone.join(name))?);
    named.map(text).collect()
}

/// Whether a manifest takes something from a repository and not from a registry.
fn from_git(manifest: &str) -> bool {
    manifest.match_indices("git").any(|(at, _)| {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        let behind = manifest[at + 3..].trim_start_matches(['"', '\'', ' ', '\t']);
        !manifest[..at].ends_with(word) && behind.starts_with('=')
    })
}

fn only_crates(lock: &str) -> bool {
    let sources = lock.lines().filter_map(|l| l.strip_prefix("source = "));
    sources
        .map(|source| source.trim().trim_matches('"'))
        .all(|source| CRATES.contains(&source))
}

fn cargo(dir: &Path, clone: &Path, names: &[String]) -> Result<Found> {
    const LOCK: &str = "Cargo.lock";
    let lock = names.iter().any(|name| name == LOCK);
    if lock {
        let text = fs::read_to_string(clone.join(LOCK))?;
        if !text.contains("\nsource = ") || !only_crates(&text) {
            return Ok(None);
        }
    }
    let manifests = texts(clone, names, "Cargo.toml")?;
    if manifests.iter().any(|text| from_git(text)) {
        return Ok(None);
    }
    // Cargo wants to see each source that a manifest names.
    let project = dir.join("project");
    lay(clone, names, &project)?;
    let manifest = project.join("Cargo.toml");
    let manifest = manifest.to_str().context("Cargo needs a UTF-8 path")?;
    let mut run = vec!["cargo", "fetch", "--manifest-path", manifest];
    run.extend(lock.then_some("--locked"));
    let over = dir.join(OVER);
    let home = over.join(FOLDER).join("cargo");
    let env = [("CARGO_HOME", home.as_path())];
    let env = env.map(|(name, value)| (name, value.as_os_str()));
    let got = load(dir, &run, &env)?;
    let made = project.join(LOCK);
    if !got || !fs::read_to_string(&made).is_ok_and(|lock| only_crates(&lock)) {
        return Ok(None);
    }
    if !lock {
        // The check wants one, and many libraries leave theirs out.
        fs::create_dir_all(&over)?;
        fs::rename(made, over.join(LOCK))?;
    }
    Ok(Some(
        "export CARGO_HOME=\"$PWD/.spool-packages/cargo\" CARGO_NET_OFFLINE=true",
    ))
}

fn go(dir: &Path, clone: &Path, names: &[String]) -> Result<Found> {
    let needs = texts(clone, names, "go.mod")?;
    let needs = needs.iter().any(|text| text.contains("require"));
    if !needs || names.iter().any(|name| name == "vendor/modules.txt") {
        return Ok(None);
    }
    let own = |name: &&String| {
        let file = name.rsplit('/').next().unwrap_or(name);
        ["go.mod", "go.sum", "go.work", "go.work.sum"].contains(&file)
    };
    let own: Vec<_> = names.iter().filter(own).cloned().collect();
    let project = dir.join("project");
    lay(clone, &own, &project)?;
    let (kept, made) = (dir.join(OVER).join(FOLDER).join("go"), dir.join("built"));
    let env = [
        ("GOMODCACHE", kept.as_os_str()),
        ("GOCACHE", made.as_os_str()),
        // Or nobody could take them away again.
        ("GOFLAGS", "-modcacherw".as_ref()),
        // Another version of Go is no package, and no other program loads anything.
        ("GOTOOLCHAIN", "local".as_ref()),
        ("GOVCS", "*:off".as_ref()),
        ("GOENV", "off".as_ref()),
    ];
    let got = load(&project, &["go", "mod", "download"], &env)?;
    Ok(got.then_some("export GOMODCACHE=\"$PWD/.spool-packages/go\" GOPROXY=off"))
}

/// Run a package manager there. Whether it got everything.
fn load(at: &Path, run: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<bool> {
    let run: Vec<_> = run.iter().map(|&word| word.to_owned()).collect();
    let network: Vec<_> = transport::network().collect();
    let mut command = transport::command(&run, at, &network)?;
    command.envs(env.iter().copied());
    let out = transport::ends_with_spool(|| transport::run(command, &[], GET_MS, 1 << 20));
    Ok(out.is_ok_and(|out| out.success))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_comes_from_the_registry_is_loaded() {
        for (text, git) in [
            ("[dependencies]\na = { git = \"https://x\" }\n", true),
            ("[dependencies.a]\n\"git\"= 'https://x'\n", true),
            ("[dependencies]\ngit2 = \"1\"\nlegit = \"1\"\n", false),
            ("[package]\nkeywords = [\"git\"]\n", false),
        ] {
            assert_eq!(from_git(text), git, "{text}");
        }
        let lock = |source: &str| format!("[[package]]\nname = \"a\"\nsource = \"{source}\"\n");
        assert!(CRATES.iter().all(|source| only_crates(&lock(source))));
        assert!(only_crates("[[package]]\nname = \"own\"\n"));
        for other in ["git+https://x#1", "registry+https://x/index"] {
            assert!(!only_crates(&(lock(CRATES[0]) + &lock(other))), "{other}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn what_was_loaded_stays_in_its_own_folders() {
        use std::os::unix::fs::symlink;
        let names = ["libs/a/package.json", "libs/b/node_modules/own.js"].map(str::to_owned);
        for (at, to, fine) in [
            ("node_modules/left/index.js", "", true),
            ("libs/a/node_modules/left/index.js", "", true),
            (".spool-packages/go/left", "", true),
            ("Cargo.lock", "", true),
            ("node_modules/a", "../libs/a", true),
            ("node_modules/.bin/a", "../a/cli.js", true),
            ("libs/a/index.js", "", false),
            ("index.js", "", false),
            ("libs/b/node_modules/left.js", "", false),
            ("a", "libs/a", false),
            ("node_modules/a", "../../a", false),
            ("node_modules/a", "/usr", false),
            ("node_modules/.bin/a", "../a/../../x", false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(at);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            if to.is_empty() {
                fs::write(file, "").unwrap();
            } else {
                symlink(to, file).unwrap();
            }
            assert_eq!(stays(dir.path(), &names).unwrap(), fine, "{at} {to}");
        }
    }
}

//! What the check of a project needs from outside. The check itself has no network, so this comes
//! before it.
//!
//! Nothing of a stranger runs here. A package manager works away from the folder of the project,
//! because settings there can name programs. It loads only what its usual registry has, and starts
//! nothing that came along. What it loaded lies in each copy of the project, so that no check can
//! change it for the next one, and so that a container has it too.
use super::*;
use crate::prove;

/// Where it lies in a copy. Cargo, Go and pytest look into no folder with a dot before its name.
const FOLDER: &str = ".spool-packages";
const GET_MS: u64 = 10 * 60_000;
/// The registry of Cargo, as a lock file names it.
const CRATES: [&str; 2] = [
    "registry+https://github.com/rust-lang/crates.io-index",
    "sparse+https://index.crates.io/",
];

pub(super) struct Packages {
    dir: tempfile::TempDir,
    /// A file that the project leaves out, such as its lock file, and that its check wants.
    file: Option<&'static str>,
    /// What tells its tool where they are, in the words of a shell.
    env: &'static str,
}

impl Packages {
    /// What this check needs, if it needs something and all of it could be loaded.
    pub(super) fn get(clone: &Path, names: &[String], check: &[String]) -> Result<Option<Self>> {
        let inside = Path::new(FOLDER);
        if names.iter().any(|name| Path::new(name).starts_with(inside)) {
            return Ok(None);
        }
        let dir = tempfile::tempdir()?;
        let found = match check.first().map(String::as_str) {
            Some("cargo") => cargo(dir.path(), clone, names)?,
            Some("go") => go(dir.path(), clone, names)?,
            _ => None,
        };
        Ok(found.map(|(file, env)| Self { dir, file, env }))
    }

    /// Put them into a copy of the project. Returns the command that has the check use them.
    pub(super) fn put(&self, copy: &Path, check: &[String]) -> Result<Vec<String>> {
        prove::copy(&self.dir.path().join(FOLDER), &copy.join(FOLDER))?;
        if let Some(file) = self.file {
            fs::copy(self.dir.path().join("project").join(file), copy.join(file))?;
        }
        let script = format!("{}; exec \"$@\"", self.env);
        let start = ["sh", "-c", &script, "spool-packages"].map(str::to_owned);
        Ok(start.into_iter().chain(check.iter().cloned()).collect())
    }
}

type Found = Option<(Option<&'static str>, &'static str)>;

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
    let home = dir.join(FOLDER).join("cargo");
    let env = [("CARGO_HOME", home.as_path())];
    let env = env.map(|(name, value)| (name, value.as_os_str()));
    let got = load(dir, &run, &env)?;
    let got = got && fs::read_to_string(project.join(LOCK)).is_ok_and(|lock| only_crates(&lock));
    Ok(got.then_some((
        (!lock).then_some(LOCK),
        "export CARGO_HOME=\"$PWD/.spool-packages/cargo\" CARGO_NET_OFFLINE=true",
    )))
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
    let (kept, made) = (dir.join(FOLDER).join("go"), dir.join("built"));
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
    Ok(got.then_some((
        None,
        "export GOMODCACHE=\"$PWD/.spool-packages/go\" GOPROXY=off",
    )))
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
}

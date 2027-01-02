//! The scripts beside a pool that talk to agents and accounts. `spool init`
//! writes them. The first command after an update brings them up to date, or a
//! repaired one would never reach a pool that is already there.
use crate::{
    peer,
    queue::{Queue, improve::newest},
    spec::{Map, Pool, digest, read},
    store::{lock, lock_file, replace, save, share, wait},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, IsTerminal, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(crate) const SCRIPTS: [(&str, &str); 15] = [
    ("runtime.py", include_str!("../adapters/runtime.py")),
    ("worker.py", include_str!("../adapters/worker.py")),
    ("fence.py", include_str!("../adapters/fence.py")),
    ("usage.py", include_str!("../adapters/usage.py")),
    ("visible.py", include_str!("../adapters/visible.py")),
    ("dashboard.py", include_str!("../adapters/dashboard.py")),
    (
        "devin_inventory.py",
        include_str!("../adapters/devin_inventory.py"),
    ),
    ("glm_usage.py", include_str!("../adapters/glm_usage.py")),
    (
        "screen_usage.py",
        include_str!("../adapters/screen_usage.py"),
    ),
    ("grok.py", include_str!("../adapters/grok.py")),
    ("hosted.py", include_str!("../adapters/hosted.py")),
    ("desktop.py", include_str!("../adapters/desktop.py")),
    ("watch.py", include_str!("../adapters/watch.py")),
    ("desktop.swift", include_str!("../adapters/desktop.swift")),
    (CLAUDE, include_str!("../adapters/claude-usage/read.mjs")),
];
/// Only a pool that asked for it has this one.
pub(crate) const CLAUDE: &str = "claude-usage/read.mjs";
/// What this version's reader was tried with. Only npm can bring another one.
pub(crate) const PACKAGE: (&str, &str) = (
    "claude-usage/package.json",
    include_str!("../adapters/claude-usage/package.json"),
);

/// Those of v0.1.8, which did not note yet what it wrote. Its worker is among
/// the ones that peers may have.
const FIRST: [&str; 10] = [
    "4c6af53f8639399eaefcfbc577bb3404745c575d4c5180b09d8b81bf374b5c8a", // usage.py
    "594ca9170ca2199764d19dba26d95a510cf366589e6a2ea2eeca443455d8d92b", // visible.py
    "abb5f40267503aaa68ceaff0187ed39c8a5deeb39363c0f7dfb35c6c1811ee8a", // dashboard.py
    "a31361d8a5d905b1253de081a49f4d8284a4ca7554c9ff284abd09cc1a391219", // devin_inventory.py
    "e14df9abcc3ba6be8ce31008b94d5fd245337ea67a869020838fef282e995696", // glm_usage.py
    "ae9dfff7de1426b2e71288a811cf3f5eb4ac7f7545db69f99f45466a98ca9392", // grok.py
    "87dc7a50b5e3b3e9105534f8f9994b10d39a10834fde7e9252f169a0c439e185", // desktop.py
    "2c18fc8cf7b64e7da2e7245c2dfaa523856e2b0c67bb5d7de1a1d7802cf8c47c", // watch.py
    "a85722ba5a65e4213ee179167dec27e30983f1a1862c0e7dead8b2d8aa12ca07", // desktop.swift
    "b3a3c3467bce6ce5852fecca94349a5ed847109454e570c6220a6f253dc553d9", // read.mjs
];

/// For each script the digest of what Spool last wrote or, if a person has
/// changed it, of what it last had to offer.
type Notes = Map<BTreeSet<String>>;
const NOTES: &str = ".scripts.json";

/// Write these scripts. Where that breaks off, the notes have both versions,
/// so the next command goes on.
pub(crate) fn put(dir: &Path, scripts: &[(&str, &str)], mut notes: Notes) -> Result<()> {
    let path = dir.join(NOTES);
    for (name, text) in scripts {
        let known = notes.entry((*name).into()).or_default();
        known.insert(digest(text.as_bytes()));
    }
    save(&path, &notes)?;
    for (name, text) in scripts {
        let to = dir.join(name);
        let parent = to.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut new = tempfile::NamedTempFile::new_in(parent)?;
        new.write_all(text.as_bytes())?;
        replace(new, &to)?;
        notes.insert((*name).into(), [digest(text.as_bytes())].into());
    }
    save(&path, &notes)
}

/// Bring these to a pool that a person wrote without them. What is there stays.
pub(crate) fn bring(dir: &Path, names: &[&str]) -> Result<()> {
    let mut new = SCRIPTS.to_vec();
    new.retain(|(name, _)| names.contains(name) && dir.join(name).symlink_metadata().is_err());
    if new.is_empty() {
        return Ok(());
    }
    put(dir, &new, read(&dir.join(NOTES)).unwrap_or_default())
}

/// Write one that this folder went without until now.
pub(crate) fn add(dir: &Path, name: &str) -> Result<()> {
    let script = SCRIPTS.into_iter().filter(|(id, _)| *id == name);
    let notes = read(&dir.join(NOTES)).unwrap_or_default();
    put(dir, &script.collect::<Vec<_>>(), notes)
}

/// What else of a kit is named by its whole path, in the pool or in a mission.
const ALSO: [&str; 2] = ["check.py", ".spool/claude-console"];

/// The folder of the kit that this word names, and the same file here, where only that is there.
fn moved(here: &Path, word: &str) -> Option<(PathBuf, PathBuf)> {
    let path = Path::new(word);
    if !path.is_absolute() || !matches!(path.try_exists(), Ok(false)) {
        return None;
    }
    let mut names = SCRIPTS.iter().map(|(name, _)| *name).chain(ALSO);
    let name = names.find(|name| path.ends_with(name))?;
    let old = path.ancestors().nth(Path::new(name).components().count())?;
    let new = here.join(name);
    // Only `spool init` writes this one. A pool that a person wrote can name scripts of their
    // own by these names, and has at most a few of ours beside it.
    let whole = here.join("watch.py").exists();
    (whole && new.exists()).then(|| (old.into(), new))
}

/// The folder where this command looks for a script of this factory that is only here now.
fn left(command: &[String]) -> Option<PathBuf> {
    let here = crate::hands::pool()?.parent()?;
    command.iter().find_map(|word| Some(moved(here, word)?.0))
}

/// Refuses a command that names a script where it was before somebody moved the factory.
pub(crate) fn stays(command: &[String]) -> Result<()> {
    if let Some(old) = left(command) {
        bail!(
            "This factory was moved from {}. `spool pool --moved` writes its new place into its pool file.",
            old.display()
        );
    }
    Ok(())
}

/// What the pool starts on this computer.
fn started(pool: &Pool) -> impl Iterator<Item = &Vec<String>> {
    let own = pool.resources.values().filter(|r| r.host.is_none());
    own.map(|r| &r.command)
        .chain(pool.collectors.values().map(|c| &c.command))
}

/// The same for all of that.
pub(crate) fn all_stay(pool: &Pool) -> Result<()> {
    started(pool).try_for_each(|command| stays(command))
}

/// The same for the check of a mission, as long as the pool names that folder too. Many a
/// project has a `check.py` of its own, and can be moved or lie in a container.
pub(crate) fn check_stays(check: &[String]) -> Result<()> {
    let Some(old) = left(check) else {
        return Ok(());
    };
    let pool = crate::hands::pool().and_then(|path| read::<Pool>(path).ok());
    match pool {
        Some(pool) if started(&pool).any(|c| left(c).as_ref() == Some(&old)) => stays(check),
        _ => Ok(()),
    }
}

/// The commands of a pool or a mission that start something on this computer.
fn commands(file: &mut Value) -> Vec<&mut Value> {
    let mut all = vec![];
    for (key, part) in file.as_object_mut().into_iter().flatten() {
        match (key.as_str(), part) {
            ("resources" | "collectors", Value::Object(part)) => {
                // Elsewhere its path is one of another computer.
                let here = part.values_mut().filter(|entry| entry["host"].is_null());
                all.extend(here.filter_map(|entry| entry.get_mut("command")));
            }
            ("verify" | "verify_files", part) => all.push(part),
            _ => {}
        }
    }
    all
}

/// Write the new place of a factory that was moved into its file, and into the mission that
/// came with it. Nothing else in them changes, also not where that mission has the check of
/// another project that was moved.
pub(crate) fn settle(path: &Path) -> Result<Value> {
    let here = path.parent().context("no folder")?;
    let (mut from, mut files) = (BTreeSet::new(), vec![]);
    for (file, pool) in [(path.to_owned(), true), (here.join("mission.json"), false)] {
        let Ok(old) = read::<Value>(&file) else {
            continue;
        };
        let mut new = old.clone();
        for words in commands(&mut new) {
            for word in words.as_array_mut().into_iter().flatten() {
                if let Some((old, new)) = word.as_str().and_then(|word| moved(here, word))
                    && (pool || from.contains(&old))
                {
                    *word = json!(new.to_str().context("expected a UTF-8 path")?);
                    from.insert(old);
                }
            }
        }
        if new != old {
            files.push((file, new));
        }
    }
    for (file, new) in &files {
        save(file, new)?;
    }
    let summary = match files.is_empty() {
        true => "All that this factory starts is where its pool file says. Nothing was changed.",
        false => {
            "The pool file names the new place of this factory now, and all else in it is as \
             before. The app asks once about the changed file.\n\n\
             Start a running `spool queue work` again."
        }
    };
    Ok(json!({"moved_from":from,"pool":path,"summary":summary}))
}

/// How the workers of this computer are started: Python and the script in the kit.
pub(crate) fn worker(pool: &Pool) -> Result<[String; 2]> {
    let commands = pool.resources.values().map(|r| &r.command);
    commands
        .filter(|words| words.len() > 2 && words[2].ends_with("worker.py"))
        .map(|words| [words[0].clone(), words[2].clone()])
        .find(|[_, script]| Path::new(script).is_absolute())
        .context("the pool has no worker.py of this computer")
}

/// Bring them up to date and tell a person who sees it. A program expects
/// nothing here but its answer or one error. Where that has to wait, this process
/// starts those of its own version all the same.
pub fn renew(dir: &Path, state: &Path) {
    let seen = std::io::stderr().is_terminal();
    let told = check(dir, state, seen)
        // They worked until now.
        .unwrap_or_else(|e| {
            vec![format!(
                "The scripts beside your pool are not renewed: {e:#}"
            )]
        });
    if seen {
        told.iter().for_each(|line| eprintln!("{line}"));
    }
    // Without a folder of its own it goes on with those beside the pool, as before there was one.
    if let Ok(Some(own)) = Own::new(dir, state) {
        let _ = OWN.set(own);
    }
}

/// Whether another one looks after this script: a link leads to its copy, and
/// npm brings the reader another version of its package.
fn theirs(dir: &Path, name: &str) -> bool {
    dir.join(name)
        .symlink_metadata()
        .is_ok_and(|m| !m.is_file())
        || name == CLAUDE && fs::read(dir.join(PACKAGE.0)).is_ok_and(|p| p != PACKAGE.1.as_bytes())
}

/// Whether some version of Spool wrote a script with this digest.
fn wrote(name: &str, was: &str, known: Option<&BTreeSet<String>>) -> bool {
    known.is_some_and(|k| k.contains(was))
        || FIRST.contains(&was)
        || name == "worker.py" && peer::published(was)
}

/// The scripts that a person changed, each with the digest of what this version
/// has instead.
pub(crate) fn changed(dir: &Path) -> Vec<(&'static str, String)> {
    // Before there are notes, nobody knows whether Spool wrote any of them.
    let Ok(notes) = read::<Notes>(&dir.join(NOTES)) else {
        return vec![];
    };
    let own = |(name, text): (&'static str, &str)| {
        let was = digest(&fs::read(dir.join(name)).ok()?);
        let now = digest(text.as_bytes());
        let kept = was == now || theirs(dir, name) || wrote(name, &was, notes.get(name));
        (!kept).then_some((name, now))
    };
    SCRIPTS.into_iter().filter_map(own).collect()
}

/// What to tell a person, if anything changed. While an agent works, or
/// somebody asks an account, all stays as it is until later.
fn check(dir: &Path, state: &Path, seen: bool) -> Result<Vec<String>> {
    check_after_preview(dir, state, seen, || {})
}

struct Renewal {
    old: Vec<(&'static str, &'static str)>,
    changed: Vec<&'static str>,
    notes: Notes,
}

fn plan(dir: &Path, state: &Path, seen: bool) -> Result<Option<Renewal>> {
    // The app and an installed Spool are older than what the loop built, and would put
    // theirs back.
    if newest::leads(state) {
        return Ok(None);
    }
    let path = dir.join(NOTES);
    let mut notes: Notes = read(&path).unwrap_or_default();
    let (mut here, mut old, mut gone, mut changed) = (vec![], vec![], vec![], vec![]);
    let (mut ours, mut noted) = (!notes.is_empty(), true);
    for script in SCRIPTS {
        let (name, text) = script;
        let file = dir.join(name);
        if theirs(dir, name) {
            continue;
        }
        let there = match fs::read(&file) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                gone.push(script);
                continue;
            }
            there => there.with_context(|| format!("read {}", file.display()))?,
        };
        here.push(name);
        let now = BTreeSet::from([digest(text.as_bytes())]);
        let known = notes.get(name);
        if there == text.as_bytes() {
            ours = true;
            noted &= known == Some(&now);
            notes.insert(name.into(), now);
            continue;
        }
        if wrote(name, &digest(&there), known) {
            ours = true;
            old.push(script);
        } else if seen && known != Some(&now) {
            notes.insert(name.into(), now);
            changed.push(name);
        }
    }
    // What was here before, or what one of the others starts and so names.
    let needs = |(id, text): &(&str, &str), name| here.contains(id) && text.contains(name);
    gone.retain(|(name, _)| {
        notes.contains_key(*name) || SCRIPTS.iter().any(|script| needs(script, *name))
    });
    if !ours || noted && old.len() + gone.len() + changed.len() == 0 {
        return Ok(None);
    }
    old.extend(gone);
    Ok(Some(Renewal {
        old,
        changed,
        notes,
    }))
}

/// Preview without creating state for unrelated or unchanged script folders.
/// Only a plan taken under the existing exclusive lease may change scripts.
fn check_after_preview(
    dir: &Path,
    state: &Path,
    seen: bool,
    before_lock: impl FnOnce(),
) -> Result<Vec<String>> {
    if plan(dir, state, seen)?.is_none() {
        return Ok(vec![]);
    }
    before_lock();
    fs::create_dir_all(state)?;
    let Ok(_nobody) = lock(&state.join("software.lock")) else {
        return Ok(vec![]);
    };
    // One that only ends its calls let go of that lock, and they still read these.
    if !Queue::new(state).finishing().is_empty() {
        return Ok(vec![]);
    }
    // Another command, a newer shift, or a person may have changed the
    // scripts or their notes since the preview. Never commit that stale plan.
    let Some(Renewal {
        old,
        changed,
        notes,
    }) = plan(dir, state, seen)?
    else {
        return Ok(vec![]);
    };
    put(dir, &old, notes)?;
    let mut told = vec![];
    if !old.is_empty() {
        let names: Vec<_> = old.iter().map(|(name, _)| *name).collect();
        told.push(format!(
            "Brought up to date beside your pool: {}.",
            names.join(", ")
        ));
    }
    if !changed.is_empty() {
        told.push(format!(
            "Not as Spool wrote it, so left as it is: {}. Delete it to get the one of this version.",
            changed.join(", ")
        ));
    }
    Ok(told)
}

/// A shift or a command can begin while the scripts beside the pool are those of another
/// version, because somebody still works with them. Where a queue never rests that can last for
/// weeks. Then it starts its own from a folder that never changes.
struct Own {
    /// Where the pool is.
    dir: PathBuf,
    folder: PathBuf,
    /// Says that somebody uses the folder.
    _used: File,
}

static OWN: OnceLock<Own> = OnceLock::new();

/// Where each version has a folder of its own, below the state.
const FOLDERS: &str = "kit";

impl Own {
    fn new(dir: &Path, state: &Path) -> Result<Option<Self>> {
        let Some(renewal) = plan(dir, state, false)? else {
            return Ok(None);
        };
        // They start each other, so all of them come from one folder. If a person changed one,
        // that is the one beside the pool.
        if renewal.old.is_empty() || !changed(dir).is_empty() {
            return Ok(None);
        }
        let folders = state.join(FOLDERS);
        fs::create_dir_all(&folders)?;
        let _one = wait(&folders.join("lock"))?;
        let scripts = || SCRIPTS.iter().filter(|(name, _)| *name != CLAUDE);
        let name = digest(&serde_json::to_vec(&scripts().collect::<Vec<_>>())?);
        let folder = folders.join(&name[..16]);
        let used = |folder: &Path| folder.with_extension("lock");
        for other in fs::read_dir(&folders)?.flatten().map(|f| f.path()) {
            if other.is_dir() && other != folder && lock(&used(&other)).is_ok() {
                fs::remove_dir_all(&other)?;
                fs::remove_file(used(&other))?;
            }
        }
        let whole = scripts().all(|(name, text)| {
            fs::read(folder.join(name)).is_ok_and(|there| there == text.as_bytes())
        });
        let lock_of_this = lock_file(&used(&folder))?;
        if !whole {
            // The power can go before all of it is on the disk. Nobody may use it then.
            ensure!(
                lock_of_this.try_lock().is_ok(),
                "somebody uses these scripts"
            );
            if folder.exists() {
                fs::remove_dir_all(&folder)?;
            }
            let new = tempfile::tempdir_in(&folders)?;
            for (name, text) in scripts() {
                fs::write(new.path().join(name), text)?;
            }
            fs::rename(new.path(), &folder)?;
        }
        share(&lock_of_this)?;
        Ok(Some(Self {
            dir: dir.canonicalize()?,
            folder: folder.canonicalize()?,
            _used: lock_of_this,
        }))
    }

    /// The script of this version for one that Spool wrote beside the pool.
    fn instead(&self, word: &str) -> Option<String> {
        let path = Path::new(word);
        let name = path.file_name()?.to_str()?;
        let (name, _) = SCRIPTS.iter().find(|(id, _)| *id == name)?;
        if !path.is_absolute() || path.parent()?.canonicalize().ok()? != self.dir {
            return None;
        }
        // Whoever changes one now means the next call. One that is gone would come back.
        let notes = read::<Notes>(&self.dir.join(NOTES)).unwrap_or_default();
        let ours = match fs::read(path) {
            Ok(there) => wrote(name, &digest(&there), notes.get(*name)),
            Err(error) => error.kind() == ErrorKind::NotFound,
        };
        let own = ours.then(|| self.folder.join(name))?;
        own.to_str().map(str::to_owned)
    }

    fn swapped<'a>(&self, argv: &'a [String]) -> Cow<'a, [String]> {
        let mut argv = Cow::from(argv);
        // There the same path means a file of the other computer.
        if argv.first().is_none_or(|program| program == "ssh") {
            return argv;
        }
        for at in 1..argv.len() {
            if let Some(own) = self.instead(&argv[at]) {
                argv.to_mut()[at] = own;
            }
        }
        argv
    }
}

/// The same command with the scripts of this version.
pub(crate) fn own(argv: &[String]) -> Cow<'_, [String]> {
    match OWN.get() {
        Some(own) => own.swapped(argv),
        None => argv.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pool's folder as an earlier version left it: its own usage.py, and no
    /// fence.py yet.
    struct Old {
        root: tempfile::TempDir,
    }

    impl Old {
        fn new() -> Self {
            let old = Self {
                root: tempfile::tempdir().unwrap(),
            };
            let mut scripts = SCRIPTS.to_vec();
            scripts.retain(|(name, _)| !["fence.py", CLAUDE].contains(name));
            for (name, text) in &mut scripts {
                if *name == "usage.py" {
                    *text = "print('an earlier version')\n";
                }
            }
            put(old.dir(), &scripts, Notes::new()).unwrap();
            old
        }

        fn dir(&self) -> &Path {
            self.root.path()
        }

        fn renew(&self) -> Vec<String> {
            self.renew_for(true)
        }

        fn renew_for(&self, seen: bool) -> Vec<String> {
            check(self.dir(), &self.dir().join(".spool"), seen).unwrap()
        }

        fn has(&self, name: &str) -> String {
            fs::read_to_string(self.dir().join(name)).unwrap_or_default()
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.dir().join(name), text).unwrap();
        }
    }

    fn ours(name: &str) -> &'static str {
        SCRIPTS.iter().find(|(id, _)| *id == name).unwrap().1
    }

    fn notes(old: &Old) -> Notes {
        read(&old.dir().join(NOTES)).unwrap()
    }

    #[test]
    fn while_the_shift_works_with_a_version_of_the_loop_its_scripts_stay() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        for folder in ["newest", "again", "queue"] {
            fs::create_dir_all(state.join(folder)).unwrap();
        }
        let built = state.join("newest/spool-1234");
        fs::write(&built, "").unwrap();
        let built = built.canonicalize().unwrap();
        let record = serde_json::json!({"stage":"kept","to":built});
        save(&state.join("newest/record.json"), &record).unwrap();
        let works = |program: &Path| {
            let note = serde_json::json!({"program":program});
            save(&state.join("again/queue.json"), &note).unwrap();
        };
        works(&built);
        let shift = lock(&state.join("queue/worker.lock")).unwrap();
        assert_eq!(old.renew(), [""; 0]);
        assert_ne!(old.has("usage.py"), ours("usage.py"));
        // Somebody started the factory from a release again.
        works(&old.dir().join("pool.json"));
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has("usage.py"), ours("usage.py"));
        // Without a shift nothing needs those of the other version.
        works(&built);
        assert!(newest::leads(&state));
        drop(shift);
        assert!(crate::store::soon(|| !newest::leads(&state)));
    }

    #[test]
    fn the_first_command_after_an_update_renews_what_spool_wrote() {
        let old = Old::new();
        let told = old.renew();
        assert_eq!(
            told,
            ["Brought up to date beside your pool: usage.py, fence.py."]
        );
        assert_eq!(old.has("usage.py"), ours("usage.py"));
        assert_eq!(old.has("fence.py"), ours("fence.py"));
        // Nobody asked for these.
        assert!(!old.dir().join("claude-usage").exists());
        let notes = old.has(NOTES);
        let time = |name| fs::metadata(old.dir().join(name)).unwrap().modified();
        let before = [NOTES, "usage.py"].map(|name| time(name).unwrap());
        assert!(old.renew().is_empty());
        assert_eq!(old.has(NOTES), notes);
        assert_eq!([NOTES, "usage.py"].map(|name| time(name).unwrap()), before);
    }

    #[test]
    fn a_script_that_a_person_changed_stays_and_is_named_once() {
        let old = Old::new();
        old.write("usage.py", "print('mine')\n");
        old.write("fence.py", ours("fence.py"));
        // In the app nobody would see it, so it is still to be told.
        assert!(old.renew_for(false).is_empty());
        let told = old.renew();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("left as it is: usage.py."), "{told:?}");
        assert_eq!(old.has("usage.py"), "print('mine')\n");
        assert!(old.renew().is_empty());
        // With the next version it is still theirs.
        let mut notes = notes(&old);
        notes.insert("usage.py".into(), [digest(b"older")].into());
        save(&old.dir().join(NOTES), &notes).unwrap();
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has("usage.py"), "print('mine')\n");
        // Without theirs, the standard one comes back.
        fs::remove_file(old.dir().join("usage.py")).unwrap();
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has("usage.py"), ours("usage.py"));
    }

    #[test]
    fn nothing_changes_while_a_tool_is_in_use() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        let busy = crate::upkeep::using_tools(&state).unwrap();
        assert!(old.renew().is_empty());
        assert_eq!(old.has("usage.py"), "print('an earlier version')\n");
        drop(busy);
        assert_eq!(old.renew().len(), 1);
    }

    /// As a shift leaves it that only ends its calls.
    fn older_shift(state: &Path) -> File {
        let folder = state.join("queue/finishing");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("1-2.json"), r#"["job"]"#).unwrap();
        lock(&folder.join("1-2.lock")).unwrap()
    }

    #[test]
    fn nothing_changes_while_an_older_shift_ends_its_calls() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        let shift = older_shift(&state);
        assert!(old.renew().is_empty());
        assert_eq!(old.has("usage.py"), "print('an earlier version')\n");
        drop(shift);
        assert!(crate::store::soon(|| Queue::new(&state)
            .finishing()
            .is_empty()));
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has("usage.py"), ours("usage.py"));
    }

    #[test]
    fn a_shift_starts_the_scripts_of_its_own_version_while_others_need_the_earlier_ones() {
        let old = Old::new();
        // A script finds the others beside itself, also in a folder with a space.
        let root = old.dir().canonicalize().unwrap();
        let state = root.join("the state");
        let own = Own::new(&root, &state).unwrap().expect("a folder");
        let word = |path: PathBuf| path.to_str().unwrap().to_owned();
        let python = |words: &[String]| [&["python3".to_owned(), "-I".into()], words].concat();
        let argv = python(&[word(root.join("usage.py")), "claude".into()]);
        let new = own.swapped(&argv).into_owned();
        assert_eq!((&new[..2], &new[3]), (&argv[..2], &argv[3]));
        assert!(Path::new(&new[2]).starts_with(state.join(FOLDERS)));
        assert_eq!(fs::read_to_string(&new[2]).unwrap(), ours("usage.py"));
        let beside = Path::new(&new[2]).with_file_name("fence.py");
        assert_eq!(fs::read_to_string(beside).unwrap(), ours("fence.py"));
        assert_eq!(old.has("usage.py"), "print('an earlier version')\n");

        // On another computer, or in another folder, the same name is another file.
        let far = [&["ssh".to_owned(), "peer".into()], &argv[..]].concat();
        let other = python(&[word(root.join("elsewhere/usage.py")), "usage.py".into()]);
        assert_eq!(
            (own.swapped(&far), own.swapped(&other)),
            ((&far).into(), (&other).into())
        );
        // Whoever changes one means the next call.
        old.write("usage.py", "print('mine')\n");
        assert_eq!(own.swapped(&argv), Cow::from(&argv));
        // Then all of them are the ones beside the pool, also for the next shift.
        assert!(Own::new(&root, &state).unwrap().is_none());
    }

    #[test]
    fn a_folder_of_scripts_is_whole_and_stays_for_as_long_as_somebody_uses_it() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        let new = || Own::new(old.dir(), &state);
        let another = state.join(FOLDERS).join("another version");
        fs::create_dir_all(&another).unwrap();
        fs::create_dir(state.join(FOLDERS).join(".tmp-half")).unwrap();
        let used = lock(&another.with_extension("lock")).unwrap();
        let first = new().unwrap().unwrap();
        let folders = || {
            let all = fs::read_dir(state.join(FOLDERS)).unwrap().flatten();
            all.filter(|f| f.path().is_dir()).count()
        };
        assert_eq!(folders(), 2, "half a folder is nobody's");
        // The power went before all of it was on the disk. One at work goes on with what it
        // has read, and the next one does without.
        fs::write(first.folder.join("grok.py"), "").unwrap();
        assert!(new().is_err());
        let folder = first.folder.clone();
        drop((first, used));
        assert!(crate::store::soon(|| new().is_ok()));
        assert_eq!(
            fs::read_to_string(folder.join("grok.py")).unwrap(),
            ours("grok.py")
        );
        assert_eq!(folders(), 1);
        // Once those beside the pool are this version's there is nothing to put aside.
        old.renew();
        assert!(new().unwrap().is_none());
    }

    #[test]
    fn a_script_edited_after_the_preview_stays_theirs() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        let told = check_after_preview(old.dir(), &state, true, || {
            old.write("usage.py", "print('mine after preview')\n");
        })
        .unwrap();
        assert_eq!(old.has("usage.py"), "print('mine after preview')\n");
        assert_eq!(old.has("fence.py"), ours("fence.py"));
        assert!(
            told.iter()
                .any(|line| line.contains("left as it is: usage.py.")),
            "{told:?}"
        );
        assert!(old.renew().is_empty());
    }

    #[test]
    fn a_newer_shift_that_begins_after_preview_keeps_its_scripts() {
        let old = Old::new();
        let state = old.dir().join(".spool");
        let before = old.has(NOTES);
        let mut shift = None;
        let told = check_after_preview(old.dir(), &state, true, || {
            for folder in ["newest", "again", "queue"] {
                fs::create_dir_all(state.join(folder)).unwrap();
            }
            let built = state.join("newest/spool-1234");
            fs::write(&built, "").unwrap();
            let built = built.canonicalize().unwrap();
            save(
                &state.join("newest/record.json"),
                &serde_json::json!({"stage":"kept","to":built}),
            )
            .unwrap();
            save(
                &state.join("again/queue.json"),
                &serde_json::json!({"program":built}),
            )
            .unwrap();
            shift = Some(lock(&state.join("queue/worker.lock")).unwrap());
        })
        .unwrap();
        assert!(shift.is_some());
        assert!(told.is_empty());
        assert_eq!(old.has("usage.py"), "print('an earlier version')\n");
        assert_eq!(old.has(NOTES), before);
        assert!(!old.dir().join("fence.py").exists());
        // A program that starts in another test can still have a copy of it.
        drop(shift);
        assert!(crate::store::soon(|| !newest::leads(&state)));
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has("usage.py"), ours("usage.py"));
    }

    #[test]
    fn an_update_that_broke_off_is_finished_by_the_next_command() {
        let old = Old::new();
        // The notes were written, and one of the two files.
        let mut both = notes(&old);
        for name in ["usage.py", "fence.py"] {
            let known = both.entry(name.into()).or_default();
            known.insert(digest(ours(name).as_bytes()));
        }
        save(&old.dir().join(NOTES), &both).unwrap();
        old.write("fence.py", ours("fence.py"));
        assert_eq!(
            old.renew(),
            ["Brought up to date beside your pool: usage.py."]
        );
        let after = notes(&old);
        assert!(after.values().all(|known| known.len() == 1), "{after:?}");
    }

    #[test]
    fn a_script_that_not_every_pool_has_comes_back_where_it_was() {
        let old = Old::new();
        old.renew();
        fs::create_dir(old.dir().join("claude-usage")).unwrap();
        old.write(CLAUDE, "// mine\n");
        assert!(old.renew()[0].contains("left as it is: claude-usage/read.mjs."));
        fs::remove_file(old.dir().join(CLAUDE)).unwrap();
        assert_eq!(
            old.renew(),
            ["Brought up to date beside your pool: claude-usage/read.mjs."]
        );
        assert_eq!(old.has(CLAUDE), ours(CLAUDE));
    }

    #[test]
    fn a_pool_from_before_there_were_sessions_gets_the_script_for_them() {
        let old = Old::new();
        let mut notes = notes(&old);
        notes.remove("hosted.py").unwrap();
        save(&old.dir().join(NOTES), &notes).unwrap();
        fs::remove_file(old.dir().join("hosted.py")).unwrap();
        old.renew();
        assert_eq!(old.has("hosted.py"), ours("hosted.py"));
    }

    #[test]
    fn a_reader_that_needs_another_package_waits_for_it() {
        let old = Old::new();
        old.renew();
        fs::create_dir(old.dir().join("claude-usage")).unwrap();
        old.write(PACKAGE.0, "{}");
        put(
            old.dir(),
            &[(CLAUDE, "// an earlier version\n")],
            notes(&old),
        )
        .unwrap();
        assert!(old.renew().is_empty());
        assert_eq!(old.has(CLAUDE), "// an earlier version\n");
        old.write(PACKAGE.0, PACKAGE.1);
        assert_eq!(old.renew().len(), 1);
        assert_eq!(old.has(CLAUDE), ours(CLAUDE));
    }

    #[test]
    fn a_copy_by_hand_is_noted_so_that_the_next_version_can_renew_it() {
        let root = tempfile::tempdir().unwrap();
        let old = Old { root };
        fs::create_dir(old.dir().join("claude-usage")).unwrap();
        old.write(CLAUDE, ours(CLAUDE));
        assert!(old.renew().is_empty());
        assert_eq!(notes(&old).keys().collect::<Vec<_>>(), [CLAUDE]);
        assert!(!old.dir().join("worker.py").exists());
        // A worker brings what it starts, and nothing else.
        old.write("worker.py", ours("worker.py"));
        assert_eq!(
            old.renew(),
            ["Brought up to date beside your pool: fence.py, devin_inventory.py."]
        );
        assert!(!old.dir().join("usage.py").exists());
    }

    #[test]
    fn a_folder_with_scripts_of_somebody_else_is_none_of_ours() {
        let root = tempfile::tempdir().unwrap();
        let old = Old { root };
        old.write("watch.py", "print('a project of its own')\n");
        assert!(old.renew().is_empty());
        assert!(!old.dir().join(NOTES).exists());
        assert!(!old.dir().join(".spool").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_leads_to_a_copy_that_is_looked_after_elsewhere() {
        let old = Old::new();
        let copy = old.dir().join("elsewhere.py");
        fs::rename(old.dir().join("usage.py"), &copy).unwrap();
        std::os::unix::fs::symlink(&copy, old.dir().join("usage.py")).unwrap();
        old.renew();
        assert!(old.dir().join("usage.py").is_symlink());
        assert_eq!(
            fs::read_to_string(copy).unwrap(),
            "print('an earlier version')\n"
        );
    }
}

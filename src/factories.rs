//! Which factories this computer has. A queue that starts to work, `spool init`
//! and the app write down where their pool is, so that whoever looks for a
//! factory finds the one at work. Each has a small file of its own, which makes
//! it safe for several to do this at once. It holds a path and the name
//! somebody gave, and nothing about jobs.
use crate::{
    activity, analytics, community, docs, fleet, overview,
    queue::{self, Queue},
    show::hides,
    spec::{Pool, digest, hash, read},
    store::{Ledger, home, run_dir, save},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    fs,
    path::{Path, PathBuf},
    thread,
};

#[derive(clap::Args)]
pub struct Options {
    /// Call the factory of this pool so. An empty name takes it back.
    #[arg(long)]
    name: Option<String>,
    /// Only what they are called and where they are. That looks into none of
    /// their folders, and macOS can hold up who does until a person answers.
    #[arg(long, conflicts_with = "name")]
    names: bool,
    /// Ask the other computers of this pool too, over SSH, which ones they have.
    #[arg(long, conflicts_with_all = ["name", "names"])]
    everywhere: bool,
}

/// What a computer is asked. `ssh` starts no login shell, so the places where Spool can be are
/// not on its path.
const ASK: &str =
    r#"PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH" spool factories --json"#;
const SILENT: &str = "It gave no answer over SSH, or has no Spool that knows `spool factories`.";
const STRANGE: &str =
    "It has factories, but this version of Spool cannot read what it says about them.";
/// So many letters of a name are shown.
const LETTERS: usize = 60;

#[derive(Serialize, Deserialize)]
pub(crate) struct Factory {
    pool: PathBuf,
    name: Option<String>,
}

/// Lists the factories, the one at work first. The one of `pool` is among them
/// and known from then on.
pub fn run(options: Options, pool: &Path) -> Result<Value> {
    let here = pool.canonicalize();
    if let Some(name) = options.name {
        let path = here.as_ref().ok().with_context(|| {
            format!(
                "no pool at {}; name an existing pool with --pool",
                pool.display()
            )
        })?;
        let name = name.trim();
        ensure!(
            fits(name),
            "use a name of at most 60 letters without control or hidden characters"
        );
        let file = record(path, &read(path)?)?;
        write(&file, path, Some(name.to_owned()).filter(|n| !n.is_empty()))?;
    } else if !options.names
        && let Ok(path) = &here
        && let Ok(pool) = read(path)
    {
        remember(path, &pool);
    }
    let all = list(here.ok().as_deref(), !options.names);
    let row = |one: &Factory| match options.names {
        true => one.names(&all),
        false => one.row(&all),
    };
    let mut rows: Vec<_> = all.iter().map(row).collect();
    if options.everywhere {
        let pool: Pool = read(pool)?;
        pool.validate()?;
        for row in &mut rows {
            row["host"] = json!(fleet::LOCAL);
        }
        rows.extend(elsewhere(&pool));
    }
    rows.sort_by_key(|row| {
        let finished = Reverse(row["finished_at"].as_u64());
        (row["state"] != "working", finished)
    });
    Ok(json!({"version":1,"factories":rows}))
}

/// What each other computer of this pool says of its own factories. One that has none or does
/// not answer gets a row as well, so that nobody takes the one for the other. What cannot be
/// read is no answer either.
fn elsewhere(pool: &Pool) -> Vec<Value> {
    let hosts = fleet::hosts(pool);
    let empty = |host: &str, state: &str| {
        json!({"host":host,"name":null,"state":state,"pool":null,"running":null,"waiting":null,
            "finished_at":null})
    };
    thread::scope(|scope| {
        let asked = hosts
            .iter()
            .map(|host| (host, scope.spawn(move || ask(host))));
        // All at once, and not the next one only when this one has answered.
        let asked: Vec<_> = asked.collect();
        let said = asked.into_iter().flat_map(|(host, said)| {
            let why = match said.join().unwrap_or(Err(SILENT)) {
                Ok(rows) if rows.is_empty() => return vec![empty(host, "none")],
                Ok(rows) => return rows,
                Err(why) => why,
            };
            let mut row = empty(host, "unknown");
            row["why"] = json!(why);
            vec![row]
        });
        said.collect()
    })
}

/// Its rows, or why there are none to show.
fn ask(host: &str) -> Result<Vec<Value>, &'static str> {
    let mut argv = transport::ssh(host);
    argv.push(ASK.into());
    let env = transport::SSH_ENV.map(String::from);
    let out = transport::invoke(&argv, &crate::storage::temp(), &[], 30_000, 1 << 20, &env);
    let out = out.ok().filter(|out| out.success).ok_or(SILENT)?;
    let said = transport::after_greeting(out.stdout);
    let said: Value = serde_json::from_slice(&said).map_err(|_| SILENT)?;
    let all = said["factories"].as_array().ok_or(SILENT)?;
    let rows: Vec<_> = all.iter().filter_map(|row| there(host, row)).collect();
    match rows.is_empty() && !all.is_empty() {
        true => Err(STRANGE),
        false => Ok(rows),
    }
}

/// A row as another computer gave it. It can have another version, so only what is known here
/// and has the right kind is taken.
fn there(host: &str, row: &Value) -> Option<Value> {
    let word = |key: &str| row[key].as_str();
    // Without a name of its own it is called by its folder, which can be longer.
    let name: String = word("name")?.chars().take(LETTERS).collect();
    let name = Some(name).filter(|name| fits(name))?;
    let state = word("state").filter(|s| ["working", "resting", "unreadable"].contains(s))?;
    let pool = word("pool").filter(|pool| pool.len() <= 4096 && !pool.contains(hides));
    let count = |key: &str| row[key].as_u64();
    Some(
        json!({"host":host,"name":name,"state":state,"pool":pool,"running":count("running"),
        "waiting":count("waiting"),"finished_at":count("finished_at")}),
    )
}

/// Writes a factory down, and which version of Spool works here. Work never
/// waits for this and never fails with it.
pub(crate) fn remember(path: &Path, pool: &Pool) {
    if let Ok(file) = record(path, pool) {
        if !read::<Factory>(&file).is_ok_and(|one| one.pool == path) {
            let _ = write(&file, path, None);
        }
        docs::seen();
    }
}

/// A factory was moved. Its name comes along, unless it has one here already.
pub(crate) fn follow(old: &Path, path: &Path, pool: &Pool) -> Result<()> {
    let (Ok(from), Ok(file)) = (record(old, pool), record(path, pool)) else {
        return Ok(());
    };
    let Ok(was) = read::<Factory>(&from) else {
        return Ok(());
    };
    let own = read::<Factory>(&file).ok().and_then(|one| one.name);
    write(&file, path, own.or(was.name))?;
    fs::remove_file(from)?;
    Ok(())
}

fn write(file: &Path, pool: &Path, name: Option<String>) -> Result<()> {
    fs::create_dir_all(file.parent().unwrap())?;
    let pool = pool.to_owned();
    save(file, &Factory { pool, name })
}

fn fits(name: &str) -> bool {
    name.chars().count() <= LETTERS && !name.contains(|c: char| c.is_control() || hides(c))
}

/// The file about this factory. Demos and practice pools come and go, so there
/// is none for them.
fn record(path: &Path, pool: &Pool) -> Result<PathBuf> {
    let dir = home()?.join("factories");
    ensure!(
        !temporary(path, &dir) && !community::practice(pool),
        "Spool does not keep a name for a practice pool or one in a temporary folder"
    );
    let id = digest(path.as_os_str().as_encoded_bytes());
    Ok(dir.join(format!("{}.json", &id[..16])))
}

/// Tests keep Spool's own folder in a temporary one as well. There these count.
fn temporary(pool: &Path, home: &Path) -> bool {
    let places = [crate::storage::temp(), "/tmp".into()];
    let within = |path: &Path| {
        places.iter().any(|dir| {
            path.starts_with(dir) || dir.canonicalize().is_ok_and(|dir| path.starts_with(dir))
        })
    };
    within(pool) && !within(home)
}

/// Every factory that is still there, and the one of `here` in any case.
pub(crate) fn known(here: Option<&Path>) -> Vec<Factory> {
    list(here, true)
}

/// The updater needs the paths even when a pool has moved. Reading its
/// status must not tidy the registry that install.py will use next.
pub(crate) fn registered() -> Vec<Factory> {
    list(None, false)
}

fn list(here: Option<&Path>, check: bool) -> Vec<Factory> {
    let files = home().and_then(|dir| Ok(fs::read_dir(dir.join("factories"))?));
    let mut all: Vec<Factory> = files
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let file = file.ok()?.path();
            if file.extension().and_then(|ext| ext.to_str()) != Some("json") {
                return None;
            }
            let bytes = fs::read(&file).ok()?;
            let value: Option<Value> = serde_json::from_slice(&bytes).ok();
            let pool = value
                .as_ref()
                .and_then(|v| v.get("pool")?.as_str())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute());
            let Some(pool) = pool else {
                if check {
                    let _ = fs::remove_file(&file);
                }
                return None;
            };
            // Moving the pool does not end its jobs. Keep their registration
            // until both locks are clear, even while the pool is off the list.
            // A disk that is away comes back, and its empty folder can stay meanwhile.
            // So only something beside the pool shows that the pool itself is gone.
            let missing = || pool.try_exists().is_ok_and(|there| !there);
            let beside = || fs::read_dir(pool.parent()?).ok()?.next();
            if check && missing() {
                let state = pool.with_file_name(".spool");
                if beside().is_some()
                    && let Ok(_held) = crate::upkeep::factory_locks(&state, true)
                    && missing()
                {
                    let _ = fs::remove_file(file);
                }
                return None;
            }
            let raw = value.as_ref().and_then(|v| v.get("name"));
            let name = raw
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty() && fits(name))
                .map(str::to_owned);
            if check && raw.is_some_and(|v| !v.is_null() && !v.is_string()) {
                let _ = write(&file, &pool, None);
            }
            Some(Factory { pool, name })
        })
        .collect();
    if let Some(pool) = here
        && !all.iter().any(|one| one.pool == pool)
    {
        let pool = pool.to_owned();
        all.push(Factory { pool, name: None });
    }
    all.sort_by(|a, b| a.pool.cmp(&b.pool));
    all
}

/// The computers that may check this project: those under `checks` in the pool of a
/// factory here that improves it. Whoever clones it from another address or has a change
/// that somebody sent keeps all of it here, because maybe nobody read that yet.
pub(crate) fn checkers(repo: &Path) -> Vec<String> {
    let origin = |at: &Path| said(at, &["config", "--get", "remote.origin.url"]);
    let Some(ours) = origin(repo).filter(|_| !sent(repo)) else {
        return vec![];
    };
    let improves = |factory: &Factory| {
        let loops = fs::read_dir(factory.state().join("improve"));
        let mut trees = loops.into_iter().flatten().flatten();
        trees.any(|one| origin(&one.path().join("tree")).as_ref() == Some(&ours))
    };
    let hosts = known(None).into_iter().filter_map(|factory| {
        let pool = read::<Pool>(&factory.pool).ok()?;
        let hosts = pool.validate().ok().map(|()| fleet::checkers(&pool))?;
        (!hosts.is_empty() && improves(&factory)).then_some(hosts)
    });
    hosts.flatten().collect()
}

/// Whether the branch at work follows a request or somebody else's copy, as `gh pr
/// checkout` leaves it. Without a branch nobody can tell.
fn sent(repo: &Path) -> bool {
    let Some(branch) = said(repo, &["symbolic-ref", "--short", "HEAD"]) else {
        return true;
    };
    let follows = |what| {
        said(
            repo,
            &["config", "--get", &format!("branch.{branch}.{what}")],
        )
    };
    follows("remote").is_some_and(|from| from != "origin" && from != ".")
        || follows("merge").is_some_and(|name| !name.starts_with("refs/heads/"))
}

fn said(repo: &Path, args: &[&str]) -> Option<String> {
    let git = transport::project_command(repo, args).ok()?;
    let out = transport::run(git, &[], 10_000, 1 << 16).ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    Some(text.trim().to_owned()).filter(|text| out.success && !text.is_empty())
}

/// What helps where there is no pool. Whoever has a factory needs no second one.
pub(crate) fn instead() -> String {
    let mut all = registered();
    all.retain(|one| one.pool.is_file());
    match &all[..] {
        [] => {
            let make = crate::help::command().unwrap_or("spool init FOLDER".into());
            format!(
                "Make a factory with `{make}`, or name yours with --pool. `spool factories` \
                 lists the ones you have"
            )
        }
        [one] => format!(
            "The pool of your factory is {}. Go to its folder, or name it with --pool. `spool \
             factories` lists the ones you have",
            one.pool.display()
        ),
        _ => "`spool factories` lists yours. Go to the folder of one, or name its pool with --pool"
            .into(),
    }
}

/// What this factory is called, and what another one does while it rests.
pub(crate) fn beside(pool: &Path) -> (String, Option<String>) {
    let all = known(Some(pool));
    let this = all.iter().find(|one| one.pool == pool);
    let this = this.expect("it is always among them");
    let other = all.iter().find(|one| one.works() && !this.works());
    let says = other.map(|one| one.row(&all)["says"].as_str().map(str::to_owned));
    (this.label(&all).0, says.flatten())
}

impl Factory {
    pub(crate) fn state(&self) -> PathBuf {
        self.pool.with_file_name(".spool")
    }

    fn works(&self) -> bool {
        let state = self.state();
        Queue::new(&state).consumer_active().unwrap_or(false)
    }

    /// Its folder, or its file if that has a name of its own.
    fn place(&self) -> PathBuf {
        if self.pool.ends_with("pool.json") {
            self.pool.with_file_name("")
        } else {
            self.pool.with_extension("")
        }
    }

    /// The end of that path.
    fn tail(&self, parts: usize) -> String {
        let place = self.place();
        let skip = place.components().count().saturating_sub(parts);
        let tail: PathBuf = place.components().skip(skip).collect();
        tail.display().to_string()
    }

    /// What to call it, and whether that is a name and not a place. Folders of
    /// one name get as much of their path as tells them apart.
    fn label(&self, all: &[Self]) -> (String, bool) {
        if let Some(name) = &self.name {
            return (name.clone(), true);
        }
        let taken = |parts: &usize| {
            let label = self.tail(*parts);
            let others = all.iter().filter(|one| one.pool != self.pool);
            let mut names = others.map(|one| one.name.clone().unwrap_or_else(|| one.tail(*parts)));
            names.any(|name| name == label || (label == "pool" && name == "My factory"))
        };
        let most = self.place().components().count();
        let label = self.tail((1..most).find(|parts| !taken(parts)).unwrap_or(most));
        match label.as_str() {
            // The app makes its first one there.
            "pool" => ("My factory".into(), true),
            _ => (label, false),
        }
    }

    /// A row of which nothing is read.
    fn names(&self, all: &[Self]) -> Value {
        json!({"name":self.label(all).0, "state":"unread", "pool":self.pool.display().to_string(),
            "running":null, "waiting":null, "finished_at":null})
    }

    fn row(&self, all: &[Self]) -> Value {
        let state = self.state();
        let jobs = || -> Result<(Value, u64)> {
            let ledger = Ledger::load(&state)?;
            let pool: Pool = read(&self.pool)?;
            let (jobs, _) = queue::activity(&state, &ledger, &hash(&pool)?, None, false)?;
            // What `spool run` does needs no shift.
            let alone = ledger.pending.keys().filter(|run| {
                let dir = run_dir(&state, run).ok().filter(|_| !run.starts_with("q-"));
                let job = |dir: PathBuf| {
                    activity::alive(&dir) && !analytics::leads(&dir, run, None).unwrap_or(false)
                };
                dir.is_some_and(job)
            });
            Ok((jobs, alone.count() as u64))
        };
        // A newer Spool can work with a pool that this one cannot read. Then
        // nobody here knows its jobs.
        let (jobs, alone) = jobs().ok().unzip();
        let alone = alone.unwrap_or(0);
        let counts = jobs.as_ref().map(|jobs| {
            let [(running, _), (queued, _), (waits, _), ..] = overview::jobs(jobs);
            (running + alone, queued + waits)
        });
        let working = self.works() || alone > 0;
        let says = match &jobs {
            _ if working => "working",
            Some(_) => "resting",
            None => "unreadable",
        };
        let (label, named) = self.label(all);
        let mut row = json!({
            "name":label, "state":says, "pool":self.pool.display().to_string(),
            "running":counts.map(|(running, _)| running), "waiting":counts.map(|(_, waiting)| waiting),
            "finished_at":jobs.map(|jobs| jobs["last_finished_at"].clone()),
        });
        if working {
            let who = if named {
                label
            } else {
                format!("The factory in {label}")
            };
            let jobs = match counts {
                None => String::new(),
                Some((0, 0)) => ": no job waits".into(),
                Some((0, 1)) => ": 1 job waits".into(),
                Some((0, n)) => format!(": {n} jobs wait"),
                Some((1, _)) => ": 1 job running".into(),
                Some((n, _)) => format!(": {n} jobs running"),
            };
            row["says"] = json!(format!("{who} is working{jobs}."));
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_lives_in_a_temporary_folder_is_no_factory_unless_all_of_spool_does() {
        let temp = std::env::temp_dir();
        let home = Path::new("/home/someone");
        let real = temp.canonicalize().unwrap();
        for dir in [&temp, &real, &PathBuf::from("/tmp")] {
            assert!(temporary(&dir.join("demo/pool.json"), home));
            assert!(!temporary(
                &dir.join("demo/pool.json"),
                &temp.join("config")
            ));
        }
        assert!(!temporary(&home.join("factory/pool.json"), home));
        assert!(!temporary(&home.join("tmp/pool.json"), &temp));
    }

    #[test]
    fn two_factories_of_one_name_are_told_apart_by_their_path() {
        let all = [
            ("/a/one/build/pool.json", None),
            ("/a/two/build/pool.json", None),
            ("/a/two/night.json", None),
            ("/a/pool/pool.json", None),
            ("/b/shift/pool.json", None),
            ("/b/other/pool.json", Some("shift")),
        ]
        .map(|(pool, name)| Factory {
            pool: pool.into(),
            name: name.map(str::to_owned),
        });
        let labels = all.each_ref().map(|one| one.label(&all));
        let place = |name: &str| {
            (
                PathBuf::from_iter(name.split('/')).display().to_string(),
                false,
            )
        };
        let name = |name: &str| (name.to_owned(), true);
        assert_eq!(
            labels,
            [
                place("one/build"),
                place("two/build"),
                place("night"),
                name("My factory"),
                place("b/shift"),
                name("shift"),
            ]
        );

        // With another folder called pool, neither is the one and only.
        let two = ["/a/pool/pool.json", "/b/pool/pool.json"].map(|pool| Factory {
            pool: pool.into(),
            name: None,
        });
        assert_eq!(two[0].label(&two), place("a/pool"));
    }
}

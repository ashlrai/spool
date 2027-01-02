//! The factories of this computer, and what this person allowed each of them.
//! The engine knows which there are. The window names one by the ID it gets
//! here, never by a path.
use super::{Bridge, reach::Barred};
use crate::{
    engine::{hex, read_limited},
    requests::Request,
    session::{Workspace, keep},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, mpsc, mpsc::Receiver},
    thread,
    time::{Duration, Instant},
};

#[path = "factories/trust.rs"]
mod trust;
use trust::Bounds;

const CHOICE: &str = "workspace.json";
/// The engine reads the jobs of every factory for its list. The window and the
/// menu bar ask more often than that needs.
const FRESH: Duration = Duration::from_secs(15);
/// One factory can be on a disk that does not answer. The others do not wait
/// for it, and go on with the last list.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Known {
    list: Mutex<List>,
    /// Held while the open factory is opened once more.
    pub turn: Mutex<()>,
}
#[derive(Default)]
struct List {
    rows: Vec<Value>,
    at: Option<Instant>,
    asked: Option<Receiver<Result<Value>>>,
}

/// Every setting of a pool by its place, such as `groups/cpu/limit`.
type Settings = BTreeMap<String, Value>;
type Changes = BTreeMap<&'static str, BTreeSet<String>>;

/// What this person allowed for one version of a pool file.
#[derive(Deserialize, Serialize)]
pub(super) struct Allowed {
    pub workspace: Workspace,
    /// What that version said, to tell later what changed. An earlier Spool did
    /// not keep it.
    settings: Option<Settings>,
    #[serde(default)]
    bounds: Option<Bounds>,
}

fn sha(text: &[u8]) -> String {
    format!("{:x}", Sha256::digest(text))
}

/// Stands for a path in the window and in the names of files.
pub(super) fn id(file: &Path) -> String {
    sha(file.as_os_str().as_encoded_bytes())[..16].into()
}

fn settings(ws: &Workspace) -> Option<Settings> {
    // A digest of each word and list is enough to compare, and one of them can
    // hold a key.
    fn add(at: &str, value: &Value, all: &mut Settings) {
        let kept = match value {
            Value::Object(parts) if !parts.is_empty() => {
                let slash = if at.is_empty() { "" } else { "/" };
                for (key, part) in parts {
                    add(&format!("{at}{slash}{key}"), part, all);
                }
                return;
            }
            Value::String(_) | Value::Array(_) => json!(sha(value.to_string().as_bytes())),
            _ => value.clone(),
        };
        all.insert(at.into(), kept);
    }
    let pool = serde_json::from_slice(&ws.contents().ok()?).ok()?;
    let mut all = Settings::new();
    add("", &pool, &mut all);
    Some(all)
}

impl Allowed {
    /// What is different now, in groups that the window has words for. None if
    /// nobody kept what the old version said.
    fn changes(&self, ws: &Workspace) -> Option<Changes> {
        let (old, new) = (self.settings.as_ref()?, &settings(ws)?);
        let on = |all: &Settings, id: &str| {
            all.contains_key(&format!("resources/{id}/command"))
                && all.get(&format!("resources/{id}/disabled")) != Some(&json!(true))
        };
        let number = |all: &Settings, at: &str| all.get(at).and_then(Value::as_u64);
        let mut changes = Changes::new();
        for at in old.keys().chain(new.keys()) {
            if old.get(at) == new.get(at) {
                continue;
            }
            let parts: Vec<_> = at.split('/').collect();
            let numbers = number(old, at).zip(number(new, at));
            let lower = || numbers.is_some_and(|(old, new)| new < old);
            let (kind, name) = match parts[..] {
                ["resources", id, ..] if on(old, id) != on(new, id) => {
                    (if on(new, id) { "added" } else { "removed" }, id)
                }
                ["resources", _, "context_bytes"] if lower() => continue,
                [part, id, "command" | "env" | "host" | "target" | "apps", ..]
                    if part != "resources" || on(new, id) =>
                {
                    ("commands", id)
                }
                ["groups" | "windows", id, "limit" | "slots"] => match numbers {
                    Some(_) if lower() => continue,
                    Some(_) => ("higher", id),
                    None => ("other", parts[0]),
                },
                _ => ("other", parts[0]),
            };
            changes.entry(kind).or_default().insert(name.into());
        }
        Some(changes)
    }
}

impl Bridge {
    /// Where a shift looks, too, which version of the pool it may use.
    pub(super) fn access(&self, file: &Path) -> PathBuf {
        self.data.join("access").join(id(file) + ".json")
    }

    pub(super) fn allowed(&self, file: &Path) -> Option<Allowed> {
        serde_json::from_slice(&read_limited(&self.access(file)).ok()?).ok()
    }

    /// The version of a pool file that this person allowed last.
    pub(super) fn allowed_version(&self, file: &Path) -> Option<String> {
        Some(self.allowed(file)?.workspace.token)
    }

    /// Whether a new version of its file waits for this person's yes.
    pub(super) fn waits(&self, ws: &Workspace) -> bool {
        !ws.access.trusted && self.allowed_version(&ws.file).is_some()
    }

    /// The open factory, with the new version of its file if that changed. The page looks
    /// for one too, but only while somebody sees it.
    pub fn present(&self) -> Result<Option<Workspace>> {
        self.selected().or_else(|_| {
            self.handle("", Request::Bootstrap {})?;
            self.selected()
        })
    }

    /// The open factory with what its file says now, if that has a mistake and so did not
    /// open. It waits for the person like any new version. One that they never allowed is
    /// only there to look at.
    pub(super) fn unread(&self) -> Option<Workspace> {
        let open = self.current().ok()?.pool.clone()?;
        let now = Workspace::open(&open.file).ok()?;
        (now.token != open.token && self.waits(&now)).then_some(now)
    }

    /// What names the open factory in a request, also while its file has a mistake.
    #[allow(dead_code)] // The desktop_test harness has no menu.
    pub fn opened(&self) -> Result<String> {
        let now = self.present();
        let open = self.current()?.pool.as_ref().map(|ws| ws.token.clone());
        open.map_or_else(|| now.and_then(|_| bail!("Open a factory first")), Ok)
    }

    /// The open factory, if anything goes on in it while nobody looks. One that nobody
    /// has ever allowed is only there to look at.
    pub fn watched(&self) -> Option<Workspace> {
        let open = self.present().unwrap_or_else(|_| self.unread());
        open.filter(|ws| ws.access.trusted || self.waits(ws))
    }

    fn allow_version(&self, workspace: &Workspace, settings: Option<Settings>) -> Result<()> {
        let workspace = workspace.clone();
        let name = id(&workspace.file) + ".json";
        let allowed = Allowed {
            bounds: Bounds::read(&workspace),
            workspace,
            settings,
        };
        keep(&self.data.join("access"), &name, &allowed)
    }

    /// Keep what this person said about a factory. It holds for exactly this
    /// version of its file, so one that they only look at leaves alone what they
    /// allowed for another. `taken` says that they took away what it had.
    pub(super) fn record(&self, ws: &Workspace, taken: bool) -> Result<()> {
        let prior = self.allowed_version(&ws.file);
        let taken = taken || !ws.access.trusted && prior.as_ref() == Some(&ws.token);
        // First what has the last word, in case Spool ends in between.
        if !ws.found
            && let Err(error) = keep(&self.data, CHOICE, ws)
        {
            // Whoever takes access away on a full disk loses only which factory it was.
            ensure!(taken, error);
            let choice = self.data.join(CHOICE);
            if choice.exists() {
                fs::remove_file(choice)?;
            }
        }
        if ws.access.trusted {
            // A phone may do with this version what it could with the one before.
            if let Some(prior) = prior.filter(|prior| *prior != ws.token) {
                self.phone_follow(&prior, &ws.token);
            }
            self.allow_version(ws, settings(ws))?;
        } else if taken && prior.is_some() {
            fs::remove_file(self.access(&ws.file))?;
        }
        Ok(())
    }

    /// Open a pool with the access that this person gave this version of it, or
    /// one that could do at least as much.
    pub(super) fn open(&self, path: &Path) -> Result<Workspace> {
        self.reach(path)?;
        let mut ws = Workspace::open(path)?;
        if let Some(prior) = self.allowed(&ws.file) {
            if prior.workspace.token == ws.token {
                ws.inherit(prior.workspace)?;
            } else if let Some((old, next)) = prior.bounds.as_ref().zip(Bounds::read(&ws)) {
                let unchanged_access = old.permits(&next, false)
                    || old.permits(&next, true)
                        && self
                            .engine
                            .json(Some(&ws.file), &["pool", "--trust-policy"], None)
                            .is_ok_and(|reply| reply["auto_trust_safe_updates"] == true);
                if unchanged_access {
                    ws.inherit(prior.workspace)?;
                }
            }
        }
        Ok(ws)
    }

    /// Give a changed pool the access that the version before it had.
    pub(super) fn allow(&self, mut ws: Workspace) -> Result<Value> {
        let prior = self.allowed(&ws.file).context("Review this pool first")?;
        ws.found = false;
        ws.inherit(prior.workspace)?;
        self.select(ws)
    }

    /// The last choice of this person, with the access that they gave it.
    fn choice(&self) -> Result<Option<Workspace>> {
        let saved = self.data.join(CHOICE);
        if !saved.try_exists()? {
            return Ok(None);
        }
        let prior: Workspace = serde_json::from_slice(&read_limited(&saved)?)?;
        // An earlier Spool kept the access of one factory only, and in here.
        if prior.access.trusted && self.allowed(&prior.file).is_none() {
            self.allow_version(&prior, None)?;
        }
        let mut ws = self.open(&prior.file)?;
        // It has the last word on the version that it names.
        if ws.token == prior.token {
            ws.inherit(prior)?;
        }
        Ok(Some(ws))
    }

    /// Open a factory that nobody named: the one that is open, or the last
    /// choice. Without one, or if its file is gone, that is the one at work, and
    /// while all rest the one that was last. One that this Spool cannot read
    /// has no number of jobs, and there would be nothing to see.
    pub(super) fn restore(&self) -> Result<Value> {
        let (open, held) = {
            let state = self.current()?;
            (state.pool.clone(), state.held)
        };
        if let Some(ws) = open {
            if ws.validate(&ws.token).is_ok() {
                if !ws.access.trusted
                    && self
                        .allowed_version(&ws.file)
                        .is_some_and(|token| held || token != ws.token)
                {
                    let next = self.open(&ws.file)?;
                    if next.token == ws.token && next.access.trusted {
                        let shown = self.show(Workspace {
                            found: ws.found,
                            ..next
                        });
                        if shown.is_ok() || !held {
                            return shown;
                        }
                    }
                }
                return Ok(self.view(&ws));
            }
            // Its file changed. The factory stays open for all to see, and what
            // it may do now is another question.
            let found = ws.found;
            return self.show(Workspace {
                found,
                ..self.open(&ws.file)?
            });
        }
        let nothing = match self.choice() {
            Ok(Some(ws)) => {
                let file = ws.file.clone();
                return self.show(ws).or_else(|why| self.hold(&file).ok_or(why));
            }
            // It is there, and a person can let Spool in.
            Err(error) if error.is::<Barred>() => return Err(error),
            other => other.map(|_| Value::Null),
        };
        let rows = self.factories()?;
        let named = || rows.iter().find(|row| row["state"] == "unread");
        let Some(row) = rows
            .iter()
            .find(|row| row["running"].is_u64())
            .or_else(named)
        else {
            return nothing;
        };
        self.show(Workspace {
            found: true,
            ..self.open(pool(row))?
        })
    }

    /// Open the last choice although its file has a mistake, as if that had come while it
    /// was open: whoever allowed it before can stop what runs in it, and nothing else.
    fn hold(&self, file: &Path) -> Option<Value> {
        let ws = Workspace::open(file).ok()?;
        self.allowed(&ws.file)?;
        let mut state = self.current().ok()?;
        (state.pool, state.held) = (Some(ws.clone()), true);
        drop(state);
        self.look_again();
        Some(self.view(&ws))
    }

    /// What the window gets to know of the open factory: also its name, and what
    /// changed since this person allowed it.
    pub(super) fn view(&self, ws: &Workspace) -> Value {
        let mut view = json!(ws);
        let rows = self.factories().unwrap_or_default();
        if let Some(row) = rows.iter().find(|row| row["open"] == true) {
            view["name"] = row["name"].clone();
        }
        if !ws.access.trusted
            && let Some(prior) = self.allowed(&ws.file)
        {
            view["changed"] = json!(prior.changes(ws).unwrap_or_default());
        }
        view
    }

    /// Every factory with its ID, the one at work first.
    pub(super) fn factories(&self) -> Result<Vec<Value>> {
        let open = self.current()?.pool.as_ref().map(|ws| ws.file.clone());
        let mut list = self.known.list.lock().unwrap();
        if list.at.is_none_or(|at| at.elapsed() >= FRESH) {
            // The engine writes down the one it is asked with, so what was
            // open once stays in the list.
            let pool = open.as_ref().unwrap_or(&self.default_pool);
            let ask = |args: &'static [&str]| {
                let (engine, pool) = (self.engine.clone(), pool.clone());
                let (send, answer) = mpsc::channel();
                thread::spawn(move || send.send(engine.json(Some(&pool), args, None)));
                answer
            };
            let told = |said: Value| {
                let rows = said["factories"].as_array().cloned();
                rows.context("Missing factories")
            };
            let asked = list.asked.take();
            let asked = asked.unwrap_or_else(|| ask(&["factories"]));
            if let Ok(said) = asked.recv_timeout(PATIENCE) {
                list.rows = told(said?)?;
            } else {
                list.asked = Some(asked);
                // Their names come without a look into their folders, so a
                // person can still go to another one.
                if list.rows.is_empty()
                    && let Ok(said) = ask(&["factories", "--names"]).recv_timeout(PATIENCE)
                {
                    list.rows = told(said?)?;
                }
            }
            list.at = Some(Instant::now());
        }
        let mut rows = list.rows.clone();
        for row in &mut rows {
            let file = pool(row).to_owned();
            row["id"] = json!(id(&file));
            row["open"] = json!(open.as_ref() == Some(&file));
        }
        Ok(rows)
    }
    pub(super) fn look_again(&self) {
        let mut list = self.known.list.lock().unwrap();
        (list.at, list.asked) = (None, None);
    }

    /// Another factory at work, unless this person dismissed it before.
    pub(super) fn elsewhere(&self) -> Value {
        let dismissed = self.data.join("dismissed");
        let rows = self.factories().unwrap_or_default();
        let mut works = rows.into_iter().filter(|row| row["state"] == "working");
        let other = works.find(|row| {
            let id = row["id"].as_str().unwrap();
            row["open"] != true && !dismissed.join(id).exists()
        });
        other.unwrap_or_default()
    }

    pub(super) fn factory(&self, request: Request) -> Result<Value> {
        let find = |id: &str| -> Result<PathBuf> {
            // One that a person chose by its file may not be in the list.
            if let Some((pool, _)) = self.asked.lock().unwrap().get(id) {
                return Ok(pool.clone());
            }
            let rows = self.factories()?;
            let row = rows.iter().find(|row| row["id"] == id);
            Ok(pool(row.context("This factory is gone")?).to_owned())
        };
        match request {
            Request::OpenFactory { id } => {
                let opened = self.open(&find(&id)?);
                return self.or_barred(opened.and_then(|ws| self.show(ws)));
            }
            Request::NameFactory { id, name } => {
                let name = format!("--name={name}");
                self.engine
                    .json(Some(&find(&id)?), &["factories", &name], None)?;
            }
            Request::DismissFactory { id } => {
                ensure!(hex(&id, 16), "Choose a factory from the list");
                let dismissed = self.data.join("dismissed");
                fs::create_dir_all(&dismissed)?;
                fs::write(dismissed.join(id), "")?;
            }
            _ => {}
        }
        // A person may look for the one that they just made.
        self.look_again();
        Ok(json!(self.factories()?))
    }
}

fn pool(row: &Value) -> &Path {
    Path::new(row["pool"].as_str().unwrap_or_default())
}

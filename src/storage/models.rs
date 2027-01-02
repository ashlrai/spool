//! The local models of a computer, whatever program keeps them: what each takes on the
//! disk and in memory, when it last worked, and whether the pool uses it. Spool never
//! removes one, it only says how its keeper does.
use super::*;
use crate::spec::Resource;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Model {
    name: String,
    /// The program in whose folder it lies.
    keeper: String,
    pub(crate) bytes: u64,
    /// What it held in memory when it was last seen there.
    pub(crate) memory_bytes: Option<u64>,
    /// The names under which a server has it. Without a server, any that reads the folder.
    ids: Vec<(Option<String>, String)>,
    used_at: Option<u64>,
    /// Where it lies, if that is not where its keeper usually looks.
    folder: Option<String>,
    /// Not a model but what a server remembers of earlier prompts.
    prompts: bool,
}

/// More than these are only counted.
const MOST: usize = 512;

impl Model {
    /// A terminal shows what a peer tells, so no control codes may be in it.
    fn clean(&self) -> bool {
        let clean = |text: &str| text.len() <= 1024 && !text.contains(char::is_control);
        let ids = self.ids.iter().flat_map(|(at, id)| at.iter().chain([id]));
        let texts = [&self.name, &self.keeper].into_iter().chain(&self.folder);
        texts.chain(ids).map(String::as_str).all(clean)
            && self.bytes.max(self.memory_bytes.unwrap_or(0)) < 1 << 60
    }

    /// Whether this is the model that a worker of the pool asks for. A server of LM Studio
    /// shortens names, so there a common beginning is enough.
    fn serves(&self, worker: &Resource) -> bool {
        let Some(asked) = worker.argument(|a| a == "--model") else {
            return false;
        };
        let last = |name: &str| {
            let name = name.rsplit('/').next().unwrap_or_default();
            name.split('@').next().unwrap_or_default().to_lowercase()
        };
        self.ids.iter().any(|(server, id)| {
            let ollama = server.as_deref() == Some("Ollama");
            match worker.tool() {
                Some("ollama") => ollama && [asked, &format!("{asked}:latest")].contains(&&**id),
                Some("local") if server.as_deref() == Some("LM Studio") => {
                    last(id).starts_with(&last(asked))
                }
                Some("local") => !ollama && id == asked,
                _ => false,
            }
        })
    }

    /// How its keeper removes it.
    fn removal(&self) -> String {
        let name = &self.name;
        match (&*self.keeper, &self.folder) {
            _ if self.prompts => "delete the SSD cache in the dashboard of oMLX".into(),
            ("Ollama", folder) => {
                // The weights stay until their last name is gone.
                let names: Vec<_> = self.ids.iter().map(|(_, id)| id.as_str()).collect();
                let on = folder
                    .as_ref()
                    .map(|folder| format!(", on a server whose OLLAMA_MODELS is {folder}"));
                format!("ollama rm {}{}", names.join(" "), on.unwrap_or_default())
            }
            ("Hugging Face", _) => format!("hf cache rm model/{name}"),
            ("LM Studio", _) => "in LM Studio, under My Models".into(),
            _ => format!("in the dashboard of {}", self.keeper),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Shelf {
    version: u8,
    observed_at: u64,
    models: Vec<Model>,
}

impl Snapshot for Shelf {
    const NAME: &'static str = "models";
    fn place(state: &Path, _: &str, host: &str) -> std::path::PathBuf {
        crate::fleet::of_computer(state, Self::NAME, host)
    }
    fn observed_at(&self) -> u64 {
        self.observed_at
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.models.len() <= MOST && self.models.iter().all(Model::clean),
            "invalid list of models"
        );
        Ok(())
    }
}

/// The ports and folders of the pool's own Ollama workers there, for the script.
pub(super) fn places(pool: &Pool, host: &str) -> BTreeSet<(u16, String)> {
    let ours = |r: &&Resource| r.computer() == Some(host) && r.tool() == Some("ollama");
    let place = |r: &Resource| {
        let port = r.argument(|a| a == "--port")?.parse().ok()?;
        let folder = r.argument(|a| a == "--models").unwrap_or_default();
        Some((port, folder.to_owned()))
    };
    pool.resources
        .values()
        .filter(ours)
        .filter_map(place)
        .collect()
}

/// Keep what this look saw, and count what there is no room for. How much memory a model
/// takes shows only while it runs, so what an earlier look saw of that stays.
pub(super) fn remember(
    pool: &Pool,
    state: &Path,
    host: &str,
    observed_at: u64,
    mut models: Vec<Model>,
) -> (Vec<Model>, usize) {
    let all = models.len();
    models.retain(Model::clean);
    if models.len() > MOST {
        models.sort_by_key(|model| std::cmp::Reverse(model.bytes));
        models.truncate(MOST);
    }
    let more = all - models.len();
    let old = Shelf::cached(state, pool, host).ok().flatten();
    for model in &mut models {
        let same = |m: &&Model| m.name == model.name && m.keeper == model.keeper;
        let before = old.as_ref().and_then(|old| old.models.iter().find(same));
        model.memory_bytes = model.memory_bytes.or(before.and_then(|m| m.memory_bytes));
        // A time after this look is from a clock that was ahead, so it tells nothing.
        let used = [model.used_at, before.and_then(|m| m.used_at)];
        let come = used.into_iter().flatten().filter(|at| *at <= observed_at);
        model.used_at = come.max();
    }
    let shelf = Shelf {
        version: 1,
        observed_at,
        models,
    };
    let _ = shelf.store(state, pool, host);
    (shelf.models, more)
}

/// The models of each computer, as the last look at it saw them. Each list is read once,
/// however many workers ask for it.
pub(crate) struct Shelves<'a> {
    pool: &'a Pool,
    state: &'a Path,
    read: BTreeMap<&'a str, Vec<Model>>,
}

impl<'a> Shelves<'a> {
    pub(crate) fn new(pool: &'a Pool, state: &'a Path) -> Self {
        Self {
            pool,
            state,
            read: BTreeMap::new(),
        }
    }

    /// The model behind a worker.
    pub(crate) fn behind(&mut self, worker: &str) -> Option<&Model> {
        let worker = self.pool.resources.get(worker)?;
        let host = worker.computer()?;
        let models = self.read.entry(host).or_insert_with(|| {
            let shelf = Shelf::open(&Shelf::place(self.state, "", host));
            shelf.ok().flatten().map_or(vec![], |shelf| shelf.models)
        });
        models.iter().find(|model| model.serves(worker))
    }
}

/// The models of one computer with the workers that use each, for a program and in words.
pub(super) fn told(pool: &Pool, host: &str, look: &Look) -> (Value, String) {
    let models = &look.models;
    let here: Vec<_> = pool
        .resources
        .iter()
        .filter(|(_, r)| r.computer() == Some(host) && matches!(r.tool(), Some("local" | "ollama")))
        .collect();
    // What oMLX remembers of prompts is of use to every worker that it serves.
    let through = |m: &&Model| m.ids.iter().any(|(at, _)| at.as_deref() == Some("oMLX"));
    let mut rows: Vec<_> = models
        .iter()
        .map(|model| {
            let serves = |r: &Resource| {
                let mut all = models.iter().filter(through);
                model.serves(r) || model.prompts && all.any(|m| m.serves(r))
            };
            let users = here.iter().filter(|(_, r)| serves(r));
            (model, users.map(|(id, _)| id.as_str()).collect::<Vec<_>>())
        })
        .collect();
    rows.sort_by_key(|(m, users)| (users.is_empty(), m.prompts, std::cmp::Reverse(m.bytes)));
    // A name that no list has, such as one given to a server when it started. The model
    // behind it may be one that looks unused.
    let lost = here.iter().filter_map(|(id, r)| {
        let name = r.argument(|a| a == "--model")?;
        (!models.iter().any(|m| m.serves(r))).then(|| format!("{name} of {id}"))
    });
    let lost: Vec<_> = lost.collect();
    let list = rows.iter().map(|(model, users)| {
        let mut row = json!(model);
        row["used_by"] = json!(users);
        row["removal"] = json!(model.removal());
        row
    });
    (list.collect(), words(&rows, look.more_models, &lost))
}

fn words(rows: &[(&Model, Vec<&str>)], more: usize, lost: &[String]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let wide = rows.iter().map(|(m, _)| m.name.chars().count());
    let wide = wide.max().unwrap_or(0).max(20);
    let mut text = format!(
        "\n\n  {:<wide$}{:>10}{:>11}  last worked",
        "Local models", "on disk", "in memory"
    );
    for (model, _) in rows {
        let (mut memory, mut worked) = (String::new(), String::new());
        if !model.prompts {
            memory = model.memory_bytes.map_or("not seen".into(), size);
            worked = match model.used_at.map(|used| now().saturating_sub(used)) {
                Some(0..600) => "just now".into(),
                Some(past) => format!("{} ago", countdown(past)),
                None => "not known".into(),
            };
        }
        let names = model.ids.iter().filter(|(_, id)| *id != model.name);
        let names: String = names
            .map(|(at, id)| format!(", {id} in {}", at.as_deref().unwrap_or("others")))
            .collect();
        text += &format!(
            "\n  {:<wide$}{:>10}{memory:>11}  {worked:<13}{}{names}",
            model.name,
            size(model.bytes),
            model.keeper
        );
    }
    if more > 0 {
        text += &format!("\n  and {more} more");
    }
    let used = rows
        .iter()
        .filter(|(m, users)| !m.prompts && !users.is_empty());
    let used = match used.count() {
        0 => "none of them".into(),
        1 => "one of them".into(),
        n => format!("{n} of them"),
    };
    text += &format!("\n\n  The pool uses {used}.");
    if !lost.is_empty() {
        text += &format!(
            " It also asks for {}, which may be one of the others under another name.",
            lost.join(", ")
        );
    }
    let others: Vec<_> = rows.iter().filter(|(_, users)| users.is_empty()).collect();
    if !others.is_empty() {
        let all = others.iter().map(|(m, _)| m.bytes).sum();
        text += &format!(
            " The others take {}. Spool removes no model. To remove one yourself:",
            size(all)
        );
        for (model, _) in others {
            text += &format!("\n    {}: {}", model.name, model.removal());
        }
    }
    text
}

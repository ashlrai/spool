//! One writer lease between the laptop and the standby. A stale epoch cannot
//! dispatch, and the same job is not started twice in one epoch.
//!
//! The lease that two computers share is in the cloud (`cloudflare/`) or on the standby itself
//! (`kept`), where the laptop reaches it over SSH (`over_ssh`). Both answer the same questions.
pub(crate) mod kept;
pub(crate) mod over_ssh;

use crate::store::{now, save, wait};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// Who is quiet for this long is gone, and the other computer may take over.
pub(crate) const OFFLINE: u64 = 25;

/// Tests cannot wait that long, so there every clock of the lease is quicker by this.
pub(crate) fn pace() -> u32 {
    let test = std::env::var("SPOOL_TEST_TURNS").ok();
    let test = test.filter(|_| cfg!(debug_assertions));
    test.and_then(|times| times.parse().ok()).unwrap_or(1)
}

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    action: Action,
    /// Clock for a test. Without it the lease uses the real time.
    #[arg(long, global = true)]
    at: Option<u64>,
}

/// Each one is also what the lease is asked that two computers share.
#[derive(clap::Subcommand, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Action {
    /// Record that this host is still here.
    Beat {
        #[arg(long)]
        host: String,
        /// Whether somebody wants it to work, which only `spool service` knows.
        #[arg(skip)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        works: Option<bool>,
    },
    /// Take the lease when its holder has been quiet long enough.
    Claim {
        #[arg(long)]
        host: String,
    },
    /// Start one job, only while this host holds the named epoch.
    Dispatch {
        #[arg(long)]
        host: String,
        #[arg(long)]
        epoch: u64,
        #[arg(long)]
        job: String,
    },
    /// Record that the standby confirmed a checkpoint.
    Checkpoint,
    /// Give the lease back to the laptop after a confirmed checkpoint.
    Handback {
        #[arg(long)]
        host: String,
    },
    /// Show who holds the lease.
    Status,
    /// Answers the laptop that shares its queue under this name, which starts it over SSH.
    #[command(hide = true)]
    #[serde(skip)]
    Serve { name: String },
}

/// The fields without a default were there first.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Book {
    epoch: u64,
    holder: String,
    last_beat: u64,
    checkpoint: bool,
    started: BTreeSet<String>,
    /// When the one without the lease last spoke.
    #[serde(default)]
    other: u64,
    /// Whether the holder is meant to work, and the same of the other one.
    #[serde(default = "yes")]
    works: bool,
    #[serde(default = "yes")]
    other_works: bool,
}

fn yes() -> bool {
    true
}

impl Book {
    fn path(state: &Path) -> PathBuf {
        state.join("lease.json")
    }
    fn load(state: &Path) -> Result<Self> {
        let path = Self::path(state);
        if !path.exists() {
            return Ok(Self::new(1));
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            holder: HOSTS[0].into(),
            last_beat: 0,
            checkpoint: false,
            started: BTreeSet::new(),
            other: 0,
            works: true,
            other_works: true,
        }
    }
    fn save(&self, state: &Path) -> Result<()> {
        save(&Self::path(state), self)
    }
    fn quiet(&self, at: u64) -> u64 {
        at.saturating_sub(self.last_beat)
    }
    fn view(&self) -> Value {
        json!({
            "epoch": self.epoch,
            "holder": self.holder,
            "last_beat": self.last_beat,
            "checkpoint": self.checkpoint,
            "started": self.started,
            "other": self.other,
            "works": self.works,
            "other_works": self.other_works,
        })
    }
}

/// The computer that comes first, and the one that goes on while that one is away.
pub(crate) const HOSTS: [&str; 2] = ["laptop", "standby"];

fn host_ok(host: &str) -> Result<()> {
    ensure!(HOSTS.contains(&host), "host is laptop or standby");
    Ok(())
}

impl Options {
    /// The name of the lease that this answers for. It needs no factory in the folder it is in.
    pub fn serves(&self) -> Option<&str> {
        match &self.action {
            Action::Serve { name } => Some(name),
            _ => None,
        }
    }
}

pub fn run(state: &Path, options: Options) -> Result<Value> {
    // Two computers share the lease, so it alone decides. What this computer
    // remembers is not asked, and not changed. It goes by its own clock.
    let mut asked = json!(options.action);
    if let Some(at) = options.at {
        asked["at"] = json!(at);
    }
    if let Some(book) = crate::cloud::post_lease(state, asked)? {
        return Ok(book);
    }
    let at = options.at.unwrap_or_else(now);
    if matches!(options.action, Action::Status) {
        return Ok(Book::load(state)?.view());
    }
    // Reading, deciding and writing are one step. Otherwise two who ask at the same moment
    // both hear yes, and the second forgets what the first wrote down.
    fs::create_dir_all(state)?;
    let _alone = wait(&state.join("lease.lock"))?;
    let mut book = Book::load(state)?;
    if book.apply(options.action, at)? {
        book.save(state)?;
    }
    Ok(book.view())
}

impl Book {
    /// The same rules as in `cloudflare/lease.mjs`. Says whether something is new.
    fn apply(&mut self, action: Action, at: u64) -> Result<bool> {
        // Somebody can set the clock back. A word from later would keep the other one out until
        // the clock is there again, so it counts as one from now.
        self.last_beat = self.last_beat.min(at);
        self.other = self.other.min(at);
        match action {
            Action::Status | Action::Serve { .. } => return Ok(false),
            Action::Beat { host, works } => {
                host_ok(&host)?;
                // A beat from the holder keeps the lease. The other host only says it is here.
                if self.holder != host && self.last_beat != 0 {
                    let Some(works) = works else {
                        return Ok(false);
                    };
                    self.other = at;
                    self.other_works = works;
                    return Ok(true);
                }
                self.holder = host;
                self.last_beat = at;
                self.works = works.unwrap_or(true);
            }
            Action::Claim { host } => {
                host_ok(&host)?;
                if self.holder != host {
                    ensure!(self.quiet(at) >= OFFLINE, "the holder is not offline");
                    ensure!(
                        host == HOSTS[0] || self.works,
                        "somebody stopped the work on the laptop"
                    );
                    self.epoch += 1;
                    self.holder = host;
                    self.started.clear();
                    self.other = 0;
                    (self.works, self.other_works) = (true, true);
                }
                // Whoever takes it or has it works from now on, so its last word is out of date.
                self.checkpoint = false;
                self.last_beat = at;
            }
            Action::Dispatch { host, epoch, job } => {
                host_ok(&host)?;
                ensure!(!job.is_empty() && job.len() <= 80, "job id");
                if epoch != self.epoch {
                    bail!("stale epoch cannot dispatch");
                }
                ensure!(self.holder == host, "this host does not hold the lease");
                ensure!(
                    self.started.insert(job),
                    "the same job is not started twice for one epoch"
                );
            }
            Action::Checkpoint => {
                ensure!(
                    self.holder == "standby",
                    "only the standby confirms a checkpoint"
                );
                if self.checkpoint {
                    return Ok(false);
                }
                self.checkpoint = true;
            }
            Action::Handback { host } => {
                host_ok(&host)?;
                ensure!(host == "laptop", "only the laptop takes the lease back");
                ensure!(self.checkpoint, "handback waits for a confirmed checkpoint");
                self.epoch += 1;
                self.holder = "laptop".into();
                self.checkpoint = false;
                self.started.clear();
                (self.last_beat, self.other) = (at, at);
                (self.works, self.other_works) = (true, true);
            }
        }
        Ok(true)
    }
}

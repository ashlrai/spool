//! One writer lease between the laptop and the standby. A stale epoch cannot
//! dispatch, and the same job is not started twice in one epoch.
use crate::store::{now, save, wait};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const BLIP: u64 = 15;
const OFFLINE: u64 = 25;

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    action: Action,
    /// Clock for a test. Without it the lease uses the real time.
    #[arg(long, global = true)]
    at: Option<u64>,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Record that this host is still here.
    Beat {
        #[arg(long)]
        host: String,
    },
    /// Let the standby take the lease when the holder has been quiet long enough.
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
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Book {
    epoch: u64,
    holder: String,
    last_beat: u64,
    checkpoint: bool,
    started: BTreeSet<String>,
}

impl Book {
    fn path(state: &Path) -> PathBuf {
        state.join("lease.json")
    }
    fn load(state: &Path) -> Result<Self> {
        let path = Self::path(state);
        if !path.exists() {
            return Ok(Self {
                epoch: 1,
                holder: "laptop".into(),
                ..Self::default()
            });
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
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
        })
    }
}

fn host_ok(host: &str) -> Result<()> {
    ensure!(
        host == "laptop" || host == "standby",
        "host is laptop or standby"
    );
    Ok(())
}

pub fn run(state: &Path, options: Options) -> Result<Value> {
    let at = options.at.unwrap_or_else(now);
    if matches!(options.action, Action::Status) {
        return Ok(Book::load(state)?.view());
    }
    // Reading, deciding and writing are one step. Otherwise two who ask at the same moment
    // both hear yes, and the second forgets what the first wrote down.
    fs::create_dir_all(state)?;
    let _alone = wait(&state.join("lease.lock"))?;
    let mut book = Book::load(state)?;
    let cloud_action = match &options.action {
        Action::Status => json!({"op": "status"}),
        Action::Beat { host } => json!({"op": "beat", "host": host, "at": at}),
        Action::Claim { host } => json!({"op": "claim", "host": host, "at": at}),
        Action::Dispatch { host, epoch, job } => {
            json!({"op": "dispatch", "host": host, "epoch": epoch, "job": job, "at": at})
        }
        Action::Checkpoint => json!({"op": "checkpoint", "at": at}),
        Action::Handback { host } => json!({"op": "handback", "host": host, "at": at}),
    };
    match options.action {
        Action::Status => {}
        Action::Beat { host } => {
            host_ok(&host)?;
            // A beat from the holder keeps the lease. The other host only says it is here.
            if book.holder == host || book.last_beat == 0 {
                book.holder = host;
                book.last_beat = at;
            }
        }
        Action::Claim { host } => {
            host_ok(&host)?;
            ensure!(host == "standby", "only the standby claims a quiet lease");
            let quiet = book.quiet(at);
            ensure!(quiet >= OFFLINE, "the holder is not offline");
            ensure!(quiet >= BLIP, "a blip does not move the lease");
            if book.holder != "standby" {
                book.epoch += 1;
                book.holder = "standby".into();
                book.checkpoint = false;
                book.started.clear();
            }
            book.last_beat = at;
        }
        Action::Dispatch { host, epoch, job } => {
            host_ok(&host)?;
            ensure!(!job.is_empty() && job.len() <= 80, "job id");
            if epoch != book.epoch {
                bail!("stale epoch cannot dispatch");
            }
            ensure!(book.holder == host, "this host does not hold the lease");
            ensure!(
                book.started.insert(job),
                "the same job is not started twice for one epoch"
            );
        }
        Action::Checkpoint => {
            ensure!(
                book.holder == "standby",
                "only the standby confirms a checkpoint"
            );
            book.checkpoint = true;
        }
        Action::Handback { host } => {
            host_ok(&host)?;
            ensure!(host == "laptop", "only the laptop takes the lease back");
            ensure!(book.checkpoint, "handback waits for a confirmed checkpoint");
            book.epoch += 1;
            book.holder = "laptop".into();
            book.checkpoint = false;
            book.started.clear();
            book.last_beat = at;
        }
    }
    book.save(state)?;
    if let Some(cloud) = crate::cloud::post_lease(cloud_action)? {
        return Ok(cloud);
    }
    Ok(book.view())
}

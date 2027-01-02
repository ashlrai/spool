//! One explicit, revocable, source-only handoff. Edit payloads stay in the
//! private team transaction, while shared source is reread only as long as
//! its recorded digests still match. Only lifecycle metadata reaches the bus.
//! An ordinary mailbox message can neither submit nor verify a change.
mod lifecycle;
mod review;
use super::{LEADER, OPERATOR, Team, edit, get, key, now, state};
use crate::{
    queue::Snapshot,
    spec::{self, Map, Mission, Pool, digest, hash, unique_map},
    store::lock,
};
use anyhow::{Context, Result, ensure};
pub(super) use lifecycle::{Record, end_earlier, revoke_changed, validate};
pub(crate) use review::visible;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_PACKET: usize = 256 * 1024;
const MAX_MCP_PACKET: usize = 64 * 1024;
const MAX_FILES: usize = 128;

#[derive(clap::Args)]
pub struct Options {
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Args)]
struct Assignment {
    /// Unique proposal ID. Closed IDs cannot be reused.
    #[arg(long)]
    id: String,
    /// Exact shared team member.
    #[arg(long)]
    agent: String,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Show assignments, outcomes and close digests. Omits source and edits.
    List,
    /// Preview an exact packet. Repeat with --expect to share that packet locally.
    Offer {
        mission: PathBuf,
        #[command(flatten)]
        target: Assignment,
        #[arg(long)]
        expect: Option<String>,
    },
    /// Return the selected writer packet, without verifier or pool details.
    Request {
        #[command(flatten)]
        target: Assignment,
    },
    /// Record one edit map from a JSON file or stdin. Never executes the edits.
    Submit {
        #[command(flatten)]
        target: Assignment,
        #[arg(long, conflicts_with = "mcp")]
        file: Option<PathBuf>,
        #[arg(long, hide = true)]
        mcp: bool,
    },
    /// Preview the diff, trusted commands and review digest. Runs no verifier.
    Review {
        #[arg(long)]
        id: String,
    },
    /// Run a reviewed check once on private copies. Use an external sandbox for untrusted code.
    Verify {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Return a verified patch in JSON after rechecking the original inputs.
    Patch {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
    /// Revoke access and discard the stored packet and edits. Retain the receipt.
    Close {
        #[arg(long)]
        id: String,
        #[arg(long)]
        expect: String,
    },
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Offer {
    id: String,
    agent: String,
    mission_path: PathBuf,
    mission_sha256: String,
    input_sha256: String,
    definition_sha256: String,
    request_sha256: String,
    goal: String,
    #[serde(deserialize_with = "unique_map")]
    files: Map<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file_sha256: Option<Map<String>>,
    writable: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Submission {
    request_sha256: String,
    actor: String,
    source: String,
    /// The new text of each file, or nothing for one that goes away.
    #[serde(deserialize_with = "unique_map")]
    edits: Map<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    version: u8,
    request_sha256: String,
    #[serde(deserialize_with = "unique_map")]
    edits: Map<Option<String>>,
}

fn file_digests(files: &Map<String>) -> Map<String> {
    files
        .iter()
        .map(|(name, body)| (name.clone(), digest(body.as_bytes())))
        .collect()
}

fn regular(path: &Path, max: usize) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= max as u64,
        "expected a bounded regular file"
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= max, "file too large");
    Ok(data)
}

fn portable_path(name: &str) -> bool {
    let well_formed = spec::source_path(name) && name.split('/').all(spec::windows_component);
    well_formed && !name.chars().any(char::is_control) && review::visible(name)
}

fn writable_program(mission: &Mission) -> bool {
    std::iter::once(&mission.verify)
        .chain(mission.guards.iter().map(|guard| &guard.verify))
        .filter_map(|arguments| arguments.first())
        .filter(|command| command.contains('/'))
        .any(|command| {
            let mut command = command.as_str();
            while let Some(rest) = command.strip_prefix("./") {
                command = rest;
            }
            mission.writable.iter().any(|file| file.as_str() == command)
        })
}

fn signature(team: &Team, agent: &str) -> Result<String> {
    ensure!(
        key(agent) && !matches!(agent, OPERATOR | LEADER),
        "select a teammate"
    );
    hash(team.agent(agent)?)
}

impl Offer {
    fn binding(&self, pool: &str, profile: &str) -> Result<String> {
        // Bind the private verifier, scope and exact assignment without
        // exposing those inputs to a teammate.
        let (tag, files) = match &self.file_sha256 {
            Some(file_sha256) => ("team-proposal-v2", file_sha256),
            None => ("team-proposal-v1", &self.files),
        };
        hash(&(
            tag,
            pool,
            profile,
            &self.id,
            &self.agent,
            &self.mission_path,
            &self.mission_sha256,
            &self.input_sha256,
            &self.definition_sha256,
            &self.goal,
            files,
            &self.writable,
        ))
    }
    fn unchanged(&self, pool: &Pool) -> Result<Snapshot> {
        // A teammate may read this error. Name no private path or verifier.
        let snapshot = review::capture(pool, &self.mission_path, self)
            .ok()
            .context("the offered inputs changed, close this proposal")?;
        Ok(snapshot)
    }
    fn packet(&self, files: &Map<String>) -> Value {
        json!({"version":1,"id":self.id,"agent":self.agent,"request_sha256":self.request_sha256,
          "role":"writer","goal":self.goal,"files":files,"writable":self.writable})
    }
    fn check(&self, pool: &str, profile: &str) -> Result<()> {
        let mut portable = std::collections::BTreeSet::new();
        ensure!(
            self.files.is_empty() != self.file_sha256.is_none(),
            "select up to 128 portable text files and a packet up to 256 KiB"
        );
        let names = self.file_sha256.as_ref().unwrap_or(&self.files);
        ensure!(
            key(&self.id)
                && key(&self.agent)
                && self.mission_path.is_absolute()
                && self.request_sha256 == self.binding(pool, profile)?
                && (1..=MAX_FILES).contains(&names.len())
                && !self.writable.is_empty()
                && self.writable.iter().all(|p| names.contains_key(p))
                && self
                    .writable
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.writable.len()
                && names.iter().all(|(name, body)| portable_path(name)
                    && portable.insert(name.to_lowercase())
                    && review::visible(body))
                && review::visible(&self.goal)
                && (self.file_sha256.is_some()
                    || serde_json::to_vec(&self.packet(names))?.len() <= MAX_PACKET),
            "select up to 128 portable text files and a packet up to 256 KiB"
        );
        Ok(())
    }
    fn expected_file_sha256(&self) -> Map<String> {
        match &self.file_sha256 {
            Some(sha256) => sha256.clone(),
            None => file_digests(&self.files),
        }
    }
    fn create(
        pool: &Pool,
        team: &Team,
        mission: &Path,
        target: Assignment,
    ) -> Result<(Self, String, Value)> {
        let Assignment { id, agent } = target;
        let profile = signature(team, &agent)?;
        ensure!(
            key(&id) && !team.proposals.contains_key(&id),
            "choose a new proposal ID"
        );
        let raw = regular(mission, spec::MAX)
            .with_context(|| format!("cannot read the mission file {}", mission.display()))?;
        let mission_path = mission.canonicalize()?;
        let snapshot = Snapshot::capture(&mission_path, pool)?;
        ensure!(
            regular(mission, spec::MAX)? == raw && mission.canonicalize()? == mission_path,
            "mission changed during capture"
        );
        ensure!(
            !writable_program(&snapshot.mission),
            "a writable file cannot be the verifier program"
        );
        let mut offer = Self {
            id,
            agent,
            mission_path,
            mission_sha256: digest(&raw),
            input_sha256: snapshot.identity.input_sha256,
            definition_sha256: snapshot.identity.definition_sha256,
            request_sha256: String::new(),
            goal: snapshot.mission.goal.clone(),
            files: Default::default(),
            file_sha256: Some(file_digests(&snapshot.files)),
            writable: snapshot.mission.writable.clone(),
        };
        offer.request_sha256 = offer.binding(&team.pool_sha256, &profile)?;
        offer.check(&team.pool_sha256, &profile)?;
        let packet = offer.packet(&snapshot.files);
        ensure!(
            serde_json::to_vec(&packet)?.len() <= MAX_PACKET
                && snapshot.files.values().all(|body| review::visible(body)),
            "select up to 128 portable text files and a packet up to 256 KiB"
        );
        let pin = hash(&("proposal-offer-v1", team.revision, &offer))?;
        Ok((offer, pin, packet))
    }
}

impl Submission {
    fn check(&self, offer: &Offer) -> Result<()> {
        ensure!(
            self.actor == offer.agent && matches!(self.source.as_str(), "mcp" | "file"),
            "the answer is not from the assigned teammate"
        );
        ensure!(
            self.request_sha256 == offer.request_sha256,
            "the answer names another request, copy request_sha256 from this request"
        );
        ensure!(
            self.edits.keys().all(|name| offer.writable.contains(name)),
            "the answer edits a file outside writable, use only the exact names listed there"
        );
        ensure!(
            self.edits
                .values()
                .flatten()
                .all(|body| review::visible(body)),
            "an edit has hidden control characters, remove them and submit again"
        );
        let original = offer.expected_file_sha256();
        ensure!(
            self.edits.iter().any(|(name, body)| {
                let new = body.as_ref().map(|body| digest(body.as_bytes()));
                original.get(name) != new.as_ref()
            }),
            "the edits change nothing, send the whole new text of a writable file"
        );
        Ok(())
    }
    fn read(target: &Assignment, file: Option<PathBuf>, mcp: bool) -> Result<Self> {
        let mut bytes = if let Some(path) = file {
            regular(&path, MAX_PACKET)
                .with_context(|| format!("cannot read the answer file {}", path.display()))?
        } else {
            let limit = if mcp { MAX_MCP_PACKET } else { MAX_PACKET };
            let mut data = vec![];
            io::stdin().take(limit as u64 + 1).read_to_end(&mut data)?;
            ensure!(
                data.len() <= limit,
                "submission exceeds {} KiB",
                limit / 1024
            );
            data
        };
        // Some Windows editors put a byte order mark before the JSON.
        if bytes.starts_with(b"\xef\xbb\xbf") {
            bytes.drain(..3);
        }
        let input: Input =
            crate::transport::object(&bytes).context("expected a versioned proposal object")?;
        ensure!(input.version == 1, "expected proposal v1");
        Ok(Self {
            actor: target.agent.clone(),
            request_sha256: input.request_sha256,
            edits: input.edits,
            source: if mcp { "mcp" } else { "file" }.into(),
        })
    }
}

pub(crate) fn validate_offer(pool: &Pool, state: &Path, agent: &str, id: &str) -> Result<()> {
    let team = get(pool, state)?;
    lifecycle::assigned(&team, id, agent)?;
    Ok(())
}

pub(super) fn run(pool: &Pool, state: &Path, pool_path: &Path, opts: Options) -> Result<Value> {
    let id = match &opts.action {
        // What an agent hands in by itself belongs to the team that it is connected to.
        Action::List | Action::Offer { .. } | Action::Submit { mcp: true, .. } => None,
        Action::Request { target } | Action::Submit { target, .. } => Some(&target.id),
        Action::Review { id }
        | Action::Verify { id, .. }
        | Action::Patch { id, .. }
        | Action::Close { id, .. } => Some(id),
    };
    let old = id.map_or(Ok(None), |id| lifecycle::holder(pool, state, id))?;
    let of_team = old.as_ref().unwrap_or(pool);
    let hub = lifecycle::Hub {
        pool,
        of_team,
        state,
        pool_path,
    };
    match opts.action {
        Action::List => hub.list(),
        Action::Offer {
            mission,
            target,
            expect,
        } => hub.offer(&mission, target, expect.as_deref()),
        Action::Request { target } => {
            let t = get(of_team, state)?;
            let offer = lifecycle::assigned(&t, &target.id, &target.agent)?;
            // The first answer counts. Do not let an agent write a second one.
            ensure!(
                t.proposals[&target.id].status == lifecycle::Status::Offered,
                "this proposal already has an answer, another one needs a new ID"
            );
            let snapshot = offer.unchanged(pool)?;
            let packet = offer.packet(&snapshot.files);
            ensure!(
                serde_json::to_vec(&packet)?.len() <= MAX_PACKET,
                "select up to 128 portable text files and a packet up to 256 KiB"
            );
            Ok(packet)
        }
        Action::Submit { target, file, mcp } => {
            validate_offer(of_team, state, &target.agent, &target.id)?;
            let submission = Submission::read(&target, file, mcp)?;
            hub.submit(&target, submission, mcp)
        }
        Action::Review { id } => hub.review(&id),
        Action::Verify { id, expect } => hub.verify(&id, &expect),
        Action::Patch { id, expect } => hub.patch(&id, &expect),
        Action::Close { id, expect } => hub.close(&id, &expect),
    }
}

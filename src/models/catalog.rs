use super::{Active, Options, Source, Track, channel, clean_id};
use crate::{
    spec::{Map, Pool, identifier, unique_map},
    store::{Record, now, run_dir, save},
    transport::{self, PYTHON},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    thread,
};

const INTERVAL: u64 = 6 * 3600;
pub(super) const RETRY: u64 = 15 * 60;
const MAX_AGE: u64 = 24 * 3600;
const LIMIT: usize = 512 * 1024;
const MAX_CACHE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    channels: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    version: u8,
    observed_at: u64,
    models: Vec<Entry>,
}
impl Sample {
    fn valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        let mut channels = BTreeSet::new();
        self.version == 1
            && self.observed_at > 0
            && (1..=256).contains(&self.models.len())
            && self.models.iter().all(|row| {
                clean_id(&row.id)
                    && seen.insert(&row.id)
                    && row.channels.len() <= 16
                    && row
                        .channels
                        .iter()
                        .all(|s| channel(s) && channels.insert(s))
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct News {
    ids: Vec<String>,
    url: String,
    ok: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Releases {
    version: u8,
    observed_at: u64,
    #[serde(deserialize_with = "unique_map")]
    providers: Map<News>,
}
impl Releases {
    fn valid(&self) -> bool {
        self.version == 1
            && self.observed_at > 0
            && self.providers.len() == 5
            && self.providers.iter().all(|(name, source)| {
                let url = match name.as_str() {
                    "codex" => "https://developers.openai.com/api/docs/models.md",
                    "claude" => "https://platform.claude.com/docs/en/models/overview.md",
                    "agy" => "https://aistudio.google.com/docs/models.md",
                    "grok" => "https://docs.grok.com/developers/models.md",
                    "glm" => "https://docs.z.ai/api-reference/llm/chat-completion.md",
                    _ => return false,
                };
                source.url == url
                    && source.ok != source.ids.is_empty()
                    && source.ids.len() <= 256
                    && source.ids.iter().all(|id| clean_id(id))
            })
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    attempted_at: u64,
    failed: bool,
    last_good: Option<Sample>,
}
impl Snapshot {
    fn usable(&self) -> Option<&Sample> {
        self.last_good
            .as_ref()
            .filter(|s| fresh(s.observed_at, MAX_AGE))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attempt {
    pub model: String,
    pub run: String,
    pub at: u64,
    pub status: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    version: u8,
    pool_sha256: String,
    #[serde(deserialize_with = "unique_map")]
    sources: Map<Snapshot>,
    #[serde(deserialize_with = "unique_map")]
    pub attempts: Map<Vec<Attempt>>,
    releases: Option<Releases>,
    release_attempt: u64,
    release_failed: bool,
}

pub(super) fn fresh(at: u64, seconds: u64) -> bool {
    at > 0 && now().checked_sub(at).is_some_and(|age| age < seconds)
}

fn provider(source: &Source) -> Result<Sample> {
    let dir = tempfile::tempdir()?;
    let result = if let Some(host) = &source.host {
        let mut command = vec![
            "ssh".to_owned(),
            "-T".into(),
            "-oBatchMode=yes".into(),
            "-oStrictHostKeyChecking=yes".into(),
            "-oForwardAgent=no".into(),
            "-oConnectTimeout=8".into(),
            "--".into(),
            host.clone(),
        ];
        command.extend_from_slice(&source.command);
        transport::invoke(
            &command,
            dir.path(),
            &[],
            35_000,
            LIMIT,
            &["HOME".into(), "SSH_AUTH_SOCK".into()],
        )?
    } else {
        transport::invoke(&source.command, dir.path(), &[], 25_000, LIMIT, &source.env)?
    };
    ensure!(result.success, "inventory unavailable");
    let report: Sample = wire(&result.stdout).context("invalid model inventory")?;
    ensure!(
        report.valid() && fresh(report.observed_at, 180),
        "invalid inventory"
    );
    Ok(report)
}

// Reject serde's positional struct form at any depth. Typed decoding also
// catches duplicate fields before converting the response to a value.
fn wire<T: serde::de::DeserializeOwned + Serialize>(bytes: &[u8]) -> Option<T> {
    let decoded: T = transport::object(bytes)?;
    (serde_json::from_slice::<Value>(bytes).ok()? == serde_json::to_value(&decoded).ok()?)
        .then_some(decoded)
}

fn news() -> Result<Releases> {
    let dir = tempfile::tempdir()?;
    let result = transport::invoke(
        &[
            PYTHON.into(),
            "-I".into(),
            "-S".into(),
            "-".into(),
            "releases".into(),
        ],
        dir.path(),
        &transport::with_runtime_bytes(include_bytes!("../../adapters/models.py")),
        25_000,
        LIMIT,
        &[],
    )?;
    ensure!(result.success, "provider catalogs unavailable");
    let report: Releases = wire(&result.stdout).context("invalid public catalogs")?;
    ensure!(
        report.valid() && fresh(report.observed_at, 180),
        "stale or invalid public catalogs"
    );
    Ok(report)
}

impl Catalog {
    fn path(state: &Path, key: &str) -> PathBuf {
        state.join(format!("models-{key}.json"))
    }

    pub fn load(state: &Path, key: &str) -> Result<Self> {
        let path = Self::path(state, key);
        if !path.try_exists()? {
            return Ok(Self {
                version: 1,
                pool_sha256: key.into(),
                ..Self::default()
            });
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_CACHE + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= MAX_CACHE as usize, "catalog too large");
        let c: Self = wire(&bytes).context("invalid model cache")?;
        ensure!(
            c.version == 1
                && c.pool_sha256 == key
                && c.sources.len() <= 16
                && c.sources.iter().all(|(k, s)| identifier(k).is_ok()
                    && s.last_good.as_ref().is_none_or(Sample::valid))
                && c.releases.as_ref().is_none_or(Releases::valid)
                && c.attempts.iter().all(|(k, v)| identifier(k).is_ok()
                    && v.iter().all(|a| clean_id(&a.model)
                        && a.run.starts_with("model-")
                        && identifier(&a.run).is_ok()
                        && matches!(
                            a.status.as_str(),
                            "started" | "verified" | "failed" | "paused" | "uncertain"
                        ))),
            "model cache does not match this pool"
        );
        Ok(c)
    }
    pub fn save(&self, state: &Path) -> Result<()> {
        ensure!(
            serde_json::to_vec_pretty(self)?.len() <= MAX_CACHE as usize,
            "model cache limit reached"
        );
        save(&Self::path(state, &self.pool_sha256), self)
    }

    pub fn refresh(&mut self, pool: &Pool, opts: &Options) -> Result<()> {
        let at = now();
        let due = |at, failed| !(opts.if_due && fresh(at, if failed { RETRY } else { INTERVAL }));
        let releases = opts.releases && due(self.release_attempt, self.release_failed);
        let sources = pool
            .model_sources
            .iter()
            .filter(|(k, _)| {
                opts.refresh
                    && self
                        .sources
                        .get(*k)
                        .is_none_or(|s| due(s.attempted_at, s.failed))
            })
            .collect::<Vec<_>>();
        // Parallel launches are bounded by the pool's inventory limit. Waiting
        // on the network never holds the queue or ledger lock.
        thread::scope(|scope| -> Result<()> {
            let releases = releases.then(|| scope.spawn(news));
            let jobs = sources
                .into_iter()
                .map(|(k, s)| (k, scope.spawn(move || provider(s))))
                .collect::<Vec<_>>();
            for (k, job) in jobs {
                let row = self.sources.entry(k.clone()).or_default();
                row.attempted_at = at;
                match job.join().ok().and_then(Result::ok) {
                    Some(sample)
                        if row
                            .usable()
                            .is_none_or(|p| p.observed_at <= sample.observed_at) =>
                    {
                        row.failed = false;
                        row.last_good = Some(sample)
                    }
                    _ => {
                        row.failed = true;
                        // Promotional availability can end between polls. Never
                        // carry its prior price through a failed inventory.
                        if pool.model_sources[k]
                            .command
                            .windows(2)
                            .any(|args| args[0] == "--channels" && args[1] == "--devin-preview")
                        {
                            row.last_good = None;
                        }
                    }
                }
            }
            if let Some(job) = releases {
                self.release_attempt = at;
                if let Some(result) = job.join().ok().and_then(Result::ok) {
                    self.release_failed = result.providers.values().any(|s| !s.ok);
                    self.releases = Some(result)
                } else {
                    self.release_failed = true
                }
            }
            Ok(())
        })
    }

    pub fn candidate(&self, t: &Track) -> Option<&str> {
        self.sources
            .get(&t.source)?
            .usable()?
            .models
            .iter()
            .find(|entry| entry.channels.contains(&t.channel) && entry.id.starts_with(&t.prefix))
            .map(|entry| entry.id.as_str())
    }

    pub fn resolve(&self, state: &Path, id: &str, t: &Track) -> Option<Active> {
        let sample = self.sources.get(&t.source)?.usable()?;
        let candidate = self.candidate(t);
        // Prefer the recommended concrete version if we have already tested
        // it. During rollout keep only a still-listed, checked predecessor
        // that the inventory has not moved to a channel nobody approved here.
        let passed = || {
            self.attempts
                .get(id)
                .into_iter()
                .flatten()
                .rev()
                .filter(|a| {
                    // A check can finish just before its status is saved. Its
                    // run record below still has to prove that it passed.
                    matches!(a.status.as_str(), "verified" | "started")
                        && a.model.starts_with(&t.prefix)
                        && sample.models.iter().any(|m| {
                            m.id == a.model
                                && (m.channels.is_empty() || m.channels.contains(&t.channel))
                        })
                })
        };
        // Lost evidence revokes only its own attempt, not a proven predecessor.
        let proven = |a: &Attempt| -> Option<Active> {
            let path = run_dir(state, &a.run).ok()?.join("record.json");
            let rec: Record = crate::spec::read(&path).ok()?;
            let mut calls = rec.events.iter().filter(|e| e["event"] == "dispatch");
            let detail = &calls.next()?["detail"];
            if rec.id != a.run
                || rec.pool_sha256 != self.pool_sha256
                || !rec.live
                || rec.status != "verified"
                || calls.next().is_some()
                || detail["family"] != "model-qualification"
                || detail["role"] != "writer"
                || detail["step"] != 1
                || detail["workers"] != json!([id])
                || detail["models"][id] != a.model
            {
                return None;
            }
            Some(Active {
                model: a.model.clone(),
                run: a.run.clone(),
                valid_until: sample.observed_at + MAX_AGE,
            })
        };
        passed()
            .filter(|a| Some(a.model.as_str()) == candidate)
            .find_map(proven)
            .or_else(|| passed().find_map(proven))
    }

    pub fn report(&self, pool: &Pool, state: &Path) -> Value {
        let sources:Map<_>=pool.model_sources.keys().map(|k|{
            let row=self.sources.get(k);
            let sample=row.and_then(|s|s.last_good.as_ref());
            (k.clone(),json!({"attempted_at":row.map(|s|s.attempted_at),"failed":row.is_some_and(|s|s.failed),
                "fresh":row.and_then(Snapshot::usable).is_some(),"observed_at":sample.map(|s|s.observed_at),
                "models":sample.map_or(&[][..],|s|s.models.as_slice())}))
        }).collect();
        let tracks:Map<_>=pool.resources.iter().filter_map(|(id,r)|{
            let t=r.follow.as_ref()?;
            let selected=self.resolve(state,id,t);
            let active=selected.as_ref().map(|a|&a.model);
            let candidate=self.candidate(t);
            let pending=candidate.is_some()&&active.map(String::as_str)!=candidate;
            Some((id.clone(),json!({
                "source":t.source,"channel":t.channel,"disabled":r.disabled,
                "candidate":candidate,"model":active,"pending":pending,
                "verified_run":selected.as_ref().map(|a|&a.run),"valid_until":selected.as_ref().map(|a|a.valid_until),
                "last_check":self.attempts.get(id).and_then(|v|v.last())
            })))
        }).collect();
        json!({"version":1,"as_of":now(),"pool_sha256":self.pool_sha256,
            "sources":sources,"tracks":tracks,"releases":self.releases,
            "release_failed":self.release_failed,"release_checked_at":self.release_attempt,
            "release_fresh":self.releases.as_ref().is_some_and(|r|fresh(r.observed_at,MAX_AGE))})
    }
}

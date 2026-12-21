//! Count only charges supported by an intact single-action queue receipt.
//! This cannot establish that a separately restored ledger has the same history.
use super::*;
use crate::{Permissions, engine::Engine, outcomes};
use std::{collections::BTreeSet, os::unix::fs::MetadataExt};

#[derive(Serialize)]
pub(super) struct Evidence {
    pub(super) credited: Map<u64>,
    pub(super) accepted: usize,
    pub(super) skipped: usize,
    pub(super) digest: String,
}

pub(super) fn inspect(queue: &Queue<'_>, pool: &Pool, ledger: &Ledger) -> Result<Evidence> {
    // Parser errors and paths can contain job names or private checkpoint data.
    scan(queue, pool, ledger).map_err(|_| anyhow::anyhow!("inconsistent queue charge evidence"))
}

fn stored<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "aliased receipt");
    read(path)
}

fn scan(queue: &Queue<'_>, pool: &Pool, ledger: &Ledger) -> Result<Evidence> {
    let revision = hash(pool)?;
    let mut credited = Map::<u64>::new();
    let mut proofs = Map::new();
    let mut skipped = 0;
    let jobs = queue.dir.join("jobs");
    let mut unique = BTreeSet::new();
    for path in [queue.state, &queue.dir, &jobs, &queue.state.join("runs")] {
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            meta => ensure!(meta?.is_dir(), "invalid queue directory"),
        }
    }
    if jobs.try_exists()? {
        for item in fs::read_dir(&jobs)? {
            let item = item?;
            let id = item.file_name().into_string().ok().context("invalid job")?;
            validate_id(&id)?;
            ensure!(item.file_type()?.is_dir(), "aliased job");
            let e: Entry = stored(&queue.receipt(&id))?;
            ensure!(
                e.id == id
                    && e.identity.version == 1
                    && e.run == format!("q-{id}")
                    && unique.insert(e.run.clone()),
                "invalid queue identity"
            );
            if e.identity.pool_sha256 != revision
                || !e.evidence_recorded
                || e.handoffs != 0
                || !matches!(e.status, Status::Verified | Status::Failed)
            {
                skipped += 1;
                continue;
            }
            let dir = run_dir(queue.state, &e.run)?;
            ensure!(dir.symlink_metadata()?.is_dir(), "aliased run");
            let rec: Record = stored(&dir.join("record.json"))?;
            ensure!(
                e.matches_record(&rec) && !ledger.pending.contains_key(&e.run),
                "unbound or pending"
            );
            // The binding includes --learn. Entry.learned only indicates
            // whether a past result influenced the original placement.
            let p = Permissions {
                all_in: true,
                live: rec.live,
                allow: vec![],
            };
            if e.binding.as_ref() != Some(&work::job_binding(&e, &p, true)?) {
                skipped += 1;
                continue;
            }
            let job = queue.path(&id);
            let mission: Mission = stored(&job.join("mission.json"))?;
            ensure!(
                mission.root == Path::new("source")
                    && job.join("source").symlink_metadata()?.is_dir(),
                "invalid frozen root"
            );
            // Reconstruct each snapshot without running a command or following
            // today's verifier paths. The original checks are in the trace.
            let engine = Engine {
                state: queue.state,
                pool,
                permissions: &p,
                files: mission.snapshot(&job)?,
                mission: &mission,
                verifier: Map::new(),
            };
            let attempts = checked(&e, &rec, &engine)?;
            let action = &pool.actions[&rec.action];
            for worker in action.readers.iter().chain([&action.writer]) {
                engine.allowed(worker)?;
                let r = &pool.resources[worker];
                ensure!(!rec.live || r.probe, "missing probe");
                let n = credited.entry(r.group.clone()).or_default();
                *n = n
                    .checked_add(u64::from(attempts) * u64::from(r.units))
                    .context("overflow")?;
                ensure!(
                    *n <= ledger.spent.get(&r.group).copied().unwrap_or(0),
                    "impossible spend"
                );
            }
            proofs.insert(id, hash(&(&e, &mission, &rec))?);
        }
    }
    Ok(Evidence {
        accepted: proofs.len(),
        skipped,
        digest: hash(&("queue-attribution-v1", revision, &proofs))?,
        credited,
    })
}

fn checked(e: &Entry, r: &Record, engine: &Engine<'_>) -> Result<u8> {
    let verified = e.status == Status::Verified;
    let attempts = outcomes::proof(engine.pool, engine, r).context("invalid trace")?;
    ensure!(
        r.all_in()
            && e.learned == r.events[0]["detail"]["learning"].is_object()
            && r.status == if verified { "verified" } else { "failed" }
            && e.writer.as_ref() == Some(&engine.pool.actions[&r.action].writer)
            && e.units == r.units
            && e.candidate_sha256 == r.candidate_sha256
            && r.candidate_sha256.is_some() == verified
            && (!engine.mission.verify_files.is_empty() || engine.input_hash()? == r.input_sha256),
        "invalid outcome"
    );
    let mut at = e.submitted_ns / 1_000_000_000;
    ensure!(e.updated_at <= now(), "future receipt");
    for event in &r.events {
        let time = event["at"].as_u64().context("invalid event time")?;
        ensure!((at..=e.updated_at).contains(&time), "invalid event order");
        at = time;
    }
    Ok(attempts)
}

#[test]
fn aliased_receipts_cannot_supply_charge_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let receipt = dir.path().join("receipt.json");
    let alias = dir.path().join("alias.json");
    fs::write(&receipt, b"{}")?;
    assert_eq!(stored::<Value>(&receipt)?, json!({}));
    std::os::unix::fs::symlink(&receipt, &alias)?;
    assert!(stored::<Value>(&alias).is_err());
    fs::remove_file(&alias)?;
    fs::hard_link(&receipt, &alias)?;
    assert!(stored::<Value>(&receipt).is_err());
    assert!(stored::<Value>(&alias).is_err());
    Ok(())
}

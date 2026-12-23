//! Count only charges supported by an intact single-action queue receipt.
//! This cannot establish that a separately restored ledger has the same history.
use super::*;
use crate::{Permissions, engine::Engine, outcomes};
use std::{collections::BTreeSet, io::Read};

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
    Ok(serde_json::from_slice(&read_intact(path)?)?)
}

fn read_intact(path: &Path) -> Result<Vec<u8>> {
    // Check and read a single handle. A second open by path could consume a
    // different receipt after checking its link count.
    ensure!(path.symlink_metadata()?.is_file(), "aliased receipt");
    let mut file = open_receipt(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(unix)]
pub(crate) fn open_receipt(path: &Path) -> Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1, "aliased receipt");
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn open_receipt(path: &Path) -> Result<File> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns its open handle and info is a writable typed buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        file.metadata()?.is_file()
            && info.nNumberOfLinks == 1
            && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "aliased receipt"
    );
    Ok(file)
}

fn meta(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        other => Ok(Some(other?)),
    }
}

// Only NotFound is absence. The caller reads or refuses any other error.
fn absent(path: &Path) -> bool {
    matches!(meta(path), Ok(None))
}

fn scan(queue: &Queue<'_>, pool: &Pool, ledger: &Ledger) -> Result<Evidence> {
    let revision = hash(pool)?;
    let mut credited = Map::<u64>::new();
    let mut proofs = Map::new();
    let mut skipped = 0;
    let jobs = queue.dir.join("jobs");
    let mut unique = BTreeSet::new();
    for path in [queue.state, &queue.dir, &jobs, &queue.state.join("runs")] {
        ensure!(
            meta(path)?.is_none_or(|m| m.is_dir()),
            "invalid queue directory"
        );
    }
    if jobs.try_exists()? {
        for item in fs::read_dir(&jobs)? {
            let item = item?;
            // A plain file, such as one a file manager leaves, is no job and
            // credits nothing. A link is still refused.
            if item.file_type()?.is_file() {
                continue;
            }
            let id = item.file_name().into_string().ok().context("invalid job")?;
            ensure!(item.file_type()?.is_dir(), "aliased job");
            // A stray folder has no receipt either, whatever its name is.
            // A deleted receipt proves nothing. Its units stay in the bound, and
            // the other jobs can still be credited.
            let receipt = queue.receipt(&id);
            if absent(&receipt) && !ledger.pending.contains_key(&format!("q-{id}")) {
                skipped += 1;
                continue;
            }
            validate_id(&id)?;
            // A receipt left half-written proves nothing. Its units stay in
            // the bound, and the other jobs can still be credited.
            let raw = read_intact(&receipt)?;
            let e: Entry = match serde_json::from_slice(&raw) {
                Ok(entry) => entry,
                Err(_) if !ledger.pending.contains_key(&format!("q-{id}")) => {
                    skipped += 1;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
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
                || !matches!(
                    e.status,
                    Status::Verified | Status::Failed | Status::Unanswered
                )
            {
                skipped += 1;
                continue;
            }
            let dir = run_dir(queue.state, &e.run)?;
            ensure!(meta(&dir)?.is_none_or(|m| m.is_dir()), "aliased run");
            // The binding includes --learn. Entry.learned only indicates
            // whether a past result influenced the original placement.
            let permissions = |live| Permissions {
                all_in: true,
                live,
                allow: vec![],
            };
            let bound = |live| -> Result<bool> {
                Ok(e.binding.as_ref() == Some(&work::job_binding(&e, &permissions(live), true)?))
            };
            // No record can credit this job, so do not read a whole run.
            if !ledger.pending.contains_key(&e.run) && !bound(false)? && !bound(true)? {
                skipped += 1;
                continue;
            }
            // A deleted run proves nothing. Its units stay in the bound, and
            // the other jobs can still be credited.
            if absent(&dir.join("record.json")) && !ledger.pending.contains_key(&e.run) {
                skipped += 1;
                continue;
            }
            let job = queue.path(&id);
            // Deleted inputs prove nothing either. A link is still refused.
            let mut missing = false;
            match meta(&job.join("mission.json"))? {
                None => missing = true,
                Some(info) => {
                    ensure!(info.is_file(), "aliased receipt");
                    open_receipt(&job.join("mission.json"))?;
                }
            }
            match meta(&job.join("source"))? {
                None => missing = true,
                Some(info) => ensure!(info.is_dir(), "invalid frozen root"),
            }
            if missing && !ledger.pending.contains_key(&e.run) {
                skipped += 1;
                continue;
            }
            let rec: Record = stored(&dir.join("record.json"))?;
            ensure!(
                e.matches_record(&rec) && !ledger.pending.contains_key(&e.run),
                "unbound or pending"
            );
            let p = permissions(rec.live);
            if !bound(rec.live)? {
                skipped += 1;
                continue;
            }
            let mission: Mission = stored(&job.join("mission.json"))?;
            ensure!(
                mission.root == Path::new("source")
                    && job.join("source").symlink_metadata()?.is_dir(),
                "invalid frozen root"
            );
            // A frozen file with a second name can be changed from outside, or
            // be the input of another job.
            for name in &mission.files {
                let path = job.join("source").join(name);
                if !absent(&path) {
                    open_receipt(&path)?;
                }
            }
            // A file deleted from the frozen source proves nothing either.
            let files = match mission.snapshot(&job) {
                Err(_)
                    if mission
                        .files
                        .iter()
                        .any(|f| absent(&job.join("source").join(f))) =>
                {
                    skipped += 1;
                    continue;
                }
                other => other?,
            };
            // Reconstruct each snapshot without running a command or following
            // today's verifier paths. The original checks are in the trace.
            let engine = Engine {
                state: queue.state,
                pool,
                permissions: &p,
                files,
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
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&receipt, &alias)?;
        assert!(stored::<Value>(&alias).is_err());
        fs::remove_file(&alias)?;
    }
    fs::hard_link(&receipt, &alias)?;
    assert!(stored::<Value>(&receipt).is_err());
    assert!(stored::<Value>(&alias).is_err());
    Ok(())
}

//! Export a verified result for review. All Git operations use disposable files.
use crate::{
    spec::{MAX, Map, Mission, hash, materialize, read},
    store::{Ledger, Record, run_dir, tree_hash},
    transport::{Output, invoke},
};
use anyhow::{Context, Result, ensure};
use std::{fs, io::Write, path::Path};

fn git(cwd: &Path, args: &[&str], input: &[u8]) -> Result<Output> {
    // invoke clears the caller's environment. Also suppress machine-wide Git
    // configuration and discovery, even for inputs resembling a bare repo.
    let mut argv = vec![
        "/usr/bin/env".into(),
        "GIT_CONFIG_NOSYSTEM=1".into(),
        "GIT_CONFIG_GLOBAL=/dev/null".into(),
        "GIT_ATTR_NOSYSTEM=1".into(),
        "GIT_DIR=/dev/null".into(),
        "git".into(),
        "--no-pager".into(),
    ];
    argv.extend(args.iter().map(|s| s.to_string()));
    invoke(&argv, cwd, input, 15_000, 8 * MAX, &[])
}

fn diff(before: &Map<String>, after: &Map<String>, expected: &str) -> Result<Vec<u8>> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let base = root.join("a");
    materialize(&base, before)?;
    materialize(&root.join("b"), after)?;
    // The directory names supply exactly one a/ or b/ prefix. Let Git quote
    // filenames itself so even tabs and newlines survive git apply.
    let patch = git(
        &root,
        &[
            "diff",
            "--no-index",
            "--no-prefix",
            "--no-color",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "--full-index",
            "--",
            "a",
            "b",
        ],
        &[],
    )?;
    ensure!(
        patch.code == Some(1) && patch.stdout.starts_with(b"diff --git "),
        "Git did not produce a patch"
    );
    // Round-trip the entire diff before writing even the first hunk. A valid
    // but incomplete patch would pass a syntax or applicability check alone.
    let applied = git(&base, &["apply", "--whitespace=nowarn", "-"], &patch.stdout)?;
    ensure!(
        applied.success && tree_hash(&base)? == expected,
        "patch did not reproduce the verified result"
    );
    Ok(patch.stdout)
}

fn regular(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "expected a regular file without symlinks"
    );
    Ok(())
}

fn inputs(mission_path: &Path, expected: &str) -> Result<(Mission, Map<String>)> {
    let base = mission_path.parent().context("missing mission directory")?;
    regular(mission_path)?;
    let mission: Mission = read(mission_path)?;
    ensure!(
        base.join(&mission.root).symlink_metadata()?.is_dir(),
        "invalid mission root"
    );
    for file in &mission.verify_files {
        regular(&base.join(file))?;
    }
    let before = mission.snapshot(base)?;
    let verifier = mission.verifier(base)?;
    ensure!(
        hash(&(&mission, &before, &verifier))? == expected,
        "mission, inputs or verifier changed"
    );
    Ok((mission, before))
}

pub fn emit(state: &Path, mission_path: &Path, id: &str) -> Result<()> {
    let dir = run_dir(state, id)?;
    ensure!(
        dir.canonicalize()? == dir,
        "run directory contains a symlink"
    );
    let lock = dir.join("lock");
    regular(&lock)?;
    let guard = fs::File::open(lock)?;
    guard.try_lock_shared().context("run is busy")?;
    let path = dir.join("record.json");
    regular(&path)?;
    let rec: Record = read(&path)?;
    ensure!(
        rec.id == id && rec.status == "verified",
        "expected a verified run with matching ID"
    );
    regular(&state.join("capacity.json"))?;
    ensure!(
        !Ledger::load(state)?.pending.contains_key(id),
        "run has an unresolved dispatch"
    );

    let (mission, before) = inputs(mission_path, &rec.input_sha256)?;
    let baseline = hash(&before)?;
    ensure!(
        rec.events.iter().any(|e| e["run"] == id
            && e["event"] == "baseline"
            && e["detail"]["passed"] == false
            && e["detail"]["snapshot_sha256"] == baseline),
        "missing failed baseline"
    );
    let expected = rec
        .candidate_sha256
        .as_deref()
        .context("missing candidate digest")?;
    let check = rec.events.last().context("missing check")?;
    ensure!(
        check["run"] == id
            && check["event"] == "check"
            && check["detail"]["passed"] == true
            && check["detail"]["changed"] == true
            && check["detail"]["snapshot_sha256"] == expected,
        "missing verification for candidate"
    );

    // Use the saved writer reply to reconstruct the checked bytes. Never pass
    // the checkout or a mutable candidate directory to Git.
    let step = check["detail"]["step"]
        .as_u64()
        .context("missing attempt")?;
    let prefix = format!("{step}-writer-");
    let mut writers = rec.replies.iter().filter(|(k, _)| k.starts_with(&prefix));
    let (_, writer) = writers.next().context("missing writer reply")?;
    ensure!(
        writers.next().is_none() && writer.edits.keys().all(|p| mission.writable.contains(p)),
        "ambiguous or out-of-scope writer reply"
    );
    let mut after = before.clone();
    after.extend(writer.edits.clone());
    ensure!(
        after != before && hash(&after)? == expected,
        "writer output changed"
    );
    let patch = diff(&before, &after, expected)?;
    ensure!(
        tree_hash(&dir.join("candidate"))? == expected,
        "verified candidate changed"
    );
    // The checkout is not locked while Git works on the copies.
    inputs(mission_path, &rec.input_sha256)?;
    std::io::stdout().lock().write_all(&patch)?;
    Ok(())
}

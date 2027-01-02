//! Export a verified result for review. All Git operations use disposable files.
use crate::{
    spec::{MAX, Map, Mission, digest, hash, materialize, read, source_path, with_edits},
    store::{Record, holds, past_run, share, tree_hash},
    transport::{Output, invoke_git, project_git},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
};

fn git(cwd: &Path, home: &str, args: &[&str], input: &[u8]) -> Result<Output> {
    // The snapshot contains exact bytes. Keep line endings independent
    // of Git's platform defaults even when the caller runs on Windows.
    let mut argv = vec![
        "git".into(),
        "--no-pager".into(),
        // A repository around the temporary directory must not add its
        // config, attributes or filter commands.
        format!("--git-dir={home}"),
        "-c".into(),
        "core.autocrlf=false".into(),
        // The user's own attributes file must not change the patch either.
        "-c".into(),
        "core.attributesFile=/dev/null".into(),
    ];
    argv.extend(args.iter().map(|s| s.to_string()));
    invoke_git(&argv, cwd, input, 15_000, 8 * MAX)
}

pub(crate) fn room(files: &Map<String>) -> bool {
    files.values().map(String::len).sum::<usize>() <= MAX
}

/// Round-trip a change on private copies, including a sequence of verified
/// changes to the same source set. Never let map keys escape those copies.
/// A later snapshot may add a file or lack one. It may not leave the folder, or
/// grow past the same 2 MiB that a mission may hold.
pub(crate) fn diff(before: &Map<String>, after: &Map<String>) -> Result<Vec<u8>> {
    diff_for(before, after, false)
}

/// The same for whoever reads it and applies it nowhere. Git shows no line of a text that has a
/// NUL in it, so that gets a sign of its own.
pub(crate) fn readable(before: &Map<String>, after: &Map<String>) -> Result<String> {
    let plain = |files: &Map<String>| -> Map<String> {
        let plain = |(name, text): (&String, &String)| (name.clone(), text.replace('\0', "␀"));
        files.iter().map(plain).collect()
    };
    let shown = diff(&plain(before), &plain(after)).or_else(|_| diff(before, after))?;
    Ok(String::from_utf8(shown)?)
}

/// The same for a repository that names what it keeps with `sha256`. Git finds there what a
/// change began from only by such a name.
pub(crate) fn diff_for(before: &Map<String>, after: &Map<String>, sha256: bool) -> Result<Vec<u8>> {
    ensure!(before != after, "no change to export");
    ensure!(
        before.keys().chain(after.keys()).all(|n| source_path(n)),
        "expected a single set of relative source paths"
    );
    ensure!(room(before) && room(after), "patch exceeds 2 MiB");
    // Leave out unchanged files, so their number adds no work for Git.
    let changed = |files: &Map<String>| -> Map<String> {
        files
            .iter()
            .filter(|(name, _)| before.get(*name) != after.get(*name))
            .map(|(name, text)| (name.clone(), text.clone()))
            .collect()
    };
    let (before, after) = (&changed(before), &changed(after));
    let expected = hash(after)?;
    let tmp = crate::storage::Folder::new()?;
    let root = tmp.path().canonicalize()?;
    let base = root.join("a");
    let next = root.join("b");
    // A change that only adds a file leaves `before` empty. Git still needs both folders.
    fs::create_dir_all(&base)?;
    fs::create_dir_all(&next)?;
    materialize(&base, before)?;
    materialize(&next, after)?;
    // An empty repository of its own tells Git how to name them.
    let (home, from_base) = if sha256 {
        let new = "init --quiet --bare --template= --object-format=sha256 names";
        let made = git(&root, "names", &new.split(' ').collect::<Vec<_>>(), &[])?;
        ensure!(made.success, "Git cannot name files with SHA-256");
        ("names", "../names")
    } else {
        ("/dev/null", "/dev/null")
    };
    // The directory names supply exactly one a/ or b/ prefix. Let Git quote
    // filenames itself so even tabs and newlines survive git apply.
    let patch = git(
        &root,
        home,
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
    let applied = git(
        &base,
        from_base,
        &["apply", "--whitespace=nowarn", "-"],
        &patch.stdout,
    )?;
    ensure!(
        applied.success && tree_hash(&base)? == expected,
        "patch did not reproduce the verified result"
    );
    ensure!(patch.stdout.len() <= 8 * MAX, "patch exceeds 2 MiB");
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
    // The run could read these files, so a failure now is a change too.
    let changed = "mission, inputs or verifier changed; restore them or run again with a new --id";
    ensure!(
        base.join(&mission.root)
            .symlink_metadata()
            .context(changed)?
            .is_dir(),
        changed
    );
    let before = mission.snapshot(base).context(changed)?;
    // A job that was found pins its own files in the project too, so that nobody works on
    // old ones. The frozen copy says what they were. Without this, taking one result
    // would lock away the next one that reads the same file.
    let live: Option<PathBuf> = read(&base.join("root.json")).ok();
    let own = |file: &Path| before.get(file.strip_prefix(live.as_ref()?).ok()?.to_str()?);
    let mut others = mission.clone();
    let mut verifier = Map::new();
    others.verify_files.retain(|file| {
        let Some((path, text)) = file.to_str().zip(own(file)) else {
            return true;
        };
        verifier.insert(path.to_owned(), digest(text.as_bytes()));
        false
    });
    for file in &others.verify_files {
        regular(&base.join(file)).context(changed)?;
    }
    verifier.extend(others.verifier(base).context(changed)?);
    ensure!(hash(&(&mission, &before, &verifier))? == expected, changed);
    Ok((mission, before))
}

/// Return the exact input and checked candidate, without running Git or
/// reading mutable candidate files as the source of a later repair.
pub(crate) fn verified(
    state: &Path,
    mission_path: &Path,
    id: &str,
) -> Result<(Map<String>, Map<String>)> {
    with_verified(state, mission_path, id, |before, after| {
        Ok((before.clone(), after.clone()))
    })
}

/// The changed lines alone, for a person.
pub(crate) fn changed_lines(state: &Path, mission_path: &Path, id: &str) -> Result<String> {
    let patch = String::from_utf8(with_verified(state, mission_path, id, diff)?)?;
    let lines = patch
        .split_once("\n@@")
        .and_then(|(_, rest)| rest.split_once('\n'));
    Ok(lines.context("no changed lines")?.1.into())
}

/// The path from the top of the repository to this folder in it. Nothing where the folder is the
/// top, or in no repository.
pub(crate) fn above(root: &Path) -> Result<String> {
    let above = project_git(root, &["rev-parse", "--show-prefix"], &[], None);
    let above = above.ok().filter(|out| out.success);
    let above = above.map(|out| String::from_utf8(out.stdout)).transpose()?;
    Ok(above.unwrap_or_default().trim_end_matches('\n').into())
}

/// The same files with names that begin at the top of the repository. Git passes over all others
/// without a word.
pub(crate) fn from_top(above: &str, files: &Map<String>) -> Map<String> {
    let named = |(name, text): (&String, &String)| (format!("{above}{name}"), text.clone());
    files.iter().map(named).collect()
}

/// `root` is the folder that the mission is about.
pub fn emit(state: &Path, mission_path: &Path, id: &str, root: &Path) -> Result<()> {
    let above = above(root)?;
    print(with_verified(state, mission_path, id, |before, after| {
        diff(&from_top(&above, before), &from_top(&above, after))
    })?)
}

/// A person reads it in a terminal. Git reads it from a pipe.
pub(crate) fn print(mut patch: Vec<u8>) -> Result<()> {
    let mut out = std::io::stdout().lock();
    if out.is_terminal() {
        patch = crate::show::plain(&String::from_utf8_lossy(&patch)).into();
    }
    Ok(out.write_all(&patch)?)
}

// Keep the run lock through construction and recheck the unlocked source
// and verified candidate before releasing any maps or patch bytes.
fn with_verified<T>(
    state: &Path,
    mission_path: &Path,
    id: &str,
    build: impl FnOnce(&Map<String>, &Map<String>) -> Result<T>,
) -> Result<T> {
    let dir = past_run(state, id)?;
    ensure!(
        dir.canonicalize()? == dir,
        "run directory contains a symlink"
    );
    let lock = dir.join("lock");
    regular(&lock)?;
    let guard = fs::File::open(lock)?;
    share(&guard).context("run is busy; wait for it to finish, then try again")?;
    let path = dir.join("record.json");
    let unreadable =
        "run record is missing or unreadable; restore record.json or run again with a new --id";
    regular(&path).context(unreadable)?;
    let rec: Record = read(&path).context(unreadable)?;
    ensure!(rec.id == id, "expected a run record with matching ID");
    ensure!(
        rec.status == "verified",
        "expected a verified run, but its status is {}; run again with a new --id",
        rec.status
    );

    let (mission, before) = inputs(mission_path, &rec.input_sha256)?;
    let after = candidate(&rec, &mission, &before)?;
    let result = build(&before, &after)?;
    let changed =
        "verified candidate changed; restore the run's candidate/ or run again with a new --id";
    holds(&dir.join("candidate"), &after).context(changed)?;
    inputs(mission_path, &rec.input_sha256)?;
    Ok(result)
}

/// The files as the last check saw them, if the record proves that it passed.
fn candidate(rec: &Record, mission: &Mission, before: &Map<String>) -> Result<Map<String>> {
    let id = rec.id.as_str();
    let baseline = hash(before)?;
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
    let check = rec
        .events
        .iter()
        .rev()
        .find(|event| event["event"] == "check")
        .context("missing check")?;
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
    let edits = rec.checked()?;
    ensure!(
        edits.keys().all(|p| mission.writable.contains(p)),
        "out-of-scope writer reply"
    );
    let after = with_edits(before, edits);
    ensure!(
        after != *before && hash(&after)? == expected,
        "writer output changed"
    );
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn odd_records_are_refused_or_give_the_checked_files() -> Result<()> {
        let mission: Mission = serde_json::from_value(json!({
            "version":1,"family":"fix","goal":"Fix it.","root":".","files":["a","b"],"writable":["a"],
            "verify":["true"],"budget":1,"timeout_ms":1000
        }))?;
        let files = |a: &str| Map::from([("a".into(), a.into()), ("b".into(), "same".into())]);
        let (before, after) = (files("old"), files("new"));
        let record = json!({
            "id":"fix","input_sha256":"","pool_sha256":"","policy_sha256":"","action":"one",
            "status":"verified","units":1,"candidate_sha256":hash(&after)?,
            "replies":{"1-writer-cpu":{"brief":"done","edits":{"a":"new"}}},
            "events":[
                {"run":"fix","event":"baseline","detail":{"passed":false,"snapshot_sha256":hash(&before)?}},
                {"run":"fix","event":"check","detail":{
                    "step":1,"passed":true,"changed":true,"snapshot_sha256":hash(&after)?}}
            ]
        });
        crate::odd::each(vec![record.to_string()], move |raw| {
            let Ok(rec) = serde_json::from_slice::<Record>(raw) else {
                return false;
            };
            let Ok(found) = candidate(&rec, &mission, &before) else {
                return false;
            };
            assert_eq!(found, after);
            true
        });
        Ok(())
    }

    #[test]
    fn odd_changes_survive_the_way_through_git() -> Result<()> {
        // Not here: Git refuses a backslash after .git, and Git 2.43 loses a
        // binary file in a folder whose name ends with a space.
        let names = [
            "-x",
            "a b/c",
            "\"q\"",
            "tab\t",
            "line\nend",
            "\u{202e}.rs",
            "日本",
            "a/.gitattributes",
            ".gitattributes",
            " b",
            "b ",
            "%00",
            "--- a",
            "x\\n",
        ];
        let lines = [
            "one",
            "one\r",
            "",
            "* text eol=crlf ident binary",
            "$Id$",
            "\\ No newline at end of file",
            "--- a/x",
            "+++ b/x",
            "@@ -1 +1 @@",
            "diff --git a/x b/x",
            "GIT binary patch",
        ]
        .map(String::from);
        let mut odd = crate::odd::Odd::new(7);
        let mut given = 0;
        while given < crate::odd::MANY {
            let mut text = || {
                let lines: Vec<_> = (0..odd.below(150)).map(|_| odd.text(&lines)).collect();
                given += lines.len();
                String::from_utf8_lossy(&lines.join(&b'\n')).into_owned()
            };
            let before: Map<_> = names
                .into_iter()
                .filter(|n| source_path(n))
                .map(|n| (n.to_owned(), text()))
                .collect();
            let after = before.keys().map(|n| (n.clone(), text())).collect();
            diff(&before, &after)?;
        }
        Ok(())
    }

    #[test]
    fn cumulative_diff_tracks_only_the_first_and_last_snapshot() -> Result<()> {
        let before = Map::from([
            ("lib/a".to_owned(), "original\n".to_owned()),
            ("lib/b".to_owned(), "pending\n".to_owned()),
        ]);
        let mut staged = before.clone();
        staged.insert("lib/a".into(), "intermediate\n".into());
        let mut after = staged.clone();
        after.insert("lib/a".into(), "final\n".into());
        after.insert("lib/b".into(), "done\n".into());
        assert!(String::from_utf8(diff(&before, &staged)?)?.contains("+intermediate\n"));
        assert!(String::from_utf8(diff(&staged, &after)?)?.contains("-intermediate\n"));
        let patch = String::from_utf8(diff(&before, &after)?)?;
        assert!(patch.contains("-original\n+final\n"));
        assert!(patch.contains("-pending\n+done\n"));
        assert!(!patch.contains("intermediate"));
        assert!(diff(&before, &before).is_err());
        after.remove("lib/b");
        let patch = String::from_utf8(diff(&before, &after)?)?;
        let gone = "deleted file mode 100644\n";
        assert!(patch.contains(gone) && patch.contains("\n-pending\n"));
        // Git needs the folder of the later files also if none is left.
        assert!(String::from_utf8(diff(&before, &Map::new())?)?.contains(gone));
        Ok(())
    }

    #[test]
    fn a_new_file_survives_the_way_through_git() -> Result<()> {
        let before = Map::from([("lib/a".to_owned(), "original\n".to_owned())]);
        let mut after = before.clone();
        after.insert("lib/added".into(), "fresh\n".into());
        let patch = String::from_utf8(diff(&before, &after)?)?;
        assert!(patch.contains("fresh\n"), "{patch}");
        assert!(patch.contains("lib/added"), "{patch}");
        let only = Map::from([("added".to_owned(), "fresh\n".to_owned())]);
        assert!(String::from_utf8(diff(&Map::new(), &only)?)?.contains("+fresh\n"));
        Ok(())
    }

    #[test]
    fn a_patch_outside_the_folder_or_over_the_limit_is_refused() {
        let before = Map::from([("a".to_owned(), "old\n".to_owned())]);
        let mut outside = before.clone();
        outside.insert("../outside".into(), "no\n".into());
        assert!(diff(&before, &outside).is_err());
        let mut linked = before.clone();
        linked.insert("a/../../outside".into(), "no\n".into());
        assert!(diff(&before, &linked).is_err());
        let mut huge = before.clone();
        huge.insert("added".into(), "x".repeat(MAX + 1));
        assert!(diff(&before, &huge).is_err());
        let mut grown = before.clone();
        grown.insert("a".into(), "x".repeat(MAX + 1));
        assert!(diff(&before, &grown).is_err());
    }
}

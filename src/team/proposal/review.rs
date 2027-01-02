//! Review an untrusted replacement map against the operator's original mission.
//! Only verify() runs its commands. A preview is never an execution receipt.
use super::*;
use crate::{
    Permissions,
    engine::{Engine, Verdict},
    patch,
    queue::Snapshot,
    show, spec,
};

const MAX_PATCH: usize = 768 * 1024;
/// So many characters of what a check printed. What failed stands at its end.
const MAX_OUTPUT: usize = 2000;

/// Why a check did not prove a change. One reason asks for another check and the others for
/// another change, so a person has to know which it was.
#[derive(Debug)]
pub(super) struct Fault {
    reason: &'static str,
    why: &'static str,
    /// The end of what the check printed. Only whoever ran it gets this, and it is not kept.
    output: String,
}

impl Fault {
    fn new(reason: &'static str, why: &'static str) -> Self {
        Self {
            reason,
            why,
            output: String::new(),
        }
    }

    /// Of a verdict about the new files.
    fn of(verdict: &Verdict) -> Self {
        let Some(said) = &verdict.said else {
            return Self::new(
                "guard_failed",
                "The check passes on the new files, but another check that has to keep passing \
                 does not.",
            );
        };
        let said = show::plain(&String::from_utf8_lossy(said));
        let said = said.trim_end();
        let cut = said.chars().count().saturating_sub(MAX_OUTPUT);
        let end: String = said.chars().skip(cut).collect();
        Self {
            output: if cut > 0 { format!("…{end}") } else { end },
            ..Self::new("check_failed", "The check does not pass on the new files.")
        }
    }

    pub(super) fn tell(&self, row: &mut Value) {
        row["reason"] = json!(self.reason);
        row["why"] = json!(self.why);
        if !self.output.is_empty() {
            row["output"] = json!(self.output);
        }
    }
}

pub(super) struct Review {
    pool: Pool,
    state: PathBuf,
    offer: Offer,
    mission: Mission,
    verifier: Map<String>,
    source: Map<String>,
    candidate: Map<String>,
    patch: String,
    candidate_sha256: String,
    review_sha256: String,
}

fn check_mission(path: &Path, offer: &Offer) -> Result<()> {
    // A deleted or moved mission file is named, not reported as a bare OS error.
    let raw = regular(path, spec::MAX)
        .with_context(|| format!("cannot read the mission file {}", path.display()))?;
    ensure!(
        path.canonicalize()? == offer.mission_path && digest(&raw) == offer.mission_sha256,
        "the reviewed mission file changed"
    );
    Ok(())
}

pub(super) fn capture(pool: &Pool, path: &Path, offer: &Offer) -> Result<Snapshot> {
    check_mission(path, offer)?;
    let snap = Snapshot::capture(path, pool)?;
    check_mission(path, offer)?;
    ensure!(
        !writable_program(&snap.mission),
        "a writable file cannot be the verifier program"
    );
    ensure!(
        snap.identity.input_sha256 == offer.input_sha256
            && snap.identity.definition_sha256 == offer.definition_sha256
            && snap.mission.goal == offer.goal
            && snap.mission.writable == offer.writable
            && file_digests(&snap.files) == offer.expected_file_sha256()
            && snap.files.values().all(|body| visible(body)),
        "the offered mission, files or verifier changed"
    );
    Ok(snap)
}

// Preserve normal source whitespace, including CRLF. Bare carriage returns,
// terminal controls and bidirectional overrides can conceal the reviewed diff.
pub(crate) fn visible(text: &str) -> bool {
    !text.replace("\r\n", "\n").contains(show::hides)
}

fn diff(before: &Map<String>, after: &Map<String>) -> Result<String> {
    // Git must both produce a textual review and reproduce the exact candidate
    // when it applies the complete patch to a disposable copy.
    let raw = patch::diff(before, after)?;
    ensure!(raw.len() <= MAX_PATCH, "proposal patch exceeds 768 KiB");
    let text = String::from_utf8(raw).context("proposal patch must be UTF-8")?;
    ensure!(
        text.starts_with("diff --git ")
            // An empty file has no lines to show when it goes away.
            && (text.contains("\n@@ ") || text.contains("\ndeleted file mode "))
            && visible(&text)
            && !text
                .lines()
                .any(|line| line == "GIT binary patch" || line.starts_with("Binary files ")),
        "expected a reviewable text patch"
    );
    Ok(text)
}

pub(super) fn inspect(
    (pool, of_team): (&Pool, &str),
    state: &Path,
    path: &Path,
    offer: &Offer,
    submission: &Submission,
) -> Result<Review> {
    submission.check(offer)?;
    let snap = capture(pool, path, offer)?;
    let verifier = snap
        .mission
        .verifier(path.parent().context("missing mission directory")?)?;
    ensure!(
        hash(&(&snap.mission, &snap.files, &verifier))? == offer.input_sha256,
        "the verifier changed during review"
    );
    let source = snap.files;
    ensure!(
        source.keys().all(|name| portable_path(name)),
        "expected portable source paths"
    );
    for name in submission.edits.keys() {
        let old = source
            .get(name)
            .context("proposal must edit existing files")?;
        ensure!(visible(old), "proposal requires plain text files");
    }
    let candidate = spec::with_edits(&source, &submission.edits);
    ensure!(
        candidate.values().map(String::len).sum::<usize>() <= spec::MAX,
        "proposal exceeds the mission size limit"
    );
    let mut patch = diff(&source, &candidate)?;
    // The names from the top are no part of this, so a check that an older Spool ran still counts.
    let patch_sha256 = digest(patch.as_bytes());
    let above = patch::above(&snap.root)?;
    if !above.is_empty() {
        patch = diff(
            &patch::from_top(&above, &source),
            &patch::from_top(&above, &candidate),
        )?;
    }
    let candidate_sha256 = hash(&candidate)?;
    let review_sha256 = hash(&(
        "team-proposal-review-v1",
        of_team,
        offer,
        submission,
        &verifier,
        &candidate_sha256,
        &patch_sha256,
    ))?;
    let review = Review {
        pool: pool.clone(),
        state: state.to_owned(),
        offer: offer.clone(),
        mission: snap.mission,
        verifier,
        source,
        candidate,
        patch,
        candidate_sha256,
        review_sha256,
    };
    review.recheck()?;
    Ok(review)
}

impl Review {
    pub(super) fn preview(&self) -> Value {
        json!({
            "review_sha256":self.review_sha256,
            "patch":self.patch, "patch_sha256":digest(self.patch.as_bytes()),
            "candidate_sha256":self.candidate_sha256,
            "input_sha256":self.offer.input_sha256,
            "definition_sha256":self.offer.definition_sha256,
            "request_sha256":self.offer.request_sha256,
            "verify":self.mission.verify, "guards":self.mission.guards,
            "timeout_ms":self.mission.timeout_ms, "verify_files":self.verifier,
            "verify_failure_line":self.mission.verify_failure_line
        })
    }

    pub(super) fn digest(&self) -> &str {
        &self.review_sha256
    }

    fn recheck(&self) -> Result<()> {
        capture(&self.pool, &self.offer.mission_path, &self.offer)?;
        Ok(())
    }

    fn engine<'a>(&'a self, mission: &'a Mission, permissions: &'a Permissions) -> Engine<'a> {
        Engine {
            pool: &self.pool,
            state: &self.state,
            permissions,
            mission,
            files: self.source.clone(),
            verifier: self.verifier.clone(),
            plans: Default::default(),
        }
    }

    fn check(
        &self,
        mission: &Mission,
        files: &Map<String>,
        active: &dyn Fn() -> Result<()>,
    ) -> Result<Verdict> {
        let permissions = Permissions::default();
        let engine = self.engine(mission, &permissions);
        let result = engine.assess_while(files, &|| {
            self.recheck()?;
            active()
        });
        self.recheck()?;
        result
    }

    #[cfg(test)]
    fn verify(&self) -> Result<bool> {
        Ok(self.verify_while(|| Ok(()))?.is_none())
    }

    /// Nothing, if the check proves the change.
    pub(super) fn verify_while(&self, active: impl Fn() -> Result<()>) -> Result<Option<Fault>> {
        if self
            .source
            .keys()
            .any(|name| !self.candidate.contains_key(name))
            && let Some(why) = self
                .engine(&self.mission, &Permissions::default())
                .needs_all()
        {
            return Ok(Some(Fault {
                output: why.into(),
                ..Fault::new(
                    "check_failed",
                    "The check cannot do without a file that this deletes.",
                )
            }));
        }
        // A failing regression guard alone is not evidence of the target bug.
        let mut primary = self.mission.clone();
        primary.guards.clear();
        if self.check(&primary, &self.source, &active)?.passed {
            return Ok(Some(Fault::new(
                "passed_before",
                "The check passes on the old files too, so it proves nothing about this change. \
                 It has to fail without the change. Correct the check, and offer it again under \
                 a new ID.",
            )));
        }
        let verdict = self.check(&self.mission, &self.candidate, &active)?;
        Ok((!verdict.passed).then(|| Fault::of(&verdict)))
    }

    pub(super) fn patch(&self) -> Result<String> {
        self.recheck()?;
        Ok(self.patch.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const TARGET: &str = "src/task file.txt";
    const BEFORE: &str = "before\n";
    const AFTER: &str = "after\n";

    struct Fixture {
        root: tempfile::TempDir,
        pool: Pool,
        offer: Offer,
        submission: Submission,
        files: Map<String>,
    }

    impl Fixture {
        fn new(configure: impl FnOnce(&mut Value, &Path)) -> Result<Self> {
            let root = tempfile::tempdir()?;
            let dir = root.path().canonicalize()?;
            fs::create_dir(dir.join("src"))?;
            fs::write(dir.join(TARGET), BEFORE)?;
            fs::write(dir.join("readonly"), "untouched")?;
            fs::write(dir.join("reference"), AFTER)?;
            fs::write(dir.join("expected"), AFTER)?;
            let pool = serde_json::from_value(json!({
                "version":1, "default":"one", "groups":{}, "resources":{}, "actions":{}
            }))?;
            let mut mission = json!({
                "version":1, "family":"proposal", "goal":"fix target", "root":".",
                "files":[TARGET,"readonly","reference"], "writable":[TARGET],
                "verify":["git","diff","--no-index","--quiet","--",TARGET,"reference"],
                "verify_files":["expected"], "budget":1, "timeout_ms":5000,
                "guards":[{"verify":["git","--version"],"timeout_ms":3000}]
            });
            configure(&mut mission, &dir);
            let mission_path = dir.join("mission.json");
            let bytes = serde_json::to_vec(&mission)?;
            fs::write(&mission_path, &bytes)?;
            let snapshot = Snapshot::capture(&mission_path, &pool)?;
            let offer = Offer {
                id: "example".into(),
                agent: "alice".into(),
                input_sha256: snapshot.identity.input_sha256,
                definition_sha256: snapshot.identity.definition_sha256,
                request_sha256: digest(b"example request"),
                goal: snapshot.mission.goal.clone(),
                files: Default::default(),
                file_sha256: Some(file_digests(&snapshot.files)),
                writable: snapshot.mission.writable.clone(),
                mission_path,
                mission_sha256: digest(&bytes),
            };
            let submission = Submission {
                actor: offer.agent.clone(),
                source: "mcp".into(),
                request_sha256: offer.request_sha256.clone(),
                edits: Map::from([(TARGET.into(), Some(AFTER.into()))]),
            };
            Ok(Self {
                root,
                pool,
                offer,
                submission,
                files: snapshot.files,
            })
        }

        fn inspect(&self) -> Result<Review> {
            inspect(
                (&self.pool, &hash(&self.pool)?),
                &self.root.path().join(".spool"),
                &self.offer.mission_path,
                &self.offer,
                &self.submission,
            )
        }
    }

    #[test]
    fn review_binds_the_exact_inputs_provenance_checks_and_round_trip() -> Result<()> {
        let mut f = Fixture::new(|_, _| {})?;
        let review = f.inspect()?;
        let row = review.preview();
        assert_eq!(row["review_sha256"], review.digest());
        assert_eq!(row["verify"][5], TARGET);
        assert_eq!(row["timeout_ms"], 5000);
        assert_eq!(
            row["guards"],
            json!([{"verify":["git","--version"],"timeout_ms":3000}])
        );
        let expected = f.root.path().join("expected").canonicalize()?;
        assert_eq!(
            row["verify_files"][expected.to_str().unwrap()],
            digest(AFTER.as_bytes())
        );
        let candidate = spec::with_edits(&f.files, &f.submission.edits);
        assert_eq!(row["candidate_sha256"], hash(&candidate)?);
        assert!(review.verify()?);
        let patch = review.patch()?;
        assert_eq!(row["patch"], patch);
        assert_eq!(row["patch_sha256"], digest(patch.as_bytes()));
        assert!(patch.contains("-before\n+after\n"));
        assert_eq!(fs::read_to_string(f.root.path().join(TARGET))?, BEFORE);
        assert!(!f.root.path().join(".spool").exists());
        assert_eq!(review.digest(), f.inspect()?.digest());
        f.submission.source = "file".into();
        assert_ne!(review.digest(), f.inspect()?.digest());
        let wrong = Some("wrong\n".into());
        f.submission.edits.insert(TARGET.into(), wrong);
        assert!(!f.inspect()?.verify()?);
        Ok(())
    }

    #[test]
    fn cannot_substitute_a_mission_or_drift_after_review() -> Result<()> {
        let f = Fixture::new(|_, _| {})?;
        let review = f.inspect()?;
        let copy = f.root.path().join("copy.json");
        fs::copy(&f.offer.mission_path, &copy)?;
        let pool = (&f.pool, &*hash(&f.pool)?);
        assert!(inspect(pool, f.root.path(), &copy, &f.offer, &f.submission).is_err());
        for name in ["mission.json", TARGET, "readonly", "expected"] {
            let path = f.root.path().join(name);
            let original = fs::read(&path)?;
            fs::write(&path, [original.as_slice(), b" "].concat())?;
            assert!(f.inspect().is_err());
            assert!(review.verify().is_err());
            assert!(review.patch().is_err());
            fs::write(path, original)?;
        }
        Ok(())
    }

    #[test]
    fn rejects_unbound_actors_bad_edits_and_unreviewable_diffs() -> Result<()> {
        let mut f = Fixture::new(|_, _| {})?;
        let saved = f.submission.clone();
        f.submission.actor = "bob".into();
        assert!(f.inspect().is_err());
        f.submission = saved.clone();
        f.submission.request_sha256 = digest(b"alternate");
        assert!(f.inspect().is_err());
        f.submission = saved;
        f.submission.edits.clear();
        assert!(f.inspect().is_err());
        for (name, text) in [
            ("readonly", "edited"),
            ("../outside", "edited"),
            ("src\\task file.txt", "edited"),
            (TARGET, BEFORE),
            (TARGET, "binary\0"),
            (TARGET, "fake\rtext"),
            (TARGET, "\x1b[2J"),
            (TARGET, "hidden\u{202e}name"),
        ] {
            f.submission.edits = Map::from([(name.into(), Some(text.into()))]);
            assert!(f.inspect().is_err());
        }
        assert!(visible("ok\r\n\tline\n"));
        let without = diff(&f.files, &Map::from([(TARGET.into(), BEFORE.into())]))?;
        assert!(without.contains("deleted file mode") && without.contains("-untouched"));
        let mut large = f.files.clone();
        large.insert(TARGET.into(), "x".repeat(MAX_PATCH));
        assert!(diff(&f.offer.files, &large).is_err());
        let binary = Map::from([(TARGET.into(), "a\0b".into())]);
        let other = Map::from([(TARGET.into(), "c\0d".into())]);
        assert!(diff(&binary, &other).is_err());
        Ok(())
    }

    #[test]
    fn a_check_that_reads_every_file_keeps_each_of_them() -> Result<()> {
        let mut f = Fixture::new(|mission, _| {
            mission["verify"] = json!([std::env::current_exe().unwrap(), "check"]);
        })?;
        f.submission.edits = Map::from([(TARGET.into(), None)]);
        let fault = f.inspect()?.verify_while(|| Ok(()))?.unwrap();
        assert_eq!(fault.reason, "check_failed");
        assert!(fault.output.contains("each has to stay"), "{fault:?}");
        Ok(())
    }

    #[test]
    fn primary_must_fail_and_candidate_must_pass_every_guard() -> Result<()> {
        let baseline = Fixture::new(|mission, _| {
            // The guard fails on the original and passes on the candidate.
            // With an already-green primary this cannot be a verified repair.
            mission["guards"][0]["verify"] = mission["verify"].clone();
            mission["verify"] = json!(["git", "--version"]);
        })?;
        assert!(!baseline.inspect()?.verify()?);
        let regression = Fixture::new(|mission, _| {
            mission["guards"][0]["verify"] = json!([
                "git",
                "diff",
                "--no-index",
                "--quiet",
                "--",
                TARGET,
                "readonly"
            ]);
        })?;
        assert!(!regression.inspect()?.verify()?);
        let wrong_failure = Fixture::new(|mission, _| {
            mission["verify_hints"] = json!({"target":"fix"});
            mission["verify_failure_line"] = json!("required diagnostic");
        })?;
        let checked = wrong_failure.inspect()?;
        assert_eq!(
            checked.preview()["verify_failure_line"],
            "required diagnostic"
        );
        assert!(checked.verify().is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn preview_runs_no_verifier_and_verification_rechecks_checkout_drift() -> Result<()> {
        let f = Fixture::new(|mission, dir| {
            mission["verify"] = json!([
                "sh",
                "-c",
                r#"printf changed > "$1"; exit 1"#,
                "test",
                dir.join("readonly")
            ]);
        })?;
        let review = f.inspect()?;
        let _ = review.preview();
        assert_eq!(
            fs::read_to_string(f.root.path().join("readonly"))?,
            "untouched"
        );
        assert!(review.verify().is_err());
        assert!(review.patch().is_err());
        Ok(())
    }
}

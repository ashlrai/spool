//! A checked case is public numerical data. Replaying it needs no workspace
//! and must never reopen a contributor's original file or run a supplied job.
use super::*;
use crate::requests::CaseFormat;

const CHANGED: &str = "This case is no longer current. Check it again before saving.";
const PATCH_HELP: &str = "Could not create the patch. Check that Git is installed and the challenge is open, or choose Save JSON.";

pub(super) fn destination(name: &str) -> Option<PathBuf> {
    FileDialog::new()
        .set_title("Save verified result to a new file")
        .set_file_name(name)
        .save_file()
}

pub(super) fn persist(path: &Path, bytes: &[u8]) -> Result<Value> {
    // Validate the receipt path before committing a file. Serializing an
    // arbitrary native path with json! can panic after a successful save.
    let file = path_str(path)?;
    let parent = path.parent().context("Missing destination")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("Choose a new file. Existing files stay unchanged.")?;
    Ok(json!({"file":file,"bytes":bytes.len()}))
}

impl Bridge {
    pub(super) fn public_case(&self, args: &[&str]) -> Result<Value> {
        let record = self.engine.json(None, args, None)?;
        ensure!(
            record["version"] == 1
                && record["case_sha256"]
                    .as_str()
                    .is_some_and(|hash| hash.len() == 64
                        && hash
                            .bytes()
                            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
                && serde_json::to_vec(&record)?.len() <= 4096,
            "Expected a verified public case"
        );
        self.current()?.checked_case = Some(record.clone());
        Ok(record)
    }

    pub(super) fn save_case(
        &self,
        digest: &str,
        format: CaseFormat,
        choose: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> Result<Value> {
        let record = self
            .current()?
            .checked_case
            .as_ref()
            .filter(|record| record["case_sha256"] == digest)
            .cloned()
            .context(CHANGED)?;
        let challenge = identifier(record["challenge"].as_str().context(CHANGED)?)?;
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("case.json");
        let output = dir.path().join("verified");
        std::fs::write(&input, serde_json::to_vec(&record)?)?;
        let mut args = vec![
            "community",
            "check",
            path_str(&input)?,
            "--out",
            path_str(&output)?,
        ];
        // The CLI rechecks both evidence and digest, rejects covered patches,
        // and verifies each Git diff on a disposable copy before emitting it.
        let (extension, replay) = match format {
            CaseFormat::Json => ("json", self.engine.json(None, &args, None)?),
            CaseFormat::Patch => {
                args.push("--patch");
                (
                    "patch",
                    self.engine.json(None, &args, None).context(PATCH_HELP)?,
                )
            }
        };
        ensure!(replay == record, CHANGED);
        let bytes = read_limited(&output)?;
        let Some(path) = choose(&format!("case-{challenge}.{extension}")) else {
            return Ok(Value::Null);
        };
        // The picker may stay open across a new check or factory switch.
        // Never hold the session mutex across a picker or an engine call.
        let current = self.current()?;
        ensure!(current.checked_case.as_ref() == Some(&record), CHANGED);
        persist(&path, &bytes)
    }

    pub(super) fn artifact(
        &self,
        ws: &Workspace,
        id: &str,
        kind: Artifact,
        choose: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> Result<Value> {
        identifier(id)?;
        let (args, ext) = match kind {
            Artifact::Patch => (vec!["queue", "patch", id], "patch"),
            Artifact::Contribution => (vec!["community", "export", id], "json"),
            Artifact::ContributionPatch => (vec!["community", "export", id, "--patch"], "patch"),
        };
        let result = self.engine.bytes(Some(&ws.file), &args, None);
        let bytes = match kind {
            Artifact::ContributionPatch => result.context(PATCH_HELP)?,
            _ => result?,
        };
        let Some(path) = choose(&format!("{id}.{ext}")) else {
            return Ok(Value::Null);
        };
        persist(&path, &bytes)
    }
}

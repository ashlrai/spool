//! A repair can make a test quiet instead of making it pass, as one with a skip or a `return`
//! more does.
use super::{Tree, called_test, mentions};
use crate::{checks, contribute::hook, prove::beside};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// Whether this repair can be such a one. What failed has to pass on the new code with the tests
/// and their settings as they were, and it has to be something that fails here without the repair.
pub(super) fn quiet(tree: &Tree, fixed: &str, ids: &[String], tests: &[&String]) -> Result<bool> {
    let head = &*format!("{fixed}^");
    let work = tree.beside("delivery-repair", fixed)?;
    let args = ["diff-tree", "-r", "--no-renames", "--name-only", "-z"];
    let files = work.text(&[&args[..], &[head, fixed]].concat())?;
    let files: Vec<_> = files.split_terminator('\0').collect();
    let text = |commit: &str, file: &str| {
        let out = work.git(&["cat-file", "blob", &format!("{commit}:{file}")], &[])?;
        Ok::<_, anyhow::Error>(out.success.then_some(out.stdout))
    };
    let texts = |commit: &str| -> Result<BTreeMap<String, Vec<u8>>> {
        let all = files.iter().map(|file| {
            let text = text(commit, file)?;
            Ok(text.map(|text| ((*file).to_owned(), text)))
        });
        all.filter_map(Result::transpose).collect()
    };
    if beside::changed(&texts(head)?, &texts(fixed)?) {
        return Ok(true);
    }
    let run = checks::commands(&text(head, checks::FILE)?.unwrap_or_default());
    // The main file of a program is code.
    let code = |file: &str| {
        let name = file.rsplit('/').next();
        name.is_some_and(|name| ["__init__.py", "lib.rs", "main.rs"].contains(&name))
    };
    let own = |file: &&&str| {
        let named = tests.iter().any(|test| *test == **file) || mentions(&run, file);
        named || called_test(file) || hook(file) && !code(file)
    };
    let own: Vec<_> = files.iter().filter(own).copied().collect();
    if own.is_empty() {
        return Ok(false);
    }
    let back = work.part(fixed, true, &own)?;
    let made = work.stack(fixed, &[(back, "The tests as they were".into())], false)?;
    let before = made[0]
        .as_deref()
        .context("the tests as they were do not fit")?;
    Ok(!work.delivery_checks(before, ids)?.is_empty()
        || work.delivery_checks(head, ids)?.is_empty())
}

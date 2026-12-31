//! Keep each area on files the project still has. A listed path that was
//! deleted is dropped. A listed test that is gone is replaced by a test the
//! command already runs, or by the usual test beside the remaining source.
use super::{Area, Tree};
use anyhow::Result;
use std::{collections::BTreeSet, path::Path};

/// Areas whose remaining files can still be named, with tests that exist when
/// a replacement is known. A path that was never in the project stays, so the
/// area can wait for it.
pub(super) fn fit(listed: &[Area], tree: &Tree) -> Result<Vec<Area>> {
    let gone = deleted(listed, tree)?;
    let mut out = Vec::new();
    for area in listed {
        if let Some(area) = one(area, &tree.dir, &gone) {
            out.push(area);
        } else {
            eprintln!(
                "area {} names only files that the project no longer has",
                area.id
            );
        }
    }
    Ok(out)
}

fn one(area: &Area, dir: &Path, gone: &BTreeSet<String>) -> Option<Area> {
    let mut area = area.clone();
    area.files = keep(&area.files, dir, gone);
    area.read = keep(&area.read, dir, gone);
    area.tests = tests(&area, dir, gone);
    (!area.files.is_empty() && !area.tests.is_empty()).then_some(area)
}

/// Drop a path the project deleted. Keep one that is there, and one that was
/// never there, so a part can wait for a file that is not committed yet.
fn keep(names: &[String], dir: &Path, gone: &BTreeSet<String>) -> Vec<String> {
    names
        .iter()
        .filter(|name| dir.join(name).is_file() || !gone.contains(*name))
        .cloned()
        .collect()
}

fn tests(area: &Area, dir: &Path, gone: &BTreeSet<String>) -> Vec<String> {
    let exist: Vec<_> = area
        .tests
        .iter()
        .filter(|name| dir.join(name).is_file())
        .cloned()
        .collect();
    let (mut named, guessed) = named(&area.test, dir);
    if !exist.is_empty() {
        // The command runs other tests than the ones listed. Those are the ones
        // a change has to extend, or every attempt ends with no new test. What
        // only runs them, or only has a name in common, is none of them.
        let kind = |name: &String| Path::new(name).extension().map(ToOwned::to_owned);
        let other = |name: &String| exist.iter().all(|had| kind(had) != kind(name));
        if !named.is_empty()
            && !named.iter().any(other)
            && exist.iter().all(|name| !named.contains(name))
        {
            return named;
        }
        let mut tests = exist;
        for name in &area.tests {
            if !dir.join(name).is_file() && !gone.contains(name) && !tests.contains(name) {
                tests.push(name.clone());
            }
        }
        return tests;
    }
    named.extend(guessed);
    if !named.is_empty() {
        return named;
    }
    let found = beside(&area.files, dir);
    if !found.is_empty() {
        return found;
    }
    keep(&area.tests, dir, gone)
}

/// The tests of all areas that have one of these files. Where only one area has it, a change
/// there has passed them already, and nobody else wrote a test for it.
pub(super) fn tests_of(areas: &[Area], files: &BTreeSet<String>) -> BTreeSet<String> {
    let mut tests = BTreeSet::new();
    for file in files {
        let have = areas.iter().filter(|area| area.files.contains(file));
        let have: Vec<_> = have.collect();
        if have.len() > 1 {
            tests.extend(have.iter().flat_map(|area| area.tests.iter().cloned()));
        }
    }
    tests
}

/// Tests that the command names, if they exist, and other files that it could
/// mean: a script among the tests, or a test with the name of an argument.
fn named(command: &[String], dir: &Path) -> (Vec<String>, Vec<String>) {
    let (mut out, mut guessed) = (Vec::new(), Vec::new());
    let mut args = command.iter();
    while let Some(arg) = args.next() {
        if arg == "--test" {
            if let Some(name) = args.next() {
                push_file(&mut out, dir, &format!("tests/{name}.rs"));
            }
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        for name in [arg.clone(), format!("{}.py", arg.replace('.', "/"))] {
            let sure = called_test(&name);
            push_file(if sure { &mut out } else { &mut guessed }, dir, &name);
        }
        if let Some(stem) = Path::new(arg).file_stem().and_then(|s| s.to_str()) {
            push_file(&mut guessed, dir, &format!("tests/{stem}.rs"));
        }
    }
    guessed.retain(|name| !out.contains(name));
    (out, guessed)
}

fn beside(files: &[String], dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for name in files {
        let path = Path::new(name);
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let parent = path.parent().unwrap_or(Path::new(""));
        if name.ends_with(".py") {
            push_file(
                &mut out,
                dir,
                &parent.join(format!("test_{stem}.py")).to_string_lossy(),
            );
        }
        if name.ends_with(".rs") {
            push_file(&mut out, dir, &format!("tests/{stem}.rs"));
        }
    }
    out
}

fn push_file(out: &mut Vec<String>, dir: &Path, name: &str) {
    let name = name.replace('\\', "/");
    if name.is_empty() || out.iter().any(|had| had == &name) {
        return;
    }
    if dir.join(&name).is_file() && test_path(&name) {
        out.push(name);
    }
}

fn test_path(name: &str) -> bool {
    name.starts_with("tests/") || called_test(name)
}

/// Whether the file is a test by its own name, wherever it is.
fn called_test(name: &str) -> bool {
    let file = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    file.starts_with("test_") || file.ends_with("_test.py") || file.starts_with("check")
}

/// Listed paths that are not there and that the project once had. A history can have many
/// thousands of others, so Git is asked about these alone, and only if there are any.
fn deleted(listed: &[Area], tree: &Tree) -> Result<BTreeSet<String>> {
    let names = |a: &Area| [&a.files[..], &a.tests, &a.read].concat();
    let mut asked: Vec<_> = listed.iter().flat_map(names).collect();
    asked.retain(|name| !tree.dir.join(name).is_file());
    if asked.is_empty() {
        return Ok(BTreeSet::new());
    }
    let out = tree.git(
        &[
            // A name is no pattern.
            "--literal-pathspecs",
            "log",
            "HEAD",
            // They can be too many for a command line.
            "--stdin",
            // Also what came and went on a branch that was merged.
            "--full-history",
            "--diff-filter=D",
            "--pretty=format:",
            "--name-only",
            "--no-renames",
            // Without this it puts a name with a letter such as ö in quotes.
            "-z",
        ],
        format!("--\n{}\n", asked.join("\n")).as_bytes(),
    )?;
    if !out.success {
        return Ok(BTreeSet::new());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let names = text.split('\0').filter(|name| !name.is_empty());
    Ok(names.map(str::to_owned).collect())
}

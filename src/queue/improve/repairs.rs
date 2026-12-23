use super::*;

pub(super) const FILES: &[&str] = &["package-lock.json", "package.json"];

fn reachability(repair: &Value) -> String {
    let location = &repair["reachability_location"];
    let reached = match repair["reached"].as_str() {
        Some("imported") => match (location["file"].as_str(), location["line"].as_u64()) {
            (Some(file), Some(line)) => {
                let file = file.replace('`', "\\u{60}");
                let file = file.escape_debug();
                let note = if repair["reachability_type_reference"].as_bool() == Some(true) {
                    "; possible type reference, may be erased at compile time"
                } else {
                    ""
                };
                format!("imported (`{file}:{line}`{note})")
            }
            _ => "unknown".into(),
        },
        Some("not imported") => "not imported".into(),
        _ => "unknown".into(),
    };
    let method = repair["reachability_method"]
        .as_str()
        .unwrap_or("No import evidence available");
    format!(
        "Reached: {reached}.\n\nMethod: {method}. This is package import evidence, not proof that the vulnerable code runs."
    )
}

pub(crate) fn run(path: &Path) -> Result<Value> {
    prepare(path, crate::news::repair_all)
}

fn prepare(path: &Path, scan: impl FnOnce(&Path) -> Result<Value>) -> Result<Value> {
    let (program, repo) = Program::project(path)?;
    let Some(area) = program.npm_repairs else {
        return Ok(json!({"version": 1, "status": "disabled", "proposed": 0, "proposals": []}));
    };
    let mut report = scan(&repo)?;
    let proposals = propose(&repo, &area, program.npm_repair_prs.as_deref(), &report)?;
    let proposed = proposals
        .iter()
        .filter(|row| row["status"] == "proposed")
        .count();
    if let Some(repairs) = report["repairs"].as_array_mut() {
        for repair in repairs {
            if let Some(row) = repair.as_object_mut() {
                row.remove("patch");
            }
        }
    }
    report["proposed"] = json!(proposed);
    if program.npm_repair_prs.is_some() {
        if proposals.iter().any(|row| row["status"] == "failed") {
            report["status"] = json!("error");
        }
        report["opened"] = json!(
            proposals
                .iter()
                .filter(|row| row["delivery"]["status"] == "opened")
                .count()
        );
    }
    report["proposals"] = json!(proposals);
    Ok(report)
}

fn propose(repo: &Path, area: &str, into: Option<&str>, report: &Value) -> Result<Vec<Value>> {
    let repairs = report["repairs"]
        .as_array()
        .context("missing npm repairs")?;
    let mut repairs = repairs
        .iter()
        .filter(|row| row["status"] == "tested")
        .peekable();
    if repairs.peek().is_none() {
        return Ok(vec![]);
    }
    let base = report["base"]
        .as_str()
        .context("missing npm repair baseline")?;
    ensure!(
        matches!(base.len(), 40 | 64) && base.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid npm repair baseline"
    );
    Tree::detached(repo, base, |tree| {
        let ship = into.map(ship::Ship::repair_prs);
        let hub = ship.as_ref().map(|ship| ship::Hub::new(ship, tree, repo));
        let forge = hub.as_ref().map(|hub| hub.repair_repo(base)).transpose()?;
        Ok(repairs
            .map(|repair| {
                proposal(tree, base, area, repair, hub.as_ref().zip(forge.as_deref()))
                    .unwrap_or_else(|error| {
                        json!({
                            "area":area, "package":repair["package"], "version":repair["version"],
                            "status":"failed", "reason":format!("{error:#}")
                        })
                    })
            })
            .collect())
    })
}

fn proposal(
    tree: &Tree,
    base: &str,
    area: &str,
    repair: &Value,
    delivery: Option<(&ship::Hub<'_>, &str)>,
) -> Result<Value> {
    let field = |key: &str| {
        repair[key]
            .as_str()
            .with_context(|| format!("missing npm repair {key}"))
    };
    let (package, version, fixed) = (field("package")?, field("version")?, field("fixed")?);
    let patch = field("patch")?;
    let id = hash(&(base, package, version, fixed))?;
    let branch = format!("spool/npm-repairs/{id}");
    let reference = format!("refs/heads/{branch}");
    let mut row = json!({"area":area, "package":package, "version":version, "branch":branch});
    let exists = || {
        tree.git(&["show-ref", "--verify", "--quiet", &reference], &[])
            .map(|out| out.success)
    };
    let known = exists()?;
    if known && delivery.is_none() {
        row["status"] = json!("already_proposed");
        return Ok(row);
    }
    let title = format!("Repair npm {package} from {version} to {fixed}");
    let change = (patch.as_bytes().to_vec(), title.clone());
    let commit = tree
        .stack(base, &[change], false)?
        .pop()
        .flatten()
        .context("tested npm repair no longer applies")?;
    ensure!(
        tree.files(&commit)?.as_slice() == FILES,
        "npm repair changed files outside its area"
    );
    let created = !known
        && tree
            .git(&["update-ref", &reference, &commit, ""], &[])?
            .success;
    if created {
        row["status"] = json!("proposed");
        row["commit"] = json!(commit);
    } else if exists()? {
        row["status"] = json!("already_proposed");
    } else {
        bail!("cannot create npm repair proposal {branch}");
    }
    if let Some((hub, repo)) = delivery {
        let on = tree.text(&["rev-parse", "--verify", &reference])?;
        if on != commit {
            let expected = tree.text(&["rev-parse", &format!("{commit}^{{tree}}")])?;
            ensure!(
                tree.text(&["rev-list", "--parents", "-n", "1", &on])? == format!("{on} {base}")
                    && tree.text(&["rev-parse", &format!("{on}^{{tree}}")])? == expected,
                "local repair branch {branch} no longer holds just the tested repair"
            );
        }
        let ids = repair["advisories"]
            .as_array()
            .context("missing npm advisories")?;
        let ids: Vec<&str> = ids
            .iter()
            .map(|id| id.as_str().context("invalid advisory ID"))
            .collect::<Result<_>>()?;
        ensure!(
            !ids.is_empty() && repair["test_exit"] == 0,
            "missing repair test evidence"
        );
        let body = format!(
            "OSV advisories: {}\n\nFixed version: `{fixed}` (was `{version}`).\n\nTest: `npm test` passed (exit 0) on the isolated repair.\n\n{}",
            ids.iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", "),
            reachability(repair)
        );
        let cause = hash(&(hub.target(), package, version))?;
        let head = format!("spool/npm-repair-prs/{cause}");
        row["delivery"] = hub.offer_repair(repo, &head, &on, &title, &body)?;
        row["delivery"]["branch"] = json!(head);
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn opt_in_opens_two_repair_pulls_on_a_local_forge() -> Result<()> {
        use std::{env, os::unix::fs::PermissionsExt, process::Command};

        let key = "SPOOL_REPAIR_FORGE_FIXTURE";
        let Some(root) = env::var_os(key) else {
            let room = tempfile::tempdir()?;
            let root = room.path().canonicalize()?;
            fs::write(
                root.join("gh"),
                r#"#!/bin/sh
set -eu
cd "$HOME"
case "$1 $2" in
  'repo view') echo '{"url":"https://github.example/fixture/project"}';;
  'pr list'|'pr create')
    op=$2
    target=
    shift 2
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --head) branch=$2;;
        --base) target=$2;;
        --repo) test "$2" = github.example/fixture/project;;
      esac
      shift 2
    done
    id=${branch##*/}
    if [ "$op" = list ]; then
      for file in ${target:-*}."$id".body; do
        if [ -f "$file" ]; then
          printf '[{"number":7,"url":"https://github.example/fixture/project/pull/7","isCrossRepository":false,"baseRefName":"%s"}]\n' "${file%%.*}"
          exit 0
        fi
      done
      echo '[]'
    else
      git --git-dir=remote.git show-ref --quiet --verify "refs/heads/$branch"
      test ! -f "$target.$id.body"
      test ! -f "$target.fail"
      cat > "$target.$id.body"
      echo 'https://github.example/fixture/project/pull/7'
    fi;;
  *) exit 1;;
esac
"#,
            )?;
            fs::set_permissions(root.join("gh"), fs::Permissions::from_mode(0o755))?;
            let dirs = std::iter::once(root.clone()).chain(
                env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>(),
            );
            let out = Command::new(env::current_exe()?)
                .args([
                    "opt_in_opens_two_repair_pulls_on_a_local_forge",
                    "--nocapture",
                ])
                .env(key, &root)
                .env("PATH", env::join_paths(dirs)?)
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()?;
            ensure!(
                out.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Ok(());
        };
        let root = PathBuf::from(root);
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {args:?} failed");
            Ok(String::from_utf8(out.stdout)?)
        };
        git(&["init", "-q", "-b", "main"])?;
        let patch = |text: &str, generate: bool| -> Result<String> {
            for file in FILES {
                fs::write(root.join(file), text)?;
            }
            if generate {
                git(&[
                    "diff",
                    "--binary",
                    "HEAD",
                    "--",
                    "package.json",
                    "package-lock.json",
                ])
            } else {
                Ok(String::new())
            }
        };
        patch("a 1.0.0\nb 1.0.0\n", false)?;
        git(&["add", "--", "package.json", "package-lock.json"])?;
        git(&["commit", "-qm", "Fixture"])?;
        git(&["clone", "-q", "--bare", ".", "remote.git"])?;
        git(&[
            "remote",
            "add",
            "origin",
            root.join("remote.git").to_str().unwrap(),
        ])?;
        let base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        git(&["tag", "-a", "-m", "Local only", "local-only"])?;
        git(&["config", "push.followTags", "true"])?;
        let first = patch("a 1.0.1\nb 1.0.0\n", true)?;
        let second = patch("a 1.0.0\nb 1.0.1\n", true)?;
        let scan = |_: &Path| {
            Ok(json!({"base":base,"repairs":[
                {"status":"tested","package":"a","version":"1.0.0","fixed":"1.0.1","patch":first,"advisories":["OSV-a","GHSA-a"],"test_exit":0,
                 "reached":"imported","reachability_location":{"file":"src/main.js","line":7},"reachability_method":"Static scan of committed JS/TS source"},
                {"status":"tested","package":"b","version":"1.0.0","fixed":"1.0.1","patch":second,"advisories":["OSV-b"],"test_exit":0,
                 "reached":"imported","reachability_location":{"file":"src/types.ts","line":4},"reachability_type_reference":true,
                 "reachability_method":"Static scan of committed JS/TS source"},
                {"status":"tests_failed","package":"c"}
            ]}))
        };
        let program = root.join("improve.json");
        let mut config = json!({"version":1,"repo":".","budget":1,"npm_repairs":"deps","ship":{},"areas":[{
            "id":"deps", "files":FILES, "tests":["test.js"], "test":["npm","test"]
        }]});
        let branch_count = || {
            git(&[
                "ls-remote",
                "--heads",
                "origin",
                "refs/heads/spool/npm-repair-prs/*",
            ])
            .map(|text| text.lines().count())
        };
        save(&program, &config)?;
        assert_eq!(prepare(&program, scan)?["proposed"], 2);
        assert_eq!(branch_count()?, 0);
        config["npm_repair_prs"] = json!("main");
        save(&program, &config)?;
        let report = prepare(&program, scan)?;
        assert_eq!(report["opened"], 2);
        assert_eq!(branch_count()?, 2);
        let tags = git(&["ls-remote", "--tags", "origin"])?;
        assert!(tags.is_empty(), "{tags}");
        git(&["config", "--unset", "push.followTags"])?;
        for (row, (advisory, evidence)) in report["proposals"].as_array().unwrap().iter().zip([
            ("OSV-a", "Reached: imported (`src/main.js:7`)"),
            (
                "OSV-b",
                "Reached: imported (`src/types.ts:4`; possible type reference, may be erased at compile time)",
            ),
        ]) {
            let branch = row["delivery"]["branch"].as_str().unwrap();
            let local = git(&["rev-parse", row["branch"].as_str().unwrap()])?;
            assert!(git(&["ls-remote", "--heads", "origin", branch])?.starts_with(local.trim()));
            let body = fs::read_to_string(
                root.join(format!("main.{}.body", branch.rsplit('/').next().unwrap())),
            )?;
            for evidence in [
                advisory,
                "Fixed version: `1.0.1`",
                "`npm test` passed (exit 0)",
                evidence,
                "Method: Static scan of committed JS/TS source",
                "not proof that the vulnerable code runs",
        ] {
                assert!(body.contains(evidence), "{body}");
            }
        }
        assert_eq!(prepare(&program, scan)?["opened"], 0);
        assert_eq!(branch_count()?, 2);
        assert!(git(&["ls-remote", "--heads", "origin", "main"])?.starts_with(&base));
        let head = report["proposals"][0]["delivery"]["branch"]
            .as_str()
            .unwrap();
        let previous = git(&["ls-remote", "--heads", "origin", head])?;
        let id = head.rsplit('/').next().unwrap();
        fs::rename(
            root.join(format!("main.{id}.body")),
            root.join(format!("maintainer.{id}.body")),
        )?;
        git(&["commit", "--allow-empty", "-qm", "New baseline"])?;
        git(&["push", "-q", "origin", "main"])?;
        let newer = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let updated = prepare(&program, |repo| {
            let mut report = scan(repo)?;
            report["base"] = json!(newer);
            Ok(report)
        })?;
        assert_eq!(updated["proposed"], 2);
        assert_eq!(updated["opened"], 0);
        assert_eq!(branch_count()?, 2);
        assert_eq!(git(&["ls-remote", "--heads", "origin", head])?, previous);
        assert_eq!(updated["proposals"][0]["delivery"]["status"], "retargeted");
        assert_eq!(updated["proposals"][0]["delivery"]["base"], "maintainer");
        assert!(!root.join(format!("main.{id}.body")).exists());

        git(&["push", "-q", "origin", "HEAD:other"])?;
        config["npm_repair_prs"] = json!("other");
        save(&program, &config)?;
        let against_other = |repo: &Path| {
            let mut report = scan(repo)?;
            report["base"] = json!(newer);
            Ok(report)
        };
        let other = prepare(&program, against_other)?;
        assert_eq!(other["opened"], 2);
        assert_eq!(branch_count()?, 4);

        git(&["push", "-q", "origin", "HEAD:mixed"])?;
        config["npm_repair_prs"] = json!("mixed");
        save(&program, &config)?;
        let mixed = prepare(&program, |repo| {
            let mut report = against_other(repo)?;
            report["repairs"][0]["patch"] = json!("not a Git patch");
            Ok(report)
        })?;
        assert_eq!(mixed["proposals"][0]["status"], "failed");
        assert_eq!(mixed["proposals"][0]["package"], "a");
        assert_eq!(mixed["opened"], 1);
        assert_eq!(mixed["status"], "error");
        assert_eq!(branch_count()?, 5);

        git(&["push", "-q", "origin", "HEAD:retry"])?;
        config["npm_repair_prs"] = json!("retry");
        save(&program, &config)?;
        fs::write(root.join("retry.fail"), "")?;
        let failed = prepare(&program, against_other)?;
        assert_eq!(failed["opened"], 0);
        assert_eq!(failed["status"], "error");
        assert_eq!(failed["proposals"][0]["reason"], "`gh pr` failed");
        assert_eq!(branch_count()?, 7);
        fs::remove_file(root.join("retry.fail"))?;
        git(&["commit", "--allow-empty", "-qm", "New retry baseline"])?;
        git(&["push", "-q", "origin", "HEAD:retry"])?;
        let retry_base = git(&["rev-parse", "HEAD"])?.trim().to_owned();
        let retry = prepare(&program, |repo| {
            let mut report = scan(repo)?;
            report["base"] = json!(retry_base);
            Ok(report)
        })?;
        assert_eq!(retry["opened"], 2, "{retry}");
        assert_ne!(retry["status"], "error");
        assert_eq!(branch_count()?, 7);
        Ok(())
    }

    #[test]
    fn only_opted_in_tested_pins_get_one_independent_local_proposal_each() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let git = |args: &[&str]| -> Result<String> {
            let out = transport::project_git(&root, args, &[], None)?;
            ensure!(out.success, "git {} failed in the fixture", args[0]);
            Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
        };
        git(&["init", "-q"])?;
        let text = |a: &str, b: &str| format!("{{\n  \"a\": \"{a}\",\n  \"b\": \"{b}\"\n}}\n");
        let write = |a: &str, b: &str| -> Result<()> {
            for file in FILES {
                fs::write(root.join(file), text(a, b))?;
            }
            Ok(())
        };
        write("1.0.0", "1.0.0")?;
        git(&["add", "--", "package.json", "package-lock.json"])?;
        git(&["commit", "-qm", "Fixture"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        let original_branch = git(&["symbolic-ref", "HEAD"])?;
        let refs = || {
            git(&[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads/spool/npm-repairs",
            ])
        };
        let program = root.join("improve.json");
        let mut config = json!({"version":1,"repo":".","budget":1,"areas":[{
            "id":"dependencies", "files":FILES, "tests":["test.js"], "test":["npm","test"]
        }]});
        save(&program, &config)?;
        let disabled = prepare(&program, |_| panic!("a disabled program must not scan"))?;
        assert_eq!(disabled["proposed"], 0);
        assert_eq!(disabled["status"], "disabled");
        assert!(refs()?.is_empty());

        config["npm_repairs"] = json!("dependencies");
        save(&program, &config)?;
        write("1.0.1", "1.0.0")?;
        let first = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
        write("1.0.0", "1.0.1")?;
        let second = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
        write("9.0.0", "9.0.0")?;
        let scan = |repo: &Path| {
            assert_eq!(repo, root);
            Ok(json!({"base":base, "tested_repairs":2, "repairs":[
                {"status":"tested","package":"a","version":"1.0.0","fixed":"1.0.1","patch":first},
                {"status":"tested","package":"b","version":"1.0.0","fixed":"1.0.1","patch":second},
                {"status":"no_fixed_version_listed","package":"c","fixes":[{
                    "status":"not_listed","mitigation":"Remove or replace the dependency."
                }]}
            ]}))
        };
        let result = prepare(&program, scan)?;
        assert_eq!(result["proposed"], 2);
        assert_eq!(result["repairs"][2]["status"], "no_fixed_version_listed");
        assert_eq!(refs()?.lines().count(), 2);
        let branches = result["proposals"].as_array().unwrap();
        for (row, (a, b)) in branches
            .iter()
            .zip([("1.0.1", "1.0.0"), ("1.0.0", "1.0.1")])
        {
            let branch = row["branch"].as_str().unwrap();
            assert_eq!(git(&["rev-parse", &format!("{branch}^")])?, base);
            for file in FILES {
                assert_eq!(
                    git(&["show", &format!("{branch}:{file}")])?,
                    text(a, b).trim_end()
                );
            }
        }
        let repeat = prepare(&program, scan)?;
        assert_eq!(repeat["proposed"], 0);
        assert_eq!(repeat["proposals"][0]["status"], "already_proposed");
        assert_eq!(refs()?.lines().count(), 2);
        assert_eq!(git(&["rev-parse", "HEAD"])?, base);
        assert_eq!(git(&["symbolic-ref", "HEAD"])?, original_branch);
        assert_eq!(
            fs::read_to_string(root.join("package.json"))?,
            text("9.0.0", "9.0.0")
        );
        assert_eq!(
            git(&["worktree", "list", "--porcelain"])?
                .matches("worktree ")
                .count(),
            1
        );

        let try_repair = |parent: &str, fixed: &str| -> Result<()> {
            write(fixed, "1.0.0")?;
            let patch = format!("{}\n", git(&["diff", "--binary", "HEAD"])?);
            let scan = |_: &Path| {
                Ok(json!({"base":parent,"repairs":[
                    {"status":"tested","package":"a","version":"1.0.0","fixed":fixed,"patch":patch}
                ]}))
            };
            let result = prepare(&program, scan)?;
            assert_eq!(result["proposed"], 1, "{result}");
            let row = &result["proposals"][0];
            let branch = row["branch"].as_str().unwrap();
            assert_eq!(git(&["rev-parse", &format!("{branch}^")])?, parent);
            assert_eq!(
                git(&["show", &format!("{branch}:package.json")])?,
                text(fixed, "1.0.0").trim_end()
            );
            let repeat = prepare(&program, scan)?;
            assert_eq!(repeat["proposals"][0]["status"], "already_proposed");
            assert_eq!(git(&["rev-parse", branch])?, row["commit"]);
            Ok(())
        };
        try_repair(&base, "1.0.2")?;
        write("1.0.0", "1.0.0")?;
        git(&["commit", "--allow-empty", "-qm", "New baseline"])?;
        try_repair(&git(&["rev-parse", "HEAD"])?, "1.0.1")?;
        assert_eq!(refs()?.lines().count(), 4);
        Ok(())
    }
}

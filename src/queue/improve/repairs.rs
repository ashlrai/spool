use super::*;

pub(super) const FILES: &[&str] = &["package-lock.json", "package.json"];

pub(crate) fn run(path: &Path) -> Result<Value> {
    prepare(path, crate::news::repair_all)
}

fn prepare(path: &Path, scan: impl FnOnce(&Path) -> Result<Value>) -> Result<Value> {
    let (program, repo) = Program::project(path)?;
    let Some(area) = program.npm_repairs else {
        return Ok(json!({"version": 1, "status": "disabled", "proposed": 0, "proposals": []}));
    };
    let mut report = scan(&repo)?;
    let proposals = propose(&repo, &area, &report)?;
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
    report["proposals"] = json!(proposals);
    Ok(report)
}

fn propose(repo: &Path, area: &str, report: &Value) -> Result<Vec<Value>> {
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
        repairs
            .map(|repair| proposal(tree, base, area, repair))
            .collect()
    })
}

fn proposal(tree: &Tree, base: &str, area: &str, repair: &Value) -> Result<Value> {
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
    if exists()? {
        row["status"] = json!("already_proposed");
        return Ok(row);
    }
    let title = format!("Repair npm {package} from {version} to {fixed}");
    let change = (patch.as_bytes().to_vec(), title);
    let commit = tree
        .stack(base, &[change], false)?
        .pop()
        .flatten()
        .context("tested npm repair no longer applies")?;
    ensure!(
        tree.files(&commit)?.as_slice() == FILES,
        "npm repair changed files outside its area"
    );
    if tree
        .git(&["update-ref", &reference, &commit, ""], &[])?
        .success
    {
        row["status"] = json!("proposed");
        row["commit"] = json!(commit);
    } else if exists()? {
        row["status"] = json!("already_proposed");
    } else {
        bail!("cannot create npm repair proposal {branch}");
    }
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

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

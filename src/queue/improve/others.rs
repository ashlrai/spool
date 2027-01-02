//! What others work on: files that a branch on GitHub changes and that are not
//! merged yet. The loop asks about them last, because whoever lands second mostly
//! has to begin again.
use super::*;
use ship::{Delivery, Hub, Ship, strange};

/// Where their branches are kept, away from those that Git shows.
const KEPT: &str = "refs/spool/others/";
const MINUTE: Duration = Duration::from_secs(60);
/// A branch without a commit for so many seconds holds nobody up.
const DAY: u64 = 86_400;

#[derive(Default)]
pub struct Others {
    /// Nobody is asked before.
    next: Option<Instant>,
    /// What the branch that ends with this commit changes.
    branches: BTreeMap<String, BTreeSet<String>>,
}

impl Others {
    pub fn look(&mut self, tree: &Tree, ship: &Ship, (d, log): (&Delivery, &[Change])) {
        if self.next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        self.next = Some(Instant::now() + MINUTE);
        // This is only about the order, so what cannot be read stops nothing.
        if let Ok(branches) = self.read(tree, ship, d, log) {
            self.branches = branches;
        }
    }

    pub fn have(&self, area: &Area) -> bool {
        let mut files = area.own();
        files.any(|file| self.branches.values().any(|theirs| theirs.contains(file)))
    }

    fn read(
        &self,
        tree: &Tree,
        ship: &Ship,
        d: &Delivery,
        log: &[Change],
    ) -> Result<BTreeMap<String, BTreeSet<String>>> {
        let all = format!("+refs/heads/*:{KEPT}*");
        let fetch = ["git", "fetch", "--quiet", "--no-tags", "--prune"];
        let argv = [&fetch[..], &[&ship.remote, &all]].concat();
        ensure!(Hub::call(&tree.dir, &argv, &[])?.success, "cannot fetch");
        let (into, own) = (
            format!("{KEPT}{}", ship.into),
            format!("{KEPT}{}", d.branch(tree)),
        );
        let open = format!("--no-merged={into}");
        let format = "--format=%(objectname) %(committerdate:unix) %(refname)";
        let mut branches = BTreeMap::new();
        for row in tree.text(&["for-each-ref", &open, format, KEPT])?.lines() {
            let mut row = row.splitn(3, ' ');
            let (Some(commit), Some(at), Some(name)) = (row.next(), row.next(), row.next()) else {
                continue;
            };
            if at.parse::<u64>()? + DAY < now() {
                continue;
            }
            // Another factory can have a branch of that name.
            if name == own && (d.sent(&commit.to_owned()) || !strange(tree, log, &into, commit)?) {
                continue;
            }
            let files = match self.branches.get(commit) {
                Some(files) => files.clone(),
                None => {
                    let since = format!("{into}...{commit}");
                    let diff = ["diff", "--name-only", "--no-renames", "-z", &since];
                    match tree.git(&diff, &[]) {
                        Ok(out) if out.success => paths(&out.stdout),
                        // Leave the commit out so the next poll retries it.
                        _ => continue,
                    }
                }
            };
            branches.insert(commit.to_owned(), files);
        }
        Ok(branches)
    }
}

fn paths(raw: &[u8]) -> BTreeSet<String> {
    raw.split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .filter_map(|path| std::str::from_utf8(path).ok())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_only_the_invalid_utf8_path() {
        assert_eq!(
            paths(b" leading\0bad\xff\0\"quoted\"\n \0"),
            BTreeSet::from([" leading".to_owned(), "\"quoted\"\n ".to_owned()])
        );
    }

    #[test]
    fn other_branch_files_keep_their_exact_names() -> Result<()> {
        let room = tempfile::tempdir()?;
        let repo = room.path();
        let git = |args: &[&str]| -> Result<()> {
            let out = transport::project_git(repo, args, &[], None)?;
            ensure!(out.success, "git {args:?} failed");
            Ok(())
        };
        git(&["init", "-b", "main"])?;
        fs::create_dir(repo.join("src"))?;
        fs::write(repo.join("src/old.rs"), "old\n")?;
        git(&["add", "src/old.rs"])?;
        git(&["commit", "-m", "base"])?;
        git(&["clone", "--bare", ".", "remote.git"])?;

        git(&["checkout", "-b", "other"])?;
        git(&["mv", "src/old.rs", "src/new.rs"])?;
        fs::write(repo.join("src/café.rs"), "coffee\n")?;
        git(&["add", "src/café.rs"])?;
        git(&["commit", "-m", "rename and add"])?;
        // A branch with no merge base makes the three-dot diff fail.
        git(&["checkout", "--orphan", "unrelated"])?;
        git(&["commit", "-m", "unrelated"])?;
        git(&["push", "remote.git", "other", "unrelated"])?;

        let ship: Ship = serde_json::from_value(json!({
            "remote": repo.join("remote.git"), "into": "main"
        }))?;
        Tree::detached(repo, "HEAD", |tree| {
            let mut others = Others::default();
            others.look(tree, &ship, (&Delivery::default(), &[]));
            let area = |file: &str| -> Result<Area> {
                Ok(serde_json::from_value(json!({
                    "id": "code", "files": [file], "tests": ["tests/code.rs"],
                    "test": ["cargo", "test"]
                }))?)
            };
            for file in ["src/café.rs", "src/old.rs", "src/new.rs"] {
                assert!(others.have(&area(file)?), "missed {file}");
            }
            assert!(!others.have(&area("src/untouched.rs")?));
            assert!(!others.branches.contains_key(&tree.head()?));
            Ok(())
        })
    }
}

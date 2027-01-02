//! With `ship`, what people add to the project comes from GitHub. Without it, a running loop
//! takes it from the branch that was checked out when it began.
use super::*;

pub(super) struct Follow {
    branch: String,
    /// The last commit there that the loop looked at.
    seen: String,
    /// It does not look again before.
    next: Instant,
}

fn said(repo: &Path, args: &[&str]) -> Result<Option<String>> {
    let out = crate::transport::project_git(repo, args, &[], None)?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok((out.success && !said.is_empty()).then_some(said))
}

impl Follow {
    /// None if no branch is checked out. Nobody can tell then where the next commit will be.
    pub(super) fn new(repo: &Path) -> Result<Option<Self>> {
        let Some(branch) = said(repo, &["symbolic-ref", "-q", "HEAD"])? else {
            return Ok(None);
        };
        let seen = said(repo, &["rev-parse", "HEAD"])?.unwrap_or_default();
        Ok(Some(Self {
            branch,
            seen,
            next: Instant::now(),
        }))
    }

    /// Whether there was something new that the loop goes on with.
    pub(super) fn step(&mut self, p: &mut Round, repo: &Path) -> Result<bool> {
        if Instant::now() < self.next {
            return Ok(false);
        }
        let new = said(repo, &["rev-parse", "--verify", "--quiet", &self.branch])?;
        let Some(new) = new.filter(|new| *new != self.seen) else {
            return Ok(false);
        };
        self.seen = new;
        let (start, head) = (Instant::now(), p.tree.head()?);
        let taken = p.tree.take(&self.seen).and_then(|_| p.sound());
        // Its owner may never see what a loop in the background prints.
        let failing = taken.as_ref().err().and_then(|error| error.downcast_ref());
        p.progress.left_aside =
            failing.map(|Unsound(failing, _)| (self.seen.clone(), failing.clone()));
        // Where the checks take long and somebody commits often, most of the time stays for
        // the work.
        self.next = Instant::now() + 10 * start.elapsed();
        if let Err(error) = taken {
            // Said last, so that it is true for whoever reads it.
            p.tree.text(&["reset", "--hard", &head])?;
            eprintln!("the loop goes on without the last commit of the project: {error:#}");
            return Ok(false);
        }
        Ok(true)
    }
}

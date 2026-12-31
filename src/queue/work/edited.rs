//! A shift takes up an edit of its pool by itself. What runs keeps what it began with.
use super::*;

#[cfg(test)]
thread_local! {
    static PARSES: Cell<usize> = const { Cell::new(0) };
}

/// The pool file as the shift read it last.
pub(super) struct Source<'a> {
    pub(super) path: &'a Path,
    opts: &'a Options,
    seen: Option<PoolStamp>,
    raw: Vec<u8>,
    /// Since when its newest version cannot be used.
    pub(super) waits: Option<Instant>,
}

impl<'a> Source<'a> {
    fn empty(path: &'a Path, opts: &'a Options) -> Self {
        Self {
            path,
            opts,
            seen: None,
            raw: vec![],
            waits: None,
        }
    }

    /// `pool` is what the program read when it started.
    pub(super) fn new(path: &'a Path, opts: &'a Options, pool: &Pool) -> Result<Self> {
        let mut new = Self::empty(path, opts);
        let seen = PoolStamp::read(path);
        let raw = fs::read(path)?;
        crate::io_counts::read(raw.len());
        new.allowed(&raw)?;
        // An edit since then is taken up at the first look.
        if hash(&crate::spec::parse::<Pool>(path, &raw)?)? == hash(pool)? {
            (new.seen, new.raw) = (seen, raw);
        }
        Ok(new)
    }

    pub(super) fn refresh(path: &'a Path, opts: &'a Options) -> Result<(Self, Pool)> {
        let mut source = Self::empty(path, opts);
        if let Some(pool) = source.edited()? {
            return Ok((source, pool));
        }
        eprintln!("Waiting for a readable queue pool.");
        loop {
            thread::sleep(Duration::from_millis(75));
            if let Some(pool) = source.edited()? {
                return Ok((source, pool));
            }
        }
    }

    /// Whether the shift has what the file says.
    pub(super) fn current(&self) -> bool {
        self.waits.is_none() && self.seen.is_some() && PoolStamp::read(self.path) == self.seen
    }

    /// The new pool, once it can be read and may be used.
    pub(super) fn edited(&mut self) -> Result<Option<Pool>> {
        let seen = PoolStamp::read(self.path);
        let new = fs::read(self.path)
            .with_context(|| format!("read {}", self.path.display()))
            .and_then(|raw| {
                crate::io_counts::read(raw.len());
                Ok((self.load(&raw)?, raw))
            });
        match new {
            Ok((pool, raw)) => {
                (self.seen, self.raw, self.waits) = (seen, raw, None);
                Ok(pool)
            }
            Err(error) => {
                let since = *self.waits.get_or_insert_with(Instant::now);
                // An editor can leave it missing or cut off for a moment while it saves.
                if since.elapsed() < Duration::from_secs(5) {
                    return Ok(None);
                }
                Err(error)
            }
        }
    }

    fn load(&self, raw: &[u8]) -> Result<Option<Pool>> {
        self.allowed(raw)?;
        // An empty buffer means the shift has yet to accept its first pool.
        if !self.raw.is_empty() && raw == self.raw {
            return Ok(None);
        }
        #[cfg(test)]
        PARSES.set(PARSES.get() + 1);
        // Not from the file again: that may be another version by now.
        let pool: Pool = crate::spec::parse(self.path, raw)?;
        pool.validate()?;
        Ok(Some(pool))
    }

    fn allowed(&self, raw: &[u8]) -> Result<()> {
        let answer = self.opts.allowed_pool.as_deref();
        answer.map_or(Ok(()), |answer| app_allows(answer, self.path, raw))
    }
}

/// Who began this in the app decides there about each new version. The app keeps the
/// answer with a digest of the file and its place.
pub(crate) fn app_allows(answer: &Path, pool: &Path, raw: &[u8]) -> Result<()> {
    let answer: Value = read(answer).unwrap_or_default();
    let answer = &answer["workspace"];
    let place = pool.canonicalize()?;
    let version = [place.as_os_str().as_encoded_bytes(), &[0], raw].concat();
    ensure!(
        answer["access"]["trusted"] == true && answer["token"] == digest(&version),
        "The pool changed. Allow the new version in the app"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Args, FromArgMatches};

    #[test]
    fn rewriting_the_same_pool_skips_parsing_but_not_approval() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pool.json");
        let mut pool = json!({
            "version":1,"default":"work",
            "groups":{"local":{"slots":1,"billing":"local"}},
            "resources":{"a":{"group":"local","command":["unused"],"units":1,"context_bytes":4096}},
            "actions":{"work":{"writer":"a"}}
        });
        let raw = serde_json::to_vec(&pool)?;
        fs::write(&path, &raw)?;
        let initial: Pool = read(&path)?;
        initial.validate()?;
        let args =
            Options::augment_args(clap::Command::new("work")).try_get_matches_from(["work"])?;
        let opts = Options::from_arg_matches(&args)?;
        let mut source = Source::new(&path, &opts, &initial)?;
        assert!(source.current());
        PARSES.set(0);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_modified(UNIX_EPOCH)?;
        assert!(!source.current());
        assert!(source.edited()?.is_none());
        assert!(source.current());
        assert_eq!(PARSES.get(), 0);

        let answer = dir.path().join("allowed.json");
        let place = path.canonicalize()?;
        let version = [place.as_os_str().as_encoded_bytes(), &[0], &raw].concat();
        let approve = |trusted: bool| {
            let workspace = json!({"token":digest(&version),"access":{"trusted":trusted}});
            save(&answer, &json!({"workspace":workspace}))
        };
        approve(true)?;
        let mut app = Options::from_arg_matches(&args)?;
        app.allowed_pool = Some(answer.clone());
        let mut guarded = Source::new(&path, &app, &initial)?;
        approve(false)?;
        assert!(guarded.edited()?.is_none());
        assert!(guarded.waits.is_some());
        assert!(!guarded.current());
        guarded.waits = Some(Instant::now() - Duration::from_secs(5));
        assert_eq!(
            guarded.edited().unwrap_err().to_string(),
            "The pool changed. Allow the new version in the app"
        );
        approve(true)?;
        assert!(guarded.edited()?.is_none());
        assert!(guarded.current());
        assert_eq!(PARSES.get(), 0);

        pool["groups"]["local"]["slots"] = json!(2);
        fs::write(&path, serde_json::to_vec(&pool)?)?;
        assert_eq!(source.edited()?.unwrap().groups["local"].slots, 2);
        assert!(source.edited()?.is_none());
        assert_eq!(PARSES.get(), 1);
        Ok(())
    }
}

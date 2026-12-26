//! A shift takes up an edit of its pool by itself. What runs keeps what it began with.
use super::*;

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
        if hash(&serde_json::from_slice::<Pool>(&raw)?)? == hash(pool)? {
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
                let same = raw == self.raw;
                (self.seen, self.raw, self.waits) = (seen, raw, None);
                Ok((!same).then_some(pool))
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

    fn load(&self, raw: &[u8]) -> Result<Pool> {
        self.allowed(raw)?;
        // Not from the file again: that may be another version by now.
        let pool: Pool = crate::spec::parse(self.path, raw)?;
        pool.validate()?;
        Ok(pool)
    }

    /// Who began the shift in the app decides there about each new version. The app
    /// keeps the answer with a digest of the file and its place.
    fn allowed(&self, raw: &[u8]) -> Result<()> {
        let Some(answer) = &self.opts.allowed_pool else {
            return Ok(());
        };
        let answer: Value = read(answer).unwrap_or_default();
        let answer = &answer["workspace"];
        let place = self.path.canonicalize()?;
        let version = [place.as_os_str().as_encoded_bytes(), &[0], raw].concat();
        ensure!(
            answer["access"]["trusted"] == true && answer["token"] == digest(&version),
            "The pool changed. Allow the new version in the app"
        );
        Ok(())
    }
}

//! What of a loop stands still. It is read by whoever looks, also while the loop
//! itself hangs.
use super::{BTreeMap, Change, PathBuf, Progress, State, fs, issues::Tracker, load, running, ship};
use crate::{
    still::{Event, LANDING, ROUND, known},
    store::saved,
};
use serde_json::json;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Whether a loop runs here.
pub(crate) fn any(state: &Path) -> bool {
    let folders = fs::read_dir(state.join("improve")).into_iter().flatten();
    folders.flatten().any(|folder| running(&folder.path()))
}

/// How many open issues with the label of a loop wait for a worker.
pub(crate) fn waiting_issues(state: &Path) -> usize {
    let mut loops = Loops::default();
    let _ = loops.look(state);
    loops.issues()
}

/// How many changes landed since then, of all loops here.
pub(super) fn landed(state: &Path, since: u64) -> usize {
    let folders = fs::read_dir(state.join("improve")).into_iter().flatten();
    let all = folders
        .flatten()
        .filter_map(|folder| load(&folder.path()).ok());
    let landed = |c: &Change| c.state == State::Landed && c.at >= since;
    all.map(|progress| progress.log.iter().filter(|c| landed(c)).count())
        .sum()
}

/// Whether this loop asked for nothing at some time since then.
pub(super) fn idle(state: &Path, id: &str, since: u64) -> bool {
    let progress = load(&state.join("improve").join(id));
    progress.is_ok_and(|progress| progress.idle_at >= since)
}

/// What each loop saved last. It is read again only when that is new.
#[derive(Default)]
pub(crate) struct Loops(BTreeMap<PathBuf, (SystemTime, Progress)>);

impl Loops {
    /// How many open issues with the label of a loop waited for a worker at the last look.
    /// A person who paused a loop wants them to wait.
    pub(crate) fn issues(&self) -> usize {
        self.open().map(Tracker::waiting).sum()
    }

    /// The same, without the loops that have begun one of theirs.
    pub(crate) fn untouched(&self) -> usize {
        let idle = self.open().filter(|tracker| !tracker.begun());
        idle.map(Tracker::waiting).sum()
    }

    fn open(&self) -> impl Iterator<Item = &Tracker> {
        let all = self.0.iter();
        let open = all.filter(|(dir, _)| !dir.join("paused").exists());
        open.map(|(_, (_, progress))| &progress.tracker)
    }

    pub(crate) fn look(&mut self, state: &Path) -> Vec<Event> {
        let folders = fs::read_dir(state.join("improve")).into_iter().flatten();
        let mut rows = vec![];
        for dir in folders.filter_map(|folder| Some(folder.ok()?.path())) {
            let Some(time) = saved(&dir.join("progress.json")).filter(|_| running(&dir)) else {
                self.0.remove(&dir);
                continue;
            };
            if self.0.get(&dir).is_none_or(|(last, _)| *last != time)
                && let Ok(progress) = load(&dir)
            {
                self.0.insert(dir.clone(), (time, progress));
            }
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            let row = |(kind, row): (&str, Event)| Event {
                kind: kind.into(),
                // Of two requests, each stands still by itself.
                key: format!("{name}{}", row.key),
                ..row
            };
            let time = time.duration_since(UNIX_EPOCH).unwrap_or_default();
            // It saves at the end of each round, whatever came of that.
            let round = Event {
                since: time.as_secs(),
                // The step before has ended, however long that took.
                after: time.as_secs(),
                ..Event::new("one step takes that long", "It goes on once that ends.")
            };
            rows.push(row((ROUND, round)));
            if let Some((_, progress)) = self.0.get(&dir) {
                rows.extend(landing(progress).map(|found| row((LANDING, found))));
                rows.extend(ship::still(&progress.delivery).into_iter().map(row));
            }
        }
        rows
    }
}

/// Changes wait, and none of them lands.
fn landing(progress: &Progress) -> Option<Event> {
    let of = |state| {
        progress
            .log
            .iter()
            .filter(move |c: &&Change| c.state == state)
    };
    let first = of(State::Landing).map(|c| c.at).min()?;
    let waiting = of(State::Landing).count();
    // Those that landed together did so in the same moments.
    let mut landings: Vec<_> = of(State::Landed).map(|c| c.at / 60).collect();
    landings.sort_unstable();
    landings.dedup();
    let mut gaps: Vec<_> = landings.windows(2).map(|two| two[1] - two[0]).collect();
    gaps.sort_unstable();
    let last = landings.last().map_or(0, |minute| minute * 60);
    let since = first.max(last);
    let taken = of(State::Broke).filter(|c| c.at >= since);
    let taken = taken.max_by_key(|c| c.at);
    let job = taken.map(|c| &c.job);
    let landed = (last > 0).then_some(last);
    let evidence = [
        ("waiting", json!(waiting)),
        ("landed_at", json!(landed)),
        ("job", json!(job)),
    ];
    let broke = taken.and_then(|c| c.why.as_deref());
    let said = progress.trouble.as_deref().or(broke);
    let (why, does) = match (&progress.trouble, broke) {
        (Some(_), _) => (
            "the branch cannot take a change",
            "Spool tries again every five minutes.",
        ),
        (None, Some(_)) => (
            "a change failed a check with the others",
            "Spool set that change aside and goes on with the others.",
        ),
        (None, None) => (
            "it takes that long to try what waits",
            "Spool takes out what it finds a fault in.",
        ),
    };
    Some(Event {
        since,
        // The one that waited longest can be taken out.
        after: last.max(1),
        evidence: known(evidence),
        usual: gaps.get(gaps.len() / 2).map_or(0, |minutes| minutes * 60),
        ..Event::new(why, does).said("a check", said)
    })
}

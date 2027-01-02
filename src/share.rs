//! How much of each account Spool may use: everything, up to a share of every limit, or
//! only what would be lost when a plan starts over. One choice holds for the whole pool,
//! and an account can have its own. `Ledger::stage_at` keeps to it, so nothing that gives
//! out work can forget it.
use crate::{
    holdings::called,
    leftover,
    quota::Usage,
    spec::{Map, Pool},
    store::Ledger,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

/// The name under which the choice for the whole pool is kept. No group can have it.
const POOL: &str = "";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "how")]
enum Way {
    All,
    /// Until so many percent of a limit are used, whoever used them.
    Share {
        percent: u8,
    },
    Leftover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub struct Choice {
    way: Way,
    /// From then on it is as if nobody had chosen this.
    until: Option<u64>,
    /// What was chosen for good before it, and holds again after that.
    before: Option<Way>,
}

/// How the ledger has it. Up to 0.1.59, Spool took what holds until a time for all that was
/// ever chosen, and used everything after it. So with something chosen for good, such a
/// version finds the stricter of the two and no time.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    way: Way,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Way>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    now: Option<Now>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Now {
    #[serde(flatten)]
    way: Way,
    until: Option<u64>,
    before: Way,
}

impl From<Saved> for Choice {
    fn from(saved: Saved) -> Self {
        let Saved {
            way, until, before, ..
        } = saved;
        saved.now.map_or(Self { way, until, before }, |now| Self {
            way: now.way,
            until: now.until,
            before: Some(now.before),
        })
    }
}

impl From<Choice> for Saved {
    fn from(choice: Choice) -> Self {
        let Choice { way, until, before } = choice;
        let Some(before) = before else {
            return Self {
                way,
                until,
                before: None,
                now: None,
            };
        };
        Self {
            way: std::cmp::min_by_key(way, before, Way::most),
            until: None,
            before: None,
            now: Some(Now { way, until, before }),
        }
    }
}

impl Way {
    /// How much it lets go at most. What nobody would use is the least.
    fn most(&self) -> u8 {
        match self {
            Self::All => 101,
            Self::Share { percent } => 1 + percent,
            Self::Leftover => 0,
        }
    }
}

impl Choice {
    fn for_good(way: Way) -> Self {
        Self {
            way,
            until: None,
            before: None,
        }
    }

    /// What of it holds at this time, if anything.
    fn at(self, at: u64) -> Option<Self> {
        match self.until {
            Some(end) if at >= end => self.before.map(Self::for_good),
            _ => Some(self),
        }
    }
}

pub type Choices = Map<Choice>;

/// What would be lost, by account, and until when. Read from the history of the limits
/// once for each look at the ledger, and only if somebody chose it.
#[derive(Clone, Default)]
pub struct Lost {
    pub(crate) state: Option<PathBuf>,
    found: Arc<OnceLock<BTreeMap<String, u64>>>,
    history: Arc<OnceLock<leftover::History>>,
}

/// `80`, `claude=80%`, `codex=leftover` or `codex=pool`.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    account: String,
    /// None goes back to what holds for the pool.
    way: Option<Way>,
}

impl std::str::FromStr for Order {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let (account, way) = text.split_once('=').unwrap_or((POOL, text));
        let percent = way.strip_suffix('%').unwrap_or(way).parse();
        let way = match (way, percent) {
            ("all", _) | (_, Ok(100)) => Some(Way::All),
            ("leftover", _) => Some(Way::Leftover),
            ("pool", _) if account != POOL => None,
            (_, Ok(percent @ 1..100)) => Some(Way::Share { percent }),
            _ => return Err(
                "expected all, leftover or a share such as 80%, for one account as in claude=80%"
                    .into(),
            ),
        };
        if text.starts_with('=') {
            return Err("name the account before the =".into());
        }
        Ok(Self {
            account: account.into(),
            way,
        })
    }
}

/// `90m`, `6h` or `2d` from now, or the next time the clock shows `18:00`.
pub fn end(text: &str, at: u64) -> Result<u64> {
    let help = "expected a time such as 18:00, or how long, such as 90m, 6h or 2d";
    if let Some((hour, minute)) = text.split_once(':') {
        let (hour, minute): (u64, u64) = (hour.parse().context(help)?, minute.parse()?);
        ensure!(hour < 24 && minute < 60, help);
        let (day, there) = (24 * 3600, leftover::wall(at));
        let time = hour * 3600 + minute * 60;
        let ahead = (time + day - there % day) % day;
        let then = at + if ahead == 0 { day } else { ahead };
        // In the night when the clocks change it is an hour more or less until then.
        let right = (then + there + (then - at)).checked_sub(leftover::wall(then));
        // A time that the clock leaves out that night stays the one an hour later.
        let shows = |at: &u64| leftover::wall(*at) % day == time;
        return Ok(right.filter(shows).unwrap_or(then));
    }
    let unit = match text.chars().last() {
        Some('m') => 60,
        Some('h') => 3600,
        Some('d') => 24 * 3600,
        _ => bail!(help),
    };
    let many: u64 = text[..text.len() - 1].parse().context(help)?;
    ensure!((1..=10_000).contains(&many), help);
    Ok(at + many * unit)
}

/// Take in what somebody chose.
pub fn choose(
    pool: &Pool,
    ledger: &mut Ledger,
    orders: &[Order],
    until: Option<u64>,
) -> Result<()> {
    for order in orders {
        let id = &order.account;
        if id != POOL && !pool.groups.contains_key(id) {
            let all: Vec<_> = pool.groups.keys().map(String::as_str).collect();
            bail!("this pool has no account {id}. It has {}", all.join(", "));
        }
        let old = ledger.uses.get(id).copied();
        // One that has an end itself takes back what was there before that.
        let before = old.and_then(|old| old.until.map_or(Some(old.way), |_| old.before));
        let before = before.filter(|_| until.is_some());
        let choice = Choice {
            way: Way::All,
            until,
            before,
        };
        match order.way {
            // It is what holds when nobody chose anything.
            Some(Way::All) if id == POOL && before.is_none() => ledger.uses.remove(id),
            Some(way) => ledger.uses.insert(id.clone(), Choice { way, ..choice }),
            None if before.is_some() => bail!(
                "{id} would lose its own choice for good. Give {id}=pool without --until, \
                 or say what holds for it until then"
            ),
            None => ledger.uses.remove(id),
        };
    }
    ledger
        .uses
        .retain(|id, _| id == POOL || pool.groups.contains_key(id));
    Ok(())
}

impl Ledger {
    /// What holds for an account, and whether it has that of its own. A model on one's own
    /// computer has more tomorrow, so nothing holds for it.
    fn choice(&self, pool: &Pool, group: &str, at: u64) -> Option<(Choice, bool)> {
        if pool.groups[group].billing == "local" {
            return None;
        }
        let of = |id| self.uses.get(id)?.at(at);
        let all = || Choice::for_good(Way::All);
        Some(match of(group) {
            Some(own) => (own, true),
            None => (of(POOL).unwrap_or_else(all), false),
        })
    }

    /// What of an account would be lost at its next reset, and when that is.
    fn lost(&self, pool: &Pool, group: &str, at: u64, trial: Option<&Usage>) -> Option<u64> {
        let state = self.lost.state.as_ref()?;
        let history = || {
            self.lost
                .history
                .get_or_init(|| leftover::load(state))
                .clone()
        };
        let find = || {
            let windows = self.balances_with(pool, at, trial);
            leftover::unused_from(pool, history(), json!({ "windows": windows }), at)
        };
        if trial.is_some_and(|usage| !usage.is_empty()) {
            return find().get(group).copied().filter(|end| at < *end);
        }
        let found = self.lost.found.get_or_init(find);
        found.get(group).copied().filter(|end| at < *end)
    }

    /// The part of a limit that stays with the person, in its units. If several accounts
    /// share it, the one that keeps most counts.
    pub(crate) fn kept(&self, pool: &Pool, window: &str, at: u64) -> u64 {
        if self.uses.is_empty() {
            return 0;
        }
        let all = pool.resources.values();
        let users = all.filter(|r| pool.limits(r).any(|id| id == window));
        let most = users
            .filter_map(|r| match self.choice(pool, &r.group, at)?.0.way {
                Way::Share { percent } => Some(100 - u64::from(percent)),
                _ => None,
            })
            .max();
        let limit = u128::from(pool.windows[window].limit());
        (limit * u128::from(most.unwrap_or(0))).div_ceil(100) as u64
    }

    /// Whether a call may go to this worker at all, before anybody looks at its limits.
    pub(crate) fn may_use(
        &self,
        pool: &Pool,
        worker: &str,
        at: u64,
        trial: Option<&Usage>,
    ) -> Result<()> {
        let r = &pool.resources[worker];
        let Some((choice, _)) = self.choice(pool, &r.group, at) else {
            return Ok(());
        };
        // Whoever asks the leader uses the plan themselves. That is no spare work.
        ensure!(
            self.first
                || choice.way != Way::Leftover
                || self.lost(pool, &r.group, at, trial).is_some(),
            "{} gives only what would be lost, and now nothing would",
            r.group
        );
        // A key costs what it is used for. It has no whole to take a share of.
        if let Way::Share { percent } = choice.way
            && pool.groups[&r.group].billing != "api"
        {
            let mut limits = pool.limits(r).peekable();
            ensure!(
                limits.peek().is_some()
                    && limits.all(|id| self.usage.read_since_reset(pool, id, at)),
                "nobody knows what is left of {}, so {}% of it cannot be kept",
                r.group,
                100 - percent
            );
        }
        Ok(())
    }

    /// Charge a call, unless it would take what stays with the person.
    pub(crate) fn charge(&mut self, pool: &Pool, worker: &str, at: u64) -> Result<()> {
        if self.uses.is_empty() {
            return self.usage.charge(pool, worker, at);
        }
        let mut usage = self.usage.clone();
        usage.charge(pool, worker, at)?;
        self.check_kept(&usage, pool, worker, at)?;
        self.usage = usage;
        if self.lost.found.get().is_some() {
            self.lost.found = Arc::default();
        }
        Ok(())
    }

    pub(crate) fn check_kept(
        &self,
        usage: &Usage,
        pool: &Pool,
        worker: &str,
        at: u64,
    ) -> Result<()> {
        if self.uses.is_empty() {
            return Ok(());
        }
        for id in pool.limits(&pool.resources[worker]) {
            let kept = self.kept(pool, id, at);
            ensure!(
                kept == 0 || usage.remaining(pool, id, at)? >= kept,
                "{}% of {} stays for you",
                kept * 100 / pool.windows[id].limit().max(1),
                called(pool, id)
            );
        }
        Ok(())
    }

    /// Whether the choice for this account gives nothing now, whatever its limits say.
    pub(crate) fn closed(&self, pool: &Pool, group: &str, at: u64) -> bool {
        let way = self.choice(pool, group, at).map(|(choice, _)| choice.way);
        way == Some(Way::Leftover) && self.lost(pool, group, at, None).is_none()
    }

    /// The choice for an account as every view shows it. None for a model of one's own.
    pub(crate) fn told(&self, pool: &Pool, group: &str, at: u64) -> Option<Value> {
        let (Choice { way, until, before }, own) = self.choice(pool, group, at)?;
        let mut told = json!(way);
        let (mut open, mut says) = (None, String::new());
        match way {
            Way::All => says += "Everything",
            Way::Share { percent } => says += &format!("Up to {percent}%"),
            Way::Leftover => {
                open = self.lost(pool, group, at, None);
                says += "Only what would be lost";
                says += &match open {
                    Some(end) => format!(", now until {}", leftover::told(end, at)),
                    None => ", nothing now".into(),
                };
            }
        }
        if let Some(end) = until {
            says += &format!(", until {}", leftover::told(end, at));
        }
        says += &match before {
            Some(Way::All) => ", then everything".into(),
            Some(Way::Share { percent }) => format!(", then up to {percent}%"),
            Some(Way::Leftover) => ", then only what would be lost".into(),
            None => String::new(),
        };
        for (key, value) in [("until", json!(until)), ("lost_until", json!(open))] {
            if !value.is_null() {
                told[key] = value;
            }
        }
        told["own"] = json!(own);
        told["says"] = json!(says);
        Some(told)
    }

    /// What somebody chose for accounts and workers that the pool has no longer, as after they
    /// got another name there. It holds nothing back any more.
    pub(crate) fn strays(&self, pool: &Pool, at: u64) -> Option<String> {
        let uses = self.uses.iter();
        let uses = uses.filter(|(id, _)| *id != POOL && !pool.groups.contains_key(*id));
        let part = |(id, choice): (&String, &Choice)| match choice.at(at)?.way {
            Way::All => None,
            Way::Share { percent } => Some(format!("{id} may be used up to {percent}%")),
            Way::Leftover => Some(format!("{id} gives only what would be lost")),
        };
        let off = self
            .off
            .iter()
            .filter(|id| !pool.resources.contains_key(*id));
        let off = off.map(|id| format!("{id} is turned off"));
        let all: Vec<_> = uses.filter_map(part).chain(off).collect();
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// The choice for the whole pool.
    pub(crate) fn for_all(&self, at: u64) -> Value {
        let choice = self.uses.get(POOL).and_then(|choice| choice.at(at));
        choice.map_or_else(|| json!(Way::All), |choice| json!(choice))
    }
}

#[cfg(test)]
mod tests;

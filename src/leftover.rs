//! What each limit was like over time, and what will be left of it when it starts
//! over. That part is lost, so people and agents should know of it in time. The
//! ledger has only the last reading. This keeps the ones before it.
use crate::{
    extra::Needed,
    flow::places::Worked,
    holdings::{self, called, parts},
    quota::Window,
    spec::{Group, Map, Pool},
    store::{Ledger, now, replace},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

const FILE: &str = "usage.jsonl";
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
/// All of a limit, in hundredths of a percent.
const FULL: u64 = 10_000;
/// With less than this a limit counts as used up. One request can take more.
const LITTLE: u64 = 100;
/// So many seconds an end that stays can differ between two readings, because its provider
/// rounds it.
const WOBBLE: u64 = 10;
/// Readings go up and down a little by themselves. This much was given back.
const GIVEN: u64 = 500;
/// Some pools give a limit that never ends an enormous end. No sum with one before this
/// is too large to count.
pub(crate) const FAR: u64 = 1 << 40;
/// How many ended periods are kept of each limit. That is four weeks of five hours each,
/// the shortest that a plan has.
const PERIODS: usize = 135;
/// How many a report shows, and how far back it goes for the limit that decides what a plan
/// loses.
const SHOWN: usize = 5;
const FOUR_WEEKS: u64 = 28 * DAY;
/// What a plan should have left at most when it starts over.
const GOAL: u64 = 500;

/// What was left of a limit at some time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Level {
    at: u64,
    left_bps: u64,
    /// When the limit was to start over.
    ends_at: u64,
    /// When it did. Only the last reading of a period has this, and an early reset
    /// makes it earlier than `ends_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at: Option<u64>,
    /// When somebody looked again after that. An older Spool did not write it down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_at: Option<u64>,
    /// Of a credit, how much all of it is. A person says that and can correct it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<u64>,
    /// Of a limit of your own, how much it allows. A person can change that as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<u64>,
}

impl Level {
    pub(crate) fn new(at: u64, left_bps: u64, ends_at: u64) -> Self {
        Self {
            at,
            left_bps,
            ends_at,
            ended_at: None,
            next_at: None,
            of: None,
            limit: None,
        }
    }

    pub(crate) fn of(self, of: u64) -> Self {
        let of = Some(of);
        Self { of, ..self }
    }

    pub(crate) fn limit(self, limit: u64) -> Self {
        let limit = Some(limit);
        Self { limit, ..self }
    }

    /// What this reading would have been with the limit or credit of `new`. A credit keeps
    /// what was left of it, and a limit of your own what was used. None if both are the same.
    fn anew(&self, new: &Self) -> Option<Self> {
        let changed = |was: Option<u64>, is: Option<u64>| {
            was.zip(is).filter(|(was, is)| was != is && *is > 0)
        };
        let part = |bps: u64, (was, is): (u64, u64)| {
            (u128::from(bps) * u128::from(was) / u128::from(is)).min(FULL.into()) as u64
        };
        let left_bps = if let Some(sizes) = changed(self.of, new.of) {
            part(self.left_bps, sizes)
        } else {
            let sizes = changed(self.limit, new.limit)?;
            FULL - part(FULL.saturating_sub(self.left_bps), sizes)
        };
        Some(Self {
            left_bps,
            of: new.of,
            limit: new.limit,
            ..self.clone()
        })
    }

    fn makes_sense(&self) -> bool {
        self.left_bps <= FULL && self.at < self.ends_at && self.ends_at < FAR
    }

    /// When the period of this reading ended, if `next` is from a later one. A free
    /// reset gives back what was used. Others also start a new time.
    fn over(&self, next: &Self) -> Option<u64> {
        if next.at >= self.ends_at {
            return Some(self.ends_at);
        }
        // The time of an untouched limit can begin with its first use. Until then
        // its end moves along.
        let moved = self.left_bps < FULL && next.ends_at > self.ends_at + 10 * MINUTE;
        (moved || next.left_bps >= self.left_bps + GIVEN).then_some(next.at)
    }

    fn same(&self, next: &Self) -> bool {
        self.ended_at.is_none()
            && self.left_bps == next.left_bps
            && (self.ends_at == next.ends_at || self.left_bps == FULL)
    }
}

/// The readings of each window, oldest first.
pub(crate) type History = Map<Vec<Level>>;

#[derive(Serialize, Deserialize)]
struct Line {
    window: String,
    #[serde(flatten)]
    level: Level,
}

/// A line that cannot be read is left out, and the others still count.
pub(crate) fn load(state: &Path) -> History {
    let raw = fs::read(state.join(FILE)).unwrap_or_default();
    let mut all = History::new();
    for line in raw.split(|b| *b == b'\n') {
        if let Ok(Line { window, level }) = serde_json::from_slice(line)
            && level.makes_sense()
        {
            all.entry(window).or_default().push(level);
        }
    }
    all
}

/// Adds what the ledger just heard. Its lock is held meanwhile.
pub(crate) fn keep(state: &Path, ledger: &Ledger) -> Result<()> {
    let heard = ledger.heard.iter().cloned().chain(ledger.usage.counted());
    let heard: Vec<_> = heard.filter(|(_, level)| level.makes_sense()).collect();
    if heard.is_empty() {
        return Ok(());
    }
    let mut all = load(state);
    let before = all.clone();
    let at = now();
    for (window, level) in heard {
        let levels = all.entry(window).or_default();
        past(levels, at);
        note(levels, level);
    }
    if all == before {
        return Ok(());
    }
    let mut text = vec![];
    for (window, mut levels) in all {
        thin(&mut levels, at);
        for level in levels {
            let window = window.clone();
            serde_json::to_writer(&mut text, &Line { window, level })?;
            text.push(b'\n');
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(state)?;
    file.write_all(&text)?;
    replace(file, &state.join(FILE))
}

/// Whether the time of a limit has begun. That of an untouched one can begin with its
/// first use. Until then its end moves along, or its reader names one that is near.
fn begun(levels: &[Level]) -> bool {
    let Some((last, before)) = levels.split_last() else {
        return false;
    };
    let same = before.iter().rev().take_while(|l| l.same(last));
    // Two looks right after each other tell no more than one.
    let apart = |l: &&Level| last.at >= l.at + 2 * WOBBLE;
    match same.filter(apart).find(|l| l.left_bps == FULL) {
        Some(first) => {
            let moved = first.ends_at.abs_diff(last.ends_at);
            moved < MINUTE && moved + WOBBLE < last.at - first.at
        }
        None => last.left_bps < FULL || last.ends_at > last.at + HOUR,
    }
}

/// Somebody says that the same credit or limit was larger or smaller from the start. So
/// nothing was used or given back.
fn corrected(levels: &mut [Level], new: &Level) {
    let Some(last) = levels.last() else {
        return;
    };
    let other = last.ends_at.abs_diff(new.ends_at) > 10 * MINUTE;
    if new.at >= last.ends_at || other {
        return;
    }
    let now = levels.iter_mut().rev().take_while(|l| l.ended_at.is_none());
    for level in now {
        if let Some(anew) = level.anew(new) {
            *level = anew;
        }
    }
}

/// A clock that was ahead for a while leaves readings from the future. They would hold back
/// each one that comes until then, and they ended no period.
fn past(levels: &mut Vec<Level>, now: u64) {
    levels.retain(|level| level.at <= now);
    if let Some(last) = levels.last_mut()
        && last.next_at.is_some_and(|next| next > now)
    {
        (last.ended_at, last.next_at) = (None, None);
    }
}

fn note(levels: &mut Vec<Level>, new: Level) {
    if levels
        .last()
        .is_some_and(|last| new.at < last.at || *last == new)
    {
        return;
    }
    corrected(levels, &new);
    // One reading can be wrong. What the next one takes back never happened.
    if let [.., before, doubtful] = &mut levels[..]
        && (before.ended_at.is_some() || doubtful.over(&new).is_some())
        && before.over(&new).is_none()
    {
        (before.ended_at, before.next_at) = (None, None);
        levels.pop();
    }
    let begun = begun(levels);
    if let Some(last) = levels.last_mut() {
        last.ended_at = last.over(&new).filter(|_| begun);
        last.next_at = last.ended_at.map(|_| new.at);
    }
    levels.push(new);
}

/// Keeps a day in steps of ten minutes, the week before it by the hour, and of what
/// is older only how each period ended. What stayed the same needs two readings. The first
/// one stays, or what was used in the ten minutes after it would be unknown.
fn thin(levels: &mut Vec<Level>, now: u64) {
    let step = |l: &Level| match now - l.at {
        ..DAY => l.at / (10 * MINUTE) * (10 * MINUTE),
        _ => l.at / HOUR * HOUR,
    };
    let unchanged = |a: &Level, b: &Level, c: &Level| {
        // An end that moves along is something else than one that stays.
        a.same(b) && b.same(c) && (a.ends_at == b.ends_at) == (b.ends_at == c.ends_at)
    };
    let mut kept: Vec<Level> = vec![];
    // A clock that was ahead for a while leaves readings from the future.
    for level in levels.drain(..).filter(|l| l.at <= now) {
        if let Some(last) = kept.last()
            && last.ended_at.is_none()
            && (now - last.at > 8 * DAY
                || kept.len() > 1 && step(last) == step(&level)
                || matches!(&kept[..], [.., first, last] if unchanged(first, last, &level)))
        {
            kept.pop();
        }
        kept.push(level);
    }
    let ended = kept.iter().filter(|l| l.ended_at.is_some()).count();
    let mut older = ended.saturating_sub(PERIODS);
    kept.retain(|l| {
        let drop = older > 0 && l.ended_at.is_some();
        older -= usize::from(drop);
        !drop
    });
    *levels = kept;
}

/// When each period ended, the latest first, and its last reading. There is none for one
/// that went by while nobody looked, which only the `length` of a limit tells. Only if it is
/// `whole`, the periods are there that went by between two readings.
fn ended(
    levels: &[Level],
    length: Option<u64>,
    whole: bool,
    at: u64,
) -> Vec<(u64, Option<&Level>)> {
    let mut all = vec![];
    for (n, level) in levels.iter().enumerate() {
        let Some(end) = level.ended_at else {
            continue;
        };
        all.push((end, Some(level)));
        let last = n + 1 == levels.len();
        let length = length.filter(|_| whole);
        if let (Some(length), Some(next)) = (length, level.next_at.or(last.then_some(at))) {
            let missed = next.saturating_sub(end) / length;
            all.extend((1..=missed).map(|n| (end + n * length, None)));
        }
    }
    all.reverse();
    all
}

/// Whether much was left long before the end of its period. Somebody may have used it after
/// that, so it says only how much was left at most.
fn at_most(level: &Level, length: Option<u64>) -> bool {
    let end = level.ended_at.unwrap_or(level.ends_at);
    let long = |length: u64| end.saturating_sub(level.at) > length / 20;
    level.left_bps >= GOAL && end >= level.ends_at && length.is_some_and(long)
}

/// What a limit had left when it started over, the last time and on average of four weeks.
fn at_resets(
    limit: &str,
    read: bool,
    past: &[(u64, Option<&Level>)],
    length: Option<u64>,
    at: u64,
) -> Value {
    // What was there at one that came early nobody had the time to use.
    let due = |l: &Level| l.ended_at == Some(l.ends_at);
    let early = !past.is_empty();
    let past = past.iter().filter(|(_, l)| l.is_none_or(due));
    let past: Vec<_> = past.collect();
    let most = |l: &Level| at_most(l, length);
    let words = |most: bool| if most { "at most " } else { "" };
    let mut says = match past.first() {
        None if !read => format!("{limit} was not read yet."),
        None if early => format!("{limit} started over only early lately."),
        None => format!("{limit} has not started over since Spool reads it."),
        Some((_, None)) => format!("Nobody read what {limit} had left at its last reset."),
        Some((end, Some(l))) => {
            let (left, most) = (percent(l.left_bps as f64), most(l));
            let read = format!(", read {} before", span(end.saturating_sub(l.at)));
            let read = if most { &read[..] } else { "" };
            format!(
                "{limit} had {}{left} left at its last reset{read}.",
                words(most)
            )
        }
    };
    let lately = past.iter().filter(|(end, _)| end + FOUR_WEEKS >= at);
    let lately: Vec<_> = lately.map(|(_, l)| *l).collect();
    let read: Vec<_> = lately.iter().flatten().collect();
    let sum = read.iter().map(|l| l.left_bps).sum::<u64>();
    let average = sum.checked_div(read.len() as u64);
    let average_most = read.iter().any(|l| most(l));
    if let Some(average) = average {
        let not = match (average < GOAL, average_most) {
            (true, _) => "",
            (false, true) => "not surely ",
            (false, false) => "not ",
        };
        says += &format!(
            " Over four weeks it was {}{} on average, which is {not}under 5%.",
            words(average_most),
            percent(average as f64)
        );
    }
    let unread = lately.len() - read.len();
    if unread > 0 {
        says += &format!(" Of {} resets, {unread} had no reading.", lately.len());
    }
    let last = past.first().and_then(|(_, l)| *l);
    json!({"last_bps":last.map(|l| l.left_bps),"last_at_most":last.is_some_and(most),
        "average_bps":average,"average_at_most":average_most,
        "under_goal":average.map(|left| left < GOAL),"read":read.len(),"unread":unread,"says":says})
}

/// From each reading to the next, the latest first: since when, for how many seconds,
/// how many more before a reset nobody saw, and how much was used. While nothing was left,
/// nobody could use anything. That time says nothing about how fast it goes, so it is left
/// out. The `length` of a limit tells when its period began. It can be hours after the last
/// one ended.
fn steps(levels: &[Level], length: Option<u64>) -> impl Iterator<Item = (u64, f64, f64, f64)> {
    levels.windows(2).rev().filter_map(move |pair| {
        let (a, b) = (&pair[0], &pair[1]);
        let (from, had) = match a.ended_at {
            None if a.left_bps < LITTLE => return None,
            None => (a.at, a.left_bps),
            // Nobody saw what was used between the last reading and the reset.
            Some(end) if end < a.ends_at => (end, b.left_bps),
            Some(end) => {
                let began = length.map_or(end, |length| b.ends_at.saturating_sub(length));
                (began.clamp(end, b.at.max(end)), FULL)
            }
        };
        let seconds = b.at.saturating_sub(from) as f64;
        let unseen = from.saturating_sub(a.at) * u64::from(a.left_bps >= LITTLE);
        Some((from, seconds, unseen as f64, had as f64 - b.left_bps as f64))
    })
}

/// What was used in the last `span` seconds, and how many of them were seen.
fn used(levels: &[Level], length: Option<u64>, mut span: f64) -> (f64, f64) {
    let (mut much, mut time) = (0.0, 0.0);
    for (_, seconds, unseen, used) in steps(levels, length) {
        let part = ((span - time) / seconds).min(1.0);
        much += used * part;
        time += seconds * part;
        // They went by all the same. Without them a day of last week would count as the last.
        span -= unseen;
        if time >= span {
            break;
        }
    }
    (much.max(0.0), time)
}

/// How much of a limit was used while these jobs ran, and how many jobs that were. Each
/// job has the end of its last call and its milliseconds, and one that was seen in part
/// counts in part. Others may have used the limit too, so no job took more than this.
pub(crate) fn took(
    levels: &[Level],
    length: Option<u64>,
    since: u64,
    jobs: &[(u64, u64)],
) -> (f64, f64) {
    let (mut much, mut seen) = (0.0, 0.0);
    for (from, seconds, _, used) in steps(levels, length).take_while(|(from, ..)| *from >= since) {
        let (from, to) = (from as f64, from as f64 + seconds);
        let part = |&(end, ms): &(u64, u64)| {
            let (end, long) = (end as f64, (ms as f64 / 1000.0).max(1.0));
            (to.min(end) - from.max(end - long)).max(0.0) / long
        };
        let jobs: f64 = jobs.iter().map(part).sum();
        if jobs > 0.0 {
            much += used;
            seen += jobs;
        }
    }
    (much, seen)
}

/// How much of a limit an hour of a call takes, from the last tenth of it that was used, and
/// whether as much was seen. Many providers tell only full percents, so it can be one more.
/// That makes few calls look dear, and nobody gets many places before it is known what they
/// take.
fn per_call(
    levels: &[Level],
    length: Option<u64>,
    worked: impl Fn(u64, u64) -> f64,
) -> (f64, bool) {
    const TENTH: f64 = FULL as f64 / 10.0;
    let (mut much, mut hours) = (0.0, 0.0);
    for (from, seconds, _, used) in steps(levels, length) {
        let work = worked(from, from + seconds as u64);
        if work > 0.0 {
            much += used;
            hours += work;
        }
        if much >= TENTH {
            break;
        }
    }
    ((much.max(0.0) + LITTLE as f64) / hours, much >= TENTH)
}

/// How much of a limit goes in an hour, and whether only a shift takes that.
#[derive(Clone, Copy)]
struct Pace(f64, bool);

impl Pace {
    /// What was used in this time, in so much of which a shift ran. If that was most of it,
    /// nothing goes while none works.
    fn new((much, time): (f64, f64), ran: Option<f64>) -> Self {
        let (hours, ran) = (time / HOUR as f64, ran.unwrap_or(0.0));
        match 2.0 * ran >= hours {
            true => Self(much / ran, true),
            false => Self(much / hours, false),
        }
    }

    /// In an hour in so much of which a shift works.
    fn at(self, works: f64) -> f64 {
        self.0 * if self.1 { works } else { 1.0 }
    }
}

/// What went in each hour of the last day, how much of that hour somebody saw, and in how
/// much of it a shift ran. Nights and days differ, so each hour ahead goes like the same one
/// of the day before.
struct Day([(f64, f64, f64); 24]);

impl Day {
    /// With the pace of the hours in which a shift ran, if there is one.
    fn new(
        levels: &[Level],
        length: Option<u64>,
        worked: &Worked,
        at: u64,
    ) -> (Self, Option<Pace>) {
        let (mut day, mut shift) = ([(0.0, 0.0, 0.0); 24], (0.0, 0.0));
        let since = at.saturating_sub(DAY);
        let steps: Vec<_> = steps(levels, length)
            // One that is as long as a day does not tell in which hour something went.
            .filter(|(_, seconds, ..)| (1.0..DAY as f64).contains(seconds))
            .take_while(|(from, seconds, ..)| *from as f64 + seconds > since as f64)
            .collect();
        for hour in since / HOUR..=at / HOUR {
            let (from, to) = ((hour * HOUR).max(since), ((hour + 1) * HOUR).min(at));
            let (mut much, mut seen) = (0.0, 0.0);
            for (start, seconds, _, used) in &steps {
                let end = (*start as f64 + seconds).min(to as f64);
                let both = (end - from.max(*start) as f64).max(0.0);
                much += used * both / seconds;
                seen += both / HOUR as f64;
            }
            let ran = worked.ran(from, to);
            let all = &mut day[(hour % 24) as usize];
            *all = (all.0 + much, all.1 + seen, all.2 + ran.unwrap_or(seen));
            if let Some(ran) = ran.filter(|ran| 2.0 * ran * HOUR as f64 >= (to - from) as f64) {
                shift = (shift.0 + much, shift.1 + ran.min(seen));
            }
        }
        // Less than half an hour tells nothing about the others.
        let pace = (shift.1 >= 0.5).then(|| Pace(shift.0.max(0.0) / shift.1, true));
        (Self(day), pace)
    }

    /// Whether somebody saw all of these hours the day before.
    fn saw(&self, from: u64, to: u64) -> bool {
        let mut hours = from / HOUR..to.div_ceil(HOUR);
        to <= from + DAY && hours.all(|hour| self.0[(hour % 24) as usize].1 >= 0.5)
    }

    /// What goes in an hour that is as this one of the day, and in so much of which a shift works.
    fn at(&self, hour: u64, works: f64, pace: Pace) -> f64 {
        let (much, seen, ran) = self.0[(hour % 24) as usize];
        if seen < 0.5 {
            return pace.at(works);
        }
        let (much, ran) = (much.max(0.0) / seen, (ran / seen).min(1.0));
        match works < ran {
            true => much * works / ran,
            false => much + pace.at(works) - pace.at(ran),
        }
    }
}

/// What goes until each moment ahead, hour by hour.
struct Ahead(Vec<(u64, f64)>);

impl Worked {
    /// The hours in which a shift works between two times, of which the first one is now.
    fn hours_until(&self, from: u64, to: u64) -> f64 {
        Ahead::new(self, from, to, |_, works| works).all()
    }
}

impl Ahead {
    fn new(worked: &Worked, from: u64, to: u64, goes: impl Fn(u64, f64) -> f64) -> Self {
        let mut all = vec![(from, 0.0)];
        let (mut at, mut much) = (from, 0.0);
        // Four weeks tell how it goes on after them. Some limits have an end that is years away.
        for (next, works) in worked.ahead(from, to.min(from + FOUR_WEEKS)) {
            much += goes(at / HOUR, works) * (next - at) as f64 / HOUR as f64;
            at = next;
            all.push((at, much));
        }
        if at < to {
            all.push((to, much * ((to - from) as f64 / (at - from) as f64)));
        }
        Self(all)
    }

    fn all(&self) -> f64 {
        self.0.last().map_or(0.0, |(_, much)| *much)
    }

    /// When so much of it is gone.
    fn gone(&self, much: f64) -> Option<u64> {
        let mut pairs = self.0.windows(2);
        let pair = pairs.find(|pair| pair[1].1 >= much)?;
        let ((from, had), (to, has)) = (pair[0], pair[1]);
        let part = (much - had).max(0.0) / (has - had).max(f64::MIN_POSITIVE);
        Some(from + ((to - from) as f64 * part).round() as u64)
    }
}

struct Forecast<'a> {
    /// What is left when the limit starts over, if it goes on as it did.
    left: f64,
    /// The same, if it goes on as in the last hours, and how many these are. None if the
    /// readings do not go back that far.
    lately: Option<f64>,
    hours: u64,
    used_up_at: Option<u64>,
    /// When only a tenth of the limit is left. It can be over already.
    last_tenth_at: u64,
    per_hour: f64,
    /// The other limit that lets less of it through than the pace would take.
    through: Option<&'a str>,
    /// Whether all that is still to come was seen the day before. Then what both ways to look
    /// at it leave is lost, however far they are apart.
    seen_before: bool,
}

impl Forecast<'_> {
    /// Whether both ways to look at it come to the same.
    fn sure(&self) -> bool {
        let lately = self.lately;
        lately.is_some_and(|lately| (self.left - lately).abs() <= 1000.0)
    }
}

/// None after too short a time. `length` is how long the limit runs, if that is known,
/// `held` how much another one lets through at most, and `opens` until when that lets
/// nothing through.
fn forecast<'a>(
    levels: &[Level],
    length: Option<u64>,
    held: Option<(f64, &'a str)>,
    opens: Option<u64>,
    worked: &Worked,
) -> Option<Forecast<'a>> {
    let (first, now) = (levels.first()?, levels.last()?);
    let left = now.left_bps as f64;
    if now.left_bps < LITTLE {
        return Some(Forecast {
            left,
            lately: Some(left),
            hours: 0,
            used_up_at: Some(now.at),
            last_tenth_at: now.at,
            per_hour: 0.0,
            through: None,
            seen_before: false,
        });
    }
    const AN_HOUR: f64 = HOUR as f64;
    let ahead = (now.ends_at - now.at) as f64;
    // What was seen in an hour does not carry for a week. More than two days say nothing new.
    let least = (ahead / 20.0).clamp(AN_HOUR, 2.0 * DAY as f64);
    // As far back as the end is ahead, but at most a day, which has its night too. The end of
    // a month needs a little more.
    let span = ahead.clamp(AN_HOUR, DAY as f64).max(least);
    // It was full when it started, also if nobody looked.
    let start = length.and_then(|length| first.ends_at.checked_sub(length));
    let start = start.filter(|at| *at < first.at);
    let start = start.map(|at| Level::new(at, FULL, first.ends_at));
    let all: Vec<_> = start.iter().chain(levels).cloned().collect();
    let seen = used(&all, length, span);
    // Both can come from the same sum, which rounds.
    if seen.1 + 1.0 < least {
        return None;
    }
    let ran = |seconds: f64| worked.ran(now.at.saturating_sub(seconds as u64), now.at);
    let most = held.map_or(left, |(most, _)| most.min(left));
    let begins = opens.map_or(now.at, |at| at.clamp(now.at, now.ends_at));
    let goes = |goes: &dyn Fn(u64, f64) -> f64| Ahead::new(worked, begins, now.ends_at, goes);
    let pace = Pace::new(seen, ran(seen.1));
    // What runs for some hours has none of the day before.
    let (way, usual, seen_before) = if length.is_some_and(|length| length <= DAY) {
        (goes(&|_, works| pace.at(works)), seen, false)
    } else {
        let (day, shift) = Day::new(levels, length, worked, now.at);
        let way = goes(&|hour, works| day.at(hour, works, shift.unwrap_or(pace)));
        let usual = used(&all, length, span.max(DAY as f64));
        (way, usual, day.saw(begins, now.ends_at))
    };
    let end = left - way.all().min(most);
    let hours = (span / 8.0 / AN_HOUR).round().max(1.0);
    let lately = used(levels, length, hours * AN_HOUR);
    // Minutes after a reset that nobody saw say nothing about the hours before it. The same
    // holds for a pause that a reset ended, whatever was read before that pause.
    let reset = levels.iter().rposition(|l| l.ended_at.is_some());
    let since = reset.and_then(|n| Some((&levels[n], levels.get(n + 1)?)));
    let since = since.filter(|(last, next)| (next.at - last.at) as f64 > hours * AN_HOUR);
    let since = since.map_or(first, |(_, next)| next);
    let known = (now.at - since.at) as f64 >= hours * AN_HOUR && lately.1 >= hours * AN_HOUR / 2.0;
    let lately = known.then(|| {
        let pace = Pace::new(lately, ran(lately.1));
        left - goes(&|_, works| pace.at(works)).all().min(most)
    });
    Some(Forecast {
        left: end,
        lately,
        hours: hours as u64,
        used_up_at: way.gone(left).filter(|_| end <= 0.0),
        last_tenth_at: way.gone(left - FULL as f64 / 10.0).unwrap_or(now.ends_at),
        per_hour: usual.0 / usual.1 * AN_HOUR,
        through: held
            .filter(|_| most < left.min(way.all()))
            .map(|(_, by)| by),
        seen_before,
    })
}

/// How much of a limit can still be used before it starts over, if all of that work
/// needs another one too, which lets only so much through at a time. None while the
/// readings do not tell how much of the one goes with how much of the other.
fn most((this, long): (&[Level], Option<u64>), (other, length): (&[Level], u64)) -> Option<f64> {
    let since = this.first()?.at.max(other.first()?.at);
    let used = |levels, length| -> f64 {
        let seen = steps(levels, length).take_while(|(from, ..)| *from >= since);
        seen.map(|(.., used)| used).sum()
    };
    let (of_this, of_other) = (used(this, long), used(other, Some(length)));
    if of_this < 200.0 || of_other < 2000.0 {
        return None;
    }
    let (this, other) = (this.last()?, other.last()?);
    let more = this.ends_at.saturating_sub(other.ends_at).div_ceil(length);
    Some(of_this / of_other * (other.left_bps + more * FULL) as f64)
}

// The first day of 1970 was a Thursday.
const WEEK: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

/// The hour and minute of a time on the clock on the wall, such as `9:05 AM`.
fn clock(then: u64) -> String {
    match (then % DAY / HOUR, then % HOUR / MINUTE) {
        (12, 0) => "noon".into(),
        (hour, minute) => {
            let (hour, half) = ((hour + 11) % 12 + 1, if hour < 12 { "AM" } else { "PM" });
            match minute {
                0 => format!("{hour} {half}"),
                _ => format!("{hour}:{minute:02} {half}"),
            }
        }
    }
}

/// A time the way people say it, such as `tomorrow at 9 AM`. Both are times on the
/// clock on the wall. One that is only `about` right is told to the full hour.
fn moment(then: u64, now: u64, about: bool) -> String {
    let (step, about) = if about {
        (HOUR, "about ")
    } else {
        (MINUTE, "")
    };
    let then = (then + step / 2) / step * step;
    let day = match (then / DAY) as i64 - (now / DAY) as i64 {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        -6..=6 => format!("on {}", WEEK[(then / DAY % 7) as usize]),
        days @ 7.. => return format!("in {days} days"),
        days => return format!("{} days ago", -days),
    };
    format!("{day} at {about}{}", clock(then))
}

/// A time the way people say it, by the clock of this computer.
pub(crate) fn told(then: u64, now: u64) -> String {
    moment(wall(then), wall(now), false)
}

/// The same for a sentence that is kept. What is tomorrow now is today when somebody reads
/// it then, so this names the day.
pub(crate) fn named(then: u64, now: u64) -> String {
    // A limit that never starts over has an end that no clock counts to.
    if then >= FAR {
        return "further notice".into();
    }
    on_a_day(wall(then), wall(now))
}

fn on_a_day(then: u64, now: u64) -> String {
    let then = (then + MINUTE / 2) / MINUTE * MINUTE;
    let day = then / DAY;
    let name = match day.saturating_sub(now / DAY) {
        ..7 => WEEK[(day % 7) as usize].to_owned(),
        _ => date(day),
    };
    format!("{name} at {}", clock(then))
}

/// The month and day of so many days after 1970 began, such as `March 31`.
pub(crate) fn date(day: u64) -> String {
    const MONTHS: [&str; 12] = [
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
        "January",
        "February",
    ];
    // Years begin in March here, so that a leap day is the last of its year. Every four
    // hundred of them have as many days.
    let day = (day + 719_468) % 146_097;
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (year * 365 + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    format!("{} {day}", MONTHS[month as usize])
}

/// The clock on the wall at that time, in seconds as if it stood in UTC.
#[cfg(unix)]
pub(crate) fn wall(at: u64) -> u64 {
    // SAFETY: the system fills a struct that lives here.
    let mut there: libc::tm = unsafe { std::mem::zeroed() };
    let time = at as libc::time_t;
    let known = unsafe { !libc::localtime_r(&time, &mut there).is_null() };
    at.saturating_add_signed(if known { there.tm_gmtoff } else { 0 })
}

#[cfg(windows)]
pub(crate) fn wall(at: u64) -> u64 {
    use windows_sys::Win32::{Foundation::FILETIME, Storage::FileSystem::FileTimeToLocalFileTime};
    // Windows counts tenths of a microsecond, from 1601 on.
    const SECOND: u64 = 10_000_000;
    const START: u64 = 11_644_473_600;
    // A time that Windows cannot count stays as it is, as on other systems.
    let ticks = at.checked_add(START).and_then(|at| at.checked_mul(SECOND));
    let Some(ticks) = ticks else {
        return at;
    };
    let there = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut here = there;
    // SAFETY: both are structs that live here.
    if unsafe { FileTimeToLocalFileTime(&there, &mut here) } == 0 {
        return at;
    }
    let ticks = u64::from(here.dwHighDateTime) << 32 | u64::from(here.dwLowDateTime);
    (ticks / SECOND).saturating_sub(START)
}

fn span(seconds: u64) -> String {
    match (seconds + HOUR / 2) / HOUR {
        0 => "less than an hour".into(),
        1 => "an hour".into(),
        hours @ ..48 => format!("{hours} hours"),
        hours => format!("{} days", (hours + 12) / 24),
    }
}

fn percent(bps: f64) -> String {
    format!("{:.0}%", bps / 100.0)
}

fn share(bps: f64) -> String {
    match bps {
        ..50.0 => "nothing".into(),
        9_950.0.. => "all".into(),
        _ => percent(bps),
    }
}

/// What a row of the usage report tells of a limit. After a poll that failed that is
/// still the last reading.
fn current(window: &Window, row: &Value, at: u64) -> Option<Level> {
    let number = |key: &str| row[key].as_u64();
    let ends_at = number("reset_at").or_else(|| number("expires_at"))?;
    let level = match window {
        Window::Observed { .. } => Level::new(
            number("observed_at")?,
            number("observed_remaining_bps")?,
            ends_at,
        ),
        // What a rolling limit gives back comes bit by bit. Nothing of it ends at once.
        Window::Rolling { .. } => return None,
        _ if !row["error"].is_null() => return None,
        _ => {
            let (left, all) = (u128::from(number("remaining")?), window.limit());
            Level::new(at, (left * 10_000 / u128::from(all)) as u64, ends_at).limit(all)
        }
    };
    level.makes_sense().then_some(level)
}

/// The account in the name of a window. One model of Claude has a week that is part of
/// the week of the account.
fn account(id: &str) -> &str {
    parts(id).0.trim_end_matches("-fable")
}

struct View<'a> {
    pool: &'a Pool,
    at: u64,
    all: History,
    /// The windows with a reading from the last hour. A forecast is for hours or days,
    /// so it does not go away with one poll that fails.
    now: BTreeSet<&'a str>,
    /// Which windows are needed together, and whether they are paid for in advance.
    users: Vec<(BTreeSet<&'a str>, bool)>,
    /// When a shift works. Without one all hours count.
    worked: Worked,
}

impl<'a> View<'a> {
    fn new(pool: &'a Pool, mut all: History, data: &Value, at: u64, worked: Worked) -> Self {
        let mut now = BTreeSet::new();
        for (id, window) in &pool.windows {
            let levels = all.entry(id.clone()).or_default();
            // The ledger can be behind. It refuses a reset that came early.
            let newer = |new: &Level| levels.last().is_none_or(|last| last.at < new.at);
            if let Some(level) = current(window, &data["windows"][id], at).filter(newer) {
                note(levels, level);
            }
            // Spool counts a credit itself, so what it knew last still holds.
            if data["windows"][id]["credit"].is_object()
                && let Some(last) = levels.last().filter(|l| l.ends_at > at).cloned()
            {
                note(levels, Level { at, ..last });
            }
            let begun = begun(levels);
            match levels.last_mut() {
                Some(last) if last.ends_at <= at && begun => last.ended_at = Some(last.ends_at),
                Some(last) if last.ends_at > at && at.saturating_sub(last.at) < HOUR => {
                    now.insert(id.as_str());
                }
                _ => {}
            }
        }
        let mut users: Vec<(BTreeSet<_>, _)> = pool
            .resources
            .values()
            .map(|r| {
                let group = &pool.groups[&r.group];
                let all = group.windows.iter().chain(&r.windows).map(String::as_str);
                (
                    all.collect(),
                    !matches!(group.billing.as_str(), "api" | "local"),
                )
            })
            .collect();
        // What no worker needs is used elsewhere. Its name says with which others.
        let alone = |id: &&String| !users.iter().any(|(all, _)| all.contains(id.as_str()));
        let alone: Vec<_> = pool.windows.keys().filter(alone).collect();
        users.extend(alone.into_iter().map(|id| {
            let all = pool.windows.keys().map(String::as_str);
            let same = |other: &&str| *other != "fable" && account(other) == account(id);
            (
                all.filter(|other| other == id || same(other)).collect(),
                true,
            )
        }));
        Self {
            pool,
            at,
            all,
            now,
            users,
            worked,
        }
    }

    /// How long a limit runs. Where nothing tells, as long as its end was ever away.
    fn length(&self, id: &str) -> u64 {
        let ahead = self.all[id].iter().map(|l| l.ends_at - l.at);
        holdings::length(self.pool, id).unwrap_or_else(|| ahead.max().unwrap_or(1))
    }

    /// The limits that all who need this one need too, and itself.
    fn needs(&self, id: &str) -> BTreeSet<&'a str> {
        let mine = self
            .users
            .iter()
            .map(|(all, _)| all)
            .filter(|all| all.contains(id));
        mine.cloned().reduce(|a, b| &a & &b).unwrap_or_default()
    }

    /// The same with the longest first, which decides in the end how much work there
    /// can be. Of two that are as long, that is the one with more users.
    fn chain(&self, id: &str) -> Vec<&'a str> {
        let mut chain: Vec<_> = self.needs(id).into_iter().collect();
        chain.sort_by_key(|id| (Reverse(self.length(id)), self.needs(id).len()));
        chain
    }

    /// Whether what is left of it is lost. A key costs only what it is used for, and a
    /// computer has more tomorrow.
    fn paid(&self, id: &str) -> bool {
        let mut all = self.users.iter();
        all.any(|(windows, paid)| *paid && windows.contains(id))
    }

    /// Its time begins with the first request, and there was none yet.
    fn unstarted(&self, id: &str) -> bool {
        matches!(self.pool.windows[id], Window::Observed { .. }) && !begun(&self.all[id])
    }

    fn forecast(&self, id: &'a str) -> Option<Forecast<'a>> {
        if !self.now.contains(id) || self.unstarted(id) {
            return None;
        }
        let levels = &self.all[id];
        let length = holdings::length(self.pool, id);
        let held = self.needs(id).into_iter().filter_map(|by| {
            let other = &self.all[by];
            Some((most((levels, length), (other, self.length(by)))?, by))
        });
        let held = held.min_by(|a, b| a.0.total_cmp(&b.0));
        // While another one that all this work needs is used up, nobody can use this one.
        // The pauses of one that runs for hours are in the pace of the last day already.
        let gone = |by: &&str| {
            let last = self.all[*by].last().filter(|l| l.left_bps < LITTLE);
            last.filter(|_| *by != id && self.now.contains(*by) && self.length(by) > DAY)
        };
        let needs = self.needs(id);
        let opens = needs.iter().filter_map(gone).map(|l| l.ends_at).max();
        forecast(levels, length, held, opens, &self.worked)
    }

    /// The accounts whose plan is used up before it starts over. If only `sure` ones count, the
    /// last hours have to say so too. For who goes first the pace since the plan started over is
    /// enough, as long as nobody read those hours yet.
    fn early(&self, sure: bool) -> BTreeSet<String> {
        let gone = |id: &String| {
            let longest = self.chain(id).first().and_then(|id| self.forecast(id));
            let counts = |f: &Forecast| f.sure() || !sure && f.lately.is_none();
            longest.is_some_and(|f| counts(&f) && f.used_up_at.is_some())
        };
        let groups = self.pool.groups.iter();
        let early = groups.filter(|(_, group)| group.windows.first().is_some_and(gone));
        early.map(|(id, _)| id.clone()).collect()
    }

    /// Of each shorter limit whether it holds back the longest one that all who need it need
    /// too. If it does not, it comes back often enough, and nothing is lost with what it has
    /// left. One is missing while the readings do not tell.
    fn holds_back(&self) -> BTreeMap<String, bool> {
        let short = |id: &str| {
            let longest = *self.chain(id).first().filter(|longest| **longest != id)?;
            let (this, other) = (&self.all[longest], &self.all[id]);
            let length = holdings::length(self.pool, longest);
            let most = most((this, length), (other, self.length(id)))?;
            // How both go together does not change in an hour without a reading.
            let last = this.last().filter(|last| last.ends_at > self.at)?;
            Some((id.to_owned(), most < last.left_bps as f64))
        };
        let all = self.pool.windows.keys().map(String::as_str);
        all.filter_map(short).collect()
    }

    fn given(&self) -> BTreeSet<String> {
        let gave = |id: &String| {
            let levels = &self.all[id];
            // One that has ended has no share for today, and none tomorrow.
            let last = levels.last().filter(|l| l.ends_at > self.at.max(l.at));
            last.is_some_and(|l| {
                let works = |to: u64| self.worked.hours_until(self.at, to.min(l.ends_at));
                let before = self
                    .worked
                    .ran(self.at.saturating_sub(DAY), self.at)
                    .unwrap_or(0.0);
                // The days on which a shift works. On the last one nothing is left for another.
                let days = works(l.ends_at) / works(self.at + DAY).max(before);
                days > 1.0 && used(levels, None, DAY as f64).0 >= l.left_bps as f64 / days
            })
        };
        let gave = |id: &String| holdings::is_credit(self.pool, id) && gave(id);
        let groups = self.pool.groups.iter();
        let given = groups.filter(|(_, g)| g.billing == "credit" && g.windows.iter().any(gave));
        given.map(|(id, _)| id.clone()).collect()
    }

    fn unused(&self) -> BTreeMap<String, u64> {
        let end = |id: &String| {
            // Shorter limits lose nothing that the longest one does not have in the end.
            let longest = *self.chain(id).first()?;
            let f = self.forecast(longest)?;
            // Who empties their five hours is at work, and needs what is left of them.
            let busy = |id: &&str| self.forecast(id).is_some_and(|f| f.used_up_at.is_some());
            if self.chain(id).iter().any(busy) {
                return None;
            }
            let least = f.lately.unwrap_or(f.left).min(f.left);
            let lost = (f.sure() || f.seen_before) && least >= LITTLE as f64;
            Some(self.all[longest].last().filter(|_| lost)?.ends_at)
        };
        let groups = self.pool.groups.iter();
        groups
            .filter_map(|(id, group)| Some((id.clone(), end(group.windows.first()?)?)))
            .collect()
    }

    /// How many calls at once use up each plan just before it starts over, and when that is.
    /// The forecast cannot tell, because every place more changes the pace that it goes by.
    /// It only says that one more would help while too little is known of what a call takes.
    ///
    /// If others take from the same plan too, a call looks dearer than it is. With more of
    /// them that is a smaller part of each, so it comes right by itself.
    fn needed(&self, ledger: &Ledger) -> Needed {
        let lost = self.unused();
        // What a person keeps of a limit is not for calls.
        let kept = |limit: &str| {
            let all = self.pool.windows[limit].limit().max(1);
            let kept = u128::from(ledger.kept(self.pool, limit, self.at));
            (kept * u128::from(FULL) / u128::from(all)) as u64
        };
        let needs = |(id, group): (&String, &Group)| {
            let calls = |limit: &&str| {
                let last = self.all[*limit].last();
                let last = last.filter(|_| self.now.contains(*limit))?;
                let length = holdings::length(self.pool, limit);
                let (each, known) = per_call(&self.all[*limit], length, |from, to| {
                    self.worked.hours(id, from, to)
                });
                let ahead = self.worked.hours_until(self.at, last.ends_at);
                let left = last.left_bps.saturating_sub(LITTLE + kept(limit)) as f64;
                // After a minute nobody begins anything.
                Some((left / (each * ahead.max(1.0 / 60.0)), known))
            };
            let chain = self.chain(group.windows.first()?);
            let (longest, shorter) = chain.split_first()?;
            let (most, known) = calls(longest).unzip();
            // More than a shorter limit lets through would only empty that one sooner.
            let shorter = shorter.iter().filter_map(calls).map(|(calls, _)| calls);
            let least = most.map(|most| shorter.fold(most, f64::min));
            let more = known != Some(true) && kept(longest) == 0 && lost.contains_key(id);
            let more = more.then(|| f64::from(group.slots) + 1.0);
            let calls = least.into_iter().chain(more);
            let end = self.all[*longest].last()?.ends_at;
            let over = self.at + (self.worked.hours_until(self.at, end) * HOUR as f64) as u64;
            Some((id.clone(), (calls.reduce(f64::max)?, end, over)))
        };
        self.pool.groups.iter().filter_map(needs).collect()
    }
}

/// The accounts whose plan is used up before it starts over, if it goes on like this.
pub(crate) fn early(pool: &Pool, state: &Path, ledger: &Ledger, at: u64) -> BTreeSet<String> {
    let data = json!({"windows":ledger.balances(pool, at)});
    View::new(pool, load(state), &data, at, Worked::load(state, at)).early(true)
}

/// How the accounts stand, for a shift that asks for all of it in every round.
#[derive(Default)]
pub(crate) struct Standing {
    pub(crate) early: BTreeSet<String>,
    /// The accounts whose credit gave its share of the last 24 hours, which is what is left
    /// of it divided by the days with a shift until it ends. Nothing else keeps one busy hour
    /// from taking all.
    pub(crate) given: BTreeSet<String>,
    pub(crate) needed: Needed,
    /// Those of `early` that have less than a tenth left.
    pub(crate) last: BTreeSet<String>,
    /// Limits whose time begins with the first request, and there was none yet.
    pub(crate) unbegun: BTreeSet<String>,
    /// Whether a shorter limit holds back the longest one of its plan, where that is known.
    pub(crate) holds_back: BTreeMap<String, bool>,
}

pub(crate) fn standing(pool: &Pool, state: &Path, ledger: &Ledger, at: u64) -> Standing {
    let data = json!({"windows":ledger.balances(pool, at)});
    let view = View::new(pool, load(state), &data, at, Worked::load(state, at));
    let early = view.early(false);
    let last = |id: &&String| {
        let longest = view
            .chain(pool.groups[*id].windows.first()?)
            .first()
            .copied()?;
        let left = view.all[longest].last()?.left_bps;
        // Nothing left is used up, not the last tenth kept for judges.
        Some(left > 0 && left < FULL / 10)
    };
    Standing {
        last: view
            .early(true)
            .iter()
            .filter(|id| last(id) == Some(true))
            .cloned()
            .collect(),
        early,
        given: view.given(),
        needed: view.needed(ledger),
        unbegun: pool
            .windows
            .keys()
            .filter(|id| view.now.contains(id.as_str()) && view.unstarted(id))
            .cloned()
            .collect(),
        holds_back: view.holds_back(),
    }
}

/// The accounts whose plan will not be used up, if it goes on like this, and when what
/// is left expires.
pub(crate) fn unused(pool: &Pool, state: &Path, ledger: &Ledger, at: u64) -> BTreeMap<String, u64> {
    let data = json!({"windows":ledger.balances(pool, at)});
    unused_from(pool, load(state), data, at)
}

pub(crate) fn unused_from(
    pool: &Pool,
    history: History,
    data: Value,
    at: u64,
) -> BTreeMap<String, u64> {
    // This goes by what a person uses, and they do not stop when a shift is over.
    View::new(pool, history, &data, at, Worked::default()).unused()
}

/// Adds to a usage report what will be left of each window and how its last periods
/// ended: as numbers for agents, and as sentences for people.
pub(crate) fn add_report(pool: &Pool, state: &Path, data: &mut Value) {
    let worked = Worked::load(state, data["as_of"].as_u64().expect("usage timestamp"));
    report(pool, load(state), data, wall, worked);
}

fn report(pool: &Pool, all: History, data: &mut Value, wall: fn(u64) -> u64, worked: Worked) {
    let at = data["as_of"].as_u64().expect("usage timestamp");
    let view = View::new(pool, all, data, at, worked);
    let windows = pool.windows.keys().map(String::as_str);
    let found: BTreeMap<_, _> = windows
        .filter_map(|id| Some((id, view.forecast(id)?)))
        .collect();
    let say = |then, about| moment(wall(then), wall(at), about);
    let (given, mut lost, mut silent) = (view.given(), vec![], vec![]);
    let holds_back = view.holds_back();
    for (id, window) in &pool.windows {
        let (levels, limit) = (&view.all[id], called(pool, id));
        let (read_at, end) = levels.last().map_or((0, 0), |l| (l.at, l.ends_at));
        let ends = say(end, false);
        let paid = view.paid(id);
        // Shorter limits lose nothing that the longest one does not have in the end.
        let chain = view.chain(id);
        let decides = paid && chain.first() == Some(&id.as_str());
        let mut text = vec![];
        let row = &mut data["windows"][id];
        row["forecast"] = Value::Null;
        if row["absent"] == true {
            continue;
        }
        // The end that stands in for it goes by soon, and then the reading is an old one.
        if holdings::waits(id, row) {
            row["unbegun"] = json!(true);
        }
        if let Some(holds) = holds_back.get(id) {
            row["holds_back"] = json!(holds);
        }
        if let Some(until) = row["credit"]["blocked_until"].as_u64() {
            let why = row["credit"]["blocked_by"].as_str();
            let why = why.filter(|why| !why.is_empty());
            let why = why.map_or(String::new(), |why| format!(": {why}"));
            // One that ends before that or is used up never pays again.
            let again = until < end && levels.last().is_some_and(|l| l.left_bps > 0);
            let again = again.then(|| format!(" It pays again {}.", say(until, false)));
            text.push(format!(
                "{limit} is blocked{why}.{}",
                again.unwrap_or_default()
            ));
        }
        if let Some(f) = found.get(id.as_str()) {
            let credit = holdings::is_credit(pool, id);
            let over = if credit { "ends" } else { "starts over" };
            text.push(match f.used_up_at {
                Some(then) if then == read_at => format!("{limit} is used up. It {over} {ends}."),
                // To the full hour it could be after that.
                Some(then) => {
                    // Ordinary jobs stop at the last tenth, and then it goes more slowly.
                    let tenth = f.last_tenth_at;
                    let kept = "for judges and urgent jobs, so it lasts longer.";
                    let kept = match decides && f.sure() {
                        false => String::new(),
                        true if tenth <= read_at => {
                            format!(" With `--all-in` what is left is kept {kept}")
                        }
                        true => format!(
                            " It is down to its last tenth {}. With `--all-in` that is kept {kept}",
                            say(tenth, true)
                        ),
                    };
                    format!(
                        "At this pace {limit} is used up {}, {} before it {over}.{kept}",
                        say(then, end - then >= HOUR),
                        span(end - then)
                    )
                }
                None => format!("At this pace {} of {limit} is left {ends}.", share(f.left)),
            });
            if let Some(lately) = f.lately.filter(|_| !f.sure()) {
                let (hours, left) = (span(f.hours * HOUR), share(lately));
                let hours = hours.trim_start_matches("an ");
                text.push(format!(
                    "At the pace of the last {hours}, {left} of it is left."
                ));
            }
            // Until the longest one starts over, this decides how much work there can be.
            let used_up = |id: &&&str| found.get(*id).is_some_and(|f| f.used_up_at.is_some());
            let first = chain.iter().find(used_up).copied();
            let holds = first.or_else(|| found.get(chain.first()?)?.through);
            if let Some(by) = holds.filter(|by| by != id) {
                let by = called(pool, by);
                text.push(format!("What holds the work back is {by}."));
            }
            let lately = f.lately.unwrap_or(f.left);
            let most = f.left.max(lately);
            let (what, would, loss) = if f.sure() {
                (share(f.left), "would", f.left)
            } else {
                (format!("up to {}", percent(most)), "could", most)
            };
            if decides && loss >= LITTLE as f64 {
                lost.push((end, id, format!("{what} of {limit} {would} expire {ends}")));
            }
            row["forecast"] = json!({"left_bps":f.left.round() as u64,"sure":f.sure(),
                "low_bps":f.left.min(lately).round() as u64,"high_bps":most.round() as u64,
                "used_up_at":f.used_up_at,"bps_per_hour":f.per_hour.round() as u64,
                "held_by":holds});
        } else if view.now.contains(id.as_str()) && view.unstarted(id) {
            // An end before its reading stands in for none.
            if row["reset_at"].as_u64() > row["observed_at"].as_u64() {
                row["unbegun"] = json!(true);
            }
            text.push(format!(
                "{limit} has not started. Its time begins with the first request."
            ));
        } else if view.now.contains(id.as_str()) || matches!(window, Window::Observed { .. }) {
            // The others give back bit by bit, ended already or never do.
            if paid {
                silent.push(id);
            }
            if view.now.contains(id.as_str()) {
                text.push(format!(
                    "It is too early to say how much of {limit} will be left {ends}."
                ));
            }
        }
        let mut givers = given.iter().map(|group| &pool.groups[group]);
        // One that is used up has nothing to share out.
        let empty = row["observed_remaining_bps"] == 0;
        let gave = !empty && givers.any(|g| g.windows.contains(id));
        if gave {
            text.push("It gave its share for today, so other plans go first.".into());
        }
        row["gave_share"] = json!(gave);
        // Spool counts the others itself, so it knows them also where nothing was used.
        let observed = matches!(window, Window::Observed { .. });
        let length = holdings::length(pool, id).filter(|_| observed);
        let past = ended(levels, length, decides, at).into_iter();
        let most = |l: &Level| at_most(l, length);
        let past = past.filter(|(_, l)| decides || l.is_some_and(|l| !most(l)));
        let past = past.enumerate();
        let counts = |n, end| n < SHOWN || decides && end + FOUR_WEEKS >= at;
        let past = past.take_while(|(n, (end, _))| counts(*n, *end));
        let past: Vec<_> = past.map(|(_, period)| period).collect();
        // A credit ends and does not start over, and a rolling limit never does at once.
        let starts = !holdings::is_credit(pool, id) && !matches!(window, Window::Rolling { .. });
        let resets = || at_resets(&limit, !levels.is_empty(), &past, length, at);
        row["at_resets"] = json!((decides && starts).then(resets));
        let early = |l: &Level| l.ended_at < Some(l.ends_at);
        let left = |l: Option<&Level>| {
            let Some(l) = l else {
                return "unknown".into();
            };
            let words = if most(l) { "at most " } else { "" };
            format!("{words}{}", percent(l.left_bps as f64))
        };
        // What an early reset found was given back and not lost, so no period ended with it.
        let whole = past.iter().filter(|(_, l)| !l.is_some_and(early));
        let whole: Vec<_> = whole.take(SHOWN).map(|(_, l)| left(*l)).collect();
        text.extend(match (&past[..], &whole[..]) {
            ([], _) => None,
            ([(when, Some(last)), ..], _) if early(last) => {
                let when = say(*when, false);
                let left = left(Some(last));
                // Only the next reading can tell.
                let started = match row["doubt"] == true {
                    true => "One reading says that it started",
                    false => "It started",
                };
                let mut told = format!("{started} over early, {when}, with {left} left.");
                // The ledger takes no other end while the one it knows is ahead.
                if row["reset_at"] == last.ends_at && last.ends_at > at && last.ends_at != end {
                    told += &if row["doubt"] == true {
                        " Spool goes on with the new time once another reading says the same."
                            .into()
                    } else {
                        let until = say(last.ends_at, false);
                        format!(" Until its old end, {until}, it gives no work.")
                    };
                }
                Some(told)
            }
            (_, [left]) => Some(format!("Its last period ended with {left} left.")),
            _ => Some(format!(
                "Its last periods ended with {} left, the latest first.",
                whole.join(", ")
            )),
        });
        let past = past.iter().map(|(end, l)| {
            json!({"ended_at":end,"left_bps":l.map(|l| l.left_bps),"read_at":l.map(|l| l.at),
                "at_most":l.is_some_and(most),"early":l.is_some_and(early)})
        });
        row["past"] = past.collect();
        row["summary"] = json!((!text.is_empty()).then(|| text.join(" ")));
    }
    if view.now.is_empty() {
        return;
    }
    lost.sort();
    let all: Vec<_> = lost.iter().map(|(.., text)| text.as_str()).collect();
    let known = found.keys().any(|id| view.paid(id));
    let mut summary = match &all[..] {
        [] if !known && !silent.is_empty() => {
            "It is too early to say what will expire unused.".into()
        }
        [] => "Nothing expires unused this week.".into(),
        all => format!("At this pace {}.", all.join(", and ")),
    };
    if known && !silent.is_empty() {
        let there = |id: &&String| view.paid(id) && data["windows"][*id]["absent"] != true;
        let all = pool.windows.keys().filter(there).count();
        summary += &format!(
            " There is no forecast for {} of {all} limits.",
            silent.len()
        );
    }
    let lost: Vec<_> = lost.iter().map(|(_, id, _)| id).collect();
    data["leftover"] = json!({"summary":summary,"would_expire":lost,"no_forecast":silent});
}

#[cfg(test)]
mod tests;

//! Time-limited benefits are *priorities*. Neither a marketing message,
//! multiplier nor a button ever authorizes one more dispatch. Only an
//! independently collected balance can do that.
use crate::{
    meter, show,
    spec::{Map, Pool, hash, unique_map},
    store::{self, Ledger, lock, now, save},
    transport::{self, PYTHON},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Read, path::Path};

mod repair;
mod table;
pub(crate) use repair::{check, order};
pub(crate) use table::look;

const VALID: u64 = 900;
/// So long before an offer ends it is taken with what is left of the week. Until then two
/// readings have to agree while nothing runs on Claude, and some readings fail.
const FINAL_WINDOW: u64 = 3600;
const WEEK: &str = "claude-week";
/// Written by each check that may take a free reset, so nobody is asked to.
const OWN: &str = "resets-by-itself";
const PANEL: &str = include_str!("../adapters/claude_panel.swift");
const NORMALIZE: &str = include_str!("../adapters/offers.py");
const DASHBOARD: &str = include_str!("../adapters/dashboard.py");

#[derive(clap::Args)]
pub struct Options {
    /// Read the signed-in Claude Usage dialog and compare to Claude Code (macOS).
    #[arg(long)]
    pub refresh: bool,
    /// Authorize a free weekly reset only after two matching, eligible observations.
    #[arg(long, requires = "refresh", requires = "all_in")]
    redeem_free: bool,
    /// Allow the reader to open a dedicated Chrome usage window if absent.
    #[arg(long, requires = "refresh")]
    open_usage: bool,
    /// Open that window only behind the app in front, and not while Chrome is in front.
    #[arg(long, requires = "refresh", conflicts_with = "open_usage")]
    behind: bool,
    /// Accept a normalized snapshot from a pool-bound browser reader.
    #[arg(
        long,
        requires = "pool_sha256",
        conflicts_with = "refresh",
        hide = true
    )]
    capture: bool,
    #[arg(long, requires = "capture", hide = true)]
    pool_sha256: Option<String>,
    #[arg(long)]
    all_in: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reading {
    remaining_bps: u16,
    reset_at: u64,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Panel {
    version: u8,
    observed_at: u64,
    remaining_bps: u16,
    reset_at: u64,
    boost_until: Option<u64>,
    weekly_expires_at: Option<u64>,
    holiday_weekly: bool,
    #[serde(deserialize_with = "unique_map")]
    duet: Map<Reading>,
}

fn future(end: u64, at: u64, days: u64) -> bool {
    end > at && end - at <= days * 86400u64
}

fn duet_reading_valid(k: &str, r: &Reading, at: u64) -> bool {
    r.remaining_bps <= 10_000
        && match k {
            "duet-week" => future(r.reset_at, at, 7),
            "duet-day" => future(r.reset_at, at, 1),
            _ => false,
        }
}

impl Panel {
    fn valid(&self, at: u64) -> bool {
        self.version == 1
            && self.observed_at <= at
            && at - self.observed_at <= 30
            && self.remaining_bps <= 10_000
            && future(self.reset_at, at, 7)
            && self.boost_until.is_none_or(|t| future(t, at, 100))
            && self.weekly_expires_at.is_none_or(|t| future(t, at, 100))
            && (!self.holiday_weekly
                || self
                    .weekly_expires_at
                    .zip(self.boost_until)
                    .is_some_and(|(a, b)| a <= b))
    }
    fn duet_valid(&self, at: u64) -> bool {
        self.duet.len() == 2 && self.duet.iter().all(|(k, r)| duet_reading_valid(k, r, at))
    }
    fn due(&self, at: u64) -> bool {
        self.weekly_expires_at.is_some_and(|end| {
            // A near natural reset takes precedence if there is time to
            // use a fresh week before this offer will lapse.
            end > at.saturating_add(25)
                && self.remaining_bps < 10000
                && (self.remaining_bps == 0 || end.saturating_sub(at) <= FINAL_WINDOW)
                && (self.reset_at > at.saturating_add(300) || self.reset_at >= end)
        })
    }
}

#[cfg(unix)]
fn single_link(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.nlink() == 1
}

#[cfg(not(unix))]
fn single_link(_: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

fn check_file(path: &Path, m: &fs::Metadata, label: &str) -> Result<()> {
    ensure!(
        m.file_type().is_file(),
        "{label} {} is not a regular file; remove it and retry",
        path.display()
    );
    ensure!(
        single_link(m),
        "{label} {} has multiple links; remove it and retry",
        path.display()
    );
    Ok(())
}

fn marker_age_of(marker: &fs::Metadata) -> Option<u64> {
    // The clock can have been set back since.
    (marker.file_type().is_file() && marker.len() == 0 && single_link(marker)).then_some(())?;
    Some(marker.modified().ok()?.elapsed().ok()?.as_secs())
}

fn marker_age(state: &Path) -> Option<u64> {
    let age = marker_age_of(&meta(&state.join(OWN)).ok()??)?;
    // Checks refuse a linked state directory, so a marker behind one is not theirs.
    state_meta(state).ok()??;
    Some(age)
}

fn meta(path: &Path) -> Result<Option<fs::Metadata>> {
    #[cfg(test)]
    META_STATS.with(|count| count.set(count.get() + 1));
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn touch(state: &Path) -> Result<()> {
    touch_with(state, meta)
}

fn touch_with(
    state: &Path,
    stat: impl FnOnce(&Path) -> Result<Option<fs::Metadata>>,
) -> Result<()> {
    let path = state.join(OWN);
    if let Some(m) = stat(&path).with_context(|| {
        format!(
            "could not check reset marker path {}; check the state directory and retry",
            path.display()
        )
    })? {
        // `by_itself` counts a day from the last check, so a kept marker gets its time.
        if marker_age_of(&m).is_some_and(|ago| ago < 36_000)
            && fs::File::options()
                .write(true)
                .open(&path)
                .and_then(|f| {
                    let opened = f.metadata()?;
                    let current = path.symlink_metadata()?;
                    if current.file_type().is_file()
                        && current.len() == 0
                        && single_link(&current)
                        && same_file(&m, &current)
                        && same_file(&opened, &current)
                    {
                        f.set_modified(std::time::SystemTime::now())
                    } else {
                        Err(std::io::ErrorKind::InvalidData.into())
                    }
                })
                .is_ok()
        {
            return Ok(());
        }
        ensure!(
            !m.is_dir(),
            "reset marker path {} is a directory; remove it and retry",
            path.display()
        );
    }
    #[cfg(test)]
    MARKER_WRITES.with(|count| count.set(count.get() + 1));
    tempfile::NamedTempFile::new_in(state)
        .with_context(|| {
            format!(
                "could not create reset marker in {}; check the state directory and retry",
                state.display()
            )
        })?
        .persist(&path)
        .map_err(|err| err.error)
        .with_context(|| {
            format!(
                "could not save reset marker {}; check the marker path and retry",
                path.display()
            )
        })?;
    Ok(())
}

/// Whether Spool takes free resets by itself: a check that may was here within a day.
pub(crate) fn by_itself(state: &Path) -> bool {
    marker_age(state).is_some_and(|ago| ago < 86_400)
}

/// What was in the way of the last reading of Duet's credit, and what helps.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Missed {
    pub at: u64,
    pub why: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Evidence {
    pool_sha256: String,
    observed_at: u64,
    remaining_bps: u16,
    reset_at: u64,
    weekly_expires_at: Option<u64>,
    boost_until: Option<u64>,
    holiday_weekly: bool,
    matched: bool,
    duet: bool,
    source: String,
    #[serde(default)]
    ready_since: Option<u64>,
    #[serde(default)]
    claim: Option<Claim>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Claim {
    requested_at: u64,
    expires_at: u64,
    reset_at: u64,
    prior_bps: u16,
    status: String,
}

impl Evidence {
    fn fresh(&self, at: u64) -> bool {
        at.checked_sub(self.observed_at).is_some_and(|n| n < VALID)
    }
    /// A free reset that is still there to be used, until when, and when it was seen.
    pub(crate) fn free_reset(&self, pool: &str, at: u64) -> Option<Value> {
        let end = self.weekly_expires_at.filter(|end| *end > at)?;
        (self.matched
            && self.remaining_bps < 10_000
            && self.unspent()
            && self.pool_sha256 == pool
            && self.fresh(at)
            && self.reset_at > at)
            .then(|| json!({"use_by":end,"read_at":self.observed_at}))
    }
    fn unspent(&self) -> bool {
        self.claim
            .as_ref()
            .is_none_or(|c| Some(c.expires_at) != self.weekly_expires_at)
    }
    pub(crate) fn hold(&self, group: &str, at: u64) -> Option<u64> {
        let c = self.claim.as_ref()?;
        let end = c.requested_at.saturating_add(90);
        // A request further ahead than a hold lasts means the clock was set back.
        // Its hold is over; the next refresh saves that, see `end_far_hold`.
        (group == "claude"
            && end > at
            && c.requested_at <= at.saturating_add(90)
            && c.status != "observed")
            .then_some(end)
    }
    pub(crate) fn deadline(&self, pool: &Pool, id: &str, at: u64) -> Option<u64> {
        if !matches!(id, "claude-week" | "claude-short" | "fable")
            || !self.matched
            || !self.fresh(at)
            || self.reset_at <= at
        {
            return None;
        }
        let scope = id == WEEK || self.holiday_weekly;
        let end = self
            .weekly_expires_at
            .filter(|_| scope && self.unspent())
            .into_iter()
            .chain(self.boost_until)
            .filter(|&end| end > at)
            .min()?;
        (account(pool) && same_pool(pool, &self.pool_sha256)).then_some(end)
    }
    fn state(&self, at: u64) -> &str {
        if let Some(c) = &self.claim
            && (self.weekly_expires_at.is_none() || self.weekly_expires_at == Some(c.expires_at))
            && (c.reset_at > at || self.weekly_expires_at.is_some_and(|end| end > at))
        {
            return &c.status;
        }
        if !self.fresh(at) || self.reset_at <= at {
            return "stale";
        }
        if !self.matched {
            return "unmatched";
        }
        match self.weekly_expires_at {
            Some(end) if end > at && self.remaining_bps < 10_000 => {
                let live = end > at.saturating_add(25)
                    && (self.reset_at > at.saturating_add(300) || self.reset_at >= end);
                match self.ready_since.filter(|&t| live && t <= self.observed_at) {
                    Some(t) if self.observed_at - t >= 30 => "ready",
                    Some(_) => "confirming",
                    None => "available",
                }
            }
            _ if self.boost_until.is_some_and(|t| t > at) => "boost",
            Some(end) if end > at => "none",
            Some(_) => "expired",
            None => "none",
        }
    }
}
fn account(pool: &Pool) -> bool {
    pool.groups
        .get("claude")
        .is_some_and(|g| g.billing == "subscription" && g.windows.iter().any(|id| id == WEEK))
}

#[cfg(test)]
thread_local! {
    static POOL_HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static MARKER_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LEDGER_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LEDGER_CHANGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static MISSED_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WEEK_REPORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static USAGE_REPORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DUET_UPDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DUET_TRACKING_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RECEIPT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RECEIPT_DIR_STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RECEIPT_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RECEIPT_DIGIT_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SWIFT_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static META_STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn update_duet(pool: &Pool, l: &mut Ledger, at: u64, p: &Panel) -> bool {
    #[cfg(test)]
    DUET_UPDATES.with(|count| count.set(count.get() + 1));
    meter::duet(pool, l, at, p.observed_at, &json!(p.duet)).is_ok()
}

fn load_offer(state: &Path) -> Result<Option<Evidence>> {
    #[cfg(test)]
    LEDGER_LOADS.with(|count| count.set(count.get() + 1));
    Ok(Ledger::load(state)?.claude_offer)
}

fn change_ledger(state: &Path, f: impl FnOnce(&mut Ledger) -> Result<()>) -> Result<()> {
    #[cfg(test)]
    LEDGER_CHANGES.with(|count| count.set(count.get() + 1));
    store::change(state, f)
}

fn pool_hash(pool: &Pool) -> Result<String> {
    #[cfg(test)]
    POOL_HASHES.with(|count| count.set(count.get() + 1));
    hash(pool)
}
fn same_pool(pool: &Pool, sha256: &str) -> bool {
    pool_hash(pool).ok().as_deref() == Some(sha256)
}
/// Whether a report can have a current week at all.
fn week_seen(pool: &Pool, l: &Ledger, at: u64) -> bool {
    account(pool)
        && !l.unavailable.contains(WEEK)
        && l.usage
            .observed_at(WEEK)
            .and_then(|seen| at.checked_sub(seen))
            .is_some_and(|ago| ago <= 90)
}
fn current_week(pool: &Pool, l: &Ledger, at: u64) -> Option<(u64, u64, u64)> {
    if !week_seen(pool, l, at) {
        return None;
    }
    #[cfg(test)]
    WEEK_REPORTS.with(|count| count.set(count.get() + 1));
    #[cfg(test)]
    USAGE_REPORTS.with(|count| count.set(count.get() + 1));
    let data = l.usage.report(pool, at);
    week_in(&data[WEEK], at)
}
fn week_in(row: &Value, at: u64) -> Option<(u64, u64, u64)> {
    let observed_at = row["observed_at"].as_u64()?;
    if !row["error"].is_null() || at.checked_sub(observed_at)? > 90 {
        return None;
    }
    Some((
        row["reset_at"].as_u64()?,
        row["observed_remaining_bps"].as_u64()?,
        observed_at,
    ))
}
fn idle(l: &Ledger) -> bool {
    !l.pending
        .values()
        .any(|r| r.groups.iter().any(|g| g == "claude"))
}
fn check_panel(p: &Panel, at: u64) -> Result<()> {
    ensure!(
        p.version == 1,
        "Claude usage reading version {} is not supported; update Spool or the browser reader",
        p.version
    );
    ensure!(
        p.observed_at <= at,
        "Claude usage reading is {} seconds in the future; check the clock and take a new reading",
        p.observed_at - at
    );
    // Collecting the balance after the panel can outlast a good reading.
    ensure!(
        at - p.observed_at <= 30,
        "Claude usage reading is {} seconds old (limit 30); take a new reading",
        at - p.observed_at
    );
    ensure!(
        p.remaining_bps <= 10_000,
        "Claude usage reading has {} basis points remaining (limit 10000); take a new reading",
        p.remaining_bps
    );
    ensure!(
        p.valid(at),
        "Claude usage reading has an expired or invalid value; take a new reading"
    );
    Ok(())
}
fn check_reading(saved: Option<&Evidence>, p: &Panel, at: u64) -> Result<()> {
    check_panel(p, at)?;
    // A saved time still in the future means the clock was set back. It
    // cannot order readings, and is never fresh enough to confirm one.
    ensure!(
        saved.is_none_or(|e| e.observed_at <= p.observed_at || e.observed_at > at),
        "Claude usage reading is older than the last saved one; take a new reading"
    );
    Ok(())
}
fn decide(
    pool: &Pool,
    key: &str,
    l: &mut Ledger,
    p: &Panel,
    at: u64,
    native: bool,
    duet_tracked: bool,
) -> Result<(Evidence, bool)> {
    let saved = l.claude_offer.as_ref();
    check_reading(saved, p, at)?;
    let old = saved.filter(|e| e.pool_sha256 == key);
    // `key` is the hash of this pool, made once by the caller.
    let week = current_week(pool, l, at);
    let coupled = week.is_some_and(|(reset_at, bps, _)| {
        reset_at == p.reset_at && bps == u64::from(p.remaining_bps)
    });
    let mut claim = saved.and_then(|e| e.claim.clone());
    if let Some(c) = claim.as_mut() {
        if c.status != "observed" {
            // The clock was set back since. Its hold must not last until that time returns.
            c.requested_at = c.requested_at.min(at);
            // A claim made under another pool still spends its offer, but can never
            // restore a balance in this one.
            if old.is_none() {
                c.status = "review".into()
            }
        }
        if native
            && c.status == "submitted"
            && coupled
            && p.observed_at > c.requested_at
            && week.is_some_and(|(_, _, observed_at)| observed_at > c.requested_at)
            && p.reset_at == c.reset_at
            && p.remaining_bps >= 9500
            && p.remaining_bps > c.prior_bps
            && p.weekly_expires_at != Some(c.expires_at)
        {
            c.status = "observed".into()
        }
    }
    let ready_since = if native
        && coupled
        && p.due(at)
        && p.due(p.observed_at)
        && idle(l)
        && meter::collected_by(pool, "claude", WEEK)
    {
        Some(
            old.filter(|e| e.fresh(at) && e.matched && same_panel(e, key, p, native))
                .and_then(|e| e.ready_since.filter(|&t| t <= e.observed_at))
                .filter(|&t| t <= p.observed_at && p.due(t))
                .unwrap_or(p.observed_at),
        )
    } else {
        None
    };
    let duet = coupled && duet_tracked && p.duet_valid(at) && update_duet(pool, l, at, p);
    Ok((
        Evidence {
            pool_sha256: key.into(),
            observed_at: p.observed_at,
            remaining_bps: p.remaining_bps,
            reset_at: p.reset_at,
            weekly_expires_at: p.weekly_expires_at,
            boost_until: p.boost_until,
            holiday_weekly: p.holiday_weekly,
            matched: coupled,
            duet,
            source: if native { "macos" } else { "browser" }.into(),
            ready_since,
            claim,
        },
        week.is_some(),
    ))
}

/// Only known child exit categories are safe to report. No child output is
/// included; compiler, transport and future categories stay unclassified.
fn claude_read_failure(code: Option<i32>, signal: Option<i32>) -> &'static str {
    match (code, signal) {
        (Some(41), None) => {
            "Claude reader reported missing Accessibility for its launcher. Allow the launcher in System Settings > Privacy & Security > Accessibility and retry."
        }
        (Some(42), None) => {
            "Claude reader reported missing Chrome Automation for its launcher. Allow the launcher to control Google Chrome in System Settings > Privacy & Security > Automation and retry."
        }
        (Some(43), None) => {
            "Claude reader reported Chrome was not running. Open Google Chrome and retry."
        }
        (Some(44), None) => {
            "Claude reader skipped the background read: Chrome was active. Switch to another app and retry."
        }
        (Some(45), None) => {
            "Claude reader reported no matching usage page. Open the Claude Usage dialog in Chrome and retry."
        }
        (Some(46), None) => {
            "Claude reader could not confirm one complete usage panel. Reload the Claude Usage dialog in Chrome and retry."
        }
        _ => {
            "No reliable Claude usage reading. The reader did not identify the cause; take a new reading."
        }
    }
}

fn swift_reads_only(args: &[&str]) -> bool {
    #[cfg(test)]
    SWIFT_CLASSIFICATIONS.with(|count| count.set(count.get() + 1));
    args == ["--reload"] || args == ["--open", "--reload"] || args == ["--behind", "--reload"]
}

/// A fixed reason from the reader itself, not the result of another launcher probe.
#[derive(Debug)]
struct ClaudeReadFailure(&'static str);

impl std::fmt::Display for ClaudeReadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ClaudeReadFailure {}

/// A fixed instruction for a failed submission, safe to report unlike transport errors.
#[derive(Debug)]
struct ClaudeSubmitFailure;

impl std::fmt::Display for ClaudeSubmitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Open the Claude Usage dialog in Chrome and check Accessibility access")
    }
}

impl std::error::Error for ClaudeSubmitFailure {}

fn swift_error(args: &[&str], code: Option<i32>, signal: Option<i32>) -> anyhow::Error {
    if args.first() != Some(&"--redeem-free") && swift_reads_only(args) {
        ClaudeReadFailure(claude_read_failure(code, signal)).into()
    } else {
        ClaudeSubmitFailure.into()
    }
}

fn missed_reason(error: &anyhow::Error, obstacle: impl FnOnce() -> Option<String>) -> String {
    // Only a typed, fixed child exit category may become the saved reason.
    // Keep the old access check for transport or normalization failures.
    if let Some(reason) = error.downcast_ref::<ClaudeReadFailure>() {
        return reason.0.into();
    }
    obstacle().unwrap_or_else(|| {
        "Spool did not find Claude's usage page in Google Chrome. Check offers in Usage opens it."
            .into()
    })
}

fn confirm_submission(result: Result<Vec<u8>>) -> Result<()> {
    let output = result.map_err(|error| {
        let review =
            "could not confirm free reset submission; review the prior reset before retrying";
        match error.downcast::<ClaudeSubmitFailure>() {
            Ok(known) => anyhow::Error::new(known).context(review),
            Err(_) => anyhow::Error::msg(review),
        }
    })?;
    ensure!(
        output.trim_ascii() == b"submitted",
        "free reset submission was not confirmed; review the prior reset before retrying"
    );
    Ok(())
}

fn record_submitted(state: &Path, end: u64) -> Result<Option<Evidence>> {
    let mut saved = None;
    change_ledger(state, |ledger| {
        let c = ledger
            .claude_offer
            .as_mut()
            .and_then(|e| e.claim.as_mut())
            .filter(|c| c.expires_at == end)
            .context("free reset was submitted but no matching claim was found; check Claude Usage before retrying")?;
        c.status = "submitted".into();
        // The receipt made before the request already bars a second one. Failing to
        // update it must not lose the confirmed submission.
        if state
            .join("offers")
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir())
        {
            let _ = save(&receipt(state, end), c);
        }
        saved = ledger.claude_offer.clone();
        Ok(())
    })?;
    Ok(saved)
}

fn swift(args: &[&str]) -> Result<Vec<u8>> {
    ensure!(
        cfg!(target_os = "macos"),
        "Use the browser reader on this platform"
    );
    let dir = tempfile::tempdir()?;
    let args = [&["-"], args].concat();
    let result = transport::swift(&args, dir.path(), PANEL.as_bytes(), 35_000, 8192)?;
    if !result.success {
        return Err(swift_error(&args[1..], result.code, result.signal));
    }
    Ok(result.stdout)
}
fn panel(options: &Options) -> Result<Panel> {
    let data = swift(match options {
        Options { behind: true, .. } => &["--behind", "--reload"],
        Options {
            open_usage: true, ..
        } => &["--open", "--reload"],
        _ => &["--reload"],
    })?;
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("dashboard.py"), DASHBOARD)?;
    fs::write(dir.path().join("offers.py"), NORMALIZE)?;
    let result = transport::invoke(
        &[PYTHON.into(), "-I".into(), "-S".into(), "offers.py".into()],
        dir.path(),
        &data,
        5_000,
        8192,
        &[],
    )?;
    ensure!(result.success, "No reliable Claude offer reading");
    transport::object(&result.stdout).context("invalid offer reading")
}
fn capture(input: impl Read) -> Result<Panel> {
    let mut bytes = [0; 8193];
    let mut input = input.take(8193);
    let mut len = 0;
    while len < bytes.len() {
        match input.read(&mut bytes[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => bail!("browser reader output could not be read; run it again"),
        }
    }
    let bytes = &bytes[..len];
    ensure!(
        bytes.len() <= 8192,
        "browser reader output exceeds 8192 bytes; check the browser reader and run it again"
    );
    ensure!(
        !bytes.trim_ascii().is_empty(),
        "browser reader closed without a reading; run it again"
    );
    transport::object(bytes).context("invalid browser offer reading; run the browser reader again")
}

/// Whether anybody wants to know what Duet has left. Only this page says it.
pub(crate) fn tracks_duet(pool: &Pool) -> bool {
    #[cfg(test)]
    DUET_TRACKING_CHECKS.with(|count| count.set(count.get() + 1));
    ["duet-week", "duet-day"]
        .iter()
        .all(|id| pool.windows.contains_key(*id))
}

/// Why a page that was read did not say what Duet has left.
fn unread(p: &Panel, e: &Evidence, at: u64, current: bool) -> &'static str {
    if !e.matched {
        if !current {
            "Claude Code did not say how much of the plan is left. Spool only takes Duet's numbers when both agree. Check that Claude Code is signed in, then take new readings."
        } else {
            "The usage page and Claude Code show different numbers. Check that both use the same account, then take new readings."
        }
    } else if p.duet.is_empty() {
        "Claude's usage page shows no numbers for Duet. Check that this account has Duet, then take new readings."
    } else if p.duet.iter().any(|(k, r)| !duet_reading_valid(k, r, at)) {
        "Claude's usage page shows expired or invalid numbers for Duet. Spool looks again."
    } else if p.duet.len() != 2 {
        "Claude's usage page shows incomplete numbers for Duet. Spool looks again."
    } else {
        "Duet's numbers on the usage page do not fit the last ones. Spool looks again."
    }
}

fn same_missed(prev: Option<&Missed>, at: u64, why: &str) -> bool {
    prev.is_some_and(|m| m.why == why && at.checked_sub(m.at).is_some_and(|ago| ago < VALID))
}

/// Whether both say the same, whenever each was read.
fn same_panel(e: &Evidence, key: &str, p: &Panel, native: bool) -> bool {
    e.pool_sha256 == key
        && e.remaining_bps == p.remaining_bps
        && e.reset_at == p.reset_at
        && e.weekly_expires_at == p.weekly_expires_at
        && e.boost_until == p.boost_until
        && e.holiday_weekly == p.holiday_weekly
        && e.source == if native { "macos" } else { "browser" }
}

/// Whether the ledger already holds all that this accepted browser reading would record.
fn recorded(pool: &Pool, l: &Ledger, e: &Evidence, p: &Panel, at: u64) -> bool {
    e.matched
        && e.duet
        && l.claude_page.is_none()
        && e.claim
            .as_ref()
            .is_none_or(|c| c.status == "observed" || c.requested_at <= at)
        && p.duet_valid(at)
        && p.duet.keys().all(|id| !l.unavailable.contains(id))
        && week_seen(pool, l, at)
        && {
            #[cfg(test)]
            USAGE_REPORTS.with(|count| count.set(count.get() + 1));
            let data = l.usage.report(pool, at);
            let coupled = week_in(&data[WEEK], at).is_some_and(|(reset_at, bps, _)| {
                reset_at == p.reset_at && bps == u64::from(p.remaining_bps)
            });
            coupled
                && p.duet.iter().all(|(id, r)| {
                    let row = &data[id.as_str()];
                    row["error"].is_null()
                        && row["observed_at"] == p.observed_at
                        && row["observed_remaining_bps"] == r.remaining_bps
                        && row["reset_at"] == r.reset_at
                })
        }
}

/// Whether the usage history already holds what this reading says of Duet.
fn in_history(state: &Path, p: &Panel) -> bool {
    let history = crate::leftover::load(state);
    p.duet.iter().all(|(id, r)| {
        history.get(id.as_str()).is_some_and(|levels| {
            levels.contains(&crate::leftover::Level::new(
                p.observed_at,
                r.remaining_bps.into(),
                r.reset_at,
            ))
        })
    })
}

fn record_missed(state: &Path, at: u64, why: String) -> Result<()> {
    if same_missed(Ledger::load(state)?.claude_page.as_ref(), at, &why) {
        return Ok(());
    }
    #[cfg(test)]
    MISSED_WRITES.with(|count| count.set(count.get() + 1));
    change_ledger(state, |ledger| {
        ledger.claude_page = Some(Missed { at, why });
        Ok(())
    })
}

/// Ends the hold of a request from a fast clock for good. Left in the future, it
/// would hold again once that time comes. The claim stays, so its offer stays spent.
fn end_far_hold(state: &Path, at: u64) -> Result<()> {
    let far = |requested_at: u64| requested_at > at.saturating_add(90);
    if !Ledger::load(state)?
        .claude_offer
        .and_then(|e| e.claim)
        .is_some_and(|c| c.status != "observed" && far(c.requested_at))
    {
        return Ok(());
    }
    change_ledger(state, |ledger| {
        if let Some(c) = ledger.claude_offer.as_mut().and_then(|e| e.claim.as_mut())
            && c.status != "observed"
            && far(c.requested_at)
        {
            c.requested_at = at.saturating_sub(90);
        }
        Ok(())
    })
}

fn receipt(state: &Path, end: u64) -> std::path::PathBuf {
    state.join("offers").join(format!("claude-week-{end}.json"))
}

// Runs inside both the ledger and offer locks. Keep the one-shot receipt
// independent from the ledger so a crash between the two writes or a
// subsequent change of pool cannot present an old control as a fresh grant.
fn reserve(
    ledger: &Ledger,
    state: &Path,
    p: &Panel,
    e: &mut Evidence,
    at: u64,
) -> Result<Option<u64>> {
    reserve_with(ledger, state, p, e, at, meta)
}

fn reserve_with(
    ledger: &Ledger,
    state: &Path,
    p: &Panel,
    e: &mut Evidence,
    at: u64,
    stat: impl Fn(&Path) -> Result<Option<fs::Metadata>>,
) -> Result<Option<u64>> {
    let Some(end) = p.weekly_expires_at else {
        return Ok(None);
    };
    if e.state(at) != "ready"
        || e.hold("claude", at).is_some()
        || !p.due(at)
        || !idle(ledger)
        || e.source != "macos"
    {
        return Ok(None);
    }
    let path = receipt(state, end);
    let mut claim = Claim {
        requested_at: at,
        expires_at: end,
        reset_at: p.reset_at,
        prior_bps: p.remaining_bps,
        status: "unconfirmed".into(),
    };
    let dir = path.parent().unwrap();
    if let Some(m) = stat(dir).with_context(|| {
        format!(
            "could not check offer receipt directory {}; check the state directory and retry",
            dir.display()
        )
    })? {
        ensure!(
            m.is_dir(),
            "offer receipt path {} is not a real directory; remove or replace it and retry",
            dir.display()
        );
    } else {
        fs::create_dir(dir)
            .or_else(|err| {
                if err.kind() == std::io::ErrorKind::AlreadyExists
                    && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
                {
                    Ok(())
                } else {
                    Err(err)
                }
            })
            .with_context(|| {
                format!(
                    "could not create offer receipt directory {}; check the state directory and retry",
                    dir.display()
                )
            })?;
    }
    let old = stat(&path).with_context(|| {
        format!(
            "could not check offer receipt path {}; check the state directory and retry",
            path.display()
        )
    })?;
    if let Some(m) = &old {
        check_file(&path, m, "offer receipt path")?;
        claim.status = "review".into();
        // Nothing is requested now, so only what is left of the first hold counts.
        claim.requested_at = if let Ok(bytes) = fs::read(&path)
            && let Ok(first) = serde_json::from_slice::<Claim>(&bytes)
        {
            first.requested_at.min(at)
        } else {
            m.modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_secs())
                .min(at)
        };
    } else {
        save(&path, &claim).with_context(|| {
            format!(
                "could not save offer receipt {}; no reset was requested; check the state directory and retry",
                path.display()
            )
        })?;
        prune(dir, at);
    }
    e.claim = Some(claim);
    Ok(old.is_none().then_some(end))
}

fn prune_single_link(metadata: impl FnOnce() -> std::io::Result<fs::Metadata>) -> bool {
    !cfg!(unix) || metadata().is_ok_and(|m| single_link(&m))
}

fn prune(dir: &Path, at: u64) {
    #[cfg(test)]
    RECEIPT_SCANS.with(|count| count.set(count.get() + 1));
    let Some(cutoff) = at.checked_sub(86_400) else {
        return;
    };
    #[cfg(test)]
    RECEIPT_DIR_STATS.with(|count| count.set(count.get() + 1));
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let cutoff = cutoff.to_string();
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("claude-week-"))
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|digits| {
                !digits.is_empty()
                    && (digits.len() == 1 || !digits.starts_with('0'))
                    && (digits.len() < cutoff.len()
                        || (digits.len() == cutoff.len() && digits <= cutoff.as_str()))
                    && digits.bytes().rev().all(|b| {
                        #[cfg(test)]
                        RECEIPT_DIGIT_CHECKS.with(|count| count.set(count.get() + 1));
                        b.is_ascii_digit()
                    })
            })
        {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_file()) && prune_single_link(|| entry.metadata()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The state directory, if there is one. A link or anything else there is refused.
fn state_meta(state: &Path) -> Result<Option<fs::Metadata>> {
    // A trailing slash makes symlink_metadata follow the final link.
    let found = meta(state.components().as_path()).with_context(|| {
        format!(
            "could not check state directory {}; check the state path and retry",
            state.display()
        )
    })?;
    ensure!(
        !found.as_ref().is_some_and(|m| m.file_type().is_symlink()),
        "state path {} is a symbolic link; remove or replace it and retry",
        state.display()
    );
    ensure!(
        found.as_ref().is_none_or(|m| m.is_dir()),
        "state path {} is not a directory; remove or replace it and retry",
        state.display()
    );
    Ok(found)
}

fn create_state(state: &Path) -> Result<()> {
    if state_meta(state)?.is_some() {
        return Ok(());
    }
    fs::create_dir_all(state).with_context(|| {
        format!(
            "could not create state directory {}; check the state path and retry",
            state.display()
        )
    })
}

fn offer_lock_path(state: &Path) -> Result<std::path::PathBuf> {
    let path = state.join("offers.lock");
    if let Some(m) = meta(&path).with_context(|| {
        format!(
            "could not check offer lock path {}; check the state directory and retry",
            path.display()
        )
    })? {
        check_file(&path, &m, "offer lock path")?;
        // Otherwise a lock nobody can take looks like a check that never ends.
        fs::File::options()
            .write(true)
            .open(&path)
            .with_context(|| {
                format!(
                    "could not open offer lock {}; check its permissions and retry",
                    path.display()
                )
            })?;
    }
    Ok(path)
}

pub fn run(pool: &Pool, state: &Path, options: Options) -> Result<Value> {
    run_with(pool, state, options, std::io::stdin())
}

fn run_with(pool: &Pool, state: &Path, options: Options, input: impl Read) -> Result<Value> {
    match (options.capture, options.pool_sha256.as_deref()) {
        (true, _) if options.refresh => {
            bail!("cannot combine a browser capture with a native refresh")
        }
        (true, None) => bail!("browser reading requires a pool pin"),
        (false, Some(_)) => bail!("pool pin requires a browser capture"),
        _ => {}
    }
    ensure!(
        !(options.open_usage && options.behind),
        "cannot combine --open-usage with --behind"
    );
    ensure!(
        options.refresh || !(options.open_usage || options.behind),
        "opening the usage window requires a native refresh"
    );
    ensure!(
        !options.redeem_free || (options.refresh && options.all_in),
        "free weekly reset requires a native refresh with --all-in"
    );
    let has_state = options.refresh || options.capture || state_meta(state)?.is_some();
    let supported = account(pool);
    if options.refresh || options.capture {
        ensure!(
            supported,
            "Track the Claude weekly subscription first: the pool has no subscription group claude with the window claude-week; add it and retry"
        );
        ensure!(
            !options.redeem_free || meter::collected_by(pool, "claude", WEEK),
            "free weekly reset requires a collector for claude-week; configure one in the pool and retry"
        );
    }
    let redeem = cfg!(target_os = "macos") && options.redeem_free;
    let mut updated = false;
    let native = if options.refresh {
        create_state(state)?;
        let lock_path = offer_lock_path(state)?;
        let guard = lock(&lock_path)
            .context("offer check in progress; wait for it to finish and retry")?;
        if redeem {
            touch(state)?;
        }
        // Before the reading, which can fail.
        end_far_hold(state, now())?;
        let parsed = panel(&options);
        if let Err(error) = &parsed
            && tracks_duet(pool)
        {
            let why = missed_reason(error, crate::browser::access::obstacle);
            record_missed(state, now(), why)?;
        }
        let parsed = parsed?;
        check_panel(&parsed, now())?;
        updated = meter::claude(pool, state)?;
        ensure!(
            updated || !options.redeem_free,
            "confirm a current Claude Code balance before a reset"
        );
        Some((parsed, guard))
    } else {
        None
    };
    let key = if let Some(pin) = options.pool_sha256.as_deref() {
        ensure!(
            pin.len() == 64
                && pin.bytes().all(|b| b.is_ascii_hexdigit())
                && pin == pool_hash(pool)?,
            "pool changed since this browser reading started; review the pool and take a new reading"
        );
        pin.to_owned()
    } else {
        pool_hash(pool)?
    };
    let evidence = if options.refresh || options.capture {
        let duet = tracks_duet(pool);
        let mut saved = None;
        let (p, _guard) = if let Some(reading) = native {
            reading
        } else {
            let p = capture(input)?;
            check_panel(&p, now())?;
            create_state(state)?;
            let lock_path = offer_lock_path(state)?;
            let guard = lock(&lock_path)
                .context("offer check in progress; wait for it to finish and retry")?;
            (p, guard)
        };
        let mut requested = None;
        if !redeem {
            let mut ledger = Ledger::load(state)?;
            let at = now();
            check_reading(ledger.claude_offer.as_ref(), &p, at)?;
            let prev = ledger.claude_offer.clone().filter(|e| {
                e.observed_at == p.observed_at && same_panel(e, &key, &p, options.refresh)
            });
            if let Some(prev) = prev {
                if !options.refresh && recorded(pool, &ledger, &prev, &p, at) {
                    saved = Some(prev);
                } else if !prev.duet
                    && (!duet
                        || [true, false].into_iter().any(|current| {
                            same_missed(
                                ledger.claude_page.as_ref(),
                                at,
                                unread(&p, &prev, at, current),
                            )
                        }))
                {
                    let (observed, current) =
                        decide(pool, &key, &mut ledger, &p, at, options.refresh, duet)?;
                    if !observed.duet
                        // A rejected reading can still contribute to the usage history.
                        && (ledger.heard.is_empty() || in_history(state, &p))
                        && observed == prev
                        && (!duet
                            || same_missed(
                                ledger.claude_page.as_ref(),
                                at,
                                unread(&p, &observed, at, updated || current),
                            ))
                    {
                        saved = Some(observed);
                    }
                }
            }
        }
        if saved.is_none() {
            change_ledger(state, |ledger| {
                let at = now();
                let (mut observed, current) =
                    decide(pool, &key, ledger, &p, at, options.refresh, duet)?;
                if observed.duet {
                    ledger.claude_page = None;
                } else if duet {
                    let why = unread(&p, &observed, at, updated || current).into();
                    ledger.claude_page = Some(Missed { at, why });
                }
                if redeem {
                    requested = reserve(ledger, state, &p, &mut observed, at)?;
                }
                saved = Some(observed.clone());
                ledger.claude_offer = Some(observed);
                Ok(())
            })?;
        }
        if let Some(end) = requested {
            // The same scoped group and the same offer must still be visible.
            // An unconfirmed outcome remains charged against this one-shot offer.
            let result = swift(&[
                "--redeem-free",
                &end.to_string(),
                &p.remaining_bps.to_string(),
            ]);
            confirm_submission(result)?;
            saved = record_submitted(state, end)?;
        }
        saved
    } else if supported && has_state {
        load_offer(state)?
    } else {
        None
    }
    .filter(|e| e.pool_sha256 == key);
    let at = now();
    Ok(
        json!({"version":1,"as_of":at,"pool_sha256":key,"supported":supported,
        "native":cfg!(target_os="macos"),"state":evidence.as_ref().map_or("unknown",|e|e.state(at)),
        "offer":evidence,"more":table::rows(pool, state, at)}),
    )
}

/// The report for a person. The reset that Claude can offer comes first, if there is one.
pub(crate) fn text(report: &Value) -> String {
    let rows = report["more"].as_array().map_or(&[][..], Vec::as_slice);
    let at = report["as_of"].as_u64().unwrap_or(0);
    let more = show::plain(&table::text(rows, at));
    let more = show::wrap(&more);
    if report["offer"].is_null()
        || matches!(report["state"].as_str(), Some("none" | "expired" | "stale"))
        || (report["state"] == "unmatched"
            && ["weekly_expires_at", "boost_until"]
                .iter()
                .all(|key| report["offer"][*key].as_u64().is_none_or(|end| end <= at)))
    {
        return more.trim_end().into();
    }
    let reset = show::pick(report, &["state", "offer"]);
    format!("{}\n\n{}", show::text(&reset), more.trim_end())
}

#[cfg(test)]
mod tests;

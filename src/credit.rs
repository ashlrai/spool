//! A credit with a last day, as a person read it on the page of an organization. No
//! provider tells a program what is left of one. So Spool takes off what its own calls
//! cost, and sends one only if the credit covers the most that it can cost.
use crate::{
    holdings, integrations, leftover, meter,
    prices::{Used, cost, day},
    quota::month,
    report::countdown,
    show::{plain, usd},
    spec::{Pool, Resource},
    store::{LONGEST, Ledger, change, now},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// What a worker of an API adds to the text of a call, and how long an answer it asks
/// for, unless its command says otherwise. See `api_request` in `adapters/worker.py`.
const INSTRUCTIONS: u64 = 16_384;
const ANSWER: u64 = 4_096;
/// The same for Claude Code. After an answer that is too long it asks up to three times
/// for the rest, and each time it sends all of it again.
const CODE_ANSWER: u64 = 32_768;
const CODE_CALLS: u64 = 4;
const DAY: u64 = 86_400;
/// How many credits that ended are kept. Of monthly ones, that is a year.
const KEPT: usize = 12;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Credit {
    /// In millionths of a dollar, without what calls cost since somebody said it.
    left: u64,
    pub(crate) of: u64,
    /// Nobody knows it if nothing is left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ends_at: Option<u64>,
    said_at: u64,
    /// Whether the next one comes when this one ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    monthly: bool,
    /// How much that one is, if it is not as much as this one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<u64>,
    /// Until when its provider refuses every call, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blocked: Option<(u64, String)>,
    /// What calls that still run took, which can be more than they need.
    #[serde(default, skip_serializing_if = "is_zero")]
    held: u64,
    /// Whether a call took something off, so that `left` is no longer what the page says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    counted: bool,
    /// What Spool's own calls used of it, however often somebody looked at the page. An
    /// older Spool did not write it down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<u64>,
    /// Those that ended before it, the last one at the end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ended: Vec<Ended>,
}

/// What became of a credit when its last day came.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Ended {
    at: u64,
    of: u64,
    left: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<u64>,
}

/// Whether only a person can say what is left of this one.
pub(crate) fn by_hand(pool: &Pool, id: &str) -> bool {
    meter::is_observed(pool, id) && !meter::collected(pool, id) && holdings::is_credit(pool, id)
}

/// The command with which a person says it.
pub(crate) fn enter(id: &str) -> String {
    format!("spool credit --left LEFT --of ALL --ends DAY -- {id}")
}

/// The most that a call can cost: all the text that it may have, of which each token is
/// at least one byte, and the longest answer. An agent with tools has no such end.
pub(crate) fn most(r: &Resource, at: u64) -> Result<u64> {
    let (answer, calls) = match integrations::adapter(r, "") {
        ("api", Some("openai" | "anthropic")) => (ANSWER, 1),
        ("cli", Some("claude-console")) => (CODE_ANSWER, CODE_CALLS),
        _ => bail!("nothing bounds what a call of this worker costs"),
    };
    let said = r.argument(|a| a == "--max-tokens");
    let answer = said.map_or(Ok(answer), str::parse)?;
    let input = Some(r.input_limit() as u64 + INSTRUCTIONS + (calls - 1) * answer);
    // Claude Code keeps what it sends in the cache, which costs more.
    let kept = input.filter(|_| calls > 1);
    // One that a person picked for this call takes the place of the usual one.
    let picked = r.pick.as_ref().and_then(|pick| pick.exact.model.clone());
    let used = Used {
        model: picked.or_else(|| r.argument(|a| a == "--model").map(str::to_owned)),
        input: input.filter(|_| kept.is_none()),
        written: kept,
        written_long: kept,
        output: Some(answer),
        requests: Some(1),
        ..Used::default()
    };
    let one = cost(&used, at).map_err(anyhow::Error::msg)?;
    Ok(calls * one)
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Credit {
    pub(crate) fn blocked_until(&self, at: u64) -> Option<u64> {
        let (until, _) = self.blocked.as_ref()?;
        (*until > at).then_some(*until)
    }

    /// How much the next one is and when it comes, if there is one.
    pub(crate) fn next(&self) -> Option<(u64, u64)> {
        let comes = self.ends_at.filter(|_| self.monthly)?;
        Some((self.next.unwrap_or(self.of), comes))
    }

    /// What is left and all of it, in millionths of a dollar.
    pub(crate) fn money(&self) -> (u64, u64) {
        (self.left, self.of)
    }

    /// Of ten thousand.
    pub(crate) fn share(&self) -> u16 {
        self.part(self.left)
    }

    /// The same with what calls hold that still run. Most of that comes back.
    pub(crate) fn unspent(&self) -> u16 {
        self.part(self.left + self.held)
    }

    fn part(&self, n: u64) -> u16 {
        (u128::from(n) * 10_000 / u128::from(self.of.max(1))).min(10_000) as u16
    }

    /// Takes the most that the next call can cost. What it did not need comes back.
    pub(crate) fn take(&mut self, id: &str, r: &Resource, at: u64) -> Result<()> {
        if let Some(until) = self.blocked_until(at) {
            bail!("{id} is blocked for another {}", countdown(until - at));
        }
        let lasts = self.ends_at.is_none_or(|end| at + LONGEST < end);
        ensure!(lasts, "{id} ends before a call would");
        let most = most(r, at)?;
        let left = self.left.checked_sub(most);
        self.left = left.with_context(|| format!("{id} may not cover another call"))?;
        self.held += most;
        self.counted = true;
        Ok(())
    }

    /// Nobody knows of every call what it cost. Then all that it took stays taken.
    pub(crate) fn settle(&mut self, r: &Resource, sent: u64, cost: Option<u64>) {
        // Whoever said the number since then did not know of this call.
        let known = sent >= self.said_at;
        let most = most(r, sent).unwrap_or(0);
        let taken = if known { most.min(self.held) } else { 0 };
        self.held -= taken;
        self.left = (self.left + taken).saturating_sub(cost.unwrap_or(taken));
        self.used = self.used.map(|used| used + cost.unwrap_or(most));
        self.counted = true;
    }

    /// Whether both go back to the same word about what is left.
    pub(crate) fn same(&self, other: &Self) -> bool {
        (self.said_at, self.of, self.ends_at) == (other.said_at, other.of, other.ends_at)
    }

    /// Whether somebody said this one later.
    pub(crate) fn newer(&self, other: &Self) -> bool {
        self.said_at > other.said_at
    }

    /// Takes off what calls on another computer took since `before`, which both had.
    /// Without that only the lower number is sure.
    pub(crate) fn join(&mut self, there: &Self, before: Option<&Self>) {
        match before.filter(|b| b.same(there)) {
            Some(before) => {
                let sum = |a: u64, b: u64, both: u64| (a + b).saturating_sub(both);
                self.left = sum(self.left, there.left, before.left);
                self.held = sum(self.held, there.held, before.held);
                let used = self.used.zip(there.used).zip(before.used);
                self.used = used.map(|((a, b), both)| sum(a, b, both));
            }
            None => {
                self.left = self.left.min(there.left);
                self.held = self.held.max(there.held);
                self.used = self.used.max(there.used);
            }
        }
        self.counted |= there.counted;
        let until = |c: &Self| c.blocked.as_ref().map(|(until, _)| *until);
        if until(there) > until(self) {
            self.blocked = there.blocked.clone();
        }
    }

    fn over(&self, at: u64) -> bool {
        self.ends_at.is_some_and(|end| end <= at)
    }

    /// What is written down of it when it ends. The page knows better than Spool what is
    /// gone, so the calls cannot have used more than that.
    fn close(&self, at: u64) -> Option<Ended> {
        let gone = self.of.saturating_sub(self.left);
        Some(Ended {
            at: self.ends_at?.min(at),
            of: self.of,
            left: self.left,
            used: self.used.map(|used| (used + self.held).min(gone)),
        })
    }

    /// Those that have ended, the last one first.
    fn past(&self, at: u64) -> Vec<Ended> {
        let this = self.close(at).filter(|_| self.over(at));
        this.into_iter()
            .chain(self.ended.iter().rev().cloned())
            .collect()
    }

    /// Somebody entered it after `last`. It is the next one if the day of that one has come,
    /// or if nothing was left and this one ends later. Else it is another look at the same.
    fn after(mut self, last: &Credit, at: u64) -> Self {
        let used_up = last.left == 0 && self.left > 0;
        self.ended.clone_from(&last.ended);
        if last.over(at) || used_up && self.ends_at > last.ends_at {
            self.ended.extend(last.close(at));
            let old = self.ended.len().saturating_sub(KEPT);
            self.ended.drain(..old);
        } else {
            self.used = last.used;
        }
        self
    }

    pub(crate) fn report(&self, at: u64) -> Value {
        let blocked = self.blocked.as_ref().filter(|(until, _)| *until > at);
        json!({
            "left_micro_usd":self.left,"of_micro_usd":self.of,"said_at":self.said_at,
            "counted":self.counted,"monthly":self.monthly,
            "next_micro_usd":self.next().map(|(next, _)| next),
            "blocked_until":blocked.map(|(until, _)| until),"blocked_by":blocked.map(|(_, why)| why),
        })
    }
}

/// Whether nobody took a call, by the event that says how it ended. Then it cost nothing.
pub(crate) fn refused(event: &str, stage: Option<&str>) -> bool {
    matches!(event, "quota_paused" | "dispatch_declined") || unasked(stage)
}

/// Whether somebody has to sign in first, name another model or start Spool where it finds the
/// agent, or the request never got out, so that no model worked.
pub(crate) fn unasked(stage: Option<&str>) -> bool {
    matches!(
        stage,
        Some("signed_out" | "no_model" | "not_started" | "no_connection")
    )
}

/// What a call cost, from the event that says how it ended.
pub(crate) fn spent(event: &Value) -> Option<u64> {
    if refused(event["event"].as_str()?, event["detail"]["stage"].as_str()) {
        return Some(0);
    }
    let used: Vec<Used> = serde_json::from_value(event["detail"]["used"].clone()).ok()?;
    let at = event["at"].as_u64()?;
    let all: Result<Vec<_>, _> = used.iter().map(|row| cost(row, at)).collect();
    all.ok()
        .filter(|all| !all.is_empty())
        .map(|all| all.iter().sum())
}

fn dollars(text: &str) -> Result<u64, String> {
    let n: Option<f64> = text.trim_start_matches('$').replace(',', "").parse().ok();
    let n = n.filter(|n| (-1e6..=1e6).contains(n));
    let n = n.ok_or("expected dollars, such as 187.40")?;
    // An account can be below zero, and then nothing is left.
    Ok((n.max(0.0) * 1e6).round() as u64)
}

fn moment(text: &str) -> Result<u64, String> {
    let seconds = || text.parse().ok().filter(|n| *n > 1_000_000_000);
    let at = day(text).map(|day| day * 86_400).or_else(seconds);
    at.ok_or_else(|| "expected a day such as 2027-01-20, or a UNIX time".into())
}

/// The same day of a later month, the first one after now. Nobody may have said it for some
/// months. A shorter month has its last day for it.
fn month_on(comes: u64, at: u64) -> Result<u64> {
    let (first, mut next) = month(comes)?;
    loop {
        let (begin, end) = month(next)?;
        let same = (begin + comes - first).min(end - DAY + comes % DAY);
        if same > at {
            return Ok(same);
        }
        next = end;
    }
}

/// The name of the day. One that somebody wrote as a day begins in UTC.
fn on(at: u64) -> String {
    let at = if at.is_multiple_of(DAY) {
        at
    } else {
        leftover::wall(at)
    };
    leftover::date(at / DAY)
}

#[derive(clap::Args)]
pub struct Options {
    /// The organization, such as `anthropic` or `openai`, or the window in the pool.
    account: String,
    /// What is left, in dollars.
    #[arg(long, value_name = "DOLLARS", value_parser = dollars, allow_hyphen_values = true,
        required_unless_present_any = ["came", "ended"])]
    left: Option<u64>,
    /// How much it was at first.
    #[arg(long, value_name = "DOLLARS", value_parser = dollars)]
    of: Option<u64>,
    /// Its last day, or a UNIX time. Spool uses it until that day begins in UTC. It may be
    /// missing if nothing is left.
    #[arg(long, value_name = "DAY", value_parser = moment)]
    ends: Option<u64>,
    /// The next one comes when this one ends.
    #[arg(long)]
    monthly: bool,
    /// How much the next one is, if it is not as much as this one was.
    #[arg(long, value_name = "DOLLARS", value_parser = dollars, requires = "monthly")]
    next: Option<u64>,
    /// The provider refuses every call until then.
    #[arg(long, value_name = "DAY", value_parser = moment)]
    blocked_until: Option<u64>,
    /// What blocks it, in a few words.
    #[arg(long, value_name = "WORDS", requires = "blocked_until")]
    because: Option<String>,
    /// The next monthly credit is there, as much as was expected and for another month.
    #[arg(long, conflicts_with_all = ["left", "of", "ends", "monthly", "blocked_until"])]
    came: bool,
    /// Say what was left of those that have ended, and what Spool's own calls used.
    #[arg(long, conflicts_with_all = ["left", "of", "ends", "monthly", "blocked_until", "came"])]
    ended: bool,
}

/// What `--ended` says. Without a credit, nobody ever said what is left.
fn told(pool: &Pool, id: &str, credit: Option<&Credit>, at: u64) -> Value {
    let name = holdings::called(pool, id);
    let past = credit.map(|credit| credit.past(at));
    let text = match past.as_deref() {
        None => format!("{name}: nobody entered a credit, so what was left of one is unknown."),
        Some([]) => format!("{name}: no credit that was entered has ended yet."),
        Some([last, ..]) => format!(
            "{name}: {} of {} was left when it ended {} ago. What Spool's own calls used of it is {}.",
            usd(last.left),
            usd(last.of),
            countdown(at.saturating_sub(last.at)),
            last.used.map_or("unknown".into(), usd),
        ),
    };
    let row = |one: &Ended| {
        json!({"ended_at":one.at,"of_micro_usd":one.of,"left_micro_usd":one.left,
            "used_micro_usd":one.used})
    };
    let rows: Vec<_> = past.iter().flatten().map(row).collect();
    json!({"version":1,"window":id,"ended":rows,"summary":text})
}

pub fn run(options: Options, pool: &Pool, state: &Path) -> Result<Value> {
    let Options {
        account,
        left,
        of,
        ends,
        monthly,
        next,
        blocked_until,
        because,
        came,
        ended,
    } = options;
    let credits = pool.windows.keys().filter(|id| by_hand(pool, id));
    let credits: Vec<_> = credits.map(String::as_str).collect();
    let id = credits
        .iter()
        .find(|id| **id == account || holdings::parts(id).0 == account)
        .with_context(|| match &credits[..] {
            [] => "no organization with a credit is connected in this pool. How to do that: spool \
                 docs providers#api-credits"
                .into(),
            all => format!(
                "no credit is called {account}, choose from {}",
                all.join(", ")
            ),
        })?;
    let at = now();
    if ended {
        let ledger = Ledger::load(state)?;
        return Ok(told(pool, id, ledger.usage.credit(id), at));
    }
    let (left, of, ends, monthly) = if came {
        let ledger = Ledger::load(state)?;
        let last = ledger.usage.credit(id);
        let (next, comes) = last
            .and_then(Credit::next)
            .context("no next one is known")?;
        let over = last.is_some_and(|last| last.left == 0) || comes <= at;
        ensure!(over, "the last one is not used up. Enter what is left");
        (next, Some(next), Some(month_on(comes, at)?), true)
    } else {
        (left.context("--left is missing")?, of, ends, monthly)
    };
    ensure!(
        of.is_some() || left > 0,
        "--of is missing. Nothing is left, so say how much there was"
    );
    let of = of.unwrap_or(left);
    ensure!(of > 0 && left <= of, "--left cannot be more than --of");
    ensure!(ends.is_some() || left == 0, "--ends is missing");
    // Its page may say no end of what is used up. The next one then comes with the next month.
    let ends = match ends {
        None if monthly => Some(month(at)?.1),
        ends => ends,
    };
    ensure!(ends.is_none_or(|end| end > at), "it has ended");
    let because = because.map(|text| plain(&text)).unwrap_or_default();
    ensure!(
        because.chars().count() <= 120,
        "--because takes 120 letters"
    );
    let credit = Credit {
        left,
        of,
        ends_at: ends,
        said_at: at,
        monthly,
        next,
        blocked: blocked_until.map(|until| (until, because)),
        held: 0,
        counted: false,
        used: Some(0),
        ended: vec![],
    };
    let mut text = format!(
        "{}: {} of {} left",
        holdings::called(pool, id),
        usd(left),
        usd(of),
    );
    let end = ends.map(|end| countdown(end - at));
    text += &match end {
        Some(end) if left > 0 => format!(", ends on {}, in {end}.", on(ends.unwrap_or(0))),
        Some(end) if monthly => format!(
            ". The next one is {} and comes on {}, in {end}.",
            usd(next.unwrap_or(of)),
            on(ends.unwrap_or(0))
        ),
        _ => ".".into(),
    };
    if let Some(until) = credit.blocked_until(at) {
        text += &format!(" Blocked for another {}.", countdown(until - at));
    }
    std::fs::create_dir_all(state)?;
    change(state, |ledger| {
        let entered = credit.clone();
        let entered = match ledger.usage.credit(id) {
            Some(last) => entered.after(last, at),
            None => entered,
        };
        ledger.usage.enter(pool, id, entered, at)?;
        ledger.clear_window(id);
        Ok(())
    })?;
    Ok(json!({"version":1,"window":id,"credit":credit.report(at),"ends_at":ends,"summary":text}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_monthly_credit_comes_on_the_same_day_of_each_month() {
        let at = |date: &str| day(date).unwrap() * DAY;
        for (comes, now, next) in [
            ("2027-02-20", "2027-02-20", "2027-03-20"),
            ("2027-01-31", "2027-01-31", "2027-02-28"),
            ("2028-01-31", "2028-02-01", "2028-02-29"),
            ("2026-12-15", "2026-12-16", "2027-01-15"),
            // Nobody said it for some months.
            ("2027-02-20", "2027-05-20", "2027-06-20"),
            // It was used up, and the next one came early.
            ("2027-02-20", "2027-02-10", "2027-03-20"),
        ] {
            assert_eq!(month_on(at(comes), at(now)).unwrap(), at(next), "{comes}");
        }
        assert_eq!(
            month_on(at("2027-02-20") + 60, 0).unwrap(),
            at("2027-03-20") + 60
        );
        assert_eq!(on(at("2027-02-28")), "February 28");
    }

    #[test]
    fn a_new_look_at_the_page_meets_a_call_that_runs() {
        let r: Resource =
            serde_json::from_value(json!({"group":"g","units":1,"context_bytes":8192,
            "command":["python3","worker.py","openai","--model","gpt-5.5","--max-tokens","1000"]}))
            .unwrap();
        let entered = |left, said_at| Credit {
            left,
            of: 9_000_000,
            ends_at: Some(1_800_000_000),
            said_at,
            monthly: false,
            next: None,
            blocked: None,
            held: 0,
            counted: false,
            used: Some(0),
            ended: vec![],
        };
        let at = 1_790_000_000;
        let most = (8192 + INSTRUCTIONS) * 5 + 1000 * 30;
        let mut credit = entered(5_000_000, at);
        credit.take("it", &r, at).unwrap();
        credit.take("it", &r, at).unwrap();
        assert_eq!(credit.left, 5_000_000 - 2 * most);
        credit.settle(&r, at, Some(1000));
        assert_eq!((credit.left, credit.held), (4_999_000 - most, most));
        // The page was read while the other one ran. It gets nothing back from that.
        let mut credit = entered(4_000_000, at + 9);
        credit.settle(&r, at, Some(1000));
        credit.settle(&r, at + 9, Some(1000));
        assert_eq!(credit.left, 3_998_000);

        // Claude Code can send all of it four times, each time with what it has said so far.
        let mut cli = r;
        let words = [
            "claude",
            "--console",
            "/made/up",
            "--model",
            "claude-sonnet-5-6",
        ];
        cli.command.splice(2..5, words.map(str::to_owned));
        let one = (8192 + INSTRUCTIONS + 3 * 1000) * 4 + 1000 * 10;
        assert_eq!(super::most(&cli, at).unwrap(), 4 * one);
        // A person picked a dearer one for this call.
        let exact = json!({"model":"claude-opus-5-6"});
        cli.pick = serde_json::from_value(json!({"uses":exact,"exact":exact})).unwrap();
        let dearer = (8192 + INSTRUCTIONS + 3 * 1000) * 8 + 1000 * 20;
        assert_eq!(super::most(&cli, at).unwrap(), 4 * dearer);
        cli.pick = None;
        cli.command.truncate(3);
        let why = credit.take("it", &cli, at).unwrap_err().to_string();
        assert!(why.starts_with("nothing bounds"), "{why}");
    }

    #[test]
    fn what_a_person_writes() {
        for (text, micro) in [
            ("200", 200_000_000),
            ("$1,234.56", 1_234_560_000),
            ("-0.54", 0),
        ] {
            assert_eq!(dollars(text), Ok(micro), "{text}");
        }
        assert_eq!(moment("2027-01-20"), Ok(1_800_403_200));
        assert_eq!(moment("1800403200"), Ok(1_800_403_200));
        for wrong in ["", "nan", "inf", "2e9"] {
            assert!(dollars(wrong).is_err(), "{wrong}");
        }
        for wrong in [
            "",
            "soon",
            "20",
            "2027-13-01",
            "2027-01",
            "2027-01-20-1",
            "Jan 20",
        ] {
            assert!(moment(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn what_calls_took_on_two_computers_comes_off_together() {
        let credit = |left, held, used| -> Credit {
            serde_json::from_value(json!({"left":left,"of":100,"ends_at":900,"said_at":10,
                "held":held,"used":used}))
            .unwrap()
        };
        let said = |c: &Credit| (c.left, c.held, c.used);
        // A call held 20 when they last met. It ended there and took 5, and here two others did 7.
        let before = credit(70, 20, 10);
        let there = credit(85, 0, 15);
        let mut here = credit(63, 20, 17);
        here.join(&there, Some(&before));
        assert_eq!(said(&here), (78, 0, Some(22)));
        // Nobody knows what both had in common.
        let mut here = credit(63, 20, 17);
        here.join(&there, None);
        assert_eq!(said(&here), (63, 20, Some(17)));
        // Its provider refuses for as long as it told either of them.
        let mut there = there;
        there.blocked = Some((500, "used up".into()));
        here.join(&there, Some(&before));
        assert_eq!(here.blocked_until(400), Some(500));
    }
}

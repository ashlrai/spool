//! Each public case is four small integers. Derive the expected transition
//! from the contract first, then run both sides through the real engine.
use crate::{
    Permissions, checks,
    engine::Engine,
    outcomes::{self, History},
    pace,
    quota::Usage,
    spec::{Map, Pool},
    store::Ledger,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::{Value, json};
use std::{
    cmp::{Ordering, Reverse},
    path::Path,
};

pub(super) type Numbers = [u8; 4];

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    Alias,
    Busy,
    Checks,
    Grant,
    Pause,
    Tie,
    Turn,
    Weekly,
}

use Rule::*;

const RULES: [Rule; 8] = [Alias, Busy, Checks, Grant, Pause, Tie, Turn, Weekly];

/// Name, first and last size, and the largest value of each number. They all
/// start at one. The size after the last has no example in the range of this kind.
const ABOUT: [(&str, u64, u64, Numbers); 8] = [
    ("alias", 1, 32, [8, 8, 32, 64]),
    ("busy", 2, 6, [8, 8, 32, 64]),
    ("checks", 2, 50, [150, 4, 150, 150]),
    ("grant", 2, 4, [8, 8, 32, 64]),
    ("pause", 1, 150, [32, 8, 149, 32]),
    ("tie", 1, 16, [8, 8, 32, 64]),
    ("turn", 1, 173, [250, 250, 8, 8]),
    ("weekly", 1, 30, [8, 8, 32, 64]),
];

impl Rule {
    fn name(self) -> &'static str {
        ABOUT[self as usize].0
    }

    /// The first and the last size. The one after the last has no example in
    /// the range of this kind.
    fn sizes(self) -> (u64, u64) {
        let (_, first, last, _) = ABOUT[self as usize];
        (first, last)
    }

    /// The largest value of each number. They all start at one.
    fn range(self) -> Numbers {
        ABOUT[self as usize].3
    }

    fn covers(self, values: Numbers) -> bool {
        values
            .into_iter()
            .zip(self.range())
            .all(|(value, most)| (1..=most).contains(&value))
    }

    /// Every candidate input in the range, until one is what `stop` looks for.
    #[cfg(test)]
    fn inputs(self, mut stop: impl FnMut(Numbers) -> bool) -> Option<Numbers> {
        let [ma, mb, mc, md] = self.range();
        let mut try_one = |values: Numbers| stop(values).then_some(values);
        match self {
            Alias => {
                for a in 1..=ma {
                    for b in (a + 1)..=mb {
                        for c in a..=mc {
                            let used = u16::from(a) * u16::from(c / a);
                            let start = u16::from((c + 1).max(b));
                            let rem = (start + 1 - used) % u16::from(b);
                            let first = start + (u16::from(b) - rem) % u16::from(b);
                            for s in (first..=u16::from(md)).step_by(usize::from(b)) {
                                if let Some(v) = try_one([a, b, c, s as u8]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Busy => {
                for b in 2..=mb {
                    for a in (b + 1)..=ma {
                        for c in (2 * a)..=mc {
                            for s in (2 * c)..=md {
                                if let Some(v) = try_one([a, b, c, s]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Checks => {
                let [ma, mb, mc, md] = [ma, mb, mc, md].map(u16::from);
                for x in 1..=(ma / 3) {
                    let a = 3 * x;
                    for b in 1..=mb {
                        let lo = (x - 1) * b + 1;
                        let hi = (x * b).min(a);
                        let d2_lo = (2 * x - 1) * b + 1;
                        let d2_hi = (2 * x * b).min(a).min(md);
                        for c in lo..=hi.min(mc) {
                            for d in (lo..=hi.min(md)).chain(d2_lo..=d2_hi) {
                                if d != c
                                    && let Some(v) = try_one([a as u8, b as u8, c as u8, d as u8])
                                {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Grant => {
                for b in 2..=mb {
                    for a in (b + 1)..=ma {
                        for c in ((2 * a - 1)..=mc).step_by(usize::from(a)) {
                            for s in (c + 1)..=md {
                                if let Some(v) = try_one([a, b, c, s]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Pause => {
                for b in 2..=mb {
                    for d in ((2 * b)..=md).step_by(usize::from(b)) {
                        let max_c = (299 / u16::from(d / b)).min(u16::from(mc)) as u8;
                        for a in ((b + 1)..=d.min(ma)).step_by(usize::from(b)) {
                            for c in 1..=max_c {
                                if let Some(v) = try_one([a, b, c, d]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Tie => {
                for a in 1..=ma {
                    for b in (a + 1)..=mb {
                        for c in a..=mc {
                            let x = u16::from(c / a);
                            let lo = (x * u16::from(b)).max(u16::from(c) + 1);
                            let hi = ((x + 1) * u16::from(b) - 1).min(u16::from(md));
                            for s in lo..=hi {
                                if let Some(v) = try_one([a, b, c, s as u8]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Turn => {
                for c in 1..=mc {
                    for d in 1..=md {
                        let [cu, du] = [c, d].map(u64::from);
                        let p = cu * ((cu + du + 1) * (du + 1) - 2 * (cu + 1));
                        let q = du * (2 * (cu + du + 1) * (cu + 1) - (du + 1));
                        for b in 1..=mb {
                            let qb = q * u64::from(b);
                            if !qb.is_multiple_of(p) {
                                let a = qb / p;
                                if a > u64::from(b)
                                    && a <= u64::from(ma)
                                    && let Some(v) = try_one([a as u8, b, c, d])
                                {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
            Weekly => {
                for b in 1..=mb {
                    for a in (b + 1)..=ma {
                        for c in a..=mc {
                            let first = (c + 1) + (c + 1) % 2;
                            for s in (first..=md).step_by(2) {
                                if let Some(v) = try_one([a, b, c, s]) {
                                    return Some(v);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Challenge {
    rule: Rule,
    n: u64,
}

/// Every size of every kind, also those that nobody can take yet.
pub(super) fn challenges() -> impl Iterator<Item = Challenge> {
    RULES.into_iter().flat_map(|rule| {
        let (first, last) = rule.sizes();
        (first..=last).map(move |n| Challenge { rule, n })
    })
}

/// Three sizes of each kind to begin with. Once all of these are solved the
/// next one follows, so there is something to solve until a kind ends.
pub(super) fn offered(mut solved: impl FnMut(Challenge) -> bool) -> Vec<Challenge> {
    let mut found = Vec::new();
    for rule in RULES {
        let (first, last) = rule.sizes();
        let mut all = true;
        for n in first..=last {
            let c = Challenge { rule, n };
            found.push(c);
            if all {
                all = solved(c);
            }
            if n >= first + 2 && !all {
                break;
            }
        }
    }
    found
}

#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields, remote = "Self")]
pub(super) struct Evidence {
    change: String,
    /// What the two numbers count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "given")]
    counts: Option<[String; 2]>,
    pub(super) before: [u64; 2],
    pub(super) after: [u64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(deserialize_with = "given")]
    shared_units: Option<[u64; 2]>,
}

/// A claim may be left out, but one that is named needs a value, not null.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

impl Serialize for Evidence {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        // The derived function, which `remote` keeps apart from the trait.
        Self::serialize(self, to)
    }
}

/// The derived reader also takes a bare list, by position. Only an object
/// names what it claims.
impl<'de> Deserialize<'de> for Evidence {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Evidence;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an evidence object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Evidence, M::Error> {
                Evidence::deserialize(MapAccessDeserializer::new(map))
                    .map_err(|_| serde::de::Error::custom("invalid evidence object"))
            }
        }
        from.deserialize_map(Object)
            .map_err(|_| serde::de::Error::custom("invalid evidence object"))
    }
}

impl Challenge {
    pub(super) fn id(self) -> String {
        format!("{}-{}", self.rule.name(), self.n)
    }

    /// The order in the case file. With the newest size on top a new case is
    /// one added line. Below the last one, the line before needs a comma.
    pub(super) fn position(self) -> impl Ord {
        (self.rule, Reverse(self.n))
    }

    pub(super) fn title(self) -> String {
        const TEXT: [(&str, &str); 8] = [
            ("Shared limit · A gets ", ""),
            ("Busy slot · ", "-unit gap"),
            ("Changed file · ", " checks run for file c alone"),
            ("Expiring credit · B loses ", ""),
            (
                "Paused account · A waits ",
                " min after the first units return",
            ),
            ("Deadline tie · B loses ", ""),
            ("Slower worker · ", " min more a try"),
            ("Weekly plan · B gets ", ""),
        ];
        let (head, tail) = TEXT[self.rule as usize];
        format!("{head}{}{tail}", self.n)
    }

    fn description(self) -> &'static str {
        const TEXT: [&str; 8] = [
            "A worker inherits a limit and names it again. Check that each call spends it once.",
            "One worker loses its only slot. Check which whole call still fits this hour.",
            "A change has to run every check that leads to it, and no other. Find which ones these are.",
            "An extra unit of early credit changes how many calls another worker can make.",
            "Spent units come back one call at a time. Find when a paused account can start its next job.",
            "Two writers have equal targets. A one-second difference can change who goes first.",
            "The plan that ends first is used up first, unless its worker is too slow. Find where the job changes hands.",
            "Access ends in two hours. Check how Spool budgets the final calls on a weekly plan.",
        ];
        TEXT[self.rule as usize]
    }

    fn change(self) -> &'static str {
        match self.rule {
            Alias | Pause | Weekly => "Add one shared unit",
            Busy => "Occupy B's only slot",
            Checks => "Change a second file",
            Grant => "Add one credit unit for A",
            Tie => "Delay B's credit expiry by one second",
            Turn => "Add one minute to each try of A",
        }
    }

    fn counts(self) -> [String; 2] {
        let names = match self.rule {
            Checks => ["Checks that run", "Checks that do not"],
            Pause => ["Minute A can start", "Minute B can start"],
            Turn => ["Jobs for A", "Jobs for B"],
            _ => ["Calls of A", "Calls of B"],
        };
        names.map(Into::into)
    }

    fn letters(self) -> (&'static str, &'static str) {
        match self.rule {
            Checks | Turn => ("a,b,c,d", "a, b, c, d"),
            _ => ("a,b,c,s", "a, b, c, s"),
        }
    }

    fn conditions(self) -> String {
        let n = self.n;
        let calls = if n == 1 { "call" } else { "calls" };
        let minutes = if n == 1 { "minute" } else { "minutes" };
        let rule = match self.rule {
            Alias => format!(
                "A inherits the shared limit and names it again. Each call spends shared units only once. \
                 A is cheaper than B (a < b). A spends first and makes as many whole calls as c allows. \
                 That must be exactly {n} {calls} from c. \
                 B makes at least one call with the remaining shared units. Adding one unit to \
                 s must enable exactly one more B call while leaving A unchanged."
            ),
            Busy => format!(
                "B costs at least two units. A costs exactly {n} more than B. Set c to cover \
                 at least two A calls and s to cover at least twice c. A week's worth of units \
                 divided by 168 hours rounds up to one unit. The hourly budget rises to the \
                 cheapest available call: b while B is available and a while B is busy. \
                 Only B can run until its only slot is occupied, then only A."
            ),
            Grant => format!(
                "A costs more than B (a > b) and B costs at least two units (b >= 2). A spends first from c \
                 expiring credits, making as many whole calls as c allows. This credit does not add to the shared balance. \
                 B uses the remaining shared units. Increasing c by one must \
                 give A one more call and cost B exactly {n} calls. Both still run at least once."
            ),
            Tie => format!(
                "A costs less than B (a < b). Both must be able to afford the same whole number of calls \
                 individually (floor(c/a) = floor(s/b)). B has an extra credit expiring at the \
                 common deadline so B goes first. This credit does not add to the shared balance. \
                 If it expires one second later, A goes first. B must lose exactly {n} {calls} in the second scenario."
            ),
            Weekly => format!(
                "A costs more than B (a > b). Choose an even s. Access ends in two hours, so the hourly \
                 budget is half of s rounded up, but at least b. A goes first and makes as many whole calls \
                 as its c units allow within this budget. B gets exactly {n} {calls} from what is left. \
                 Adding one unit to s must enable exactly one more B call while leaving A unchanged."
            ),
            Checks => {
                return format!(
                    "A project has files 1 to a (a is 1 to 150). File k imports file k+b, if there is \
                     one (b is 1 to 4). Each file has one check. It runs when that file changed or \
                     any file that it leads to, over any number of imports. A check runs only once \
                     even if it leads to both changed files. Files c and d are two different ones \
                     (each 1 to a). Changing only file c must run exactly {n} checks, \
                     and changing file d as well must run exactly {n} more and leave exactly {n} \
                     that do not run."
                );
            }
            Pause => {
                return format!(
                    "Workers A and B share an account that can spend s units in any five hours (s \
                     is 1 to 32). A call spends its units when it starts, and they come back exactly \
                     five hours later. A call of A costs a units (1 to 32) and a call of B costs b \
                     units (2 to 8), with b < a <= s. B starts a call at minute 0 and another every \
                     c minutes (1 to 149). These calls use up all s units, so s is a multiple of b. \
                     With one extra unit, B makes the same calls and leaves one unit unused. \
                     The next call of B, at minute c*s/b, comes before minute 300 and is refused. \
                     B then stops, and A waits for enough units for one call. A must be able to \
                     start exactly {n} {minutes} after the first units come back, and one more unit \
                     in s must let A start exactly c minutes earlier than that."
                );
            }
            Turn => {
                return format!(
                    "Workers A and B are both free, and A's plan ends first. A passed its last c \
                     tries at this kind of job in a minutes each, and B its last d tries in b \
                     minutes each (a and b are 1 to 250, c and d are 1 to 8). Let m be the mean of all \
                     these tries, (a*c + b*d)/(c + d). Spool counts one more try of m minutes for \
                     each worker, so that A needs (m + a*c)/(c + 1) minutes for a job and B needs \
                     (m + b*d)/(d + 1). A gets the job, to use up its plan, unless it needs more \
                     than twice as long as B. Do not round. A must take exactly {n} {minutes} longer \
                     a try than B and need less than twice as long for a job, but with one more \
                     minute in each try of A, which changes m too, it must need more than twice as \
                     long."
                );
            }
        };
        format!(
            "Writers A and B cost a and b units per whole call (each 1 to 8). Initially, A can spend up to c \
             units (a to 32). Both draw from the same balance s (c < s <= 64 and s >= b). {rule}"
        )
    }

    pub(super) fn goal(self) -> String {
        self.goal_with(&self.conditions())
    }

    fn goal_with(self, conditions: &str) -> String {
        format!(
            "Replace the empty fixture with a JSON array [{}] of four unsigned integers only. {}",
            self.letters().0,
            conditions
        )
    }

    pub(super) fn prompt(self) -> String {
        self.prompt_with(&self.conditions())
    }

    fn prompt_with(self, conditions: &str) -> String {
        let name = self.rule.name();
        let n = self.n;
        format!(
            "Find one example for Spool's {} test.\n\n{}\n\n\
             Return only the JSON object below with the four nulls replaced by \
             the integers {} in that order. Omit Markdown and commentary.\n\
             {{\"challenge\":\"{name}-{n}\",\"values\":[null,null,null,null],\"version\":1}}",
            match self.rule {
                Checks => "changed file",
                Pause => "paused account",
                Turn => "next worker",
                _ => "hourly allocation",
            },
            conditions,
            self.letters().1
        )
    }

    pub(super) fn summary(self, covered: bool) -> Value {
        let conditions = self.conditions();
        json!({
            "id":self.id(), "title":self.title(), "description":self.description(),
            "goal":self.goal_with(&conditions), "prompt":self.prompt_with(&conditions),
            "status":if covered { "covered" } else { "open" },
        })
    }
}

impl Rule {
    /// Closed-form results before and after the change, for all numbers in the
    /// range that fit the setting. They share no code with the engine.
    fn outcome(self, values: Numbers) -> Option<[[u64; 2]; 2]> {
        if !self.covers(values) {
            return None;
        }
        let [a, b, c, d] = values.map(u64::from);
        match self {
            Checks => {
                if c > a || d > a || c == d {
                    return None;
                }
                // Every b-th file before a changed one leads to it. Two changes
                // on one such line run the checks up to the later of them.
                let runs = |file: u64| (file - 1) / b + 1;
                let both = if c % b == d % b {
                    runs(c.max(d))
                } else {
                    runs(c) + runs(d)
                };
                return Some([[runs(c), a - runs(c)], [both, a - both]]);
            }
            Pause => {
                if b < 2 || a <= b || a > d || !d.is_multiple_of(b) || c * (d / b) >= 300 {
                    return None;
                }
                // With `spare` units left, A waits for this many calls of B.
                let minute = |spare: u64| 300 + ((a - spare).div_ceil(b) - 1) * c;
                return Some([[minute(0), 300], [minute(1), 300]]);
            }
            Turn => {
                // Times c + d and both divisors, to stay with whole numbers.
                let jobs = |a: u64| {
                    let total = a * c + b * d;
                    let need = |own: u64, other: u64| (total + own * (c + d)) * (other + 1);
                    match need(a * c, d).cmp(&(2 * need(b * d, c))) {
                        Ordering::Less => Some([1, 0]),
                        Ordering::Greater => Some([0, 1]),
                        // Too close to call for an engine that rounds.
                        Ordering::Equal => None,
                    }
                };
                if a <= b {
                    return None;
                }
                return Some([jobs(a)?, jobs(a + 1)?]);
            }
            _ => {}
        }
        let s = d;
        if c < a || s <= c || s < b {
            return None;
        }
        let x = c / a;
        let y = (s - a * x) / b;
        match self {
            Alias if a < b => Some([[x, y], [x, (s + 1 - a * x) / b]]),
            Busy if b >= 2 && a > b && c >= a * 2 && s >= c * 2 => Some([[0, 1], [1, 0]]),
            Grant if b >= 2 && a > b => {
                let more = (c + 1) / a;
                Some([[x, y], [more, (s - a * more) / b]])
            }
            Tie if a < b && x == s / b => Some([[x.min((s - b * x) / a), x], [x, y]]),
            Weekly if a > b && s.is_multiple_of(2) => {
                // The hourly share can bind before A reaches its own cap.
                let calls = |share: u64| {
                    let share = share.max(b);
                    let first = c.min(share) / a;
                    [first, (share - first * a) / b]
                };
                Some([calls(s / 2), calls(s / 2 + 1)])
            }
            _ => None,
        }
    }

    /// The size whose conditions these numbers meet, with both results. A bad
    /// proposal fails the task. An engine disagreement is an infrastructure
    /// error and must never solicit a different answer.
    fn expected(self, values: Numbers) -> Option<(u64, [[u64; 2]; 2])> {
        let both = self.outcome(values)?;
        let [[x, y], [p, q]] = both;
        let [a, b, c, _] = values.map(u64::from);
        let (n, meets) = match self {
            Alias => (x, y > 0 && p == x && q == y + 1),
            Busy => (a - b, true),
            Checks => (x, p == 2 * x && q == x),
            Grant => (y - q, p == x + 1 && q > 0),
            Pause => (x - y, x == p + c),
            Tie => (y - q, y > q),
            Turn => (a - b, [x, p] == [1, 0]),
            // Reject the boundary if the extra unit goes to A instead.
            Weekly => (y, y > 0 && p == x && q == y + 1),
        };
        meets.then_some((n, both))
    }

    /// Run both sides through the engine. Returns the shared units it plans.
    fn confirm(self, values: Numbers, results: [[u64; 2]; 2]) -> Result<Option<[u64; 2]>> {
        let [a, b, ..] = values.map(u64::from);
        let both = match self {
            Checks => Some(runs(values)),
            Pause => Some(starts(values)?),
            Turn => Some(job(values)?),
            _ => None,
        };
        let mut units = [0; 2];
        for (i, expected) in results.into_iter().enumerate() {
            let changed = i == 1;
            let (actual, planned) = match both {
                Some(actuals) => (actuals[i], None),
                None => {
                    let (actual, planned) = mix(self, values, changed)?;
                    units[i] = planned;
                    (actual, Some(planned))
                }
            };
            let spent = planned.map(|_| a * expected[0] + b * expected[1]);
            ensure!(
                actual == expected && planned == spent,
                "the engine disagrees with the public control for {} (changed={changed}): \
                 expected {expected:?} (shared {spent:?}), got {actual:?} (shared {planned:?})",
                self.name(),
            );
        }
        Ok(both.is_none().then_some(units))
    }
}

impl Challenge {
    /// The one example that some kinds can build without a search.
    fn direct(self) -> Option<Numbers> {
        let n = u8::try_from(self.n).ok()?;
        match self.rule {
            Alias => Some([1, 2, n, n.checked_add(3)?]),
            Busy => {
                let a = n.checked_add(2)?;
                Some([a, 2, a.checked_mul(2)?, a.checked_mul(4)?])
            }
            Checks => {
                let d = n.checked_mul(2)?;
                Some([n.checked_mul(3)?, 2, d.checked_sub(1)?, d])
            }
            Grant => {
                let four = n.checked_mul(4)?;
                let (c, s) = (four.checked_sub(1)?, four.checked_add(2)?);
                Some([n.checked_mul(2)?, 2, c, s])
            }
            Pause if n.is_multiple_of(2) => Some([5, 2, n / 2, 6]),
            Pause => Some([3, 2, n, 4]),
            Tie => Some([1, 2, n.checked_mul(2)?, n.checked_mul(4)?]),
            Weekly => Some([2, 1, 2, n.checked_mul(2)?.checked_add(4)?]),
            Turn => None,
        }
    }

    fn search(self, mut check: impl FnMut(Numbers) -> bool) -> Option<Numbers> {
        if let Some(values) = self.direct() {
            return (self.rule.covers(values) && check(values)).then_some(values);
        }
        if self.rule == Turn {
            let n = u64::from(u8::try_from(self.n).ok()?);
            for c in 1..=8_u8 {
                for d in 1..=8_u8 {
                    let [cu, du] = [c, d].map(u64::from);
                    let p = cu * ((cu + du + 1) * (du + 1) - 2 * (cu + 1));
                    let q = du * (2 * (cu + du + 1) * (cu + 1) - (du + 1));
                    let Some(diff) = q.checked_sub(p).filter(|&diff| diff > 0) else {
                        continue;
                    };
                    let b = (p * n) / diff + 1;
                    if diff * b < p * (n + 1)
                        && let Some(a) = b.checked_add(n)
                        && let (Ok(a), Ok(b)) = (u8::try_from(a), u8::try_from(b))
                    {
                        let values = [a, b, c, d];
                        if self.rule.covers(values) && check(values) {
                            return Some(values);
                        }
                    }
                }
            }
        }
        None
    }

    // The bundled offline worker searches the public input space. It never
    // runs the engine, reads the answer file or supplies expected results.
    pub(super) fn example(self) -> Result<Numbers> {
        let fits = |v| self.rule.expected(v).is_some_and(|(n, _)| n == self.n);
        self.search(fits)
            .with_context(|| format!("no example for {}", self.id()))
    }

    pub(super) fn replay(self, values: Numbers) -> Result<Option<Evidence>> {
        if let Some((n, results)) = self.rule.expected(values)
            && n == self.n
        {
            let shared_units = self.rule.confirm(values, results)?;
            let [before, after] = results;
            return Ok(Some(Evidence {
                change: self.change().into(),
                counts: Some(self.counts()),
                before,
                after,
                shared_units,
            }));
        }
        Ok(None)
    }
}

/// How many checks of a chain of files run after one or two changes, and how many not.
fn runs([a, b, c, d]: Numbers) -> [[u64; 2]; 2] {
    let [a, b] = [a, b].map(usize::from);
    let name = |k: usize| format!("file{k}.py");
    let mut names = Vec::with_capacity(a);
    let files: checks::Files = (1..=a)
        .map(|k| {
            let file = name(k);
            names.push(file.clone());
            (file.clone(), (file, String::new()))
        })
        .collect();
    let imports: Vec<_> = (1..=a)
        .map(|k| {
            if k + b <= a {
                let target = names[k + b - 1].trim_end_matches(".py").as_bytes();
                let mut import = Vec::with_capacity(b"import ".len() + target.len() + 1);
                import.extend_from_slice(b"import ");
                import.extend_from_slice(target);
                import.push(b'\n');
                import
            } else {
                Vec::new()
            }
        })
        .collect();
    let text = (1..=a)
        .zip(names)
        .zip(imports)
        .map(|((_, file), import)| (file, import))
        .collect();
    let edited = [name(c.into()), name(d.into())];
    let links = checks::links(&files, &text);
    let (mut before, mut after) = (0, 0);
    for file in files.keys() {
        let uses = checks::follow(file, &links);
        let first = uses.contains(edited[0].as_str());
        before += usize::from(first);
        after += usize::from(first || uses.contains(edited[1].as_str()));
    }
    [[before, a - before], [after, a - after]].map(|pair| pair.map(|n| n as u64))
}

fn worker(group: &str, units: u64) -> Value {
    json!({"group":group,"units":units,"context_bytes":8192,"command":["unused"]})
}

/// A valid pool in which A and B each write with their own worker.
fn pool(mut config: Value) -> Result<Pool> {
    config["version"] = json!(1);
    config["actions"] = json!({"a":{"writer":"a"},"b":{"writer":"b"}});
    let pool: Pool = serde_json::from_value(config)?;
    pool.validate()?;
    Ok(pool)
}

/// The minutes at which the ledger lets A and B start again after a pause,
/// before and after adding one shared unit.
fn starts([a, b, c, s]: Numbers) -> Result<[[u64; 2]; 2]> {
    const WINDOW: u64 = 5 * 3600;
    let setup = |limit| {
        pool(json!({
            "default":"a",
            "groups":{"both":{"billing":"subscription","limit":1000,"slots":1,"windows":["hours"]}},
            "windows":{"hours":{"kind":"rolling","seconds":WINDOW,"limit":limit}},
            "resources":{"a":worker("both", a.into()),"b":worker("both", b.into())}
        }))
    };
    let resources = ["a".to_owned(), "b".to_owned()];
    let accepts = |pool: &Pool, ledger: &Ledger, id: &str, at| {
        let mut next = ledger.clone();
        let resource = if id == "a" {
            &resources[..1]
        } else {
            &resources[1..]
        };
        next.stage_at(pool, resource, at).ok().map(|_| next)
    };
    let before = setup(u64::from(s))?;
    let after = setup(u64::from(s) + 1)?;
    let mut base = Ledger::default();
    let every = u64::from(c) * 60;
    let mut calls = 0;
    while let Some(next) = accepts(&before, &base, "b", calls * every) {
        base = next;
        calls += 1;
        ensure!(calls <= u64::from(s), "the account never runs out");
    }
    // Units come back only with these calls. A second earlier is too early.
    let back = (0..calls).map(|k| k * every + WINDOW);
    let mut times: Vec<_> = [calls * every]
        .into_iter()
        .chain(back.flat_map(|t| [t - 1, t]))
        .collect();
    let mut both = [[0; 2]; 2];
    for (changed, (pool, slot)) in [&before, &after].into_iter().zip(&mut both).enumerate() {
        let mut ledger = base.clone();
        if changed == 1 {
            let limit = u64::from(s) + 1;
            while let Some(next) = accepts(pool, &ledger, "b", calls * every) {
                let t = calls * every + WINDOW;
                times.extend([t - 1, t]);
                ledger = next;
                calls += 1;
                ensure!(calls <= limit, "the account never runs out");
            }
        }
        let stop = calls * every;
        times[0] = stop;
        ledger.pause_group(pool, "b", None, stop);
        ensure!(
            ledger.paused_until("both", stop).is_some(),
            "the account is not paused"
        );
        let start = |id| {
            let at = times.partition_point(|&at| accepts(pool, &ledger, id, at).is_none());
            let at = *times.get(at).context("the account never starts again")?;
            ensure!(
                at.is_multiple_of(60),
                "{id} starts before its units are back"
            );
            Ok(at / 60)
        };
        *slot = [start("a")?, start("b")?];
    }
    Ok(both)
}

/// Who gets the next job of a kind that both did before, before and after the change.
fn job([a, b, c, d]: Numbers) -> Result<[[u64; 2]; 2]> {
    let account = |end| json!({"billing":"subscription","limit":1,"slots":1,"expires_at":end});
    let pool = pool(json!({
        "default":"b",
        "groups":{"a":account(3600),"b":account(7200)},
        "resources":{"a":worker("a", 1),"b":worker("b", 1)}
    }))?;
    let mission = serde_json::from_value(json!({
        "version":1,"family":"job","goal":"unused","root":"","files":[],
        "writable":[],"verify":[],"budget":1,"timeout_ms":1000
    }))?;
    let engine = Engine {
        pool: &pool,
        state: Path::new(""),
        permissions: &Permissions {
            allow: vec!["subscription".into()],
            ..Permissions::default()
        },
        mission: &mission,
        files: Map::new(),
        verifier: Map::new(),
        plans: Default::default(),
    };
    let minutes = |m: u64| m * 60_000;
    let ledger = Ledger::default();
    let ways = outcomes::ways(&pool, &ledger);
    let mut both = [[0; 2]; 2];
    for (changed, slot) in both.iter_mut().enumerate() {
        let tries = [
            ("a", minutes(u64::from(a) + changed as u64), c),
            ("b", minutes(b.into()), d),
        ];
        let history = History::passed(&ways, "job", 0, tries);
        let costs = history.costs(&ways, "job", 0).context("no recent try")?;
        let mut choice = engine.choose_on(None, None, false, &ledger, &mut Map::new(), 0)?;
        ensure!(
            choice.action == "a",
            "the plan that ends first is not used first"
        );
        engine.rank_queue_choice(&mut choice, &costs, false, &ledger, 0)?;
        *slot = match choice.action.as_str() {
            "a" => [1, 0],
            "b" => [0, 1],
            other => bail!("unknown worker {other}"),
        };
    }
    Ok(both)
}

/// Calls of A and B in the next hour, and the shared units they spend.
fn mix(rule: Rule, values: Numbers, changed: bool) -> Result<([u64; 2], u64)> {
    let [a, b, c, s] = values.map(u64::from);
    let step = u64::from(changed);
    let shared = if matches!(rule, Alias | Weekly) {
        s + step
    } else {
        s
    };
    let busy = matches!(rule, Busy) && changed;
    let end = match rule {
        Busy => 604800,
        Weekly => 7200,
        _ => 3600,
    };
    let group = |limit, expiry| {
        json!({
            "billing":"subscription","limit":limit,"slots":1,"expires_at":expiry,"windows":["shared"]
        })
    };
    let mut config = json!({
        "default":"a",
        "groups":{"a":group(c,1800),"b":group(128,end)},
        "windows":{"shared":{"kind":"rolling","seconds":604800,"limit":shared}},
        "resources":{"a":worker("a", a),"b":worker("b", b)}
    });
    // A repeats the shared window inherited from its account.
    config["resources"]["a"]["windows"] = json!(["shared"]);
    if matches!(rule, Grant) {
        config["groups"] = json!({"pair":group(s,end)});
        for id in ["a", "b"] {
            config["resources"][id]["group"] = json!("pair");
        }
        config["windows"]["credit"] = json!({"kind":"expires","expires_at":1800,"limit":c+step});
        config["resources"]["a"]["windows"] = json!(["shared", "credit"]);
    } else if matches!(rule, Tie) {
        config["groups"]["a"]["expires_at"] = json!(end);
        config["windows"]["credit"] = json!({"kind":"expires","expires_at":end+step,"limit":128});
        config["resources"]["b"]["windows"] = json!(["credit"]);
    }
    let pool = pool(config)?;
    let mut data = json!({"as_of":0,"windows":Usage::default().report(&pool,0)});
    for (name, account) in &pool.groups {
        data["groups"][name] =
            json!({"remaining":account.limit,"active":u8::from(name == "b" && busy)});
    }
    pace::add_report(&pool, &mut data);
    let mix = &data["pace"]["mix"];
    let calls = |id| mix["calls"][id].as_u64();
    // A worker whose only slot is taken is not in the mix at all.
    let b_calls = if busy {
        ensure!(mix["calls"].get("b").is_none(), "a busy worker gets calls");
        0
    } else {
        calls("b").context("no calls for B")?
    };
    let planned = mix["windows"]["shared"]["planned"].as_u64();
    Ok((
        [calls("a").context("no calls for A")?, b_calls],
        planned.context("no shared units")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::{Catalog, INCLUDED, catalog, parse, render};
    use super::*;
    use std::{collections::BTreeMap, fs, process::Command};

    /// Go through every input of a kind. Wherever the closed form finds an
    /// example the engine has to come to the same results, and so it has next
    /// to every fourth one, where one number is off by one and spoils it.
    fn agree(rule: Rule) {
        let mut sizes = BTreeMap::<u64, usize>::new();
        let mut found = 0_usize;
        rule.inputs(|values| {
            let Some((n, results)) = rule.expected(values) else {
                return false;
            };
            rule.confirm(values, results).unwrap();
            *sizes.entry(n).or_default() += 1;
            found += 1;
            if found.is_multiple_of(4) {
                let mut near = values;
                let step = if found.is_multiple_of(8) { 1 } else { -1 };
                let number = &mut near[found / 8 % 4];
                *number = number.saturating_add_signed(step);
                if rule.covers(near)
                    && rule.expected(near).is_none()
                    && let Some(results) = rule.outcome(near)
                {
                    rule.confirm(near, results).unwrap();
                }
            }
            false
        });
        // No size in between is without an example, and none is left out at
        // the end. One below the first would be too easy to be worth it.
        let (first, last) = rule.sizes();
        assert!((first..=last).all(|n| sizes.contains_key(&n)));
        assert!(!sizes.contains_key(&(last + 1)));
        // A lucky guess fails. The five oldest kinds are not that strict.
        if matches!(rule, Checks | Pause | Turn) {
            let most = sizes.values().max().unwrap();
            let inputs: usize = rule.range().into_iter().map(usize::from).product();
            assert!(most * 1000 < inputs, "{most} of {inputs}");
        }
    }

    macro_rules! agree {
        ($($name:ident: $rule:expr,)*) => {$(
            #[test]
            fn $name() {
                agree($rule);
            }
        )*};
    }

    agree! {
        the_engine_agrees_on_every_shared_limit: Alias,
        the_engine_agrees_on_every_busy_slot: Busy,
        the_engine_agrees_on_every_changed_file: Checks,
        the_engine_agrees_on_every_expiring_credit: Grant,
        the_engine_agrees_on_every_paused_account: Pause,
        the_engine_agrees_on_every_deadline_tie: Tie,
        the_engine_agrees_on_every_slower_worker: Turn,
        the_engine_agrees_on_every_weekly_plan: Weekly,
    }

    #[test]
    fn offered_checks_only_through_the_first_open_size() {
        let mut calls = BTreeMap::new();
        let found = offered(|c| {
            *calls.entry(c.rule).or_insert(0) += 1;
            false
        });
        assert_eq!(found.len(), RULES.len() * 3);
        assert!(RULES.into_iter().all(|rule| calls[&rule] == 1));
    }

    #[test]
    fn replay_every_published_case_and_prove_each_offered_challenge_is_satisfiable() {
        for (c, values) in catalog().unwrap() {
            let values = values.unwrap_or_else(|| c.example().unwrap());
            let evidence = c.replay(values).unwrap().unwrap();
            assert_ne!(evidence.before, evidence.after);
            for invalid in [[0; 4], [255; 4], [1, 1, 2, 1], [1, 1, 1, 1]] {
                assert!(c.replay(invalid).unwrap().is_none());
            }
        }
    }

    /// The case file before anybody solved anything. What is open in it never
    /// changes, however far the published one gets.
    fn untouched() -> String {
        let open = offered(|_| false).into_iter().map(|c| (c, None));
        render(&open.collect())
    }

    /// The text with one more solved case, and its line.
    fn solve(text: &str, c: Challenge, values: Numbers) -> (String, String) {
        let mut data = parse(text).unwrap();
        assert_eq!(
            data.insert(c, Some(values)),
            Some(None),
            "{} is not open",
            c.id()
        );
        (render(&data), format!("  \"{}\": {values:?},\n", c.id()))
    }

    #[test]
    fn the_next_size_opens_once_all_before_it_are_solved_until_the_kind_ends() {
        for rule in RULES {
            let mut text = INCLUDED.replace("\r\n", "\n");
            let state = |text: &str| -> (Vec<u64>, u64) {
                let data: Catalog = parse(text).unwrap();
                let kind = || data.iter().filter(|(c, _)| c.rule == rule);
                let open = kind().filter(|(_, values)| values.is_none());
                (
                    open.map(|(c, _)| c.n).collect(),
                    kind().next_back().unwrap().0.n,
                )
            };
            let last = rule.sizes().1;
            loop {
                let (mut open, top) = state(&text);
                let Some(n) = open.pop() else {
                    assert_eq!(top, last);
                    break;
                };
                let (after, line) = solve(&text, Challenge { rule, n }, [1; 4]);
                assert_eq!(after.replacen(&line, "", 1), text, "more than one new line");
                if open.is_empty() && top < last {
                    open.push(top + 1);
                }
                assert_eq!(state(&after).0, open);
                text = after;
            }
        }
    }

    #[test]
    fn the_case_file_holds_only_open_sizes_that_were_solved() {
        let first = Challenge { rule: Alias, n: 3 };
        let (text, _) = solve(&untouched(), first, first.example().unwrap());
        for line in [
            "  \"alias-32\": [1, 2, 32, 35],\n",
            "  \"alias-33\": [1, 2, 3, 4],\n",
            "  \"alias-03\": [1, 2, 3, 6],\n",
            "  \"alias-3\": [1, 2, 3, 6],\n",
            "  \"grant-5\": [1, 2, 3, 4],\n",
            "  \"other-1\": [1, 2, 3, 4],\n",
        ] {
            assert!(parse(&text.replacen("{\n", &format!("{{\n{line}"), 1)).is_err());
        }
        assert!(parse(&text.replace(": [", ":[")).is_err());
    }

    #[test]
    fn two_solutions_of_one_challenge_conflict_in_git_and_distant_lines_do_not() {
        let open = offered(|_| false);
        // Lines that stay as they are keep the two changes apart.
        let ties = open.iter().filter(|c| c.rule == Tie);
        let base = ties.fold(untouched(), |text, c| {
            solve(&text, *c, c.example().unwrap()).0
        });
        let (one, other) = (open[0], *open.last().unwrap());
        assert!(one != other);
        let first = one.example().unwrap();
        let second = one
            .rule
            .inputs(|v| v != first && one.replay(v).is_ok_and(|e| e.is_some()));
        let tmp = tempfile::tempdir().unwrap();
        let merge = |theirs: &str| {
            let sides = [&solve(&base, one, first).0, &base, theirs];
            for (name, text) in ["ours", "base", "theirs"].into_iter().zip(sides) {
                fs::write(tmp.path().join(name), text).unwrap();
            }
            let mut git = Command::new("git");
            git.current_dir(tmp.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "")
                .env("GIT_ATTR_NOSYSTEM", "1")
                .env("HOME", tmp.path())
                .env("XDG_CONFIG_HOME", tmp.path())
                .env("GIT_CEILING_DIRECTORIES", tmp.path())
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_COMMON_DIR")
                .args([
                    "-c",
                    "core.autocrlf=false",
                    "merge-file",
                    "ours",
                    "base",
                    "theirs",
                ]);
            let conflicts = git.status().unwrap().code().unwrap();
            (
                conflicts,
                fs::read_to_string(tmp.path().join("ours")).unwrap(),
            )
        };
        let (conflicts, text) = merge(&solve(&base, one, second.unwrap()).0);
        assert_eq!(conflicts, 1);
        assert!(parse(&text).is_err());
        let (conflicts, text) = merge(&solve(&base, other, [1; 4]).0);
        assert_eq!(conflicts, 0);
        let merged = parse(&text).unwrap();
        assert_eq!([merged[&one], merged[&other]], [Some(first), Some([1; 4])]);
    }

    #[test]
    fn every_example_is_constructed_without_scanning_the_input_space() {
        for c in challenges() {
            let mut checks = 0_usize;
            let found = c.search(|v| {
                checks += 1;
                c.rule.expected(v).is_some_and(|(size, _)| size == c.n)
            });
            assert_eq!(checks, 1, "scanned {checks} inputs for {}", c.id());
            assert_eq!(found, Some(c.example().unwrap()));
        }
    }

    #[test]
    fn turn_search_keeps_scanning_when_the_first_candidate_is_rejected() {
        let c = Challenge { rule: Turn, n: 4 };
        let first = c.example().unwrap();
        let later = c
            .search(|v| v != first && c.rule.expected(v).is_some_and(|(size, _)| size == c.n))
            .expect("expected a later Turn candidate");
        assert_ne!(later, first);
        assert!(c.rule.covers(later));
        assert_eq!(c.rule.expected(later).map(|(size, _)| size), Some(c.n));
    }

    #[test]
    fn paused_account_after_side_stages_extra_b_calls_until_it_pauses() {
        assert_eq!(starts([2, 1, 1, 2]).unwrap(), [[301, 300], [301, 300]]);
        assert_eq!(starts([3, 2, 1, 3]).unwrap(), [[300, 300], [301, 300]]);
    }

    #[test]
    fn engine_disagreement_reports_expected_and_actual_values() {
        let err = Alias
            .confirm([1, 2, 1, 4], [[9, 9], [1, 2]])
            .unwrap_err()
            .to_string();
        assert!(err.contains("expected [9, 9] (shared Some(27))"), "{err}");
        assert!(err.contains("got [1, 1] (shared Some(3))"), "{err}");
    }

    #[test]
    fn agree_scans_only_candidate_inputs_of_each_kind() {
        let mut visited = 0_usize;
        for rule in RULES {
            rule.inputs(|_| {
                visited += 1;
                false
            });
        }
        let full: usize = RULES
            .into_iter()
            .map(|r| r.range().into_iter().map(usize::from).product::<usize>())
            .sum();
        assert!(visited * 100 < full, "visited {visited} of {full} inputs");
    }

    #[test]
    fn deadline_tie_rejects_inputs_where_b_loses_no_calls() {
        assert_eq!(Tie.outcome([1, 3, 1, 5]), Some([[1, 1], [1, 1]]));
        assert_eq!(Tie.expected([1, 3, 1, 5]), None);
    }

    #[test]
    fn weekly_plan_rejects_inputs_where_b_gets_no_calls() {
        assert_eq!(Weekly.outcome([4, 2, 4, 10]), Some([[1, 0], [1, 1]]));
        assert_eq!(Weekly.expected([4, 2, 4, 10]), None);
    }

    #[test]
    fn outcome_rejects_out_of_range_and_zero_inputs() {
        for (rule, values) in [
            (Alias, [0, 2, 0, 4]),
            (Alias, [1, 0, 1, 2]),
            (Alias, [1, 2, 33, 36]),
            (Checks, [6, 0, 1, 2]),
            (Checks, [6, 2, 0, 2]),
            (Pause, [3, 2, 0, 4]),
        ] {
            assert_eq!(rule.outcome(values), None);
            assert_eq!(rule.expected(values), None);
        }
    }

    #[test]
    fn turn_search_rejects_oversized_n_without_overflow() {
        let c = Challenge {
            rule: Turn,
            n: u64::MAX,
        };
        assert_eq!(c.search(|_| true), None);
        assert!(c.example().is_err());
    }
}

//! What tokens cost at the makers' public prices, in whole micro-dollars.
//! `prices.json` has the numbers of their own pages: dollars for a million tokens.
use crate::{
    models::{clean_id, name::key},
    spec::Map,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};

const DAY: u64 = 86_400;
const MILLION: u128 = 1_000_000;

/// What a call used of one model. What its tool did not tell is missing.
/// `input`, `cached`, `written` and `output` together are all its tokens.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Used {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    /// Input that came from the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<u64>,
    /// Input that was written to the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<u64>,
    /// The part of `written` that stays there for longer, which costs more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_long: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
    /// The part of `output` that was thinking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
    /// How many requests it took, where that is known. A price for long contexts
    /// goes by the size of one request, and agents tell only the sum of many.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
}

impl Used {
    pub fn tokens(&self) -> u64 {
        let parts = [self.input, self.cached, self.written, self.output];
        parts.into_iter().flatten().sum()
    }

    /// A worker may be anyone's program, so what it says has to be possible. No
    /// call uses more tokens than this, and so no sum of calls overflows.
    pub fn clean(mut self) -> Option<Self> {
        let name = |id: &String| clean_id(id.strip_suffix("[1m]").unwrap_or(id));
        self.model = self.model.filter(name);
        [
            self.input,
            self.cached,
            self.written,
            self.written_long,
            self.output,
            self.thinking,
            self.requests,
        ]
        .into_iter()
        .flatten()
        .all(|n| n <= 10_000_000_000)
        .then_some(self)
    }
}

/// What one call took, for a person: its tokens, and their cost at API prices.
#[derive(Default, Serialize)]
pub(crate) struct Bill {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Missing where a part of it has no price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub micro_usd: Option<u64>,
    /// Who pays: a plan that includes it, a credit, or a key that costs money.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing: Option<String>,
    /// Which model the pool says it is, for a tool that does not.
    #[serde(skip)]
    pub model: Option<String>,
}

impl Bill {
    /// `total` is for a tool that does not split its tokens. Then there is no price.
    pub fn add_up(&mut self, used: Vec<Used>, total: Option<u64>, at: u64) {
        self.tokens = total;
        if used.is_empty() {
            return;
        }
        self.tokens = Some(used.iter().map(Used::tokens).sum());
        let costs = used.into_iter().map(|mut used| {
            used.model = used.model.or_else(|| self.model.clone());
            cost(&used, at).ok()
        });
        // Nobody sends a bill for a token of your own computer. It takes memory, power and time.
        let paid = self.billing.as_deref().filter(|who| *who != "local");
        self.micro_usd = paid.and_then(|_| costs.sum());
    }
}

/// Millionths. No page prints more decimals than that, so this is exact.
#[derive(Clone, Copy, Deserialize)]
#[serde(from = "f64")]
struct Micro(u128);

impl From<f64> for Micro {
    fn from(n: f64) -> Self {
        Self((n * 1e6).round() as u128)
    }
}

/// Where the page has no price for the cache, its tokens cost what input costs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Price {
    /// The first day it counts for. A new price goes after the old one, which
    /// stays for the days before.
    from: Option<String>,
    input: Micro,
    cached: Option<Micro>,
    written: Option<Micro>,
    written_long: Option<Micro>,
    output: Micro,
    long: Option<Long>,
}

/// By how much all of a request costs more when its input is over a limit.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Long {
    over: u64,
    input: Micro,
    output: Micro,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Known {
    Prices(Vec<Price>),
    /// Why it has no price.
    None(String),
}

/// The file has the maker's ID of each model, with `-fast` behind it for its fast mode.
static TABLE: LazyLock<BTreeMap<(String, bool), Known>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Page {
        models: Map<Known>,
    }
    let pages: Vec<Page> = serde_json::from_str(include_str!("prices.json")).expect("prices.json");
    let rows = pages.into_iter().flat_map(|page| page.models);
    rows.map(|(id, known)| (key(&id), known)).collect()
});

/// The number of a day such as 2027-01-12, counted from 1970.
pub(crate) fn day(date: &str) -> Option<u64> {
    let parts: Vec<u64> = date
        .split('-')
        .map(|n| n.parse().ok())
        .collect::<Option<_>>()?;
    let &[y @ 1970..=9999, m @ 1..=12, d @ 1..=31] = &parts[..] else {
        return None;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let last = match m {
        2 => 28 + u64::from(leap),
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d > last {
        return None;
    }
    // Years begin in March here, so that a leap day is the last of its year.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    Some(y * 365 + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 719_469)
}

/// What this cost at that time, or why nobody can say.
pub(crate) fn cost(used: &Used, at: u64) -> Result<u64, String> {
    let model = used
        .model
        .as_deref()
        .ok_or("The tool did not say which model.")?;
    let (name, fast) = key(model);
    let fast = fast || used.fast;
    let mode = if fast { " in fast mode" } else { "" };
    // A name such as shop/model is from somebody who has prices of their own.
    let known = TABLE.get(&(name, fast)).filter(|_| !model.contains('/'));
    let prices = match known {
        Some(Known::Prices(prices)) => prices,
        Some(Known::None(why)) => return Err(format!("No price for {model}. {why}")),
        None => return Err(format!("No price for {model}{mode}.")),
    };
    let from = |p: &&Price| {
        p.from
            .as_deref()
            .is_none_or(|from| day(from).expect("a day") <= at / DAY)
    };
    let price = prices.iter().rfind(from);
    let price = price.ok_or_else(|| format!("No price for {model} on that day."))?;

    let count = |n: Option<u64>| u128::from(n.unwrap_or_default());
    let [input, cached, written] = [used.input, used.cached, used.written].map(count);
    let longer = count(used.written_long).min(written);
    let write = price.written.unwrap_or(price.input);
    let read = input * price.input.0
        + cached * price.cached.unwrap_or(price.input).0
        + (written - longer) * write.0
        + longer * price.written_long.unwrap_or(write).0;
    let said = count(used.output) * price.output.0;
    let long = price.long.as_ref().filter(|long| {
        used.requests == Some(1) && input + cached + written > u128::from(long.over)
    });
    let total = match long {
        Some(long) => read * long.input.0 + said * long.output.0,
        None => (read + said) * MILLION,
    };
    // A price is for a million tokens, and a factor counts in millionths.
    Ok(((total + MILLION * MILLION / 2) / (MILLION * MILLION)) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{fs, path::Path};

    const TODAY: u64 = 20_809 * DAY;

    fn dollars(used: Value, at: u64) -> f64 {
        cost(&serde_json::from_value(used).unwrap(), at).unwrap() as f64 / 1e6
    }

    fn why_not(used: Value) -> String {
        cost(&serde_json::from_value(used).unwrap(), TODAY).unwrap_err()
    }

    #[test]
    fn each_part_has_its_own_price() {
        let m = 1_000_000;
        let used = json!({"model":"claude-opus-5-6","input":m,"cached":2 * m,"written":3 * m,
            "written_long":m,"output":m,"thinking":m / 2});
        // 4 + 2 * 0.2 + 2 * 5 + 8 + 20. Thinking is in the output already.
        assert_eq!(dollars(used, TODAY), 42.4);
        // The page has no price for the cache here, so it costs what input costs.
        let used = json!({"model":"gpt-5.5-pro","cached":m,"written":2 * m,"written_long":m});
        assert_eq!(dollars(used, TODAY), 90.0);
        // Not more can stay for longer than was written.
        let used = json!({"model":"claude-opus-5-6","written":m,"written_long":2 * m});
        assert_eq!(dollars(used, TODAY), 8.0);
        assert_eq!(Micro::from(0.0157).0, 15_700);
        // Halves of a micro-dollar are rounded up, once for the whole row.
        let tokens = |cached: u64| json!({"model":"claude-haiku-5-5","input":1,"cached":cached});
        for (cached, micros) in [(39, 0), (40, 1), (139, 1), (140, 2)] {
            let used = serde_json::from_value(tokens(cached)).unwrap();
            assert_eq!(cost(&used, TODAY), Ok(micros), "{cached}");
        }
    }

    #[test]
    fn no_call_uses_more_than_a_sum_can_hold() {
        let most = 10_000_000_000_u64;
        for part in [
            "input",
            "cached",
            "written",
            "written_long",
            "output",
            "thinking",
            "requests",
        ] {
            let used = |n: u64| serde_json::from_value::<Used>(json!({part:n})).unwrap();
            assert!(used(most).clean().is_some());
            assert_eq!(used(most + 1).clean(), None, "{part}");
        }
    }

    #[test]
    fn a_fast_mode_and_a_long_request_cost_more() {
        let used = |more: Value| {
            let mut used = json!({"model":"gpt-6.3-astra","input":300_000,"output":100_000});
            used.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            dollars(used, TODAY)
        };
        // An agent makes many requests, and any of them may have been short.
        assert_eq!(used(json!({})), 6.4);
        assert_eq!(used(json!({"fast":true})), 12.8);
        assert_eq!(used(json!({"model":"gpt-6.3-astra-xhigh-fast"})), 12.8);
        assert_eq!(used(json!({"requests":1})), 10.8);
        assert_eq!(used(json!({"requests":1,"fast":true})), 21.6);
        // All input counts for the limit, and up to it nothing changes.
        assert_eq!(
            used(json!({"requests":1,"input":200_000,"cached":72_000})),
            5.6288
        );
        assert_eq!(
            used(json!({"requests":1,"input":200_000,"cached":72_001})),
            9.257601
        );
        assert_eq!(
            used(json!({"requests":1,"input":200_000,"written":72_001})),
            10.64002
        );
        assert_eq!(used(json!({"requests":2})), 6.4);
    }

    #[test]
    fn work_keeps_the_price_of_its_day() {
        let used = json!({"model":"gemini-3.8-flash","input":1_000_000});
        let change = day("2027-01-01").unwrap() * DAY;
        assert_eq!(dollars(used.clone(), 0), 0.75);
        assert_eq!(dollars(used.clone(), change - 1), 0.75);
        assert_eq!(dollars(used, change), 1.5);
        for (date, n) in [
            ("1970-01-01", 0),
            ("1999-12-31", 10_956),
            ("2000-03-01", 11_017),
            ("2024-02-29", 19_782),
            ("2024-03-01", 19_783),
            ("2026-12-22", TODAY / DAY),
            ("2100-03-01", 47_541),
        ] {
            assert_eq!(day(date), Some(n), "{date}");
        }
        for date in [
            "2027-02-29",
            "2027-02-31",
            "2100-02-29",
            "2027-04-31",
            "2027-01-32",
        ] {
            assert_eq!(day(date), None, "{date}");
        }
        // Before the day it came out nobody knows what it would have cost.
        let used = json!({"model":"gemini-4-argon","input":1_000_000});
        assert_eq!(dollars(used.clone(), TODAY), 4.0);
        let before = serde_json::from_value(used).unwrap();
        cost(&before, day("2026-12-14").unwrap() * DAY).unwrap_err();
    }

    #[test]
    fn a_model_without_a_price_says_so() {
        for (used, why) in [
            (json!({"input":1}), "The tool did not say which model."),
            (json!({"model":"opus"}), "No price for opus."),
            // Another shop has its own prices, and a newer model too.
            (
                json!({"model":"vendor/gpt-6.3-astra"}),
                "No price for vendor/gpt-6.3-astra.",
            ),
            (
                json!({"model":"claude-opus-5-60"}),
                "No price for claude-opus-5-60.",
            ),
            (
                json!({"model":"grok-4.3","fast":true}),
                "No price for grok-4.3 in fast mode.",
            ),
            (
                json!({"model":"gemini-3.7-flash"}),
                "No price for gemini-3.7-flash. Google's page of prices does not list it.",
            ),
        ] {
            assert_eq!(why_not(used), why);
        }
    }

    /// Every model that Spool names in its own sources, and those that the makers'
    /// pages listed when the prices were read.
    #[test]
    fn every_known_model_has_a_price_or_a_reason() {
        fn names(path: &Path, found: &mut Vec<String>) {
            let file = path.file_name().unwrap().to_str().unwrap();
            // Tests make names up.
            let made_up =
                file.starts_with("test_") || file.contains(".test.") || file == "tests.rs";
            // What other agents said of themselves is kept in `adapters/agents`.
            if made_up || file == "prices.json" || path.ends_with("adapters/agents") {
                return;
            }
            if path.is_dir() {
                for entry in fs::read_dir(path).unwrap() {
                    names(&entry.unwrap().path(), found);
                }
                return;
            }
            let Ok(text) = fs::read_to_string(path) else {
                return;
            };
            let text = text.split("#[cfg(test)]").next().unwrap();
            // An account can be called claude-2.
            let makers = "claude-opus- claude-sonnet- claude-haiku- claude-fable- gpt- gemini- \
                grok- glm- swe- composer-";
            let makers: Vec<_> = makers.split_whitespace().collect();
            let number = |rest: &str| rest.starts_with(|c: char| c.is_ascii_digit());
            for word in text.split(|c: char| !c.is_ascii_alphanumeric() && !"-.".contains(c)) {
                if makers
                    .iter()
                    .any(|m| word.strip_prefix(m).is_some_and(number))
                {
                    found.push(word.trim_end_matches('.').to_owned());
                }
            }
        }
        let mut found = Vec::new();
        // The copy that a check builds in has only some adapters. They all are where it runs.
        let here = std::env::var_os("CARGO_MANIFEST_DIR").unwrap();
        for (root, part) in [
            (Path::new(env!("CARGO_MANIFEST_DIR")), "src"),
            (Path::new(&here), "adapters"),
        ] {
            let before = found.len();
            names(&root.join(part), &mut found);
            assert!(found.len() > before, "{part} names no model");
        }
        let listed = "gpt-6.3-astra gpt-6.2-sol gpt-6.1-terra gpt-6-luna claude-fable-5-2 \
            claude-opus-5-6 claude-sonnet-5-6 claude-haiku-5-5 gemini-4-carbon gemini-4-neon \
            gemini-helium grok-4.7 grok-4.6 grok-4.5 grok-4.3 grok-4.20-multi-agent-0309 \
            grok-4.20-0309-reasoning grok-4.20-0309-non-reasoning glm-5.4 glm-5.3-flashx \
            glm-5.3-flash glm-5.3-flashx-legal glm-5.3 glm-5.2 glm-5.1 glm-5 glm-4.7 glm-4.6";
        found.extend(listed.split_whitespace().map(str::to_owned));
        for name in found {
            let known = TABLE.contains_key(&key(&name));
            assert!(known, "{name} needs a price or a reason in src/prices.json");
        }
    }

    #[test]
    fn each_price_says_where_it_is_from() {
        let pages: Vec<Value> = serde_json::from_str(include_str!("prices.json")).unwrap();
        let mut count = 0;
        for page in &pages {
            assert!(page["page"].as_str().unwrap().starts_with("https://"));
            assert!(day(page["read"].as_str().unwrap()).unwrap() >= TODAY / DAY);
            for (name, prices) in page["models"].as_object().unwrap() {
                count += 1;
                let Some(prices) = prices.as_array() else {
                    continue;
                };
                let from = |p: &Value| p["from"].as_str().map(day);
                assert!(prices.is_sorted_by(|a, b| from(a) < from(b)), "{name}");
                for price in prices {
                    for (part, n) in price.as_object().unwrap() {
                        let Some(n) = n.as_f64() else { continue };
                        let millionths = n * 1e6;
                        assert!(
                            (millionths - millionths.round()).abs() < 1e-3,
                            "{name} {part}"
                        );
                    }
                }
            }
        }
        // No model is on two pages.
        assert_eq!(TABLE.len(), count);
    }
}

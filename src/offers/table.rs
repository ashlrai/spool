//! What makers give to people who pay for a plan or an API, keep an open project or run a
//! small company. The table in docs/offers.md is the only one. Somebody read each page on
//! the day it names. The page of an offer must still show what stands under "You get" as an
//! amount or in bold.
use crate::{
    docs, holdings, prices, report::countdown, spec::Map, spec::Pool, store, trace::many, transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

const PAGE: &str = include_str!("../../docs/offers.md");
pub(super) const NEWS: &str = include_str!("../../adapters/news.py");
const DAY: u64 = 86_400;
/// After so long without a look, an offer says that it is old.
const OLD: u64 = 60 * DAY;

pub(super) struct Offer<'a> {
    part: &'a str,
    pub(super) page: &'a str,
    /// Name, maker, for whom, what one gets, what one gives, day it was read, last day.
    pub(super) cells: [&'a str; 7],
    /// The whole line.
    pub(super) line: &'a str,
}

/// What this computer saw when it last looked at the page of an offer.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Look {
    looked_at: u64,
    /// When the page last showed all it must.
    #[serde(default)]
    read_at: u64,
    /// What it no longer shows.
    #[serde(default)]
    pub(super) gone: Vec<String>,
}

pub(super) fn table(text: &str) -> impl Iterator<Item = Offer<'_>> {
    let mut part = "";
    text.lines().filter_map(move |line| {
        part = line.strip_prefix("## ").unwrap_or(part);
        let row = line.strip_prefix("| [")?.strip_suffix('|')?;
        let (name, row) = row.split_once("](")?;
        let (page, row) = row.split_once(") | ")?;
        let mut cells = [name; 7];
        for (cell, text) in cells[1..].iter_mut().zip(row.split(" | ")) {
            *cell = text.trim();
        }
        Some(Offer {
            part,
            page,
            cells,
            line,
        })
    })
}

impl<'a> Offer<'a> {
    pub(super) fn must_show(&self) -> BTreeSet<&'a str> {
        let get = self.cells[3];
        let bold = get.split("**").skip(1).step_by(2);
        let amounts = get
            .split_whitespace()
            .filter(|word| word.starts_with('$'))
            .map(|word| word.trim_end_matches(['.', ',']));
        let shown = bold.chain(amounts);
        shown.filter(|word| !word.trim().is_empty()).collect()
    }

    fn row(&self, look: Option<&Look>, at: u64) -> Value {
        let [name, from, who, get, give, read, until] = self.cells.map(|cell| {
            docs::relink(&cell.replace("**", ""), |out, _| {
                if let Some(at) = out.rfind('[') {
                    out.remove(at);
                }
            })
        });
        let read = prices::day(&read).unwrap_or(0) * DAY;
        let read = look.map_or(read, |look| look.read_at.max(read));
        json!({"part":self.part,"name":name,"from":from,"for":who,"get":get,"give":give,
            "page":self.page,"read_at":read,"old":at > read + OLD,"until":prices::day(&until).map(|day| day * DAY),
            "gone":look.map_or(&[][..], |look| &look.gone)})
    }
}

/// Only the offers of makers whose plan or API is in this pool, and only until they end.
fn fitting<'a>(text: &'a str, pool: &Pool, at: u64) -> impl Iterator<Item = Offer<'a>> {
    let mine = holdings::makers(pool);
    table(text).filter(move |offer| {
        let of = |plan| mine.contains(&(offer.cells[1], plan));
        let ended = prices::day(offer.cells[6]).is_some_and(|day| at >= (day + 1) * DAY);
        let fits = match offer.part {
            "You have a plan" => of(true),
            "You pay for an API" => of(false),
            _ => of(true) || of(false),
        };
        fits && !ended
    })
}

pub(super) fn looks(state: &Path) -> Map<Look> {
    let raw = fs::read(state.join("offer-pages.json"));
    raw.ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

pub(super) fn rows(pool: &Pool, state: &Path, at: u64) -> Vec<Value> {
    let looks = looks(state);
    fitting(PAGE, pool, at)
        .map(|offer| offer.row(looks.get(offer.page), at))
        .collect()
}

/// The last day of an offer, in words.
fn last(day: u64, at: u64) -> String {
    match (day / DAY).saturating_sub(at / DAY) {
        0 => "today".into(),
        days => format!("in {}", many(days, "day")),
    }
}

/// The offers whose last day is at most three days ahead. They end with that day. Nobody
/// tells Spool whether one of them was claimed.
pub(super) fn soon<'a>(rows: &'a [Value], at: u64) -> impl Iterator<Item = Value> + 'a {
    rows.iter().filter_map(move |row| {
        let day = row["until"].as_u64()?;
        let near = (day / DAY).saturating_sub(at / DAY) <= 3;
        near.then(
            || json!({"name":row["name"],"from":row["from"],"ends_at":day + DAY,"unused":null}),
        )
    })
}

/// What ends soon for a person, one line for each.
pub(super) fn soon_text(rows: &[Value], at: u64) -> String {
    let line = |row: &Value| {
        let word = |key: &str| row[key].as_str().unwrap_or("");
        let end = row["ends_at"].as_u64().unwrap_or(at);
        let ends = match row["unused"] == true {
            true => format!("in {}", countdown(end.saturating_sub(at))),
            false => {
                let day = last(end.saturating_sub(DAY), at);
                format!("{day}. Spool cannot see whether you claimed it.")
            }
        };
        format!("  {}, from {}, {ends}\n", word("name"), word("from"))
    };
    match rows.iter().map(line).collect::<String>() {
        lines if lines.is_empty() => lines,
        lines => format!("Ends within three days\n\n{lines}\n"),
    }
}

/// The offers for a person to read, each with all it says.
pub(super) fn text(rows: &[Value], at: u64) -> String {
    let mut out = String::new();
    let mut part = "";
    for row in rows {
        let word = |key: &str| row[key].as_str().unwrap_or("");
        if word("part") != part {
            part = row["part"].as_str().unwrap_or("");
            writeln!(out, "{}{part}", if out.is_empty() { "" } else { "\n" }).unwrap();
        }
        writeln!(out, "\n  {}, from {}", word("name"), word("from")).unwrap();
        for (key, title) in [
            ("for", "For"),
            ("get", "Get"),
            ("give", "Give"),
            ("page", "Page"),
        ] {
            writeln!(out, "    {title:4}  {}", word(key)).unwrap();
        }
        let day = |key: &str| row[key].as_u64().unwrap_or(0) / DAY;
        let gone = row["gone"].as_array().into_iter().flatten();
        let gone: Vec<_> = gone.filter_map(Value::as_str).collect();
        let today = at / DAY;
        let mut read: String = match today.saturating_sub(day("read_at")) {
            0 => "today".into(),
            days => format!("{} ago", many(days, "day")),
        };
        if !gone.is_empty() {
            read += &format!(". The page no longer shows {}", gone.join(", "));
        } else if row["old"] == true {
            read += ". Look there before you count on it";
        }
        writeln!(out, "    Read  {read}").unwrap();
        if let Some(day) = row["until"].as_u64() {
            writeln!(out, "    Ends  {}", last(day, at)).unwrap();
        }
    }
    if rows.is_empty() {
        out += "No maker of an account in this pool has an offer that Spool knows.\n";
    }
    out + "\nSpool claims nothing. You do that on the page of the maker.\nAll offers: spool docs offers"
}

/// What to look for on which page. Each one is read at most once a day.
fn due<'a>(
    offers: impl Iterator<Item = Offer<'a>>,
    looks: &Map<Look>,
    at: u64,
) -> Map<BTreeSet<&'a str>> {
    let seen = |page| {
        looks
            .get(page)
            .is_some_and(|look| at < look.looked_at + DAY)
    };
    offers
        .filter(|offer| !seen(offer.page))
        .map(|offer| (offer.page.into(), offer.must_show()))
        .collect()
}

/// Look whether the pages still say the same. They are public, and nobody hears whose
/// accounts they fit.
pub(crate) fn look(pool: &Pool, state: &Path) -> Result<Value> {
    let (at, mut looks) = (store::now(), looks(state));
    let due = due(fitting(PAGE, pool, at), &looks, at);
    if !due.is_empty() {
        let script = transport::with_runtime(NEWS);
        let mut child =
            transport::isolated_python(&script).context("Python 3.9 or later is required")?;
        child.arg("--offers");
        let out = transport::run(child, json!(due).to_string().as_bytes(), 40_000, 65_536)?;
        ensure!(out.success, "the pages of the offers could not be read");
        let found = transport::object(&out.stdout).context("invalid reply about offers")?;
        note(&mut looks, due.into_keys(), found, at);
        store::save(&state.join("offer-pages.json"), &looks)?;
    }
    let rows = rows(pool, state, at);
    let changed = rows.iter().filter(|row| row["gone"] != json!([]));
    Ok(json!({"changed":changed.map(|row| &row["name"]).collect::<Vec<_>>()}))
}

/// A page that could not be read keeps its day, so that its offer gets old.
fn note(
    looks: &mut Map<Look>,
    due: impl Iterator<Item = String>,
    mut found: Map<Vec<String>>,
    at: u64,
) {
    for page in due {
        let gone = found.remove(&page);
        let look = looks.entry(page).or_default();
        look.looked_at = at;
        if let Some(gone) = gone {
            look.read_at = if gone.is_empty() { at } else { look.read_at };
            look.gone = gone;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
## You have a plan

| Offer | From | For | You get | You give | Read | Until |
| --- | --- | --- | --- | --- | --- | --- |
| [Credits](https://a.example/plan) | Anthropic | Max | $1,000, or $20 for each **new seat** | **No** [data](x.md) | 2026-12-23 | |
| [Credits](https://o.example/plan) | OpenAI | Pro | $100 | No data | 2026-12-23 | |

## You pay for an API

| [Tokens](https://a.example/api) | Anthropic | All | **1 million** | Data | 2026-12-23 | |
| [Tokens](https://o.example/api) | OpenAI | All | **1 million** | Data | 2026-12-23 | 2027-01-09 |

## You maintain an open project

| [Max](https://a.example/open) | Anthropic | Maintainers | **Max** | A form | 2026-12-23 | |
| [Pro](https://o.example/open) | OpenAI | Maintainers | **Pro** | A form | 2026-12-23 | |
| [Devin](https://d.example/open) | Cognition | Maintainers | $500 | A form | 2026-12-23 | |
";
    const READ: u64 = 20_810 * DAY;

    #[test]
    fn a_person_reads_all_of_an_offer_and_what_speaks_against_it() {
        let look = |gone: &[&str]| Look {
            read_at: READ,
            gone: gone.iter().map(|word| (*word).into()).collect(),
            ..Look::default()
        };
        let offers: Vec<_> = table(TEXT).collect();
        let rows = |at: u64| {
            [
                offers[0].row(Some(&look(&["$1,000"])), at),
                offers[3].row(None, at),
            ]
        };
        let page = text(&rows(READ + 2 * DAY), READ + 2 * DAY);
        assert_eq!(
            page,
            "You have a plan\n\n  Credits, from Anthropic\n    For   Max\n    \
             Get   $1,000, or $20 for each new seat\n    Give  No data\n    \
             Page  https://a.example/plan\n    \
             Read  2 days ago. The page no longer shows $1,000\n\n\
             You pay for an API\n\n  Tokens, from OpenAI\n    For   All\n    \
             Get   1 million\n    Give  Data\n    Page  https://o.example/api\n    \
             Read  2 days ago\n    Ends  in 15 days\n\n\
             Spool claims nothing. You do that on the page of the maker.\n\
             All offers: spool docs offers"
        );
        let late = READ + OLD + DAY;
        assert!(text(&rows(late)[1..], late).contains("ago. Look there before you count on it\n"));
        assert!(text(&[], READ).starts_with("No maker of an account in this pool"));
    }

    #[test]
    fn every_offer_has_a_page_a_day_and_something_to_look_for() {
        let offers: Vec<_> = table(PAGE).collect();
        assert!(!offers.is_empty());
        assert_eq!(offers.len(), PAGE.matches("\n| [").count());
        for offer in &offers {
            let [name, from, who, get, give, read, until] = offer.cells;
            let said = [from, who, get, give].iter().all(|cell| !cell.is_empty());
            assert!(said && offer.page.starts_with("https://"), "{name}");
            assert!(prices::day(read).is_some(), "{name}: {read}");
            assert!(
                until.is_empty() || prices::day(until).is_some(),
                "{name}: {until}"
            );
            assert!(!offer.must_show().is_empty(), "{name}: nothing to look for");
        }
        // These two decide who sees an offer.
        for part in ["You have a plan", "You pay for an API"] {
            assert!(offers.iter().any(|offer| offer.part == part), "{part}");
        }
        let first = table(TEXT).next().unwrap();
        assert_eq!(first.must_show(), ["$1,000", "$20", "new seat"].into());
        let row = first.row(None, READ);
        assert_eq!(
            (&row["give"], &row["read_at"]),
            (&json!("No data"), &json!(READ))
        );
    }

    #[test]
    fn an_offer_fits_whoever_has_an_account_there_until_it_ends() {
        let pool: Pool = serde_json::from_value(json!({"version":1,"default":"solo",
            "groups":{
                "work":{"billing":"subscription","limit":9,"slots":1},
                "openai-second":{"billing":"credit","limit":9,"slots":1},
                "devin":{"billing":"local","limit":9,"slots":1}},
            "resources":{"one":{"group":"work","units":1,"context_bytes":5000,
                "command":["python3","/x/worker.py","claude"]}},
            "actions":{"solo":{"writer":"one"}}}))
        .unwrap();
        let pages = |at| -> Vec<_> {
            let offers = fitting(TEXT, &pool, at).map(|offer| offer.page.split_at(8).1);
            offers.collect()
        };
        let end = prices::day("2027-01-10").unwrap() * DAY;
        let all = [
            "a.example/plan",
            "o.example/api",
            "a.example/open",
            "o.example/open",
        ];
        assert_eq!(pages(end - 1), all);
        assert_eq!(pages(end), [all[0], all[2], all[3]]);
    }

    #[test]
    fn a_look_renews_the_day_only_if_the_page_says_the_same() {
        let offer = table(TEXT).next().unwrap();
        let late = READ + OLD + 1;
        assert_eq!(offer.row(None, READ + OLD)["old"], false);
        assert_eq!(offer.row(None, late)["old"], true);
        let mut looks = Map::new();
        let mut look = |found: Value, at| {
            let found = serde_json::from_value(found).unwrap();
            note(&mut looks, [offer.page.to_string()].into_iter(), found, at);
            assert_eq!(looks[offer.page].looked_at, at);
            let row = offer.row(looks.get(offer.page), late);
            (
                row["read_at"].as_u64().unwrap(),
                row["old"] == true,
                row["gone"].clone(),
            )
        };
        // Nobody could read the page, then it says the same, and then it does not.
        assert_eq!(look(json!({}), late), (READ, true, json!([])));
        assert_eq!(look(json!({offer.page:[]}), late), (late, false, json!([])));
        assert_eq!(
            look(json!({offer.page:["$20"]}), late + 9),
            (late, false, json!(["$20"]))
        );
        assert_eq!(look(json!({}), late + 10), (late, false, json!(["$20"])));
        let pages = |at| due(table(TEXT), &looks, at).len();
        assert_eq!((pages(late + 9 + DAY), pages(late + 10 + DAY)), (6, 7));
    }
}

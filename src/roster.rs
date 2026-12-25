//! Who is in the pool, for a person. The JSON of the same command has all the rest.
use crate::{show::seen, trace::many};
use serde_json::{Map, Value};

fn list(of: &Value) -> impl Iterator<Item = &str> {
    of.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// How an account is paid.
fn paid(billing: &str) -> &'static str {
    match billing {
        "subscription" => "a subscription",
        "credit" => "a credit",
        "api" => "money for each call",
        _ => "your own computer",
    }
}

pub(crate) fn text(pool: &Value) -> String {
    let none = Map::new();
    let of = |key: &str| pool[key].as_object().unwrap_or(&none);
    let resources = of("resources");
    let off: Vec<_> = list(&pool["ledger"]["off"]).collect();
    let mut rows: Vec<_> = resources
        .iter()
        .map(|(id, r)| {
            let group = r["group"].as_str().unwrap_or_default();
            let account = &of("groups")[group];
            let state = match r["disabled"] == true {
                true => "not in use",
                false if off.contains(&id.as_str()) => "off",
                false => "on",
            };
            let pays = paid(account["billing"].as_str().unwrap_or_default());
            let place = r["host"].as_str().unwrap_or("this computer");
            [
                id.clone(),
                state.into(),
                format!("{group}, {pays}"),
                place.into(),
            ]
        })
        .collect();
    let rank = |state: &str| ["on", "off"].iter().position(|s| *s == state).unwrap_or(2);
    rows.sort_by_key(|row| rank(&row[1]));
    let on = rows.iter().filter(|row| row[1] == "on").count();
    let mut out = match (on, rows.len()) {
        (0, 1) => "The only agent here is not on.".into(),
        (0, n) => format!("None of the {n} agents here is on."),
        (on, n) if on == n => format!("{} on.", many(n as u64, "agent")),
        (on, n) => format!("{on} of {n} agents on."),
    };
    let unused = rows.iter().any(|row| row[1] == "not in use");
    if unused {
        out += " One that is not in use has \"disabled\": true in the pool file.";
    }
    let head = ["Agent", "State", "Paid by", "Runs on"].map(str::to_owned);
    rows.insert(0, head);
    let wide = [0, 1, 2].map(|n| rows.iter().map(|row| seen(&row[n])).max().unwrap_or(0));
    out += "\n\n";
    for [id, state, pays, place] in &rows {
        let (a, b, c) = (wide[0], wide[1], wide[2]);
        out += &format!("  {id:a$}  {state:b$}  {pays:c$}  {place}\n");
    }
    let teams = of("actions")
        .iter()
        .filter(|(_, action)| list(&action["readers"]).next().is_some());
    let teams: Vec<_> = teams.collect();
    if !teams.is_empty() {
        out += "\nTogether\n";
        let wide = teams.iter().map(|(id, _)| seen(id)).max().unwrap_or(0);
        for (id, action) in teams {
            let readers: Vec<_> = list(&action["readers"]).collect();
            let writer = action["writer"].as_str().unwrap_or_default();
            let read = if readers.len() == 1 { "reads" } else { "read" };
            out += &format!(
                "  {id:wide$}  {} {read}, {writer} writes\n",
                readers.join(" and ")
            );
        }
    }
    let less = of("accounts")
        .iter()
        .filter(|(_, told)| told["how"] != "all")
        .map(|(id, told)| format!("  {id}: {}\n", told["says"].as_str().unwrap_or_default()));
    let less: String = less.collect();
    if !less.is_empty() {
        out += &format!("\nHow much Spool may use\n{less}");
    }
    let named = |key: &str| pool[key].as_str().unwrap_or_default();
    out += &format!(
        "\nDefault      {}\nPool sha256  {}",
        named("default"),
        named("pool_sha256")
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_person_reads_who_is_on_first_and_how_each_is_paid() {
        let agent = |group: &str, disabled: bool| json!({"group":group,"disabled":disabled});
        let mut far = agent("own", false);
        far["host"] = json!("mini");
        let pool = json!({"default":"solo","pool_sha256":"abc","may_use":{"how":"all"},
            "groups":{"plan":{"billing":"subscription"},"own":{"billing":"local"},"key":{"billing":"api"}},
            "resources":{"a":agent("key", true),"b":agent("plan", false),"c":far},
            "ledger":{"off":["b"]},
            "accounts":{"plan":{"how":"share","says":"Up to 80%"},"own":{"how":"all","says":"Everything"}},
            "actions":{"solo":{"readers":[],"writer":"b"},"review":{"readers":["c","a"],"writer":"b"}}});
        let said = text(&pool);
        let want = "\
1 of 3 agents on. One that is not in use has \"disabled\": true in the pool file.

  Agent  State       Paid by                   Runs on
  c      on          own, your own computer    mini
  b      off         plan, a subscription      this computer
  a      not in use  key, money for each call  this computer

Together
  review  c and a read, b writes

How much Spool may use
  plan: Up to 80%

Default      solo
Pool sha256  abc";
        assert_eq!(said, want);
    }
}

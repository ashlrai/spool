//! Who is in the pool and who can work, for a person. The JSON of the same commands has
//! all the rest.
use crate::{show::seen, trace::many};
use serde_json::{Map, Value};

fn list(of: &Value) -> impl Iterator<Item = &str> {
    of.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// How an account is paid. With `own_bill`, only the settings of its agent know.
fn paid(billing: &str, own_bill: bool) -> &'static str {
    match billing {
        "subscription" | "api" if own_bill => "a plan or money, as its own settings say",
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
            let billing = account["billing"].as_str().unwrap_or_default();
            let pays = paid(billing, r["own_bill"] == true);
            let place = match r["cloud"] == true {
                true => "the cloud of its maker",
                false => r["host"].as_str().unwrap_or("this computer"),
            };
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
    if let Some(strays) = pool["strays"].as_str() {
        out += &format!(
            "\nYou chose this for names that are no longer in the pool, so it counts for nobody: \
             {strays}. Choose it again for the names they have now.\n"
        );
    }
    let named = |key: &str| pool[key].as_str().unwrap_or_default();
    out += &format!(
        "\nDefault      {}\nPool sha256  {}",
        named("default"),
        named("pool_sha256")
    );
    out
}

/// Nobody was asked to start one, so this is all that Spool can say.
const CAN_START: &str = "It can start one, as far as Spool knows.";

/// Who can take work now, and what keeps each other one from it.
pub(crate) fn doctor(seen: &Value) -> String {
    let none = Map::new();
    let agents = seen["resources"].as_object().unwrap_or(&none);
    let wide = agents.keys().map(|id| self::seen(id)).max().unwrap_or(0);
    let (mut ready, mut held) = (String::new(), String::new());
    for (id, agent) in agents {
        let Some(why) = agent["blocked"].as_str() else {
            ready += &format!("  {id}\n");
            continue;
        };
        // It stands beside the name, so it need not say that again.
        let why = agent["why"].as_str().unwrap_or(why);
        let why = why.replace(&format!(": {id} ("), " (");
        let why = match why.strip_prefix("nobody has read yet ") {
            Some(what) => format!("nobody has read yet {what}. spool usage --refresh does"),
            None => why,
        };
        let why = match why.strip_prefix("nobody has entered yet ") {
            Some(what) => format!("nobody has entered yet {what}"),
            None => why,
        };
        let why = match why.strip_prefix("requires ") {
            // On purpose, --all-in does not allow this one.
            Some(option @ "--allow api") => {
                format!("It needs your permission, because it can cost money: {option}")
            }
            Some(option) => format!("It needs your permission: {option}, or --all-in for all"),
            None => why,
        };
        held += &format!("  {id:wide$}  {why}\n");
        if agent["leader_blocked"].is_null() {
            held += &format!("  {:wide$}  The leader can still ask it\n", "");
        }
    }
    let count = agents.len() as u64;
    let can = ready.lines().count() as u64;
    let mut out = match (can, count) {
        (_, 0) => {
            let run = crate::help::planned();
            let run = run.unwrap_or("--connect NAME --track NAME".into());
            format!(
                "No agent is on. spool pool shows all that are here. This turns on yours: spool pool {run}"
            )
        }
        (0, 1) => "The only agent that is on cannot take work now.".into(),
        (0, n) => format!("None of the {n} agents that are on can take work now."),
        (can, n) if can == n => format!("{} can take work now.", many(n, "agent")),
        (can, n) => format!("{can} of the {n} agents that are on can take work now."),
    };
    if count > 0 && seen["live"] != true {
        out += " Nobody was asked whether it answers. With --live Spool does that.";
    }
    out += "\n";
    for (title, rows) in [("Ready", ready), ("Not now", held)] {
        if !rows.is_empty() {
            out += &format!("\n{title}\n{rows}");
        }
    }
    let sessions = seen["sessions"].as_object().unwrap_or(&none);
    if !sessions.is_empty() {
        let wide = sessions.keys().map(|id| self::seen(id)).max().unwrap_or(0);
        out += "\nSessions in the cloud\n";
        for (id, session) in sessions {
            let why = session["why"].as_str().unwrap_or_else(|| {
                match session["provider"].as_str() {
                    Some("codex") => {
                        "No local blocker recorded. Model access and Persistent mode remain unverified."
                    }
                    Some("antigravity" | "agy") => {
                        "No local blocker recorded. Spool has no built-in Antigravity hosted adapter; custom hosted execution remains unverified."
                    }
                    _ => CAN_START,
                }
            });
            out += &format!("  {id:wide$}  {why}\n");
        }
    }
    let slow = seen["slow_sources"].as_array().into_iter().flatten();
    let slow: String = slow
        .filter_map(|says| Some(format!("  {}\n", says.as_str()?)))
        .collect();
    if !slow.is_empty() {
        out += &format!("\nUsage\n{slow}");
    }
    let checks = &seen["checks"];
    out += "\nChecks\n";
    out += &match (checks["blocked"].as_str(), checks["note"].as_str()) {
        (Some(why), _) => format!("  Blocked  {why}"),
        (None, Some(note)) => format!("  {note}"),
        (None, None) => "  They run in the sandbox of check_inside.".into(),
    };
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
        let mut pool = json!({"default":"solo","pool_sha256":"abc","may_use":{"how":"all"},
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
        // What runs as its own settings have it can be part of a plan or cost money, whatever
        // Spool was allowed.
        for billing in ["api", "subscription"] {
            pool["groups"]["key"]["billing"] = json!(billing);
            pool["resources"]["a"]["own_bill"] = json!(true);
            let row =
                "a      not in use  key, a plan or money, as its own settings say  this computer";
            let said = text(&pool);
            assert!(said.contains(row), "{said}");
        }
        pool["resources"]["b"]["cloud"] = json!(true);
        assert!(
            text(&pool).contains(
                "  b      off         plan, a subscription                           the cloud of its maker\n"
            )
        );
    }

    #[test]
    fn codex_cloud_doctor_does_not_confirm_model_or_persistent_access() {
        let mut seen = json!({"live":false,"resources":{"local":{"blocked":null}},"sessions":{
            "codex-custom":{"provider":"codex","can_start":true,"why":null},
            "codex-held":{"provider":"codex","can_start":false,"why":"Not enough left."},
            "claude-cloud":{"provider":"claude","can_start":true,"why":null}
        }});
        for live in [false, true] {
            seen["live"] = json!(live);
            let said = doctor(&seen);
            let row = said
                .lines()
                .find(|line| line.contains("codex-custom"))
                .unwrap();
            assert_eq!(
                row.trim_start(),
                "codex-custom  No local blocker recorded. Model access and Persistent mode remain unverified."
            );
            assert!(said.contains("codex-held    Not enough left."));
            assert!(said.contains("claude-cloud  It can start one, as far as Spool knows."));
        }
    }

    #[test]
    fn antigravity_cloud_doctor_does_not_confirm_custom_hosted_execution() {
        let mut seen = json!({"live":false,"resources":{"local":{"blocked":null}},"sessions":{
            "agy-custom":{"provider":"agy","can_start":true,"why":null},
            "google-custom":{"provider":"antigravity","can_start":true,"why":null},
            "google-held":{"provider":"antigravity","can_start":false,"why":"Not enough left."},
            "devin-cloud":{"provider":"devin","can_start":true,"why":null},
            "grok-cloud":{"provider":"grok","can_start":true,"why":null}
        }});
        for live in [false, true] {
            seen["live"] = json!(live);
            let said = doctor(&seen);
            let unverified = "No local blocker recorded. Spool has no built-in Antigravity hosted adapter; custom hosted execution remains unverified.";
            for id in ["agy-custom", "google-custom"] {
                let row = said.lines().find(|line| line.contains(id)).unwrap();
                assert_eq!(row.trim().strip_prefix(id).unwrap().trim(), unverified);
            }
            for (id, expected) in [
                ("google-held", "Not enough left."),
                ("devin-cloud", CAN_START),
                ("grok-cloud", CAN_START),
            ] {
                let row = said.lines().find(|line| line.contains(id)).unwrap();
                assert_eq!(row.trim().strip_prefix(id).unwrap().trim(), expected);
            }
        }
    }

    #[test]
    fn the_doctor_says_first_how_many_can_work_and_then_what_helps_the_others() {
        let agent = |why: Value, lead: Value| json!({"blocked":why,"leader_blocked":lead});
        let ask = json!("requires --allow api");
        let away = json!("probe unavailable: mini (server_unreachable). Start its server.");
        let off = json!("switched off");
        let mut seen = json!({"live":false,"checks":{"blocked":null,"note":"All your rights."},"resources":{
            "codex":agent(Value::Null, Value::Null), "key":agent(ask.clone(), ask),
            "mini":agent(away.clone(), away), "opus":agent(off, Value::Null)}});
        let want = "\
1 of the 4 agents that are on can take work now. Nobody was asked whether it answers. With --live Spool does that.

Ready
  codex

Not now
  key    It needs your permission, because it can cost money: --allow api
  mini   probe unavailable (server_unreachable). Start its server.
  opus   switched off
         The leader can still ask it

Checks
  All your rights.";
        assert_eq!(doctor(&seen), want);
        seen["live"] = json!(true);
        seen["checks"] = json!({"blocked":"bwrap is missing","note":null});
        assert!(doctor(&seen).contains("can take work now.\n"));
        assert!(doctor(&seen).ends_with("Checks\n  Blocked  bwrap is missing"));
        seen["sessions"] = json!({"far":{"why":null},"farther":{"why":"`KEY` is not set here."}});
        let cloud = "
Sessions in the cloud
  far      It can start one, as far as Spool knows.
  farther  `KEY` is not set here.

Checks
";
        assert!(doctor(&seen).contains(cloud), "{}", doctor(&seen));
        seen["slow_sources"] = json!(["Source grok is slow."]);
        let slow = "\nUsage\n  Source grok is slow.\n\nChecks\n";
        assert!(doctor(&seen).contains(slow), "{}", doctor(&seen));
        seen["resources"] = json!({});
        assert!(doctor(&seen).starts_with("No agent is on."));
    }
}

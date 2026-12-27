//! Who has a computer of its own, and how old what is known of it is. What it wrote, the
//! titles of its work and where that is stay on this computer.
use super::brand;
use serde_json::{Map, Value, json};

const MAX_SAFE: u64 = (1 << 53) - 1;
// The same fixed owner-local receipt contract as teammates::local_activity, not an auth claim.
const LIVE_FOR: u64 = 120;
fn timestamp(value: &Value) -> Option<u64> {
    value.as_u64().filter(|at| *at > 0 && *at <= MAX_SAFE)
}
fn activity(report: &Value, mate: &Value) -> Option<Value> {
    let now = timestamp(&report["as_of"])?;
    let r = &mate["activity"];
    let at = timestamp(&r["at"])?;
    let until = timestamp(&r["until"])?;
    (r["source"] == "owner_local"
        && at <= now
        && now < until
        && at.checked_add(LIVE_FOR) == Some(until))
    .then(|| json!({"source":"owner_local","at":at,"until":until}))
}

pub(super) fn rows(report: &Value) -> Map<String, Value> {
    let all = report["teammates"].as_object().into_iter().flatten();
    all.filter(|(_, mate)| mate.is_object())
        .map(|(name, mate)| {
            let mut row = json!({});
            if let Some(name) = mate["name"].as_str() {
                row["name"] = json!(name);
            }
            if let Some(state) = mate["state"]
                .as_str()
                .filter(|s| matches!(*s, "waits" | "working" | "idle" | "unseen"))
            {
                row["state"] = json!(state);
            }
            for key in ["seen_at", "checked_at"] {
                if let Some(at) = timestamp(&mate[key])
                    .filter(|at| timestamp(&report["as_of"]).is_some_and(|now| *at <= now))
                {
                    row[key] = json!(at);
                }
            }
            if let Some(receipt) = activity(report, mate) {
                row["activity"] = receipt;
            }
            let mark = mate["mark"].as_str();
            row["mark"] = json!(mark.filter(|mark| brand(&format!("{mark}.svg")).is_some()));
            row["failed"] = json!(mate["failed"].is_string());
            row["workers"] = workers(report, name, mate);
            (name.clone(), row)
        })
        .collect()
}

/// Account rows contain the same recorded teammate. Resolve an explicit per-name row first;
/// a shared kind or identical record alone cannot distinguish two unbound teammates.
fn workers(report: &Value, name: &str, mate: &Value) -> Value {
    let accounts = report["accounts"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let named = |name: &str| {
        accounts
            .iter()
            .filter(|row| row["id"].as_str().and_then(|id| id.strip_prefix('@')) == Some(name))
            .collect::<Vec<_>>()
    };
    let own = named(name);
    let row = if !own.is_empty() {
        (own.len() == 1 && own[0]["teammate"] == *mate).then(|| own[0])
    } else {
        let implicit = accounts
            .iter()
            .filter(|row| {
                row["id"].as_str().is_some_and(|id| !id.starts_with('@'))
                    && row["teammate"] == *mate
            })
            .collect::<Vec<_>>();
        let unbound = report["teammates"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(other, row)| {
                let explicit = named(other);
                *row == mate && !(explicit.len() == 1 && explicit[0]["teammate"] == **row)
            })
            .count();
        (implicit.len() == 1 && unbound == 1).then(|| implicit[0])
    };
    let names = row
        .and_then(|row| row["workers"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| report["workers"].get(*name).is_some_and(Value::is_object))
        .collect::<std::collections::BTreeSet<_>>();
    json!(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_hears_who_and_when_and_whose_worker_it_is_but_none_of_their_words() {
        let said = json!({"seen":"PRIVATE","url":"PRIVATE","asks":"PRIVATE","failed":"PRIVATE",
            "open":[{"number":1,"title":"PRIVATE","url":"PRIVATE"}]});
        let mate = |more: Value| {
            let all = [&said, &more].map(|part| part.as_object().unwrap().clone());
            Value::from_iter(all.into_iter().flatten())
        };
        let activity = json!({"source":"owner_local","at":90,"until":210});
        let first = mate(
            json!({"kind":"claude-duet","name":"Claude Duet","mark":"claude-duet",
            "state":"working","seen_at":10,"checked_at":20,"activity":{"source":"owner_local","at":90,"until":210,"unknown":{"PRIVATE":"PRIVATE"}}}),
        );
        // Two of a kind look the same. The accounts of the pool are of the first.
        let report = json!({
            "as_of":100,"workers":{"night":{},"credit":{},"spare":{}},"teammates":{"duet":first,"more":first,
                "own":{"kind":"other","name":"Night shift","mark":"not-served","state":"idle"}},
            "accounts":[
                {"id":"@more","teammate":first,"workers":[]},
                {"id":"@own","teammate":{"kind":"other","name":"Night shift","mark":"not-served","state":"idle"},"workers":["night"]},
                {"id":"claude","workers":["claude"]},
                {"id":"claude-duet","teammate":first,"workers":["credit","spare"],"name":"PRIVATE"}]});
        let row = |workers: Value| {
            json!({"name":"Claude Duet","mark":"claude-duet","state":"working","seen_at":10,
                "checked_at":20,"activity":activity,"failed":true,"workers":workers})
        };
        // Exactly these fields, so nothing that somebody wrote can come along.
        let expected = json!({"duet":row(json!(["credit","spare"])),"more":row(json!([])),
            "own":{"name":"Night shift","mark":null,"state":"idle","failed":false,"workers":["night"]}});
        assert_eq!(Value::Object(rows(&report)), expected);
        assert_eq!(rows(&json!({})), Map::new());
    }
    #[test]
    fn only_current_exact_owner_reports_are_projected() {
        let make = |activity: Value| json!({"kind":"chatgpt-dot","name":"Dot","state":"idle","activity":activity});
        for invalid in [
            json!({"source":"unverified","at":100,"until":220}),
            json!({"source":"owner_local","at":111,"until":231}),
            json!({"source":"owner_local","at":1,"until":121}),
            json!({"source":"owner_local","at":100,"until":1000}),
            json!({"source":"owner_local","at":"100","until":220}),
            json!({"source":"owner_local","at":0,"until":120}),
        ] {
            let now = if invalid["at"] == 1 { 121 } else { 110 };
            assert!(
                rows(&json!({"as_of":now,"teammates":{"dot":make(invalid)}}))["dot"]["activity"]
                    .is_null()
            );
        }
    }

    #[test]
    fn ambiguous_duplicates_are_not_worker_associations_and_objects_are_never_forwarded() {
        let receipt = json!({"source":"owner_local","at":100,"until":220});
        let mut mate = json!({"kind":"chatgpt-dot","name":"Dot","state":"idle","activity":receipt});
        mate["seen_at"] = json!({"PRIVATE":"PRIVATE"});
        mate["checked_at"] = json!(111);
        let report = json!({"as_of":110,"workers":{"worker":{}},"teammates":{"a":mate,"b":mate},"accounts":[{"id":"chatgpt-dot","teammate":mate,"workers":["worker","worker","PRIVATE",{"PRIVATE":"PRIVATE"}]}]});
        let rows_out = rows(&report);
        assert_eq!(rows_out["a"]["activity"], receipt);
        for key in ["a", "b"] {
            assert_eq!(rows_out[key]["workers"], json!([]));
            assert!(rows_out[key]["seen_at"].is_null());
            assert!(rows_out[key]["checked_at"].is_null());
        }
        let report = json!({"as_of":110,"workers":{"worker":{}},"teammates":{"a":mate},"accounts":[{"id":"chatgpt-dot","teammate":mate,"workers":["worker","worker","PRIVATE",{"PRIVATE":"PRIVATE"}]}]});
        assert_eq!(rows(&report)["a"]["workers"], json!(["worker"]));
    }
}

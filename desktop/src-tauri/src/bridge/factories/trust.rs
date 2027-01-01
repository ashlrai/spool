use super::{Workspace, sha};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

type Bindings = BTreeSet<String>;

#[derive(Deserialize, Serialize)]
struct Group {
    billing: String,
    slots: u64,
    limit: u64,
    windows: Bindings,
}

#[derive(Deserialize, Serialize)]
struct Worker {
    group: String,
    windows: Bindings,
    // An earlier Spool did not keep these two. As they are here, they allow nothing.
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    context: u64,
}

/// Compare the whole file, with only these fields read separately. A new
/// setting needs review until this list says what it may do.
#[derive(Deserialize, Serialize)]
pub(super) struct Bounds {
    shape: String,
    names: String,
    groups: BTreeMap<String, Group>,
    workers: BTreeMap<String, Worker>,
    limits: BTreeMap<String, u64>,
    included: Bindings,
}

fn bindings(row: &mut Map<String, Value>) -> Option<Bindings> {
    row.remove("windows")
        .map(|value| serde_json::from_value(value).ok())
        .unwrap_or_else(|| Some(Bindings::new()))
}

impl Bounds {
    pub(super) fn read(ws: &Workspace) -> Option<Self> {
        Self::of(serde_json::from_slice(&ws.contents().ok()?).ok()?)
    }

    fn of(mut pool: Value) -> Option<Self> {
        let mut groups = BTreeMap::new();
        let mut workers = BTreeMap::new();
        let mut limits = BTreeMap::new();
        let mut included = Bindings::new();
        let mut names = BTreeMap::new();
        for (id, row) in pool.get_mut("groups")?.as_object_mut()? {
            let row = row.as_object_mut()?;
            names.insert(id.clone(), row.remove("name"));
            groups.insert(
                id.clone(),
                Group {
                    billing: row.get("billing")?.as_str()?.into(),
                    slots: row.remove("slots")?.as_u64()?,
                    limit: match row.remove("limit") {
                        Some(value) => value.as_u64()?,
                        None => u32::MAX.into(),
                    },
                    windows: bindings(row)?,
                },
            );
        }
        for (id, row) in pool.get_mut("resources")?.as_object_mut()? {
            let row = row.as_object_mut()?;
            workers.insert(
                id.clone(),
                Worker {
                    group: row.get("group")?.as_str()?.into(),
                    windows: bindings(row)?,
                    // Only what the engine takes for a yes is one. It refuses a null.
                    disabled: match row.remove("disabled") {
                        Some(value) => value.as_bool()?,
                        None => false,
                    },
                    context: row.remove("context_bytes")?.as_u64()?,
                },
            );
        }
        if let Some(all) = pool.get_mut("windows") {
            for (id, row) in all.as_object_mut()? {
                let row = row.as_object_mut()?;
                if row.get("kind")?.as_str()? == "observed" {
                    // This flag is only for an included allowance whose provider
                    // refuses at the limit and never charges for going over it.
                    if row.get("estimate").and_then(Value::as_bool) == Some(true) {
                        included.insert(id.clone());
                    }
                }
                limits.insert(id.clone(), row.remove("limit")?.as_u64()?);
            }
        }
        pool.sort_all_objects();
        Some(Self {
            shape: sha(&serde_json::to_vec(&pool).ok()?),
            names: sha(&serde_json::to_vec(&names).ok()?),
            groups,
            workers,
            limits,
            included,
        })
    }

    pub(super) fn permits(&self, next: &Self, opted_in: bool) -> bool {
        if self.shape != next.shape || !opted_in && self.names != next.names {
            return false;
        }
        let covered = |id: &str, group: &Group| {
            group.billing == "subscription"
                && !group.windows.is_empty()
                && group.windows.is_subset(&self.included)
                && self
                    .workers
                    .values()
                    .filter(|worker| worker.group == id)
                    .all(|worker| worker.windows.is_subset(&self.included))
        };
        self.limits
            .iter()
            .all(|(id, &limit)| next.limits.get(id).is_some_and(|&new| new <= limit))
            && self.groups.iter().all(|(id, old)| {
                next.groups.get(id).is_some_and(|new| {
                    let free = old.billing == "local" || covered(id, old);
                    (new.limit <= old.limit || opted_in && free)
                        && (new.slots <= old.slots
                            || opted_in && matches!(old.billing.as_str(), "local" | "subscription"))
                        && new.windows == old.windows
                })
            })
            && self.workers.iter().all(|(id, old)| {
                next.workers.get(id).is_some_and(|new| {
                    // Who is turned off or gets less at a time does no more than before.
                    let less = new.context <= old.context && (new.disabled || !old.disabled);
                    let same = new.windows == old.windows;
                    less && (same
                        || opted_in
                            && self.groups.get(&old.group).is_some_and(|group| {
                                // Adding a new quota can attach a paid grant. Only
                                // move a binding that the worker already draws from.
                                new.windows
                                    .difference(&old.windows)
                                    .all(|w| group.windows.contains(w))
                                    && old.windows.difference(&new.windows).all(|w| {
                                        group.windows.contains(w)
                                            || covered(&old.group, group)
                                                && self.included.contains(w)
                                    })
                            }))
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pool() -> Value {
        let free = json!({"kind":"observed","limit":10000,"max_age_seconds":300,"estimate":true});
        json!({
            "version":1,"default":"local",
            "windows":{
                "plan":free,"included-model":free,
                "grant":{"kind":"observed","limit":100,"max_age_seconds":300}
            },
            "groups":{
                "local":{"billing":"local","slots":1,"limit":4},
                "team":{"billing":"subscription","slots":1,"limit":800,"windows":["plan"]},
                "paid":{"billing":"credit","slots":1,"limit":10,"windows":["grant"]}
            },
            "resources":{
                "local":{"group":"local","command":["local"],"units":1,"context_bytes":1024},
                "model":{"group":"team","command":["adapter","--model","included"],"units":1,
                    "context_bytes":1024,"windows":["included-model"]},
                "off":{"group":"local","command":["other"],"units":1,"context_bytes":1024,"disabled":true},
                "paid":{"group":"paid","command":["adapter"],"env":["PAID_KEY"],"units":1,"context_bytes":1024}
            },
            "actions":{"local":{"writer":"local"}}
        })
    }

    #[test]
    fn opt_in_allows_local_caps_and_included_model_caps_without_command_changes() {
        let mut next = pool();
        let before = Bounds::of(next.clone()).unwrap();
        next["groups"]["local"]["slots"] = json!(4);
        next["groups"]["local"]["limit"] = json!(40);
        next["groups"]["team"]["name"] = json!("Included plan");
        next["groups"]["team"]["limit"] = json!(4000);
        next["resources"]["model"]["windows"] = json!(["plan"]);
        let after = Bounds::of(next).unwrap();
        assert!(!before.permits(&after, false));
        assert!(before.permits(&after, true));
    }

    #[test]
    fn less_is_allowed_without_an_answer_and_only_if_it_really_is_less() {
        let allows = |old: &Value, path: &str, value: Option<Value>| {
            let mut next = old.clone();
            let (parent, key) = path.rsplit_once('/').unwrap();
            let row = next.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            match value {
                Some(value) => row.insert(key.into(), value),
                None => row.remove(key),
            };
            let old = Bounds::of(old.clone()).unwrap();
            Bounds::of(next).is_some_and(|next| old.permits(&next, false))
        };
        let limit = "/windows/plan/limit";
        let (on, off) = ("/resources/model/disabled", "/resources/off/disabled");
        let context = "/resources/model/context_bytes";
        for (path, less) in [
            (limit, json!(5000)),
            ("/windows/grant/limit", json!(99)),
            (on, json!(true)),
            // The same, only written down.
            (on, json!(false)),
            (off, json!(true)),
            (context, json!(1023)),
            (context, json!(1024)),
        ] {
            assert!(allows(&pool(), path, Some(less.clone())), "{path} {less}");
        }
        for (path, more) in [
            (limit, json!(10001)),
            (limit, json!(-1)),
            (limit, json!(0.5)),
            (limit, json!("1")),
            (on, json!("true")),
            (on, json!(1)),
            (off, json!(false)),
            (context, json!(1025)),
            (context, json!("1")),
            (context, json!([])),
        ] {
            assert!(!allows(&pool(), path, Some(more.clone())), "{path} {more}");
        }
        // One that says nothing can stand for all there is.
        for path in [limit, off, context] {
            assert!(!allows(&pool(), path, None), "{path}");
            assert!(!allows(&pool(), path, Some(Value::Null)), "{path}");
        }
        assert!(!allows(&pool(), on, Some(Value::Null)));

        // What was turned off or lowered once does not come back without an answer.
        let mut less = pool();
        less["resources"]["model"]["disabled"] = json!(true);
        less["windows"]["plan"]["limit"] = json!(5000);
        assert!(!allows(&less, on, Some(json!(false))) && !allows(&less, on, None));
        assert!(!allows(&less, limit, Some(json!(10000))));
        // The one before it, as an earlier Spool kept it.
        let mut old = serde_json::to_value(Bounds::of(pool()).unwrap()).unwrap();
        for worker in old["workers"].as_object_mut().unwrap().values_mut() {
            worker
                .as_object_mut()
                .unwrap()
                .retain(|key, _| key != "disabled" && key != "context");
        }
        let old: Bounds = serde_json::from_value(old).unwrap();
        assert!(!old.permits(&Bounds::of(pool()).unwrap(), true));
    }

    #[test]
    fn opt_in_does_not_allow_commands_credentials_or_spending_to_change() {
        let before = Bounds::of(pool()).unwrap();
        for (path, value) in [
            ("/resources/model/command", json!(["different"])),
            ("/resources/paid/env", json!(["OTHER_KEY"])),
            ("/groups/paid/limit", json!(11)),
            ("/groups/paid/slots", json!(2)),
            ("/groups/paid/billing", json!("subscription")),
            ("/groups/paid/windows", json!([])),
            ("/resources/model/windows", json!(["grant"])),
            ("/windows/plan/limit", json!(10001)),
            ("/windows/plan/max_age_seconds", json!(301)),
            ("/windows/grant/estimate", json!(true)),
            ("/resources/off/disabled", json!(false)),
            ("/resources/local/context_bytes", json!(1025)),
            ("/resources/local/units", json!(2)),
            ("/collectors/sensor/command", json!(["read"])),
            ("/actions/local/writer", json!("paid")),
        ] {
            let mut next = pool();
            let (parent, key) = path.rsplit_once('/').unwrap();
            if path == "/collectors/sensor/command" {
                next["collectors"] = json!({"sensor":{}});
            }
            next.pointer_mut(parent).unwrap()[key] = value;
            let after = Bounds::of(next).unwrap();
            assert!(!before.permits(&after, true), "{path}");
            assert!(!before.permits(&after, false), "{path}");
        }
        let mut mixed = pool();
        mixed["resources"]["model"]["windows"] = json!(["grant"]);
        let before = Bounds::of(mixed.clone()).unwrap();
        mixed["groups"]["team"]["limit"] = json!(801);
        assert!(!before.permits(&Bounds::of(mixed).unwrap(), true));
    }
}

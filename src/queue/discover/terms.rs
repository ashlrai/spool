//! What a campaign was given when it began. Its budget is for the workers and limits of
//! that pool, so it goes on after an edit that leaves it these and allows no more.
use super::*;

/// The pool that a campaign began with. A campaign of 0.1.22 or older has none until it
/// starts again with that pool.
fn path(q: &Queue, id: &str) -> PathBuf {
    q.dir.join(FOLDER).join(format!("{id}.json"))
}
pub(super) const FOLDER: &str = "discovery-pools";

pub(super) fn keep(q: &Queue, id: &str, pool: &Pool) -> Result<()> {
    let path = path(q, id);
    fs::create_dir_all(path.parent().context("missing folder")?)?;
    save(&path, pool)
}

pub(super) fn first(q: &Queue, id: &str) -> Result<Option<Pool>> {
    let path = path(q, id);
    match path.symlink_metadata() {
        Ok(meta) => ensure!(
            meta.is_file(),
            "{} for campaign {id} is not a regular file; remove it",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    Ok(Some(read(&path)?))
}

/// The digest that a campaign goes by: that of its first pool, as long as it may go on.
pub(super) fn digest(first: Option<&Pool>, pool: &Pool) -> Result<String> {
    match first {
        Some(first) if other(first, pool)?.is_none() => hash(first),
        _ => hash(pool),
    }
}

/// Why a campaign cannot go on in this pool. Nothing if it can.
pub(in crate::queue) fn refuses(q: &Queue, id: &str, pool: &Pool) -> Result<Option<String>> {
    match first(q, id)? {
        Some(first) => other(&first, pool),
        None => Ok(Some("nobody knows which pool it began with".into())),
    }
}

/// Whether a find that waits may go to an agent of this pool.
pub(in crate::queue) fn goes_on(q: &Queue, e: &Entry, pool: &Pool) -> bool {
    let find = e.plan.is_none() && e.identity.team_sha256.is_none();
    let grant = || Grant::load(&q.path(&e.id).join("grant.json"), e).ok();
    find && e.grant_sha256.is_some()
        && grant().is_some_and(|g| matches!(refuses(q, &g.id, pool), Ok(None)))
}

/// What an edit took from a campaign, or would allow it beyond what it was given.
fn other(first: &Pool, now: &Pool) -> Result<Option<String>> {
    let same = |a: &dyn Fn(&Pool) -> Result<String>| Ok::<_, anyhow::Error>(a(first)? == a(now)?);
    // How a check runs, and who is asked where nobody says anything.
    if !same(&|p| hash(&(p.version, &p.default, &p.planner, &p.check_inside)))? {
        return Ok(Some("its settings are others now".into()));
    }
    for (id, window) in &first.windows {
        if now.windows.get(id).map(hash).transpose()? != Some(hash(window)?) {
            return Ok(Some(format!("{id} is another window now")));
        }
    }
    for (id, group) in &first.groups {
        let Some(new) = now.groups.get(id) else {
            return Ok(Some(format!("{id} is gone")));
        };
        if new.limit > group.limit {
            return Ok(Some(format!("the limit of {id} is higher now")));
        }
        // More places at once give it no more calls.
        let mut rest = new.clone();
        (rest.limit, rest.slots) = (group.limit, group.slots);
        if hash(&rest)? != hash(group)? {
            return Ok(Some(format!("{id} is another account now")));
        }
    }
    for (id, action) in &first.actions {
        if now.actions.get(id).map(hash).transpose()? != Some(hash(action)?) {
            return Ok(Some(format!("{id} is another action now")));
        }
    }
    for (id, worker) in first.resources.iter().filter(|(_, r)| !r.disabled) {
        let current = match now.resources.get(id) {
            // Turning a worker off only takes away a place to run.
            Some(new) if new.disabled => {
                let mut rest = new.clone();
                rest.disabled = false;
                Some(hash(&rest)?)
            }
            new => new.map(hash).transpose()?,
        };
        if current != Some(hash(worker)?) {
            return Ok(Some(format!("{id} is gone or another worker now")));
        }
    }
    // A plan or a model of your own takes no money for a call.
    let paid = |id: &str| !matches!(&*now.groups[id].billing, "subscription" | "local");
    let known = |id: &str| first.resources.get(id).is_some_and(|r| !r.disabled);
    // No job of the queue goes to a session in the cloud, unless an action names it.
    let away = |id: &str, r: &Resource| {
        let mut ways = now.actions.values();
        crate::hosted::is(r) && !ways.any(|a| a.writer == id || a.readers.iter().any(|r| r == id))
    };
    let mut new = now
        .resources
        .iter()
        .filter(|(id, r)| !r.disabled && !known(id) && !away(id, r));
    let new = new.find(|(_, r)| !first.groups.contains_key(&r.group) && paid(&r.group));
    Ok(new.map(|(id, _)| format!("{id} is new and paid by the call")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(group: &str) -> Value {
        json!({"group":group,"units":1,"context_bytes":8192,"command":["true"]})
    }

    fn campaign_pool() -> Value {
        let mut base = json!({"version":1,"default":"one",
            "groups":{"plan":{"slots":2,"limit":9,"billing":"subscription"},
                "key":{"slots":1,"limit":5,"billing":"api"}},
            "resources":{"one":worker("plan"),"two":worker("key"),"off":worker("plan")},
            "actions":{"one":{"writer":"one"},"two":{"writer":"two"}}});
        base["resources"]["off"]["disabled"] = json!(true);
        base
    }

    #[test]
    fn a_campaign_continues_after_one_worker_is_disabled() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let queue = Queue::new(dir.path());
        let id = "campaign";
        let original: Pool = serde_json::from_value(campaign_pool())?;
        keep(&queue, id, &original)?;

        let mut now = original.clone();
        now.resources.get_mut("two").unwrap().disabled = true;
        assert_eq!(refuses(&queue, id, &now)?, None);
        assert_eq!(digest(first(&queue, id)?.as_ref(), &now)?, hash(&original)?);

        let why = Some("two is gone or another worker now");
        now.resources.get_mut("two").unwrap().command = vec!["false".into()];
        assert_eq!(refuses(&queue, id, &now)?.as_deref(), why);
        now.resources.remove("two");
        assert_eq!(refuses(&queue, id, &now)?.as_deref(), why);
        Ok(())
    }

    #[test]
    fn a_campaign_goes_on_only_where_it_gets_no_more_than_it_was_given() {
        let base = campaign_pool();
        let pool = |value: &Value| serde_json::from_value::<Pool>(value.clone()).unwrap();
        let edit = |at: &str, value: Value| {
            let mut new = base.clone();
            let (folder, name) = at.rsplit_once('/').unwrap();
            let folder = new.pointer_mut(folder).unwrap().as_object_mut().unwrap();
            match value.is_null() {
                true => _ = folder.remove(name),
                false => _ = folder.insert(name.into(), value),
            }
            other(&pool(&base), &pool(&new)).unwrap()
        };
        let plan = |billing: &str| json!({"slots":1,"limit":9,"billing":billing});
        for (at, value) in [
            ("/version", json!(1)),
            ("/groups/plan/slots", json!(9)),
            ("/groups/plan/limit", json!(8)),
            ("/groups/new", plan("api")),
            ("/resources/three", worker("plan")),
            ("/resources/one/disabled", json!(true)),
            ("/resources/off/disabled", json!(false)),
            ("/resources/off", Value::Null),
            ("/actions/three", json!({"writer":"one"})),
        ] {
            assert_eq!(edit(at, value), None, "{at}");
        }
        for (at, value, why) in [
            (
                "/groups/plan/limit",
                json!(10),
                "the limit of plan is higher now",
            ),
            (
                "/groups/plan/billing",
                json!("credit"),
                "plan is another account now",
            ),
            (
                "/resources/one/command",
                json!(["false"]),
                "one is gone or another worker now",
            ),
            (
                "/resources/two",
                Value::Null,
                "two is gone or another worker now",
            ),
            ("/actions/two", Value::Null, "two is another action now"),
            ("/default", json!("two"), "its settings are others now"),
            (
                "/check_inside",
                json!(["env"]),
                "its settings are others now",
            ),
        ] {
            assert_eq!(edit(at, value).as_deref(), Some(why), "{at}");
        }
        // A new plan may take its jobs, and one that takes money for each call may not.
        for (billing, why) in [
            ("subscription", None),
            ("local", None),
            ("credit", Some("three is new and paid by the call")),
            ("api", Some("three is new and paid by the call")),
        ] {
            let mut new = base.clone();
            new["groups"]["new"] = plan(billing);
            new["resources"]["three"] = worker("new");
            let said = other(&pool(&base), &pool(&new)).unwrap();
            assert_eq!(said.as_deref(), why, "{billing}");
        }
        // The jobs of the queue never go to a session in the cloud by themselves.
        let mut new = base.clone();
        new["groups"]["new"] = plan("credit");
        new["resources"]["three"] = worker("new");
        new["resources"]["three"]["probe"] = json!(true);
        new["resources"]["three"]["target"] = json!({"kind":"hosted_session","provider":"grok"});
        assert_eq!(other(&pool(&base), &pool(&new)).unwrap(), None);
        new["actions"]["three"] = json!({"writer":"three"});
        let said = other(&pool(&base), &pool(&new)).unwrap();
        assert_eq!(said.as_deref(), Some("three is new and paid by the call"));
    }
}

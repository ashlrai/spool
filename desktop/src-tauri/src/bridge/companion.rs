//! What the small window on the desktop shows: a thread for each job at work and
//! for what lately came out. It lives on the same report as the menu bar.
use super::{Look, agents, job_name, left, number, of_pool, text, worker_name};
use crate::bridge::Bridge;
use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;

/// How long a result stays, in seconds.
pub const KEEP: u64 = 600;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Thread {
    pub id: String,
    pub name: String,
    pub agent: String,
    /// Whose logo the account has. The thread gets its color.
    pub mark: String,
    /// When it began or, once it is over, when it ended.
    pub at: u64,
    /// Nothing while an agent is at work.
    pub passed: Option<bool>,
}

/// The threads after this report. One report can be the only one that tells of
/// an end, so ends are kept.
pub(super) fn threads(look: &Look, report: &Value) -> Vec<Thread> {
    let (now, pool) = (number(&report["as_of"]), &report["pool_sha256"]);
    let fresh = |at: u64| at + KEEP > now;
    let mut all = look.threads.clone();
    all.retain(|t| look.pool == *pool && t.passed.is_some() && fresh(t.at));
    for job in report["queue"]["jobs"].as_array().into_iter().flatten() {
        let passed = match text(&job["status"]) {
            "running" => None,
            "verified" => Some(true),
            "failed" => Some(false),
            _ => continue,
        };
        // The whole job passes its check or fails it. A piece only shows that it changed something.
        if passed.is_some() && !job["piece"].is_null() {
            continue;
        }
        let (id, at) = (text(&job["id"]), number(&job["updated_at"]));
        // Whoever saw it at work sees its end, also after an edit of the pool.
        let known = look.threads.iter().any(|t| t.id == id);
        if !known && !of_pool(report, job) || passed.is_some() && !fresh(at) {
            continue;
        }
        let workers = agents(report, job);
        let has = |row: &&Value| {
            let own = row["workers"].as_array().into_iter().flatten();
            own.into_iter()
                .any(|w| workers.first() == w.as_str().as_ref())
        };
        let mut accounts = report["accounts"].as_array().into_iter().flatten();
        let mark = accounts.find(has).map_or("", |row| text(&row["mark"]));
        let names: Vec<_> = workers.iter().copied().map(worker_name).collect();
        all.retain(|t| t.id != id);
        all.push(Thread {
            id: id.into(),
            name: job_name(id),
            agent: names.join(", "),
            mark: mark.into(),
            at,
            passed,
        });
    }
    all.sort_by(|a, b| (a.passed.is_some(), a.at, &a.id).cmp(&(b.passed.is_some(), b.at, &b.id)));
    all
}

/// A minimum across individual windows, never a sum or a claim that a route can run.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    as_of: u64,
    running: u64,
    limits: usize,
    lowest: Option<u64>,
    until: u64,
}

pub(super) fn status(report: &Value, running: u64) -> Option<Status> {
    let as_of = report["as_of"].as_u64()?;
    let queue = &report["queue"];
    let counts = queue["counts"].as_object()?;
    if as_of == 0
        || queue.get("unreadable").is_some_and(|n| n != 0)
        || counts
            .get("running")
            .is_some_and(|n| !n.is_u64() || n != 0 && queue["consumer_active"] != true)
    {
        return None;
    }
    let windows = report["windows"].as_object()?;
    // A shorter window resetting does not replenish its longer sibling. As soon
    // as ANY reading lapses, wait for the next report before naming a minimum.
    let mut until = as_of.saturating_add(30);
    let lowest = windows.values().try_fold(10_000, |least, r| {
        if r.get("doubt").is_some_and(|v| v != false) || !r["credit"]["blocked_until"].is_null() {
            return None;
        }
        match text(&r["kind"]) {
            "observed" => {
                let seen = r["observed_at"].as_u64()?;
                if seen == 0 || seen > as_of || !r["valid_until"].is_u64() {
                    return None;
                }
            }
            "periodic" | "monthly" if r["reset_at"].is_u64() => {}
            "expires" if r["expires_at"].is_u64() => {}
            "rolling" => {}
            _ => return None,
        }
        for key in ["valid_until", "reset_at", "expires_at"] {
            if !r[key].is_null() {
                until = until.min(r[key].as_u64()?);
            }
        }
        let bps = left(r, as_of)?;
        (bps <= 10_000).then_some(least.min(bps))
    });
    Some(Status {
        as_of,
        running,
        limits: windows.len(),
        lowest: lowest.filter(|_| !windows.is_empty()),
        until,
    })
}

impl Bridge {
    /// What the companion shows now.
    pub fn scene(&self) -> Value {
        let unknown =
            || json!({"tip":"Spool: Status unknown","waits":false,"threads":[],"status":null});
        if !self.companion() {
            return unknown();
        }
        let look = self.looked();
        // A report still in flight may belong to the previous factory.
        let current = self.current().is_ok_and(|state| {
            state
                .pool
                .as_ref()
                .is_some_and(|ws| ws.access.trusted && ws.token == look.source)
        });
        if !current || !look.read {
            return unknown();
        }
        let mut scene = json!({"tip":look.view.tip,"waits":look.view.waits,"threads":look.threads});
        // One damaged job makes the numbers unsure, and nothing else of the report.
        if let Some(status) = &look.status {
            scene["status"] = json!(status);
        }
        scene
    }

    /// Whether the person wants the companion. Off until then, for every factory.
    pub fn companion(&self) -> bool {
        self.data.join("companion-on").exists()
    }
    pub fn switch_companion(&self, on: Option<bool>) -> Result<Value> {
        let file = self.data.join("companion-on");
        match on {
            Some(true) => {
                fs::create_dir_all(&self.data)?;
                fs::write(file, "")?;
            }
            Some(false) if file.exists() => fs::remove_file(file)?,
            _ => {}
        }
        self.wake();
        Ok(json!(self.companion()))
    }

    /// Where it stands: x, y, width and height.
    #[allow(dead_code)] // The desktop_test harness has no window.
    pub fn companion_place(&self) -> Option<[f64; 4]> {
        serde_json::from_slice(&fs::read(self.data.join("companion.json")).ok()?).ok()
    }
    #[allow(dead_code)]
    pub fn keep_companion_place(&self, place: [f64; 4]) {
        if self.companion_place() != Some(place) {
            let _ = fs::write(self.data.join("companion.json"), json!(place).to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_unknown_or_reset_window_makes_the_minimum_unknown() {
        let observed = |left: u64, end: u64| {
            json!({"kind":"observed","observed_at":99,
            "observed_remaining_bps":left,"reset_at":end,"valid_until":200})
        };
        let read = |day: Value, week: Value| {
            let report = json!({"as_of":100,"queue":{"counts":{}},
                "windows":{"day":day,"week":week}});
            serde_json::to_value(status(&report, 0)).unwrap()
        };
        let day = observed(7_000, 110);
        let week = observed(750, 500);
        assert_eq!(
            read(day.clone(), week.clone()),
            json!({"asOf":100,"running":0,"limits":2,"lowest":750,"until":110})
        );
        for (short, long) in [(0, 0), (0, 7_000), (7_000, 0)] {
            assert_eq!(read(observed(short, 110), observed(long, 500))["lowest"], 0);
        }
        for patch in [
            json!({"kind":"unrecognized"}),
            json!({"error":"stale"}),
            json!({"expired":true}),
            json!({"doubt":true}),
            json!({"observed_at":null}),
            json!({"observed_at":0}),
            json!({"observed_at":101}),
            json!({"reset_at":100}),
            json!({"expires_at":99}),
            json!({"valid_until":100}),
            json!({"valid_until":null}),
            json!({"observed_remaining_bps":10001}),
            json!({"observed_remaining_bps":null}),
            json!({"credit":{"blocked_until":105}}),
        ] {
            let mut bad = day.clone();
            bad.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert_eq!(read(bad, week.clone())["lowest"], Value::Null, "{patch}");
        }
        let counted =
            |used: u64| json!({"kind":"periodic","limit":u64::MAX,"used":used,"reset_at":125});
        assert_eq!(read(counted(u64::MAX / 2), day)["lowest"], 5000);
        assert_eq!(read(counted(u64::MAX), week)["lowest"], 0);
    }

    #[test]
    fn only_a_trusted_current_factory_can_supply_the_picture() -> Result<()> {
        use crate::{engine::Engine, session::Workspace};
        let dir = tempfile::tempdir()?;
        let file = |name| dir.path().join(name);
        let factory = |name| -> Result<_> {
            fs::write(file(name), "{}")?;
            let mut ws = Workspace::open(&file(name))?;
            ws.access.trusted = true;
            Ok(ws)
        };
        let (one, two) = (factory("one")?, factory("two")?);
        let app = Bridge::new(Engine(file("unused")), file("data"), file("one"));
        let mut report = json!({"as_of":100,"pool_sha256":"same","windows":{},
            "queue":{"counts":{},"away":[{"status":"running"}],
            "jobs":[{"status":"verified","id":"done","updated_at":99,"pool_sha256":"same"}]}});
        app.current()?.pool = Some(one.clone());
        app.tell(&Ok(report.clone()), false, &one);
        assert!(app.scene()["status"].is_null());
        app.switch_companion(Some(true))?;
        assert_eq!(
            app.scene()["status"],
            json!({"asOf":100,"running":1,"limits":0,"lowest":null,"until":130})
        );
        assert_eq!(app.scene()["threads"].as_array().unwrap().len(), 1);

        // Hide the picture on a failed read. Keep recent results for the same factory.
        app.tell(&Err(anyhow::anyhow!("unavailable")), true, &one);
        assert!(app.scene()["status"].is_null());
        report["queue"]["jobs"] = json!([]);
        app.tell(&Ok(report.clone()), false, &one);
        assert_eq!(app.scene()["threads"].as_array().unwrap().len(), 1);

        app.current()?.pool = Some(two.clone());
        app.tell(&Ok(report.clone()), false, &one); // Late answer from the first factory.
        assert!(app.scene()["status"].is_null());
        assert_eq!(app.scene()["threads"], json!([]));
        app.tell(&Ok(report.clone()), false, &two);
        assert_eq!(app.scene()["threads"], json!([]));
        app.current()?.pool.as_mut().unwrap().access.trusted = false;
        assert!(app.scene()["status"].is_null());
        app.current()?.pool = Some(two.clone());
        report["queue"]["counts"]["running"] = json!(1);
        app.tell(&Ok(report), false, &two);
        assert!(app.scene()["status"].is_null()); // There is no active local consumer.

        // One damaged job makes the numbers unsure. Who works and what waits is still known.
        let mut report = json!({"as_of":100,"pool_sha256":"same","windows":{},
            "inbox":{"entries":[{"id":"question-1","ask":"Which color?"}]},
            "queue":{"counts":{"running":1},"consumer_active":true,"unreadable":1,
            "jobs":[{"status":"running","id":"work","updated_at":99,"pool_sha256":"same"}]}});
        app.tell(&Ok(report.clone()), false, &two);
        let scene = app.scene();
        assert!(scene["status"].is_null());
        assert_eq!(
            (&scene["tip"], &scene["waits"], &scene["threads"][0]["id"]),
            (
                &json!("Spool: 1 running. Needs you"),
                &json!(true),
                &json!("work")
            )
        );
        // Without a report nothing is.
        app.tell(&Err(anyhow::anyhow!("unavailable")), false, &two);
        assert_eq!(app.scene()["threads"], json!([]));
        report["queue"]["unreadable"] = json!(0);
        app.tell(&Ok(report), false, &two);
        assert_eq!(app.scene()["status"]["running"], 1);
        Ok(())
    }

    #[test]
    fn a_job_at_work_is_a_thread_and_its_end_stays_for_a_while() {
        let report = |now: u64, pool: &str, jobs: Value| {
            json!({"as_of":now,"pool_sha256":pool,"queue":{"jobs":jobs},
                "accounts":[{"mark":"codex","workers":["codex"]},{"mark":"claude-code","workers":["claude","opus"]}]})
        };
        let job = |id: &str, status: &str, at: u64| json!({"id":id,"status":status,"updated_at":at,"writer":"opus","pool_sha256":"one"});
        let mut look = Look::default();
        let mut see = |report: Value| {
            look.threads = threads(&look, &report);
            look.pool = report["pool_sha256"].clone();
            look.threads
                .iter()
                .map(|t| (t.id.clone(), t.passed))
                .collect::<Vec<_>>()
        };
        let own = |id: &str, passed| (id.to_owned(), passed);
        let jobs = json!([
            job("a", "running", 900),
            job("b", "running", 950),
            job("c", "queued", 1)
        ]);
        assert_eq!(
            see(report(1_000, "one", jobs)),
            [own("a", None), own("b", None)]
        );
        // Only this report tells of the two ends.
        let jobs = json!([job("a", "verified", 1_001), job("b", "failed", 1_002)]);
        let ends = [own("a", Some(true)), own("b", Some(false))];
        assert_eq!(see(report(1_003, "one", jobs)), ends);
        assert_eq!(see(report(1_100, "one", json!([]))), ends);
        // One that is tried again is at work again.
        let again = json!([job("b", "running", 1_200)]);
        assert_eq!(
            see(report(1_200, "one", again)),
            [own("b", None), own("a", Some(true))]
        );
        assert!(see(report(1_001 + KEEP, "one", json!([]))).is_empty());
        see(report(2_000, "one", json!([job("a", "verified", 2_000)])));
        assert!(see(report(2_001, "two", json!([]))).is_empty());
        // A job goes on after an edit, and what was over before it stays away.
        let jobs = json!([job("a", "verified", 2_000), job("d", "running", 1_990)]);
        assert_eq!(see(report(2_002, "two", jobs)), [own("d", None)]);
        let jobs = json!([job("d", "verified", 2_010)]);
        assert_eq!(see(report(2_011, "two", jobs)), [own("d", Some(true))]);
        // A piece of a split job has a thread while an agent is at work on it, and no end.
        let piece = |id: &str, status: &str| {
            let mut job = job(id, status, 3_000);
            job["piece"] = json!({"of":"e"});
            job
        };
        let jobs = json!([piece("e-s1", "verified"), piece("e-s2", "running")]);
        assert_eq!(see(report(3_001, "one", jobs)), [own("e-s2", None)]);
        let (left, right) = (piece("e-s1", "verified"), piece("e-s2", "failed"));
        let jobs = json!([left, right, job("e", "failed", 3_002)]);
        assert_eq!(see(report(3_003, "one", jobs)), [own("e", Some(false))]);
        let thread = &threads(
            &Look::default(),
            &report(1, "one", json!([job("a", "running", 1)])),
        )[0];
        assert_eq!(
            (&*thread.agent, &*thread.mark),
            ("Claude Opus", "claude-code")
        );
    }
}

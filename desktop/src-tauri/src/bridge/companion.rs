//! What the small window on the desktop shows: a thread for each job at work and
//! for what lately came out. It lives on the same report as the menu bar.
use super::{Look, agents, job_name, number, text, worker_name};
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
        let (id, at) = (text(&job["id"]), number(&job["updated_at"]));
        if job["pool_sha256"] != *pool || passed.is_some() && !fresh(at) {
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

impl Bridge {
    /// What the companion shows now.
    pub fn scene(&self) -> Value {
        let look = self.looked();
        json!({"tip":look.view.tip,"waits":look.view.waits,"threads":look.threads})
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

//! Sessions on a maker's own computers. A worker that the program names in
//! `cloud` starts one for a job with a single text, and is asked how it goes or
//! told to stop it. What it did is looked for on GitHub, as from anybody else.
use super::{
    Round, issues, line,
    offer::{LISTED, Offer, TAKING},
    ship::Hub,
};
use crate::{
    Permissions, health,
    spec::Pool,
    store::{Ledger, change, now},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    iter::once,
    thread::{JoinHandle, spawn},
};

/// Some makers answer a start only once the session runs.
const ERRAND_MS: u64 = 300_000;
const LOOK: u64 = 300;
/// Then a session is stopped, and its place is free again in any case.
const SHIFT: u64 = 6 * 3600;
/// A worker that could start nothing is left alone for this long.
const REST: u64 = 3600;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub worker: String,
    at: u64,
    looked: u64,
    /// What its maker calls it. Without it nobody knows whether it began.
    id: Option<String>,
    url: Option<String>,
    /// The pull request it opened, if its maker says so.
    pub pull: Option<String>,
    /// It asked the operator something.
    waits: bool,
    pub over: bool,
}

/// What a worker was told to do for a job.
pub struct Errand {
    number: u64,
    action: &'static str,
    run: JoinHandle<Result<Answer>>,
}

#[derive(Default, Deserialize)]
struct Answer {
    version: u8,
    state: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    pull_request: Option<String>,
    #[serde(default)]
    why: Option<String>,
}

impl Session {
    pub fn status(&self) -> String {
        let (worker, url) = (&self.worker, self.url.as_deref().unwrap_or_default());
        if self.over {
            format!("Spool waits no longer for a session of {worker}. {url}")
        } else if self.id.is_none() {
            format!("{worker} was asked to start a session.")
        } else if self.waits {
            format!("A session of {worker} waits for your answer: {url}")
        } else {
            format!("A session of {worker} works on it: {url}")
        }
    }

    /// What there is to do about it.
    fn due(&self, done: bool) -> Option<&'static str> {
        let last = done || now() >= self.at + SHIFT;
        match self.over {
            true => None,
            false if last => Some("stop"),
            false => (now() >= self.looked + LOOK).then_some("look"),
        }
    }
}

/// One thing at a time: ask about a session, stop it, or start the next one.
pub fn step(p: &mut Round, watch: &mut issues::Watch, hub: &Hub, held: bool) -> Result<()> {
    if watch.offers.errand.is_some() {
        return Ok(());
    }
    let due = |offer: &Offer| offer.session.as_ref()?.due(offer.over.is_some());
    let mut jobs = p.progress.tracker.offers.jobs.iter();
    let next = match jobs.find_map(|(n, offer)| Some((*n, due(offer)?))) {
        None if held => None,
        None => start(p, watch)?.map(|number| (number, "start")),
        due => due,
    };
    if let Some((number, action)) = next {
        watch.offers.errand = Some(send(p, hub, number, action)?);
    }
    Ok(())
}

/// Give the next job that nobody has to a worker with a free place.
fn start(p: &mut Round, watch: &mut issues::Watch) -> Result<Option<u64>> {
    let (pool, state) = (p.pool, p.q.state);
    let offers = &p.progress.tracker.offers;
    let free = |offer: &Offer| {
        let known = p.program.area(&offer.area).is_some();
        known && offer.over.is_none() && offer.session.is_none() && !offer.taken()
    };
    let Some((&number, offer)) = offers.jobs.iter().find(|(_, offer)| free(offer)) else {
        return Ok(None);
    };
    let job = offer.job.clone();
    let rests = |id: &String| {
        offers
            .resting
            .get(id)
            .is_some_and(|(until, _)| now() < *until)
    };
    let mut ids = p.program.cloud.clone();
    ids.retain(|id| !rests(id));
    for id in ids {
        let units = u64::from(pool.resources[&id].units);
        let stage = |ledger: &mut Ledger| {
            let mut groups = ledger.stage_at(pool, std::slice::from_ref(&id), now())?;
            groups.pop().context("missing group")
        };
        if !p.affords(units) || stage(&mut Ledger::load(state)?).is_err() {
            continue;
        }
        // Somebody can have taken it since the issues were last read.
        if now() >= watch.at + LISTED {
            if watch.at > 0 {
                watch.next = None;
            }
            return Ok(None);
        }
        if let Err(error) = ready(pool, &id) {
            let why = (now() + REST, line(&error.to_string(), 300));
            p.progress.tracker.offers.resting.insert(id, why);
            continue;
        }
        let place = change(state, |ledger| {
            let place = (stage(ledger)?, now() + SHIFT);
            ledger.sessions.insert(job.clone(), place);
            Ok(())
        });
        if place.is_err() {
            continue;
        }
        p.progress.granted += units;
        let offer = p.progress.tracker.offers.jobs.get_mut(&number);
        offer.context("missing job")?.session = Some(Session {
            worker: id,
            at: now(),
            looked: now(),
            ..Session::default()
        });
        // Written down before anything begins, so a crash starts no second one.
        p.save()?;
        return Ok(Some(number));
    }
    Ok(None)
}

/// Whether a session can be started. That its name is in the program is the
/// operator's permission.
fn ready(pool: &Pool, id: &String) -> Result<()> {
    let billing = pool.groups[&pool.resources[id].group].billing.clone();
    let may = Permissions {
        all_in: false,
        allow: vec![billing],
        live: true,
    };
    health::authorize(pool, &may, id)?;
    health::require(&health::inspect(pool, &may, once(id)), &may, once(id))
}

fn send(p: &Round, hub: &Hub, number: u64, action: &'static str) -> Result<Errand> {
    let offer = &p.progress.tracker.offers.jobs[&number];
    let session = offer.session.as_ref().context("missing session")?;
    // It can have left the pool since, and then nobody can be asked.
    let worker = p.pool.resources.get(&session.worker).cloned();
    let mut input = json!({});
    if action == "start" {
        let area = p.program.area(&offer.area).context("missing area")?;
        let target = worker.as_ref().and_then(|w| w.target.as_ref());
        let maker = &target.context("missing target")?.provider;
        let commit = p.tree.text(&["rev-parse", &hub.there()])?;
        input = json!({
            "title":offer.title, "task":offer.told(area, number, maker, hub.target(), &commit),
            "remote":hub.text(&["git", "remote", "get-url", hub.remote()], &[])?, "commit":commit,
        });
    }
    input["job"] = json!(offer.job);
    input["id"] = json!(session.id);
    input["folder"] = json!(p.dir.join("cloud").join(&session.worker));
    let run = spawn(move || {
        let mut worker = worker.context("missing worker")?;
        worker.command.push(action.into());
        let input = serde_json::to_vec(&input)?;
        let out = transport::worker(&worker, Some((&input, ERRAND_MS)), None, None)?;
        ensure!(out.success, "no answer");
        let answer = transport::object::<Answer>(&out.stdout);
        answer.filter(|a| a.version == 1).context("odd answer")
    });
    Ok(Errand {
        number,
        action,
        run,
    })
}

/// Take in what a worker answered, waiting for it if asked to.
pub fn hear(p: &mut Round, errand: &mut Option<Errand>, wait: bool, hub: &Hub) -> Result<()> {
    let over = |errand: &mut Errand| wait || errand.run.is_finished();
    let Some(Errand {
        number,
        action,
        run,
    }) = errand.take_if(over)
    else {
        return Ok(());
    };
    // Without an answer nobody knows what it did.
    let said = run.join().ok().and_then(Result::ok).unwrap_or_default();
    let offers = &mut p.progress.tracker.offers;
    let Some(offer) = offers.jobs.get_mut(&number) else {
        return Ok(());
    };
    let session = offer.session.as_mut().context("missing session")?;
    let (job, worker) = (offer.job.clone(), session.worker.clone());
    session.looked = now();
    session.waits = said.state == "waiting";
    session.pull = said.pull_request.or(session.pull.take());
    session.over = action == "stop" || said.state == "ended";
    let mut left = session.over;
    let mut units = 0;
    if action == "start" && said.state == "started" {
        (session.id, session.url) = (said.id, said.url);
    } else if action == "start" {
        let why = said.why.as_deref();
        let why = why.unwrap_or("It did not say whether it started a session.");
        let why = (now() + REST, line(why, 300));
        offers.resting.insert(worker.clone(), why);
        if said.state == "refused" {
            // Nothing began, so it costs nothing and somebody else can have it.
            offer.session = None;
            left = true;
            units = p.pool.resources.get(&worker).map_or(0, |r| r.units.into());
        }
    }
    if left {
        p.progress.granted = p.progress.granted.saturating_sub(units);
        change(p.q.state, |ledger| {
            if let Some((group, _)) = ledger.sessions.remove(&job) {
                let spent = ledger.spent.entry(group).or_default();
                *spent = spent.saturating_sub(units);
            }
            Ok(())
        })?;
    }
    if action == "start" && said.state == "started" {
        let argv = ["gh", "issue", "comment", &number.to_string(), "--body"];
        hub.text(&[&argv[..], &[TAKING]].concat(), &[])?;
    }
    Ok(())
}

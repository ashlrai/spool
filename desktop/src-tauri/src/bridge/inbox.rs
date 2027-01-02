//! Answers to what waits for a person, and the notification about it. The engine
//! makes the list, says when to tell somebody and in what words, and runs the
//! command that an answer stands for.
use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

/// The engine takes each version of the pool file for something new, and lets a minute
/// pass before it says so.
const AGAIN: Duration = Duration::from_secs(30);

/// Stands for a version of the pool file that waits for a yes.
pub(super) fn version(ws: &Workspace) -> &str {
    &ws.token[..16]
}

/// How an answer goes that the engine has not finished, by its factory and entry.
pub(super) enum Goes {
    /// The page waits for it.
    Asked,
    /// It took too long for that.
    Late,
    /// It failed after that.
    Failed(String),
}
pub(super) type Answers = Arc<Mutex<BTreeMap<(PathBuf, String), Goes>>>;

impl Bridge {
    /// The same answer for each of these. What takes longer, such as a sign-in,
    /// goes on without this request, and the list says how.
    pub(super) fn answer(
        &self,
        mut ws: Workspace,
        ids: String,
        answer: Option<String>,
        text: Option<String>,
    ) -> Result<Value> {
        ws.trusted()?;
        ensure!(answer.is_some() != text.is_some(), "Choose one answer");
        let approved = ids.starts_with("policy-") && answer.as_deref() == Some("approve");
        let (engine, file) = (self.engine.clone(), ws.file.clone());
        let keys = ids
            .split(',')
            .map(|id| (file.clone(), id.trim().to_owned()));
        let keys: Vec<_> = keys.collect();
        let mut goes = self.answers.lock().unwrap();
        // An agent would hear the same words twice.
        ensure!(
            !keys
                .iter()
                .any(|key| matches!(goes.get(key), Some(Goes::Asked | Goes::Late))),
            "Your answer is still on its way"
        );
        goes.extend(keys.iter().map(|key| (key.clone(), Goes::Asked)));
        drop(goes);
        let (done, answered) = mpsc::channel();
        let (answers, own) = (self.answers.clone(), keys.clone());
        thread::spawn(move || {
            // "--" keeps a leading dash from looking like a flag.
            let mut args = vec!["inbox", "answer", "--", &ids];
            args.extend(answer.as_deref());
            let text = text.map(|text| json!({"text":text}));
            let said = engine.json(Some(&file), &args, text);
            let mut goes = answers.lock().unwrap();
            for key in own {
                let late = matches!(goes.remove(&key), Some(Goes::Late));
                if late && let Err(why) = &said {
                    goes.insert(key, Goes::Failed(why.to_string()));
                }
            }
            let _ = done.send(said);
        });
        let mut said = answered.recv_timeout(self.patience);
        if said.is_err() {
            let mut goes = self.answers.lock().unwrap();
            // It can have come at the last moment.
            said = answered.try_recv().or_else(|_| {
                goes.extend(keys.into_iter().map(|key| (key, Goes::Late)));
                Ok(Ok(json!({"version":1,"answered":[],"pending":true})))
            });
        }
        let said = said??;
        if approved {
            // What this person approved here again, the app may do again.
            let status = self
                .engine
                .json(Some(&ws.file), &["upkeep", "status"], None)?;
            ws.maintenance = status["policy_sha256"].as_str().map(str::to_owned);
            let _turn = self.known.turn.lock().unwrap();
            self.select(ws)?;
        }
        Ok(said)
    }

    /// The list says how an answer goes that took long. The engine knows nothing of one in
    /// words before its end, and with a full disk nothing of one that failed.
    pub(super) fn goes(&self, ws: &Workspace, report: &mut Value) {
        let mut goes = self.answers.lock().unwrap();
        let since = report["as_of"].clone();
        let entries = report["inbox"]["entries"].as_array_mut();
        let entries = entries.map(Vec::as_mut_slice).unwrap_or_default();
        goes.retain(|(file, id), how| {
            let entry = entries.iter_mut().find(|entry| entry["id"] == *id);
            let Some(entry) = entry.filter(|_| *file == ws.file) else {
                return *file != ws.file || !matches!(how, Goes::Failed(_));
            };
            match how {
                Goes::Late if entry["doing"].is_null() => {
                    entry["doing"] = json!({"says":"Your answer is on its way.","since":since});
                }
                Goes::Failed(why) if entry["failed"].is_null() => entry["failed"] = json!(why),
                _ => {}
            }
            true
        });
    }

    /// See or change what this person is told. `mac` says whether macOS shows it.
    pub(super) fn tell_me(
        &self,
        ws: &Workspace,
        about: Option<&str>,
        quiet: Option<&str>,
        app: Option<bool>,
    ) -> Result<Value> {
        let mut args = vec!["inbox".into(), "tell".into()];
        let app = app.map(|on| if on { "on" } else { "off" });
        for (name, value) in [("about", about), ("quiet", quiet), ("app", app)] {
            args.extend(value.map(|value| format!("--{name}={value}")));
        }
        if args.len() > 2 {
            ws.trusted()?;
        }
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        let mut told = self.engine.json(Some(&ws.file), &args, None)?;
        // Only their own click asks macOS, and never the start of the app.
        if app == Some("on") && notify::state() == "ask" {
            notify::ask();
        }
        if app == Some("off") {
            notify::clear();
        }
        told["mac"] = json!(notify::state());
        Ok(told)
    }

    /// What a person answered on the notification, and whether that worked. It can be what
    /// opened the app, and then no factory is open yet.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn told(&self, ids: String, answer: String) -> bool {
        if !matches!(self.present(), Ok(Some(_))) {
            let _ = self.handle("", Request::Bootstrap {});
        }
        let (answer, text) = (Some(answer), None);
        let request = Request::Answer { ids, answer, text };
        self.selected()
            .ok()
            .flatten()
            .is_some_and(|ws| self.handle(&ws.token, request).is_ok())
    }

    /// Show what came, and take away what is settled.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn notify(&self, ws: &Workspace) {
        self.notified(ws, notify::state() == "allowed");
    }

    /// `allowed` says whether macOS shows it.
    pub(super) fn notified(&self, ws: &Workspace, allowed: bool) {
        // Only the app knows that a new version of the pool file waits.
        let pool = self.waits(ws).then(|| version(ws));
        let (news, over) = {
            // While the window is hidden and the item in the menu bar is off, nobody
            // else reads what waits.
            let mut look = if allowed {
                self.looked()
            } else {
                self.look.lock().unwrap()
            };
            let Some(waits) = look.waits.clone() else {
                return;
            };
            // Spool restarts by itself. One from before then stands for what waits now.
            let first = look.shown.is_none();
            let shown = look.shown.get_or_insert_with(|| waits.clone());
            let settled = !shown.iter().any(|id| waits.contains(id));
            let over = settled && (first || !shown.is_empty());
            if over {
                shown.clear();
            }
            let again = pool.is_some() && look.pool_told.is_none_or(|at| at.elapsed() >= AGAIN);
            if again && allowed {
                look.pool_told = Some(Instant::now());
            }
            (look.news || again, over)
        };
        if over {
            notify::clear();
        }
        // The engine says it once, so ask only while somebody could see it.
        if !news || !allowed {
            return;
        }
        let mut args = vec!["inbox", "tell", "--next"];
        args.extend(pool.into_iter().flat_map(|pool| ["--pool-waits", pool]));
        let next = self.engine.json(Some(&ws.file), &args, None);
        if let Some(notice) = next.ok().map(|next| next["notice"].clone())
            && let Some(ids) = notice["ids"].as_str()
        {
            let shown = ids.split(',').map(str::to_owned).collect();
            let mut look = self.look.lock().unwrap();
            // Another factory may be open by now.
            let open = |state: &Current| state.pool.as_ref().map(|open| open.file == ws.file);
            if self.current().is_ok_and(|state| open(&state) == Some(true)) {
                notify::show(&notice);
                look.shown = Some(shown);
            }
        }
    }
}

//! Answers to what waits for a person, and the notification about it. The engine
//! makes the list, says when to tell somebody and in what words, and runs the
//! command that an answer stands for.
use super::*;
use std::sync::mpsc;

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
        let (done, answered) = mpsc::channel();
        thread::spawn(move || {
            // "--" keeps a leading dash from looking like a flag.
            let mut args = vec!["inbox", "answer", "--", &ids];
            args.extend(answer.as_deref());
            let text = text.map(|text| json!({"text":text}));
            let _ = done.send(engine.json(Some(&file), &args, text));
        });
        let answered = answered.recv_timeout(Duration::from_secs(20));
        let said = answered.unwrap_or_else(|_| Ok(json!({"version":1,"answered":[]})))?;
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

    /// Show what came, and take away what is settled.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn notify(&self, ws: &Workspace) {
        let allowed = notify::state() == "allowed";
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
            (look.news, over)
        };
        if over {
            notify::clear();
        }
        // The engine says it once, so ask only while somebody could see it.
        if !news || !allowed {
            return;
        }
        let args = ["inbox", "tell", "--next"];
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

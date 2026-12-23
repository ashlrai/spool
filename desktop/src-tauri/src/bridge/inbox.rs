//! Answers to what waits for a person. The engine makes the list and runs the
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
        let policy = ids.starts_with("policy-");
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
        if policy {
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
}

//! Spool ends, its update takes its place, and it opens again where it stood.
//! `restart.json` says where that was. The page takes it away once it stands
//! there again. While the file is there, the engine does not take the new
//! version for one that works.
use super::{Bridge, inbox::Goes};
use crate::{engine::read_limited, session::keep};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{fs, io::ErrorKind, path::PathBuf, sync::atomic::Ordering};

const NOTE: &str = "restart.json";

impl Bridge {
    pub fn note(&self) -> PathBuf {
        self.data.join(NOTE)
    }

    /// Where the app stood when it ended for a restart.
    #[allow(dead_code)] // The desktop_test harness never opens again.
    pub fn stood(&self) -> Option<Value> {
        let read = || Ok::<_, anyhow::Error>(serde_json::from_slice(&read_limited(&self.note())?)?);
        self.note().exists().then(|| read().unwrap_or_default())
    }

    /// Write down where it stands, unless something here is half done. The page
    /// asks before whether agents work. A shift that began here can still be
    /// there, but only in its pause, and it goes on without the app.
    pub fn leave(&self, stands: &Value) -> Result<()> {
        let turns = [
            &self.leader,
            &self.refresh,
            &self.browser_reader,
            &self.usage_access,
            &self.maintenance,
            &self.compute,
        ];
        let answers = self.answers.lock().unwrap();
        let mut answers = answers.values();
        ensure!(
            turns.iter().all(|turn| turn.try_lock().is_ok())
                && answers.all(|goes| matches!(goes, Goes::Failed(_))),
            "Spool restarts once it has done what it is doing"
        );
        keep(&self.data, NOTE, stands)?;
        if read_limited(&self.note()).ok() != Some(serde_json::to_vec(stands)?) {
            self.resumed()?;
            anyhow::bail!("Spool could not write down where it stands");
        }
        self.leaving.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn resumed(&self) -> Result<Value> {
        match fs::remove_file(self.note()) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(Value::Null),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, session::Workspace};
    use serde_json::json;
    use std::path::Path;

    fn ask(app: &Bridge, token: &str, request: Value) -> Result<Value> {
        app.handle(token, serde_json::from_value(request)?)
    }

    fn bridge(root: &Path) -> Bridge {
        let engine = Engine(root.join("engine"));
        Bridge::new(engine, root.join("app"), root.join("pool.json"))
    }

    #[test]
    fn it_ends_only_with_nothing_half_done_and_the_next_one_knows_its_place() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = bridge(root.path());
        // The reader takes such a number for a slightly smaller one.
        let page = json!({"kept":{"page":"queue","leader.text":"Half a question"},"scroll":93.33333333333333});
        let restart = || ask(&app, "", json!({"op":"restart","page":page,"seen":true}));
        for turn in [&app.leader, &app.refresh, &app.maintenance, &app.compute] {
            let _works = turn.lock();
            assert!(restart().unwrap_err().to_string().contains("once it has"));
        }
        assert!(app.stood().is_none() && !app.leaving.load(Ordering::Relaxed));
        // A shift that makes its pause goes on without the app.
        let _shift = app.worker.lock();
        restart()?;
        assert!(app.leaving.load(Ordering::Relaxed));
        // It holds what somebody has written and not sent.
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(app.note())?.permissions())
                & 0o777,
            0o600
        );

        let next = bridge(root.path());
        assert_eq!(next.stood().unwrap()["page"]["kept"], page["kept"]);
        ask(&next, "", json!({"op":"resumed"}))?;
        assert!(next.stood().is_none());
        ask(&next, "", json!({"op":"resumed"}))?;
        // One that nobody can read still says that this is a restart.
        fs::write(next.note(), "{")?;
        assert_eq!(next.stood(), Some(Value::Null));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn spool_itself_needs_no_factory_and_comes_first_in_a_check() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let app = bridge(root.path());
        let calls = root.path().join("calls");
        // As the engine does it: a look that failed ends with 2, and says why.
        let script = format!(
            "#!/bin/sh\necho \"$SPOOL_FROM_APP $*\" >> '{}'\ncase \"$*\" in\n*'self update'*) echo '{{\"status\":\"error\",\"reason\":\"Another update is at work\"}}'; exit 2;;\n\
             *) echo '{{\"spool\":{{\"on\":false}}}}';;\nesac\n",
            calls.display()
        );
        fs::write(&app.engine.0, script)?;
        fs::set_permissions(&app.engine.0, fs::Permissions::from_mode(0o700))?;
        let off = ask(&app, "", json!({"op":"updateItself","on":false}))?;
        assert_eq!(off, json!({"on":false}));
        let why = "Another update is at work.";
        let now = ask(&app, "", json!({"op":"updateItself"}))?;
        assert_eq!(now["answer"], why);

        let pool = root.path().join("pool.json");
        fs::write(&pool, "{}")?;
        let mut ws = Workspace::open(&pool)?;
        ws.access.trusted = true;
        app.select(ws.clone())?;
        let checked = ask(&app, &ws.token, json!({"op":"upkeep","refresh":true}))?;
        assert_eq!(checked["spool"], json!({"on":false,"answer":why}));
        let pool = format!("1 --pool {}", ws.file.display());
        let expected = format!(
            "1 upkeep self off\n1 upkeep status\n1 upkeep self update\n1 upkeep status\n{pool} upkeep self update --unasked\n{pool} upkeep check\n{pool} upkeep status"
        );
        let called = fs::read_to_string(calls)?;
        let called: Vec<_> = called.lines().filter(|l| l.contains(" upkeep ")).collect();
        assert_eq!(called.join("\n"), expected);
        Ok(())
    }
}

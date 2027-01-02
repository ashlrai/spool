use super::*;
use std::collections::BTreeSet;
use tempfile::{TempDir, tempdir};

fn fixture() -> Result<(TempDir, Pool, Options)> {
    let temp = tempdir()?;
    let pool: Pool = serde_json::from_value(json!({
        "version":1, "default":"solo", "groups":{}, "actions":{},
        "resources":{"reader":{
            "command":["python3","-I","-S",PATH,"ollama"],"units":1,
            "group":"local","host":"example","context_bytes":128
        }}
    }))?;
    fs::write(temp.path().join("pool.json"), serde_json::to_vec(&pool)?)?;
    let options = Options {
        host: "example".into(),
        check: true,
        install: false,
        expect: None,
        expect_pool: Some(hash(&pool)?),
        ..Default::default()
    };
    Ok((temp, pool, options))
}

/// One that is not the current one, which a release puts on the list too.
fn old(n: usize) -> &'static str {
    let current = digest(WORKER);
    PREVIOUS.iter().filter(|w| **w != current).nth(n).unwrap()
}

fn receipt(status: &str, installed: Option<&str>, backup: Option<&str>) -> Receipt {
    Receipt {
        version: 1,
        status: status.into(),
        installed_sha256: installed.map(String::from),
        backup_sha256: backup.map(String::from),
        why: None,
        at: None,
    }
}

fn review(pool: &Pool, opts: &mut Options) -> Result<()> {
    let mut report = Report::plan(pool, opts)?;
    report.inspect(Ok(receipt("different", Some(old(0)), None)))?;
    assert_eq!(report.status, "update");
    opts.expect = report.review_sha256;
    opts.check = false;
    opts.install = true;
    Ok(())
}

#[test]
fn only_the_current_payload_and_exact_previous_backup_can_confirm_an_upgrade() -> Result<()> {
    let (tmp, pool, mut opts) = fixture()?;
    review(&pool, &mut opts)?;
    let file = tmp.path().join("pool.json");
    let state = tmp.path().join(".spool");
    let current = digest(WORKER);
    for failure in ["bad backup", "bad readback", "lost", "none"] {
        let mut requests = Vec::new();
        let result = process(&pool, &file, &state, &opts, |_, writing| {
            requests.push(writing);
            match (requests.len(), failure) {
                (1, _) => Ok(receipt("different", Some(old(0)), None)),
                (2, "bad backup") => Ok(receipt("upgraded", Some(&current), Some(old(1)))),
                (2, "lost") => anyhow::bail!("connection interrupted"),
                (2, _) => Ok(receipt("upgraded", Some(&current), Some(old(0)))),
                (3, "bad readback") => Ok(receipt("missing", None, None)),
                (3, _) => Ok(receipt("current", Some(&current), None)),
                _ => panic!("unexpected retry"),
            }
        })?;
        assert_eq!(requests.iter().filter(|r| **r).count(), 1);
        assert!(result["review_sha256"].is_null());
        if failure == "none" {
            assert_eq!(requests, [false, true, false]);
            assert_eq!(result["status"], "upgraded");
            assert_eq!(result["backup_sha256"], old(0));
        } else {
            assert_eq!(result["status"], "unconfirmed");
            assert!(result["installed_sha256"].is_null() && result["backup_sha256"].is_null());
        }
    }
    Ok(())
}

#[test]
fn changed_pool_upkeep_and_stale_reviews_cannot_release_a_payload() -> Result<()> {
    let (tmp, pool, mut opts) = fixture()?;
    review(&pool, &mut opts)?;
    let file = tmp.path().join("pool.json");
    let state = tmp.path().join(".spool");
    let attempt = |there: &str| {
        process(&pool, &file, &state, &opts, |_, writing| {
            assert!(!writing, "a stale review released a worker");
            Ok(receipt("different", Some(there), None))
        })
    };
    assert_eq!(attempt(old(1))?["status"], "changed");
    assert!(!state.exists());
    fs::create_dir(&state)?;
    let busy = crate::upkeep::using_tools(&state)?;
    assert!(attempt(old(0)).is_err());
    drop(busy);
    let mut changed = pool.clone();
    changed.resources.get_mut("reader").unwrap().disabled = true;
    fs::write(&file, serde_json::to_vec(&changed)?)?;
    assert_eq!(attempt(old(0))?["status"], "changed");
    Ok(())
}

#[test]
fn malformed_inspection_has_no_review_digest_or_private_output() -> Result<()> {
    let (_tmp, pool, opts) = fixture()?;
    for row in [
        receipt("different", Some("private"), None),
        receipt("missing", Some(old(0)), None),
        receipt("current", Some(old(0)), None),
        receipt("missing", None, Some(old(0))),
        receipt("installed", None, None),
    ] {
        let mut report = Report::plan(&pool, &opts)?;
        report.inspect(Ok(row))?;
        assert_eq!(report.status, "unavailable");
        assert!(report.review_sha256.is_none() && report.installed_sha256.is_none());
    }
    Ok(())
}

#[test]
fn any_agent_behind_the_standard_adapter_is_a_route() {
    let route = |words: &str| {
        let command = format!("python3 -I {PATH} {words}");
        standard(&command.split(' ').map(String::from).collect::<Vec<_>>())
    };
    assert!(route("acp --project /code -- opencode acp"));
    assert!(route("command --project /code -- cursor-agent -p"));
    assert!(!route("unheard-of --project /code -- opencode acp"));
}

/// What a queue has to send, after each kind of change to it.
#[test]
fn the_parts_of_a_checkpoint_follow_every_change() -> Result<()> {
    let temp = tempdir()?;
    let state = temp.path();
    let write = |name: &str, text: &str| -> Result<()> {
        let path = state.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        // As Spool writes: beside it, and then into its place.
        let new = tempfile::NamedTempFile::new_in(state)?;
        fs::write(new.path(), text)?;
        new.persist(path)?;
        Ok(())
    };
    let old = |name: &str| {
        let hour = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let mut folder = fs::File::options();
        folder.read(true);
        // Windows opens a folder only with FILE_FLAG_BACKUP_SEMANTICS, and then needs write
        // access to set its time.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(folder.write(true), 0x0200_0000);
        folder
            .open(state.join(name))
            .and_then(|folder| folder.set_modified(hour))
    };
    for id in ["one", "two"] {
        write(&format!("queue/jobs/{id}/mission.json"), "{}")?;
        write(
            &format!("queue/jobs/{id}/receipt.json"),
            r#"{"status":"queued"}"#,
        )?;
        old(&format!("queue/jobs/{id}"))?;
    }
    let mut parts = checkpoint::Parts::default();
    // Each time as if all before was sent.
    let mut read = || -> Result<(BTreeSet<String>, bool)> {
        parts.texts.clear();
        parts.read(state)?;
        let named =
            |(name, hash): (&String, &String)| parts.texts.contains_key(hash).then(|| name.clone());
        let new = parts.hashes.iter().filter_map(named).collect();
        // Read by somebody who remembers nothing, it is the same.
        let mut fresh = checkpoint::Parts::default();
        fresh.read(state)?;
        let texts = fresh.hashes.iter();
        let texts = texts.map(|(name, hash)| (name.clone(), fresh.texts[hash].clone()));
        let mut joined: Value = serde_json::from_slice(&checkpoint::joined(&texts.collect())?)?;
        let mut whole = checkpoint::export(state)?;
        (joined["made_at"], whole["made_at"]) = (Value::Null, Value::Null);
        assert_eq!(joined, whole);
        fresh.hashes.remove(checkpoint::HEAD);
        let mut hashes = parts.hashes.clone();
        hashes.remove(checkpoint::HEAD);
        assert_eq!(hashes, fresh.hashes);
        Ok((new, parts.head == fresh.head))
    };
    let set = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(read()?, (set(&["head", "jobs/one", "jobs/two"]), true));
    assert_eq!(read()?, (set(&["head"]), true), "nothing is read twice");

    write(
        "queue/jobs/one/receipt.json",
        r#"{"status":"running","run":"q-one"}"#,
    )?;
    write("runs/q-one/record.json", r#"{"at":1}"#)?;
    assert_eq!(read()?, (set(&["head", "jobs/one", "runs/q-one"]), true));
    old("queue/jobs/one")?;
    old("runs/q-one")?;
    read()?;
    assert_eq!(read()?, (set(&["head"]), true));
    write("runs/q-one/record.json", r#"{"at":2}"#)?;
    assert_eq!(read()?, (set(&["head", "jobs/one", "runs/q-one"]), true));

    fs::remove_dir_all(state.join("queue/jobs/two"))?;
    write("queue/plans/plan.json", r#"{"step":1}"#)?;
    let (new, _) = read()?;
    assert!(
        new.contains("plans/plan") && !new.contains("jobs/two"),
        "{new:?}"
    );
    Ok(())
}

/// A laptop that sleeps takes its own agents along, and none on another computer.
#[test]
fn a_call_that_a_laptop_had_elsewhere_keeps_its_time_while_it_is_away() -> Result<()> {
    let temp = tempdir()?;
    let (state, pool) = (temp.path().join(".spool"), temp.path().join("pool.json"));
    let worker = |host: Option<&str>| json!({"command":["true"],"units":1,"group":"local","host":host,"context_bytes":128});
    let all = json!({"version":1,"default":"solo","groups":{},"actions":{},
        "resources":{"here":worker(None),"there":worker(Some("example"))}});
    fs::write(&pool, all.to_string())?;
    let until = crate::store::now() + 3000;
    let (mut jobs, mut runs, mut pending) = (vec![], vec![], json!({}));
    for id in ["here", "there"] {
        let run = format!("q-{id}");
        let record = json!({"id":run,"input_sha256":"","pool_sha256":"","policy_sha256":"",
            "action":"one","status":"running","units":1,"replies":{},
            "events":[{"event":"dispatch","at":1,"detail":{"workers":[id]}}]});
        pending[&run] = json!({"groups":["local"],"step":1,"role":"writer","total_units":1,
            "until":until});
        let receipt = json!({"run":run}).to_string();
        jobs.push(json!({"id":id,"files":{"mission.json":"{}","receipt.json":receipt}}));
        runs.push(json!({"id":run,"files":{"record.json":record.to_string()}}));
    }
    let left = json!({"version":1,"paused":false,"capacity":{"spent":{},"pending":pending},
        "jobs":jobs,"active":[],"plans":[],"registered":[],"runs":runs});
    checkpoint::take(&state, &pool, left.to_string().as_bytes(), Some(60), true)?;
    let ledger: Value = crate::spec::read(&state.join("capacity.json"))?;
    let end = |run: &str| ledger["pending"][run]["until"].as_u64();
    assert!(end("q-here").is_some_and(|end| end < until - 2000));
    assert_eq!(end("q-there"), Some(until));
    Ok(())
}

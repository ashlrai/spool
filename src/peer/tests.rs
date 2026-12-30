use super::*;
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

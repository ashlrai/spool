//! Only a fresh, matching check can lead to a native installation prompt.
//! The CLI owns pool membership, SSH, the fixed path and atomic replacement.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Gate(Mutex<BTreeMap<String, Report>>);

impl Gate {
    fn lock(&self) -> Result<MutexGuard<'_, BTreeMap<String, Report>>> {
        self.0
            .try_lock()
            .map_err(|_| anyhow::anyhow!("Finish the active peer setup first"))
    }

    pub(super) fn clear(&self) -> Result<()> {
        self.lock()?.clear();
        Ok(())
    }
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    pool_sha256: String,
    host: String,
    worker_sha256: String,
    workers: Vec<String>,
    status: String,
    installed_sha256: Option<String>,
    review_sha256: Option<String>,
    backup_sha256: Option<String>,
}

impl Report {
    fn parse(raw: Value, pool: &str, host: &str) -> Option<Self> {
        // Require explicit nulls for absent fingerprints, including after a failure.
        if raw.as_object()?.len() != 9 {
            return None;
        }
        let row: Self = serde_json::from_value(raw).ok()?;
        let mut ids = BTreeSet::new();
        (row.version == 1
            && row.pool_sha256 == pool
            && row.host == host
            && digest(&row.worker_sha256)
            && row.installed_sha256.as_deref().is_none_or(digest)
            && row.review_sha256.as_deref().is_none_or(digest)
            && row.backup_sha256.as_deref().is_none_or(digest)
            && row.workers.is_empty() == (row.status == "custom")
            && row
                .workers
                .iter()
                .all(|id| identifier(id).is_ok() && ids.insert(id)))
        .then_some(row)
    }

    fn checked(&self) -> bool {
        let installed = self.installed_sha256.as_ref();
        self.backup_sha256.is_none()
            && self.review_sha256.is_some() == matches!(self.status.as_str(), "missing" | "update")
            && match self.status.as_str() {
                "custom" | "missing" | "unsafe" | "unavailable" => installed.is_none(),
                "current" => installed == Some(&self.worker_sha256),
                // The worker can be the one of today, and only its fence older.
                "update" => installed.is_some(),
                "unmanaged" => installed.is_some_and(|old| old != &self.worker_sha256),
                _ => false,
            }
    }

    fn same_target(&self, other: &Self) -> bool {
        // parse() already binds both reports to the same host and pool.
        other.worker_sha256 == self.worker_sha256 && other.workers == self.workers
    }

    fn accepts(&self, receipt: &Self) -> bool {
        self.same_target(receipt)
            && receipt.review_sha256.is_none()
            && match receipt.status.as_str() {
                "installed" | "upgraded" => {
                    (receipt.status == "installed") == (self.status == "missing")
                        && receipt.installed_sha256.as_ref() == Some(&self.worker_sha256)
                        && receipt.backup_sha256 == self.installed_sha256
                }
                "changed" | "unsafe" | "busy" | "unconfirmed" => {
                    receipt.installed_sha256.is_none() && receipt.backup_sha256.is_none()
                }
                _ => false,
            }
    }

    fn stopped(mut self, reason: &str) -> Value {
        self.status = reason.into();
        self.installed_sha256 = None;
        self.backup_sha256 = None;
        self.review_sha256 = None;
        json!(self)
    }
}

fn prompt(detail: &str) -> bool {
    dialog::confirm(
        "Install the Spool worker on this peer?",
        detail,
        "Install worker",
    )
}

pub(super) fn setup(
    gate: &Gate,
    pool: &str,
    host: &str,
    expect: Option<&str>,
    call: impl FnMut(&[&str]) -> Result<Value>,
) -> Result<Value> {
    setup_with(gate, pool, host, expect, call, prompt)
}

fn setup_with(
    gate: &Gate,
    pool: &str,
    host: &str,
    expect: Option<&str>,
    mut call: impl FnMut(&[&str]) -> Result<Value>,
    ask: impl FnOnce(&str) -> bool,
) -> Result<Value> {
    ensure!(
        digest(pool) && expect.is_none_or(digest),
        "Invalid peer review"
    );
    ensure!(
        alias(host) && !host.eq_ignore_ascii_case("local"),
        "Choose a configured peer SSH alias"
    );
    // Keep separate reviews for different peers, but never race a check and
    // an install. Every attempt consumes its review, even cancellation or loss.
    let mut reviews = gate.lock()?;
    let previous = reviews.remove(host);
    let mut check = || {
        let raw = call(&["peer", "--host", host, "--expect-pool", pool, "--check"]).ok()?;
        Report::parse(raw, pool, host).filter(Report::checked)
    };
    let Some(expected) = expect else {
        let row =
            check().context("Could not verify this peer. Check the selected pool and host.")?;
        let output = json!(row);
        if row.review_sha256.is_some() {
            reviews.insert(host.into(), row);
        }
        return Ok(output);
    };
    let prior = previous
        .filter(|r| r.pool_sha256 == pool && r.review_sha256.as_deref() == Some(expected))
        .context("Check this peer again before installing")?;
    let Some(fresh) = check() else {
        return Ok(prior.stopped("unavailable"));
    };
    if fresh != prior {
        let status = if prior.same_target(&fresh)
            && matches!(fresh.status.as_str(), "unsafe" | "unavailable")
        {
            &fresh.status
        } else {
            "changed"
        };
        return Ok(prior.stopped(status));
    }
    let detail = format!(
        "SSH host: {host}\nDestination: $HOME/spool-home/worker.py, with fence.py beside it\n\nCurrent SHA-256: {}\n\nNew SHA-256: {}",
        prior.installed_sha256.as_deref().unwrap_or("file missing"),
        prior.worker_sha256
    );
    if !ask(&detail) {
        return Ok(prior.stopped("cancelled"));
    }
    // The bridge revalidates the workspace after the dialog. The CLI checks
    // the reviewed fingerprint again on the peer before replacing anything.
    let receipt = call(&[
        "peer",
        "--host",
        host,
        "--expect-pool",
        pool,
        "--install",
        "--expect",
        expected,
    ])
    .ok()
    .and_then(|raw| Report::parse(raw, pool, host))
    .filter(|r| prior.accepts(r));
    Ok(match receipt {
        Some(row) => json!(row),
        None => prior.stopped("unconfirmed"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const HOST: &str = "builder-2.lan";

    fn pool() -> String {
        "a".repeat(64)
    }
    fn review() -> String {
        "b".repeat(64)
    }
    fn old() -> String {
        "c".repeat(64)
    }
    fn new() -> String {
        "d".repeat(64)
    }

    fn sample(status: &str) -> Value {
        let mut row = json!({
            "version":1, "pool_sha256":pool(), "host":HOST, "worker_sha256":new(),
            "workers":["claude","codex"], "status":status, "installed_sha256":null,
            "review_sha256":null, "backup_sha256":null
        });
        match status {
            "custom" => row["workers"] = json!([]),
            "missing" => row["review_sha256"] = json!(review()),
            "update" => {
                row["installed_sha256"] = json!(old());
                row["review_sha256"] = json!(review());
            }
            "unmanaged" => row["installed_sha256"] = json!(old()),
            "current" | "installed" => row["installed_sha256"] = json!(new()),
            "upgraded" => {
                row["installed_sha256"] = json!(new());
                row["backup_sha256"] = json!(old());
            }
            _ => (),
        }
        row
    }

    fn inspect(gate: &Gate, status: &str) -> Result<()> {
        let result = setup_with(
            gate,
            &pool(),
            HOST,
            None,
            |args| {
                assert_eq!(
                    args,
                    ["peer", "--host", HOST, "--expect-pool", &pool(), "--check"]
                );
                Ok(sample(status))
            },
            |_| unreachable!(),
        )?;
        assert_eq!(result, sample(status));
        Ok(())
    }

    fn denied(gate: &Gate, pin: &str, host: &str, expected: &str) {
        assert!(
            setup_with(
                gate,
                pin,
                host,
                Some(expected),
                |_| unreachable!(),
                |_| unreachable!()
            )
            .is_err()
        );
    }

    #[test]
    fn only_an_exact_review_allows_one_confirmed_install() -> Result<()> {
        let gate = Gate::default();
        denied(&gate, &pool(), HOST, &review());
        for (prior, result) in [("missing", "installed"), ("update", "upgraded")] {
            inspect(&gate, prior)?;
            let prompted = std::cell::Cell::new(false);
            let mut calls = 0;
            let receipt = setup_with(
                &gate,
                &pool(),
                HOST,
                Some(&review()),
                |args| {
                    calls += 1;
                    if calls == 1 {
                        assert_eq!(
                            args,
                            ["peer", "--host", HOST, "--expect-pool", &pool(), "--check"]
                        );
                        return Ok(sample(prior));
                    }
                    assert!(prompted.get());
                    assert_eq!(
                        args,
                        [
                            "peer",
                            "--host",
                            HOST,
                            "--expect-pool",
                            &pool(),
                            "--install",
                            "--expect",
                            &review()
                        ]
                    );
                    Ok(sample(result))
                },
                |details| {
                    assert!(
                        details.contains(HOST) && details.contains("$HOME/spool-home/worker.py")
                    );
                    assert!(details.contains(&new()));
                    assert_eq!(details.contains(&old()), prior == "update");
                    assert_eq!(details.contains("file missing"), prior == "missing");
                    // Re-entering while the dialog is open cannot start another check or install.
                    denied(&gate, &pool(), HOST, &review());
                    prompted.set(true);
                    true
                },
            )?;
            assert_eq!(calls, 2);
            assert_eq!(receipt, sample(result));
            denied(&gate, &pool(), HOST, &review());
        }
        Ok(())
    }

    #[test]
    fn a_missing_fence_is_an_update_too() -> Result<()> {
        let gate = Gate::default();
        let with = |status: &str, key: &str| {
            let mut row = sample(status);
            row[key] = json!(new());
            row
        };
        let checked = |_: &[&str]| Ok(with("update", "installed_sha256"));
        setup_with(&gate, &pool(), HOST, None, checked, |_| unreachable!())?;
        let call = |args: &[&str]| match args.last() {
            Some(&"--check") => checked(args),
            _ => Ok(with("upgraded", "backup_sha256")),
        };
        let done = setup_with(&gate, &pool(), HOST, Some(&review()), call, |_| true)?;
        assert_eq!(done["status"], "upgraded");
        Ok(())
    }

    #[test]
    fn rejected_or_superseded_reviews_never_start_an_install() -> Result<()> {
        let gate = Gate::default();
        for status in ["custom", "current", "unsafe", "unmanaged", "unavailable"] {
            inspect(&gate, "missing")?;
            inspect(&gate, status)?;
            denied(&gate, &pool(), HOST, &review());
        }
        inspect(&gate, "missing")?;
        denied(&gate, &pool(), "other", &review());
        denied(&gate, &old(), HOST, &review());
        inspect(&gate, "missing")?;
        denied(&gate, &pool(), HOST, &old());
        inspect(&gate, "update")?;
        gate.clear()?;
        denied(&gate, &pool(), HOST, &review());
        inspect(&gate, "update")?;
        let cancelled = setup_with(
            &gate,
            &pool(),
            HOST,
            Some(&review()),
            |args| {
                assert_eq!(args.last(), Some(&"--check"));
                Ok(sample("update"))
            },
            |_| false,
        )?;
        assert_eq!(cancelled, sample("cancelled"));
        denied(&gate, &pool(), HOST, &review());
        Ok(())
    }

    #[test]
    fn any_change_in_the_rechecked_report_suppresses_the_dialog() -> Result<()> {
        let gate = Gate::default();
        for (key, changed, status) in [
            ("workers", json!(["claude"]), "changed"),
            ("installed_sha256", json!(pool()), "changed"),
            ("worker_sha256", json!(pool()), "changed"),
            ("review_sha256", json!(pool()), "changed"),
            ("host", json!("other"), "unavailable"),
            ("pool_sha256", json!(old()), "unavailable"),
        ] {
            inspect(&gate, "update")?;
            let result = setup_with(
                &gate,
                &pool(),
                HOST,
                Some(&review()),
                |args| {
                    assert_eq!(args.last(), Some(&"--check"));
                    let mut row = sample("update");
                    row[key] = changed.clone();
                    Ok(row)
                },
                |_| unreachable!(),
            )?;
            assert_eq!(result, sample(status));
            denied(&gate, &pool(), HOST, &review());
        }
        Ok(())
    }

    #[test]
    fn failed_rechecks_and_held_installs_keep_no_actionable_review() -> Result<()> {
        let gate = Gate::default();
        for (recheck, outcome, expected) in [
            ("unsafe", None, "unsafe"),
            ("unavailable", None, "unavailable"),
            ("current", None, "changed"),
            ("custom", None, "changed"),
            ("update", Some("unsafe"), "unsafe"),
            ("update", Some("changed"), "changed"),
            ("update", Some("busy"), "busy"),
            ("update", Some("unconfirmed"), "unconfirmed"),
        ] {
            inspect(&gate, "update")?;
            let result = setup_with(
                &gate,
                &pool(),
                HOST,
                Some(&review()),
                |args| {
                    if args.last() == Some(&"--check") {
                        Ok(sample(recheck))
                    } else {
                        Ok(sample(outcome.expect("unexpected install")))
                    }
                },
                |_| {
                    assert!(outcome.is_some());
                    true
                },
            )?;
            assert_eq!(result, sample(expected));
            denied(&gate, &pool(), HOST, &review());
        }
        Ok(())
    }

    #[test]
    fn lost_or_mismatched_receipts_are_never_retried() -> Result<()> {
        let gate = Gate::default();
        for (key, value) in [
            ("lost", Value::Null),
            ("host", json!("another")),
            ("pool_sha256", json!(old())),
            ("workers", json!(["claude"])),
            ("worker_sha256", json!(old())),
            ("installed_sha256", json!(old())),
            ("backup_sha256", json!(new())),
            ("status", json!("installed")),
            ("review_sha256", json!(review())),
            ("details", json!("private")),
        ] {
            inspect(&gate, "update")?;
            let mut writes = 0;
            let result = setup_with(
                &gate,
                &pool(),
                HOST,
                Some(&review()),
                |args| {
                    if args.last() == Some(&"--check") {
                        return Ok(sample("update"));
                    }
                    writes += 1;
                    if key == "lost" {
                        bail!("private remote error");
                    }
                    let mut row = sample("upgraded");
                    row[key] = value.clone();
                    Ok(row)
                },
                |_| true,
            )?;
            assert_eq!(writes, 1);
            assert_eq!(result, sample("unconfirmed"));
            denied(&gate, &pool(), HOST, &review());
        }
        Ok(())
    }

    #[test]
    fn invalid_arguments_and_unexpected_check_payloads_fail_closed() {
        let gate = Gate::default();
        for host in [
            "",
            "local",
            "LoCaL",
            "-a",
            "a b",
            "a@b",
            "a/b",
            "a\nb",
            &"a".repeat(256),
        ] {
            assert!(
                setup_with(
                    &gate,
                    &pool(),
                    host,
                    None,
                    |_| unreachable!(),
                    |_| unreachable!()
                )
                .is_err()
            );
        }
        for bad in ["", "abc", &"A".repeat(64), &"g".repeat(64)] {
            denied(&gate, bad, HOST, &review());
            denied(&gate, &pool(), HOST, bad);
        }
        for (key, value) in [
            ("version", json!(2)),
            ("host", json!("other")),
            ("pool_sha256", json!(old())),
            ("worker_sha256", json!("abc")),
            ("workers", json!([])),
            ("workers", json!(["a", "a"])),
            ("workers", json!(["a/b"])),
            ("status", json!("planned")),
            ("review_sha256", Value::Null),
            ("installed_sha256", json!(new())),
            ("backup_sha256", json!(old())),
            ("details", json!("private")),
        ] {
            let err = setup_with(
                &gate,
                &pool(),
                HOST,
                None,
                |_| {
                    let mut row = sample("missing");
                    row[key] = value.clone();
                    Ok(row)
                },
                |_| unreachable!(),
            )
            .unwrap_err();
            assert!(!err.to_string().contains("private"));
            denied(&gate, &pool(), HOST, &review());
        }
    }

    #[test]
    fn native_request_needs_a_current_trusted_all_in_session() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("pool.json");
        fs::write(&path, b"{}")?;
        let mut ws = Workspace::open(&path)?;
        let app = Bridge::new(
            Engine(root.path().join("absent")),
            root.path().join("app"),
            path.clone(),
        );
        let request = json!({"op":"peerSetup","poolSha256":pool(),"host":HOST});
        for (key, value) in [
            ("expect", Value::Null),
            ("path", json!("file")),
            ("approved", json!(true)),
        ] {
            let mut invalid = request.clone();
            invalid[key] = value;
            assert!(serde_json::from_value::<Request>(invalid).is_err());
        }
        for (trusted, expected) in [(false, "Settings"), (true, "all-in")] {
            ws.access.trusted = trusted;
            app.current()?.pool = Some(ws.clone());
            for install in [false, true] {
                let mut input = request.clone();
                if install {
                    input["expect"] = json!(review());
                }
                let err = app
                    .handle(&ws.token, serde_json::from_value(input)?)
                    .unwrap_err();
                assert!(err.to_string().contains(expected));
            }
        }
        ws.access.all_in = true;
        app.current()?.pool = Some(ws.clone());
        inspect(&app.peer, "update")?;
        let mut install = request.clone();
        install["expect"] = json!(review());
        let denied = |token| {
            app.handle(token, serde_json::from_value(install.clone()).unwrap())
                .unwrap_err()
        };
        assert!(denied("previous").to_string().contains("pool changed"));
        // Simulate an external pool edit completing during the SSH check.
        let stopped = setup_with(
            &app.peer,
            &pool(),
            HOST,
            Some(&review()),
            |args| {
                assert_eq!(args.last(), Some(&"--check"));
                fs::write(&path, b"{ }")?;
                ws.validate(&ws.token)?;
                Ok(sample("update"))
            },
            |_| unreachable!(),
        )?;
        assert_eq!(stopped, sample("unavailable"));
        assert!(denied(&ws.token).to_string().contains("pool changed"));
        Ok(())
    }
}

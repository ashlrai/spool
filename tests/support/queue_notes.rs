#[test]
fn a_note_repeated_after_another_note_is_not_written_twice() {
    let q = Queue::new();
    q.add("memo", &["a"], 0);
    q.note("memo", "PRIVATE_NOTE first", 0);
    q.note("memo", "PRIVATE_NOTE second", 0);
    let again = q.note("memo", "PRIVATE_NOTE first", 0);
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["notes"].as_array().unwrap().len(), 2);
}

#[test]
#[cfg(unix)]
fn the_notes_of_a_finished_job_are_read_once() {
    let q = Queue::new();
    q.add("memo", &["a"], 0);
    q.note("memo", "PRIVATE_NOTE", 0);
    q.json(&["work"]);
    q.status("memo", "verified", 1);
    let path = q.root().join(".spool/queue/jobs/memo/notes.json");
    let (out, count) = count_reads(&path, &mut q.command(&["notes", "memo"]));
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["open"], false);
    assert_eq!(report["notes"][0]["state"], "sent");
    assert_eq!(count, 1);
}

#[test]
#[cfg(unix)]
fn the_list_does_not_read_the_notes_of_jobs_it_leaves_out() {
    let q = Queue::new();
    q.add("memo", &["a"], 0);
    q.note("memo", "PRIVATE_NOTE", 0);
    q.json(&["work"]);
    q.status("memo", "verified", 1);
    assert_eq!(q.json(&["status"])["jobs"][0]["notes"], 1);
    let jobs = q.root().join(".spool/queue/jobs");
    let mut row: Value =
        serde_json::from_slice(&fs::read(jobs.join("memo/receipt.json")).unwrap()).unwrap();
    row["updated_at"] = json!(row["updated_at"].as_u64().unwrap() + 60);
    for n in 0..20 {
        let id = format!("newer-{n:02}");
        row["id"] = json!(id);
        row["run"] = json!(format!("q-{id}"));
        fs::create_dir(jobs.join(&id)).unwrap();
        fs::write(jobs.join(&id).join("receipt.json"), row.to_string()).unwrap();
    }
    let all = q.all();
    let memo = all.as_array().unwrap().iter().find(|j| j["id"] == "memo");
    assert_eq!(memo.unwrap()["notes"], 1);
    let path = jobs.join("memo/notes.json");
    let (out, count) = count_reads(&path, &mut q.command(&["status"]));
    assert!(out.status.success(), "{out:?}");
    let list: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(list["older"], 1);
    assert_eq!(list["jobs"].as_array().unwrap().len(), 20);
    assert_eq!(count, 0);
}

#[test]
fn a_note_sent_during_a_call_reaches_the_next_agent_and_never_becomes_evidence() {
    // The same job without a note is the control: it does count as evidence.
    let plain = Queue::new();
    plain.add_retry();
    plain.json(&["work", "--learn"]);
    let row = plain.json(&["status", "checkpoint-retry"]);
    assert_eq!(row["evidence_recorded"], true);
    assert_eq!(row["notes"], Value::Null);

    let q = Queue::new();
    q.add_retry();
    fs::write(q.root().join("gate-worker"), "").unwrap();
    thread::scope(|scope| {
        let work = scope.spawn(|| q.json(&["work", "--learn"]));
        q.wait("checkpoint-retry.started");
        // The queue names the agent on the open call, not just the last writer.
        let row = q.json(&["status", "checkpoint-retry"]);
        assert_eq!(row["writer"], Value::Null);
        assert_eq!(row["calling"]["workers"], json!(["a"]));
        assert_eq!(row["calling"]["role"], "writer");
        assert_eq!(row["calling"]["step"], 1);
        let sent = q.note("checkpoint-retry", "PRIVATE_NOTE keep\nthe cache", 0);
        assert_eq!(sent["duplicate"], false);
        assert_eq!(sent["notes"][0]["state"], "waiting");
        // A double click must not send the same text twice.
        let again = q.note("checkpoint-retry", " PRIVATE_NOTE keep\nthe cache\n", 0);
        assert_eq!(again["duplicate"], true);
        assert_eq!(again["notes"].as_array().unwrap().len(), 1);
        fs::write(q.root().join("release"), "").unwrap();
        work.join().unwrap();
    });
    q.status("checkpoint-retry", "verified", 2);
    let row = q.json(&["status", "checkpoint-retry"]);
    assert_eq!(row["evidence_recorded"], false);
    assert_eq!(row["notes"], 1);
    assert_eq!(row["calling"], Value::Null);

    let goals = q.goals();
    assert_eq!(goals.len(), 2);
    assert_eq!(goals[0].2, "PRIVATE_GOAL:checkpoint-retry");
    assert!(goals[1].2.starts_with("PRIVATE_GOAL:checkpoint-retry\n\n"));
    assert!(goals[1].2.ends_with("\n- PRIVATE_NOTE keep\n  the cache"));

    let events = q.events("checkpoint-retry");
    assert!(!json!(events).to_string().contains("PRIVATE_"));
    let sent: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "dispatch")
        .map(|e| e["detail"]["notes"].clone())
        .collect();
    assert_eq!(sent, [Value::Null, json!([1])]);
    let report = q.notes("checkpoint-retry");
    assert_eq!(report["open"], false);
    assert_eq!(report["notes"][0]["state"], "sent");
    let to = &report["notes"][0]["recipients"];
    assert_eq!(to.as_array().unwrap().len(), 1);
    assert_eq!(to[0]["worker"], "a");
    assert_eq!(to[0]["step"], 2);
    assert_eq!(to[0]["replied"], true);
    // The first answer can be lost. A repeat still says what became of it.
    let again = q.note("checkpoint-retry", "PRIVATE_NOTE keep\nthe cache", 0);
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["open"], false);
    assert_eq!(again["notes"], report["notes"]);
    let refused = q.note("checkpoint-retry", "PRIVATE_NOTE late", 2);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("no agent would read")
    );
}

#[test]
fn a_note_is_refused_when_the_run_ended_before_its_receipt() {
    let q = Queue::new();
    q.add("done", &["a"], 0);
    q.json(&["work"]);
    q.status("done", "verified", 1);
    let path = q.root().join(".spool/queue/jobs/done/receipt.json");
    let mut receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    receipt["status"] = json!("running");
    receipt["units"] = json!(0);
    receipt["candidate_sha256"] = Value::Null;
    fs::write(&path, receipt.to_string()).unwrap();
    q.restore_active_marker("done");
    let refused = q.note("done", "PRIVATE_NOTE", 2);
    let said = refused["error"].as_str().unwrap();
    assert!(said.contains("no agent would read"), "{said}");
    let report = q.notes("done");
    assert_eq!(report["open"], false);
    assert_eq!(report["notes"], json!([]));
    // The next shift records the result without another call.
    q.json(&["work"]);
    q.status("done", "verified", 1);
    assert_eq!(q.calls(), "done a\n");
}

#[test]
fn a_note_that_misses_the_last_call_is_reported_unread() {
    let q = Queue::new();
    q.add("solo", &["a"], 0);
    fs::write(q.root().join("gate-worker"), "").unwrap();
    thread::scope(|scope| {
        let work = scope.spawn(|| q.json(&["work", "--learn"]));
        q.wait("solo.started");
        q.note("solo", "PRIVATE_NOTE", 0);
        fs::write(q.root().join("release"), "").unwrap();
        work.join().unwrap();
    });
    q.status("solo", "verified", 1);
    assert_eq!(q.notes("solo")["notes"][0]["state"], "unread");
    let again = q.note("solo", "PRIVATE_NOTE", 0);
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["notes"][0]["state"], "unread");
    assert_eq!(again["notes"].as_array().unwrap().len(), 1);
    // No agent saw it, so the result still describes the route alone.
    assert_eq!(q.json(&["status", "solo"])["evidence_recorded"], true);
    q.invoke(&["patch", "solo"], 0);
}

#[test]
fn a_waiting_job_carries_its_notes_to_every_agent_across_a_pause() {
    let q = Queue::new();
    let path = q.root().join("fleet.json");
    let mut pool: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    pool["actions"] = json!({"team":{"readers":["a"],"writer":"b"}});
    pool["default"] = json!("team");
    fs::write(path, pool.to_string()).unwrap();
    q.add("checkpoint-team", &["a", "b"], 0);
    q.note("checkpoint-team", "PRIVATE_NOTE first", 0);
    let paused = q.stop_at(&["work"], "checkpoint-team.started", true);
    assert_eq!(paused["reason"], "checkpoint_requested");
    q.note("checkpoint-team", "PRIVATE_NOTE second", 0);
    q.json(&["work"]);
    q.status("checkpoint-team", "verified", 2);
    let goals = q.goals();
    assert_eq!((goals[0].0.as_str(), goals[0].1.as_str()), ("a", "reader"));
    assert!(goals[0].2.ends_with("\n- PRIVATE_NOTE first"));
    assert_eq!((goals[1].0.as_str(), goals[1].1.as_str()), ("b", "writer"));
    assert!(
        goals[1]
            .2
            .ends_with("\n- PRIVATE_NOTE first\n- PRIVATE_NOTE second")
    );
    let notes = q.notes("checkpoint-team");
    let names = |n: usize| -> Vec<_> {
        let to = notes["notes"][n]["recipients"].as_array().unwrap();
        to.iter().map(|r| r["worker"].clone()).collect()
    };
    assert_eq!(names(0), ["a", "b"]);
    assert_eq!(names(1), ["b"]);
}

#[test]
fn an_agent_that_stopped_for_quota_is_not_listed_as_a_recipient() {
    let q = Queue::new();
    q.add("quota-switch", &["s", "b"], 0);
    q.note("quota-switch", "PRIVATE_NOTE", 0);
    q.json(&["work", "--all-in", "--live"]);
    q.status("quota-switch", "verified", 2);
    assert_eq!(q.calls(), "quota-switch s\nquota-switch b\n");
    assert!(q.goals().iter().all(|g| g.2.contains("PRIVATE_NOTE")));
    let to = q.notes("quota-switch")["notes"][0]["recipients"].clone();
    assert_eq!(to.as_array().unwrap().len(), 1);
    assert_eq!(to[0]["worker"], "b");
}

#[test]
fn notes_that_do_not_fit_are_left_out_without_costing_the_job_its_agent() {
    let q = Queue::new();
    q.add("full", &["a"], 0);
    for n in 1..=8 {
        q.note("full", &format!("PRIVATE_NOTE {n} {}", "x".repeat(1900)), 0);
    }
    let refused = q.note("full", "PRIVATE_NOTE nine", 2);
    assert!(refused["error"].as_str().unwrap().contains("already has 8"));
    q.json(&["work"]);
    q.status("full", "verified", 1);
    let report = q.notes("full");
    let states: Vec<_> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["state"].as_str().unwrap())
        .collect();
    // The newest notes win when the agent's context cannot hold them all.
    assert_eq!(states[..4], ["too_large"; 4]);
    assert_eq!(states[4..], ["sent"; 4]);
    let goal = &q.goals()[0].2;
    assert!(!goal.contains("PRIVATE_NOTE 4") && goal.contains("PRIVATE_NOTE 5"));
}

#[test]
fn notes_are_refused_when_no_agent_could_use_them() {
    let q = Queue::new();
    q.add("bad", &["a"], 0);
    for (text, reason) in [
        ("  \n", "needs some text"),
        ("PRIVATE_\u{1b}[2J", "control characters"),
    ] {
        let refused = q.note("bad", text, 2);
        assert!(refused["error"].as_str().unwrap().contains(reason));
    }
    q.note("bad", &format!("PRIVATE_{}", "x".repeat(2000)), 2);
    q.note("missing", "PRIVATE_NOTE", 2);
    q.json(&["work"]);
    q.status("bad", "failed", 1);
    q.note("bad", "PRIVATE_NOTE", 2);
    assert_eq!(q.notes("bad")["notes"], json!([]));

    q.add("cancelled", &["a"], 0);
    q.json(&["cancel", "cancelled"]);
    q.note("cancelled", "PRIVATE_NOTE", 2);

    // The hosted runner accepts one exact request and stops on any other.
    q.define("community", &["a"]);
    let path = q.root().join("community/m.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["family"] = json!("community-pace");
    fs::write(path, m.to_string()).unwrap();
    q.invoke(&["add", "community/m.json", "--id", "community"], 0);
    assert_eq!(q.notes("community")["open"], false);
    let refused = q.note("community", "PRIVATE_NOTE", 2);
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("fixed public request")
    );
}

/// The agents of its parts have had that note already, before one of them asked.
#[test]
fn a_split_job_that_is_put_first_answers_no_question_of_its_parts() {
    let q = oversized_queue(393_216);
    let asks = r#"if req["writable"] == ["b"] and "Take the short one." not in req["goal"]:
    print(json.dumps(dict(brief="Ask the operator: Which name?", edits={})))
    sys.exit(0)
edits = {}"#;
    let worker = SPLIT_WORKER.replace("edits = {}", asks);
    fs::write(q.root().join("split-worker.py"), worker).unwrap();
    add_job_within(&q, "wide", [220_000, 220_000], BOTH_OK, (12, 2));
    q.note("wide", "Keep the names.", 0);
    q.json(&["work"]);
    let part = || {
        let part = q.json(&["status", "wide-s2"]);
        (part["status"].clone(), part["reason"].clone())
    };
    let calls = || q.calls().matches("Make both files ok.").count();
    let waits = (json!("held"), json!("asked"));
    assert_eq!((part(), calls()), (waits.clone(), 2));

    q.invoke(&["first", "wide"], 0);
    q.invoke(&["first", "wide", "--back"], 0);
    assert_eq!(part(), waits);
    let heard = q.notes("wide-s2");
    assert_eq!(heard["notes"].as_array().unwrap().len(), 1, "{heard}");
    q.json(&["work"]);
    assert_eq!(calls(), 2, "nobody is paid to ask the same again");

    // Whoever says it once more now, or something else, has answered.
    assert_eq!(q.note("wide", "Keep the names.", 0)["duplicate"], true);
    assert_eq!(part().0, "queued");
    q.json(&["work"]);
    assert_eq!((part(), calls()), (waits, 3));
    q.note("wide", "Take the short one.", 0);
    q.json(&["work"]);
    assert_eq!(calls(), 4);
    assert_eq!(q.json(&["status", "wide"])["status"], "verified");
}

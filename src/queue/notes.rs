//! Notes from the operator to one job, sent while it waits, runs or pauses.
//!
//! The mission, checks, files and limits stay frozen. A note is extra text for
//! the agents, never a permission. Every call starts without memory of the last
//! one, so each later call carries every note. That also makes a handoff or a
//! resumed job repeat them without any delivery state to lose in a crash. The
//! run's own dispatch events are the only record of what was sent.
use super::*;
use std::io::Read;

pub(crate) const MAX_BYTES: usize = 2000;
pub(crate) const MAX_NOTES: usize = 8;
/// So begins the note after an Undo of an answer.
pub(crate) const TAKEN_BACK: &str = "The answer no longer holds.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Note {
    pub id: u8,
    pub at: u64,
    pub text: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Book {
    version: u8,
    notes: Vec<Note>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    text: String,
}

pub(crate) fn stdin() -> Result<String> {
    // JSON can spend six bytes on one escaped character.
    Ok(input::<Input>(MAX_BYTES * 6 + 64)?.text)
}

pub(super) fn input<T: serde::de::DeserializeOwned>(limit: usize) -> Result<T> {
    let mut raw = vec![];
    std::io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= limit, "the text can have {MAX_BYTES} bytes");
    crate::transport::object(&raw).context("expected JSON text on stdin")
}

pub(super) fn clean(text: &str) -> Result<String> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    ensure!(!text.is_empty(), "this needs some text");
    ensure!(
        text.len() <= MAX_BYTES,
        "the text can have {MAX_BYTES} bytes, this one has {}",
        text.len()
    );
    ensure!(
        !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "the text cannot contain control characters"
    );
    Ok(text.into())
}

/// Who a note went to, read from the run. A refusal or quota stop confirmed by
/// the worker's launcher means that agent did no work, so it doesn't count.
fn recipients(rec: &Record, id: u8) -> Vec<Value> {
    let has = |detail: &Value, key: &str| {
        detail[key]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|n| n == id))
    };
    let mut out = Vec::new();
    for (at, event) in rec.events.iter().enumerate() {
        let detail = &event["detail"];
        if event["event"] != "dispatch" || !has(detail, "notes") {
            continue;
        }
        for worker in detail["workers"].as_array().into_iter().flatten() {
            // One step can dispatch to several writers. Only this call's
            // outcome counts, so stop at the next dispatch.
            let end = rec.events[at + 1..]
                .iter()
                .take_while(|e| e["event"] != "dispatch")
                .find(|e| {
                    e["detail"]["worker"] == *worker
                        && matches!(
                            e["event"].as_str(),
                            Some(
                                "reply"
                                    | "unknown"
                                    | "quota_paused"
                                    | "dispatch_declined"
                                    | "edit_rejected"
                                    | "proposal_rejected"
                                    | "asked"
                                    | "worker_stopped"
                            )
                        )
                });
            let outcome = end.and_then(|e| e["event"].as_str());
            if matches!(outcome, Some("quota_paused" | "dispatch_declined"))
                || end.is_some_and(crate::sign_ins::refused)
            {
                continue;
            }
            out.push(json!({
                "worker":worker, "step":detail["step"], "role":detail["role"], "at":event["at"],
                "replied":matches!(outcome, Some("reply" | "asked" | "edit_rejected" | "proposal_rejected")),
            }));
        }
    }
    out
}

/// Whether a later call can still carry a note. A shift can die between the end
/// of a run and its receipt, and the next one only records the result.
fn reachable(entry: &Entry, record: Option<&Record>) -> bool {
    entry.open() && (entry.status != Status::Running || record.is_none_or(|rec| rec.open()))
}

/// Whether an agent of this job will still read a note.
pub(crate) fn heard(state: &Path, id: &str) -> bool {
    let queue = Queue::new(state);
    let reads = |entry: Entry| reachable(&entry, queue.record(&entry).as_ref());
    queue.get(id).is_ok_and(reads)
}

/// The answers that this job got after this moment, without those that were taken back.
pub(crate) fn said(state: &Path, id: &str, after: u64) -> Vec<Note> {
    let queue = Queue::new(state);
    let mut notes = queue.notes(id).unwrap_or_default();
    let back = |note: &Note| note.text.starts_with(TAKEN_BACK);
    notes.drain(..notes.iter().rposition(back).map_or(0, |at| at + 1));
    // Within the same second, one that an agent has read came before.
    let read = |note: &Note| {
        let rec = queue.get(id).ok().and_then(|entry| queue.record(&entry));
        rec.is_some_and(|rec| !recipients(&rec, note.id).is_empty())
    };
    notes.retain(|note| {
        note.text.starts_with(crate::inbox::ASKED)
            && (note.at > after || note.at == after && !read(note))
    });
    notes
}

fn omitted(rec: &Record, id: u8) -> bool {
    rec.events.iter().any(|e| {
        e["event"] == "dispatch"
            && e["detail"]["notes_omitted"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|n| n == id))
    })
}

impl Queue<'_> {
    fn note_path(&self, id: &str) -> PathBuf {
        self.path(id).join("notes.json")
    }

    /// Notes in the order they were written. The engine reads this right before
    /// it builds a request, so a note written during a call reaches the next.
    pub(crate) fn notes(&self, id: &str) -> Result<Vec<Note>> {
        validate_id(id)?;
        let path = self.note_path(id);
        if !path.try_exists()? {
            return Ok(vec![]);
        }
        let book: Book = read(&path)?;
        ensure!(
            book.version == 1
                && book.notes.len() <= MAX_NOTES
                && book.notes.iter().enumerate().all(|(i, note)| {
                    usize::from(note.id) == i + 1
                        && clean(&note.text).is_ok_and(|text| text == note.text)
                }),
            "the saved notes in {} are damaged",
            path.display()
        );
        Ok(book.notes)
    }

    pub(super) fn add_note(&self, id: &str, text: &str) -> Result<Value> {
        let text = clean(&crate::words::heard(text, self.state))?;
        // Claims and completions hold this lock too, so a job cannot finish
        // between the status check and the write.
        let lock = self.edit()?;
        let duplicate = self.put_note(id, text.clone())?;
        split::pass_on(self, id, Some(&text))?;
        drop(lock);
        let mut report = self.note_report(id)?;
        report["duplicate"] = json!(duplicate);
        Ok(report)
    }

    /// Whether it was there already. Somebody has to hold the edit lock.
    pub(super) fn put_note(&self, id: &str, text: String) -> Result<bool> {
        let mut entry = self.get(id)?;
        let mut notes = self.notes(id)?;
        // A repeated click or retried command must not send the text twice. Its
        // first answer can be lost, so confirm it even after the job finished.
        // Only an answer that was taken back since then is a new one.
        let back = |text: &str| text.starts_with(TAKEN_BACK);
        let since = match back(&text) {
            true => notes.len().saturating_sub(1),
            false => notes.iter().rposition(|note| back(&note.text)).unwrap_or(0),
        };
        let record = self.record(&entry);
        let asks = entry.status == Status::Held && entry.reason.as_deref() == Some("asked");
        // An agent that waits for an answer had the notes that it read before it asked.
        let had = |note: &Note| {
            let sent = record
                .as_ref()
                .map_or(vec![], |rec| recipients(rec, note.id));
            asks && !sent.is_empty()
        };
        let duplicate = notes[since..]
            .iter()
            .any(|note| note.text == text && !had(note));
        // The inbox has to see an Undo, also after the last call.
        ensure!(
            duplicate || back(&text) || reachable(&entry, record.as_ref()),
            "this job will not call another agent, so no agent would read a note"
        );
        // The hosted runner accepts one exact public request. Any extra text
        // would make it stop after the call was already reserved.
        let mission: Mission = read(&self.path(id).join("mission.json"))?;
        ensure!(
            mission.family != "community-pace",
            "community cases run one fixed public request, so they cannot take notes"
        );
        if !duplicate {
            ensure!(
                notes.len() < MAX_NOTES,
                "this job already has {MAX_NOTES} notes"
            );
            notes.push(Note {
                id: notes.len() as u8 + 1,
                at: now(),
                text,
            });
            save(&self.note_path(id), &Book { version: 1, notes })?;
        }
        // Its agent asked, and this is the answer.
        if asks {
            entry.set(Status::Queued, None);
            save(&self.receipt(id), &entry)?;
        }
        Ok(duplicate)
    }

    /// Private: contains the text. Queue status and exports never do.
    pub(super) fn note_report(&self, id: &str) -> Result<Value> {
        let entry = self.get(id)?;
        let record = read::<Record>(&run_dir(self.state, &entry.run)?.join("record.json"))
            .ok()
            .filter(|rec| entry.matches_record(rec));
        let open = reachable(&entry, record.as_ref())
            && read::<Mission>(&self.path(id).join("mission.json"))
                .is_ok_and(|mission| mission.family != "community-pace");
        // The agents of a split job are those of its smaller ones.
        let parts = split::known(self, id)?.into_iter().map(|part| {
            let mut said = self.note_report(&part)?;
            for note in said["notes"].as_array_mut().into_iter().flatten() {
                for row in note["recipients"].as_array_mut().into_iter().flatten() {
                    row["job"] = json!(part);
                }
            }
            Ok(said)
        });
        let parts = parts.collect::<Result<Vec<_>>>()?;
        let there = |text: &str| {
            let notes = parts.iter().filter_map(|part| part["notes"].as_array());
            let same = notes.flatten().filter(|note| note["text"] == text);
            same.cloned().collect::<Vec<_>>()
        };
        let notes: Vec<_> = self
            .notes(id)?
            .into_iter()
            .map(|note| {
                let mut sent = record.as_ref().map_or(vec![], |r| recipients(r, note.id));
                let there = there(&note.text);
                let own = |note: &Value| note["recipients"].as_array().cloned();
                sent.extend(there.iter().filter_map(own).flatten());
                let state = if !sent.is_empty() {
                    "sent"
                } else if record.as_ref().is_some_and(|r| omitted(r, note.id))
                    || there.iter().any(|note| note["state"] == "too_large")
                {
                    "too_large"
                } else if open {
                    "waiting"
                } else {
                    "unread"
                };
                json!({"id":note.id,"at":note.at,"text":note.text,"state":state,"recipients":sent})
            })
            .collect();
        Ok(json!({
            "version":1, "job":id, "open":open, "notes":notes,
            "remaining":MAX_NOTES - notes.len(), "max_bytes":MAX_BYTES
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_bounded_and_normalized() {
        assert_eq!(clean("  use\r\nthe cache \n").unwrap(), "use\nthe cache");
        assert!(clean(" \n\t").is_err());
        assert!(clean("bell\u{7}").is_err());
        assert!(clean("escape\u{1b}[2J").is_err());
        assert!(clean(&"x".repeat(MAX_BYTES)).is_ok());
        assert!(clean(&"é".repeat(MAX_BYTES / 2 + 1)).is_err());
    }

    fn record(events: Vec<Value>) -> Record {
        Record {
            batch_sha256: None,
            id: "q-job".into(),
            input_sha256: String::new(),
            pool_sha256: String::new(),
            policy_sha256: String::new(),
            action: String::new(),
            live: false,
            status: "running".into(),
            units: 0,
            events,
            candidate_sha256: None,
            replies: Default::default(),
            hint_ids: Default::default(),
            looked: Default::default(),
            unfinished: vec![],
        }
    }

    #[test]
    fn a_declined_or_paused_agent_never_counts_as_a_recipient() {
        let send = |worker: &str| {
            json!({"event":"dispatch","at":7,
            "detail":{"step":1,"role":"writer","workers":[worker],"notes":[1]}})
        };
        let end =
            |kind: &str, worker: &str| json!({"event":kind,"detail":{"step":1,"worker":worker}});
        let stopped = record(vec![
            send("a"),
            end("quota_paused", "a"),
            send("b"),
            end("dispatch_declined", "b"),
        ]);
        assert!(recipients(&stopped, 1).is_empty());
        let moved = record(vec![
            send("a"),
            end("quota_paused", "a"),
            send("b"),
            end("reply", "b"),
        ]);
        assert_eq!(
            recipients(&moved, 1),
            [json!({"worker":"b","step":1,"role":"writer","at":7,"replied":true})]
        );
        assert!(recipients(&moved, 2).is_empty());
        let running = record(vec![send("a")]);
        assert_eq!(recipients(&running, 1)[0]["replied"], false);
    }
}

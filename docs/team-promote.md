# Queue an engineering task from a private handoff

Use `team promote` when a request needs a code change with an
independent check. The operator supplies a [trusted mission](protocol.md).
Spool links the request to the job. Only the mission supplies the goal,
files, writable paths, verifier and worker list. Message text, replies
and team memories stay out of the job.

## Review and submit

In **Resources → Shared memory → Local mailbox**, open a request in
**Sent by me**. Use **Choose mission** to select a trusted JSON file.
Review the source folder, workers, checks, writable files and budget.
**Queue job** uses a fixed job ID and priority zero. Open the request
again to follow its queue receipt. A linked job has its own verification
result, separate from the acknowledgment in the mailbox.

Choose a pending, top-level operator request to a worker in a team with
sharing enabled. Thread replies, incoming messages and agent-authored
requests cannot authorize work. An existing worker claim also prevents
promotion. Copy the pool hash and revision from the same team status.

Set `allow_resources` in the mission to the explicit list of enabled
team **resource IDs** that may receive the files. Include a complete
action with the recipient as writer. All listed workers can participate
in routing, including as the first writer. Review the verifier yourself.
It runs with the consumer's OS permissions. Budget for readers, a stopped
worker and a successor if you want a handoff.

```sh
spool team status
spool team --expect-pool "$POOL_SHA" promote \
  --id repair --revision "$REVISION" --mission mission.json
```

The preview runs no checker, collector or worker. Review the IDs, resource
list, budget, file counts and fingerprints. Copy `preview_sha256` into
`PREVIEW_SHA` and `job` into `JOB`. A running consumer can begin immediately
after submission.

```sh
spool team --expect-pool "$POOL_SHA" promote \
  --id repair --revision "$REVISION" --mission mission.json \
  --submit "$PREVIEW_SHA"
spool queue status "$JOB"
```

First acceptance reports `queued` and acknowledges the handoff. The
message in `team status` now has a `job` ID. The acknowledgment means
the queue accepted responsibility. Read `job_status` for its recorded
state. An exact retry reports `duplicate`. Never create a replacement ID
to recover a missing receipt.

## Recover a missing link

If the coordinator stops after publishing the job, the request can still
look pending. Spool reserves it for the original job. An unrelated request
can use the next available reply slot. Opening a trusted factory or running
`spool team recover` checks the saved queue receipts and restores valid
links. For a single request, run the following command.

```sh
spool team --expect-pool "$POOL_SHA" promote --id repair --recover
```

This operation can only link an existing submission. It starts no work.
It checks the original message, revision, accepted job and frozen inputs.
It can repair the local record even if the original checkout moved or the
team stopped sharing. It leaves access unchanged. Dispatch and patch
export still require the verifier checks.

## Run and verify

Submission starts no consumer. If needed, start a [queue shift](queue.md)
from the trusted pool. This serves the entire queue. Use [all-in](all-in.md)
only for approved accounts and peers.

```sh
spool queue work --all-in --live --learn
spool queue status "$JOB"
spool queue patch "$JOB" > change.patch
```

Inspect status before exporting. Only a verified change can produce a
patch. A confirmed quota stop can transfer the frozen task to an approved
replacement within budget. Use the same shift flags to resume a pause.
An uncertain dispatch stays held. Changing team sharing does not recall
a submitted mission. Use `queue cancel "$JOB"` before its first claim.

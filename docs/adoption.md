# Adopt Spool one verified result at a time

Copy a [verified Spool CLI](releases.md#choose-a-download) into a folder on
your path and rename it to `spool` (`spool.exe` on Windows), or
[build from source](../README.md#try-it-offline). Building may download
dependencies. The exercises run offline without a provider account or model.

## Individuals

In a fresh directory, save a [scheduling case](../examples/community/README.md)
and replay it against Spool's hourly allocator.

```sh
spool community demo alias-3 --out case.json
spool community check case.json
```

**Compare the two `case_sha256` values.** They should match. Six shared
units let the two writers make `[3, 1]` calls. A seventh unit combines
with one left over, bringing the call counts to `[3, 2]`.

## Teams

From the repository root, try a [simulated handoff](../examples/proposals.py)
with Git and Python 3.9+ on your path. Use `python` on Windows.

```sh
python3 examples/proposals.py
```

The patch should change `total + busy` to `total - busy`. Look for
`verified`, a `closed` assignment and **matching source hashes**. The
example compares bytes without running the proposed code.

For a real handoff, assign a [code proposal](proposals.md#share-from-the-desktop)
to one trusted teammate. Review every file, including read-only inputs,
before sharing the JSON or setting up [task-specific MCP](proposals.md#connect-a-client).
Each teammate keeps their own sign-in. Shared project notes reach the
[whole team](team.md).

## Organizations

Choose an operator and reviewer. Use one coordinator per pool. Separate
teams with different access rights into distinct OS accounts and pools.
Queue contributors can supply executable checks. **A temporary directory
provides no sandbox.**

In a fresh directory, create a disposable practice pool.

```sh
spool community prepare alias-3 pilot --practice
```

Confirm `offline` is true and `search` is the only resource. In this pool
`--live` checks the bundled local worker. Submit the same job twice to
test duplicate handling.

```sh
cd pilot
spool queue add mission.json --id trial
spool queue add mission.json --id trial
spool queue pause
spool queue work --live
spool queue resume
spool queue work --live
spool status --jobs
```

The second submission should report a duplicate. While paused, the job
stays queued at zero units. After resume, expect **one verified job, one
unit and zero pending reservations**. Before enabling [workers](providers.md),
agree on permitted files, hosts, providers and spending limits. Remote
workers can receive source code. Spool's units cannot cap a provider bill.

## Government

For a public-sector pilot, keep the synthetic workload until the agency
has reviewed the build, allowed data, network access and retention of
private run records. Enforce isolation and outbound network rules in the
deployment environment.

Complete the [practice queue](#organizations), then export the public case
from the `pilot` directory. Inspect the JSON before transferring it through
an approved channel.

```sh
spool community export trial --out replay.json
```

Have the reviewer run `spool community check replay.json` on another
approved machine with the same Spool release. **The digest and call
counts should match** the [first exercise](#individuals). Investigate
differences before expanding access. Deployment approval and compliance
remain with the agency.

## Stop and recover

[Pause the queue](queue.md#control-a-shift) with `spool queue pause`.
For an active consumer, use `spool queue stop --checkpoint` and wait for
`spool queue status` to show `consumer_active` false. Existing calls can
finish. [Reconcile uncertain work](protocol.md#recover-a-run) before retrying.
Keep `.spool/` private. If a managed upgrade fails, follow the
[recovery or rollback procedure](releases.md#restore-a-previous-version).
Rolling back the binary preserves the ledger and pending reservations.

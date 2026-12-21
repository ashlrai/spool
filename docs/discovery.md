# Find work from failing checks

Give Spool a list of independent files and a trusted local check. It tests each
file, reproduces failures, and queues one repair for each affected file. A
[queue consumer](queue.md) can work on those repairs concurrently. Workers
get only their own target and any declared shared context. The checkout
stays untouched until you integrate a verified patch.

Use [advance](advance.md) for ordered repairs that depend on each other.
Use [watch](watch.md) when every source change should submit an entire mission.

## Try two repairs offline

Run from a checkout with the CLI on your path. The example uses a local
Python rule and a separate syntax check. Both broken assertions would
silently pass because Python treats a nonempty tuple as true.

```sh
python3 examples/discover/prepare.py target/find-demo
cd target/find-demo
spool queue discover profile.json --id assertions --plan
spool queue discover profile.json --id assertions
spool queue work --jobs 2 --live --learn
spool queue status
spool queue discover profile.json --id assertions
```

The preview shows two findings and one clean file. The consumer verifies
two independent fixes. The last scan reports two duplicates and one clean
file. Copy a verified job ID from status to export the diff.

```sh
spool queue patch "$JOB_ID" > change.patch
git apply --check change.patch
```

**Export before integrating.** The original files are pinned through patch
export. If a file changes before dispatch, the consumer holds the stale job.
A changed original also prevents re-exporting the old patch.

## Define a campaign

Save a profile beside a trusted [mission](protocol.md). Mission paths resolve
relative to this profile. Run the producer and consumer against the same pool.

```json
{"version":1,"mission":"mission.json","max_jobs":12,"budget":24,"backlog":3,"priority":10}
```

* Each submission grants the mission's **entire** budget, including retries
  and handoffs, against this campaign's lifetime cap. With a two-unit
  mission the example admits at most 12 jobs. Unused grants stay allocated
  across cancellations, failures and restarts. Actual debits are reported
  separately by `queue status`.
* The backlog counts queued and running jobs for this pool. At the cap,
  new findings wait for another scan. Unresolved work on the same target
  can also defer a new version. Uncertain calls never trigger a replay.
* Supply 1–4,096 jobs, backlog 1–64, and a budget for at least one job.
  Priority defaults to 0. Reuse the campaign ID on restart. Changing
  authority, including the pool or a declared verifier, requires a new ID.
  The same source and job definition deduplicate across campaigns.
* List every target in both `files` and `writable`. Other entries in `files`
  go to **every** worker for that mission. Keep the entire selection within
  512 files and 2 MiB. Set `allow_resources` to restrict recipients.
* Declare checker code and data under `verify_files`. Spool expands the
  exact argument `{file}` to the target's relative name and `{original}` to
  its live absolute path in the check and regression guards. The executable
  must be fixed. Checkers run in temporary directories with the selected
  files. They have your account's OS permissions, **including in preview**.
  Avoid executing proposed code without an appropriate sandbox.

## Make the check decisive

Use exit 0 for success. For a known issue, exit 1 with only a JSON
object on stdout. Define each ID in the mission's `verify_hints`.

```json
{"version":1,"failed":["tuple-assert"]}
```

Two runs in fresh directories must produce the same ordered list of one
to four distinct approved IDs. Invalid output, inconsistent findings,
guard-only failures and other exits produce `check_error` without a job.
Use exit 2 for inputs outside the approved scope. Provide enough information
in the mission goal for a first attempt. The agent sees approved feedback
after failed attempts. Raw check output stays out of the request.

## Follow a checkout

Run these in two terminals after reviewing the pool and profile. The second
command authorizes enabled accounts and SSH peers under [all-in](all-in.md).

```sh
spool queue discover profile.json --id checks --for-seconds 28800 --interval-seconds 30
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

Without a duration the producer scans once. A timed producer remembers
unchanged clean files in memory, so checks should depend only on the pinned
inputs. It returns a final JSON report when stopped, expired or out of grants.
Inspect jobs while running with `queue status`. Queue pause and resume
control new submissions and claims. `queue stop` also stops current
producers even when no consumer is running. Claimed work can finish.

## Guard Spool's own schema

The [schema example](../examples/discover/schema.py) snapshots two reviewed
Rust files and checks 14 field annotations. It admits only pure deletions of
those bounds. Any other source change requires reviewing a fresh baseline.
The checker compares bytes and never compiles a proposed edit.

```sh
cargo test --locked --test schema
python3 examples/discover/schema.py target/bounds --resource codex --resource claude
spool --pool my-pool/pool.json queue discover target/bounds/profile.json --id bounds --plan
```

Choose resource names from your pool. The clean checkout should report
two clean files. The profile grants at most two jobs and four units.

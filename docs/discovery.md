# Find work from failing checks

Give Spool a profile and a trusted local check. One command can discover
problems and keep a [queue](queue.md) busy with independent repairs.
The checkout stays untouched until you integrate a verified patch.

Choose `mission` for many independent files that share a check. Choose
`missions` for independent jobs with different checks, file sets, budgets
or authorized recipients. A single job can change multiple files together.
Use [advance](advance.md) for ordered repairs that depend on each other.
Use [watch](watch.md) to submit a mission on every source change.

## Try two repairs offline

Run from a checkout with the CLI on your path. The example uses a local
Python rule and a separate syntax check. Both broken assertions would
silently pass because Python treats a nonempty tuple as true.

```sh
python3 examples/discover/prepare.py target/find-demo
cd target/find-demo
spool queue discover profile.json --id assertions --plan
spool queue work --discover profile.json --campaign assertions --jobs 2 --live --learn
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

## Check one file at a time

Save a profile beside a trusted [mission](protocol.md). Mission paths resolve
relative to this profile. Run the producer and consumer against the same pool.

```json
{"version":1,"mission":"mission.json","max_jobs":12,"budget":24,"backlog":3,"priority":10}
```

For each writable path, Spool creates a separate job with that target and
the shared read-only inputs. In verifier and guard arguments, it expands
the exact token `{file}` to the relative name and `{original}` to the
absolute path of the live original.

## Check complete missions

For example, keep a parser and its interface together in one mission.
Give a separate documentation mission different files and an independent
verifier. Both paths below are relative to the profile.

```json
{
  "version": 1,
  "missions": ["parser/mission.json", "docs/mission.json"],
  "max_jobs": 12,
  "budget": 24,
  "backlog": 3,
  "priority": 10
}
```

Use 1–32 distinct mission paths. Only one of `mission` or `missions` may
appear. Each complete mission keeps its full selection, writable paths,
permissions, hints, verifier arguments and guards. There is no argument
substitution in this mode. An unresolved discovered job on any of its
writable paths can defer the whole submission. Read-only files can overlap.

## Control work and access

* Each submission grants the mission's **entire** budget, including retries
  and handoffs, against this campaign's lifetime cap. With a two-unit
  mission the example admits at most 12 jobs. Unused grants stay allocated
  across cancellations, failures and restarts. Actual debits are reported
  separately by `queue status`.
* The backlog counts queued and running jobs for this pool. At the cap,
  the producer skips new local checks until a later scan. It skips
  unaffordable work while still considering cheaper jobs. A preview checks
  every selection without a prior receipt. Uncertain calls never trigger
  a replay.
* Supply 1–4,096 jobs, backlog 1–64, and a budget for at least one job.
  Priority defaults to 0. Reuse the campaign ID on restart. Changing
  authority, including the pool or a declared verifier, requires a new ID.
  The same source and job definition deduplicate across campaigns.
* List every target in both `files` and `writable`. Other entries in `files`
  go to **every** worker for that mission. Keep the entire selection within
  512 files and 2 MiB. Set `allow_resources` to restrict recipients.
* Declare checker code and data under `verify_files`. Checkers run in
  temporary directories with only the selected source materialized.
  They have your account's OS permissions, **including in preview**.
  Avoid executing proposed code without [a sandbox](sandbox.md).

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

## Run a shift

After reviewing the pool and profile, preview local checks, then let Spool
accept new jobs for up to eight hours. This example enables subscriptions,
credits and SSH peers with [all-in](all-in.md).

```sh
spool queue discover profile.json --id checks --plan
spool queue work --discover profile.json --campaign checks --interval-seconds 30 \
  --all-in --live --learn --jobs 3 --for-seconds 28800
```

**The consumer serves the entire queue.** A campaign budget covers only
that profile's submissions. Other producers can also submit executable
checks and authorize files for enabled workers. Keep the queue private.

Without a duration, the combined command scans once and drains ready work.
During a timed shift the scanner runs concurrently with the consumer.
It caches clean inputs, so checks should depend only on pinned data.
Reaching a grant cap stops discovery. The listener keeps serving the queue.
A changed profile or verifier stops the combined shift after draining
active claims. A check error on one target still allows other jobs.

Use `spool queue status` to inspect the last completed pass under
`discovery`. Its `counts`, `passes`, `updated_at`, `jobs` and
`granted_units` show scan activity and lifetime grants. The final
`queue work` report includes the full discovery result.
`queue pause` and `queue resume` control both submissions and claims.
`queue stop` stops current producers and drains claimed jobs.

You can still use `queue discover profile.json --id checks` as a
standalone producer. Add `--for-seconds` and `--interval-seconds` to
repeat scans in a separate process. Its summary is returned on exit.

## Share a queue across campaigns

Each `--feed ID=PROFILE` adds a trusted source of work. Give each a stable
budget ID and reuse it across restarts. You can combine up to eight profiles,
including one optional `--discover` and `--campaign` pair.

```sh
spool --pool pool.json queue work --all-in --live --learn --jobs 3 \
  --feed teams=teams/profile.json --feed meters=meters/profile.json \
  --for-seconds 3600 --interval-seconds 30
```

Spool validates all profiles and previous grants before it starts dispatch.
One scanner rotates among profiles after each submission. Every campaign
has its own lifetime budget. Each backlog limit counts queued and running
jobs across the pool. The first campaign to encounter a limit stops
submitting while the others continue. Identical inputs share a job even
across campaigns. The duplicate row in a preview names the original
funding `campaign`.

During a timed shift, finishing a job wakes campaigns waiting for room or
an active target. Other campaigns keep their usual interval. A slow check
can delay later checks. The consumer continues dispatching ready jobs.
Inspect `queue status` for `feeds[ID]` and the optional `discovery` entry.
The first pass starts at `scanning` with zero completed passes. Final
reports also include each target's outcome. Use the
[regression suite example](corpus.md) to try two independent profiles.

## Guard Spool's own schema

The [schema example](../examples/discover/schema.py) snapshots eight
reviewed Rust files and builds one mission per file. Each worker can
see only the relevant source. The check recognizes pure deletions of
schema attributes. Any other change to that file requires a new review.
The checker compares bytes and never compiles proposed edits.

```sh
cargo test --locked --test schema
python3 examples/discover/schema.py target/bounds --resource codex --resource claude
spool --pool my-pool/pool.json queue discover target/bounds/profile.json --id bounds --plan
```

Choose resource names from your pool. Start with a verified checkout.
The preview should show eight clean files. The profile grants at most
eight jobs and sixteen units. After integrating changes, review the
checkout before preparing a fresh baseline under a new directory and ID.

## Generate meter regression cases

Give workers small, testable input problems. In this example a worker can
change one JSON array of integers. A trusted checker independently computes
the expected balance or clock boundary and exercises a pinned copy of a
real adapter. It reads synthetic values only. No proposed code runs.

From a trusted checkout, start with the seven reviewed examples. Replace
`codex` with an allowed writer in your pool. Use repeated `--resource`
flags to allow handoffs. The preview below makes no model calls.

```sh
python3 examples/discover/vectors.py target/meter-checks \
  --seed examples/discover/vectors.json --resource codex
spool --pool /work/pool.json queue discover target/meter-checks/profile.json \
  --id meter-checks --plan
```

All seven checks should be clean. To cover a new case, add its task and
independent validation in `vectors.py` and prepare a fresh directory.
A missing seed starts as `[]`. A valid example stays clean. A failing input
can receive an approved hint. A disagreement between the trusted parser
and an otherwise valid example needs investigation before spending.
Omit `--seed` only to practice generating all seven examples from scratch.

| Case | What distinguishes a useful example |
| --- | --- |
| Codex | Two views each have one less restrictive field. |
| Grants | A future grant later becomes usable, with fractional basis points rounded down. |
| Daily | The earliest minute outside a daily limit can still be a weekly reset. |
| Spring and fall | A skipped or repeated time blocks ambiguous reads and allows tomorrow's reset after noon. |
| GLM | One millisecond separates the final accepted reset second from an out-of-window reset. |
| Grok | Local and UTC dates disagree, with less than one basis point left. |

For a reviewed finding, submit the same profile without `--plan` to your
running queue. Each job grants three units and up to three attempts.
The initial seven-case profile caps all grants at 21 units. Only the
small example, task text and approved feedback go to workers. The trusted
Python verifier and adapter stay on the coordinator. Review the exported
patch, copy the accepted array into the seed file, then run the local tests.

```sh
python3 -m unittest discover -s examples/discover -v
```

## Find competing jobs

A worker can improve the scheduler's regression tests by finding a queue
where individual jobs look runnable but several need the same slot. Each
proposal is a short JSON array. For example, `[7, 3, 3]` allows A, B or C
on the first job, then A or B on each of the next two. Each number is the
sum of allowed writer bits, with A worth 1, B worth 2, C worth 4 and D
worth 8.

From the repository root, run the reviewed examples against offline
workers and the actual queue.

```sh
python3 -m unittest discover -s examples/discover -p test_placement.py
cargo test --locked --test placement
```

To preview the same four cases with a trusted pool, replace `codex` with
an allowed writer. All four should be clean.

```sh
python3 examples/discover/placement.py target/placement-checks \
  --seed examples/discover/placements.json --resource codex
spool --pool /work/pool.json queue discover target/placement-checks/profile.json \
  --id placement-checks --plan
```

Omit a seed entry in a new directory to request a fresh example. The
checker enumerates legal assignments and compares the first choice of the
older scheduler with the best placement in submission order. It checks
that the conflict disappears after removing any later job or separating
the shared workers. Cases cover overlapping allowlists, account aliases,
a shared window and three different pairs competing across four jobs.
Only the coordinator defines the worker commands and limits.

Submitting the profile without `--plan` grants three units per new finding,
up to 12 in total. Repeat `--resource` to allow other writers. Supplying
three `--team-resource` flags sets aside `chain-mission.json` for a separate
team run. That profile covers three jobs and grants up to nine units.
Review each verified patch before adding its array to the regression set.

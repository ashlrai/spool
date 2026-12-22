# Solve dependent problems on one source tree

Use `spool queue advance` when each repair should build on the last one.
It checks all the goals, submits the first failing one and protects the
checks that already pass. A later worker can use a different account or
machine. It starts with the verified files. The checkout stays untouched
until you choose to apply the combined patch.

## Run two repairs offline

From the repository root with Spool installed, prepare a disposable pool.
The included worker repairs two operators in one Python file. A third
check protects the rest of the file. The checks compare allowed variants
without executing a worker's edits.

```sh
python3 examples/advance/prepare.py target/advance
cd target/advance
spool queue advance plan.json --id bounds --enqueue
spool queue work --live --learn
spool queue status
spool queue advance plan.json --id bounds --patch > bounds.patch
git apply --no-index --check bounds.patch
cat bounds.patch
```

Expect `plans.bounds.status` to show `verified`, three passing checks, two promotions and two
units. The patch makes an exact total fit and subtracts consumption from
the remaining balance. Repeat registration with the same inputs and ID
to see `duplicate: true`. Another drain finishes zero jobs. To step through it by
hand, alternate `queue advance plan.json --id bounds` and `queue work` in
a fresh example directory.

## Define a plan

```json
{
  "version": 1,
  "missions": ["boundary.json", "balance.json", "shape.json"],
  "budget": 2,
  "priority": 0
}
```

* Supply 1–32 [missions](protocol.md) relative to the plan. Each must
  select the same root and files. Goals, writable subsets, capabilities,
  attempts and allowed workers can differ. Every allowed recipient must
  be trusted with the selected source and earlier edits.
* Use independent, deterministic checks that work on the selected files
  in a fresh directory. Exit 0 for pass, 1 for a rejected solution and
  another code for a broken check. List all scripts and fixture dependencies
  in `verify_files`. The union of those dependencies is pinned on each job.
  Put every regression check in the plan as its own mission.
* The budget covers all dispatch units, including reviews and quota stops.
  Each job gets the lesser of its mission budget and the balance. Priority
  is optional and ranges from 0 to 255. Run `spool schema plan` to get
  the machine-readable format.

**Treat plans as executable input.** Registration reads the inputs without
running checks. The consumer, manual advancement and final export run
the trusted verifiers locally. They have your OS permissions.
Use [a sandbox](sandbox.md) if your verifier executes untrusted code. Keep
plans, tests, pool configuration and state outside the writable source selection.

## Hand the whole plan to a queue

Use `--enqueue` to give the consumer responsibility for advancing a plan.
The submitting process can exit immediately. A shift accepts plans that
arrive while it runs. Without a timer, the consumer drains as many steps
as current capacity allows. It also processes independent jobs and can
run local checks for up to four plans at a time. Worker dispatches share
the usual `--jobs`, account, window and mission limits.

```sh
spool queue advance fixes.json --id parser --enqueue
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

Use the [all-in mode](all-in.md) only with trusted producers and
hard-stop accounts. For an existing shift, run just the first command.
Keep plan files available at their original locations. Keep independent
plans on separate source selections to avoid conflicting diffs.

* Read `queue status` under `plans.parser` for the check count, completed
  checks, promotions, current child and units. Those units are already
  counted in the queue total. A pool mismatch appears as `plan:parser`
  in the consumer's `skipped` map.
* Use `queue stop --checkpoint` to finish reserved calls and pause before
  the next reservation. Start the same consumer mode again to resume.
  The next worker inherits verified edits. A pending child keeps its own
  checkpoint and original budget. Uncertain dispatches stay charged.
* Use `queue cancel-plan parser` to close a plan and retract its unclaimed
  job. An already claimed job can still finish or resume. The plan will
  never publish a successor. Cancellation is permanent for that ID.
* Registration pins the definitions, source, verifier inputs and pool.
  The consumer checks for drift before the first claim and between steps.
  If inputs change or a check cannot run, inspect the local evidence and
  resolve any live claims before starting a new plan. Repeating a
  registration cannot reset its budget or reopen a terminal plan.

## Advance from a separate process

Point both processes at the same pool. Start the [consumer](queue.md)
first to choose grants, concurrency, live checks and learning. The
producer below submits real work to that consumer. Use a fresh ID.
Manual advancement and automatic registration cannot control the same
plan concurrently.

```sh
spool --pool work/pool.json queue advance fixes.json --id parser --wait-seconds 28800
spool --pool work/pool.json queue advance fixes.json --id parser --patch > parser.patch
```

The ID accepts up to 80 lowercase letters, digits, underscores or hyphens.
Reserve `seq-parser-1`, `seq-parser-2` and so on for the generated jobs.
Without a wait, each invocation processes one available result and
submits at most one job. With a wait of up to seven days, advancement
continues until a stop condition or the deadline. Checks can finish after
the timer. Already submitted work stays in the queue. Reissue the same
command to continue.

| JSON status | Meaning |
| --- | --- |
| `queued` | Registered and awaiting its first check. |
| `invalid` | A registered plan failed input, check or evidence validation. Other plans continue. |
| `cancelled` | The operator closed this plan. |
| `waiting` | See `job` and `job_status`. Use `queue status ID` for the claim or restart the consumer in its original mode. |
| `ready` | The timer ended before the next job was submitted. |
| `stopped` | Inspect the child receipt. A terminal failure, ambiguous call, cancellation, or inconsistent baseline stops promotion. A held infrastructure failure can use the queue's normal retry procedure. |
| `budget_exhausted` | The remaining budget cannot fund the next step. |
| `no_matching_action` | No enabled team matches the mission allowlist and capabilities. |
| `already_passing` | All checks passed on the original files. Zero calls and no patch. |
| `verified` | At least one change was promoted and all checks pass. Export with `--patch`. |

Each writer must fix its target and preserve **all** passing checks,
including those later in the list. Spool runs these guards before issuing
a verified receipt or recording a success for learning. Each runs in its
own copy. The producer reconstructs the output from the recorded writer
reply, checks it against the candidate and reruns the entire suite before
promotion. A check fixed incidentally needs no extra call.

A plan ID binds the pool, mission definitions, source and declared
verifier inputs. Drift or inconsistent evidence fails closed. A checkout
edit cannot retract a manually submitted job already frozen in the queue. Use `queue cancel`
on an unclaimed job if needed. A stopped or interrupted producer can
reattach by ID. Never clear a reservation to force progress.

Export requires a completed plan, rechecks the current source, every
promotion and the final suite, then round-trips the cumulative diff with
Git in a temporary directory. Review the patch and run integration tests
before merging. The checks establish the properties you specified. They
cannot establish that every behavior of the program is correct.

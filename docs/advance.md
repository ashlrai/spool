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
spool queue work --live --learn --for-seconds 60 > shift.json &
worker=$!
spool queue advance plan.json --id bounds --wait-seconds 45
spool queue stop
wait "$worker"
spool queue advance plan.json --id bounds --patch > bounds.patch
git apply --no-index --check bounds.patch
cat bounds.patch
```

Expect a `verified` result, three passing checks, two promotions and two
units. The patch makes an exact total fit and subtracts consumption from
the remaining balance. Repeat the advance command with the same ID to
recheck the result without another worker call. To step through it by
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

**Treat plans as executable input.** Even the first advance and final
export run the trusted verifiers locally. They have your OS permissions.
Use a sandbox if your verifier executes untrusted code. Keep plans, tests,
pool configuration and state outside the writable source selection.

## Follow an existing queue

Point both processes at the same pool. Start the [consumer](queue.md)
first to choose grants, concurrency, live checks and learning. The
producer below submits real work to that consumer.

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
edit cannot retract a job already frozen in the queue. Use `queue cancel`
on an unclaimed job if needed. A stopped or interrupted producer can
reattach by ID. Never clear a reservation to force progress.

Export requires a completed plan, rechecks the current source, every
promotion and the final suite, then round-trips the cumulative diff with
Git in a temporary directory. Review the patch and run integration tests
before merging. The checks establish the properties you specified. They
cannot establish that every behavior of the program is correct.

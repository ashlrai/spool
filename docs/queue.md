# Keep a repair queue running

A queue accepts new missions while other jobs are running. One process owns
placement on the coordinator. Producers can submit from other processes,
including a [file watcher](watch.md). Use a [batch](protocol.md#batch-independent-repairs)
when you want a fixed manifest, a plan preview or a learned planner file.
Use [queue discover](discovery.md) to create jobs from repeated check failures.
Use [queue advance --enqueue](advance.md) for successive fixes to the same code.
One consumer can run several independent plans alongside ordinary jobs.

## See a repair locally

Run these commands from the repository root with Spool installed. Use a fresh
example directory. The example has one deterministic local writer, two units
and an independent verifier. The writer revises its first edit after feedback.

```sh
mkdir -p target
python3 examples/cycle-repair/prepare.py target/queue-demo
cd target/queue-demo
spool queue inspect mission.json
spool queue add mission.json --id cycle --priority 20
spool queue work --live --learn
spool queue status cycle
spool trace q-cycle
spool queue patch cycle > repair.patch
cmp .spool/runs/q-cycle/candidate/src/lab.rs fixed.txt
```

Expect one verified job and two units. Repeat the add and work commands to
see a duplicate receipt and zero new completions. The patch compares the
accepted candidate with the submitted snapshot. Review it against your
current checkout before applying it.

## Keep computers awake

Spool keeps a computer awake while agents work on it, and lets it sleep again
as soon as they stop. A shift does this for the coordinator and for every SSH
peer that its permissions allow it to use. Nothing is installed and no power
setting changes. If Spool crashes, or a peer cannot be reached any more, that
computer returns to its usual schedule by itself. A peer waits ten minutes
first, so that a short gap in the network does not put it to sleep in the middle
of a job.

`spool queue status` lists each computer under `awake` while a shift runs.

| State | Meaning |
| --- | --- |
| `held` | This computer stays awake until the shift ends |
| `starting` | Spool is asking it now |
| `refused` | The computer turned the request down. The shift continues |
| `unreachable` | The SSH connection failed. Spool tries again every 30 seconds |
| `unsupported` | It has no supported way to stay awake |

macOS uses `caffeinate`, Linux uses `systemd-inhibit` and Windows uses its
own execution state. The screen may still turn off. Linux ignores a closed lid
where it lets Spool ask for that. Elsewhere a closed lid, an empty battery or a
company power policy can still put a computer to sleep.
Add `--allow-sleep` to any command to leave sleep alone.

## Keep disks free

A shift also [frees space](storage.md) on each of its computers. While a disk is
too full for new jobs, `spool queue status` names the computer under `storage`.

| Status | Meaning |
| --- | --- |
| `cleaning` | Spool is making room, and new jobs wait for that |
| `full` | Cleaning did not help enough. New jobs wait until there is room |

The `words` beside it say how much is left and what takes the space.

## Run an overnight shift

Prepare a [trusted pool](all-in.md) first. In the directory containing its
`pool.json`, run the following command in one terminal.

```sh
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

**Every producer with write access to this queue can supply executable
verifiers and select files for sharing.** Keep the pool and its private
`.spool` directory under one trusted operator. Restrict allowed resources
per mission. All-in authorizes enabled subscription, grant and SSH routes
for all eligible jobs, including future arrivals. The coordinator cannot
enforce the provider's billing settings. Use accounts with hard stops.
See [all-in limits](all-in.md) before connecting any account.

In another terminal in the same directory, replace the example paths with
your own reviewed missions. Add a job directly or keep watching a fixed
list of missions. Each distinct watched snapshot can spend allowance.

```sh
spool queue add /work/decoder/mission.json --id decoder-42 --priority 10
python3 -I watch.py --spool "$(command -v spool)" --pool pool.json \
  --mission /work/parser/mission.json --mission /work/codec/mission.json
```

`spool init` installs `watch.py` alongside the new pool. Use a separate
terminal for controls or stop the watcher with Ctrl+C. The queue stays on
disk. Never run a public, unauthenticated bridge into the queue.

* Higher priority runs first, with older submissions first at equal
  priority. A blocked job yields to eligible siblings. The local ledger
  enforces shared account slots and allowance across aliases.
* With spare concurrency, the [all-in queue](#how-jobs-share-the-fleet)
  considers the combined demand of upcoming jobs before choosing the
  first writer.
* The default is one drain with three concurrent jobs. `--jobs` accepts
  1–16. `--for-seconds` accepts 0–604800 and bounds the admission period.
  Already claimed missions can finish after the deadline. No daemon or
  login item is installed.
* A listening consumer checks for arrivals about twice a second when
  slots are free. It reconsiders blocked work on ledger changes, known
  deadlines and a periodic retry. With `--all-in` or `--refresh` it polls
  relevant accounts on first use, once a minute while needed and at a
  measured reset. A reset needs a fresh reading. A failed read cannot
  restore capacity. After spending, the queue rechecks affected accounts
  as reservations clear if more jobs need placement. All-in runs also
  check shared meters inside a mission before reusing a paid account.
  Concurrent reservations can precede a provider update. An empty queue
  makes no model or usage calls. Local-only work skips unrelated meters.
  A collector runs as its job reaches an open slot. A blocked job yields
  to later jobs even when they need different meters. A single drain can
  rescan once if a later poll crosses a reset or changes the ledger.
* Each job pins the pool and selected source. Declare verifier dependencies
  in `verify_files`. They remain in place and are checked for drift.
  Keep tools and any undeclared dependencies trusted and stable. If a
  pool changes, restore the matching version or review the changes and
  submit new work separately. A changed pool cannot adopt an old job.

## How jobs share the fleet

Suppose A, B and C have one slot and one unit each. The oldest job can
use any of them. The next two each need A or B. Assigning the first to A
leaves each later job the same B slot. Assigning it to C lets all three
start. Spool projects the group, slot and window costs of whole attempts,
including parallel readers, across the available queue slots. If a job
can fit alongside earlier ones, later work cannot displace it. A job that
cannot fit yields to the next one.

This applies to unclaimed `queue work --all-in` jobs with spare concurrency.
An established learned preference and a required team retain precedence.
Spool compares up to eight solo writers in the same billing class with the
same unit cost, attempt ceiling and [effective deadline](usage.md#plan-the-next-hour).
There is one exception for subscriptions or credits. If the immediately
following job can only draw on the exact same group, windows and units as
the preferred writer, it can cover the earlier deadline. The flexible job
can then move to another dated allowance in that class at equal or lower
cost with the same attempt ceiling.

The search reads up to eight upcoming entries, considers up to eight
actions per peer and uses existing probe results. It merges equivalent
balances. If a step would exceed 256 distinct balances or 512 individual
limits, it keeps the previous complete result. Only the first job gets
a claim. Placements are reconsidered as jobs start, complete or pause.
Actual dispatch always checks current capacity again.

When a comparison takes place, the first `plan` event exposes
`detail.placement`. Look for `initial_action`, `choices`, `peers_examined`,
`projected_jobs` including the first job, `free_slots` in the queue,
`state_limit_reached` and `deadline_covered_by_peer`. The trace carries
no other job's files, prompts or identity.

## Estimate which routes can finish before a reset

Run a preview with the same pool, live mode and all-in setting as your
queue. This reads existing measurements. Refresh stale meters first.

```sh
spool plan /work/parser/mission.json --forecast --all-in --live
```

Compare `forecast.actions` for eligible routes. For each action, `tasks`
counts distinct input hashes and `verified` counts successes. With at least
three successes, `verified_p90_seconds` is the nearest-rank 90th percentile
of successful wall times from plan through final check. Whole-second
timestamps are rounded up. `fits_before_reset` requires that duration to be
strictly shorter than `seconds_left`. A missing estimate or deadline yields
`null`. Inspect the success count as well as the timing. A fast route with
many failures may have little chance of finishing your job.

Spool considers up to 128 recent single-action queue receipts accepted by
`--learn` for this pool revision and eligible actions. It matches the
mission family, live mode and all-in setting. It skips missing, inconsistent,
pending and handed-off results. The forecast assumes an immediate start.
It excludes time waiting in the queue and cannot predict provider latency
or future consumption. It never changes the plan, reserves capacity or
runs a verifier. As with any live plan, `--live` probes worker readiness.
Use automatic routing for this comparison.

## Preview a writer quota stop

With `--all-in --forecast`, the same preview includes `forecast.handoff`.
It asks what happens if all readers finish on the first attempt and the
selected writer then reports a quota stop. For a one-unit reviewer and
two one-unit writers, the first action costs two units. A replacement
writer needs one more. At a budget of two the alternative shows
`units: 3`, `extra_units: 1` and a `mission_budget` reason. A budget of
three covers the handoff if the accounts and windows have enough capacity.

```sh
spool plan mission.json --forecast --all-in --live | jq '.forecast.handoff'
```

* `writer`, `group`, `reviews`, `first_units` and `budget` describe the
  first writer, its account, the number of reviews, total units charged
  through the stop and the unchanged mission ceiling.
* `alternatives` compares other writers by action ID. It considers only
  actions eligible at the initial check. See the top-level `excluded`
  for the others. Each row gives the total `units` through that handoff,
  any `extra_units` above budget and the windows it `shares` with the
  original writer. `reasons` is empty for a candidate.
* `eligible_groups` lists distinct backup groups with at least one
  candidate. Each option assumes it alone takes over. Two backups can
  still depend on one another's limits. Never add their balances.
* `recheck_by` is the earliest known expiry, reset or stale reading for
  the first action and its candidates, in Unix seconds. An alternative's
  own value covers that path alone. A missing deadline gives `null`.
  A concurrent charge can change the answer sooner.

| Reason | What the preview found |
| --- | --- |
| `same_account` | The same cooldown affects both writers. |
| `shared_window` | Both writers rely on a common limit. The preview excludes this route from independent coverage even if a real handoff might still fit. |
| `required_reviews` | The backup requires a different set or order of reviews. |
| `mission_budget` | The completed reviews, stopped writer and successor exceed the budget. |
| `capacity` | The successor cannot be staged after the original charges. |

This is a snapshot at `forecast.as_of`. It adds no probes or reservations.
A real handoff can consider newly available workers and must recheck
capacity, grants, health and the actual size of the review briefs.
Historical action durations describe fresh starts. They do not measure
the time needed to recover from a stop.

## Control a shift

| Command | Effect |
| --- | --- |
| `spool queue status` | Show the consumer lock, pause and stop flags, counts, total charged units, jobs and unreadable IDs. |
| `spool queue status decoder-42` | Inspect one receipt, including current reservations, writer and handoff count. |
| `spool queue pause` | Close admissions persistently. Already claimed jobs may keep working. |
| `spool queue resume` | Open admissions. Start a consumer separately if none is active. |
| `spool queue stop` | Stop current discovery producers and drain the current consumer. The next consumer starts normally. |
| `spool queue stop --checkpoint` | Stop discovery and new claims. Finish reserved calls and pause before the next reservation. |
| `spool queue cancel decoder-42` | Cancel an unclaimed queued or blocked job. The ID stays taken. |
| `spool queue retry decoder-42` | Return a held job to the queue after fixing its infrastructure. Pending dispatches prevent retry. |
| `spool queue note decoder-42 "Keep the public API"` | Send a note to an unfinished job. Its next agent call and every later one receive it. |
| `spool queue notes decoder-42` | Read a job's private notes and which agents received them. |
| `spool trace q-decoder-42` | Read dispatch, quota, handoff and verification events. |
| `spool queue patch decoder-42` | Emit a verified Git diff. This output can contain private source. |
| `spool queue patch decoder-42 --json` | Export the verified replacement text for changed files. Keep this output private too. |
| `spool queue revise decoder-42 --id decoder-42b "Keep the old name"` | Send a verified change back. A new job makes it again as you ask. |
| `spool queue land decoder-42 parser-7` | Put verified changes [together on one branch](#land-finished-changes-together). |

### Steer a job with a note

A note reaches a job that is queued, running, paused or held. It cannot
interrupt the call in progress. If that call passes the checks, the job
ends and the note is reported as `unread`.

Every call starts without memory of the last one, so each later call
carries all of the job's notes, including after a handoff or a resume. A
note extends the goal. It cannot change the mission's files, writable
paths, checks, budget or allowed workers. A job holds up to 8 notes of
2,000 bytes. If an agent's context cannot fit them all, the newest notes go
first and the rest are reported as `too_large`.

To keep the text out of the process list, omit it and write
`{"text":"…"}` to standard input. Notes stay in the job's private queue
folder. Status shows only their count, and the trace shows only their
numbers. The text is sent to whichever provider makes the next call.

A run that used a note never becomes routing evidence, because its result no
longer describes the frozen mission alone. Community cases refuse notes. The
hosted runner accepts only their exact public request.

### Send a patch back

When a verified change is almost right, say what to do differently.

```sh
spool queue revise decoder-42 --id decoder-42b "Keep the old name as an alias."
```

In the app, open the job, choose **Patch** and write in the box below it.

A new job runs the same frozen mission: the same goal, files, checks, budget
and allowed workers. Its agents also get the earlier change and your comment.
The new patch starts from the original files, so it replaces the earlier one.
The first job and its patch stay as they are, and `revises` in the status of
the new job names it.

The comment is private, like a note. It holds up to 2,000 bytes. To keep it
out of the process list, omit it and write `{"text":"…"}` to standard input.
Status and trace never show it. A job made this way never becomes routing
evidence, and community cases cannot be sent back.

Once the job has ended, its status can give one of these reasons.

| `reason` | Meaning |
| --- | --- |
| `earlier_patch_did_not_fit` | The last writer had no room for the earlier change. It got your comment without it. |
| `no_new_change` | The job failed. Its last answer was the earlier change again or no change at all. |

### Change shifts

Use `stop --checkpoint` when changing shifts mid-repair. Run it in another
terminal with the same pool. Check `stop_requested` and `checkpoint` in
the response, then wait for `queue status` to show `consumer_active` false.
The request does not interrupt a running worker or verifier. A reserved
reader group finishes together. A submitted edit still gets checked.
Verified and terminal results stand, and uncertain calls remain reserved.

Jobs that reach another dispatch pause with `reason` set to
`checkpoint_requested`. The trace names the next role and attempt.
Restart `queue work` with the same routing flags to reuse completed reviews,
checks and approved feedback. The stop applies only to the current consumer.
It does not toggle `queue pause` or affect independent runs or batches.
A later plain `stop` cannot undo a checkpoint request. A plain `stop`
alone allows claimed jobs to finish their retries and handoffs.

A worker's explicit quota refusal keeps the charge. Another allowed writer
can finish the same attempt using saved reviews, prior proposals and
approved verifier hints. If capacity is temporarily unavailable, the job
pauses. If no authorized, affordable route can fit the required context,
a running all-in attempt fails with a `context_exhausted` event. See
[handoff rules](all-in.md#what-a-handoff-preserves). A timed consumer can
wake it when capacity returns. A single drain also rechecks a paused
handoff when a concurrent job spends units and releases its claim. Two
paused jobs cannot keep waking each other without new work. A drain
does not wait for a future reset. When several paused jobs have only one
eligible writer account left, the queue limits concurrent resumes to that
account's slots. Restart with the same pool, `--all-in`,
`--live`, `--learn` and `--allow` choices to continue claimed jobs.

The scheduler accounts for the team's future writer while its readers are
busy. It publishes the first plan checkpoint before marking the job running.
After interruption, it can adopt a matching plan with no subsequent events,
replies, charges or outstanding reservations.

After a crash, inspect `status` and the run trace. An interrupted job may
have a confirmed reply that can still be checked. Reopen the queue with
the original flags. An **uncertain** dispatch retains its reservation.
Spool never resends it automatically. Confirm the workers have stopped
before [settling the run](protocol.md#recover-a-run). Settlement abandons
the run and retains the charge. Check the external result before creating
a replacement mission. Never delete a checkpoint to clear a reservation.

## Check a profile while working

Use [integrated discovery](discovery.md#run-a-shift) for an ongoing shift.
Pass `--discover profile.json --campaign checks` to `queue work`. Without
`--for-seconds` it checks once before draining. With a duration it runs the
checks independently of job dispatch and exposes the last pass through
`queue status`. Budget limits on the profile apply to its own submissions.
All queue producers share the same account reservations. Repeat
[`--feed ID=PROFILE`](discovery.md#share-a-queue-across-campaigns) to
scan several approved profiles on the same shift.

## Land finished changes together

Each verified job passed its check alone. This finds out which of them also fit
together. Say `empty-mean` and `none-mean` change the same line of `mean.py`:

```sh
spool queue land empty-mean none-mean empty-total --plan
spool queue land empty-mean none-mean empty-total
git -C ../my-project log -p HEAD..spool/ready
```

`--plan` names the files that several jobs change, and changes nothing. Then
each job becomes one commit, in the order you give. `empty-mean` and
`empty-total` land. `none-mean` does not fit any more and is left out.

The commits are on a branch of their own, `spool/ready`. It starts at your newest
commit, so commit first what the jobs started from. Before it moves, the
[checks](improve.md#checks) that a change can affect run on it together with all
that landed before. Without a `checks.json` the job's own check has to pass
there. Your checkout and your branch stay as they are.

| In the answer | What it means | What to do |
| --- | --- | --- |
| **Landed** | It is a commit on the branch | Read it, then merge the branch |
| **Already there** | It landed before, or the same change came another way | Nothing |
| **Left out by checks** | These checks fail with it and did not before | Look at the failure in your project with `spool check --commit TRIED` |
| **Left out by conflict** | It does not fit after the job under **With**, or after your own commits if there is none | Try another order on another `--branch`, or merge first and add it again with a new ID |
| **Left out** | It could not be tried, or your newest commits pushed it out | Read the reason |
| **Failing** | These checks failed before and still do | Land a job that repairs them |

Run it again when more jobs are done. It takes in your newest commits first and
skips each job that a line `Spool-Job:` on the branch names. `--onto` names
another branch or commit to build on. Jobs that an older version of Spool added
do not know their folder, so run the command there.

## Consume verified edits

`queue patch ID --json` validates the job and reconstructs the verified
snapshot before exporting `version` (1), `id`, `input_sha256`,
`candidate_sha256` and `edits`. The digests identify the frozen input and
full verified candidate. Each entry in `edits` maps a changed relative
path to its complete replacement text. A failed, stale or unverified
receipt cannot export a change. Validate the permitted paths and parse
the values as untrusted data. The [corpus collector](corpus.md) checks
each proposed example again before it writes a new seed file.

## Learn who delivers sooner

With `--learn`, the last day decides who gets a job. Spool takes the latest 20
calls of each action for that `family` of jobs and adds up the time they took.
A call counts also when the agent stopped, gave an unusable answer or failed the
check. It then costs one average result on top, because somebody has to do the
job again. Dividing by the checked results shows what one of them takes. Each
action starts with one average result, so that a single call decides little.

* An action that needs more than twice as long as the best one goes after the
  others. Among the rest the [usual order](all-in.md#which-account-goes-first)
  decides. An allowance that resets soon still goes first, unless its agent is
  that much slower.
* A job waits for a busy agent that should still deliver before the free one it
  would go to. Spool counts what is left of the current call and the jobs that
  already wait for that agent. A call that takes longer than usual is expected to
  take as long again, so nothing waits forever for one that hangs. Jobs wait only
  for calls of their own `queue work`.
* An action without a recent call counts as quick as the best one, so it gets a
  chance. One that kept failing gets another when waiting for the others would
  take longer, or when its calls are a day old.
* None of this moves a job to a paid API. Permissions, limits and readiness count
  as always.

Without a checked result for this family, the usual order decides. Only runs with
the same pool revision and live mode count. Left out are quota pauses, declined
calls, calls without a known end, calls that got a note, jobs that were sent back,
and everything after the first check of a job, which had its feedback.

Each job says in one sentence why its first agent got it or what it waits for.
Read `why` in `spool queue status ID`, or open the job in the app. `spool plan`
shows the same for the usual order. The `plan` event of the run keeps the
numbers in `detail.learning`, next to the `default_action` that the usual order
would have taken. `learned` is true if some action went after the others for
what it needed. `evidence_recorded` marks a result that the
[forecast](#estimate-which-routes-can-finish-before-a-reset) can use.

Some jobs take longer than others of their family, and then an agent looks
slower than it is. To compare two versions of Spool on your own jobs, replay
them. Each agent gets a stand-in that takes as long and ends as the agent did.
No agent is asked, and the folder with your pool stays as it is.

```sh
python3 bench/replay.py /work/factory old/spool target/debug/spool --speed 20
```

## Learn when to switch writers

Run the queue with `--all-in --learn` and supply
[verifier hints](protocol.md#give-workers-feedback) for recurring failures. Consider a writer
A that submits the same changed files twice. Both edits fail the same
check. B takes over and passes. If this happens on two distinct tasks,
Spool can try B immediately after A's first failure on a third task.
This can fit a repair into two attempts. No calls are added for training.

The first check must select the same nonempty set of approved hints.
The pool, live mode, family, initial action, verifier command, pinned
verifier inputs, guards and hint definitions must match. A new queue ID
or directory alone cannot make the same goal and files count twice.
Only one alternative may qualify. Both actions must be solo, and B must
cost at most as many units per call as A. Spool checks permissions,
context, health and capacity again before dispatch.

New [discovery jobs](discovery.md) can share retry evidence across
different files selected by one template. The funding campaign, pinned
template, shared read-only contents and permissions must match. Spool
retains the exact input and verifier pins on every job. It checks the
grant against its receipt before dispatch. Separate entries in a
`missions` list never pool evidence, even when their hints match.
Older jobs without a grant digest keep their original retry scope.
Upgrade the producer and consumer together before creating new jobs.

Spool reconstructs the checked files and charges from completed traces.
A checked self-correction by A on attempt two or a failed takeover
withdraws the preference, even if another attempt later fixes the job.
An early success by B cannot reinforce the rule that selected B.
What follows a failed check never counts for who goes first.

* The first failed `check` event saves `detail.retry` with the recommended
  action, recovery count and history digest. Resume uses that decision.
  Check the actual `handoff` and `dispatch` events to see who ran.
* `recovery_recorded` on a queue receipt marks eligible evidence, including
  a repeated observation. The separate `.spool/recovery/outcomes.json`
  keeps up to 512 local rows of digests, counts and outcomes. It keeps
  the first result per task and target within a matching scope.
* Missing or unreadable history leaves the usual order in place. A failed
  history write can set `recovery_write_failed` without replaying a call.

Run `cargo test --locked --test recovery` to exercise the switch, loss of
confidence, corrupted history and eligibility checks with local workers.

### Compare the two modes offline

Use a local build and Git to run the same five tasks in two temporary
pools. The scripted writers disagree on how many whole calls a balance
can fund. An independent check verifies each result.

```sh
cargo build --locked
python3 examples/recovery.py target/debug/spool
```

Both pools run two training tasks and spend six units on them. The last
three tasks use new inputs. The final task allows only two attempts.

| Mode | Verified on the last three tasks | Dispatch units on those tasks |
| --- | ---: | ---: |
| `--all-in` | 2 of 3 | 8 |
| `--all-in --learn` | 3 of 3 | 6 |

These results demonstrate the routing rule with scripted workers. Live
workers may recover on their own, or a different writer may also fail.

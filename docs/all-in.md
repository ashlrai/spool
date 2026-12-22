# All-in routing

Give Spool a backlog of useful engineering jobs and let it draw down
expiring allowances across enabled accounts. All-in mode sets the target
reserve to zero. It favors the earliest effective deadline and can
move a paused edit to another writer. It stops when there is no eligible
work. It never generates filler requests to hit a percentage.

Use accounts with provider-side hard stops for this mode. **All-in grants
permission to use enabled subscription and credit workers and SSH peers.**
They may receive the mission's selected files, review notes and prior edits.
A general `api` group still requires `--allow api`. Spool neither buys
credits nor changes provider settings. It cannot verify an account's billing
agreement, force a provider to stop billing, or determine how much one
request will consume in advance.

For a hard-stop subscription that regains capacity between resets, use
[`--rolling-return ID`](usage.md#repeated-returns-within-one-reset-period)
to confirm each return independently. Two fresh collector readings must
cover the period's local charges before any more jobs can use the window.

## Set up a coordinator

One machine owns the pool and its ledger. Start with the CLI accounts
you've signed in to and the dashboard windows you can verify.

```sh
spool init work --all-in --track codex,grok,claude-web,duet,openai,anthropic --connect codex
cd work
spool usage --refresh --pace --table
spool plan mission.json --all-in --live
```

* `init` works offline. `--track` installs measurement. `--connect` enables
  selected tracked workers on this machine. It accepts `codex`, [`agy`](providers.md#google-antigravity-cli),
  `claude`, `fable`, `grok` and `glm` in a comma-separated list. GLM
  requires [a specific plan model](providers.md#connect-a-glm-coding-plan). For automated
  [Claude Code usage](providers.md#claude-code-with-a-weekly-plan), select
  `claude-cli` or `claude-cli-dual`. Connecting Fable also requires tracking
  `fable`. Use `codex-dual` for a two-window
  account. Select `claude` for status-line events or `claude-web` for
  an account with a visible weekly meter. A signed-in browser does not
  establish CLI sign-in.
* Set up [background tabs](browser.md) for the dashboard accounts.
  Configure additional [workers](providers.md), [machines](three-macs.md)
  or model-specific windows in the pool before preparing that reader.
  Check that every applicable allowance constrains the corresponding
  workers and all aliases share one account group. Keep API keys out of
  pool files. Tracking a grant alone never enables an API worker.
* Fresh all-in templates budget 10,000 units per fully available observed
  window, one unit per call. This makes even the last 0.01% eligible.
  The cumulative ceiling for a monitored group is 4,294,967,295 units so
  the five-call starter cap won't stop later periods. The meter can reduce
  available capacity faster than the unit estimate. Adjust worker units for
  expensive calls. Existing pools retain their configured limits.
* `plan` previews eligibility from the current ledger. `--live` also
  probes worker prerequisites. Neither option runs a model task. Check
  which files your mission shares and its resource allowlist. Include
  enough budget to pay for a stopped worker and a successor.

## Accept work throughout a shift

Start a [queue consumer](queue.md) from the pool directory. Other agents
can add trusted missions during the next eight hours. Completed jobs
remain available for patch export.

```sh
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

Add [`--recover-window ID`](usage.md#confirm-returned-subscription-capacity)
for each hard-stop subscription meter that can regain capacity before reset.
Use [`spool queue stop --checkpoint`](queue.md#control-a-shift) to finish
reserved calls and save unfinished work for the next shift.

Run [discovery](discovery.md) alongside the consumer to feed it reproducible
failures within a fixed lifetime budget. In a second terminal use `spool queue status` to inspect work and
`spool queue stop` to finish active jobs and exit. If jobs remain paused,
start another shift with the same flags when capacity returns.

## Run a fixed batch

A batch lists independent missions. This example uses the tiny generated
repair. Replace it with your own [trusted missions](protocol.md) before
starting a production queue.

```sh
cat > jobs.json <<'JSON'
{"version":1,"jobs":[{"id":"slots","mission":"mission.json"}]}
JSON
spool batch jobs.json --id night --all-in --live --plan
spool batch jobs.json --id night --all-in --live --jobs 3 --wait-seconds 28800
spool status night-slots
spool trace night-slots
spool patch mission.json --id night-slots
```

Execution refreshes CLI collectors automatically. The controller checks the
shared ledger during waits and wakes when new capacity fits. The eight-hour
example bounds cumulative waiting. Running jobs have separate timeouts.
Planning projects initial routes. A handoff can cost additional units within
each mission's hard budget. Verified results stay in separate candidate
directories until reviewed.

Resume an interrupted or paused batch with the same files, pool, mode and ID.

```sh
spool batch jobs.json --id night --all-in --live --resume --wait-seconds 28800
```

For one mission use `spool run mission.json --id fix --all-in --live`
and `spool resume mission.json --id fix --all-in --live`. Explicit action
pins and fixed experiments keep their original scope. Use automatic routing
for all-in jobs. A finished run never gains a new dispatch on resume.

## Which account goes first

All-in routing compares the [effective deadlines](usage.md#plan-the-next-hour)
of eligible actions. A nearly empty weekly allowance can make a short
reset irrelevant. A hard expiry still takes priority if it comes sooner.
At the same deadline, Spool favors routes that use included subscriptions
or credits. It then considers the default, cost and action ID.

For otherwise equivalent solo routes of the same billing class, unit
cost and attempt limit, a larger target for the next hour can break
the tie. At equal targets a model that draws on an additional window
ending then gets priority. A queued job that needs a specific worker can
still change placement. With `--learn`, an agent that is
[more than twice as slow](queue.md#learn-who-delivers-sooner) as the best
one goes after the others, even if its allowance resets sooner. The targets
never limit throughput or authorize new work.

After a reader finishes or a writer confirms a stop, Spool rechecks
collectors when another eligible writer shares the charged allowance.
It also rechecks affected accounts after a failed verification when
there is budget for another attempt. A failed reading blocks the
affected route. Passive meters need their own updates. These checks
leave completed replies and existing charges intact.

Before sending a job, [preview a writer quota stop](queue.md#preview-a-writer-quota-stop)
with `spool plan mission.json --all-in --forecast --live`. The preview
checks which backup writers fit after paying for the first dispatch.

## What a handoff preserves

The initial action remains in `action`. The latest responding writer and
handoff count are in `writer` and `handoffs`. Use `trace` for each actual
dispatch. Spool counts a handoff when it reserves the successor. A failed
health check or a competing claim for the last slot adds no handoff.
If the successor never confirms a reply, the receipt keeps the previous
responding writer, or `null` if there was none. The handoff count and
reserved units remain visible through uncertainty and settlement.
Review briefs, previous proposals and verifier hints stay in the
private run checkpoint. Only approved hints and context that fit the next
worker's input limit can travel with a request. Spool never forwards account
credentials or provider session state.

1. The controller reserves the worker under a file lock. It rechecks the
   group, all windows, slots, health, mission budget and resource allowlist.
2. When a worker confirms a quota stop, the call stays charged. Every alias
   of its group pauses until the earliest applicable deadline. A missing,
   stale or disabled deadline contributes a five-minute fallback so a
   short window expiring during a call cannot strand a worker for a week.
   Longer pauses already recorded on the group remain in force. A fresh observed window is still
   required after a reset. Inspect `groups.ID.paused_until` in `spool usage`.
3. Another authorized writer can take over the same verification attempt.
   A backup team must require the same reader IDs in the same order. Each
   reader must have replied on this attempt and the complete set of briefs
   must fit. A solo successor receives as many whole optional briefs as fit,
   in reader order. The handoff event records the completed and forwarded
   counts. The original team's mandatory reviews and approved hints stay intact.
   A verifier rejection can start the next budgeted attempt. Temporary
   capacity shortages can return `paused`. If no affordable authorized
   action can fit the required context on a running attempt, the trace
   records `context_exhausted` and the job fails. A job also fails with
   `capacity_exhausted` if every otherwise viable route exceeds a
   cumulative account cap, runs past account expiry or lacks enough
   one-time grant units. Spool counts only unfinished work and combines
   charges across workers sharing a grant. A depleted renewable window,
   busy slot or offline backup can still recover.
4. A lost connection or any response without reliable completion evidence leaves an
   `uncertain` reservation. Spool won't repeat the call. Confirm that all
   workers have stopped before using the [settlement procedure](protocol.md).
   No alternate writer can evade a mission limit.

For example, use these two actions in a pool with resources named
`review`, `primary` and `backup`. Each writer requires a review.

```json
{
  "team": {"readers": ["review"], "writer": "primary"},
  "next": {"readers": ["review"], "writer": "backup"}
}
```

If `primary` confirms a quota stop after `review` finishes, `backup` can
use that same review. With one unit per worker the attempt costs three
units. If the verifier rejects the edit, the next attempt requires a
fresh review. A paused run keeps its original action and completed
replies across restarts. Set up both actions before submitting the job.

With [literal replacements](providers.md#send-small-edits), a confirmed
but unusable edit can also pass to a different eligible writer. The
dispatch stays charged. The rejected writer is skipped for that attempt,
including on resume. Spool skips outstanding reviews for the rejected
writer's team on that attempt, preserving the budget for a successor.
Other writers on the same account can still work.

After a failed solo attempt, Spool compares the latest checked files
with earlier failures. If one writer has failed twice on those exact
bytes, even on nonconsecutive attempts, it prefers an eligible solo
writer who has yet to fail on those bytes. For example, after A, A and B
produce the same failure, C gets the next opportunity if it costs no
more units per call than B. The comparison uses the whole file snapshot.
Writer IDs can point to the same model.

Without a fresh writer at that cost, Spool still prefers switching away
from two consecutive identical failures by the same writer when a
different writer fits at that cost. Otherwise the usual order applies.
This adds no attempts or budget. Team actions retain their required
reviews. In the queue, [learning from past handoffs](queue.md#learn-when-to-switch-writers)
can move the switch to attempt two.

## Implement a quota-aware worker

A trusted adapter that has stopped with no successful result may exit
**75** and print a single JSON object on stdout, at most 256 bytes.

```json
{"version":1,"status":"quota_paused"}
```

A writer that confirms completion but cannot apply a well-formed edit may
instead exit **65** with `{"version":1,"status":"edit_rejected"}` under
the same size limit. Use this only for a definite local rejection. It
does not signal quota exhaustion. Readers cannot issue it.

A trusted writer may also report **66** with
`{"version":1,"status":"proposal_rejected"}` after a completed turn
whose generated text cannot be used as a proposal. This keeps the charge
and skips the writer for that attempt, like exit 65. The bundled
[Claude and GLM adapter](providers.md#confirm-writer-completion) requires
an explicit opt-in and a validated stream. A worker that cannot establish
completion must leave the call uncertain.

A trusted writer that has ended its own process, and any helpers it
started, may report **68** with `{"version":1,"status":"worker_stopped"}`
when the call left no usable answer: the command failed, or ran past its
deadline and was closed. The charge stays, and another writer takes over.
The bundled adapter does this for Codex, Grok, Devin and Antigravity with
`--stop-events`, and reports 66 when one of them finishes with an answer
that isn't a proposal. Use it for workers that have no tools, where
asking someone else can't repeat a side effect. If a remote computer
drops off the network, nobody can make that report, so the call stays
uncertain.

Both the terminal code and the exact object fields are required. A model
reply containing this text cannot trigger a handoff by itself. Report a
quota pause only from a definitive provider signal. Do not turn free-form
errors, tool output or timeouts into a pause.

The bundled fixed-origin HTTP workers recognize HTTP 429. It can be a
temporary rate limit, so a pause can outlast a short throttle. The optional
Claude Code and GLM `--quota-events` mode checks the
[structured terminal result](https://code.claude.com/docs/en/agent-sdk/typescript#sdkresultmessage)
and requires corroborating evidence of a rate limit without successful
work. Older CLIs may lack this evidence. Other CLI routes rely on
pre-dispatch quota readings and conservative recovery on ambiguous exits.

## Diagnose an uncertain response

A worker can exit **70** with a diagnostic. This example records a
disagreement between the assistant text and the terminal response.

```json
{"version":1,"status":"uncertain","stage":"text_mismatch"}
```

Spool accepts only `deadline`, `transport`, `stream_decode`, `session`,
`init_policy`, `event_shape`, `terminal`, `text_mismatch`, `usage`,
`proposal_json`, `proposal_shape`, `reply_size` and the following
more specific event labels.

| Check | Fixed labels |
| --- | --- |
| Stream structure | `event_kind`, `event_system_status`, `event_system_other`, `event_retry`, `event_rate_status` |
| Parent and error fields | `event_parent_missing`, `event_parent`, `event_error_flags` |
| Reply identity and content | `event_message_id`, `event_message_shape`, `event_block_kind`, `event_block_payload`, `event_empty_text` |

No event body, provider field values or session identifiers are copied
into a diagnostic. The unknown event records elapsed milliseconds for that worker. Inspect `stage` on the
held job, or use `spool trace q-JOB` for per-worker events. The diagnostic
cannot authorize a retry, handoff, refund or settlement. Missing or
malformed evidence leaves the reservation held.

# Ask a leader about your fleet

A leader is a writer you choose for one conversation turn. Ask why work
has paused, which allowance is about to expire, or what to check next.
Spool supplies a snapshot of the pool and queue. The answer can suggest
a next step. The command never executes that suggestion.

## Send a question

Use a [configured pool](providers.md) with a model that can answer
questions. The rule-based workers from `spool up` only solve demo tasks.
Run these examples beside the pool or add `--pool PATH`. Replace the
worker names with IDs from your own pool.

First inspect the current state. This command reads local data only.

```sh
spool status --table
```

With a local model named `local`, send a JSON object on stdin.

```sh
printf '%s\n' '{"version":1,"message":"Which jobs need attention?"}' |
  spool lead --id lead-1 --resource local --live
```

For a second turn, include any context you want the writer to see.
This example authorizes [all-in routing](all-in.md), which can spend
subscription and promotional capacity and use approved remote peers.
Choose only workers you trust with the message, history and fleet data.

```sh
spool lead --id lead-2 --resource codex,claude,local --all-in --live --budget 3 <<'JSON'
{
  "version": 1,
  "message": "Which resource should we use first, and why?",
  "history": [
    {"role":"user","text":"We have two verified repairs to review."},
    {"role":"assistant","text":"The queue is otherwise idle."}
  ]
}
JSON
```

Use a fresh run ID per turn. Keep the `q-` prefix for the queue. The
request accepts up to 16 optional history entries. Each message or
history text needs 1–8,192 UTF-8 bytes of nonblank text. The complete
input limit is 64 KiB. The encoded request, including the snapshot,
also has to fit the worker's context limit.

## Ask about one team message

With [team sharing](team.md) enabled, review a pending message before
sending it to the leader. For example, a teammate might report a test
failure after reviewing a Slack reply.

In the desktop app, open **Resources → Shared memory → Local mailbox**.
Open the answer and choose **Ask leader about this**. Review the message,
the named workers and your question before selecting **Send to leader**.
A handoff can have a different writer from the teammate who received
the request. The review shows which worker wrote the answer.

If the team changes, choose **Review again** to check the same message
without losing your question. Only **Send to leader** submits the request.
A retry in this view keeps the original turn ID. If a response goes
missing, check leader history before starting another question. The
desktop excludes these turns from automatic history on later questions
because the answer may quote the selected message.

The CLI accepts the same review through a message reference.

```sh
spool team status
spool team read --kind message --id review-7
```

Use the team `revision` from status and the exact `id`, text `sha256`
and `pool_sha256` from read. Check that both pool hashes match. Replace
the example revision and digest placeholders below with the values you
reviewed. Supply only the reference in `focus`. Spool retrieves the text.

```sh
spool lead --id lead-review-7 --resource local --live <<'JSON'
{
  "version": 1,
  "message": "What should we verify before changing the scheduler?",
  "focus": {
    "id": "review-7",
    "revision": 23,
    "sha256": "<message text SHA-256>",
    "pool_sha256": "<pool SHA-256>"
  }
}
JSON
```

Choose an unacknowledged local handoff to `leader` from the operator,
a registered worker or a local MCP member. You can also choose a local
MCP reply or a verified worker reply to `operator`. Spool rechecks the
worker's completion against the original request and checked answer.
External messages, forwarded copies, outbound threads and queue-linked
requests are ineligible. A teammate's local answer to a reviewed
[Slack copy](bus.md#share-one-reply-with-an-mcp-teammate) is eligible.
Review its text for quotes or sensitive material before sharing it.

The writer sees one complete `request.json.focus` object with local
`id`, `from`, `to`, `at`, `text` and `untrusted: true`. A reply includes
`reply_to`. A thread originating in a reviewed Slack copy also includes
`reply_to_external_copy: true`. Spool omits parent and other inbox
bodies, reference hashes and the team revision. Ranked project notes
and the network summary may still be included. If the complete message
cannot fit, choose a writer with more context.

On a new turn, a changed team revision requires a fresh review. Resume
keeps the original content even if unrelated notes have changed. Before
another call Spool checks sharing, the pending message, its source
thread and the writer audience again. Asking the leader never
acknowledges mail, posts a reply or updates project memory.

## Who can answer

* Pass 1–16 distinct worker IDs in order of preference. Each worker
  needs a solo action. The first eligible one gets the turn.
* Spool checks grants, context, slots, timers, the ledger and the turn
  budget. Add `--live` to require successful read-only probes. A probe
  alone cannot prove that a provider will accept a call.
* `--all-in` checks collectors for potential writers on your list.
  It can hand off a confirmed quota stop to another approved solo writer.
  The normal [handoff rules](all-in.md) order the remaining choices.
  Metered API workers require `--allow api` even in all-in mode.
* `--budget` limits total dispatch units including handoffs. The default
  sums the cost of one call per listed worker and one more call at
  the highest listed cost, capped at the maximum 32-bit unsigned integer.
  Every dispatched call counts, including a quota stop. A successful
  answer ends the turn immediately.

## Keep subscription recovery in sync

The leader checks only relevant sources before dispatch. For example, a
turn restricted to a local model with no quota windows leaves an unrelated
subscription's pending return check untouched. Every selected collector
still returns all its windows together. Other fleet rows use cached data.
Use `spool status --refresh` for a separate full-pool refresh.

If the queue is [confirming returned capacity](usage.md#confirm-returned-subscription-capacity),
give the leader the same polling options. A plain poll of the same
collector interrupts a pending pair. For example, in a pool tracking
a Codex subscription as `codex-primary`, use

```sh
printf '%s\n' '{"version":1,"message":"Which allowances have returned?"}' |
  spool lead --id lead-3 --resource codex,local --all-in --live \
    --rolling-return codex-primary
```

`spool status` lists eligible subscription window IDs in `recovery_windows`
without contacting providers. Repeat `--rolling-return ID` per window, or use
`--recover-window ID` for one return per period. Both require `--all-in`.
They apply to the current poll and do not change which workers may see your
question. Repeat them on a paused continuation if that collector should
still confirm returns. A completed turn needs no poll.

## What the writer receives

The selected writer receives only three synthetic files. `request.json`
holds your question and any supplied history. `fleet.json` contains a
pre-dispatch snapshot with queue counts, pending reservations, enabled
worker and group IDs, billing classes, eligibility, capacity targets,
quota windows and timestamps. It includes up to 64 workers and 64 windows
and counts omitted rows. It excludes commands, host aliases, environment
variables, job contents, file paths and earlier conversations. An
unavailable reading has no percentage. An eligible worker can still fail
a live probe.

When [team sharing](team.md) is enabled, `fleet.json` can also carry
`project_context`. This gives the leader a bounded set of ranked project
notes, up to four pending handoffs addressed to the leader and a
[network summary](bus.md) with route activity and shared
computers. Notes include text, so check their audience before a live turn.
The network summary excludes transport destinations, host aliases and
message bodies. It counts a shared computer once and distinguishes reported
access from a measurement. A delivery receipt records a transport event.
It cannot tell you whether someone has read a message.

Only `answer.json` is writable. The worker uses its usual
[reply protocol](protocol.md). The built-in checker accepts a nonblank
plain-text answer up to 8,192 UTF-8 bytes and one action name.
**Verified means the reply passed these format checks.** Review
recommendations against the current fleet before acting on them.

## Read or continue a turn

The command prints a single JSON object. An example successful reply is

```json
{"version":1,"id":"lead-2","status":"verified","writer":"codex","units":1,"handoffs":0,"answer":"Check the earliest reset in Usage.","action":"usage"}
```

Focused turns also include `"focus":{"id":"review-7","from":"qa"}`
in the local result and history. The source body stays out of this
metadata. An answer may quote its source.

An action is one of `none`, `status`, `queue`, `agents`, `usage`, `changes`,
`refresh`, `pause`, `resume`, `checkpoint` or `drain`. Render the answer as
untrusted text. Treat the action as a suggestion for a separate, explicit
UI control. Never evaluate the answer as a command.

For any other result, `answer` and `action` are null. Inspect the turn
before retrying a failed command.

```sh
spool status lead-2
spool trace lead-2
spool lead --id lead-2 --resume --all-in --live
```

Resume uses the original question, history, snapshot, worker list and
budget. It reads no stdin. Use the same pool, Spool executable path and
permission flags, including `--allow`, `--live` and `--all-in`. A paused
turn can continue once capacity returns. A completed turn returns the
checked answer without another model call. A failed format check ends
the turn. An uncertain dispatch keeps its reservation and cannot be
replayed. Follow [recovery guidance](all-in.md#diagnose-an-uncertain-response)
before settling it.

Keep `.spool/runs/ID/` private. It contains the request, snapshot and
worker replies. Status and trace omit the conversation text. A fresh
question starts with no history unless you supply it.

## Restore recent turns

History is read-only. It runs no collectors, probes, workers or verifiers.
It cannot be combined with dispatch options. The default lists up to 25
turns, newest first. Set `--limit` to a value from 1 to 100.

```sh
spool lead --history
spool lead --history --limit 10 --include-text
```

The version 1 result contains `turns` and an `unreadable` count. Each turn
includes `id`, `at` (last event in Unix seconds), `status`, `writer`,
`units`, `handoffs`, `action` and `resume`. Only `--include-text` adds the current
turn's `message` and `answer`. It omits the supplied prior conversation.
An unverified turn has no answer or suggested action.

History is scoped to the current pool revision. Ordinary missions and
other revisions stay out of the feed. Spool checks the saved plan and
the binding to the original request, grants and resources. It checks
completed receipts for changes and rechecks verified answer files. A
damaged turn contributes to `unreadable` without exposing its contents.
These local consistency checks assume you control the state directory.

An `interrupted` turn has no active coordinator and no unresolved call.
Review status and use `lead --resume` with the original flags to continue
it. Opening the history alone cannot restart work.

For a paused or interrupted turn, `resume` can supply the original flags,
for example `{"allIn":true,"live":true}`. This requires the current
executable to match the saved mission and no extra `--allow` grants.
Otherwise `resume` is null. Spool rechecks the saved inputs, permissions
and any outstanding reservation when you explicitly continue the turn.
Desktop can resume live turns with matching all-in settings. For other
turns, use the original CLI installation and permissions.

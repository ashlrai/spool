# Use Spool from your own program

This page is for programs and agents that give Spool work, and for workers you
write yourself. Files go in as JSON, and a pipe gets one JSON object back:

```sh
spool up spool-demo
cd spool-demo
spool plan next/mission.json --policy trial/active.json
spool run next/mission.json --id another --policy trial/active.json
spool status another
spool patch next/mission.json --id another
```

The plan starts nothing. The run works on copies, so your files stay as they are.
The patch is an ordinary Git diff. Spool refuses it once those
files change. All of this needs no account.

`spool schema KIND` prints the exact form of a `pool`, `mission`, `batch`, `plan`,
`discovery`, `improvement`, `checks`, `experiment`, `cycle`, `policy`,
`observation`, `browser`, `request` or `reply`. `spool schema map` prints the words of
the [map](map.md).

## How commands answer

- Every command takes `--pool PATH`. Without it, it uses `pool.json` in this
  folder. What Spool remembers about a pool is in `.spool` beside that file. Use
  one folder for an account: a copy of it would count the same plan again.
- In a pipe a command prints one JSON object, and in a terminal text for people.
  `--json` prints the JSON there too. Pass it if you are an agent whose shell is a
  terminal. There `spool trace RUN` and `usage --watch` print one object per line. Where a
  command has `--table`, it prints the text in a pipe. `spool docs` and `spool changelog`
  print Markdown there, and JSON only with `--json`.
- A report that grows with the work is short. It has what is open and the last 20 that
  ended, without fields that have no value. `older` counts the rest and `more` says how
  to get it. A program that needs everything passes `--all`.
- An error in a pipe is one JSON object on standard error. After a wrong command or
  option, `closest`, `example` and `help` say what to type instead. `docs` is the command
  that prints the page about it. Help is always text.
- An option you can repeat also takes a list, as in `check --only unit,lint`. Only
  options for files and `--hint` do not, because a comma can be part of those.
- 0 means the command did its work. Read `status` for the result, because the
  queue answers 0 even when a job failed. 1 means failed, blocked, paused,
  interrupted, given up or uncertain. 2 means an error. `run` and `resume` also
  end with 2 when a call broke off and its agent may still work.

## The mission

One job, with everything needed to do it and to judge it:

```json
{
  "version": 1,
  "family": "math",
  "root": ".",
  "goal": "mean([]) should return 0. Keep every other result.",
  "files": ["mean.py"],
  "writable": ["mean.py"],
  "verify": ["python3", "-c", "from mean import mean; assert mean([]) == 0 and mean([1, 3]) == 2"],
  "timeout_ms": 600000,
  "budget": 4,
  "attempts": 2
}
```

`timeout_ms` and `attempts` may be missing, and so may each field below that is not here.

| Field | What it says |
| --- | --- |
| `family` | A name for this kind of job. Spool learns per family who is good at it |
| `root` | Where the files are, from the mission file. `run` and `plan` refuse one with `..`, because a mission that comes with somebody else's project could lead out of it that way. An absolute path works |
| `files` | What the agent gets: up to 512 text files of 2 MiB together, also after the change. No links, no `.git`. They have to exist, so make an empty one for a new file |
| `writable` | Which of them it may change or delete |
| `verify` | The command that decides. It runs in a fresh copy of the files and can start those that are programs. 0 is a pass, 1 a wrong answer, anything else an error that [stops the job](queue.md#when-a-job-does-not-get-done) |
| `verify_files` | Absolute paths of other files the check reads. If one changes, the job stops |
| `timeout_ms` | The most one agent call or one check may take, up to an hour. Ten minutes without it. A bundled worker stops its agent a little earlier, to say how it went |
| `budget` | Units this job may spend in all. A call costs one unless the pool says more. One that the provider refused with 75 at once does not count |
| `attempts` | How often to try, 1 to 8. One without it. An attempt in which nobody gave a usable answer counts too |
| `allow_resources` | Only these workers may do it |
| `public` | With `true`, an account that [shares its traffic](providers.md#an-account-that-shares-its-traffic) may see the files. GitHub has to say too that everybody can read the repository |
| `requires` | Only workers with these `capabilities` may do it |
| `guards` | Up to 32 more checks. All have to pass, and no agent sees their output |

The check has to fail before anyone starts. If it already passes, the job ends as
`already_passing` and costs nothing.

A check is a program with your rights. It gets `PATH`, a temp folder and fresh files
it must not change, [the way to the internet](providers.md#behind-a-web-proxy), no other
variables, and no sandbox unless [your pool names one](sandbox.md). In [a loop of improvements](improve.md#checks) the tests
also get what the project's `checks.json` names.

## The pool

Who can do the work, and whose account pays. `spool init`
[writes one](providers.md). The smallest:

```json
{
  "version": 1,
  "groups": {"laptop": {"billing": "local", "slots": 1}},
  "resources": {
    "small": {"group": "laptop", "command": ["/opt/tools/my-worker"], "units": 1, "context_bytes": 32768}
  },
  "actions": {"solo": {"writer": "small"}},
  "default": "solo"
}
```

- A **group** is one account. `billing` is `local`, `subscription`, `credit` or
  `api`. `slots` says how many calls may run at once, and
  [sometimes one more](usage.md#more-at-once-before-it-is-lost), and `limit` how many units
  it may spend in all. It does not start over with a new week. Left out, only the provider
  sets one. `windows` names the [limits that start over](usage.md#limits-of-your-own).
  `expires_at` ends it. With
  `"spare": false`, a local model gets jobs [like a plan](all-in.md#models-of-your-own).
  `"shared": true` marks an account whose [maker keeps what it
  gets](providers.md#an-account-that-shares-its-traffic).
- A **resource** is one worker. It gets `PATH`, [a temp folder of its
  own](storage.md#what-no-longer-piles-up), [the way to the
  internet](providers.md#behind-a-web-proxy) and the variables that `env` lists by name. All
  others are withheld. `host` runs it on [another computer](three-macs.md). `apps`
  lists the [Mac apps](hands.md) it may use.
  `disabled` switches it off. `spool pool --off WORKER` only gives it no new jobs,
  until `spool pool --on WORKER`. A call that already runs finishes, the leader may
  still ask it, and the file stays as it is.
- An **action** is a way to do a job: one writer, and up to 16 `readers` that look
  first, at the same time, and tell the writer what they found. `max_attempts`
  lowers the attempts of the mission.
- `check_inside` puts every check in [a sandbox](sandbox.md). `storage` names the folders in
  which Spool [may delete caches](storage.md#let-more-go). `checks` names the computers that
  [may run checks](checks.md#use-another-computer) for this one.

Everything but `local` needs your permission on each command: `--allow
subscription`, `credit`, `api` or `ssh`. [`--all-in`](all-in.md) stands for all of
these except `api`.

Who gets a job? `--action ID` names it. `--policy FILE` picks by family,
until `pool.json` changes. `--planner` asks the program under `planner` in the pool,
which reads `family` and `goal` and answers `{"action": "ID"}`. None of these goes
with `--all-in`. Otherwise Spool takes the plan whose limit starts over first,
then the default, then the cheapest. A [local model](all-in.md#models-of-your-own) only
gets what no plan can take. A choice you made is never replaced.

## Settle an uncertain call

When the connection to another computer breaks, or Spool itself is killed in the
middle of a call, the agent may still be working. The job is then `uncertain`. Spool
keeps the call reserved, which takes up one of the account's `slots`, and asks nobody
else to do the same work.

That ends by itself: on this computer when the agent has ended, and elsewhere a minute
after the time that the call had. This is `timeout_ms`, or the `--timeout` of the
worker if that is longer. An agent on this computer that still works then is ended. If
the shift is gone, every worker elsewhere said `ends` and none here still runs, the
next shift ends a leftover `ssh` and the place comes back a minute later. Where it
cannot tell which `ssh` that was, the call keeps its time. It also does if the `ssh` is
gone already, as after a power cut: nobody told the worker that, so it may go on. The
job stays `uncertain` meanwhile, and its place is kept until the moment that
`spool queue status ID` and `spool status RUN` name as `until`, in seconds since 1970.
The units of the call stay spent.

To free the account sooner, look at the computer and at the provider and end the
agent if it still runs. Then tell Spool:

```sh
spool settle RUN --workers-stopped
```

For a job in the queue, `RUN` is `q-` and its ID. This gives the run up for good.
Never delete `.spool` to get there.

A run that is paused or was cut off goes on with `spool resume MISSION --id RUN`
and the same permissions, a job in the queue while `spool queue work` runs. Both use
the answers they already have.

## Write a worker

A worker is any program. It reads one request from standard input:

```json
{
  "version": 1, "role": "writer", "goal": "Fix double.",
  "files": {"double.py": "def double(x): return x + 2\n"},
  "writable": ["double.py"],
  "briefs": ["Multiplication works for zero and negative inputs."],
  "feedback": "", "timeout_ms": 600000
}
```

It prints one reply and exits with 0:

```json
{"brief": "Use multiplication.", "edits": {"double.py": "def double(x): return x * 2\n"}}
```

A writer returns whole files, and `null` for one that should go. A reader returns a
brief and `"edits": {}`. Spool
cuts a brief at 4,096 bytes and refuses fields it does not know. `tokens` is
optional. The request has to fit in the worker's `context_bytes`, and both sides
in 2 MiB. Spool's own worker with [`--project`](providers.md#let-an-agent-use-its-own-tools)
tells its agent only the names of the files, so what they hold does not count there for
`context_bytes`. It alone also gets `attempts`, with the edits of each proposal that the
checks turned down, and [`unfinished`](#when-there-is-no-answer). After `timeout_ms` Spool
ends the worker. Stop before that, end your agent and say so.

A writer that finds nothing to change returns `"edits": {}` too, and says why in its brief.
That is no proposal, so another one is asked. Spool keeps what it said.

A brief can end with [a question for the operator](inbox.md#let-an-agent-ask). A writer
that asks may return no edits. The job then waits, and the answer comes with the goal of the
next request. Spool sets `SPOOL_WORKER=1` for each worker. Pass it on to your agent, because
whoever has it cannot answer for a person.

### When there is no answer

With `--all-in`, another worker takes over after these exit codes, except 70. Each
needs the matching object on standard output, with nothing else in it:

| Code | Output | Say it only when |
| --- | --- | --- |
| 75 | `{"version":1,"status":"quota_paused"}` | The provider refused the call because the plan is used up. The account rests |
| 65 | `{"version":1,"status":"edit_rejected"}` | The answer is complete, but its edits do not fit the files |
| 66 | `{"version":1,"status":"proposal_rejected"}` | The answer is over, but it is not a proposal |
| 68 | `{"version":1,"status":"worker_stopped","stage":"deadline"}` | The worker ended its agent and every helper, and there is no answer |
| 67 | `{"version":1,"status":"dispatch_declined"}` | Only for the bundled Devin worker: it stopped before it asked |
| 70 | `{"version":1,"status":"uncertain","stage":"transport"}` | The agent may still run, and ends within `timeout_ms`. The call [stays reserved](#settle-an-uncertain-call) until then |

Without `--all-in`, 75 pauses the job. After 65 and 66 its next attempt begins, or the job
fails if that was the last one. Without `attempts` there is only one. After 68 the job is
`held` as soon as nobody is left to ask, and its attempt does not count. It goes on when any
agent answers again, or after ten minutes, and each further wait is twice as long, up to two
hours. `until` in its status is that moment. A job in the queue does so by itself, sooner with
`spool queue retry ID`. While somebody else could be back sooner, it is `paused` instead, and
goes on with whoever comes first. Continue a single run with `spool resume MISSION --id RUN`
from then on. The units of each call stay spent, except where nothing was sent, see
`no_connection` below. A call that ended with 75 before its agent had used anything takes
nothing of the `budget` of its job.

- `stage` is optional and tells people where it got stuck: `deadline`, `setup`,
  `transport`, `session`, `usage`, `reply_size`, `signed_out`, when somebody has to sign in
  again or change the key, `no_model`, when the provider does not offer the model to this
  account, `no_connection`, when the request never got out, or `no_answer`, when a model
  ended its turn without a word, or without a look at the project that it was to work on.
  With 66 it says why there is no proposal:
  `reply_size`, when the answer was cut off at the limit of its length, `context`, when the
  request and the answer did not fit into the context of the model, or `refused`, when the
  model did not want to answer. The next attempt is told so.
- With 75, `resets_at` may say in Unix seconds when the limit starts over. The account then
  rests until that moment, and without it for five minutes. With `"of":"model"` only the model
  of this worker has reached a limit. Then only this worker rests.
- If the request had the field `unfinished`, 75 and 68 may also say `"unfinished":{"src/a.rs":"…"}`,
  with what each file that the worker changed looked like when it had to stop, and `null` for one
  that it deleted. Then the object may be up to 2 MiB. Nobody takes this for an answer, and no
  check runs on it. Spool keeps it until a writer answers, and the next one gets it in its own
  `unfinished`, a list with the last one at the end.
- With 68 and `signed_out` nobody worked on the job. So that call takes nothing of the
  `budget`, and the attempt goes on with the next agent. If nobody else can take over, the job
  is `paused` with the reason `signed_out` until somebody has signed in. Spool tries the worker
  again after a minute. If it still says so, [your inbox](inbox.md) asks you to sign in, and
  from then on Spool tries it once an hour.
- With 68 and `no_model` nobody worked on the job either, so that call takes nothing of the
  `budget`. Name another model in the command of the worker.
- With 68 and `no_connection` nobody has the request. So that call takes nothing of the
  `budget` and nothing of the `limit` and the windows of its account. The job waits like one
  whose call broke off, and its status says why. Say it only when you connect to the server
  yourself and that failed. A connection that breaks later is `transport`, because somebody
  may have read the request and be paid for it.
- Any other end counts like 68, and a reply that cannot be used, such as one without
  edits, like 66. `why` in the trace names the exit code or what was wrong.
- A worker that starts its agent on another computer has to say 70 whenever it cannot
  tell whether that agent has ended. For a worker with a `host`, Spool does this itself:
  1 and codes above 127 can come from a broken connection, so there they count like 70.
- An error text of a model is no proof that a plan is used up. Never turn one into 75.

### Tell what a call is doing

Spool sets `LC_SPOOL_TRACE=1` for a request. A worker can then print each step on
standard error, one JSON object per line, for [others to
follow](live.md#follow-a-call-step-by-step). Other lines are ignored.

```json
{"n":4,"kind":"testing","at":31200,"target":"cargo test"}
{"n":4,"kind":"testing","at":31200,"end":96400,"target":"cargo test","failed":true}
```

- `n` counts from 1. A later line with the same number replaces the first one, so
  print a step when it starts and again when it ends.
- `kind` is `thinking`, `replying`, `reading`, `searching`, `editing`, `command`,
  `testing` or `waiting`.
- `at` and `end` are milliseconds from the start of the worker. Print the first line
  at once, because Spool sets its clock by it.
- `target` names a file or program in up to 160 characters. Leave out arguments, text
  and code. Spool takes out the keys that it gave this worker.
- `failed`, `tokens`, `undone` and `digest` are optional. `undone` marks an edit that
  put back what was there. `digest` is up to 16 hex digits and tells apart commands
  with the same `target`. Send one with `reading` too if `target` names a program and
  not a file, so that two files do not count as one that was read again.
- `ends` in the first line says that the worker ends its agent within a minute once
  nobody reads its output any more. Spool then frees the account of a cancelled job
  sooner. Leave it out if the agent can go on alone.

One more line tells what the call has used so far, with a row for each model. Print it
again when there is more. The last one counts, also if the call is stopped.

```json
{"used":[{"model":"gpt-6.3-astra","fast":true,"input":18211,"cached":96512,"output":2210,"thinking":1300}]}
```

- `input`, `cached`, `written` and `output` count tokens: new input, input from the
  cache, input written to it, and all that the model said. No token is in two of them.
- `written_long` is the part of `written` that the cache keeps for longer, and
  `thinking` the part of `output` that was thinking.
- `requests` says how many requests that took, if you know it.
- Leave out what you do not know. A row without `model` counts for the [model of the
  call](#say-which-model-does-the-work). If nobody knows that one either, there is no
  [price](analytics.md#see-what-it-costs).

Somebody waits for an answer of the [leader](lead.md#see-it-work). For such a request
Spool also sets `LC_SPOOL_TEXT=1`, and a worker can print what the model thinks and says,
piece by piece. `text` is the reply itself, in which Spool finds the answer. For any other
request these lines are ignored.

```json
{"thought":"Two jobs wait for "}
{"thought":"the same file."}
{"text":"{\"brief\":\"\",\"edits\":{\"answer.json\":\"{\\\"answer\\\":\\\"Two jobs"}
```

A line holds up to 1,023 bytes. After 2,000 steps or 1 MiB the call is marked
`truncated` and the other steps are dropped. SSH servers on macOS, Debian and Ubuntu accept
this variable. Where one does not, only the whole call is timed.

### Say which model does the work

A line without `n` says what the call works with, so that every view can name the model
in full. Each part is optional, and a later line adds to the ones before it.

```json
{"from":"tool","model":"gpt-6.3-astra","effort":"xhigh","fast":true}
```

- `from` is `tool` when the program behind the worker said it during this call, and
  `settings` when it stands in settings that this call really uses.
- `model` and `effort` are the maker's own words. Leave out what you only expect.

Spool reads `--model` and `--effort` from the command itself. What was said comes first,
then the command, then the settings, then what the tool's own list has as the default,
then the default that the maker documents. A model whose maker names no default has none.
The record of a call keeps `model`, `effort` and `fast`. It has them from the start, as the
worker had them last, until a line of this call says something else. Under `uses`,
`spool status` has the words for people beside the exact ID: for each worker what it works
with now, and for each job what its writer worked with when it answered last. A job with a
running call has them under `calling`, for each worker in it. So a job keeps its model when
the worker gets another one. One from before Spool wrote that down has none.

Where somebody [chose a model](lead.md#choose-a-model) for one call, Spool puts `--model`,
`--effort` and `--fast` at the end of the command, in place of those that were in it. A
worker that does not know them has to refuse.

### Say whether it is ready

With `"probe": true` in the pool, `--live` runs the same command with `--probe` at
the end and an empty input. It has five seconds, or 15 on another computer, and must start no
work. A worker
without it gets nothing to do under `--live`. If a worker on another computer says nothing
at all, a shift gives out the next jobs without waiting for it, and asks it again beside the
work every 30 seconds.

```json
{"version": 1, "state": "available", "evidence": "worker_ready"}
```

| `state` | `evidence` |
| --- | --- |
| `available` | `worker_ready`, `model_listed`, `cli_present`, `settings_present` |
| `unavailable` | `worker_unavailable`, `model_missing`, `server_unreachable`, `cli_missing`, `signed_out`, `settings_missing`, `workspace_invalid`, `project_invalid`, `sandbox_missing`, `placeholder` |
| `unknown` | `inventory_unknown` |

Only the first gets work. `spool doctor --all-in --live` asks every worker that is
switched on. With `SPOOL_MODELS` in its environment, a worker can add `models`, the
[list of what its tool offers](usage.md#your-own-source), if that costs nothing.

## Tell the next attempt what failed

Agents never see the output of a check, because it can hold secrets or answers.
Say what they may know in the mission:

```json
{"verify_hints": {"empty": "An empty list must give 0.", "full": "An exact fit is valid."}}
```

On exit 1 the check prints which of them apply, up to four:

```json
{"version": 1, "failed": ["empty"]}
```

The next attempt gets that text and the last edits, long ones as a diff. For a check
you cannot change, `verify_failure_line` names one exact line of its standard
output that stands for a single hint. Exit 1 without that line is an error. Python's
`unittest` writes to standard error.

## Give work from a program

`spool queue add` takes jobs while others run. [The queue](queue.md) explains the
rest. To submit only what you looked at, check first and pass on what you saw:

```sh
spool queue inspect mission.json
spool queue add mission.json --id fix-42 --expect-input HASH --expect-pool HASH --expect-definition HASH
```

Adding the same job again answers `"duplicate": true` and does nothing. A different
job under the same ID is refused.

`spool queue patch ID --json` gives the new text of each changed file instead of a
diff, and `null` for one that is gone. Treat it as untrusted input.

## Compare ways of working

Is a team worth its price? An experiment gives the jobs under `train` to every
action, picks the best one per family and then compares it with the old choice on the
jobs under `test`:

```sh
spool experiment experiment.json --out trial-2 --incumbent trial/active.json
```

For each family, the new choice wins only if it solves more, or as much for fewer units,
and loses nothing that was solved before. The result for `--policy` is `active.json` in
the new folder. `spool cycle` runs several such rounds and then uses the winner on real
work. Both spend units on every action, and neither takes `--all-in`. Use jobs that
nobody has seen, and keep variants of one job on the same side.

If either breaks off, or a plan has no room for a while, give the same command again. It
goes on from there and pays for nothing twice. `spool cycle` answers `paused` then. In a
folder with a `report.json` it has ended.

[How Spool is judged](design.md#is-it-getting-better) tells what such results prove.

A family describes a kind of job, not how hard it is. For a fair comparison,
label examples before seeing the results: deterministic work with a known answer,
bounded changes with their own checks, or open-ended work with uncertain answers.
Keep unknown cases separate. A small task can still need sensitive access or human
approval; those rules do not change with its label. This is an evaluation method,
not a mode Spool automatically infers.

Compare the same held-out inputs and checks, with the same model, effort and
worker version within each arm. Count a verified result once per task per arm.
Include failed attempts and report inconclusive work separately. The experiment
report has units per pair and elapsed time for the whole panel, unless it broke off
in between, not measured per-pair wall time or a provider bill. Do not infer those missing measurements
from units, or infer performance on one kind of work from the overall pass rate.

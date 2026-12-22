# Driving Spool from an agent

Every run uses a trusted pool and a mission. Call `spool schema KIND` for
the machine-readable shapes of `pool`, `mission`, [`plan`](advance.md),
[`discovery`](discovery.md), `request`, `reply`, `policy`,
`batch`, `browser`, `observation`, `experiment` and `cycle`. Runtime checks also enforce cross-field constraints,
file boundaries, eligibility and capacity.

## First request

Run `spool up spool-demo` in a new location, then use its generated files.

```sh
cd spool-demo
spool pool
spool plan next/mission.json --policy trial/active.json
spool run next/mission.json --id another --policy trial/active.json
spool status another
spool trace another
```

The default pool is `pool.json`. Pass `--pool PATH` to select another.
`spool pool --off WORKER` gives a worker no new calls and `--on WORKER` gives
it calls again. A call that already runs finishes. The choice is kept in the
state folder, so the pool file does not change. A worker that the pool file
disables can only be enabled there.
In a pipe, a command prints one JSON object. In a terminal it prints text for
people, and `--json` prints the JSON there too. Pass it if you are an agent
whose shell is a terminal. Trace emits one JSON object per event, and
each `dispatch` has its [calls and their steps](live.md#follow-a-call-step-by-step).
`usage --watch` emits one object per poll. Add `--table` for text in a pipe.
`usage --pace` adds [worker and action estimates](usage.md#plan-the-next-hour)
and a [joint hourly allocation](usage.md#combine-shared-allowances) in `pace.mix`.
An all-in `plan` and its saved plan event include `pace` for the selected
action. `next_reset` remains the earliest clock change across all its
windows. Use `pace.spend_by` for the effective routing deadline.
Patch prints a Git diff and may contain private source.
Exit 0 indicates command success. Check a run's `status` before using it.
Exit 1 indicates a failed, blocked, paused, uncertain or abandoned result. Exit 2 indicates
a usage, admission, transport or infrastructure error. Inspect status after
an error. A worker may have started. In a pipe every error is a JSON object
on stderr. After a wrong command or option it also names the `closest` right
one, an `example` and the `help` to read. Help itself is always text.
An option that can be repeated also takes a list, as in `check --only unit,lint`.
Options for files and `--hint` do not, because a comma can be part of those.

See [all-in routing](all-in.md) for expiring allowances and automatic
handoff of paused work. Its worker protocol also defines a confirmed
quota stop, distinct from an uncertain dispatch.

Planner decisions, worker replies, readiness probes and verifier
diagnostics must be JSON objects with named fields. A positional array
is invalid even if its values have the expected types. Invalid diagnostics
supply no hints. Invalid replies cannot confirm a dispatch.

## Confirm a Devin writer stopped before launch

The bundled `adapters/worker.py` adapter in `devin` mode accepts
`--allow-remote --devin-included --decline-events`. These flags allow a
trusted subscription writer to report that its plan, model or workspace
check stopped it before it launched the prompt. The adapter must exit
**67** and write this object to stdout within 256 bytes, with no extra fields.

```json
{"version":1,"status":"dispatch_declined"}
```

Spool records `dispatch_declined`, retains the local attempt charge and
leaves the account unpaused. All-in runs may transfer the same step to an
eligible writer within the mission budget, reusing compatible completed
reviews. A pinned action stays pinned. Analytics counts a rejected attempt.

Reader responses, other commands, mismatched codes, malformed objects,
timeouts and provider output after launch cannot certify this stop.
Inspect an uncertain reservation before continuing. See the
[Devin setup guide](devin.md) for the included and preview checks.

## Submit jobs incrementally

Use the [queue](queue.md) for independent producers and one coordinator.
Pass `--pool PATH` on each invocation. The default is `pool.json`.

1. `queue inspect MISSION` returns `version`, `input_sha256`, `pool_sha256`
   and `definition_sha256` without executing the mission or writing state.
2. `queue add MISSION --id ID --priority 10 --expect-input HASH --expect-pool HASH --expect-definition HASH`
   checks the corresponding pins before publication. All three pins are
   optional. Use lowercase IDs up to 94 characters and priority 0–255
   (default 0). An unchanged repeat returns `accepted=true` and
   `duplicate=true`. Conflicting submissions fail. The run ID is `q-ID`.
3. `queue work` drains or listens. Its JSON report includes `finished` for
   this invocation, `skipped` reasons and the queue summary. Successful
   queue commands exit zero even if some jobs failed. Check each job.
4. `queue status [ID]` returns all receipts or one job. Look for
   `queued`, `blocked`, `running`, `paused`, `interrupted`, `held`,
   `uncertain`, `abandoned`, `failed`, `cancelled`, `already_passing`
   or `verified`. Inspect `reason`, `pending` and `units`. A held reservation
   may also carry a [diagnostic stage](all-in.md#diagnose-an-uncertain-response).
   Use
   `queue patch ID` only after `verified`. Reserve IDs prefixed with
   `q-` for the queue. Resume bound jobs through `queue work`.
   An all-in queue plan can include [placement evidence](queue.md#how-jobs-share-the-fleet)
   under `detail.placement` when the scheduler evaluates competing jobs.

[`queue discover PROFILE --id ID`](discovery.md) checks individual targets
or complete missions and submits reproduced findings. To combine discovery
and execution, pass `--discover PROFILE --campaign ID` to `queue work`.
The consumer also accepts other compatible jobs. Reserve job names matching `find-` plus
64 hex digits for this command. Inspect `counts`, per-target `items` and
`added` in its JSON result. `jobs` and `granted_units` are lifetime totals
for the campaign. `--plan` runs trusted checks without queue writes.

## Batch independent repairs

From the offline demo directory, reuse the learned policy for three jobs.

```sh
cat > jobs.json <<'JSON'
{"version":1,"jobs":[
  {"id":"slots","mission":"slot-packs/mission.json"},
  {"id":"limit","mission":"fair-limit/mission.json"},
  {"id":"finish","mission":"finish-time/mission.json"}
]}
JSON
spool batch jobs.json --id review --policy trial/active.json --plan
spool batch jobs.json --id review --policy trial/active.json --jobs 3
spool status review-finish
spool patch finish-time/mission.json --id review-finish
```

Each job gets its own snapshot and candidate. Mission paths resolve from
the batch file. The 1–128 jobs must have distinct IDs, including on a
case-insensitive filesystem. Joined IDs are at most 96 characters. The
combined source limit is 64 MiB. There are no implicit dependencies or merges.

Omit `--policy` to use automatic routing. An individual job may pin
`"action":"peer-1"` when there is no policy. For a configured fleet, use
`--live --allow ssh` to check workers and authorize transport. Only grant
additional billing classes for work you are willing to send and fund.

* `--plan` reports projected waves without reserving capacity or creating
  files. It accounts for affordable retries. Baseline passes, early success,
  other coordinators and moving limits can change the actual schedule.
* `--jobs` bounds concurrent missions from 1 to 16, default 3. Each wave
  packs eligible jobs in manifest order. Busy jobs do not hold up later
  work. Readers finish before their writer. A wave reserves only the peak
  projected slots for those two stages. Actual dispatches recheck capacity.
* `--refresh` runs [usage collectors](usage.md) before placement and again
  between waves after 60 seconds. `--wait-seconds N` permits up to N seconds
  of cumulative waiting for unstarted or confirmed paused work, up to seven days. During
  capacity waits, Spool checks the local ledger when it changes and every second, and
  retries placement when a previously blocked action fits. Other retries
  occur at minute intervals and at the end of the wait. This keeps provider
  polling separate from rapid local checks. Both options require execution
  mode. A waiting batch never replays an uncertain dispatch.
* Results stay in manifest order. Inspect `.spool/batches/ID/report.json`
  and the individual run records. A batch can contain verified patches
  even when another job failed. Each child uses `ID-JOB` for `status`,
  `trace`, `settle` and `patch`.
* Repeat the batch command with `--resume` and fresh grants to continue.
  Pool, policy, live mode, manifest, mission snapshots and verifier
  dependencies must match. Completed jobs are checked without another call.
  Unresolved dispatches stay held. Missing child receipts after recorded
  intent require investigation. Never delete the ledger to clear a block.

## Export a verified patch

Use the same mission and pool directory as the run. The command needs Git
on PATH. From the demo directory, export the repair for the second run.

```sh
spool patch next/mission.json --id another > .spool/another.patch
git apply --stat .spool/another.patch
```

The paths in the patch are relative to the mission's source root. Review the
diff before applying it to any checkout. Store it privately, outside the
source files being checked. Shell redirection creates or truncates the output
even on failure. Always check the exit status.

Spool checks the input, verifier and candidate digests, unresolved work,
the failed baseline, the final passing check and the writer's file scope.
It applies the diff in a temporary directory and compares the result with
the verified candidate. Changed inputs or an incomplete record stop export.
The command never calls a worker, reruns the verifier or edits your checkout.

## The inputs

A mission contains a goal and a file allowlist. For example, this repair
expects a trusted, standalone verifier at the path shown.

```json
{
  "version": 1,
  "family": "capacity",
  "goal": "Subtract occupied slots and clamp at zero.",
  "root": ".",
  "files": ["slots.py"],
  "writable": ["slots.py"],
  "verify": ["python3", "-I", "-S", "/opt/fixtures/check_slots.py"],
  "verify_files": ["/opt/fixtures/check_slots.py"],
  "timeout_ms": 120000,
  "budget": 3,
  "attempts": 1
}
```

* The root is relative to the mission file. Select up to 512 regular UTF-8
  files totaling at most 2 MiB. Paths are relative to that root. No symlinks,
  parent traversal or Git metadata. Only existing writable files may change.
  Workers receive all selected files. The request envelope also takes space.
* A verification command runs in a fresh copy of the selected files. It
  must be repeatable. Return 0 for success, 1 for an incorrect answer, and
  another code for an infrastructure error. Declare external scripts and
  fixture data in `verify_files` so their bytes are checked before and after
  verification and on resume. The operator controls executable versions,
  other dependencies and the [sandbox](sandbox.md). Pin them outside writable
  paths.
* A repair requires a failing baseline, a changed snapshot and a passing
  verifier. A passing baseline returns `already_passing` without dispatch.
  Attempts range from 1 to 8. Each retry starts from the same input with
  feedback from the previous rejection. The timeout applies per process.
* Optional `requires` lists capabilities every selected resource must have.
  Optional `allow_resources` restricts the mission to specific resource IDs.
  An empty list permits any otherwise eligible resource.

A minimal pool for a trusted local worker looks like this.

```json
{
  "version": 1,
  "groups": {"laptop": {"billing": "local", "slots": 1, "limit": 20}},
  "resources": {
    "cpu": {
      "command": ["/opt/tools/my-worker"],
      "group": "laptop",
      "units": 1,
      "context_bytes": 32768
    }
  },
  "actions": {"solo": {"writer": "cpu"}},
  "default": "solo"
}
```

An action can also include `"readers": ["reviewer-a", "reviewer-b"]`. Up to
16 distinct readers run concurrently. Their briefs reach a single writer
in the declared order. The cost of each dispatch counts against the mission
budget and the shared group's cumulative limit. Use one coordinator, local
filesystem and pool directory per shared account ledger. Spool does not
coordinate independent state directories.

* `check_inside` names a [sandbox](sandbox.md) as a command, and Spool puts it in
  front of every check and guard. `{dir}` in it is the fresh folder of that check
  and `{seconds}` its time limit. Without it, checks run with all your rights. A
  mission cannot set, change or turn it off.
* A group can set `expires_at` in Unix seconds. A resource can set `disabled`,
  `capabilities`, `env` (environment variable names) or `host` (SSH alias).
  A worker gets PATH, [a temp folder of its own](storage.md#what-no-longer-piles-up)
  and explicitly passed names. SSH workers keep local sign-ins on their own
  host. [See the three-machine setup](three-macs.md).
* `storage` names the folders on each computer in which
  [cleaning may take every cache](storage.md#let-more-go). No job depends on
  it, so `pool_sha256` leaves it out.
* Billing classes are `local`, `subscription`, `credit` and `api`. Nonlocal
  classes need an explicit grant such as `--allow subscription,ssh` for a
  remote subscription. A local API server can itself forward requests.
  Group limits count units until the operator deliberately changes the
  allowance. They do not reset when provider windows roll over.
* [Named windows](usage.md) add group and resource caps. Use `spool usage`
  to inspect them. `run --refresh` polls configured collectors first.
* Automatic placement uses the earliest expiring eligible allowance, then
  the eligible default, then the cheapest eligible action. Pin `--action ID` to prohibit fallback. A `--policy FILE`
  maps families to actions for its exact pool revision. A `--planner`
  invokes the pool's trusted local planner argv with JSON fields `family`
  and `goal` on stdin. It must emit only `{"action":"ID"}`. Explicit choices
  that cannot run fail closed. Planning reserves nothing and cannot guarantee
  dispatch. A handoff that would exceed the configured byte limit needs
  an eligible alternative with enough space.

An optional `guards` list in a mission holds up to 32 additional
`{"verify":["..."],"timeout_ms":5000}` checks. Each runs on fresh files after
the main verifier passes. All guards must pass. Their output stays private,
even when the main verifier supports feedback. Include their dependencies in
`verify_files`. [Dependent repairs](advance.md) populate these automatically.

## Give workers feedback

A trusted verifier can tell the next attempt which checks failed without
forwarding its output. Declare short explanations in the mission. Anyone
allowed to receive the task, including remote readers, can see the selected
text. Keep hidden data and credentials out of these explanations.

```json
{
  "attempts": 2,
  "verify_hints": {
    "empty": "An empty queue must return zero.",
    "full": "An exact fit is valid."
  }
}
```

On exit 1 the verifier may print one JSON object to stdout.

```json
{"version":1,"failed":["full"]}
```

* Choose up to four distinct IDs from at most 32 mission entries. Use
  identifiers of 1–96 ASCII letters, digits, underscores or hyphens. Each
  explanation is a nonblank string of at most 448 UTF-8 bytes without
  control characters.
* The message limit is 4,096 bytes. Unknown IDs, duplicates, extra fields,
  unsupported versions or malformed data discard the entire hint selection.
  The result stays rejected. Verifier stdout exceeding the process limit
  of 2 MiB is an infrastructure failure. Exit 0 ignores diagnostics. Other
  exit codes stop the run for investigation.
* The baseline can select hints before the first dispatch. Each rejection
  replaces the selection for the next attempt. A proposal identical to the
  original reuses the baseline result. The private checkpoint saves selected
  IDs alongside the check. The trace exposes only the count. Resume binds the
  mission, including the hint text, to the original run.
* With hints configured, the request's `feedback` is an empty string for
  a baseline with no selection. Otherwise it contains JSON text like
  `{"version":1,"stage":"retry","hints":["An exact fit is valid."]}`.
  The other stage is `baseline`. On retry, the writer can also receive
  `previous_edits`, a map of filenames to rejected text. Spool drops this
  optional field if it would exceed 4,096 bytes of feedback or the worker's
  context limit. Readers receive no previous edits. Without `verify_hints`,
  writers retain the original plain-text feedback protocol.

### Compare retry limits

Two actions can share one writer and differ only in `max_attempts`.

```json
{
  "single": {"writer":"local","max_attempts":1},
  "retry": {"writer":"local","max_attempts":2}
}
```

Put these entries under `actions` in the pool. Set the mission's `attempts`
to 2 and budget for two full attempts. Each retry repeats the reader and
writer stages. The action can lower the mission ceiling, never raise it.
`spool plan` reports the maximum funded attempts and units for the selected
route before shared capacity, health or early success. No units are reserved
by a plan. An experiment checks the worst permitted costs of training and
paired comparisons against the ledger before starting. A concurrent run
can still consume available capacity later.

## Check worker availability

`spool doctor` inspects the pool configuration and capacity ledger offline.
`spool doctor --live` also checks opted-in workers. Supply the same grants
as for dispatch, such as `spool doctor --live --allow ssh,subscription`.
Both start the pool's `check_inside` once and report under `checks` whether it
works, or that checks run with all your rights.
New `spool init` resources include `"probe": true`. In existing pools, upgrade
each worker first, then add that field to its resource in `pool.json`.

Add `--live` to `up`, `plan`, `run`, `resume`, `experiment` or `cycle` to require
fresh `available` evidence for each worker needed. A missing, malformed,
stale or inconclusive result excludes the worker. Only automatic routing
can fall back from the default to another eligible action. A pinned action,
policy or planner choice cannot silently switch. A successful diagnostic
grants no capacity or permissions. Inspect `observations` in a live plan
and `probe` events in the run trace.

Spool appends `--probe` to the trusted worker command and sends empty stdin.
It runs up to four probes concurrently, with a five-second deadline per
probe. Results stay fresh for 30 seconds measured with a monotonic clock.
Exit zero and print one JSON object of at most 4,096 bytes on stdout.

```json
{"version":1,"state":"available","evidence":"model_listed","billing_class":"local"}
```

| `state` | Accepted `evidence` |
| --- | --- |
| `available` | `model_listed`, `worker_ready`, `cli_present`, `settings_present` |
| `unavailable` | `worker_unavailable`, `model_missing`, `server_unreachable`, `cli_missing`, `signed_out`, `settings_missing`, `workspace_invalid`, `placeholder` |
| `unknown` | `inventory_unknown` |

Optional `billing_class` must match the resource group's billing class.
A `credit` group also accepts `api`. The [bundled probes](providers.md#check-one-worker-without-sending-a-task)
check local prerequisites without calling an external model. Sign-in, quota
and inference success remain unverified. Review custom probe commands before use.

## Write a worker

The controller runs a fixed command in a temporary directory. Read one
UTF-8 JSON request to EOF, then print one JSON reply. All file contents
are strings. A writer might receive this request.

```json
{
  "version": 1, "role": "writer", "goal": "Fix double",
  "files": {"double.py": "def double(x): return x + 2\n"},
  "writable": ["double.py"],
  "briefs": ["Multiplication works for zero and negative inputs."],
  "feedback": ""
}
```

```json
{"brief":"Use multiplication","edits":{"double.py":"def double(x): return x * 2\n"}}
```

A reader receives an empty writable list and returns a nonempty brief with
empty edits. A writer returns full replacements for one or more allowed files.
Briefs are clipped at 4,096 UTF-8 bytes. Requests and replies are each
limited to 2 MiB on the wire. The request must also fit the resource's
`context_bytes` after JSON escaping and before reservation. An
optional integer `tokens` is reported usage. Omit unknown usage.
Trusted workers can report a [terminal quota stop or rejected edit](all-in.md#implement-a-quota-aware-worker)
using a specific exit code and receipt. Spool rejects malformed replies and reads
nothing but steps from stderr. Commands are trusted programs with the operating
system permissions of their user.

### Tell what a call is doing

Spool sets `LC_SPOOL_TRACE=1` when it sends a worker a request. A worker can then
print its steps on stderr while it works, one JSON object per line. Other lines
are ignored.

```json
{"n":4,"kind":"testing","at":31200,"target":"cargo test"}
{"n":4,"kind":"testing","at":31200,"end":96400,"target":"cargo test","failed":true}
```

* `n` starts at 1. A later line with the same number replaces the earlier one,
  so print a step when it starts and again when it ends.
* `kind` is `thinking`, `replying`, `reading`, `searching`, `editing`, `command`,
  `testing` or `waiting`.
* `at` and `end` are milliseconds since the worker started, up to a day. Print
  the first line right away. Spool sets its clock by it.
* `target` is the name of a file or program in up to 160 characters. Leave out
  arguments, text and code. Spool replaces the keys it gave this worker.
* `failed`, `undone`, `tokens` and `digest` are optional. `undone` marks an edit
  that put back what was there. `digest` is up to 16 hex digits that tell apart
  commands with the same target.

A line can have 1,023 bytes. After 2,000 steps or 1 MiB a call is marked
`truncated` and the rest is dropped. SSH servers on macOS, Debian and Ubuntu
accept `LC_*` variables. Where one does not, the call is timed as a whole.

## Recover a run

State lives beside the pool under `.spool/`. The run ID is unique within
that directory. Use letters, digits, underscores and hyphens. Keep run files
private. Checkpoints include worker replies and proposed source. The trace
contains IDs, hashes, resource decisions, usage and check outcomes. In a
`baseline` or `check` event, `sandboxed` says whether that check ran inside the
pool's `check_inside`. It is missing where no check ran and in older runs.

* `spool resume MISSION --id ID` checks the pool, mission, source and
  declared verifier inputs. It reuses committed replies and can retry a
  failed verifier invocation. Include any grants needed for remaining work.
  A run started with `--live` also requires `--live` on resume.
* An uncertain dispatch holds capacity. Check the workers and provider
  records independently. Only after confirming all work has stopped, use
  `spool settle ID --workers-stopped` to abandon that run. Units remain
  charged. A connection closing does not prove the remote job stopped.
* For a verified run, status checks the current contents of the candidate
  directory against the recorded digest. Review that directory separately.
  No command here modifies a source checkout or pushes the candidate.

## Improve over multiple rounds

An experiment names train and test mission paths relative to the experiment
file plus a positive `minimum_per_family` for each split. Every configured
action competes in training, so use a dedicated pool of eligible actions.
A trial may consume real units on **every** action. The export
`train.jsonl` includes goals for [local training](../training/README.md).

```sh
spool experiment experiment.json --out trial-2 --incumbent trial/active.json
```

This command repeats the public demo as a regression check. For a new
decision, use fresh disjoint inputs. The candidate maximizes verified
repairs by family and breaks ties on unit cost. The controller freezes it
before paired confirmation. Promotion needs a strict improvement with no
previously solved case lost. An incomplete comparison cannot activate a
candidate. Keep `incumbent.json` to roll back with `--policy`.

To carry the winner into later rounds, write a cycle file such as this.

```json
{"version":1,"rounds":["batch-1.json","batch-2.json"],"work":["fresh-repair.json"]}
```

Run `spool cycle cycle.json --out results` in a fresh output directory.
Every round consumes the last active policy. The final policy drives the
ordered work list. Spool stops at a failure and retains per-round reports,
policy history and completed work receipts. Repeated file contents across
the curriculum are rejected, including simple renames. Keep related variants
together yourself. The curriculum is finite and supplied by the operator.
Use unique run and output directories for deliberately new work. Repeating
a campaign can issue new calls.

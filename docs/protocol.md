# Driving Spool from an agent

Every run uses a trusted pool and a mission. Call `spool schema KIND` for
the machine-readable shapes of `pool`, `mission`, `request`, `reply`, `policy`,
`experiment` and `cycle`. Runtime checks also enforce cross-field constraints,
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
Normal output is one JSON object. Trace emits one JSON object per event.
Patch prints a Git diff and may contain private source.
Exit 0 indicates command success. Check a run's `status` before using it.
Exit 1 indicates a failed, uncertain or abandoned run. Exit 2 indicates
a usage, admission, transport or infrastructure error. Inspect status after
an error. A worker may have started. Execution errors use JSON on stderr,
while CLI usage errors and help use human-readable text.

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
  other dependencies and sandboxing. Pin them outside writable paths.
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

* A group can set `expires_at` in Unix seconds. A resource can set `disabled`,
  `capabilities`, `env` (environment variable names) or `host` (SSH alias).
  A worker gets PATH and explicitly passed names. SSH workers keep local
  sign-ins on their own host. [See the three-machine setup](three-macs.md).
* Billing classes are `local`, `subscription`, `credit` and `api`. Nonlocal
  classes need an explicit grant such as `--allow subscription,ssh` for a
  remote subscription. A local API server can itself forward requests.
  Group limits count units until the operator deliberately changes the
  allowance. They do not reset when provider windows roll over.
* Without a route override, use the default if eligible, then the cheapest
  eligible action. Pin `--action ID` to prohibit fallback. A `--policy FILE`
  maps families to actions for its exact pool revision. A `--planner`
  invokes the pool's trusted local planner argv with JSON fields `family`
  and `goal` on stdin. It must emit only `{"action":"ID"}`. Explicit choices
  that cannot run fail closed. Planning reserves nothing and cannot guarantee
  dispatch. An actual handoff can exceed the model's configured byte limit.

## Check worker availability

`spool doctor` inspects the pool configuration and capacity ledger offline.
`spool doctor --live` also checks opted-in workers. Supply the same grants
as for dispatch, such as `spool doctor --live --allow ssh,subscription`.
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
| `unavailable` | `worker_unavailable`, `model_missing`, `server_unreachable`, `cli_missing`, `settings_missing`, `workspace_invalid`, `placeholder` |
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
Briefs are clipped at 4,096 UTF-8 bytes and wire replies at 2 MiB are the
maximum. An optional integer `tokens` is reported usage. Omit unknown usage.
Spool ignores stderr and rejects malformed replies. Commands are trusted
programs with the operating system permissions of their user.

## Recover a run

State lives beside the pool under `.spool/`. The run ID is unique within
that directory. Use letters, digits, underscores and hyphens. Keep run files
private. Checkpoints include worker replies and proposed source. The trace
contains IDs, hashes, resource decisions, usage and check outcomes.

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

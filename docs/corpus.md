# Grow a regression suite from verified examples

A worker proposes one short array of integers for a missing case. A local
checker must reproduce the expected result and a nearby control. The
worker never supplies a command, a program or a test verdict.

Spool includes four numerical contracts.

| Contract | What the tests exercise |
| --- | --- |
| [Edges](../examples/discover/edges.py) | Nine reset and rounding boundaries derived from reviewed comparisons and constants in three adapters. Each case checks the boundary and adjacent values. |
| [Usage](../examples/discover/usage_cases.py) | Six Google and Codex cases, including disabled windows, conflicting durations and reset timestamps. The checker calls the real reader on synthetic snapshots. |
| [Returns](../examples/discover/returns.py) | Four cases for [legacy subscription reserves](usage.md#reconcile-an-older-reserve). The Rust test replays each case against the ledger, checks the lower of two readings and spends any returned units before repeating the readings. |
| [Teams](../examples/discover/team_cases.py) | Five scheduling boundaries, including concurrent readers, slot reuse, weighted grants and repeated windows. An independent enumeration checks proposals. A Rust test replays the accepted arrays and controls through real CLI jobs and checks the ledger. |

## Verify the included examples offline

Run from the repository root. These checks use local fixtures only.

```sh
d=examples/discover
for suite in usage team; do
  python3 -I -S "$d/corpus.py" audit "$d/${suite}_cases.py" \
    --seed "$d/${suite}_cases.json"
done
python3 -I -S "$d/corpus.py" audit "$d/edges.py" --seed "$d/edges.json"
python3 -I -S "$d/corpus.py" audit "$d/returns.py" --seed "$d/returns.json"
cargo test --locked --test team_cases --test corpus --test feeds
```

The `corpus` integration test uses two local writers. The first solves
one target and fails another. A second writer completes the missing case.
A fresh run with the collected seeds makes zero calls.

## Prepare and preview

The following examples use your own [pool](queue.md) and an enabled writer
named `local`. Replace that name with a resource in the pool. Use a fresh
private directory. Keep the scripts and their pinned dependencies in place
for the lifetime of the campaign.

```sh
d=examples/discover
pool="$PWD/pool.json"
out=$(mktemp -d)
for suite in usage team; do
  python3 -I -S "$d/corpus.py" prepare "$d/${suite}_cases.py" "$out/$suite" \
    --seed "$d/${suite}_cases.json" --resource local --units 3
  spool --pool "$pool" queue discover "$out/$suite/profile.json" \
    --id "$suite-v1" --plan
done
```

With the included seeds both profiles are clean. To grow your own suite,
start with a subset of valid cases or add new targets to a trusted
contract before preparing the directory. Omitting `--seed` starts empty.
Each missing target gets up to three attempts within `--units`. A fully
covered profile has the one-grant minimum required by discovery. Preview
it again if any inputs change.

## Dispatch and collect

Run only after reviewing the preview and the pool. The consumer serves
the entire queue. The command below authorizes eligible live resources.
Repeat `--resource` during preparation to allow more workers. Use
`--for-seconds` for a timed shift that refills a small backlog. A one-pass
drain may need another pass using the same IDs.

```sh
spool --pool "$pool" queue work --jobs 3 --learn --live --all-in \
  --feed "team-v1=$out/team/profile.json" --feed "usage-v1=$out/usage/profile.json"
python3 -I -S "$d/corpus.py" collect "$d/team_cases.py" "$out/team" \
  --pool "$pool" --id team-v1 --out "$out/team-reviewed.json"
```

Collection checks the prepared files, pins and campaign receipts. It
requests [verified JSON edits](queue.md#consume-verified-edits) and checks
each example again. It refuses to overwrite an existing output. Review
the new seed list and run the tests before incorporating it. The command
does not change source files or commit results.

Exit code 0 means complete coverage. Exit code 1 means targets remain.
With `--partial` the collector can save new verified examples even when
coverage is incomplete. Exit code 2 means a configuration, file or checker
error. No worker receives the raw error.

## Hand remaining failures to another worker

A paused job can resume through the [normal queue](queue.md). For
**terminal failures** you can authorize a new, smaller campaign. In this
example `next` is a different resource in the same pool.

```sh
python3 -I -S "$d/corpus.py" recover "$d/team_cases.py" "$out/team" \
  --pool "$pool" --id team-v1 --resource next
retry="$out/team/recovery"
spool --pool "$pool" queue discover "$retry/profile.json" --id team-v2 --plan
spool --pool "$pool" queue work --feed "team-v2=$retry/profile.json" --all-in --live
python3 -I -S "$d/corpus.py" collect "$d/team_cases.py" "$retry" \
  --pool "$pool" --id team-v2 --out "$out/team-complete.json"
```

Recovery prepares one child directory. It requires every original job
to be verified or failed and have no pending reservation. A wrong campaign,
an unsubmitted target or uncertain work stops recovery. The new grant
defaults to one unit per missing target. Previous charges remain in the
ledger. Reuse the existing child directory and ID to continue that pass.

## Run a bounded recovery pass

`drive` follows a prepared profile while a separate queue consumer runs.
It can refill a small backlog, collect verified cases and submit one
recovery pass. The original mission already handles quota pauses and
in-flight [handoffs](all-in.md#what-a-handoff-preserves). A backup pass
begins once the original batch has no outstanding submissions, active
jobs, blocked jobs or paused jobs. Each failed target must have a matching
receipt and no pending reservation. Held, uncertain, abandoned, cancelled
and already-passing jobs get no new grants. Their names appear under
`isolated`, and the backup receives no file for any unresolved case.
Spool keeps prior charges and outstanding reservations. Recovery of a
sibling cannot settle a held job or turn partial coverage into success.

For example, the edges contract reads approved Python source with
`ast` and recognizes selected clock and balance rules. It checks a
weekly reset at midnight and on either side of the last valid second.
Other cases test leap days, millisecond truncation and fractional credit.
A changed rule shape or disagreement with the reference calculation
requires review. The miner neither scans arbitrary functions nor reads
accounts.

Use the reviewed seeds for routine checks. For a new contract, supply
your current partial seed list. Choose disjoint resources from the same
pool. A backup must be enabled and have a solo action costing one unit.

```sh
d=examples/discover
out=$(mktemp -d)
pool="$PWD/pool.json"
python3 -I -S "$d/corpus.py" prepare "$d/edges.py" "$out/jobs" \
  --seed "$d/edges.json" --resource local --units 2
python3 -I -S "$d/corpus.py" drive "$d/edges.py" "$out/jobs" \
  --pool "$pool" --id edges-v1 --backup next
```

The preview shows `max_units`. With all nine seeds it is zero. With
three uncovered targets, the maximum is nine units, six for the first
pass and up to three for recovery. The following command authorizes that
ceiling. A smaller ceiling than the worst case stops before submission.
Use a unique campaign ID of up to 85 lowercase letters, digits, hyphens
or underscores. Reserve the same ID with the suffix `-recovery` too.

```sh
python3 -I -S "$d/corpus.py" drive "$d/edges.py" "$out/jobs" \
  --pool "$pool" --id edges-v1 --backup next \
  --submit --budget 9 --wait-seconds 600
```

The driver does not start a consumer. Existing consumers may start jobs
immediately. Without a wait it submits at most one batch. The timer
bounds polling and new scans. A scan in progress can finish after it
expires. Repeat the same command with the same directory, ID, workers
and pool to resume. The first authorization writes `drive.json` and
binds the inputs. An interrupted run reuses the same grants.
While waiting, the driver checks queue status and input pins every two
seconds. Progress or a released backlog slot wakes a full check. With
unchanged jobs it repeats the full scan every 30 seconds.

* Exit 0 means `preview` or `complete`. A complete submission saves
  `verified.json` beside `drive.json` without overwriting different data.
  Review it before updating your seed file.
* Exit 1 means work remains. Inspect `status`, `campaign`, `receipts`
  and `prior`. Unresolved jobs end at `held`. A second failure without
  isolated jobs ends at `exhausted`. Use `collect`
  with `--partial` on the active stage to save a partial result.
* Exit 2 means a configuration or verification error, a concurrent
  driver or a changed input. Resolve that locally before resuming.

## Repair a Python test harness

The [maintenance example](../examples/discover/maintain.py) finds
standalone assertions that disappear under `python -O` and direct calls
to `subprocess.run` or `subprocess.check_output` missing a timeout.
Each file that needs decisions gets one job. Workers receive expressions
and command excerpts in the goal. **Inspect the selected files for
private information before sharing them.** The checker never imports
the selected scripts or executes proposed code.

Try a small example in a new private directory. Set `pool` to your
existing pool and replace `local` and `next` with eligible resources.

```sh
d="$PWD/examples/discover"
pool="$PWD/pool.json"
base=$(mktemp -d)
out="$base/review"
printf '%s\n' 'import subprocess' 'def test_resume():' \
  '    result = subprocess.run(["git", "--version"], capture_output=True)' \
  '    assert result.returncode == 0' > "$base/test_resume.py"
python3 -I -S "$d/maintain.py" prepare "$out" test_resume.py \
  --root "$base" --resource local --units 2
python3 -I -S "$d/corpus.py" drive "$out/maintain.py" "$out/jobs" \
  --pool "$pool" --id harness-v1 --backup next
```

Review the goals and resource limits in `"$out/jobs"`. With a
[queue consumer](all-in.md#accept-work-throughout-a-shift) running,
allow two units plus a single backup unit if the first job fails.

```sh
python3 -I -S "$d/corpus.py" drive "$out/maintain.py" "$out/jobs" \
  --pool "$pool" --id harness-v1 --backup next \
  --submit --budget 3 --wait-seconds 600
python3 -I -S "$d/maintain.py" patch "$out" --pool "$pool" --id harness-v1 \
  > "$base/repair.diff"
(cd "$base" && git apply --check --no-index repair.diff)
```

The export checks source hashes, settlement, queue patches and the saved
answers. It inserts diagnostics as quoted literals, preserves existing
message expressions, bounds timeout values and compares syntax trees.
Review the diff for accuracy and run your tests before merging. No source
files change during export. After applying a diff, repeat preparation
with a fresh destination. Clean inputs create no directory or jobs.
For files with only existing assertion messages, skip both driver calls
and run `patch` without a pool or ID.

Use up to 32 explicit, plain relative paths to trusted UTF-8 Python files
with final newlines. Each file can have up to 15 answers. Use simple
single-line assertions and direct subprocess calls. The checker skips
calls with an explicit timeout and does not follow aliases, parse strings
as code or infer runtime bindings. Some unsupported forms stop preparation.
Keep the private directory, checker and source files under your control.

## Define a contract

Only load operator-reviewed Python. A contract runs with local privileges.
Declare `FAMILY`, a `TARGETS` mapping of short names to instructions,
and `evaluate(case)`, which returns a set of covered names. Include local
dependencies in `PINS` as absolute paths. Optionally supply a `RETRY`
mapping of target names to fixed hints for rejected arrays. No checker
output is interpolated into these hints. The checker calls the evaluator
twice and rejects inconsistent results. Raise on an implementation or
checker failure. Return an empty set for an ordinary invalid example.

By default, proposals must fit in 256 bytes of ASCII JSON and contain 1 to
16 integers from 0 through 2147483647. A trusted contract can instead set
`FORMAT = "notes"` to accept 1 to 16 printable ASCII strings in 4096 bytes
of JSON. Each string must contain 1 to 100 characters without surrounding
spaces. Treat all strings as untrusted data. Bound every parameter before using it to size a
loop or allocate memory. Keep credentials, private inputs and billing
controls out of contracts and checkers.

# Grow a regression suite from verified examples

A worker proposes one short array of integers for a missing case. A local
checker must reproduce the expected result and a nearby control. The
worker never supplies a command, a program or a test verdict.

Two contracts ship with Spool.

| Contract | What the tests exercise |
| --- | --- |
| [Usage](../examples/discover/usage_cases.py) | Six Google and Codex cases, including disabled windows, conflicting durations and reset timestamps. The checker calls the real reader on synthetic snapshots. |
| [Teams](../examples/discover/team_cases.py) | Five scheduling boundaries, including concurrent readers, slot reuse, weighted grants and repeated windows. An independent enumeration checks proposals. A Rust test replays the accepted arrays and controls through real CLI jobs and checks the ledger. |

## Verify the included examples offline

Run from the repository root. These checks use local fixtures only.

```sh
d=examples/discover
for suite in usage team; do
  python3 -I -S "$d/corpus.py" audit "$d/${suite}_cases.py" \
    --seed "$d/${suite}_cases.json"
done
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

## Define a contract

Only load operator-reviewed Python. A contract runs with local privileges.
Declare `FAMILY`, a `TARGETS` mapping of short names to instructions,
and `evaluate(case)`, which returns a set of covered names. Include local
dependencies in `PINS` as absolute paths. Optionally supply a `RETRY`
mapping of target names to fixed hints for rejected arrays. No checker
output is interpolated into these hints. The checker calls the evaluator
twice and rejects inconsistent results. Raise on an implementation or
checker failure. Return an empty set for an ordinary invalid example.

Proposals must fit in 256 bytes of ASCII JSON and contain 1 to 16 integers
from 0 through 2147483647. Bound every parameter before using it to size a
loop or allocate memory. Keep credentials, private inputs and billing
controls out of contracts and checkers.

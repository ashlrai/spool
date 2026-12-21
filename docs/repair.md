# Repair one failing check

`spool queue repair` turns one reproducible failure into a [queue job](queue.md).
Choose the files, workers and budget on the command line. Preview is the
default. No mission file or discovery profile is required.

## Try it offline

Start in the Spool checkout with `spool`, Python 3 and Git on your path.
The example fixes a Python assertion that always passes because it tests a
nonempty tuple. A local rule proposes the edit. An independent checker
compares syntax and exact bytes without executing the proposal.

```sh
demo=$(mktemp -d)
python3 examples/discover/prepare.py "$demo/work"
cd "$demo/work"

spool_demo_repair() {
  spool queue repair "$@" \
    --write src/quota.py --pin check.py \
    --resource rule --family assertions --budget 2 \
    --goal 'Keep the condition and message. Remove the tuple parentheses.' \
    --hint 'tuple-assert=Separate the assertion message from the condition.' \
    -- python3 -I -S check.py src/quota.py "$PWD/src/quota.py"
}

spool_demo_repair > preview.json
cat preview.json
spool_demo_repair
```

Both previews should report `finding`, the same `job` and zero
`granted_units`. Only the checker runs. It compares a temporary copy
at `src/quota.py` with the original at the absolute path.

Review the selected files, resources and budget. In the same shell, submit
the exact job from the first preview.

```sh
job=$(python3 -c 'import json, sys; print(json.load(sys.stdin)["job"])' < preview.json)
spool_demo_repair --submit "$job"
```

Expect `queued` and two granted units. Repeating the submission returns
`duplicate`. An active consumer can start immediately. This demo has a
fresh queue, so start the consumer now.

```sh
spool queue work --live --learn
spool queue status "$job"
spool queue patch "$job" > change.patch
git apply --check change.patch
cat change.patch
spool_demo_repair
```

The worker spends one unit to remove the outer parentheses. The original
stays unchanged, so the last preview reports `duplicate` and `verified`.
[Export the patch](protocol.md#export-a-verified-patch) before editing the originals.

## Bring your own check

**Only run a checker you trust.** It runs with your OS permissions even
in preview. Isolate proposed code if the checker executes it. Spool runs
the arguments after `--` directly in a fresh directory.

* Repeat `--write` for files the writer may replace. Use `--context` for
  read-only inputs. Each worker receives both sets. Select up to 512
  UTF-8 files totaling at most 2 MiB.
* Repeat `--pin` for the checker and its data. Keep these files separate
  from worker inputs. An argument matching a pin exactly becomes its
  absolute path. Source and pin paths resolve from `--root` (default `.`).
  `--pool` resolves from the invoking directory.
* List workers with `--resource`, including required readers. At least
  one complete action must fit this list and `--budget`. The budget
  covers handoffs and retries. The default `--attempts` is two.
  **`queue work` serves the whole pool** and rechecks permissions and
  capacity before dispatch.

Exit 0 means success. On a known failure exit 1 and use one format.

* For **plain text**, use `--failure-line 'FAIL quota_check'` to match one
  complete stdout line. Other lines may vary. One optional `--hint ID=TEXT`
  supplies feedback. Otherwise workers receive a generic hint.
* For **JSON**, print only an object such as
  `{"version":1,"failed":["tuple-assert"]}`. Approve each ID with
  `--hint ID=TEXT`. Select one to four distinct IDs in the same order
  on both runs. Workers receive [approved hints](protocol.md#give-workers-feedback).

Spool omits raw checker output from worker requests. Keep the queue private.
It stores the selected files, goal, checker arguments and replies.

A passing preview reports `clean`. A finding must reproduce twice in
fresh directories. Inconsistent failures, missing markers and other exits
yield `check_error` without a job. Check the JSON `state` even on exit 0.

Submission rechecks new work. Preview again if the source, pins, command,
goal, workers, budget or pool change. An overlapping discovery job can
defer submission with `active`. Each repair has its own one-job campaign.
Use a [discovery profile](discovery.md) to
[share retry evidence](queue.md#learn-when-to-switch-writers) across jobs.

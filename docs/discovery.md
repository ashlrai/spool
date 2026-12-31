# Turn failing checks into jobs

You have a check that fails. Spool makes a job of it, with the failing check as the
judge. It can do that once, or look again all night and keep the
[queue](queue.md) busy. Your files stay as they are until you take a patch.

## One failing check

In `spool-home` from [Start](start.md), write a check that knows one mistake and names it
in one line:

```sh
cat > ../my-project/check_mean.py <<'PY'
import sys
sys.path.insert(0, ".")
from mean import mean
try:
    good = mean([]) == 0 and mean([1, 3]) == 2
except ZeroDivisionError:
    good = False
if not good:
    print("FAIL empty list")
    sys.exit(1)
PY
repair() {
  spool queue repair --root ../my-project --write mean.py --pin check_mean.py \
    --resource claude,codex --budget 2 \
    --goal "mean([]) should return 0. Keep every other result." \
    --failure-line "FAIL empty list" "$@" -- python3 check_mean.py
}
repair
```

This is a preview. It runs the check twice in a copy of the files and calls nobody.
The state `finding` means that the failure is real, and `clean` that there is nothing
to do. **Job** names exactly this work. Hand it in with that name, in the same terminal:

```sh
job=$(repair | python3 -c 'import json, sys; print(json.load(sys.stdin)["job"])')
repair --submit "$job"
spool queue work --all-in --live
spool queue patch "$job"
```

- `--write` names files the agent may change, `--context` files it may only read,
  and `--pin` the check and its data, which no agent gets.
- `--resource` names who may do it and see those files. `--budget` is for all tries.
- An agent has two minutes for a call. `--timeout-ms 600000` gives it ten.
- If the files, the check or the pool change in between, look at a new preview.

## Many checks, again and again

Write a [mission](protocol.md#the-mission) for each check, here for the one above. Its
`verify_hints` say what an agent hears when the check [fails](#what-a-check-has-to-do). A
profile lists the missions and how much they may cost together:

```sh
check=$(cd ../my-project && pwd)/check_mean.py
cat > ../my-project/mission.json <<JSON
{"version": 1, "family": "math", "root": ".", "budget": 2,
 "goal": "mean([]) should return 0. Keep every other result.",
 "files": ["mean.py"], "writable": ["mean.py"],
 "verify": ["python3", "$check"], "verify_files": ["$check"],
 "verify_failure_line": "FAIL empty list",
 "verify_hints": {"empty": "An empty list must give 0."}}
JSON
cat > ../my-project/profile.json <<'JSON'
{"version": 1, "missions": ["mission.json"], "max_jobs": 12, "budget": 24, "backlog": 3}
JSON
spool queue discover ../my-project/profile.json --id night --plan
spool queue work --discover ../my-project/profile.json --campaign night \
  --all-in --live --learn --for-seconds 28800
```

`discover` checks everything and hands in nothing. While agents work, `work`
checks every 30 seconds what has changed, and hands in what fails. It serves
the whole queue, not only these jobs.

| Field | What it says |
| --- | --- |
| `missions` | Up to 32 complete [missions](protocol.md#the-mission), from this file |
| `mission` | In place of `missions`: one mission that becomes a job per writable file. In its check, `{file}` stands for the name and `{original}` for the absolute path |
| `max_jobs`, `budget` | The most this campaign may ever hand in, over all restarts. Each job takes its mission's whole `budget` from it, used or not |
| `backlog` | Hand in no more while this many jobs wait or run. Those of this campaign that no agent can take now count too |
| `priority` | As in the queue |

Use the same `--id` or `--campaign` name after a restart, and a new one when you
change the profile, a mission or a check. While all of these and the files stay
the same, a failure is handed in once. `--feed NAME=PROFILE` adds another profile with a
budget of its own. One shift takes up to eight.

Take the results one after the other, also where one changes a file that another one reads.

You may edit the pool meanwhile, also while a shift runs. A campaign goes on with the budget it
has left, as long as the pool leaves it what it began with and allows no more: the same workers,
actions, check settings and accounts, and no higher `limit`. More or fewer `slots`, a lower
`limit` and a new worker on a plan or a model of your own are fine. Any other edit ends the shift
and says what it was. Undo that, or give the campaign a new name.

## What a check has to do

Exit with 0 when all is well. For a mistake it knows, exit with 1 and say which
one, in a way the mission has approved:

- One exact line on standard output, which `verify_failure_line` names, and one entry
  in `verify_hints`. Other output may vary.
- Or nothing but `{"version": 1, "failed": ["empty"]}`, with up to four names from
  `verify_hints`.

A finding counts only if two runs in fresh folders say the same. Anything else is a
`check_error` and makes no job. The agents get the [text of the
hint](protocol.md#tell-the-next-attempt-what-failed) and never the output.

A check runs with your rights, in the preview too. If it runs code that an agent
wrote, give it [a sandbox](sandbox.md).

## Whenever a file changes

`watch.py` lies in your pool's folder. It adds a mission at once, and each time its
files are saved and quiet again:

```sh
python3 -I watch.py --once --spool "$(command -v spool)" --pool pool.json \
  --mission ../my-project/mission.json
```

Leave out `--once` to keep watching, and stop with Ctrl+C. Name more files with
more `--mission`. It needs macOS or Linux. The same state is never added twice. If
you change a mission or its check, look at it and start `watch.py` again.

## Grow a set of examples

An agent can propose missing test cases. In the
[source](https://github.com/ashlrai/spool), `examples/discover` holds trusted checks
for number cases. An agent answers with a short list of numbers and never supplies
code. Each answer is checked again before it joins the set:

```sh
d=examples/discover
python3 -I -S $d/corpus.py audit $d/edges.py --seed $d/edges.json
python3 -I -S $d/corpus.py prepare $d/edges.py target/edges --seed $d/edges.json --resource codex --units 3
```

`audit` tells which cases the set covers. `prepare` writes a profile to be used as
above, with a mission for each case and a budget for the missing ones. This set has
them all. Without `--seed`, `prepare` starts with none. `collect` gathers what
passed, and `recover` prepares a second profile for what failed. `drive` does all of
this within one budget. `python3 $d/corpus.py drive --help` has its options.

# Changes that build on each other

Some work has an order: first the boundary, then the balance that relies on it. A
plan is a list of [missions](protocol.md#the-mission) on the same files. Each one
starts from the checked result of the one before, may go to another agent and may
not break what already works. At the end you get one patch.

For a big task, such as a new feature or a rename in many files, [jobs that depend on each
other](#a-big-task-as-jobs-that-depend-on-each-other) are faster, because those that do not need
each other run at once. If all of it fits into one mission, [add that](queue.md).

## Try it

This needs a copy of the [source](https://github.com/ashlrai/spool) and no account:

```sh
python3 examples/advance/prepare.py target/advance
cd target/advance
spool queue advance plan.json --id bounds --enqueue
spool queue work --live --learn
spool queue status
spool queue advance plan.json --id bounds --patch > bounds.patch
```

**Plans** shows `bounds` as `verified`, with three passed checks for two units, one
for each call. One change made an exact fit pass, the other one a subtraction right.

## Write a plan

```json
{"version": 1, "missions": ["boundary.json", "balance.json", "shape.json"], "budget": 6}
```

- Up to 32 missions, all with the same `root` and `files`. Goals, `writable`,
  attempts and allowed workers may differ.
- A mission whose check already passes costs nothing and is protected from then on.
  Add one for everything that must stay as it is.
- `budget` is for the whole plan. Each job gets its own budget or what is left.
- Missions with [guards](protocol.md#the-mission) of their own are refused, because
  Spool uses that place for the other checks.

Spool runs every check again on the final files before it gives you the patch. What
no check covers, it cannot promise.

## Let the queue do it

```sh
spool queue advance plan.json --id parser --enqueue
```

A running `spool queue work` takes it from there. It hands in the next job when
the last one has passed. Leave the plan and its files where they are, and give
plans that run side by side different files.

| `status` | What it means |
| --- | --- |
| `queued`, `waiting` | It waits for its turn, or for the job in `job`, also when a call of that job broke off. If a check broke or a file could not be read, `failed` says how often in a row, and `again_at` when it is tried again: after a minute, after ten, then each hour. A job that is in line already says which file it is, and goes on as soon as that is back. If `changed` names the pool, no step begins before that is as it was |
| `ready` | Only without `--enqueue`: the next job is not handed in yet, because the time was up or the queue is paused |
| `verified` | Every check passes. Take the patch |
| `already_passing` | There was nothing to do |
| `stopped` | A job failed, is held or was given up. `job` says which one. If it was held, the plan goes on after `spool queue retry` or its answer. If it failed, [send it back](queue.md#send-a-patch-back) under a new ID. Once that passes, it takes the place of the first one, which `instead` names, and the plan goes on. Its cost comes on top of the budget of the plan |
| `budget_exhausted` | What is left does not pay for the next job |
| `no_matching_action` | No worker that is switched on may do the next job |
| `invalid` | A file, a check or the pool changed, or a result does not fit what was there before. If something changed, `changed` names it, and the plan goes on once that is as it was |
| `cancelled` | You ended it with `spool queue cancel-plan parser`. That also cancels a step that waits, and a job that was to take the place of one that failed |

A plan stays with the files, missions and pool it began with, since its checks have passed on
those. If you write in one of its files meanwhile, or give an account in the pool another limit,
no agent begins its next step before that is as it was. A running shift looks every few seconds.
To keep what you changed, put the steps that passed on a branch with `spool queue land
seq-parser-1 seq-parser-2`, and give the rest to a new plan with a new ID. [Your
inbox](inbox.md) says once when a plan cannot go on by itself, and why. To take one step at a
time, use an ID that was never given with `--enqueue`, leave that out and alternate with `spool
queue work`. `--wait-seconds 3600` waits for the jobs and goes on until then.

## A big task as jobs that depend on each other

A plan above does one step at a time. To split a big task into jobs that run at once, write all of
them into one file, up to 32, each with `after`, the jobs that it waits for. An agent can write that
plan. You write which files, checks and budget it may use, as `limits.json`. The plan:

```json
{"version": 1, "jobs": [
  {"id": "new", "family": "code", "goal": "Add minor_units beside cents.",
   "writable": ["money.py"], "check": "money", "budget": 2},
  {"id": "stock", "family": "code", "goal": "Use minor_units in place of cents.",
   "writable": ["stock.py"], "check": "stock", "budget": 2, "after": ["new"]},
  {"id": "orders", "family": "code", "goal": "Use minor_units in place of cents.",
   "writable": ["orders.py"], "check": "orders", "budget": 2, "after": ["new"]},
  {"id": "old", "family": "code", "goal": "Take cents out.",
   "writable": ["money.py"], "check": "gone", "budget": 2, "after": ["stock", "orders"]}]}
```

And the limits:

```json
{"version": 1, "root": "../my-project", "budget": 12, "full_check": "all",
 "files": ["money.py", "stock.py", "orders.py", "test_all.py"],
 "writable": ["money.py", "stock.py", "orders.py"],
 "checks": {"money": ["python3", "-c", "import money; assert money.minor_units('1') == 100"],
            "stock": ["python3", "-c", "import stock; assert stock.minor_units"],
            "orders": ["python3", "-c", "import orders; assert orders.minor_units"],
            "gone": ["python3", "-c", "import money; assert not hasattr(money, 'cents')"],
            "all": ["python3", "-m", "unittest", "test_all"]}}
```

Look at it first, then add all of it:

```sh
spool queue inspect plan.json --limits limits.json
spool queue add plan.json --limits limits.json --id big
```

`inspect` says what each job waits for and what all of them may spend. It refuses a plan that
names a file or a check that the limits do not have, spends more than they allow, or lets two jobs
write one file without one waiting for the other. The last job puts all of it together. It waits
for every other one, gets every file and has to pass your `full_check` beside its own check. Give it
one that fails until it is done, as `gone` does here. A job whose checks pass before anyone began
ends as `already_passing`, and no agent is asked. `add` checks the same. If one of the jobs cannot
be added, none is, and the same command again adds only what is missing.

The jobs are in the queue as `big-new`, `big-stock` and so on. Each starts once [those before it
have passed](queue.md#let-a-job-wait-for-others), from your files with their changes. If one fails,
[send it back](queue.md#send-a-patch-back), and the others go on once that has passed. Once the last
one has passed, this makes a commit of each on a [branch](queue.md#land-finished-changes-together).
Give it in the folder of your pool, as the commands before it:

```sh
spool queue land big-old
```

Files in the limits start at the folder in `root`, which starts at the limits file. `verify_files`,
`timeout_ms`, `allow_resources`, `requires` and `public` can stand there too and mean the same as in
[a mission](protocol.md). A job without `files` gets all of them. If you know the jobs yourself, you can also
[add each with `--after`](queue.md#let-a-job-wait-for-others).

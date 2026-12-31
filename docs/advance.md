# Changes that build on each other

Some work has an order: first the boundary, then the balance that relies on it. A
plan is a list of [missions](protocol.md#the-mission) on the same files. Each one
starts from the checked result of the one before, may go to another agent and may
not break what already works. At the end you get one patch.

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
| `queued`, `waiting` | It waits for its turn, or for the job in `job`, also when a call of that job broke off. If a check broke or a file could not be read, `failed` says how often in a row, and `again_at` when it is tried again: after a minute, after ten, then each hour. A job that is in line already says which file it is, and goes on as soon as that is back |
| `ready` | Only without `--enqueue`: the next job is not handed in yet, because the time was up or the queue is paused |
| `verified` | Every check passes. Take the patch |
| `already_passing` | There was nothing to do |
| `stopped` | A job failed, is held or was given up. `job` says which one. If it was held, the plan goes on after `spool queue retry` or its answer. If it failed, [send it back](queue.md#send-a-patch-back) under a new ID. Once that passes, it takes the place of the first one, which `instead` names, and the plan goes on. Its cost comes on top of the budget of the plan |
| `budget_exhausted` | What is left does not pay for the next job |
| `no_matching_action` | No worker that is switched on may do the next job |
| `invalid` | A file or a check changed, or a result does not fit what was there before. If something changed, `changed` names it, and the plan goes on once that is as it was |
| `cancelled` | You ended it with `spool queue cancel-plan parser` |

A plan stays with the files, missions and pool it began with, since its checks have passed on
those. If you write in one of its files meanwhile, no agent begins its next step before the file
is as it was. A running shift looks every few seconds. To keep what you wrote, put the
steps that passed on a branch with `spool queue land seq-parser-1 seq-parser-2`, and give the
rest to a new plan with a new ID. [Your inbox](inbox.md) says once when a plan cannot go on by
itself, and why. To take one step at a time, use an ID that was
never given with `--enqueue`, leave that out and alternate with `spool queue work`.
`--wait-seconds 3600` waits for the jobs and goes on until then.

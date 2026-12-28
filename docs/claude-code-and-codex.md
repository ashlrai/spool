# Use Claude Code and Codex together

Claude Code and Codex can work on the same project with their separate sign-ins.
Spool puts the workers into one pool, chooses an eligible one for each job, and
lets your project's checks decide whether its answer is usable. You can also have
one agent review what the other wrote.

## One repository, two independent jobs

Suppose a Python project has two known bugs: an empty average raises an error, and
names with spaces produce the wrong URL slug. The corresponding regression tests
already exist and fail for those cases.

| Job | File it may change | Check that must pass |
| --- | --- | --- |
| Fix the empty average | `mean.py` | `python3 -m unittest test_mean` |
| Fix name-to-slug conversion | `slug.py` | `python3 -m unittest test_slug` |

By hand, start Claude Code in one Git worktree and Codex in another, with a separate
branch for each task. Run each check in its own worktree, review the diffs, and run
all the relevant checks again on the combined changes before merging.

With Spool, make two [missions](protocol.md#the-mission), one for each row. Include
the relevant source and test files in each, but make only its own implementation
file writable. Give each mission a goal, its check and a budget. Add them to the
same queue with separate IDs. When you are ready to start the authorized workers,
`--jobs 2` on [queue work](queue.md) limits the shift to two jobs at once; it does
not guarantee that two workers or their allowances are available. You can pin a
worker with `allow_resources`, or let Spool choose from the permitted pool.

Spool works on copies of the named files. It checks each proposed change and records
the result. When a result is verified, you can review its patch. Your checkout is not edited;
separate passing patches still need combined project checks before you merge them.
A handoff can preserve check feedback and the earlier patch as far as they fit, not
the other agent's conversation. See [what a handoff preserves](all-in.md#what-a-handoff-preserves).

## Connect both

[Install Spool](start.md#1-install-it) and sign in to each agent with its own command,
`claude auth login` and `codex login`. Then make a pool:

```sh
spool init spool-home --all-in --track claude-cli,codex --connect claude,codex
cd spool-home
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool usage --refresh
```

The `npm` line installs what reads Claude's usage. The last one shows what is left of
both plans and starts no model. If a row says `unavailable`, [this may be
why](start.md#3-connect-your-agents).

Both agents stay the programs you know, with their own sign-in. Spool starts them and
copies no sign-in.

## Give them a job

A job is a file that says what you want, which files may change and which command proves
it. [Your first job](queue.md#your-first-job) has one to copy. Run this in `spool-home`:

```sh
spool queue add ../my-project/mission.json --id empty-mean
spool queue work --all-in --live
spool queue status empty-mean
spool queue patch empty-mean
```

You need not say who does it. **Why** in the status does:

```text
claude goes first because its allowance resets soonest.
```

If Claude's call has ended and Codex is eligible, the job can move to Codex within its
remaining budget. It can get the last change that was tried and check feedback as far as
they fit, but not Claude's session. A broken-off call that may still be working stays
uncertain instead of being handed over. To keep a job with one worker, add
`"allow_resources": ["codex"]` to its file.

## Let one judge the other

In a [project that improves itself](improve.md), one of them writes a change with a test,
and your checks decide whether it lands. The one on the other account then reads it, and
what it finds wrong is repaired next. If it should read each change before that, [say
so](improve.md#judge-after-or-before). You need an
[`improve.json`](start.md#5-let-them-make-one-change):

```sh
spool improve run improve.json --plan
spool queue work --all-in --live --for-seconds 3600 &
spool improve run improve.json --for-seconds 3600
```

Changes land on the branch `spool/improve`. Your own branch stays as it is.

## Stay in the one you like

You can also keep working in Claude Code or Codex and let it give jobs to the other one.
[Give it the Spool skill](assistants.md) and say which files, which workers and how much.

## Know what it may spend

`--all-in` permits the enabled plans, credits and other computers in your pool, within
the mission's limits and the workers' availability. It does not permit a metered API unless
you add `--allow api`. A provider that sells extra usage may still charge for the call that
crosses the line, so switch that off or set a hard limit first. [What all-in may
spend](all-in.md#what-you-allow) has the whole list.

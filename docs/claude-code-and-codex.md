# Use Claude Code and Codex together

Put both plans into one pool. Spool gives each job to the plan that would lose
something first, lets the other one take over when it is used up, and can have one
judge what the other wrote.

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

If Claude's plan ends in the middle, Codex goes on. It gets the last change that was tried,
but not Claude's session. Give the job a `budget` for one more call than it needs, or it
ends there. To keep a job with one of them, add `"allow_resources": ["codex"]` to its file.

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

`--all-in` uses both plans to their end. It never uses an API that you pay by use, unless you
add `--allow api`. A provider that sells extra usage may still charge for the call that
crosses the line, so switch that off first. [What all-in may
spend](all-in.md#what-you-allow) has the whole list.

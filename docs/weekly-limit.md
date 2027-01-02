# Use up a weekly limit before it resets

What a plan still has when its week starts over is lost. Spool tells you ahead of time how
much that will be, and gives your next jobs to that plan first.

## See what would be lost

In the folder with your [pool](claude-code-and-codex.md#connect-both):

```sh
spool usage --refresh
```

```text
At this pace 20% of Codex's week would expire on Sunday at 10 AM.
```

This starts no model. Below that line, each limit has a row and a sentence of its own.
The forecast goes on as fast as your last day went. One reading tells how fast it went since
the limit started over. If that was less than an hour ago, or less than a twentieth of the
time still ahead, it says that it is too early.

```sh
spool usage --refresh --pace
```

This shows how many calls each worker can still make, and by when.
[Usage and limits](usage.md#what-to-use-first) explains it.

## Give it something to do

Spool never invents work to use up a plan, so it needs jobs. Three things that can wait
for a week with room:

- **What you put off.** Write each one down as [a job](queue.md#your-first-job) with the check
  that proves it: `spool queue add ../my-project/mission.json --id empty-mean`.
- **Checks that fail.** Spool [makes jobs of them](discovery.md).
- **A project that should get better.** [`spool improve`](improve.md) looks for the next
  change itself and stops at the `budget` you set.

Then start the workers, here for eight hours and up to three jobs at a time:

```sh
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

A plan that will have something left goes first, and among those the one that starts over
soonest. One that is used up before its reset anyway comes after them. After the first look that
goes by how fast the plan went since it started over. When all are used up,
the shift waits for the first one to start over and goes on.

## If a limit starts over early

Claude sometimes offers a free reset that ends on a certain day. Spool can [use the week up
first and then take it](usage.md#use-a-free-claude-reset). When a plan gives
capacity back early, Spool [notices by itself](usage.md#when-a-limit-comes-back-early).

## Do not pay by accident

Some plans go on after the limit and charge for it. Spool cannot see your bill. Switch extra
usage off at the provider before you let anything run a plan to its end, and read [what
all-in may spend](all-in.md#what-you-allow).

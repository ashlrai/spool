# Let coding agents work overnight

Give each job a check that proves it, start one shift, and read in the morning what
passed. Your files stay as they are until you take a change.

## Before you go to bed

Write each job down as [a file with a goal and a check](queue.md#your-first-job). The check has
to fail now and pass when the job is done. It has the last word while you sleep, so it is
worth your time. In the folder with your [pool](claude-code-and-codex.md#connect-both):

```sh
spool queue add ../my-project/mission.json --id empty-mean
spool plan ../my-project/mission.json --all-in --live
spool queue work --all-in --live --learn --jobs 3 --for-seconds 28800
```

The second line shows who would get the job and starts no agent. The third one takes jobs
for eight hours, up to three at a time, and then finishes what it began.

Leave a laptop open and plugged in. Spool keeps the computer awake, but outside Linux a
closed lid wins, and an empty battery always does.

## What happens while you sleep

| If | Then |
| --- | --- |
| A change does not pass its check | The next attempt gets that change and [your hint](protocol.md#tell-the-next-attempt-what-failed), as long as `attempts` and `budget` allow |
| A plan is used up | Another agent goes on with the job. If all are used up, the shift waits for the first one to start over |
| An agent hangs | It is ended after `timeout_ms`, and somebody else goes on |
| The disk fills up | Spool [removes what nobody needs](storage.md), and starts no new job until there is room |
| Your terminal closes | The shift ends. [Keep it running](queue.md#keep-it-running) instead |

A check runs with your rights. Put it in [a sandbox](sandbox.md) if you do not trust what an
agent may write.

## In the morning

```sh
spool queue status
spool queue patch empty-mean
spool queue land empty-mean none-mean empty-total --plan
```

The first line lists what is open and the last 20 jobs that ended. `verified` means that the
check failed before and passes now. The second prints one change. The third shows which
finished jobs touch the same files. Without `--plan`, it puts those that also pass
[together](queue.md#land-finished-changes-together) on a branch of their own.

For a job that did not get done, `spool queue status` has the reason, and [this
table](queue.md#when-a-job-does-not-get-done) what to do.

## Every night

```sh
spool service start queue work --all-in --live --learn --jobs 3
spool service stop
```

The first line keeps the workers running, also after a crash or a restart, until the second
one. To let them look for work themselves, add a [project that improves itself](improve.md)
or [checks that fail](discovery.md#many-checks-again-and-again). You can watch and stop all of
it [from your phone](phone.md).


## Commit time

The homepage's larger threaded graph covers 7 PM EST December 22 through
7 AM EST December 23, 2026. Its source is the immutable public
[numbers receipt](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/numbers.json)
and [checked-step receipt](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/verified.tsv),
bound to source [e87ed621](https://github.com/ashlrai/spool/commit/e87ed621e24a2e2729f0724cb1bc44bebac14bd2).
There are 1,423 distinct verified non-merge commits in 301 checked first-parent
landing steps. GitHub's separate PR merge timestamp puts 300 checked PRs in
the window: PR #462's Git landing was 11:58:29 UTC, its GitHub merge 12:02:06 UTC.

A thread groups commits from the same checked step, named attribution lane,
and before/in-window class. Its first point is that group's earliest
recorded Git author timestamp; its last is the actual Git landing time.
These are not agent start/end times, run durations, or handoffs. Thicker
threads represent more named commit participation. Outlined markers mean
no recognized named agent (71 commits), and a double ring marks multi-named
commits (two distinct commits, counted once in the total). Dashed paths
entering from before the window represent 114 commits whose recorded Git
author times precede 7 PM. Their times are not moved or treated as known
session starts. The distinct total is not the sum of overlapping names.
Lane labels: Claude Code, Antigravity, Devin, Grok Build, Cursor, Instinct, Anthropic, GLM (Z.ai), unnamed. The historical static chart spans recorded commit age, not agent run time.

There are 332 such groups, covering 1,425 named/unnamed participations
from 1,423 distinct commits. The separate earlier 35-outcome trace on the
homepage records actual roles and observed times in a different two-hour
window; its 19 landings are not another count of this graph's commits.
See [public numbers](numbers.md) for the checked-commit and attribution rules.


In the earlier trace, Antigravity [fixed a pairing-state bug](https://github.com/ashlrai/spool/commit/5644ec0b5c0289833fb3ae308290e4a3799ce9c9); Spool moved the stalled review to another Mac.

## Observed local work

Jan 1 to 2, 2027. An anonymous frozen sample records 385 finite writer calls on 362 locally verified and landed Spool improvement jobs. The observation runs from 18:52:49 UTC Jan 1 to 06:17:32 UTC Jan 2; the last local landing is 06:25:46 UTC. Bars begin and end at the recorded call times. Sublanes separate overlapping intervals; they do not represent identities. Threads reach each job's recorded local pass and local landing. A dot can combine marks with exactly the same timestamp. Filled violet bars replied; outlined bars stopped or were rejected. The pale green knots indicate local pass, and white/ink marks on the purple rail are local landings.

The portrait close-up follows a continuous 48-call hour, Jan 1 20:16:49 to 21:16:49 UTC, with four recorded provider families. The full overview retains all 385 calls, including the 13 unidentified calls (shown as Other). Claude Code and Grok Bot appear as supporting tool marks, not additional measured lanes. The logo lanes in the whole graph are Antigravity, Codex, Devin, GLM (Z.ai), unidentified. The respective call counts are 151, 143, 68, 10 and 13. Of 385 calls, 378 replied, five stopped and two were rejected. Each selected job was locally verified, not every call. The activity feed was truncated and reported one unreadable record; this is a selected locally landed subset, not all Spool activity. No matching public GitHub merge ancestry is established for this sample. Public checked commits and PRs are the separate Dec 22 to 23 evidence above.

[Sanitized frozen receipt](https://github.com/ashlrai/spool/blob/main/brand/observed-local-spool-work.json) (SHA256 `2ee79a6c4c9577fc06a2eb6107a0d0b33cf0b160e37907de73dc70fa45b8086d`). No original job identifiers, paths, prompts or account names are included.

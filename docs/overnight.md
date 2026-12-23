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

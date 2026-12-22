# See what every agent is doing

Open **Live** in the desktop app. It shows who is working now and on what,
how the last hour went for each agent, and what each finished call led to.
You can watch a fully autonomous shift here without touching it, or press
**Steer** to send a note to the job an agent is working on.

* **Working now** has one card for each open call, with a running timer.
* **The timeline** has one row for each agent. A solid bar is a call that
  passed, a hatched bar is one that did not. Idle time stays empty.
* **What happened** lists results, newest first. Select one to open its job.
* The cup icon counts the computers that Spool is [keeping
  awake](queue.md#keep-computers-awake).

The Overview shows the same cards while agents work. Change the time range to
look back as far as a week.

## Read it from an agent

```sh
spool activity --minutes 60
```

The reply is JSON with one entry for each run and one line for each call:
who made it, in which role, when it started and ended and how it ended. It
holds IDs, times and outcomes. It never holds goals, code, prompts or
replies, so it is safe to pass to a leader or a dashboard. `unreadable`
counts runs whose records could not be read, and `truncated` is true when
older calls were left out.

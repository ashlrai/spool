# See what every agent is doing

Open **Live** in the desktop app. It shows who is working now and on what,
how the last hour went for each agent, and what each finished call led to.
You can watch a fully autonomous shift here without touching it, or press
**Steer** to send a note to the job an agent is working on.

* **Working now** has one card for each open call, with a running timer.
* **The timeline** has one row for each agent. A solid bar is a call that
  passed, a hatched bar is one that did not. Idle time stays empty.
* **What happened** lists results, newest first. Select one to open its job.
* Select a bar, a finished call or the steps button on a card to [follow that
  call](#follow-a-call-step-by-step).
* The cup icon counts the computers that Spool is [keeping
  awake](queue.md#keep-computers-awake).

Home shows the same cards while agents work. Change the time range to
look back as far as a week.

## Follow a call step by step

A trace shows what an agent did in the order it happened: thinking, reading,
searching, editing, running a command, running its own tests, waiting for the
provider and replying. Each row has the file or program and its exact time. The
bar on top shows how all of it splits. A trace grows while the agent works. You
also find it in every job, under **Trace**.

```sh
spool trace q-JOB | jq -c 'select(.event == "dispatch") | .calls[]'
```

Each call has its `worker`, `role`, `outcome`, `elapsed_ms`, reported `tokens`
and `steps`. The `at` and `end` of a step are milliseconds from the start of the
call. `steps` is null for calls from before Spool recorded them and for a worker
that does not tell.

Claude Code, Codex, Grok, Antigravity and [agents that speak the Agent Client
Protocol](providers.md#use-any-other-agent) tell their steps as they go. On Windows
only Antigravity does. Devin, model servers and command line tools that print
only text say nothing until they answer, so their time is one step called
waiting. Spool keeps a kind, times and
the name of a file or program. It never keeps what was said, the arguments of a
command or the content of a file. A [worker of your
own](protocol.md#tell-what-a-call-is-doing) can tell its steps too.

[Where the time goes](analytics.md#see-where-the-time-goes) adds this up.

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

# Let it use everything you have

All-in is one permission: use the plans, credits and computers in my pool as you
see fit, to their end, and pass a job on when one of them runs dry. You give it
with `--all-in`, for one command at a time. A command that you [keep
running](queue.md#keep-it-running) has it until you stop it.

```sh
spool init my-pool --all-in --track claude-cli,codex --connect claude,codex
cd my-pool
spool usage --refresh --table
spool plan mission.json --all-in --live
spool queue work --all-in --live --learn --for-seconds 28800
```

The first command contacts nobody and prints the steps that are left, such as the
`npm` one that Claude's usage needs. The plan shows who would get the job and why the
others would not. Only the last command starts agents, once [the queue](queue.md) has
jobs.

## What you allow

| | |
| --- | --- |
| Plans and credits | Every worker you connected may use its plan or credit grant up to the end |
| Your other computers | Jobs may go to them over SSH |
| Your files | Whoever gets a job gets the files it names, the findings so far and the last change that was tried |
| **Not** an API you pay by use | This still needs `--allow api` |
| **Not** more money | Spool buys nothing and changes no setting at a provider |
| **Not** work for its own sake | Without jobs it asks nobody. It never invents some to use up a plan |

Spool counts calls and reads limits. It cannot see your bill, and it cannot know
beforehand how much of a plan one call will take. A provider that sells extra usage
may charge for the call that crosses the line. **Use accounts that stop by
themselves**, or set a hard limit there before you connect them.

A mission can narrow this down: `allow_resources` names the only workers that may
see its files. An account that [shares its
traffic](providers.md#an-account-that-shares-its-traffic) gets only what is public.

In `spool init`, `--all-in` also sets the limits of the pool. A full week counts as
10,000 units and a call as one, so that even the last hundredth of a percent gets
used. If your calls are large, raise `units` of that worker. Existing pools keep
the limits they have.

## How much it may use

All-in does not have to be everything. One choice holds for the whole pool, and an
account can have its own:

```sh
spool pool --use 80%
spool pool --use claude=50%,codex=leftover
spool pool --use claude=pool
```

| | |
| --- | --- |
| `all` | Everything, to the end. This holds until you choose something else |
| `80%` | Until 80% of a limit is used, by you or by Spool. The last 20% stays yours, in the five hours as in the week |
| `leftover` | Only what would be lost. It begins when [the forecast](usage.md#what-will-be-left) is sure that something is left when the plan starts over, and stops at that reset, or as soon as you use more yourself |
| `pool` | For an account: the same as the pool again |

It counts from the next call on, also for a queue that runs. `--until 18:00` or
`--until 6h` takes it back by itself, and then what you chose without an end holds again.
`spool usage --table` names every account that does not give everything, and in the app it
is in the mode at the bottom left and on the page **Usage**.

A call is not cut off in the middle, so a long one can take a little of your part. If
nobody can read what is left of an account, Spool cannot keep a part of it, and with
`80%` that account gets no work. A model of your own is never held back, and an API key
loses nothing, so with `leftover` it is not used. [The leader](lead.md) still answers you
with `leftover`, because you ask it yourself. A share such as `80%` holds for it too.

## Who gets the next job

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/spools-dark.svg">
  <img src="images/spools.svg" alt="Spools of thread, one for each limit of the plans and credits in the factory that builds Spool. A full spool has all of its limit left, a thin one little, and an empty one shows its bare core. Beside each stands what is left, when it starts over and whether it lasts until then.">
</picture>

1. A plan or credit before [a model of your own](#models-of-your-own).
2. Whoever may have something left when its plan starts over. A plan that is [used up
   before that anyway](usage.md#what-will-be-left) goes after the others, also after
   one that nobody has a number for.
3. Then whoever loses capacity first. A plan does not hurry because its five hours are
   nearly over, if those that follow can use up its week as well. Spool compares what a
   wait would really lose, and shows it with `spool usage --refresh --pace`.
4. Then the default of the pool, then the cheaper way. Someone who costs the same and
   has more to use up in the next hour goes before them.

With `--learn`, an agent that lately [needed more than twice as
long](queue.md#learn-from-results) as the best goes after the others, even if its plan
starts over sooner. There is one exception. If the quick ones are all used up before
their reset anyway, what a [loop of improvements](improve.md) writes goes to a slower one
that would have something left. So the quick ones can do more of what somebody waits for.

A queue looks ahead as well. If the next jobs can only go to A or B, a job that could go
anywhere goes to C.

**Why** in `spool plan` and `spool queue status ID` says in one sentence what decided.
`spool plan` names who would get the job in a queue. If only [the last tenth of a
plan](usage.md#more-at-once-before-it-is-lost) is left for it, that says so. As the queue
does, it reads a limit again if the last reading is too old, and asks an agent whose calls
broke off whether it answers.

You cannot combine `--all-in` with a fixed `--action`, a `--policy` or an
experiment. Those are for when you decide.

### Models of your own

They are there for what your plans leave. A local model gets a job when every plan that
could do it is used up, resting or off. If a plan is only busy, the job waits for it.

On each computer one model works at a time. It gets nothing while that computer runs on its
battery, its memory is short or its processors are 90 percent busy.

A model that has nothing to do should leave the memory. Ollama unloads it after 5 minutes,
and LM Studio after an hour if a request had loaded it. oMLX keeps it until you set an Idle
Timeout. `spool compute` names a server that holds memory without working for two hours.

On a computer with GPUs to spare the opposite can be right. With `"spare": false` in the
group of the model, it gets jobs like a plan, and as many at once as the group has slots.
The same goes for a pool without any plan.

## What a handoff preserves

A job moves to another writer when its agent has used up its plan, ends without an
answer or gives one that cannot be used. The call that ended stays paid. In one attempt
each worker is asked once, and one whose plan is used up before its reset anyway comes
after the others. When nobody is left, the next attempt begins and may ask all of them
again. A worker that is busy is waited for. One that rests, is off or cannot be reached
is waited for only in the last attempt.

A call that broke off does not use up the attempt. If nobody else can take over now, the
job [goes on](protocol.md#when-there-is-no-answer) once an agent answers again, or after ten
minutes, even if another plan that could do it is used up for days. The last call that the
budget pays for is kept for somebody else if one worker broke off twice.

- **It keeps** the findings of the readers, the last change that was tried and the
  hints of the failed check, as far as they fit into the next agent's input. A job
  that began with readers goes to a team with the same ones, or to a writer alone.
- **It leaves behind** sign-ins, sessions and anything else the first agent knew.
- The budget of the job stays what it was. A call that the provider refused takes
  nothing of it. One that broke off does, so give a job enough for one more writer
  than it needs, or it ends when the first one stops.
- An account whose plan is used up rests until its limit starts over. If nobody
  knows when that is, or its last reading says that something is left, Spool asks
  again after five minutes. If only one model has reached a limit of its own,
  the other models of that plan go on.
- In a job without readers, once an agent has failed twice with the same result, a fresh
  writer goes first, if one is as cheap. With `--learn`, what failed its check goes to
  [whoever does best](queue.md#learn-from-results) at such jobs.

Nothing is handed over while an agent may still be working. The job is `uncertain`
until [that agent has ended](protocol.md#settle-an-uncertain-call). If the connection to
it broke, another one is then asked first.

To see beforehand who could take over, and what it would cost:

```sh
spool plan mission.json --all-in --forecast --live
```

**Alternatives** lists each one, with **Reasons** if it does not qualify. Two of them
can still share one limit, so never add them up.

## When a plan refills early

Some plans give capacity back before the week is over. Spool [notices by
itself](usage.md#when-a-limit-comes-back-early) and goes on once two readings agree.

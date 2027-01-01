# Ask what there is and how it goes

`spool map` knows every account, model, computer, agent and job of your pool, how they
hang together and how each did lately. You ask it, an agent asks it and the
[leader](lead.md) asks it, all in the same words.

```sh
spool map
```

That shows everything on one screen: what is left of each account, how busy each
computer is, who works on what, and what the last hour, day and week brought. The app
draws the same on **Home** and in **Resources**:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/map-dark.svg">
  <img src="images/map.svg" alt="A map of the factory that builds Spool. Threads lead from Spool to each computer, from there to accounts and tools such as Antigravity, Devin and Ollama, and on to the models they call. A light runs along each thread that works. A dashed one leads to an account whose limit is used up.">
</picture>

## Ask about one thing

A kind gives a list, a name gives that thing with all that hangs on it, and two names
give the way from one to the other:

```sh
spool map accounts
spool map account:claude
spool map job:first account:claude
```

A name is the kind, a colon and the name that other commands use, such as
`computer:local`. The kind can be left out where the name alone is clear. A job is
found by its ID.

If nothing has that name, Spool says so and names the nearest question that has an
answer.

## Ask for some of them

```sh
spool map jobs --failed --since 1h --by codex
```

| Option | Keeps only |
| --- | --- |
| `--failed` | what failed |
| `--state WORD` | what is in this state |
| `--since TIME` | what changed in this time, such as `30m`, `6h` or `2d` |
| `--by NAME` | what this agent did, or an agent of this account or model |
| `--on COMPUTER` | what runs on this computer |
| `--area AREA` | jobs and changes in this area |
| `--limit N` | the first so many, instead of 20 |

If nothing is in the state that you name, the answer lists the states that there are.

A failed job says why it failed: the check that its change did not pass, or what
stopped the call.

When the calls of an agent break off three times in a row, that is a fault. Agents with
the same reason stand together, and it says what is known of the reason: that it began
when the pool changed, how fast the calls ended and what only these agents share.

```sh
spool map faults
```

## Ask about changes and decisions

A change keeps the name of its job. It can also be found by its recorded full
commit ID. These questions use a change from the `usage` area as an example:

| Question | Command |
| --- | --- |
| Why did it land, who wrote or judged it, and what did the job cost? | `spool map change:improve-main-usage-1` |
| What was repaired in the last day? | `spool map changes --state repaired --since 1d` |
| What was taken back? | `spool map changes --state taken_back` |
| What landed and still has a known fault? | `spool map changes --state faulty` |
| What landed in the last hour? | `spool map changes --state landed --since 1h` |
| What became of what this account wrote? | `spool map changes --by account:plan` |
| What was refused, and why? | `spool map changes --state refused` |
| What was overtaken? | `spool map changes --state overtaken` |
| What changed in this area? | `spool map changes --area usage` |
| What did this job bring? | `spool map job:improve-main-usage-1` |
| What did the leader decide? | `spool map decisions` |
| Does a decision name the job that brought this change? | `spool map change:improve-main-usage-1 decision:turn.1` |

The recent changes come from the progress log of each improvement loop. For what
landed the map also reads the newest 1,000 commits of the project: changes that the
log has forgotten, and what others merged, such as `change:pull-12`, also as one commit.
If a second project has a pull request of that number, its change has the name of the
loop too, as in `change:pull-12-site`. The map knows nobody who wrote those. `back_to` in the answer is the time where that ends, if there is
more. It keeps the recorded state even after a repair: a repaired
change is still `landed`. The separate outcome is `faulty`, `repaired` or
`taken_back`. A repair or reversal counts only after it lands; with
`--state repaired` or `--state taken_back`, `--since` uses when that happened.
`milestone` is there if its `issue` says of which issue and milestone it is a part, as
`Part of #12, milestone 3` does, and the job of the change is still in the queue. The cost, where available, comes
from the writing job's receipt. The leader's decision log says what a step was about, not
whether it caused a change.

## Ask who works and what is left

These name an account, `plan`, and two jobs as an example:

| Question | Command |
| --- | --- |
| Which jobs failed in the last hour, and why? | `spool map jobs --failed --since 1h` |
| What does this job wait for? | `spool map job:waits` |
| What depends on this account? | `spool map account:plan` |
| Which computers does this account need? | `spool map computers --by account:plan` |
| What is left of each account? | `spool map limits` |
| Who works now, and on what? | `spool map agents --state working` |
| What is wrong with the agents now? | `spool map faults` |

## The words

| Kind | What it is |
| --- | --- |
| `change` | What became of a change in the improvement loop. |
| `decision` | A step the leader offered or took. |
| `account` | What pays for the work: a subscription, a credit, a key or a computer of your own. |
| `limit` | What runs out on an account, and when it starts over. |
| `maker` | Who makes a model or sells an account. |
| `model` | What an agent thinks with. |
| `tool` | The program an agent works through. |
| `computer` | Where agents and checks run. |
| `agent` | Who does the work: a model in a tool, on a computer, paid by an account. |
| `job` | A piece of work with a check that says when it is done. |
| `fault` | Something that goes wrong again and again, with its reason as far as it is known. |

| From here | From there | What it means |
| --- | --- | --- |
| brought | brought by | A job brought a change. |
| wrote | written by | An agent wrote a change. |
| judged | judged by | An agent judged a change. |
| repaired | repaired by | A landed change repaired another. |
| took back | taken back by | A landed change reversed another. |
| about | subject of | A leader decision names a job or agent. |
| made | made by | A maker made a model, or sells an account. |
| pays for | paid by | An account pays for the calls of an agent. |
| limits | limited by | A limit holds for an account, or for some of its agents. |
| uses | used by | An agent uses a model and a tool. |
| offers | offered by | A tool lists a model that one can ask for. |
| runs on | runs | An agent runs on a computer. |
| works on | worked on by | An agent works on a job at this moment. |
| did | done by | An agent did a job, well or not. |
| stops | stopped by | A fault keeps an agent from its work. |

`spool schema map` prints them with every fact that a thing can have.

## Where a number comes from

Nothing is kept for the map. Each question reads the records that Spool has anyway, and
each thing says from when it is (`at`) and which record says so (`from`). What is not
known is left out, and never guessed.

The cost is what the tokens cost at API prices, whoever paid. A call without a known
price counts in `unpriced_calls`, so a sum with such calls is too low. The numbers of a
week count jobs that ended in it, also those that `spool run` or `spool batch` did without
a queue. A question to the leader is no job. Jobs of version 0.1.11 or older did not note
what they took. Spool reads the records of the newest 500 of them, and `uncounted_jobs`
says how many are missing in the sums.

## What a model gets to see

The map changes nothing, and most of what it knows stays on this computer. A model gets
only the facts that `spool schema map` marks with `leaves`. It gets no path, no text of
a job, no file name and no message. Another computer has a made-up name for it, such as
`computer:peer-1a2b`, which it can ask about.

`--ask` shows an answer exactly as a model gets it. Several questions go together, and
`--bytes` limits all answers:

```sh
spool map --ask "jobs --failed --since 1h" --ask accounts
```

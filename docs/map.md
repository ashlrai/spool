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
| `--limit N` | the first so many, instead of 20 |

A failed job says why it failed: the check that its change did not pass, or what
stopped the call.

When the calls of an agent break off three times in a row, that is a fault. Agents with
the same reason stand together, and it says what is known of the reason: that it began
when the pool changed, how fast the calls ended and what only these agents share.

```sh
spool map faults
```

## The words

| Kind | What it is |
| --- | --- |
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
week count jobs that ended in it. Jobs of version 0.1.11 or older did not note what they
took. Spool reads the records of the newest 500 of them, and `uncounted_jobs` says how
many are missing in the sums.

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

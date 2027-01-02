# See what your agents achieve

`spool analytics` counts calls, checked results, units and time for each worker,
account and model. It reads the records on this computer and contacts nobody.

```sh
spool analytics --days 30
```

**Workers** near the end answers the usual question. **Verified** out of **Writer runs**
is the share of jobs that a worker brought through the check. The app shows it with
charts, in **Insights → Analytics**.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/analytics-dark.webp">
  <img src="images/analytics.webp" alt="The Analytics page of the app with a made-up factory. Two charts show how many jobs passed on each day and what one costs. Below them a table compares the agents.">
</picture>

| Part | What it holds |
| --- | --- |
| **Workload** | Everything together |
| **Workers**, **Groups**, **Models** | A row for each |
| **Trend** | A row for each day, in UTC. Only with `--all` |
| **Current**, **Previous** | The same calls, split into those with the pool as it is now and those with an earlier version of it |
| **Lead** | Questions to the [leader](lead.md) and the turns it takes by itself, which are in no other row |
| **Way**, **Places** | [What a change waits for](#see-what-a-change-waits-for), and what the agents do meanwhile |
| **Spend** | [What all of it cost](#see-what-it-costs), in tokens and dollars |
| **Coverage** | What could not be read or was left out |

In a row:

- **Runs** counts a job once, however many calls it took, also one that still works or
  waits. A job that two workers had is in both rows, so do not add rows up. One that was
  [split](queue.md) is one job and one change, and what its smaller ones took is its cost.
- **Verified** goes only to the worker whose own change passed. **Checks** counts every
  try that was checked, also those that failed.
- **Handoffs out** were given up by this worker, and **Handoffs in** taken over from
  another one.
- **Units** are Spool's own and not money.
- **Tokens** is the sum of what the calls reported, also those whose answer was no use.
  **Token samples** says how many did.
- **P50** is the usual time of an answered call, and **P95** that of a slow one.

A part in which nothing happened is only named, in the last lines. A narrow terminal leaves
out columns. `--json` has them all, with names such as
`handoffs_out` and `p50_ms`.

Agents get different tasks, so a high share may only mean easy ones. To compare
two ways of working on the same tasks, run an
[experiment](protocol.md#compare-ways-of-working).

Compare verified changes per elapsed hour, per reported token or per estimated
dollar only for comparable work with a common check contract and measured
denominator. Include failed attempts. Report the token samples and coverage;
missing token data is unknown, not zero. If coverage is incomplete, do not
present the partial denominator as a complete rate. Distinguish estimates
from actual provider bills. These comparisons help evaluate workflows and
models, not rank the people using them.

It covers up to 365 days, starts with the newest runs and stops after 10,000 of them.
**Truncated** says when that happened. A run is saved after each of its calls, so a run
last saved more than a day before the first day is not even read.
**Records** counts those that were, also when no call of theirs falls into these days.

The names of your workers, accounts and models are in the report. Goals, code and
replies are not.

## Check a proposed public-run enrollment

This is a draft validator, not enrollment or run collection. Use
`spool analytics --check-run-enrollment` with your selected local pool. It looks
only for the fixed local `.spool/run-enrollment.draft.json` file alongside the
selected pool and checks its fingerprint. Supplied ancestor paths are
canonicalized as in ordinary pool selection; final pool, state and draft opens
do not follow links and are revalidated through directory descriptors. It
creates no factory files, reads no run history, skips automatic upkeep and
contacts nobody in its ordinary path. If you explicitly set the global debug
variable `SPOOL_IO_COUNTS_FILE`, Spool still writes the requested local I/O
report at exit, as for other commands. It is
separate from `--days` and `--all`. On systems where private local file ownership
cannot yet be qualified, it reports unavailable. This first check supports
Linux owner/mode and no-follow file checks only. macOS needs proved extended ACL
checks and Windows needs proved owner-only ACL checks in addition to no-follow
or reparse-point protection; neither has a weaker fallback.

A draft describes a proposal for Ashlr's public Spool build only (not a general
telemetry setting). Its v1 fields are:

- `version`: 1; `state`: `review_only`; `scope`: `ashlr_public_build`;
  `repository`: `ashlrai/spool`; `consent_epoch`: `ashlr-public-build-v1`.
- `factory_id`: proposed private 32-character lowercase hexadecimal identity;
  `pool_sha256`: the exact selected pool digest. Neither is returned.
- `not_before_utc`: proposed future start boundary in Unix seconds (not a
  claim of earlier observed work).
- `routes`: 1 to 64 distinct selected local resources, each with `resource`,
  `route`: `engine_local`, `provider`: `codex`, `proof_protocol`: 1,
  `adapter_sha256` and `executable_sha256` (declared lowercase 64-digit
  hexadecimal pins). This review step does not verify those executables.

A missing draft returns `not_configured`. An unsafe file, invalid draft, changed
pool or elapsed boundary returns `unavailable`. A structurally valid draft
returns `draft_valid_no_collection`. Every result says both collection and
export are disabled. A valid draft is not consent, a verified route, coverage,
or an actual run count; it cannot activate anything. Ordinary analytics
continues to work as before.

## See what a change waits for

The report begins with the last day, whatever `--days` says:

```
A change takes 65 min from the idea to main. The longest part is waiting for the
pull request before it, 20 min. The places of the agents were at work for 37% of the
9h 12m that the queue ran in the last day. Most of the rest, 31%: no job was waiting.
```

**Way** follows the changes that the [loop](improve.md) brought to their branch. A change
that was refused or taken back is not in it.

- **Mean** is the average, and those of all parts add up to the whole. Many changes skip
  a part, such as another try, so its **P50** can be zero.
- **Share** is the part's share of all that time, and **Slowest** has the three jobs that
  waited longest there.
- **Day before** says the same about the 24 hours before.
- **Week** counts landed changes of the last seven days that were taken back or undone within seven days, and the share of those landed changes. A change undone after eight days is not counted.

| Part | From | To |
| --- | --- | --- |
| `idea` | Your idea, an issue or a check that failed on GitHub comes in | It becomes a job |
| `place` | The job is in the queue | An agent begins. Checks before that count too |
| `agent` | The agent begins | Its answer is there |
| `proof` | The answer is there | Its own test ran |
| `again` | That test failed | The last try is tested |
| `judge` | The test passed | A judge accepted it, where one has to |
| `landing` | It is accepted | It is on Spool's branch |
| `sending` | It is on that branch | It is sent to GitHub |
| `repair` | It is sent | It is sent or checked there for the last time |
| `computer` | It is sent for the last time | Nothing but time in which no check ran and one waited for a computer |
| `github` | A computer is there | It is merged |

**Does** says what the [loop](improve.md#shorten-what-takes-the-longest) does about the
longest part.

Without `ship` the way ends at `landing`. Suggestions of a judge have no `idea` time,
because they are for whenever there is room.

**Requests** says the same about every pull request that was merged in the last day,
whoever sent it. With [`ship`](improve.md#give-it-full-authority) the loop looks at
GitHub every two minutes and adds up how long each one was in one of these states. Time
in which no loop ran is missing.

| Waits | What it means |
| --- | --- |
| `draft` | It is a draft |
| `checks` | Its checks run |
| `failed` | A check failed |
| `conflict` | Its checks passed, but something that was merged before it is in conflict with it |
| `ready` | Its checks passed, and nobody merged it |

**Places** adds up what each place of each account did while the queue ran, and `ran_ms`
is how long that was. The places of an account are its `slots`. A place that stands idle
has one reason:

| Reason | What it means |
| --- | --- |
| `no_job`, `no_fitting_job` | Nothing waited, or nothing that may go there |
| `open_issue` | Nothing waited, but an open issue with the label in [`improve.json`](improve.md) could have been work. One issue counts at one place |
| `waits_for_quicker` | With `--learn` a job waited for a busy agent that would still be done sooner |
| `stands_back` | A model of your own left the job to a plan that was only busy |
| `gave_share`, `kept` | A job waited, and the account keeps what it has: a credit [gave its share](usage.md#credits-that-expire) for the day, or the last tenth of a plan [is for judges and urgent jobs](usage.md#more-at-once-before-it-is-lost) |
| `yours` | A job waited, and what is left of this account [stays for you](all-in.md#how-much-it-may-use) |
| `too_many_jobs` | As many jobs ran as `--jobs` allows, or so many waited for their checks that more answers would not help |
| `limit`, `unreadable`, `off`, `unreachable`, `full_disk` | A job waited, and this account could not take it: its allowance is used up or cannot be read, it is turned off, does not answer, or its disk is full |
| `starts`, `lost` | A job held the place without a call: before its first one, or after one that nobody heard from again |
| `new_version`, `shift_ends` | A job waited, but the shift gave out no more and let its calls end: a new version of Spool takes over, or the shift was over |
| `paused`, `other` | The queue was paused, or Spool knows no reason |

One waiting job is missing at one place only, however many could have taken it.
`spool status` says how much of that time the places stood idle, and the reason that took
most of it.

Both begin with the version that writes them down, in `queue/arrived.jsonl` and
`queue/places.json`. Nothing of it leaves this computer.

## See what it costs

**Spend** adds up the tokens of all calls, also those of the leader and of tests, and their
estimated cost at public prices, not a provider bill. The app shows it in
**Insights → Spend**. An answer of the leader is no finished change, and a call that nobody
took cost nothing. Different kinds of money are never one sum:

- **Included** is an estimate. Your plans include this work, and with an API key it would
  have cost about that much. With it you can compare models, and see what a plan is worth.
- **Paid** means calls routed through an API key and **Credit** through API credits.
  Their amounts are also estimates at published prices, not charges reported by the
  provider. A zero estimate is not proof that the provider charged nothing.
- A model on your own computer has no price for tokens. It takes disk, memory, power and
  a computer that is slower meanwhile, and none of that is in these sums.

| Part | What it holds |
| --- | --- |
| **Accounts**, **Models**, **Jobs** | A row for each account, for each model with its effort and fast mode, and for each kind of job, which is the `family` of a mission |
| **Outcomes** | What went into calls that passed the check, failed it, gave no usable answer or none at all, or ended with a question to you |
| **Per finished change** | For each kind of job, all it cost divided by the changes that passed, so failed tries count too, also those from before the days of the report. With the lines that such a change adds and removes |
| **Per landed change** | The same for the newest 400 changes of a [project that improves itself](improve.md), with their reviews and all that did not land |
| **Unpriced** | Calls without a price, and why |
| **Days** | A row for each day, in UTC. Only with `--all` |

In a row, **Per finished** is what each job that passed took, with the tries that failed,
and **Lost** went into calls that brought nothing. Both are at API prices, whoever paid.
**Input** is new input. **Cached** came from the cache, **Written** went into it, and **From
cache** is the share of the first in all input. **Thinking** is a part of **Output**.

What is known depends on the tool:

| Tool | What it tells |
| --- | --- |
| Claude Code, also with GLM | Everything for each model, while it works |
| Antigravity | Everything but the model, while it works |
| Codex, Grok | Everything but the model, at the end. A call that fails tells nothing |
| APIs and model servers | What their answer says |
| [Other agents](providers.md#use-any-other-agent) | What they report for each answer of their model, if they do |
| Devin | Nothing |

- A model that the tool does not tell comes from its command, its settings or its list
  of models, as [in every view](protocol.md#say-which-model-does-the-work).
- Of a call that was stopped, only what it had told until then is counted.
- A price for long contexts goes by the size of one request. Agents make many and tell
  the sum, so for them the usual price counts, and it can be too low.
- A call can use several models and then counts in the row of each. Its effort and its job
  stand only with its own model, not with those of its helpers.
- An average leaves out jobs with a call that has no price.
- Calls of older versions have only a total. Without its parts, or without the name of the
  model, there is no price.

The prices are in [`src/prices.json`](../src/prices.json), with the page of the maker and
the day it was read. When a price changes, work from before keeps the old one.

## See where the time goes

```sh
spool trace --summary --days 30
```

This adds up what agents did in their calls, [step by
step](live.md#follow-a-call-step-by-step). In the app it is part of **Analytics**, as
**Where time goes** and **Done again or for nothing**.

- **Workers** has a row for each: its **Calls**, how many of them told their steps
  (**Traced**), the **Time** for each kind of step and the rest (**Untold**). Steps that
  ran side by side count once.
- **Waste** lists what took time and led to nothing, the longest first, with up to 20
  runs to look at.

It reads the newest 500 runs or 64 MiB. **Truncated** says when there were more.

| Kind | What was for nothing |
| --- | --- |
| `reread` | A file read a third time in one call, with no edit to it in between. A second time is often another part of it |
| `retry` | A command that failed and failed again |
| `idle` | A wait of 30 seconds or longer, unless waiting is all that the worker told |
| `undone` | An edit that was taken back |
| `no_answer`, `bad_answer` | A call without an answer, or with one that was no use |
| `failed_check` | A change that did not pass |

A [project that improves itself](improve.md) works with the same numbers. They name
runs and files, so look before you share them.

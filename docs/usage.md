# See your usage limits and use what is left

Spool reads what is left of each plan and credit, adds what it has given out itself,
and spends first what would be lost first.

Run these commands inside the folder containing your `pool.json`. On a new pool,
`spool usage` without `--refresh` lets you inspect the saved state before signing in
to any provider. There may be no readings yet.

```sh
spool usage
```

When you have a configured provider and want new readings:

```sh
spool usage --refresh
```

```text
At this pace 20% of Codex's week would expire on Sunday at 10 AM.

Window            Used      Left  Units left   Reset/end  Reading
claude-week     42.00%    58.00%        5800      3d 13h  1s ago
codex-week      31.00%    69.00%        6900      4d 13h  1s ago
Percentages come from providers. Units include local reservations.

claude-week   At this pace Claude's week is used up on Friday at about 1 PM, 21 hours
              before it starts over. Its last periods ended with 0%, 12% left, the
              latest first.
codex-week    At this pace 20% of Codex's week is left on Sunday at 10 AM. Its last
              period ended with 31% left.

claude-week   Claude's week had 0% left at its last reset. Over four weeks it was 4% on
              average, which is under 5%.
codex-week    Codex's week had 31% left at its last reset. Over four weeks it was 31% on
              average, which is not under 5%.
```

This starts no model. Without `--refresh` you see the last readings. `--watch 120`
repeats it every two minutes, and `--collector codex` reads only that source. The app
shows what is left in **Resources → Usage**, and whether it lasts at the pace so far.
An old reading is pale there.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/spools-dark.svg">
  <img src="images/spools.svg" alt="Spools of thread, one for each limit of the plans and credits in the factory that builds Spool. A full spool has all of its limit left, a thin one little, and an empty one shows its bare core. Beside each stands what is left, when it starts over and whether it lasts until then.">
</picture>

A **window** is one limit, such as a week. The percentage comes from the provider. A
**unit** is Spool's own measure: a full window has 10,000 units in an all-in pool and
100 in any other, and a call takes one unless you raise `units` for that worker. A long
request can take more of your plan than Spool counts.

A window without a fresh reading gives no work. Readings count for five minutes and
never past the moment the limit starts over. A shift with `--all-in` or `--refresh`
reads what it needs before it starts an agent.

The time of some limits begins with the first request, such as the five hours of Claude.
Until then such a limit has no reset, and Spool says that it has not started, also in the
app, on a phone and in a chat. With `--json` its window has `"unbegun": true`, and its
`reset_at` only stands in.

## Where the numbers come from

| Account | Source |
| --- | --- |
| Claude | Claude Code's own `/usage` report, without running a model |
| Codex | The app server of the installed CLI |
| Antigravity | `agy usage`, for the Gemini models |
| Z.ai coding plan | Its quota page, with your key |
| Grok, Devin Max | [Their own screens](#grok-and-devin-max) |
| Claude Duet, OpenAI and Anthropic credits | Their usage pages, by a [reader in Chrome](browser.md) |
| Devin Pro | Numbers you [supply](#devin-from-another-source) |
| Anything else | A [program of yours](#your-own-source) |

[Connect your coding agents](providers.md) says how to switch each one on. Several workers on
one account belong in one group, on whatever computer they run. Otherwise the same plan
counts twice. For the same reason, use only one folder with a pool for an account.

### Check a second subscription

If you have a genuinely separate provider account, follow
[the second-account setup](providers.md#see-who-is-signed-in), including its own
settings folder, worker, action, group, windows and collector. For example,
give two independently billed Grok subscriptions the groups `grok` and
`grok-team`, with distinct window names such as `grok-week` and
`grok-team-week`. The group's `name` can be **Grok Personal** or
**Grok Team** for the sidebar; the label does not establish its sign-in or plan.
Do not put two workers that share one allowance in different account groups.

From that pool, inspect the saved information without asking the providers:

```sh
spool access --json
spool usage --json
```

- In the access report, look for the separate named worker's sign-in. A
  `signed_in` result is the tool's answer, not proof of quota or a particular plan.
- In the usage report, look at `accounts` and each account's `limits`. Both
  account ids and their own window ids should appear independently. The
  **Resource pool** names the configured accounts. **Resources → Usage** shows
  their windows with account ownership when known.
- If the second row is absent, check the selected pool, the separately named
  group and its windows, and whether the row is hidden in the sidebar.
  A sign-in in another desktop app alone does not add a pool account.
- If its individual window is unread, old or has reset, check its own reading
  source rather than using the other account's number. After checking the
  configuration, you can ask for new sign-in or usage readings with
  `spool access --refresh` or `spool usage --refresh`. Neither establishes
  that a persistent agent uses that account.

For Grok Build's usage source, see [Grok and Devin Max](#grok-and-devin-max);
for the three supported separate settings folders, see
[provider setup](providers.md#see-who-is-signed-in).

## What will be left

What a plan still has when its week starts over is lost. So Spool keeps the readings, in
`.spool/usage.jsonl`, and says ahead of time how much that will be. The first line is
about all plans together, and each limit has its own sentence below the table.

- A forecast goes on as the last day went, hour by hour, so a night stays a night. A limit
  of a few hours goes on as fast as in the hours before. If the last hours lead somewhere
  else, it says so.
- It counts on your queue only while a shift works: until this one ends, and after that in
  the hours in which one ran a week before. So what would be lost at night is used up before
  the evening. A shift without an end and one that `spool service` keeps are always on, apart
  from the hours in which the computer slept the day before.
- Hours before a reset that nobody read belong to that day too, and say nothing. So after a
  pause of some days it does not go on as last week did.
- It needs an hour, or a twentieth of the time that is still ahead if that is more, but no
  more than two days. Until then it says that it is too early.
- A plan that is used up before its reset lasts longer with `--all-in`, because then its
  [last tenth is kept](#more-at-once-before-it-is-lost). The forecast says when that begins.
- The first reading tells how fast it went since the limit started over. The forecast is
  not sure before it saw the last hours, and until then it only decides which plan goes first. It
  stays for an hour if a reader fails.
- Where one limit is part of another, as five hours are of a week, you see which one
  holds the work back. Only what the longer one has left in the end counts as lost.
- If one of these is used up for days, such as a limit of your own, nobody can use the
  other one meanwhile. The forecast begins when it starts over.
- A reset that comes early ends a period too. You see when it came and what was left, and
  later it is not among the periods that ended with something left. If it brought a new
  end, Spool gives work there [after a second reading](#when-a-limit-comes-back-early).

In JSON, `leftover` has the first line, and each window its `summary`, its `forecast` and
its `past` periods. Shares are in hundredths of a percent, so 2000 is 20 percent.
`past` begins with the latest. For the longest limit of a plan it goes four weeks back,
and a period that nobody read has `null` for what was left, which is not nothing. For a
shorter one such a period is left out. If 5 percent or more was left and the last reading
came before the last twentieth, which is eight hours of a week, somebody may have used it
after that. Then `at_most` is true, because no more than that was left.
`at_resets` is the line that each plan has about them: `last_bps`, `average_bps` over four
weeks and `under_goal`, which is surely less than 5 percent. `last_at_most` and
`average_at_most` say that it can have been less. The average leaves out the `unread` ones
and those that came early.
`left_bps` is what the last day leads to. That and what the last hours lead to lie
between `low_bps` and `high_bps`, and `sure` says that both are known and close.
`used_up_at` is when nothing is left, and `held_by` the window that holds the work back.
A limit that runs for a shorter time than another one of the plan has `holds_back`: whether
it lets less through until that one starts over than is left of it. It is missing while
Spool cannot tell.

Before you start a long run, `spool plan mission.json --all-in --forecast` says it for each
plan in **Plans**: what is likely left when it starts over (`left_bps`) and how many
jobs of the usual size that is (`jobs_left`). The size is what at least five recent jobs
took of the plan. What is not known is `null`. This changes nothing about who gets a job.

To use only that, or to keep a part of every plan for yourself, [say how much Spool may
use](all-in.md#how-much-it-may-use).

### More at once before it is lost

`slots` in the pool says how many calls an account takes at once. With `--all-in`, a queue
gives a plan or a credit one place more while something of it would be lost and jobs wait.
It counts how much an hour of a call takes of the plan, and stops at as many places as use
it up by its end. They stay until then, whatever the forecast says meanwhile, and one goes
only when fewer are enough. The next place follows only after a call ended well while all
were taken, and at the earliest a quarter of an hour after the last. In the last hour in
which a shift works before the end, up to four open at once. If a call is
refused although something is left, there is one place fewer than before, never none, and
no more for an hour. A limit that is used up is not such a refusal.

A queue that works only at night gets more places than one that never pauses, because it
has less time. What others use of the same plan counts too.

Nothing new is started this way while the computer that runs the queue is busy, and
`--jobs` stays the most for all together. API keys and models of your own keep their
`slots`. `spool usage` says who takes more or fewer at once, and why. In JSON each group has
`places` and `places_why` for that.

It goes the other way too. The last tenth of a plan that runs out before its reset stays
for judges, for jobs that an agent has worked on already or that you sent back, and for
those with a `--priority`.

## What to use first

```sh
spool usage --refresh --pace
```

This shows for each worker how many calls it can still make, by when it should use them
and how many of them in the next hour. For example, A has 40 calls left before its five
hours are over, but only one for the week. B has 80 that end in an hour. B goes first,
because A's one call stays good until the week is over. An API credit has as many calls
as its money covers if each of them costs the most that it can.

Never add the rows. Two workers can live from the same plan. The mix below them counts
each limit once.

`spool usage --resets` lists each account by what starts over or ends next on it, the
soonest first, with how much is left of that. An account without a known reset comes last,
and a credit that has ended says since when it has nothing left.

## What a job takes

No agent works for nothing, and each is paid in its own way. Every account says what one
job takes of it, under its name in the app and at the end of `spool usage`:

```text
Antigravity          A job takes at most about 0.04% of Antigravity's week, from 46
                     jobs.
OpenAI organization  A job costs about $0.12, from 7 jobs.
This computer        A job keeps the computer busy for about 15 min, from 13 jobs. Its
                     model server held 22.4 GB of memory. The model takes 37.0 GB on
                     disk.
```

- **A plan** gives a share of its longest limit. It comes from the readings before and
  after the jobs. You may use the same plan meanwhile, so a job took at most that much.
  Fewer than five jobs say too little.
- **An API key or a credit** gives money, at the [prices of the maker](analytics.md).
- **A model on your own computer** gives the time it kept the computer busy, the memory
  that its server held, and the space it takes on the disk once a shift or
  [`spool storage`](storage.md#see-what-local-models-take) has seen it. Spool does not
  know how much power it took.

These are averages of the last two weeks. What nobody measured is not known, and the
account says that. In `spool usage` and `spool status` as JSON it is `cost` of each
account: `says` is the sentence, and beside it stand `jobs`, `percent_per_job` with its
`limit`, `micro_usd_per_job`, `seconds_per_job`, `memory_bytes` and `disk_bytes`, as far
as they are known. For a plan the money is what the job would have cost at API prices.
For a model on your own computer, `sizes` has `disk_bytes` and `memory_bytes` for each worker.

## Limits of your own

Set a limit where the provider has none, or a lower one than it has. In `pool.json`:

```json
{
  "windows": {
    "week": {"kind": "periodic", "limit": 120, "seconds": 604800, "anchor": 1893456000},
    "five-hours": {"kind": "rolling", "limit": 12, "seconds": 18000},
    "month": {"kind": "monthly", "limit": 300},
    "gift": {"kind": "expires", "limit": 40, "expires_at": 1893456000},
    "plan": {"kind": "observed", "limit": 100, "max_age_seconds": 300}
  }
}
```

- `periodic` starts over every so many seconds, counted from `anchor`. `rolling` gives
  each unit back after that time. `monthly` starts over on the first of the month, in
  UTC. `expires` ends once. `observed` needs readings.
- Name them in `windows` of a group, or of one worker if they hold for that model only.
  A call needs room in all of them. One name in two groups is one shared limit.
- The times of a window stay fixed for its name, and so does the limit of an `observed`
  one. To change them, use a new name. You can change the limit of the others at any time,
  and what was used of it stays used.

Nobody can read the limits of some accounts, such as Claude Code signed in with a token.
Such an account gets no work until you choose a limit for it. In a new factory, `--limit`
takes the place of its `--track`:

```sh
spool init factory --all-in --connect claude --limit claude=12/5h
```

That allows 12 calls in any five hours, for all workers of the account together. The time
is a number with `m`, `h`, `d` or `w`. If the account pays for each call, also set a hard
limit at the provider.

In a factory that you already have, change `pool.json`. Delete `claude` under
`collectors`, and the windows it names under `windows` and in the worker `fable`. Then
add a window and name it in the group, which keeps its other lines:

```json
{
  "windows": {"claude-your-limit": {"kind": "rolling", "limit": 12, "seconds": 18000}},
  "groups": {"claude": {"windows": ["claude-your-limit"]}}
}
```

Spool passes no token or key from your terminal to Claude Code, so this has to say that
you are signed in:

```sh
env -i HOME="$HOME" PATH="$PATH" USER="$USER" claude auth status
```

An API key has [workers of its own](providers.md#api-credits).

### Work without a reading

`"estimate": true` in an `observed` window lets work go on while nobody can read it. Until
the known reset, Spool counts on from the last reading. After that it takes the limit for
full, until the provider says that it is used up. An account of which you
[keep a part](all-in.md#how-much-it-may-use) gets no work then. Spool allows this only for a group with
`"billing": "subscription"`, and it cannot see whether such a plan charges for extra usage.
So turn that off at the provider first. While there is no reading, `goes_on` in the JSON is
the number of units that jobs can take.

## When a limit comes back early

Some plans start over before their time, or give a part back. Spool notices by itself.
One reading can be wrong, so the first that does not fit changes nothing: `spool usage`
says `reading it once more`. Only if it leaves less does that count at once. If another
one, at least 30 seconds later, says the same, Spool goes on with what that one says is
left, until the new end. One that fits the old end again takes the doubt back.

While an account rests because its plan is used up and jobs wait for it, a queue reads it
every ten minutes, or a minute after a reading that did not fit.

This holds only where all that use the limit are plans, with `"billing": "subscription"`.
They refuse a call when nothing is left. So turn off extra usage at the provider if yours
can charge for it. A credit or a key keeps its end, whatever a reading says, and so does a
limit that you set yourself.

## Use a free Claude reset

What else your makers give you on top stands in [Get more out of what you pay for](offers.md).

Claude sometimes offers a free reset that ends on a certain day. This needs a Mac, a
pool with `--track claude-cli`, the Claude usage page signed in in Chrome, and both
[permissions](browser.md#on-a-mac-without-an-extension) for this program:

```sh
spool offers --refresh --open-usage
```

This reads the offer and uses up that week first. **To let Spool take the reset**, run
this at least 30 seconds and at most 15 minutes later:

```sh
spool offers --refresh --open-usage --all-in --redeem-free
```

It presses the button only if it says that it is free and if three things held at both
readings: the week was used up (or begun, with the offer ending within an hour), Spool
had nothing running on Claude, and the page agreed with Claude Code's own report. If the
week starts over by itself within five minutes, it waits. It tries once.
`.spool/offers` remembers that, so never delete files there to try again.

Then Spool reads the week again. Until two readings [say that it started
over](#when-a-limit-comes-back-early), it takes the week for used up. To see it sooner, run
`spool usage --refresh` twice, 30 seconds apart.

## Credits that expire

OpenAI and Anthropic give credits with an end date, and offer no way to ask for what is
left. Look on [Anthropic's](https://platform.claude.com/spending/billing) or
[OpenAI's page](https://platform.openai.com/settings/organization/billing/credit-grants) and
tell Spool once:

```sh
spool credit anthropic --left 180 --of 200 --ends 2030-01-20 --monthly
spool credit openai --left 0 --of 300 --monthly --next 400
spool credit anthropic --left 180 --of 200 --ends 2030-01-20 --monthly \
  --blocked-until 2030-01-01 --because "its own spending limit"
```

- `--ends` is the last day. Spool stops when that day begins in UTC, which can be more than
  a day before the credit ends. For the exact time, write it in UNIX seconds. If there are
  several credits, name the one that ends first. It may be missing if nothing is left.
- `--monthly` says that a new one comes when this one ends, or with the next month if no end
  is known. `--next` is how much it is, if it differs. From that day on your
  [inbox](inbox.md) asks once a day whether it is there. **Yes** is the same as
  `spool credit anthropic --came`: Spool counts on that amount for another month. Enter
  what the page says if it is something else.
- `--blocked-until` is for a page that says you reached a limit of the organization. Until
  then no call goes there, also if there is credit.

In the app, press the row of the organization in the pool.

From then on Spool takes off what its own calls cost at the prices of the provider, and
says "about". It cannot see what other programs use. Say it again whenever you look.

`spool credit anthropic --ended` says what was left of each credit when its last day came,
and how much of it Spool's own calls used. It keeps the last twelve. What nobody entered is
unknown.

A call goes out only if the credit covers the most that it can cost, which is all the text
it may have and the longest answer. What it did not need comes back when it ends. Spool
also needs [the key](providers.md#api-credits) and a worker of the group.

With `--all-in`, a credit is spent evenly up to its end. In 24 hours it gives what is left
divided by the days on which a shift works until then, so of $196 with 28 such days to go
about $7. After that, new jobs go to others or wait. A job that has begun goes on. What a
quiet day leaves makes the shares of the days after it larger, and on the last one it gives
all. A plan that ends sooner goes first, as with [any
other limit](all-in.md#who-gets-the-next-job).

A reader in Chrome can [read the same page](browser.md) instead. It takes the grant that ends
first and does not add grants up. When one is used up, the next one takes over only if a
fresh reading shows the old one at zero.

Check that your key belongs to the organization on the page, because Spool cannot see
that. When the credits are gone, the provider may charge your card. Set a hard limit
there.

## Grok and Devin Max

Both show their week only on their own screen. `screen_usage.py`, beside your pool, starts
the tool in a terminal of its own, reads that screen and ends the tool. In Grok it types
`/usage`. It types nothing else, answers no question and starts no job. This needs macOS
or Linux:

```sh
python3 -I screen_usage.py grok --map weekly=grok-week
python3 -I screen_usage.py devin --map weekly=devin-max-week --host studio
```

`--host` reads it on another computer, by the name that `ssh` has for it. Devin starts in
the empty folder that it trusts there, `~/spool-home/devin` or the one after `--folder`.
A new pool has these commands with `--track grok-cli` and `devin-max-cli`. In another one,
add the source yourself, such as this one for Grok:

```json
{
  "windows": {"grok-cli-week": {"kind": "observed", "limit": 100, "max_age_seconds": 1800}},
  "collectors": {
    "grok": {"command": ["python3", "-I", "/opt/factory/screen_usage.py", "grok", "--map", "weekly=grok-cli-week"],
             "env": ["HOME"], "windows": ["grok-cli-week"], "every_seconds": 600}
  },
  "groups": {"grok": {"windows": ["grok-cli-week"]}}
}
```

The group and `windows` keep their other lines. Here Spool starts the tool every ten minutes,
and a reading counts for thirty. The window `grok-week` of a pool made with `--track grok`
counts for only five, and its times [stay fixed](#limits-of-your-own), so take it out. For
another computer, add `SSH_AUTH_SOCK` to `env`. If a new version of a tool shows it in
another way, the last reading counts until it is too old, and `spool usage --refresh` says
why.

## Devin from another source

Models that Devin lists as free on your plan need no reading. If you have an exact source of your own
for the others, pass it on, in the folder of a pool made with `--track devin-pro` or
`devin-max`. This shows the form, with an old example that gives no capacity:

```sh
python3 -I desktop.py devin --plan pro --demo
```

`--plan pro` has a day and a week, `--plan max` only a week. Send the `input` object with
your numbers, not older than 30 seconds, and the hash that `spool pool` prints:

```sh
python3 -I desktop.py devin --plan pro --stdin < reading.json |
  spool observe --pool-sha256 POOL_SHA256 --withdraw-on-conflict
```

Never work the numbers out from a countdown. To take a reading back, write
`--unavailable` in place of `--stdin` and of `--withdraw-on-conflict`.

## Your own source

A program under `collectors` in `pool.json` can read any other account. It gets `PATH`, a
temp folder, [the way to the internet](providers.md#behind-a-web-proxy) and the variables in
`env`, has 45 seconds and prints one object:

```json
{"version": 1, "observed_at": 1893456000, "windows": {"plan": {"remaining_bps": 6250, "reset_at": 1893474000}}}
```

```json
{
  "collectors": {
    "account": {"command": ["python3", "-I", "/opt/tools/read-plan.py"], "env": ["HOME"], "windows": ["plan"]}
  }
}
```

6250 is 62.5 percent. The time is that of the reading, not before the program started,
and all windows of a source come from the same one. If it fails, its windows give no work
until the next good reading. If it only takes too long or ends with exit code 75, the
last reading counts until it is `max_age_seconds` old. Numbers from elsewhere go in the
same form to `spool observe`.

With `every_seconds`, Spool asks a slow source only once in that time and repeats its last
answer until then. If that was a failure and you repaired what it says, as by signing in,
`spool usage --refresh --collector NAME` asks it again at once. `max_age_seconds` of its
windows has to be longer, or their account gets no work until the next answer. `spool usage`
and `spool doctor` name such a source.

A source that has no reading ends with an error and can say why. `spool usage --refresh`
shows that sentence, and nothing else that a source writes:

```json
{"version": 1, "reason": "You are signed out. Sign in with my-tool login."}
```

A source that gets `SPOOL_MODELS` can also list the models of its tool, each by the name
that the tool takes for it. `default` is what runs when nobody chooses:

```json
{"models": {"claude": {"opus": {"model": "claude-opus-5-6", "place": 0, "efforts": ["high", "max"]},
                       "default": {"model": "claude-opus-5-6"}}}}
```

Only `model` is required. `effort` and `fast` say how it runs by itself, `efforts` what
else it takes, and `faster` that it has a fast mode. `place` is its place in the list,
the first one 0. Spool keeps the last list of each tool, and [the leader](lead.md#choose-a-model)
offers what is in it.

Some plans start a limit with its first use and name no reset before that. Then give a
time five minutes ahead. A plan that does not have one of the limits at all names it under
`absent_windows`. It then holds nothing back and is in no table until a reading comes:

```json
{"version": 1, "observed_at": 1893456000, "absent_windows": ["short"],
 "windows": {"plan": {"remaining_bps": 6250, "reset_at": 1893474000}}}
```

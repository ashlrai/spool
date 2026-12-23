# Choose between a strong and a cheap model

Let the cheaper one begin, and let a check decide. What does not pass goes to the stronger
one, and Spool remembers who is good at what.

## Connect both

This uses two models of one Claude plan. `claude` runs Sonnet, and `opus` runs Opus:

```sh
spool init spool-home --all-in --track claude-cli --connect claude,opus
cd spool-home
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool usage --refresh
```

In `pool.json`, set `"default": "claude"`. The default begins where nothing else decides.
A model on your own computer uses up no plan, but it takes memory, power and time. It does
not begin. It [gets what your plans leave](all-in.md#models-of-your-own).

## Let Spool get to know them

It learns for each kind of job, the `family` in [the job's file](protocol.md#the-mission).
It can only compare once somebody did such a job well. So give each model one job by name, with
`"allow_resources": ["claude"]` in the first and `["opus"]` in the second:

```sh
spool queue add ../my-project/first.json --id first
spool queue add ../my-project/second.json --id second
spool queue work --all-in --live --learn
```

Leave `allow_resources` out of all later jobs, and give them `"attempts": 2` and a `budget` of
at least 2.

## What happens then

- **The cheaper one begins.** If its change passes, that is all you spent.
- **What fails goes to the stronger one**, together with the change that was tried and [your
  hint](protocol.md#tell-the-next-attempt-what-failed) about the mistake.
- **Who needs more than twice as long for a good result goes last.** A failure costs
  extra. One failure among fewer than five jobs decides nothing yet.

`spool queue status ID` says why. This is from a try with two stand-ins, of which the first
always failed:

```text
opus goes first: 1 of 1 such jobs succeeded at about 77 ms each, claude 0 of 5 at about 61 ms.
```

[Learn from results](queue.md#learn-from-results) has the exact rules.

## Count what a finished change costs

A cheap model that needs three tries may not be cheap:

```sh
spool analytics --days 30
```

**Per finished change** divides all that a kind of job cost by the changes that passed, so
failed tries count too. A plan has no price for one call. There Spool shows what the same work
would have cost at public prices. [See what it costs](analytics.md#see-what-it-costs) says
which tools tell enough for that.

## When you want to be sure

Models get different jobs, and an easy one says little. To give several ways of working the
same jobs and keep the winner, run [an experiment](protocol.md#compare-ways-of-working). `spool
up spool-demo` shows one in a minute, with small scripts in place of models and without an
account.

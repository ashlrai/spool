# Jobs for agents elsewhere

Send a GitHub issue to a cloud agent to build and test on another computer.
Spool keeps the queue and [checks the pull request](#what-it-merges) when it comes back.

Keep the computer running Spool online. A cloud agent can keep working while that
computer sleeps, but the queue, [phone page](phone.md) and [chat](chat.md) need it.
## Spool Cloud

Sign in with GitHub at [spoolsf.com/account](https://spoolsf.com/account). The
account page shows who is signed in, the plan, and linked factories. The command
line starts a device code at `/api/cloud/device` or `/api/auth/device/start`, the
person approves it at [spoolsf.com/cloud/device](https://spoolsf.com/cloud/device)
or [spoolsf.com/account/device](https://spoolsf.com/account/device), and the
command line polls `/api/cloud/device/token` or `/api/auth/device/poll`. Plans, prices and Stripe price IDs come from
the pricing config, not from this page. The site needs `GITHUB_CLIENT_ID`,
`GITHUB_CLIENT_SECRET`, `SESSION_SECRET`, `DATABASE_URL`, `STRIPE_SECRET_KEY`,
`STRIPE_WEBHOOK_SECRET` and the price IDs named by that config. The provider-hosted
jobs below are separate from a hosted Spool factory.

## Choose a worker

For ordinary jobs, use a [local agent](providers.md) or a worker on a
[Mac or Linux computer you supply](three-macs.md). For the improvement loop you can
also [set up a hosted worker](#sessions-in-the-cloud) for each account you authorize.

[Compare setup and support for all six providers below](#sessions-in-the-cloud).

When [your computers are busy](three-macs.md#see-how-busy-each-one-is), Spool can
favor another computer with room. The improvement loop can also send more work to
the cloud workers you allowed. Check access, [remaining usage](usage.md) and paid
overage in the provider account.
The billing label shows how Spool counts a start. It cannot confirm what your plan covers. A [detected CLI feature](integrations.md#the-map) grants no access.
[Reports you supply for Codex or Devin](outside.md#cloud-activity-observed-by-you)
appear for two minutes. They can neither start nor steer a job.

For GPU work, compare [local models in Ollama](providers.md#local-models),
[a GPU selected in Devin](#devin-gpus) and [saved Colab reports](integrations.md#inspect-saved-google-colab-metadata).

## Offer jobs on GitHub

This builds on [a project that improves itself](improve.md) with `ship`. Make a label on
GitHub that no bot or template sets, and add two lines to `improve.json`:

```json
"issues": "agent ready",
"offer": 6
```

Spool then keeps six of its own ideas open as issues with that label. Anybody can take one.
[One sentence](../site/agents.md#take-one-job-after-the-other) starts an agent that has a
computer of its own, and Spool itself can start [sessions in the cloud](#sessions-in-the-cloud).

## What it offers

An issue says what to do, which files may change, how to prove it and how to hand it in. It is
as public as your project.

- The comment `Taking this.` keeps a job for a day. A pull request keeps it for a week after
  its last commit. It is a day if it comes from a fork, or if something is missing in it and the
  session that made it is over. After two weeks nothing keeps it.
- One word more says who takes it, as in `Taking this. codex`. Agents that share an account are
  told apart by it, in the app and in the record of what landed. It counts only from an account
  that belongs to the project.
- Whoever may push but not comment takes job 12 with a branch such as `codex/spool-12`. It says
  who has it and keeps the job for a day after each commit.
- The loop leaves the files of an open job alone. It offers nothing twice, and nothing that
  you, another issue or a failed check asked for.
- Two factories can work on one project with the same label. What one offers, the other one
  does not offer too. While somebody has that job, the other loop leaves its files alone, unless
  you ask for something there. If both open a job for the same files in the same minute, the one
  with the higher number is closed before a session starts on it.
- What nobody takes within a week goes back to the loop. A job also ends when its code has
  changed, or when something urgent comes up for the same files.
- To take a job back, close the issue or remove its label. Then nothing that answers it is
  merged.

## What it merges

A pull request answers a job if it closes the issue, or if its branch ends in `spool-` and the
number of the issue. Spool merges it when all of this is true:

1. Every check on GitHub has passed, and there is at least one.
2. It changes only files of the job and has no conflict.
3. Its new test passes, and fails without the rest of the change. This runs here, in [a
   sandbox](sandbox.md) if your pool has one.

Several are tried at the same time, as many as your computer has room for. Each is tried on your
main branch with those that go in before it, so two that only work without each other never both
land. If one of those before it turns out to be wrong, the others are tried again without it.
If GitHub's merge queue gives one back, Spool puts it in a second time before it says so.

If not, Spool says there what is missing and looks again after the next commit. A check that
fails on your main branch too is not up to them, so Spool waits until that is repaired. While
the loop runs, everybody gets a word within an hour. What people write in issues and pull
requests is never an instruction.

After the merge, one of your workers [reads it](improve.md#judge-after-or-before) like every
change of the loop, and a release waits for that.

**You decide about a pull request from a fork.** Its author may not push to your project, so
none of its code runs here. A worker reads it for you, at most one a day for each job.

`spool improve status` shows who is at each job, what is missing and what the worker says
about a fork. It all needs Git 2.38 or newer.

## Sessions in the cloud

A session gets one job and the repository on GitHub, and nothing else from you. Set it up at
its maker first, as described for each below. Then connect it beside your `pool.json`:

```sh
spool pool --connect claude-cloud --routine trig_ID
```

| Provider | Connect it with | Billing in the pool | Evidence |
| --- | --- | --- | --- |
| [Codex](#codex) | `codex-cloud --environment asenvcfg_ID`, with your local Codex sign-in. | `subscription` | Adapter; setup not followed here. |
| [Claude](#claude) | `claude-cloud --routine trig_ID`, with the key `CLAUDE_ROUTINE_TOKEN`. | `subscription` | Adapter; setup not followed here. |
| [Devin](#devin) | `devin-cloud --organization org-ID --most-acus 5 --limit 20`, with the key `DEVIN_API_KEY`. | `credit` | Adapter; setup not followed here. |
| [Grok](#grok) | `grok-cloud --limit 20`, with the key `GROK_BUILD_API_KEY`. | `credit` | Adapter; setup not followed here. |
| [Antigravity](providers.md#antigravity) | Use the connected Antigravity CLI on a computer you supply. Google also offers its own [Remote Agents](https://antigravity.google/docs/remote-agents/), separate from Spool. | No hosted route | Spool adapter not implemented. |
| [Gemini](providers.md#use-any-other-agent) | No hosted start in Spool; connect Gemini CLI on a computer you supply. | No hosted route | Not implemented. |

The table describes the shipped `hosted.py` adapter and the local alternatives,
not a live qualification of any provider account. The setup steps below have
not been followed in this documentation check. A probe checks configuration;
it does not prove that the provider will accept a session or that it is included
in your allowance.

Google's Remote Agents run on Google's computers, including for personal Google AI Ultra accounts.
They are not remote workers in Spool: Google's [CLI limitations](https://antigravity.google/docs/remote-agents/#current-limitations)
exclude print mode in remote sessions, and Spool's local worker checks the working directory of its
headless session. [Plan limits and credit settings](https://antigravity.google/docs/plans/) still apply;
Spool cannot confirm an allowance for these separate conversations.

The command writes a worker and a group of its own into [your pool](protocol.md#the-pool). It
asks nobody, starts nothing, and says what is still missing.

- **The plan.** Where Spool [reads what is left](usage.md) of that maker's plan, a session starts
  only while something is left. If your pool has more than one account of that maker, say with
  `--account` which one pays.
- **The most.** `--limit` is how many sessions it may start in all. What draws on credits needs
  one. So does a plan that Spool does not read, because some go on with credits.
- **At a time.** One works at a time, beside the calls on your own computer. For more, raise
  `slots` of its group in the pool. Spool asks a worker for one start or stop at a time, and one
  that is slow to answer keeps no other worker waiting.
- **The key.** It goes into [the vault](vault.md), never into the command or the pool.
- **Again.** The same command twice is the same as once. Everything else in the file stays as you
  wrote it.

`spool pool --off claude-cloud` gives it no new jobs. This takes it out of the pool, once none of
its sessions may still work:

```sh
spool pool --disconnect claude-cloud
```

You can also write it by hand, for example for a second environment under another name. This is
what the command writes for Claude:

```json
{
  "groups": {
    "claude-cloud": {"billing": "subscription", "windows": ["claude-short", "claude-week"], "slots": 1}
  },
  "resources": {
    "claude-cloud": {
      "group": "claude-cloud", "units": 1, "context_bytes": 65536, "probe": true, "env": ["CLAUDE_ROUTINE_TOKEN"],
      "target": {"kind": "hosted_session", "provider": "claude"},
      "command": ["python3", "-I", "-S", "/absolute/path/to/hosted.py", "claude", "--routine", "trig_ID"]
    }
  }
}
```

`windows` names the limits of that plan in your pool. With a non-estimated observed window,
missing or stale readings block work; exhausted windows also block work. Without `windows`,
only the group limits are checked. A group with the billing `credit` takes no estimated window,
such as `grok-week` from `--track grok-cli`, so there only `limit` bounds it.
A `detected` cloud node in `spool topology --refresh` only reflects CLI flags (`advertises`), not
a configured hosted route. Omit `host`, keep hosted workers out of `actions`, and list only
variable names in `env` so no secret is copied into `pool.json` or `improve.json`.

Then name the worker in `improve.json`. **Running `spool improve run` with `cloud` is your
permission** to give its maker this repository and to draw on that account (`--plan` only checks
the plan locally and grants no external access):

```json
"cloud": ["claude-cloud"]
```

Check the registration before starting the loop:

```sh
spool doctor --allow subscription --live
spool topology --allow subscription --live --focus worker:claude-cloud
spool improve run improve.json --plan
```

Under **Sessions in the cloud**, `spool doctor` says in one sentence why each of these workers can
start none now: a variable that is not set and how to keep it, a plan with nothing left, a reading
that is too old or missing, or a paid group without a `limit`. It says names of variables, never
their values. `spool pool --connect` ends with the same sentence.

To check a `hosted_session` target, use `--live`. With the supplied `hosted.py` adapter,
`spool doctor --live` and `spool topology --live` run only `--probe`, which starts no session. `--allow subscription` checks
subscription workers (`claude`, `codex`) without allowing `credit`. In `spool topology`, a
configured hosted route links `worker:claude-cloud` through `cloud:target:claude-cloud`
(`launched_from` `host:local`), distinct from a local worker (`runs_on`) and a `detected` CLI
capability (`advertises`).

Each job gets one session. If a start fails, the next worker in the list gets the job. If
nobody can tell whether it began, it is not repeated, and `spool improve status` says where to
look. After six hours Spool waits no longer, and stops the session if its maker has a way. If you
delete one at Devin or Grok, Spool sees that the next time it looks, and its place is free.

**If its account has nothing left,** or nobody could read how much that is, or you turned the
worker off, it starts nothing, and `spool improve status` says why in the words of `spool doctor`.
Spool looks again after five minutes. It says nothing while all places of an account are taken. The
loop reads a plan only when a session could begin and the last reading no longer counts.

**If a maker refuses a start,** its worker starts nothing for an hour. While another session of that
account runs, it may only have no place for one more, so Spool tries again after five minutes.

**If a session fails,** its worker starts no other one for an hour, and `spool improve status` says
why. That counts only where the maker itself calls it failed, as Codex, Devin and Grok do. Its job
goes back to the loop and gets no second session.

**If a session does not stop,** Spool asks again every five minutes, 12 times in all. After that
`spool improve status` names the session and its page for a day, and stopping it is up to you. When
you take `ship` out of `improve.json`, Spool stops its sessions in the same way, one after the other,
while `spool improve run` goes on.

**If only you can stop it,** as with Claude and Codex, a session goes on after you closed its issue
or something else was merged for it. It keeps its place for as long as it may run, up to six hours
after it began, so no more run than you allowed. Until then `spool improve status` names it and its
page. A Codex session gives its place back once it ends.

**If a Claude session has ended** without a request, or you stopped it, Spool cannot see that. Say
so with the number of its issue, and its place is free within a minute. In [your inbox](inbox.md)
that is the answer **It has ended**.

```sh
spool improve ended 41
```

**When your own computer has no room,** because checks wait for free cores or more programs want
to run than it has cores, more goes out. Spool then opens a job for each free place in `cloud`,
also beyond `offer`, and beside a session it begins one job of its own at a time instead of three.
Once there is room again, it takes more itself. If `backlog` in `improve.json` says how many it
begins, that number stays.

A worker that is paid for each use or draws on credits starts nothing before its group in the pool
has a `limit`. One on a plan starts nothing when the plan has nothing left. `claude` and `codex`
probe as `subscription`, while `devin` and `grok` probe as `credit` (any other group `billing`
fails with `billing_mismatch`). `credit` routes are not proven to draw only on an included
personal allowance; for included-only use with no paid overflow, list only monitored
`subscription` workers with their tracked `windows`, switch off paid extra usage on the provider
account, and leave `credit` workers out of `cloud`.

In the app, a session stands beside the agents on your own computers. Choose it to see how it
stands, with a link to its page and to its pull request. Where its maker does not say which one that
is, it is the first that closes the issue from a branch such as `claude/fix-mean`, which begins
with the name of the maker.

A session can push to every branch that its account may push to. Protect the one that your
changes go into with [a ruleset](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets)
that asks for a pull request and passed checks, and for no review.

### Claude

- Install [the Claude app](https://github.com/apps/claude) on GitHub for this repository. With
  it, a session gets the project from there and hears of failed checks and comments.
- Make a [Claude Code scheduled task](https://code.claude.com/docs/en/routines)
  (formerly a routine) for this repository, with only an API trigger.
  This is its prompt: `Do the job in the routine-fire-payload block, exactly as it says. Spool
  sends it for the owner of this project.`
- Its [environment](https://code.claude.com/docs/en/cloud-environments) reaches GitHub and
  package registries. A setup script there can install what your tests need.
- The API trigger address holds its ID, `trig_ID`. Keep the token, which is shown once:
  `spool vault set CLAUDE_ROUTINE_TOKEN --for api.anthropic.com`.
- Connect it: `spool pool --connect claude-cloud --routine trig_ID`.

A session draws on that account's plan and can use credits if enabled. Stop it yourself
on [its page](https://claude.ai/code). The trigger API is in preview.

Without a routine you can start one yourself, in your copy of the project. Claude Code first
asks whether you trust the project:

```sh
claude --cloud "Do the job in issue 12 of this project, as it says there."
```

### Codex

- Make [a cloud environment](https://learn.chatgpt.com/docs/environments/cloud-environments) with this repository
  and what its tests need, and publish it.
- Sign in here with `codex login`. A session draws on your ChatGPT plan, and then on credits
  if you have some.
- Connect it: `spool pool --connect codex-cloud --environment asenvcfg_ID`.

OpenAI does not say that a session opens a pull request by itself. If yours does not, open it
on [its page](https://chatgpt.com/codex), and Spool goes on from there. That is also where you
stop it.

### Devin

- Connect [GitHub](https://app.devin.ai/settings/connections/github) with this repository.
- Make [a service user](https://docs.devin.ai/api-reference/getting-started/teams-quickstart)
  and keep its key: `spool vault set DEVIN_API_KEY --for api.devin.ai`.
- Connect it: `spool pool --connect devin-cloud --organization org-ID --most-acus 5 --limit 20`.
  That ID stands at the top of the page with the service users.
- Call it `devin-cloud` where the text above says `claude-cloud`, also in `cloud` of
  `improve.json`. Check it with `--allow credit` in place of `--allow subscription`.

These [API sessions](https://docs.devin.ai/api-reference/v3/sessions/post-organizations-sessions)
may cost credits. The example limits one session to five Agent Compute Units (ACUs), and all of
them together to 20 sessions.
See [how Devin accounts and limits work](devin.md#move-a-bounded-job-to-devin-cloud).

### Grok

- Connect [GitHub](https://grok.com/dashboard/integrations) with this repository.
- Make [a key](https://grok.com/dashboard/api-keys) for the [Grok Build Cloud Agents API](https://docs.grok.com/build/agents-window/cloud-agent/api/endpoints)
  and keep it: `spool vault set GROK_BUILD_API_KEY --for api.cursor.com`.
- Connect it: `spool pool --connect grok-cloud --limit 20`.

These API sessions may cost credits. Set [a
limit](https://docs.grok.com/x-subscription/spending-caps) there too.

## Devin GPUs

For CUDA tests or rendering, [Devin offers a dedicated NVIDIA T4](https://docs.devin.ai/onboard-devin/environment/gpu-support)
with 16 GB of GPU memory for eligible paid Ubuntu and Windows sessions. Enterprise
customers need their account team to enable it. Check access and cost in Devin first.

In Devin's machine picker, choose Ubuntu or Windows and turn on **NVIDIA T4** for
that session. Attaching one later restarts the machine and stops running processes.
Install the NVIDIA driver and check that `nvidia-smi` lists the T4 inside the session.

Spool's Devin adapter leaves machine selection to Devin. An `accelerator` label in
your pool records a request. It cannot confirm which GPU a session received.

# Jobs for agents elsewhere

Claude, Codex, Devin and Grok can each work on a computer of their maker. Spool gives them
complete jobs and merges what comes back proven. They build and test there, so your own
computer has little to do.

These are provider-hosted jobs, not a hosted Spool factory. The coordinating Spool instance
still keeps the queue and checks what comes back. A provider session may continue independently,
but that does not keep your factory available when its coordinator is offline. For browser
control of a running factory, see [Phone](phone.md). Hosted factory continuity when your
computer goes offline is [planned work](https://github.com/ashlrai/spool/issues/563), not
a feature this setup provides.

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
  its last commit, or for a day if it comes from a fork. After two weeks nothing keeps it.
- One word more says who takes it, as in `Taking this. codex`. Agents that share an account are
  told apart by it, in the app and in the record of what landed. It counts only from an account
  that belongs to the project.
- Whoever may push but not comment takes job 12 with a branch such as `codex/spool-12`. It says
  who has it and keeps the job for a day after each commit.
- The loop leaves the files of an open job alone. It offers nothing twice, and nothing that
  you, another issue or a failed check asked for.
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

If not, Spool says there what is missing and looks again after the next commit. While the loop
runs, everybody gets a word within an hour. What people write in issues and pull requests is
never an instruction.

**You decide about a pull request from a fork.** Its author may not push to your project, so
none of its code runs here. A worker reads it for you, at most one a day for each job.

`spool improve status` shows who is at each job, what is missing and what the worker says
about a fork. It all needs Git 2.38 or newer.

## Sessions in the cloud

A session gets one job and the repository on GitHub, and nothing else from you. It needs a
worker in [your pool](protocol.md#the-pool), in a group of its own. This is one for Claude:

```json
{
  "groups": {
    "claude-cloud": {"billing": "subscription", "windows": ["claude-week"], "slots": 2, "limit": 100}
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

Two may work at once, beside the calls on your own computer, and 100 may start in all.
`windows` names the limits of that plan in your pool. With a non-estimated observed window,
missing or stale readings block work; exhausted windows also block work. Without `windows`,
only the group limits are checked. `spool init` and updates put `hosted.py` beside the pool, but `spool init` and
`spool pool --connect` only register local workers (`worker.py`), never a `hosted_session` worker.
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

To check a `hosted_session` target, use `--live`. With the supplied `hosted.py` adapter,
`spool doctor --live` and `spool topology --live` run only `--probe`, which starts no session. `--allow subscription` checks
subscription workers (`claude`, `codex`) without allowing `credit`. In `spool topology`, a
configured hosted route links `worker:claude-cloud` through `cloud:target:claude-cloud`
(`launched_from` `host:local`), distinct from a local worker (`runs_on`) and a `detected` CLI
capability (`advertises`).

Each job gets one session. If a start fails, the next worker in the list gets the job. If
nobody can tell whether it began, it is not repeated, and `spool improve status` says where to
look. After six hours Spool waits no longer, and stops the session if its maker has a way.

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
stands, with a link to its page and to its pull request.

A session can push to every branch that its account may push to. Protect the one that your
changes go into with [a ruleset](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets)
that asks for a pull request and passed checks, and for no review.

### Claude

- Install [the Claude app](https://github.com/apps/claude) on GitHub for this repository. With
  it, a session gets the project from there and hears of failed checks and comments.
- Make [a routine](https://claude.ai/code/routines) for this repository, without a schedule.
  This is its prompt: `Do the job in the routine-fire-payload block, exactly as it says. Spool
  sends it for the owner of this project.`
- Its [environment](https://code.claude.com/docs/en/cloud-environments) reaches GitHub and
  package registries. A setup script there can install what your tests need.
- Edit the routine and add an API trigger. The address you get holds the ID for the end of the
  command, `trig_ID`. Keep the token, which is shown once: `spool vault set
  CLAUDE_ROUTINE_TOKEN --for api.anthropic.com`.

A session draws on the plan of that account. Spool has no way to stop it. You can, on [its
page](https://claude.ai/code). Anthropic still calls routines a preview, so this can change.

Without a routine you can start one yourself, in your copy of the project. Claude Code first
asks whether you trust the project:

```sh
claude --cloud "Do the job in issue 12 of this project, as it says there."
```

### Codex

- Make [an environment](https://chatgpt.com/codex/settings/environments) with this repository
  and what its tests need, and publish it.
- Sign in here with `codex login`. A session draws on your ChatGPT plan, and then on credits
  if you have some.
- Write `"provider": "codex"`, `"env": ["HOME"]` and your Codex windows from `pool.json` (such as
  `"windows": ["codex-primary"]`, or `["codex-primary", "codex-secondary"]` with `codex-dual`)
  instead of `["claude-week"]`, and end the command with `"codex", "--environment", "asenvcfg_ID"`.

OpenAI does not say that a session opens a pull request by itself. If yours does not, open it
on [its page](https://chatgpt.com/codex), and Spool goes on from there. That is also where you
stop it.

### Devin

- Connect [GitHub](https://app.devin.ai/settings/connections/github) with this repository.
- Make [a service user](https://docs.devin.ai/api-reference/getting-started/teams-quickstart)
  and keep its key: `spool vault set DEVIN_API_KEY --for api.devin.ai`.
- Write `"provider": "devin"`, `"env": ["DEVIN_API_KEY"]`, `"billing": "credit"` and your Devin
  window from `pool.json` (such as `"windows": ["devin-max-week"]`) instead of `["claude-week"]`,
  and end the command with `"devin", "--organization", "org-ID", "--most-acus", "5"`. That ID
  stands at the top of the page with the service users.

These API sessions may cost credits. The example sets a five-ACU limit,
the unit that Devin counts in.

### Grok

- Connect [GitHub](https://grok.com/dashboard/integrations) with this repository.
- Make [a key](https://grok.com/dashboard/api-keys) for its cloud agents, which run at Cursor,
  and keep it: `spool vault set GROK_BUILD_API_KEY --for api.cursor.com`.
- Write `"provider": "grok"`, `"env": ["GROK_BUILD_API_KEY"]`, `"billing": "credit"` and
  `"windows": ["grok-week"]` instead of `["claude-week"]`, and end the command with `"grok"`.

These API sessions may cost credits. Set [a
limit](https://docs.grok.com/x-subscription/spending-caps) there too.

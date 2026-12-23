# Connect what you have

Spool works with the coding agents, plans, API credits and models you already
have. Each one becomes a **worker** in your **pool**, the file `pool.json`. It
says how to start the worker, which account pays and how much may be used.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/agents-dark.webp">
  <img src="images/agents.webp" alt="The Agents page of the app. Six workers, each with the computer it runs on, what pays for it and whether it is busy.">
</picture>

```sh
spool init my-pool --all-in --track claude-cli,codex --connect claude,codex
cd my-pool
```

The first command writes the files and contacts nobody. Enter the new folder before
running commands that use `pool.json`. Then follow the steps printed by `spool init`.
[Start](start.md) shows the whole way with real output.

## Choose the accounts

`--track` names the limits Spool should read. `--connect` switches workers on.
Leave out `--connect` to see what is left of your plans and start nothing.

| You have | `--track` | `--connect` | It also needs |
| --- | --- | --- | --- |
| Claude plan with a weekly limit | `claude-cli` | `claude`, `opus` | Node.js 22 and the `npm` step |
| The same with a limit for a few hours | `claude-cli-dual` | `claude`, `opus` | Node.js 22 and the `npm` step |
| A Claude plan that counts Fable apart | add `fable` | add `fable` | |
| ChatGPT plan with one Codex limit | `codex` | `codex` | |
| ChatGPT plan with two Codex limits | `codex-dual` | `codex` | |
| Google plan with Antigravity | `agy` | `agy` | |
| Grok plan | `grok` | `grok` | [A reader for the usage page](browser.md) |
| Devin Pro or Max | `devin-pro`, `devin-max` | `devin` | `--devin-workspace`, see [Devin](#devin) |
| Z.ai coding plan | `glm` | `glm` | `--glm-model`, `ZAI_CODING_PLAN_KEY` |
| OpenAI credits | `openai` | `openai` | `--openai-model`, a key, [a reader](browser.md) |
| Anthropic credits | `anthropic` | `anthropic` | `--anthropic-model`, a key, [a reader](browser.md) |
| Ollama on this computer | | | `--model NAME` |
| Another local server, such as LM Studio | | | `--model NAME --port 8000` |
| More computers | | | `--model NAME --peer ALIAS=MODEL`, see [several computers](three-macs.md) |

A worker whose limits cannot be read gets no work. If a row stays `unavailable`
in `spool usage --refresh`, the tool is missing or signed out, or your plan has other
limits than you named.

`--connect` needs `--all-in`. The pool then lets Spool use a plan to its end, so
read [what all-in may spend](all-in.md) first. Without both, workers for plans and
keys stay off, and each account is limited to five calls until you edit the pool.

To give one worker no new calls for a while, run `spool pool --off codex`, and later
`spool pool --on codex`. A call that already runs finishes.

## See who is signed in

```sh
spool access --refresh
```

Run it in the folder with your `pool.json`. Spool asks each tool's own status
command and never starts a sign-in. Antigravity's asks Google. Add `--fleet`
for your other computers.

| Tool | Sign in with | Spool can see |
| --- | --- | --- |
| Claude Code | `claude auth login` | `signed_in` or `signed_out` |
| Codex | `codex login` | `signed_in` or `signed_out` |
| Devin CLI | `devin auth login` | `signed_in` or `signed_out` |
| Antigravity | `agy login` | `signed_in` or `signed_out` |
| Grok Build | `grok login` | `signed_in` or `signed_out` |
| Gemini CLI | `gemini`, then `/auth` | `unknown` once it is installed |
| Cursor, OpenCode, GitHub Copilot, Goose, Qwen Code, Kimi, Kiro, Cline, Droid, Pi, Aider | its own way | `unknown` once it is installed |

Gemini CLI and those in the last row need [a worker added by hand](#use-any-other-agent).

`missing` means the tool is not on the path. `unknown` means it gave no clear
answer. A sign-in says nothing about the plan, its limits or its models.

Claude Code also tells when its sign-in ends, however much you use it. `ends_at` is the
moment from which that can happen. Sign in again before it.

People sign in themselves, on the computer that does the work. Spool copies no
sign-in, opens no credential store and prints no account names.

## What is special about each

### Claude Code

One of the steps installs a small reader with Anthropic's Agent SDK. It asks
Claude Code for its own `/usage` report and runs no model. It gives no reading
while paid extra usage is switched on.

`claude` runs Sonnet, `opus` runs Opus and `fable` runs Fable. They share one
account, so one works at a time. Fable uses up both limits. Name the ones a
mission may use in `allow_resources` if that matters.

### Codex

To find out how many limits your plan has, ask in the folder of the pool. The
answer has `recommended_track`:

```sh
python3 -I usage.py codex --inventory --limit-id codex --fetch
```

A plan that is used up still gets one, and you see which limit has nothing left and
when it comes back. An account that is blocked for another reason gets none.

### Antigravity

Spool reads the five-hour and the weekly limit of the **Gemini Models** group and
starts with `gemini-4-neon-low`. You can name another Gemini model of that group
in `pool.json`. `python3 -I usage.py agy --inventory --fetch` lists all groups.
The worker switches off paid credits, commands, files and links for its session.

### Devin

Devin needs an empty folder it already trusts. Make one outside your projects,
start `devin` in it once and accept. Then name it:

```sh
spool init my-devin --all-in --track devin-max --connect devin \
  --devin-workspace /absolute/path/to/empty-folder
```

This uses SWE High, which is free on some plans. Before every prompt the worker
asks the signed-in CLI whether that exact model is still free, and declines the
job if not. Two other ways:

- `--devin-model UID` uses a model that counts against your plan. Spool then needs
  [readings of its limits](usage.md#devin). On-demand credits can still be charged
  when a plan runs out, so check that setting with Devin.
- `--devin-preview UID` with `--follow-models` tries another model for as long as
  it is free.

Its models sometimes think for minutes and end without a word. The worker then asks for
the answer once more in the same session, so that the thinking is not lost.

`spool providers --refresh` lists the models of your plan by price. Spool never
starts Devin Cloud.

### Grok Build

The worker uses the installed CLI. What is left of the week comes from
[the usage page](browser.md), so Grok gets work only while that reader runs.

### Z.ai coding plan

The worker is Claude Code, pointed at Z.ai for that one call. Your own Claude
settings stay as they are. Use the key of the coding plan, not one of the paid API.
`python3 -I glm_usage.py --fetch --summary` shows both limits.

### API credits

Keys come from the environment or [the vault](vault.md), and on
[another computer](three-macs.md#use-a-coding-agent-there) from its own environment.
OpenAI needs `OPENAI_API_KEY` and `OPENAI_ORGANIZATION_ID`, and may need
`OPENAI_PROJECT_ID`. Anthropic needs `ANTHROPIC_API_KEY` and `ANTHROPIC_WORKSPACE_ID`.
A key for xAI, `XAI_API_KEY`, works with the worker `xai`, which you add
[by hand](protocol.md#the-pool).

A provider may go on charging after credits run out. Set a hard limit there.

### Local models

Spool asks the server on this computer only, without a password. That server can
still pass requests on, so switch its cloud features off. If answers of an Ollama
model cannot be used, add `"--response-schema"` to the worker's `command`, which asks
for a fixed form of answer, or `"--no-think"`, which asks for a direct one.

## Let an agent use its own tools

By default an agent sees only the files a job names and answers with text. Coding
agents are better at their own way of working: search the project, run its tests,
fix what breaks and try again. `--project` lets them:

```json
"command": ["python3", "-I", "/absolute/path/to/worker.py", "claude", "--allow-remote",
            "--model", "sonnet",
            "--project", "/absolute/path/to/repository", "--at", "main"]
```

It works with `claude`, `codex`, `grok` and [any other agent](#use-any-other-agent) on
macOS and Linux. For each job the worker makes a private copy of that commit, puts the
job's files on top and starts the agent inside it. What the agent leaves in the writable
files comes back as an ordinary proposal, which Spool checks and judges as always. If the
agent changed other files too, its summary names them.

- The copy shares the original's history but cannot change it, has no remote and
  is deleted afterwards.
- The agent's own sandbox keeps its writes inside the copy and `/tmp`. It can still
  **read** what your account can read, and its provider sees what it reads. Use an
  account or a computer that holds only what it may see.
- MCP servers of Claude Code, Codex and Grok stay off, because they act outside
  the copy. Only Spool's own are there: for the [Mac apps](hands.md) that a worker may
  use, and for [a shell that starts a browser](#let-it-test-in-a-browser). Codex skips
  your `config.toml` for the same reason, so name its model with `--model`.
- Variables that end in `KEY`, `TOKEN`, `SECRET` or `PASSWORD` are not passed on,
  so an agent on a plan stays on the plan.
- Give its jobs at least ten minutes in [`timeout_ms`](protocol.md#the-mission).
- `--replace` and `--quota-events` do not go with it.

### Prepare its copy

The copy holds only what is in Git. Installed packages and ignored files such as `.env`
are missing, so an agent often cannot run the tests. `--setup` runs a command in the copy
before the agent starts, and `--carry` copies a file or folder from your project. For
Node, add this to the command of the worker:

```json
"--setup", "npm ci --prefer-offline --no-audit --no-fund", "--carry", ".env"
```

For Python, let it make a new environment:

```json
"--setup", "python3 -m venv .venv && .venv/bin/pip install -r requirements.txt", "--setup-timeout", "600"
```

**The agent and its provider can read what you carry.** Take an `.env` with test values, not
one with real keys.

- `--carry` takes a path inside the project that is not in Git. Repeat it for each one. No
  link in it may lead out of the project. A build that you carry, such as `target`, still
  counts, because files that are the same keep the time they have in your project.
- `--setup` is run by `/bin/sh` once the files of the job are in place. It may take 300
  seconds, or what `--setup-timeout` says, up to an hour. This is part of the time of the
  call. What it leaves running is ended.
- It is outside the agent's sandbox and has all your rights, and so have the install
  scripts of packages. With `--ignore-scripts`, npm leaves those out. It gets the agent's
  variables, and in `SPOOL_PROJECT` the path of your project.
- If one of the two fails, takes too long or changes a file of the job, the agent does not
  start. With `--all-in`
  [another writer takes over](all-in.md#what-a-handoff-preserves).
  The [trace](live.md#follow-a-call-step-by-step) then has a failed step `setup`, without
  its output, which can hold keys. To see that, run the command in a fresh clone.
- Nothing that the two add becomes part of the answer.
- For a worker with a `host`, the command has to be one word without spaces or quotes. Give
  it the path of a script on that computer.

### Let it test in a browser

On a Mac, the sandboxes of Claude Code and Codex stop Chromium. With `--shell`, either one
gets a second shell where it starts:

```json
"--project", "/absolute/path/to/repository", "--at", "main", "--shell"
```

- Commands in it run in [a fence](../adapters/fence.py) of Spool's own. They write only in
  the copy and a temporary folder. They have no network, and on this computer they reach
  only servers that they started themselves.
- WebKit does not start in it. For Playwright, that means `--browser chromium`.
- What you set up in the agent does not count in there, such as folders it must not read.
- On Linux it needs a [bubblewrap](https://github.com/containers/bubblewrap) that knows
  `--bind-fd`.

## Use any other agent

Many agents speak the [Agent Client Protocol](https://agentclientprotocol.com), and Spool can
give jobs to any of them. Each one that was really tried is a row in
[`adapters/agents.json`](../adapters/agents.json). Add it with one command:

```sh
spool init my-pool --agent aider --project /absolute/path/to/repository
```

In a factory that is already there:

```sh
spool pool --add aider --project /absolute/path/to/repository
```

This writes the worker, contacts nobody, and gives that agent 20 calls, because
Spool cannot read what is left of its plan. Sign in with the agent's own command
first. `--project` needs macOS or Linux.

A row that is not tried yet cannot be added this way. Add it by hand, as below,
until a recording of a real session is in the repository.

For Cursor on its own plan, add these three parts to `pool.json`:

```json
{
  "groups": {"cursor": {"billing": "subscription", "slots": 1, "limit": 20}},
  "resources": {
    "cursor": {
      "group": "cursor", "units": 1, "context_bytes": 65536, "probe": true, "env": ["HOME"],
      "command": ["python3", "-I", "/absolute/path/to/worker.py", "acp", "--allow-remote",
                  "--project", "/absolute/path/to/repository",
                  "--keep", "~/.cursor", "--", "cursor-agent", "--trust", "acp"]
    }
  },
  "actions": {"cursor": {"writer": "cursor"}}
}
```

What follows `--` is the agent with its own arguments, such as a model. Spool cannot read
what is left of its plan, so set a limit yourself. This one allows 20 calls in all.
[Others](usage.md#limits-of-your-own) start over each week or month.

An agent without the protocol works too, if it takes a task and does it in the current
folder. Write `command` in place of `acp`. It gets the task on standard input, or where one
of its arguments says `{prompt}`. For Cursor, this goes after the `--`:
`cursor-agent -p --trust --force --output-format stream-json`.

Both work in [a copy of your project](#let-an-agent-use-its-own-tools), on macOS and Linux.
Spool puts [a fence](../adapters/fence.py) of its own around them:

- The agent writes only in the copy, in a scratch folder and in what `--keep` names. Name
  the folders with its sign-in and sessions, and no more. They have to exist. A setting that
  it changes there also counts when you start it yourself.
- It can still **read** what your account can read, ask its keychain and use the network.
  That includes servers on this computer, and every computer that lets you in over SSH
  without a question.
- The fence needs `sandbox-exec`, which every Mac has, or
  [bubblewrap](https://github.com/containers/bubblewrap) on Linux. Without it the agent does
  not start, and [`--probe`](#check-one-worker) says `unavailable`.
- On Linux, `/tmp` and `/run/user` are empty for it, because other programs keep their
  sockets there.
- macOS starts no sandbox inside another. If the agent uses one, turn it off, such as with
  `cursor-agent --sandbox disabled`.
- Spool gives it no connectors and says no when it asks to use one. What you set up in the
  agent itself is still there, and it may not ask.
- A key in the agent's own settings is still spent. Let the `billing` of its group say who
  pays.
- On [another computer](three-macs.md#use-a-coding-agent-there), put `fence.py` beside
  `worker.py`, write `--keep .cursor` without the `~/`, and leave out `env` and `{prompt}`.

`spool init` writes both files, and an update
[renews them](releases.md#what-an-update-brings-to-your-pool).

Cursor 2026.12.15 worked both ways. Gemini CLI 0.74.1 starts with `gemini --acp` and
`--keep ~/.gemini`, but did no work here, because Google turned down the personal account it
was signed in to.

These four ran once each in command mode and answered. Each has a recording in
`tests/agents/`:

| Agent | Command | The model that answered |
| --- | --- | --- |
| Aider | `aider --yes-always --message {prompt}` | The line that starts with `Model:` |
| OpenCode | `opencode run --format json {prompt}` | The JSON events do not name it. Spool reads `-m` when that flag is there |
| Goose | `goose run --no-session --stats -q -t {prompt}` | The quiet output does not name it. Spool reads `GOOSE_MODEL` |
| Pi | `pi -p --mode json --no-session {prompt}` | The JSON events name `message.model` |

OpenCode and Goose also speak the Agent Client Protocol. The recordings here are
of the command that was run.

These should work and are untested:

- With `acp`: `copilot --acp`, `qwen --acp`, `kimi acp`,
  `kiro-cli acp`, `cline --acp`, `droid exec --output-format acp-daemon`, `auggie --acp`,
  `kilo acp`, `vibe-acp`, `openhands acp`, `hermes acp`, `junie --acp=true`, and the adapters
  `pi-acp` and `amp-acp`.

### Add a row

1. Put one row in `adapters/agents.json`: the id, the name, the mark if Spool has
   one, `acp` or `command`, the program and its words, the folders to keep, and
   where the model is in the session.
2. Run the agent once, signed in as yourself. Do not go around a sign-in, a limit
   or the terms.
3. Save the session as `tests/agents/ID.json`, without account names, paths,
   keys or anything the agent read. The test replays that file. Nothing needs a
   network or an account later.
4. Set `"tried": true` on the row.

The recording holds the initialize result, the session, any events, the model
that answered, the mark, and what was left of the plan if the maker offers a
reading.

### Agents that cannot be used this way

| Agent | Why |
| --- | --- |
| Google Jules | Asynchronous cloud agent. Its CLI starts remote sessions and pulls results later; it does not take a task and do it in the current folder |
| Devin Desktop (formerly Windsurf) | Desktop IDE. Its agents run inside the app; the command line agent it ships is Devin CLI, which is built in |
| Gemini Code Assist | IDE extension for VS Code and JetBrains, with no separate headless agent; Gemini CLI covers the terminal |
| Zed Agent | Agent panel inside the Zed editor; Zed is an ACP client, not an ACP agent that another tool can start |
| Replit Agent | Web-only agent inside Replit |
| Bolt.new | Web-only app builder |
| Lovable | Web-only app builder |
| v0 | Web-only app builder; its API is a hosted service, not a local agent |
| Roo Code | VS Code extension, shut down on May 15 |

## Give a worker more room

A new worker takes 32 KB of input. For larger files, raise its `context_bytes` in
`pool.json`. How long an answer may take is up to the job, in its
[`timeout_ms`](protocol.md#the-mission). An agent that fails or takes longer is ended.
With `--all-in` the job passes on to another worker, and otherwise its next attempt
begins, or the job fails if that was its last one. These go into the worker's `command`:

| Option | For | What it does |
| --- | --- | --- |
| `--quota-events` | Claude Code, Z.ai | Notices when the plan refuses a call. The account then rests, and with `--all-in` the job passes on. `spool init --all-in` adds it |
| `--timeout 300` | all | Gives an answer at most 300 seconds, also when the job allows more |
| `--replace` | all | Asks for exact replacements instead of whole files. Saves output on long files |
| `--max-tokens 8000` | API and local servers | Limits an answer. 4096 without it |

Every worker that leaves the computer needs `--allow-remote`. After an edit of the
pool, start a running `spool queue work` again. It skips jobs that you added before
the edit, so [add those again](queue.md#when-a-job-does-not-get-done).

## Follow new models

The pool names no version for Claude, Codex and Grok, so the installed tool decides.
With `--follow-models` beside `--connect`, Spool picks it for Claude, Codex, Antigravity and
the included Devin model, and moves to a newer one of the same kind once that has
proved itself:

```sh
spool models --refresh
spool models --qualify --all-in --live
```

The first command reads which models your sign-ins offer. The second gives each
new one a tiny repair, which costs one call. A worker that follows gets no work
until its first model has passed, and none when the last good list is older than a
day. Add `--retry-failed --resource ID` to the second command to try one again.

`spool models --releases` reads the public model pages of five vendors and
changes no worker.

## Check one worker

Add `--probe` to a worker's own command. It sends no job:

```sh
python3 -I worker.py codex --allow-remote --probe
```

```json
{"version": 1, "state": "available", "evidence": "cli_present", "billing_class": "subscription"}
```

`available` means that a local server lists the model, that a CLI is installed, or
that a key is set. For Grok it also means that the CLI does not say you are signed
out. It does not prove that a plan covers the model or that an answer will be good.
Commands with `--live` ask this of a worker before they give it a job.

Over SSH, a worker on macOS or Linux also looks for its tool in `~/.local/bin`,
`/opt/homebrew/bin`, `/usr/local/bin` and `~/.lmstudio/bin`.

## On Windows

Python must be on the path as `python.exe`, and each tool as a real `.exe`. Spool
skips `.cmd` and `.bat` launchers. Write paths in `pool.json` with forward slashes.
`--project` does not work there yet.

## What a provider sees

- The goal, the files a job names, earlier findings and the failed check. Choose
  files that provider may see. Providers may keep prompts.
- Without `--project`, Claude Code, Codex, Grok and Devin are asked for text only, with
  their tools and MCP servers off. Their own settings and hooks, or a rule of your
  organization, can change that. A temporary folder is no sandbox.
- Spool counts calls and reads limits. It cannot see a bill or stop a charge.
- When Spool cannot tell whether a call is over, it keeps it reserved instead of
  trying again. A job that is passed on can cost two calls.

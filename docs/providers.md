# Connect your coding agents and models

Spool works with the coding agents, plans, API credits and models you already
have. Each one becomes a **worker** in your **pool**, the file `pool.json`. It
says how to start the worker, which account pays and how much may be used.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/agents-dark.webp">
  <img src="images/agents.webp" alt="The page Everything of the app with a made-up factory. The agents stand below their makers, each with its account, what is left of it, whether it works, and a switch to turn it off.">
</picture>

```sh
spool init my-pool --all-in --track claude-cli,codex --connect claude,codex
cd my-pool
```

The first command writes the files and contacts nobody. Enter the new folder before
running commands that use `pool.json`. Skip the printed `cd` step if you are already
inside that folder; follow the remaining steps.
[Start](start.md) shows the whole way with real output.

## Choose the accounts

`--track` names the limits Spool should read. `--connect` switches workers on.
Leave out `--connect` to see what is left of your plans and start nothing.

| You have | `--track` | `--connect` | It also needs |
| --- | --- | --- | --- |
| Claude plan | `claude-cli` | `claude`, `opus` | Node.js 22 and the `npm` step |
| A Claude plan that counts Fable apart | add `fable` | add `fable` | |
| ChatGPT plan | `codex` | `codex` | |
| Google plan with Antigravity | `agy` | `agy` | |
| Grok plan | `grok-cli` | `grok` | |
| Devin Max | `devin-max-cli` | `devin` | `--devin-workspace`, see [Devin](#devin) |
| Devin Pro | `devin-pro` | `devin` | The same, and [readings of your own](usage.md#devin-from-another-source) |
| Z.ai coding plan | `glm` | `glm` | `--glm-model`, `ZAI_CODING_PLAN_KEY` |
| OpenAI credits | `openai` | `openai` | `--openai-model`, a key, [a reader](browser.md) |
| Anthropic credits | `anthropic` | `anthropic` | `--anthropic-model`, a key, [a reader](browser.md) |
| Ollama on this computer | | | `--model NAME` |
| Another local server, such as LM Studio | | | `--model NAME --port 8000` |
| More computers | | | `--model NAME --peer ALIAS=MODEL`, see [several computers](three-macs.md) |

A worker whose limits cannot be read gets no work, unless you [choose a limit](usage.md#limits-of-your-own),
such as `--limit claude=12/5h` in place of its `--track`, or [allow it](usage.md#work-without-a-reading).
`spool usage --refresh` says why and what to do. On Windows, Grok and Devin Max need the
profiles `grok`, with [a reader for the usage page](browser.md), and `devin-max`.

`--connect` needs `--all-in`. The pool then lets Spool use a plan to its end, so
read [what all-in may spend](all-in.md) first. Without both, workers for plans and
keys stay off, and each account is limited to five calls until you edit the pool.

A factory can get one more of `claude`, `opus`, `fable`, `codex`, `grok` or `agy` later, as if
you had made it with it. What you changed in its pool stays:

```sh
spool pool --connect codex --track codex
```

To give one worker no new jobs for a while, and to let it go on later:

```sh
spool pool --off codex
spool pool --on codex
```

A call that already runs finishes. The [leader](lead.md#who-answers) may still ask it.

A session on the computers of Claude, Codex, Devin or Grok is [connected with one command
too](hosted.md#sessions-in-the-cloud).

## See who is signed in

```sh
spool access --refresh
```

Run it in the folder with your `pool.json`. Spool asks each tool's own status
command, which starts no sign-in. Antigravity's asks Google. Add `--fleet`
for your other computers.

| Tool | Sign in with | Spool can see |
| --- | --- | --- |
| Claude Code | `claude auth login` | signed in or signed out |
| Codex | `codex login` | signed in or signed out |
| Devin CLI | `devin auth login` | signed in or signed out |
| Antigravity | `agy login` | signed in or signed out |
| Grok Build | `grok login` | signed in or signed out |
| [Any other agent](#use-any-other-agent) | its own way | does not say, once it is installed |


**Not installed** means the tool is not on the path. Those that no agent here needs are only
counted. With `--json` each has its `state`: `signed_in`, `signed_out`, `missing`, or
`unknown` when it gave no clear answer. A sign-in says nothing about the plan, its limits or its models.

Where nobody is signed in, your [inbox](inbox.md) has one entry for the tool and the
computer. **Sign in** opens a terminal with the tool's own command, also for another
computer, through SSH. You sign in with the provider. Then Spool asks the tool, the entry
goes, and the jobs that wait go on. If it cannot ask just then, it says `unknown`, and a
shift asks later. The same without the inbox:

```sh
spool access --sign-in codex
spool access --sign-in codex --host studio
```

This needs macOS, or a Linux with `xdg-terminal-exec`. Elsewhere Spool says which command
to run yourself.

A second account of Codex, Claude Code or Grok on this computer has a settings folder of its
own. Sign in there once, then copy the worker, its action, its group, its windows and its
collector in `pool.json`, and give the copies names of their own, such as `codex-2`. Both
commands get the folder in front, as a full path:

```json
{"command": ["env", "CODEX_HOME=/home/you/.codex-work", "python3", "-I", "worker.py", "codex", "--allow-remote"]}
```

You can also write `CODEX_HOME`, `CLAUDE_CONFIG_DIR` or `GROK_HOME` into the `env` of both and
set it where Spool runs. Where it is not set, that worker gets no job, since the tool would
take your first plan. Each plan has its own limits, its own models and its own sign-in.
`spool access --sign-in codex-2` opens the sign-in of the second one. In the app it has a row
of its own in **Connections**, under **Sign-ins**. The name of a tool opens the first one of
that computer, also if the worker of another account is called like it. On Windows only the way
with `env` in the pool works. If you give an account or a worker another name in the file,
choose again how much Spool may use of it. The inbox reminds you.

Codex and Grok can also sign in from [your phone](phone.md). There **Sign in** opens no
window. The entry shows a code from the tool and opens the page of the provider, and you enter
the code there yourself. With `--code` the command does the same.

Claude Code also tells when its sign-in ends, however much you use it. `ends_at` is the
moment from which that can happen. Seven days before, there is an entry for it too.

Spool also asks by itself. It does so when a call ended and nobody knows why, and now and
then while `queue work` runs. Where nobody is signed in, no more calls go until somebody
has signed in, and the jobs that wait for it say so. A key that its provider refuses
gets one more call after a minute, and then one each hour.

## Behind a web proxy

Where a computer reaches the internet only through a proxy, or with certificates of a
company, your terminal says so in variables. Spool passes these on to the agents on this
computer, to what reads their usage, to `git` and `gh`, and to checks that run in no
[sandbox](sandbox.md): `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`,
`SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`, and the names that package installers have for a
certificate: `PIP_CERT`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `GIT_SSL_CAINFO`,
`CARGO_HTTP_CAINFO` and `NPM_CONFIG_CAFILE`. Their own settings files, such as `.npmrc`, do
not count in a check, because it has no home folder. `HTTP_PROXY` is not
among them, because a model on this computer would be asked through it too. An agent that
needs it gets it when `env` of its worker in `pool.json` names it. Spool's own reader of a
Z.ai plan uses only a proxy whose address begins with `http://`. What else Spool asks by
itself, such as OpenAI's and Anthropic's APIs or a page of news, does not go through a proxy.
`SSL_CERT_FILE` and `SSL_CERT_DIR` count there too, and for [the vault](vault.md).
`git` does not read those two. It takes the proxy and the certificate from your
`git config --global`, as in your terminal.

## When a tool updates itself

Agents update themselves, and a new version may write its answers in another way. So
Spool tries each new version once, at the same time as it asks who is signed in. The
installed tool does one made-up job in an empty home folder, and a stand-in on the same
computer answers in place of its provider. That takes about a second. It needs no
account, asks no model and costs nothing.

If the worker cannot read the answer, the agent rests, and `spool usage` and the app say
that its version answers in a way that this Spool does not understand. It is tried again
every ten minutes while `queue work` runs, and after each `spool access --refresh`. It
goes on by itself once a new version of the tool or of Spool fits. An
[`improve`](improve.md) program with `adapters/worker.py` in one of its areas gets the
defect as its next idea.

The installer of Claude Code keeps the version before for a while. If Spool understands
that one, its own jobs go on with it until a new version fits, and the agent does not rest.
The `claude` that you start yourself stays the newest.

This covers Claude Code, also with Z.ai, Codex and Grok Build, on macOS and Linux.
Antigravity and Devin cannot be led to a stand-in. How a tool behaves on a whole project,
at a limit or signed out is not tried. On a Mac the tool can reach nothing but the
stand-in, and nothing can write into your home folder.

People sign in themselves, for each computer that does the work. Spool copies no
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

Some plans have a limit for five hours and one for the week, others only the one for the
week. Spool counts what your plan has. To see it yourself, ask in the folder of the pool:

```sh
python3 -I usage.py codex --inventory --limit-id codex --fetch
```

A plan that is used up still gets an answer, and you see which limit has nothing left and
when it comes back. An account that is blocked for another reason gets none.

### Antigravity

Spool reads the five-hour and the weekly limit of the **Gemini Models** group and
starts with the newest `gemini-neon`. You can name another Gemini model of that group
in `pool.json`, with its version or without. `python3 -I usage.py agy --inventory --fetch` lists all groups.
The worker switches off paid credits, commands, files and links for its session.

### Devin

Devin needs an empty folder it already trusts. Make one outside your projects,
start `devin` in it once and accept. Then name it:

```sh
spool init my-devin --all-in --track devin-max-cli --connect devin \
  --devin-workspace /absolute/path/to/empty-folder
```

This uses the newest `swe-high`, which is free on some plans. Before every prompt the
worker asks the signed-in CLI whether that exact model is still free, and declines the
job if not. Three other ways:

- `--devin-free` allows every model that Devin lists as free, from whichever maker. With
  `--all-in --learn`, the queue tries them and goes on with those that do best. Some cost
  nothing because their maker is still testing them, so read there what happens to your code first.
- `--devin-model UID` uses a model that counts against your plan. Spool then needs
  [readings of its limits](usage.md#devin-from-another-source). On-demand credits can still be charged
  when a plan runs out, so check that setting with Devin.
- `--devin-preview UID` uses that one model for as long as Devin lists it as free.

Its models sometimes think for minutes and end without a word. The worker then asks for
the answer once more in the same session, so that the thinking is not lost.

`spool providers --refresh` lists the models of your plan by price, and from then on
`spool models` shows them too. `spool upkeep configure --integrations` lets Spool read them
again [by itself](integrations.md#let-it-happen-by-itself). This worker never starts Devin Cloud. [Another one](hosted.md#devin) can.

### Grok Build

The worker uses the installed Grok Build terminal CLI. What is left of the week comes from
[its own screen](usage.md#grok-and-devin-max). While that cannot be read, Grok still gets
work until it says that the week is used up.

[Cursor was renamed Grok Build](https://forum.cursor.com/t/cursor-is-now-grok-build/179623) on
November 30, 2026. The desktop app and its companion terminal UI are different products under
that name. Spool's `grok` worker uses the terminal CLI. The compatibility entry named `cursor`
in the table below still uses `cursor-agent` through ACP; the row retains the catalog's legacy
name for compatibility. Those names identify different connection paths, not separate brands
or evidence of separate accounts and quotas.

Keep existing settings and sign-ins. The vendor confirms that the desktop still reads
[`.cursor/`, while the terminal uses `.grok/`](https://forum.cursor.com/t/grok-build-cursor-folder/179689).
It also confirms that [legacy Linux paths are live data](https://forum.cursor.com/t/grok-build-3-33-38-install-directory-and-config-paths-still-shared-with-cursor-blocking-cleanup-and-causing-confusion/180404),
not files left over after the rename. Do not remove or rename them merely because of the new
branding. Existing `agent` command-line automations remain compatible.

### Muse Code

Meta's agent, connected [by its name](#use-any-other-agent):

```sh
spool init my-pool --connect muse --project /absolute/path/to/repository
```

It is started as `muse exec --json` in a copy of your project, inside Spool's fence and without
its own sandbox, because macOS starts none inside another. Spool reads its steps, its model and
its tokens, and tells apart that it is not signed in and that its plan is used up. Contributor
mode is off for these calls, so Meta does not train on them. With it, Meta gives you more
usage for the same plan. [Choose its model](#choose-its-model) in `pool.json`.

With `--track muse` in the same command, Spool reads what is left of the plan for these hours
and for the week, and gives Muse Code work only while there is something. It asks
`muse serve`, which costs no prompt. Meta calls that part of its protocol experimental. Without
`--track`, Spool [asks who pays](#use-any-other-agent).

All of this follows [Meta's documentation](https://dev.meta.ai/docs/muse-code) and the
[protocol it publishes](https://github.com/meta-models/muse-code-sdk). It was tried with a
stand-in, and not yet with an account.

### Z.ai coding plan

The worker is Claude Code, pointed at Z.ai for that one call. Your own Claude
settings stay as they are. The plan has a key of its own, which is not one of the paid
API. Press **Connect** in its row of the resource pool: Spool opens the page, you copy
the key under Plan Overview of your Personal Coding Plan and paste it, and the row shows
what is left. In a terminal, [`spool vault set ZAI_CODING_PLAN_KEY`](vault.md) keeps it.
`python3 -I glm_usage.py --fetch --summary` shows both limits.

### API credits

In an Anthropic organization's **Connect** dialog on macOS and Linux, sign in
through Claude Code or choose **Use a key**. To set up a sign-in, enter an exact
Claude model and review the pool change. Open **Connect** again to sign in.
When the terminal finishes, Spool asks [what is left of the credit](usage.md#credits-that-expire).
If you use a key instead, or connect an OpenAI organization, make the key
on the provider's page, paste it into Spool, then enter the remaining credit.
Keys come from the environment or [the vault](vault.md), and on
[another computer](three-macs.md#use-a-coding-agent-there) from its own environment.
OpenAI needs `OPENAI_API_KEY` and `OPENAI_ORGANIZATION_ID`, and may need
`OPENAI_PROJECT_ID`. Anthropic needs `ANTHROPIC_API_KEY` and `ANTHROPIC_WORKSPACE_ID`.
`XAI_API_KEY` works with the worker `xai`, and `META_API_KEY` for Meta's Muse models with
the worker `meta`. You add these two [by hand](protocol.md#the-pool).

OpenAI refuses Codex for an organization with promotional credit. The worker `openai`
asks the API itself, and that works.

Claude Code can work for an organization at Anthropic without a key that you copy. Sign it
in once more, with a folder of its own, so that your plan stays as it is:

```sh
spool init spool-home --connect claude-console --anthropic-model claude-sonnet-5-6
cd spool-home
spool access --sign-in claude-console
```

For an existing factory, use `spool pool --connect claude-console --anthropic-model
claude-sonnet-5-6` instead of `spool init`. Both commands create a new
`.spool/claude-console` folder and refuse to take over one already there. They do
not sign in or contact Anthropic. Pin a model that your organization can use.
Once signed in, [enter what is left of the credit](usage.md#credits-that-expire).

To set up a worker by hand instead:

```sh
CLAUDE_CONFIG_DIR=~/.claude-organization ANTHROPIC_CONFIG_DIR=~/.claude-organization claude auth login --console
```

[It opens the browser](https://code.claude.com/docs/en/authentication), where you choose
the organization. The worker belongs into a group with the billing `credit`:

```json
{"group": "anthropic", "units": 1, "context_bytes": 65536, "env": ["HOME"],
 "command": ["python3", "-I", "worker.py", "claude", "--console", "~/.claude-organization",
             "--model", "claude-sonnet-5-6", "--allow-remote", "--replace"]}
```

It gets no tools and answers at once, so there is a most that a call can cost. Claude Code
asks up to three more times when an answer is longer than `--max-tokens`, which is 32768
unless you set it. So much has to be left of the credit, and what a call did not need comes
back.

An organization can also reach a spending limit that it set itself. Anthropic then says
until when it refuses every call, and Spool waits until that day. If it says that the
balance is too low, Spool pauses the account and tries it again later.

A provider may go on charging after credits run out. Set a hard limit there.

### An account that shares its traffic

Some makers give more usage to an account if they may keep what it gets and train on it.
**Mark such an account**, because Spool cannot see what you agreed to:

```json
"openai-shared": {"billing": "credit", "slots": 2, "limit": 100000, "shared": true}
```

It then gets a job only if both are true:

- The [mission](protocol.md#the-mission) says `"public": true`. The [loop of
  improvements](improve.md) says so by itself for a public repository.
- GitHub answers that everybody can read the repository that `origin` names. Spool asks
  with your `gh` when you add or start the job, and once more right before such an account
  gets a job that waited in the queue. No answer means no.

If the repository became private meanwhile, `spool queue status` with the ID of a job says so.
Everything else goes to other accounts or waits: private repositories, folders without
one, talks with your [leader](lead.md), and a change that you sent back with a remark.
What you have not pushed yet goes along with a public job, and so do a
[note](queue.md#steer-a-job-with-a-note) for its agent and what its checks print.

OpenAI does this for single projects. Give that project a key of its own, and name it in the
worker beside your usual one:

```json
"openai-shared": {"group": "openai-shared", "units": 1, "context_bytes": 262144,
  "command": ["python3", "-I", "/absolute/path/to/worker.py", "openai", "--allow-remote",
              "--model", "MODEL", "--key", "OPENAI_SHARED_KEY"],
  "env": ["OPENAI_SHARED_KEY"]}
```

`spool vault set OPENAI_SHARED_KEY --for api.openai.com` keeps the key. An action has to name
the worker too. What goes beyond the daily amount is charged, so set a budget for the project
there. [A limit of yours](usage.md#limits-of-your-own) can say how many calls it gets in a day.

### Model gateways

Each worker asks for one text answer over Chat Completions. Both were tested with
stand-ins. Pick a model your key allows and check where the gateway sends the job.

| Gateway | `--model` |
| --- | --- |
| [OpenRouter](https://openrouter.ai/docs/guides/routing/provider-selection) | Model ID |
| [LiteLLM](https://docs.litellm.ai/docs/proxy/load_balancing) | Proxy alias |

Check that `python3 -I worker.py --help` lists the gateway. Add these parts to
[your pool](protocol.md#the-pool) by hand. Give the full path to `worker.py` and
replace `MODEL_ID`. Only the key's name goes in the file. Set its value in the
worker's environment.

```json
{
  "groups": {"gateway": {"billing": "api", "slots": 1, "limit": 5}},
  "resources": {
    "gateway": {
      "group": "gateway", "units": 1, "context_bytes": 65536, "probe": true,
      "env": ["OPENROUTER_API_KEY"],
      "command": ["python3", "-I", "/absolute/path/to/worker.py", "openrouter",
                  "--allow-remote", "--model", "MODEL_ID"]
    }
  },
  "actions": {"gateway": {"writer": "gateway"}}
}
```

The `openrouter` worker calls [OpenRouter over HTTPS](https://openrouter.ai/docs/api/reference/overview).
For LiteLLM, change `openrouter` to `litellm` and `OPENROUTER_API_KEY` to `LITELLM_API_KEY`.
Use a [restricted virtual key](https://docs.litellm.ai/docs/proxy/virtual_keys).
Only run this on a computer where you trust the proxy listening on `127.0.0.1`.
It receives the key over HTTP on port 4000, or the port you give with `--port`.

Both need `--allow api` even with `--all-in`. The five units above count worker
calls. A gateway can retry with another provider. Check prices and set a spending
limit there.
[A probe](#check-one-worker) checks for a key without testing access, models or credit.

### Local models

Spool asks the server on this computer only, without a password. That server can
still pass requests on, so switch its cloud features off. See Ollama's
[GPU hardware support](https://docs.ollama.com/gpu), including compatible NVIDIA GPUs.
Spool talks to the model server; the runtime manages acceleration, not Spool. If answers
of an Ollama model cannot be used, add `"--response-schema"` to the worker's `command`, which asks
for a fixed form of answer, or `"--no-think"`, which asks for a direct one.

Ollama can run only while a job needs it. Give the worker a port that nothing else
uses, and the folder with the models:

```json
"command": ["python3", "-I", "/absolute/path/to/worker.py", "ollama", "--model", "NAME",
            "--port", "11435", "--models", "~/.ollama/models"]
```

When nothing answers on that port, the worker starts Ollama there, with room for 65,536
tokens in each request. It ends about eight minutes after the last answer, also when the
job that started it ran out of time. Between jobs the model then takes space on the disk
only. A server that somebody else started is used
and never ended. On Windows the server ends with each call, so every job loads the model
again.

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
files comes back as an ordinary proposal, which Spool checks and judges as always. One that
it deleted is gone in the change too. If the agent changed other files, its summary names
them.

- The copy shares the original's history but cannot change it, has no remote and
  is deleted afterwards.
- When the checks turn its work down, the next attempt gets a new copy with the original files.
  What each attempt before it changed is there on a branch, such as `attempt-1`, whoever
  wrote it. So the agent can take over what was right.
- When its plan or its time runs out in the middle of the work, Spool keeps what it had changed
  by then. Whoever goes on with the job, another agent or the same one after the reset, finds it
  on the branch `unfinished-1`.
- The agent's own sandbox keeps its writes inside the copy and `/tmp`. It can still
  **read** what your account can read, and its provider sees what it reads. Use an
  account or a computer that holds only what it may see.
- On Linux the sandbox of Claude Code needs bubblewrap and socat. Without them it would run
  its commands outside of one, so Spool gives it no job until they are there.
- MCP servers of Claude Code, Codex and Grok stay off, because they act outside
  the copy. Only Spool's own are there: for the [Mac apps](hands.md) that a worker may
  use, and for [a shell that starts a browser](#let-it-test-in-a-browser). Codex skips
  your `config.toml` for the same reason, so name its model with `--model`.
- Variables that end in `KEY`, `TOKEN`, `SECRET` or `PASSWORD` are not passed on,
  so an agent on a plan stays on the plan.
- What the agent started and forgot, such as a server, ends with its call. On a Mac, one that
  it set apart from itself can go on.
- Give its jobs at least ten minutes in [`timeout_ms`](protocol.md#the-mission).
- `--replace` and `--quota-events` do not go with it.

Add `--no-subagents` to the worker command to turn off built-in sub-agents in Claude
Code, Codex or Grok while keeping its own project tools. Without that option, the
worker leaves the agent's sub-agent settings alone. Other workers refuse the option.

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

These need no plan that Spool can read. Install one, start it once, sign in, and connect it
by its name:

```sh
spool init my-pool --connect opencode --project /absolute/path/to/repository
```

In a factory that is already there:

```sh
spool pool --connect opencode --project /absolute/path/to/repository
```

The project has to be a Git repository with a commit, because each job begins with a copy
of the last one. A folder inside of it stands for all of it.

The app lists them too, under **Resources**, **Connections**, **Agents**, and copies the
command for each.

| Agent | Name | Tried here |
| --- | --- | --- |
| [Muse Code](https://dev.meta.ai/docs/muse-code) | `muse` |  |
| [Cursor](https://docs.grok.com/build) | `cursor` | Yes, 2026.12.15 |
| [GitHub Copilot](https://docs.github.com/en/copilot/how-tos/copilot-cli) | `copilot` | Yes, 1.0.129 |
| [Gemini CLI](https://geminicli.com/docs/) | `gemini` | Yes, 0.74.1 |
| [OpenCode](https://opencode.ai/docs/cli) | `opencode` | Yes, 1.19.6 |
| [Goose](https://goose-docs.ai/docs/quickstart) | `goose` | Yes, 1.64.0 |
| [Aider](https://aider.chat/docs/install.html) | `aider` | Yes, 0.86.2 |
| [Pi](https://github.com/earendil-works/pi) | `pi` | Yes, 1.11.0 |
| [Cline](https://docs.cline.bot/usage/cli-overview) | `cline` |  |
| [Kilo Code](https://kilo.ai/docs/code-with-ai/platforms/cli) | `kilo` | Yes, 7.11.2 |
| [Kiro](https://kiro.dev/docs/cli) | `kiro` |  |
| [Kimi Code](https://moonshotai.github.io/kimi-code/) | `kimi` | Yes, 2.12.0 |
| [Qwen Code](https://qwenlm.github.io/qwen-code-docs/) | `qwen-code` | Yes, 0.31.0 |
| [Mistral Vibe](https://docs.mistral.ai/vibe/code/overview) | `vibe` | Yes, 3.2.10 |
| [Droid](https://docs.factory.ai/cli/getting-started/quickstart) | `droid` |  |
| [Auggie](https://docs.augmentcode.com/cli/overview) | `auggie` |  |
| [Junie](https://junie.jetbrains.com/docs/junie-cli.html) | `junie` |  |
| [Amp](https://github.com/tao12345666333/amp-acp) | `amp` |  |
| [Hermes](https://hermes-agent.nousresearch.com/docs/) | `hermes` |  |
| [OpenHands](https://docs.openhands.dev/openhands/usage/cli/installation) | `openhands` | Yes, 1.16.0 |
| [GitLab Duo](https://docs.gitlab.com/user/gitlab_duo_cli/) | `duo` |  |
| [Continue](https://docs.continue.dev/cli/headless-mode) | `continue` | Yes, 1.5.47 |
| [Warp](https://docs.warp.dev/reference/cli/) | `warp` |  |
| [OpenClaw](https://docs.openclaw.ai/cli/agent) | `openclaw` | Yes, 2026.12.27 |
| [Crush](https://github.com/charmbracelet/crush) | `crush` | Yes, 1.2.1 |
| [Qoder](https://docs.qoder.com/cli/acp) | `qoder` |  |
| [CodeBuddy](https://www.workbuddy.ai/docs/cli/acp) | `codebuddy` |  |
| [IBM Bob](https://bob.ibm.com/docs/shell/features/acp) | `ibm-bob` |  |
| [Poolside](https://github.com/poolsideai/pool) | `poolside` |  |
| [Stakpak](https://github.com/stakpak/agent) | `stakpak` |  |

This contacts nobody. Spool looks for the program on `PATH` and at least one of the
folders in its [catalog entry](../adapters/agents.json).
`--project` needs macOS or Linux, or [WSL2](#on-windows).

For GitHub Copilot, check that `~/.copilot` exists. Even an empty
[Linux cache](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-config-dir-reference)
(`~/.cache/copilot`) passes the folder check. **Connected** in the app means the pool has
a worker. Setup does not test a session. Jobs run
[`copilot --acp`](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server)
over standard input and output. GitHub lists ACP as a public preview.

The agent's own settings decide who pays, and Spool cannot see that. It can be a plan that
stops by itself, a plan that goes on for money when it is used up, or a key that is paid by
use. So a terminal asks you once whether Spool may give it work although that can cost money:

- **Yes**, or `--may-cost-money`: it works like a plan, until its provider refuses it. Say
  this also if you know that its plan stops by itself.
- **No**, or nobody there to ask: it only works where you [allow](all-in.md#what-you-allow)
  `api`, for example with `spool queue work --all-in --allow api --live`. `--all-in` alone
  leaves it out.

A "no" can become a "yes" later. The inbox asks once work waits that nobody else may do, and
this says it at any time:

```sh
spool pool --connect opencode --may-cost-money
```

For a "no" again, write `api` as the `billing` of its group in `pool.json`.

Spool sets no number of calls. Would you like one? Write a `limit` for its group.

Without a version under **Tried here**, Spool has no completed job on record.
[Hand in a first run](#hand-in-a-first-run) if it works for you.

### Choose its model

An agent works with the model of its own settings. Muse Code, OpenCode, Goose, Aider and Pi
also take one from the pool. Put it before `--` in the worker's `command` in `pool.json`:

```json
["--model", "muse-spark-1.3", "--effort", "high", "--", "muse", "exec"]
```

`--effort` says how hard to think, in the agent's own word. Muse Code, Aider and Pi take it.

### Connect one by hand

Check the [interfaces of tools outside the catalog](#tools-outside-the-catalog).
For an agent that speaks the
[Agent Client Protocol](https://agentclientprotocol.com), add these three parts
to `pool.json`:

```json
{
  "groups": {"my-agent": {"billing": "api", "slots": 1, "limit": 20}},
  "resources": {
    "my-agent": {
      "group": "my-agent", "units": 1, "context_bytes": 65536, "probe": true, "env": ["HOME"],
      "command": ["python3", "-I", "/absolute/path/to/worker.py", "acp", "--allow-remote",
                  "--project", "/absolute/path/to/repository",
                  "--keep", "~/.config/my-agent",
                  "--", "my-agent", "acp"]
    }
  },
  "actions": {"my-agent": {"writer": "my-agent"}}
}
```

What follows `--` is the agent with its own arguments, such as a model. With `api` it only
works where you allow that, because a key can cost money. If a plan pays that stops by
itself, write `subscription`. The `limit` allows 20 calls in all, and you can leave it out.
[Others](usage.md#limits-of-your-own) start over each week or month.

An agent without the protocol works too, if it takes a task and does it in the current
folder. Write `command` in place of `acp`. It gets the task on standard input, or where one
of its arguments says `{prompt}`. The worker's `--model` and `--effort` go where they say
`{model}` and `{effort}`. Without them, the argument before goes too. Spool reads the answer,
the model and the tokens from the events of Claude Code, Codex, OpenCode, Pi and Muse Code, and
from what OpenClaw prints with `--json`. From any other it takes the last lines as its answer.
An agent with the protocol tells its tokens while it works or when it is done, as Gemini CLI and
Qwen Code do. Not each of them does. A line among the events or messages that is none, such as
a notice, changes nothing.

If the trace of its first job says that it stopped before it was done, start what follows `--`
yourself in the project. Spool does not keep what the agent wrote about its error, because
that can hold keys.

Both work in [a copy of your project](#let-an-agent-use-its-own-tools), on macOS and Linux.
Spool puts [a fence](../adapters/fence.py) of its own around them:

- The agent writes only in the copy, in a scratch folder and in what `--keep` names. Name
  the folders with its sign-in and sessions, and no more. They have to exist, but for one in
  `~/.cache`, which Spool makes again when you emptied that. A setting that it changes there
  also counts when you start it yourself.
- It can still **read** what your account can read, ask its keychain and use the network.
  That includes servers on this computer, and every computer that lets you in over SSH
  without a question.
- The fence needs `sandbox-exec`, which every Mac has, or
  [bubblewrap](https://github.com/containers/bubblewrap) on Linux. Without it the agent does
  not start, and [`--probe`](#check-one-worker) says `unavailable`.
- On Linux, `/tmp`, `/run/user`, `~/.docker/desktop`, `~/.docker/run` and the folders where
  LXD, Incus, libvirt and Podman listen are empty for it, because other programs keep their
  sockets there.
- macOS starts no sandbox inside another. If the agent uses one, turn it off, such as with
  `cursor-agent --sandbox disabled`.
- Spool gives it no connectors and says no when it asks to use one. What you set up in the
  agent itself is still there, and it may not ask.
- A key in the agent's own settings is still spent. Let the `billing` of its group say who
  pays.
- On [another computer](three-macs.md#use-a-coding-agent-there), write `--keep .cursor`
  without the `~/`, and leave out `env` and `{prompt}`.

`spool init` writes `worker.py` and `fence.py`, and `spool peer` does so on another
computer. An update [renews them](releases.md#what-an-update-brings-to-your-pool).

Copilot CLI 1.0.129, Gemini CLI 0.74.1, Crush 1.2.1, Mistral Vibe 3.2.10, Qwen Code 0.36.0,
Kimi Code 2.12.0 and OpenClaw 2026.12.27 did a small job here with a stand-in for their models.
Each of them tells Spool when its plan is used up, when nobody is signed in and when there is no
such model. Nobody has tried them here with an account of their makers yet. Three things to know:

- Gemini CLI reads a key in `~/.gemini/.env` only in a folder that you trust, and Spool works in a
  new copy each time. A key in `~/.env` works, and so does its own sign-in.
- Cline works this way only with an account of Cline or ChatGPT. It says that nobody is signed in
  if you gave it a key of another provider.
- Kimi Code and OpenClaw need Node 24. If v0.1.62 or an older Spool wrote your OpenClaw worker,
  add `--json` after `exec` in `pool.json`. Without it, Spool sees neither its model and tokens nor
  that its plan is used up.

### Tools outside the catalog

Spool has no named worker or completed job on record for these tools.
Their makers document the interfaces below. Check permissions and costs
before you [connect one by hand](#connect-one-by-hand).

- **Agent Client Protocol (ACP)**. [Ante](https://github.com/AntigmaLabs/ante),
  [Autohand Code](https://github.com/autohandai/code-cli/blob/main/docs/guides/ACP.md),
  [Command Code](https://commandcode.ai/docs/acp),
  [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/bundle/acp-app/README.md),
  [MiMo Code](https://mimo.xiaomi.com/mimocode/cli-options),
  [MiniMax Code](https://code.minimax.io/docs/cli/quick-start),
  [TRAE CN](https://docs.trae.cn/cli_agent-client-protocol).
- **A command that takes one task**. [oh-my-pi](https://omp.sh/docs/headless),
  [OpenClaude](https://github.com/Twigpine/openclaude/blob/main/README.md),
  [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent/blob/f6c49cf4541438e2d57a5356cd6544ae7af29629/crates/pa-cli/src/args.rs#L365-L373),
  [Rovo Dev](https://support.atlassian.com/rovo/docs/rovo-dev-cli-commands/),
  [ZCode](https://github.com/zai-org/ZCode/blob/main/apps/zcode-cli/README.md).

[Reasonix](https://github.com/esengine/DeepSeek-Reasonix) also documents ACP. Its maintainers have stopped releasing fixes.
The [Codebuff](https://github.com/CodebuffAI/freebuff) project now points to Freebuff.
[Freebuff](https://freebuff.com/perspectives/blog/decision-guide/how-to-pick-a-free-claude-code-alternative-when-the-pricing-keeps-changing) describes its CLI as interactive only.
For an interactive tool, [hand off a reviewed commit](apps-many-agents.md#work-from-a-git-workspace)
and connect a worker separately.

### Hand in a first run

In a clone of Spool, with the agent installed and signed in as yourself:

```sh
python3 adapters/agents/record.py muse
```

It gives the agent one small job in a new folder and costs one call. When the job is done, it
writes what the agent printed to `adapters/agents/`, and the version to
[`adapters/agents.json`](../adapters/agents.json). Read the file, because only you know what is
private in it. Then open a pull request with both. From then on a test reads that run without
an account.

An agent that is missing is one more line in `adapters/agents.json`: how it is started, the
folders with its settings, its documentation and [its mark](../desktop/public/brands/NOTICE.txt).
Do not go around a sign-in, a limit or anybody's terms for it.

### Go on from another app

These apps give every task a Git worktree of its own. For Spool that is a project like any
other. Connect an agent with the folder of a workspace, and it starts from the commits there.

| App | Where its workspaces are |
| --- | --- |
| [Conductor](https://www.conductor.build/docs/concepts/git-worktrees) | `~/conductor/workspaces` |
| [Paradev](https://docs.paradev.com/migrate-from-conductor) | `~/.paradev/worktrees` |
| [Emdash](https://github.com/generalaction/emdash) | `~/emdash/worktrees` |
| [T3 Code](https://github.com/pingdotgg/t3code) | `~/.t3/worktrees` |

Changes that are not committed stay where they are. A folder that you chose yourself in the
app's settings works as well. The [guide to apps for many agents](apps-many-agents.md) distinguishes recognized workspaces from other tools.

### Agents that cannot be used this way

| Agent | Why |
| --- | --- |
| [Google Jules](https://jules.google/docs/changelog/2026-10-29) | Google made Jules read-only after November 11, 2026 and announced service retirement on December 31, 2026. It cannot start new sessions. Google is consolidating its coding tools around Antigravity. |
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
`pool.json`. An agent with [`--project`](#let-an-agent-use-its-own-tools) opens the files
itself, so for it only the goal, the notes of others and what the checks said count.
A local model also needs a context with room for them and for the answer. Spool
tells Ollama how much. Any other server has an option for it, such as `-c` of llama-server.
When it is too little, `spool trace` says so. How long an answer may take is up to the job, in its
[`timeout_ms`](protocol.md#the-mission). An agent that fails or takes longer is ended.
With `--all-in` the job passes on to another worker, and otherwise its next attempt
begins, or the job fails if that was its last one. These go into the worker's `command`:

| Option | For | What it does |
| --- | --- | --- |
| `--quota-events` | Claude Code, Z.ai | Checks every line that the tool writes before its answer counts. When the plan refuses a call, the account rests, and with `--all-in` the job passes on. Claude Code tells that without this too. `spool init --all-in` adds it |
| `--timeout 300` | all | Gives an answer at most 300 seconds, also when the job allows more |
| `--replace` | all | Asks for exact replacements instead of whole files. Saves output on long files |
| `--max-tokens 8000` | API and local servers | Limits an answer. 4096 without it. An answer that is cut off there is a used attempt |

Every worker that leaves the computer needs `--allow-remote`. After an edit of the
pool, start a running `spool queue work` again. It skips jobs that you added before
the edit, so [add those again](queue.md#when-a-job-does-not-get-done).

## Follow new models

A worker that names no exact model follows by itself. The pool names none for Codex and
Grok, `opus` or `sonnet` for Claude, `gemini-neon` for Antigravity and `swe-high` for
Devin, so the newest of that kind is used as soon as the account's tool lists it. One that
the tool no longer lists is replaced in the same way. With `--all-in --learn`, the queue
also [tries models it does not know](queue.md#learn-from-results) and goes on with those
that do best.

```sh
spool models
```

**Offered** holds the models that each account's tool listed last, and their efforts. For Devin
it also says the **price** in its plan, and whether your worker is **allowed** to use the model.
**Work** holds a row for each kind of job, agent and model of the last two weeks, with how
many went well and the usual time. Its **state** says whether the queue uses this model,
still tries it or has left it. The app shows the same in the details of an agent.

To keep an agent on one model, put its exact name behind `--model` in the worker's
`command`.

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

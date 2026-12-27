<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/story-still-dark.svg">
  <img src="docs/images/story-still.svg" alt="Every tool in one loop: a still from Spool’s animated story.">
</picture>

[Watch the animated story (light)](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story.svg) · [Dark version](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story-dark.svg)

# Spool

Every coding agent is one more thread that wants something from you. Spool winds them
into one. It hands out the work to the agents, models and computers you already have,
keeps what a test proves, and asks only what you alone can decide. It is free and open
source, for macOS, Linux and Windows.

[Install Spool](#install) · [Get the desktop app](https://spoolsf.com/#get) ·
[Read the docs](docs) · [★ Star Spool on GitHub](https://github.com/ashlrai/spool) ·
[Join Discord](https://discord.gg/rtBcPuDJxG)

[![GitHub stars](https://img.shields.io/github/stars/ashlrai/spool?style=flat&logo=github&label=stars)](https://github.com/ashlrai/spool)
[![Release asset downloads](https://img.shields.io/github/downloads/ashlrai/spool/total?style=flat&label=release%20asset%20downloads)](https://github.com/ashlrai/spool/releases)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/rtBcPuDJxG)

<sub>Release asset downloads are file requests, not unique installs or active factories.</sub>

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/readme-factory-loop-still-dark.svg">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme-factory-loop-still.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-factory-loop-teaser-dark.svg">
  <img src="docs/images/readme-factory-loop-teaser.svg" alt="Illustrative Spool factory: 30 example jobs grouped by coding-tool and persistent-agent marks, circulating around the infinity loop. Subscriptions, hosted agents, local models and three computers are represented. Not live data.">
</picture>

*Illustration based on Spool's Home loop; counts and motion are an example, not live telemetry.* The brief animation stops on its own.

[Watch the continuous loop (light)](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/readme-factory-loop.svg) · [Dark version](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/readme-factory-loop-dark.svg)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-live-dark.webp">
  <img src="docs/images/readme-live.webp" alt="Spool desktop Live view, with resource allowances, running and completed agent jobs, and a leader conversation in one window.">
</picture>

*Spool desktop, captured from the app at v0.1.31 with an example factory on December 27, 2026.
The figures, jobs and conversation are illustrative, not a live performance claim.*

## A factory that knows itself

Spool's [map](docs/map.md) puts its ontology, topology and telemetry together:

- **Ontology**: accounts, agents, models, computers, jobs, checks and changes are named and related.
- **Topology**: the map connects work to its execution location and the account it uses.
- **Telemetry**: recent outcomes, faults and available allowances help the router choose the next job.

That record lets the [improvement loop](docs/improve.md) turn verified results into better decisions.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-fleet-branching-dark.svg">
  <img src="docs/images/readme-fleet-branching.svg" alt="Example fleet topology showing local and peer computers, provider-hosted sessions, accounts and model relationships, quota, queue and verification telemetry, persistent agents and planned hosted factory continuity. Not live data.">
</picture>

*Selected demo routes, drawn from the desktop test fixture. Provider-hosted sessions are distinct from the planned hosted factory service ([#563](https://github.com/ashlrai/spool/issues/563)).*

## What it is made of

| Piece | What it does | See it | Code |
| --- | --- | --- | --- |
| [Balancer](docs/all-in.md#who-gets-the-next-job) | Gives a job first to the plan that would lose its rest soon, and to a model of your own when no plan is left | `spool plan mission.json --all-in` says who and why | [engine.rs](src/engine.rs), [pace.rs](src/pace.rs) |
| [Router](docs/queue.md#learn-from-results) | Learns from results which model, at which effort, does which kind of job well | 1 job in 20 tries something new | [outcomes.rs](src/outcomes.rs) |
| [Proof](docs/checks.md) | Believes a check, never an agent. A repair needs a test that fails without it | `spool up spool-demo`, without an account | [checks.rs](src/checks.rs), [prove.rs](src/prove.rs) |
| [Inbox](docs/inbox.md) and [leader](docs/lead.md) | One list of what only you can decide, and one agent that knows how everything stands | `spool inbox` | [inbox.rs](src/inbox.rs), [lead.rs](src/lead.rs) |
| [Map](docs/map.md) | Knows every account, model, computer, agent and job, and how they hang together | `spool map` | [map.rs](src/map.rs) |
| [Loop](docs/improve.md) | Finds what to improve, has it written, landed, read by another account and repaired | [19 changes in one night](#a-good-nights-work) | [improve.rs](src/queue/improve.rs) |

[Why it is built this way](docs/design.md) is one page.

## Install

```sh
curl -fsSL https://spoolsf.com/install.sh | sh
spool up spool-demo
```

The first line puts [one program](site/install.sh) on your computer, which [keeps
itself up to date](docs/releases.md#keep-spool-up-to-date). It says what to do if
your shell does not find `spool`. With Homebrew on a Mac or Linux:
`brew tap ashlrai/spool https://github.com/ashlrai/spool && brew install ashlrai/spool/spool`.
On Windows, use `irm https://spoolsf.com/install.ps1 | iex`. On macOS and Linux,
the installer needs curl, trusted CA certificates and a SHA-256 checksum tool.
Spool also needs Git and Python 3.9 or newer, and GitHub's [`gh`](https://cli.github.com)
for its updates. End the line with `| sh -s -- --app` to get the
[app](https://spoolsf.com/#get), too, [on Windows a little differently](docs/releases.md).
To build it yourself with Rust 1.89:
`cargo install --locked --git https://github.com/ashlrai/spool.git ashlr-spool`

The second line takes a few seconds, needs no account and stays on your
computer. It prints this, and what to do next:

```diff
Spool tried two ways to fix three small bugs.

  One quick writer            fixed 1 of 3 for 3 units
  Two readers and a writer    fixed 3 of 3 for 7 units

It kept the second way and used it on a new bug. The test passed:

 def solve(times):
-    return min((t for t in times if t >= 0), default=0)
+    return max((t for t in times if t >= 0), default=0)
```

In a terminal, most commands print text for you. In a pipe, most print JSON for
your agents.

An agent can also do all of it for you. Tell yours:

> Set up Spool for this project. Follow https://spoolsf.com/llms.txt

## Connect what you have

Spool uses the tools you are already signed in to. Name yours. `spool` alone prints
the first line with those it finds:

```sh
spool init factory --all-in --track claude-cli,codex,agy --connect claude,codex,agy
cd factory
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool access --refresh
spool usage --refresh
```

The first command contacts nobody. `npm`, from Node.js 22, installs what reads
Claude's usage. The last two show who is signed in, how much each plan has left
and when it comes back, or what is missing. If a plan also has a limit for a few
hours, name it `claude-cli-dual` or `codex-dual`. To begin with a model on your own
computer, use `spool init factory --model NAME`.

No agent has started yet. Read [what all-in may spend](docs/all-in.md) before
you give it work. [Start](docs/start.md) shows the whole way to a first proven
change.

## Then let it work

<details>
<summary>Explore the animated factory map: computers, accounts, agents and models</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/map-dark.svg">
  <img src="docs/images/map.svg" alt="A map of the factory that builds Spool. Threads lead from Spool to each computer, from there to accounts and tools such as Antigravity, Devin and Ollama, and on to the models they call. A light runs along each thread that works. A dashed one leads to an account whose limit is used up.">
</picture>

</details>

*Historical app-drawn factory map from December 23, 2026.*

A job goes to whoever suits it
and has room, on any of your computers. [Results decide](docs/queue.md#learn-from-results)
which model gets which kind of work. When a plan runs dry or an agent gives up,
[the next one takes over](docs/all-in.md#what-a-handoff-preserves) with what was found so
far. It can [go on until you say stop](docs/queue.md#keep-it-running), also after a restart.
Four guides show it step by step: [Claude Code and Codex
together](docs/claude-code-and-codex.md), [a weekly limit before it
resets](docs/weekly-limit.md), [work overnight](docs/overnight.md), and [a strong or a cheap
model](docs/strong-or-cheap.md).

<details>
<summary>Explore the animated resource spools: remaining plan allowance and reset times</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/spools-dark.svg">
  <img src="docs/images/spools.svg" alt="Spools of thread, one for each limit of the plans and credits in the factory that builds Spool. A full spool has all of its limit left, a thin one little, and an empty one shows its bare core. Beside each stands what is left, when it starts over and whether it lasts until then.">
</picture>

</details>

What is left of a plan when it starts over is lost. So a plan that would keep some goes
first, one that runs out anyway waits, and a model of your own takes what no plan can.
[Who gets the next job](docs/all-in.md#who-gets-the-next-job) has the whole order.

You can watch, or not. Follow every call as it happens and
[leave a note](docs/queue.md#steer-a-job-with-a-note) for the next agent on a job.
Do it in the app, [on your phone](docs/phone.md), or in
[Telegram, Slack, Discord or email](docs/chat.md).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/leader-dark.svg">
  <img src="docs/images/leader.svg" alt="The Leader view in a made-up factory: an agent answers a question and explains what it inspected.">
</picture>

The [leader](docs/lead.md) is a place to steer the factory; the screenshot above is
an example conversation, not a real operator’s messages.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/changes-dark.webp">
  <img src="docs/images/changes.webp" alt="An example Spool change review showing the patch to a source file before acceptance.">
</picture>

*Example change review, captured from the desktop app with a synthetic project.*

## A good night's work

The third part of the film above is a real night. For two hours Spool worked on
itself while nobody was awake. It started 35 times and merged 19 changes. Six
more broke another check, two were turned down by the second agent, and eight
times there was nothing worth changing. They are in this repository, by the author
[Spool](https://github.com/ashlrai/spool/commits/main?author=spool@localhost).

<a href="https://spoolsf.com/numbers">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers-dark.svg">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.svg" alt="How many changes of Spool are verified, and since when. The page behind this picture says how to count them yourself.">
</picture>
</a>

## What it works with

| | |
| --- | --- |
| Agents | Claude Code, Codex, Grok Build, Devin and Antigravity. [By their name](docs/providers.md#use-any-other-agent) also Muse Code, Grok Build's former Cursor ACP connection, GitHub Copilot, OpenCode, Goose, OpenClaw and many more, and any that speaks the Agent Client Protocol |
| Persistent agents | OpenAI's dot, Claude Duet, Instinct, Grok Bot, Devin Bot and Meta Muse. They can [take jobs from one list](docs/persistent-agents.md) and so work on a project together. Nobody has seen Meta Muse do a job here yet |
| Apps for many agents | Conductor, Paradev, Emdash and T3 Code. Spool [goes on from their workspaces](docs/providers.md#go-on-from-another-app) |
| Models by key | OpenAI, Anthropic, xAI, Meta and Z.ai's coding plan |
| Models at home | Ollama, and anything that speaks the OpenAI protocol, such as LM Studio or vLLM |
| Computers | macOS, Linux and Windows, and every other Mac or Linux computer you reach [over SSH](docs/three-macs.md) |
| Mac apps | [The ones you list](docs/hands.md). An agent reads their windows as text and uses them in the background |
| Anything else | A program that [reads a job and answers](docs/protocol.md) in JSON |

For games, bring the engine and checks you already use. [Game development](docs/game-development.md)
shows how to start with one gameplay, tool or build change that a test can prove.

## What you stay in charge of

- **Your code.** Results wait as patches or on a branch of their own. Nothing is
  merged or released until you [turn that on](docs/improve.md#give-it-full-authority).
- **Your keys.** Agents can [use a key without ever seeing it](docs/vault.md).
- **Your money.** Paid models run only after you allow them. Spool buys nothing.
  It cannot see a provider's bill, so set hard limits there too.
- **Your files.** An agent gets the files picked for its job. With
  [its own tools](docs/providers.md#let-an-agent-use-its-own-tools) it can read
  what your account can. Run only checks and agents you trust. A
  [sandbox](docs/sandbox.md) can hold the checks of a job.

## Build it with us

New to Spool? [Try a scheduling case](CONTRIBUTING.md#make-a-first-contribution) with the CLI.
It runs locally with no account. If you want to contribute, add a small regression case next.

Every week, allowance that somebody paid for runs out unused. With Spool it goes into your
own projects and, if you say so, into an open one. For Spool itself, tell your agent:

> Help build Spool. Follow AGENTS.md in https://github.com/ashlrai/spool

It takes an issue that is
[ready for an agent](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22agent+ready%22),
proves its change and sends it, as [AGENTS.md](AGENTS.md) says. For any other project that
offers such issues, [`spool contribute OWNER/REPO`](docs/contribute.md) does the same, with
what would run out unused. [CONTRIBUTING.md](CONTRIBUTING.md) is for people, and on
[Discord](https://discord.gg/rtBcPuDJxG) we talk about what comes next.

## Star history

If Spool helps your work, [star it on GitHub](https://github.com/ashlrai/spool)
so others can find it.

<a href="https://github.com/ashlrai/spool">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/numbers/stars-dark.svg">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/numbers/stars.svg" alt="GitHub star count and growth over time, sampled from dated public repository counts.">
</picture>
</a>

The chart keeps the latest observed count from each UTC day, including decreases
when stars are removed. Unmeasured days are gaps. [How Spool counts](docs/numbers.md).

[MIT](LICENSE), by [Ashlr.AI](https://github.com/ashlrai)

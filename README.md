<picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/main/brand/spool-lockup-dark.svg">
    <img src="https://raw.githubusercontent.com/ashlrai/spool/main/brand/spool-lockup.svg" width="260" alt="Spool">
</picture>

<details open>
<summary>Hide or show the animated Spool story</summary>

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/story-still-dark.svg">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/story-still.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/story-dark.svg">
  <img src="docs/images/story.svg" alt="Every tool in one loop. Sixty-four tools start in a tangle, line up on a map around Spool, work through a historical night and end as beads on one endless loop.">
</picture>

</details>

*Spool’s original animated story, December 2026.*

[Watch the animated story (light)](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story.svg) · [Dark version](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story-dark.svg) · [Still (light)](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story-still.svg) · [Still (dark)](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/story-still-dark.svg)

# Spool

Every coding agent is one more thread that wants something from you. Spool winds them
into one. It hands out the work to the agents, models and computers you already have,
keeps what a test proves, and asks only what you alone can decide. It is free and open
source, for macOS, Linux and Windows.

[Install Spool](#install) · [Get the desktop app](https://spoolsf.com/#get) ·
[Read the docs](docs) · [★ Star Spool on GitHub](https://github.com/ashlrai/spool) ·
[Join Discord](https://discord.gg/rtBcPuDJxG)

Building business software? [SMB, enterprise and government contracting examples](docs/business-software.md) · [Contact the team](https://spoolsf.com/contact).

[![GitHub stars](https://img.shields.io/github/stars/ashlrai/spool?style=flat&logo=github&label=stars)](https://github.com/ashlrai/spool)
[![Release asset downloads](https://img.shields.io/github/downloads/ashlrai/spool/total?style=flat&label=release%20asset%20downloads)](https://github.com/ashlrai/spool/releases)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/rtBcPuDJxG)

<sub>Release asset downloads are file requests, not unique installs or active factories.</sub>

<a href="https://spoolsf.com/numbers">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers-dark.svg">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.svg" alt="How many changes of Spool are verified, and since when. The page behind this picture says how to count them yourself.">
</picture>
</a>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-home-dark.webp">
  <img src="docs/images/readme-home.webp" alt="Spool Home: the software factory in one window, with current work, resource pool, verified results, and the leader.">
</picture>

*Actual Spool v0.1.35 application UI, rendered with a synthetic example factory.
No production accounts, jobs or results are shown. [Capture notes](https://github.com/ashlrai/spool/blob/main/docs/images/readme-capture.md).*

## Every tool in one loop

<picture>
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/readme-app-loop-still-dark.png">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme-app-loop-still.png">
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-app-loop-dark.gif">
    <img src="docs/images/readme-app-loop.gif" width="808" alt="Actual Home loop time-lapse: grouped example jobs for Claude Code, Codex, Devin, Antigravity, Grok and a local model, plus dashed owner-local reports for Dot, Duet and Instinct.">
</picture>

*Time-lapse of the actual Home animation with 30 synthetic jobs: five per coding tool.
Dashed marks are three simulated owner-local activity reports, not independently observed jobs.
The brief animation stops on its own. [Still (dark)](docs/images/readme-app-loop-still-dark.png) ·
[Continuous illustration](https://raw.githubusercontent.com/ashlrai/spool/main/docs/images/readme-factory-loop-dark.svg).*

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-live-dark.webp">
  <img src="docs/images/readme-live.webp" alt="Spool Live view showing real app layout: resource allowances, running and completed example agent jobs, and leader conversation.">
</picture>

*The same application rendered with an example activity timeline; not measured production data.*

## A factory that knows itself

Spool's [map](docs/map.md) puts its ontology, topology and telemetry together:

- **Ontology**: accounts, agents, models, computers, jobs, checks and changes are named and related.
- **Topology**: the map connects work to its execution location and the account it uses.
- **Telemetry**: recent outcomes, faults and available allowances help the router choose the next job.

That record lets the [improvement loop](docs/improve.md) turn verified results into better decisions.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-fleet-map-dark.webp">
  <img src="docs/images/readme-fleet-map.webp" alt="Actual Spool fleet map drawn from a synthetic fixture: local and peer computers, provider-hosted sessions, accounts, models, quota and persistent-agent evidence.">
</picture>

*Actual fleet map UI, using a synthetic factory. Provider-hosted sessions are distinct from planned
hosted factory continuity ([#563](https://github.com/ashlrai/spool/issues/563)).*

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
computer. It uses bundled Python scripts, not a provider model. If the demo
folder already exists, run `spool up spool-demo-2` with a new name and keep the
old folder. In the desktop app, choose **Try offline** instead. The CLI prints
this, and what to do next:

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

[GitHub contributors](https://github.com/ashlrai/spool/graphs/contributors) and
[agents named in landed changes](https://spoolsf.com/numbers) are separate records.
[How attribution is counted](docs/numbers.md#the-other-numbers).

[Spool Checks on GitHub Marketplace](https://github.com/marketplace/actions/spool-checks) ·
[Spool agent skill](https://skills.sh/ashlrai/spool/spool).

## Star history

If Spool helps your work, [star it on GitHub](https://github.com/ashlrai/spool)
so others can find it.

<a href="https://www.star-history.com/?repos=ashlrai%2Fspool&amp;type=date&amp;legend=top-left">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;theme=dark&amp;legend=top-left">
  <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;legend=top-left">
  <img src="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;legend=top-left" alt="Spool’s GitHub stars over time, from Star History.">
</picture>
</a>

[Current star count](https://spoolsf.com/) · [Spool’s recorded daily star counts](https://raw.githubusercontent.com/ashlrai/spool/numbers/stars.svg) · [How Spool counts](docs/numbers.md).

[MIT](LICENSE), by [Ashlr.AI](https://github.com/ashlrai)

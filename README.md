<picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/main/brand/spool-lockup-dark.svg">
    <img src="https://raw.githubusercontent.com/ashlrai/spool/main/brand/spool-lockup.svg" width="260" alt="Spool">
</picture>

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/story-still-dark.svg">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/story-still.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/story-dark.svg">
  <img src="docs/images/story.svg" alt="Every tool in one loop. Sixty-four tools start in a tangle, line up on a map around Spool, work through a historical night and end as beads on one endless loop.">
</picture>

# Spool

Every coding agent is one more thread that wants something from you. Spool winds them
into one. It hands out the work to the agents, models and computers you already have,
keeps what a test proves, and asks only what you alone can decide. It is free and open
source, for macOS, Linux and Windows.

[Install Spool](#install) · [Get the desktop app](https://spoolsf.com/#get) ·
[Find your agent](#what-it-works-with) · [Read the docs](docs) · [★ Star Spool on GitHub](https://github.com/ashlrai/spool) ·
[Join Discord](https://discord.gg/rtBcPuDJxG)

Building business software? [SMB, enterprise and government contracting examples](docs/business-software.md) · [Contact the team](https://spoolsf.com/contact).

[![GitHub stars](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.github.com%2Frepos%2Fashlrai%2Fspool&query=%24.stargazers_count&label=Spool%20stars&logo=github&color=535ed5&cacheSeconds=120)](https://github.com/ashlrai/spool)
[![App and CLI downloads](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fashlrai%2Fspool%2Fnumbers%2Fnumbers.json&query=%24.downloads.total&label=downloads&color=535ed5&cacheSeconds=120)](https://github.com/ashlrai/spool/blob/numbers/downloads.json)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/rtBcPuDJxG)

<sub>App and CLI file requests, not unique installs.</sub>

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

*Spool desktop · [Example factory and capture notes](https://github.com/ashlrai/spool/blob/main/docs/images/readme-capture.md).*

## Every tool in one loop

<picture>
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: dark)" srcset="docs/images/readme-app-loop-still-dark.png">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme-app-loop-still.png">
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-app-loop-dark.gif">
    <img src="docs/images/readme-app-loop.gif" width="840" alt="Actual Home loop time-lapse: grouped example jobs for Claude Code, Codex, Devin, Antigravity, Grok and a local model, plus dashed owner-local reports for Dot, Duet and Instinct.">
</picture>

*Home loop · 18 example jobs and three reported agents.*

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/main/site/images/workshop/live-dark.webp">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/main/site/images/workshop/live.webp" alt="Spool Live view showing real app layout: resource allowances, running and completed example agent jobs, and leader conversation.">
</picture>

*Example activity timeline.*

## A factory that knows itself

Spool's [map](docs/map.md) puts its ontology, topology and telemetry together:

- **Ontology**: accounts, agents, models, computers, jobs, checks and changes are named and related.
- **Topology**: the map connects work to its execution location and the account it uses.
- **Telemetry**: recent outcomes, faults and available allowances help the router choose the next job.

That record lets the [improvement loop](docs/improve.md) turn verified results into better decisions.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/main/site/images/workshop/fleet-dark.webp">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/main/site/images/workshop/fleet.webp" alt="Actual Spool fleet map drawn from a synthetic fixture: local and peer computers, provider-hosted sessions, accounts, models, quota and persistent-agent evidence.">
</picture>

*Example fleet map · [Hosted factory roadmap](https://github.com/ashlrai/spool/issues/563).*

## The engineering flywheel

Inspired by [Elon Musk’s five-step engineering process](https://everydayastronaut.com/starbase-tour-and-interview-with-elon-musk/),
this is how we approach building Spool:

1. **Question.** What outcome actually matters, and why is this step needed?
2. **Delete.** Remove work that does not contribute to that outcome; keep the necessary checks.
3. **Simplify.** Make the remaining process smaller, clearer and more reliable.
4. **Accelerate.** Shorten the bottleneck while preserving the same proof.
5. **Automate.** Repeat the verified process within its approved scope.

Then measure what was actually verified and start again. The goal is more useful,
verified outcomes per hour, not more calls. [How Spool is judged](docs/design.md#is-it-getting-better).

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
and when it comes back, or what is missing. To begin with a model on your own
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

### Coding agents

**Built-in workers** · [Track plan limits](docs/providers.md#choose-the-accounts).

[<img src="site/images/tool-antigravity.svg" alt="Antigravity" title="Antigravity" width="48" height="48">](docs/providers.md#antigravity)
[<img src="site/images/tool-claude-code.svg" alt="Claude Code" title="Claude Code" width="48" height="48">](docs/providers.md#claude-code)
[<img src="site/images/tool-codex.svg" alt="Codex" title="Codex" width="48" height="48">](docs/providers.md#codex)
[<img src="site/images/tool-devin.svg" alt="Devin" title="Devin" width="48" height="48">](docs/providers.md#devin)
[<img src="site/images/tool-grok.svg" alt="Grok Build TUI" title="Grok Build TUI" width="48" height="48">](docs/providers.md#grok-build)

**Project workers with a completed job here** · [Connect a project](docs/providers.md#use-any-other-agent).

[<img src="site/images/tool-aider.svg" alt="Aider" title="Aider" width="48" height="48">](https://aider.chat/docs/install.html)
[<img src="site/images/tool-continue.svg" alt="Continue" title="Continue" width="48" height="48">](https://docs.continue.dev/cli/headless-mode)
[<img src="site/images/tool-goose.svg" alt="Goose" title="Goose" width="48" height="48">](https://goose-docs.ai/docs/quickstart)
[<img src="site/images/tool-cursor.svg" alt="Grok Build ACP (Cursor)" title="Grok Build ACP (Cursor)" width="48" height="48">](docs/providers.md#grok-build)
[<img src="site/images/tool-kilocode.svg" alt="Kilo Code" title="Kilo Code" width="48" height="48">](https://kilo.ai/docs/code-with-ai/platforms/cli)
[<img src="site/images/tool-opencode.svg" alt="OpenCode" title="OpenCode" width="48" height="48">](https://opencode.ai/docs/cli)
[<img src="site/images/tool-openhands.svg" alt="OpenHands" title="OpenHands" width="48" height="48">](https://docs.openhands.dev/openhands/usage/cli/installation)
[<img src="site/images/tool-pi.svg" alt="Pi" title="Pi" width="48" height="48">](https://github.com/earendil-works/pi)
[<img src="site/images/tool-qwen.svg" alt="Qwen Code" title="Qwen Code" width="48" height="48">](https://qwenlm.github.io/qwen-code-docs/)

**Setups awaiting a first completed job** · [Share a first run](docs/providers.md#hand-in-a-first-run).

[<img src="site/images/tool-amp.svg" alt="Amp (amp-acp)" title="Amp (amp-acp)" width="48" height="48">](https://github.com/tao12345666333/amp-acp)
[<img src="site/images/tool-auggie.svg" alt="Auggie" title="Auggie" width="48" height="48">](https://docs.augmentcode.com/cli/overview)
[<img src="site/images/tool-crush.svg" alt="Charm Crush" title="Charm Crush" width="48" height="48">](https://github.com/charmbracelet/crush)
[<img src="site/images/tool-cline.svg" alt="Cline" title="Cline" width="48" height="48">](https://docs.cline.bot/usage/cli-overview)
[<img src="site/images/tool-codebuddy.svg" alt="CodeBuddy" title="CodeBuddy" width="48" height="48">](https://www.workbuddy.ai/docs/cli/acp)
[<img src="site/images/tool-droid.svg" alt="Droid" title="Droid" width="48" height="48">](https://docs.factory.ai/cli/getting-started/quickstart)
[<img src="site/images/tool-gemini.svg" alt="Gemini CLI" title="Gemini CLI" width="48" height="48">](https://geminicli.com/docs/)
[<img src="site/images/tool-github-copilot.svg" alt="GitHub Copilot" title="GitHub Copilot" width="48" height="48">](https://docs.github.com/en/copilot/how-tos/copilot-cli)
[<img src="site/images/tool-gitlab.svg" alt="GitLab Duo" title="GitLab Duo" width="48" height="48">](https://docs.gitlab.com/user/gitlab_duo_cli/)
[<img src="site/images/tool-hermes.svg" alt="Hermes Agent" title="Hermes Agent" width="48" height="48">](https://hermes-agent.nousresearch.com/docs/)
[<img src="site/images/tool-ibm-bob.svg" alt="IBM Bob" title="IBM Bob" width="48" height="48">](https://bob.ibm.com/docs/shell/features/acp)
[<img src="site/images/tool-junie.svg" alt="Junie" title="Junie" width="48" height="48">](https://junie.jetbrains.com/docs/junie-cli.html)
[<img src="site/images/tool-kimi.svg" alt="Kimi Code" title="Kimi Code" width="48" height="48">](https://moonshotai.github.io/kimi-code/)
[<img src="site/images/tool-kiro.svg" alt="Kiro" title="Kiro" width="48" height="48">](https://kiro.dev/docs/cli)
[<img src="site/images/tool-mistral.svg" alt="Mistral Vibe" title="Mistral Vibe" width="48" height="48">](https://docs.mistral.ai/vibe/code/overview)
[<img src="site/images/tool-muse.svg" alt="Muse Code" title="Muse Code" width="48" height="48">](https://dev.meta.ai/docs/muse-code)
[<img src="site/images/tool-openclaw.svg" alt="OpenClaw" title="OpenClaw" width="48" height="48">](https://docs.openclaw.ai/cli/agent)
[<img src="site/images/tool-poolside.svg" alt="Poolside" title="Poolside" width="48" height="48">](https://github.com/poolsideai/pool)
[<img src="site/images/tool-qoder.svg" alt="Qoder" title="Qoder" width="48" height="48">](https://docs.qoder.com/cli/acp)
[<img src="site/images/tool-stakpak.svg" alt="Stakpak" title="Stakpak" width="48" height="48">](https://github.com/stakpak/agent)
[<img src="site/images/tool-warp.svg" alt="Warp" title="Warp" width="48" height="48">](https://docs.warp.dev/reference/cli/)

**Other tools** · [Check the interface first](docs/providers.md#tools-outside-the-catalog).

Ante, Autohand Code, Command Code, DeepSeek Harness, MiMo Code, MiniMax Code
and TRAE CN document ACP. oh-my-pi, OpenClaude, Prime Agent, Rovo Dev and ZCode
document a command for a single task. Spool has no named setup or recorded job for
these tools. [Manual setup](docs/providers.md#connect-one-by-hand) requires a Git project.

See [limits for Codebuff, Freebuff and Reasonix](docs/providers.md#tools-outside-the-catalog).

### Work requests

Choose which requests become jobs in your [inbox](docs/requests.md).

[<img src="site/images/tool-github.svg" alt="GitHub" title="GitHub" width="48" height="48">](docs/requests.md#github)
[<img src="site/images/tool-linear.svg" alt="Linear" title="Linear" width="48" height="48">](docs/requests.md#linear-and-jira)
[<img src="site/images/tool-jira.svg" alt="Jira" title="Jira" width="48" height="48">](docs/requests.md#linear-and-jira)
[<img src="site/images/tool-slack.svg" alt="Slack" title="Slack" width="48" height="48">](docs/requests.md#slack)

### Workspace handoff

[<img src="site/images/tool-orca.svg" alt="Orca" title="Orca" width="48" height="48">](docs/apps-many-agents.md#orca)

Hand off a reviewed Git commit and connect a worker in Spool.
Sessions and approvals stay in Orca.

Spool is independent of the tools shown. [Agent and service logos](desktop/public/brands/NOTICE.txt)
and [Orca artwork](https://spoolsf.com/images/workspaces/NOTICE.txt) belong to their owners.

### Other connections

| Connection | How it works |
| --- | --- |
| Persistent agents | OpenAI's dot, Claude Duet, Instinct, Grok Bot, Devin Bot and Meta Muse. They can [take jobs from one list](docs/persistent-agents.md) and so work on a project together. Nobody has seen Meta Muse do a job here yet |
| Apps for many agents | Conductor, Paradev, Emdash and T3 Code. Spool [goes on from their workspaces](docs/providers.md#go-on-from-another-app) |
| Models by key | OpenAI, Anthropic, xAI, Meta and Z.ai's coding plan |
| Models at home | Ollama, and anything that speaks the OpenAI protocol, such as LM Studio or vLLM |
| Computers | macOS, Linux and Windows, and every other Mac or Linux computer you reach [over SSH](docs/three-macs.md) |
| Mac apps | [The ones you list](docs/hands.md). An agent reads their windows as text and uses them in the background |
| Anything else | A program that [reads a job and answers](docs/protocol.md) in JSON |

For games, bring the engine and checks you already use. [Game development](docs/game-development.md)
shows how to start with one gameplay, tool or build change that a test can prove.
For research, compare [ways of working](docs/protocol.md#compare-ways-of-working) on held-out jobs;
for client delivery and enterprise modernization, see [business software](docs/business-software.md).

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
[Spool agent skill](skills/spool/SKILL.md).

## Star history

If Spool helps your work, [star it on GitHub](https://github.com/ashlrai/spool)
so others can find it.

<a href="https://www.star-history.com/?repos=ashlrai%2Fspool&amp;type=date&amp;legend=top-left">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;theme=dark&amp;legend=top-left">
  <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;legend=top-left">
  <img src="https://api.star-history.com/chart?repos=ashlrai/spool&amp;type=date&amp;legend=top-left" width="800" alt="Spool GitHub stars over time, from Star History.">
</picture>
</a>

[Current count on GitHub](https://github.com/ashlrai/spool/stargazers) · [Recorded counts](https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.json) · [How Spool counts](docs/numbers.md)

<sub>Star History’s chart can lag behind GitHub’s current count.</sub>

[MIT](LICENSE), by [Ashlr.AI](https://github.com/ashlrai)

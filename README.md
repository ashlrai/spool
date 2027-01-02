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

Spool is an open-source software factory for your coding agents. Give it a bug,
a test and a budget. It picks a worker, checks the fix and returns a Git patch
for review.

**[Get the app](https://spoolsf.com/#get)** · [Try offline](#install) · [Docs](docs)

[![GitHub stars](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.github.com%2Frepos%2Fashlrai%2Fspool&query=%24.stargazers_count&label=Spool%20stars&logo=github&color=535ed5&cacheSeconds=120)](https://github.com/ashlrai/spool)
[![App and CLI downloads](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fashlrai%2Fspool%2Fnumbers%2Fnumbers.json&query=%24.downloads.total&label=downloads&color=535ed5&cacheSeconds=120)](https://github.com/ashlrai/spool/blob/numbers/downloads.json)<br>
<sub>Downloads count app and CLI file requests, including repeats.</sub>

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/images/workshop/fleet-dark.webp">
  <img src="site/images/workshop/fleet.webp" width="860" alt="Spool’s sample fleet map connects computers and cloud sessions to agents and models. A dashed line marks a subscription at its limit.">
</picture>
</p>

*Sample fleet · [Map guide](docs/map.md) · [Full size (light)](site/images/workshop/fleet@2x.webp) ·
[Full size (dark)](site/images/workshop/fleet@2x-dark.webp)*

## Install

The desktop app needs macOS 12.3 or newer on a Mac, and Ubuntu 22.04,
Debian 12 or newer on Linux. Choose **Try offline** in it. Or run the same
demo in a terminal with Git and Python 3.9 or newer. No account or API key
needed.

**macOS or Linux**

```sh
curl -fsSL https://spoolsf.com/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
spool up spool-demo
```

<details>
<summary>Windows PowerShell, Homebrew and other options</summary>

On Windows, use PowerShell with Git and Python 3.9 or newer.

```powershell
irm https://spoolsf.com/install.ps1 | iex
$env:Path = "$env:LOCALAPPDATA\Programs\Spool;$env:Path"
spool up spool-demo
```

In either shell, the second line puts `spool` on the path for this terminal.
If you set [`SPOOL_INSTALL_DIR`](docs/start.md#1-install-it), use that folder
in the second line. For future terminals, follow the installer’s instructions.

The [macOS and Linux installer](site/install.sh) needs curl, trusted CA
certificates and a SHA-256 checksum tool.
[Automatic updates](docs/releases.md#keep-spool-up-to-date) use GitHub’s [`gh`](https://cli.github.com).

- **Homebrew on macOS or Linux**
  `brew tap ashlrai/spool https://github.com/ashlrai/spool && brew install ashlrai/spool/spool`
- **Build with Rust 1.89 or newer**
  `cargo install --locked --git https://github.com/ashlrai/spool.git ashlr-spool`
- **Include the app** by replacing `| sh` with `| sh -s -- --app` on macOS or Linux.
  [Windows app instructions and release checks](docs/releases.md).

Or give your agent this instruction.

> Set up Spool for this project. Follow https://spoolsf.com/llms.txt

</details>

<details>
<summary>See the one-line fix</summary>

The demo uses bundled Python scripts. It tries two ways to fix three bugs,
then uses the better one on a fourth.

```diff
Spool tried two ways to fix three small bugs.

  One quick writer            fixed 1 of 3 for 3 units
  Two readers and a writer    fixed 3 of 3 for 7 units

It kept the second way and used it on a new bug. The test passed:

 def solve(times):
-    return min((t for t in times if t >= 0), default=0)
+    return max((t for t in times if t >= 0), default=0)
```

If `spool-demo` already exists, keep it and run `spool up spool-demo-2`.
[Inspect the patch](docs/start.md#2-see-it-work) or [try your first project](docs/start.md).

</details>

## Connect what you have

Put [your coding agents](#what-it-works-with), plans and local models in one
[resource pool](docs/all-in.md) across your computers. Spool can use an
allowance before it resets and keep a specialist available for the next job.
See which machines can run each model on the [fleet map](docs/map.md).

<p align="center">
<picture>
  <source media="(max-width: 1024px) and (prefers-color-scheme: dark)" srcset="site/images/workshop/live-narrow-dark.webp" width="420">
  <source media="(max-width: 1024px)" srcset="site/images/workshop/live-narrow.webp" width="420">
  <source media="(prefers-color-scheme: dark)" srcset="site/images/workshop/live-dark.webp">
  <img src="site/images/workshop/live.webp" width="860" alt="Live shows the last hour of calls in a sample project. Blue bars are running, green bars passed their checks and striped bars failed.">
</picture>
</p>

*Desktop demo · Each bar in [Live](docs/live.md) is a call. Select one in the app
to see the steps and the result. [Full timeline](site/images/workshop/live@2x.webp).*

**Why this model?** With [learning enabled](docs/queue.md#learn-from-results),
Spool compares how quickly agents pass checks on similar jobs. It can pick the
model and effort level or keep the model you set. [Preview the choice](docs/all-in.md#who-gets-the-next-job)
with `spool plan` and read the reason under **Why**.

**What if a plan runs out?** [Another writer can take over](docs/all-in.md#what-a-handoff-preserves)
within the same budget. Spool passes along the findings, last patch and hints
from the failed check that fit in the next agent’s input. Sign-ins and sessions
stay with the first writer.

<details>
<summary>Connect Claude Code, Codex and Antigravity from the terminal</summary>

```sh
spool init factory --all-in --track claude-cli,codex,agy --connect claude,codex,agy
cd factory
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool access --refresh
spool usage --refresh
```

The first command creates the pool locally. Use Node.js 22 and npm for the
Claude usage reader. The last two commands check sign-ins, allowances and reset
times. No worker has started yet. Read [what all-in allows](docs/all-in.md#what-you-allow)
before giving it work.

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-pool-dark.webp">
  <img src="docs/images/readme-pool.webp" width="480" alt="Spool Home groups 18 sample jobs by tool. The rings show remaining allowances and three dashed marks show separate local activity reports.">
</picture>
<br>
<sub>18 sample jobs across six tools · <a href="https://github.com/ashlrai/spool/blob/main/docs/images/readme-capture.md">Home capture notes</a></sub>
</p>

For a local model, start with `spool init factory --model NAME`.
[Follow the setup guide](docs/start.md) to run your first job.

</details>

## See what passed

For a [queued repair](docs/queue.md#your-first-job), your test must fail on the
original code and pass on the fix. Inspect the patch, [ask for another pass](docs/queue.md#send-a-patch-back)
or apply it yourself.

<p align="center">
<picture>
  <source media="(max-width: 1024px) and (prefers-color-scheme: dark)" srcset="site/images/workshop/changes-narrow-dark.webp" width="420">
  <source media="(max-width: 1024px)" srcset="site/images/workshop/changes-narrow.webp" width="420">
  <source media="(prefers-color-scheme: dark)" srcset="site/images/workshop/changes-dark.webp">
  <img src="site/images/workshop/changes.webp" width="860" alt="In the example invoice patch, the writer adds the line items first and rounds once. A regression test checks two half-cent items.">
</picture>
</p>

*Desktop demo · Two half-cent items should total one cent. The [invoice patch](site/images/workshop/changes@2x.webp)
adds them before rounding. The job receipt names the reported model.*

The [improvement loop](docs/improve.md) can also look for bugs, propose
regression tests and run your project’s checks.

## Read the Spool graph

Between 7 PM on December 22 and 7 AM on December 23, 2026 (EST), **1,423 distinct checked non-merge commits** reached main. GitHub's separate merge timestamps count **300 checked pull requests** in that window.

<p align="center">
<a href="https://spoolsf.com/#story">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/images/land-dark.svg">
  <img src="site/images/land.svg" width="860" alt="Spool graph for December 22–23, 2026. Threads connect each group’s earliest recorded Git author timestamp to its verified landing, across nine attribution lanes. 1,423 distinct checked commits and 300 checked pull requests.">
</picture>
</a>
</p>

Threads show recorded commit time to verified landing, not measured agent run times or handoffs. [Explore the interactive graph](https://spoolsf.com/#story) · [Read the evidence and method](docs/overnight.md#commit-time).

<details>
<summary>See the hourly counts</summary>

<p align="center">
<a href="https://spoolsf.com/#change"><img src="docs/images/overnight-throughput.svg" width="560" alt="Verified commits and checked pull requests by hour, 7 PM to 7 AM EST. Dots count commits and green bars count pull requests."></a>
</p>

*White dots carry Spool’s job marker. [Hourly counts](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/numbers.json#L353-L430) and [300 checked pull requests](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/verified.tsv?plain=1#L49-L348).*

</details>

<details>
<summary>See a detailed writer-and-reviewer trace from an earlier night</summary>

On December 22, 2026, Spool recorded [35 outcomes](https://spoolsf.com/#night)
in just over two hours. **19 changes landed.** In one case, Antigravity wrote
[a pairing fix](https://github.com/ashlrai/spool/commit/5644ec0b5c0289833fb3ae308290e4a3799ce9c9).
When the review stalled, Spool moved it to another Mac.

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/images/night-dark.webp">
  <img src="site/images/night.webp" width="500" alt="On December 22, 2026, lines connect Antigravity, Devin and Grok as they write and review changes. Dots along the bottom mark 19 merges.">
</picture>
</p>

*Follow the lines from writing to review to the dots that mark merges.
Hollow bars show work that stopped or didn’t land.*

</details>

<details>
<summary>How this repository counts verified changes</summary>

<a href="https://spoolsf.com/numbers">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers-dark.svg">
  <img src="https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.svg" alt="Verified commits in Spool since the project began and the pace of changes over the last 24 hours. Open the public count for the figures and method.">
</picture>
</a>

*This repository’s [public count](https://spoolsf.com/numbers) tracks non-merge
commits whose pull requests passed checks before merging.
[How verification is counted](docs/numbers.md#what-counts-as-verified).*

From 00:00 to 12:00 UTC on December 23, 2026,
[1,423 of 1,495 commits](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/numbers.json#L353-L430)
came through [300 checked pull requests](https://github.com/ashlrai/spool/blob/8a207767daf3aef9b9e6c990b1b7d9fe543beb8f/verified.tsv?plain=1#L49-L348).
Two changes from those hours let Spool
[restart a run after a crash](https://github.com/ashlrai/spool/commit/26dfc387e45aff0fe9457542c9389b6f44d23509)
and [update tools between jobs](https://github.com/ashlrai/spool/commit/5583703ba5ff9dfd83c4c419a7ffc00465a682b2).

</details>

## Check in from your phone

[Pair your phone](docs/phone.md) over Tailscale. Check when a plan resets,
answer an [inbox question](docs/inbox.md) or pause work. Keep the host
computer online and reachable. Code and patches stay on that computer.

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/images/phone-usage-dark.webp">
  <img src="site/images/phone-usage.webp" width="300" alt="The phone’s Usage tab shows the weekly allowances and reset times for Claude, Codex, Gemini and Devin in a sample project.">
</picture>
</p>

*Phone demo · [Explore the read-only preview](https://spoolsf.com/#change) with sample plans.*

## What you control

- **Code.** Changes wait as patches or on a separate branch unless you
  [allow merging or releases](docs/improve.md#give-it-full-authority).
- **Access.** A worker gets the files you select. With [its own tools](docs/providers.md#let-an-agent-use-its-own-tools)
  it can read what your account can. Only run workers and checks you trust.
  [Sandbox checks](docs/sandbox.md) and [keep keys in the vault](docs/vault.md).
- **Cost.** Pay-per-use APIs require separate permission. [Spool estimates costs](docs/analytics.md#see-what-it-costs)
  and cannot see your bill. Set [hard limits](docs/all-in.md#what-you-allow) with your provider.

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
[<img src="site/images/tool-crush.svg" alt="Charm Crush" title="Charm Crush" width="48" height="48">](https://github.com/charmbracelet/crush)
[<img src="site/images/tool-continue.svg" alt="Continue" title="Continue" width="48" height="48">](https://docs.continue.dev/cli/headless-mode)
[<img src="site/images/tool-gemini.svg" alt="Gemini CLI" title="Gemini CLI" width="48" height="48">](https://geminicli.com/docs/)
[<img src="site/images/tool-github-copilot.svg" alt="GitHub Copilot" title="GitHub Copilot" width="48" height="48">](https://docs.github.com/en/copilot/how-tos/copilot-cli)
[<img src="site/images/tool-goose.svg" alt="Goose" title="Goose" width="48" height="48">](https://goose-docs.ai/docs/quickstart)
[<img src="site/images/tool-cursor.svg" alt="Grok Build ACP (Cursor)" title="Grok Build ACP (Cursor)" width="48" height="48">](docs/providers.md#grok-build)
[<img src="site/images/tool-kilocode.svg" alt="Kilo Code" title="Kilo Code" width="48" height="48">](https://kilo.ai/docs/code-with-ai/platforms/cli)
[<img src="site/images/tool-kimi.svg" alt="Kimi Code" title="Kimi Code" width="48" height="48">](https://moonshotai.github.io/kimi-code/)
[<img src="site/images/tool-mistral.svg" alt="Mistral Vibe" title="Mistral Vibe" width="48" height="48">](https://docs.mistral.ai/vibe/code/overview)
[<img src="site/images/tool-openclaw.svg" alt="OpenClaw" title="OpenClaw" width="48" height="48">](https://docs.openclaw.ai/cli/agent)
[<img src="site/images/tool-opencode.svg" alt="OpenCode" title="OpenCode" width="48" height="48">](https://opencode.ai/docs/cli)
[<img src="site/images/tool-openhands.svg" alt="OpenHands" title="OpenHands" width="48" height="48">](https://docs.openhands.dev/openhands/usage/cli/installation)
[<img src="site/images/tool-pi.svg" alt="Pi" title="Pi" width="48" height="48">](https://github.com/earendil-works/pi)
[<img src="site/images/tool-qwen.svg" alt="Qwen Code" title="Qwen Code" width="48" height="48">](https://qwenlm.github.io/qwen-code-docs/)

**Setups awaiting a first completed job** · [Share a first run](docs/providers.md#hand-in-a-first-run).

[<img src="site/images/tool-amp.svg" alt="Amp (amp-acp)" title="Amp (amp-acp)" width="48" height="48">](https://github.com/tao12345666333/amp-acp)
[<img src="site/images/tool-auggie.svg" alt="Auggie" title="Auggie" width="48" height="48">](https://docs.augmentcode.com/cli/overview)
[<img src="site/images/tool-cline.svg" alt="Cline" title="Cline" width="48" height="48">](https://docs.cline.bot/usage/cli-overview)
[<img src="site/images/tool-codebuddy.svg" alt="CodeBuddy" title="CodeBuddy" width="48" height="48">](https://www.workbuddy.ai/docs/cli/acp)
[<img src="site/images/tool-droid.svg" alt="Droid" title="Droid" width="48" height="48">](https://docs.factory.ai/cli/getting-started/quickstart)
[<img src="site/images/tool-gitlab.svg" alt="GitLab Duo" title="GitLab Duo" width="48" height="48">](https://docs.gitlab.com/user/gitlab_duo_cli/)
[<img src="site/images/tool-hermes.svg" alt="Hermes Agent" title="Hermes Agent" width="48" height="48">](https://hermes-agent.nousresearch.com/docs/)
[<img src="site/images/tool-ibm-bob.svg" alt="IBM Bob" title="IBM Bob" width="48" height="48">](https://bob.ibm.com/docs/shell/features/acp)
[<img src="site/images/tool-junie.svg" alt="Junie" title="Junie" width="48" height="48">](https://junie.jetbrains.com/docs/junie-cli.html)
[<img src="site/images/tool-kiro.svg" alt="Kiro" title="Kiro" width="48" height="48">](https://kiro.dev/docs/cli)
[<img src="site/images/tool-muse.svg" alt="Muse Code" title="Muse Code" width="48" height="48">](https://dev.meta.ai/docs/muse-code)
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

- Coordinate [repository handoffs](docs/persistent-agents.md) with OpenAI Dot,
  Claude Duet, Instinct, Grok Bot and Devin Bot. Meta Muse still awaits a first
  completed job here.
- [Continue from another app](docs/providers.md#go-on-from-another-app) such as
  Conductor, Paradev, Emdash or T3 Code.
- Connect [local models](docs/providers.md#local-models) through Ollama, LM Studio
  or vLLM, or use keys for OpenAI, Anthropic, xAI, Meta and Z.ai’s coding plan.
- Add [other computers over SSH](docs/three-macs.md), [Mac apps](docs/hands.md)
  or [your own worker](docs/protocol.md).

## Build it with us

[Try a scheduling case](CONTRIBUTING.md#make-a-first-contribution) locally without
an account. Pick an [issue ready for an agent](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22agent+ready%22)
or [let Spool contribute](docs/contribute.md). Read the
[contributor guide](CONTRIBUTING.md) or give your agent this instruction.

> Help build Spool. Follow AGENTS.md in https://github.com/ashlrai/spool

[Design](docs/design.md) · [Game development](docs/game-development.md) · [Business software](docs/business-software.md) · [Research](docs/protocol.md#compare-ways-of-working) · [Contact](https://spoolsf.com/contact)

[Spool Checks](https://github.com/marketplace/actions/spool-checks) · [Agent skill](skills/spool/SKILL.md) · [Agent instructions](AGENTS.md) · [Docs](docs)

[![Discord](https://img.shields.io/badge/Discord-Join%20the%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/rtBcPuDJxG)

[GitHub contributors](https://github.com/ashlrai/spool/graphs/contributors) and
[agents named in landed changes](https://spoolsf.com/numbers) are separate records.
[How attribution is counted](docs/numbers.md#the-other-numbers).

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

[GitHub’s current `stargazers_count`](https://api.github.com/repos/ashlrai/spool) · [Recorded counts](https://raw.githubusercontent.com/ashlrai/spool/numbers/numbers.json) · [How Spool counts](docs/numbers.md)

<sub>Star History’s chart can lag behind GitHub’s current count.</sub>

[MIT](LICENSE), by [Ashlr.AI](https://github.com/ashlrai)

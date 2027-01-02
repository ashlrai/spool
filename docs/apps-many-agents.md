# Apps for many agents

Spool can continue from work committed in a Git workspace. It recognizes four
apps by their folder names. The other tools below have their own workflows.

## Recognized workspaces

Spool recognizes these four workspace locations when it displays projects from supported
coding-agent observations on your computer. It does not start or control the apps themselves.

| App | Default location |
| --- | --- |
| [Conductor](https://www.conductor.build/docs/concepts/git-worktrees) | `~/conductor/workspaces` |
| [Paradev](https://docs.paradev.com/migrate-from-conductor) (formerly Superset) | `~/.paradev/worktrees` |
| [Emdash Classic](https://github.com/generalaction/emdash) | `~/emdash/worktrees` |
| [T3 Code](https://github.com/pingdotgg/t3code) | `~/.t3/worktrees` |

The list of recognized paths is separate from the list of coding workers. See
[go on from another app](providers.md#go-on-from-another-app) for the existing contract.

## Work from a Git workspace

You can choose an existing, accessible Git worktree as a Spool project even if its app has
no recognized label. Review and commit the work you want to carry forward, then connect a
supported coding agent to that project with its own account and permissions. Spool starts
from the commits there. Uncommitted changes stay in the original workspace. Do not point
two tools at the same writable checkout while both are changing it.

The previous app keeps its sessions, settings, approvals and accounts.

## Other apps and harnesses

These guides describe independent tools. Spool does not manage their sessions
or recognize their workspace paths. Follow the linked maker guides for setup.

### Worktree workspaces

To use a worktree in Spool, you need access to its files and commits.
A workspace in the cloud may only be available in its own app.

#### Orca

[Orca](https://github.com/stablyai/orca) organizes parallel agent worktrees with chat and terminal views.
Its [worktree guide](https://orca.dev/docs/model/worktrees) describes keeping tasks on
separate branches and reviewing changes before shipping. Use Orca when you want to
interactively steer and compare those sessions.

To continue a reviewed change in Spool, commit it in Orca and select that accessible
Git workspace as a [Spool project](start.md#4-take-a-project). Connect a
[supported worker](providers.md#use-any-other-agent) separately. Spool can queue
bounded changes across connected resources and verify their results against your
declared checks; Orca remains responsible for its own sessions, settings, approvals
and accounts. Hand off the committed revision, not the session, and avoid simultaneous
writers in one checkout. This is a Git handoff, not automatic Orca integration.

#### Jean

[Jean](https://github.com/coollabsio/jean) runs agents in separate Git worktrees and keeps reviews alongside the code.

#### Vibe Kanban

[Vibe Kanban](https://github.com/BloopAI/vibe-kanban) organizes tasks on a project board with coding-agent workspaces, branches and terminals.

#### Parallel Code

[Parallel Code](https://github.com/johannesjo/parallel-code) runs command-line coding agents side by side in separate Git worktrees.

#### Komla

[Komla](https://github.com/kobbe-dev/komla) manages separate worktrees on your computer or over SSH.

#### Splay

[Splay](https://github.com/splay-sh/splay) organizes agent sessions in Git worktrees on Linux.

### Session managers

Terminal sessions can share a checkout. Identify the project and review the
committed changes before a handoff.

#### cmux

[cmux](https://github.com/manaflow-ai/cmux) lets you monitor parallel agent sessions in a macOS terminal.

#### Agent Deck

[Agent Deck](https://github.com/asheshgoplani/agent-deck) shows agent sessions and their status in a terminal workspace.

#### Herdr and Pinocchio

[Herdr](https://github.com/herdrdev/herdr) runs coding-agent terminals and shows
their status. [Pinocchio](https://github.com/chiedo/pinocchio) adds separate local
memory to named Copilot CLI agents, and lets them keep scheduled jobs that run
in a live local session or in GitHub Actions. The two tools can be used together.

For engineering work you want to continue in Spool, review and commit it in the
accessible Git workspace, then use the [Copilot worker catalog](providers.md#use-any-other-agent).
The catalog starts Copilot over ACP. This route was tried here with Copilot 1.0.129 and
a stand-in for its model, not yet on a Copilot plan.
Spool does not select a Pinocchio agent profile or import its memory, schedule,
session, tools or approvals. Herdr's pane status is not a Spool verification.

Pinocchio's [manual runner contract](https://github.com/chiedo/pinocchio/blob/main/docs/NON-PINOCCHIO-JOBS.md)
describes portable job definitions. An operator can review a definition and its
prompt at the same commit, choose the approved workspace and translate a bounded
engineering task into [Spool's mission format](protocol.md#the-mission).
Keep Pinocchio's schedules with its own runner; Spool does not interpret those
YAML files or inherit their permissions. Treat the run result and Spool's checks
separately. Do not transfer memory databases or conversation history.

### Team workspaces

#### Ordewell

[Ordewell](https://github.com/ordewell/ordewell) plans tasks for coding agents in separate worktrees.

#### Other team tools

- [Orchestrator.inc](https://github.com/OrchestratorInc/agent-orchestrator): Desktop workspace for coordinating coding agents and tracking changes.
- [Augment Intent](https://www.augmentcode.com/blog/intent-a-workspace-for-agent-orchestration): Specification-led workspace with coordinator, implementors and verifier.
- [JetBrains Air](https://www.jetbrains.com/air/): Agent sessions and change review across IDE, web, CLI and mobile.

These systems coordinate agents in their own ways. Spool does not inherit their internal
task graph, approvals, session controls, cloud access, or accounting.

### Agent harnesses

- [DeepSeek Harness](https://www.deepseek.com/en/harness/): Plug-in-oriented harness with subagents and experimental agent teams.

The [DeepSeek Harness repository](https://github.com/deepseek-ai/deepseek-harness) describes
its developer preview. DeepSeek Harness is not a named Spool worker; using a DeepSeek model
through a supported provider is a different connection from using its harness.

#### OpenAI Agents SDK

The [OpenAI Agents SDK for TypeScript](https://openai.github.io/openai-agents-js/)
gives application developers tools, handoffs and persistent session state. Use
its own runner for the application conversation, and [Spool's JSON command
protocol](protocol.md) for separately authorized engineering missions. A Spool
plan starts nothing; a run checks a proposed change on copies of the selected
files. Read the returned job status, not merely the process exit code.

For development, the SDK's [deterministic test doubles](https://openai.github.io/openai-agents-js/guides/testing/)
exercise workflows without model or sandbox provider requests. Disable SDK trace
export for those tests. [Traces](https://openai.github.io/openai-agents-js/guides/tracing/)
show what the application did; Spool's declared checks establish whether a
change passed. Keep sessions, tool permissions, and provider accounting with
the application that owns them. This is an interoperability pattern through
the existing CLI, not a new built-in SDK worker.

## Connect an actual worker

The [coding-agent catalog](providers.md#use-any-other-agent) documents which agents Spool
knows how to start and how to qualify a new adapter. The separate [hosted routes](hosted.md)
have their own connection and billing requirements. For agents that keep working outside a
factory, see [persistent agents](persistent-agents.md).

A tool having an API, command line, ACP client or MCP server does not alone establish a
Spool integration. Use the documented worker contract and its checks before treating a
new adapter as supported.

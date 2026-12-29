# Apps for many agents

There are many ways to organize coding agents before or alongside a Spool factory. Some
apps make a separate Git worktree for each task, others manage terminal sessions, and
others coordinate agent teams. This guide distinguishes apps whose workspace labels Spool
recognizes from other useful tools in the ecosystem.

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
from the commits there; uncommitted changes remain in the original workspace. Do not point
two tools at the same writable checkout while both are changing it.

This is a handoff of Git work, not a transfer of the previous app's live sessions, settings,
approvals, or account. Spool does not automatically discover or manage every workspace. The
app and the factory remain independent.

## Other apps and harnesses

These are examples from the wider ecosystem, not a list of additional Spool integrations.
Their descriptions come from the makers' own documentation. The apps have not been
qualified as Spool workers merely by being listed here.

### Worktree workspaces

- [Orca](https://github.com/stablyai/orca): Parallel agent worktrees with chat and terminal views.
- [Jean](https://github.com/coollabsio/jean): Agent sessions across separate Git worktrees and project reviews.
- [Vibe Kanban](https://github.com/BloopAI/vibe-kanban): Project board with coding-agent workspaces, branches and terminals.
- [Parallel Code](https://github.com/johannesjo/parallel-code): Desktop worktrees for concurrent command-line coding agents.
- [Komla](https://github.com/kobbe-dev/komla): Parallel coding-agent worktrees locally or over SSH.
- [Splay](https://github.com/splay-sh/splay): Linux workspace manager with agent sessions and worktrees.

When an app creates a normal Git worktree you can access, the ordinary committed-project
handoff above may apply. Do not assume a cloud-only workspace is locally available.

### Session managers

- [cmux](https://github.com/manaflow-ai/cmux): Terminal-first macOS workspace for monitoring parallel agent sessions.
- [Agent Deck](https://github.com/asheshgoplani/agent-deck): Parallel harness sessions and live status in a terminal-based workspace.

A terminal session may be working in a shared checkout rather than a separate worktree.
Identify the project and review the committed changes before a handoff.

### Team workspaces

- [Ordewell](https://github.com/ordewell/ordewell): Plans tasks for coding agents in separate worktrees.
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

## Connect an actual worker

The [coding-agent catalog](providers.md#use-any-other-agent) documents which agents Spool
knows how to start and how to qualify a new adapter. The separate [hosted routes](hosted.md)
have their own connection and billing requirements. For agents that keep working outside a
factory, see [persistent agents](persistent-agents.md).

A tool having an API, command line, ACP client or MCP server does not alone establish a
Spool integration. Use the documented worker contract and its checks before treating a
new adapter as supported.

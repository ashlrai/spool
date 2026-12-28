# What is a software factory?

A software factory is a repeatable way to turn engineering goals into checked,
useful software. A single coding agent can help make a change; a factory
coordinates the people, tools, compute, and checks needed to deliver many changes
without making someone supervise every step.

The term has several meanings. The [DoD's Enterprise DevSecOps Fundamentals](https://dodcio.defense.gov/Portals/0/Documents/Library/DoD%20Enterprise%20DevSecOps%20Fundamentals%20v2.5.pdf)
uses it for a combination of teams, processes and infrastructure that continuously
produces software. Agent-assisted engineering adds more ways of doing the work,
not a reason to give up that repeatability.

## Different layers of a factory

| Layer | What it contributes |
| --- | --- |
| Coding agent | Turns a scoped engineering task into a proposed change. |
| Agent workflow or skill pack | Gives an agent the team's practices for design, review and verification. [pstack](https://github.com/cursor/plugins/tree/main/pstack) and [gstack](https://github.com/garrytan/gstack) are examples. |
| CI/CD and release tooling | Builds, tests and delivers the software through the project's existing gates. |
| Resource orchestration | Decides which available workers and computers can take independent jobs, retains evidence and sends the next job when capacity is available. |
| Enterprise data and operations | Connects business data, applications and workflows. [Palantir's architecture](https://www.palantir.com/docs/foundry/architecture-center/platforms), for instance, combines Foundry for data operations, AIP for AI workflows and Apollo for delivery. |

These layers can coexist. Spool focuses on the resource orchestration layer of
engineering: it joins your existing [agents and models](providers.md),
[computers](three-macs.md), and project checks in one factory. It is not a
data platform, operational ontology, or replacement for an enterprise's CI/CD
or security controls.

## What changes when you connect more than one agent?

Suppose a small engineering team needs to add a validated import, fix a report,
and expand test coverage. Each independent job has an intended outcome, permitted
files, and an acceptance check. A capable worker can take an eligible job, use its
own account and tools in the assigned environment, and return a candidate.
Spool can assign separate work while that candidate is checked. A failed check
is evidence that the job is not yet done, not a reason to count a second attempt
as a second result. Dependent work waits until the previous change is accepted.

The same idea works for a local model, a connected computer, or a supported
[provider-hosted job](hosted.md). Those are different resources, with their own
capacity, access and budgets. A provider-hosted session is not the same as a
hosted factory. A running coordinator is still needed to manage the factory.
Connecting a local CLI does not register a hosted route by itself. Once you
configure and authorize eligible hosted workers, the improvement loop can send
more work to them when local compute is crowded, subject to their limits.

## How do you know the factory is helping?

Count the distinct results that passed their checks and remain valid, rather than
lines written, number of workers, or tokens consumed. Compare accepted results
per elapsed hour and, when measured, per dollar. The
[verification principle](verification-principle.md) gives the definition and its
assumptions. More workers help only if coordination and checks produce more useful
results: they can also compete for the same files, capacity or review time.

Spool's MIT-licensed engine, file-based [protocol](protocol.md) and provider
adapters are open to inspection and extension. Keeping the project, tasks and
checks separate from one model makes it possible to change eligible tools without
rewriting the whole workflow. Each provider still has its own account permissions,
limits and terms; switching providers is not automatically free or equivalent.

## Try it without an agent account

Install Spool using the [first-run guide](start.md). The bundled offline demo
runs small synthetic workers against the same bugs and records which approach
passed. Inspect the result before connecting real accounts. Then give your factory
one small change in a repository you control and an acceptance check it can run.
The [business software guide](business-software.md) has examples for websites,
ERP, POS and CRM integrations. The [Claude Code and Codex guide](claude-code-and-codex.md)
shows how to divide independent work among connected tools.

# Grok Build, Grok Bot and pstack in a software factory

[Grok Build](https://docs.grok.com/build) is a coding agent, [Grok Bot](https://docs.grok.com/grok-bot/overview)
is a persistent teammate, and [pstack](https://github.com/cursor/plugins/blob/main/pstack/README.md)
is Lauren Tan's (poteto) collection of engineering skills. They are different things.
Spool coordinates the workers you authorize around a named job and uses your
project's checks to decide which changes are verified. You can use
that idea without installing another skill pack or moving your project to a cloud.

## Which Grok can Spool use?

[Cursor became Grok Build on November 30, 2026](https://forum.cursor.com/t/cursor-is-now-grok-build/179623).
The desktop Agents Window and the companion terminal UI now share the name. Spool's
configuration still distinguishes the ways it can connect:

| Route | What the current Spool source supports |
| --- | --- |
| Local Grok Build terminal | The `grok` worker uses the installed terminal CLI and its own sign-in. It can take a local job and return a proposed change for Spool to check. |
| Legacy Cursor compatibility | The entry named `cursor` uses `cursor-agent` through ACP. It is a separate connection path, not proof of a second account or extra allowance. |
| Grok Build Cloud Agents | Spool includes a separately configured [hosted session](hosted.md#grok) adapter for repository jobs. Its source can request a session, check its state and look for a pull request. |
| Grok Bot | A persistent agent can be handed an approved issue through the [persistent-agent workflow](persistent-agents.md). Spool does not start or stop the Bot. |

The [Grok provider guide](providers.md#grok-build) explains local connections,
usage readings and the retained Cursor paths. Follow the terminal's own sign-in
instructions from the [official CLI reference](https://docs.grok.com/build/cli/reference).
An installed CLI or a sign-in does not tell you which models your plan covers.

Cloud Agents have separate [API and account requirements](https://docs.grok.com/build/agents-window/api).
Spool's cloud route is a credit route, not an included-only subscription route.
It needs a configured hosted worker, authorized repository access and a spending
limit. The local `--connect grok` does not set it up. Whether a particular account,
model or API works must be checked separately; this guide does not report a live
cloud run. A provider-hosted session is not a hosted Spool coordinator.

Grok Bot has its own cloud environment and can use its own connected tools. In
Spool it is a persistent teammate, not the `grok` terminal worker or a Cloud
Agents API session. Only a person who has authorized the repository and the work
should hand it an issue. A reported activity state is not evidence that a code
change passed checks. Inspect the actual pull request and its exact check results.
The current [persistent-agent table](persistent-agents.md#what-each-one-needs)
has no attributed public contribution for Grok Bot. That is not proof that it has
never been used.

## What pstack teaches

Lauren Tan's [upstream pstack guide](https://github.com/cursor/plugins/blob/main/pstack/docs/guide/README.md)
describes structured workflows for investigating, designing, building and verifying a change.
Its [verification skill](https://github.com/cursor/plugins/blob/main/pstack/skills/create-verification-skill/SKILL.md)
teaches an agent how to exercise a real application and capture evidence of behavior.
The purpose is better engineering, not a bigger count of lines or agents.

pstack is a workflow layer. Spool is a factory layer: it gives work to a permitted
agent, applies a check to the candidate, records the outcome and can learn from those
outcomes. Both can inform the same project without assuming that their tools or
permission models are interchangeable.

The upstream repository documents pstack installation for Cursor and a Claude Code
adapter. Grok Build also documents its [terminal skill and plugin system](https://docs.grok.com/build/features/skills-plugins-marketplaces).
That does not establish that every pstack workflow works in every Grok surface or
in Spool's worker. Spool does not bundle pstack. A user who wants to try it should
review the upstream instructions and permissions in the chosen harness, then prove
one harmless workflow on sample data before using it on a real project.

## Try the factory idea without an account

With Spool installed, choose a new folder name that does not exist:

```sh
spool up spool-demo
spool patch spool-demo/next/mission.json --id next --pool spool-demo/pool.json
```

The [offline example](start.md#2-see-it-work) uses bundled Python scripts, not
Grok, pstack or a live model. It compares two ways of fixing three small bugs,
keeps the way that did better on those checks, and tries a new bug. Inspect the
actual test result and patch; do not infer a provider's quality or speed from it.

For your first real job, keep that same shape:

1. Reproduce one defect in an isolated copy with a check that fails for the known
   wrong behavior. For example, a synthetic inventory import must count the same
   event ID only once.
2. Make a [mission](protocol.md#the-mission) that names the goal, relevant files,
   allowed edits, trusted check and budget. Keep the expected result fixed.
3. Review which workers are eligible using a local plan in your configured pool.
   Planning does not start an agent. Start work only after you approve the resources
   and permissions; see [your first job](queue.md#your-first-job).
4. Inspect the patch and the actual passing check. If the job fails, keep that
   outcome visible. Run the relevant combined project checks before merging.

This is how to apply the verification-first idea whether the writer is Grok Build
or another supported worker. It does not grant new access, expand a budget, or
authorize a merge. The [verification principle](verification-principle.md) explains
why useful, still-valid outcomes matter more than raw activity.

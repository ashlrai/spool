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

Grok Bot has its own cloud environment and connected tools. It is a persistent
teammate, not the `grok` terminal worker or a Cloud Agents API session. Keep its
account, repository access and message route separate.

- **Desktop:** Prepare a [handoff](persistent-agents.md#hand-over-one-issue) and
  review it before sending. A desktop route needs a unique chat name and an
  authorized worker. `spool team sync --grok-bot` imports the visible roster, not
  messages. [Grok Bot deep links](https://docs.grok.com/grok-bot/deep-links)
  prefill a message but do not send it.
- **Slack:** A [Team Bot](https://docs.grok.com/grok-bot/create-a-team-bot) needs
  its own Slack setup. Spool's [Slack bus](bus.md#write-to-a-slack-channel) uses
  a separate authorized app. A Slack delivery receipt does not mean the Bot
  read or acted on the message.

Only hand over approved repository work. A reported activity state does not
prove message receipt or passing checks. Inspect the actual pull request and
its exact check results.
The current [persistent-agent table](persistent-agents.md#what-each-one-needs)
has no attributed public contribution for Grok Bot. That is not proof that it has
never been used.

## Keep account balances separate

Grok Build and Grok Bot can show different limits. Check which plan and account
the reading belongs to before giving any of it to Spool.

| Plan or meter | What the provider reports |
| --- | --- |
| Legacy Grok Build Team | A first-party model pool and an Other Models pool for each paid seat. Both reset with the monthly team billing cycle, not with the Bot's week. |
| Legacy Grok Bot | Its own weekly allowance on the Grok Build account, shown under **Settings → Usage & billing**. Linking an eligible personal plan grants the larger allowance, not the sum of both plans. |
| The X Subscription | A single weekly first-party allowance for each paid seat, shared across the eligible Grok apps, Build and Bot. Third-party model costs are separate. |
| Additional usage or credit | The provider may show extra charges, a cap, or a prepaid balance and its expiry. None is another included allowance. A credit balance does not say it may be used with additional usage disabled. |

See [legacy plans](https://docs.grok.com/build/agents-window/account/pricing/legacy-cursor-plans),
[team pricing](https://docs.grok.com/build/agents-window/account/teams/pricing),
[usage and limits](https://docs.grok.com/build/agents-window/help/models-and-usage/usage-limits)
and the [Bot FAQ](https://docs.grok.com/grok-bot/faq). The
[Bot account menu](https://docs.grok.com/grok-bot/settings-and-notifications)
can switch between saved accounts; that does not change which account the CLI
or another connected app uses.

Use the [second-account setup](providers.md#see-who-is-signed-in) for truly
independent subscriptions. Spool's current [terminal reader](usage.md#grok-and-devin-max)
expects a weekly limit with a reset time. Its [browser reading](browser.md)
expects the weekly included meter and the named account on the exact usage page.
Neither reads every legacy Team balance, Bot allowance or promotional credit.
The CLI inventory can discover a usage JSON option, but does not interpret an
unknown schema as a plan balance. Leave unrecognized or missing readings unknown.
Keep the provider's reset date as a date when no time is given; don't make up an
exact reset hour or assume a window has refreshed.

The official [Team Admin API](https://docs.grok.com/build/agents-window/account/teams/admin-api)
documents per-member spend and current-cycle percentage fields, with historical
or custom windows omitting the live percentages. Its usage events can report
spend by product; those are not Bot weekly allowance readings or proof of a
remaining promotional grant. They also do not establish that a particular CLI
or Bot uses the member whose spend appears in the report. Spool does not have
a Team Admin API allowance collector here. Do not treat a team spend report,
a free-looking model, or a saved account label as permission to spend.
Keep additional usage off unless you explicitly intend to pay for it.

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

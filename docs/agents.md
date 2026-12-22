# Use Spool with a coding assistant

Give your assistant the [Spool skill](../skills/spool/SKILL.md) and a
specific goal. It can use the CLI directly. The skill contains instructions
only. It installs nothing and grants no access to your accounts.

In a pipe Spool answers with JSON. In a terminal `--json` does the same.
[Exit codes](protocol.md#first-request) tell done, failed and error apart.

For shared project context, connect an [actor-scoped MCP server](team-mcp.md).
Each client can read its own inbox and relevant [team notes](team.md).
The [message bus](bus.md) records delivery evidence separately.

## Try it offline

Use an installed `spool`, or run `cargo install --locked --path .` in a
trusted Spool checkout with Rust 1.89 or newer. The build may download
dependencies. These commands need no account.

```sh
spool community list --table
spool community demo --out case.json
spool community check case.json
```

For a first assistant run, try this request.

> Read skills/spool/SKILL.md. Run one community demo offline and verify
> its JSON in a fresh file. Explain which worker got more calls and why.
> Leave my providers, checkout and queue alone.

## Make the skill discoverable

You can point a coding agent directly at the file. For project discovery,
copy the reviewed `skills/spool` folder to one matching destination.
Keep the file named `SKILL.md` and preserve any existing local version.

| Assistant | Project folder |
| --- | --- |
| [Codex](https://learn.chatgpt.com/docs/build-skills), [Devin](https://docs.devin.ai/onboard-devin/migrate-from-other-agents), [Grok Agents Window](https://docs.grok.com/build/agents-window/skills) | `.agents/skills/spool/` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `.claude/skills/spool/` |
| [Grok terminal](https://docs.grok.com/build/features/skills-plugins-marketplaces) | `.grok/skills/spool/` |

## Give it your own task

Use a [configured pool](providers.md) or try `spool up spool-demo` with
Python for a local example. For an existing mission, replace the paths
in this request.

> Use Spool with my-pool/pool.json. Read cached status and preview
> work/mission.json. Show the selected files, eligible workers, budget and
> verifier. Stop before dispatch.

For a repair, give the assistant the approved workers, file boundary,
[check](repair.md) and unit ceiling. A direct [run](protocol.md) serves
one mission. A [queue consumer](queue.md) serves the entire pool.
A [leader turn](lead.md) can suggest a next action using a fleet snapshot.
Review the suggestion against current state before acting on it.

## Work with a chat-only teammate

Choose an open ID. Print `spool community prompt weekly-2` with your
chosen ID and send just the resulting public puzzle. Save the reply's JSON
as `reply.json`. Run `spool community check reply.json` locally. The checker
replays the numbers and their control. It never runs code in the reply.

Follow the [contribution guide](../examples/community/README.md) to turn
the verified result into a one-line patch. The coordinator keeps the pool,
provider connections and ledger. A contributor needs only the public
challenge and the ability to return four integers.

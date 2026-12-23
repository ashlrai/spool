# Use Spool from a coding assistant

Any assistant that can run a command can work with Spool. Give it the
[Spool skill](../skills/spool/SKILL.md), which says how to look, plan, run and
report. It installs nothing and opens no account.

> Read skills/spool/SKILL.md. Run `spool up spool-demo`, which needs no account. Tell me
> which way of working got the next job and why. Leave my pool alone.

`spool community demo` solves one of the public challenges offline, for practice.

To set up Spool for a project, give it this:

> Set up Spool for this project. Follow https://spool.ashlr.ai/llms.txt

## Let it find the skill by itself

`npx skills add ashlrai/spool` puts it where your assistants look for skills. This is an
[open command](https://github.com/vercel-labs/skills) that needs Node.js. Or copy the
folder `skills/spool` of this repository there yourself:

| Assistant | Folder in your project |
| --- | --- |
| [Codex](https://learn.chatgpt.com/docs/build-skills), [Devin](https://docs.devin.ai/onboard-devin/migrate-from-other-agents), [Grok in its window](https://docs.grok.com/build/agents-window/skills) | `.agents/skills/spool/` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `.claude/skills/spool/` |
| [Grok in a terminal](https://docs.grok.com/build/features/skills-plugins-marketplaces) | `.grok/skills/spool/` |

## Let it look things up

The program has all of these pages. They fit its version and need no network:

```sh
spool docs --find "use two accounts"
spool docs vault#one-vault-for-everything
```

The first line prints the three places that answer best, with their text, and the commands
for it. The second prints one part of a page, and without the `#` all of it. In a pipe this
is Markdown, and with `--json` an object. Help and errors name the page about their command.
An assistant that is connected over MCP asks `spool_docs`.

## Give it your own work

Say which files, which workers and how much:

> Use Spool with my-pool/pool.json. Plan work/mission.json. Show me the files, who
> could do it, the budget and the check. Stop before you start anything.

An assistant with your rights can do what you can do with Spool. To let one only
read and write notes of a team, connect it [over MCP](team.md#connect-an-agent).

Spool answers it in JSON. After a wrong command or option, it says what to type
instead. If your assistant works in a real terminal and gets text, it can add
`--json`. [How commands answer](protocol.md#how-commands-answer) has the exit codes.

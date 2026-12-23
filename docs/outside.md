# See what you work on outside Spool

You talk to Claude Code, Codex or Grok yourself, and Spool shows it: which project, since
when, and how many helpers work there.

```sh
spool outside
```

The session where you typed last is marked `steered`.

| Tool | Which sessions | Helpers |
| --- | --- | --- |
| Claude Code | In a terminal, in the Claude app and in an editor | Yes |
| Codex | In a terminal, in its app and in an editor | Yes |
| Grok Build | In a terminal | Yes |
| Antigravity | In a terminal, without a title | No |

A session is there while it works and for an hour after its last sign of life. What Spool
or another program started is left out. Devin's command line is not read yet: it keeps its
sessions in a database, and those that Spool started stand in it too.

## What is read

Only files on this computer that these tools write anyway, and of each only the start and
the end. What comes out is the tool, the name of the project folder, the title of the
session, times and counts. No word of a chat is shown, kept or sent anywhere, and nothing is
written to a session.

To turn it off for every factory of yours:

```sh
spool outside --off
```

`spool outside --on` turns it on again.

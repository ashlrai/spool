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
| Devin | In a terminal | No |

A session is there while it works and for an hour after its last sign of life. What Spool
or another program started is left out. Devin keeps every session in one database; Spool
reads the names, the project and the times, never a word of a chat. A session whose folder
Spool made for a call is left out.

An agent that you started in Conductor, Paradev, Emdash or T3 Code is found the same way. Those
apps give it a copy of the project, so Spool names the project and the app.

In the sidebar, the resource pool shows where you work beside what Spool may use.
Point at the account to see its sessions, even when the sidebar is folded.

## Cloud activity observed by you

Cloud sessions you started outside Spool are not found by the local scanner.
A tool that works on your computer can report sessions it actually sees in Devin
or Codex, without giving Spool access to the provider account. Use the command
once you have observed the current status:

```sh
spool outside --report-cloud devin
```

Pass one JSON object on standard input with `observed_at` (seconds since the
Unix epoch) and `sessions`, a complete list for that provider. Each entry
has `id` (the lowercase 64-character SHA-256 of a stable session identity,
not a URL) and `working` (true or false). Do not send titles, messages, account
details or links. An empty list clears the current report for that provider.

Home shows these reports separately from jobs that Spool itself observes.
They expire after two minutes, cannot start or steer a job, and do not prove
a provider session or a usable allowance. Spool does not look at cloud accounts
on its own through this command. Turning outside observations off hides these
reports; after turning them on again, only newer observations count.

## Go on with it in Spool

While you steer from another tool, the top of the [leader](lead.md) says which one. Press
**Continue here**. The tool makes a copy of your session, and the copy writes down what
whoever goes on has to know. You read that first. **Give it to the leader** sends it along
with your questions from then on, until you leave it out or a day has passed.

Your session stays as it is, also while it works. The summary takes some of the plan of that
tool, more for a long session. On the command line it is

```sh
spool outside --brief ID
```

| Tool | How | What stays behind |
| --- | --- | --- |
| Claude Code | `--resume` with `--fork-session` | Nothing |
| Codex | `codex exec fork` with `--ephemeral` | Nothing |
| Grok Build | `--resume` with `--fork-session` | The copy, in its list of sessions |
| Antigravity | It does not say which chat that was. Tell the leader in a sentence what you work on | |
| Devin | Spool cannot ask for a summary there yet. Tell the leader in a few sentences | |

The copy has no tools, so it can change nothing. The line is gone once you ask the leader
something.

## What is read

Only files on this computer that these tools write anyway, and of each only the start and
the end. What comes out is the tool, the name of the project folder, the title of the
session, times and counts. No word of a chat is shown, kept or sent anywhere, unless you press
**Continue here**, and nothing is written to a session.

To turn it off for every factory of yours, use the settings of the app or

```sh
spool outside --off
```

`spool outside --on` turns it on again.

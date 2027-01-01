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
or Codex, without giving Spool access to the provider account. For a current
Codex observation use

```sh
spool outside --report-cloud codex
```

For Devin use `spool outside --report-cloud devin` instead.

Pass one JSON object on standard input with `observed_at` (seconds since the
Unix epoch) and `sessions`. Each entry has `id` (the lowercase 64-character
SHA-256 of a stable external session identity) and `working` (true or false).
Do not send titles, messages, links, account details or credentials.

When two tools watch the same provider, give each a different stable `observer`,
the lowercase SHA-256 of a random identifier kept by that tool. Use the same
session digest in both tools for the same provider session. Each list replaces
only what its observer reported. An empty list clears that observer. Omitting
`observer` updates the original shared list. Spool accepts up to 16 named
observers and 64 session entries in total per provider. Input and each saved
file must fit in 16 KiB.

This example shows the shape of an old Codex observation. Its timestamp and
digests are made up.

```json
{
  "observer": "1111111111111111111111111111111111111111111111111111111111111111",
  "observed_at": 1000,
  "sessions": [{
    "id": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "working": true,
    "requested_model": "gpt-6.3-astra",
    "requested_mode": "persistent"
  }]
}
```

For Codex, use `observed_model` and `observed_mode` only for what you saw.
A request alone leaves both unknown. Omit details you do not know. Modes are
`standard` and `persistent`. Model labels are `gpt-6.3-astra`, `gpt-6.2-astra`,
`gpt-6.2-sol`, `gpt-6.1-sol`, `gpt-6.1-terra`, `gpt-6-astra`, `gpt-6-sol` and
`gpt-6-luna`, each also accepted with `-fast`.

`spool outside --json` lists each provider session once in `reported_cloud`,
with the hashes of named `observers` when present. Each observer expires after
two minutes. If fresh observations disagree about work, the session stays out
of the list. A detail appears only when all fresh observations agree on it.

Home and Live label these reports separately from Spool calls. They come from
the owner, have no provider verification and cannot start or steer a job,
change its route or establish an allowance. Spool does not look at cloud
accounts on its own through this command. Turning outside observations off
hides these reports. After turning them on again, only newer observations count.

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

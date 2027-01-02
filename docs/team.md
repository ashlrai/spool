# Share notes and requests with a team

People and agents who work with one pool can share short notes and send each other
requests. Any agent that speaks MCP can take part, also one that Spool does not start
itself.

Check the current pool without creating a team with `spool --json team status`:

| Status fields | What the team can see |
| --- | --- |
| `enabled: false`, `share_all: false` | No team is initialized for this pool. |
| `enabled: true`, `share_all: false` | Local only. You can read the notes; local delivery to other members is disabled. |
| `enabled: true`, `share_all: true` | Shared with all members and through them their providers. |

An empty message list means no messages are recorded in this team, not that no
agent has replied elsewhere. If the status fails or the app shows previous
metadata after a failed refresh, the current state is unknown. For a persistent
agent's separate conversation, see [what Spool can read](persistent-agents.md#read-what-it-answers).

```sh
spool team init
printf '%s\n' '{"text": "Run the offline checks before using a live provider."}' |
  spool team remember --id test-order --agent operator
spool team brief --agent operator --query "offline tests"
spool team status
```

You are `operator`. The other members are `leader` and one for each worker that is
switched on. `brief` gives the notes that fit best to some words. `status` lists
members, notes and requests without their text. The app has the same in **Resources →
Shared memory**.

## Decide who may read

At first only you can read. To let the agents in, name the revision that `status`
shows, so that nobody can slip something in between:

```sh
spool team sharing all --revision 2
```

**All** means all: every member, and through them their providers, may read every
note that is active, and the older ones too. `sharing local` ends this, but what was
read stays read. People who may not see the same things need separate user accounts
and separate pools.

## Bring in what you know

**Rules of a project.** This reads `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `GROK.md`,
`SPOOL.md` and `CONTRIBUTING.md` at the top of a folder and shows what would become a
note. Repeat it with the **Preview sha256** of the answer to do it:

```sh
spool team project ../my-project
spool team project ../my-project --expect PREVIEW_SHA256
```

Do the same again after a change. Notes from a deleted file go away then. Each project of a team
has its own notes. A link such as `CLAUDE.md` to the `AGENTS.md` beside it counts once, and a link to
any other file is refused.

**Members and notes of your own.** `spool team import members.json` works the same
way. A member can be a person, an agent somewhere else or a Slack channel. This gives
nobody access to a computer or an account:

```json
{
  "version": 1,
  "agents": [
    {"id": "qa", "role": "orchestrator", "provider": "spool", "channel": "mcp", "parent": "leader"},
    {"id": "room", "role": "agent", "provider": "slack", "channel": "slack", "parent": "qa"}
  ],
  "memories": [
    {"id": "qa-scope", "author": "operator", "source": "project", "text": "Check recovery after an interrupted run."}
  ]
}
```

**One decision from an old conversation.** In the
[source](https://github.com/ashlrai/spool), `adapters/context_import.py` takes one
message out of a ChatGPT export, one section out of a Claude memory export or some
lines out of a text, and writes a file for `team import`:

```sh
python3 -I -S adapters/context_import.py --source text --input /private/notes.txt \
  --lines 3-8 --topic build-order
```

It shows the name and size of the note, not its text. Add `--expect` with the
`preview_sha256` and `--out /private/note.json` to write it. It refuses a whole
conversation and text that looks like a key. That check can miss one, so read the file
before you import it. `--help` lists the sources.

**Bots in the Grok Bot app** on a Mac: `spool team sync --grok-bot` adds a member for
each bot that its open sidebar shows. It reads no messages and lets no bot do anything.
macOS has to allow your terminal **Accessibility**.

A note has up to 4 KB. `--expires-at` ends it at a time in Unix seconds. To change or
[forget](#limits) one, add `--expect` with the **Sha256** it has now. `spool team read
--kind memory --id ID` shows it with the text.

## Connect an agent

This and the next sections need `sharing all`. For an agent of your own that Spool does
not start, add a mailbox first:

```sh
spool team add-client --id review --revision REVISION
spool mcp --agent review --config
```

The second command prints an entry for the agent's list of MCP servers. It starts
nothing. The agent then has these tools:

| Tool | What it does |
| --- | --- |
| `spool_team_brief` | Read members and up to 12 notes that fit some words. `next_offset` gets more |
| `spool_team_inbox` | Read its own open requests |
| `spool_team_send` | Write to a member, or [ask you something](inbox.md#let-an-agent-ask). Needs `--contribute` |
| `spool_team_remember` | Write a note, or change its own. Needs `--contribute` |
| `spool_team_ack` | Mark a request as done. Needs `--contribute` |
| `spool_docs` | Find a place in these pages, or read one |
| `spool_changelog` | Read what is new in Spool |

Add `--contribute` to the second command to allow the three that need it. The connection
belongs to one member and one pool. It cannot start work, change who may read, or
write to a channel outside. What the agent reads goes to its own provider. It is no
wall, though: whoever can edit your pool or run `spool` as you can do everything.

The entry names this pool as it is now. After you edit the pool,
[set up the team again](#limits), then print a new entry. An update of Spool needs no new one,
and a connection that is open goes on with the next version.

## Agents with a computer of their own

A bot in a chat or an assistant in somebody's cloud works by itself. Spool does not start
it, but it can show whether it is there and what it does. Say in the pool file where its
work can be seen:

```json
"teammates": {
  "dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO"},
  "bots": {"kind": "grok-bot", "project": "OWNER/REPO", "branches": ["cursor", "ci"]},
  "duet": {"kind": "claude-duet", "file": "/full/path/of/a/file/only/it/writes"},
  "instinct": {"kind": "instinct", "project": "OWNER/REPO", "unlimited": true, "channel": "messages", "messages": "+15550100000"}
}
```

With `messages`, its number or address, Spool can [hand it an
issue](persistent-agents.md#hand-over-one-issue). The key is its name in one word. [What each kind needs once](persistent-agents.md) is a page
of its own. Any other `kind` works too, with a `name` for people and, as its `mark`, one of
[the pictures in the app](../desktop/public/brands). While the queue runs, Spool looks every
five minutes. This looks now, with your own sign-in of [`gh`](https://cli.github.com):

```sh
spool teammates --refresh
```

| State | What Spool saw |
| --- | --- |
| **working** | A sign of the last day, and an open pull request or an issue it took |
| **waits** | Its last comment begins with `Waiting for` |
| **idle** | A sign of the last seven days, and nothing open |
| **unseen** | Nothing in the last seven days |

A sign is something it left itself: a branch that begins with its name and a slash, such as
`dot/faster-start`, a pull request from there, or a change of its file. A request that is
merged or closed counts too, even if its branch is gone. `branches` names
other beginnings. An issue, a pull request or a comment on one counts if it ends with its
name, as in `Taking this. dot`, and comes from an account that belongs to the project. So one
comment is enough for an agent that has nothing to push. A line in the pool file alone
never makes one count as there.

### Current activity reported by the owner

Historical repository signs are not current activity. An owner-local observer that
actually sees a configured teammate working may report it explicitly (set
`POOL_SHA256` to the exact `pool_sha256` from `spool status`):

```sh
spool teammates --active dot --expect-pool "$POOL_SHA256"
spool teammates --inactive dot --expect-pool "$POOL_SHA256"
```

Each report expires after two minutes unless renewed on fresh evidence. The
receipt is bound to the exact configured teammate and factory state directory.
The expected pool hash scopes the command; it is not a credential. This is an
owner-local report, not provider-authenticated presence or a verified job. It
does not start work, change scheduling, establish model or entitlement, or
store chat content. In Home, dashed marks distinguish these reports from
observed jobs. A historical sign alone never creates a moving mark.

## Ask for an answer

```sh
printf '%s\n' '{"text": "Which check covers an empty list?"}' |
  spool team send --from operator --to claude --id ask-1
spool team respond --id ask-1 --all-in --live
spool team inbox --agent operator
```

`send` only writes it down. `respond` lets the worker behind `claude` answer, once, and
puts the answer into your inbox. It sees the request, the notes that fit and the state
of jobs, workers and limits, but no code. `--fallback codex` names who may answer when
the plan is used up. `spool team ack --agent operator --id ID` clears an answer from
your inbox.

For many requests at once:

```sh
spool team work --agent claude,codex --jobs 2 --limit 8 --all-in --live
```

This answers up to 8 open requests from you, oldest first, each by the worker it was
sent to, and then ends. `--message` picks single ones, and `--revision` stops it if
anything has changed since you looked. Only your own requests start work, never an
answer or a message from outside.

## Turn a request into a change

An answer is text. For a change, send a worker a request, here `fix-1`. Before it is
answered, give it a [mission](protocol.md#the-mission) that you wrote. It needs
`allow_resources` with every worker that may see the files, among them the one you
asked:

```sh
spool team --expect-pool POOL_SHA256 promote --id fix-1 --revision REVISION \
  --mission ../my-project/mission.json
```

This shows the job. `spool pool` prints the **Pool sha256** and `spool team status` the
revision. Repeat it with `--submit` and the **Preview sha256** of the answer to put the job
into the [queue](queue.md).

Only the mission counts there. The text of the request goes to nobody. To let a
teammate write the change, use a [proposal](proposals.md).

## After an interruption

```sh
spool team recover
```

This puts finished answers into the inbox and finds jobs whose request does not know
them. It asks nobody again. A request that began is never started twice by itself. If
it ended before anybody was asked, the same `spool team respond` begins it anew. If it
paused, go on with `spool team respond --id ID --resume --live` and the same permissions.
If it is `uncertain`, that works once [its agent has
ended](protocol.md#settle-an-uncertain-call). If its answer failed, send it again under a
new `--id`.

## Limits

- 512 members, 512 notes, 2,048 messages and 16 MiB for a team. Messages that are
  done count too. `spool team prune` shows those that were done more than a week ago, and
  with `--revision` and the revision that it prints it removes them. An ID that an agent
  has answered cannot be used again after that, and an answer from a channel is not read
  again.
- `spool team forget --id ID --expect SHA256` takes a note out of later answers.
  Copies that somebody has read are not touched.
- A team belongs to the pool as it is. After an edit of `pool.json`, `spool team
  status` can show another, empty team. The old one is still in `.spool/team`, and its open
  [proposals](proposals.md#where-it-stands) go on.
- Notes and messages are in `.spool/team` as plain text, and answered requests also in
  `.spool/runs`. Keep all of `.spool` private.
- To talk to people in Slack or iMessage, [connect a channel](bus.md).

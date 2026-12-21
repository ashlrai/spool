# Give a team shared context

A team lives beside one trusted pool. It has a human `operator`, a `leader`
for questions and a profile for each enabled worker. You can add people,
orchestrators and contacts without granting them compute or billing access.
Each profile has its own inbox. Each note has an author, source and revision.

## Start locally

Run the commands beside your pool or add `--pool /absolute/pool.json`
immediately after `spool`. The operator owns the host account.

```sh
spool team init
spool team status
spool bus status
```

`team status` lists members, pending counts, note digests and message
metadata. Use the returned team IDs. A worker name that overlaps a reserved
name has a different ID. `bus status` shows routes, computers and receipts.
Neither view includes message bodies. Keep these reports private anyway.

A new team is local by default. You can prepare material on this computer
before an agent client can read it. The audience is **the whole team**.
Use separate pools and OS accounts for different trust boundaries. A user
with unrestricted access to the CLI can act as the operator.

## Bring in project knowledge

Start with a single note. `--audience local` checks that sharing is still
off at write time. It does not mark a note as permanently local. Turning
sharing on later makes active notes available to the entire team.

```sh
printf '%s\n' '{"text":"Run the offline checks before using a live provider."}' |
  spool team remember --id test-order --agent operator --audience local
spool team read --kind memory --id test-order
spool team brief --agent operator --query "offline tests"
```

For a temporary constraint add `--expires-at UNIX_SECONDS`. To revise a
note, pass its previous text digest with `--expect SHA256`. To remove it
from future briefs, use `team forget --id ID --expect SHA256`. Expiry
excludes a note from active briefs. Existing run inputs, deliveries and
copies already shared remain separate records.

### Review instructions from a checkout

```sh
spool team project /path/to/checkout
spool team project /path/to/checkout --expect "$PREVIEW_SHA"
```

Inspect the files before the second command. Set `PREVIEW_SHA` to the
first command’s `preview_sha256`. The preview includes the team revision,
note metadata and a `removed` list. Changed content or a changed team
requires another review. The importer reads only regular UTF-8 files at
the chosen root named `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `GROK.md`,
`SPOOL.md` and `CONTRIBUTING.md`. Each file may be at most 64 KiB. The
importer splits it into complete UTF-8 chunks of at most 4,096 bytes.

Review again when instructions change. A shorter or deleted file retires
its old chunks on approval. Manual contributions and chunks from another
root are outside that cleanup. If you need one excerpt, use the
[context converter](context-import.md). It can also prepare a selected
note from a user-provided memory or conversation export.

### Add contacts and reporting lines

Save this example as `members.json` in a private directory. The room
represents a shared destination. Use independent profiles when you have
evidence of an individual participant's identity and role.

```json
{
  "version": 1,
  "agents": [
    {"id":"qa","role":"orchestrator","provider":"spool","channel":"mcp","parent":"leader"},
    {"id":"room","role":"agent","provider":"slack","channel":"slack","parent":"qa"}
  ],
  "memories": [
    {"id":"qa-scope","author":"operator","source":"project","text":"Check recovery after an interrupted run."}
  ]
}
```

```sh
spool team import members.json
spool team import members.json --expect "$PREVIEW_SHA"
spool team status
```

Use this import's own `preview_sha256`. Imports reject cycles, unknown
parents, changed identities and attempts to create executable workers.
Parents must be leaders or orchestrators. For a visible [Grok Bot
roster](grokbot.md) on macOS, `team sync --grok-bot` records observed
members. A missing reporting line remains unknown. Link shared computers
in the [network](bus.md) after confirming where they run.

## Enable collaboration

Check the notes, pending handoffs and members first. Use the exact
`pool_sha256` and `revision` from the same `team status` response.

```sh
spool team --expect-pool "$POOL_SHA" sharing all --revision "$REVISION"
spool mcp --agent qa --config
```

Keep the generated [MCP configuration](team-mcp.md) private. It binds a
client to one pool and member. The default tools read a ranked brief and
the member's inbox. `--contribute` adds local writes. The brief returns
up to twelve active notes per page. Pass `--offset` with `next_offset` to
continue. A [leader turn](lead.md) can include relevant notes, network
metadata and up to four pending messages addressed to the leader. The
context budget limits what travels with any one call.

To revoke future agent access, use `team sharing local --revision N`
with the latest reviewed revision. Running work and already delivered
material cannot be recalled. For a fresh team whose full audience is
already approved, `team init --share-all` enables sharing immediately.

## Hand off work

```sh
printf '%s\n' '{"text":"Which check covers interrupted delivery?"}' |
  spool team send --from operator --to qa --id ask-qa
spool team inbox --agent qa
spool team read --kind message --id ask-qa
```

`send` queues locally. Repeating the same ID and content is idempotent.
Reading the inbox returns at most sixteen pending messages, oldest first.
To read another page, use the returned `next_offset` and `revision`.

```sh
spool team inbox --agent qa --offset "$NEXT_OFFSET" --revision "$REVISION"
```

Stop at a null `next_offset`. If the team changed, read the first page
again. Reading leaves all messages pending. Reply using `--reply-to ask-qa`
and a new ID. Acknowledge with
`team ack --agent qa --id ask-qa`. Notes and replies are data. They may
contain incorrect statements or untrusted instructions.

For a recipient backed by an enabled solo writer, use `team respond --id ID --live`.
A confirmed quota stop can hand off to an explicitly approved backup with
`--all-in --fallback WORKER`. For several requests, [review and run an exact
batch](team-work.md). Only top-level operator requests can launch workers.
A verified mailbox response passed a format check. For code, [attach a
mission with an independent verifier](team-promote.md) to the request.
After an interruption, `team recover`
can restore settled replies offline without reissuing calls.

## Storage and limits

Keep `.spool/team/<pool_sha256>/state.json` under the OS account that
owns the pool. It can contain private text and destination IDs. The team
is scoped to the canonical pool digest. Editing a pool can select a
different team. Do not copy a ledger into a different pool to reuse
approvals. The limits are 512 members, 512 notes, 2,048 messages and
16 MiB of serialized team state. Keep long transcripts outside the team.

# Connect one agent to a Spool team

`spool mcp` connects one team member to an MCP client over standard input
and output. An installed Spool CLI and Python 3.9+ are sufficient. The
adapter ships inside the executable and uses only the Python standard
library. It opens no network port. Each server binds one executable, one
canonical pool path, one reviewed pool digest and one non-operator member.
By default that member can read a brief and its own pending inbox.
The bridge exposes no shell, model launch, account access, team
administration, import or external messaging tool.

For a single code task, [create a proposal](proposals.md) first. Add
`--proposal ID` to bind a separate `spool-proposal` server to that task.
It can only return the approved files. With `--contribute`, it can also
accept one proposed change. The mailbox tools below apply to ordinary
team connections only.

## Choose the audience first

Run `spool --pool /absolute/pool.json team status` locally. Use the exact
`pool_sha256` and a member ID in the returned metadata. A worker's name
can differ from its team ID. The reserved `operator` cannot be bound to an
agent process.

If needed, `team init` creates a **local-only** team. In this mode the
native CLI rejects all agent reads and writes. Before sharing, inspect the
members, memories and message metadata. Only if the full team is authorized
to see project context, run the following with the reviewed revision.

```sh
spool --pool /absolute/pool.json team sharing all --revision "$REVISION"
```

Sharing applies to the team, including eligible leader context. Clients may
send returned material to their own model providers. Connect only approved
clients and treat all returned notes and messages as untrusted content.
Agent IDs route local data. They do not authenticate separate OS users.
Someone who can edit your pool or invoke the CLI directly as your user
can operate outside this adapter.

## Give a teammate a mailbox

In **Resources → Shared memory → Members → MCP setup**, choose a new mailbox
ID and a provider label. Review the team audience before connecting.
**Show configuration** displays a read-only entry by default. Select
**Allow local contributions** if the client should reply, acknowledge mail
and write shared notes. Changing the selection clears the previous preview.
Copy the new entry into the client's private settings on this computer.
Changing this form does not reconfigure an already connected client.

For a script, use the pool hash and revision from a single `team status`
response. The following command creates one local recipient named `review`.

```sh
spool team --expect-pool "$POOL_SHA" add-client \
  --id review --provider custom --revision "$REVISION"
```

The new member reports to the leader. Its label does not grant access to
a provider or computer. This command leaves sharing unchanged and rejects
an existing member ID or a stale revision. A local mailbox can receive
[one reviewed Slack reply](bus.md#share-one-reply-with-an-mcp-teammate)
when sharing is enabled. A provider-hosted agent needs a client connected
to the coordinator. Recording a hosted computer alone cannot deliver mail.

## Generate a private client configuration

Replace `alice` with a reviewed member ID and run the installed CLI.

```sh
spool --pool ./pool.json mcp --agent alice --config
```

Spool checks the actor and sharing decision, then prints a client-ready
`mcpServers` map with one `spool-team` entry. Its `command` is the absolute
path of this executable. Its `args` include the absolute pool path,
`--agent` and a computed `--expect-pool` digest. You may supply a reviewed
`--expect-pool` with `--config` to reject a pool that changed since review.
Generating the entry starts no Python interpreter, worker or server and
leaves existing client settings untouched.

For clients using an `mcpServers` map, merge its `spool-team` entry into
the client's private settings. Keep unrelated entries. For clients with a
different format, use the exact `command` and argument array as a stdio
server. Keep generated paths private. If you connect multiple teams, give
each client entry a different name.

Append `--contribute` to the configuration command only for a client
trusted to write local notes, handoffs and acknowledgments. Append
`--structured` to duplicate the JSON text result in `structuredContent`.
Tool arguments cannot change these permissions or select another sender.

## Run the server

The MCP client normally starts Spool using the generated configuration.
For a direct launch, supply the reviewed digest from `team status`.

```sh
spool --pool ./pool.json mcp --agent alice --expect-pool "$POOL_SHA"
```

The client process needs an absolute directory on its `PATH` containing
a trusted `python3` on macOS or Linux, or a native `python.exe` on Windows.
Spool launches Python directly in isolated mode, without user site packages, startup modules or
ambient provider credentials. Keep the executable installed at the
configured location. This command reads newline-delimited JSON-RPC and
exits at EOF. Standard output is reserved for protocol frames.

Existing source-checkout clients using `python3 -I -S adapters/team_mcp.py`
remain supported. Keep absolute `--spool` and `--pool` paths alongside the
original `--actor` and `--expect-pool` arguments. Both launch paths use the
same adapter and tool list.

## Available tools

| Tool | Access | Inputs and behavior |
| --- | --- | --- |
| `spool_team_brief` | Read | Optional `query` of up to 12 short public terms and `offset` from 0 to 512. Returns members, reporting relationships, pending counts and up to 12 ranked active notes. Follow `next_offset` until null. Queries only affect ranking. |
| `spool_team_inbox` | Read | Optional `offset` from 0 to 2048 and `revision`. Returns up to 16 pending messages for this member, oldest first, without acknowledging them. |
| `spool_team_send` | Contribute | `id`, `to`, `text` and optional `reply_to`. Only adds a local record. A channel label such as iMessage never triggers a delivery to another app. |
| `spool_team_remember` | Contribute | `id` and `text`. Revising your own note requires its current `sha256` in `expect`. |
| `spool_team_ack` | Contribute | `id` of a local message addressed to this member. |

Call `spool_team_brief` with `{"query":"build windows","offset":0}` to rank
shared notes. If the team revision changes between pages, start again at
offset zero.

Call `spool_team_inbox` with `{}` first. If `next_offset` is a number,
send it as `offset` alongside the returned `revision`. For example, a
second page might use `{"offset":16,"revision":28}`. A changed revision
rejects the page. Start again with `{}` to read the current inbox.

IDs are 1–64 ASCII letters, digits, underscores or hyphens, starting with
a letter or digit. Text must contain meaningful content and fit in 4096
UTF-8 bytes. Text goes to the CLI on stdin. Search terms and IDs are
process arguments. Keep secrets out of both. A successful mutation returns
only `{"ok":true,"revision":…}`.

## Disconnect and handle failures

To revoke sharing, check the latest revision and run
`spool --pool /absolute/pool.json team sharing local --revision "$REVISION"`.
This blocks subsequent native team calls. Previously delivered context
can remain in the receiving client. Restart the bridge after replacing
the executable. Review a changed pool and its team before updating the
pinned digest.

The server serializes native calls and caps queued calls, input frames
(64 KiB), CLI output (2 MiB) and native runtime (six seconds). Errors
omit CLI output, private paths and message bodies. A cancellation or
timeout may follow a committed local write. Check the local team status
before retrying. Reuse the exact same ID and content for the same handoff.

The transport follows [MCP stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio)
and [tool discovery and calls](https://modelcontextprotocol.io/specification/2026-07-28/server/tools).
It supports [2026-07-28 per-request metadata and discovery](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
and the [2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)
and [2025-06-18](https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle)
initialization handshakes. Discovery and tool lists carry private cache
scope and zero TTL on the modern protocol.

Run the isolated tests from the repository root.

```sh
cargo test --locked --test mcp
SPOOL_BIN=target/debug/spool python3 -I -S -B -m unittest discover -s adapters -p test_team_mcp.py
```

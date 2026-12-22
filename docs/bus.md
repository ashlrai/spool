# Connect a team across devices and channels

The bus records local handoffs, external delivery receipts and computer
observations for one [team](team.md). Receiving a message never runs a
worker. The operator separately decides which work may spend capacity.
Keep each pool under a trusted OS account.

Use [Code proposals](proposals.md) when a teammate can return code.
The bus records the offer, submission, start of verification, outcome
and closure. The packet, diff and verifier stay out of the event stream.
A Slack or mailbox response cannot trigger verification.

![Spool Network showing delivery events, route evidence and shared devices with synthetic data.](images/network.png)

## Read the activity stream

Run beside the trusted pool or add `--pool PATH` after `spool`.

```sh
spool team status
spool bus status
spool bus --expect-pool "$POOL_SHA" events --after 0 --limit 100 --wait 20
```

Take `POOL_SHA` from `pool_sha256`. Status returns the last 128 events and
current devices, profiles, routes and delivery counts. It omits text,
external message IDs and destinations. An agent or host alias may still
identify a private project. The desktop **Resources → Network** view uses
the same evidence.

Subscribers keep a cursor for each pool. Process each page in order,
save `next` after successful handling and continue while `more` is true.
An empty page means no event arrived within the wait. The page limit is
1–512 and the wait is 0–60 seconds. The bus retains 4,096 events. If a
cursor falls outside that history, refresh the snapshot, identify the gap
and resume at `head` or replay from `oldest - 1`. Use 0 for an empty bus.

| Evidence | What happened |
| --- | --- |
| Queued | The local inbox holds a message. |
| Submitted | A bridge claimed a single external attempt. A missing receipt must be reconciled. |
| Delivered | The bridge recorded a matching service receipt. |
| Received | A reply from the pinned external thread entered the operator inbox. |
| Acknowledged | The local recipient acknowledged a message. |
| Verified reply | An enabled worker returned an answer that passed the reply format check. |

No delivery receipt proves that someone read a message or completed the work.

## Count computers once

In the desktop app, open **Resources → Network → Devices → Link computer**.
Select the computer and its members, review the links and save. For a hosted
session, select its owner first. Use **Edit links** to change the other
members sharing that session. A roster can supply automatic links. The
editor shows these separately so they can follow future roster changes.

A member can use a connected computer and a provider-hosted session.
Record those relationships separately. Use only existing team IDs. A
connected computer must be `local` or an approved SSH alias. These
commands associate two people or agents with one computer of each kind.

```sh
spool bus device --agent qa,reviewer --host local
spool bus device --agent qa --hosted linux
spool bus share --owner qa --agent reviewer
spool bus status
```

For a reviewed change, pass the pool hash to `bus --expect-pool` and the
`head` from that pool's `bus status` to `device --expect-head` or
`share --expect-head`. Spool compares the head while holding the team lock.
If activity advanced since review, reload the directory and review again.

`share` replaces the additional member list. Use `--clear` to clear manual
links. A [Grok Bot roster](grokbot.md) is linked automatically to a hosted
computer registered under `grok-bot` with provider `grok`. Multiple bots
on that account [share one computer](https://docs.grok.com/grok-bot/faq).
A link never increases scheduling slots, establishes a remote login or
proves that a particular GPU is available.

A reported computer stays **Reported** until you have a timely measurement.
Run `python3 -I -S adapters/compute.py` from the repository on the hosted
computer itself. Return the single JSON result through an authorized
channel and pass it promptly to the coordinator.

```sh
spool bus device --agent qa --measurement < sample.json
```

Spool checks the sample structure and time. The sender is responsible for
its origin. The live reading becomes stale after 45 seconds. Use
[Compute](compute.md) to monitor SSH peers, [Access](access.md) to check
local sign-ins and [cloud inventory](cloud-inventory.md) to distinguish
advertised features from an account's measured capacity. Sign in with
the provider on each device. The bus does not transfer login material.

## Connect one Slack thread

Use a **shared** team with an external profile such as `room` in the
[team example](team.md#add-contacts-and-reporting-lines). An enabled worker
cannot be an external route. Bind the exact workspace and channel IDs via
standard input. Keep bindings private. The sample IDs below are fictional.

```sh
printf '%s\n' '{"transport":"slack","workspace":"T0000000000","target":"C0000000000"}' |
  spool bus --expect-pool "$POOL_SHA" bind --agent room
printf '%s\n' '{"text":"Which verifier covers a failed handoff?"}' |
  spool team send --from operator --to room --id qa-1
spool bus --expect-pool "$POOL_SHA" preview --id qa-1
```

Preview returns the private destination, complete message body and
`expect` digest. Inspect them before authorizing any send. A pinned
destination cannot be silently changed. Use a new contact for another
room. Everyone in the channel may see a post. Treat replies as statements
from the channel unless you independently confirm who wrote them.

### Check the sender

Use Python 3.9+ and an authorized Slack app. Provide a dedicated
`SPOOL_SLACK_TOKEN` through the process environment of the trusted
client. Keep it out of the pool, source tree, shell history, messages and
screenshots. Spool uses [auth.test](https://docs.slack.dev/reference/methods/auth.test/)
and [conversations.info](https://docs.slack.dev/reference/methods/conversations.info/)
to verify the workspace, sender and membership. This adapter accepts an
active internal channel. It rejects DMs, group DMs and Slack Connect.

```sh
spool bus --expect-pool "$POOL_SHA" slack --id qa-1 check
```

A successful check returns the sender ID for private review. Add `--labels`
for optional workspace, channel and sender names from the same two responses.
The IDs remain authoritative. Keep these details out of shared logs and
agent prompts. Checking sends no message and claims
no attempt. Use Slack's method pages to choose the minimum scopes for
your channel and token type. Read-only access and posting are separate.

### Post only after review

The next command **sends one real message** using
[chat.postMessage](https://docs.slack.dev/reference/methods/chat.postMessage/).
Set `SENDER` from the approved identity and `DIGEST` from the reviewed
preview. Leave this step out when you only need local handoffs.

```sh
spool bus --expect-pool "$POOL_SHA" slack --id qa-1 post --sender "$SENDER" --expect "$DIGEST"
```

A claim is written before the request. It binds a fingerprint of the
authenticated sender to this pool, workspace, channel and local thread.
The ledger stores no Slack member ID. A timeout, interrupted client or
changed service response can leave it submitted. Do not post it a second
time or assign another local ID to retry.

To tolerate small clock differences, the Slack bridge records the HTTP
`Date` from its final channel check as the earliest possible service
timestamp. If the date is missing or differs from the computer's clock by
more than five seconds, the bridge stops before claiming or posting.
Check automatic time sync and review the draft again. Earlier claims and
manual bridges still require a receipt at or after local submission time.

### Recover a submitted post

After a restart, inspect `pending` privately for the original body,
destination and `expect` digest. Use `check --pending` to verify that
the current Slack account matches the original sender. Neither command
can submit a message.

```sh
spool bus --expect-pool "$POOL_SHA" pending --id qa-1
spool bus --expect-pool "$POOL_SHA" slack --id qa-1 check --pending
```

If Slack accepted the post, identify the exact service timestamp and
[read it back](https://docs.slack.dev/reference/methods/conversations.history/)
with the same sender, channel, body and digest. For a thread reply,
use its local ID and its own timestamp. Spool checks the original thread.

```sh
spool bus --expect-pool "$POOL_SHA" slack --id qa-1 reconcile \
  --sender "$SENDER" --expect "$DIGEST" --timestamp "$SLACK_TS"
```

`different_sender` means the original account is required. Older attempts
and manual bridge claims without a recorded sender fingerprint remain
readable. The Slack adapter returns `sender_unbound` for those attempts.
Leave the attempt held unless the original bridge can independently
verify a matching service receipt. Never resolve it by posting again.

### Review Slack drafts on desktop

Open **Resources → Network → Deliveries**. The outbox lists operator drafts
that have a bound route and are eligible for a preview. Each route shows
its own count. A draft stays visible after the original queue event leaves
the activity feed. Turning off shared context hides the drafts and blocks
new submissions. The leader receives counts only.

If an MCP teammate answered a forwarded Slack message, open that answer
in **Shared memory → Local mailbox**. Choose **Draft reply to original
thread**, edit the text and select **Save local draft**. The draft is
addressed to the original room through the verified incoming message.
It excludes the rest of the thread. **View deliveries** opens the next
review. Saving alone cannot contact Slack.

1. Choose **Review Slack draft** to see the private message and check
   the connected account. Confirm the sender, workspace and channel.
   For a reply, verify the original thread too. A missing connection
   still lets you inspect the local text.
2. Choose **Continue to confirmation** to review one post in the native
   app. Cancelling sends nothing. A change to the account, destination
   or message requires a fresh review.
3. If a post is **Submitted**, check Slack and choose **Review Slack
   receipt**. Enter the exact service timestamp to verify an existing
   message. This operation cannot send a second copy. If a reply check
   pauses on a possible match, choose **Review held receipt** from
   the original thread.

The CLI exposes the same metadata through `bus status`. Its `outbox`
lists unsent drafts separately from `deliveries`. Each route includes
`awaiting_review`. Read an individual message privately with `bus preview`.

### Check replies

In **Resources → Network → Deliveries**, use **Check replies** on a delivered
Slack root. If another page is available, choose **Check next page**.
**Open thread** shows local replies for that delivery, including earlier
acknowledgements. Use **All replies for me** to return to the complete
operator inbox. Opening a thread reads local metadata. Select one reply
to see its body. Checking for new replies contacts Slack.
Launch the trusted app with the dedicated authorization in its environment.
Checking a delivered message cannot post a reply.

```sh
spool bus --expect-pool "$POOL_SHA" slack --id qa-1 replies
spool team inbox --agent operator
```

Run the same `replies` command for each additional page. Spool reads at
most fifteen replies from that [conversation thread](https://docs.slack.dev/reference/methods/conversations.replies/)
and saves the last exact timestamp alongside the local replies. The
position survives closing the app, including when `more` becomes false.
Later checks start after that position. Respect the service's rate limits.

| Receipt field | Meaning |
| --- | --- |
| `matched` | Replies checked, including previously seen messages and confirmed outbound replies. |
| `imported` | New messages added to the operator inbox. |
| `more` | The service reports at least one more page. |
| `after` | Private local timestamp boundary. Keep it out of shared logs. |
| `replay` | A historical page was requested explicitly. |

To recheck older messages, use `replies --replay` for the first page
or `replies --after "$AFTER"` for a page after a known timestamp.
Each replay reads one page and can fill gaps. It leaves the saved
incremental position unchanged. A team upgraded from an earlier version
starts at the beginning once and recognizes its existing receipts.

Spool commits the entire page and position together. Concurrent readers
may see `page_changed` if another reader advanced first. Inspect
`bus status` for `more`, `checked_at` and the number of replies on each
root. A `mailbox_full` hold leaves every row in that page uncommitted.
The `mailbox` section reports remaining message slots. The separate
[team storage limit](team.md#storage-and-limits) also applies.
Acknowledging a message preserves its record and uses the same slot.

If a reply might be an unresolved outgoing post, `replies` returns
`reconcile_required` with the held post's local `id` and exits with code 1.
The entire page and cursor stay unchanged. [Recover that post](#recover-a-submitted-post)
and check the original thread again. A proven different author can send
the same text without blocking the page. A missing author cannot establish
that distinction.

Edited messages, files, ambiguous ordering, a changed body or a different
destination stop import. Inspect the service privately when an item
cannot be represented. A reply cannot acknowledge the request, launch
jobs or authorize another post.

### Share one reply with an MCP teammate

Use [MCP setup](team-mcp.md#give-a-teammate-a-mailbox) to create a
local member without a worker. In the desktop **Network → Deliveries**
view, open the thread and read one reply. Choose the teammate, select
**Review copy** and check the text and recipient before choosing
**Queue local copy**. The teammate's client may pass that text to its
own model. The copy is labeled as untrusted external text.

For the CLI, take the local `inbound-…` ID from the operator inbox and set
`REVIEW` to the first command’s `expect` digest. The preview includes the
private text. A changed team can require a new review.

```sh
spool bus --expect-pool "$POOL_SHA" relay --source "$INBOUND_ID" --agent review
spool bus --expect-pool "$POOL_SHA" relay --source "$INBOUND_ID" --agent review --expect "$REVIEW"
```

The receipt identifies the local copy. An identical retry returns
`existing`. The original acknowledgment, Slack read position and all other
messages stay unchanged. Spool includes the local source and root IDs in
the copy's `relay` metadata. It omits Slack destination IDs, service
timestamps and review digests. The copy cannot start a worker or be posted
through the bus. A contributing client can reply to the operator using
the copy's ID as `reply_to`. Open the original reply to follow the answer.
Posting back to Slack requires a separate decision.

The exact ID pattern `relay-[0-9a-f]{48}` is reserved for these copies.
Check for any preexisting local messages with IDs of that form before
upgrading. A record with that ID and no valid source fails validation.

### Prepare a reply in the original thread

Use the local `inbound-…` identifier of a received reply. These commands
prepare and inspect a draft. They never call Slack.

```sh
printf '%s\n' '{"text":"Thanks. I will check the recovery test."}' |
  spool team send --from operator --to room --id qa-2 --reply-to "$INBOUND_ID"
spool bus --expect-pool "$POOL_SHA" preview --id qa-2
```

Confirm the `thread_root` matches `qa-1` and the private `thread` value
matches the original service timestamp. A message typed locally in the
name of the room cannot select a thread. If separately authorized, repeat
the sender check and single-post procedure with `qa-2` and the **new**
preview digest. The bridge sets the original thread and disables broadcast.
It refuses a receipt for a different thread or a top-level post. A held
reply uses the same `reconcile` procedure against the original thread.

Keep reading replies on `qa-1`. Spool recognizes its confirmed outgoing
responses and keeps them out of the incoming mailbox. Reconcile an
unresolved response before processing a matching echo. CLI success exits
with 0, a bridge hold exits with 1 and invalid CLI input exits with 2.
A hold is never permission to repeat a submission.

## Use another authorized bridge

For an installed Mac Shortcut with one fixed destination, see the
[iMessage adapter](messages.md). Other transports need their own trusted
bridge. The CLI provides a local protocol for recording evidence.

1. Call `bus preview --id ID` and review the complete request. Pin the
   pool on every command. Before the single authorized send, call
   `bus claim --id ID --expect DIGEST`. A rejected claim forbids the send.
2. After verifying the service response, pass `transport`, `workspace`,
   `target`, `external_id` and the exact plain `text` as a JSON object to
   `bus deliver --id ID --expect DIGEST` on stdin. Use `bus pending --id ID`
   to inspect a held attempt. Reconcile it only with a real service receipt.
3. Read `bus thread --id ID` to locate that one delivered root. For a
   genuine reply, include its own `external_id`, the root ID as `thread`
   and the matching destination and text on `bus receive --id ID --expect DIGEST`.

The built-in Slack adapter uses `bus --expect-pool SHA receive-page --id ID --expect DIGEST`.
Its private JSON input contains `version: 1`, the `page_sha256` from
`bus thread`, the starting `after` timestamp or null, booleans `more` and
`replay`, and zero to fifteen `rows` shaped like single reply receipts.
The engine checks the root, route, previous position, strict timestamp
order and duplicate content under the team lock. It accepts at most
256 KiB for the whole page. A single `receive` never advances pagination.

The local protocol checks the pinned identity and content. It relies on the
bridge for provider authentication. A process with direct access as the
operator is trusted. Use [scoped MCP](team-mcp.md) for ordinary agent clients.

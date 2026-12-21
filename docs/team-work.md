# Answer several requests in one pass

`spool team work` runs once in the foreground. It answers new operator requests with the workers assigned to their recipients, returning a compact report. A selected worker can see the request, a limited fleet snapshot and relevant shared project memories. A verified reply goes to the local operator inbox. Worker suggestions cannot execute commands, change permissions or post to an external channel.

## Send two requests

Run these commands beside the operator-owned `pool.json`. Start with `spool team status` and substitute your own team IDs for `local-a` and `local-b`. Each recipient needs an enabled worker, a solo writer action and an approved readiness probe. Use `spool team init --share-all` only for a new team whose members may see shared context. An existing local-only team requires an explicit `spool team sharing all --revision N` with the reviewed revision.

```sh
printf '%s\n' '{"text":"Which tests would distinguish a quota stop from a lost reply?"}' |
  spool team send --from operator --to local-a --id review-stops
printf '%s\n' '{"text":"Suggest three ways to exercise a paused handoff offline."}' |
  spool team send --from operator --to local-b --id review-pause

spool team work --agent local-a,local-b --jobs 2 --limit 2 --live
spool team inbox --agent operator
```

The two `send` operations only write local messages. The `work` command may spend access. The inbox contains private reply text. Read individual replies with `spool team read --kind message --id REPLY_ID`. Acknowledge each one with `spool team ack --agent operator --id REPLY_ID`.

For code changes, [queue a mission with a verifier](team-promote.md).
A message with a queued mission cannot also launch a reply. A
`queue_receipt` hold means the queue received the job and the mailbox
link needs recovery. Run `spool team recover` to reconcile it locally.

## Control the scope

To review the exact selection first, pause after both `send` commands above. Copy `pool_sha256` and `revision` from the same `spool team status` response into the example’s `POOL_SHA` and `TEAM_REVISION` variables. Use this command to start the reviewed pass.

```sh
spool team --expect-pool "$POOL_SHA" work --agent local-a,local-b \
  --revision "$TEAM_REVISION" --message review-stops,review-pause \
  --jobs 2 --limit 2 --live
```

- `--revision` checks the initial mailbox snapshot. A change since review stops the entire command before recovery, claims, collectors or probes. Successful deliveries advance the revision without expanding the original selection.
- `--message` accepts comma-separated IDs or repeated flags. Select at most `--limit` distinct messages. Each one must still be a pending, top-level operator request to a selected worker. Any mismatch rejects the whole selection. A previous attempt stays subject to recovery and hold rules.
- `--agent` requires distinct worker-backed **team IDs**. The operator, leader, an observed roster entry or an imported external contact cannot serve as a worker. An invalid selection stops the pass before probing any provider.
- `--jobs` defaults to 2 and accepts 1 through 8. The scheduler fills available account slots as individual workers finish. The engine checks group and shared-window limits again under the ledger lock before each dispatch.
- `--limit` defaults to 8 and accepts 1 through 32. It bounds attempts on new messages, including unsuccessful live admissions. The pass also checks at most this many potentially completed turns for offline delivery. Outstanding reservations and previous attempts consume no new attempt from this allowance.
- `--live` is required. It requests a fresh readiness check. The usual [access and usage rules](usage.md) apply. `--all-in` enables approved subscriptions, credits and SSH workers. API billing still needs `--allow api`. A repeated `--rolling-return WINDOW` flag requires `--all-in` and a supported subscription meter. A worker cannot gain approval by being added to the mailbox.
- Use `spool team --expect-pool SHA work …` to pin the reviewed pool. Use the `pool_sha256` from `spool team status`. The local CLI trusts the operator’s OS account. A caller with full local CLI access can write as the operator. Bind other agents through the [actor-scoped MCP adapter](team-mcp.md).

The pass takes a snapshot of unacknowledged, top-level messages from `operator` to the selected workers. Acknowledged requests, replies, externally received messages and worker-authored messages cannot start work. The scheduler considers the oldest requests first, breaking ties by message ID. It can skip a busy account to use another available slot. Messages arriving during the pass wait for the next invocation. Disabling sharing stops further admissions. Already claimed work can still finish.

Each request goes only to its intended worker, even in all-in mode. For a particular request requiring a reviewed backup, use `spool team respond --id MESSAGE_ID --fallback WORKER --all-in --live` before starting that request.

## Read the report

The version 1 report omits message and reply bodies, memory contents, worker output, command paths and external destinations. An exit code of zero means the pass produced a report. Inspect the counts for unresolved work.

| Field | Meaning |
| --- | --- |
| `pool_sha256`, `revision` | Pool and team revision used for the initial selection |
| `eligible` | Selected operator requests at the start |
| `attempted` | New requests considered for live dispatch, including admissions declined before a call |
| `verified` | Newly verified replies committed to the mailbox |
| `restored` | Existing completed turns delivered locally without calling a worker |
| `held` | Requests requiring review or a later readiness check |
| `deferred` | Requests left in the selection when the attempt limit, account slots, sharing or mailbox capacity prevented further work |
| `units` | Local units reported by this pass’s new turns. Restored replies retain their historical units on the row. Use `spool usage` for authoritative charges and reservations. |
| `results`, `omitted` | Per-message receipts and omitted older hold details. The report includes up to 32 prior hold details, all new attempts and all restorations. |

Each row has the `message_id`, recipient `agent`, original timestamp `at`, deterministic engine run `id` and `status`. A successful row includes `reply_id`, `writer`, `units` and `handoffs`. `verified` means the [leader reply format](lead.md) and saved candidate passed independent validation. Evaluate the answer’s factual quality separately.

## Resume safely after an interruption

The individual and batch commands share one lock and one durable claim per pool and message ID. An unsuccessful preflight can be checked again only if there is no plan, reservation or change in the selected account charges. Once execution has started, a later pass cannot launch the same request again. The reply and the original request’s acknowledgment commit together.

- `delivery_pending` indicates a verified turn that could not commit its local reply. Use `spool team recover` to check completed turns without contacting a provider. A later work pass can also restore verified replies.
- `recovery_limit` means the pass reached its separate allowance for saved replies. Use `spool team recover` to examine them offline. `invalid_state` isolates a damaged local checkpoint so unrelated work can continue.
- `unsettled` or `uncertain` requires checking the original worker and ledger before settling. A missing checkpoint or an altered receipt stays on hold. Preserve the run, claim and account ledger.
- For a paused or interrupted local turn, review its original scope. Only `spool team respond --id MESSAGE_ID --resume --live` with the original access, resource and recovery flags can resume that frozen request. The batch command never invokes resume.
- `access_or_model`, `probe_required`, `no_solo_action` and `capacity` indicate a worker configuration or allowance issue. `admission_or_claim` can also indicate another owner or a declined live check. Inspect `spool status` and `spool team status` before retrying.

The command exits after this one pass. It creates no background service or schedule.

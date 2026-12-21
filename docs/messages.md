# Hand one reviewed message to a Mac Shortcut

Use [messages_bus.py](../adapters/messages_bus.py) to pass the body of one
queued operator message to a Shortcut you control. For example, a Shortcut
called `Spool iMessage - instinct` could address a single Instinct contact.
The adapter never looks up a contact, lists shortcuts, opens chat history,
reads account details or installs a background task. The desktop draft
feature remains a separate copy-only option.

## Prepare the destination

1. In Shortcuts on the sending Mac, inspect a trusted shortcut with the
   **unique, exact name** `Spool iMessage - instinct`. Replace `instinct`
   consistently if you use a different alias. The alias starts with a
   lowercase ASCII letter and can contain lowercase letters, digits, `_`
   and `-` up to 64 characters. Keep addresses and private names out of it.
2. [Restrict input to text](https://support.apple.com/guide/shortcuts-mac/limit-the-input-for-a-shortcut-apd8195f96d6/10.0/mac/27)
   and stop on missing input. Use Shortcut Input only as the message body.
   Set a single fixed recipient inside the Send Message action. Inspect
   the recipient, actions and [privacy settings](https://support.apple.com/guide/shortcuts-mac/adjust-privacy-settings-apd961a4fc65/mac)
   before each use. Keep any confirmation you need in the shortcut.
3. Check that the Mac and recipient support the intended delivery channel.
   Spool can pin the alias and body. It cannot verify the Shortcut's
   contents, the signed-in account, or which transport Messages chooses.
   A renamed, replaced or synced shortcut can change the destination.

## Queue locally

Run from the checkout with Python 3.9+. Use absolute paths to a trusted
executable named `spool` (`SPOOL_BIN`) and its `pool.json` (`POOL`).
Both must be regular files. Review [team sharing](team-mcp.md#choose-the-audience-first)
before enabling it. This bridge requires a shared team. Connecting one
route never enables sharing.

```sh
"$SPOOL_BIN" --pool "$POOL" team status
```

Copy the reviewed `pool_sha256` into `POOL_SHA`. For an existing iMessage
agent without a worker, skip the import. Otherwise save this one-member
packet to a private file at `MEMBERS`.

```json
{"version":1,"agents":[{"id":"reviewer","channel":"imessage","role":"agent","provider":"instinct"}]}
```

Preview the import. Review the member and record `preview_sha256` as `IMPORT_SHA`.

```sh
"$SPOOL_BIN" --pool "$POOL" team --expect-pool "$POOL_SHA" import "$MEMBERS"
```

The next commands add the approved member, pin its route and queue a local
sample. Skip actions already completed. Use a distinct agent for a different
route. Only queue content suitable for the recipient and the shared team.

```sh
"$SPOOL_BIN" --pool "$POOL" team --expect-pool "$POOL_SHA" import "$MEMBERS" --expect "$IMPORT_SHA"
printf '%s\n' '{"transport":"imessage","workspace":"local","target":"instinct"}' |
  "$SPOOL_BIN" --pool "$POOL" bus --expect-pool "$POOL_SHA" bind --agent reviewer
printf '%s\n' '{"text":"Suggest one regression test for a worker that pauses mid-task."}' |
  "$SPOOL_BIN" --pool "$POOL" team --expect-pool "$POOL_SHA" send --from operator --to reviewer --id issue
```

## Review and release once

Preview prints **private text** as escaped JSON. Use a private terminal.
Only a fresh, unacknowledged top-level operator message is eligible.

```sh
python3 -I -S adapters/messages_bus.py --spool "$SPOOL_BIN" --pool "$POOL" \
  --expect-pool "$POOL_SHA" --id issue --target instinct preview
```

Check the agent, exact body, alias and Shortcut name. Set `EXPECT` to the
reviewed `expect` digest. **The next command can send a real message.**
Run it once only for that approved destination and body. A send can be
irreversible. Use the status check below even if the command is interrupted.

```sh
python3 -I -S adapters/messages_bus.py --spool "$SPOOL_BIN" --pool "$POOL" \
  --expect-pool "$POOL_SHA" --id issue --target instinct \
  submit --expect "$EXPECT" --confirm instinct
```

Spool rechecks the preview and durably claims the message before passing
only the UTF-8 body to [Apple's command-line runner](https://support.apple.com/guide/shortcuts-mac/run-shortcuts-from-the-command-line-apd455c82f02/mac)
on stdin. It ignores Shortcut output. Even `shortcut: completed` leaves
the bus at **submitted**. The adapter cannot establish service acceptance,
recipient delivery, reading or acknowledgement.

## Check a held handoff

```sh
"$SPOOL_BIN" --pool "$POOL" bus --expect-pool "$POOL_SHA" status
```

A timeout after 60 seconds, cancellation, missing response or failed launch
may leave a claim. Compare the original request privately with
`bus --expect-pool "$POOL_SHA" pending --id issue`. If submitted, keep it
on hold. Never bypass the claim by creating a new ID for the same attempt.
If there is no claim, resolve the local problem and review a fresh preview.

Only a trusted operator with an independent, correlated service readback
can record delivery. Verify the actual account, recipient, time, body and
service-issued message ID first. The bus checks consistency and relies on
the operator for provenance. Supply a private JSON object on stdin with
the exact `transport`, `workspace`, `target`, `text` and genuine `external_id`.
Omit `thread`. The service ID must be a Spool key (1–64 ASCII letters,
digits, underscores or hyphens, starting alphanumeric). If that proof or a
compatible ID is unavailable, leave the record submitted. Never substitute
the local message ID, a timestamp or a Shortcut result.

Only after verifying the receipt, record it and check the resulting status.

```sh
"$SPOOL_BIN" --pool "$POOL" bus --expect-pool "$POOL_SHA" deliver \
  --id issue --expect "$EXPECT" < "$VERIFIED_RECEIPT"
"$SPOOL_BIN" --pool "$POOL" bus --expect-pool "$POOL_SHA" status
```

`delivered` records a matching service observation. A local acknowledgement
is separate. No inbox polling or reply import runs in this adapter.

## Verify offline

With the debug engine built, these tests use temporary pools and replace
the entire Shortcut invocation with a fake.

```sh
SPOOL_BIN=target/debug/spool python3 -I -S -B -m unittest discover -s adapters -p test_messages_bus.py
```

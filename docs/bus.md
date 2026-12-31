# Connect channels and shared computers

A [team](team.md) can reach a Slack channel or a contact in iMessage, and you can
record who works on which computer. The bus keeps what happened: what was sent, what
arrived and what came back. A message never starts work.

```sh
spool bus status
```

This shows the last events, the computers and the state of each message, without what it
says or the address of a channel.

| State | What is known |
| --- | --- |
| `awaiting_review` | It is written down here and not sent |
| `submitted` | One attempt was started, and there is no receipt yet |
| `delivered` | The service confirmed it. **Replies** counts the answers in its thread |
| `acknowledged` | The member marked it as done |

A receipt says that the service took the message, not that somebody read it.

## Write to a Slack channel

You need a team that shares notes, a member for the channel such as `room` in the
[example](team.md#bring-in-what-you-know), and a Slack app of your own whose token is in
`SPOOL_SLACK_TOKEN`. The app needs `chat:write` plus `channels:read` and `channels:history`,
or `groups:read` and `groups:history` for a private channel. Add the app to the channel,
which has to belong to your workspace alone. In the commands below, POOL_SHA256 is what
`spool pool` prints as **Pool sha256**. Take every other value in capitals from the
answer before. DIGEST is the **Expect** of the preview.

Say once where `room` is, with the two IDs from the channel's address in a browser, then
write a message and look at it:

```sh
printf '%s\n' '{"transport": "slack", "workspace": "T0000000000", "target": "C0000000000"}' |
  spool bus --expect-pool POOL_SHA256 bind --agent room
printf '%s\n' '{"text": "Which check covers a failed handoff?"}' |
  spool team send --from operator --to room --id qa-1
spool bus --expect-pool POOL_SHA256 preview --id qa-1
```

Check which account would send it. This sends nothing:

```sh
spool bus --expect-pool POOL_SHA256 slack --id qa-1 check --labels
```

**This sends it**, once, and only if text, channel and account are still what you
saw:

```sh
spool bus --expect-pool POOL_SHA256 slack --id qa-1 post --sender SENDER --expect DIGEST
```

A post has at most 4,000 characters and no sign that hides, such as a no-break space or what
joins two emoji. The check names the first one. The clock of this computer must be right to
within five seconds. If Slack says no, for example to too many requests, the message is
back in `awaiting_review`, and the same command sends it later.

### If it stays submitted

Spool does not know then whether Slack took it. **Do not send it again.** Look in the
channel. If the message is there, give Spool its timestamp. That is the number at the
end of the message's link, with a dot before the last six digits:

```sh
spool bus --expect-pool POOL_SHA256 slack --id qa-1 check --pending
spool bus --expect-pool POOL_SHA256 slack --id qa-1 reconcile \
  --sender SENDER --expect DIGEST --timestamp SLACK_TIMESTAMP
```

This only reads. It has to be the account that sent it.

A Slack command that stops says why under **State** and what you can do about it. With
`--json` it prints the state alone.

### Read the answers

```sh
spool bus --expect-pool POOL_SHA256 slack --id qa-1 replies
spool team inbox --agent operator
```

Each call reads up to 15 new answers in the thread. Repeat it while **More** says yes.
Spool remembers where it was. `--replay` reads the first page again. If somebody corrected
an answer since, it is back in your inbox with the new text. One that you had answered or
passed on stays as it was, and Spool says so. An answer that could be your own unconfirmed
post stops the reading with `reconcile_required`. Confirm that post first.

What people write there is not checked by anybody. It lands in the inbox of the team, which
the second command prints and `spool inbox` does not, and does nothing by itself. Spool
takes only the words of an answer. Where a file came with it, a line says so, and what
Slack shows of a link stays there.

### Pass one answer on, and answer it

An agent [connected over MCP](team.md#connect-an-agent) can work on an answer. This
shows what it would get. Repeat it with `--expect` and the **Expect** you see:

```sh
spool bus --expect-pool POOL_SHA256 relay --source INBOUND_ID --agent review
```

It gets a copy that is marked as text from outside. To write back into the thread, send
a message with `--reply-to INBOUND_ID` to `room`, then preview, check and post it like
the first one.

Once the channel is bound, the app has the rest with buttons, in **Resources → Network →
Deliveries**. Start the app with the token in its environment.

## Send through iMessage

A shortcut on your Mac can send a message that you have read to one fixed person. Make
one named `Spool iMessage - instinct` that takes text and sends it to that person. The
last word is a name of your choice. In the [source](https://github.com/ashlrai/spool),
with a member whose channel is `imessage` and a message `issue` for it:

```sh
printf '%s\n' '{"transport": "imessage", "workspace": "local", "target": "instinct"}' |
  spool bus --expect-pool POOL_SHA256 bind --agent reviewer
python3 -I -S adapters/messages_bus.py --spool /absolute/spool --pool /absolute/pool.json \
  --expect-pool POOL_SHA256 --id issue --target instinct preview
```

Both paths must be real files, not links. The preview prints the text and an `expect`,
which is EXPECT here. **This sends it:**

```sh
python3 -I -S adapters/messages_bus.py --spool /absolute/spool --pool /absolute/pool.json \
  --expect-pool POOL_SHA256 --id issue --target instinct submit --expect EXPECT --confirm instinct
```

It stays `submitted`, because a shortcut gives no receipt. Spool cannot see what your
shortcut does or to whom, so look at it before each use. Answers do not come back.

## Record who works where

This is for your own overview, and for the leader if you share notes. It gives nobody
access and adds no capacity:

```sh
spool bus device --agent claude,codex --host local
spool bus device --agent qa --hosted linux
spool bus share --owner qa --agent review
```

`--host` takes `local` or a computer in your pool, `--hosted` a computer that a
provider runs. With `--remove` in place of `--hosted` Spool forgets that one, and with
`--host local --remove` that they work there. `share` replaces the list of members that use
a hosted computer, and `--clear` empties it. A hosted computer can report how busy it is and which version of Spool it has. Run
`adapters/compute.py` there and pass on what it prints within 45 seconds:

```sh
spool bus device --agent qa --measurement < sample.json
```

The version then stands on the page **Updates**. Such a computer
[updates itself](releases.md#give-it-to-an-agent-in-the-cloud).

## Follow events from a program

```sh
spool bus --expect-pool POOL_SHA256 events --after 0 --limit 100 --wait 20
```

Work through a page, save `next`, and use it as the next `--after`. The bus keeps 4,096
events. If yours is gone, look at `spool bus status` and go on from `head`.

## Write your own bridge

Other services (`dot`, `duet`, `grok-bot`, `mcp`) need a program that you trust. It
does what the Slack adapter does:

1. `spool bus preview` gives text and address. An answer also has a `thread`, the ID that
   the first message got from the service. Before the one attempt, it calls
   `spool bus claim`. If that is refused, it must not send.
2. When the service has confirmed it, it gives the confirmation to `spool bus deliver`.
   `spool bus pending` shows an attempt that is still open. Only when the service refused
   it for certain, `spool bus unclaim` lets it be sent again.
3. `spool bus thread` names the thread, and `spool bus receive` adds an answer from it.

Spool checks that everything fits together. That it is true is up to the bridge.

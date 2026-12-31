# Try a public Spool help command offline

Run these from the repository root with Python 3.9 or newer. The demo prints
three synthetic replies. It accepts no input and starts no service.

```sh
python3 -B examples/discord-support/support.py
python3 -B -m unittest discover -s examples/discord-support -v
```

- `/start` points to the local demo that needs no account.
- `/docs` lists the first-run guide, checks and a way to contribute a case.
- `/ask` takes one short question. Try “What is a job?”, “Can I try Spool
  offline?” or “How do I report a bug?” The last gives a blank issue form.
  The person writes, reviews and submits their own report. Keep secrets and
  vulnerabilities out of the channel and public issues.

The answers use reviewed excerpts and links pinned to
[one revision](https://github.com/ashlrai/spool/tree/f4d5eede5f497572da14dd2ab45290aced53dcd3).
Only a full question match selects a guide. Unknowns get a limit and a route
to a person. The example makes no live version claims. It has no model, keys,
storage, network client or access to the [paired private chat](https://github.com/ashlrai/spool/blob/f4d5eede5f497572da14dd2ab45290aced53dcd3/docs/chat.md).

## Where a future host would fit

`COMMANDS` describes the three guild commands. `reply(event, application_id=…,
guild_id=…, channel_id=…)` returns a Discord response object or `None` to
ignore the request. The demo shows the exact input. The three configured
IDs come from the operator, never from the request. Pass only the fields
shown, after verification. Drop members, interaction tokens and other data.
Keep the actual installation owner, context, guild and channel fields. A
different channel, a thread, a DM or a missing field fails closed.

A live pilot requires owner and server approval, a separate server-only
application with [the commands scope](https://docs.discord.com/developers/interactions/application-commands),
and a public HTTPS endpoint. Restrict the app in Server Settings to the one
approved help channel. Use no bot scope, Gateway, intents or message listener.

The host must [verify every signed request](https://docs.discord.com/developers/interactions/overview)
against the original bytes, handle a verified ping itself and return an
[inline response](https://docs.discord.com/developers/interactions/receiving-and-responding)
within three seconds. The replies are ephemeral, with mentions and link
previews off. Never log request bodies or send follow-ups. No host or
registration code ships here. Keep this separate from all factory services.

A future, separately approved ranker could implement
`choose(topic_ids, public_excerpts) -> topic_id | None`. Give it only approved
public candidates. Render a known ID with the same fixed text. On timeout,
invalid output or abstention, keep the deterministic result. Never forward
questions, identifiers, secrets or other Discord data to a model.

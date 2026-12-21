# Grok Bot roster

Spool can read the visible agent list in the macOS Grok Bot app. Start with
a local project memory, then sync while the sidebar is expanded.

```sh
spool team init
spool team sync --grok-bot
spool team status
spool topology --focus channel:grok-bot
```

Choose `spool team init --share-all` at initialization if you intend to share
project memory with the entire team. Visibility in the sidebar alone grants
no worker access, session control, dispatch permission or spending authority.

## What the reader sees

The helper checks the running app at `/Applications/Grok Bot.app` and uses
existing macOS Accessibility access. It requires Apple developer tools for
Swift. It does not launch the app, scroll, select a Bot, request permissions,
send messages, inspect chat history or open a local profile. Keep the roster
window visible during the read.

The supported Grok Bot 1.14.0 layout has an agent list and a pinned grid
inside a sidebar landmark. The reader only accepts marked agent buttons.
For each ordinary row it checks the frame of the upper name label without
retrieving the lower preview text. For pinned tiles it can also use the
name prefix of the accessible label. It excludes the main conversation
landmark, clipped rows and ambiguous labels. It requires two agreeing reads.

A [primary Bot](https://docs.grok.com/grok-bot/bots) can coordinate the
others. A [Team Bot](https://docs.grok.com/grok-bot/team-bots) can be shared.
Neither designation establishes reporting relationships. The current
sidebar exposes no explicit membership or reporting edges, so `links` stays
empty and `hierarchy` is `unknown`. The reader makes no claims from pin order,
activity, proximity, names or labels. The published Bot management guides
do not establish a roster export schema. This adapter accepts no chat files,
organization logs or arbitrary JSON import.

## Inspect a packet locally

```sh
python3 -I -S adapters/grokbot.py
```

Keep [the Swift helper](../adapters/grokbot.swift) beside the Python entry
point. With Swift already installed, both produce the same version 1 JSON
shape. Use the wrapper for its developer-tool preflight and validation.

| Field | Meaning |
| --- | --- |
| `observed_at`, `source` | Host Unix time in seconds and `accessibility`. |
| `members` | Up to 256 entries with `kind` set to `agent` and an opaque `gb-` identifier. |
| `state` | `ok` covers the recognized visible controls. `partial` means some entries were excluded. Neither certifies the entire account roster. |
| `truncated` | The viewport clipped rows or the collection hit the item limit. |
| `links`, `hierarchy` | Only explicit relationships are eligible. Unknown relationships stay unconfirmed. |

`not_visible`, `not_running`, `permission_unavailable`, `unsupported` and
`failed` supply no members. Treat these states as missing evidence. A
temporarily hidden app should never imply that the team was disbanded.

Identifiers use a domain-separated SHA-256 digest of the normalized visible
name, shortened to 128 bits. Renaming an agent can change its identifier.
Duplicate labels are omitted. The same name across accounts can yield the
same identifier, so keep observations scoped to the selected team. IDs
are pseudonyms. A person who knows a likely name could test it. Keep
packets private unless you intentionally share them.

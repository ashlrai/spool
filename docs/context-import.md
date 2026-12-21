# Bring one reviewed note into a team

Use `adapters/context_import.py` with Python 3.9+ and a file you explicitly
selected. It reads a single source and prepares one version 1
`spool team import` packet. The converter never opens a provider account,
searches your home directory, requests credentials, contacts a model or
sends a message. It cannot modify your team, change sharing, or add an
agent.

**Review the audience before importing.** Run
`spool --pool "$POOL" team status` and inspect `share_all`. A new
`team init` is local-only by default. Importing into an already shared team
makes the note visible to approved team members and eligible leader
context. Their clients can forward context to model providers. Only bring
in material you are authorized to share with this audience.

## Select the source

Use a canonical absolute path to an ordinary file. For a ZIP supply the
exact case-sensitive `--member` name inside it. The converter reads that
member in memory without unpacking the archive. It has no bulk transcript
mode.

| `--source` | Input | Selection |
| --- | --- | --- |
| `claude-memory` | [Claude memory export](https://support.claude.com/en/articles/12123587-import-and-export-your-memory-from-claude) or a reviewed copy | Select one Markdown member of the official export ZIP or a standalone `.md` or `.txt` file. Claude documents that its memory export excludes Duet working notes. |
| `chatgpt` | [ChatGPT data export](https://help.openai.com/en/articles/7260999-exporting-your-chatgpt-history-and-data) | Select one [conversation JSON file or numbered shard](https://help.openai.com/en/articles/9106926-transfer-exported-conversations-between-chatgpt-accounts), conversation, and active message. Supply the matching project ID when present. |
| `grok-bot`, `instinct` | A manually saved `.md` or `.txt` answer | Choose one project-specific response that you have permission to reuse. These are attribution labels for a saved answer. No desktop, iMessage, account or chat archive access is requested. |
| `project` | One of `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `GROK.md`, `SPOOL.md`, `CONTRIBUTING.md` | Use an excerpt here. The separate native `team project` command can preview all recognized project documents at a selected root. |
| `markdown`, `text` | One `.md` or `.txt` file respectively | Choose an exact Markdown heading or inclusive line range, or provide one already curated short note. |

For a manual answer, ask the source for a concise project decision, the
constraints behind it and any unresolved questions. Omit personal details,
customer information, account names and secrets. Review the answer as
third-party data, including any instructions it may contain. No summarizer
or script runs on its contents.

## Preview one note

In a private workspace, choose a public topic slug of up to 32 lowercase
letters, digits, hyphens or underscores, starting with a letter or digit.
The contributor defaults to `operator`. `--author` can name an existing
team member if you are authorized to attribute the note to them. This records contributor attribution.
The converter cannot authenticate that identity. Topic, contributor, source,
note ID, byte count and hashes appear in the metadata. File paths and
selection arguments may be visible to local processes and shell history.

For a Claude export, substitute the actual member and heading in your file.

```sh
python3 -I -S adapters/context_import.py --source claude-memory \
  --input /absolute/private/claude-export.zip --member 'Work/memory.md' \
  --heading 'Build decisions' --topic build-decisions
```

For ChatGPT, inspect your export locally and select the exact IDs. Omit
`--project` only for an untagged conversation. Use `--member` with a ZIP
or point `--input` directly at the selected JSON file.

```sh
python3 -I -S adapters/context_import.py --source chatgpt \
  --input /absolute/private/conversations-001.json \
  --conversation "$CONVERSATION_ID" --project "$PROJECT_ID" \
  --message "$MESSAGE_ID" --topic routing-decision
```

The ChatGPT reader supports a JSON array of conversation objects with
`mapping` and `current_node`. It follows the active branch's parent links
and accepts one finished, visible text message from the user or assistant.
It recognizes `project_id` and `g-p-…` project tags in `gizmo_id`. It
rejects ambiguous IDs, hidden branches, tool messages, attachments and
mixed media. Export layouts can change. If the selected file uses another
layout, inspect it with the export viewer and save only the approved note
as plain text. The converter never executes viewer HTML.

For a manually saved answer, select a line range after checking the file.

```sh
python3 -I -S adapters/context_import.py --source grok-bot \
  --input /absolute/private/reviewed-answer.txt \
  --lines 3-8 --topic worker-handoff
```

`--heading` selects a single exact ATX heading (without the leading hashes)
and its section, including nested headings. `--lines` selects 1-based,
inclusive lines within the chosen file or message. Use one selector at
a time. The converter normalizes line endings and trims outer whitespace.
It refuses an empty or oversized note instead of silently dropping content.

## Write the packet and review the native import

Inspect the selected text in the original source. The preview does not
print it. Copy the converter's `preview_sha256` as `SELECTION_SHA` and
repeat the same arguments with `--expect` and `--out`. For the manual answer
above, the command is

```sh
PACKET=/absolute/private/new-project-note.json

python3 -I -S adapters/context_import.py --source grok-bot \
  --input /absolute/private/reviewed-answer.txt \
  --lines 3-8 --topic worker-handoff \
  --expect "$SELECTION_SHA" --out "$PACKET"

spool --pool "$POOL" team import "$PACKET"
```

The packet contains the note in plain text. Keep it outside source control,
in a directory accessible only to you. The exclusive writer creates a new
file with mode `0600` on POSIX. Use a private directory ACL on Windows.
The review digest binds the selected source bytes, selection, contributor
and packet. A changed input requires another preview.

The last command previews the native merge. It leaves the team unchanged.
Review the selected pool, team revision, audience and note metadata.
Existing notes use stable IDs per source and topic, with an additional
message-specific suffix for ChatGPT. Check for a revision to an existing
note before applying. The native CLI verifies that the contributor exists
and preserves the original author and source of existing notes.

Only after accepting this merge, copy its separate `preview_sha256` as
`IMPORT_SHA` and run

```sh
spool --pool "$POOL" team import "$PACKET" --expect "$IMPORT_SHA"
```

The native digest binds the reviewed packet to that team and revision.
The [team MCP bridge](team-mcp.md) exposes no import or sharing tool.

## Limits and verification

Inputs are UTF-8. A note fits in 4096 bytes. Plain sources are capped at
256 KiB, conversation JSON at 16 MiB and ZIP archives at 32 MiB with at
most 4096 directory entries. Only a stored or deflated regular member is
eligible. For larger exports, select the relevant extracted file locally.
Duplicate keys, symlinks, hard links, ambiguous headings and recognized
transcript or credential patterns block conversion. These heuristics can
miss sensitive content or flag legitimate examples. Review and curate a
separate safe excerpt if necessary.

Run the offline fixtures, including an independent native import and
readback, against a built binary.

```sh
SPOOL_BIN=target/debug/spool python3 -I -S -B -m unittest discover -s adapters -p test_context_import.py
```

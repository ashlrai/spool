# How Spool discovers models

Start with the tool that will actually run the work. A public catalog can
announce a release before the tool offers it. A picker entry alone cannot
confirm quota, pricing or a successful call. Check the [usage windows](usage.md)
and [worker settings](providers.md) for that same account.

## Inspect one inventory

Run only the commands for tools you trust. These examples use the Spool
checkout. Use `python` on Windows. The Python reader needs only the
standard library. For Claude, use the [installed SDK reader](providers.md#claude-code-with-a-weekly-plan)
in a kit set up for Claude Code, or install the same locked dependencies
in `adapters/claude-usage` first.

```sh
python3 -I -S adapters/models.py codex
python3 -I -S adapters/models.py agy
python3 -I -S adapters/models.py local --port 8000
python3 -I -S adapters/models.py ollama
node adapters/claude-usage/read.mjs --models
```

The readers submit no model prompts. Installed CLIs can contact their own
services through an existing sign-in. The adapters never request keys or
parse account files. Use a local server you trust. The loopback address
only describes the first hop.

Before invoking Codex or Antigravity, the adapter checks that `--help`
advertises the subcommand. It works in a temporary directory and passes
only `HOME` and `PATH` to the CLI, plus `USERPROFILE` and `SYSTEMROOT` on
Windows. Use native Windows executables, including `claude.exe` for the SDK.

A successful inventory contains one JSON object. Each ID can appear once.
A channel names a specific choice a routing policy can follow. An empty
list keeps the ID available for explicit selection.

```json
{"version":1,"observed_at":1700000000,"models":[{"id":"gemini-4-neon-low","channels":["neon-low"]}]}
```

* **Codex** uses [`model/list`](https://learn.chatgpt.com/docs/app-server)
  for the OpenAI provider over stdio. It follows page cursors, excludes
  hidden entries and assigns `default` only to a unique recommended model.
  It starts no thread or turn. A partial listing fails the read.
* **Claude Code** uses [`supportedModels()`](https://code.claude.com/docs/en/agent-sdk/typescript)
  with the SDK input stream closed to prompts. Only `value` and
  `resolvedModel` inform the result. The reader merges aliases that resolve
  to the same concrete Claude ID, collapsing the optional `[1m]` suffix.
  Channels can include `opus`, `sonnet`, `haiku`, `fable` and `default`.
  An unresolved alias confers no channel. Track Fable's own limits separately.
* **Antigravity** runs [`agy models`](https://antigravity.google/docs/cli/headless/).
  Its [model and effort defaults](https://antigravity.google/docs/models/)
  vary with account and preferences. A channel such as `neon-low` follows
  the highest explicitly numbered generation of that exact family and
  effort in the picker. The displayed label must agree. Neon and Hydrogen
  support `low`, `medium`, `high` and `xhigh`. Carbon supports the first
  three. Unversioned and preview entries receive no channel. The worker
  excludes Orchestrator.
* **Local servers** use one unauthenticated GET to `127.0.0.1` at the
  specified port. OpenAI-compatible servers use [`/v1/models`](https://developers.openai.com/api/reference/resources/models/methods/list).
  [Ollama](https://docs.ollama.com/api/tags) uses `/api/tags` on port 11434
  by default. Known cloud entries and absolute filesystem paths are skipped.
  Local IDs retain their advertised tags and have no automatic channel.

Each inventory accepts up to 256 model IDs of at most 128 ASCII bytes.
Channels use lowercase letters and hyphens, up to 32 bytes. The CLI help
check and listing share a 15-second deadline plus process cleanup. The
SDK query has a 15-second deadline. Loopback reads allow five seconds.
A failed read exits nonzero with no JSON. Keep the last verified choice
until a fresh check succeeds.

## Check Grok and Devin manually

Recent clients document [`grok models`](https://docs.grok.com/build/cli/reference)
and [`devin models list --format json`](https://docs.devin.ai/cli/reference/commands).
Check `--help` for the subcommand before trying it. Grok can show a
default list when signed out or use a separate API balance. Devin's
short names can resolve to [different model versions](https://docs.devin.ai/cli/models).
Spool has no verified subscription inventory format for either tool.
It keeps both out of automatic model discovery. The Grok release
catalog below still works independently.

## Watch public releases separately

```sh
python3 -I -S adapters/models.py releases
```

This optional command checks five fixed public HTTPS pages in parallel.
It sends no account, project or inventory data. It follows no redirects
and reads at most 2 MiB per page. The five checks share a 15-second
deadline and a 256-ID output limit. Each source returns only `ids`, its
fixed `url` and `ok`, under `providers` with a top-level `version` and
`observed_at` in Unix seconds.

| Key | Public evidence |
| --- | --- |
| `codex` | Featured model links in the [OpenAI catalog](https://developers.openai.com/api/docs/models.md) |
| `claude` | Current Claude API IDs in [Anthropic's model overview](https://platform.claude.com/docs/en/models/overview.md) |
| `agy` | Model codes in [Google AI Studio](https://aistudio.google.com/docs/models.md). An API ID can differ from a CLI slug. |
| `grok` | Text model IDs from [Grok pricing](https://docs.grok.com/developers/models.md) |
| `glm` | Model choices in the [Z.ai chat completion reference](https://docs.z.ai/api-reference/llm/chat-completion.md) |

Check `ok` **for each provider**. A timeout, rate limit, changed format
or failed request yields `ok: false` and `ids: []` for that source. Other
responses remain available. No page text reaches a worker. Treat new IDs
as candidates to investigate. This feed grants no account access and
cannot establish availability on a subscription.

# Discover local integrations

Run `spool integrations` to read the coordinator's cached inventory and
configured routes. Use `--host NAME` for an enabled SSH peer or `--fleet` for
the coordinator and all enabled peers. Add `--refresh` to collect new metadata
on the selected machines. Review their CLI installations and MCP configuration
first. A refresh can start configured server processes, connect to remote
services and refresh provider caches.

```sh
spool integrations --refresh
spool integrations --fleet
```

Each machine's `connectors` snapshot has its own `observed_at` timestamp. A
machine with `scan_failed` may still show an earlier cached snapshot. Check
individual source states even when the overall scan succeeded.

The standalone adapter uses Python's standard library and skips CLI startup
unless you request a refresh. From a checkout, run

```sh
python3 -I -S adapters/integrations.py
python3 -I -S adapters/integrations.py --refresh
```

## Read the result

Each adapter response contains a version, Unix timestamp, refresh flag and six
sources. `ok` includes successful empty inventories. `offline` means a CLI was
detected and left idle. `missing` means its executable was absent. `unsupported`
means a command or method was unavailable. `failed` means Spool could not
verify a complete response. Retry after checking the CLI locally.

| Source | What Spool checks |
| --- | --- |
| `python_sdks` | Distribution directories in the selected Python's standard and user package locations |
| `node_sdks` | Known global package paths relative to the Node executable and its resolved prefix |
| `codex_apps` | [Installed app snapshot](https://learn.chatgpt.com/docs/app-server) with effective enabled and callable states |
| `codex_mcp` | [MCP server status](https://learn.chatgpt.com/docs/app-server) with tool metadata and authentication status, omitting resources |
| `codex_plugins` | [Installed plugin summaries](https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md) including each effective enabled flag |
| `claude_plugins` | Installed entries from [`claude plugin list`](https://code.claude.com/docs/en/plugins/create-marketplace) with `--json` when available |

Treat each field independently. An app can be enabled while policy prevents
all its tools from being callable. A reported MCP connection can fail while
a cached tool count remains available. A count of zero means the provider
returned an empty catalog. A failed listing has a null count.
[Codex's MCP status schema](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/schema/json/v2/ListMcpServerStatusResponse.json)
distinguishes an explicit missing login from an authentication mechanism.
Spool maps `notLoggedIn` to `signed_out`. OAuth or bearer-token presence alone
leaves `auth` unknown. These sources provide no explicit `signed_in` guarantee.

SDK matches cover OpenAI and Agents, Anthropic and the Claude Agent SDK,
Gemini, MCP, Ollama, xAI for Python, and Codex and Vercel AI for Node.
Spool checks package markers without importing packages or running npm.
Project dependencies, other interpreters, custom prefixes and project-scoped
plugins may be absent. A package marker establishes neither working credentials
nor permission to use a provider. Inventory alone never dispatches a task.

## Privacy and limits

- Only fixed public labels and typed fields appear in the report. Unknown
  names contribute to `other` as a count. Conflicting fields for one label
  become unknown. A label does not establish the publisher's identity.
- Spool starts CLIs in an empty temporary directory with a minimal environment.
  It skips caller-provided provider keys and custom config overrides. CLIs can
  use their ordinary home-directory settings and existing native sign-ins.
  The adapter never reads credential stores, chat history or project files.
- The app-server client requests `app/installed`, `plugin/installed` and `mcpServerStatus/list`
  without a thread. It starts no model turns and invokes no MCP tools. It
  discards descriptions, tool schemas, paths, URLs and provider diagnostics.
  Windows probes require native executables.
- Each source emits up to 128 known labels. MCP discovery uses at most 16
  pages of 16 servers. Repeated cursors, oversized output and malformed replies
  fail that source. A completed app snapshot survives a subsequent MCP failure.
  The adapter budgets 18 seconds offline and 72 seconds for a refresh, plus
  cleanup.

Run the synthetic tests without a provider account using
`python3 -m unittest discover -s adapters -p test_integrations.py`.

# Connect a model or coding CLI

Each machine runs [one Python file](../adapters/worker.py) with Python 3.9+
on macOS or Linux. The worker receives a Spool request on stdin and returns a
brief and proposed edits on stdout. Spool checks the edits separately. The
provider receives the goal, selected files, writable names, previous briefs and
feedback. Choose files that the provider is allowed to see.

## Try a local model

With a trusted OpenAI-compatible server already listening on loopback, replace
`MODEL_ID` with a model it serves. This sends a small reader task to that server.

```sh
python3 -I adapters/worker.py local --port 8000 --model MODEL_ID <<'JSON'
{"version":1,"role":"reader","goal":"Find the bug in double","files":{"x.py":"def double(x): return x + 2\n"},"writable":[],"briefs":[],"feedback":""}
JSON
```

A valid response looks like `{"brief":"Use x * 2 for double.","edits":{}}`.
If the server supplies token usage, the worker adds `tokens`. For an
[Ollama](https://docs.ollama.com/api/chat) server, substitute
`ollama --model MODEL_ID` to use port 11434. Both commands connect directly
to `127.0.0.1`. They send no authorization header and follow no redirects.
Check the server's own routing before sending private files. A loopback server
can forward work elsewhere. Use a local model with cloud features disabled.

### Constrain an Ollama review

On a small local model, try the reader example with
`ollama --model qwen3:4b --response-schema --no-think`.
The flags are independent and specific to Ollama.

* `--response-schema` sends a [JSON schema](https://docs.ollama.com/capabilities/structured-outputs)
  in the chat request. A reader returns a brief with empty edits. Writer
  schemas list the mission's writable paths, including the file choices for
  `--replace`. Spool still validates the reply and runs the verifier.
* `--no-think` requests [`think: false`](https://docs.ollama.com/capabilities/thinking).
  The effect depends on the model. Only final answer text is parsed.

For an SSH peer, install the matching worker on that Mac and append the
flags to its resource command on the coordinator. The default leaves
thinking to the model and requests JSON mode. A failed request never
initiates an automatic retry with weaker output settings.

## Choose the command on each host

In a pool, start each command array with `"python3", "-I", "/absolute/path/to/worker.py"`.
Append the arguments below as individual strings. Replace the uppercase
placeholders. Worker commands run outside your project, so use absolute
paths on the machine that runs the worker.

| Provider | Arguments after the script | Environment names on that host |
| --- | --- | --- |
| OpenAI-compatible loopback | `local --model MODEL_ID --port 8000` | None |
| Ollama | `ollama --model MODEL_ID` | None |
| [Google Antigravity CLI](#google-antigravity-cli) | `agy --allow-remote --model gemini-4-neon-low` | `HOME` |
| [Codex CLI](https://developers.openai.com/codex/cli/reference) | `codex --allow-remote` | `HOME` |
| [Claude Code](https://code.claude.com/docs/en/cli-reference) | `claude --allow-remote` | `HOME` |
| [Grok Build](https://docs.grok.com/build/cli/reference) | `grok --allow-remote` | `HOME` |
| [Devin CLI](https://docs.devin.ai/cli/reference/permissions) | `devin --allow-remote --devin-workspace /absolute/trusted-empty-dir` | `HOME` |
| [GLM Coding Plan through Claude Code](https://docs.z.ai/devpack/tool/claude) | `glm --allow-remote --model MODEL_ID` | `HOME`, `ZAI_CODING_PLAN_KEY` |
| [OpenAI Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create) | `openai --allow-remote --model MODEL_ID` | `OPENAI_API_KEY` |
| [Anthropic Messages](https://platform.claude.com/docs/en/api/messages/create) | `anthropic --allow-remote --model MODEL_ID` | `ANTHROPIC_API_KEY` |
| [xAI Chat Completions](https://docs.grok.com/developers/rest-api-reference/inference/chat-completions) | `xai --allow-remote --model MODEL_ID` | `XAI_API_KEY` |

For a local worker, list just the necessary names in the resource's `env`.
Spool provides `PATH`. For an SSH worker, leave `env` empty. Install the
adapter and sign in or provision the environment on the target Mac. Check that
its non-interactive `PATH` includes the selected CLI. Keep keys out of pool
files, shell arguments and requests. Give workers using the same account a
common pool group so their reservations count against the same limit.

**Every command with `--allow-remote` may send source off-host and incur
charges.** For a subscription, credit or API group the controller also needs
the matching `--allow` grant. SSH needs its own grant.
[All-in mode](all-in.md) grants subscription, credit and SSH access together. Choose the group and
command together. The runtime trusts the operator's billing and routing
configuration and cannot inspect what an arbitrary command does.

## Check one worker without sending a task

Append `--probe` to the same worker arguments you plan to use, including
`--allow-remote` for off-host routes. A probe reads no stdin, runs no CLI
and makes no inference request. Run it in the worker's intended environment.

```sh
python3 -I adapters/worker.py local --port 8000 --model MODEL_ID --probe
python3 -I adapters/worker.py codex --allow-remote --probe
```

Replace `MODEL_ID` first. A completed check exits zero and prints one
observation, even when a prerequisite is missing. For example, an installed
Codex CLI can return this result.

```json
{"version":1,"state":"available","evidence":"cli_present","billing_class":"subscription"}
```

| Worker | What `available` establishes |
| --- | --- |
| `local`, `ollama` | The configured model appeared in one unauthenticated GET to `127.0.0.1` on the configured port. The paths are `/v1/models` and `/api/tags`, respectively. Only Ollama treats an omitted tag as `:latest`. |
| Coding CLI or GLM | The expected executable is on the worker's path and required environment variables are present. GLM uses Claude Code. Devin additionally requires an empty absolute workspace. |
| Organization API | The corresponding API key variable is set. The probe sends no request to the provider. |

A refused connection, timeout, missing model on a complete list, absent
executable or setting, invalid workspace, or starter placeholder yields
`unavailable`. An unsupported, redirected, malformed or inconclusive
inventory yields `unknown`. This includes an unlisted MLX `default_model`
alias. The inventory deadline is at most two seconds and the body limit is
2 MiB. Only the state, evidence code, version and route class leave the
worker. Keys, paths and model lists stay on that host.

`billing_class` describes the configured adapter. It maps loopback routes
to `local`, CLIs to `subscription` and provider APIs to `api`, including
APIs you intend to fund with credits. A successful check leaves sign-in,
model compatibility, provider permissions, workspace trust, actual charges
and available credit unverified. Invalid command arguments exit nonzero.

## Claude Code with a weekly plan

Use a signed-in Claude Code installation and Node.js 22 or newer. This
optional collector uses Anthropic's [Agent SDK](https://code.claude.com/docs/en/agent-sdk/typescript#sdkusagereport)
to run the built-in [`/usage` command](https://code.claude.com/docs/en/commands).
Start with a new pool. The SDK is installed only in its reader directory.
These commands collect usage and preview a job.

```sh
spool init claude-pool --all-in --track claude-cli,fable --connect claude,fable
cd claude-pool
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool usage --table --refresh
spool plan mission.json --live --all-in
```

Omit `fable` in both lists if your plan has no separate Fable row.
Use `claude-cli-dual` instead of `claude-cli` when the report also
includes an unscoped session limit. The weekly worker pins the
[Sonnet alias](https://code.claude.com/docs/en/model-config). The Fable
worker uses the Fable alias and shares the same account slot. Each Fable
call consumes both the general and the Fable allowances. A Sonnet call
uses the general allowance. If both are enabled, set `allow_resources`
on each mission to control which models can see it.

The reader asks the SDK for the command list before sending input. It
requires exactly one built-in `usage` command. It accepts a single
session with no tools or MCP servers, structured limits, a local
`usage` result, zero model turns and zero API cost. CLI text is discarded.
Missing required rows, unexpected limit types, enabled extra usage and
unsupported CLI versions block the reader. Use a trusted installation.
The report format is experimental. Model and surface labels can change.
Spool uses the decimal representation of the SDK's reported number and
rounds remaining capacity down to whole basis points. For example,
99.9901% used leaves less than one basis point and permits zero units.
Invalid clock times such as `24:00` cannot extend a reset window.

On macOS, the subscription worker derives `USER` from the executing OS
account for CLI sign-in. It passes no ambient API keys or auth tokens.
A worker probe checks prerequisites only. Use `claude auth status` in
the same OS account to check sign-in. A working meter does not prove
that any particular model can return a valid edit.

## Google Antigravity CLI

Use a dedicated, trusted CLI profile signed into your subscription. Check
the [Google credit settings](https://antigravity.google/docs/cli/credits/)
and review [installed hooks](https://antigravity.google/docs/hooks/?tab=cli).
Run `agy models` to check the model slug and `agy usage --json` to verify
the **Gemini Models** bucket. The starter pins `gemini-4-neon-low`. If needed,
edit its command in the generated pool to select a Gemini model charged to
that same bucket. Spool cannot infer the funding account from a model name.

```sh
spool init google-pool --all-in --track agy --connect agy
cd google-pool
spool usage --refresh --table
spool plan mission.json --all-in --live
```

These commands collect usage and preview placement without a model task.
Both the weekly and five-hour windows must have fresh capacity. Omit
`--connect agy` to collect readings with the worker disabled.

### Inspect all Google model groups

From the checkout, run `python3 -I adapters/usage.py agy --inventory --fetch`
for one [quota query](https://antigravity.google/docs/cli/commands/usage/).
Omit `--fetch` to pipe in fresh `agy usage --json` output. The report lists
each group by name with `5h` and `weekly` readings. A `reported` reading has
`remaining_bps` rounded down (100 basis points equal 1%) and a `reset_at`
in Unix seconds. Only an explicit zero is `exhausted`. A missing reset
can produce `reset_unknown`. Disabled limits show `disabled`, and missing
or unusable readings show `unknown`. This display cannot feed `spool observe`
or enable additional models.

### Google worker safeguards

The worker uses [one JSON stream](https://antigravity.google/docs/cli/headless/)
and [per-session settings](https://antigravity.google/schemas/v1/settings.json).
It requests strict permissions, disables credit fallback for the session
and denies command, file, URL and MCP actions. It waits for the CLI to
confirm the model, working directory and strict mode before sending any
source. The response must be a successful single turn in the same
conversation with no tool or subagent steps. CLI hooks, account settings
and billing remain under the operator's control. Run only on a trusted host.

An error or a string resembling a quota refusal cannot certify that no
work ran. Spool keeps ambiguous calls reserved. A depleted usage reading
excludes that account during placement, letting another eligible worker
handle new jobs.

## Select the right account

* Sign in on each host with the vendor's own CLI. For subscription routes the
  adapter passes a small environment and drops ambient API keys. Codex uses
  [ChatGPT login and disabled shell tools](https://developers.openai.com/codex/config-reference).
  Claude Code disables built-in tools and denies MCP. Grok requests an empty
  tool list, adds [deny rules](https://docs.grok.com/build/features/permissions),
  and disables web search and subagents. Devin uses its local CLI with a
  [deny configuration](https://docs.devin.ai/cli/reference/configuration/config-file)
  in an **empty directory you have already trusted**. It never starts Devin
  Cloud. The model behind a local CLI can still be remote.
* For GLM Lite, use a dedicated Coding Plan key in `ZAI_CODING_PLAN_KEY`
  and a model your plan supports. [Z.ai limits the subscription to supported
  tools and scenarios](https://docs.z.ai/devpack/faq). The adapter configures
  Claude Code for Z.ai per invocation, without changing your usual settings.
  Check your entitlement for unattended use. There is no fallback to a
  standard Z.ai API key.
* For organization credits, use a key scoped to the intended account. When
  required, pass [OpenAI organization and project IDs](https://developers.openai.com/api/reference/overview/)
  in `OPENAI_ORGANIZATION_ID` and `OPENAI_PROJECT_ID`, or the
  [Anthropic workspace ID](https://platform.claude.com/docs/en/api/overview)
  in `ANTHROPIC_WORKSPACE_ID`. API requests go to fixed HTTPS origins, including [api.grok.com for xAI](https://docs.grok.com/developers/quickstart).
  Select a model that supports the indicated endpoint and its token limit.

A CLI sign-in or credit group cannot guarantee zero spend. Providers may
enable paid overage, retries, extra usage or billing after credits expire.
Set provider-side limits first and verify the funding source. Spool units
measure dispatch allowances. They do not track dollars or live balances.

## Connect a GLM Coding Plan

Set `ZAI_CODING_PLAN_KEY` in your private environment. Set `PLAN_MODEL` to
the exact GLM model covered by the account. This example tracks both
the short and weekly allowances and enables one Claude Code adapter.

```sh
spool init glm-pool --all-in --track glm --connect glm --glm-model "$PLAN_MODEL"
spool --pool glm-pool/pool.json usage --refresh --table
```

For measurement alone use `spool init glm-pool --track glm`.

## Confirm writer completion

With Claude Code, Fable or GLM, enable structured worker receipts when
creating an all-in pool. Set up the [Claude usage reader](#claude-code-with-a-weekly-plan)
before running a job.

```sh
spool init team --track claude-cli,fable --connect claude,fable --all-in --terminal-events
```

For an existing compatible worker, use `--quota-events --terminal-events`
with the updated adapter. The adapter checks a successful one-turn
stream with a single session, no tools, matching assistant and result
text, and valid reported usage. A completed unusable writer proposal can
hand off under [all-in rules](all-in.md#implement-a-quota-aware-worker).
Uncertain replies retain a reservation and may expose a fixed failure
stage. No diagnostic contains raw model text. The default behavior is
unchanged for existing pools.

The adapter accepts well-formed
[thinking progress events](https://code.claude.com/docs/en/agent-sdk/typescript#sdkthinkingtokensmessage)
only with a complete, validated reply. It discards the estimates.
A quota error after progress leaves the dispatch uncertain. Check the
worker before settling it. Unknown system events remain unsupported.

## Send small edits

Add `--replace` to `spool init` to ask bundled writers for literal text
changes. For a single worker add that flag to its `worker.py` command.
This can reduce output for long files. Input context still has to fit.
Readers keep their usual protocol. A writer's model response looks like this.

```json
{"brief":"Fix the sign","replacements":[{"file":"x.py","before":"return x - 1","after":"return x + 1"}]}
```

The adapter accepts 1–32 changes with nonempty fields. Each `before`
must match exactly once in the original writable file. All ranges must be
disjoint. It reconstructs full files locally for the ordinary Spool reply.
An unusable completed edit can trigger [handoff](all-in.md#what-a-handoff-preserves).
Without evidence of completion, malformed or ambiguous replies leave the
reservation held.

## Operating limits

* Use a dedicated worker account or sandbox for CLI adapters. The adapter
  requests text-only answers. CLI versions, managed hooks, stored settings,
  MCP servers and provider policies can change actual behavior. Check these
  before enrolling a machine. Temporary working directories and tool flags
  provide no OS isolation. CLIs and providers may retain prompts.
* The worker deadline defaults to 90 seconds. Set `--timeout` to 1–900 seconds
  and give the controller enough time for startup and transport. The worker
  makes one provider invocation. A failure or timeout can leave the remote
  outcome unknown. Inspect provider activity before repeating a request.
* HTTP providers accept `--max-tokens` from 1 to 65,536, default 4,096. Model
  limits still apply. The worker caps its JSON input, provider response and
  wire reply at 2 MiB each. Briefs are truncated to 4,096 UTF-8 bytes.
  Generated token counts are rejected. Antigravity can report total tokens
  in its terminal envelope. Other CLI token counts remain unknown. API usage
  comes from the response and can omit cached tokens or other billing details.
* The worker rejects malformed JSON, incomplete HTTP responses, reader edits
  and writes outside the supplied list. It suppresses CLI diagnostics and
  raw error bodies. Diagnose failures using a synthetic input on the worker
  host before retrying real work.

## Check the adapters offline

With Rust dependencies already cached, run the full suite from the repo root.

```sh
cargo build --locked --offline
SPOOL_BIN=target/debug/spool python3 -m unittest discover -s adapters -v
```

The end-to-end test runs two simultaneous readers against a loopback HTTP
fixture and checks the handoff, verified candidate and trace. Without
`SPOOL_BIN`, the suite runs the Python tests only. These use fake CLI
executables, real loopback HTTP and mocked HTTPS. Sign-in, live model
compatibility and provider billing require separate qualification on each host.

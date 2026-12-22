# Local and cloud capabilities

Use the topology command to see how the pool's workers connect to machines,
tools and providers. The default reads cached observations. Refresh checks
the installed clients on the selected host or hosts.

```sh
spool topology
spool topology --refresh
spool topology --refresh --host local
spool topology --refresh --fleet
spool topology --focus "$NODE_ID"
```

Use an enabled SSH alias in place of `local` for one peer. `--fleet` includes
the coordinator and enabled peers. Copy the node identifier from the graph
when narrowing the view with `--focus`.

A node for something installed or connected has a `surface`: `cli`, `api`,
`local`, `sdk`, `agent`, `app`, `mcp` or `plugin`. It says how that thing is
used, so nothing has to be guessed from a name. A `key` node stands for a provider key
that is set in the environment or kept in the Spool vault. It carries the
name, never the value.

## Reading the signals

The [standalone inventory reader](../adapters/cloud_inventory.py) recognizes
the CLI's own version string and the flags and commands in its help. A
positive observation establishes that the installed client advertises a
capability. It says nothing about sign-in, subscription entitlement, quotas,
credits, organization policy, available hardware, remote setup or whether a
job would succeed. A negative observation leaves other clients and APIs
unknown. Inventory never authorizes work, starts a task, sends code or
selects a billing route.

| Provider | Local signal | Hosted signal and limits |
| --- | --- | --- |
| Codex | `codex exec` | The reader checks `--cloud` on `exec` and `agents` separately. `--env`, `--json` and `--output-last-message` are separate observations from `exec` help. Current [Codex releases](https://learn.chatgpt.com/docs/changelog) added [cloud execution](https://github.com/openai/codex/pull/65586) and [removed the legacy commands](https://github.com/openai/codex/pull/65173). Older clients advertise `cloud` with an `exec` subcommand. |
| Claude Code | `--print` | [`--cloud`](https://code.claude.com/docs/en/claude-code-on-the-web) indicates a cloud session. [`--environment`](https://code.claude.com/docs/en/cli-reference) selects a self-hosted environment. [Remote Control](https://code.claude.com/docs/en/remote-control) connects to work running on the user's machine. The last two are tracked independently. |
| Devin | `--print` | [`--cloud`](https://docs.devin.ai/cli/cloud) advertises a hosted VM. Help for `cloud drs` and `blueprint-list` indicates environment setup tooling. No blueprint or organization is queried. Actual cloud runs can [connect the local computer](https://docs.devin.ai/work-with-devin/local-hands). [NVIDIA T4 support](https://devin.ai/blog/devin-gets-a-gpu) is a documented platform feature. Hardware availability for the current account remains unknown. |
| Grok Build | [`--single`](https://docs.grok.com/build/cli/headless-scripting) | [Cloud send](https://docs.grok.com/build/features/cloud-send) requires Grok Build 2.0 or newer. The reader requires an explicit `cloud` command before checking whether its help advertises `send`. Unknown words can be interpreted as prompts by earlier versions. A real send could transfer uncommitted work. The reader never runs it. |

### Active local sessions

Only Claude Code's [documented active session list](https://code.claude.com/docs/en/agent-view)
currently supplies a count. After confirming `agents --json` and the ability
to disable settings sources, the reader requests the active list once,
without `--all`. It counts interactive sessions and working or blocked
background sessions, including blocked background work without a live
process. This is the provider's measure of active local sessions. It does
not measure occupied CPU cores, paid calls or hosted jobs.

`active_local: 0` means a valid list was empty. `null` means no trustworthy
count was obtained. A command center, history search or repository-scoped
session list cannot establish the number of active sessions on a machine.
Only the count leaves the reader. It discards names, paths, IDs, process
details and command output, including on malformed responses.

### Computer use

`computer_use` records presence only. The reader checks for a `freefall`
executable or the [Freefall macOS app](https://github.com/walidboulanouar/freefall),
the [NVIDIA NOCA CLI](https://github.com/NVIDIA/NOCA), and a ChatGPT desktop
installation in recognized macOS or Windows locations. `false` means the
reader did not find that marker. A ChatGPT desktop installation alone does
not establish [Skydive access](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows).
The reader never opens these apps, requests permission, captures a screen,
inspects windows or controls input.

## Reader boundaries

`python3 -I -S adapters/cloud_inventory.py` accepts no arguments. The
version 1 report contains `observed_at` in Unix seconds, `computer_use` and
four `providers` rows. Each row includes `state`, `cli_version`, `local`,
`cloud`, sorted `evidence` identifiers and `active_local`. `missing` means
there was no supported executable on an absolute PATH entry. `unrecognized`
indicates invalid identity or help. `failed` indicates an execution or
timeout error. Even an `ok` row may have no evidence for a specific feature.

Only trusted installed executables should be on PATH. Windows checks native
executables and skips command scripts. The reader runs fixed argument
vectors with closed stdin, a temporary working directory and fresh homes for
help and version checks. It passes no provider keys. Only the Claude active
list can use the default Claude configuration directory. The reader does
not parse local logs or credential files. It makes no provider API requests.
On macOS with `sandbox-exec` available, probes additionally deny network
access and the Claude list cannot write to its profile. Other platforms
rely on the installed clients' offline behavior for the documented commands.

Four provider checks run concurrently within an 18-second budget. Single
commands have four seconds. Output limits are 512 bytes for versions,
96 KiB for help and 256 KiB for at most 1,024 active sessions. Failures
leave the affected capabilities or count unknown.

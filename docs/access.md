# Check local provider sign-ins

Spool reports whether the CLI on each machine recognizes a local sign-in.
Use the report to find an already configured worker. A sign-in alone cannot
authorize a job, establish subscription coverage or confirm quota, credit,
server availability or access to a model.

```sh
spool access
spool access --refresh
spool access --refresh --host build-mac
spool access --refresh --fleet
```

The default command reads the current pool's cached report. A refresh runs
on the coordinator unless you select an enabled SSH host or the whole
fleet. Replace `build-mac` with a configured alias. Each machine checks its
own default CLI profiles. Sign in directly with the provider on that device
if needed. Spool never forwards a login from another host.

For a configured SSH peer, [inspect and install the public worker](three-macs.md#install-the-adapter-on-confirmed-peers)
from **Connections → Sign-ins → SSH worker** or with `spool peer`. This
step is separate from provider sign-in. A failed sign-in scan keeps the
affected routes unconfirmed across cached reads until a later scan succeeds.

The report includes each machine's observation time, freshness, scan result
and matching enabled worker IDs. A successful snapshot is fresh for
15 minutes. A failed refresh can leave a previous snapshot visible with
`scan_failed: true` and `fresh: false`. Check both fields before relying on
it. Even a fresh snapshot may contain unknown provider states.

## Reading the result

| State | Evidence | Meaning |
| --- | --- | --- |
| `signed_in` | `status` | The local CLI reported a sign-in or configured authentication method. |
| `signed_out` | `status` | The CLI explicitly reported no sign-in for its default profile. |
| `unknown` | `unsupported` | A CLI is present but no supported status operation was confirmed. |
| `unknown` | `unavailable` | A timeout, unavailable credential store, unexpected response or failed check prevented classification. |
| `missing` | `missing` | No supported executable was found on this machine's search path. |

Interactive terminals can use different profiles, keychains and search
paths from an SSH connection. A missing CLI or unknown state says nothing
about a desktop app or an account on another machine.

## Supported checks

| Tool | What the reader uses |
| --- | --- |
| [Codex](https://developers.openai.com/codex/cli/reference/#codex-login) | `codex login status`. The login message and exit code must agree. |
| [Claude Code](https://code.claude.com/docs/en/cli-reference) | `claude auth status`. The JSON login flag and exit code must agree. A configured authentication method can be an API key. |
| [Devin CLI](https://docs.devin.ai/cli/reference/commands) | `devin auth status`. A signed-out response can exit successfully. A positive local login remains visible if the optional server lookup reports a connection failure. |
| [Grok Build](https://docs.grok.com/build/cli/reference) | Presence only. An unsupported subcommand can become a prompt. |
| [Google Antigravity](https://antigravity.google/docs/cli/reference/) | `agy login --status` after checking the advertised flag. A verification or connectivity failure stays unknown. |
| [Gemini CLI](https://geminicli.com/docs/reference/commands/#auth) | Presence only. The reader never starts the interactive authentication flow. |
| Cursor, OpenCode, GitHub Copilot, Goose, Qwen Code, Kimi, Kiro, Cline, Droid, Pi and Aider | Presence only. |

## Use an existing worker or sign in on a new machine

In **Connections → Sign-ins**, select a tool and machine. Start with the
workers that already have a current sign-in. Select a worker to inspect its
capacity and model. If you need a new sign-in, use the official client on
the target computer. This preserves separate device approvals. No session
or account data travels with a computer link or a team handoff.

| Tool | Sign in on the selected computer |
| --- | --- |
| [Codex](https://developers.openai.com/codex/cli/reference/#codex-login) | `codex login` or `codex login --device-auth` when a local browser is unavailable |
| [Claude Code](https://code.claude.com/docs/en/cli-reference) | `claude auth login` |
| [Devin](https://docs.devin.ai/cli/reference/commands) | `devin auth login` |
| [Grok Build](https://docs.grok.com/build/cli/reference) | `grok login` or `grok login --device-auth` |
| [Antigravity](https://antigravity.google/docs/install/?tab=cli) | `agy login` or `agy login --no-browser` |
| [Gemini CLI](https://geminicli.com/docs/reference/commands/#auth) | Open `gemini` and use `/auth` |

Use device sign-in only for an account and machine you control. Complete
the provider's prompts directly. Keep codes and sign-in URLs out of chat,
Spool configuration, shared memory and agent messages. Older clients may
lack these commands. Check their help before running a subcommand.

Once you finish, run `spool access --refresh --fleet` on the coordinator.
If an SSH connection still shows `unknown`, compare the CLI version and
profile on that machine with the one you used interactively.

## Privacy and verification

`adapters/access.py` first checks the executable version and both relevant
help pages in a temporary home. It starts the status command only after
those checks agree. No login, logout, model request or interactive fallback
is issued. Each subprocess has closed input, a time limit, bounded output
and a separate working directory. The four supported probes run concurrently
under one 12-second budget. Windows requires native executables. A shell shim
alone yields unknown.

Only the official CLI can consult its own configured sign-in. The adapter
does not open token stores, browser profiles, session files or message
history. It excludes provider keys and custom profile overrides from the
child environment. On macOS all status checks block writes under the home
directory. The Antigravity status command can contact Google to verify the
current sign-in. All Mac help probes and the other three Mac status commands
block network access. Other platforms use the CLI's normal status behavior,
which can include provider connectivity checks.

The standalone reader can run as `python3 -I -S - < adapters/access.py`.
It returns a versioned JSON object with the observation time, platform and
one entry for each tool. Only the state and evidence strings above leave the
host for each provider. Raw CLI responses, account names, email addresses
and credentials stay out of Spool's report.

Run the offline tests with
`python3 -m unittest discover -s adapters -p test_access.py`. The fixtures
use disposable executables and synthetic identities.

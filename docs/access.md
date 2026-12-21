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
| [Google Antigravity](https://antigravity.google/docs/cli/reference/) | Presence only. Model quota collection is separate from a local sign-in check. |
| [Gemini CLI](https://geminicli.com/docs/reference/commands/#auth) | Presence only. The reader never starts the interactive authentication flow. |

## Privacy and verification

`adapters/access.py` first checks the executable version and both relevant
help pages in a temporary home. It starts the status command only after
those checks agree. No login, logout, model request or interactive fallback
is issued. Each subprocess has closed input, a time limit, bounded output
and a separate working directory. The three supported probes run concurrently
under one 12-second budget. Windows requires native executables. A shell shim
alone yields unknown.

Only the official CLI can consult its own configured sign-in. The adapter
does not open token stores, browser profiles, session files or message
history. It excludes provider keys and custom profile overrides from the
child environment. On macOS the reader also blocks network access and
writes under the home directory for status commands. Other systems use the
CLI's normal status behavior, which can include provider connectivity checks.

The standalone reader can run as `python3 -I -S - < adapters/access.py`.
It returns a versioned JSON object with the observation time, platform and
six provider entries. Only the state and evidence strings above leave the
host for each provider. Raw CLI responses, account names, email addresses
and credentials stay out of Spool's report.

Run the offline tests with
`python3 -m unittest discover -s adapters -p test_access.py`. The fixtures
use disposable executables and synthetic identities.

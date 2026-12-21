# Route work before allowances expire

Spool keeps local accounting and provider observations in the same locked
ledger. Put every worker using one account in the same group, even across
computers. Run one coordinator. A second copy of the pool directory has a
different ledger.

## Get a live report

With signed-in Codex and Antigravity CLIs on the coordinator, try a new
directory. Remove a provider from `--track` if you don't use it.

```sh
spool init my-pool --track codex,agy
cd my-pool
spool usage --refresh
spool usage --refresh --watch 120
```

The last command emits a JSON line every two minutes plus collection time
until you stop it. Initialization is offline. These commands start no model
tasks and enable no workers. Without `--refresh`, reports use local state
only. A watcher reads its pool file at startup. Restart it after edits.

Look at each window's `observed_remaining_bps` and `reset_at`. A reading
of 3750 means 37.50% remaining. Timestamps are Unix seconds. `remaining`
is Spool's more conservative estimate in declared dispatch units. The
starter allocates 100 units per full period and reserves one unit per call.
A long prompt may consume more. Adjust units and budgets for your workload.
Group `remaining` counts the separate cumulative cap. A starter subscription
group allows at most five units in total until its owner changes the cap.

| Source | Setup | Evidence and limits |
| --- | --- | --- |
| [Codex app server](https://learn.chatgpt.com/docs/app-server) | `--track codex` | Fetches the `codex` bucket's primary window through `account/rateLimits/read`. Use `codex-dual` instead for accounts with a secondary window. An absent required window blocks the route. |
| [Google Antigravity CLI](https://antigravity.google/docs/cli/commands/usage/) | `--track agy` | Reads the Gemini Models five-hour and weekly buckets from `agy usage --json`. Adds telemetry only. To use it for scheduling, attach both windows to your trusted Gemini worker. |
| [Claude Code status line](https://code.claude.com/docs/en/statusline) | `--track claude` | Configures two passive windows. Pipe fresh status-line events into the command below. The available fields depend on the plan and session. |
| [Antigravity status line](https://antigravity.google/docs/cli/statusline/) | `usage.py antigravity` | Maps a named quota bucket with a remaining fraction and absolute reset. Counts without a denominator are refused. |
| Supported visible dashboards | `dashboard.py` | Reads a focused macOS usage page with the browser's permission. See below. |
| Other plans and credits | Custom collector or configured window | Keep an account disabled until its source and overage rules are understood. A CLI on PATH establishes no balance. |

For passive Claude telemetry, pass the status-line JSON directly to this
pipeline in your existing handler. Use absolute paths outside this directory.
Keep your normal status-line display. The filter discards unrelated fields.
Never archive or replay complete status-line payloads.

```sh
python3 -I usage.py claude --map five_hour=claude-short --map seven_day=claude-week |
  spool observe --pool pool.json
```

Each mapping is required. Configure the windows your account actually
reports. To select another Codex bucket, use `usage.py codex --fetch
--limit-id ID --map primary=WINDOW`. Add a separate account or model limit
only where it applies. A route without a known limit still needs a group
cap, an operator grant and a mission budget.

## Read a visible dashboard

`spool init` includes `dashboard.py` and `visible.py`. On macOS they support
Chrome and Safari with Apple Events and browser JavaScript automation
already authorized. They never change settings or control sign-in. Open
and refresh the intended dashboard. Check the selected organization and
time zone. Keep the relevant rows and account selector visible in the
focused tab. Use a narrow data feed in preference to UI automation when
one is available.

Examples below print a normalized observation. Pipe it to `spool observe`
after creating the named observed windows. Replace the exact account button
text, grant name and IANA time zone with those on the display.

```sh
python3 -I dashboard.py claude --browser chrome --timezone America/New_York \
  --map 'This week=claude-week' --map 'Claude Duet credit=duet' --map '24-hour limit=duet-day'

python3 -I dashboard.py anthropic --browser chrome --timezone America/New_York \
  --account 'Example Org' --grant 'API credit (Ultra)' --map credit=anthropic-grant

python3 -I dashboard.py openai --browser safari --timezone America/New_York \
  --account 'Example Org' --map credit=openai-grant
```

* [Claude usage](https://claude.ai/settings/usage) can open a Usage dialog
  at `/new`. The reader accepts only the open dialog's recognized meter
  labels. Select only the meters you can see. Bind Duet allowances only
  to work that actually uses Duet.
* [Anthropic billing](https://platform.claude.com/spending/billing) must
  show a matching promotional grant for API use with a positive balance.
  [OpenAI credit grants](https://platform.openai.com/settings/organization/billing/credit-grants)
  must show one positive active grant and its expiry. Inactive rows never
  supply capacity. The total at the top of the page is ignored.
* These parsers target English labels and US currency. Date-only grants
  stop at the start of the displayed date. Ambiguous local times, duplicate
  matches, missing rows and unexpected layouts yield no observation. The
  adapters cannot guarantee page freshness or infer unseen grants. Do not
  repeatedly poll a stale page. Account button text is a cross-check.
* A simple adjacent label and percentage or currency can also be read with
  `python3 -I visible.py --help`. This fallback requires an explicit reset
  and, for dollars, the original grant amount. No adapter reads cookies,
  access tokens, network traffic or saved account files.

Use the actual grant expiry. Monthly credit awards can have different
dates. A cost report cannot establish a promotional balance. A provider
may charge for additional usage after a grant runs out. Configure billing
restrictions with the provider before enabling a paid worker.

## Combine limits

Add a top-level `windows` object to the pool. These are illustrative caps.

```json
{
  "windows": {
    "week": {"kind":"periodic","limit":120,"seconds":604800,"anchor":1893456000},
    "short": {"kind":"rolling","limit":12,"seconds":18000},
    "monthly": {"kind":"monthly","limit":300},
    "award": {"kind":"expires","limit":40,"expires_at":1893456000},
    "measured": {"kind":"observed","limit":100,"max_age_seconds":300}
  }
}
```

Attach `"windows":["week","measured"]` to a group and
`"windows":["short"]` to a model resource. Every applicable limit must
admit the call. The same ID on a group and resource counts once per call.
The same ID across groups shares one allowance. A reservation debits every
applicable cap under the same file lock. An ambiguous worker remains charged.

* Periodic windows repeat from any known reset timestamp, including one in
  the future. Rolling windows release each charge after its duration. Choose
  based on the actual plan. A fixed five-hour interval differs from a rolling
  five-hour history.
* Monthly caps reset at 00:00 UTC on the first day. One-time awards expire
  once. Both are local budgets. Only an observed window requires provider
  data before its first use and again after each reset.
* Observations can reduce headroom during a period. They cannot refund a
  reservation. A still-unused, full window may have a moving first reset.
  Conflicts after provider-visible consumption, expired evidence, backwards
  clocks and incompatible schedule changes block admission. Use a new ID for
  a different entitlement. Preserve the old ledger.
* Automatic routing favors the nearest reset or expiry, then the eligible
  default, then lower unit cost and lexical action ID. An explicitly pinned
  action or learned policy takes precedence. Spool runs only supplied work.
  A passing baseline spends zero units.

## Supply another usage source

Declare a trusted, read-only command under the pool's `collectors` key.
This example uses the `measured` window above.

```json
{
  "collectors": {
    "account": {
      "command":["python3","-I","/opt/spool/usage.py","codex","--fetch","--limit-id","codex","--map","primary=measured"],
      "env":["HOME"],
      "windows":["measured"]
    }
  }
}
```

The executable receives an empty working directory, no input, PATH and
only the named environment variables. Never put credentials in argv. A
collector is trusted executable code. It must finish within 20 seconds and
write at most 64 KiB of JSON. Every configured window needs exactly one
reading from the same sample. Use `spool schema observation`. For example,
the wire shape for a provider reporting 62.50% remaining looks like this.

```json
{"version":1,"observed_at":1893456000,"windows":{"measured":{"remaining_bps":6250,"reset_at":1893474000}}}
```

Use the actual observation time. A poll must capture a new reading after
it starts. A failed poll blocks its windows, even if the previous samples
were still fresh. Other collectors and local work remain usable. A valid
new sample clears that block. `spool observe` imports a passive sample
atomically. Invalid input leaves prior state unchanged. For long jobs,
use `usage --refresh --watch 120` separately so a later handoff can obtain
fresh evidence. Worker readiness probes and usage observations are separate.

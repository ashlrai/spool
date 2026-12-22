# Route work before allowances expire

Spool keeps local accounting and provider observations in the same locked
ledger. Put every worker using one account in the same group, even across
computers. Run one coordinator. A second copy of the pool directory has a
different ledger.

## Get a live report

With signed-in Codex and Antigravity CLIs on the coordinator, try a new
directory. Remove a provider from `--track` if you don't use it. If Codex
reports two limits, [choose `codex-dual`](#choose-a-codex-profile) here.

```sh
spool init my-pool --track codex,agy
cd my-pool
spool usage --refresh --table
spool usage --refresh --watch 120
```

The last command emits a JSON line every two minutes plus collection time
until you stop it. Initialization is offline. These commands start no model
tasks and enable no workers. Without `--refresh`, reports use local state
only. A watcher reads its pool file at startup. Restart it after edits.

To avoid a second poll when another dashboard has just checked an account,
use `spool usage --refresh --collector codex --collector agy --table`.
Use the exact keys from `pool.json` under `collectors`. The report includes
all windows. Only the named sources run or appear in the `collectors`
result. Unselected readings keep their original timestamps and expiry.
Unknown or duplicate names, or a recovery window outside the selection,
stop the command before any poll.

### Follow the setup steps

`spool init` returns JSON. Copy the decoded `next` or a later
`steps[].command` into a POSIX shell on macOS or Linux, or PowerShell on
Windows. Keep Spool on your path. Each command enters the kit directory
and returns to the previous directory when it finishes. `team_plan`
contains the peer check when you configured a team.

On Unix, pipe the initialization output to `jq -r '.steps[].command'`
to print the commands with JSON escapes removed. On Windows, inspect the
steps in PowerShell before running them.

```powershell
$kit = spool init my-pool --track codex,agy | ConvertFrom-Json
$kit.steps | Select-Object id, contacts, command | Format-List
```

The [Windows worker and collectors](providers.md#windows) use native
executables. The browser reader registers on macOS and Linux. The
Accessibility reader requires macOS. An observed window without a
fresh reading stays blocked on every platform.

Agents can run a selected step with its absolute `cwd` and `argv` array
directly. Keep the arguments separate and use a trusted executable.
The top-level `pool_sha256` matches the value from `spool pool` in that
directory. If you saved steps for later, compare the two first. An edited
pool can change which commands run and who they contact.

| Step ID | Possible `contacts` | What it does |
| --- | --- | --- |
| `pool` | `[]` | Inspect a starter with all workers disabled and no usage tracking. |
| `usage` | `[]` | Read local balances. A new tracked kit starts here with no observations. |
| `devin-demo` | `[]` | Show a historical example and its conversion for the selected Devin plan. Leaves the ledger untouched. |
| `install-claude` | `["npm"]` | Install the Claude reader's dependencies before its first refresh. |
| `refresh` | Collector IDs such as `["agy","codex"]` | Poll the configured providers for usage and update the ledger. Passive meters require a separate reader. |
| `forecast` | `[]` | Preview all-in routing from the ledger after connecting a worker. A route needs available capacity. |
| `local-plan` | `["loopback"]` | Probe the local model inventory. |
| `team-plan` | `["loopback","ssh"]` | Probe the writer and the configured readers after [peer setup](three-macs.md). |

The list contains only steps relevant to the new kit. None submits a job
or requests model inference. `contacted: false` describes initialization
itself. Running a listed step is a separate action.

### Read the report

Look at each window's `observed_remaining_bps` and `reset_at`. A reading
of 3750 means 37.50% remaining. Timestamps are Unix seconds. `remaining`
is Spool's more conservative estimate in declared dispatch units. The
starter allocates 100 units per full period and reserves one unit per call.
A long prompt may consume more. Adjust units and budgets for your workload.
Group `remaining` counts the separate cumulative cap. A default subscription
template allows five units total. The [all-in profile](all-in.md) tracks
each monitored window to one basis point. `usage --table` sorts usable
windows by time to reset or expiry, shows provider percentages alongside
units and reports any account pause. A dash means no usable reading.

| Source | Setup | Evidence and limits |
| --- | --- | --- |
| [Codex app server](https://learn.chatgpt.com/docs/app-server) | `--track codex` | Fetches the `codex` bucket's primary window through `account/rateLimits/read`. Use `codex-dual` instead for accounts with a secondary window. An absent required window blocks the route. |
| [Claude Code built-in usage](providers.md#claude-code-with-a-weekly-plan) | `--track claude-cli` or `--track claude-cli-dual` | Reads the weekly limit and optionally a session limit. Add `fable` for its scoped weekly balance. Requires the optional SDK install. |
| [Google Antigravity CLI](https://antigravity.google/docs/cli/commands/usage/) | `--track agy` | Reads the Gemini Models five-hour and weekly buckets from `agy usage --json`. Both constrain the [optional Google worker](providers.md#google-antigravity-cli). |
| [Claude Code status line](https://code.claude.com/docs/en/statusline) | `--track claude` | Configures two passive windows. Pipe fresh status-line events into the command below. The available fields depend on the plan and session. |
| [Antigravity status line](https://antigravity.google/docs/cli/statusline/) | `usage.py antigravity` | Maps a named quota bucket with a remaining fraction and absolute reset. Counts without a denominator are refused. |
| [Claude limits](https://support.claude.com/en/articles/11647753-how-do-usage-and-length-limits-work) | `--track claude-web,duet,fable` | Dashboard windows for the general week, both Duet allowances and a separate Fable meter. Select the subset you can measure. Choose one general Claude profile. Attach product-specific limits only to the applicable workers. |
| [Grok included usage](https://docs.grok.com/build/agents-window/help/models-and-usage/usage-limits) | `--track grok` | The [background reader](browser.md) tracks the weekly included plan. The interactive [Grok Build /usage command](https://docs.grok.com/build/modes-and-commands) is another way to inspect the account. Spool never submits a slash command as a model prompt. |
| [Z.ai Coding Plan and Lite](https://docs.z.ai/devpack/overview) | `--track glm` | The [quota collector](https://github.com/zai-org/ZCode/blob/main/docs/bigmodel-coding-plan-usage-quota.md) reads personal five-hour and weekly limits using `ZAI_CODING_PLAN_KEY`. Both need a future reset. [Inspect partial readings](#inspect-glm-quotas). |
| [Devin Pro or Max](#track-devin-included-usage) | `--track devin-pro` or `--track devin-max` | Import exact included limits on any platform. The macOS Desktop reader shows rounded resets for inspection only. |
| OpenAI and Anthropic API grants | `--track openai,anthropic` | Configure the [background reader](browser.md) with exact organization and grant labels. No grant is assumed to renew monthly. |
| Supported visible dashboards | `dashboard.py` | Reads a focused macOS usage page with the browser's permission. See below. |
| Other plans and credits | Custom collector or configured window | Keep an account disabled until its source and overage rules are understood. A CLI on PATH establishes no balance. |

## Inspect GLM quotas

From the starter directory, run `python3 -I glm_usage.py --fetch --summary`
(`python` on Windows). This checks the personal Coding Plan once without
making a model call or writing to the ledger. `--summary` needs a starter
created by v0.1.5 or later. In an older starter, replace `glm_usage.py`
with the [current copy](../adapters/glm_usage.py) first. Check the
[key type](https://docs.z.ai/devpack/notice/api-key-management) if access fails.

The `periods` report shows `5h` and `weekly` separately. A remaining value of
`8765` basis points means 87.65%. A `missing` or `disabled` period has no
usable value. For `reset_missing`, `reset_elapsed` or `reset_invalid`, any
percentage is informational. Check [Usage Statistics](https://z.ai/manage-apikey/subscription)
and refresh later. Never infer a reset. The summary cannot be combined
with `--map` or submitted to `spool observe`.

## Track Devin included usage

[Devin Pro and Max](https://docs.devin.ai/admin/billing/self-serve) share
included usage across their CLI, desktop and cloud work. Choose one profile
per account. Pro needs both `devin-pro-day` and `devin-pro-week`. Max needs
only `devin-max-week`. Teams draws from a shared credit balance. Neither
profile includes on-demand credits, which can fund work after a limit.
Tracking alone leaves the [Devin worker](providers.md#devin-cli) disabled.

**Choose the funding rule before enabling a worker.** A [Devin CLI model
marked Free for the active plan](https://docs.devin.ai/desktop/accounts/quota)
can run without consuming that plan's quota. The [included-only route](devin.md)
checks both plan and variant at dispatch. For quota-funded models, supply
exact daily and weekly observations as required by the selected profile.
The model catalog contains no reset or remaining percentage.

Try the offline demo below. For Max use `devin-max` and `--plan max`.
Use `python` on Windows. The demo prints a historical example in `input`
and the corresponding Spool observation in `output`. It creates no allowance.

```sh
spool init my-devin --track devin-pro
cd my-devin
python3 -I desktop.py devin --plan pro --demo
spool usage --table
```

For a visual check, open [Usage & limits](https://app.devin.ai/settings/usage)
or inspect the [CLI usage panel](https://docs.devin.ai/cli/changelog/stable)
with `/usage` when available. Session totals and rounded countdowns cannot
establish an exact reset. On macOS with Apple developer tools and existing
Accessibility access, keep [Devin Desktop](https://docs.devin.ai/desktop/accounts/usage)
on **Usage & limits → Overview** with the included rows through the
On-demand heading visible. Run `python3 -I desktop.py devin --plan pro`
to check the row set. The reader cannot verify the account or screen
freshness. Its output is display only.

The typed import accepts a single UTF-8 JSON object up to 4096 bytes in the
demo's `input` format. This is Spool's format. It requires a trusted source
of **exact** included limits. The Devin account check reads plan and model
metadata only. It never derives a balance from a transcript. Send only fresh
numbers, without account details. Supply
`observed_at` from the last 30 seconds, integer `remaining_bps` from 0 to
10000 and future `reset_at` values in Unix seconds. Allowing an hour for
clock changes, Spool checks for resets within 25 hours or 169 hours of
observation. It never estimates them from a countdown.

Pipe that object to the first command, replacing `POOL_SHA256` with the
kit's reviewed `pool_sha256`. Keep the same pool and plan for both steps.

```sh
python3 -I desktop.py devin --plan pro --stdin |
  spool observe --pool-sha256 POOL_SHA256 --withdraw-on-conflict
spool usage --table
```

Malformed, incomplete or stale input emits no observation. An earlier
reading can remain usable for five minutes or until its reset, whichever
comes first. To withdraw the entire plan immediately when the source fails,
use the same fingerprint.

```sh
python3 -I desktop.py devin --plan pro --unavailable |
  spool observe --pool-sha256 POOL_SHA256 --unavailable
```

## Choose a Codex profile

From the Spool checkout, read the signed-in CLI's `codex` bucket before
creating a pool. In a newly generated kit, use `usage.py` in the kit directory.

```sh
python3 -I adapters/usage.py codex --inventory --limit-id codex --fetch
```

The command makes a usage query and starts no model task. Without
`--fetch`, pipe a fresh app-server reply directly into stdin. A saved
reply with a future reset can look current. Use
`recommended_track` in `spool init --track`. A single primary returns
`codex`, even for a weekly plan. A primary and secondary return
`codex-dual`, including when one has zero remaining. Each window reports
`remaining_bps`, `reset_at` and `duration_minutes` when known. A plan that is
used up shows which window has nothing left and when it comes back. An account
blocked for another reason, an expired reset or an invalid reading gives no
recommendation.
Inventory cannot fund dispatch or feed `spool observe`.

Generated Codex collectors use `--require-complete`. A new secondary window
blocks a primary-only refresh. A dual profile requires both windows. When
the default and named views identify the same bucket, inventory and strict
collection require a primary in both and agreement on whether a secondary
exists. An omitted or null secondary means there is no second window.
Custom mappings retain their existing selection unless you add the flag.

## Other account settings

For Grok, check `grok usage --help` on the coordinator. If the installed
version advertises `--json`, try `grok usage --json` without a session ID.
The command can be unavailable even when it appears in help. A team
billing message, session totals or an API balance cannot establish the
included plan's weekly allowance. Use the dashboard reader for scheduling
and verify that the CLI uses the same subscription before enabling it.
On [current X subscriptions](https://docs.grok.com/build/agents-window/models-and-pricing),
Grok Bot, CLI and Cloud Agents can share one weekly pool. Count that allowance
once. Legacy monthly pools and prepaid credits require separate evidence.
[Grok Build Cloud](grok.md) reports token counts for a known run only when
requested. Those counts cannot establish a weekly balance.

Use `spool providers --refresh --fleet` to inspect account relationships
and current catalog information across enabled machines. Use the
[provider guide](providers.md#inspect-a-factory) to distinguish a configured
key, a visible model and a usable meter. For organization grants keep the
observed expiration and remaining credit tied to that exact organization.
The next month's promotional grant must be observed before it can fund work.

For passive Claude telemetry, pass the status-line JSON directly to this
pipeline in your existing handler. Use absolute paths outside this directory.
Keep your normal status-line display. The filter discards unrelated fields.
Never archive or replay complete status-line payloads.

```sh
python3 -I usage.py claude --map five_hour=claude-short --map seven_day=claude-week |
  spool observe --pool pool.json
```

Tracking a general Claude profile or `fable` pins `claude` and
`studio-claude` to Sonnet so a CLI default cannot spend Fable's separate
allowance. Passive profiles can display the Fable balance. Use the
[Claude CLI reader](providers.md#claude-code-with-a-weekly-plan) and
explicitly connect Fable to run that model.

Existing kits keep their copied scripts and commands. To upgrade, finish
or settle any outstanding work before changing the pool. Compare a fresh
offline kit with your existing configuration. Update the copied `usage.py`,
the Codex collector and its mapped windows together, and check both Claude
model pins. Keep your ledger. Command changes alter the pool fingerprint,
so review [queued work](queue.md) and any browser binding before resuming.

Each mapping is required. Configure the windows your account actually
reports. To select another Codex bucket, use `usage.py codex --fetch
--limit-id ID --map primary=WINDOW`. Add a separate account or model limit
only where it applies. A route without a known limit still needs a group
cap, an operator grant and a mission budget.

When Codex includes a default view and a named view of the **same**
explicit bucket, both views must permit use. For each window reported in
both, Spool takes the smaller available percentage and the earlier reset.
A different bucket ID keeps its own limits.

The [background extension](browser.md) runs on a schedule. Use the focused
reader below for a one-time check. Keep site labels and the display time
zone consistent. An account can have more restrictions than its selected
meters. In particular, check [Google's overage settings](https://antigravity.google/docs/plans)
before enabling a Gemini worker.

An exhausted weekly bucket can disable the short bucket and omit its reset.
The CLI collector can include `disabled_windows` alongside an explicit zero
with a valid reset. The two lists must account for all expected windows
exactly once. A disabled window contributes no capacity. Its old observation,
if any, is historical. Spool does not infer a deadline from the other window.
A later positive reading for an exhausted period can change the displayed
percentage. By default units stay at zero until a new period is confirmed.

## Confirm returned subscription capacity

Some plans regain capacity before the scheduled reset. For a hard-stop
subscription with a trusted collector, opt in for each applicable window.
This example lets a timed queue recheck the Gemini weekly allowance
while eligible work is waiting.

```sh
spool queue work --live --learn --all-in --recover-window google-week --for-seconds 28800
```

To check without starting a consumer, run the following command twice
at least 30 seconds apart. An existing consumer can use confirmed capacity.

```sh
spool usage --refresh --recover-window google-week --pace
```

* Recovery applies only to an exhausted observed window attached exclusively
  to subscription groups. The meter must stay fresh for more than 30 seconds.
  Allow time for both polls. The default lifetime is five minutes.
* Spool needs two complete, fresh collector readings under the same pool
  and reset. The second must be captured at least 30 seconds after the first
  committed. A waiting queue polls again when confirmation is due. A single
  drain does not wait. The first reading grants zero units.
* The smallest positive balance across the samples, rounded down to units,
  must cover all local charges for this window this period. Spool restores
  only the difference, once per period. For example, readings of 47 and 42
  units with four local charges of one unit restore 38. Older ledgers with a
  charge timestamp but no per-window sum withhold all recorded pool spend
  as a conservative upper bound. Group totals, mission budgets, reservations,
  cooldowns and other windows still apply.
* Failed, zero, disabled, passive and ordinary refreshes can interrupt the
  pair. Use a plain `spool usage` to inspect progress, or pass the same
  recovery flags to other refreshers. Pending calls and active cooldowns on
  affected accounts prevent confirmation.
* Inspect `windows.ID.recovery` in JSON. A pending receipt shows
  `first_at` and `confirm_after`. A confirmed receipt records `confirmed_at`,
  `restored` and `withheld`. Use `remaining` for current capacity.
  A provider can still refuse a call, and readings can lag. Opt in only
  where the provider enforces the spending boundary you intend.

### Repeated returns within one reset period

For hard-stop subscriptions that restore usage more than once, use
`--rolling-return ID` in place of `--recover-window ID` for that window.
The flags can be mixed for different windows. Give each ID only once.

```sh
spool queue work --all-in --live --learn --for-seconds 28800 \
  --rolling-return google-week --recover-window google-short
spool usage --refresh --rolling-return google-week --recover-window google-short --table
```

Only an exhausted window can reopen. Each return needs a new pair of
fresh readings after the last confirmation and last local charge. Spool
sets the available balance to the smallest reading minus all local charges
in the period. For example, two readings of 12 units with 3 charged allow
9 more. Spending those 9 means an unchanged reading of 12 allows zero.
If two later readings show 16 and 15, only 3 units can return.

The latest confirmed receipt remains in `recovery` while
`rolling_return.pending` records the next pair. A failed or ordinary
refresh can interrupt a pending pair. Switching back to the single-return
policy cannot count a past confirmation again. `confirmed_repeats` counts
additional returns in this period. The count starts over at reset.

On older ledgers without a per-window charge total, the first eligible
rolling poll records all prior pool spend as `rolling_return.legacy_bound`.
Only future debits against this window increase that upper bound. If the
provider reading cannot cover it, the table shows the reserve and the
dispatchable balance stays zero. This can leave some usage unavailable
until reset. Keep all processes sharing a ledger on the current version.
Older binaries may reject the new charge totals and recovery receipts.

### Reconcile an older reserve

If the table shows a legacy reserve, inspect it offline. This step
reads the private queue, its frozen inputs and the current ledger.
It runs no workers, collectors or verifiers.

```sh
spool queue reconcile google-week
```

The preview reports how much lifetime spend can be attributed to
unrelated groups. For example, a 12-unit reserve and 13 lifetime units
with 8 proven unrelated units leave an upper bound of 5. Subtract from
lifetime spend because some jobs may have run after the original reserve
was recorded. The bound can only decrease during reconciliation.

Spool checks the dispatches, replies, charges and verification results
of completed single-action jobs from this pool scheduled with
`--all-in --learn` and no additional grants. Verified and failed checks
can both establish spend. Every group with an alias using this window
stays fully counted. Direct runs, older pool configurations, unsettled
outcomes and jobs with handoffs supply no deduction.

**Only apply a preview if the queue and capacity ledger have always
shared one history.** Older records cannot prove this on their own.
Skip this operation if either was imported or restored separately.
Review the counts and use the returned `preview_sha256` for that window.

```sh
spool queue reconcile google-week --apply-shared-history "$preview_sha256"
```

Pending reservations, inconsistent job evidence, missing readings or a
changed preview prevent application. Reconciliation preserves actual
charges, balances and completed returns. It clears an unfinished
confirmation pair. Only two new qualifying `--rolling-return` polls
after exhaustion can release capacity. Normal confirmation rules still
apply. A second application of the old preview fails.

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
  show the exact configured grant name with API scope.
  [OpenAI credit grants](https://platform.openai.com/settings/organization/billing/credit-grants)
  must show an active grant in the selected organization. The four visible
  columns cannot establish whether a grant is promotional or purchased.
  With several eligible positive grants, the reader uses the one with
  the earliest distinct expiry and its own original amount. It never sums
  grants or uses the total at the top of the page. See
  [overlapping API grants](promotions.md) for handoff and coverage limits.
* Grant rows need a readable issue date at or before the observation,
  and a future expiry. The parsers target English labels and US currency.
  Date-only grants stop at the start of the displayed expiry date.
  A Claude 24-hour meter must reset within 24 hours. A skipped or repeated
  clock time earlier today can refer to tomorrow only after both possible
  instants are safely past. Ambiguous local times, duplicate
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
* Standard automatic routing favors the nearest reset or expiry, then the eligible
  default, then lower unit cost and lexical action ID. An explicitly pinned
  action or learned policy takes precedence. [All-in](all-in.md#which-account-goes-first)
  compares effective deadlines. Spool runs only supplied work.
  A passing baseline spends zero units.

## Plan the next hour

Run `spool usage --refresh --pace --table` on an existing pool. Omit
`--table` to read `pace.workers` and `pace.actions` as JSON. Omit
`--refresh` to use only the ledger. The report includes enabled workers
and actions whose workers are all enabled. A solo action has the same
capacity as its writer, so the table shows it once.

Suppose A has 40 short-window calls left with five minutes to reset,
but only one weekly call left. B has 80 calls that reset in an hour.
For an eligible job that either can do, all-in routing prefers B.
Resetting A's short window would still leave only one call. A later
job that requires A can use it.

* `funded` counts whole calls or team attempts under the current group
  caps and windows. Spool adds up the cost of all readers and the writer
  against each shared limit. A window inherited twice by a single worker
  is charged once. `limiting_groups` and `limiting_windows` list ties.
* `spend_by` uses the renewal of the window funding the fewest attempts.
  Tied windows use the last renewal, since earlier renewals alone cannot
  increase that count. For rolling limits the next release is an estimate.
  The earliest hard grant or account expiry always caps the deadline.
  Without funded work or a deadline the estimate is null.
* `next_hour` spreads funded work evenly until that deadline, rounds up
  and never exceeds `funded`. For example, five attempts over two hours
  gives a target of three. `expiring_windows` counts windows ending at
  that deadline, including scoped allowances.
* `free_slots` measures current concurrency. Readers run together and the
  writer can reuse a reader slot. A group pause sets `paused` and makes
  slots unavailable even if balances remain.

**Never add the rows.** Two models can draw from the same weekly plan.
The numbers are upper bounds in configured units. Real requests vary
in size. This report does no health checks, makes no reservations and
starts no work. Use `plan MISSION --all-in --live` for job eligibility.

### Combine shared allowances

`pace.mix.calls` gives one possible assignment for flexible jobs over the
next hour. For example, two models each showing 39 calls against the same
weekly budget might receive 39 and zero. Zero indicates a worker considered
for the mix whose available target was taken by another writer or was too
small for a whole call. The table shows only positive recommendations.

Spool considers enabled solo subscription and credit writers with a free
slot, a usable deadline and a positive target. It uses each writer once,
even across multiple actions. Earlier deadlines come first, followed by
larger hourly targets, more windows ending together, lower unit cost and
worker ID. Busy or paused groups, teams, general API and local workers
are outside this estimate.

`pace.mix.groups` and `pace.mix.windows` show the hourly `budget` and
`planned` debit in units for every applicable limit. Each dated limit gets
one proportional target, rounded up to at least the cheapest whole call
that fits. When every enabled consumer of that balance loses access
before its reset, the target uses the last such expiry. For example,
a weekly balance usable by a single grant expiring in 30 minutes can
fund the full remaining amount this hour. An alias with continuing access
keeps the weekly horizon. An undated limit keeps its remaining cap. A call must fit them
all. Uneven costs can leave unused units. A slot can run multiple jobs
sequentially. Timing, actual provider costs and task eligibility still
matter. The queue can exceed these hourly targets on useful work, subject
to the real balances and mission budgets.

## Supply another usage source

Declare a trusted, read-only command under the pool's `collectors` key.
This example uses the `measured` window above.

```json
{
  "collectors": {
    "account": {
      "command":["python3","-I","/opt/spool/usage.py","codex","--fetch","--limit-id","codex","--require-complete","--map","primary=measured"],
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
atomically. Invalid input normally leaves prior state unchanged. For long jobs,
use `usage --refresh --watch 120` separately so a later handoff can obtain
fresh evidence. Worker readiness probes and usage observations are separate.


### Withdraw a passive source

A trusted reader may use `spool observe --pool-sha256 HASH --unavailable`
to report a failed refresh. The digest comes from `spool pool`. Send only
window IDs belonging to that source. Use the current Unix timestamp.

```json
{"version":1,"observed_at":1893456000,"windows":["measured"]}
```

The report must be at most 30 seconds old. A successful passive reading
must be strictly newer to restore eligibility. The native host also uses
`--pool-sha256 HASH --withdraw-on-conflict` for positive samples. When a
fresh report conflicts with a known period, the affected source is blocked
and the command exits with an error. This happens under the reservation
lock. Older failures cannot overwrite newer readings. A source failure
never refunds spend or enables a worker.

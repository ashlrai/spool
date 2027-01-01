# Changelog

What is new in each version of Spool, the newest first. In a terminal,
`spool changelog` shows what came since the version you had before.

## v0.1.62 (2027-01-01)

You can move the Leader chat to keep your work in view and check your limits from the desktop companion.

### New

- **Move and resize Leader.** Open the chat from its avatar. Drag the title to move it or an edge to resize it. With the corner grip selected, use the arrow keys to resize, hold Shift with the arrows to move, or press Home to reset.
- **Check your resource pool.** Open the arrow beside the companion status to see how many limits you have and the lowest percentage left. The meter disappears when the reading expires.
- **Follow the team mailbox.** When your team shares its mailbox, the open Shared memory view refreshes as local messages arrive.

### Repaired

- Replies in the local mailbox keep their place when the clock moves back.
- If you run `adapters/offers.py` by hand, it tells you whether the Claude labels were invalid JSON or the input was cut short.
- The tool catalog now makes clear that Spool Cloud is a paid private beta and requires an invitation.

## v0.1.61 (2027-01-01)

Spool can start a job with the changes from earlier jobs. You can queue the whole sequence at once and let independent jobs run side by side.

### New

- **Choose what runs first.** Use `--after` with `spool queue add` to wait for the jobs you name. If one fails, the waiting jobs can continue once it passes. [Queue guide](https://github.com/ashlrai/spool/blob/v0.1.61/docs/queue.md)
- **Bring notes from Orca.** Preview a project's worktrees and selected notes before saving a file for `spool team import`.

### Repaired

- Questions from teammates stay in the inbox until someone answers. Replies sent through your own bridge go back to the original thread.
- When you move or copy a factory, it leaves the original folder alone.
- Choosing **View all** on Home keeps recent agent reports visible in Live.
- On narrow screens, Resources shows full account limits and reset times.
- The Linux download guide now shows how to unpack the compressed program and verify it again before running it.

## v0.1.60 (2026-12-31)

Spool spends less time preparing long improvement branches for delivery. It also keeps the next job moving without testing every area first.

### New

- **Work from Herdr and Pinocchio.** The guide explains continuing committed work without importing memory, schedules or approvals.

### Repaired

- When changes clash, make only the changes to the files that clash again and keep the rest of the merge.
- Find the change that breaks a check from only the branch states the search looks at, both on this computer and on GitHub.
- Run only the tests of the next area before asking for work there. Reuse the results that are still valid.
- Keep Docs reachable in the narrow mobile header, without going beyond the initial page size limit.
- Recognize valid case variations of requested Colab accelerators while keeping observations and eligibility separate.

## v0.1.59 (2026-12-30)

What changed since v0.1.58, in the words of those who did it.

### Changed

- `Let spool doctor say why a cloud session route cannot start`
- `Plan speculative merge batches for ready changes`
- `Recognize official grok, lms and LM Studio install layouts`
- `Let one caller at a time decide about the lease`
- `See that an agent has ended where nobody clears its process away`
- `Say whether a release is due`
- `Keep persistent teammates supplied through Messages, an app, or Duet on the web`
- `Add a public pricing page from site/pricing.json`
- `Check an area's tests on the base before asking a writer`
- `Put what stops the factory first in the inbox`
- `Repair four programs that bring in work: Slack, Jira, schedules and other computers`
- `Let the repairs of a pull request read it from GitHub`
- `Use the signed-in session on the cloud device routes`
- `Repair three page tests that fail at first on a busy runner`
- `Take pictures of a web page before and after a change`
- `Export the checkpoint of a factory that has really done jobs`
- `Report credits for verified outcomes reverted within the window`
- `Widen parallelism while a pool still has usage`
- `Write the Spool Cloud contract and pricing config`
- `Do not wait a real minute in two engine tests`
- `Shard checks by the files a change touches`
- `Write cloud log lines with ids and no token`
- `Make drafts from GitHub's real events`
- `Keep the best verified attempt when several run in parallel`
- `Choose one reachable home computer as the factory standby`
- `Record connected providers without keeping the token`
- `Build resource dashboard rows without secret fields`
- `Measure failover and handback seconds from a heartbeat log`
- `Keep device-login states from pending through a used token`
- `Bisect a failed merge batch instead of rerunning every change`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.58...v0.1.59)

## v0.1.58 (2026-12-30)

What changed since v0.1.57, in the words of those who did it.

### Changed

- `Keep unlimited teammates supplied with free work`
- `Show a cloud session as work only once something shows that it works`
- `Draft one issue for each repeated failure`
- `Let the improve loop write several disjoint areas at once`
- `Show how a loop releases what it merged`
- `Split size-blocked jobs that end with a read-only file`
- `Read teammate Messages replies by handle, any-service guid, looks, and rich links`
- `Open a teammate app in the background when talk finds no window`
- `Write down a page element and what should change about it`
- `Say for each computer how much of today it was idle`
- `Build the app's engine once for all its checks`
- `Name the largest allowed route when a job is too large`
- `Turn mentions in a chosen Slack channel into draft jobs`
- `Count idle places that an open issue could have used`
- `Say in the topology how many cloud sessions may still start`
- `Leave early resets out of how the last periods ended`
- `Send notes on exact lines of a change as one revision`
- `Count jobs blocked as too large in spool status`
- `Plan one change across several repositories and check each one`
- `Prepare a working copy from the setup a project describes`
- `See the factories that run on other computers in one list`
- `Make one repair job when a pull request of the factory fails its checks`
- `Check a shared pack of mission templates before using it`
- `Write one issue for changes that came to nothing twice`
- `Start draft jobs when a maintainer mentions Spool or opens a pull request`
- `Gather pull request review comments into a revision draft`
- `Run approved missions on a schedule when a precheck finds work`
- `Turn chosen Linear and Jira tasks into draft missions`
- `Name a standstill when places stay free and labeled issues wait`
- `Take a Repair main issue before every other issue`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.57...v0.1.58)

## v0.1.57 (2026-12-30)

What changed since v0.1.56, in the words of those who did it.

### Changed

- `Show on the Improve page which cloud sessions work on which issue`
- `Check that the phone page shows the same facts as spool status`
- `Check that the app shows the same facts as spool status`
- `Publish how long changes wait for a release`
- `Put a job that stays too large for a day into the inbox once`
- `Find checks that failed and then passed again without a change`
- `Keep the thumb test steady on a busy computer (#1095, #1100)`
- `Write down a crash as a short record`
- `Report Homebrew formula release parity`
- `Hand kept services over when a new Spool is installed`
- `List persistent agents that left nothing for a day as quiet`
- `Show in spool plan which jobs could go to a cloud session`
- `Tell the inbox when main has been red for half an hour`
- `Count how often the shift or the loop had to be started again`
- `Name the factory facts every view must show alike`
- `Keep the companion from taking the keyboard`
- `Measure how long main stays red`
- `Say in improve status when main is red`
- `List every cloud session route and whether it is set up`
- `Make the interface and installer checks faster (Part of #106)`
- `Keep a reason for every change that came to nothing`
- `Fit improve areas to the files the project still has`
- `Allow a contribution to add a new file on a writable path`
- `Publish how long main was red`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.56...v0.1.57)

## v0.1.56 (2026-12-30)

What changed since v0.1.55, in the words of those who did it.

### Changed

- `Preserve a bounded diagnostic for proof infrastructure failures`
- `Show the companion on a paired phone`
- `Split oversized queued jobs and keep the original checks`
- `Tell the leader what the person looks at`
- `Export an allowlisted queue checkpoint for a standby`
- `Ask for a reason before undoing a change the loop landed days ago`
- `Restart idle apps on other computers when SSH can see idle time`
- `Add a drawn companion look and the terminal picture`
- `Read a shared quota window once while many agents ask`
- `Keep later analytics reports from rereading every record`
- `Group allowance gauges by account, not provider`
- `Talk to a teammate through an allowed app window`
- `Show where a change waits on Analytics`
- `Fit fleet topology into narrow text-size viewports`
- `Show transferred work on the Compute page`
- `Unify Spool and provider software update inventory`
- `Document Jules retirement instead of promising new sessions`
- `List newcomers who still lack a useful reply (#113)`
- `Repair what a new user of the Devin and strangers pages runs into (#62)`
- `Document Windows and Linux updater support`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.55...v0.1.56)

## v0.1.55 (2026-12-30)

What changed since v0.1.54, in the words of those who did it.

### Changed

- `Separate worker target, reservations and capacity`
- `Avoid guessed installer downloads and clarify rollback`
- `Explain request-size limits in the first-use guide`
- `Give Spool Cloud private beta a focused inquiry path`
- `Unify ecosystem grids and surface Spool Cloud private beta`
- `Update Spool downloads and Homebrew to v0.1.54`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.54...v0.1.55)

## v0.1.54 (2026-12-29)

Spool makes resource activity clearer and desktop checks easier to repair.

### Repaired

- Keep rich resource tooltips beside the sidebar when there is room, so neighboring account rows stay reachable.
- Use the actual persistent-agent marks in activity evidence, distinguish blocked Messages readings, and separate recent queue work from landed changes.
- Explain when a staged desktop update can apply without changing the existing restart conditions.
- Keep compact assertion locations in verification failure evidence while preserving every test and gate.
- Improve the mobile overnight graph for easier reading of verified work.
- Clarify which installations can update from verified GitHub releases in the release notes.

## v0.1.53 (2026-12-29)

Spool distinguishes what is waiting, what is blocked, and what its resource readings can prove.

### Repaired

- Keep the mobile Home activity chart within the actual reading interval, with clear labels for stale and completed work.
- Distinguish blocked, queued, held and uncertain jobs when the queue is stopped; report stale or incomplete counts separately.
- Show measured consumption pace and uncertain ranges consistently in Home and resource tooltips, without treating stale or missing forecasts as an assurance.
- Keep saved Colab runtime assignment evidence separate from requested and measured guest hardware, without implying a current allocation.
- Make the website engineering flywheel a responsive five-step visual while keeping its first-load budget.

## v0.1.52 (2026-12-29)

Spool keeps activity visible in Live even when it comes from outside the factory.

### Repaired

- Show fresh outside and reported cloud activity in Live, separate from observed Spool calls. Expired or invalid reports cannot appear as current work.
- Keep long activity summaries visible in the smallest companion window without changing normal-size placement.

## v0.1.51 (2026-12-29)

Spool keeps its update readiness current even when a fleet reading arrives late.

### Repaired

- Preserve a newer local update receipt when a deferred fleet read would restore an old staged version, restart offer or update switch state.
- Keep remote computer readings in the factory they describe. Do not change the native worker or restart barriers.

## v0.1.50 (2026-12-29)

Spool gives a clearer way to recover a pairing code that is no longer available.

### Repaired

- When a newer phone-status reading shows a pairing code was exhausted, expired or replaced, stop showing its unusable QR and manual code and offer a new one explicitly.
- Preserve a newly made code until a subsequent status reading, distinguish unavailable readings from invalidation, and ignore replies from an earlier selected factory.

## v0.1.49 (2026-12-29)

Spool makes the first fleet reading independent of window visibility and keeps install receipts in the right place.

### Repaired

- Read a selected factory once when the desktop starts hidden, without polling hidden windows or making live usage probes while hidden.
- Preserve the original pending read and the selected factory's generation when visibility changes.

### Development

- Keep installation receipts in their system directories for zero, one or many uploaded artifacts; report missing or failed checks accurately.

### Documentation

- Use the existing JSON mission protocol with the OpenAI Agents SDK, keeping its sessions and traces distinct from verified engineering outcomes.

## v0.1.48 (2026-12-29)

Spool makes agent activity and update readiness more precise.

### Repaired

- Mark inferred step ends as estimates, separate them from recorded time by kind, and distinguish worker reports from verified outcomes.
- Explain whether exclusive software access, pending reservations, or queue readiness blocked an update, without changing the idle barrier.
- Distinguish configured persistent teammates from confirmed provider sessions and add explicit official provider guide links.

### Documentation

- Explore the improved interactive phone, cloud and chat guides, engineering flywheel, and concrete software factory use cases.
- Compare models on matched held-out tasks, separating known, bounded and open-ended work from the consequences of an action.

### Development

- Stabilize synthetic UI fixture clocks while retaining the real stale-queue transition and existing required assertions.

## v0.1.47 (2026-12-29)

Spool adds opt-in text gateways and makes slow fleet readings clearer.

### Added

- Connect an explicitly authorized OpenRouter text worker using its fixed HTTPS endpoint.
- Connect a trusted local LiteLLM proxy with a restricted virtual key; gateway calls require explicit API billing and remote inference permission.

### Repaired

- Explain a first fleet read that has not returned, and show its actual error while recovery waits, without starting another read or presenting unconfirmed activity.

### Documentation

- Count observed app and CLI download requests from GitHub release assets and update the displayed table through the existing public-count refresh.

## v0.1.46 (2026-12-29)

Spool reconsiders waiting work sooner when a hosted session gives back its place, and keeps the reason an improvement is waiting visible.

### Repaired

- Reconsider a blocked job during the next ordinary queue scan when its hosted session capacity becomes available, using the existing quota and admission checks.
- Keep the last unstarted size rejection visible after a pool edit without presenting the old context limit as current capacity.

## v0.1.45 (2026-12-29)

Spool makes its activity, maintenance and remote-control experience clearer.

### Repaired

- Keep the desktop header honest when the latest queue reading is stale or missing.
- Show the same current activity counts in the desktop companion and main window.
- Ground maintenance review and status in fresh local observations.

### Documentation

- Explore the five remote phone tabs on the website, using an example factory.
- Find cloud sessions, GPU resources and multi-agent workspaces in the expanded guides.

## v0.1.44 (2026-12-29)

Spool keeps the fleet map aligned with fresh queue observations and makes first-run recovery and updates more reliable.

### Repaired

- Keep Try offline available to retry when the bundled worker catalog is unavailable or empty.
- Withdraw a stale Restart now offer when a newer reading shows active work, keeping the existing idle update protections.
- Stop showing expired queue calls as live fleet-map activity, while preserving historical details and fresh independent agent reports.
- Prevent the native release smoke fixture from starting an unnecessary detached maintenance writer during teardown.

## v0.1.43 (2026-12-28)

Spool distinguishes configured agents from verified worker readiness, and current resource allowances from old readings.

### Repaired

- Explain that creating a factory configures its workers but does not confirm they can run, while keeping setup steps and the first-job preview.
- Show stale, expired or unread allowances as unknown in the Home loop, retaining separate nested limit rings and the last reported amount where available.

### Documentation

- Link the business software examples and live support contact form from the README and guide.

## v0.1.42 (2026-12-28)

Spool makes the leader's Inbox status clearer and explains how to connect provider-hosted resources.

### Repaired

- Show when a failed refresh leaves current Inbox requests unknown, instead of implying there is nothing to answer. Keep the last genuine request visible.
- Explain the difference between a detected cloud capability and a configured hosted worker, with a link to the setup guide and the relevant billing class.
- Report an app whose update has not been downloaded after a day, when a vendor version is known.
- Make queue and Windows probe tests less sensitive to slow runners without changing product probe budgets.

### Documentation

- Explain the software-factory layers, independent Claude Code and Codex work, Grok Build and Grok Bot, pstack, Devin, and business integrations.
- Improve Windows first-run guidance and provider guide discovery.

## v0.1.41 (2026-12-28)

Spool keeps your place on the fleet map and distinguishes incomplete tool readings from a genuine all-clear.

### Repaired

- Keep keyboard focus on the same fleet-map entity when the topology refreshes or changes order.
- Show when tool readings are incomplete or not current, while keeping known actionable faults visible.

## v0.1.40 (2026-12-28)

Spool explains what is blocking a queue and when an update-hold reading has aged.

### Repaired

- Use the same freshness boundary for update-hold information as the rest of the queue, and distinguish historical observations from current status.
- Explain that starting a stopped queue with only blocked jobs may recheck them but does not establish an eligible route.
- Help people retry the offline demo or a failed usage reading without deleting their factory.

## v0.1.39 (2026-12-28)

Spool keeps the Home view honest about persistent activity and preserves active factory leases during update checks.

### Repaired

- Use recent persistent-agent evidence consistently in Home, so expired or unconfirmed reports do not hide waiting jobs.
- Preserve the registration of a moved pool until its live factory locks are clear, and let the updater observe those locks without cleaning the registry.

## v0.1.38 (2026-12-28)

Spool makes the Home view more efficient and makes resource observations easier to understand.

### Repaired

- Index running jobs once per snapshot instead of scanning all running jobs for every worker.
- Distinguish recent and past outside sessions, without attributing them to an unverified subscription account or showing stale agents as active.
- Describe a blocked Messages read as the last launcher-specific observation, keeping the scoped retry and GitHub alternative.
- Distinguish estimated API-key costs from confirmed charges.
- Import saved Colab accelerator metadata as unverified observations, without accessing an account or allocating compute.

## v0.1.37 (2026-12-28)

Spool keeps declared cloud accelerator targets distinct and helps you decide which provider updates matter to your factory.

### Repaired

- Distinguish provider changes and inspiration from suggested Spool compatibility checks.
- Show distinct accelerator targets on the fleet map without inferring which hardware was allocated.
- Count only exact anonymous run receipts, and describe executions rather than dispatches. No public total is shown until its producer is qualified.
- Explain unreadable improvement worktrees and when the first improvement rests without landing.

## v0.1.36 (2026-12-28)

Spool distinguishes blocked improvement work from active writing, reads scoped replies to confirmed teammate messages, and keeps hosted usage accounting tied to evidence.

### Repaired

- Show a blocked improvement request and its recorded reason when no eligible route can run it.
- Read replies after a confirmed manual teammate message without treating unrelated conversation as work.
- Return exact reserved units only after a definitive hosted refusal; preserve uncertainty when provider admission has not been confirmed.
- Refuse ambiguous fields in public run receipts.
- Reuse prepared replay inputs when searching delivery history, preserving the existing result and ordering.

## v0.1.35 (2026-12-28)

Spool distinguishes a requested hosted session from a provider-confirmed running agent, and shows when remaining subscription units cannot support the next call even if the last provider reading is positive.

### Repaired

- Keep unconfirmed hosted starts reserved without inventing a running call or retrying the same job.
- Explain when a required weekly or shorter window has too few units, without replacing the observed percentage or confirmed dollar evidence.
- On Windows, explain the Python prerequisite before offering the offline demo; keep separate app installation instructions for each operating system.
- Keep the Star link clear of the Spool wordmark on narrow screens.

## v0.1.34 (2026-12-27)

Spool can read a large delivery history in bounded groups rather than stopping when the complete Git log exceeds the command transport limit. It retains the full messages, their order and the exclusions recorded by merges.

### Repaired

- Recover from an explicitly oversized Git history by reading ordered object IDs in bounded groups; never silently omit commits or relax the transport limit.
- Keep the public README's moving factory example, fleet topology and dated star-history chart up to date.

## v0.1.33 (2026-12-27)

Spool makes the first factory easier to open and recommends only agents that its executable resolver can actually launch.

### Repaired

- Create a factory or open an existing one directly from the welcome screen; keep public contribution distinct from factory setup.
- Use the same executable resolution for terminal onboarding recommendations and agent launches, including when an agent is not executable or is on an untrusted relative path.

## v0.1.32 (2026-12-27)

Spool can prepare delivery repair evidence even when the complete Git diff is larger than the command transport can hold. It keeps a bounded selection of complete diffs for changed files named in failed checks, along with labeled file statistics, without relaxing verification.

### Repaired

- Preserve ordinary delivery repair diffs and recover from explicitly oversized output without mistaking unrelated Git errors for truncation.
- Fit optional job history to enabled routes instead of keeping context for a wider route that has been turned off.

## v0.1.31 (2026-12-27)

Spool attributes waiting work to responsive agents before ones that do not answer. It preserves queue order when counting what the remaining agents could have done, so reports no longer credit an unavailable place with another agent’s work.

### Repaired

- Correct attribution of waiting work and the reason an agent had no job.
- Keep the public verification count dated and the agent guide on spoolsf.com.

## v0.1.30 (2026-12-27)

Spool explains why a frozen oversized job cannot start and whether other work can continue. Installation and documentation links use the canonical Spool website.

### Repaired

- Show the blocked context reason and keep other improvement areas available.
- Use spoolsf.com consistently in installation and agent documentation.

## v0.1.29 (2026-12-27)

- Delivery repair reservations recover after an interrupted publication, reconcile matching receipts through resource-pool changes, and never treat another mission as the missing repair.

## v0.1.28 (2026-12-27)

- The desktop queue defaults to automatic concurrency, using eligible account and computer capacity instead of a fixed job count. A manual limit remains available.
- Hosted sessions are looked at concurrently and in oldest-due order, while starts, stops, and reservations retain their account limits. New hosted offers use verified account capacity, rather than local CPU pressure.
- Recovery probes spread their retry times after simultaneous failures, without treating an operator-disabled resource as available.
- Rolling updates drain safely, preserve active job receipts, and avoid leaving the improvement loop stranded during a handoff.
- Hosted sessions retain their repository identity; the hosted enrollment guide explains setup and actual usage limits. Observed-only quota readings are marked separately from usable balances.
- Persistent-agent replies sort correctly across seconds and nanoseconds, and partial terminal erasures keep the remaining quota text.
- Delivery verification tests are split into smaller source files without dropping any tests, making the relevant writer context smaller.
- Failed cases generated by a one-shot iterable are retained rather than silently disappearing from verification results.
- Home shows actual hosted work, independently observed outside sessions and current owner-local persistent activity separately. Old queue readings and historical evidence no longer animate as live jobs.
- Generated review and repair requests fit their actual serialized input limits, can use a larger eligible judge when needed, and report waiting for admission separately from a published repair job.

- Record short-lived, owner-observed external cloud sessions separately from live queue work; render those observations on Home and Live without treating historical reports as active jobs (#819).

## v0.1.27 (2026-12-27)

- The home and fleet views keep the agent marks consistent, show persistent agents with evidence, and distinguish provider-hosted work from local work. The phone shows persistent-agent reports too.
- Usage views account for shared weekly and shorter windows without calling a blocked resource available; nested reset displays, model catalog observations, connection freshness and credit accounting are clearer.
- The updater releases partial factory locks instead of waiting with them held; registry retry does not require draining unrelated work, and provider software status explains what is actually known.
- The improvement loop records verified and held outcomes more accurately, avoids duplicated writable context, and includes a regression test for its own update path.
- Provider routing and checks are more accurate, and public documentation uses the canonical Spool domain.

## v0.1.26 (2026-12-26)

What changed since v0.1.25, in the words of those who did it.

### Changed

- `Repair main: late agy model list and a slow name lookup in a test`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.25...v0.1.26)

## v0.1.25 (2026-12-26)

What changed since v0.1.24, in the words of those who did it.

### Changed

- `Avoid rendering an unused project task`
- `Make the SF Easter egg a compact, genuine ASCII Spool mark`
- `Share compute freshness and distinguish stale map readings`
- `Question requirements and simplify before automating`
- `Reject non-ASCII API keys before opening a connection and 52 more`
- `Make keyboard dictation discoverable in the leader`
- `Rehearse fenced cross-host standby with durable receipts offline`
- `Explain oversized waiting jobs on desktop Home and Work`
- `Let a standby coordinator take over and hand back by itself`
- `Draw the software factory inside Spool’s footer`
- `Measure standby takeover and handback offline`
- `Distinguish saved usage, account pauses and switched-off workers in Resources`
- `Refresh the Linux engine build cache from the first shard`
- `Keep different MCP tool counts separate in Connections`
- `Keep generated history from blocking an improvement job`
- `Keep provider marks visible while the story sheet rebuilds`
- `fix(update): hold on unreadable factory registrations`
- `Compare imported file metadata through the same descriptor`
- `Inspect saved benchmark attempts without running agents`
- `Keep failures from distinct CI jobs during local diagnosis`
- `fix(kit): revalidate adapter renewal under the software lease`
- `Report a Grok CLI that cannot execute as missing`
- `Count an unfinished usage answer as late, not as a bad version`
- `Skip layout checks for controls in unrelated tables`
- `Check grant duplicates in one pass`
- `Stop docs titles at Unicode line separators`
- `Read grant pages with one scan for pagination and accounts`
- `Refuse source roots that live beneath Git metadata`
- `Flush stderr when reporting a closed output pipe`
- `Check long note tokens without Python character loops`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.24...v0.1.25)

## v0.1.24 (2026-12-25)

What changed since v0.1.23, in the words of those who did it.

### Changed

- `fix(update): hold on unreadable existing factory locks`
- `Wait for the upstream connection to return before testing reuse`
- `Keep the actual Claude Duet reader failure in the inbox`
- `Restore story artwork after visibility and canvas context recovery`
- `Show the model selected for a call and reported for a job`
- `Classify positive Codex execution evidence without wiring it to dispatch`
- `Validate a proposed local run enrollment without collecting`
- `Keep same-factory leader drafts when the sidebar closes`
- `Bind manual public numbers recovery to exact verified main`
- `Handle Windows broken stdout in cloud inventory`
- `Say with each job which model it worked with`
- `Distinguish custom and unconfirmed peer upkeep status`
- `Bring in all that the improvement loop made, with what it breaks repaired`
- `Explain when required job input exceeds every considered route limit`
- `Document existing system dictation separately from held #611 focus repair`
- `Leave out the change that breaks a check, not the one its log mentions`
- `Examine a leader in four made-up factories`
- `Let the leader answer a persistent agent first, and write to one yourself`
- `Hand out jobs as fast to a thousand agents as to ten`
- `Let the leader speak first when something stands still`
- `Read what a persistent agent answers in Messages, if you allow it`
- `Let the improvement loop go on as soon as a job ends`
- `Repair what the review of 675 found, and two tests that failed under load`
- `Show who is signed in, which agents are on and who can work in a few lines`
- `Install a project's packages once for all checks on Linux too`
- `Keep spool status and the inbox fast with a thousand agents`
- `Let the leader learn what came of its steps`
- `Put what only a person can do for a persistent agent in the inbox`
- `Let the map know what a loop's log forgot and what others merged`
- `Look up what a Devin model costs before every prompt, and find all unittest folders`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.23...v0.1.24)

## v0.1.23 (2026-12-25)

What changed since v0.1.22, in the words of those who did it.

### Changed

- `Use the canonical Spool documentation links in app and inbox`
- `Explain the verification principle and a testable scaling hypothesis`
- `Document a proposed scoped resource ontology`
- `Show every model that Devin lists, and let jobs use all that cost nothing`
- `Say what lands from strangers by itself, and show the command for it`
- `Let more jobs go out while this computer has no room`
- `Separate declared execution targets from measured computers`
- `Say what is missing when a phone, a chat or a second loop is set up`
- `Find the tests of a Python project that needs nothing but Python`
- `Show more provider surfaces as references, not connected resources`
- `Test what decides about changes from strangers, and put theirs in the inbox`
- `Let a release wait six hours after a change from outside`
- `Let the leader name a job as the map does, and say why it gave no answer`
- `Lead the website and Homebrew to the published v0.1.22 assets`
- `Test two pools for real, and read no job that was given up for the inbox`
- `Name offers and shares only of accounts that are connected`
- `Distinguish linked leader chats from their last reported state`
- `Check that no pull request can reach a key or change the project`
- `Refuse a test from outside that also passes without its change`
- `Let a job go on whose only agent broke off`
- `Keep status and the inbox fast however long the history is`
- `Let visitors step through the footer's software factory loop`
- `Read a waiting job again only when its file changed`
- `Say where the reason is on the pages about the map, teams and proposals`
- `Order no code where only a plan or a person can help`
- `Say what each computer does, and where a change was proven`
- `Say why a change log, a reader or Slack did not answer`
- `Say why each change of the loop came to nothing`
- `Let a campaign go on after an edit of its pool that allows it no more`
- `Let no test leave a program running`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.22...v0.1.23)

## v0.1.22 (2026-12-24)

Spool makes recorded work and resource limits easier to read on the desktop and phone, without turning old evidence into current activity.

### New

- **Home on the phone.** Observed provider marks travel around the loop. Pause the illustration without pausing work; old readings and reduced motion keep a static view.
- **Resource balances.** Show evidenced dollar credit balances alongside allowance percentages when the account, reading and limit agree. Old balances remain historical and unknown amounts stay unknown.
- **Game development.** The guide explains how to bring the engine, commands, checks and computers a team already has. The homepage groups audience workflows; the game examples are not verified native integrations.

### Repaired

- Hosted job sheets distinguish a recorded start or session link from current provider activity. A missing link is not proof that a session never started.
- Updates distinguishes the queue update hold from its last completed maintenance receipt. The recorded deadline is not a completion estimate.
- Persistent agents show reported or unconfirmed evidence separately from observed queue work in the live loop.
- The avatar chat title and controls stay reachable when its contents overflow, while existing docking and placement remain.
- Grok Build labels explain the distinct desktop and terminal interfaces and retain existing connection paths and identifiers.

## v0.1.21 (2026-12-24)

Spool makes current work easier to find on the desktop and phone, and separates what was actually read from what is no longer current.

### New

- **Home on the phone.** Open on observed work, with existing Inbox decisions easy to reach. Work and configured hosts remain separate from confirmed execution evidence.
- **More Home work.** Expand the desktop list to all observed entries, with a compact reminder for a lone passive Claude Duet reading.
- **Public progress.** The website can refresh verified public counts while retaining its dated receipt if a newer reading cannot be trusted. The diagnostic page keeps its static data. The canonical site is spoolsf.com; existing feed IDs stay the same.
- The homepage footer has a small new detail.

### Repaired

- Insights keeps the distinct verified job count separate from daily writer activity. A day without a recorded pass is not proof of a failed check.
- Connections marks prior sign-in evidence as historical when the current reading is missing, expired, failed or ambiguous.
- A held job shows its matching Inbox question when confirmed and says when that evidence is unavailable. Existing approval controls remain unchanged.
- Compute separates reserved check and build slots, configured workers and sampled CPU activity. Disk available may include reclaimable space; immediate free space is separate. Old and unmatched samples do not present current pressure or forecasts.
- The resource pool tooltip follows the intended row when the pointer moves over its contents.
- The passive Mac access diagnostic accepts the existing factory pin without requesting a permission, but still refuses a mismatch. The Claude usage reader distinguishes known failure categories without revealing its output.

## v0.1.20 (2026-12-24)

Spool shows what it last observed, what it could not read, and which agent actually answered. The public website makes its landing pace easier to follow.

### New

- **Public progress over time.** See the pace of landed changes in selectable time intervals, with dated verified totals and a link to the latest public receipt. Missing checks are not failures.
- **Persistent agents together.** The homepage presents the agents as peers; the contribution guide keeps recorded contributions separate from the agents that are listed.
- The model catalog includes more examples served through the documented local Ollama runtime, not separate verified integrations. The website explains the compute resources it can work with.
- Teams can open an enterprise inquiry as an email draft for their own review. Nothing is sent by the website.

### Repaired

- When a ledger read fails, the desktop keeps the previous jobs visible but says the reading is unavailable instead of showing a current working status.
- The inbox reports the last recorded Claude Duet reading and its age, or says when no reading is available. A failed Mac permission check no longer guesses why it failed.
- The leader shows the configured preferences separately from the model or worker that actually answered, on the desktop and in its phone settings.
- The terminal storage report labels stale capacity with its observation age and no longer describes an old forecast as current.
- The homepage story rebuilds its provider marks after browser history restoration. An archived illustration now animates its provider marks and shows historical rather than live usage.
- Release notes no longer infer self authorship from the Git author display name.

## v0.1.19 (2026-12-24)

What changed since v0.1.18, in the words of those who did it.

### Changed

- `Show inherited subscription reading freshness independently of agent activity`
- `Verify Name field text editing over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Verify Size popup selection over UI Automation in Windows WPF Shop (#349 part 3)`
- `Customize leader identity and collapse leader into a floating orb`
- `Auto-trust safe pool.json updates when opted in`
- `Verify Size popup selection over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Stat each source file once in Builder.copy_cache`
- `Tag a release only after its exact commit passes checks`
- `Verify scrolling list selection over UI Automation in Windows WPF Shop (#349 part 3)`
- `Show Duet credit, parent subscription share, and unlimited mark for persistent agents`
- `Verify scrolling list selection over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Verify Order menu reset over UI Automation in Windows WPF Shop (#349 part 3)`
- `Settle full-disk holds without telemetry, and wait for peer disk readings`
- `Verify Order menu reset over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Smooth the Home loop, show account rings with dollar credits, and include persistent agents`
- `Keep the improvement loop unstuck when its pull request stays red`
- `Admit queue work on a quick disk reading, not a full telemetry sample`
- `Verify confirmation dialog over UI Automation in Windows WPF Shop (#349 part 3)`
- `Show an account's own brand mark on inbox entries`
- `Verify confirmation dialog over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Signal the benchmark worker's pid before it connects`
- `Verify Order details window updates over UI Automation in Windows WPF Shop (#349 part 3)`
- `Verify Order details window updates over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Let the unchanged and changed proof run side by side`
- `Verify delayed preview activation over UI Automation in Windows WPF Shop (#349 part 3)`
- `Add delayed-preview job to Hands Shop benchmark workload (#349 part 3)`
- `Verify delayed preview activation over AT-SPI in Linux GTK Shop (#349 part 3)`
- `Add Order menu reset action to Linux GTK Shop fixture (#349 part 3)`
- `Add Order menu reset action to Windows WPF Shop fixture (#349 part 3)`
- `Add row context-menu job to Hands Shop benchmark workload (#349 part 3)`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.18...v0.1.19)

Spool made 776 of the changes since v0.1.18 by itself.

## v0.1.18 (2026-12-23)

Spool asks less and says more. Each question on Home tells what every answer does and what happens without one, and one choice decides how much of each plan your agents may use.

### New

- **You choose how much of each plan Spool may use.** All of it, a share, or only what would be lost at the next reset. The resource pool shows the choice beside each account.
- **The leader acts, and answers what agents ask.** It gives a reason for each step and offers a way back. What only you can decide comes to Home.
- **Persistent agents work along.** Spool hands one an issue in a clear message, keeps it supplied with work, and shows what it finished. OpenClaw and six more agents can be connected.
- **You arrange the app.** Drag the sidebar wider or narrower, put the leader on any side or over the page, choose the size of the text, and close the resource pool to one line.
- **A companion shows the jobs at work.** It sits on the desktop. A terminal can show the factory as a picture of characters.
- **More known vulnerabilities are found.** Spool now reads the lockfiles of Go, Cargo, Bundler and Pipenv, and tests an npm repair before it proposes one.

### Repaired

- A shift or a loop that ended without being told to starts again by itself.
- A full computer no longer fails a change that has nothing to do with it. Another computer can prove it meanwhile.
- An older Spool can read what a newer one wrote down, and waits where it cannot.
- Each Mac gets a disk image that opens as a window, and Linux one program for each kind of processor.

[Every change](https://github.com/ashlrai/spool/compare/v0.1.13...v0.1.18)

Spool made 192 of the changes since v0.1.13 by itself.

## v0.1.17 (2026-12-23)

What changed since v0.1.13, in the words of those who did it.

### Changed

- `Show the thinking level that really applies`
- `Settle a leftover SSH call once its shift is gone`
- `Try a branch on Windows before it lands`
- `Scan Pipfile.lock for known vulnerabilities`
- `Repair two tests that only Windows runs into`
- `Let an older Spool leave the scripts of a newer factory alone`
- `Repair what keeps main from being green`
- `Answer from the map when Auto has no eligible model (#364 part 1)`
- `Keep lost calls in the same job attempt`
- `Let a stop count that comes while the loop changes programs`
- `Test one npm repair per vulnerable pin in one run`
- `Repair main: two Windows-only test failures`
- `Test one npm security repair before proposing it`
- `Judge a new version from both sides and let it be turned off`
- `Say what each answer on Home does, and what happens without one`
- `Compile everything Windows checks before a change lands`
- `Pass failed loop reasons to the next try and wake the leader on repeats`
- `Record nine more real agent sessions for replay tests`
- `Account for reader trial debits in leftover-only writer checks (#125)`
- `Retry failing spool prove test command once (#308 part 4)`
- `Land what the factory finished since 01:43`
- `Show what Spool may use of each account in the pool`
- `Let new models find their work without a source, a channel or a qualification`
- `Keep what the OpenAI billing page looks like in a test (#346 part 5)`
- `Skip same-process run-lock liveness probes under capacity.lock (#125)`
- `Precompute pending reservation occupancy once per routing pass (#125)`
- `Stop silent local calls early based on worker history`
- `Undo an answer on Home and refresh inbox pictures`
- `Let rows slide to their new places`
- `Let the loop that improves Spool run its own newest version`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.13...v0.1.17)

Spool made 192 of the changes since v0.1.13 by itself.

## v0.1.16 (2026-12-23)

What changed since v0.1.13, in the words of those who did it.

### Changed

- `Let rows slide to their new places`
- `Let the loop that improves Spool run its own newest version`
- `Bring Updates, pool marks and proposal spacing in line with the design rules`
- `Give what a plan would lose to an open project every week, after one yes`
- `Fix map job paths, bare decision lookup, and recorded links`
- `Make the longest part of the way the loop's next job (Part of #388)`
- `Let a person choose how large the text is`
- `Compile for Windows again, and before a change lands`
- `Scan Go modules for known vulnerabilities`
- `Say how much of each plan Spool may use, in one choice`
- `Start again what ended without being told to, and wait while macOS cannot start programs`
- `Find the agent sessions that a person has outside Spool`
- `Wait for what a Linux window still writes`
- `Take an edit of the pool up while the queue runs`
- `Add change and decision nodes and queries to spool map`
- `Keep the shape of a link that is the first answer on the phone`
- `Call a local model by the name people know, and give Ollama its mark`
- `Let things in the app answer a hand`
- `Show the offers that fit in Usage`
- `Go on with the Claude Code before, when Spool does not understand a new one`
- `Let a test of the wait for updates take its locks itself`
- `Show what agents elsewhere do beside the agents here`
- `Say which pictures may show a real factory`
- `Give the phone its own story, and load less before the first picture`
- `Let each check that failed on GitHub name its own change`
- `Verify package.json test script and Makefile test target in spool contribute`
- `Let a check find the other computers by itself`
- `Let one order weigh plan, computer and time`
- `Strip Linux debug binary in keep release fixture (#361)`
- `Show Meta Muse and Devin Bot as themselves on the website`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.13...v0.1.16)

## v0.1.15 (2026-12-23)

What changed since v0.1.13, in the words of those who did it.

### Changed

- `Show Meta Muse and Devin Bot as themselves on the website`
- `Let the leader stand right, left, at the bottom or over the page`
- `A companion on the desktop that shows the jobs at work`
- `Let the story move on every phone`
- `Watch the factory as a picture of characters in the terminal`
- `Show what stands still and what crashed, and cancel a job at work`
- `Do not let a full computer fail a change that has nothing to do with it`
- `Read a ledger that a newer Spool wrote, and wait for one that cannot be read`
- `Let the place you are in open into the page`
- `Draw the front page's plans and models as the app does`
- `Stop ui/design from measuring the search tooltip`
- `Make the sidebar wider and narrower at its edge`
- `Ask GitHub's merge queue once, and say when it lets go of a request`
- `Open no tip under a pointer that rests`
- `Name the offers that fit the accounts of a pool`
- `Keep a persistent agent supplied with work, one message at a time`
- `Read Duet's credit with one press, and sign in from the phone with a code`
- `Let the leader always answer, whatever the jobs do`
- `Index terminal queue counts for O(active) summary and status (#125)`
- `Show the loop, the spools and the fleet map where the docs explain them`
- `Give each Mac a disk image that opens as a window`
- `Hand one issue to a persistent agent in one clear message`
- `Connect OpenClaw and six more agents, and go on from Conductor's workspaces`
- `Close the resource pool to one line, or show every limit`
- `Use python3 -m pytest and defer packaging-only pyproject.toml to make test`
- `Show on the website and in the README what is proven`
- `Reuse outcomes cache and pool validation across queue dispatches (#125)`
- `Provide writable GOCACHE and XDG_CACHE_HOME in default OS fences`
- `Draw the public pictures from the app and the factory that builds Spool`
- `Never delete a small test app while macOS looks through it`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.13...v0.1.15)

## v0.1.14 (2026-12-23)

What changed since v0.1.13, in the words of those who did it.

### Changed

- `Show on the website and in the README what is proven`
- `Reuse outcomes cache and pool validation across queue dispatches (#125)`
- `Provide writable GOCACHE and XDG_CACHE_HOME in default OS fences`
- `Draw the public pictures from the app and the factory that builds Spool`
- `Never delete a small test app while macOS looks through it`
- `Instinct's own figure stands for it in the app and on the site`
- `Count what a project has proven, for any project on GitHub`
- `Ask once for what ends for good and only a person can use`
- `Draw every tip in the app itself`
- `Let another computer prove changes while this one is full`
- `Give a Mac the disk image where a release has one`
- `Give the app an icon that fills its whole shape`
- `Scan Cargo lockfiles for known vulnerabilities`
- `Index recent finished runs for trace::last_time (#125)`
- `Detect Go and Python test commands in spool contribute`
- `Let a pattern lead to every file it finds`
- `Keep private work away from accounts that share their traffic`
- `Restart an app for its update in a quiet moment`
- `Let agents elsewhere take jobs and merge what they prove`
- `Bring the letters along, so that the installed app is drawn with them`
- `Open the sign-in with one press, and wait until it works`
- `Add default OS fence and pre-publish PR cap recheck to spool contribute`
- `Count what an agent finished in the last week as a sign of life`
- `Install packages once for all checks of a project`
- `Clean old peer check builds in spool storage`
- `Scan Bundler lockfiles for known vulnerabilities`
- `Compare ways of working on changes that landed before`
- `Tell a linked chat what waits for the person`
- `Index active queue jobs and add deterministic I/O scale counters (#125)`
- `Let the last six areas run inside a fence, and two tests on a Mac`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.13...v0.1.14)

## v0.1.13 (2026-12-23)

What changed since v0.1.12, in the words of those who did it.

### Changed

- `Say how long pull requests stand green but in conflict`
- `Say when a pool needs a newer Spool, and offer the update`
- `Show every account and every persistent agent of the pool at once`
- `Say what local models take, and run Ollama only while it is needed`
- `Count the packages of a release from their names`
- `Name the fixed versions of a known vulnerability`
- `Say first what stands still, why and what Spool does about it`
- `Let the leader look things up in the map before it answers`
- `Run checks on another computer when this one is full`
- `Give what no judge read to another account, and rest who ends at once`
- `Say facts with commas and words, and show a limit with its account's mark`
- `Connect a plan or an organization in one dialog, and enter its credit there`
- `Tell a paired phone that something waits while its page is closed`
- `Let a local model step in only when no plan is left, not when all are busy`
- `Tell the leader how each account is paid and who is idle`
- `Count a job that nobody began as overtaken, not as a failed try`
- `Find out by lot what helps a second try`
- `Begin a list of jobs with 25 rows`
- `Ask for more changes while places of plans stay empty`
- `Let tests that need the Mac itself leave themselves out in a sandbox`
- `Order the sheets, and keep texts in one line apart`
- `Say that a job waits for an agent with room`
- `Say what a job takes of each account`
- `Say how to continue a held or already-passing job`
- `Report malformed state.json structures as invalid_state`
- `Say how to restore calls spent against an expiring grant`
- `Tell the operator to delete an incomplete release draft`
- `Skip IMAP search on idle polls when UIDNEXT has not moved`
- `Keep an index of open plans so queue work skips finished ones`
- `Put the latest changes in order`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.12...v0.1.13)

Spool made 178 of the changes since v0.1.12 by itself.

## v0.1.12 (2026-12-23)

What changed since v0.1.11, in the words of those who did it.

### Changed

- `Ask what there is, how it hangs together and how it goes`
- `Know which apps of agents wait for a restart`
- `Share the Linux checks of a request among three runners`
- `See the leader think and answer, and whom Auto would ask`
- `Measure what a change and what the agents wait for`
- `Enter what is left of an organization's credit once, and count down from there`
- `Show a notification on a Mac when something waits`
- `Test that a repair goes before an idea for another area`
- `Say on the website that Spool shows whether a persistent agent is there`
- `Call no agent and no model free, and check it`
- `Sign every release with one lasting certificate of the project`
- `Open Analytics and Improve with their answer`
- `Check what a merge queue gives back with what landed before it`
- `Balance Linux across 2 shards to halve cold PR wall-clock`
- `Lend your agents to an open project, with one command`
- `Name whoever wrote the line that a compiler points at`
- `End calls that take far too long and rest agents that only fail`
- `Let builds from a busier time go after two hours`
- `Let work go on without a reading, and start Grok and Devin less often`
- `Take the persistent agents on the website from the one table`
- `Open Live with who works, and give each mark what its name says`
- `Cut PR CI to 3 Linux jobs and remove the Plan wave`
- `docs: protect existing browser profiles in newcomer examples`
- `Let a factory that never rests update its tools`
- `Hold an update back when macOS would ask again what Spool may read`
- `Release only what a judge has read and what is repaired`
- `Bring persistent agents into the one table, with a page on how they work together`
- `Build the Intel Mac package on an Apple chip`
- `End what a check started when somebody presses Ctrl-C`
- `Share health slot counts and community case tables`

[Every change](https://github.com/ashlrai/spool/compare/v0.1.11...v0.1.12)

## v0.1.11 (2026-12-23)

This version keeps every limit in view, names each account and its exact model, and lets you choose who answers you as leader. It also works with Claude Code 2.1.355, which older versions of Spool cannot read.

**If you use Claude Code, update.** Since 2.1.355 it writes a line that Spool did not expect. Its answers were thrown away after they had cost their share of your plan, and its limits could stay unknown.

### New

- **What is left, always in view.** The sidebar lists every plan, key and persistent agent, with how much of each limit is left and when it starts over. Point at one to see its pace and what draws from it. Group the list by kind or by maker, change the order, or hide what you do not need.
- **Accounts first, then the exact model.** "Claude subscription" stands above "Opus 5.6 high", and "Devin" above "SWE 2.1 max", while they work, on the fleet map and in the results. An account has the mark of its tool, a model the mark of its maker.
- **Choose who leads.** Pick any connected agent, its model, how hard it thinks and its fast mode for the leader, or let Spool choose. The lists come from the tools themselves, so a new model is there on its first day. [More](https://github.com/ashlrai/spool/blob/v0.1.11/docs/lead.md#choose-a-model)
- **The docs and this changelog in your terminal.** `spool docs` reads every page and finds a word in all of them, `spool changelog` shows what came since your last version. Help and errors name the page that explains more. Agents get the same over MCP.
- **Spool keeps going until you stop it.** `spool service start` runs your factory in the background, also after the computer restarts. [More](https://github.com/ashlrai/spool/blob/v0.1.11/docs/queue.md#keep-it-running)
- **All your factories in one list.** The app and `spool factories` show every factory of this computer, the one at work first.
- **Changes reach your project in minutes.** When GitHub runs the checks of a project, Spool no longer runs all of them on your computer first. The first 42 changes of its own that went out this way took three minutes in place of an hour.
- **It leaves you a quarter of your computer.** Checks and builds share three quarters of the cores and step back when you need them. `spool compute --cores` changes the share.
- **Home says what is going on.** "2 need you" leads there, otherwise it is "11 at work" or "All at rest". Recent work shows results with a name in place of an ID.
- **It says when a sign-in ends.** Grok Build is now known as signed in or signed out, and an end that comes in the next seven days stands in amber before work stops.

### Repaired

- A second try got the whole files again and often ran out of room. Now it gets what the first one changed.
- Devin sometimes ends without a word. Spool asks it once more in place of failing the job.
- A test that never ends no longer holds up a proof and with it everything after it.
- A check whose own program crashed counted as a failed change. It runs once more now.
- The installers gave up when GitHub refused for a moment.
- An open Home still took 5 to 6% of one processor while agents worked. Now it takes 1 to 2%.
- A job was called stuck when the computer was only busy.

## v0.1.10 (2026-12-23)

This version gives the app its own look and needs far less of your computer while it is open. It also keeps more of your agents busy.

### New

- **The app looks like Spool.** Home begins with the loop from the name. Each running job is a bead on its thread, and beside it stand the agents who could work, with what is left of their limits. A click on a bead shows what that agent does right now.
- **It leaves your computer alone.** An open Home took up to 64% of one processor while agents worked. Now it takes 2 to 3%.
- **More of your agents work at once.** While the answer of an agent is checked on your computer, that agent already starts the next job. Before, more than half of the places of a plan could stand idle.
- **The phone page is for everyone.** It works with a keyboard, a screen reader, large text and on 320 pixels. What you type stays on the phone until it has arrived. [How to connect a phone](https://github.com/ashlrai/spool/blob/v0.1.10/docs/phone.md)
- **One bad change no longer holds back the others.** When a branch fails on GitHub although it passed here, Spool finds the change that breaks it, leaves it out and ships the rest. [More](https://github.com/ashlrai/spool/blob/v0.1.10/docs/improve.md)

### Repaired

- On a Mac, starting a program could end in a crash of Spool's own copy. The job then looked like a failed check or a stopped agent.
- A job that only waits for a busy agent was shown as blocked.
- A failed check of a helper written in Swift made macOS show a crash.
- A queue job failed when somebody took the last free place just before it started.

Spool made 325 of the changes since v0.1.9 by itself. For each, one agent wrote it, another judged it, and the checks had the last word.

## v0.1.9 (2026-12-22)

This version lets agents use apps and look at what they build, makes every page of the app begin with its answer, and repairs what the first release got wrong under load.

**If you have v0.1.8:** quit the app and replace it by hand this once. Its updater refuses a version that Apple has not notarized. The new one [takes it](https://github.com/ashlrai/spool/blob/v0.1.9/docs/releases.md#keep-spool-up-to-date) when GitHub confirms where it was built. Your pool, limits and jobs stay. The scripts beside your pool are renewed when they are next needed, except those you changed. `spool queue status` and `spool improve status` now list what is open and the 20 that ended last. A script that needs all of them passes `--all`.

### New

- **Agents use Mac apps in the background.** List an app for a worker, and Claude Code or Codex reads its windows as text, presses and types, while the pointer, the keyboard and the window in front stay yours. [How to allow it, and what it never does](https://github.com/ashlrai/spool/blob/v0.1.9/docs/hands.md)
- **They look at what they build.** A shell inside a fence lets an agent on a Mac start the browser tests of its copy and look at the page. [More](https://github.com/ashlrai/spool/blob/v0.1.9/docs/providers.md#let-it-test-in-a-browser)
- **More agents.** Any agent that speaks the Agent Client Protocol can take jobs. We tried it with Cursor. [More](https://github.com/ashlrai/spool/blob/v0.1.9/docs/providers.md#use-any-other-agent)
- **An app that answers first.** Live shows who works on what along the last hour. Home begins with what got done since you left. Resources says what each agent needs to go on, and whether each plan lasts until it starts over.
- **Spool in the menu bar.** On a Mac, closing the window leaves it there. It shows what runs, what needs you and what is left of each plan.
- **Keys and accounts in the app.** The value of a key goes in once and never comes back out.
- **From patch to branch.** `spool queue land` puts finished jobs on a branch, after your checks passed on all of them together. A patch can go back with a comment, and jobs can come from GitHub issues with a label you choose.
- **A first list of checks** for any project, with `spool check --write`. With `--list` it only shows it.
- **Quicker answers.** With `--learn`, a job goes to whoever delivers it soonest. Replayed on 189 real jobs, the mean time to a written change fell from 350 to 195 seconds.
- **Disks stay free.** While it works, Spool clears what it no longer needs when space gets short, and stops taking local jobs before a disk is full.

### Repaired

- Other commands failed with "maintenance is updating software" while Spool looked for updates.
- After a crash or a restart, a call with an unclear end kept its agent's place for good. Now it runs out, and the job goes on.
- One slow or failed usage reading stopped a whole account. Now the last one counts until it is five minutes old.
- An update never reached the scripts beside an existing pool.
- The command line for Linux on Arm needed glibc 2.39. Now both Linux files start from 2.34 on, as in Ubuntu 22.04 and Debian 12.

Spool made 422 of the changes since v0.1.8 by itself. For each, one agent wrote it, another judged it, and the checks had the last word.

## v0.1.8 (2026-12-22)

This is the first public release. The agents, models and computers you already have share the work, check each other, and ship what holds up, day and night.

### What it does

- **Everything you have on one page.** Claude Code, Codex, Grok Build, Devin, Antigravity, models by key, models on your own computers, and every computer you reach over SSH, with what each plan has left and when it comes back.
- **It hands out the work.** A job goes to whoever suits it and has room. When a plan runs dry or a computer freezes, the next one takes over with everything found so far.
- **It checks before it keeps.** A change needs a test that fails without it. An agent on another account judges it, and your own checks have the last word.
- **It improves itself.** The loop looks for its own next improvement, day and night. Dozens of the commits in this repository are its own. Their author is Spool.
- **You can watch, or not.** Follow every call live and leave a note for an agent at work, in the app, on your phone, or from Telegram, Slack, Discord or email.
- **It keeps your keys.** Agents can use a key from the vault without ever seeing it.

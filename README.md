# Spool

**Give your coding agents a shared queue, a budget and a test to pass.**

Spool coordinates work across local models, subscriptions, promotional
credits and other computers. Start with one writer or ask several readers
to investigate in parallel. Spool checks the proposed files in a fresh
directory and returns a patch. Your checkout stays unchanged.

Use the Rust CLI, the desktop app or an agent over stdio. The same pool
defines who can work, what each call costs and which limits overlap.

[Download Spool](https://github.com/ashlrai/spool/releases) · [Try it offline](#try-it-offline) · [Open the desktop app](desktop/README.md) · [Connect an agent](docs/team-mcp.md) · [Start a factory](examples/community/README.md#start-your-own-factory) · [Contribute a test](CONTRIBUTING.md)

[Run a pilot](docs/adoption.md) · [Join Ashlr Engineering Lab on Discord](https://discord.gg/rtBcPuDJxG)

![Spool's Agents view shows how one worker connects to its model, computer, account and allowance. A leader conversation is open alongside.](docs/images/topology.png)

*The desktop examples use synthetic accounts and readings.*

## Choose a starting point

| Goal | Where to start |
| --- | --- |
| Run locally on macOS, Linux or Windows | [Desktop setup](desktop/README.md) · [Windows CLI](docs/windows.md) · [Verified downloads](docs/releases.md) |
| Evaluate Spool with others | [Team handoff](docs/adoption.md#teams) · [Organization pilot](docs/adoption.md#organizations) · [Public sector evaluation](docs/adoption.md#government) |
| Connect a provider or another machine | [Workers](docs/providers.md) · [Local sign-ins](docs/access.md) · [SSH peers](docs/three-macs.md) · [Cloud inventory](docs/cloud-inventory.md) |
| Share project knowledge and hand work to a teammate | [Team and memory](docs/team.md) · [Agent network](docs/bus.md) · [Leader](docs/lead.md) · [Parallel replies](docs/team-work.md) |
| Use capacity before it expires | [Usage](docs/usage.md) · [All-in mode](docs/all-in.md) · [Promotional grants](docs/promotions.md) · [Free resets](docs/offers.md) |
| Watch and steer from anywhere | [Phone page](docs/phone.md) · [Telegram, Slack, Discord and email](docs/chat.md) · [Live view](docs/live.md) · [Notes to running jobs](docs/queue.md#steer-a-job-with-a-note) |
| Keep a queue moving | [Queue](docs/queue.md) · [Discovery](docs/discovery.md) · [Dependent repairs](docs/advance.md) · [Recovery](docs/protocol.md#recover-a-run) |
| Understand and improve routing | [Analytics](docs/analytics.md) · [Train a planner](training/README.md) · [Evaluate a change](docs/evaluation.md) |
| Follow upstream changes and adopt them | [What's new](docs/news.md) · [Provider updates](docs/provider-updates.md) · [Model sources](docs/model-sources.md) |
| Maintain a fleet | [Compute](docs/compute.md) · [Storage](docs/storage.md) · [Releases](docs/releases.md) |
| Build an integration | [Assistant skill](docs/agents.md) · [Agent API](docs/protocol.md) · [Integrations](docs/integrations.md) · [Design](docs/design.md) |

## Try it offline

For a quick check, [choose and verify a download](docs/releases.md#choose-a-download).
In the desktop app choose **Try offline**. With the standalone CLI run
`spool community demo` to see a small scheduling example. Both work
without an account or a model.

To try the learned router from source, use Rust 1.89+, Git and Python 3.9+.
The build downloads Rust dependencies. The demo runs offline.

```sh
git clone https://github.com/ashlrai/spool.git
cd spool
cargo install --locked --path .
spool up spool-demo
spool trace next --pool spool-demo/pool.json
spool patch spool-demo/next/mission.json --id next --pool spool-demo/pool.json
```

The final diff shows why a stage was starting early. It needs to wait for the
last prerequisite. `spool patch` uses Git to apply the diff to a temporary
copy and checks that it reproduces the verified files before printing it.
[Export a patch](docs/protocol.md#export-a-verified-patch) for a human or agent to review.

```diff
 def solve(times):
-    return min((t for t in times if t >= 0), default=0)
+    return max((t for t in times if t >= 0), default=0)
```

### What just ran?

Spool checked that each of six exercises rejects the original bug and a
plausible wrong repair. It ran two strategies on three training tasks, then
compared the learned routing table with the single-writer control on three
different tasks. Finally it loaded the selected policy for a seventh repair.

| Strategy on the three comparison tasks | Verified repairs | Dispatch units |
| --- | ---: | ---: |
| Always use the quick writer | 1/3 | 3 |
| Choose a writer or two readers and an editor by task family | 3/3 | 7 |

These are repeatable examples with rule-based Python workers. The extra
repairs cost four more calls. The sample is too small to predict live model
performance. Inspect `spool-demo/trial/report.json` for every pair and
`spool-demo/trial/active.json` for the selected routes.

## Get a team working together

Run these commands with a trusted pool. The first creates a local team.
The next two show who can participate and preview eligible project files.
None of these commands sends a message or starts a model.

```sh
spool --pool spool-demo/pool.json team init
spool --pool spool-demo/pool.json team status
spool --pool spool-demo/pool.json team project .
```

`team project .` is optional. Run it in a checkout with a [supported
instruction file](docs/team.md#review-instructions-from-a-checkout) such as
`CONTRIBUTING.md`.

For your own project, [review and share the context](docs/team.md), then
connect each assistant with [its own MCP configuration](docs/team-mcp.md).
The desktop **Agents** view shows the relationships, mailbox and delivery
receipts. A contact can receive a handoff without gaining permission to run
a job. When an approved worker answers, check its claims against the evidence.

* In **Members → MCP setup**, give an agent a local inbox. You can
  [hand off a selected Slack reply](docs/bus.md#share-one-reply-with-an-mcp-teammate)
  and follow its answer without forwarding the rest of the thread.
* To run your own workers, open a request you sent and [attach a trusted
  mission](docs/team-promote.md). Inspect the verified patch from the queue.
* To accept code from another computer, use [Code proposals](docs/proposals.md).
  Share selected files with one teammate, review their diff and run your
  checks locally. Try it offline with `python3 examples/proposals.py`.

## Put expiring capacity to work

Track multiple limits on one account across your machines. For signed-in
Codex and Google Antigravity CLIs, start with a read-only check.

```sh
spool init my-pool --track codex,agy
spool usage --table --refresh --pool my-pool/pool.json
```

The table shows provider percentages, time to reset and remaining local
units. Add `--pace` to see [which limits constrain each worker](docs/usage.md#plan-the-next-hour)
and a suggested mix for the next hour that counts shared allowances once.
Omit `--table` for JSON. No model work is started.
To enable Gemini for engineering tasks, [connect Antigravity](docs/providers.md#google-antigravity-cli).
Both short and weekly balances constrain dispatch.
Inspect [all Google model groups](docs/providers.md#inspect-all-google-model-groups)
or [confirm returned subscription capacity](docs/usage.md#confirm-returned-subscription-capacity)
when an exhausted plan regains units before reset.
[Claude Code](docs/providers.md#claude-code-with-a-weekly-plan) can also
report usage directly, including a separate weekly Fable allowance.

[Read usage in background tabs](docs/browser.md) for Grok, Claude, Duet
and organization grants. [Usage tracking](docs/usage.md) also supports GLM
Coding Plan, Claude Code status-line events, a Devin Desktop readout and
local budgets. Missing required readings block the affected routes.

Give Spool a queue of [independent repairs](docs/protocol.md#batch-independent-repairs).
It can schedule them concurrently, favor allowances that expire sooner and
wait for new capacity. Each child has a separate patch and checkpoint.

For accounts with hard provider stops, [all-in mode](docs/all-in.md)
uses the full measured allowance on queued work. If a writer explicitly
reports a quota stop, another eligible writer can pick up the same attempt
with the completed reviews and verifier feedback.

```sh
spool batch jobs.json --id overnight --all-in --live --plan
spool batch jobs.json --id overnight --all-in --live --wait-seconds 28800
```

These commands require a configured pool and a trusted job list. The second
command can use enabled subscriptions, credits and SSH peers.

## Accept work while other jobs run

Start a [persistent queue](docs/queue.md) beside your trusted pool. Add
missions from another terminal or [watch selected files](docs/watch.md).
For a self-contained offline example, try the [two-attempt repair](docs/queue.md#see-a-repair-locally).

If the first job can use any of three workers and the next two both need
A or B, the [all-in queue](docs/queue.md#how-jobs-share-the-fleet) can send
the first to C. That keeps all three busy without changing job order.
You can [generate more scheduling cases](docs/discovery.md#find-competing-jobs)
with Spool and run them against the real CLI.

```sh
spool queue add mission.json --id parser-42
spool queue work --live --learn --jobs 3 --for-seconds 3600
spool queue status parser-42
spool queue patch parser-42
```

Spool freezes each submission, skips duplicate IDs with identical inputs
and leaves uncertain calls reserved. With `--learn`, verified outcomes
can break routing ties. Add `--all-in` to authorize enabled subscriptions,
grants and SSH peers for the backlog and new arrivals. Together these
flags let Spool [learn when to switch writers](docs/queue.md#learn-when-to-switch-writers)
after a failed check, while keeping the original job budget.

## Find work automatically

[Discover independent repairs](docs/discovery.md) from trusted checks.
Spool can split a file list into small jobs or run a set of complete
multi-file missions. It reproduces failures twice and limits the total
work across restarts. Try the combined scanner and queue offline.

```sh
python3 examples/discover/prepare.py target/find-demo
cd target/find-demo
spool queue discover profile.json --id assertions --plan
spool queue work --discover profile.json --campaign assertions --jobs 2 --live --learn
```

Add `--for-seconds 3600` to accept more work for an hour. Run
`spool queue status` from the same directory to see scan counts and
charges. Add `--all-in` only in a trusted pool. It applies to the whole
queue, including jobs submitted by other producers.

Run [several campaigns together](docs/discovery.md#share-a-queue-across-campaigns)
with `--feed meters=meters/profile.json --feed teams=teams/profile.json`.
Workers can [grow a regression suite](docs/corpus.md) by submitting small
integer arrays. Trusted checks exercise real usage readers and team scheduling.
Use [automatic recovery](docs/corpus.md#run-a-bounded-recovery-pass)
to save verified cases and give a second team only the remaining failures.
The [usage boundary example](examples/discover/edges.py) derives targets
from the adapter source and tests real parsers on either side of each limit.
For a source change, [repair a Python test harness](docs/corpus.md#repair-a-python-test-harness).
Workers suggest diagnostics and timeouts. A local program builds a diff
from verified answers and checks the resulting syntax tree.

With queue history, [preview expected completion times](docs/queue.md#estimate-which-routes-can-finish-before-a-reset)
using `spool plan mission.json --forecast --all-in --live`.
Even on an empty queue, `forecast.handoff` shows [which accounts can take over](docs/queue.md#preview-a-writer-quota-stop)
if the first writer hits its limit. It counts completed reviews once.

## Build on verified changes

Give Spool [an ordered list of checks](docs/advance.md) over the same source.
It sends the first failing goal to the queue. Every passing check becomes a
regression test for the next edit. A second worker can pick up the first
worker's verified files, even on another machine.

Register a plan once. A running consumer picks it up, or you can start
one with `queue work`. You can close the submitting terminal immediately.
Export the combined diff once `plans.parser.status` is `verified`.

```sh
spool queue advance plan.json --id parser --enqueue
spool queue status
spool queue advance plan.json --id parser --patch > parser.patch
```

The [offline example](docs/advance.md#run-two-repairs-offline) repairs two
bugs in one file for two units. Repeating the plan rechecks the result
without sending the same jobs again.

## Learn from a failed check

[Replay a bug from Spool itself](examples/cycle-repair/README.md). An early
version claimed a repair when every task already passed. In the offline
example a scripted worker makes a wrong edit, gets two counterexamples from
the verifier, then corrects its own proposal. The goal stays fixed.

```sh
python3 examples/cycle-repair/prepare.py cycle-demo
cd cycle-demo
spool run mission.json --id repair --live
spool trace repair
spool patch mission.json --id repair
```

You decide which explanations a worker can see. The verifier selects from
a [mission's approved hints](docs/protocol.md#give-workers-feedback) and the
controller keeps raw check output private. Each retry consumes units.
An experiment can compare one attempt with a retry on the same worker.

## Try it with a local model

With a model already running, repeat the comparison against the quick
writer. Use one command in a fresh directory.

```sh
# Ollama
spool up my-trial --model MODEL_ID --live

# Or an OpenAI-compatible server on 127.0.0.1
spool up my-trial --model MODEL_ID --port 8000 --live
```

Use a model ID listed by the server. With `--live`, an unlisted alias or
unavailable model stops the trial before the first dispatch. Omit the flag
for servers without a model inventory.

This sends up to seven public examples to the loopback server. Confirm
that it serves the model locally. Spool scores proposed text against
the reference correction without executing the proposal. This deliberately
rejects alternative correct implementations. The example assigns one unit
to a quick call and three to a model call. The policy uses the model only
where it earned a place in training and passed the paired comparison.
Inspect `my-trial/trial/report.json` even if the follow-up fails.

## Connect your own compute

```sh
spool init spool-home
cd spool-home
spool pool
spool doctor
```

This writes an editable pool, a standalone Python adapter and a small
repair mission. All workers start disabled. With Ollama already serving
a local model, use `spool init spool-home --model MODEL_ID` in a fresh
directory with `MODEL_ID` replaced by its installed name. This enables just
that worker. Then run these commands inside the new directory.

```sh
spool doctor --live
spool plan mission.json --action ollama --live
spool run mission.json --id first --action ollama --live
spool status first
```

`spool doctor` checks the configuration and capacity ledger offline.
`--live` asks opted-in workers about prerequisites, such as whether the
configured local model is listed. The bundled probes make no inference
requests and cannot confirm sign-in or quota. For existing pools, upgrade
the worker before [enabling probes](docs/protocol.md#check-worker-availability).

* [Connect three computers](docs/three-macs.md) with two SSH readers and a
  local writer. Each machine keeps its own provider sign-in.
* [Configure providers](docs/providers.md) for Codex, Claude Code, Grok,
  Devin CLI, GLM Coding Plan, OpenAI, Anthropic, xAI, Ollama or an
  OpenAI-compatible loopback server. An arbitrary program can implement
  the same [stdin/stdout protocol](docs/protocol.md).
* [Run a series of experiments](docs/protocol.md#improve-over-multiple-rounds)
  with `spool cycle`. A winning policy becomes the next round's control.
  A rejected challenger stays on disk alongside its evidence.
* [Fine-tune MiniLM on CPU](training/README.md) using paired, locally verified
  outcomes. The optional model can propose an action. Spool checks whether
  the requested workers are eligible before dispatch.

## Operating boundary

Use trusted configurations, commands and verifiers. **A temporary directory
is not a sandbox.** A verifier that runs suggested code needs an external
sandbox for untrusted work. Send only files you intend each selected provider
to receive. Keep local run records and training outputs private.

Spool limits concurrent work and counts declared units against a shared
ledger. Provider readings can constrain dispatch. They cannot guarantee a
final bill or prevent provider-side overage fees.
Remote and subscription routes can cost money. Uncertain dispatches stay
reserved until reconciled. See [recovery](docs/protocol.md#recover-a-run).

The repair loop improves routing and returns checked candidates. You control
what gets merged or released. Run each pool under a trusted OS account.
Separate people with different access rights into separate environments.

## Contribute

Start with [the contributor guide](CONTRIBUTING.md). A useful first change is
a small failing task with an independent check and a convincing wrong answer.
See [the evaluation protocol](docs/evaluation.md) for how to compare it.

[MIT](LICENSE) · Built by [AshlrAI](https://github.com/ashlrai)

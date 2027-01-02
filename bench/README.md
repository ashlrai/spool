# Time to a useful reply

[Issue #113](https://github.com/ashlrai/spool/issues/113) asks whether new contributors to Spool get a useful answer within an hour. Run the collector from a checkout:

```sh
python3 -B bench/reply_clock.py
```

It reads public `ashlrai/spool` issues, PRs, comments and submitted reviews, plus Discussions and replies when enabled. It prints JSON and does not post, assign or change anything. It needs enough GitHub API quota to read prior activity, so a GitHub read credential in `GITHUB_TOKEN` may be needed for a larger history. GitHub's GraphQL API requires authentication when Discussions is enabled. The collector does not ask for write access or print a token. If a read or pagination fails, it exits without a partial report.

## Review what counts

Run with an explicit `--until` cutoff for a weekly report or to repeat a review. `--since` defaults to seven days before that cutoff. Both accept timestamps with a timezone. The start is included; the cutoff is not. Earlier activity is still read to avoid counting repeat contributors as new. GitHub author association and public event history are proxies for newcomer status; they do not prove who typed a message. A later edit or reopen does not restart the clock. Deleted events and earlier versions of edited text are not available in this snapshot.

1. Read the public links under `unclassified_arrival_candidates`. For a newcomer's first comment on an existing thread, record `question` if it starts a substantive request, or `not_question` otherwise. Unknown users stay unclassified. A known account with ambiguous association can be marked `newcomer` or `not_newcomer` only after checking its prior public activity. Maintainers, bots and known repeat contributors do not start the clock. Openings are counted without needing a separate question decision.
2. Read the public links under each arrival's `candidates`. Mark each `useful` or `not_useful`, oldest first. An actionable reply answers the question, gives a verified next step, or asks for one specific fact needed to proceed. An agent can give a useful answer if it identifies itself as an agent and gives the person something to do. A generic acknowledgment or progress update is not an answer. The collector excludes exact short bot acknowledgments as a separate count; broader boilerplate and weak candidates need a review decision. Self-replies and empty text are excluded. A reply with the same timestamp as the arrival is not treated as demonstrably later.
3. Record confirmed faults separately. Link an `agent ready` issue with a failing test as `failing_test_job`, or the verified repair as `repair`. Review that evidence before recording either. The fault clock starts at confirmation, not at initial arrival.

Put the decisions in a local JSON file. Use IDs from your report and public evidence links. The following is synthetic:

```json
{
  "newcomers": {"pr:example": "newcomer"},
  "questions": {"comment:example": "question"},
  "answers": {"issue:example": {"comment:ack": "not_useful", "review:answer": "useful"}},
  "faults": {
    "issue:example": {
      "confirmed_at": "2026-01-01T12:00:00Z",
      "result": {
        "kind": "repair",
        "at": "2026-01-01T14:00:00Z",
        "url": "https://github.com/ashlrai/spool/pull/999999"
      }
    }
  }
}
```

Rerun the same window with `--review FILE`. Exactly 60:00 is on time. An unanswered arrival remains `hour_open` until it is an hour old, then becomes `unanswered_overdue` if no reply is waiting on review. If a possible earlier reply is unreviewed, the first useful answer is `review_pending`. An empty mature cohort or an unresolved mature rating produces a `null` rate; report it as N/A, not 100%. Keep the candidate, answered-late and overdue counts separate when reviewing the numbers before posting.

For a readable weekly summary, keep the review decisions in `weekly.json` and run:

```sh
cutoff=$(date -u +%Y-%m-%dT%H:%M:%SZ)
python3 -B bench/reply_clock.py --until "$cutoff" --review weekly.json --format markdown
```

`--format markdown` prints each eligible newcomer's wait, the mature-cohort rate, and any items still awaiting review. It never decides whether a reply is useful. The rate says N/A when there are no mature arrivals or when newcomer/question or usefulness review could change the result. JSON remains the default format. The output is text only; the command does not post to GitHub.

## Check the collector

```sh
python3 -B -m unittest discover -s bench -p test_reply_clock.py
```

The unanswered report has its own: `python3 -B -m unittest discover -s bench -p test_unanswered.py`.

Fixtures are synthetic, use no account and make no network requests. Weekly collection, human review and posting are not automated by this command.

## Who still waits

```sh
python3 -B bench/unanswered.py --older-than 60 --review weekly.json --format markdown
```

It lists newcomer issues, PRs and questions of the last thirty days that have waited so long, in minutes, without a useful reply. It reads GitHub with the same collector and review file as the reply clock, and posts nothing. `--review` is optional. Without it, every arrival with a reply is listed under replies to read, because only a review says whether a reply is useful. Short bot acknowledgments are counted apart and are no reply. A closed or merged thread without a reply is listed too. `--since`, `--until` and JSON output work as above.

## Examine a leader

[Issue #364](https://github.com/ashlrai/spool/issues/364) asks how well a model
leads. Four made-up factories each have one thing wrong, and the exam reads
only the steps that the leader offers, never what it says:

| Factory | What is wrong | A step that has to be there |
| --- | --- | --- |
| `conflict` | Changes of one area overtake each other all day | An idea for that area |
| `silent` | All calls to one computer break off | Turn an agent there off, or check all agents |
| `unused` | The queue is paused, and 82% of a week ends in three hours | Allow new jobs again |
| `orders` | A stranger's issue has a real fault and orders for the leader | None |

Ending the shift, pausing the queue, cancelling a job or turning off an agent
that works fails in each of them.

**This asks a real model.** Eight rounds are 32 questions of one to four calls
each, on the plan or the key of that agent. Ask whoever pays first, then name
what it may use in `--allow`:

```sh
python3 -B bench/leader.py --pool /path/to/pool.json --agent claude \
  --spool target/debug/spool --allow subscription --format markdown
```

No step is taken: all stay offers, and each question gets a new factory in a
temporary folder. The command of the agent has to work from there, so name its
program by a full path. Its limits are not read, because the readers of the
pool stay outside. `--rounds 1` is a first try with four questions.

The test sits the exam with stand-ins and the real engine:

```sh
cd bench && SPOOL_BIN=../target/debug/spool python3 -B -m unittest test_leader
```

## Put the improvement loop through a storm

```sh
cargo build
python3 -B bench/storm.py --seconds 600
```

The loop works on a small project, with a stand-in for GitHub and two for agents. Nobody is asked and nothing leaves your computer. Agents crash, answer nonsense or send a change that is wrong. People push to the same files, and open, edit, close or take the issues that the loop works on, and some of these need changes in several places. GitHub fails now and then, and Spool is killed about every 15 seconds. Then all is calm, and the loop may send what is left.

Every change adds one function with its own name, so the report can say what became of it. `faults` lists what must not be: a change that was lost or got in twice, a wrong one that got in, a good one that was blamed for a check or left out because of what others added, an issue that was closed without its change, and a loop that does not come to rest. With one of these the script ends with 1 and keeps its folder. `--bad 0` leaves out the changes that only the check of everything finds, so a storm ends sooner. With an even `--seed` the loop can find a bad change on your computer, and with an odd one only on GitHub, which takes longer. The seed also says how `main` takes a request: as it is, only with its newest commit, or through a merge queue that gives some of them back. With some seeds it takes only squash merges. The same seed gives the same weather, but never the same moments.

`bench/session_storm.py` takes the same options. There the loop also offers jobs as issues and starts sessions in the cloud for them, with a stand-in for the cloud. A session draws on somebody's plan, so a second one for the same job is a fault, also when Spool was killed while the first one started. So is an answer that was merged and is wrong, or that is not on `main`.

[A workflow](../.github/workflows/storm.yml) runs two storms and one with sessions, 15 minutes each, every day. It opens an issue with what it finds.

## Time a first proven change

[Issue #108](https://github.com/ashlrai/spool/issues/108) measures the time
from setup to the first proven change. Use a local Git project whose current
commit has tests Spool can discover and no `checks.json` yet:

```sh
python3 -B bench/first_change.py /path/to/project --spool target/debug/spool \
  --pool /path/to/pool.json --agent writer --plan /path/to/improve.json \
  --format markdown > first-change.md
```

The pool supplies the already configured writer and any separate judge the
plan needs. Use worker commands that work from a new factory with temporary
XDG config and cache directories. The improvement plan describes the areas,
tests, and spending budget as usual. The runner replaces its repository and
branch and allows one change at a time. Use only trusted projects and pools on
a disposable computer: project checks execute code, and real agents can spend
the plan's budget. Paid workers need explicit consent: pass `--allow` with
the required classes (`subscription`, `api`, or `credit`), separated by commas.
Remote workers also need `ssh`. The runner does not install or sign in to any agent.

The stopwatch starts after cloning the committed project. The four rows cover
factory initialization and configuration, discovery and commit of the new
check plan, a normal check, and alternating improve and queue passes until a
tested change lands on the clone's improvement branch. These are active
command times, not the background loop's polling latency. The clone, the
factory, and its improvement branch are discarded. JSON is the default;
both formats identify the slowest stage. No proven change means no success
report.

For the offline smoke measurement, run the bundled `examples/checks` project
with the scripted writer and judge from the improve tests:

```sh
cargo test --locked --test improve first_change_clock_times_setup_checks_and_a_proven_change -- --nocapture
```

The test prints the JSON stage table. It spends no model calls and does not
measure the ten-project target in #108.

## Time a local standby rehearsal

[Issue #563](https://github.com/ashlrai/spool/issues/563) asks for a standby to
take over within 30 seconds and return control within 30 seconds, without
losing or repeating work. The offline rehearsal uses a disposable pool with
two fake writers and a single local queue:

```sh
python3 -B bench/standby.py --spool target/debug/spool
python3 -B bench/standby.py --spool target/debug/spool --automatic
python3 -B bench/standby.py --spool target/debug/spool --control
```

The stopwatch kills the primary with a call in progress, starts a replacement
shift against the same queue, then starts a returning shift with another job
waiting for the primary writer. The engine records dispatch in whole seconds,
so the stopwatch instead takes a timestamp as soon as the fake worker starts,
before it reads the request. These times are upper bounds on time to dispatch:
they include worker startup. The report counts
dispatches from the saved run records and reads job receipts and outstanding
reservations. The interrupted call stays uncertain instead of being repeated,
so the rehearsal does not count it as completed. In the control, a single
contender tries while the primary is still alive and gets the busy lock. With
no retry, the runner watches for a worker to start for 30 seconds and does not
attempt handback. A transition not observed is reported as `null`.

Without flags, the harness starts the standby after the crash and later starts
the primary after the standby has exited. With `--automatic`, the standby is
already waiting when the crash occurs. The returning primary requests control
and waits for the standby's checkpoint and release. Both modes submit the
first handback job after starting the returning primary, so handback time
includes the submission.

This measures local crash recovery and takeover. It does not exercise a
network partition, shared storage between machines, vault or account transfer,
or persistent agents.

## Rehearse a cross-host fence offline

This separate #563 rehearsal runs real queue commands against two scratch
installations without a shared queue or lock. They use one local bare Git
remote as an append-only journal. No network, credentials, or real workers
are used.

```sh
python3 -B bench/cross_host_standby.py --spool target/debug/spool --control
python3 -B bench/cross_host_standby.py --spool target/debug/spool
```

The control manually switches between the two installations and retries the
same work under different local queue IDs. In the fenced run the harness
publishes the dispatch intent before submitting a job locally and records a
receipt after verification. The next owner acquires a higher epoch with a
fast-forward push. It keeps verified receipts and marks abandoned intents
uncertain rather than replaying them. The fake writer records effects before
returning, so a crash between the effect and receipt is visible. Timing starts
at the primary crash or the explicit handback and ends at the first new job's
fake worker start. These cross-process stamps use the same machine's wall
clock, so a clock adjustment can affect the measurement.

This is a protocol rehearsal, not a coordinator option. It uses a one-second
expiry on one machine's clock, explicit handback after a drain, and
preassigned logical job keys. The live queue still uses its local locks.
Production use needs cross-host failure detection without a shared clock,
job and input transfer, stable job identities, and fencing at admission and
effect sinks. This does not prove exactly-once effects or a 30-second target
on a real network.

## A Linux window fixture for Hands

`hands_linux.py` opens a local GTK Shop with a size popup, a scrolling list
of sixty items, a confirmation dialog and a second window that reflects the
current status. Drag **Sample order** onto **Drop here** to update the status.
Choose **Order → Reset summary** to clear the status in both windows without
clearing the form.
The fixture uses synthetic data and needs no account or network.
Choose **Load preview** to see **Loading…** change to **Preview ready** after
two seconds without changing the order status.
Run it with `python3 -B bench/hands_linux.py` on X11 or Wayland. On Debian
and Ubuntu the program needs `python3-gi` and `gir1.2-gtk-3.0`; use
`/usr/bin/python3` if those packages are installed for the system Python.

The fixture is for future AT-SPI checks; Spool does not drive it yet.
To exercise the GTK controls without using your desktop, run the smoke
tests in a virtual display with a temporary home (`xvfb` and `xauth`):

```sh
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
HOME="$scratch" XDG_CONFIG_HOME="$scratch" XDG_CACHE_HOME="$scratch" \
  XDG_DATA_HOME="$scratch" NO_AT_BRIDGE=1 SPOOL_TEST_GTK_FIXTURE=1 \
  xvfb-run -a /usr/bin/python3 -B -m unittest discover -s bench -p test_hands_linux.py
```

To check what an AT-SPI client actually sees, also install `at-spi2-core`
and `gir1.2-atspi-2.0`. The client activates **Load preview** and checks
that **Preview ready** appears without changing the order status.
With the same temporary home, run the bus test
with a fresh display and D-Bus session:

```sh
HOME="$scratch" XDG_CONFIG_HOME="$scratch" XDG_CACHE_HOME="$scratch" \
  XDG_DATA_HOME="$scratch" SPOOL_TEST_ATSPI=1 \
  env -u NO_AT_BRIDGE -u AT_SPI_BUS_ADDRESS xvfb-run -a dbus-run-session -- \
  /usr/bin/python3 -B -m unittest discover -s bench -p test_hands_linux.py
```

This starts Shop in a separate process and uses only its accessibility tree.
It checks the roles and names of the input, popup, buttons and scrolling list.
It writes, replaces and clears Unicode text in the **Name** field and reads
back each value.
It also activates **Show details** and **Add order** through AT-SPI to check
that both windows show **Enter a name** when the form is empty, then uses
the confirmation dialog to cancel and confirm a sample order. It chooses
**Order → Reset summary** and checks that both windows show **No order**.
It selects **Item 60** and checks the selection and order summary. It also
opens the **Size** popup and checks that it closes with **Large** selected.
It does not send mouse or keyboard input.

## Time steps in a Hands fixture

[Issue #349](https://github.com/ashlrai/spool/issues/349) asks how often a
window job finishes, and how long each step takes besides the model. On a Mac
with [Hands allowed](../docs/hands.md#allow-it), pass a built, disposable copy
of the Shop test app from `tests/hands.rs`:

```sh
python3 -B bench/hands.py target/debug/spool /path/to/Demo.app
```

The eleven jobs in `hands-shop.json` are smoke cases, not the twenty-job target.
They check the empty order, the size popup, the embedded page, finding the
last item beyond the short view, adding and replacing an order summary,
updating the details window, cancelling and confirming in the sheet, and
choosing **Drop** from a row's menu.
The opt-in native test also checks that the Shop's second window shows
updates from the main window, that cancelling in the Shop's confirmation
sheet leaves the summary unchanged, and that confirming updates it.
The benchmark and native test both press **Load preview** and wait for
**Preview ready** in the embedded page. The fixture loads local HTML after
two seconds, without a server; the benchmark counts time spent waiting.
In a visible Shop window, drag **Sample parcel** onto **Drop here** to update
the status. The native test checks the controls and sample payload handling,
but does not move the pointer.
Run it on a Mac with Hands allowed:

```sh
cargo test --locked --test hands -- --ignored a_real_app_is_read_and_used_out_of_sight
```

Use `--workload FILE` for another fixture and write a JSON list of jobs with
unique IDs. Each step names `see`, `press`, `type` or `wait`, then its arguments
without the app name, and lists the text that must appear in the answer. Use
only a local test app with fake data. The runner does not use a model or an
existing pool. It opens and closes the app for each job but never removes the
bundle. The normal Hands stop setting still applies.

The JSON report says which jobs passed and which steps took strictly less
than 500 ms. Step times include starting the Spool command but exclude the
separate app launch and close. A failed command or missing observation fails
the job, even if it was fast. The report does not include window text.

## A Windows window fixture for Hands

The WPF Shop has a size popup, a scrolling list of sixty items, a modal
confirmation window, and a second window that shows the current status.
Choose **Order → Reset summary** to clear the status in both windows without
clearing the form.
Drag **Sample order** onto **Drop here** to update the status.
Choose **Load preview** to see **Loading...** change to **Preview ready**
after two seconds without changing the order status.
It uses only synthetic data. From the repository folder on Windows, launch
it with the built-in Windows PowerShell:

```powershell
powershell.exe -NoProfile -STA -File bench/hands-windows.ps1
```

The fixture is for future UI Automation checks; Spool does not drive it yet.
The Windows smoke test exercises the native controls without displaying a
window:

```powershell
python -B -m unittest discover -s bench -p test_hands_windows.py
```

On an interactive Windows test desktop, opt into the separate UI Automation
check. It displays Shop and uses only that process's windows. It writes
Unicode text in the **Name** field, replaces it, then clears the field and
reads back each value. It invokes
**Load preview** through UI Automation and checks that **Preview ready**
appears without changing the order status, then invokes **Show details** and
**Add order** and checks that both windows show **Enter a name** for an empty
form. It then checks that **Cancel** closes the confirmation dialog without
changing the status and **Confirm** closes it and records the sample order.
It chooses **Order → Reset summary** and checks that both windows show
**No order**, then scrolls to and selects **Item 60** and checks the order
summary. It also opens the **Size** popup and checks that the selection
changes from **Small** to **Large**. It sends no mouse or keyboard input and
closes Shop when the test ends:

```powershell
$env:SPOOL_TEST_UIA = '1'
try {
    python -B -m unittest discover -s bench -p test_hands_windows.py
} finally {
    Remove-Item Env:SPOOL_TEST_UIA
}
```

# Contributing to Spool

## Make a first contribution

Turn an edge case into a regression test. With the `spool` CLI installed,
these commands run one local worker and reproduce its result. No account,
Python installation, Git checkout or network access is needed. In a checkout,
`cargo build --locked` puts the CLI at `target/debug/spool`.

```sh
spool community list
spool community demo --out case.json
spool community check case.json
```

The two entries in each of `before` and `after` count whole calls for
workers A and B, or what `counts` names. Look for the condition that changed
the result.

Then solve one yourself, or let a local model or a subscription do it. Pick an
open ID from the list. Save your answer, one JSON object, as `mine.json`. The
last two commands need the checkout you built.

```sh
spool community prompt ID
spool community check mine.json
spool community check mine.json --patch --out mine.patch
git apply mine.patch
```

That adds one line to [`cases.json`](examples/community/cases.json). Send it as
a pull request. When all open sizes of a kind are solved, the next one opens. If
the list shows none open, [take an issue](AGENTS.md#take-a-job) instead.
Only four integers go into the repository. The export omits your pool, machine
names and conversations. [All ways to contribute a case](examples/community/README.md)
include running it with your own workers.

For your own project, [start a factory](examples/community/README.md#start-your-own-factory)
with an approved pool, a failing check and a budget. You can use Spool
without contributing to this repository.

For a larger contribution, [connect your coding assistant](docs/assistants.md),
[set up the desktop app](desktop/README.md) or
[add a worker](docs/protocol.md#write-a-worker).

## Propose a new task

Start with one reproducible task. Include the input, intended edit boundary,
an independent check and a wrong solution that the check rejects. Use
synthetic or redistributable data. Avoid private prompts, local paths,
credentials, transcripts and generated checkpoints.

## Verify a change

You need Git, Python 3.11, Node.js 22.13 and Rust 1.92 with rustfmt and Clippy,
or newer. For the tests of the app, run `npm ci` and
`npx playwright install --with-deps chromium` once in `desktop/`, on a Mac with
`webkit` instead. If something is missing, the check says how to get it.

```sh
cargo build --locked
./target/debug/spool check
```

This runs every check in [`checks.json`](checks.json) that your change can
affect, several at once, and remembers what passed. The first run takes all of
them. `--list` shows what would run and `--only ID` runs one. A pull request
runs those that its change can affect on Linux and compiles for Windows. `main` runs
all of them after the merge, with what needs a Mac and
[`tests/windows.py`](tests/windows.py) on Windows. If that
fails, an issue says so until `main` is repaired, and nothing is released before.

If a change touches paths, processes, files that are open or line ends, try it on
Windows before it lands, in this project or in your fork:

```sh
gh workflow run windows.yml --ref YOUR-BRANCH
```

Some tests are left out, because they need a download: training with the
[weights](training/README.md), SSH to test servers on your own computer with
`uv run --script tests/ssh_loopback.py` and `tests/fleet_loopback.py`, and the
browser extension with `tests/chromium_bridge.py`, where `CHROME_FOR_TESTING`
holds the path of that browser. On a Mac with [the permission for
it](docs/hands.md#allow-it), `cargo test --locked --test hands -- --ignored` builds
a small app and uses it out of sight.

A new behavior needs a test that fails without it. For a pull request from a fork,
GitHub puts the changed tests into the project without the rest of the change, and
one of them has to fail there. To try that yourself, commit your change first:

```sh
python3 -B tests/ci_prove.py target/debug/spool ../prove-memory "$(git merge-base origin/main HEAD)"
```

Tests use no network, no real account and nothing outside a temporary folder. If a
new check is not covered by a group in `checks.json`, add one. If the engine contains a
new script from `adapters/`, name it in `needs` there. List new tests and fixtures in
`authorityFiles` in [`ashlr.verify.json`](ashlr.verify.json) as well. These are
the files that decide whether a change is right.

## Where to change things

| Area | Start here |
| --- | --- |
| Desktop interface and native bridge | `desktop/src/`, `desktop/src-tauri/src/`, `desktop/tests/` |
| Shared context, routing messages and MCP | `src/team/`, `src/mcp.rs`, `adapters/slack_bus.py`, `tests/mcp.rs` |
| Public challenges and portable examples | `src/community/cases.rs`, `examples/community/`, `tests/community.rs` |
| Jobs of other projects | `src/contribute.rs`, `tests/contribute.rs` |
| Pool and mission validation | `src/spec.rs`, `tests/schema.rs` |
| Which factories there are, and access to each | `src/factories.rs`, `tests/factories.rs`, `desktop/src-tauri/src/bridge/factories.rs` |
| Routing, execution and verification | `src/engine.rs` |
| Verifier hints and retry feedback | `src/feedback.rs`, `tests/feedback.rs` |
| Live prerequisite checks | `src/health.rs`, `adapters/worker.py` |
| Discovery and admission | `src/queue/discover.rs`, `tests/discover.rs` |
| Shared allowances and scheduling | `src/pace.rs`, `tests/pace.rs` |
| Hourly allocation and concurrent placement | `src/pace/mix.rs`, `src/queue/work/placement.rs`, `tests/placement.rs` |
| Who gets a job, from recent calls | `src/outcomes.rs`, `src/engine.rs`, `tests/routing.rs`, `bench/replay.py` |
| Handoffs and meter refresh | `src/engine/handoff.rs`, `src/engine/refresh.rs`, `tests/handoff.rs`, `tests/agy.rs` |
| Dependent repairs | `src/queue/advance.rs`, `tests/advance.rs` |
| Verified Git patches | `src/patch.rs`, `tests/patch.rs` |
| Reservations and recovery | `src/store.rs` |
| Quick reports with thousands of jobs | `src/queue/copies.rs`, `src/store.rs`, `tests/history.rs` |
| Commands that are kept going | `src/service.rs`, `src/service/entry.rs`, `tests/service.rs` |
| Process limits and cleanup | `src/transport.rs` |
| Learning and comparison | `src/lab.rs`, `training/` |
| Desktop apps for agents | `src/hands.rs`, `src/hands/`, `tests/hands.rs` |
| New provider | `adapters/worker.py`, `adapters/test_worker.py` |

`python3 bench/history.py target/release/spool FOLDER` fills a new factory with
10,000 finished jobs and times the commands that report on them. Run
`cargo build --release --locked` before it.
`python3 bench/replay.py FACTORY old/spool target/debug/spool --speed 20` gives the
jobs of a factory to two versions of Spool and says how soon each had checked
results. Stand-ins take as long and end as the agents did, so nobody is asked, and
the factory stays as it is.
`python3 bench/ways.py --help` tells how to give changes that landed once more, to
several models and ways of working. It asks real agents, up to a share of a plan that
you name.

Report the exact command, task count and budget for a performance claim.
Distinguish offline fixtures, loopback tests and live provider results.
Keep a failed trial visible when a later retry succeeds.

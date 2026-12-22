# Contributing to Spool

## Make a first contribution

Turn an edge case into a regression test. With the `spool` CLI installed,
these commands run one local worker and reproduce its result. No account,
Python installation, Git checkout or network access is needed. In a checkout,
`cargo build --locked` puts the CLI at `target/debug/spool`.

```sh
spool community list --table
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
a pull request. When all open sizes of a kind are solved, the next one opens.
Only four integers go into the repository. The export omits your pool, machine
names and conversations. [All ways to contribute a case](examples/community/README.md)
include running it with your own workers.

For your own project, [start a factory](examples/community/README.md#start-your-own-factory)
with an approved pool, a failing check and a budget. You can use Spool
without contributing to this repository.

For a larger contribution, [connect your coding assistant](docs/agents.md),
[set up the desktop app](desktop/README.md) or [add a worker](docs/protocol.md).
The [team guide](docs/team.md) covers local handoffs with no external calls.

## Propose a new task

Start with one reproducible task. Include the input, intended edit boundary,
an independent check and a wrong solution that the check rejects. Use
synthetic or redistributable data. Avoid private prompts, local paths,
credentials, transcripts and generated checkpoints.

## Verify a change

Use Rust 1.89+ for the CLI or 1.92+ for desktop. Install rustfmt and
Clippy, Python 3.11+ for release checks,
Node.js 22.13+ and Git. The provider adapters support Python 3.9+. See the
[Windows notes](docs/windows.md) for the native PowerShell test selection. Run the [CI checks](.github/workflows/ci.yml) from
the repository root. Build the CLI before running the adapter tests so
they can exercise the controller. If you fetched the optional [training
weights](training/README.md), activate their environment first with
`source training/.venv/bin/activate`. Without the weights the model fitting
test skips automatically.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo build --locked
cargo test --locked
python3 -I -S -O tests/platform_smoke.py target/debug/spool
python3 -I -S -O -m unittest discover -s release -v
python3 -m unittest discover -s bench -v
SPOOL_BIN=target/debug/spool python3 -m unittest discover -s adapters -v
node --test adapters/browser/*.test.js adapters/claude-usage/read.test.mjs
node --experimental-strip-types --test desktop/src/brands/catalog.test.mjs
python3 -m unittest discover -s training -v
python3 -m unittest discover -s examples/cycle-repair -v
python3 -m unittest discover -s examples/discover -v
target/debug/spool up target/first-run --live
```

The last command probes the bundled offline workers and needs a fresh
directory on every run. CI also exercises the [retry](examples/cycle-repair/README.md)
and [queue](docs/queue.md) examples.
For an optional OpenSSH integration test, run `uv run --script tests/ssh_loopback.py`.
It uses ephemeral local hosts, generated test identities and the bundled demo readers.

When adding a test, fixture or checker, list it in `authorityFiles` in
[`ashlr.verify.json`](ashlr.verify.json). Keep the manifest's test commands
and the CI suites in sync. For schema changes, compare the published bounds
with runtime validation and run `cargo test --locked --test schema`.

## Where to change things

| Area | Start here |
| --- | --- |
| Desktop interface and native bridge | `desktop/src/`, `desktop/src-tauri/src/`, `desktop/tests/` |
| Shared context, routing messages and MCP | `src/team/`, `src/mcp.rs`, `adapters/slack_bus.py`, `tests/mcp.rs` |
| Public challenges and portable examples | `src/community/cases.rs`, `examples/community/`, `tests/community.rs` |
| Pool and mission validation | `src/spec.rs`, `tests/schema.rs` |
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
| Process limits and cleanup | `src/transport.rs` |
| Learning and comparison | `src/lab.rs`, `training/` |
| New provider | `adapters/worker.py`, `adapters/test_worker.py` |

`python3 bench/history.py target/release/spool FOLDER` fills a new factory with
10,000 finished jobs and times the commands that report on them.

Report the exact command, task count and budget for a performance claim.
Distinguish offline fixtures, loopback tests and live provider results.
Keep a failed trial visible when a later retry succeeds.

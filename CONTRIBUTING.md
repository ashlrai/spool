# Contributing to Spool

Start with one reproducible task. Include the input, intended edit boundary,
an independent check and a wrong solution that the check rejects. Use
synthetic or redistributable data. Avoid private prompts, local paths,
credentials, transcripts and generated checkpoints.

## Verify a change

Use Rust 1.89+ with rustfmt and Clippy, Python 3.9+, Node.js 22+ and Git
on macOS or Linux. Run the [CI checks](.github/workflows/ci.yml) from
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
python3 -m unittest discover -s bench -v
SPOOL_BIN=target/debug/spool python3 -m unittest discover -s adapters -v
node --test adapters/browser/*.test.js adapters/claude-usage/read.test.mjs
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
| Pool and mission validation | `src/spec.rs`, `tests/schema.rs` |
| Routing, execution and verification | `src/engine.rs` |
| Verifier hints and retry feedback | `src/feedback.rs`, `tests/feedback.rs` |
| Live prerequisite checks | `src/health.rs`, `adapters/worker.py` |
| Discovery and admission | `src/queue/discover.rs`, `tests/discover.rs` |
| Shared allowances and scheduling | `src/pace.rs`, `tests/pace.rs` |
| Hourly allocation and concurrent placement | `src/pace/mix.rs`, `src/queue/work/placement.rs`, `tests/placement.rs` |
| Handoffs and meter refresh | `src/engine/handoff.rs`, `src/engine/refresh.rs`, `tests/handoff.rs`, `tests/agy.rs` |
| Dependent repairs | `src/queue/advance.rs`, `tests/advance.rs` |
| Verified Git patches | `src/patch.rs`, `tests/patch.rs` |
| Reservations and recovery | `src/store.rs` |
| Process limits and cleanup | `src/transport.rs` |
| Learning and comparison | `src/lab.rs`, `training/` |
| New provider | `adapters/worker.py`, `adapters/test_worker.py` |

Report the exact command, task count and budget for a performance claim.
Distinguish offline fixtures, loopback tests and live provider results.
Keep a failed trial visible when a later retry succeeds.

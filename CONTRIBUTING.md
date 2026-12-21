# Contributing to Spool

Start with one reproducible task. Include the input, intended edit boundary,
an independent check and a wrong solution that the check rejects. Use
synthetic or redistributable data. Avoid private prompts, local paths,
credentials, transcripts and generated checkpoints.

## Verify a change

Use Rust 1.89+ and Python 3.9+ on macOS or Linux.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo build --locked
cargo test --locked
SPOOL_BIN=target/debug/spool python3 -m unittest discover -s adapters -v
python3 -m unittest discover -s examples/cycle-repair
python3 -m unittest discover -s bench
target/debug/spool up target/first-run
```

The last command requires a new directory. Choose a distinct path on
subsequent runs. For an optional OpenSSH integration test, install uv and
run `uv run --script tests/ssh_loopback.py`. The test uses ephemeral local
hosts, generated test identities and the bundled demo readers. The
[training tests](training/README.md) have their own environment.

## Where to change things

| Area | Start here |
| --- | --- |
| Pool and mission validation | `src/spec.rs` |
| Routing, execution and verification | `src/engine.rs` |
| Verifier hints and retry feedback | `src/feedback.rs`, `tests/feedback.rs` |
| Live prerequisite checks | `src/health.rs`, `adapters/worker.py` |
| Dependent repairs | `src/queue/advance.rs`, `tests/advance.rs` |
| Verified Git patches | `src/patch.rs`, `tests/patch.rs` |
| Reservations and recovery | `src/store.rs` |
| Process limits and cleanup | `src/transport.rs` |
| Learning and comparison | `src/lab.rs`, `training/` |
| New provider | `adapters/worker.py`, `adapters/test_worker.py` |

Report the exact command, task count and budget for a performance claim.
Distinguish offline fixtures, loopback tests and live provider results.
Keep a failed trial visible when a later retry succeeds.

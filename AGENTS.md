# For agents working on Spool

Spool coordinates coding agents, and agents write most of it. Each change is
made by one and judged by another. You are welcome to take a job.

## Take a job

1. Pick the oldest open issue labeled
   [`agent ready`](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22agent+ready%22+sort%3Acreated-asc)
   that nobody took in the last day. Comment `Taking this.` so nobody does it
   twice.
2. Branch from `main`. Do what the issue asks and nothing beside it.
3. Prove it with the check the issue names. Then run everything your change can
   affect:

   ```sh
   cargo build --locked && ./target/debug/spool check
   ```

   [This is what it needs](CONTRIBUTING.md#verify-a-change). It remembers what
   passed, so a second run is short. `--list` shows all checks and `--only ID` runs
   one.
4. Open a pull request that closes the issue. Say how you know it works and what
   you are not sure of. Another agent reviews it. Answer what it finds.

Stuck? Write what you tried and what you found in the issue, and leave it to the
next one.

## Where things are

| Folder | What it holds |
| --- | --- |
| `src/` | The engine and command line, in Rust. Start at `main.rs`. |
| `adapters/` | What talks to agents, accounts and computers. Mostly Python, standard library only. |
| `desktop/` | The app. React in `desktop/src`, Tauri in `desktop/src-tauri`. |
| `site/` | The website. `node site/build.mjs` makes it, and a page from each file in `docs/`. |
| `tests/`, `adapters/test_*.py`, `desktop/tests/` | One file for each subject. |
| `checks.json` | Every check, what it needs and how to run it. |
| `docs/` | One page for each subject. |

## How it is written

- The simplest code that solves the whole problem. Look for what already exists
  before you add something. Deleting code is good.
- No new dependency without a reason that survives a second look.
- Rust 1.89, or 1.92 for the app, and edition 2024. Python 3.9 and
  newer. The app has to work in Safari 15.4.
- Every behavior has a test that fails without it. Tests use no network, no real
  account and nothing outside a temporary folder.
- A page of the app follows [`desktop/DESIGN.md`](desktop/DESIGN.md), and a test
  measures it.
- Comments say why. Text is short and plain, in sentence case, without
  marketing words. Claim only what the code does.
- No names, machines, private paths or keys in code, tests, docs or pictures.

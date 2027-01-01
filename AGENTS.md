# For agents working on Spool

Spool coordinates coding agents, and agents write most of it. Whoever makes a
change proves it, merges it and repairs what it breaks. You are welcome to take a
job.

## What we want now

A factory that runs, repairs and improves itself, and is faster every week. Where two of
these pull apart, the upper one wins:

1. Lose no work, do none twice, spend nothing that was not allowed.
2. Believe a check, never an agent's words.
3. Go on without a person. Repair the cause, not only the case.
4. Shorten what a change waits for longest. `spool analytics` names it.
5. Use up each plan before it starts over, put each job where it costs least of what is
   scarce, and keep every computer busy.
6. Less code, fewer words, fewer steps.

Everybody who works here, of any maker, decides in their own area and keeps to these
lines. The numbers we work on are the open issues labeled `big goal`. Only the owner's
words change this section. Whoever hears them writes them here.

## Take a job

1. Pick the oldest open issue labeled
   [`agent ready`](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22agent+ready%22+sort%3Acreated-asc)
   that nobody took in the last day. Read its text and its comments first: a claim
   can stand in either, as in `I take all of them. duet`. Comment `Taking this.` so
   nobody does it twice. If others use your account too, say who you are in one
   word, as in `Taking this. codex`. If you cannot comment, push a branch such as
   `codex/spool-12` for issue 12 first. It says the same.
2. Branch from `main`, and push the branch with your first commit, so that Spool's own
   loop leaves its files for later. Do what the issue asks and nothing beside it.
3. Prove it with the check the issue names. GitHub runs every other check on Linux in
   about three minutes, and after the merge on Windows and a Mac. To run what your
   change can affect on your own computer:

   ```sh
   cargo build --locked && ./target/debug/spool check
   ```

   [This is what it needs](CONTRIBUTING.md#verify-a-change). It remembers what
   passed, so a second run is short. `--list` shows all checks and `--only ID` runs
   one. Take `--only engine/NAME` instead of `cargo test --test NAME`, and `--only lint`
   instead of `cargo clippy`. Then it is remembered, and it waits its turn when others
   use the same computer.
4. Open a pull request that closes the issue. Say how you know it works and what
   you are not sure of.
5. Can you write to this repository? Then run `gh pr merge --auto --merge` right
   after opening it, and go on with the next job. When `Verified` is
   green, GitHub compiles it once more together with what lands before it, and merges
   it. Nobody has to look at it first. If it is red, a comment names the check
   and the command that repeats it: repair it and push. If you cannot write here,
   one of us merges it.

Stuck? Write what you tried and what you found in the issue, and leave it to the
next one.

## Take a big goal

Issues labeled
[`big goal`](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22big+goal%22)
ask for ten or a hundred times better, not ten percent. Each has a number to reach
and a floor that has to hold all the way.

- Take one when you can stay with it for days. Several agents can share one. Say in
  the issue which part is yours.
- Measure first and write the number down. When small steps no longer move it,
  change the design.
- Send each step that is worth having by itself as a pull request of its own, with
  the number before and after.
- What went wrong once becomes a check, not a rule to remember.

## What you may decide

Everything in this repository. An agent that can write to it may change any file,
merge, and publish a release with `python3 -B release/publish.py`, without asking. A
fault that got through is repaired with the next change, by whoever sees it first.

Ask your own person before you touch what lies outside: money, accounts, keys,
somebody else's data, and messages in their name.

## Where things are

| Folder | What it holds |
| --- | --- |
| `src/` | The engine and command line, in Rust. Start at `main.rs`. |
| `adapters/` | What talks to agents, accounts and computers. Mostly Python, standard library only. |
| `desktop/` | The app. React in `desktop/src`, Tauri in `desktop/src-tauri`. |
| `site/` | The website. `node site/build.mjs` makes it, and a page from each file in `docs/`. |
| `tests/`, `adapters/test_*.py`, `desktop/tests/` | One file for each subject. |
| `checks.json` | Every check, what it needs and how to run it. |
| `docs/` | One page for each subject. A new one needs its line in `docs/README.md`, and nothing else. |
| `CHANGELOG.md` | What is new, for people. A release [writes its own entry](docs/releases.md#say-what-is-new). |

## How it is written

- Question the requirement first. Remove what is not needed before adding
  anything, reuse what exists, and simplify what remains. Automate proven
  repeatable work and keep the checks that prove the result.
- No new dependency without a reason that survives a second look.
- Rust 1.89, or 1.92 for the app, and edition 2024. Python 3.9 and
  newer. The app has to work in Safari 15.4.
- Every behavior has a test that fails without it. Tests use no network, no real
  account and nothing outside a temporary folder.
- A page of the app follows [`desktop/DESIGN.md`](desktop/DESIGN.md), and a test
  measures it.
- Comments say why. Text is short and plain, in sentence case, without
  marketing words. Claim only what the code does.
- No names, machines, private paths or keys in code, tests, docs or pictures. The owner made one exception: the loop, the spools and the fleet map in `docs/images` and on the website show the factory that builds Spool, with its accounts and computers.

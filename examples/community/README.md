# Give Spool a scheduling case

A single account can have several limits, and several workers can share
one balance. Help test how many calls they can make in the next hour, who
gets the next job, when a paused account can go on, and which checks a
change has to run. Pick a challenge, find four integers that expose its
boundary, then let another machine reproduce the result.

You can work offline with just the `spool` executable. To build it from
a checkout, run `cargo install --locked --path .` at the repository root.
Building may download Rust dependencies.

## See a real case

```sh
spool community list --table
spool community demo --out case.json
spool community check case.json
```

The demo runs a local search worker in a disposable directory. It gets
one unit and a failing fixture. A separate process compares the proposal
with a reference calculation and the real engine. The default challenge
is the first open one. Use a fresh output filename on each run. Nothing is uploaded.

Here's one of the [published cases](cases.json).

```json
{"version":1,"challenge":"alias-2","values":[2,3,4,9]}
```

Writer A costs 2 units and can spend 4. Writer B costs 3. The account
and A both name the same 9-unit limit. After A makes two calls, B has 5
units and can make one call. Give the account one extra unit and B can
make two. Charging the same limit twice would miss this boundary.

| Evidence | Before | After adding one unit |
| --- | --- | --- |
| Calls for A and B | `[2,1]` | `[2,2]` |
| Shared units spent | 7 | 10 |

Where the two numbers are not calls of A and B, the evidence says under
`counts` what they are.

## Pick a way to contribute

Use `spool community list --table` to find an open ID. Omit `--table` for
JSON with the full worker goal and a standalone prompt for each entry.
The list reflects the cases compiled into your copy.
Check the current [case file](cases.json) and
[open pull requests](https://github.com/ashlrai/spool/pulls) before
spending time or units. The file holds only what is solved. The list makes
no network requests or reservations.

| Challenge | Sizes | What changes between the two checks |
| --- | --- | --- |
| `alias` | 1–32 | A worker inherits a limit and names it again. Add one shared unit. |
| `busy` | 2–6 | Occupy the only slot on the cheapest worker. |
| `checks` | 2–50 | Every check that leads to a changed file runs, and no other. Change a second file. |
| `grant` | 2–4 | Increase A's expiring credit by one unit. |
| `pause` | 1–150 | A paused account waits until enough units are back. Add one unit. |
| `tie` | 1–16 | Move a credit expiry one second past a shared deadline. |
| `turn` | 1–173 | A plan that ends soon goes first, unless its worker is too slow. Slow it down by a minute. |
| `weekly` | 1–30 | Increase a weekly balance when access ends in two hours. |

The number in an ID is the size. Each kind starts with three open sizes.
When all of them are solved the next one opens by itself, and so on. A kind
ends where no numbers in its range fit the next size. `grant` has ended.

### Solve by hand or with any assistant

Print a self-contained prompt. Replace `turn-1` with an open ID.

```sh
spool community prompt turn-1
```

Copy it to an assistant of your choice or solve the task yourself.
The prompt contains the public problem and a JSON template. Spool
sends no message. Save only the completed JSON object in `case.json`
and run `spool community check case.json` with your own trusted CLI.
A passing check prints a portable record including the case digest and
the two results. Use the [patch steps](#send-a-one-line-change) below.

### Run one job with your own workers

Start with a [trusted pool](../../docs/providers.md). The example assumes
`my-pool/pool.json` has an enabled worker named `local`. Replace `weekly-2`
with an open ID. Pick a fresh directory and a unique run ID.

```sh
spool --pool my-pool/pool.json community prepare weekly-2 my-task --resource local --budget 3
spool --pool my-pool/pool.json plan my-task/mission.json --live
spool --pool my-pool/pool.json run my-task/mission.json --id my-case --live
spool --pool my-pool/pool.json community export my-case --mission my-task/mission.json --out case.json
```

Preparation dispatches nothing. The direct run leaves any queued jobs
alone. Only the public goal, a numerical fixture and ordinary mission
feedback go to the selected workers. The original mission stays on your
machine. Keep your trusted Spool executable in place for verification.

To use two signed-in subscriptions, choose their resource names with
`--resource codex,claude`. Review the [account setup](../../docs/all-in.md)
and run `spool --pool my-pool/pool.json usage --refresh --table` first.
Use `--allow subscription` on plan and run for subscription access, or
`--all-in` on both to enable [quota handoffs](../../docs/all-in.md#what-a-handoff-preserves)
with eligible workers. A handoff spends from the original budget.
A paused run can continue with `resume`, the same mission, ID and
permissions. Inspect an uncertain dispatch before retrying anything.

### Try a queue offline

Omit `--resource` to generate an isolated pool containing only the local
search worker. Use an open ID for a contribution. Add `--practice` to
rehearse with an already covered ID. Practice requires the bundled worker and preserves duplicate protection
on patch export. These commands also work without Python or an account.

```sh
spool community prepare weekly-1 practice --practice --budget 1
spool --pool practice/pool.json queue add practice/mission.json --id my-first
spool --pool practice/pool.json queue work --live --learn
spool --pool practice/pool.json community export my-first --out case.json
```

The queue form of `export` takes the submission ID. In an existing pool,
[inspect and pin the submission](../../docs/queue.md) before adding it.
An active consumer may start immediately. Starting a new consumer lets
it serve the entire queue.

## Send a one-line change

Run from a checkout of the revision you built. The patch command uses Git
and refuses a challenge that is covered or not open yet. It leaves your checkout alone
until you apply the patch. `--out` preserves the bytes on every shell and
refuses to overwrite a file.

```sh
spool community check case.json --patch --out case.patch
git apply --check case.patch
git apply case.patch
git diff -- examples/community/cases.json
cargo test --locked --test community
```

Open a pull request containing just the new line in
`examples/community/cases.json`. Explain why the two results differ
and include the test result. Keep `case.json`, `case.patch`, the work
directory, private pool, provider output and `.spool` out of the commit.
If Git reports a conflict in `cases.json`, someone else added a line in the
same place. Build the current `main` and make the patch again. If your
challenge is covered by then, pick another open one. Spool never pushes, creates a pull request or asks contributors for credentials.

If you receive someone else's case, run your own trusted build of
`spool community check` on the data file. It accepts a bounded JSON
object and regenerates the evidence. The digest identifies the numerical
case. It makes no claim about who solved it. A challenge and four integers
are enough for anyone to reproduce the behavior. Avoid running a submitted
mission or pool file from an unknown source.

## Add a new challenge

Solved cases live in [cases.json](cases.json), the newest size of each kind
first. New sizes need no change. To add a kind, make a separate change to
the [challenge definitions](../../src/community/cases.rs).

1. Give the kind a stable name, a precise goal, a nearby control and a
   different result on the other side. Keep inputs small and synthetic.
2. Write `outcome`, the results by a formula that shares no code with Spool,
   and in `expected` the size whose conditions they meet. Set up the two real
   scenarios for `engine`. If the two ways disagree, verification must fail
   even if the proposed integers meet the goal.
3. Set the range of each number and the first and last size. A random guess
   should pass less than once in 1,000. Keep earlier IDs and their meaning
   stable. Use a new name if the meaning changes.
4. Add the kind to `agree!` in the same file. That test goes through every
   input in the range. Run `cargo test --locked --bin spool community` and
   `cargo test --locked --test community`. They also replay published
   examples and exercise queue export, direct runs and a quota handoff.
5. Add its wording to [grok.py](../../adapters/grok.py). For
   [hosted.py](../../adapters/hosted.py), review the new prompt, then update
   the largest number and the fingerprint.

## Start your own factory

Try `spool up spool-demo` with Python for a local routing experiment.
To use an installed Ollama model, replace `MODEL_ID` with its name.

```sh
spool init my-pool --model MODEL_ID
spool --pool my-pool/pool.json status --live
spool --pool my-pool/pool.json plan my-pool/mission.json --live
```

Start with [one failing check](../../docs/repair.md). Define the allowed
files and resources, review the budget, then submit the previewed job.
For several independent jobs use a [queue](../../docs/queue.md).
For your own shared test suite, try the
[numerical corpus workflow](../../docs/corpus.md). Each contributor can
operate a separate pool and bring back verified data for review.

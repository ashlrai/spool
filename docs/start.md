# From nothing to a first proven change

Install Spool, see it work without an account, connect the agents you already
use, and let them make one change that a test and a second agent have checked.

You need Git and Python 3.9 or newer, plus curl, trusted CA certificates
and a SHA-256 checksum tool for the installer. From step 3 on you need two agents
you are signed in to, or one and a model on your own computer, and Node.js 22 with npm if
one of them is Claude. An agent can do all of this for you: give it
[these instructions](../site/llms.txt). The commands are for macOS and Linux.
[On Windows](providers.md#on-windows) a few things differ.

## 1. Install it

```sh
curl -fsSL https://spool.ashlr.ai/install.sh | sh
```

On Windows, use `irm https://spool.ashlr.ai/install.ps1 | iex`. The script says where it
put `spool`, and what to do if that folder is not on your path. End the line with
`| sh -s -- --app` to get the app, too, or [download it](https://spool.ashlr.ai/#get).
[Take the files by hand](releases.md) if you want to check who built them, or build Spool
yourself with Rust 1.89 or newer:

```sh
cargo install --locked --git https://github.com/ashlrai/spool.git ashlr-spool
```

## 2. See it work

```sh
spool up spool-demo
spool patch spool-demo/next/mission.json --id next --pool spool-demo/pool.json
```

This needs no account and stays on your computer. Two ways of working compete on
three small bugs: a quick writer alone, and a writer who may ask two readers
first. Spool keeps the one that fixed more and gives it a new bug. The second
command prints that fix:

```diff
 def solve(times):
-    return min((t for t in times if t >= 0), default=0)
+    return max((t for t in times if t >= 0), default=0)
```

The workers here are small Python scripts, so this says nothing about how good a
model is.

## 3. Connect your agents

See who is signed in. `signed_out` means: sign in with that tool's own command.
`unknown`: Spool cannot tell.

```sh
spool access --refresh --pool spool-demo/pool.json
```

Name the ones Spool may use. This makes a folder with your **pool**, the list of
accounts, models and computers that work together. It contacts nobody. With
only one account, add a model from Ollama with `--model NAME`.

```sh
spool init spool-home --all-in --track claude-cli,codex --connect claude,codex
```

The answer lists the steps that are left. These install the reader for
Claude's usage and show what is left of each plan:

```sh
cd spool-home
npm ci --prefix ./claude-usage --omit=optional --ignore-scripts --no-audit --no-fund
spool usage --refresh
```

```text
Window             Used      Left  Units left   Reset/end  Reading
claude-week      42.00%    58.00%        5800      3d 14h  0s ago
codex-primary    31.00%    69.00%        6900      4d 14h  0s ago
Percentages come from providers. Units include local reservations.
```

Does a row say `unavailable`? Then that reading failed. Check that you are signed
in and that paid extra usage is off. If so, your plan may have other limits than
you named. If it also has one for a few hours, delete `spool-home` and make it again
with `claude-cli-dual` or `codex-dual`. [Accounts and models](providers.md) has every
other choice.

## 4. Take a project

Any Git repository with a test will do. This makes a small one next to
`spool-home`, with an example commit identity local to that repository:

```sh
cd ..
git init -b main my-project
cd my-project
git config user.name "Spool demo"
git config user.email "spool-demo@example.invalid"
cat > mean.py <<'PY'
def mean(rows):
    return sum(rows) / len(rows)
PY
cat > test_mean.py <<'PY'
import unittest
from mean import mean


class Mean(unittest.TestCase):
    def test_two_rows(self):
        self.assertEqual(mean([1, 3]), 2)
PY
cat > checks.json <<'JSON'
{"version": 1, "groups": [
  {"id": "tests", "run": ["python3", "-m", "unittest"], "needs": ["**/*.py"]}
]}
JSON
git add .
git commit -m "Start"
spool check
```

`checks.json` says how the project is tested. Each check runs in a folder with
only the files in `needs`, so its pass can be remembered. The answer begins with:

```text
✓ tests 0.3 s
Status   passed
```

## 5. Let them make one change

Say what to improve, in `spool-home`. A budget of 4 pays for one change.

```sh
cd ../spool-home
cat > improve.json <<'JSON'
{
  "version": 1,
  "repo": "../my-project",
  "aim": "Small, exact sums.",
  "areas": [
    {"id": "mean", "files": ["mean.py"], "tests": ["test_mean.py"],
     "test": ["python3", "-m", "unittest", "test_mean"]}
  ],
  "budget": 4
}
JSON
spool improve run improve.json --plan
```

The plan shows the first request and starts nothing. A request may hold 32 KB. For
larger files, raise `context_bytes` of each worker in `pool.json` before you go on.

Start the workers in the background, and the loop that gives them work. This uses
your plans. The tests that agents write run with your rights.
[A sandbox](sandbox.md) covers those of each job, but not `spool check`.

```sh
spool queue work --all-in --live --for-seconds 3600 > work.log &
spool improve run improve.json --for-seconds 3600
```

One agent writes a change with a test. The other one judges it. Spool runs your
checks on the result and commits it to a branch of its own. With the budget used
up, the loop ends. Stop the workers and read what they made:

```sh
spool queue stop
git -C ../my-project log -p main..spool/improve
```

```diff
    Return 0 for an empty list

    Return 0 for an empty list. Dividing by a length of zero raised ZeroDivisionError.

    Reviewed by codex: An empty list raised ZeroDivisionError before. It now returns
    0, other lists are unchanged, and the new test covers it.

    Spool-Job: improve-main-mean-1
    Written-By: claude

 def mean(rows):
+    if not rows:
+        return 0
     return sum(rows) / len(rows)
```

The agents here were stand-ins with fixed answers. Yours will find something else,
or refuse a change. `spool improve status` says what landed, what was refused and
why. If nothing moves, see [when a job does not get done](queue.md#when-a-job-does-not-get-done).

## 6. Keep going

These pages follow the code on `main`, which can be ahead of the latest
release. Run `spool --help` to see which commands your version has. If an
optional command such as `factories` or `service` is not listed, skip that step
until you update.

- **Take the change.** In `my-project`, run `git merge spool/improve`. Spool can
  also [merge and release by itself](improve.md#give-it-full-authority).
- **Let it run for a night.** Add areas to `improve.json`, raise `budget` and start
  the same two commands with `--for-seconds 28800`. Or [keep them
  running](queue.md#keep-it-running) until you say stop.
- **Ask for something of your own.** In `spool-home`,
  `spool improve idea mean "Skip empty rows."` goes first. For one job with its own
  check, use the [queue](queue.md).
- **Watch.** Open the [app](../desktop/README.md), [Live](live.md) or your
  [phone](phone.md).
- **Find it again.** `spool factories` lists the factories of this computer, the one
  at work first, and starts nothing. The app
  [switches between them](../desktop/README.md#switch-factory).
- **Know the limits.** Read [what all-in may spend](all-in.md) before you connect
  an account that costs money.

To undo everything, run `spool service stop` in `spool-home` if you keep something
running. Then delete the three folders, `~/.local/bin/spool`, `~/.local/share/spool`,
`~/.config/spool/factories` and `~/Library/Caches/spool`, or `~/.cache/spool` on Linux.
The last three hold what updates need, the list of your factories and what
`spool check` remembers.

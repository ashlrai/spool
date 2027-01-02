# From nothing to a first proven change

Install Spool, see it work without an account, connect the agents you already
use, and let them make one change that a test has proven and a second agent has read.

You need Git and Python 3.9 or newer. On macOS and Linux, the installer also needs
curl, trusted CA certificates and a SHA-256 checksum tool. The Windows installer
uses PowerShell and .NET for downloading and checksums instead. From step 3 on you
need two agents you are signed in to, or one and a model on your own computer,
and Node.js 22 with npm if one of them is Claude. An agent can do all of this for
you: give it
[these instructions](../site/llms.txt). Steps 1 and 2 include Windows alternatives.
The later shell examples use macOS and Linux syntax; see the
[Windows adapter notes](providers.md#on-windows).

## 1. Install it

Run both lines for your shell. The second puts `spool` on the path for this
terminal. If you set `SPOOL_INSTALL_DIR`, use that folder in the second line.

**macOS or Linux** (sh, Bash or Zsh)

```sh
curl -fsSL https://spoolsf.com/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
```

**Windows** (PowerShell)

```
irm https://spoolsf.com/install.ps1 | iex
$env:Path = "$env:LOCALAPPDATA\Programs\Spool;$env:Path"
```

For future terminals, follow the installer’s path instructions. To install
the [app](https://spoolsf.com/#get) too, replace `| sh` with `| sh -s -- --app`
on macOS or Linux, or set `$env:SPOOL_APP = 1` first on Windows.

For a manual install, [verify the download](releases.md#check-a-download-before-you-run-it)
before opening it. You can also build Spool yourself with Rust 1.89 or newer.

```sh
cargo install --locked --git https://github.com/ashlrai/spool.git ashlr-spool
```

## 2. See it work

Check that `python3 --version` reports Python 3.9 or newer. On Windows use
`python.exe --version`. Having only the `py` launcher on PATH is not enough.
If `spool-demo` already exists, keep it and use a new name, such as
`spool-demo-2`, in both demo commands and the pool path in step 3.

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

With a copy of the Spool source, you can also
[try an offline repair that takes two attempts](../examples/cycle-repair/README.md)
and see how a failed check guides the second edit.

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
Window            Used      Left  Units left   Reset/end  Reading
claude-short    12.00%    88.00%        8800       3h 0m  0s ago
claude-week     42.00%    58.00%        5800      3d 14h  0s ago
codex-week      31.00%    69.00%        6900      4d 14h  0s ago
Percentages come from providers. Units include local reservations.
```

`short` is a limit for five hours. You see the limits that your plans have.

Does a row say `unavailable`? Then that reading failed, and the lines below the
table say why and what to do. After correcting the cause, try
`spool usage --refresh` again. To make a separate factory, choose a new folder
name and use it throughout the rest of this guide. Keep your existing factory
and its work records. If you move its folder, press **Write it** in
[the inbox](inbox.md) or run `spool pool --moved` in it afterwards, because until
then no agent can start. In a mission of your own that names a file of the old
folder, write the new path yourself. Did you begin with one account? In the
factory, `spool pool --connect codex --track codex` adds the next one.
[Accounts and models](providers.md) has every other choice.

### Optional permissions on a Mac

You can do the offline demo and use the command-line coding agents without
turning on these optional permissions. Choose only those for a feature you use.
Check the app that actually runs that feature: permission for Terminal does
not prove that the Spool desktop app has it, or the other way round.

- **Read teammate replies in Messages:** if you enable reply reading and macOS
  blocks it, see [Read what it answers](persistent-agents.md#read-what-it-answers).
  Full Disk Access lets an app access private files outside Messages as well.
  You can leave it off and choose **GitHub is enough** in Spool's inbox instead.
- **Read usage pages in Chrome:** in **Resources → Usage**, check permissions
  before enabling the Chrome reader. Accessibility allows control of your Mac;
  Automation lets an app control other apps, including Chrome. These are for
  the selected Chrome reader, not a requirement for every model or usage source.
  See [the Chrome reader](browser.md#on-a-mac-without-an-extension).
- **Update the desktop app:** if macOS blocks an app replacement and asks for
  App Management, that permission allows an app to update or delete other apps.
  It is not needed to run your coding jobs. You can decline and use the
  [manual update instructions](releases.md#keep-spool-up-to-date) instead.

Review or remove the permissions yourself in **System Settings → Privacy &
Security** ([Apple's guide](https://support.apple.com/guide/mac-help/mchl211c911f/mac)).
After a change, check again from the app that needs the feature. A sign-in or
a working coding agent does not establish these permissions.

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
spool improve draft ../my-project --aim "Small, exact sums." --budget 4
spool improve run improve.json --plan
```

The first command writes `improve.json`. Each source with a test of the same name becomes an
area that agents may change, here `mean.py` with `test_mean.py`. The plan shows the first
request and starts nothing. Each worker has its own
`context_bytes` limit on the complete [serialized request](protocol.md#write-a-worker),
including the goal, files and feedback. If every considered route rejects the
request for size, the queue reports the required bytes and largest rejected limit.
Use an allowed worker
that can already fit the request, or narrow the files or split the work into
independently checkable jobs while keeping the original acceptance checks.
Set a worker's limit to what its adapter and model actually support.

Start the workers in the background, and the loop that gives them work. This uses
your plans. The tests that agents write run with your rights.
[A sandbox](sandbox.md) covers those of each job, but not `spool check`.

```sh
spool queue work --all-in --live --for-seconds 3600 > work.log &
spool improve run improve.json --for-seconds 3600
```

If no agent can take the request, `spool queue status` shows that it is blocked.
Check `spool access` and the reason in the queue; a waiting request has not
begun writing. The loop may end when its time is up without landing a change.

One agent writes a change with a test. Spool runs your checks on the result and
commits it to a branch of its own. The other agent then reads it and looks for
faults. With the budget used up, the loop ends. Stop the workers and read what they
made:

```sh
spool queue stop
git -C ../my-project log -p main..spool/improve
```

```diff
    Return 0 for an empty list

    Return 0 for an empty list. Dividing by a length of zero raised ZeroDivisionError.

    Spool-Job: improve-main-mean-1
    Written-By: claude

 def mean(rows):
+    if not rows:
+        return 0
     return sum(rows) / len(rows)
```

The agents here were stand-ins with fixed answers. Yours will find something else.
`spool improve status` says what landed, what is wrong with it and what came to
nothing. If nothing moves, see [when a job does not get done](queue.md#when-a-job-does-not-get-done).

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
  at work first, and starts nothing. One on a disk that is away comes back with its disk.
  With `--names` it looks into none of them. With `--everywhere` it also asks the
  [other computers](three-macs.md) of this pool over SSH which ones they have, and says
  which computer has none and which gives no answer that it can read. The app
  [switches between them](../desktop/README.md#switch-factory).
- **Know the limits.** Read [what all-in may spend](all-in.md) before you connect
  an account that costs money.
- **Link this factory to Spool Cloud.** `spool cloud login` prints a short code.
  Then `spool cloud link` and `spool cloud status`. The token stays in the Spool
  home and is not printed again. `spool cloud unlink` takes the factory out of your
  account, and `spool cloud logout` ends the sign-in of this computer.
- **Go on while the laptop is closed.** A second computer
  [takes over by itself](three-macs.md#let-that-happen-by-itself) and gives the work back.

To undo everything, run `spool service stop` in `spool-home` if you keep something
running. Then delete the three folders, `~/.local/bin/spool`, `~/.local/share/spool`,
`~/.config/spool/factories` and `~/Library/Caches/spool`, or `~/.cache/spool` on Linux.
The last three hold what updates need, the list of your factories and what
`spool check` remembers.

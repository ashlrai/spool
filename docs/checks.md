# Run only the checks a change needs

`spool check` runs the checks that a change can affect, side by side, and never
the same one twice. Use the same command by hand, in CI and for
[what lands by itself](improve.md#checks). It needs Git and one file, and no
account, agent or network of its own.

## Get a first list

```sh
spool check --write
```

It looks at what the project runs already: the workflows in `.github`, the
`Makefile`, the scripts in `package.json`, a Cargo project, a Go module and the
settings of pytest. Then it tries each check:

1. It runs once with every file, in a folder of its own. The disk notes which
   files it opens.
2. It runs again with only those. If it fails, it gets what its message names, and
   in the end every file.
3. What passes goes into `checks.json`, and the result says what was left out and
   why.

This takes about as long as two runs of all your checks, once. Packages are
downloaded the way the project does it, with `npm ci` for one. Commands that
Spool does not know as a check are listed and never run, and so is a script or a
target whose name does not say that it only checks. A `checks.json` that is there
stays as it is.

Read the result before you commit it. Then:

```sh
spool check          # what this change needs
spool check --list   # what that would be
spool check --fix    # repair what can be repaired, such as the format
```

## What the file says

```json
{
  "version": 1,
  "tools": [["ruff", "--version"]],
  "groups": [
    { "id": "style", "run": ["ruff", "format", "--check"], "needs": ["**/*.py"],
      "fix": ["ruff", "format"] },
    { "id": "tests", "each": "tests/test_{name}.py",
      "run": ["python3", "-m", "unittest", "tests/test_{name}.py"],
      "needs": ["src/**", "tests/**"] }
  ]
}
```

| Field | What it says |
| --- | --- |
| `run` | The command. It starts at the top of the project, without a shell. |
| `needs` | The files it can use. `*` stays inside a folder, `**` goes through folders, and a leading `!` leaves files out again. |
| `each` | One check for every file like this one. `{name}` is the part that varies. |
| `fix` | How to repair what it finds. |
| `first` | A build that the whole group shares. It runs once, before the checks. |
| `keep` | Folders to hold on to between runs, such as `target`. |
| `from` | Another group whose build these checks use, such as the program in it. `needs` then lists only what they read themselves. |
| `env` | Variables to pass on. Only `PATH` and a temp folder are there by themselves. |
| `on` | The systems it is for: `linux`, `macos` or `windows`. |
| `cores`, `seconds` | How many cores one of them keeps busy, and how long it may take. |
| `tools` | Commands that tell which version is installed. A new one means that every pass is earned again. |

`spool schema checks` describes every field. Before anything runs, `spool check`
names every program that is missing and, for common ones, how to install it.

**`needs` decides what it is worth.** With too many files, everything runs every
time. With too few, the check fails, because its folder holds nothing else. But a
command that looks for its own files, like most test runners, does not miss what
it cannot see. So name folders and endings and not single files, and look at
`needs` when you add a folder or a settings file. A check that uses Git itself
needs another way, because its folder is not a repository.

## How a pass is remembered

A pass belongs to the command, the versions in `tools` and the content of the
files the check could use. As long as these stay the same, it counts: in every
branch and worktree, and after you go back to an older version. It is kept for 30
days. A failure is never remembered. A check that failed first and passed alone
is reported as unsteady and has to pass again.

With `each`, a check first gets only the files that its own file leads to: those
it names or imports, and what they name in turn. If that is not enough, it gets
all of `needs`. That is why a change to one module runs only the tests that use
it.

## Split a slow check

- **One file at a time.** Use `each`. For tests that need a build, name it in
  `first` and the folder it fills in `keep`.
- **By what it reads.** Two commands with their own `needs` are better than one
  that needs both.
- **`cores`** keeps two heavy ones from running at the same time.

Groups with the same `first`, `keep` and `needs` share one build. A group that only
uses what another one built names it in `from`. A build over 3 GB that has grown to three times its first size starts again from nothing, and
one that nobody used for two days is removed. A check that takes a minute more
than ten times its usual time is stopped and counts as failed. So is any after
five minutes, unless `seconds` allows more.

## In CI

Run `spool check` there too, and keep the folder that you name with `--memory`
from one run to the next. Then only what changed runs again. `--part 1/3` gives
each computer its share. See
[this project's own workflow](../.github/workflows/ci.yml).

CI is the place for what your computer cannot do: other systems, and everything
again now and then with `--all`. What needs a secret, publishes or releases is no
check and stays in a workflow of its own.

These checks run with all your rights. A sandbox in the pool covers those of each
job, but [not `spool check`](sandbox.md#what-stays-outside).

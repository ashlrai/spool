# Run only the checks a change needs

`spool check` runs the checks that a change can affect, side by side, and never
the same one twice. Use the same command by hand, in CI and for
[what lands by itself](improve.md#checks). It needs Git and one file, and no
account, agent or network of its own.

Git reads a folder of another user of this computer only after you said `git config --global
--add safe.directory` and its path. That counts for Spool too, here and in every other
command. What the project says of itself does not.

## Get a first list

```sh
spool check --write
```

It looks for what the project runs as a check already: in the workflows in `.github`, in the
`Makefile` and in the scripts of `package.json`. Where none of these runs the tests of a Cargo
project, a Go module, pytest or Python's own `unittest`, it adds the usual command. For Python
that is pytest where its settings, a `conftest.py`, the requirements or a test ask for it. It does
the same for CMake with CTest, Meson, Maven, Gradle, sbt, .NET, Swift, Elixir, PHPUnit, Pest, the
script `test` of Composer, RSpec, Rake, Deno, Dart, Flutter and the tests of Perl in `t` where the
file that begins such a project lies at the top. A rule of a `Makefile` that only builds a test is
no check, and the target that runs it is one. In Python and Node that command is there before the
first test, and passes until you have one. Where nothing there runs the tests of a language, it
looks in the folders below, such as `backend` and `frontend`. Python's own tests run in the folder
of their project there, so that they find its code. Then it tries each one:

1. It runs with every file, in a folder of its own. The disk notes which files it
   reads and which folders it lists.
2. It runs again without the folders of other languages that it never looked into, and
   without pictures and prose if it read none. If it fails now, it gets every file.
3. What passes goes into `checks.json`. The result says what was left out and why.

This takes a while, once. Each check runs at least twice, the first time one after
the other. Packages of Node are [installed once](#install-packages-once) for all of
them. A `checks.json` that is there stays as it is.

More than eight packages with the same command, and with no build of their own, get
[one entry](#split-a-slow-check) for all of them. Eight are tried with every file, and the
others at once with what these needed.

**What it runs.** It knows tools such as `cargo test` and `ruff check`. A script or a
target counts by its name, such as `test`, `lint` or `format:check`. Before Spool
starts one, it reads the scripts, targets and shell files that this one starts in
turn, also before and after it. If a word there says that it does more, such as
`publish`, `docker` or `--write`, it stays out. No other command of a workflow is
run. The result names those that check, such as `tox` or `bundle exec rspec`, among what
was left out. But words are no proof. What does run has your rights, as when you start it
yourself. For a project that you do not know, `spool check --write --list` shows
the commands first and runs none of them.

Read the result before you commit it. What was left out may only need your help:

| It says | What helps |
| --- | --- |
| It needs a shell or values of the workflow | Put the command into a script and run that |
| It runs in a folder of its own | Name the folder, as in `npm --prefix web test` |
| It asks for Git | Start with `git init`, as in `["sh", "-c", "git init -q && git add -A && npm test"]` |
| It fails here, or `npm ci` does | `end` has what it said. It gets no file that Git ignores and does not track, and only the variables that `env` names |
| It fails here already, so the check runs the others | This is about one test, and a few that fail are no reason to have none. Repair it, then take its `--deselect`, `--skip` or `-skip` out of `run`. Spool does this for pytest, Cargo and Go |
| It passes without opening any of the code here | It may do nothing yet, or use an installed copy |
| It ran no test here yet | Write a first test, or let the [improvement loop](improve.md#start) write it. Until then it shows at most that the code compiles |
| No check here reads its code | It names a folder. Add a command that tests what is in there |
| Spool cannot tell that it only checks | If you can, add it yourself |
| Only pytest finds this test | Add a command that runs it |
| None of the commands here finds this test | The same, or put an `__init__.py` into its folder and each one above. For `unittest` a name begins with `test`, for pytest with `test_` |

Then:

```sh
spool check          # what this change needs
spool check --list   # what that would be
spool check --fix    # repair what can be repaired, such as the format
```

## What the file says

One check for each of four languages:

```json
{
  "version": 1,
  "tools": [["rustc", "--version"], ["ruff", "--version"], ["go", "version"], ["node", "--version"]],
  "groups": [
    { "id": "rust", "run": ["cargo", "test"], "keep": ["target"], "cores": 4,
      "needs": ["**", "!docs/**", "!**/*.md", "!checks.json"] },
    { "id": "python", "run": ["ruff", "format", "--check"], "fix": ["ruff", "format"],
      "needs": ["**/*.py", "pyproject.toml"] },
    { "id": "go", "run": ["go", "test", "./..."], "first": ["go", "mod", "download"],
      "env": ["HOME"], "cores": 4, "needs": ["**", "!docs/**", "!checks.json"] },
    { "id": "node", "run": ["npm", "run", "lint"], "first": ["npm", "ci"],
      "keep": ["node_modules"], "needs": ["**", "!docs/**", "!checks.json"] }
  ]
}
```

| Field | What it says |
| --- | --- |
| `run` | The command. It starts at the top of the project, without a shell. |
| `needs` | The files it can use. `*` stays inside a folder, `**` goes through folders, and a leading `!` leaves files out again. With `each`, what has `{name}` in it is only for the check of that name. |
| `each` | One check for every file like this one. `{name}` is the part that varies. |
| `naming` | Of those files only the ones that name this file. With a leading `!` only the others. |
| `fix` | How to repair what it finds. |
| `first` | A build that the whole group shares. It runs once, before the checks. |
| `first_needs` | The files that `first` is made from, such as a lock file. While they stay the same, `first` [does not run again](#install-packages-once). |
| `keep` | Folders to hold on to between runs, such as `target`. |
| `from` | Another group whose build these checks use, such as the program in it. `needs` then lists only what they read themselves. |
| `env` | Variables to pass on. Only `PATH`, `SPOOL_CORES` and a temp folder are there by themselves. Behind a [web proxy](providers.md#behind-a-web-proxy), name `HTTPS_PROXY` and what else your terminal has for it. |
| `on` | The systems it is for: `linux`, `macos` or `windows`. |
| `cores`, `seconds` | How many cores one of them keeps busy, and how long it may take. |
| `tools` | Commands that tell which version is installed. A new one means that every pass is earned again. |

`spool schema checks` describes every field. Before anything runs, `spool check`
names every program that is missing and, for common ones, how to install it.

**Which files there are.** Those that Git tracks, as they are in your folder now, and new
ones that nothing ignores. A tracked file counts also where a `.gitignore` names it, and
where a sparse checkout left it out. What you ignore in every project, as with
`core.excludesFile`, stays out. A file that you told Git to take as unchanged counts as Git
has it. Spool never writes to the index of your project.

What Git keeps in another form, as with Git LFS, git-crypt or `eol=crlf`, a check gets as it
lies in your folder, also [on another computer](#use-another-computer). With `--commit` it
gets what Git would write into a new folder, and what Git LFS has fetched for it. The files of a submodule are not there, and Spool
says so. Only its commit counts, so each check that could read them runs again with a new one.

A check runs in a copy of the project. If its Python packages are in `src`, the check imports
those of the copy, also after `pip install --editable`, which names your own folder.

**`needs` decides what it is worth.** With too many files, everything runs every
time. With too few, it can be wrong: a command that looks for its own files, like
most test runners, does not miss what it cannot see, and passes. So the first list
starts from every file, `**`, and only takes away. What is new counts by itself. Where
`needs` fits no file at all, the check fails and says so. The others run.
Take away more where you are sure. If a check then fails and names a file of the
project that it does not get, the last line of what it said tells you.

No disk notes that a check only asked whether a file is there. Most checks that do
so fail without it, and then get every file. Look out for one that does not mind,
such as a test that skips itself. Some disks note nothing at all, because they are
told to with `noatime`. Then every check gets every file, and the result says so. To tell
what a check tests, Spool then goes by its command.

## How a pass is remembered

A pass belongs to the command, the versions in `tools`, the values of the variables in
`env` and the content of the files the check could use. As long as these stay the same,
it counts: in every branch and worktree, and after you go back to an older version. It is
kept for 30 days. A failure is never remembered, and takes back an earlier pass on the
same files. In a terminal the end of what it said comes last. A check that failed first
and passed alone is reported as unsteady and has to pass again.

Nothing else counts, so tell Spool where something else decides:

- **A version that your folder chooses**, as with `rustup override`, a `.nvmrc` or a
  `.python-version`. A check runs in another folder, and `tools` are asked in one like it.
  So name the file that chooses in `needs`. If a tool says something else in your own
  folder, Spool tells you.
- **A package of Python, or a program that a test starts.** Name a command in `tools` that
  lists it, such as `["python3", "-m", "pip", "freeze"]`.
- **What lies behind a path in a variable**, such as `JAVA_HOME`. The path is another one on
  each computer, so only counts that there is one. Again a command in `tools` says more.
- **A proxy, or a key from the [vault](vault.md).** Use `spool check --all` after you
  changed it.

No value of a variable is written down, only one digest of all that a pass belongs to.

## Install packages once

A check of a Node project needs its packages, and they rarely change. Name the files
that decide which ones these are, and Spool installs them once:

```json
{ "id": "lint", "run": ["npm", "run", "lint"], "needs": ["**"],
  "first": ["npm", "ci"], "first_needs": ["package.json", "package-lock.json", ".npmrc"],
  "keep": ["node_modules"] }
```

`first` runs again when one of these files changes, the value of a variable in `env`, or
the version of Node or of the command itself, if `tools` names it. It also runs again after a check failed, because
the packages can be the reason. On macOS and Linux, groups that install the same way get
a copy of the same packages, which takes about a second. On most Linux disks each copy
takes its full room. On Windows each group installs them once for itself.

In a workspace, `keep` needs the `node_modules` of each member that has one. A new member
can bring another one. Then `spool check` names it, and `first` runs each time until you
add it.

Name every file that `first` reads, also a `package.json` in a workspace and a script
that runs after the install. Spool does not notice one that is missing here. The list
that `spool check --write` makes has every file that the disk saw it read. Leave
`first_needs` out where `first` also builds your own code.

## Split a slow check

The first list has one check for each command. Only you know what your tests look
for by themselves, so splitting them is up to you.

- **One file at a time.** With `each`, a check first gets only the files that its own
  file leads to: those it names or imports, and what they name in turn. Settings that only
  the program behind the tests reads, such as `pyproject.toml`, reach each of them if
  `needs` names the file in full and no other file there does. If it fails with these, it
  gets all of `needs`. So a change to one module does not run every
  test. It goes by the names of files, so all that are called `types.ts` count as
  one. A pattern such as `glob("cases/*.json")` leads to every file with that ending.
  Keep tests that look for files in another way, as with `os.listdir("cases")`, in a
  group without `each`. They would find none, and pass.

  ```json
  { "id": "tests", "each": "tests/test_{name}.py", "needs": ["**/*.py", "pyproject.toml"],
    "run": ["python3", "-m", "pytest", "tests/test_{name}.py"] }
  ```

- **One package at a time.** In a repository with many packages, let `each` name the file
  that each one begins with, and `needs` its folder. What `needs` names besides, they all
  get. A new package then has its check by itself. To leave one out, exclude its file.

  ```json
  { "id": "packages", "each": "libs/{name}/pyproject.toml",
    "needs": ["conftest.py", "libs/{name}/**", "!libs/old/**"],
    "run": ["python3", "-m", "pytest", "-c", "libs/{name}/pyproject.toml", "libs/{name}"] }
  ```

- **One build for all.** For tests that need a build, name it in `first` and the
  folder it fills in `keep`. A change to one test then runs that one, and a change
  to anything else in `needs` runs them all. Groups with the same `first`, `keep`
  and `needs` share one build and take turns in it. What one leaves outside of `keep`
  is gone before the next one starts. A group that only uses what another one built names
  that one in `from`, and lists in `needs` what it reads itself.
- **The slow build only where it is used.** If only some of the tests start your server,
  they mostly name one helper that does it. Make two groups with the same `each`: one with
  `"naming": "tests/server.ts"` and the build of the server, one with
  `"naming": "!tests/server.ts"` and only what a page needs. A change to the server then
  leaves the second group alone. Each new test goes to the right one by itself.

  ```json
  { "id": "tests", "each": "tests/{name}.rs", "needs": ["Cargo.*", "src/**", "tests/**"],
    "first": ["cargo", "test", "--no-run"], "keep": ["target"],
    "run": ["cargo", "test", "--test", "{name}"] }
  ```

- **By what it reads.** Two commands with their own `needs` are better than one
  that needs both.
- **`cores`** says how many of them a check keeps busy, so that heavy ones wait for
  each other. The check finds the number in `SPOOL_CORES`. Outside of a terminal and
  of CI, it also waits for the checks of [other Spool programs](queue.md#keep-room-for-yourself).

When a file that a build got before is gone from the project, `keep` starts from nothing,
because what was made from that file would still be there. Cargo's `target` and
`node_modules` stay, and so does all that comes from `first_needs`.
A build over 3 GB that has grown to three times its first size starts again from
nothing too, and one that nobody used for two days is removed. Of several builds that
were in use at once, all but the first go after two hours. A check that takes a
minute more than ten times its usual time is stopped. So is any after five minutes,
unless `seconds` allows more. A busy computer can be the reason, so it then runs
once more by itself, for up to ten minutes or twice as long as `seconds`. Only after
that it counts as failed. A check that prints more than 100 MB is stopped too, and has failed.
So is one that holds more than half of the memory when the computer has nearly none left.

## Use another computer

Do you have [more than one](three-macs.md)? Name those that may help in `checks` in your
`pool.json`, by the name that a worker has as its `host`:

```json
"checks": ["spool-mini", "spool-studio"]
```

A `spool check` in the project that this factory [improves](improve.md) uses them then, and so
does [what lands by itself](improve.md#checks). For another project, name the pool:

```sh
spool --pool ~/spool-home/pool.json check
```

Spool gives them a check when this
computer is full, or has nothing free for it, and they are likely to be done sooner. It
learns how long each check takes on each computer. `--away` leaves everything they can do to
them, also when there is room here.

A factory with this pool also lets them [prove its changes](improve.md#checks) while this
computer is full, unless its checks run [in a sandbox](sandbox.md). Once the same tests have
passed there with the same versions of `tools`, a change that fails them there has failed, and
its agent hears why. Before that, after five failures in a row and when the time was up, it is
proven here again.

- **What it needs there.** The same system and kind of processor, Python, Git and an SSH
  connection that asks for nothing. Spool sends itself and the files that the checks use,
  each only once. A check that fails there runs here before it counts, because a program can
  be missing there.
- **When it helps.** Nobody used the keyboard or the mouse there for five minutes, it is not on
  its battery, less than half of its processors is busy, and memory and disk have room.
  As soon as somebody comes back, it stops. Only a Mac says when it was last used.
- **How much at once.** Several checks and changes can be there at the same time. They come
  one after the other, and each asks first how busy it is by then. They also take turns for
  cores there, with every other Spool on that computer, and [leave as many
  free](queue.md#keep-room-for-yourself) as you say there. One that finds no room stays here.
- **When it is slow or gone.** After 12 seconds of silence, the check runs here. So does one
  that takes much longer than it did before. While nobody knows yet how long a check takes
  there, it keeps its place in the line here. A computer that says nothing for three seconds,
  such as one that sleeps, keeps no other waiting. For an hour it is asked after the others.
- **What stays there.** Everything is in `~/spool-home/checks`: the files, what was built, and
  a home folder for the programs that the checks start, with the packages they download. The
  checks end with the connection. To take all of it back, delete that folder.

A pass there counts here too, for the versions of `tools` on that computer. If yours are
newer, only CI tells what they would say.

The checks run with your rights on that computer, as they do here. So a change that somebody
else sent stays here, as long as you name no pool. Spool knows it by its branch, which follows
a request or another repository, as after `gh pr checkout`. Without a branch, and in a copy
with another `origin`, nothing leaves this computer either. Did you fetch a change in another
way and not read it yet? `spool check --jobs 4` keeps all of it here.

A `pool.json` that only lies in the project counts for nothing.

## In CI

A workflow can use [Spool Checks](https://github.com/marketplace/actions/spool-checks), the action in this repository. It installs the released
command line, compares the checksum, brings back what passed before, runs
`spool check` and saves what passed, after a failure too.

```yaml
on: [push, pull_request]
jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: ashlrai/spool@main
```

`part` gives each computer its share, such as `2/3`. `only` and `except` name
groups. `version` pins a release, such as `v0.1.10`. The newest is the default.
`since` is [below](#what-a-pull-request-cannot-change). The log shows each check as it
ends, and the reason of each failure at its own end. The run also writes a short summary:
what ran, what was already known, what failed or passed only on the second try with the end
of its log, and the seconds it measured.

Each job remembers for itself, and so does each row of a `matrix` and each image, because
their tools can be different. A pull request from a fork begins with what `main` saved, and
its own runs save nothing.

The same action runs on [a small example](../examples/checks) in
[this workflow](../.github/workflows/example.yml), on Linux, macOS and Windows.
[This project's own workflow](../.github/workflows/ci.yml) still does the same
by hand.

### What a pull request cannot change

A pull request does not have to run what it cannot change. With `--since` and the commit
that it begins at, `spool check` leaves out each check that finds all of its files as they
are there, and `same` says how many that are. Then a red `main` turns no other request red.
A check that ran only with other versions of `tools` so far runs too, so a request that
brings another version is checked with it. With an empty memory Spool cannot know that.
Run everything on `main` after each merge, because only that run looks at them.

```sh
spool check --since origin/main
```

That commit has to be there. A checkout in CI often has only the newest one, so set
`fetch-depth: 0` for `actions/checkout`, or fetch the one that you name. GitHub checks a pull
request out as a merge, and what it is merged into is the first commit before that:

```yaml
      - uses: actions/checkout@v7
        with:
          fetch-depth: 2
      - uses: ashlrai/spool@main
        with:
          since: ${{ github.event_name == 'pull_request' && 'HEAD^1' || '' }}
```

CI is the place for what your computer cannot do: other systems, and everything
again now and then with `--all`. What needs a secret, publishes or releases is no
check and stays in a workflow of its own.

These checks run with all your rights. A sandbox in the pool covers those of each
job, but [not `spool check`](sandbox.md#what-stays-outside).

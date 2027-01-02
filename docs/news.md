# What is new in your tools

The tools Spool runs change every week. Spool reads their official change logs,
lets a worker pick out what matters to you, and can turn a useful change into a
tested job.

## Look

```sh
spool news check
spool news status
```

This reads public pages and nothing else: no account, no agent, nothing about your
computer. It follows the tools of the workers in your pool. `--all` follows everything
it knows:

| | |
| --- | --- |
| Agents | Claude Code, Codex, Gemini CLI, Antigravity, Grok Build (including former Cursor), Devin, OpenCode, Qwen Code, Kimi Code, GitHub Copilot CLI, Goose, Aider |
| APIs | Claude, OpenAI, Gemini, Grok, GLM |
| Models of your own | Ollama, LM Studio, vLLM, MLX, MLX LM |
| What Spool itself is built on | Agent Client Protocol, MCP, Tailscale, Slack, Discord, Tauri |

`spool news status` lists their IDs and, after a check, links to each page and its newest
entry. Grok Build and former Cursor are one product brand; the `grok-build` and `cursor`
source IDs are retained for their separate change log feeds. See [their connection paths](providers.md#grok-build).
`check --source lm-studio,codex` reads exactly those, this once. Name the program
behind a `local` worker that way, because the pool does not say which one it is.

A page that could not be read stands under **Failed** with the reason, and its last entries
stay. The next check tries it again.

It also looks, at most once a day, whether the pages of the [offers](offers.md) that fit your
accounts still name the same amounts.

The first check goes back two weeks, or two entries where a page has no dates. Later ones
show only what is new. Betas, nightly builds and release candidates are left out.

## Check locked dependencies

```sh
spool news advisories path/to/package-lock.json
spool news advisories path/to/yarn.lock
spool news advisories path/to/Gemfile.lock
spool news advisories path/to/Cargo.lock
spool news advisories path/to/uv.lock
spool news advisories path/to/Pipfile.lock
spool news advisories path/to/requirements.txt
spool news advisories path/to/go.mod
spool news advisories path/to/go.sum --fixes
```

This sends registry dependency names and exact locked versions to [OSV](https://osv.dev/).
It supports npm lockfiles (versions 2 and 3), pnpm lockfiles (`pnpm-lock.yaml`,
versions 6 and 9, which pnpm 8 and newer write), the `yarn.lock` of Yarn 1 to 4,
Bundler lockfiles (`Gemfile.lock`
or `gems.locked`), Cargo-generated `Cargo.lock` files (versions 3 and 4), uv
lockfiles (`uv.lock`, version 1), Poetry lockfiles (`poetry.lock`, version 2), Pipenv
lockfiles (`Pipfile.lock`, spec 6), the exact
versions in a requirements file, and Go module files (`go.mod` and `go.sum`).
It needs no account, pool or worker and does not install
dependencies or run project code. Only scan projects whose dependency names and
versions you are allowed to share.

The report lists matching advisory IDs, the number of distinct versions checked
and the number of lockfile entries skipped, such as local links or dependencies
from other registries. Bundler sources that mix RubyGems.org and another registry
are skipped because the lockfile does not say which registry supplied each gem.
A pnpm lockfile does not say it either, so Spool reads where pnpm's settings for the
project, your account and this computer name a registry. A scope with a registry of its
own is skipped, and a project with another one for everything is not checked.
Yarn 2 and newer leave it out too, and Spool reads `.yarnrc.yml` in the project, in the
folders above it and in your home folder. Yarn 1 writes the registry into the lockfile.
A requirements file is not checked, and not repaired, if packages can come from another
place than PyPI. Spool looks at the options in it and in the files that it takes in, at
the command that pip-compile or uv wrote into it, and at pip's settings for your account
and this computer. A `--index-url` in the file counts more than the one in the settings.
Spool does not see an index that only a command line or a virtual environment names.
Platform builds of the same gem version are checked once.
Cargo entries are checked only if the lockfile records a crates.io source;
local, Git and alternate registry entries are skipped.
Pipenv entries must be exact version pins from the public PyPI index with TLS
verification enabled. If the lockfile lists multiple indexes, entries without
an explicit index are skipped.
Go checks each file on its own. A `go.mod` scan checks exact requirements and
versioned replacements, skipping local replacements and excluded versions.
Modules that you told Go to keep private, with `GOPRIVATE`, `GONOPROXY` or `GONOSUMDB`
in the environment or `go env -w`, are skipped.
`go.sum` checks module archive entries, not metadata-only `/go.mod` checksums, and
can include versions no longer in use. Neither scan resolves the selected build
list, reads `go.work`, or checks the Go toolchain or standard library. Go versions
are reported without the leading `v`, as used in OSV.
A match means the version is affected, not that your code reaches the vulnerable
behavior. The command does not change files or queue a repair.

Add `--fixes` to look up the matched advisories. Each finding then includes a
`fixes` entry for each advisory:

- `reported`: OSV lists these fixed versions for the package. A version may be for
  a different release line. Check that a candidate is available, clears the other
  advisories and passes your project's tests before taking it.
- `not_listed`: the advisory names no fixed version. This is not proof that
  no fix exists. Until one is known, remove or replace the dependency and verify
  that it is absent from the lockfile.
- `unavailable`: the advisory could not be read or did not describe that package.

## Test npm repairs

```sh
spool news repair path/to/project example-package GHSA-xxxx-yyyy-zzzz 1.2.3
spool news repair path/to/project --all
```

Pick a package, advisory and exact fixed version from `advisories --fixes`, or
use `--all` to find and try repairs for every package in the lockfile that comes
from the public registry, also for those that only another package brings.
This opt-in step needs Git and npm on Linux or macOS. It uses the project's
committed files, without touching its checkout. The npm project may be inside
a larger Git repository. It needs a version 2 or 3 lockfile, and it may have
workspaces, which share that lockfile. Both versions are checked with OSV. Installation scripts are disabled;
run this only on a project whose own `npm test` command you trust.

A project with a `pnpm-lock.yaml` and no `package-lock.json` is repaired with your own
pnpm in the same way, and tested with `pnpm test`. A version that its packages share in a
`catalog` moves in `pnpm-workspace.yaml`. Settings of the project hold for the repair too:
where `minimumReleaseAge` keeps out what was released a moment ago, the fix has to wait.
Use the pnpm that wrote the lockfile. Another version can write more of it anew than the
repair needs, and then Spool refuses the repair.

Spool tests no repair yet for Yarn and for version 6 of the pnpm lockfile, which pnpm 8
writes. There, [look up the fixed versions](#check-locked-dependencies) with `--fixes`,
take one with your own tool and run your tests.

A repair changes as little as it can:

- If the ranges in place allow the fixed version, only `package-lock.json`
  changes.
- If the range in `package.json` leaves it out, that range moves and keeps its
  form: `~1.0.0` becomes `~2.0.0`, and an exact version stays exact. With
  workspaces, only those change whose range is too narrow.
- If only another package asks for the vulnerable version, the report names it
  in `brought_by`. If the range of that package leaves the fix out, or no version
  is fixed, Spool updates that package as far as your own ranges allow. `fixed` is
  then the version that comes with it, or `null` if nothing needs the package any more.
  If that does not help, the reason says who asks for which version.

What the fixed version itself needs may change with it. A repair that would
change anything else, take a package from another registry or bring in another
vulnerable one is refused.

`--all` groups advisories by vulnerable version. Each candidate is checked against
OSV and tested on the same committed baseline, independently of other fixes.
The packages that `package.json` names come first. After 25 minutes no other
repair starts, and what is left says `not_tried`.
The report includes at most one passing patch per version and counts those patches
as `tested_repairs`. If OSV lists no fixed version, it reports that and suggests
removing or replacing the dependency; unavailable fix evidence and failed
attempts are reported separately. A patch that passes alone is not proof that
it works in combination with the other patches.

A fixed version can bring, move or drop other packages in the lockfile. The report
lists these in `also_changed` with their versions before and after.

Each repair report says `reached: imported` with a file and line, `not imported`
if the scan found no match, or `unknown` if it could not rule out an import.
The method scans committed JS and TS source for literal imports, re-exports and
`require` calls, including package subpaths. It counts possible TypeScript
type references as imports and labels them because compilation may erase
them. It does not scan dependency trees or run code to find imports.
Computed module names, JSX markup, or files the scan
cannot read or cover can leave a result unknown.
This is evidence about a package import, not whether vulnerable functions run.

Go, Cargo, PyPI and RubyGems use the same report fields. Their methods look
for Go import paths under the selected module, Rust `use` or `extern crate`
declarations and paths such as `regex::Regex` (hyphens become underscores), Python `import` or `from`
declarations, and literal Ruby `require` calls. The Python scan uses
`top_level.txt` only when the name is recorded in the lock entry. Otherwise
it marks the normalized distribution name as a guess. Ruby compares the first
require path segment to the gem name; the two names can differ. The scans
read committed source as data, including tests and examples, without running
it. A known dynamic loader or a source file the scan cannot cover leaves
unmatched pins `unknown`. A literal match still reports its file and line.
For renamed Cargo dependencies, the scan uses the Cargo.toml dependency
key. Otherwise, a negative result labels the normalized crate name as a
guess because the library can have a different name.

Nothing is applied, committed, queued, opened as a pull request or merged.
To propose the repairs, see [Improve](improve.md#propose-tested-npm-repairs).

## Test Go repairs

```sh
spool news repair path/to/module --ecosystem go example.org/module GO-2026-1234 v1.2.3
spool news repair path/to/module --ecosystem go --all
```

Use Git and Go on Linux or macOS. Start with committed `go.mod` and `go.sum`
files in a standalone module without replacements or a vendor tree. Spool checks
every module that `go.mod` names, also those marked `// indirect`, at the version
that Go selects. For these it names the modules that ask for them in `brought_by`.

It takes the fixed version with `go get`, and Go raises what that version needs.
A `go.mod` that was tidy stays tidy. A repair is refused if it changes anything
else, or if it brings in another vulnerable module. Sometimes a fixed version
needs a newer Go. Then the `go` line changes too, and the report says so in
`go_version_upgrade`. Run it only if you trust the project's tests: Spool runs
`go test -mod=readonly -count=1 ./...` and requires at least one passing test.

`--all` tries each module independently and suggests removing or replacing one
when OSV lists no fix. A failed test produces no patch. After 25 minutes no other
repair starts, and what is left says `not_tried`.
To propose or publish passing patches,
see [Improve](improve.md#propose-tested-npm-repairs).

## Test Cargo repairs

```sh
spool news repair path/to/crate --ecosystem cargo example-crate RUSTSEC-2026-0001 1.2.3
spool news repair path/to/crate --ecosystem cargo --all
```

Use Git and Cargo on Linux or macOS. Start with a package or a workspace with
committed `Cargo.toml` and version 3 or 4 `Cargo.lock`. Spool checks every
crate in the lockfile that comes from crates.io, also those that only another
crate brings. It skips crates from a path or from Git and does not repair
vendored projects or projects with Cargo source configuration.

Where the requirements in place allow the fixed version, only `Cargo.lock`
changes. Where your own requirement leaves it out, that one moves and keeps its
form: `"~1.0.0"` becomes `"~2.0.0"`, and every other byte of `Cargo.toml` stays.
In a workspace that can be a member, or `[workspace.dependencies]` at the root,
and the tests run with `--workspace`.
If only another crate asks for the vulnerable version, the report names it in
`brought_by`. If the requirement of that crate leaves the fix out, Spool updates that
crate the same way as for npm.

Each candidate gets its own checkout of the scanned commit, Cargo home,
and build directory. Spool reports a lockfile format upgrade from 3 to 4 if
Cargo makes one. It rejects patches if anything changes that the repaired crate
does not need, if they bring in another vulnerable crate, or if
`cargo test --locked` fails or runs no passing tests. After 25 minutes no other
repair starts, and what is left says `not_tried`. Run this only if
you trust the project's tests. The report suggests removing or replacing the
crate when OSV lists no fix. To propose or
publish passing patches, see [Improve](improve.md#propose-tested-npm-repairs).

## Test PyPI repairs

```sh
spool news repair path/to/project --ecosystem pypi example-package GHSA-xxxx-yyyy-zzzz 1.2.3
spool news repair path/to/project --ecosystem pypi --all
```

Use Git on Linux or macOS, uv, Poetry, Pipenv or pip, and pytest in the project's
dependencies. Run this only if you trust the project's tests.

**uv:** With a committed `uv.lock`, Spool checks every package in it that comes from
PyPI, also those that only another package brings. Where the requirements in place
allow the fixed version, only `uv.lock` changes. Where your own requirement leaves it
out, that one moves in `pyproject.toml` and keeps its form: `~=1.0.0` becomes `~=2.0.1`.
A limit such as `<2` stays, and then there is no repair.
If only another package asks for the vulnerable version, the report names it in
`brought_by`. Where that package leaves the fix out and your project allows a newer
one of it, both move. Otherwise the reason says who asks for which version.
Spool rejects a patch if it changes anything else, takes a package back to an older
version or brings in another vulnerable one. It runs `uv run --locked python -m pytest`,
with the extras and groups that hold pytest or the repaired package, and for a
workspace with `--all-packages`. After 25 minutes no other repair starts, and what is
left says `not_tried`.

**Poetry:** With a committed `poetry.lock` of Poetry 1.3 or newer, Spool does the same with
your own Poetry. A range in `pyproject.toml` that leaves the fix out moves if it has one of
the forms `^1.0`, `~1.0`, `~=1.0` or an exact version. It runs `poetry run python -m pytest`
in an environment of its own, with all groups and extras, and with a Python that the project
allows, if this computer has one. A newer Poetry than the one that wrote the lockfile will do:
what the repair does not change stays word for word. Only Poetry 1 cannot repair a lockfile
of Poetry 2.

**Pipenv:** With committed `Pipfile` and `Pipfile.lock` files, Spool repairs
exact direct PyPI requirements written as strings, such as
`example-package = "==1.2.2"`, where the lock identifies the default public
index. It skips VCS, path, and private-index pins. It rejects changes to other
locked packages and runs the project's suite with `pipenv run python -m pytest`.

**pip:** Without one of these lockfiles, Spool repairs the exact versions in
`requirements.txt`, such as `example-package==1.2.2`. Only the versions change, and every
other byte stays. If pip says that another package there does not fit together with
the fixed version, that one moves too, to the newest version that fits. The checks run in a
new virtual environment with the Python that runs Spool's own scripts. It gets
`requirements.txt` and, if there is one, `requirements-dev.txt`, `requirements-test.txt` or
`dev-requirements.txt`. If that one holds the same version, it moves there too. If pytest is among them, Spool runs `python -m pytest`, otherwise
`python -m unittest discover`. In a file with hashes, each version that moves gets the
hashes of all its files from PyPI, and pip checks them before the tests. If the fixed
version needs a package that such a file does not name, the report says which. If a
`requirements.in` leaves the fixed version out, the report says so, because
`pip-compile` would take the repair back.

Each candidate gets a separate checkout, virtual environment, and caches. A failed
run or a run with no passing tests yields no patch. The report suggests removing or replacing the dependency if OSV
lists no fix. To propose or publish passing
patches, see [Improve](improve.md#propose-tested-npm-repairs).

## Test RubyGems repairs

```sh
spool news repair path/to/project --ecosystem rubygems example-gem GHSA-xxxx-yyyy-zzzz 1.2.3
spool news repair path/to/project --ecosystem rubygems --all
```

Use Git and Bundler on Linux or macOS, with committed `Gemfile` and
`Gemfile.lock` files. Spool checks every gem in the lockfile that comes from
RubyGems.org alone, also those that only another gem brings. It skips gems from
Git, a path or a private source.

Where the requirements in place allow the fixed version, only `Gemfile.lock`
changes. Where your own requirement leaves it out, that one moves and keeps its
form: `"~> 1.0.0"` becomes `"~> 2.0.0"`, and every other byte of the `Gemfile`
stays. A limit such as `"< 2"` stays too, and then there is no repair.
If only another gem asks for the vulnerable version, the report names it in
`brought_by`. Where that gem holds the old version and your `Gemfile` allows a
newer one of it, both move, as with the parts of Rails. Otherwise there is no
repair, and the reason says who asks for which version.

Each candidate clones the scanned checkout and gets its own bundle path and
gem home. Spool rejects a patch if it changes a gem that could have stayed, takes
one back to an older version or brings in another vulnerable gem. It runs
`bundle exec rake test` after a frozen install, or `bundle exec rspec` where the
project has RSpec and its `spec` folder, or both where it has both. It returns no
patch if one fails or does not report at least one passing test. After 25
minutes no other repair starts, and what is left says `not_tried`. Run this
only if you trust the project's Gemfile and tests. The report suggests removing
or replacing the gem if OSV lists no fix.
To propose or publish passing patches, see [Improve](improve.md#propose-tested-npm-repairs).

## Have it read for you

```sh
spool news read --resource claude,codex --live --all-in
```

One worker reads the new entries in one call and returns up to twelve findings:
what changed, and what to do about it. What does not fit waits for the next call. If the
worker is out of usage, the next one does it. With nothing new there is no call. The app shows the findings at the top of
**Updates**, which opens from Settings or Search. The [leader](lead.md) knows them too,
and in a [chat](chat.md) you send `news`.

A finding is how an agent read a page. Follow the link before you act on it.
`spool news dismiss ID` puts one away.

## Turn one into a change

If a finding calls for a change in your code, write a
[mission](protocol.md#the-mission) that says which files may change, the test file
among them, and which tests run:

```sh
spool news improve FINDING --mission mission.json --test-file tests/test_client.py
```

There is no failing check yet, so the change has to bring one. It counts only if:

1. it changes a test file that you named,
2. your tests pass with it, and
3. the same tests fail when everything else is put back as it was.

A change that holds nothing but the test has nothing to prove, and Spool says so before
anything runs. A test that fails once and then passes on the same files, without the
change, is called unsteady and counts for nothing.

The agent hears what is missing and may try again if the mission has
`attempts` left. The result is a patch in the [queue](queue.md).

`spool prove` asks these three questions about any change. Start it in the changed
folder:

```sh
spool prove --original ../before --test-file test_app.py -- python3 -m unittest
```

In Rust, tests often stand in the source file. Name that file. Of what is in it, only the
items under `#[cfg(test)]` stay, and its code is put back as it was. That the two do not build
together proves nothing if the reason is not in the module of the tests, and nobody can tell if a
method or a field inside the code is for tests alone and new. So keep what only tests need in
their module. A new source comes without its code, and with the line above it that names it.

The tests run without the change in a copy, so they can also fail for want of packages, of a
submodule or of something beside the folder. Spool puts the change into that copy as well. If
they fail even then, it says so and calls nothing proven.

`--failing` is for tests that fail before the change already: it needs no new one then.
`--planted` is for the first tests of code that stays as it is. Spool puts small faults into
the files of the folder, one at a time, such as a comparison turned round, and the tests have
to fail for at least half of them. One with which a Cargo or Go project does not build does not
count. In Rust you can name the source, if only its tests are new. It needs `--project`.
`--shorter` in place of the test files asks for less code. It counts neither what a tool put
into the folder, nor what Git leaves out, nor what a link names. It refuses a change to a
test, also to one that stands beside the code, and a file of the tests that lost a line. So it
does a change to what says which tests run, such as a `Makefile` or `conftest.py`.

If the folder holds only a few files of a larger project, `--part` runs the tests without the
change on the same few, because another test of the project can fail for reasons of its own. A job
of the queue does that by itself. To test them in the whole project, `--project` names the Git
repository to put them in, `--at` the commit and `--memory` a folder for what the
tests build.

If the test command fails with the change, Spool runs it once more in the same
folder, reusing what it built. A timeout is reported without a retry.

A change can make an old test say less and still pass. So if it touches a test that was
there, or a setting of the tests such as `conftest.py`, the tests as they were run once more at the
end, on the new code. What they expect can stand in a file of its own, such as `expected.json` or
one in a folder `tests`, and is put back with them. A page or a README that a test names stays as
the change left it. If they fail twice, the change is still proven: a test can have been wrong,
or something else is wanted now. But `old_tests_that_fail` names them in the answer, in the
row of the job in `spool queue status` and in its record, and one sentence tells whoever
reads the change. Of a Rust source file only the tests go back. Any other file that holds both
code and tests goes back whole if you name it as a test file.

## Let it run by itself

```sh
spool upkeep configure --all-tools --news --news-reader claude,codex
```

This only saves what you allow. The open app or
[a timer of yours](integrations.md#let-it-happen-by-itself) then does it when no agent
works, and installs updates of your tools too. Leave out `--news-reader` to only collect.

Do you work on Spool itself? With `--improve mission.json --improve-test
adapters/test_worker.py`, a finding that calls for a change in Spool's own code becomes
a job, one at a time. If you edit the mission, you have to approve it again.

With the same permission, an [offer](offers.md) whose page no longer shows the same amounts
becomes a job too. An agent gets the text of that page and may change only the row of that
offer in `docs/offers.md`. A program checks that no other line changed, that no link came in
and that the page shows each new word and number. Whether they are put together rightly, no
program can tell, so read the change before you take it. The same change is tried once, and what
an agent could not solve stays in `spool offers` for you, until the day under Until has passed.
Look at that day and at what the offer takes from you, under You give, yourself. No job may
change these two.

## Why this is safe

Somebody else writes a change log, and a page can be tampered with. Addresses are
fixed in Spool, and links stay only if they lead to the maker's own site. Markup and
invisible characters are removed. The reader fills in a small form, and an answer
with a link in it is refused. No finding can name a command, a file, a permission or
a budget. Those come from you.

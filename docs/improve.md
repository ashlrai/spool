# A project that improves itself

`spool improve` keeps a project getting better without being asked. Each round
takes one part of it and one question, such as "find an input this handles
wrong". A worker proposes a single change with a test that fails before it and
passes after it. A test that takes four times as long as the last time, and five
minutes more, counts as one that fails.

A change that proves itself this way runs through every check of the project,
together with all that landed before it, and becomes one commit. Several that wait
share one run, while the next ones are written. If a check fails, only that one runs
again on some of them, until Spool has found the change that breaks it. The others go
on without it. A check that fails without any of them is nobody's fault: `trouble` in
`spool improve status` names it, and Spool tries again every five minutes. With
[`ship`](#give-it-full-authority) most checks run on GitHub instead.

A worker **on another account** then reads [what landed](#judge-after-or-before) and
names what is really wrong with it. That is repaired next.

One question asks for a leap: ten times fewer steps, calls or kept bytes, not ten
percent, with a test that counts them. That change may be as large as it has to be.

Another one is different: say the same in less code. It needs no new test and
may not touch the ones there are, also not those that stand beside the code, as in
Rust. The change has to leave fewer lines and fewer characters of code, not
counting comments, and whoever judges it looks for any input that would now end
differently. `lines` in `spool improve status` is what landed changes added or
removed.

What failed, was refused or taken back goes into the next request with the reason, so that
the same idea does not come back. A job that touches lines another landed job wrote in
the last three days sees that job's title and reason. If it decides otherwise, it says
why. Without that reason the change is not written. A repair needs none for the change that it repairs. When several fail for one reason, the [leader](lead.md#when-the-loop-fails-for-one-reason) hears of it. A part rests once no question finds anything new, and wakes up when
its files change. If one of them is gone, not there yet, a symbolic link or no UTF-8 text, that
part waits and the others go on. `missing` in `spool improve status` names the file. A path the project
deleted is dropped from the area. If the listed tests are gone, or the area's command
names another test, the loop uses the one that the command names, or the usual test
beside the remaining source.
An area left with no files is left out, and `missing` names the first that it lacks.

An area whose tests are not there yet, and never were, gets them first. That job brings only
tests. They have to pass on the code as it is, and then Spool puts small faults into the code,
one at a time, such as a comparison turned round or a number that is one off. Tests that miss
more than half of them are refused. So is any change to the code. Once they have landed, the
area goes on like any other. Until the first such job has landed, no second one starts, and
after three in a row that came to nothing there is none for a day. Where the code has nothing
that a fault could be put into, the area waits. What you ask for there brings the first test.

Before a writer is asked, the area's test command runs on the base. If it fails, no change
can prove itself there, so the area waits and `failing` in `spool improve status` says so,
with the last line that it printed. It runs in a copy of the project without the packages in
your folder, so let the command install them, as in `["sh", "-c", "npm ci && npm test"]`.
It is tried again on every new commit, because the repair can be in another file, and after
you change the command. Three things do not wait:

- If the same command passed here before, the loop asks for a repair at once, and shows what
  came in since. It does so once each time the tests break, and not when they only took too
  long.
- An issue called "Repair main".
- An idea of yours that names the failing test.

The repair of the loop and of such an issue needs no new test, because one fails without it
already. Whoever judges it looks for a test that says less than before. If a test itself is what
somebody broke, such a repair may put the tests of the part back exactly as they were when they
passed. With `ship` a judge reads that before it is merged. Any other change of tests alone proves
nothing. What your own idea asks for brings a test, like any other change. One at a time begins
even when as many jobs are out as may be, or when another job has that part.

Without `ship` the project's own checks can run the same test. If they fail on the last commit
when the loop begins, it asks for that repair alone, and lands nothing else before it. If no such
repair is on its way, it ends and says which check fails. Your [inbox](inbox.md) says so too, and
it names a part whose tests are still broken after the try of an agent.

With [`ship`](#give-it-full-authority), parts whose files somebody else changes on a pushed
branch come last, until that branch is merged or had no commit for a day. Whoever lands
second mostly has to begin again. What you, an issue or a fault asks for does not wait.

Each request also says what was measured. Spool records [what agents do in a
call](live.md#follow-a-call-step-by-step), so a request lists how long recent
work on those files took and what was done again or for nothing. For a part that
runs agents itself, set `"all_runs": true` to list all recent work.

## Start

Your project needs [checks](#checks) and a [pool](../README.md#connect-what-you-have)
with workers on at least two accounts. Commit the project, `checks.json` included,
because only committed files count. Then let Spool write `improve.json` beside your
`pool.json`:

```sh
spool improve draft ../my-project --aim "A small library for exact sums. Correct first, then fast."
```

In the app, the Improve page does this and the rest for you: choose the project there, look
at what it says, and press **Start improving**.

Each source with a test of its own name becomes an area, such as `src/mean.py` with
`tests/test_mean.py`, or `mean.ts` with `mean.test.ts`. So does a source in Rust that holds
its own tests. In C and C++ the header of a source goes with it, also from another folder.
What runs just these tests comes from `checks.json`. A source without a test becomes an area
too, and the loop writes its first tests. They go where the sources around it have theirs,
and in Rust into the source itself. In a project in Go, Node or Python without any test they
go beside the source. That is not so in C, or where the code has nothing that a
fault could be put into. The answer names these sources. In a project with more than 256 areas, those with a
test come first, and of them those that changed last. No agent starts, no test runs, and a
file that is there stays as it is. Correct by hand what the names cannot say:

```json
{
  "version": 1,
  "repo": "../my-project",
  "aim": "A small library for exact sums. Correct first, then fast.",
  "areas": [
    {
      "id": "mean",
      "files": ["src/mean.py"],
      "tests": ["tests/test_mean.py"],
      "test": ["python3", "-m", "unittest", "tests/test_mean.py"]
    }
  ],
  "budget": 200
}
```

With `"find_areas": true` the loop looks for areas in the same way by itself, when it begins
and whenever the project has a new commit. So a source that is new, or gets its first test,
becomes one too. What `areas` lists stays as it is, and the list can be left out.

```sh
spool improve run improve.json --plan
spool queue work --all-in --live --for-seconds 21600 &
spool improve run improve.json --for-seconds 21600
```

Both end after six hours. Spool can also [keep them running](queue.md#keep-it-running).
What you commit meanwhile to the branch that was checked out when the loop began, it takes
in by itself. If such a commit fails the project's own checks, the loop goes on without it
until the next one, and your [inbox](inbox.md) says so. With [`ship`](#give-it-full-authority), all that comes from GitHub instead.

`budget` counts units, one for each call unless the pool says more. A change sets
aside one for each of its `attempts`, usually two, and a call that judges sets aside
two. When too few are left, the loop says so and asks for nothing new. Raise it and start the
loop again to go on. `stuck` in `spool improve status` says so too, and your
[inbox](inbox.md) if an issue or an idea of yours waits for it.

Three changes are under way at once. While places of your plans stay empty, more start.
They come from your ideas and issues first, then from areas where at least half of the
last changes landed. Nothing is made up to fill a place. The places of a plan that is
[used up before its reset](usage.md#what-will-be-left) at this pace do not count, and
nothing more starts while a check waits for a free core on this computer. For a fixed
number, set for example `"backlog": 6`.

A change that no agent can take now, for example because its files are too large for all
of them, keeps its files and gives its place to another one. So does one whose agent asked
you something. Until somebody can take it, the loop asks for no other change that needs as
much, unless it is for an idea of yours. `spool improve status` says why it waits, and
`too_large` in a plan says so before.

To keep a large pool busy, set `"at_once": 8`, or `"at_once": "auto"` to follow free
slots. Areas that share a file never run together. What is accepted while the checks of a
landing run lands together after it, with one more run of them. One that breaks a check is
found and left out, and a patch that no longer fits goes back for another try. Without
`at_once` the loop keeps the pace above.

`--plan` shows the first requests and starts no agent. Changes land on the branch
`spool/improve`. Your own checkout is never touched. Read them in the project
with `git log main..spool/improve`, or see what was refused and why with
`spool improve status`. It shows what is open and the last 20 changes that ended. A change
that is `ended` waits for the loop, because its job is over and the loop has not looked yet.
`--all` shows every one, and how far each area is. `nothing_because` counts the changes that
came to nothing by their reason, the most frequent first: which of their own tests failed, or
that no agent answered, the calls broke off or somebody cancelled the job. Every such change
keeps a reason. The next request gets that reason too, but only where it says something about
the change.

Some parts need a worker that can try things out, such as a page in an app. Give
the workers that [use their own tools](providers.md#let-an-agent-use-its-own-tools)
`"capabilities": ["tools"]` in the pool and that area `"requires": ["tools"]`.
An area can have its own `aim`.

A source that holds its own tests, as most do in Rust, stands in `files` and in `tests`. A
change there needs a new test below `#[cfg(test)]` that fails without the rest of it, and one
that only makes the code shorter has to leave the tests as they are. A `test` that runs them
is for example `["cargo", "test", "parser::"]`.

If the project has an `AGENTS.md` with a section `## What we want now`, every request and
every judge gets that too, from the newest commit on the loop's branch. So agents that
work there by themselves and those of the loop want the same, and one commit changes it.
Keep it below 4,000 characters, because the rest is left out.

Have an idea of your own? It goes first:

```sh
spool improve idea mean "Skip rows that are empty instead of failing."
```

Leave the area out if you do not know it, or if your idea needs several:

```sh
spool improve idea "Say amount in place of cents everywhere."
```

An agent finds the area then, or [splits your idea into parts](#take-work-from-issues) that are
done one after the other. `ideas` in `spool improve status` says how far each one is. If yours
fits nowhere, your [inbox](inbox.md) asks where it belongs.

An idea has room for 2,000 characters. Spool refuses a longer one, so nothing of it gets lost.

It goes out again if its change no longer fits what landed meanwhile, if the shift began
again with other options, or if an error stopped the job or no agent gave an answer that
could be used, unless that is the third time in a row. To give an idea up, cancel its job. If
its area gets another name or is split, the idea goes to the one that has most of its files.
While none has any, it waits, and `waits` in `spool improve status` says so. The same is true of
each part of an idea, and if none has its files, your inbox asks what to do.

Pause new requests. Work already out still finishes, and what was accepted still
lands and ships:

```sh
spool improve pause
spool improve continue
```

`continue` does not start the loop.

You can move the project. Correct `repo` in `improve.json`, if it names another folder now,
and start the loop again. If Git was cut off in the loop's own folder, such as with the
power, the next start removes the locks that are left there and on its branch. A folder that
Git cannot use any more is made again. What was in it stays beside it as `tree.broken-1`,
until that happens once more.

On macOS and Linux, a proof can copy [packages already installed by a check](checks.md#install-packages-once).
Set the area's `test` to the check's install and test commands joined by `&&`,
for example `["sh", "-c", "npm ci && npm test"]`. Both runs get their own copy
when the check has matching cached packages. Otherwise the original command
runs as written.

If an area's tests can run at the same time without sharing any writable
resources outside their checkouts, set `parallel_proof_seconds` on the area.
It gives each proof run that many seconds, from 1 to 890. The upper limit
leaves room for four runs, two with the change and two without it, and for checkout
setup within the one-hour job limit. A loop that already ran with more, up to 1190, goes
on with it and says so.
With two or more allotted
cores, the two versions run in separate checkouts. Tests that need to reuse
one build folder still run in order unless both can use independent copies
of cached packages. A timeout in either version does not prove a change.
This does not skip or replace the landing checks.

## Propose tested npm repairs

One line lets Spool repair vulnerable packages in every project of the repository, in
npm, Go, Cargo, Python and Bundler projects alike:

```json
"repair_prs": "main"
```

Spool finds the projects by their committed lockfiles and opens one pull request against
`main` for each repair that passes the tests of its project. It leaves out folders named
`node_modules`, `vendor`, `fixtures` and `testdata`. A project that cannot be tested is
listed as `skipped` with the reason. Nothing is merged by itself.

To choose the projects, or to have the repairs only as local branches, use the keys below.
An ecosystem with a key of its own keeps to it.

For an npm project, name the area allowed to change both its
`package.json` and its `package-lock.json`. The project may be in a folder, such as
`desktop/package.json` and `desktop/package-lock.json`. With more than one in the
area, each gets its own repairs. If the project has workspaces, add the
`package.json` of each one that a repair may change. For a project of pnpm, name
`pnpm-lock.yaml` instead, and `pnpm-workspace.yaml` too if it has a `catalog`:

```json
"npm_repairs": "dependencies"
```

Run `spool improve repairs improve.json` to use
[`spool news repair --all`](news.md#test-npm-repairs). The command does nothing
without `npm_repairs` or one of the other keys here. Run it only if you trust the project's `npm test` script.
It creates one local `spool/npm-repairs/…` branch per tested vulnerable version.
Most of them change only the lockfile.
Every branch starts from the same tested commit and contains only its own
repair. A repeat does not overwrite an existing proposal. Versions without a
tested repair still appear in the report, including mitigation when available.

When `repair_prs` or any ecosystem's `*_repairs` key is set, `spool improve run improve.json`
also runs a repair pass. It checks immediately and then again and again while the
loop is running. Between two passes the loop does its own work: for five times as
long as the pass took, and never less than `--interval-seconds` (15 seconds by default). Use
`--for-seconds` to keep checking for new advisories; without it, the command
makes one pass. A paused loop or a plan does not start repairs.

A pass that takes over eight minutes gets a shorter pause, so that a new advisory
still has its repair within the hour. From 30 minutes on that is no longer possible,
and the loop says so. Then the pause is as long as the pass. The pause is not a
deadline: repairs run in sequence, and other loop work can delay the next check. A
stopped loop picks up nothing until it runs again.

In a pass, no repair of a project starts after 25 minutes. What is left has its turn in the
next one, before anything that was tested already, and so has a new advisory. Then come those
that were tested the longest time ago. `spool improve status` says under `dependency_repairs`
which project is being tested, since when, and how many repairs have not been tested yet.

The standalone repair command does not need workers or run the improvement
loop. Both commands only create local branches by default, even when the
program sets `ship`. To also push each repair proposal to GitHub and open a
separate pull request, add:

```json
"npm_repair_prs": "main"
```

Name the target branch on `origin` and run from a commit that is on it. Others may
merge while the repairs are tested, as long as they leave the same files alone. Sign in
to GitHub with `gh` before running the command. Each pull request lists the
advisories, the fixed version, the other packages that change with it, the test
result, and the static import evidence.
Package import evidence does not prove that the vulnerable code runs.
Each affected pin has a stable branch on GitHub, so testing against a
newer commit does not reopen or replace its pull request. If a merge leaves an open
one in conflict, the next look puts the newly tested repair on its branch. If the
vulnerable version is gone from the target branch, the next look closes the open one with
a comment. Spool leaves both alone once somebody else has worked on the branch.
This command never queues or merges repair pull requests, even with `ship`.
The patches were tested separately, not together.

For a standalone Go module, use `"go_repairs":
"dependencies"` and let that area edit both `go.mod` and `go.sum`. Add
`"go_repair_prs": "main"` to push and open Go repair pull requests. The same
command and delivery rules apply; Go PRs record the project's passing
`go test` result and its static import evidence.

For a Cargo package or workspace, use `"cargo_repairs":
"dependencies"` and let that area edit both `Cargo.toml` and `Cargo.lock`, and
the `Cargo.toml` of each member that a repair may change.
Add `"cargo_repair_prs": "main"` to push and open Cargo repair pull
requests. Cargo PRs record the passing `cargo test --locked` result and its
static import evidence.

For a Python project, use `"pypi_repairs": "dependencies"` with an
area that allows both `pyproject.toml` and `uv.lock` or `poetry.lock`, both `Pipfile`
and `Pipfile.lock`, or `requirements.txt`. Add
`"pypi_repair_prs": "main"` to open PRs. They record the passing test run
and the static import evidence, including whether the module name is a guess.

For a Bundler project, use `"rubygems_repairs": "dependencies"`
with an area that allows both `Gemfile` and `Gemfile.lock`. Add
`"rubygems_repair_prs": "main"` to open PRs. They record the passing
`bundle exec rake test` or `bundle exec rspec` run and the static import evidence.

Enable each ecosystem independently. With more than one of them, or more than one
project, the report gives totals and a separate report for each under `ecosystems`,
such as `npm in desktop`.

## Judge after or before

A change lands on its own proof, and is judged after that. One call reads up to 20
changes from the same account. It begins when there are that many, when the first has
waited for ten minutes, or when nothing else is under way. Changes that aim for ten
times better come first, because they are mostly the largest.

The judge looks for faults only: an input, a state or an order of events with which
the code now breaks a promise. Each fault becomes the next request for that part,
before any other idea, with the judge's words as information. If two tries bring no
repair that passes, Spool takes the change back with a commit of its own. If that no
longer fits either, the change stays, and its row in `spool improve status` says what
is wrong with it. An area can get another name meanwhile, or be split. Then the request goes
to the one that has the files, and waits while none has.

A job that you cancel before an agent had it is no try. It counts as overtaken, and the
repair or the issue goes out again. One that no longer fits is no try either, and neither is
one that ended because the shift began again with other options, because of an error or
without an answer that could be used, unless that is the third time in a row.

A judge that says nothing about a change is followed by one more, and then by nobody. It
does not count if its calls ended within five seconds, its limit was used up or nobody is
signed in to it. Then another account is asked. An account
that is [shared](providers.md#an-account-that-shares-its-traffic) judges only what
everybody can read, and one whose calls cost more than two units judges nothing. If there
is no other, nobody does.

It gets every line, also of a file that the project tells Git to take for no text. A change
that is too long for one call goes to the judge with the most room, and if that is not
enough, up to six read it one after the other, tests first. It counts as judged after the
last of them. What nobody was shown, such as a picture or a part after that, is named in
`unseen` of its row, and `in_part` counts such changes. If a change takes out lines that
another job landed this week, the judge hears which job that was and why it was made.

In `spool improve status`, `unread` counts the landed changes that nobody has judged yet,
and `since` is when the first of them landed. `unheard` of them had a judge that did not
count. `given_up` counts those that nobody will judge any more. `faults` says how many
were found, how many of them a later change repaired, and how many are still open.
`open_faults` lists these with their area and when a judge found them, the oldest first.
`taken_back` counts the changes that were taken back. The commit that does it is no part of
`landed`.

Where one fault would cost more than a slower start, have each change judged before it
may land:

```json
"areas": [{ "id": "keys", "judge": "before", "files": ["src/keys.py"], … }]
```

Then each has a call of its own, and the judge says land or refuse, and why. Where the
files are too long for that call, the judge gets the change without them. A change that is
too long itself is refused. Beside `areas`, `"judge": "before"` counts for all of them. In
`judges` you can name the workers who may judge.

Every judge also looks at old tests that say less now, and at words that claim more than the
change does. If [the tests as they were](news.md#turn-one-into-a-change) fail with a change,
the judge, its commit, the pull request and `old_tests_that_fail` of its row say which ones.
That refuses nothing.

## Give it full authority

Add `ship`, and accepted changes go all the way out with nobody in between:

```json
"ship": { "into": "main", "every_minutes": 5, "then": ["./release.sh"] }
```

GitHub then runs the checks, on computers of its own. **Its workflows have to run all
that `checks.json` names**, for example [with `spool check`](checks.md#in-ci). Before
changes land, there is only a short look at them here, for a minute in all. It runs what
waits for no shared build and is not known to take long. If a check fails and its log
points at a change, as in step 5, the others land without it. When there is just
one change and no extra commit to put the files in order, Spool can also use an
earlier pass. If the log points nowhere and Spool remembers the same check passing
just before the change, it runs that check once more on those files. Only if it
passes again does the failure count against the change. In either case the change
gets a second try. If a failure points to it again, Spool leaves it out. Two changes
that each pass this check alone and fail it together contradict each other, and both
stay out. Other failures and timeouts are left to GitHub.

Where several parts list the same file, the tests of all of them run before a change of
that file lands, also those that the look leaves out because they need a build or take
long. So no part undoes what the test of another one wants. A change that breaks one of
these tests gets a second try as well, and then stays out. Such a landing takes one build
and those tests longer, while the next changes are written. What passed before on the same
files does not run again. A file that only one part lists costs nothing, and what cannot run
on this computer is left to GitHub.

1. Accepted changes are pushed and opened as one pull request on GitHub, with
   what each says about itself. Paths of this computer are taken out of all that goes
   there. More can land meanwhile. The next request begins after the merge, and at the
   earliest `every_minutes` after this one. Only a repair of your main branch does not wait
   for that, and what landed last, once the loop has nothing else left to do.
2. Once all its checks there have passed, also those that wait for others, that exact
   commit is merged. A merge queue is fine: if it gives the request back, Spool takes in
   what landed before it, and the checks run once more on both together. So it is where the
   branch wants each request to be up to date and somebody else merged first. Where the project
   takes no merge commits, each request becomes one commit. The branch has to take one of the
   two and ask for no review. Spool does not sign its commits, so a rule that wants signed ones
   stops it. Name what tests nothing under `ignore`, such as a preview or a service that only
   comments. Nothing waits for it, and it does not count as a check. `spool improve status`
   says so when a check has not ended after six hours.
3. If no check starts there within two minutes, or half an hour in a project with
   workflows, all of them run here before the merge, and what fails is left out. From
   then on they all run before a change lands, until GitHub has checks for it again.
4. `then` runs in a clean copy of what was merged, for example to release it.
   `SPOOL_COMMIT` holds the commit and `SPOOL_BIN` the program that runs the loop, for
   example to give this factory another job. It may take three hours and runs again after
   a failure or a crash, so it must be safe to repeat. It has your environment, keys
   included, and so has any merged code that it builds or runs. It waits until a judge has
   read all that is new in that commit, and what was wrong is repaired in it. So main is
   ahead of a release for some minutes, or longer when no judge is free. If several merges
   wait, the newest that is ready goes out, with all before it. When the budget ends first,
   it waits until you raise it.
5. When checks fail on GitHub, Spool reads the log of each. If one of them has a `fix`
   in `checks.json`, that runs here once, on all changes together, and goes on top of
   them as a commit of its own. Nobody is to blame then. Otherwise, if a log names a
   file of a change and shows words that are new in that file, such as the name of a
   test, or a line that a change wrote, as a compiler does, that change is left out. The
   rest runs again and ships, so several faults cost one more run. What landed here since
   waits for the next pull request, so this one only gets smaller. What was left out goes
   into the next one too, and is given up if a log points at it once more. If nothing else is left, Spool closes the pull request
   and says why there. A log can also name what is innocent. So before the rest goes out,
   what failed runs here on it. If it fails as before, what the log pointed at comes back,
   and Spool tries the changes in halves until it has the one with which that check begins
   to fail. Among a thousand changes that takes about eleven runs of that one check. If
   several have to go for one check, each of them comes back once more on its own, and stays
   if the check passes with it: a later change can have mended what it broke.
6. If no log points at a change, what failed runs once more, unless it fails on the commit
   that the request began from too. Meanwhile Spool looks for the cause. If the log comes
   from `spool check`, Spool runs the checks that failed on this computer, with only some of
   the changes each time. What fails only on GitHub is looked for there, on the branch of
   the pull request. Among a hundred changes that takes about seven runs, or fewer when the
   log names its files. If a part passes all its checks on the way and is at least a quarter
   of what waits, it is merged at once, and the search goes on with the rest in a new pull
   request. The change that is found is left out for good, the next request for its area says
   why, and the rest ships.
7. If no change is to blame, because the check fails without them too or the branch
   may not be overwritten, what the log says goes into the next request. The fix
   goes on top of the same pull request. If the same checks still fail after an hour, or
   after ten minutes where they fail without the request too, one worker gets the whole
   request and may change any file in it. A repair that changes
   `checks.json` or `.github`, or takes a line out of a test, is refused. One that passes
   what failed lands like any other change, and a judge reads it before `then` runs. If a
   patch does not help, or no longer fits what came in meanwhile, another one is asked for,
   with the reason, up to three in all. If the first job ended without a usable answer,
   Spool can ask once more when the same checks fail on a newer commit that changes
   what the pull request would add. Rerunning checks or taking in unrelated changes
   from `main` leaves that job finished. The first job counts toward the three.
   You hear of it once none of them helped, no agent gave a patch that Spool may take,
   or nobody could begin for a day. While GitHub does not
   answer, a repair that is ready waits, for a day at most.
8. What others merged in the meantime is taken in, without a check here. A waiting
   change that no longer fits is left out and counts as overtaken.
9. A request that has failed for so long gets a job of its own, which may
   change any file. If you repair `main` before an agent begins that job, your repair goes
   out and the job is cancelled. What was on `main` before the job goes out like this only
   if nobody has begun it for an hour. While no request is open, Spool looks at the checks
   of `main` itself every five minutes. Once they have failed for ten, and nobody's newer
   commit is still being checked, it asks for the same job. `delivery.theirs` in
   `spool improve status` says how that goes, and your inbox if the agent could not do it.
   Name a check that no change of yours can repair in `ignore`.

10. What somebody takes out of `main` by force does not come back. Spool keeps where that
   branch was. If it was rewritten, and Spool's branch still has a commit that is no longer
   there, nothing goes out, also no request that is open. It does not matter whether Spool
   or somebody else made that commit. Your
   [inbox](inbox.md) names what it is. `spool improve anew` or its button begins Spool's
   branch anew from what is there now, with its own changes that were never there. One that
   was taken out counts as refused, so no agent is asked for it again. What
   the branch had before stays here under `refs/spool/before/`. If your own folder still has the
   commit, bring that up to date first, because the loop begins with what is there. If you
   put the commits back instead, it goes on by itself. A squash or a rebase merge on GitHub
   rewrites nothing. What you merge that way has arrived as with any other merge: it goes out
   only once, and `then` waits until a judge has read it.

Nobody is asked for approval. What stays is proof: the change's own test and the
project's checks. A second opinion follows. A repair of a whole request (7) can wait for that
before the merge. If it touches a test or a setting of tests, what failed runs once more with
those as they were. If it fails then, as with a new skip, or if it does not fail here without
the repair, a judge reads the repair first. So it is with a change to a test that stands beside
the code. To step in, push to the branch of the pull
request or run `spool queue stop`. If you close the pull request, the next accepted
change opens a new one with all of them. `spool improve status --all` and a [paired
phone](phone.md) name what was released last and what waits. The phone can also pause
the loop.

Several people can run a loop for one project. Give each of them a `branch` of their own in
`improve.json`, such as `spool/ann`. Two loops that push to one branch would undo each
other's work there. So if the open request on its branch has changes of a loop that somebody
else runs, Spool leaves both alone and goes on with a new branch, such as
`spool/improve-3f9a1c`. `branch` under `delivery` in `spool improve status` names it. Where
it cannot tell who that is, it does so when such changes come a second time within a day,
because the first ones can be its own, from before its record was lost. Here your project
keeps the one branch that `improve.json` names.

It uses `git` and [`gh`](https://cli.github.com) as you, or as the
[account](vault.md#the-right-account-for-each-organization) you added for the owner of the
project that `ship` goes to. If it is not clear which one that is, it does nothing on GitHub
and `spool improve status` says why. All that it asks `gh` is about the `remote` in `ship`,
which is `origin` unless you name another. That can be on a GitHub Enterprise Server, once
you have run `gh auth login --hostname HOST` for it. Spool gives the workers no sign-in for
GitHub, but one that uses its own tools
[can read what you can](providers.md#let-an-agent-use-its-own-tools).

`ship` needs GitHub, so Spool refuses it where the remote is on gitlab.com or the like.
Any other server can be one of GitHub. Until `gh` says something about the project
there, all checks run here before a change lands.

If nothing can go out, changes go on landing here, and Spool tries again every five
minutes. While only the connection is missing, `spool improve run` goes on with that until
its `--for-seconds` are over, also with nothing else to do. The [inbox](inbox.md) says since
when that is so. `spool improve status` has the first line that `git` or `gh` said about it,
without keys, and the rules that GitHub names there. After a call that gets no answer at all,
for example because a VPN is down, nothing here asks GitHub for five minutes. On a slow line
Git may load or send for an hour, as long as something arrives within two minutes. If you
reach GitHub with a `core.sshCommand` of your own, give it `-oServerAliveInterval=15`, or a
connection that is gone ends only after that hour.

## Run the Spool that this loop improves

For a loop that improves Spool itself, add `"newest": {}` beside `ship`, which it
needs. Without `newest`, the factory keeps running the program it started with.
These are the defaults:

```json
"newest": {
  "every_hours": 6,
  "build": ["cargo", "build", "--release", "--locked", "--bin", "spool"],
  "program": "target/release/spool"
}
```

The loop builds a commit from the branch named in `ship` after its checks pass,
when the program's source has changed. The build runs in a clean copy beside the
loop's other work. `program` is the path to what the build makes, inside that
copy. If the file is the same as the one running, nothing restarts.
If GitHub does not answer or a build fails, Spool looks again after ten minutes, and a
commit that fails twice is left out.

First the new program reads a copy of the factory's state and runs a job with a
made-up agent in its own folder. The former program must still be able to read
the state the new one writes. No job that could still be worked on is copied.
Then the shift lets its calls end and changes programs. One that you
[keep running](queue.md#keep-it-running) gives out other jobs as the new program at once,
while the former one ends its calls. The loop keeps running
the former program until the shift has had a good hour; then the loop follows.
Both of them compare the hours, so a new version is never the only one that judges
itself. The first half hour after each change does not count, so calls can begin again.

Spool goes back if the new program ends unexpectedly during the trial in the
factory, or if far fewer changes land or far more calls fail. What ends because the
computer starts again does not count. An hour with fewer than half as many landings
counts against the version only if at least four landed before. Half or more calls
failing counts only if there were at least eight, and fewer than a quarter failed
before. If something else could account for a bad hour,
the next hour counts instead: the queue or the loop was paused, the budget allowed no
change, plans are used up, the computer started again or GitHub stands still. If a newer
commit has passed its checks by then, that one takes its place at once, because it can be
the repair. A commit that Spool went back from is not tried again.

`spool improve status` shows which commit runs, when the shift and loop changed,
and the landed changes, calls and failed calls in the hours before and after. It
also names the latest 20 commits that Spool went back from, with when and why.
Going back also appears in `spool status` and becomes an idea for the loop.

Only this factory changes programs. It does not replace an installed Spool or
send the build to other computers. While the shift works with a version of the loop, the
app and an older Spool leave its scripts beside the pool as they are. The switch does nothing on Windows or when
automatic updates are turned off with `spool upkeep`. To turn it off, take `newest`
out and start the loop again. The shift and the loop then go back to the former
program.

## Take work from issues

Name a label in `improve.json`, and every open issue that has it becomes an idea, ahead
of the loop's own:

```json
"issues": "agent ready"
```

The label is your approval, so pick one that no bot or template sets. It counts for the
text as it was then. After an edit, set it again. The text only says what is wanted.
`improve.json` still decides which files may change and how the work is checked.
Take the label away or close the issue, and what is being made for it stops. A change that
has landed on the branch stays there, but its request closes the issue no more.

A label with the name of an area sends the issue there. For any other issue, one worker
is asked which area fits, and once more if its answer is no use. The loop asks GitHub
every ten minutes and waits for the next until its time is up.

An issue can need more than one area, such as a new name that three of them use. That worker
then splits it into up to 12 parts, each in one area, and says which ones have to be there
first. It hears which areas have the names that the issue mentions. Each part is a change like
any other, with a test of its own, and begins once those before it have landed. Parts that do
not need each other are made at the same time. The pull request with the last one closes the
issue. If a part comes to nothing, those that need it wait, and `spool improve status` says
which one it was.

An issue that is assigned to somebody else, or that an open pull request of somebody else
closes, is theirs for as long as that stands. `spool improve status` says `It is taken.` and
names them. Assign it to yourself as well if the loop should do it. If such a request is opened
while the loop is at the same issue, what is being made for it stops. One from a fork of
somebody who does not belong to the project counts for a day, because anybody can send it.

When the change ships, the pull request says `Closes #12`. A judge reads the change
together with the issue. What it leaves out is repaired then, but the issue stays
closed. If no change lands, the issue stays open and is left alone until its text
changes. Only a job that brought no usable answer is repeated once. Nothing is written to
it. When an agent that works with its own tools finds that all of it is there already,
`spool improve status` shows what it said, and closing the issue is up to you.
In a worker's own words `#12` becomes `# 12`, so that it closes no issue.

`spool improve status` shows each issue and what it waits for.

With `"offer": 6` it goes the other way too: Spool opens issues of its own, for [agents
elsewhere](hosted.md), and merges what they prove. They may take the other issues as well, so
Spool then writes `Taking this. Spool` before it begins, and looks who wrote that first. That
one has a day. If it was somebody else, Spool takes its own words back and goes on with the
next issue.

What a judge noticed beside a change becomes such an issue only if that judge says that
anybody may read it. What is about who can read, reach or change something stays with the loop.
When changes of one area came to nothing twice for the same reason, an issue with that reason
comes first.

If two loops take issues with the same label, give both of them `offer`. Without it nothing is
written to an issue. Then each loop sees what the other one does only once its pull request is
open, and if both begin with an issue before that, both pay for it.

## Find out what helps a request

Beside the task, a request tells what happened here before. Each part costs words, and
perhaps it helps nobody. A trial of one part finds out:

```json
"trial": "refused"
```

| Part | What it tells |
| --- | --- |
| `measured` | Where agents lost time and tokens on these files in the last month |
| `refused` | The last six changes that a judge refused, and why |
| `landed` | The last six improvements of this area |
| `last_time` | The last six jobs that came to nothing and the last six changes that broke other parts of the project, and why |

By lot, half of the jobs do without that part. A job for which it has nothing to say is in
neither half. A change counts a day after it ended, and as good if it landed and was neither
taken back nor repaired by then. What was overtaken does not count.

Under `trial`, `spool improve status` says how both halves do, each with its 95% range.
The trial ends by itself: once the ranges are clearly apart and each half has 150 changes,
or at 1,300 in each half. That is enough to show a difference of five points in about two of
three trials. A part that made changes better stays. Any other part is left out from then on.

One part is on trial at a time. If you name another one, it begins when the first is
decided. Take the setting out to give up a trial. Then every request has all parts again.

`spool queue status` with the ID of a job says in which half it is.

## Shorten what takes the longest

The loop measures [what a change waits for](analytics.md#see-what-a-change-waits-for)
from the idea to its branch. Say which area has the code for a part, and once a day the
longest part becomes the next job of that area:

```json
"owns": ["sending", "repair"]
```

The request has the numbers and the three jobs that waited longest. A part that takes
twice as long as the day before, and a tenth of the way or more, does not wait for the
next day. With fewer than ten changes in a day the loop chooses nothing.

A day after the change landed its number stands beside the old one, and only then the
same part can get another. If several areas own a part, they take turns. Once three
changes in a row did not make it a tenth shorter, the loop goes on with the next part
and your [inbox](inbox.md) has an entry: it may need another computer, a bigger plan or
a bigger goal. After a month the part gets another chance. A change that others overtook, or
that somebody stopped, does not count.

Sometimes no code can help: jobs wait for an agent because all of them are at work, the plans
are used up, or a disk is full. Then the loop orders none for that part and takes the next one.
It goes on with what your pool allows, and one entry in the inbox says why jobs wait and what
would help. Only you decide about anything that costs money, needs an account or raises a limit.

`spool analytics` says after its first sentence what is done about the longest part, or why
nothing can be. If no area owns it, it says that.

## Checks

What a change has to pass stands in `checks.json`. [`spool check --write`](checks.md)
makes a first one from what the project runs already. Before a change lands,
Spool runs what `fix` says for the checks that read its files, and keeps only
what that did to them. So no good change is lost to its format. A `fix` of a check with
`keep`, such as a linter that has to build the project, waits until that check fails on
GitHub.

The tests of an area have no variables but `PATH` and those that
[`env`](checks.md#what-the-file-says) names for the checks that read its files, in a job and when Spool
tries them on the project before it. Go, for example, needs `HOME`. If one is missing, the
area waits and says what its tests say, and no agent starts.

`spool schema checks` and `spool schema improvement` describe every field.

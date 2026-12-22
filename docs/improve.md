# A project that improves itself

`spool improve` keeps a project getting better without being asked. Each round
takes one part of it and one question, such as "find an input this handles
wrong". A worker proposes a single change with a test that fails before it and
passes after it. A worker **on another account** reads the change and says land
or refuse, and why.

What is accepted runs through every check of the project, together with everything
accepted so far, and becomes one commit. Several that wait share one run, while the
next ones are written and judged. If a check fails, only that one runs again on
some of them, until Spool has found the change that breaks it. The others go on
without it. A check that fails without any of them is nobody's fault: `trouble` in
`spool improve status` names it, and Spool tries again every five minutes.

One question is different: say the same in less code. It needs no new test and
may not touch the ones there are. The change has to leave fewer lines and fewer
characters of code, not counting comments, and the second worker looks for any
input that would now end differently. `lines` in `spool improve status` is what
landed changes added or removed.

Refusals and their reasons go into the next request, so that the same idea does
not come back. A part rests once no question finds anything new, and wakes up when
its files change. If one of them is gone or not there yet, that part waits and the
others go on. `missing` in `spool improve status` names the file.

Each request also says what was measured. Spool records [what agents do in a
call](live.md#follow-a-call-step-by-step), so a request lists how long recent
work on those files took and what was done again or for nothing. For a part that
runs agents itself, set `"all_runs": true` to list all recent work.

## Start

Your project needs [checks](#checks) and a [pool](../README.md#connect-what-you-have)
with workers on at least two accounts. Commit the project, `checks.json` included,
because only committed files count. Describe what to improve in `improve.json`,
beside your `pool.json`, and run the commands there:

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

```sh
spool improve run improve.json --plan
spool queue work --all-in --live --for-seconds 21600 &
spool improve run improve.json --for-seconds 21600
```

`budget` counts units, one for each call unless the pool says more. A change usually
sets aside four, half of them for its review. When none are left, the loop asks for
nothing new until you raise it.

`--plan` shows the first requests and starts no agent. Changes land on the branch
`spool/improve`. Your own checkout is never touched. Read them in the project
with `git log main..spool/improve`, or see what was refused and why with
`spool improve status`.

Some parts need a worker that can try things out, such as a page in an app. Give
the workers that [use their own tools](providers.md#let-an-agent-use-its-own-tools)
`"capabilities": ["tools"]` in the pool and that area `"requires": ["tools"]`.
An area can have its own `aim`.

Have an idea of your own? It goes first:

```sh
spool improve idea mean "Skip rows that are empty instead of failing."
```

Pause new requests. Work already out still finishes, and what was accepted still
lands and ships:

```sh
spool improve pause
spool improve continue
```

`continue` does not start the loop.

## Give it full authority

Add `ship`, and accepted changes go all the way out with nobody in between:

```json
"ship": { "into": "main", "every_minutes": 60, "then": ["./release.sh"] }
```

1. Accepted changes are pushed and opened as one pull request on GitHub, with
   what changed and what the judge said about it.
2. Once its checks pass there, that exact commit is merged. **Without any checks on
   GitHub, it is merged after two minutes.** The branch has to allow merge commits
   and ask for no review. Name a service that only comments under `ignore`, and
   nothing waits for it. `spool improve status` says so when a check has not ended
   after six hours.
3. `then` runs in a clean copy of what was merged, for example to release it.
   `SPOOL_COMMIT` holds the commit. It may take three hours and runs again after a
   failure or a crash, so it must be safe to repeat. It has your environment,
   keys included, and so has any merged code that it builds or runs.
4. If a check fails on GitHub, the end of its log goes into the next request. The
   fix goes on top of the same pull request.
5. What others merged in the meantime is taken in. A waiting change that no
   longer fits, or breaks a check there, is left out and counts as overtaken.

Nobody is asked for approval. What stays is proof: the change's own test, a
second opinion and the project's checks. To step in, push to the branch of the pull
request or run `spool queue stop`. If you close the pull request, the next accepted
change opens a new one with all of them. A [paired phone](phone.md) shows what was
released last and what waits, and can pause the loop.

It uses `git` and [`gh`](https://cli.github.com) as you, or as the
[account](vault.md#the-right-account-for-each-organization) you added for that
owner. Spool gives the workers no sign-in for GitHub, but one that uses its own
tools [can read what you can](providers.md#let-an-agent-use-its-own-tools).

## Take work from issues

Name a label in `improve.json`, and every open issue that has it becomes an idea, ahead
of the loop's own:

```json
"issues": "agent ready"
```

The label is your approval, so pick one that no bot or template sets. It counts for the
text as it was then. After an edit, set it again. The text only says what is wanted.
`improve.json` still decides which files may change and how the work is checked.

A label with the name of an area sends the issue there. For any other issue, one worker
is asked once which area fits. The loop asks GitHub every ten minutes and waits
for the next until its time is up.

When the change ships, the pull request says `Closes #12`. If no change lands, the issue
stays open and is left alone until its text changes. Nothing is written to an issue.
In a worker's own words `#12` becomes `# 12`, so that it closes no issue.

`spool improve status` shows each issue and what it waits for.

## Checks

`checks.json` at the top of the project lists its checks and the files each one
reads. `spool check` runs those a change needs, side by side, and remembers what
already passed on the same files. Each runs in a folder with only those files, and
with no variables but `PATH`, a temp folder and what `env` names.

```json
{
  "version": 1,
  "groups": [
    { "id": "style", "run": ["ruff", "format", "--check"], "needs": ["**/*.py"],
      "fix": ["ruff", "format"] },
    { "id": "tests", "each": "tests/test_{name}.py",
      "run": ["python3", "-m", "unittest", "tests/test_{name}.py"],
      "needs": ["src/**", "tests/**"] }
  ]
}
```

Before anything runs, `spool check` names every program that is missing and, for
common ones, how to install it. List commands such as `["ruff", "--version"]` under
`tools` to have them tried too. When one of them answers something new, every check
runs again.

`fix` says how to repair what a check finds. Spool runs it on each change before
it lands, so that no good change is lost to its format. It keeps only what `fix`
did to the files of that change. `spool check --fix` does the same in your own
folder, for the checks that did not pass yet.

Tests that share a build name it once: `first` builds and `keep` lists the folders
to hold on to. Another group can use that build too, such as the program in it, when
it names the group in `from`. Its own `needs` then lists only what it reads itself.
`on` limits a group to some systems. A build over 3 GB that has
grown to three times its first size starts again from nothing, and one that nobody
used for two days is removed. Each check is named as it ends. One that takes a minute
more than ten times its usual time is stopped and counts as failed. So is any after
five minutes, unless `seconds` allows more. In CI, `--part 1/3` gives each runner its
share of the list. Cache the memory folder (`--memory DIR`) and only what changed runs
again. See [this project's own workflow](../.github/workflows/ci.yml).

These checks run with all your rights. A sandbox in the pool covers those of each
job, but [not `spool check`](sandbox.md#what-stays-outside).

`spool schema checks` and `spool schema improvement` describe every field.

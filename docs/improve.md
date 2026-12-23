# A project that improves itself

`spool improve` keeps a project getting better without being asked. Each round
takes one part of it and one question, such as "find an input this handles
wrong". A worker proposes a single change with a test that fails before it and
passes after it. A test that takes four times as long as the last time, and five
minutes more, counts as one that fails. A worker **on another account** reads the
change and says land or refuse, and why.

What is accepted runs through every check of the project, together with everything
accepted so far, and becomes one commit. Several that wait share one run, while the
next ones are written and judged. If a check fails, only that one runs again on
some of them, until Spool has found the change that breaks it. The others go on
without it. A check that fails without any of them is nobody's fault: `trouble` in
`spool improve status` names it, and Spool tries again every five minutes. With
[`ship`](#give-it-full-authority) most checks run on GitHub instead.

One question asks for a leap: ten times fewer steps, calls or kept bytes, not ten
percent, with a test that counts them. That change may be as large as it has to be.

Another one is different: say the same in less code. It needs no new test and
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

Both end after six hours. Spool can also [keep them running](queue.md#keep-it-running).

`budget` counts units, one for each call unless the pool says more. A change usually
sets aside four, half of them for its review. When none are left, the loop asks for
nothing new until you raise it.

`--plan` shows the first requests and starts no agent. Changes land on the branch
`spool/improve`. Your own checkout is never touched. Read them in the project
with `git log main..spool/improve`, or see what was refused and why with
`spool improve status`. It shows what is open and the last 20 changes that ended.
`--all` shows every one, and how far each area is.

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
"ship": { "into": "main", "every_minutes": 5, "then": ["./release.sh"] }
```

GitHub then runs the checks, on computers of its own. **Its workflows have to run all
that `checks.json` names**, for example [with `spool check`](checks.md#in-ci). Before a
change lands, only those run here that wait for no shared build, such as a formatter
or a linter, and one of many tests gets 15 seconds. What runs out of time here blames
no change.

1. Accepted changes are pushed and opened as one pull request on GitHub, with
   what changed and what the judge said about it. More can land meanwhile. The next
   request begins after the merge, and at the earliest `every_minutes` after this one.
2. Once all its checks there have passed, also those that wait for others, that exact
   commit is merged. The branch has to allow merge commits and ask for no review. Name
   what tests nothing under `ignore`, such as a preview or a service that only comments.
   Nothing waits for it, and it does not count as a check. `spool improve status` says
   so when a check has not ended after six hours.
3. If no check starts there within two minutes, or half an hour in a project with
   workflows, all of them run here before the merge, and what fails is left out. From
   then on they all run before a change lands, until GitHub has checks for it again.
4. `then` runs in a clean copy of what was merged, for example to release it.
   `SPOOL_COMMIT` holds the commit and `SPOOL_BIN` the program that runs the loop, for
   example to give this factory another job. It may take three hours and runs again after
   a failure or a crash, so it must be safe to repeat. It has your environment, keys
   included, and so has any merged code that it builds or runs.
5. When checks fail on GitHub, Spool reads the log of each. If it names a file of a
   change and shows words that are new in that file, such as the name of a test, that
   change is left out. The rest runs again and ships, so several faults cost one more
   run. What was left out goes into the next pull request, and is given up if a log
   points at it once more. If nothing else is left, Spool closes the pull request and
   says why there.
6. If no log points at a change, what failed runs once more. Meanwhile Spool looks for
   the cause. If the log comes from `spool check`, Spool runs the checks that
   failed on this computer, with only some of the changes each time. What fails only on
   GitHub is looked for there, on the branch of the pull request. Among a hundred changes
   that takes about seven runs, or fewer when the log names its files. That change is
   left out for good, the next request for its area says why, and the rest ships.
7. If no change is to blame, because the check fails without them too or the branch
   may not be overwritten, what the log says goes into the next request. The fix
   goes on top of the same pull request.
8. What others merged in the meantime is taken in. A waiting change that no
   longer fits, or breaks a check there, is left out and counts as overtaken.

Nobody is asked for approval. What stays is proof: the change's own test, a
second opinion and the project's checks. To step in, push to the branch of the pull
request or run `spool queue stop`. If you close the pull request, the next accepted
change opens a new one with all of them. `spool improve status --all` and a [paired
phone](phone.md) name what was released last and what waits. The phone can also pause
the loop.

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
stays open and is left alone until its text changes. Nothing is written to it.
In a worker's own words `#12` becomes `# 12`, so that it closes no issue.

`spool improve status` shows each issue and what it waits for.

With `"offer": 6` it goes the other way too: Spool opens issues of its own, for [agents
elsewhere](hosted.md), and merges what they prove. They may take the other issues as well, so
Spool then writes `Taking this. Spool` where it begins. Whoever wrote that first has a day.

## Checks

What a change has to pass stands in `checks.json`. [`spool check --write`](checks.md)
makes a first one from what the project runs already. Before a change lands,
Spool runs what `fix` says for the checks that read its files, and keeps only
what that did to them. So no good change is lost to its format.

`spool schema checks` and `spool schema improvement` describe every field.

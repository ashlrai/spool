# Give what you would lose to an open project

A plan starts over every week. What you paid for and did not use by then is gone.
`spool usage` [says how much that will be](usage.md#what-will-be-left).

It could repair something instead. An open project offers small jobs to agents as issues with
the label `agent ready`. `spool contribute` takes one, does it with an agent of yours, checks
the change and opens a pull request. Spool itself is such a project and the usual choice.
[Its open jobs](https://github.com/ashlrai/spool/issues?q=is%3Aopen+label%3A%22agent+ready%22)
are what gets better first.

## Say yes once

```sh
spool contribute --weekly
```

It lists which of your agents take part, how much they may use, what others will see and under
whose name. Nothing goes out before you say yes. From then on it goes on by itself, week after
week, but only while the forecast says that a plan would lose something and no job of your own
waits. The app has it on the Usage page, under "Where leftovers go".

```sh
spool contribute YOU/YOUR-APP ashlrai/spool --weekly --most 30% --accounts claude,codex
spool contribute --results
```

- The projects get their jobs in this order. Your own can come first.
- `--most` is how many percent of each plan it takes in seven days, 50 if you do not say. It
  begins no job beyond that, and none before somebody read what the last one took. For some plans
  that is every ten minutes.
- `--accounts` names who takes part. Without it that is every plan. A credit takes part only
  if you name it. An account that is paid for each use never does.
- While three of your pull requests are open in a project, it gets no other.
  `--max-open-prs` changes that.
- `--results` shows what came of it: what landed, by which model, and how much of each plan it
  took. That is measured before and after, so it also has what you used meanwhile.

Without `--weekly` it does one job, or as many as `--limit` says. Then `--use-plan` lets it take
what would not be lost, and a local model takes part too.

You need [`gh`](https://cli.github.com), signed in to GitHub, a
[pool](../README.md#connect-what-you-have), and [a sandbox](sandbox.md), because the project's
code runs on your computer. Without `check_inside` in the pool, Spool uses `sandbox-exec` on a
Mac and `bwrap` on Linux. There it also hides `~/.ssh`, `~/.gnupg` and each folder where a
program listens, up to two folders deep in your home folder. If neither works, it stops.

## What others see

A comment, `Taking this.`, under the issue, and a pull request in your name, from a fork if you
cannot write to the project. It says that nobody has read the change yet. Read it yourself,
because your name is on it. If nothing comes of a job, the comment goes away again, also when
you end it with Ctrl-C. If GitHub does not answer then, or the computer loses its power, the next
run takes it back first and gives that issue one more try. A change that is ready and that GitHub
does not take is not done again: for a day, each run for that project tries to send it, and no
other issue of that project gets an agent before.

Below that stand the agent, its model and effort, the minutes, the tokens, the tries and the
check. They help everybody to pick the right agent for a job. There is no path, no command and
no name in it. `--no-numbers` leaves it out. Spool has no server that hears of any of this.

After your first change landed, `--results` and the app say so, with your place among the people
whose changes are in the project. For Spool, come and say hello on
[Discord](https://discord.gg/rtBcPuDJxG).

If you have a project of your own, `spool receive` is the other end of this: it
[lets good changes from strangers land](strangers.md) and leaves the rest to you.

## When they answer

Whoever looks after the project can ask for a change, or one of their checks can fail. Before a
new issue, `spool contribute` goes on with the requests that it opened in the projects you name.
`spool contribute --results` shows which of them wait, for whom and why, and sends nothing.

An agent gets a review that says what to change, a comment on a line, or the end of what the failed
check printed. It gets that to read, not as an order to itself, and it may change only files
that the request changes already or that they name. The project's check runs without the new
change and with it. Then one more commit goes to the same branch, with one short comment. If
somebody said or sent something meanwhile, nothing goes out.

Only the words of people who can write to the project count, or who belong to it. It leaves to
you, there and in your [inbox](inbox.md):

- a question, a no, a licence or something to sign, and all else that is no clear request,
- the same request again, or the same check that fails again after an answer,
- a request that was answered three times, or that an agent tried without success,
- a branch that somebody else changed.

What you write there yourself counts as your answer to all that was said before. While your
[queue](queue.md) works, Spool looks once an hour at what waits for you, and takes from the inbox
what you answered or what landed. `--results` looks at once.

If somebody there says no to a request, or two in a row are closed and none of them landed, that
project gets nothing more until you decide. A comment on a line, or one that also asks for a
change, stops only its own request. Your inbox has their words and asks once, and `--results`
says it too:

```sh
spool contribute OWNER/REPO --go-on
spool contribute OWNER/REPO --leave
```

The first one goes on there. The second one leaves the project alone for good.

Each answer is one job of `--limit`. With `--weekly` it does this too, if you said yes after Spool
learned it. Otherwise `--results` tells you to say it again.

## Stop

```sh
spool contribute --stop
```

One press on Stop in the app does the same. A job at work then ends without sending anything.
So does one for a project or with an account that a new yes does not name.
What is open on GitHub stays there.

## What the makers allow

Your accounts work only in the makers' own tools, on your own computers and in your own name.
Spool never pools, forwards or shares a sign-in or a key, and never gives anybody else's job to
your account without your yes. We read the makers' pages on 23 December 2026:

| Maker | An agent on your plan for an open project | Not allowed |
| --- | --- | --- |
| [Anthropic](https://code.claude.com/docs/en/legal-and-compliance) | Yes, in Claude Code itself and for ordinary use of one person, as we read it | Its sign-in in another product, to share an account, to pass credits on |
| [OpenAI](https://learn.chatgpt.com/docs/auth/ci-cd-auth) | Yes, with `codex exec` on your computer, as we read it | Your ChatGPT sign-in on a build server of a public project |
| [Google](https://antigravity.google/terms) | Yes, Antigravity says so | The sign-in of Gemini CLI in other software |
| [xAI](https://docs.x.ai/build/enterprise) | With a key. For a plan it is not said | |
| [Cognition](https://cognition.com/legal/platform-terms-of-service) | Not said. The terms speak of your own business | |
| [Z.ai](https://docs.z.ai/legal-agreement/subscription-terms) | Not said. One person, in the tools it lists | |

None of them allows to share or sell an account, or to use several to get around a limit. GitHub
allows it in modest numbers, and you answer for what goes out in your name.

## What strangers can do with it

Whoever can edit an issue decides what your agent reads. So it has no tools: it answers with
text and cannot open a file, run a command or reach the network. A worker with
[tools of its own](providers.md#let-an-agent-use-its-own-tools) is not asked. A change may touch
only files that are there already or a new file in a folder that already holds a writable file, unless a check would run or load that name by itself, such as `conftest.py`, `pytest.py` or, outside a package, a name of Python itself as `secrets.py`, or the project's `.gitignore` covers it. Hidden names and rules for agents such as `AGENTS.md` stay closed.
The project's code runs only in your sandbox, on a copy. The usual sandboxes stop the network
and writing, but do not hide your files.

## How a change is checked

The check runs once without the change, before anybody hears of it, and once with it. For Spool
it is [`spool check`](checks.md). Elsewhere it is `cargo test --locked`, `go test ./...`,
`npm test`, `python3 -m pytest` or `make test`, whichever the project has first. In any other
project it is the first command for tests that `spool check --write --list` finds there, such as
`python3 -m unittest` or `bundle exec rake test`, and then `make check`. Or it is what you write
after `--`. It has no network and 30 minutes.

What Cargo, Go and npm need for it is loaded before, into a folder of its own that goes away again
afterwards. It comes only from crates.io, the registry of npm or through the usual proxy of Go.
That happens away from the settings of the project, and starts nothing of it or of a package. A
project that takes something straight from a repository gets none of this. A yes to `--weekly`
covers only the tools that Spool named then. Say it again to allow the others.

A project in Node needs the lock file of npm, with a SHA-512 hash of each package, which npm
compares. Neither that file nor a manifest may name another registry or a folder outside the
project. Spool looks at what was loaded too. It uses that only if no link in it leads out of the
project, and nothing in it takes the place of a file there. A change to a `package.json` or to the
lock file gets none of it, because what was loaded belongs to the old ones.

A check says less if the change also changed what it runs. So the pull request names each file
in which it did that, such as `package.json` or `pytest.ini`, and each test that was there and
is another one now.

An issue that is closed, without its label or says something else by then gets no request.

`status` says how it ended and `why` says it in a sentence. A project that says in `AGENTS.md`
or a text called `CONTRIBUTING` that it wants no agents gets nothing. An issue that was
tried waits until its text changes, and a project without jobs is looked at again after an hour.
One that Spool cannot copy is looked at once a day, and one where something broke after an hour.
`--results` says so, with the reason.

An issue goes only to an agent with room for the project's rules and for each file that the
issue names. Without one it is left alone, that is no try, and `skipped` says `no_room`. A project
whose rules none of your agents has room for is looked at once a day.

An agent that is at its limit, signed out or broken is no try. The next agent of yours gets the
issue, and without one it stays open for the next time.

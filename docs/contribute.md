# Lend your agents to an open project

What is left of a plan when its week starts over is lost. `spool contribute` gives it to a
project on GitHub that offers jobs to agents. It takes one, does it with an agent of yours,
checks the change and opens the pull request.

```sh
spool contribute OWNER/REPO -- python3 -m unittest
```

You need

- [`gh`](https://cli.github.com), signed in to GitHub,
- a [pool](../README.md#connect-what-you-have) and [a sandbox for checks](sandbox.md), because
  the project's code runs on your computer. A configured `check_inside` takes precedence.
  Otherwise Spool uses `bwrap` on Linux or `sandbox-exec` on macOS if it is on your `PATH`.
  If there is no working sandbox, Spool stops,
- a worker on a plan or a local model, on this computer and without `--project`.

First it lists what will happen: which of your agents take part, what they may use, what
others will see and under whose name. Nothing goes out before you say yes. For a script,
`--yes` says it.

## What it does

1. It copies the project. If `AGENTS.md` or `CONTRIBUTING.md` says that agents are not wanted,
   it stops there.
2. It takes the oldest open issue with the label `agent ready` that nobody has taken in the
   last day. `--label` names another label. An issue that an agent of yours tried before
   waits until its text changes. `.spool/contribute.json` remembers these.
3. It runs the project's check without any change. If that does not pass, it stops, and
   nobody hears of it.
4. It writes `Taking this.` under the issue. If somebody else was faster, or nothing comes of
   the job, it deletes that comment again.
5. One agent gets the issue and the project's files, once. When not all of them fit, those
   that the issue names come first.
6. The check runs on a fresh copy with the change. Only if it passes, the change goes to a
   fork in your account, or to the project if you may write there, and a pull request opens.
   Spool does not merge it.

One job is the usual limit, and `--limit 5` allows five. It checks before taking an issue and
again before pushing: if three pull requests from you or from Spool are open in the project,
it stops. `--max-open-prs` changes that limit.

## What it uses

From a plan it takes only what the [forecast](usage.md#what-will-be-left) expects to expire
unused. Without a forecast that is nothing. `--use-plan` takes a job from the plan anyway. A
local model always may. A worker that is paid for each use, or from credit, never takes part.

## How it is checked

The command after `--` checks the change. Without one, Spool checks itself with
[`spool check`](checks.md). For other projects it uses the first match:

| File | Command |
| --- | --- |
| `Cargo.toml` | `cargo test --locked` |
| `go.mod` | `go test ./...` |
| `package.json` with a non-empty `scripts.test` string other than npm's default placeholder | `npm test` |
| `pytest.ini` or `pyproject.toml` with a `[tool.pytest]` table or subtable | `python3 -m pytest` |
| `Makefile` with a `test` target | `make test` |
| Other `pyproject.toml` | `python3 -m pytest` |

A check may take 30 minutes.

The check has no network in the sandbox and finds only packages that are on your computer
already. Tests that need more do not pass there, so step 3 ends it. Name a smaller check then.
Tests of Spool that start a server are such a case in the [sandbox for a Mac](sandbox.md#on-a-mac).

The default sandbox gives each check a fresh writable cache for Go builds and tools that
use `XDG_CACHE_HOME`, instead of writing to your home directory.

## What strangers can do with it

Whoever can edit an issue decides what your agent reads. So

- the agent has no tools. It answers with text and cannot open a file, run a command or
  reach the network. A worker with [its own tools](providers.md#let-an-agent-use-its-own-tools)
  could read what your account can, so it is not asked,
- characters that nobody sees are taken out of the issue,
- a change may touch only files that are there already. Hidden files and folders, such as
  `.github`, and rules for agents and people, such as `AGENTS.md`, are left out,
- the project's code runs only in your sandbox, on a copy, and hears nothing about your keys
  from Spool. The default sandboxes for a Mac and Linux restrict network access and writes,
  but do not hide your files. Configure a more restrictive sandbox if needed,
- nothing of what the agent says goes out, only the files it changed.

A change can still be wrong, or harmful to the project, and pass its check. Its pull request
says that nobody has read it yet. Read it yourself, because your name is on it.

## The numbers in a pull request

```text
<!-- spool-numbers -->
Agent: claude
Model: Opus 5.6
Effort: high
Minutes: 3.4
Tokens: 48210
Tries: 1
Checks: cargo test
```

They help everybody to pick the right agent for a job. There is nothing else in them: no path,
no command and no name. A model that Spool does not know stays `not known`. `--no-numbers`
leaves them out.

## What it says at the end

`status` has how it ended, and `why` says it in a sentence. `opened` lists the pull requests.
`skipped` and `failed` list the other issues, each with its `reason`.

| `status` | |
| --- | --- |
| `limit_reached` | As many jobs as you allowed, or nothing left that it may use |
| `done` | No other job is open |
| `no_jobs` | No job is open that nobody has taken |
| `failed` | Nothing was sent |
| `open_pr_limit` | The project has enough open pull requests from you or from Spool |
| `check_does_not_pass` | The check fails here even without a change |
| `agents_not_allowed` | The project wants no agents |
| `cancelled` | You did not say yes |

If you stop it with Ctrl-C during a job, its comment stays under the issue. Delete it, or it
holds the issue for a day.

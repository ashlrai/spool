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
| Agents | Claude Code, Codex, Gemini CLI, Antigravity, Grok Build, Devin, Cursor, OpenCode, Qwen Code, Kimi Code, GitHub Copilot CLI, Goose, Aider |
| APIs | Claude, OpenAI, Gemini, Grok, GLM |
| Models of your own | Ollama, LM Studio, vLLM, MLX, MLX LM |
| What Spool itself is built on | Agent Client Protocol, MCP, Tailscale, Slack, Discord, Tauri |

`spool news status` lists their IDs and, after a check, links to each page and its newest
entry. `check --source lm-studio,codex` reads exactly those, this once. Name the program
behind a `local` worker that way, because the pool does not say which one it is.

The first check goes back two weeks, or two entries where a page has no dates. Later ones
show only what is new. Betas, nightly builds and release candidates are left out.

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

The agent hears which of the three is missing and may try again if the mission has
`attempts` left. The result is a patch in the [queue](queue.md).

`spool prove` asks these three questions about any change. Start it in the changed
folder:

```sh
spool prove --original ../before --test-file test_app.py -- python3 -m unittest
```

If the folder holds only a few files of a larger project, `--project` names the Git
repository to put them in, `--at` the commit and `--memory` a folder for what the
tests build.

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

## Why this is safe

Somebody else writes a change log, and a page can be tampered with. Addresses are
fixed in Spool, and links stay only if they lead to the maker's own site. Markup and
invisible characters are removed. The reader fills in a small form, and an answer
with a link in it is refused. No finding can name a command, a file, a permission or
a budget. Those come from you.

# What's new upstream

The tools Spool runs change every week. Flags retire, limits move and better
models arrive. Spool can follow their official changelogs, have a worker pick
out what matters to your factory, and turn what Spool itself should adopt into
a tested job.

## Look

```sh
spool news check
spool news status
```

A check reads public pages over HTTPS and nothing else. It uses no account and
no worker, and sends no information about your computer. By default it follows
the tools your enabled workers use. Add `--all` to include what Spool itself is
built on, or name some with `--source`. A `local` worker doesn't say which
program serves its model, so name that one: `--source lm-studio,codex`.

| Followed | Page |
| --- | --- |
| Claude Code, Claude API | [Changelog](https://code.claude.com/docs/en/changelog), [release notes](https://platform.claude.com/docs/en/release-notes/overview) |
| Codex, OpenAI API | [Changelog](https://learn.chatgpt.com/docs/changelog), [API changelog](https://developers.openai.com/api/docs/changelog) |
| Gemini CLI, Antigravity CLI, Gemini API | [Releases](https://github.com/google-gemini/gemini-cli/releases), [Antigravity](https://antigravity.google/docs/changelog?tab=cli), [API changelog](https://aistudio.google.com/docs/changelog) |
| Grok Build, Grok API | [Changelog](https://grok.com/product/build/changelog), [release notes](https://docs.grok.com/developers/release-notes) |
| Devin CLI, Cursor, GLM | [Devin](https://docs.devin.ai/cli/changelog/stable), [Cursor](https://cursor.com/changelog), [Z.AI](https://docs.z.ai/release-notes/new-released) |
| OpenCode, Qwen Code, Kimi Code | [OpenCode](https://opencode.ai/changelog), [Qwen Code](https://github.com/QwenLM/qwen-code/blob/main/CHANGELOG.md), [Kimi Code](https://github.com/MoonshotAI/kimi-code/blob/main/docs/en/release-notes/changelog.md) |
| GitHub Copilot CLI, Goose, Aider | [Copilot](https://github.com/github/copilot-cli/blob/main/changelog.md), [Goose](https://github.com/aaif-goose/goose/releases), [Aider](https://github.com/Aider-AI/aider/releases) |
| Ollama, LM Studio, vLLM | [Ollama](https://github.com/ollama/ollama/releases), [LM Studio](https://lmstudio.ai/changelog/lmstudio), [vLLM](https://github.com/vllm-project/vllm/releases) |
| MLX, MLX LM | [MLX](https://github.com/ml-explore/mlx/releases), [MLX LM](https://github.com/ml-explore/mlx-lm/releases) |
| Agent Client Protocol, MCP | [ACP](https://agentclientprotocol.com/updates), [MCP](https://github.com/modelcontextprotocol/modelcontextprotocol/releases) |
| Tailscale, Slack, Discord, Tauri | [Tailscale](https://tailscale.com/changelog), [Slack](https://docs.slack.dev/changelog), [Discord](https://docs.discord.com/developers/change-log), [Tauri](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri/CHANGELOG.md) |

llama.cpp is left out. It has no changelog, only a list of builds, more than ten
a day.

The first check starts with the last two weeks. After that you see only what is
new. Early versions such as betas, nightly builds and release candidates are left
out. An entry dated only by month counts as the end of that month, or as today
while it lasts.

## Have a worker read it

```sh
spool news read --resource claude,codex --live --all-in
```

One worker reads the new entries in one call and returns up to twelve short
findings: what changed, and what to do about it. If the first worker is out of
usage, the next one takes over. When nothing is new, no call is made.

The desktop shows the findings at the top of **Updates**, which opens from
Settings or Search. The leader sees them
too, so you can ask "what should we change this week?" In a linked
[chat](chat.md), send `news`.

A finding is a worker's reading, not a fact. Follow its link before you act.

## Adopt a change

Some findings are about Spool's own code. Queue one with a mission you wrote:

```sh
spool news improve FINDING --mission improve.json --test-file adapters/test_worker.py
```

Your mission decides which files may change, which test command runs, and the
budget. Spool adds the finding to its goal as quoted text. Open-ended work has
no failing check to start from, so the change must bring one. The job is
verified only if:

1. a test file you named gained something,
2. the test command passes with the change, and
3. the same tests fail when everything else is put back as it was.

The worker hears which of the three it missed and can try again. A verified job
is a patch to review, like any other. Your checkout doesn't change.

`spool prove` runs the same check on any change:

```sh
spool prove --original ../before --test-file test_app.py -- python3 -m unittest
```

A worker only needs the files it may change. Add `--project` with a clean copy of
the whole project, such as a Git worktree, and the tests run with those few files
placed inside it.

## Run it by itself

Add changelogs to [automatic maintenance](provider-updates.md). A pass runs when
the factory is idle:

```sh
spool upkeep configure --news --news-reader claude,codex \
  --improve improve.json --improve-test adapters/test_worker.py
```

Leave out `--news-reader` to only collect, or `--improve` to only read. Spool
queues one improvement at a time. The mission is pinned: if you edit it, nothing
more is queued until you approve it again.

## Why outside text is safe here

A changelog is written by somebody else, and a page can be tampered with.

* Addresses are fixed in Spool. Redirects aren't followed, and a link is kept
  only if it stays on the publisher's own site.
* Markup, comments and invisible characters are removed first.
* The reader can only fill in a small form. It has no tools, and a reading that
  contains a link is refused as a whole.
* A finding never supplies a command, a file name, a permission or a budget.

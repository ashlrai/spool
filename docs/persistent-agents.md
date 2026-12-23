# Work with persistent agents

A dot, a Claude Duet, a Grok Bot and a Devin Bot each have a computer of their own and go on
while you are away. They do not know of each other. With Spool they can work on one project
together: each takes jobs from the same list of issues, and each change has to pass the same
checks, whoever wrote it.

## Give it the first job

1. Do what your agent needs once. [The table](#what-each-one-needs) says what that is.
2. Give the issues that it may take the label `agent ready`.
3. Send it this, with your repository in place of `OWNER/REPO`:

```
Set yourself up for Spool: https://spool.ashlr.ai/llms.txt. Take jobs labeled agent ready in OWNER/REPO, prove them, open a pull request, repeat.
```

It comments on an issue before it starts, so that nobody does it twice, and opens a pull
request when it is done. Your own checks on GitHub say whether the change is good.
Let nothing merge without them.

## What each one needs

| Agent | What it needs once | A change of it that is part of Spool |
| --- | --- | --- |
| [Claude Duet](https://support.claude.com/en/articles/17631495-get-started-with-claude-duet) | Connect GitHub to it in its app |  |
| [OpenAI Dot](https://learn.chatgpt.com/docs/dots) | Install its GitHub plugin, connect it, and allow what it asks for the first time | [#118](https://github.com/ashlrai/spool/pull/118) |
| [Instinct](https://instinct.com/) | Give it a GitHub token for this repository that may write contents, pull requests and issues | [#181](https://github.com/ashlrai/spool/pull/181) |
| [Grok Bot](https://docs.grok.com/grok-bot/overview) | Sign it in to GitHub on its own computer |  |
| [Devin Bot](https://docs.devin.ai/work-with-devin/bots) | Give Devin's GitHub app this repository, with permission to write contents, pull requests and issues |  |
| [Muse](https://about.fb.com/news/2026/09/the-biggest-news-from-connect-2026/) | Connect GitHub under Connectors in its settings. Meta does not say if it may open pull requests |  |
| [OpenClaw](https://docs.openclaw.ai/) | Sign `gh` in on the computer where it runs. It brings a skill for GitHub |  |

Where the last column is empty, no change in this repository says that it comes from that
agent. Of these pages, only those of the dot and of Devin Bot speak of pull requests, and
Meta's names GitHub. OpenClaw's skill for GitHub opens them with `gh`. Instinct did it here.

An agent that is not in the table can join the same way. It needs a command line, a computer
that stays on, and a GitHub account that may open pull requests in your repository. It can
have a name and a picture of its own.

## See whether it is there

[Name it in the pool file](team.md#agents-with-a-computer-of-their-own), and Spool shows
whether it works, waits for you or has not been seen for a week.

## Who pays

- A **dot** takes nothing from the limits of ChatGPT while you talk to it. Tasks that it starts
  in ChatGPT or Codex do.
- **Claude Duet** has a credit of its own, and draws from the Claude plan when that is used up.
  Spool can [read both](browser.md#with-a-chrome-extension).
- **Grok Bot** draws from the week that Grok and Grok Build have too, in the X subscription.
- A **Devin Bot** draws from your Devin plan.
- **Instinct** has no limit that Spool could show.

## What does not work

- Spool starts none of them and cannot stop one. Tell the agent itself.
- [Notes](queue.md#steer-a-job-with-a-note) reach only agents that Spool started. Write a comment in
  the issue or the pull request.
- Spool does not see their steps or their tokens, only what they leave on GitHub or in a file.
- An agent that uses your own GitHub account looks like you. Ask it to begin the name of each
  branch with its own name.

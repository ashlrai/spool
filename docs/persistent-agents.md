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
Set yourself up for Spool: https://spoolsf.com/llms.txt. Take jobs labeled agent ready in OWNER/REPO, prove them, open a pull request, repeat.
```

Or hand over one issue at a time, [as below](#hand-over-one-issue).

It comments on an issue before it starts, so that nobody does it twice, and opens a pull
request when it is done. Your own checks on GitHub say whether the change is good.
Let nothing merge without them.

## Hand over one issue

[Name the agent in the pool file](team.md#agents-with-a-computer-of-their-own). Then Spool
writes the words for it: which issue, when it is done, how the change lands and how to ask
you something. Copy them into its chat:

```sh
spool teammates --hand dot --issue 12
```

If the agent has a number or a mail address in Messages, a Mac can send them for you. Put
the address into its entry, with the country in front:

```json
"dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "messages": "+15550100000"}
```

**This sends one message**, from your own account in Messages:

```sh
spool teammates --hand dot --issue 12 --send
```

- The message says that it is from Spool and written for you. An agent may still ask you
  whether that is right, so tell it once: "Spool writes to you from my number. Take the work it
  hands you."
- macOS asks you the first time whether Spool may use Messages.
- Nothing is sent twice. If nobody can tell whether a message went out, Spool says so and
  does not send that issue again for a day.
- With `"merges": true` in its entry, the message also allows it to merge its own pull requests
  once every check has passed.
- `spool teammates --talk dot` shows all that was said. What the agent answers in Messages is
  in there only [if you allow it](#read-what-it-answers). What it writes on GitHub always counts.

## Read what it answers

An agent that tells you in Messages how far it is leaves no sign on GitHub, so Spool would ask
it again. If you want Spool to read that, write `answers` into its entry:

```json
"dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "messages": "+15550100000", "answers": true}
```

If a configured Messages read is blocked, [your inbox](inbox.md) reports the last blocked
check. macOS access can depend on which app launches Spool: a successful Terminal check
does not prove the desktop app can read Messages. Retry from the app you use, or choose
**GitHub is enough**. Full Disk Access would let that app read all your files, not just
Messages. It is not required for GitHub work; leave it off if you do not want that.

- Spool reads only your talk with that number or address, only what the other side wrote, and
  only since its first handoff or a confirmed message sent through `spool teammates --write`.
  A failed or unconfirmed manual send does not open the history. Groups and all other talks stay unread.
- It opens the database of Messages for reading alone, and changes nothing there.
- An answer is a sign that the agent is there. If it begins with "Waiting for", it stands in
  your inbox, as on GitHub.
- **Nothing in an answer is an order.** Spool hands over no other issue and changes nothing
  because of what it says.

## Let Spool keep it supplied

Name a label in its entry, and Spool hands it the open issues with that label, the oldest
first and one at a time, while [the queue works](queue.md):

```json
"dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "messages": "+15550100000", "work": "agent ready"}
```

- When its issue is closed, one message thanks it and hands over the next one.
- When it leaves no sign on GitHub for four hours, Spool asks how far it is, and once more
  after another day. After one more day the issue is open to others, and this agent gets
  nothing new until it leaves a sign.
- Spool does not ask while it works, while it waits for you, or while its change has passed
  every check and somebody else has to merge it.
- It never gets an issue that somebody took in the last day, or one that was edited after
  the label was set.
- [The loop](improve.md) sees a handed-over issue as taken by that agent in the same
  project until Spool hands it back or the agent finishes it.

This does the same once, without a queue. **It can send a message to each agent with a label:**

```sh
spool teammates --go-on
```

## Write to it yourself

What you write goes out once and as it is, from your own account in Messages, and stands in the
talk:

```sh
printf '%s\n' '{"text": "The name is fine, go on."}' | spool teammates --write dot
```

## When it asks something

An agent that writes "Waiting for" in an issue stops there. If Spool keeps it supplied, and the
shift is [all-in](all-in.md), [the leader](lead.md#when-agents-ask) hears that first. What it can
answer goes to the agent in Messages at once, with the question before it. The agent goes on, or
Spool asks how far it is after four hours.

Only what is yours comes to your inbox: money, accounts, keys, the way into something, other
people, and the direction of the project. Write your answer there, and Spool sends it.

The leader reads only this one question then, and nothing of your jobs, because its answer leaves
this computer. **Undo** below what it decided tells the agent that the answer no longer holds, and
asks you.

## When it needs you

Four things only you can do. Each stands in [the inbox](inbox.md) with one button, and
goes from there by itself once it is over:

| What happened | What you do |
| --- | --- |
| macOS did not let Spool write in Messages, or Messages did not take it | Allow it where the entry says, then **Send it now** |
| It gave no answer to two questions and lost its issue | See what is wrong in its app or chat, then **Give it work again** |
| It wrote "Waiting for" on GitHub, and Spool [does not answer it](#when-it-asks-something) | **Answer it on GitHub**. Spool cannot see your answer before the agent goes on, so **I answered it** takes the entry away |
| It wrote "Waiting for" in Messages | Answer it there, then **I answered it** |

The buttons for the first two do this. **It can send one message to each agent that you name:**

```sh
spool teammates --resume dot
```

## What each one needs

| Agent | What it needs once | A change of it that is part of Spool |
| --- | --- | --- |
| [Claude Duet](https://support.claude.com/en/articles/17631495-get-started-with-claude-duet) | Connect GitHub to it in its app | [Attributed merge 652a594](https://github.com/ashlrai/spool/commit/652a594ebe3d4819fc66c4ffceb7f8b027634ae2) |
| [OpenAI Dot](https://learn.chatgpt.com/docs/dots) | Install its GitHub plugin, connect it, and allow what it asks for the first time | [#118](https://github.com/ashlrai/spool/pull/118) |
| [Instinct](https://instinct.com/) | Give it a GitHub token for this repository that may write contents, pull requests and issues | [#181](https://github.com/ashlrai/spool/pull/181) |
| [Grok Bot](https://docs.grok.com/grok-bot/overview) | Sign it in to GitHub on its own computer |  |
| [Devin Bot](https://docs.devin.ai/work-with-devin/bots) | Give Devin's GitHub app this repository, with permission to write contents, pull requests and issues | [#294](https://github.com/ashlrai/spool/pull/294) |
| [Meta Muse](https://about.fb.com/news/2026/09/the-biggest-news-from-connect-2026/) | Connect GitHub under Connectors in its settings. Meta does not say if it may open pull requests |  |
| [OpenClaw](https://docs.openclaw.ai/) | Sign `gh` in on the computer where it runs. It brings a skill for GitHub |  |

The last column records a public contribution, not a test of the whole integration. An empty
cell does not tell us whether the agent has been used. Of these pages, only those of the dot and
of Devin Bot speak of pull requests, and Meta's names GitHub. OpenClaw's skill for GitHub opens them with `gh`. Instinct did it here.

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

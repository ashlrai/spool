# Ask the leader

The leader is one of your own agents, asked about your computers and your work: why
nothing moves, which plan to use up first, what to look at next. It gets a snapshot
and answers in plain text, in your language. It suggests. It never acts.

```sh
printf '%s\n' '{"version": 1, "message": "Which jobs need attention?"}' |
  spool lead --id lead-1 --resource claude,codex --all-in --live
```

```text
Id        lead-1
Status    verified
Units     1
Action    changes
Answer    One job is verified and nothing waits. Look at its patch.
Handoffs  0
Writer    claude
```

The app, your [phone](phone.md) and a [chat](chat.md) have the same leader.

**Action** names a place to go: `status`, `queue`, `agents`, `usage`, `changes`,
`refresh`, `pause`, `resume`, `checkpoint`, `drain` or `none`. `verified` only means
that the answer has the right form. Check it before you act on it.

## Who answers

`--resource` names up to 16 workers, the first choice first. Only these see the
question. With `--all-in` another one takes over when a plan is used up. A question
costs one call and one more each time it [looks something up](#it-looks-things-up), and
`--budget` limits what it may cost with all handoffs. A call
stops after ten minutes, or sooner if the worker has less time.

## Choose a model

In the app, press the name below your message or ⌘J. **Auto** asks the first in your
order that can answer now, so not one whose plan is used up. The line below the field
names it and the next one, and its details say why others are passed over. Or choose one
model of an account, how hard it thinks and, where its tool has one, the fast mode. Then
nobody else gets the question. Who cannot answer now stands at the end, with the reason
and, where it is known, when that ends.

The list comes from your tools whenever Spool reads their limits or checks their agents,
so a new model needs no new Spool. If the one you chose is no longer in it, the first of
its family answers, and the app says so.

On the command line, `--model`, `--effort` and `--fast` choose for one question to one
worker. Your `pool.json` stays as it is:

```sh
printf '%s\n' '{"version": 1, "message": "Plan the next release."}' |
  spool lead --id lead-4 --resource opus --model opus --effort max --all-in --live
```

Spool takes only what the tool lists for this account, and otherwise says what there
is. `spool status --json` has it all under `accounts`, in `models`. A model with a limit
of its own, such as Fable, counts on that limit too.

## It looks things up

What it is told at first is short. For the rest it asks [the map](map.md), in the words of
`spool map`: which jobs failed in the last hour, what a job was sent to and why. It can ask
eight questions at once and three times before it answers. Each round is one more call, and
all of them count on the `--budget` of your question. Above the answer stands what it
looked up.

It can do that when each worker you named takes at least 128 KB (`context_bytes`). A
smaller one answers from what it is told.

## See it work

You see who answers, since when, what it does right now and what it thinks, and then the
answer while it is written. Below the finished one stand how long it took, its tokens and
[what they cost](analytics.md#see-what-it-costs) at API prices. **How it went** has each
step and all that it thought.

Claude Code, Grok and [agents that speak the Agent Client
Protocol](providers.md#use-any-other-agent) tell their thoughts and words as they come,
Antigravity only its words. Codex tells each thought once it is whole. From others, and on
Windows from all but Antigravity, the answer comes in one piece.

In a terminal, `spool trace lead-1` has both for each call, as `thought` and `text`, also
while it works.

## Keep a conversation

Each question needs a new `--id`. The app, a phone and a chat pass on what was said
before. On the command line you do it yourself, up to 16 entries of 8 KB and 64 KB
together:

```sh
spool lead --id lead-2 --resource claude,codex --all-in --live <<'JSON'
{"version": 1, "message": "And which one first?", "history": [
  {"role": "user", "text": "Which jobs need attention?"},
  {"role": "assistant", "text": "Two patches wait for you."}]}
JSON
spool lead --history --include-text
```

The last command lists the questions since `pool.json` last changed and contacts
nobody. A question that had to wait for capacity goes on with `spool lead --id ID
--resume` and the same permissions.

## What the leader sees

- Your question and the history you gave.
- How many jobs are in which state, your workers and their models, whether each can work
  now and who has nothing to do.
- Your accounts by name, how you pay for each, what a job takes from it, and what is left
  of each limit until when. It is told to use your plans first, each before it starts
  over, and a model on your own computer only for what they leave.
- What it looks up in [the map](map.md): only facts that a model may see.
- What is [new in your tools](news.md), if you had it read.
- If you [share notes with a team](team.md): the notes that fit, up to four open
  requests to the leader and which channels and computers there are.

Unless your notes say them, it sees no code, goals, commands, paths or host names.
Names of workers and accounts are in it, so choose workers that may know them.
Questions, answers and what the leader thought stay in `.spool/runs`.

## When it asks you

What only you can decide, the leader puts into [your inbox](inbox.md#let-an-agent-ask). It
reads your answer the next time you ask it something.

## Ask about a teammate's message

A teammate reports a failed test, and you want to know what to do. In the app, open
**Resources → Shared memory → Local mailbox**, then the message, and select **Ask leader
about this**. You see what is sent and who gets it before it goes. The button is there
once you have chosen a leader and [share notes](team.md) with it.

From a program, name the message in `focus`. The values come from `spool team status`
and `spool team read --kind message --id review-7`:

```json
{"version": 1, "message": "What should we check first?",
 "focus": {"id": "review-7", "revision": 23, "sha256": "...", "pool_sha256": "..."}}
```

The leader gets this one message, marked as untrusted, and nothing else from the
mailbox. It has to be a message to the leader, or an answer to you, but not one from
Slack. If the team changed since you read it, look again. Asking answers nobody and
marks nothing as done.

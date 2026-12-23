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
costs one call, and `--budget` limits what it may cost with all handoffs. A call
stops after three minutes, or sooner if the worker has less time.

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
- How many jobs are in which state, your workers and their accounts by name, whether
  each can work now, and what is left of each limit.
- What is [new in your tools](news.md), if you had it read.
- If you [share notes with a team](team.md): the notes that fit, up to four open
  requests to the leader and which channels and computers there are.

Unless your notes say them, it sees no code, goals, commands, paths or host names.
Names of workers and accounts are in it, so choose workers that may know them.
Questions and answers stay in `.spool/runs`.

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

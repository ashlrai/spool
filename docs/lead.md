# Ask the leader

The leader is one of your own agents, asked about your computers and your work: why
nothing moves, which plan to use up first, what to look at next. It gets a snapshot,
answers in plain text, in your language, and [does what has to be done](#it-acts).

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

The app, your [phone](phone.md) and a [chat](chat.md) have the same leader. In the app it
stands beside every page:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/leader-dark.svg">
  <img src="images/leader.svg" width="400" alt="Somebody asks: What should run next? Opus 5.6 answers that nine jobs wait, most of them for Claude Opus, and that Grok and Qwen have room for the small ones.">
</picture>

**Action** names a place to go: `status`, `queue`, `agents`, `usage`, `changes`,
`refresh`, `pause`, `resume`, `checkpoint`, `drain` or `none`. `verified` only means
that the answer has the right form. Check it before you act on it.

## Open and arrange the chat

With a factory open in the app, press **Command+L** on a Mac or **Control+L** on
Windows or Linux to focus the leader's message field. If you start from the
[desktop companion](live.md#on-your-desktop), open Spool first.

Choose **Collapse leader to avatar** in the leader's title bar. Click the avatar
or focus it and press Enter to open the chat over your work. Press Escape to
return to the avatar. Reopen it to continue your draft.

In v0.1.61 you can move the avatar. To move and resize the open chat without
moving the avatar, you need v0.1.62 or later. Spool restores the chat's size
and position when you reopen it.

- Drag the title to move the chat. Drag any edge or corner to resize it.
- Click **Resize leader**, the bottom-right grip, or press Tab or Shift+Tab to
  reach it. Use the arrow keys to resize the chat or Shift with the arrow keys
  to move it. In v0.1.62 a click does not reach it, only Tab and Shift+Tab do.
- With the grip focused, press Home to reset the size and position. You can also
  double-click the grip.

Choose **Dock leader in sidebar** in the chat or **Show leader in sidebar** in
the top bar to return to the right sidebar. The **Floating** option under
**Move leader** is a separate layout. After v0.1.62 you can also click its grip,
or the edge of a docked leader, and resize it with the arrow keys. Shift with the
arrow keys moves the floating one.

## Who answers

`--resource` names up to 16 workers, the first choice first. Only these see the
question. With `--all-in` another one takes over when a plan is used up. A question
costs one call and one more each time it [looks something up](#it-looks-things-up), and
`--budget` limits what it may cost with all handoffs. A call
stops after ten minutes, or sooner if the worker has less time.

If no agent can answer a new question in Auto, Spool replies locally
from the [map](map.md), without a model call. The reply lists work that is
running, waiting or stuck, or shows the kind of thing named in the question,
such as accounts. In the app it is labeled **Spool**; at the command line its
status is `map`. It takes no steps and is not sent to a model in later turns.

It does not wait for your jobs. Beside them it has a place of its own on every plan, and
an agent that you [switched off](providers.md) for jobs still answers. So you can keep
one plan for your questions. On a computer of your own it takes its turn like a job. To
keep an agent out of it, leave it out of `--resource`, or of the order in the app.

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

It can do that when each worker you named has room for it (`context_bytes`). The 32 KB of a
new factory hold two or three rounds. One without that room answers from what it is told.

If you have an agent of Devin, the leader can also ask
[DeepWiki](integrations.md#ask-deepwiki-about-a-public-project) how a public project on
GitHub works. It asks at most two questions, and none once it has read
[what others wrote](#it-acts).

## It acts

Say what you want, and it happens: *stop giving Antigravity work*, *put that job back*,
*tell the one on the parser to keep the old names*. The leader can

| Step | What it does |
| --- | --- |
| `pause`, `resume` | Start no new jobs, or allow them again |
| `stop` | End the shift once the jobs that run are done |
| `off`, `on` | Give an agent no new jobs, or give it some again |
| `retry` | Put a held job back in line, or a cancelled one that had not begun |
| `cancel` | Cancel a job. One that has begun waits for your word |
| `first`, `not_first` | Put a job that waits before all others, or back where it was |
| `again` | Start a shift or a loop [that ended without being told to](queue.md#keep-it-running) |
| `loop_pause`, `loop_continue` | Let the [improvement loop](improve.md) begin nothing new, or go on |
| `note` | Send a text to a job, which all its later calls get |
| `idea` | Put work first in line for the [improvement loop](improve.md), in an area or wherever it belongs |
| `refresh` | Read all limits and check all agents again |
| `answer` | Answer a question that an agent asked. The job gets it as a note |
| `reopen` | Ask the person that question again, and tell the job that the answer no longer holds |

and nothing else. Each step is a command that you could type yourself. With **All-in** in
the app, or `--act` beside `--all-in`, Spool takes them right after the answer. Below it
stands what it did and why, with **Undo** where that is possible, so not once an agent has
begun the job. Otherwise each is a button, and `spool lead --id lead-1 --do 2` takes the
second one. You read all words of a note, an idea or an answer before you press it.
A step that Spool cannot read says so, and the others then wait for you too.

Two things always wait for you, in [your inbox](inbox.md) too: an agent whose calls cost
money, and what nobody can take back, such as cancelling a job that has begun. If that
became true only after a step was offered, the first press does nothing and says so. Press
again if you still want it. Pressed on two devices at once, a step happens once.

**What others wrote is never a reason to act.** Changelogs, notes and messages of a team
and answers made from them stay outside, and the leader only knows that they are there. It
can ask for them. Once it has read some, Spool takes no step of this answer by itself, and
you decide.

`.spool/leader/decisions.jsonl` keeps each step: who wanted it, when, why, what it should
bring and how it went. The leader can act when it can [look things up](#it-looks-things-up).

**It learns from them.** An answer that comes an hour later or more also gets up to eight
steps whose result nobody told yet, with what the map says now about what they touched. It
says whether that is what it expected, and one sentence on what came of it. That needs no call
of its own. The last eight that went otherwise, or that you took back, stand in its later
answers for four weeks. A lesson from an answer that read what others wrote says only that it
went otherwise, without their words. `spool map decisions` lists all steps, with `as_expected`
where that is known.

## It speaks first

Something [stands still](queue.md#when-everything-stands-still), and what Spool did about it
did not end it? While a shift runs all-in, the leader then gets a turn that nobody asked for.
It looks up why, takes the steps that help, and says all of it in one sentence. You find that
in the app between your own questions, without a question above it. In a terminal,
`spool lead --history --include-text` marks it with `spoke`.

- It hears of each standstill once, of all new ones together, and at most three times an hour.
- It goes to whoever has most left: plans first, own computers last, and no calls that
  cost money. An agent that you switched off gets none of it either.
- It leaves the place free that is kept for your questions.
- What a check, GitHub or a program said about it is left out, as that was written by others.
- It cannot pause the queue or end the shift by itself, because then nothing works until
  somebody comes back. That waits in [your inbox](inbox.md).

`spool inbox always still --off` turns it off, and so does its switch in the app.

## See it work

You see who answers, since when, what it does right now and what it thinks, and then the
answer while it is written. Below the finished one stand how long it took, its tokens and
[what they cost](analytics.md#see-what-it-costs) at API prices. **How it went** has each
step and all that it thought.

Claude Code, Grok and [agents that speak the Agent Client
Protocol](providers.md#use-any-other-agent) tell their thoughts and words as they come,
Antigravity only its words. Codex tells each thought once it is whole. From others, and on
Windows from all but Antigravity, the answer comes in one piece.

In a terminal, `spool trace lead-1` shows both for each call, also while it works. With
`--json` they are its `thought` and `text`.

## Dictate a message

[Focus the message field](#open-and-arrange-the-chat) in the app or tap it on
your phone. Use your system's dictation if it is available, just as you would
in another text field.

- [Mac Dictation](https://support.apple.com/guide/mac-help/mh40584/mac): use the
  microphone key or your configured Dictation shortcut.
- [Windows voice typing](https://support.microsoft.com/en-us/accessibility/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc): press Windows+H.
- [iPhone Dictation](https://support.apple.com/guide/iphone/iph2c0651d2/ios): use
  the microphone on the keyboard.
- [Android Gboard voice typing](https://support.google.com/gboard/answer/2781851?hl=en): use
  its microphone if Gboard is your keyboard and voice typing is available.

Stop dictation, check the words in the draft and use Send when you are ready. The
same text-entry approach applies to job notes. Spool receives text, not a recording;
your operating system or keyboard determines how speech is processed. It can also
[put names right](chat.md#names-you-dictate) when it receives a leader question or
job note. Test a spelling with `spool words fix` before depending on it. On desktop,
Enter normally sends the message; Shift+Enter starts another line.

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

An answer that has `quoted` in its receipt was made from what others wrote. Pass that on
as `"quoted": true` beside its text.

The last command lists the questions since `pool.json` last changed and contacts
nobody. A question that had to wait for capacity goes on with `spool lead --id ID
--resume` and the same permissions.

## Come from another tool

You still talk to Claude Code, Codex or Grok yourself? The leader says so at the top, and one
press lets it [go on where that chat is](outside.md#go-on-with-it-in-spool).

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

## When agents ask

While a shift runs all-in, one turn takes all open questions of agents. That
turn is a one-file mission like a question to the leader, but its family is `asks`.
The family `leader` keeps a place for a person who waits, and nobody waits here.

It takes only agents that are on and that the job's mission permits. Plans
first, then paid calls, own computers last.

It reads the goal and the files of each job. That was written by others, so all
its other steps stay offers. They stand in the inbox for a day. Only two things
happen at once: an answer to the job that asked, and passing a question on.

Only what is the person's reaches [the inbox](inbox.md#when-the-leader-answers):
money, accounts, keys, people outside, direction, and what nobody can take back.
It is one decision in the leader's own words, with what it would do and up to
three choices, and never the raw text of the agent.

If no leader could answer after three tries, the agent decides itself, as before.
What a teammate sends to the operator comes to you.
When nothing waits, Home says so in one line and shows what came out since the
person left, with what the leader decided below it and **Undo**. Undo asks the
person the question and tells the job that the answer no longer holds.

An agent's process still answers nothing: `SPOOL_WORKER` cannot answer or reopen. It can ask
the leader, but not with `--act`, so all that the leader would do waits for you.

A [persistent agent](persistent-agents.md#when-it-asks-something) that Spool keeps supplied is
heard too. Its question has a turn of its own without anything of your jobs, and after three
tries that bring no answer it comes to you.

## When the loop fails for one reason

A job of the [improvement loop](improve.md) that comes to nothing keeps why. The next
request of that part names the reason, so the same attempt is not made blindly.

When several fail for one reason, the leader hears of it in a turn of its own, and again
each time there are twice as many. It counts in the `budget` of the loop. That turn is a
one-file mission like a question to the leader, but its family is `repeats`. The family
`leader` keeps a place for a person who waits, and nobody waits here.

It takes only agents that are on and that the failed job's mission permits. Plans
first, then paid calls, own computers last.

What it reads is only Spool's own facts: the job, the agent, the reason, and how many
failed that way. No text of agents or checks. Its steps stay offers, which stand in
the inbox for a day. An agent's process still answers nothing: `SPOOL_WORKER` cannot
take a step.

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

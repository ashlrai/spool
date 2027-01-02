# Work with Spool from a chat app

Pair your own Telegram bot, Slack app, Discord bot or mailbox with a running
factory. Message it privately to check usage, leave a note or pause work.
Your computer calls out to the service. No public web address is needed.

For a team, [review a Slack channel post](bus.md#write-to-a-slack-channel)
and fetch replies into your inbox. Channel messages cannot control the queue.
With [iMessage](bus.md#send-through-imessage), a Mac shortcut sends reviewed
text to one contact. The shortcut is one-way. Separately, you can allow Spool
to [read a persistent agent's replies](persistent-agents.md#read-what-it-answers)
in Messages. Those replies never act as commands.

## Set it up

In the app, open **Phone**, then **Chat apps**, and follow the steps. From a
terminal, start the server in your pool's folder and leave it running. This uses
the same [permissions as a paired phone](phone.md#what-it-may-do).

```sh
spool remote serve
```

You can already check status, leave notes and pause or resume work once paired.
To let a chat start work, add `--start` when starting the server. To answer
questions, add `--leader` followed by the workers you allow, such as `codex,claude`:

```sh
spool remote serve --start --leader codex,claude --live --all-in
```

Without `--live --all-in` nobody who works on a plan or on another computer begins or answers
anything. In the app that is **All-in mode** in **Factory settings**. Choose the [spending limits](all-in.md) on the computer.

In a second terminal in the same folder, add your Telegram bot.

```sh
spool remote chat add telegram
```

It asks for the token without showing it, checks it and prints a link and a code that
works once, for ten minutes. Open the link and send the code. In Telegram and email it
is already filled in. `spool remote chat link telegram` makes a new code.

| Service | What you need |
| --- | --- |
| Telegram | A bot token from [@BotFather](https://t.me/BotFather). Send it `/newbot` |
| Slack | Your own app with `chat:write`, `im:history` and `im:write`, its bot token, and your member ID as `--person`. Spool's app has a link that makes it |
| Discord | A bot token of your own application, a server that you share with the bot, and your user ID as `--person` |
| Email | An app password, and your address as `--person`. The mailbox has to accept `name+anything@`. Gmail, iCloud and Fastmail are known, others need `--imap` and `--smtp` |

For Slack, Discord or email, use `spool remote chat add slack --person MEMBER_ID`,
`spool remote chat add discord --person USER_ID` or
`spool remote chat add email --person ADDRESS`. Enter the token or app password
at the prompt. Use `spool remote chat list` to check which chats are linked.

## What to write

Send `status` first, then `usage` to see how much of a plan remains. If a job
named `fix-login` needs a hint, send `note fix-login Check an expired link too`.
The next agent on that job sees your note.

| Message | What happens |
| --- | --- |
| `status`, `jobs`, `usage`, `news` | Who works on what, the latest jobs, what is left and what the last 24 hours [cost](analytics.md#see-what-it-costs), what is new in your [tools](news.md) |
| `inbox` | How much [waits for you](inbox.md), and of what kind |
| A number, such as `1` | The answer, or the step of the leader, that had this number in the last list when you wrote it. If that is not clear, or the list is older than a day, nothing happens and you get the list again |
| `run`, `run 4h` | Work until the queue is empty, or for some hours. Needs `--start`, and `--live --all-in` for agents on a plan |
| `pause`, `resume`, `stop` | Start nothing new, go on, or stop after the current step |
| `note JOB your text` | The next agent on that job reads it |
| `retry JOB`, `cancel JOB` | Queue a held job again, or drop one that waits |
| `mute`, `unmute` | Get answers only, and no word when something waits for you, or get all news again |
| `unlink`, `help` | Leave this chat, or list the commands |
| Anything else | A question to the leader. Needs `--leader` |

Write in the chat itself. Spool reads no thread below a message, and cannot say so there.

A command stands alone in the first line. "Should I cancel fix-auth?" is a question,
and "Stop." is a command. The leader only suggests here. What it offers to do comes with
numbers, and only your own message does it. A question uses a call of one of the workers in
`--leader`.

## When something waits for you

```text
2 things need you
A sign-in and a question. Jobs wait for that.

1: You decide

Send a number, or read and answer it in Spool, on your computer or its phone page
```

The message never says what is asked, because the chat service keeps what it carries. Only
an answer that lets work go on has a number: to try again, to resume, or to let the agent
decide. Everything else you read on your computer or on the [phone page](phone.md).

New things wait a minute for more to come, then nothing follows for ten minutes, and each
is told once. [Quiet hours](inbox.md#be-told-while-you-look-elsewhere) hold for the chat
too, also for the word that work has stopped.

## Names you dictate

A phone writes what it hears, so "Ashlr.AI" arrives as "ashley ai". Spool puts names
right in questions to the leader and in notes to a job, wherever you write them:

```sh
spool words add Ashlr.AI --heard "ashler a i" --heard "ashley ai"
spool words fix "ask ashley ai about it"
spool words
```

It knows the names you add, the folder of your pool and its repository, and those in
[Lexicon](https://github.com/ashlrai/lexicon) if you use it. In a chat it knows your
jobs too. It only replaces up to four words that, written as one, are a name it knows
or something you said is heard for one. Code, paths, links and what stands in quotation marks stay as they
are.

## How it stays yours

- Only the account that sent the code is heard. Group chats are ignored. For email,
  Spool also makes a secret address, because a sender is easy to fake.
- What a chat may do is fixed when the server starts. It never sees code, patches or
  paths.
- A message older than ten minutes does nothing.
- A message is marked as read before Spool acts on it. A crash can lose one, but
  never does it twice.
- The token lies in a private file under `.spool/chat` and is never shown.

The chat service sees and keeps what you and Spool write there.

```sh
spool remote chat remove telegram
```

This forgets the token and unlinks the chats.

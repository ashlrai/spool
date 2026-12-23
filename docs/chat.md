# Work with Spool from a chat app

Write to Spool in Telegram, Slack, Discord or email. Ask how it goes, give a job a
hint, start or stop work, and hear when something is done or needs you. You connect
your own bot or mailbox. Your computer only calls out, so nothing is opened to the
internet.

## Set it up

In the app, open **Phone**, then **Chat apps**, and follow the steps. From a
terminal, start the server in your pool's folder and leave it running. It is the same
one as for a [phone](phone.md), with the same permissions:

```sh
spool remote serve --start --leader codex,claude --live --all-in
```

After `--leader`, name workers of your pool. Then, in a second terminal in the same
folder, add a service:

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

iMessage has no bots. Use the [phone page](phone.md), or let Spool [send a message
that you have read](bus.md#send-through-imessage).

## What to write

| Message | What happens |
| --- | --- |
| `status`, `jobs`, `usage`, `news` | Who works on what, the latest jobs, what is left and what the last 24 hours [cost](analytics.md#see-what-it-costs), what is new in your [tools](news.md) |
| `inbox` | How much [waits for you](inbox.md), and of what kind |
| A number, such as `1` | The answer that has this number in the last message |
| `run`, `run 4h` | Work until the queue is empty, or for some hours. Needs `--start` |
| `pause`, `resume`, `stop` | Start nothing new, go on, or stop after the current step |
| `note JOB your text` | The next agent on that job reads it |
| `retry JOB`, `cancel JOB` | Queue a held job again, or drop one that waits |
| `mute`, `unmute` | Get answers only, and no word when something waits for you, or get all news again |
| `unlink`, `help` | Leave this chat, or list the commands |
| Anything else | A question to the leader. Needs `--leader` |

A command stands alone in the first line. "Should I cancel fix-auth?" is a question,
and "Stop." is a command. The leader can suggest something, but only your own
message does it. A question uses a call of one of the workers in `--leader`.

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
or something you said is heard for one. Code, paths and links stay as they are.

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

# Talk to the leader from a chat app

Leave your computers working and keep in touch from Telegram, Slack, Discord
or email. Ask the leader anything in your own words, check on work, steer a
job, and hear when a shift ends or something needs you.

You connect your own bot or mailbox. Spool runs no service in between, and
your computer makes only outgoing connections. Nothing is opened to the
internet.

## Set it up

In the desktop app, select **Phone**, then **Chat apps**. Turn access on,
choose a service and follow its steps. Scan the code to link your own chat.

From a terminal, start the server once and leave it running:

```sh
spool remote serve --start --leader codex,claude --live --all-in
```

Then connect a service. The command asks for the token without showing it,
checks it, and prints a link with a one-time code.

```sh
spool remote chat add telegram
```

| Service | What you need |
| --- | --- |
| Telegram | A bot token from [@BotFather](https://t.me/BotFather). Send it `/newbot` |
| Slack | Your own app with `chat:write`, `im:history` and `im:write`, its Bot User OAuth Token, and your member ID as `--person` |
| Discord | Your own application's bot token, a server you share with the bot, and your user ID as `--person` |
| Email | An app password, and your address as `--person`. Gmail, iCloud and Fastmail are known. Others need `--imap` and `--smtp` |

The desktop app has a link that creates the Slack app with exactly those
permissions.

## What you can send

| Message | Result |
| --- | --- |
| `status`, `jobs`, `usage` | Who is working on what, recent jobs, and what is left |
| `news` | What changed in the [tools you use](news.md) |
| `run`, `run 4h` | Work until the queue is empty, or for a number of hours |
| `pause`, `resume`, `stop` | Hold new work, continue, or stop after the current step |
| `note JOB your message` | Steer a job. Its next agent call sees the note |
| `retry JOB`, `cancel JOB` | Queue a job again, or drop it |
| `mute`, `unmute` | Turn updates about finished work off or on |
| `unlink` | Disconnect this chat |
| Anything else | A question for the leader |

Only a message that is exactly a command acts as one. "Should I cancel
fix-auth?" is a question. The leader can suggest a next step, but nothing
happens until you send the word yourself. Each question uses one call from
the workers you allowed.

## Names you dictate

A phone writes what it hears, so "GitHub" can arrive as "git hub" and the job
`fix-auth` as "fix auth". Spool puts names right in everything you tell the
leader or an agent, from a chat, your phone, the app or the command line. It
only replaces up to four words that, written as one, are exactly a name it
knows. Anything else stays as you said it, and so do code, paths and links.

It knows your jobs, the project's folder and repository, the terms in your
[Lexicon](https://github.com/ashlrai/lexicon) if you use it, and the names you
add:

```sh
spool words add Ashlr.AI --heard "ashler a i" --heard "ashley ai"
spool words fix "ask ashley ai about it"
spool words
```

## How it stays yours

* A chat is linked with the same one-time code as a phone: ten minutes, five
  tries. After that, only the account that sent the code is heard. Anyone else
  gets one short reply and no information.
* Permissions are fixed when the server starts. A chat can't raise them, add
  jobs, or see code, patches or paths.
* A message older than ten minutes does nothing. "run 8h" sent while your
  computer was off won't surprise you in the morning.
* A message is recorded as read before Spool acts on it. A crash can lose one,
  but never repeats it.
* The token is in a private file under `.spool/chat`. It is never an argument,
  an environment variable, a log line or part of a reply.
* Group chats are ignored. Email also needs a secret address that Spool makes
  for you, because a sender's name is easy to fake.

Your messages and the answers pass through the chat service and are kept there
by its own rules. Don't use one for anything your organization wouldn't allow
in that chat.

To disconnect a service, forget its token and unlink its chats:

```sh
spool remote chat remove telegram
```

## iMessage

iMessage has no bots, so it can't hold a conversation with Spool. Use the
[phone page](phone.md), which works like an app on an iPhone. Spool can still
[send a reviewed message](messages.md) through a Mac Shortcut.

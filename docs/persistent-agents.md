# Work with persistent agents

OpenAI Dot, Claude Duet, Instinct, Grok Bot and Devin Bot can keep working outside
a Spool shift. They are not coding workers that Spool starts or controls. Some have
provider-hosted computers; others delegate work to their own tools. Spool can
coordinate an approved repository handoff and observe what they leave behind.

Keep three connections separate: the agent's own account, its access to a particular
repository, and how you reach it. Connecting a chat does not connect its GitHub,
browser or desktop. A Mac that sends a message is not the computer that runs the
agent's work.

## Give it the first job

1. Open the agent in its own app and complete any account setup there.
   [The table](#what-each-one-needs) links to the provider's instructions.
2. Connect only the repository and actions needed for one approved test issue.
   Use the provider's own connection flow; do not paste tokens or sign-in codes in
   chat or the pool file. If the provider cannot open a pull request, keep the
   handoff manual.
3. Add the agent under `teammates` in your
   [pool file](team.md#agents-with-a-computer-of-their-own). For example:

```json
"teammates": {
  "dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "branches": ["dot"]},
  "instinct": {"kind": "instinct", "project": "OWNER/REPO", "branches": ["instinct"]}
}
```

Replace the repository and branch prefixes with those you actually use. First
ask the agent, in its own chat, to inspect one named issue in an approved test
repository. Confirm that it can read the issue, then authorize a narrow change
with a check and a pull request for review. Ask it to use its own branch prefix.
Do not grant merge permission just to connect it.

Run `spool teammates --refresh` in the factory against your own authorized
GitHub CLI session. This looks for repository evidence; it does not send to
the agent or start a job. A new pool entry can show **unseen** until a matching
sign is found. If the agent cannot write to GitHub, use its own chat to review
its answer instead.

## Hand over one issue

[Name the agent in the pool file](team.md#agents-with-a-computer-of-their-own). Then Spool
writes the words for it: which issue, when it is done, how the change lands and how to ask
you something. Copy them into its chat:

```sh
spool teammates --hand dot --issue 12
```

The command without `--send` prepares the handoff; read it before copying it to
the agent's own chat. No Messages permission is needed for that path. The preview
can include a token setup link from its registry; that link is not needed to
connect a provider that already has approved access. Use the provider's own
secure connection flow rather than sending a token or setup link to a chat.

If the teammate has no Messages address, name the app, its chat there and a worker
whose list allows the app:

```json
"duet": {"kind": "claude-duet", "project": "OWNER/REPO", "app": "Claude Duet", "chat": "Spool", "worker": "maker", "work": "agent ready"}
```

Without `worker` Spool takes the first one that is switched on and whose list allows the app.

`chat` is the name of its chat as it stands in the app. Take one that no other chat there has,
and not the name of the app itself. Spool writes and listens there only
while the title of the window, a heading or the selected row says that name. Large and small
letters do not matter, nor does a count in brackets beside it, as in `Spool (3)`. While another
chat is open, Spool writes nothing, keeps nothing of what it says, and asks you in
[your inbox](#when-it-needs-you) to open the right one. The same goes for an entry without
`chat`, such as one from before Spool asked for it.

`spool teammates --go-on` then hands over, thanks and asks through that app, and
opens the app in the background when it has no window.

Claude Duet keeps working on its own cloud computer when the Mac is closed. Add
`"web": true` so Spool can read and write Duet at `claude.ai/duet` from any
standby machine or a hosted factory. The desktop app is tried first; the web is
the fallback. Chrome on that machine needs a signed-in Duet tab and remote
debugging.

Spool leaves words alone that you began to write there. It says that a message went
out only once the page or the app let it go. If they do not take it, Spool takes it back
and says that it was not sent.

With `"answers": true` Spool reads that page or window as well. An app or a window that you
closed stays closed while it reads. Only what stands there for the first time counts as an
answer. A page that stays as it is says nothing, so Spool asks after a while and then lets the
issue go.

If the provider supports a direct Messages conversation, and you have explicitly
approved that recipient and handoff, a Mac can send it from your own account.
Verify the provider's address in its app or existing one-to-one conversation,
then put it into the entry (with the country code for a number):

```json
"dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "messages": "+15550100000"}
```

**This sends one message**, from your own account in Messages:

```sh
spool teammates --hand dot --issue 12 --send
```

- The message identifies Spool as writing on your behalf. The receiving agent's
  own approval and permission rules still apply; a message is not a grant.
- macOS asks you the first time whether Spool may use Messages.
- Nothing is sent twice. If nobody can tell whether a message went out, Spool says so and
  does not send that issue again for a day.
- With `"merges": true` in its entry, the message also allows it to merge its own pull requests
  once every check has passed. The repository's required checks, approval rules and
  the provider's own permissions still apply.
- `spool teammates --talk dot` shows all that was said. What the agent answers in Messages is
  in there only [if you allow it](#read-what-it-answers). What it writes on GitHub always counts.
  The app [shows the same](#write-to-it-yourself).

## Read what it answers

An agent that tells you in Messages how far it is leaves no sign on GitHub, so Spool would ask
it again. If you want Spool to read that, write `answers` into its entry:

```json
"dot": {"kind": "chatgpt-dot", "project": "OWNER/REPO", "messages": "+15550100000", "answers": true}
```

If a configured Messages read is blocked, [your inbox](inbox.md) reports the last blocked
check. macOS access can depend on which app launches Spool: a successful Terminal check
does not prove the desktop app can read Messages. Retry from the app you use, or choose
**GitHub is enough**. Until then Spool does not ask that agent again and leaves its issue
with it, because it may have answered. Full Disk Access would let that app read all your
files, not just Messages. It is not required for GitHub work; leave it off if you do not
want that.

- Spool reads only your talk with that number or address, only what the other side wrote, and
  only since its first handoff or a confirmed message sent through `spool teammates --write`.
  A failed or unconfirmed manual send does not open the history. Groups and all other talks stay unread.
  The talk is found by the address, its handle, or a chat guid such as `any;-;` plus that address.
  A reply whose text is only in `attributedBody`, or a bare link with a rich preview, counts too.
- A tapback, such as a thumbs up on your message, is not read. To Spool, an agent that only
  taps back has said nothing, so it can be asked again. A message with only an emoji counts as
  an answer. Neither one finishes the issue.
- It opens the database of Messages for reading alone, and changes nothing there.
- An answer is a sign that the agent is there. If it begins with "Waiting for" or asks you to
  confirm something, it stands in your inbox, as on GitHub.
- **Nothing in an answer is an order.** Spool hands over no other issue and changes nothing
  because of what it says. If an agent asks only whether it may begin the issue that it has from
  Spool, Spool says yes. Anything else that it asks is yours to answer.

## Let Spool keep it supplied

Only after the one-issue handoff works, and you have approved the scope of recurring
work, you can name a dedicated label in its entry. Spool can offer the open issues
with that label, oldest first and one at a time, while [the queue works](queue.md).
Keep the label limited to issues you intend that agent to receive; leave `work`
out for manual handoffs:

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

## Keep an unlimited teammate productive

A teammate that is always there, such as one you use only for this factory, can
be marked `unlimited` (or `persistent`). Spool then writes to it whenever it is
idle: no reply and no pull request for `idle` seconds, 45 minutes by default.
It takes the next `agent ready` issue whose files no open pull request, running
job or other lease touches, reads the reply into the job, asks once when it is
quiet, and lets the issue go if it stays silent. Unlimited teammates get work
before a metered worker. Put the address or the app in the pool file only:

```json
"instinct": {"kind": "instinct", "project": "OWNER/REPO", "messages": "+15550100000",
  "answers": true, "unlimited": true, "channel": "messages"},
"duet": {"kind": "claude-duet", "project": "OWNER/REPO", "unlimited": true,
  "channel": "app", "app": "Chat", "chat": "Spool"}
```

`spool status` shows each one's current assignment and last reply. The address
is not in that report.

This does the same once, without a queue. **It can send a message to each agent with a label:**

```sh
spool teammates --go-on
```

## Write to it yourself

In the app, press the agent in the resource pool. You read what was said, the oldest first, with
the time, the issue and whether it went out. A line that did not go out says why. Below it you
write to the agent. This works for an agent whose entry has `messages`, `app` or `web`.

What you write goes out once and as it is, from your own account, and stands in the talk. In a
terminal:

```sh
printf '%s\n' '{"text": "The name is fine, go on."}' | spool teammates --write dot
```

- Words that did not go out stay in their field in the app. Repair what the talk names, and press again.
- If nobody can tell whether they went out, the talk says so. Look there before you write again.
  Spool does not send the same words twice within a day.
- What you began to write is still there after you closed the talk.

## When it asks something

An agent that writes "Waiting for" in an issue stops there. If Spool keeps it supplied, and the
shift is [all-in](all-in.md), [the leader](lead.md#when-agents-ask) hears that first. What it can
answer goes to the agent in Messages at once, with the question before it. The agent goes on, or
Spool asks how far it is after four hours.

Only what is yours comes to your inbox: money, accounts, keys, the way into something, other
people, and the direction of the project. Write your answer there, and Spool sends it once.
If the agent asks the same again later, that is a new question and can get the same answer.

The leader reads only this one question then, and nothing of your jobs, because its answer leaves
this computer. **Undo** below what it decided tells the agent that the answer no longer holds, and
asks you.

## When it needs you

Four things only you can do. Each stands in [the inbox](inbox.md) with one button, and
goes from there by itself once it is over:

| What happened | What you do |
| --- | --- |
| Messages, its app or its page did not take what Spool wrote, or its entry names no `chat` | Do what the entry in the inbox says, then **Send it now** |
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
| [Claude Duet](https://support.claude.com/en/articles/17631495-get-started-with-claude-duet) | Use approved connections or a Claude Code handoff; verify PR access | [Attributed merge 652a594](https://github.com/ashlrai/spool/commit/652a594ebe3d4819fc66c4ffceb7f8b027634ae2) |
| [OpenAI Dot](https://learn.chatgpt.com/docs/dots) | Connect the GitHub plugin to the approved repository; texting is separate | [#118](https://github.com/ashlrai/spool/pull/118) |
| [Instinct](https://instinct.com/) | Use its chat; verify a secure repository connection before handoff | [#181](https://github.com/ashlrai/spool/pull/181) |
| [Grok Bot](https://docs.grok.com/grok-bot/overview) | Connect GitHub under Connect apps with approved repository scope |  |
| [Devin Bot](https://docs.devin.ai/work-with-devin/bots) | Create a Bot and approve its GitHub connection for this repository | [#294](https://github.com/ashlrai/spool/pull/294) |
| [Meta Muse](https://about.fb.com/news/2026/09/the-biggest-news-from-connect-2026/) | Connect GitHub under Connectors in its settings. Meta does not say if it may open pull requests |  |
| [OpenClaw](https://docs.openclaw.ai/) | Sign `gh` in on the computer where it runs. It brings a skill for GitHub |  |

For Claude Duet, use the [connected apps and Claude Code handoff](https://support.claude.com/en/articles/17631495-get-started-with-claude-duet)
available on your plan; Duet's help does not establish direct PR-writing access. Open your
Dot in ChatGPT; texting is available on eligible accounts and has separate permissions.
Start Instinct in its supported iMessage conversation. Its public site does not document a
GitHub connector or token setup; only use a secure, repository-scoped connection if available,
and verify one issue first. Do not put a token in chat.
Grok Bot's [Connect apps instructions](https://docs.grok.com/grok-bot/computer-and-apps)
describe its provider connection, not a Spool worker. Verify one approved issue. Its [FAQ](https://docs.grok.com/grok-bot/faq)
explains that bots on one user account share a cloud computer; separate screens
do not establish separate compute or isolation. Grok Bot's [approvals](https://docs.grok.com/grok-bot/approvals-security-and-privacy)
remain with the teammate who requested the action in the originating conversation.
A Spool handoff or inbox answer does not establish that the provider approved it. Devin's optional
[iMessage linking](https://docs.devin.ai/work-with-devin/bots/imessage) is in Bot settings:
keep the one-time code private. Enterprise plans do not offer this channel.

The last column records an attributed public contribution, not a test of the whole
integration, a guarantee of today's access, or a live session. An empty cell means
no contribution receipt is listed. Provider instructions can change; confirm
availability and the scoped actions in the agent's own app.

The same observation path works for another agent with a name and approved
repository evidence or a file it writes. It does not require the agent to run on
your laptop. [A configured hosted coding worker](hosted.md) is a different path:
Spool can run jobs with a supported adapter, rather than merely observe a teammate.

## See whether it is there

[Name it in the pool file](team.md#agents-with-a-computer-of-their-own), then refresh.
The status is an inference from configured evidence, not a provider presence API.

| Reading | What it means |
| --- | --- |
| `working` | A qualifying sign within one day and an open pull request or claimed issue. It does not establish a running process. |
| `waits` | Its most recent qualifying repository sign or allowed Messages reply asks for an answer with `Waiting for`. |
| `idle` | Matching evidence within seven days, but no open work qualifies as recent. |
| `unseen` | No qualifying recent evidence. Check the repository, branch prefixes, GitHub sign-in and the agent's own app. |

If a local owner actually observes a teammate working, [a scoped activity report](team.md#current-activity-reported-by-the-owner)
can appear in Home as reported activity, distinct from observed queue work. It expires
after two minutes; never renew from an old message or a historical PR. For supported
provider sessions, see [outside activity](outside.md). This does not turn a chat into a
worker, infer a model or quota, or authenticate its present activity.

For Grok Bot on a Mac, [the team roster](team.md) can read the displayed bot names
when the sidebar is open and the required local access is already granted. This is
a roster, not a reading of messages, a connection to its cloud computer or a
live-job count.

## Who pays

Work outside Spool remains subject to each provider's plans, allowances and
approvals. Check the provider's own usage view; a teammate status or owner-local
report does not measure spending. A configured [Claude Duet usage reader](browser.md#with-a-chrome-extension)
is separate from its teammate entry. The provider's actual allowance is not a
result Spool can infer from a GitHub contribution.

## What does not work

- Spool starts none of them and cannot stop one. Tell the agent itself.
- [Notes](queue.md#steer-a-job-with-a-note) reach only agents that Spool started. Write a comment in
  the issue or the pull request.
- Spool does not see their internal steps, token use, chat history or browser state.
  It sees configured repository/file evidence, and only the [Messages replies](#read-what-it-answers)
  you have separately allowed. It cannot infer a live session from any of those signs.
- An agent that uses your own GitHub account looks like you. Ask it to begin the name of each
  branch with its own name.

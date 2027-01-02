# Answer what waits for you

Agents work without you. A few things only you can do or decide: sign in again, try a
job once more whose check broke, say which of two names is right. All of that lies in
one list, the inbox, with its answers beside it. An answer does at once what has to be
done, and the agents go on.

```sh
spool inbox
```

```text
Which name should the option get?
  I would take quiet.
  Its job waits for your answer.
  from claude, job quiet-option, for 12m 0s, 1 job waits
    quiet               spool inbox answer question-0a1b2c3d4e5f 1
                        It goes on with this.
    silent              spool inbox answer question-0a1b2c3d4e5f 2
                        It goes on with this.
    You decide          spool inbox answer question-0a1b2c3d4e5f 3
                        It decides within what it may already do, and says how.
    Say something else  spool inbox answer question-0a1b2c3d4e5f "…"
                        It goes on with your words.
  If you do nothing, this job waits. All others go on.

The check of “Parser errors” broke. Try again?
  The check itself did not run through, so nobody knows whether the change is good.
  job parser-errors, for 5h 2m, 1 job waits
    Try again  spool inbox answer held-parser-errors 1
               The next agent with room goes on with it.
    Cancel it  spool inbox answer held-parser-errors 2
               Nobody does this work, and nothing of it is used.
  If you do nothing, the work waits.
```

Each question says why it comes to you, what follows from each answer, and what happens
if you do nothing. The recommended answer comes first, and for most kinds it says
why. For five minutes after an answer the app and the phone say what was done.

In the app, the same looks like this:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/inbox-dark.svg">
  <img src="images/inbox.svg" alt="A question in large letters: Should the export keep the old column names? Below it stands what the agent would do, that its job waits, and who asks. The buttons say Keep both, Only the new ones, You decide and Say something else. Below each stands what follows from it, and below all of them that the job waits if you do nothing. Below them, From now on can leave such questions to Spool.">
</picture>

What is too late within an hour comes first, then what stops the whole factory, such as a
full disk or a pull request of the loop whose checks fail, and then what most jobs wait
for. A thing that is settled in another way goes from the list by itself.

| Where | How |
| --- | --- |
| The app | It is the first thing on **Home**, one question at a time. `Y` gives the first answer, `N` goes to the next question. It also stands above the [leader](lead.md) |
| The menu bar | The first few, below **Needs you**. A click opens that one in the app |
| Your [phone](phone.md) | It is the first page while something waits |
| A [chat app](chat.md#when-something-waits-for-you) | `inbox` says how much waits and of what kind, never what is asked |
| A terminal | `spool inbox`, and `spool inbox answer ID` with the number of an answer, its name or your own words. If it asks for a number, write the number itself |

Each thing has one answer. Whoever gives another one at the same moment, such as on a
phone, reads that it is settled already. The same button pressed twice is one answer.
Once its job has ended, a question can have other answers. A button from before that is
not there any more does nothing, and says so.

Where an answer can be taken back, **Undo** stands beside the line that says what was
done, and `spool inbox answer ID undo` does the same. One Undo takes back all that one
press answered, or nothing of it. An answer to an agent, a sign-in, a message that was
sent and money have none.

Several of one kind can get the same answer at once. For jobs, changes and pull requests
the app and the phone ask once about all of them, and **One by one** opens them. For
other kinds they offer it below the first. In a terminal, put commas between the IDs.

## What can wait there

| It is about | Your answers |
| --- | --- |
| A question of an agent | One of its choices, **You decide**, or your own words |
| Work that somebody [asked for](requests.md) on GitHub, or in Linear, Jira or Slack | Give it to an agent, no, or read it there |
| A time in which more happened in your project on GitHub [than it lists](requests.md#github) | Look there yourself, then say so |
| Such work that no agent did, because its [check passed already](requests.md#the-check-has-to-be-able-to-fail) | Try it again with a changed check, or leave it |
| A step of the [leader](lead.md#it-acts) that can cost money, or that nobody can take back | Do it, or no |
| A job whose check broke or cannot start | Try it again, or cancel it. The question says what broke |
| A job that needs a file as it was | Try it again, cancel it, or see which file it is |
| A job whose [sandbox](sandbox.md#what-spool-tries-first) does not start | Repair it, then try the job again, or cancel it |
| A [plan](advance.md#let-the-queue-do-it) that waits because a file of it or the pool changed | See what changed and put that back, or drop the plan |
| Another job that was approved for the pool as it was before you changed it | Cancel it, or leave it |
| A job that failed | Try it again, drop it, see what happened, or say what should change. With your words an agent starts again |
| A change that you [sent back](queue.md#send-a-patch-back) | It is good, or say what should still change |
| A call that broke off | It stopped, so give the job up. Only somebody at the computer can know that. Without an answer the job goes on once the time of the call is up |
| A [factory that you moved](start.md#3-connect-your-agents) to another folder | Write its new place into its pool file |
| Jobs that wait while nobody works | Start the agents, or allow new jobs again |
| A job that was too large for every allowed route for a day, and that Spool cannot split | See how large it is, cancel it, or leave it. Split it yourself, or [give a worker more room](providers.md#give-a-worker-more-room) |
| Jobs for agents that are off, not allowed or missing | Turn one on, choose who may work, or connect an account |
| Jobs that only an agent may do whose calls can cost money | [Let it work](providers.md#use-any-other-agent), or start with `--allow api` |
| A sign-in that ended, or a key that was refused | **Sign in** [opens a terminal](providers.md#see-who-is-signed-in). **Enter the new key** replaces a local key in Spool's vault; the next call shows whether it works. For a key supplied outside the vault, replace it there and choose **I replaced it** |
| Accounts of which nobody can read what is left, while jobs wait for them | See what each of them says |
| A tool update that Spool no longer understands | See updates, update Spool or use a version of the tool it understands. The entry shows how many jobs wait and goes away when the affected agents can use the tool again. If an earlier version already works for them, no entry appears |
| A monthly [credit](usage.md#credits-that-expire) that is over | The next one is there, or not yet. Or enter what its page says |
| A sign-in that ends within a week | Sign in again before it does, or later |
| A [free reset](usage.md#use-a-free-claude-reset) of a plan that ends within two days, or while the plan is used up | Use it on its page, or let it go. Whoever lets Spool use resets is not asked |
| A credit that ends within a week, and that no agent can use because its key is missing | Connect it, or let it end |
| A credit that ends within a week, on an account that you set up without an agent | Add an agent, or let it end |
| A tenth or more of the week's credit of Claude Duet that would be left over, in the last two days of the week | [Give it work](persistent-agents.md), or let it end |
| A [schedule](queue.md#add-missions-at-set-times) that is kept going and adds no job, since its mission changed or the queue refuses it | See why, and approve the mission again or repair it |
| A full disk | See [what takes the space](storage.md) |
| [Other apps](hands.md) that this Mac does not let agents use | Allow it in System Settings, or do without it |
| A message or a change from a [teammate](team.md) | Answer it, or read the change |
| A [persistent agent](persistent-agents.md#when-it-needs-you) that waits for you on GitHub, that gave no answer and lost its issue, that Spool cannot write to in Messages, in its app or on its page, or whose answers macOS keeps closed | Answer it on GitHub, give it work again, or send what did not go out |
| A message of yours to a [channel](bus.md) | Read and send it, or do not send it |
| The [improvement loop](improve.md) | Answer a [session in the cloud](hosted.md), or stop one that only you can stop, leave a pull request closed, repair tests that no agent could repair, look at why a release or a check fails, or at what [keeps changes waiting](improve.md#shorten-what-takes-the-longest) |
| A [change from a stranger](strangers.md) that cannot land by itself | Open it on GitHub, or leave it |
| What somebody says to [your request in another project](contribute.md#when-they-answer) and only you can answer | Open it on GitHub, or leave it |
| A project that said no to such a request, or closed two in a row | Go on there, or leave it alone for good |
| [Updates](integrations.md) that you approved, and that something has changed since | Approve them again |
| A [new version of Spool](releases.md#keep-spool-up-to-date) about which macOS asks you something | Install it while you are at the computer |
| An app of an agent that [waits for a restart](integrations.md#keep-tools-up-to-date) for a day | Restart it |
| An app of an agent that has been behind for a day with nothing fetched | Look at Updates, or leave it |
| A script of Spool that you changed | Keep yours |
| A pool file that changed | Allow the new version |

What needs nobody is not in there. A change that passed its checks waits in **Changes**,
and a plan that is used up starts over by itself. Only what is lost for good is there, once.

## What Spool does by itself

With [all-in](all-in.md) Spool does all of this from the first shift on, and nobody is
asked. Only `page` waits for your yes, because it uses your browser. Without all-in, each
kind asks you until you select **From now on** below its answers.

```sh
spool inbox always held
```

**Spool does 8 things by itself** below the list shows them, each with its switch. Turn
one off there to be asked about it, with all-in too. In a terminal `spool inbox always`
lists them and those that you turned off, and `--off` turns one off.

| Kind | What Spool does |
| --- | --- |
| `held` | It tries a job that broke off again |
| `question` | With all-in, the leader answers. After three tries that fail, it tells agents to decide their questions themselves. Without all-in, it tells them that at once |
| `still` | With all-in, the leader [acts when something stands still](lead.md#it-speaks-first) |
| `failed` | It lets failed jobs go |
| `review` | It lets a change go that came back as you asked |
| `closed` | It lets a closed pull request go |
| `script` | It keeps the scripts that you changed |
| `page` | On a Mac, it reads what Claude Duet has left on Claude's usage page, once an hour |

For `page` it opens a window of Chrome behind the one you work in, and waits while Chrome is
in front or closed.

The [improvement loop](improve.md) takes care of its own jobs, so they are never in the
list. With all-in, a call that broke off is not there either: its job goes on by itself.

This happens while the queue runs. Once it has stopped, the list asks you to start the
agents, also when nothing waits but a job that broke off or a question. The second try comes
after ten minutes, the third after an hour. What still does not work comes to you. Nothing
else has such a switch: sign-ins, keys, spending, messages to others and what may run are
always yours.

## When the leader answers

While a shift runs [all-in](all-in.md), one turn of the [leader](lead.md#when-agents-ask)
takes every open question of an agent, reads the goal and the files of each job, and
answers. The answer goes to the job as the note that it gets today. Nobody is asked
about a question of the work, and the inbox stays empty.

Only what is yours reaches this list: money, accounts, keys, people outside, the
direction of the project, and what nobody can take back. It is one decision in the
leader's own words, with what it would do and up to three choices. The raw text of
the agent is not shown.

When nothing waits, Home says so in one line. Below it stands what came out since
you left, and then what the leader decided, with **Undo**. Undo asks you the
question and tells the job that the answer no longer holds. You can then give the
same answer or another one. An agent's process
still answers nothing: `SPOOL_WORKER` cannot answer or undo.

## Be told while you look elsewhere

Your Mac and your phone can show a notification when something waits, and a linked chat gets
a message. Before you turn that on, nobody is told anything.

- **On a Mac**, open **Factory settings** and select **Tell me when something waits**. Only
  then does macOS ask whether Spool may do that.
- **On a phone**, open **Inbox** on [its page](phone.md) while something is in it, then
  **Tell me when something waits**. It works while the page is closed. An iPhone or iPad
  needs iOS 16.4 and the page on the Home Screen, where you pair it once more.
- **In a chat app**, [link the chat](chat.md). `mute` there turns it off.

It is one notification for everything that waits, such as "3 things need you" with "2
sign-ins and a question. Jobs wait for that." It never says what is asked, and it names no
job and no file, since anybody can read a locked screen. A click opens the list. When all
that waits can go on with the same press, such as **Try again** or **You decide**, that is
a button in the notification itself. An iPhone shows no such button.

- Something new waits a minute for more to come, and then nothing follows for ten minutes.
- You hear of each thing once. On a Mac the notification goes once nothing of it waits any
  more or you open another factory, on a phone when you open the page.
- **Only what a job waits for** leaves out the rest.
- In **Quiet hours** you hear nothing. What still waits afterwards is told then.

```sh
spool inbox tell --about stops --quiet 22:00-07:00
```

`spool inbox tell` shows what you chose. It holds for every place, and the hours are those
of this computer's clock. On a Mac the app has to be open, with or without its window. It
tells you about the factory that it shows, and not about others on this computer. A version
of the app without a lasting signature does not offer this, because macOS would take it for
another app after each update and ask you again.

A phone is woken by the maker of its browser: Apple, Google, Mozilla or Microsoft. What
your computer sends there is empty and signed. They see from where and when it came, and so
that something waits, but not what. The phone then asks your computer what to show. If it
cannot reach it, it says "Something needs you". The computer needs `openssl` for the
signature. macOS and most Linux systems have it, and on Windows it comes with Git.

## Let an agent ask

An agent asks only for what it truly cannot decide or do. It says what it would do, and
it goes on with something else meanwhile. Spool tells its agents so, and nobody else
waits for the answer.

| Who asks | How |
| --- | --- |
| An agent with a job, or the leader | It ends its answer with the lines below |
| A teammate, also through [MCP](team.md) | It sends the same lines to `operator` |
| Any other program or agent | `spool ask` |

```text
Ask the operator: Which name should the option get? I would take quiet.
- quiet
- silent
```

An agent that gave no change along with its question gets the job again once you
answered. With a change, its job goes on, and your answer comes with the next attempt. Once
that job is done, an answer starts it again, unless you choose what the agent said it would
take. Then it is done already.
Behind the first words there has to be a question. "None" or "No questions" asks nothing.

```sh
spool ask "Which name should the option get? I would take quiet." --choice quiet --choice silent --from builder
```

It does not wait. The same command again prints the answer once there is one. One asker
can have three open questions, each with up to four choices. Of what a teammate wrote you
see the three oldest that are open, and how many more wait after them.

## Who can answer

Only a person. Spool sets the variable `SPOOL_WORKER` for each agent it starts, and
`spool inbox answer` refuses whoever has it. It is no wall, though: an agent whose tools
can run any command as you can also remove it. What your agents can do is up to
[their own sandbox](sandbox.md) and the pool.

A phone never gets the command behind an answer or the name of a file. Where an agent or
somebody else wrote one, it says "a file", and what a program said of an error stays on the
computer. What only somebody at the computer can do is not a button there.

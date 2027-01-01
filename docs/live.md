# Watch your agents work

**Live** in the [app](../desktop/README.md) shows who is working now and on what, what
each agent did in the last hour, and how it ended.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/live-dark.webp">
  <img src="images/live.webp" alt="The Live page of the app with a made-up factory. Six agents are at work. Each has a row in a chart of the last hour, with a bar for each call, and at its right end the job it is on now, with a timer.">
</picture>

**Home** shows the same as a loop:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="images/loop-dark.svg">
  <img src="images/loop.svg" width="420" alt="The endless loop of Spool with a bead for each model at work, with its mark and how many jobs it has. Below it stand the agents that wait. The ring around each is as long as what is left of its limit.">
</picture>

A thread runs through it while somebody works. Beside it stand those who wait, each in a
ring as long as what is left of its limit.

- **The timeline** has a row for each agent and reaches back up to a day. A solid bar
  passed its check, a hatched one failed it, a pale one ended without a change. A line
  between two bars means that another agent took over.
- An agent can do one job with one model and the next with another. So each bar and each
  result names the model of that very call, with how hard it thought, and the row has what
  those names share. A call from before Spool wrote that down has only the family, such as
  "Gemini 4 Neon".
- A call that is still open has its job and a timer beside its bar. The button next to
  them opens the job, where you can send it a [note](queue.md#steer-a-job-with-a-note).
  Home lists the six longest of these calls.
- Beside it stands what the call has cost so far, where its tool tells that while it
  works, as Claude Code does. The line above the timeline adds up all of its calls. It
  says "at least" when one of them has [no price](analytics.md#see-what-it-costs).
- A line above the timeline names the [Mac apps](hands.md) that agents use, with a button
  that stops it for all of them, in every project.
- **What happened** lists the results, newest first.
- The cup counts the computers that Spool [keeps
  awake](queue.md#keep-computers-awake).

Select a bar, an open call or a result to follow that call.

## Follow a call step by step

You see what the agent did, in order: thinking, reading, searching, editing, running a
command, running tests, waiting for the provider and replying. Each step has its exact
time and the file or program. What it did in a [Mac app](hands.md) stands between them,
with the name of the app. The bar on top shows how the time splits. All of it grows while
the agent works. A job has it under **Trace**, with the tokens and the
[cost](analytics.md#see-what-it-costs) of each call.

Claude Code, Codex, Grok, Antigravity and [agents that speak the Agent Client
Protocol](providers.md#use-any-other-agent) tell their steps, on Windows only Antigravity.
Devin, model servers and programs that print only text say nothing until they answer, so
you see one step, waiting. A worker of your own can [tell its steps
too](protocol.md#tell-what-a-call-is-doing). A [session in the
cloud](hosted.md#sessions-in-the-cloud) shows its steps on the page of its maker.

Spool keeps the kind of a step, its times and the name of a file or program, and how many
tokens of which model the call used. After some programs, such as `git` and `cargo`, it
also keeps up to two plain words, as in `cargo test`. It never keeps other arguments, what
was said or what is in a file. Only of a question to the [leader](lead.md#see-it-work) it
keeps what the model says and thinks.

What it adds up to is under [Where the time goes](analytics.md#see-where-the-time-goes).

## On your desktop

The companion is a small spool that stays above your other windows. Turn it on in the
app under Settings, This app, or in Spool's menu in the menu bar. It is off until then.

- Each job at work is a thread in the color of its agent's maker. A bead runs along it.
- A change that passed its checks ends in a knot, one that failed in a frayed end. Both
  stay for ten minutes.
- `(!)` says that something waits for you.
- When no agent works, nothing moves. If your computer reduces motion, nothing ever does.

The count includes jobs running in the cloud. The percentage is the lowest share
left in any one limit. A short limit can reset while a longer one is still empty.
The summary uses readings Spool already has and shows no job or account names.
To see each limit, open **Resources** in the app and choose [Usage](usage.md).
This also works in v0.1.61.

Expanding the summary requires v0.1.62 or later. Click the **Resource pool**
arrow beside the status to see how many limits you have and a meter for the
lowest percentage left. If a limit reading expires, the meter disappears and
**Limits unknown** replaces the percentage. If the whole report expires,
**Status unknown** replaces the running count too.

The signs are dark in light mode and bright in dark mode. They have a thin outline
to stay readable on a photo. Spool does not read your wallpaper or screen.

Point at the picture to read the same in words, even while another app is in
front. Drag the picture to move it or pull an edge to resize it. The companion
keeps its position and size after a restart.

Click the picture or choose **Open Spool** in the expanded view. Spool opens
**Home** if something needs you, or **Live** otherwise. To chat, use the
[leader shortcut](lead.md#open-and-arrange-the-chat) in the main app.

How it looks is one function in a file of its own under `desktop/src/looks`. It gets the
jobs and the time, and draws. Settings, This app, chooses the look below the companion
switch. Characters is the first look. Drawn is the spool of the logo. Once the window is
large enough, Characters shows the same picture as `spool activity`.

To add a look, put one file in `desktop/src/looks` that exports `draw` of type `Look`
from `look.ts`. Show jobs at work in their makers' colors, a knot, a frayed end, rest,
and that something waits. Move only what is true, and keep a fixed state as the same
picture. Make it readable on a light and a dark wallpaper from 140 to 480 px. Name it
in the choice in the settings, and send that as a pull request.

## From the command line

```sh
spool activity
```

In a terminal this shows your factory as a picture made of characters, and it goes on
while agents work:

- **At the left** stand your accounts, each with a spool of its own. The thread on it is
  as thick as what is left of its tightest limit.
- **Each job at work is a thread** in the color of its account. It runs to the spool in
  the middle and is wound up, more of it the longer the job takes. A bright spot on it is
  a step its agent just began. While the checks of a job run, its thread is thin and still.
- **At the right** goes the main thread, with now at the spool and an hour ago at the
  edge. A job that passed its checks is a knot in it, one that failed a frayed end.

Nothing in it moves unless an agent works. It is six seconds behind, and `--minutes 240`
lets it reach back four hours. `q` leaves it and lists the same as words, Ctrl-C only
leaves. `--still` prints one picture, also into a file.

It takes the colors your terminal has, and none with `NO_COLOR`. An agent and a terminal
that can only print get the list at once, and so do you with `--all`:

```sh
spool activity --minutes 60 --all
```

The list has every call that is still open and every one that ended in that time. Without
`--all` it has the last 20 that ended. `--minutes 10080` reaches back a week.

| Outcome | What happened |
| --- | --- |
| `working` | The call is still open |
| `replied` | It answered. The check comes after that |
| `rejected` | It answered with something that is no usable change |
| `quota` | The account had nothing left |
| `declined`, `stopped` | The worker turned the task down, or ended without a change |
| `lost` | Spool lost contact, so the end is not known |

A [session in the cloud](hosted.md#sessions-in-the-cloud) is a call too, once its maker says
that it works or its pull request is there. Until then it stands apart: `started` means that
its maker accepted the start, and `unknown` that nobody can tell whether it began.

A program or a pipe gets JSON: each run with its `calls`, and for each of these the
worker, role, start, end, `outcome` and, where Spool knows it, `why` there was no answer.
`older` counts the calls that were left out, and `marks` says whether the check `passed`
or `failed`. There are never goals, code or replies in it, so a dashboard or another agent
may read it. `tokens` and `micro_usd`, millionths of a dollar at the makers' prices, are
there where they are known, and `billing` says who pays. `session` marks a run on a maker's
own computers and has its `provider`, start, end and outcome. `hands` names the last Mac app
that a run used, and `hands_stopped` is true while you allow none. The steps of a job's
calls are in its log:

```sh
spool trace JOB | jq -c 'select(.event == "dispatch") | .calls[]'
```

`at` and `end` of a step are milliseconds from the start of its call. `steps` is null
where a worker tells nothing. A worker call is not a count of individual model or tool
invocations, and a step report is not proof of a successful execution. If a call
ends without a reported tool or step end, its timeline can show an estimated
end; `inferred_ends` lists those step numbers. The trace marks their duration as
an estimate and excludes it from recorded time by kind. Older receipts may
not provide this distinction. Verification is the separate check result.

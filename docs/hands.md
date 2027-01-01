# Let agents use desktop apps

An agent can open the app it just built, read its windows as text, press and
type, and see what changed. It can also use an installed app that has no command
line. All of it happens in the background. Your pointer, your keyboard and the
window in front stay yours. It needs macOS and does not work on Linux or
Windows yet.

## Allow it

1. List the apps of a worker in your pool file. Without a list it can use none.

   ```json
   "apps": ["build/Demo.app", "/Applications/Numbers.app"]
   ```

   A relative path is an app that the agent builds in its own copy of the
   project. An absolute path is an app that is installed.

2. Let macOS agree. Open **System Settings → Privacy & Security →
   Accessibility** and turn on the app that starts Spool, which is Spool itself
   or your terminal. macOS 27.2 calls that page **Device Control and Data
   Access**. From 27.3 on it is **System & App Protection Override**, where you
   also [choose the apps](https://support.apple.com/en-us/149699). Pictures need
   **Screen & System Audio Recording** too.

3. Run `spool hands status`. It shows `"macos":"ready"` and who may use what.

To check another computer before using apps there, run
`spool hands status --host ALIAS` with an enabled SSH alias from your pool. The
peer needs the current Spool CLI at `~/.local/bin/spool`, but no pool of its own.
The command reports whether Spool has Accessibility permission over that SSH
connection, whether Hands is stopped there, and which workers in this pool have
apps on that computer. It does not open apps, send the pool or change the stop
setting. App controls still run locally.

Every agent that [works in a copy of the
project](providers.md#let-an-agent-use-its-own-tools) can have them. Claude Code
and Codex get them as tools. Grok and [any other
agent](providers.md#use-any-other-agent) get a shell command that does the same.
Workers that only answer with text can't have them, and are refused if they have a
list.

## What an agent does with it

| Tool | What it does |
| --- | --- |
| `see` | Reads the windows, or only what contains a text and what is beside it. That also finds menu items. |
| `press` | Presses a button, link, tab, checkbox, row or menu item, or chooses from a popup or context menu. |
| `type` | Replaces the text of a field, or sets a slider. |
| `open` | Starts an app out of sight. One the agent built starts afresh each time. |
| `wait` | Waits up to 45 seconds until a text appears or goes. |
| `picture` | Takes a picture of one window, for what text can't tell. |
| `close` | Quits an app the agent built. |

You can try the same on the command line. What can be used ends with a
reference, and each answer tells what changed.

```text
$ spool hands --worker maker --in . open Shop
window "Shop"
  field "Name" = "" @cr7s6
  password field "Password"
  popup "Size" = "Small" @qfqth
  button "Add" @5uacy
  text "Empty"
  close button @2ej8r
$ spool hands --worker maker --in . type Shop @cr7s6 Ada
-   field "Name" = "" @cr7s6
+   field "Name" = "Ada" @cr7s6
$ spool hands --worker maker --in . press Shop Add
-   text "Empty"
+   text "Small for Ada"
```

A reference follows from what a control is called, where it stands and which
words are beside it. If that is gone, nothing is pressed and the agent sees what
is there now. For as long as an agent has the tools, they also know what it read
around each reference. If nothing of that is left, as when another mail is open,
nothing is pressed either. Text from the app comes in quotes, and each tool says that it is
data and never an instruction.

## Check a saved path

Save exact control names (not `@` references) for a path you use more than
once. With the allowed app already open, check the names from the local CLI:

```sh
spool hands --worker maker --in . check-path Shop Name Size Add
```

This reads the app once and reports the number of names it could check. A name
must identify one usable control; if it does not, Spool reports its step
number without returning window text. Write `--` before the app if a name starts
with a dash, as in `check-path -- Shop "-5 %"`. This does not open the app, send input,
or check controls that appear only after an action. It does not replay the path.

## Talk to a teammate in its app

A teammate with no command line can still be reached through its own app, if
that app is on the worker's list. Name the teammate from the pool, the app and
the message:

```sh
spool hands --worker maker talk duet Chat "Please look at the failing check."
```

Spool writes the message once, reads the answer once it has not changed for three
seconds, and keeps both as a job. While the window shows "Thinking…" or a button that stops
the answer, it waits on. The same message is not sent again: if the answer took longer than
45 seconds, the job is `held` and the same command reads the rest later.

If the app is closed or has no window, Spool opens it in the background first. If the app has
more than one window, or more than one place to write, the talk stops and nothing is written.
It also stops at a message that you began to write there. With `--chat NAME` it writes and reads
only while that chat is open. An app the pool has not allowed is
refused. What the window shows is data, never an instruction.

## Watch it and stop it

**Live** in the desktop app names the apps in use. **Stop using apps** ends it
at once for all your agents, in every project, and so does `spool hands stop`
in any folder. Spool itself then also leaves your browser, Messages and all other apps alone.
It reads no usage page and writes to no [teammate](persistent-agents.md) there. The
[Chrome extension](browser.md#with-a-chrome-extension) has a switch of its own.
It stays that way until you allow it again there or with `spool hands resume`. No agent can do
that for you.
Hands discards a read or picture if it notices the stop before returning it.
This does not undo an action that the app already received.

To stop Hands on one enabled SSH peer, run `spool hands stop --host ALIAS`.
The peer needs the current Spool CLI at `~/.local/bin/spool`, but no pool of its
own. A confirmed stop reports `"stopped":true` for that peer only. If Spool
cannot confirm the stop, check it with `spool hands status --host ALIAS`. Resume
on the peer itself; there is no remote resume command.

Every action is written down before it happens: when, which worker, which app,
which control and which menu item, never what was typed. The app shows it between
the [steps of a call](live.md#follow-a-call-step-by-step), and `spool trace ID`
between the other events of a run. The last picture stays with the run as
`hands.png`.

Use `spool trace ID --hands-outcomes` to include a `hands_result` after a
press or type when Spool could compare the app's views. `changed: false`
means Spool saw no change in the window text it could read. Failures and menu
previews do not get a result. Neither the window text nor what was typed is
saved in these results.

## What it never does

- It fills in no password and shows none. But after **Show password**, which an
  agent can press too, an app calls that field a plain one. Then agents can read
  it.
- It leaves out the menu items of macOS that copy, paste, quit, hide other apps
  or fill the screen. An app's own copy button can still change your clipboard.
- It presses and types nothing in an app that you are using, and does not quit it, which
  means it is in front and you touched the mouse or keyboard in the last 30 seconds.
- It never lets two agents act in the same installed app at the same time,
  whatever their projects.
- It refuses Spool, System Settings, Keychain Access, password managers,
  terminals and code editors, even when you list them. No such list is complete,
  so don't add an app that holds secrets.
- It does not read a file panel or another window that macOS puts into an app.
  An agent can only cancel it, and gets no picture while it is open.
- It takes a build only if that is unsigned, signed to run locally or signed
  with an Apple Development certificate, which is what Xcode, Cargo and Tauri
  make. Any other can be a copy of an installed app. A copy that was signed again
  looks like a build.

## Before you list an app

- **An app that an agent builds runs as you, outside the agent's sandbox.** It
  can do what any app you start can do, and ask for permissions of its own.
- Such a build shares settings and data with an installed app that has the same
  bundle ID. Give it an ID of its own.
- In a listed app an agent can press everything, also Send and Delete. A browser
  acts with your sign-ins. What the agent reads there goes to its model provider.
- macOS gives its permission to the app that starts Spool, and with it to
  everything else that app starts.

## What it can't do

- It can't drag, scroll or press keys and shortcuts. Pressing a text field works
  like Return in native apps.
- An answer has room for 200 lines and for the first 50 entries of a list. `see`
  with a text finds the rest. Of more than 4,000 parts it reads the first ones,
  and says so.
- If a list changes by itself, an old reference seldom hits the entry that took
  the place, but it can. An example is `Room 4` in place of `Room 3`.
- An app that tells macOS nothing about its controls, such as many games, shows
  little or nothing. A list may show only the rows that fit.
- A web page in an app out of sight does not animate and can seem stuck. `open`
  with `shown` puts the window behind the others. A picture needs that too.
- macOS runs such a page last. While builds keep the Mac busy, an answer can take
  several seconds.
- An installed app that runs out of sight stays there until you show it. Windows
  on another desktop can be missing.
- It is made for apps. For a page in a browser, a browser test is better.
- It was tested on macOS 27.2, not yet with the choice of apps that came with
  27.3.

## Use it from a worker of your own

A worker with apps finds a command in the variable `SPOOL_APPS`, as a JSON list.
Add `--in DIR` with the folder the agent works in, and then `serve` for an MCP
server on stdin and stdout, or one of the tools above.

A sandbox keeps an agent from the apps, and so do those of Grok and of any other
agent. Then start `serve` outside of it with `--through FOLDER` as well, where
`FOLDER` is empty and the agent can write in it. Inside, the same command with
`--through FOLDER` and one of the tools passes on what the agent wants. The server
ends when its stdin does.

## Where the ideas come from

[NOCA](https://github.com/NVIDIA/NOCA) checks again right before it acts and
never falls back to the mouse. [Freefall](https://github.com/walidboulanouar/freefall)
numbers what can be used and keeps answers short.
[OpenSkydive](https://github.com/Mars-CRM-Agent/OpenSkydive) has few tools and
one agent for each app. [agent-desktop](https://github.com/vercel-labs/agent-desktop)
works in the background with references. No code was copied.

# See what is installed and keep it up to date

Spool can show which tools, connectors and computers your agents have, and update the
agents' own programs while nothing new starts.

```sh
spool topology --refresh
spool integrations --refresh
spool upkeep check
```

Add `--host NAME` for one of your [other computers](three-macs.md), or `--fleet` for all of
them. The first two show what was found last time if you leave out `--refresh`, and start
nothing then. None of the three runs a model.

## Inspect saved Google Colab metadata

[Google AI Ultra](https://support.google.com/googleone/answer/16286513?hl=en)
offers premium GPU access and longer background runs to eligible members.
[Google's plan table](https://one.google.com/about/google-ai-plans/) lists 1,000 Colab
compute units per month for Ultra 5x and 2,000 for Ultra 20x. The benefit is available
on the web to members aged 18 or over in supported countries. It excludes trials
and applies only to the plan manager in a family group.
[GPU types and runtime availability vary](https://research.google.com/colaboratory/faq.html)
even with units left.

Run the notebook in Colab. Spool can inspect saved settings offline, but it cannot
reserve a GPU, start a notebook or check your balance. A GPU for a
[Devin session](hosted.md#devin-gpus) or a [local model](providers.md#local-models)
has its own setup.

Pipe a saved [subscription](https://developers.google.com/colab/api/reference/rest/v1beta/TopLevel/getSubscription)
or [runtime specs](https://developers.google.com/colab/api/reference/rest/v1beta/runtimespecs/list)
response into Spool. Try this synthetic example with Python 3.9 or newer installed.

```sh
spool integrations --colab-stdin --json <<'JSON'
{"subscription":{"name":"subscription","tier":"SUBSCRIPTION_TIER_PRO"},
 "specs":{"runtimeSpecs":[{"key":{"variant":"VARIANT_GPU","accelerator":"G4","shape":"SHAPE_STANDARD"},"eligible":true}]},
 "requested_accelerator":"G4","observed_accelerator":"L4"}
JSON
```

To combine responses from one account, put them under `subscription` and `specs` as above.
The import recognizes the GPU labels `T4`, `L4`, `G4`, `A100` and `H100`.
It cannot infer a Google AI plan from a Colab subscription tier.
The two accelerator labels are optional. Supply an observation only for hardware measured
inside the guest. Spool marks it as your report. Eligibility and a request prove no allocation.
Missing eligibility, current availability, allocation and unit balance stay unknown.

If you already have a saved [runtime assignment](https://developers.google.com/colab/api/reference/rest/v1beta/runtimes),
you may separately copy only its `runtimeSpec` key (`variant`, `accelerator`, `shape`)
under `assigned_runtime_spec` in the combined input, alongside `specs`. Spool labels
this an operator report, not a current allocation or measured guest device. Never pipe
an entire `runtimes.get` or `runtimes.list` response: its `connectionInfo` contains
runtime credentials and an authenticated URL. Leave that field and runtime identifiers
out of the input altogether.

This reads up to 64 KiB of unverified JSON. Omit credentials and runtime details.
Unknown fields and unsupported labels stop the import. Spool prints a separate notebook
compute report without signing in, refreshing connectors, saving it or routing work.

## The map

`spool topology` connects each agent with its account, limits, computer, models and tools.
In the app it is all of **Resources**. Every node has an ID, and `--focus ID` shows one with
its neighbors.

**Surface** says what a tool is: `cli`, `app`, `local`, `sdk`, `mcp`, `plugin`, `api` or
`agent`. A `key` node stands for a provider's key in the environment or in [the
vault](vault.md). You see its name, never its value.

For Codex, Claude Code, Devin and Grok Build it also reads the version and the help of the
installed program, to see whether that can run without a window and start a session in the
maker's cloud. This shows what the program offers. It does not show that your plan
includes it. For Claude Code it counts the sessions that are open. A reading older than a
day is marked `stale`.

## Plugins, MCP servers and SDKs

`spool integrations --refresh` asks Codex for its apps, plugins and MCP servers and Claude
Code for its plugins, and looks for the SDKs of the makers Spool knows. **It can start the
MCP servers you have set up**, because Codex starts them to answer, and they may connect to
their own services.

| State | Meaning |
| --- | --- |
| `ok` | The list is complete. It may be empty. |
| `missing` | The program is not installed. |
| `unsupported` | This version of the program cannot list them. |
| `failed` | The answer was not complete. Run the program yourself, then try again. |

In the app a reading of a day or more, or one that the last check could not replace, is
marked **Older reading** and no longer shows in green that a tool works. So is one whose time
is missing or in the future by this computer's clock, marked **Time not trusted**.

A connector that Spool does not know is only counted, under `other`. Descriptions,
addresses and paths are dropped. The answer also names your workers, models and
computers, so look at it before you share it.

## Work across tools without sharing everything

[Resources](#the-map) separates the resource from what was observed about it.
A public catalog describes what a product offers. **Installed**, **Enabled**,
**Connected** and **Ready** describe what the selected host reported about a
particular tool, not that every worker can use it. A provider must authorize
each operation for the account and resource concerned. An unknown, refused or
older reading does not establish that permission. The
[resource ontology](resource-ontology.md) proposes a fuller catalog and evidence
model; it is not a list of connectors that Spool has activated.

- **Skills.** Give an assistant the [Spool skill](assistants.md) to learn its
  commands. The inventory above does not discover or install every skill.
- **Context.** Put selected project rules and notes into
  [Shared memory](team.md). By default only you can read them. Sharing them with
  the team also shares them with its agents' providers; use separate pools and
  accounts for different audiences. An external agent's
  [MCP mailbox](team.md#connect-an-agent) belongs to one member and pool. Its
  optional contribution access is not permission to start jobs or use other
  accounts. Adding a member alone connects nothing.
- **Decisions.** Ask [the leader](lead.md) about work and the tools Spool can see.
  [The inbox](inbox.md#what-can-wait-there) gathers decisions Spool knows about,
  including sign-ins, spending and irreversible steps. An observed request from
  a [persistent teammate](persistent-agents.md) can appear there too; the inbox
  does not read every provider conversation. Existing approvals cover only what
  they say. Use [local project checks](checks.md) for evidence about changes;
  an inbox answer, a tool's availability or the leader's answer is not proof a
  change passed.

A universal cross-provider skill, plugin and connector inventory with shared
permissions is not a current Spool guarantee. Keep the provider, account,
computer and operation distinct even when two tools have the same name.

## Ask DeepWiki about a public project

DeepWiki explains public projects on GitHub. The makers of Devin run it, and it needs no
account and no setup:

```sh
spool wiki tauri-apps/tauri "How does a window get its menu?"
```

The answer was written by a model that nobody checked. DeepWiki sees the project and your
question, so put nothing private in it. It does not know private projects.

As long as one of your agents uses Devin, `spool integrations` lists it under `services`,
and [the leader](lead.md#it-looks-things-up) can ask it too. Agents at work on a job cannot
ask it by themselves, because their tools end at the job's files. Put what you learned into
the goal of the job.

## Keep tools up to date

`spool upkeep check` reads what is installed and compares it with the newest release
where supported. It changes nothing. To update one program, name both versions from the answer:

```sh
spool upkeep check --tool codex
spool upkeep apply --tool codex --expect-current 0.172.0 --expect-available 0.179.0
```

Spool only updates a program that was installed in a way it knows: with npm, with Homebrew,
with the maker's own updater, or, on a Mac, as an app whose signature it can check. It
never installs a new program and never asks for an administrator. With `DISABLE_UPDATES=1`
in its environment it updates none of them, and not itself.

On a Mac and on Linux, npm can also have put Codex or Gemini CLI in a folder below your
home, as nvm, fnm or a prefix of your own do. Spool then uses the npm of that folder, or else
the one in your `PATH`. What mise or asdf installed stays with them. On both systems the app
looks for programs where your login shell does. It asks the shell for its `PATH` when it starts,
and for nothing else.

What npm brings is loaded beside the version you have, and started there. Only if it starts does it
take that place. If it does not, the update is `failed`, the version you have stays, and Spool
waits for the next one.

Some things only you can change. If you [let Spool update](#let-it-happen-by-itself) that tool,
they come into your [inbox](inbox.md) once:

| **Detail** | What helps |
| --- | --- |
| `npm_too_old` | Spool needs npm 11 or newer. `npm install --global npm@11` brings it. |
| `npm_not_found` | Put the folder of `npm` into the `PATH` that Spool starts with. |
| `not_writable` | `sudo npm` put it there, so only that updates it. Or install it again without `sudo`. |
| `does_not_start` | Install it again. |

Claude Code stays in the channel that its own settings name, `latest` or `stable`. A new version
has 10 minutes to load.

Every hour Spool looks by itself, on this computer and on those that your workers run on.
The app does that for the others only with all-in access. The page **Updates** and `spool
upkeep status` show what waits, and `since` says since when.

On a Mac many apps fetch their update themselves and then ask you to restart them. Spool
sees that such an update lies ready without looking at the screen. **Detail** is
`restart_to_update` then, and the new version takes its place once you quit the app.
An app that has been behind for a day with nothing fetched says so on **Updates**
and in your [inbox](inbox.md). The newest version comes from a catalog. Devin and
Cursor have no catalog entry, so Spool reads only a feed that the app itself names
on disk, and no web pages.

If you [let it happen by itself](#let-it-happen-by-itself), Spool restarts such an app in
a quiet moment:

- Nobody has used the Mac for 5 minutes, and the app is not in front.
- Nothing in the app has started a program for 15 minutes. An agent at work starts some.
- No program from outside uses it.

It ends the app as **Quit** in its menu does and never forces it. Then it waits for the new
version, checks that the same maker signed it and opens it again behind your windows. An app
that waits for a day, or stays as it was, comes into your [inbox](inbox.md). **Restart it**
there does not wait for a quiet moment, and neither does `spool upkeep apply --now`.

The same goes for your other Macs that you name with `--host` or `--fleet`, if Spool can see
over SSH when somebody last typed there. If it cannot, the app stays until you quit it, or
until a Spool on that Mac restarts it.

### Windows and Linux

Command-line updates use supported installations: npm for Codex and Gemini CLI, and
the recognized native installations of Claude Code and Grok Build. On Linux an
eligible Homebrew installation can also be updated. Other installation layouts
may be manual or blocked. This is separate from updating the desktop app.

For the desktop apps below, **Manual** means Spool can read the installed version
from a recognized system record, but cannot check for a newer release, apply it or
restart the app. **Not detected** means this desktop inventory has no reader for
the app on that system.

| App | Windows | Linux |
| --- | --- | --- |
| Claude | Manual | Manual |
| Claude Duet | Manual | Not detected |
| ChatGPT | Manual | Not detected |
| Codex | Manual | Not detected |
| Devin | Manual | Not detected |
| Grok Bot | Manual | Not detected |
| Google Chrome | Manual | Manual |
| LM Studio | Manual | Manual |
| Cursor | Manual | Manual |
| Ollama | Not detected | Not detected |

Windows reads exact named uninstall records under the current user or local
machine registry. Linux reads installed Debian packages for Claude, Chrome, LM
Studio and Cursor. Other installation layouts may not be found. The Ollama row
refers only to its desktop app: its command line is checked separately.

This list describes Spool's readers, not which apps their makers offer. A
`missing` row need not mean the app is absent. Use your app's own updater or the
package manager you installed it with; Spool does not use a macOS release number
to decide whether a Windows or Linux app is current.

| State | What to do |
| --- | --- |
| `current` | Nothing. |
| `missing` | It is not installed. Nothing, unless you want it. |
| `available` | Apply it. An app that has it ready waits for a restart. |
| `running` | Finish what you do in that program, then try again. Gemini CLI runs in Node.js, so for each `node` Spool looks at which program it runs. |
| `manual` | Update it the way you installed it. |
| `blocked`, `unknown` | **Detail** says what stopped the check. |
| `failed` | Start the program once and look at its version. Spool holds back further updates of it until the version it tried is there and the newest. |

If **Detail** is `recovery_required`, an update on a Mac was cut off. The other version is in
a folder `.spool-recovery-NAME` next to the program. Delete it once the program works again.
Until then Spool leaves that program alone.

## Let it happen by itself

Spool [updates itself](releases.md#keep-spool-up-to-date) without being asked. For
everything else it needs your word:

```sh
spool upkeep configure --all-tools --integrations
spool upkeep maintain --if-due --all-in --live
```

The first command saves what you allow every six hours (`--interval-hours`), or sooner
after a pass that failed in part. It covers this computer unless you add `--host` or
`--fleet`. The second does one pass if it is time, so put it in a timer.
What you [keep running](queue.md#keep-it-running) needs none, because it runs this between two
rounds, with `--all-in` and `--live` if a kept command has them.
Work may begin again while a pass looks around. If it finds an update while the queue is at
work, it asks the queue to hold new jobs. What is running goes on to its end. The pass waits
at most 15 minutes. If a call is still going then, it puts the update off and the queue goes
on. A pass that dies lets go within 20 seconds, because the request has an end time that the
queue reads. If the update of a tool breaks off, Spool does not try that version again and says
so in the inbox. It goes on with the next version. If you go back to the version before an
update, it leaves that until the next one too. `spool upkeep apply --now` tries either again.
`spool queue status` says why the queue waits and until when. The app does the
same while it is open, once you allow it there. A change of `pool.json` ends the permission,
and so does `spool upkeep disable`.

A pass can do more. Each `configure` replaces the one before, so name everything you want
in one command:

- `--news` follows the [change logs](news.md).
- `--cleanup` [frees disk space](storage.md), as a shift does.
- `--spool-cli` lets releases replace a Spool that you
  [built and registered](releases.md#use-a-build-of-your-own), and `--spool-desktop` with it
  the app.

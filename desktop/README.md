# Spool desktop

Open a local pool and watch work move from a request to a verified patch.
The app uses React and Tauri 2. The native process runs a sibling Spool
executable built from this checkout. The CLI and desktop can use the
same pool, reservations, team and run history.

For a packaged app, [select your platform](../docs/releases.md#choose-a-download)
and verify the download. Start with **Try offline**. Desktop packages include
their own CLI, so you can install the standalone command separately if needed.
Keep OS protections enabled. If your platform requires a publisher signature,
use the source build below.

## Run from source

Install [Tauri's platform prerequisites](https://v2.tauri.app/start/prerequisites/),
a stable Rust toolchain at least 1.92, Node.js 22.13 or later with npm,
Python 3.9 or later and Git. Use a native terminal in a trusted checkout.
On Windows, use PowerShell and see [what differs there](../docs/providers.md#on-windows).
On Ubuntu or Debian, this is all Tauri needs for Spool:

```sh
sudo apt install build-essential libwebkit2gtk-4.1-dev
```

On Fedora, use the packages from Tauri's list:

```sh
sudo dnf install webkit2gtk4.1-devel openssl-devel curl wget file \
  libappindicator-gtk3-devel librsvg2-devel libxdo-devel
sudo dnf group install c-development
```

Then build and open it:

```sh
cd desktop
npm ci --ignore-scripts --no-audit --no-fund
npm run desktop
```

The first launch builds both Rust programs and can take several minutes.
The dev server binds to loopback port 1420. The packaged app serves its own
assets. After changing the CLI, restart `npm run desktop` to rebuild its
copy of the engine. React edits reload in the running dev window.

## Try one thing

The window offers these until you open a pool.

- **Try offline** runs a bundled challenge and an independent check.
  It needs no provider account.
- **Contribute to Spool** opens the [public challenges](../examples/community/README.md).
  Copy a prompt to your own assistant or run a local example. Use **Check a case**
  to replay a returned JSON file without opening a pool. Review the numbers
  and choose **Save JSON** for a portable record. For open cases, **Save
  contribution patch** uses Git to create a one-line change. [Check it against
  the current checkout](../examples/community/README.md#send-a-one-line-change)
  before sharing. Both actions require a new filename. Nothing is uploaded.
- **Create a factory** prepares a pool with selected tools. Check local
  [sign-ins](../docs/providers.md#see-who-is-signed-in), billing and limits before live use.
- **Open an existing factory** attaches to an existing `pool.json`. Choose a private
  directory controlled by your OS user. Read the worker and verifier
  commands before trusting a pool.

## Find your way

The sidebar has five places.

- **Home** begins with [what waits for you](../docs/inbox.md), one question at a time. Then
  it says who works now and what came out since you left, with a map of the fleet below.
- **Live** follows the work while it runs.
- **Work** holds the queue and the changes that came out of it.
- **Resources** holds every account, its usage, models, computers and connections.
- **Insights** holds the analytics and the improvement loop.

`Cmd+K`, or `Ctrl+K` on Windows and Linux, finds any page, agent or job by
name. Settings also leads to **Updates** and **Contribute**. A dot on its icon
means that a tool has an update. Spool [updates itself](../docs/releases.md#keep-spool-up-to-date).
For that it restarts once nobody uses it, and stands where you left it.

**Resources** opens on every subscription, CLI, API key, local model, SDK and
persistent agent that Spool knows, grouped by provider. A row shows the
computer it is on, its model, what is left and whether it can work now. Turn
an agent off or on in place, or make it the leader's first choice. **Check
now** reads usage and sign-ins again and looks for what is installed on each
computer. That may start MCP servers you have set up. Spool shows the name of
a key and never its value.

Below them are your [keys and accounts](../docs/vault.md), kept by
`spool vault` and `spool account`. Add a key, import a `.env` file, forget a
key, or give an organization an account of its own. A key goes in once, and the
app has no way to read it back. Signing in to an account takes a terminal.

On the map, a thread runs from Spool to a computer, the tool on it and the
model the tool calls. It moves only during a call. Select a card to see its
accounts. In the list, drag a provider by its heading to move it, or hide it.

## Switch factory

The button at the top of the sidebar lists the factories of this computer, the one at
work first. One press opens one. You can give each a name, which stays on this computer
and out of its pool file. `spool factories` shows an agent the same list.

Until you choose one, the app opens the factory at work. If the open one rests while
another one works, a line on every page and in the menu bar says so. Once dismissed, it
comes back only for another factory.

You trust each factory by itself, and exactly the pool file that you saw. Any other one
opens to look at. When the file changes, the app says what is different and has one
button to allow the new version. Until then you can look, pause and stop. Lower limits,
less for each request, an agent that you turn off or another order let nobody do more than
you allowed, so they need no answer. If the file has a mistake, the app says where, and you
can still pause and stop.

On a Mac, a folder such as Desktop or Documents opens to an app only once you agree. While
macOS waits for your answer, the window and the menu bar say which folder it is about. You
can open another factory meanwhile, and this one opens by itself once you choose Allow.
After Don't Allow, a button opens the page of System Settings where you can change that.

## Keep it in the menu bar

Spool has an item in the menu bar of a Mac, the notification area of Windows
and the tray of Linux. A Mac shows the number of running jobs beside it. A
dot on the mark means that something needs you. The menu says it all in words:
what runs, what needs you and what is left of each plan. Choose a line to
open its place in the window. In a pool that you have allowed, you can also pause new work.

The item uses what the window has read. While the window is closed it reads
the same report itself, about every five seconds. With **Keep readings current**
on, Spool goes on checking agents and plans every minute. Without it, a plan can
then be without a current reading.

On a Mac, closing the window leaves Spool in the menu bar. Quit with `Cmd+Q`
or in the menu. If a shift runs, Spool first says what stops. The shift itself
goes on until it is done. A queue that accepts work **Until I stop it** [keeps
running](../docs/queue.md#keep-it-running), also after a restart. Quit in the
Dock and logging out do not ask. A Mac hides items that do not fit, but the
Dock still opens the window. Windows hides new items and some Linux desktops
have no tray, so there closing the window quits Spool and asks the same
question.

A switch in **Settings** turns the item off. Then closing the window quits
Spool everywhere, without a question.

On Linux the item needs `libayatana-appindicator3`. The `.deb` asks for it.
Without it Spool starts without the item.

## Follow organization credits

On a Mac, with a pool you trust and
[a file that names the accounts](../docs/browser.md#on-a-mac-without-an-extension),
open **Resources → Usage → Grants**. Each card shows how much is left of the
credit that ends first, and when it ends. **Check now** reloads the billing page
you left open in Chrome. **Check regularly** does the same while Spool is open,
for OpenAI and Anthropic each on its own. When a reading fails, the card says
what to look at. The [extension](../docs/browser.md) also supports Chrome on Linux.

## Follow a handoff

1. In **Resources**, open an agent. Follow its links to the model, computer,
   allowance and provider tool. Check the evidence and its time.
2. Open **Shared memory** to review the team audience and pending requests.
   This page, **Network** and **Routes** are at the end of **Resources**.
   The recipient picker shows who can answer, who can receive local mail
   and when to set up a model. Select only the handoffs you want to run.
   Inspect their contents, workers and budget before confirming a
   [batch](../docs/team.md#ask-for-an-answer). For a code change, open a request you
   sent and [choose a trusted mission](../docs/team.md#turn-a-request-into-a-change).
   **Members → MCP setup** creates a local mailbox and displays a
   [private client configuration](../docs/team.md#connect-an-agent).
3. Use **Network** to watch events, deliveries and shared computers. A
   delivery confirms the transport accepted a message. In **Deliveries**,
   choose **Open thread** to see saved replies to one Slack message.
   **Check replies** imports one page with the [dedicated Slack grant](../docs/bus.md#read-the-answers).
   Progress survives a restart. Opening a receipt never retries a send.
   Select [Review Slack draft](../docs/bus.md#write-to-a-slack-channel)
   to inspect the message and sending account before confirming one post.
   Use **Review Slack receipt** to verify a held submission by timestamp.
   Select one reply to [share a local copy](../docs/bus.md#pass-one-answer-on-and-answer-it)
   with an MCP teammate and follow the answer.
   Under **Devices**, choose **Link computer** to connect members to
   an existing host or record a hosted session. **Edit links** updates
   the members sharing a session. A link records reported access.
   [Compute](../docs/three-macs.md#see-how-busy-each-one-is) shows live measurements.
4. Ask the **Leader** to explain a pause. Its [snapshot](../docs/lead.md)
   can include shared notes and pending messages for the leader. The
   selected provider can see that material. Check its advice against
   **Usage**, **Compute** and the queue in **Work** before acting on it.
5. In **Shared memory → Code proposals**, [choose a mission](../docs/proposals.md)
   and share the selected files with one teammate. Inspect their response,
   verify it locally and save a patch to a new file.
6. Open **Work → Changes** to review a verified queue patch. A mailbox answer only
   passes a format check. Engineering missions run their own verifier.
   Open **Insights → Improve** to watch the improvement loop, including what landed,
   what was refused, and whether a change was merged and released.

![The Network tab shows route activity, receipts and device evidence beside the leader conversation. All data is synthetic.](../docs/images/network.png)

## Steer a running job

Open a job and write in the box at the bottom. The agent working now
finishes first. Every later call gets your note if it fits, and **Notes** shows
which agents received it and whether they replied. The box stays in place while you
watch **Trace**. See [note limits](../docs/queue.md#steer-a-job-with-a-note).

## Send a patch back

Open a verified job, choose **Patch** and write what should change in the box
below it. To write about one line, press it, or go there with the arrow keys and
press Enter. All of it goes along with **Send back**. A new job makes the whole
change again. The first job and its patch stay as they are. See [what the new job gets](../docs/queue.md#send-a-patch-back).

## Arrange the window

Open **Customize** at the foot of the sidebar. Pick Light, Dim or Dark, an
accent color and roomy or compact spacing. Drag places, tabs, providers and
Home panels into order, or use the arrow buttons. What you hide stays
reachable from Search. You can also write up to six quick prompts for the
leader.

Collapse the sidebar with `Cmd+B`, or `Ctrl+B` on Windows and Linux. Drag
the leader's edge to resize it and double-click to reset. These choices are
saved on this computer. They never change a pool, its access or a job.

The control at the foot of the sidebar shows whether the factory is
**Local only** or **All-in**. Switching saves the same setting as **All-in mode** in
Settings. Going back to Local only also clears early and free resets.

## Test and package

In `desktop/`, run `npm ci` and install the browser the tests use by default.

- On a Mac, run `npx playwright install --with-deps webkit`.
- On Linux and Windows, run `npx playwright install --with-deps chromium`.

From the repository root, `spool check` runs the checks your change needs.
In `desktop/`, run all interface tests or trace just the team tests.

```sh
npm test
npx playwright test tests/team.spec.ts --trace on
```

WebKit is the engine of Safari and of the Mac app. To use Chromium on a Mac,
install it with the command above and run `npm test -- --browser chromium`.

Tests use synthetic accounts and temporary pools. Some use the native bridge
with a real local engine. Others simulate the bridge for rare cases. The page
is read from `dist`, so no server runs and test files can share a computer.

To test a local package, use the bundle for the current platform. This
macOS example uses an ad hoc signature to seal the app and its resources.
It does not grant Developer ID or notarization.

```sh
APPLE_SIGNING_IDENTITY=- npm run package -- --ci --bundles app -- --locked
python3 -I -S -O ../tests/desktop_bundle.py app --out ../target/package-check-1
```

Choose a new `--out` folder each time. The check won't overwrite one.

On Ubuntu or Windows, omit the signing variable and use `deb` or `nsis`
respectively in both commands. On Windows use `python` and install 7-Zip
to inspect the installer without launching it.

Check the artifact using [the package tests](../tests/desktop_bundle.py)
and the [release workflow](../.github/workflows/release.yml). Keep the
desktop and bundled CLI together. See [release verification](../docs/releases.md)
for provenance, checksums and upgrades.

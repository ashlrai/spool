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
See the [Windows notes](../docs/windows.md) for PowerShell and installers.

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

- **Try offline** runs a bundled challenge and an independent check.
  It needs no provider account.
- **Join the project** opens the [public challenges](../examples/community/README.md).
  Copy a prompt to your own assistant or run a local example. Use **Check a case**
  to replay a returned JSON file without opening a pool. Review the numbers
  and choose **Save JSON** for a portable record. For open cases, **Save
  contribution patch** uses Git to create a one-line change. [Check it against
  the current checkout](../examples/community/README.md#send-a-one-line-change)
  before sharing. Both actions require a new filename. Nothing is uploaded.
- **Create a factory** prepares a pool with selected tools. Check local
  [sign-ins](../docs/access.md), billing and limits before live use.
- **Open pool** attaches to an existing `pool.json`. Choose a private
  directory controlled by your OS user. Read the worker and verifier
  commands before trusting a pool. Review any changed configuration again.

## Follow organization credits

On a trusted Mac, open **Usage → Grants**. Inspect each provider’s
[private mapping](../docs/browser.md#refresh-organization-grants-on-macos)
and check its dedicated Chrome window. You can enable monitoring for
OpenAI or Anthropic independently. An inactive grant, an expired reading
and an unreadable table need different responses. Each card shows when
Spool can verify a balance and expiry. The [extension](../docs/browser.md)
also supports Chrome on Linux.

## Follow a handoff

1. In **Agents → Topology**, select a worker. Follow its links to the model,
   computer, allowance and provider tool. Check the evidence and its time.
2. Open **Shared memory** to review the team audience and pending requests.
   The recipient picker shows who can answer, who can receive local mail
   and when to set up a model. Select only the handoffs you want to run.
   Inspect their contents, workers and budget before confirming a
   [batch](../docs/team-work.md). For a code change, open a request you
   sent and [choose a trusted mission](../docs/team-promote.md).
   **Members → MCP setup** creates a local mailbox and displays a
   [private client configuration](../docs/team-mcp.md).
3. Use **Network** to watch events, deliveries and shared computers. A
   delivery confirms the transport accepted a message. In **Deliveries**,
   choose **Open thread** to see saved replies to one Slack message.
   **Check replies** imports one page with the [dedicated Slack grant](../docs/bus.md#check-replies).
   Progress survives a restart. Opening a receipt never retries a send.
   Select [Review Slack draft](../docs/bus.md#review-slack-drafts-on-desktop)
   to inspect the message and sending account before confirming one post.
   Use **Review Slack receipt** to verify a held submission by timestamp.
   Select one reply to [share a local copy](../docs/bus.md#share-one-reply-with-an-mcp-teammate)
   with an MCP teammate and follow the answer.
   Under **Devices**, choose **Link computer** to connect members to
   an existing host or record a hosted session. **Edit links** updates
   the members sharing a session. A link records reported access.
   [Compute](../docs/compute.md) shows live measurements.
4. Ask the **Leader** to explain a pause. Its [snapshot](../docs/lead.md)
   can include shared notes and pending messages for the leader. The
   selected provider can see that material. Check its advice against
   **Usage**, **Compute** and **Work queue** before acting on it.
5. In **Agents → Shared memory → Code proposals**, [choose a mission](../docs/proposals.md)
   and share the selected files with one teammate. Inspect their response,
   verify it locally and save a patch to a new file.
6. Open **Changes** to review a verified queue patch. A mailbox answer only
   passes a format check. Engineering missions run their own verifier.

![The Network tab shows route activity, receipts and device evidence beside the leader conversation. All data is synthetic.](../docs/images/network.png)

## Test and package

Run these commands inside `desktop/` after installing dependencies.
The native tests build against the same locked manifest as the app.
Playwright uses a separate preview on loopback port 1421. Tests use
synthetic accounts and temporary pools. Some invoke the native bridge
with a real local engine. Others simulate the bridge for UI edge cases.

```sh
npm run prepare:engine -- --debug
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --locked --all-targets
npx playwright install chromium
npm test
```

To test a local package, use the bundle for the current platform.
Use `app` on macOS, `deb` on the supported Linux target or `nsis` on Windows.

```sh
npm run package -- --ci --bundles app -- --locked
```

Check the artifact using [the package tests](../tests/desktop_bundle.py)
and the [verification workflow](../.github/workflows/ci.yml). Keep the
desktop and bundled CLI together. See [release verification](../docs/releases.md)
for provenance, checksums and upgrades.

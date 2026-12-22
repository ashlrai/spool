# Review a teammate’s code on your computer

Someone with a different provider, a hosted agent or a laptop can propose a
fix without access to your checkout. Share a goal and selected source files.
They return whole-file edits. You review the diff, run your own checks and
decide where to apply the patch.

![A synthetic Python pagination fix after verification, with the diff and local checks visible.](images/proposal.png)

## Try it offline

From a Spool checkout with Git, Python 3.9+ and `spool` on your path, run
`python3 examples/proposals.py`. To use a debug build on macOS or Linux,
run `SPOOL_BIN=target/debug/spool python3 examples/proposals.py`.
[The example](../examples/proposals.py) sets up a temporary factory, fixes
a small arithmetic bug and verifies it with a byte comparison. Look for
`status: verified`, `assignment: closed`, the patch and matching source
hashes. No provider or network connection is required.

## Share from the desktop

1. In **Resources → Shared memory**, review [team sharing](team.md) and add
   a member under **Members → MCP setup** if needed. Sharing must be
   enabled. Use a separate pool for a different group of collaborators.
2. Under **Code proposals**, choose **New proposal**, select a member and
   give the task a unique ID. Choose a trusted mission and inspect the
   exact goal, file contents and writable paths. Remove secrets and
   private context before sharing. **Share locally** creates the assignment
   on the coordinator. No channel message or model call is sent.
3. Save the packet as JSON and transfer it through a trusted channel, or
   configure the [task-specific MCP server](#connect-a-client). A teammate
   using the file needs only the JSON. They can sign in to their own tools
   on their own machine.
4. Open the packet to **Import response**. For MCP, refresh proposals.
   Choose **Review diff** and inspect every edit, the verifier arguments,
   dependencies and guards. Run local verification only if you trust them.
5. Save the verified patch to a new file for byte-exact transfer. Clipboard
   tools can change line endings. Review the patch against the receiving
   checkout before applying it. Close the proposal when finished.

**The temporary directories isolate files. They do not sandbox code.**
A build or test may execute a contributor’s code with your OS permissions.
For unfamiliar code, use a verifier that only inspects bytes or put the checks
[inside a sandbox](sandbox.md). Include external test files in
`verify_files`. Use trusted executables and keep dependencies fixed.

## Exchange files with the CLI

Run these commands beside the reviewed pool. Use `spool team status` to
confirm the audience and pool digest. The example assumes a shared team
with a member named `peer`, a trusted `mission.json`, and a new ID `slots`.
Use `spool team --expect-pool "$POOL_SHA" proposal …` in scripts.

```sh
spool team proposal offer mission.json --agent peer --id slots
# After inspecting the request, set OFFER to the returned offer_sha256.
spool team proposal offer mission.json --agent peer --id slots --expect "$OFFER"
spool team proposal request --agent peer --id slots > request.json
```

The packet contains `version`, `id`, `agent`, `role`, `goal`, `files`,
`writable` and `request_sha256`. The coordinator retains the local path,
pool configuration and private test dependencies. Every file in the
mission’s `files` list is shared, including read-only files.

Ask the teammate to return UTF-8 JSON using the exact request digest.
Each edit supplies the complete replacement text. Omit unchanged files.
A proposal can only change existing writable text files.

```json
{
  "version": 1,
  "request_sha256": "<copy the 64 lowercase hexadecimal characters from request.json>",
  "edits": {
    "slots.py": "def free_slots(total, busy):\n    return max(0, total - busy)\n"
  }
}
```

```sh
spool team proposal submit --id slots --agent peer --file return.json
spool team proposal review --id slots
# Inspect the complete review and set REVIEW to its review_sha256.
spool team proposal verify --id slots --expect "$REVIEW"
spool team proposal patch --id slots --expect "$REVIEW" > verified.json
```

The last command returns JSON. To write the exact patch to a new file,
check its digest before writing in binary mode.

```python
from hashlib import sha256
import json
from pathlib import Path

receipt = json.loads(Path("verified.json").read_bytes())
patch = receipt["patch"].encode("utf-8")
if sha256(patch).hexdigest() != receipt["patch_sha256"]:
    raise SystemExit("Patch digest mismatch")
with open("slots.patch", "xb") as output:
    output.write(patch)
```

## Connect a client

On the coordinator, generate a private [stdio configuration](team-mcp.md)
for the exact assignment.

```sh
spool mcp --config --agent peer --proposal slots --contribute
```

This starts no server until the local client uses the configuration.
The `spool-proposal` entry has two tools.

| Tool | Arguments | Result |
| --- | --- | --- |
| `spool_proposal_request` | `{}` | The approved packet for this assignment |
| `spool_proposal_submit` | `request_sha256` and `edits` from the response above | A submission receipt for review |

Omit `--contribute` to permit reads only. This server exposes no mailbox,
team memory, verification or delivery tools. An existing general-purpose
MCP connection keeps its own permissions. The client runs under the local
OS account. Protect the pool and generated configuration. The recorded
agent and input method describe the assignment and intake route. Confirm
who returned a file separately.

## Resume or close

Run `spool team proposal list` for receipts without source code. One
submission wins. Resubmitting the identical response by the same route
returns its receipt. Different edits require a new ID.

| State | Next step |
| --- | --- |
| `offered` | Give the teammate the JSON or connect MCP. |
| `submitted` | Open a fresh review. Nothing has executed yet. |
| `checking` | Refresh. If interrupted, inspect the session before closing. Spool will never repeat the check for this ID. |
| `verified` | Export only while the original inputs and review still match. |
| `failed` | Inspect the diff and test setup. Use a new ID for a correction. |
| `closed` | The private record retains receipt metadata. The ID is retired. |

The primary check must fail on the original and pass on the candidate.
All guards must pass on separate candidate copies. Spool checks the
assignment again before each command. Revoking sharing stops subsequent
commands and closes the proposal. An already running command can finish.
A changed mission or source invalidates the review.

Use the latest `close_sha256` from the list.

```sh
spool team proposal close --id slots --expect "$CLOSE"
```

Closing discards the packet and edits from current team state. Copies
already exported or sent elsewhere remain with their recipients. Changing
the assigned member’s profile or disabling sharing also closes access.
There are up to 16 open proposals and 2,048 receipts per pool, subject to
the team state limit. Each packet and response is limited to 256 KiB and
128 portable text paths. The diff limit is 768 KiB. The [bus](bus.md)
carries lifecycle metadata only. To route work through the queue and charge
a resource group, [promote a trusted mission](team-promote.md) instead.

# Grok Build and Grok Bot

Spool separates three things you can check independently. The installed CLI
can report local capabilities, the weekly meter can report visible subscription
usage, and a dedicated Grok Build credential can list cloud models. A model
listing cannot establish whether launching an agent uses included capacity,
prepaid credit or another billing arrangement.

From the Spool checkout, run

```sh
python3 -I -S adapters/grok.py inventory
python3 -I -S adapters/grok.py inventory --usage
python3 -I -S adapters/grok.py cloud
```

- `inventory` checks the CLI version with updates disabled and a temporary
  home. `--usage` first checks local help for a plan-level JSON command. It
  invokes `grok --no-auto-update usage --json` with the ordinary home directory
  and no session or turn ID. It passes no provider keys. CLI 1.0.116 advertises
  that command but a working weekly response schema could not be verified.
  The adapter returns null usage and reset values. Use the [visible Grok
  meter](usage.md) for scheduling.
- [Current X subscriptions](https://docs.grok.com/build/agents-window/models-and-pricing)
  share a first-party pool across Grok Build, Cloud Agents, Grok Bot and Grok
  apps. [Legacy plans can use different monthly pools](https://docs.grok.com/build/agents-window/help/models-and-usage/usage-limits).
  Avoid counting one subscription as multiple balances.
- `cloud` uses only `GROK_BUILD_API_KEY` provided through the environment.
  Keep this dedicated [Cloud Agents credential](https://docs.grok.com/build/agents-window/api)
  out of files, command arguments and chat. Key presence is reported as a
  boolean. With no key, no cloud call occurs. With a key, Spool requests
  `GET https://api.cursor.com/v1/models`, the origin in Grok's [Cloud Agents
  API reference](https://docs.grok.com/build/agents-window/cloud-agent/api/endpoints).
  It reports only explicit numeric Grok and Composer model IDs. It never lists
  account identities, repositories or other agents. The xAI inference key is
  separate.

## Preview a single mission

Anyone can preview a request offline. Pick an open challenge using
`spool community list --table`. The example uses `alias-3` and `grok-4.7`.
Replace them with an open ID and an exact model ID from your own inventory.

```sh
python3 -I -S adapters/grok.py plan --challenge alias-3 --model grok-4.7
```

The preview shows the full request and its `plan_sha256`. It never starts a
run. Review the prompt, model and destination. **Launching can spend paid
capacity.** For one authorized request, set `PLAN` to the digest you reviewed
and choose a private receipt directory outside the repository. Keep this
directory on one coordinator.

```sh
STATE="$HOME/.spool-grok"
PLAN='paste-the-reviewed-64-character-digest'
python3 -I -S adapters/grok.py plan --challenge alias-3 --model grok-4.7 \
  --state "$STATE" --launch --expect-plan "$PLAN"
```

Spool checks the chosen model against the cloud inventory. It submits one
plan-mode request with a deterministic agent ID. It omits repositories and
environments and disables pull requests. Grok can push a new branch for a
repository-backed agent even when PR creation is off, so Spool never attaches
a repository. No checkout, local files, tools, keys or custom instructions
are embedded in the prompt. Review your cloud permissions before launching.
Plan mode and written instructions do not sandbox a provider.

## Recover and verify

Every launch creates a durable intent before the network write. Repeating
the approved command on that coordinator reads the existing record.
If the outcome is `uncertain`, **keep the receipt** and run only `status`.
It can recover a missing run ID by verifying the exact no-repository agent
identity and a single unambiguous initial run. If the API cannot confirm that
identity, inspect the account manually. Never delete an uncertain receipt to
retry a launch.

```sh
python3 -I -S adapters/grok.py status --state "$STATE" --id "$PLAN" --usage
python3 -I -S adapters/grok.py status --state "$STATE" --id "$PLAN" --out case.json
```

Each status check reads one known run. `--usage` adds a separate query for
that run's input, output and cache token counts. Token counts do not establish
the subscription balance or cost. A finished run may yield an invalid answer.
Only `exported: true` indicates that Spool wrote a new data file. No existing
file is replaced and provider prose never goes to stdout.

Use your trusted CLI to check the result before contributing. Rebuild it
from the current checkout so its embedded regression cases match the tree.

```sh
cargo build --locked --bin spool
target/debug/spool community check case.json
target/debug/spool community check case.json --patch --out case.patch
git apply --check case.patch
```

This verifies a numerical case and checks a local patch. It never submits
a change. See the [contributor workflow](../examples/community/README.md)
for duplicate handling and review.

## Request a regression proposal

Instead of a capacity challenge, preview an exact public GitHub revision.

```sh
python3 -I -S adapters/grok.py plan --repo ashlrai/spool \
  --commit "$(git rev-parse HEAD)" --model grok-4.7
```

The same approval and status commands apply with the new arguments and digest.
At launch the adapter checks [repository visibility](https://docs.github.com/en/rest/repos/repos#get-a-repository)
and [the exact commit](https://docs.github.com/en/rest/git/commits#get-a-commit)
using anonymous GitHub requests without the cloud credential. The agent
receives only a public URL inside a fixed prompt. It can report that it could
not read that revision. A successful `--out proposal.json` contains a relative
file name, line number, input and expected behavior. Treat all fields as
untrusted suggestions. Review them before writing your own test.

## Use Grok Bot without a cloud credential

Paste only the public preview's `request.prompt.text` into Grok Bot. Save
the JSON response to a new file and verify it with `spool community check`.
For repeated tasks, ask the Bot to save the reviewed instructions as a private
skill using its [documented skill workflow](https://docs.grok.com/grok-bot/skills-routines-and-automations).
The [Grok terminal and Agents Window skill directories](agents.md) apply to
those products. The adapter does not read Bot sessions, automate its UI,
install skills or publish anything.

Run the synthetic suite with
`python3 -m unittest discover -s adapters -p test_grok.py`. It simulates
provider responses, concurrent launches and recovery without cloud writes.

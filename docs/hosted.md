# One reviewed hosted session

`adapters/hosted.py` is an optional Python 3.9+ adapter for **one open,
public numerical challenge**. It starts no service. The default Spool
pool gains no extra routes. A successful result is a small JSON example
you can replay locally. Publishing the example is a separate decision.

## What the client can show

```sh
python3 -I -S adapters/hosted.py inventory --json
```

This reads local versions and help in a temporary directory. Adding
`--environment "$ENV_ID"` checks only the adapter's conservative
`asenvcfg_…` syntax. Adding `--model "$MODEL"` explicitly queries the
signed-in [Codex model picker](https://developers.openai.com/codex/app-server/)
for one exact visible OpenAI model. The output contains no saved environment
IDs, account details or session text.

| Client | Evidence | Dispatch |
| --- | --- | --- |
| [Codex CLI 0.179.0](https://github.com/openai/codex/releases/tag/rust-v0.179.0) | [Explicit saved environment](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/utils/cli/src/cloud_options.rs), [native Cloud selection](https://github.com/openai/codex/blob/rust-v0.179.0/codex-rs/exec/src/remote.rs) and [JSONL events](https://developers.openai.com/codex/noninteractive/) | One reviewed turn, gated below. Other client versions stay disabled pending review. |
| [Claude Code](https://code.claude.com/docs/en/cli-reference) | [Self-hosted environments](https://code.claude.com/docs/en/self-hosted-environments-testing) support an asynchronous handoff. | Inventory only. A handoff link cannot establish the result. |
| [Devin CLI](https://docs.devin.ai/cli/cloud) | Cloud and print mode support a prompt with printed output. | Inventory only. This adapter cannot pin an isolated saved target for that flow. |

The reviewed Codex app-server schema has no saved Cloud environment listing
or membership query. Configured execution servers are a different inventory.
`saved_environment_count: null` means unknown. No count, existence check,
isolation assurance or price is inferred from a model list.
`environment_verified` stays false even after an operator review.

## Before preparing a turn

- Use trusted local Python, Git, Spool, Codex and an operator-owned private
  directory. Keep its files out of source control. On Windows use native
  executables and a private directory ACL. The adapter has been rehearsed
  with simulated providers on macOS.
- Check the active ChatGPT account and workspace. Confirm the exact saved
  environment is authorized for this session. Use a dedicated, empty or
  public-only remote workspace. Inspect its repository, branch, environment
  variables, setup and maintenance scripts, tools, integrations and permissions.
  Remove secrets and write grants and disable network egress. The
  [environment](https://developers.openai.com/codex/cloud/environments/)
  and [agent internet](https://developers.openai.com/codex/cloud/internet-access/)
  controls must enforce isolation remotely. Prompt instructions cannot
  enforce it. If any setting is uncertain, keep this at preview.
- Check the [current plan and spend controls](https://developers.openai.com/codex/pricing/).
  Local and Cloud use can draw from shared allowances. One Spool dispatch
  unit bounds attempts. It cannot bound tokens, cash or vendor credits.
  Use this route only for explicitly approved subscription usage with an
  applicable hard stop. There is no API key, promotional credit or alternate
  provider fallback. Billing stays `unknown` in adapter reports.
- Use an existing [observed meter](usage.md) for that exact account. The
  chosen collector must cover all relevant restrictions for that account,
  with every reported window declared as `observed`. Do not use a collector
  combining unrelated accounts.

## Prepare a dedicated pool without contacting a provider

The shell examples use canonical absolute paths. `POOL` is the ordinary
pool. Choose a fresh sibling `CLOUD_POOL`, a group name unused by the ordinary
pool and an open challenge from `"$SPOOL" community list`. Replace the
model and environment placeholders with reviewed values. The saved
environment ID occurs in private command arguments and pool configuration.
Do not use a credential as an identifier.

```sh
SPOOL=/absolute/path/to/spool
POOL=/absolute/private/pool.json
CLOUD_POOL=/absolute/private/hosted-one.json
MODEL='gpt-...'
ENV_ID='asenvcfg_...'
CHALLENGE='alias-3'
RESOURCE='hosted-one'
WINDOW='codex-primary'

python3 -I -S adapters/hosted.py plan --pool "$POOL" --out "$CLOUD_POOL" \
  --spool "$SPOOL" --resource "$RESOURCE" --window "$WINDOW" \
  --challenge "$CHALLENGE" --model "$MODEL" --environment "$ENV_ID"
```

Without `--out` the command only previews the named pool. With `--out`
it exclusively creates a **new** private sibling file. It copies the
selected collector and every observed window it supplies, preserving the
window IDs and their clocks. The sibling shares the original `.spool`
ledger. Its only action is a solo `hosted_session` writer with a one-slot,
one-unit subscription group. It has no ordinary workers, planner or automatic
runner. The original pool remains unchanged. Use the sibling only for
this challenge. A resource probe cannot inspect a mission, and refusing
an unrelated job after reservation can leave a hold.

Read the exact outgoing public prompt and review the private pool. The
digest binds the model, environment, meter declaration, destination,
challenge, tool bytes and expiry. A different generated destination has
a different digest. The default review lifetime is one hour, with an
explicit `--expires-at` up to 24 hours away. Copy `plan_sha256` and
`expires_at` from this specific preview.

## Approve the reviewed target

```sh
python3 -I -S adapters/hosted.py review --pool "$CLOUD_POOL" \
  --spool "$SPOOL" --resource "$RESOURCE" --window "$WINDOW" \
  --challenge "$CHALLENGE" --model "$MODEL" --environment "$ENV_ID" \
  --expect-plan "$PLAN_SHA" --expires-at "$EXPIRES_AT" \
  --isolated-environment --authorized-target --subscription-approved
```

These three acknowledgments are the operator's evidence of remote isolation,
target access and billing approval. This step uses documented `account/read`
with `refreshToken: false` and `model/list`. A private review file contains
the plan digest, approval flags, timestamps and a plan-specific continuity
digest derived from the account's reported email, plan and workspace name.
It stores no raw account data. This comparison detects changed reported
fields. Identically named workspaces can be indistinguishable, and the
provider does not attest membership through this check.

A reviewed plan is still **not started**. Probes and the worker both
recheck the account and model. Unconfirmed access produces an unknown
probe, never an available target. The worker also requires a fresh observed
balance, a single live Rust reservation and a matching public fixture
dispatch. Never invoke `worker` by hand.

## Run only the approved public challenge

The first command below prepares the empty fixture. The second can
spend subscription usage. Choose a new mission directory and run ID.

```sh
"$SPOOL" --pool "$CLOUD_POOL" community prepare "$CHALLENGE" "$MISSION" \
  --resource "$RESOURCE" --budget 1

"$SPOOL" --pool "$CLOUD_POOL" run "$MISSION/mission.json" \
  --id "$RUN_ID" --action "$RESOURCE" --all-in --live --refresh
```

Spool checks the fingerprint of the public wording, which covers every kind
of challenge but not the sizes that are open. It also checks the exact
baseline fixture, known verifier hint and unmodified request digest. It
constructs the prompt solely from the approved template. The client starts
with an empty temporary Git repository with no remote or inherited Git
configuration.
It requests the pinned saved environment and model, consumes the prompt on
stdin and compares the final JSONL answer with the last-message file.
Unexpected tools, commands, multiple answers and mismatches fail closed.
Such checks cannot undo remote actions or prove which model actually ran.
Only four integers can enter the proposed edit. `spool community check`
replays the example before the Rust mission verifier checks the edit.

## Inspect a result or interruption

```sh
python3 -I -S adapters/hosted.py status --pool "$CLOUD_POOL" --expect-plan "$PLAN_SHA"
```

This reads only local adapter receipts. Add `--out /absolute/new/example.json`
to export a verified packet into a fresh file. Recheck it with
`"$SPOOL" community check /absolute/new/example.json`.

- `not_started` means no local intent or completion receipt was found.
  An operator approval alone cannot produce a result.
- `held` means an intent exists without a valid local completion receipt.
  The worker writes the intent exclusively and durably **before** starting
  the client. A timeout, interruption or malformed result cannot trigger
  an automatic repeat. The remote session may still be running.
- `verified` means Spool replayed the packet locally and saved a receipt.
  Consult `"$SPOOL" --pool "$CLOUD_POOL" status "$RUN_ID"` for the
  coordinator's final state. A crash may interrupt the coordinator after
  local replay.

Keep the private `.spool/hosted` receipts and ledger together. Never delete
an intent, reset a group, or make a new plan to retry an uncertain outcome.
Inspect the provider's own UI first. Local receipts retain no remote
transcripts, prompts, session IDs, CLI stderr or raw account fields.
The provider and its CLI control their own retention. The guarantee is
one local submission attempt per retained plan. No client can guarantee
exactly-once execution by a remote service.

## Offline tests

```sh
SPOOL_BIN=target/debug/spool python3 -I -S -B -m unittest discover -s adapters -p test_hosted.py
```

The POSIX integration fixtures expose only simulated clients and Git on
their subprocess path. They exercise both a verified example and an
ambiguous interruption with the real local engine. No provider account
or session is used.

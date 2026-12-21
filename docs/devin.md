# Devin CLI

Choose a model on the machine that will run it. Devin can list many
providers under one sign-in. A GLM variant in that list uses the Devin
account. A [GLM Lite worker](providers.md#select-the-right-account) uses
a separate Z.ai Coding Plan. Neither route starts a Devin Cloud agent.

## Check the account without sending a prompt

From the checkout, run the following commands after signing in with the
vendor's CLI. Use `python` on Windows.

```sh
python3 -I -S adapters/devin_inventory.py
python3 -I -S adapters/devin_inventory.py --channels
```

The adapter runs `devin --help`, `devin auth status` and
`devin models list --format json`. It emits the plan name, timestamp,
model families and exact UIDs by cost tier. Private account labels and
descriptions stay out of the report. The second command returns only
current eligible SWE channels, preserving effort and Flash variants.
An absent eligible channel fails closed.

Inside an existing kit, use `spool providers --refresh --fleet` for a
timestamped catalog per enabled host. A missing catalog can mean the
CLI is unavailable, signed out, too old or unrecognized. An unknown plan
or price cannot authorize included use. [Devin's free model
promotions](https://docs.devin.ai/desktop/accounts/quota) apply to
specific variants and can change.

## Start with included SWE High

Use a **dedicated empty directory** that you have already trusted in
Devin. Keep it outside the kit and your project. Spool checks the path
and emptiness, leaves its contents alone and lets [Devin enforce
trust](https://docs.devin.ai/cli/reference/commands). A noninteractive
request fails if Devin has never been trusted there.

```sh
spool init my-devin --track devin-max --all-in --connect devin \
  --devin-workspace /absolute/trusted/empty --follow-models
cd my-devin
spool models --refresh
```

Use `devin-pro` for a Pro account. Initialization creates files locally
without contacting a provider. Refresh reads the available models.
The worker follows `swe-high`, so a higher effort or faster variant cannot
replace the requested effort. Omit `--follow-models` to pin
`swe-2-1-high` and skip the model refresh and qualification steps.

**The following commands send work.** The first asks for a repair to a
bundled fixture and verifies the result locally. The second previews
placement. The last sends the starter mission to an eligible worker.

```sh
spool models --qualify --resource devin --all-in --live
spool plan mission.json --all-in --forecast
spool run mission.json --id devin-first --all-in --live
```

The one-slot `devin-included` subscription group keeps measured quota
available for other work. Immediately before every prompt the worker
checks the signed-in plan and requires the exact SWE UID to be listed
as `Free`. [Models in one family](https://docs.devin.ai/desktop/models)
can carry different prices. Priority and Lightning variants cannot
enter this route. The local probe checks only the CLI and workspace.

New included-only kits enable `--decline-events`. If the writer rules out
the plan, exact model or workspace **before** launching the prompt, the
adapter can return a `dispatch_declined` receipt. Spool retains the local
attempt charge and leaves the account unpaused. All-in mode can move the
same step to another eligible writer within budget, reusing compatible
completed reviews. Refresh the model catalog to find new candidates.

An ambiguous exit, timeout, malformed receipt or error after launch can
leave a reservation `uncertain`. Inspect the worker and
[resolve the reservation](all-in.md#diagnose-an-uncertain-response) before
continuing. Never replay an unresolved attempt.

For a trusted SSH peer, install `worker.py` and `devin_inventory.py`
together on the peer. In a custom worker command, `--devin-home-workspace`
selects the pre-trusted `~/spool-home/devin` on that host. Keep CLI
sign-ins and any keys on their own machines.

## Pin a temporary free variant

The desktop provider catalog compares consecutive observations on the
same open machine and plan. A blue dot means a UID appeared or changed
price since the prior check. That timestamp describes the account's
catalog. It cannot establish a public release date or a promotion end date.

For a non-SWE model marked `Free` on Pro or Max, **Copy preview command**
is available for five minutes after the check. Replace the workspace
placeholder with an absolute path. A peer's offer applies to that machine.
The CLI on the machine running the worker must confirm the exact same UID
and price. To set this up by hand, replace `MODEL_UID` in both steps.

```sh
spool init devin-preview --track devin-max --all-in --connect devin \
  --devin-workspace /absolute/trusted/empty --follow-models --devin-preview MODEL_UID
cd devin-preview
spool models --refresh
```

Review `tracks.devin.candidate`. To send the qualification repair only for
the reviewed UID, run the following command.

```sh
spool models --qualify --resource devin --expect-model MODEL_UID --all-in --live
```

The preview requires one exact UID. It rejects moving aliases, excludes
SWE variants and cannot be combined with `--devin-model`. A failed refresh
or withdrawal clears the candidate. Before qualification and every later
prompt, the worker checks the signed-in plan and CLI price again. A paid
variant or a different free UID cannot take over the pin. Devin Cloud
work and on-demand billing have separate rules.

## Choose a metered UID

Use a separate kit and an exact model UID from your signed-in catalog.
Replace `MODEL_UID` with that value. Any explicit `--devin-model` uses
the metered group, even when the model currently shows as free.

```sh
spool init metered-devin --track devin-pro --all-in --connect devin \
  --devin-workspace /absolute/trusted/empty --devin-model MODEL_UID
```

Follow [Devin usage tracking](usage.md#track-devin-included-usage) to
supply Pro's daily and weekly readings or Max's weekly reading. A model
catalog supplies neither balance nor reset. Missing or stale observations
block placement. Confirm [on-demand billing](https://docs.devin.ai/admin/billing/self-serve)
in the active account before using this route. Spool never changes those
settings and cannot cap the provider's charge for an in-flight request.

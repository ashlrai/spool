# Run Devin with Spool

Devin can provide a local CLI worker or a remotely hosted coding session. Pick the
execution route first, then the billing and model policy. A model name, an account
link and a cloud computer are three different things.

| Route | Where the work runs | How Spool treats it |
| --- | --- | --- |
| Devin CLI (`devin`) | Your computer, or an explicitly configured SSH peer | A normal queue worker; local checks and ordinary pool limits apply |
| Devin Cloud, opened by you | A Devin session; normally a provider VM, subject to the account's placement settings | An independently managed session, not automatically a Spool worker |
| Devin Cloud, opened by Spool | The organization session API, via `hosted.py` | A separately configured `hosted_session` resource for the improvement loop; currently a credit route |

See [provider setup](providers.md#devin), [hosted jobs](hosted.md#devin) and
[Devin's CLI introduction](https://docs.devin.ai/work-with-devin/devin-cli).
A remote session can continue if you close the laptop. The Spool coordinator still
needs to be running somewhere to allocate work, observe results and verify what is
returned. Hosting the coordinator itself is a separate problem.

## Choose an account and model

Cognition develops the SWE model family, including SWE-2.1, SWE-2 and SWE-2 Flash.
The Devin Desktop and CLI catalog also includes models from other makers. Fusion
combines models; Adaptive selects among them. See the current
[model catalog](https://docs.devin.ai/desktop/models), not a hardcoded list of names
or prices.

The account's quota and the selected execution mode determine what is included.
Cognition's [quota guide](https://docs.devin.ai/desktop/accounts/quota) distinguishes
included model use from metered quota; [self-serve plans](https://docs.devin.ai/admin/billing/self-serve)
describe the day/week allowance on Pro, the weekly allowance on Max, and Teams'
shared credit pool. At the time of writing (December 28, 2026), the vendor says
standard SWE-2 and SWE-2.1 are included for eligible paid Desktop and CLI plans,
not automatically for cloud sessions. SWE-2 Flash is local-only. Teams members
have a separate Free cloud mode with a two-concurrent-session limit per member.
Do not assume that either rule applies to your account, a preview model, a
service user, or a session launched through the API.

### Link a ChatGPT plan, if you choose

Devin's [ChatGPT plan sharing guide](https://docs.devin.ai/admin/billing/chatgpt)
documents an optional account connection for eligible GPT usage. Follow that
guide in Devin's Connections settings, authorize your own account, and check the
billing indicator in the actual session. ChatGPT Business requires an organization
administrator to allow sharing, then each Devin seat owner connects their own
ChatGPT account. Do not share one personal account among teammates.

This is a provider billing choice, not a new Spool account or additional compute
slot. It does not cover non-GPT models, fast/priority GPT variants, cloud machine
time, or sessions outside the linked user's ownership. Local GPT requests may
fall back to Devin quota or purchased credits when the linked allowance cannot
be used. Cloud sessions still need available Devin capacity or credits. A
temporary promotion is not a permanent entitlement. If you require no paid
overflow, verify both providers' actual settings and limits; a displayed model
or linked account alone is not that proof.

## Connect the local CLI

Install Devin CLI using its [official instructions](https://docs.devin.ai/work-with-devin/devin-cli),
then sign in on the computer that will run it. Check the account and catalog:

```sh
devin auth status
devin models list --format json
```

If necessary, sign in with `devin auth login`. These diagnostics do not ask
a model to do a task. Create an empty directory outside your projects, open
Devin there once and approve only that workspace. Give Spool its absolute path:

```sh
spool init my-devin --all-in --track devin-max-cli --connect devin \
  --devin-workspace /absolute/path/to/empty-folder
```

This is the Max example on macOS or Linux, where `devin-max-cli` reads the
weekly balance from [Devin CLI's screen](usage.md#grok-and-devin-max). On
Windows, use `--track devin-max` instead. For Pro or another reading source,
see [providers](providers.md#devin) and [Devin usage](usage.md#devin-from-another-source).
The generated worker defaults to the newest eligible version of `swe-high`.
The included route rechecks the signed-in CLI's current free tier before each
prompt; if that evidence is unavailable or no longer eligible it refuses.
It does not turn a local worker into a cloud session.

- `--devin-preview UID`: one exact eligible non-SWE model while its use is included.
- `--devin-free`: allow the eligible free catalog for that account. Review model
  data terms first. Learning requires explicit `--learn`; advertised choices are
  not proof of actual use.
- `--devin-model UID`: deliberately select a metered model instead. Keep
  authoritative usage readings and confirm paid-overflow settings first.

In the new pool, `spool providers --refresh` gets the current catalog and
`spool models` displays its evidence. Run `spool access --refresh` and
`spool usage --refresh` to observe sign-in and remaining balances; without
`--refresh`, `spool access` and `spool usage` read only cached state and show
unobserved data as unknown. Run the offline
`spool improve run improve.json --plan` only after creating a valid
[improvement program](improve.md#start), which needs workers on at least two accounts; a plan is not proof that a subsequent provider call will fit or be free.
Refer to [the first proven change](start.md) for the test contract.

## Move a bounded job to Devin Cloud

Use the local route when it is enough. For independent jobs whose build or
test needs more CPU or memory than your laptop has, a cloud VM is useful.
Start with a repository you own and a small change with an explicit checker.
Review repository permissions, organization settings, placement and cost before
allowing a session. Do not attach Local Hands to test laptop-independent work
or import unrelated local secrets, settings or accounts.

For the Spool-managed route, the organization's administrator must connect
only the intended repository and provision [the appropriate service user](https://docs.devin.ai/api-reference/getting-started/teams-quickstart).
Use the least-privileged role that can manage the authorized sessions. Store the
key via `spool vault set DEVIN_API_KEY --for api.devin.ai`; never place its value
in a pool or prompt. Follow the [existing hosted resource recipe](hosted.md#devin).
Keep the resource out of regular queue actions.

The hosted adapter calls the organization's session API with a task, repository,
title and per-session `max_acu_limit`. That limit is separate from the Spool
group's start budget; it is not an account-wide currency cap. The
[Devin API](https://docs.devin.ai/api-reference/v3/sessions/post-organizations-sessions)
supports agent-mode and placement choices, but Spool's current Devin hosted
adapter does not set either. It uses organization defaults; the generic
`--model` option here is for Codex and Grok, not Devin. A provider's mode
menu, Free mode or personal ChatGPT link cannot be assumed for this service-user
route. Keep it out of `cloud` if paid credit use is not authorized.

Connect the hosted route [with one command](hosted.md#sessions-in-the-cloud). It
takes a finite `--limit`, one slot for the first test, the applicable windows
that your pool has already and a positive `--most-acus` value that you approve
for the session. Do not invent a usage reading or raise a limit to force
admission. `spool topology --focus worker:devin-cloud` can distinguish a
configured target from a detected capability. The supplied adapter's probe
checks local configuration, not billing entitlement or a completed session.
Use the improvement plan first, without starting work.

### Prove one job before expanding

1. In an approved, isolated repository, define one small change with a failing
   regression and a deterministic checker; limit the allowed file scope.
2. Once the repository, provider account, session credit and spend are expressly
   approved, allow one hosted slot under the [improvement loop](improve.md).
   Do not duplicate a running or uncertain session.
3. Record its provider session identifier and observed placement. Verify the
   returned PR changes only the authorized files, the regression fails without
   the change, and all required checks pass on the exact revision. Keep normal
   branch protections and human approvals.
4. Compare the provider's actual usage receipt, queue outcome and elapsed time.
   Expand only within approved capacity when additional independent jobs deliver
   more verified results. An unknown start is not permission to retry blindly.

When a local coordinator has limited cores, the configured improvement loop can
use available hosted slots as described in [hosted jobs](hosted.md#sessions-in-the-cloud).
This is not automatic routing to every model or provider session you can see.
A provider-hosted worker is not a replacement for a persistent Spool factory.

See also: [provider account setup](providers.md), [pool schema](protocol.md#the-pool),
[usage readings](usage.md), and [checks](checks.md).

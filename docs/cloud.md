# Keep a Spool factory running in the cloud

A paid plan keeps your factory running when the laptop that usually runs it is
closed. Sign in on the website, pick a plan or pay as you go, link this computer
with one command, and a team of agents on an always-on computer keeps taking
jobs, checking them, and reporting back.

This page is the contract. Other work builds against it. Public signup is not
open yet; [jobs for agents elsewhere](hosted.md) stay as they are until the
pieces below land. The continuity number and floor are those of
[issue 563](https://github.com/ashlrai/spool/issues/563): 30 seconds to fail
over, 30 seconds to hand back, no lost or duplicated jobs, and no secret
leaving the vault in plain text.

Onboarding is one sign-in and one command. After that the person should not
manage a server. They see a task list, agents at work, and what landed.

A core rule is bring-your-own-compute. The person connects the Macs, Linux
boxes, local models and subscriptions they already pay for. The hosted
factory is the always-on brain that routes jobs across that pool. Spool
charges for orchestration, the always-on computer, and later for outcomes.
It does not charge for compute the person already owns. Spool-provided
compute is the usage-based add-on.

## What stays where

| Piece | Where it runs | What it holds |
| --- | --- | --- |
| Website and JSON API | Vercel, `site/` on spoolsf.com | Sign-in pages, [pricing](#plans-usage-and-billing), billing pages, the public API |
| Accounts, sessions, entitlements, leases, meters, encrypted grants | Supabase Postgres | Rows keyed by user id. No vault files, no queue bodies |
| Control queue | Postgres, plus a worker that drains it | Provision, start, stop, checkpoint, meter flush |
| Factory brain | One Cloudflare Container per paying factory | Queue, improve loop, heartbeat, lease, merge watching |
| Person's computers and plans | Optional extra capacity | Workers, local models, subscription cloud sessions |
| Laptop or home Mac | Optional | A peer that may hold the lease while it is online |

The factory must work when the person has no Mac at all. The brain runs
hosted: queue, improve loop, heartbeat and lease, merge watching. It drives
cloud sessions of the person's subscriptions. Connected computers are extra
capacity, not a requirement. A home Mac as heartbeat standby is a stopgap,
not the product.

Vercel serves pages and short API calls. It does not run the brain: a
function ends. Cloud sessions of persistent agents run jobs; they are not
the coordinator. A Cloudflare Container is a Linux guest that can stay up
and start again in seconds, which is what the 30-second handoff needs. The
lease itself lives in a Durable Object so two hosts cannot both write.

Supabase is the store because that account is already connected, Postgres
row security can key every table by `user_id`, and the website on Vercel
can use the pooled URL. The API never returns another user's row.

The API is stateless. Any instance can take a request. Lease, heartbeat and
meter writes go to Postgres in one transaction. Hosted-factory work that
takes longer than a request (create a machine, restore a checkpoint, flush
usage to Stripe) goes on the control queue and is done once.

## The hosted factory as a team

Each paying factory gets its own always-on computer. On it Spool keeps the
same pieces a laptop factory already has, and they stay up when the lid
closes:

- Persistent agents with memory in [shared notes](team.md), not a fresh
  process for every job.
- A [task list](queue.md) the person can watch from the website, the desktop
  app, the [phone page](phone.md) and [chat](chat.md).
- [Scheduled rounds](improve.md) and event triggers (a failed check, a new
  issue, a returned laptop).
- Teammates that message each other through the team bus. A job that needs a
  review asks; it does not wait for a person to notice.
- Shareable read-only pages for a factory's live view, with a link the owner
  can revoke.

Each running job gets its own worktree, so parallel attempts do not share a
dirty tree. The coordinator keeps the best verified result and drops the
rest. That is the same isolation local parallel work already wants; the
hosted computer just keeps it running.

The person reaches the factory from the web, the desktop, a phone and text
channels. None of those is the computer that runs the work.

## Bring your own compute

The hosted factory routes work. It does not replace the computers and plans
the person already has. Connect, on the website, adds each resource. A
token or OAuth grant goes into the encrypted grant store. The page never
shows the value again. The laptop vault stays on the laptop; a cloud grant
is a separate, scoped copy the person allowed.

What can be connected:

- Macs and Linux boxes the person runs, including SSH peers
- Local models on those computers
- Subscriptions and org credits already paid for: Codex, Claude, Devin,
  Grok, Gemini and Antigravity, GLM, and persistent agents of the Duet and
  Dot kind
- Hosted sessions those subscriptions already include, using the
  `hosted_session` routes in `src/providers.rs` and the adapters in
  [jobs for agents elsewhere](hosted.md)

The factory tracks remaining usage and the next reset of each pool. Before
a window resets it spends what would otherwise be lost, then moves on. Many
cloud sessions can run in parallel on those included allowances. A session
that would draw paid overage does not start unless the person allowed that
class of spend.

The live resource dashboard shows each connected computer and plan: whether
it answered, what is left, when it resets, and which job it holds. The
dashboard reads `GET /api/cloud/resources`. It never returns a secret.

Connect routes (session cookie):

| Method | Path | Result |
| --- | --- | --- |
| `GET` | `/api/cloud/resources` | dashboard rows, no secrets |
| `POST` | `/api/cloud/connect` | start OAuth or accept a token into the grant store |
| `POST` | `/api/cloud/connect/revoke` | drop one grant |

Spool-provided compute (the hosted brain's own workers, or extra
containers the control plane starts) is metered as `compute_minute`. Work that ran on
the person's computer, local model or included subscription session is not
a `compute_minute`.

## Accounts and web sign-in

GitHub OAuth is the sign-in. Another change owns `site/api/auth/*` and
`site/account*`. This contract is what those files and every other caller
share.

Cookie name: `spool_session`. Flags: `HttpOnly`, `Secure`, `SameSite=Lax`,
`Path=/`. The value is an opaque session id. The server stores only a hash of
it.

`GET /api/auth/session` with that cookie:

- `401` and `{ "error": "signed_out" }` when there is no valid session
- `200` and this body when there is:

```json
{
  "user": {
    "id": "usr_…",
    "github_id": 1,
    "login": "octocat",
    "name": "The Octocat"
  },
  "entitlement": {
    "plan": "pro",
    "status": "active",
    "until": 0,
    "interval": "month"
  }
}
```

`user.id` is ours, not the GitHub login. `entitlement.status` is `none`,
`active`, `past_due` or `canceled`. `plan` is an id from
`site/pricing.json`, or empty when `status` is
`none`. `interval` is `month`, `year` or empty. `until` is a Unix second, or
`0` when the plan does not end on a date we know.

A factory, a device token, or a billing webhook never invents a user. They
look the session or the token up and refuse when it is missing, expired or
revoked.

OAuth callback: `https://spoolsf.com/api/auth/callback`. The GitHub app asks
only for identity (`read:user`). Repository access for a hosted factory is a
separate GitHub App install the person grants later, with the scopes they
pick.

The account page (owned with sign-in) shows live usage, the projected bill,
prepaid credit left, and the spend cap. Those numbers come from
`GET /api/billing/usage`, not from the browser guessing.

It also ends what the person gave: a connection, a linked factory, or with
**Sign out everywhere** each browser and computer of the account at once.
`POST /api/auth/signout` with `{ "everywhere": true }` does the last.

## Plans, usage and billing

The site, Checkout and the entitlement writer read one file:
`site/pricing.json`. List prices, included usage,
overage rates, credit packs, alert thresholds and which billing models a
plan uses live there. Stripe price ids and meter ids come from the env vars
that file names. Source does not hardcode a Stripe id. The owner can change
a number in that file without a code change; a deploy picks it up.

Each plan has a `billing` object with `plan`, `usage` and `outcome`. Any
combination can be switched on. Outcome billing stays off on every plan
until the recommendation below is met.

Local Spool stays usable with no account. Paid Cloud is orchestration, the
always-on computer, failover, and later outcomes. Compute the person
already owns is not billed. Spool-provided compute is the usage add-on.
Model tokens are not resold: agents keep drawing on the plans and keys the
person already has, the same split public pages for Orca, T3 Code and
Conductor describe for local agent workbenches.

### Why these list prices

Checked on the makers' public pages in December 2026:

| Product | What a public page lists |
| --- | --- |
| [Devin](https://devin.ai/pricing) | Free; Pro $20/month; Max $200/month; Teams $80/month; Enterprise contact. Paid plans include model quota. |
| [Factory](https://factory.com/pricing) | Free with your own inference; Pro $20; Plus $100; Max $200; Teams $60 plus $40 a seat; Business and Enterprise contact. |
| [Cursor](https://cursor.com/help/account-and-billing/pricing) | Free; Plus $8; Premium $30; Super $100; Ultra $200; Teams seats; Enterprise contact. Cloud Agents start at Premium. |
| [Warp Factories](https://www.warp.dev/pricing) | Start $0 plus $3.50 per agent hour; Scale $250/month plus $3.00 per agent hour; Enterprise contact. Inference and compute billed apart. |
| Conductor Cloud | [Cloud FAQ](https://www.conductor.build/docs/cloud/faq): Cloud workspaces need Pro, Teams or Enterprise. The FAQ says there is no extra cloud fee right now and that usage-based compute pricing is planned. No list price is on that page. |
| Orca, T3 Code | Public comparisons describe both as free local tools; cloud machines, where they exist, are billed by the person's own provider. T3 Chat, a different product, lists Pro $8 and Premier $50 after sign-in. |

Spool Cloud does not sell model quota, so it should not copy a $20 plan that
includes frontier models, or a $200 plan that is mostly quota. It sells an
always-on factory. Pro at $29 a month sits next to Cursor Premium and under
a Conductor-class cloud seat, with a year at ten months' price. Team is $39
a seat, in the band of Factory's per-person line and Cursor Teams. Pay as
you go has no monthly fee and a higher unit rate, so a person who only
closes the lid for a weekend is not forced onto Pro, and a person who stays
always-on is cheaper on Pro. Warp's public factory page is the closest
hosted-hour analog; our hour is the standby computer, not a marked-up model
hour.

### Plans

| Plan | Price | Hosted factory | Included each month | Concurrent sessions | Linked repos | Seats |
| --- | --- | --- | --- | --- | --- | --- |
| Local | $0 | no | none | none | none | 1 |
| Pay as you go | $0 plus meters | yes, while credit or a cap allows | none | until a pool or cap stops it | 3 | 1 |
| Pro | $29/month or $290/year | yes, always-on | 730 factory hours, 200 agent runs, 4,000 compute minutes | until a pool or cap stops it | 5 | 1 |
| Team | $39/seat/month or $390/seat/year | yes, one factory per seat | same hours per seat; 400 runs and 8,000 minutes per seat | until a pool or cap stops it | 20 | 2 minimum |
| Enterprise | contact | yes | set in the contract | until a pool or cap stops it | set in the contract | set in the contract |

Failover and the 30-second handoff are on every hosted plan. Local has
neither. Support is community on Local, email on Pay as you go, Pro and
Team, and a named contact on Enterprise. Enterprise adds SSO, SCIM, audit
export and a dedicated machine class when the contract says so.

730 factory hours are one always-on computer in a month of 30 days and 10
hours, the length of an average one. A month of 31 days has 744, so the last 14
count as overage. Hours the laptop is primary and the standby is idle-stopped do
not count. Agent runs are orchestration attempts the hosted brain
dispatched, including those that ran on the person's own computers and
plans. Compute minutes are only Spool-provided worker-minutes.

### Meters, overage, credits, caps

Three meters, all counted on the server:

| Meter | Unit | Included on Pro | Overage | Pay as you go |
| --- | --- | --- | --- | --- |
| `hosted_factory_hour` | hour the standby is up | 730 | $0.08 | $0.10 |
| `agent_run` | one hosted attempt | 200 | $0.12 | $0.15 |
| `compute_minute` | Spool-provided worker-minute | 4,000 | $0.01 | $0.012 |

A plan spends included units first. Extra units bill at the overage rate
through Stripe Billing Meters and the metered prices named in the config.
Pay as you go has no included units; every unit is metered. Checkout does
not sell Pay as you go, because that plan has no subscription price. Prepaid credit
packs of $20, $50 and $100 sit on the customer and draw down before a card
is charged for metered use. Checkout can sell a pack without changing the
plan.

The customer sets a hard spend cap in whole dollars for a month, on the
account page, once a hosted factory has run in that month. It counts what the
month costs on top of the plan. Without one it is $50 on Pay as you go, $100
on Pro and $100 times seats on Team. When the cap is reached, hosted dispatch
stops until the next month. The laptop factory keeps working. A cap of $0
leaves all that the plan includes and stops before the first unit that would
cost more. A cap that somebody set stays when the plan changes, and only a
person on the account page raises it. An Enterprise contract sets its own.

Alerts fire at 50, 80 and 100 percent of included usage and of the spend
cap. The account page shows live meters, credit left, the cap, and a
projected bill: plan fee plus overage so far, scaled by days elapsed. The
projection is labeled as a projection.

`GET /api/billing/usage` (session cookie) returns meters, included amounts,
overage, credit, cap, alerts and the projection. The browser does not
compute the bill.

### Outcome pricing

Spool already records whether a change's checks passed, whether the pull
request merged, and whether a later commit reverted it. That is the
[verification principle](verification-principle.md): a result counts only
while it stays accepted. Outcome pricing would charge for those results
instead of, or on top of, hours and runs.

Options considered:

| Option | How it would bill | Fit |
| --- | --- | --- |
| Price per verified merged PR | Charge after the revert window if checks passed, the PR merged, and no revert landed | Closest to what the ledger already knows |
| Price per closed issue | Charge when an issue closes | Weak: an issue can close with no change |
| Low base plus success fee | Plan fee stays; each verified outcome adds a fee | Aligns pay with results without making the factory free to run |
| Refund or credit on revert | If a billed outcome is reverted inside the window, credit the fee | Needed if any outcome fee exists |
| Monthly outcome cap | Stop charging (or stop hosted work) after N outcomes | Bounds a surprise bill |
| Hybrid plan + usage + outcome | Plan includes hours and runs; overage is usage; outcome fee is optional | Matches how the factory actually costs money |

Risks:

- Gaming: split one change into many tiny PRs, or merge empty PRs that still
  pass a weak check.
- Disputes: the customer says the merge was theirs, or that a revert was
  unrelated.
- Attribution: two agents, a laptop and a standby, or a person pushing by
  hand can all touch the same PR.
- Size: a one-line fix and a week-long rewrite would cost the same.
- Abuse: a hostile check that always passes, or a repo with no real tests.
- Delay: the revert window means revenue lags the work by days.
- Support load: every credited revert is a billing conversation.

Recommendation: launch on plan plus usage, with the spend cap. Record the
`verified_outcome` meter from the queue ledger from day one, but leave
`billing.outcome` false on every plan. A verified outcome is a merged pull
request whose required checks passed and that was not reverted within
`outcome.revert_window_seconds` (default seven days). After that meter has
run in production long enough to see gaming and dispute rates, a later
change may turn on a hybrid: keep the plan fee, add a success fee from
`outcome.price_usd`, credit a revert inside the window when
`outcome.refund_on_revert` is true, and stop outcome charges at
`outcome.monthly_cap`. Do not bill per closed issue. Do not make outcome
the only charge: idle always-on time still costs a machine.

The outcome meter reads the queue ledger and GitHub merge state. It never
trusts an agent's word that a job succeeded. A pull request of the loop can
hold several changes, and it is reverted once each of them was taken back.

### Checkout and webhooks

Checkout is Stripe Checkout for a plan, an interval, a seat count, or a
credit pack. An account has one customer at Stripe, made before its first
checkout, and buys everything with it. Managing a plan is the Stripe Customer Portal. Stripe webhooks
write the entitlement row and credit balance. The success page does not. It
asks for up to two minutes whether the row is there, and offers no plan
meanwhile. A replayed webhook with the same event id changes nothing.

A factory starts only when `entitlement.status` is `active` and the plan's
`hosted_factory` is true, or when Pay as you go has credit or an unpaid
metered balance still under the cap. `past_due` keeps the factory for a
grace window named in `SPOOL_PAST_DUE_GRACE_SECONDS` (default 259200). After
that the standby drains and stops. It does not delete the volume until
`SPOOL_VOLUME_KEEP_SECONDS` (default 604800) have passed.

Usage records flush to Stripe at least every five minutes and at period
end. A flush is idempotent on `(user_id, meter, period, sequence)`.

## Device link

The command line signs in with a device code, the same shape GitHub and
others use. The person opens a page, confirms a short code, and the CLI
stores a device token. The token is shown once, kept in the Spool home, and
never printed again.

1. The CLI asks the API to start a device login. The answer has a
   `device_code`, a `user_code`, a `verification_uri`, and an `interval`.
2. The person signs in on the website if needed and confirms `user_code`.
3. The CLI polls until the API returns a `device_token` or the code expires.
   If that answer gets lost, the same `device_code` gets the same token again
   for a minute.
4. Linking a factory sends the token, a factory id the CLI creates, and the
   pool hash. The API records the link. It does not receive the vault. The
   factory stays with the account that linked it first, and the API answers
   `taken` to every other one. Each folder with a `pool.json` is a factory
   with an id of its own, so say `spool cloud link` in each that you want there.
   It keeps the id when you rename or move the folder. A copy gets another one.
   While a [kept command](queue.md#keep-it-running) runs in a linked one, the
   lease gets what the [other computer](#heartbeat-lease-handoff) needs: the jobs
   with their source files, their runs and the answers of agents. Of a factory
   that you did not link the site hears nothing. `spool cloud unlink` deletes all
   of it there.
5. Status reports the user, the entitlement, whether this factory is linked,
   who holds the lease, and the last heartbeat.

Default API origin: `https://spoolsf.com`. Tests and a local site set
`SPOOL_CLOUD_URL`.

Device routes (JSON, `Authorization: Bearer` after login):

| Method | Path | Who | Result |
| --- | --- | --- | --- |
| `POST` | `/api/cloud/device` | anyone | start a device login |
| `POST` | `/api/cloud/device/token` | anyone, with `device_code` | `authorization_pending`, `expired`, or a token |
| `POST` | `/api/cloud/device/confirm` | session cookie | bind `user_code` to the signed-in user |
| `POST` | `/api/cloud/link` | device token | link `factory_id` to the user. A new one begins empty |
| `POST` | `/api/cloud/unlink` | device token or session cookie | drop one factory with all that the site and the cloud lease keep of it. Its meters stay for the bill |
| `POST` | `/api/cloud/logout` | device token | end this token |
| `GET` | `/api/cloud/status` | device token | user, entitlement, link, lease |
| `POST` | `/api/cloud/heartbeat` | device token | refresh this host's beat |
| `POST` | `/api/cloud/lease` | device token | claim or renew the writer lease |
| `POST` | `/api/cloud/writer` | device token | pass a beat or checkpoint to the cloud lease |
| `POST` | `/api/cloud/checkpoint` | device token | store an allowlisted checkpoint |
| `GET` | `/api/billing/usage` | session cookie | live meters, cap, projection |
| `POST` | `/api/billing/checkout` | session cookie | Checkout URL for a plan or pack |
| `POST` | `/api/billing/portal` | session cookie | Customer Portal URL |
| `POST` | `/api/billing/webhook` | Stripe signature | entitlement, credit, meter ack |
| `POST` | `/api/billing/cap` | session cookie | set the hard spend cap: `cap_usd` in whole dollars, or `null` for that of the plan |

A device token is bound to one user and one installation id. Copying a
laptop's remote pairing book to the standby is refused: the standby gets its
own grant, with installation id, scope, epoch, expiry and revocation, as
issue 563 requires.

## Heartbeat, lease, handoff

Two hosts may be linked: `laptop` and `standby`. Only one holds the writer
lease. The lease has a monotonic `epoch`. A write to the queue ledger names
the epoch it believes. A stale epoch is refused, so a laptop that wakes after
failover cannot open a second pull request for the same job. Each computer
sends an ID with its beat, so a second one in the same role is refused until
the first is quiet, and then begins a new epoch.

Timing, all in seconds, overridable only in tests:

| Name | Default | Meaning |
| --- | --- | --- |
| Beat | 5 | How often the primary posts a heartbeat |
| Trust | 20 | Without an answer for this long, the holder starts no job and no further call |
| Offline | 25 | The holder is gone; the other one may claim |
| Failover budget | 30 | Issue 563's number, from last laptop beat to standby dispatch |
| Last words | 60 | What the holder that left had under way counts as over, and is asked for again |
| Over | 80 | The holder that left ends the calls that still run there, 5 before the other one can ask again |
| Back | 30 | A laptop that is there for this long gets its work back |

A brief blip does not move the lease. After `Offline`, the standby claims
`epoch + 1`, loads the last checkpoint, and dispatches. A laptop whose work
a person stopped is not replaced. Jobs that
were running on the laptop either finished, left a confirmed checkpoint, or
resume as a new attempt of the same job id. The ledger records the attempt.
The same job id is not started twice for the same epoch.

The holder that left ends its calls only when the lease says that the other
one took over. Until then it waits for that answer, which comes back with its
network. A lease that the standby keeps can be out of reach while the agents
of the laptop still work. There the laptop ends them without an answer, if the
standby was there with the last one. A laptop that is back within these 80
seconds ends nothing. While the standby hears it, it asks for none of that
again before it gives the queue back.

When the laptop returns it sends heartbeats again, waits until the standby
confirms a checkpoint, then claims `epoch + 1`. The standby starts nothing
more once it hears of the laptop, and confirms when the calls it had open
are over. Neither host dispatches without the lease.

The checkpoint is the allowlisted export already used for a standby: queue
jobs, receipts, run records, plans. Pairing books, vault files, auth, config,
push and chat state stay out.

## Always-on runtime

For each entitled factory the control plane ensures one Cloudflare
Container:

- image: the released Linux Spool build
- disk: factory home, mode 0700
- process: the brain loop, which heartbeats, holds or waits for the lease,
  and runs queue work and improve only while it holds the lease
- secrets: injected at boot from the encrypted grant store, never written to
  the image, the disk in plain text, or a log

The container stays started while the plan is active, so failover does not
wait on a cold boot. A connected Mac may hold the lease while it is online.
When that Mac goes quiet, the hosted brain takes the lease within 30
seconds. Starting a stopped container is part of that budget; the lease
still refuses a second writer.

The control queue autoscales containers from entitled demand: one brain per
hosted factory, a pool of warm capacity named by `SPOOL_WARM_MACHINES`
(default 0). Idle shutdown never races a lease claim: a claim starts the
container first, then grants the epoch.

The lease itself is the Worker in `cloudflare/`. `cloudflare/wrangler.toml`
binds one Durable Object per factory. Deploy reads `CLOUDFLARE_ACCOUNT_ID`
and `CLOUDFLARE_API_TOKEN` from the environment, and the Worker refuses a
request that does not carry `SPOOL_LEASE_TOKEN`:

```sh
cd cloudflare
npx wrangler secret put SPOOL_LEASE_TOKEN
npx wrangler deploy
```

The brain is `spool service`, the same program on both sides. `spool cloud
standby URL` gives the factory a name and keeps the address and the token in
the Spool home, because a service that starts with the system has no
variables. With `--for NAME` a second computer joins as the standby. Each side
then beats every 5 seconds, and [takes turns](three-macs.md#let-that-happen-by-itself)
with the commands that work on the queue. Two computers that reach each other over SSH
need no Worker for this: the standby can keep the lease itself, by the same rules.
Without any of that, a computer that
is signed in with `spool cloud login` is the laptop of its factory. It asks the
site, which passes each question to the lease, so it needs no token of the lease.
`SPOOL_LEASE_URL` and `SPOOL_LEASE_TOKEN` talk to the Worker directly for one
run. The `spool lease` commands ask the same lease, and only that lease
decides then, by its own clock. While it does not answer, they start nothing.

The lease keeps the checkpoint of its holder in parts, one for each job, run and
plan, so only what changed is sent. It takes no other part, such as a vault, and
none from a computer that does not hold the lease. It keeps up to 200 MB of one
factory, and `spool service status` says so when there is more. Containers need
the Workers Paid plan; the lease Worker does not.

Provider keys the person allowed are stored as ciphertext. The laptop vault
is not uploaded. The person adds a cloud grant for each key the standby may
use, naming the same hosts the vault already allows. The standby unwraps a
grant only in memory, only for that user, only on that machine.

The architecture has no artificial concurrency cap. A plan's included
numbers are billing defaults, not a ceiling the scheduler is built around.
The factory widens parallelism until a connected pool's remaining usage, a
spend cap the customer set, or a real provider or machine limit stops it.
Rate limits still protect the API itself: device-login starts, heartbeat
floods, checkpoint size. Those are abuse limits, not a product throttle on
how much work an org may run.

## Verified results as the training signal

Every hosted job writes an outcome the factory already knows how to check:
the project's check passed or failed, the pull request merged or closed, a
later commit reverted it. That record is the training signal. Routing
weights and prompt packs on the hosted factory update from those outcomes
without a person labeling them. Several attempts may run in parallel, each
in its own worktree; only a verified result is kept.

The north-star numbers are throughput and verified results per hour, the
same measure [analytics](analytics.md) already uses locally. The account
page, the live factory view and `GET /api/cloud/status` show both, live. A
change that makes verified results per hour worse does not ship.

This loop stays inside one user's factory. One customer's outcomes do not
train another customer's routing.

## Unconstrained throughput

People and orgs will bring large included allowances and spend them fast.
The design does not invent a small ceiling to make the first version easy.
One org may run thousands of concurrent agent sessions across every
connected provider. The scheduler, queue, worktree and sandbox fleet, merge
pipeline and CI are built to keep up.

The merge queue must not become the bottleneck. Ready changes share one
check run while the next ones are written, the same batching
[improve](improve.md) already uses. Speculative merges test a change
together with what is about to land. Checks shard by the files a change
touches, so unrelated work does not wait on one machine. A failed batch
bisects; it does not rerun every change alone from the start.

The factory automatically widens parallelism while pools still have
remaining usage and machines still have room. It narrows only when a real
limit appears: a plan window, a spend cap, disk, or a provider refusal.

## Scale and load

Day one is multi-tenant:

- Per-user isolation of rows, volumes, machines, grants and logs.
- Stateless API instances behind Vercel; no sticky session beyond the cookie
  lookup in Postgres.
- A control queue so machine lifecycle is not done inside a webhook.
- Autoscaling of the worktree and sandbox fleet, and idle shutdown of a
  factory whose laptop holds the lease.
- Billing defaults and customer spend caps, enforced server-side. No
  architecture cap on concurrent sessions.
- Metering into Stripe, as above.
- Observability: JSON logs with `request_id`, `user_id` and `factory_id`,
  never a token or key; metrics for heartbeat lag, lease claims, failover
  seconds, meter flush errors, throughput, and verified results per hour;
  error tracking through `SENTRY_DSN` when that env is set.

Load-test target, before public signup: 1,000 tenants heartbeating every 5
seconds, 100 lease failovers at once, one org driving 2,000 concurrent
session starts against stand-in providers, p99 of
`POST /api/cloud/heartbeat` under 200 ms, merge-queue wait not growing
without bound while checks stay sharded, and every failover still inside 30
seconds with zero duplicate job ids in the ledger. The test uses fake
clocks and a local stand-in, not a real Stripe, Cloudflare or provider account.

## Security floor

- One user cannot read another user's rows, volume, machine or grants.
- Session ids and device tokens are stored hashed. A stolen database dump
  does not yield a live cookie.
- Secrets at rest use a key from `SPOOL_CLOUD_KMS_KEY`. Ciphertext without
  that key is useless. The key is not in the repository.
- Only allowed scopes travel: GitHub App permissions the person installed,
  and vault host allowlists they already set.
- Logs, checkpoints and status output carry names and ids, never key values,
  cookies or tokens.
- Tests use a temporary folder, a fake clock and a local HTTP stand-in. They
  use no real account and no network beyond localhost.

## Environment the owner provides

Nothing below belongs in git.

| Variable | Used by |
| --- | --- |
| `DATABASE_URL` | Supabase pooled Postgres URL. Any other Postgres works too |
| `DATABASE_CA` | the certificate to trust, as text, where the database has an authority of its own. Supabase does: **Download certificate** in its database settings |
| `GITHUB_CLIENT_ID` | GitHub OAuth app |
| `GITHUB_CLIENT_SECRET` | GitHub OAuth app |
| `SESSION_SECRET` | mixed into session hashing |
| `STRIPE_SECRET_KEY` | Checkout, Portal, meters |
| `STRIPE_WEBHOOK_SECRET` | Stripe webhook signatures |
| `SPOOL_CLOUD_CHECKOUT` | who may buy a plan: `open` for everybody, or GitHub user IDs such as `1234, 5678` (`id` at `https://api.github.com/users/NAME`). Missing or empty, nobody can, and the account page shows where to ask |
| `STRIPE_PRICE_PRO_MONTHLY` | Pro monthly price id |
| `STRIPE_PRICE_PRO_ANNUAL` | Pro annual price id |
| `STRIPE_PRICE_TEAM_MONTHLY` | Team monthly seat price id |
| `STRIPE_PRICE_TEAM_ANNUAL` | Team annual seat price id |
| `STRIPE_PRICE_HOSTED_FACTORY_HOUR` | metered hour price id |
| `STRIPE_PRICE_AGENT_RUN` | metered run price id |
| `STRIPE_PRICE_COMPUTE_MINUTE` | metered minute price id |
| `STRIPE_METER_HOSTED_FACTORY_HOUR` | Stripe meter id |
| `STRIPE_METER_AGENT_RUN` | Stripe meter id |
| `STRIPE_METER_COMPUTE_MINUTE` | Stripe meter id |
| `STRIPE_PRICE_VERIFIED_OUTCOME` | metered outcome price id, unused while outcome billing is off |
| `STRIPE_METER_VERIFIED_OUTCOME` | Stripe meter id for verified outcomes |
| `STRIPE_PRICE_CREDIT_20` | $20 credit pack |
| `STRIPE_PRICE_CREDIT_50` | $50 credit pack |
| `STRIPE_PRICE_CREDIT_100` | $100 credit pack |
| `SPOOL_PAST_DUE_GRACE_SECONDS` | optional, default 259200 |
| `SPOOL_VOLUME_KEEP_SECONDS` | optional, default 604800 |
| `SPOOL_IDLE_STOP_SECONDS` | optional, default 600 |
| `SPOOL_WARM_MACHINES` | optional, default 0 |
| `CLOUDFLARE_API_TOKEN` | create and stop factory containers |
| `CLOUDFLARE_ACCOUNT_ID` | Cloudflare account that holds those containers |
| `SUPABASE_URL` | Supabase project URL |
| `SUPABASE_SERVICE_ROLE_KEY` | server-side database access; never sent to a browser |
| `SPOOL_CLOUD_KMS_KEY` | 32-byte key, base64, wraps per-user grant keys |
| `SPOOL_CLOUD_URL` | CLI and standby; default `https://spoolsf.com` |
| `SENTRY_DSN` | optional error tracking |

If sign-in says that it is unavailable, the log of that function names why the database
did not answer: `28P01` is a wrong password, `SELF_SIGNED_CERT_IN_CHAIN` a missing
`DATABASE_CA`, `ENOTFOUND` a wrong address, and `time` no answer within 8 seconds.

Also needed, outside env vars: a GitHub OAuth app with callback
`https://spoolsf.com/api/auth/callback`, a GitHub App for repository access
the person installs, a Stripe account with webhook
`https://spoolsf.com/api/billing/webhook` and the prices and meters named
above, a Supabase project, a Cloudflare account with Containers, and Vercel
env vars on the spoolsf.com project.

## What this page does not do

It does not open signup, take a payment, or start a machine. Those land as
separate changes against this contract. Until they do, hosted continuity
stays the private beta described in [jobs for agents elsewhere](hosted.md).
The public pricing page reads `site/pricing.json` and lives at `/pricing`
once that change lands.

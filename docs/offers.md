# Use a free reset before it expires

Spool can move useful work toward an expiring Claude allowance. The
expiration and boost change the order of eligible work. The normal
collector still determines how much is available. A displayed multiplier
never multiplies the local budget.

## Read the offer

Start with a [Claude Code subscription collector](providers.md#claude-code-with-a-weekly-plan)
and the `claude-week` window. On macOS use the signed-in Claude Usage page
in Chrome and the [native reader](browser.md). The first command below
reads cached evidence. The second can open a dedicated Usage window.

```sh
spool offers
spool offers --refresh --open-usage
```

The [browser extension](browser.md) can capture the offer when configured
with `"offers":true`. It cannot press a control. Check `state`, `offer`,
the measurement time, the normal reset and the separate offer deadline.
A stale or unmatched offer has no effect on scheduling. Match the signed-in
account on both surfaces yourself. Spool compares the reported weekly
percentage and period. Matching numbers alone cannot prove identity.

## Authorize a one-time redemption

This live command may use a free reset on the signed-in account. Run it
only when you intend to redeem. Read the [provider's reset terms](https://support.claude.com/en/articles/17007452-what-is-a-limit-reset)
and the actual offer first.

```sh
spool offers --refresh --open-usage --all-in --redeem-free
```

The reader needs a recognized, enabled **Reset for free** control for the
weekly period. It checks the exact displayed deadline again before acting.

- The week must be exhausted, or partly used with at most 30 minutes
  until the offer expires. At least 26 seconds must remain.
- If the normal reset is within five minutes and occurs before the offer
  expires, Spool waits for it. An unused week stays untouched.
- The native view and a recent independent Claude Code reading must agree.
  Two eligible native readings at least 30 seconds apart must cover the
  same reset and offer. There must be no pending Claude dispatch.
- The first eligible observation is `confirming`. A subsequent refresh can
  reach `ready`. The authorization flags must be present on the call that
  redeems. A control change or an ambiguous dialog stops the action.

## Confirm the balance

Spool records a one-time claim in `.spool/offers/claude-week-<expiry>.json`
before interacting with the service. Keep the receipt. A lost response
requires review. Do not delete the file to try again. Claude dispatch can
pause for 90 seconds while the outcome is uncertain.

```sh
spool offers --refresh
spool usage --refresh --table
```

A submitted action alone gives no new units. For an early return in the
same period, the collector needs two independent readings. A qualifying
post-claim reading must be higher than the saved baseline, at least 95%
remaining and within one hour. Each covered meter needs its own original
period and evidence. Local debits remain withheld. A recognized holiday
offer can cover `claude-short` and `fable` as well as `claude-week`.
Separate Duet windows remain independent.

For organization grants see [promotional credit accounting](promotions.md).
For approved subscription recovery outside an offer see [usage](usage.md#confirm-returned-subscription-capacity).

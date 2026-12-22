# Overlapping API credit grants

The [background Chrome reader](browser.md) and [focused macOS reader](usage.md) can process several grant rows on one organization’s billing dashboard. A reading describes the remaining fraction of **one eligible grant** and its actual expiry. OpenAI and Anthropic each use their own observed window. Keep API grants separate from subscription usage meters.

[OpenAI’s linked API credits](https://developers.openai.com/api/docs/guides/chatgpt-api-credits) and [Anthropic’s subscriber API credits](https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers) can expire at a subscription billing boundary. A plan change can affect the next award. Spool never calculates an award from the plan name, an invoice, a cost report or the calendar.

## Choose the organization and window

For a new pool, include `openai,anthropic` in `spool init --track`. Use only the providers you actually have. The following [Chrome profile](browser.md#add-other-sources) is illustrative. Substitute the exact organization button text, Anthropic grant label and IANA time zone displayed on your dashboards.

```json
{
  "version": 1,
  "timezone": "America/New_York",
  "interval": 2,
  "sources": {
    "openai": {
      "account": "Example Org",
      "windows": {"credit": "openai-grant"}
    },
    "anthropic": {
      "account": "Example Team",
      "grant": "API credit (Ultra)",
      "windows": {"credit": "anthropic-grant"}
    }
  }
}
```

Keep one selected organization per source. The organization label is a cross-check. The reader cannot establish the identity of an API key. Before enabling work, verify that the worker uses the organization shown by the reader. Use a separate pool and browser binding for another organization. When upgrading an existing extension, follow the [re-registration instructions](browser.md) to load the matching reader and native host.

| Source | Eligible rows |
| --- | --- |
| [OpenAI Credit grants](https://platform.openai.com/settings/organization/billing/credit-grants) | A positive remaining balance in the selected organization with state `Active`. The supported table exposes Received, State, Balance and Expires. These fields cannot distinguish a promotional grant from a purchased grant. |
| [Claude Console Billing](https://platform.claude.com/spending/billing) | A positive remaining balance for the exact configured grant name with `API` as an explicit scope. A row labeled only `Batch API` cannot fund a general API worker. |

## How a fresh table becomes a reading

1. Check the organization, table layout, grant labels, balances and dates. A grant must already have been issued. A date without a time stops at midnight at the beginning of that date in the configured zone.
2. Select the earliest eligible positive expiry regardless of table order. Keep explicit zero rows for the same organization and scope as depletion evidence. Ignore elapsed and ineligible rows. A duplicate row, conflicting expiry, impossible balance or ambiguous local time can invalidate the entire reading. Two eligible rows at one deadline are ambiguous even when one has zero remaining.
3. Divide the selected remaining cents by that row’s original cents. Multiply by 10,000 and round down to whole basis points. A tiny first balance that rounds to zero blocks the reading. Only an exact zero in the table can prove depletion.
4. Re-evaluate the complete table on the next observation. If the current grant has expired, the next eligible grant can supply its own observed period. Before expiry the stricter checks below apply.

## Follow a dedicated Chrome window

On macOS, the [native grant reader](browser.md#refresh-organization-grants-on-macos)
can reload a dedicated Chrome window without bringing it forward or
installing the extension. Use **Usage → Grants** or run
`spool browser grants anthropic` or `spool browser grants openai` to
review one mapping. A refresh distinguishes an inactive award from a
failed check. Neither can make credits available. A missing organization
or expected grant name needs review. A monthly award needs fresh evidence
even if the prior award always renewed on the same day.

## Switching grants before expiry

An account-bound reader sends the remaining fraction, deadline and compact fingerprints of the selected row, its scope and any eligible earlier rows with an explicit zero. The scope binds the provider, exact organization label, configured grant label, time zone and window ID. The row additionally binds the issue time, deadline, original amount and applicable API scopes. Changing the remaining balance alone preserves its identity. Spool saves one opaque binding to that row and the exact pool. It keeps no table, organization label, grant name or dollar amounts in the usage ledger.

A switch requires all of the following.

- A previous scoped reading identified the grant in this same pool and window. An older reader’s percentage alone cannot establish its identity.
- A complete reading no more than 30 seconds old shows the exact old row at zero and a different eligible positive row with a later deadline. Both observations refer to the same account scope. The new sample must follow the prior reading and the last local charge, and arrive before the prior expiry.
- At least one account uses this window, all attached groups and resource aliases use the credit billing class, and there are no unsettled reservations. A collector cannot confirm a switch across a racing charge or replacement reading.

Missing rows, inactive rows, elapsed dates, a changed deadline alone, or a locally exhausted allowance cannot prove that the earlier grant reached zero. The background reader withdraws conflicting readings while preserving local charges. A same-grant observation can only reduce the spendable fraction. A confirmed switch starts with the next grant’s own fraction and preserves cumulative group spend, group limits, other windows and cooldowns.

The JSON report from `spool usage` includes `grant_rollover.depleted_reset_at` and `grant_rollover.observed_at` on the affected window after a confirmed early switch. Those timestamps describe local evidence. They are independent of subscription recovery and cannot establish the order in which the provider will debit future work.

For example, suppose $12.35 of a $30 grant remains until January 15 and all $100 of another grant remains until February 1. The reader reports 4,116 basis points with the January 15 deadline. Once the first row is exhausted or expired, a new table can identify the February grant. No credit is carried forward. The reader does not add percentages, combine dollar amounts, choose which balance the provider debits or predict a renewal.

## Verify a reading

Use `spool usage --table` to compare the reported percentage and expiry with the selected row. The configured window limit determines how many local units can be scheduled. That conversion cannot establish the dollar cost of a future model call.

A missing, ambiguous or exhausted table supplies no capacity. With the registered Chrome host, an unreliable sample withdraws only the windows bound to that source. A standalone focused read exits without producing an observation. If the host is unreachable, an earlier sample can remain usable until its freshness deadline or expiry. Both readers reject detected pagination, missing rows and incomplete tables. The focused reader requires every row in view. The Chrome projection accepts at most 32 rows and 8 KiB of table data. A browser cannot confirm unseen grants.

**Billing controls remain with the provider.** [OpenAI](https://help.openai.com/en/articles/20001626-api-credits-benefit-for-eligible-chatgpt-subscriptions) and [Anthropic](https://support.claude.com/en/articles/8977456-how-do-i-pay-for-my-claude-api-usage) describe how eligible benefits are spent ahead of purchased credits. Requests may continue against other balances, automatic recharges or invoice arrangements. Configure spending limits with the provider before authorizing paid work. The reader never changes those controls.

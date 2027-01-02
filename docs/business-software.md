# A software factory for business software and integrations

Use the coding agents, accounts and computers you already have to build and
maintain software for a small business, an engineering team or an enterprise.
Give each job a goal and a check. Spool finds an agent, checks the result and
keeps a patch with its evidence for review.

These are example projects, not built-in ERP, POS, CRM or email integrations.
Your agents work on your project's own code, tools and checks. Spool does not
supply permissions to customer systems, certify compliance or make business
decisions on your behalf.

## Start with a job that has a clear result

Bring a trusted copy of your repository, an approved pool of agents, a project
test command and synthetic data. Run `spool up spool-demo` with Spool installed
to try [a first proven change](start.md) without an account. Then
[give a job to your own agents](queue.md#your-first-job). Name the files each
job can change, its budget and what will count as done.

A repair should have a check that fails before the change and passes after it.
Keep the check and its expected output outside the agent's writable files
where possible. Review the patch and the evidence before using the result.

## Example projects

| Job | What a project-owned check can prove |
| --- | --- |
| Small business website | A fixture with opening hours and a contact form renders at narrow and wide screen sizes; a fake submission goes only to the test handler. Check keyboard use and review the real layout before publishing. |
| Enterprise resource planning (ERP) | A local fixture maps purchase orders or inventory records into the required schema, rejects missing fields and reconciles quantities and totals against expected values. |
| Point-of-sale (POS) | [Fix a double-counted return offline](../examples/pos-stock/README.md). Spool checks a local script’s fix against synthetic records. It expects two distinct returns and nine mugs in stock even when one return arrives twice. No provider calls, customer data, POS connection or payments. |
| Customer relationship management (CRM) | Import fake contacts into a test copy. Fields map correctly, duplicate records are handled according to the agreed rule and rerunning an import does not make unintended changes. |
| Finance and internal reporting | Given a fixed sample ledger, check a report's totals, dates and treatment of missing records against known results. An authorized person verifies the business rules. |
| Operations and sales workflows | A test work queue assigns a sample request to the intended team and records the status changes. An email template produces a draft from a fake record; it does not send a message. |

Separate the work into small jobs where their changes do not conflict. A shared
integration needs a test of the combined changes too. [Land finished changes
together](queue.md#land-finished-changes-together) and run the
[project checks](checks.md) that the new code can affect.

## Enterprise and government contracting teams

The same pattern is useful for authorized modernization of internal systems:
migration of legacy schemas, report generation, test coverage, accessibility
fixes or a new system interface. Start with a nonproduction copy and approved
synthetic or sanitized fixtures. Confirm the organization permits the exact
agent, execution host, account and data for the job, including any provider
that might receive code or records.

Keep credentials and real customer, employee and regulated records out of
work that does not need them. Review [what the provider sees](providers.md#what-a-provider-sees),
[account limits](all-in.md) and [check sandbox boundaries](sandbox.md#what-stays-outside).
Use organization-approved change control and independent review. For example,
a tested patch and migration report can inform a release decision, but they
do not establish authorization, satisfy an audit or replace an acceptance
test in the intended environment.

Have the system owner review business rules, data changes, external messages
and deployment. Drafting a reply is not permission to send it; testing a
payment integration is not permission to charge a customer. Keep real
transactions, messages and production changes outside the example checks.

[Get Spool](releases.md), [read the setup instructions for agents](../site/llms.txt)
or [give a job to your agents](queue.md).
For implementation and enterprise support, [contact Ashlr](https://spoolsf.com/contact).

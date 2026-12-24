# Resource ontology (proposal)

Design note, not a supported connector list. This note does not change refresh,
routing, access, or release behavior.

The baseline is Spool main `38d4add43b36616176534215a9608ba94ec81456`.

## One inventory, several dimensions

[Integrations](integrations.md) already describes topology and surface discovery.
A catalog entry means a public description exists. An installed program, a
listed connector, an authenticated principal and a verified permission are
different facts. Never turn one into another.

| Dimension | Example | Meaning |
| --- | --- | --- |
| Resource kind | compute, model, agent, skill, plugin, MCP endpoint, connector, CLI, SDK, API, service | What it is |
| Identity | provider, scoped opaque ID, tenant/account/project, instance, surface | Where and under which identity it exists |
| Capability declaration | metadata read, data read, write, execution | What a documented surface offers; not authorization |
| Observation | source, revision, observed time, expiry, coverage, outcome | Evidence of what was actually seen |
| Boundary | provider scope, principal, permitted resource, data classification | What evidence can establish and where it may be shown |

Model provider, product, scoped instance and surface separately. Join only on
verified identity within the same scope; display labels and aliases are not
identities. Store observations separately from declarations and access decisions.
Use opaque scoped identifiers in local inventory; public and cross-team views
must omit identifying metadata unless explicitly authorized.

## Evidence and presentation

Represent discovery as catalog-only, detected, verified metadata, denied,
unavailable or unknown. Freshness (fresh, stale or unknown), coverage
(complete, partial or unknown), and health (healthy, degraded or unknown) are
independent. An incomplete or refused observation never means an empty
account or healthy connector. A stale observation remains historical evidence,
not current access. Preserve conflicting or missing identities. Read evidence
does not establish write authorization. No discovery task changes permissions
or activates a connector.

Resources can show a kind/surface filter and a detail view with provenance,
coverage and last observed time. A catalog-only row must visibly say
“Candidate: no connection verified.” Evidence from one tenant never supplies
another tenant's status. Keep descriptions, private endpoints, raw identifiers,
tokens and user data out of public views. Log the observation's operation class,
scope, time, outcome and provenance without recording contents or credentials.
The CLI and agent-readable documentation use the same sanitized inventory
projection. This proposal adds no live refresh; the existing refresh may start
configured MCP servers and must remain explicit.

## Measure useful outcomes over time

Compute, resources and time are inputs; verified outcomes are the thing to
measure. Keep an allocation observation distinct from authorized use. Record
the scoped resource, interval start/end, units, observed capacity and actual
consumption only when measured, and whether the reading is observed, estimated
or unknown. Keep units (seconds, tokens, dollars by currency, quota windows)
separate; never normalize incompatible units or treat missing cost as zero.
A synthetic outcome receipt links an interval to a check result and provenance
(e.g. revision and check identity), not to private job contents. Compare verified
outcomes per elapsed hour or per observed dollar only within comparable scope,
work class, criteria and time windows. Report failures and unknown costs
explicitly; zero-denominator rates are unknown. Count an outcome once by its
receipt identity and retain revisions. Do not turn capacity or a favorable
metric into permission, scheduling authority or a claim of a completed result.
The map is a descriptive input to human review, not a new allocation engine.

## Candidate metadata integrations

These are candidates for review, not native Spool support, verified connections,
permissions, availability or an instruction to enable anything. Some already
appear as recognition labels; that is not proof of integration.

| Candidate | Proposed metadata boundary / limitation | Official source |
| --- | --- | --- |
| GitHub | Installed app and selected repository metadata, repository-scoped | [Installations](https://docs.github.com/en/rest/apps/installations) |
| Jira Cloud | Project capability metadata; scopes do not override user permissions | [Scopes](https://developer.atlassian.com/cloud/jira/platform/scopes-for-oauth-2-3LO-and-forge-apps/) |
| Microsoft Graph | Tenant and product capability metadata; distinguish delegated and application permissions | [Permissions](https://learn.microsoft.com/graph/permissions-overview) |
| Databricks | Workspace/compute/catalog capability metadata; scope and resource permission both matter | [OAuth](https://docs.databricks.com/aws/en/dev-tools/auth/oauth-m2m) |
| Palantir Foundry | Ontology schema/capability metadata, not object instances; respect resource and marking boundaries | [Ontology permissions](https://www.palantir.com/docs/foundry/object-permissioning/ontology-permissions) |
| Snowflake | Account/catalog capability metadata under the effective role, no SQL or row contents | [REST API context](https://docs.snowflake.com/en/developer-guide/snowflake-rest-api/setting-context) |
| Salesforce | Organization API capability metadata, not CRM records | [OAuth and apps](https://developer.salesforce.com/docs/platform/api-rest/guide/intro-oauth-and-connected-apps.html) |
| ServiceNow | API/schema capability metadata, not incident or attachment contents | [REST API](https://www.servicenow.com/docs/r/api-reference/rest-api-explorer/c_RESTAPI.html) |
| Cloud compute inventory | Resource metadata only; partial inventories are possible | [AWS](https://docs.aws.amazon.com/resource-explorer/latest/userguide/using-search.html), [Azure](https://learn.microsoft.com/en-us/azure/governance/resource-graph/overview), [Google Cloud](https://docs.cloud.google.com/asset-inventory/docs/asset-inventory-overview) |

No live provider access, installation, permission change, dispatch, data export
or write path is proposed. First review the schema and synthetic observations;
qualify each integration separately with an authorized and bounded read-only
fixture before making any support claim.


## Two provider-specific boundary examples (catalog evidence only)

Databricks documents two different MCP namespaces. The built-in `system.ai`
services are Unity Catalog securables reached through Unity Gateway; their
documented path pattern is
`/ai-gateway/mcp-services/<mcp-name>`, with the `ai-gateway` OAuth scope,
gateway grants and policies, plus underlying resource permissions. The
`system.ai.dbsql` service is Beta and requires the account-level Enhanced
Unity Gateway preview; Unity Gateway itself and the Genie One MCP are
generally available. The workspace path family `/api/2.0/mcp/…` is Public
Preview and uses the separate workspace-level Managed MCP Servers preview;
workspace SQL is `/api/2.0/mcp/sql` with the `sql` scope. These workspace
surfaces use underlying resource permissions but do not traverse Unity
Gateway or appear in its tracing tables. Treat them as distinct capability,
scope and provenance records even when both describe SQL. The SQL service
documents read-only and write-capable operations, not a blanket authorization.
Sources: [Databricks-provided MCPs](https://docs.databricks.com/aws/en/agents/mcp-tools/built-in-mcp-services),
[Databricks SQL MCP](https://docs.databricks.com/aws/en/agents/mcp-tools/databricks-sql)
(SQL page dated December 15, 2026). No fallthrough from a blocked gateway to
the workspace surface is proposed.

Foundry Ontology MCP uses the OAuth client of its Developer Console
application. Authorization-code access is on behalf of the consenting
person; client-credentials access represents a separate service user.
Effective access reflects the principal's Foundry permissions and granted
OAuth scopes; restricted applications add resource and operation limits.
Marking restrictions can impose further boundaries even on user-scoped
applications. The Ontology MCP may expose object queries and predefined
actions; listing their names or reading schema does not establish permission
to read object instances or apply actions. An action's read/write
authorizations can add input and output marking constraints, in addition
to existing access and submission criteria; they do not themselves grant
access. Record action-level identity, decision and evidence separately from
the connector's existence. Sources:
[Ontology MCP authentication](https://www.palantir.com/docs/foundry/ontology-mcp/authentication-and-authorization),
[Ontology MCP overview](https://www.palantir.com/docs/foundry/ontology-mcp/overview),
[application restrictions](https://www.palantir.com/docs/foundry/developer-console/application-restrictions),
[action read/write authorizations](https://www.palantir.com/docs/foundry/action-types/read-write-authorizations).

The following entirely invented receipts are examples of inventory semantics,
not real actions, tenant grants, endpoints, or permission probes:

| Fictional boundary | Declared capability | Synthetic observation | Inventory conclusion |
| --- | --- | --- | --- |
| Fictional workspace A / Gateway / principal α / schema metadata | Metadata read, SQL write | Permitted metadata read, one scoped receipt | Read observed only in this fictional scope; write remains unverified |
| Fictional workspace A / workspace MCP / principal α | Metadata read | Scope-denied read; no content | Denied for this surface, not an empty workspace and not evidence about Gateway |
| Fictional Foundry B / restricted app / service user β / predefined action | Write declared | Blocked by application operation restriction; no mutation | Write blocked; no completed outcome, no grant inferred |

Production inventory would preserve separate principal, resource, surface, and
operation identifiers, observation time and receipt provenance. A refusal
must never be converted into a permission, a different-surface retry, or a
completed write. No live provider access, dispatch or connection is authorized
by these design examples.

## Synthetic acceptance

The proposed `tests/fixtures/resource-ontology.json` contains invented examples,
not observed providers, users, scopes or grants. It illustrates distinct tenants,
catalog-only declarations, partial/denied observations and stale evidence.
Acceptance: deterministic projection; no alias-only merge; no permission
promotion; no healthy/empty claim from partial or denied evidence; no cross-tenant
disclosure; no secrets, raw endpoint or content fields; old readers can ignore
new optional fields. This fixture is a design example, not an implementation
or a running test suite.

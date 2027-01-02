# Inactive billing stage, one synthetic owner only

This is reviewed source and an offline fixture, not a deployment entry point.
No public function or existing private preview imports these files. The
existing preview must still refuse `/api/staging/billing/checkout` and
`/api/staging/billing/webhook`. The reserved .invalid origins and
`acct_fixture_*`, `price_fixture_*`, `cs_test_fixture_*` identifiers
intentionally prevent real provider use. Nothing reads process settings,
opens a database connection, issues credentials, calls Stripe or activates an
offer. No metering, portal, spending, runtime, or hosted provisioning route.

## What is here

- `checkout.mjs`: direct Request, existing account session/CSRF helpers with
  injected synthetic session store, exact owner and origin, explicit test mode;
  immutable archived selection, generated intention and idempotency, durable
  reservation before mock, exact binding independent readback before
  bound-unpaid result. No URL, authorization or entitlement result.
- `intent.mjs`, `binding.mjs`, `terms.mjs`, `reference.mjs`: fixed archived
  managed Team two-seat proof; strict approved account/customer/owner and
  version, opaque reference, no fallback. The V1 archived fixture remains a
  versioned reference, not an active product. V2 catalog in tests is inactive.
- `ledger.mjs`, `receipt.mjs`, `ingress.mjs`: same-transaction synthetic
  intent / accepted offer / session binding and scoped receipt; exact raw
  signature, mode, immutable lookup and replay provenance; independent
  acknowledged readback, no auto retry of ambiguous provider or DB result.
  Dedicated staged reducer requires opaque-test-v1; no direct accept, record,
  totals or view methods. No V1 handler changes. The V5c preclaim fix
  classifies no-write domain conflicts only after confirmed transaction.
- `transport.mjs`, `transaction-controller.mjs`, `projection.mjs`: actual
  reviewed transaction-scoped transport interface, controller and exact two
  SQL entitlement methods, no general store/schema-init/network opener.
  Requires trusted wire opener for the dedicated restricted role; no default.
- `receipt.sql`, `intent.sql`: review-only fixture schema, no runtime
  migrations. Review receipt-meter table/method omitted. Original V5c
  native synthetic proof had an additional unused meter table, not claimed
  as part of this candidate. `test/fixture-policies.sql` is exact toy role
  reference with placeholder for independent installer review; not a
  production tenant policy and not run by any test here.

Existing private auth-only preview remains independent; its
`staging/server.mjs` trusted ingress and browser store are not relaxed or
mounted into billing. No current process reads real preview settings here.

## Required source and environment gates before any hosted test

A separate reviewed implementation must supply:

1. **Browser service**, protected exact preview origin and project ID,
   non-production environment, one independently approved GitHub identity,
   exclusive expiry; existing browser staging trusted request proof and
   independently verified app session/CSRF. Exact metadata names follow
   `../README.md`: VERCEL_ENV=preview, SPOOL_STAGING_PROJECT_ID,
   SPOOL_STAGING_ORIGIN, SPOOL_STAGING_GITHUB_ID, SPOOL_STAGING_UNTIL;
   dedicated OAuth client and independent SESSION_SECRET. Do not pass
   process env wholesale. A browser route is not usable until real adapter
   independently proves per-request ingress protection, exact origin/target,
   authenticated identity, current invitation and bounded admission after
   each asynchronous stage. Exact fixture origin checks cannot be changed
   to a wildcard or arbitrary client host. Extra dedicated billing gate,
   mode/test account/archived offer/customer/version and expiry must come
   from separately approved trusted config, not browser fields.
2. **DB separation**: new empty disposable test database, not existing
   public/pilot data or copied production branch. Independent NOLOGIN
   migration owner, nonowner NOSUPERUSER/NOBYPASSRLS role, no membership;
   scope-specific FORCE RLS, exact data/table/column privileges, immutable
   evidence and FK constraints. Separate browser auth-only restricted store
   and billing transaction role; no sessions/users exposure or migration
   privileges in billing. Only exact authenticated owner plus immutable
   account/customer/session/offer binding. Verify dedicated database/host
   and TLS verify-full, transaction/session identity, no unauthorized
   schema/role access, independent replay reads and ambiguous commit hold.
   Do not add meter/cap/factory/grant/device/lease access. No SQL run here.
3. **Test provider**: dedicated approved sandbox account/mode/livemode false,
   exact active recurring price (reviewed shape $39 USD per-seat/month,
   licensed, exclusive tax), authenticated owner -> approved test customer ->
   immutable terms/digest/version. No fixture-prefix substitution to accept
   arbitrary live IDs; actual provider adapter and scope predicates need
   independent review. Dedicated restricted test-only credentials, no public
   stripeForm or fallback. The real provider response must attest exact
   account/mode/session/price/fixed quantity/managed settings and reference,
   with explicit request and tested returned line semantics. No automatic
   retry after ambiguous creation, no new idempotency key. A real provider
   response is NOT a synthetic attestation. Permit only after durable
   reservation and exact readback. No redirect until verified durable binding;
   a return page never grants entitlement.
4. **Webhook service**: separate exact, webhook-only HTTPS origin/project,
   only signed POST to the exact path. No app browser session/checkout
   routes, no project-wide protection bypass token in URLs, no shared
   production secrets. Dedicated test-mode endpoint signing secret and
   independently pinned account; exact signature bytes, per-request scope,
   false livemode, immutable opaque ref, exact signed event object graph and
   safe replay. No mutation of signed payloads or invented event identity.
   A missing direct-account event account must be resolved by independently
   pinned test account/signing endpoint, never metadata. No real endpoint
   is mounted. Scope-specific role policy must not trust event body claims
   or user-controlled GUC. Independent real test delivery/role checks first.
5. **Activation**: explicitly gated, single invited owner, short expiry,
   one initial test purchase reservation, finite request budget, protected
   preview and dedicated webhook deployment only, no live provider key or
   dataset. Exact protection/DB/provisioning quote/cap approved separately.
   Vercel deployment protection query bypass is project-wide; do not reuse
   on private browser. A dedicated webhook-only deployment avoids broad
   bypass. Provider test session creation and endpoint activation require
   separate exact user approval. Verify genuine test Checkout -> initial
   invoice+subscription -> receipt with actual managed tax, replay,
   rollback, independent nonowner, expiry and cleanup. Production activation
   is a separate decision, not implied by synthetic or test-mode success.

## Source provenance and verification

Base public main fdc207e867062a9aba232d030d434e1b9782e7f2.
At review #1183 open, unassigned, zero comments; its scope is public V1
billing API, deliberately untouched. All nine open PR changed-file inventories
showed no staging/site billing/lib/schema overlap.

This source derives from independently reviewed exact private V5c local
qualification (all phases, TLS/SCRAM, nonowner, real PG lock waits, receipt,
replay and restart; transcript SHA256
f9f8c4a6600dca7f122a4c78017bf5688e646a9f9dc6d19422d4c6e627b4c74d)
and subsequent private app intention proof. Import paths rebased to current
public account/cloud/stripe helpers; those blobs matched reviewed source.
Narrowed public-source candidate excludes old broad transaction store (only
exact entitlement SQL extracted), removes unused meter and direct legacy
accept/read methods, requires explicit opaque scope. These source changes
are not covered by prior native run; native requalification after review.
Original V4 and V5c artifacts preserved. Do not claim hosted readiness.

```sh
node --test staging/billing/test/*.test.mjs staging/server.test.mjs
```

This tests real Request and current public cookie/CSRF/signature helpers,
exact transaction controller with fake wire, prior serialized SQL contract
mock, one reservation, held unknown outcomes and closed boundaries.
Existing protected browser tests remain unchanged. No provider, real
credentials, actual DB/role, deployment or public route activation.

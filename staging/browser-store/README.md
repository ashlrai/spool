# Private preview browser store

This source has no caller outside the synthetic tests. Keep the preview disconnected.
The existing [browser facade](../store.mjs) accepts the ten functions returned by
`previewStore({ enabled: true, scope, invitationId, now, query })`. Missing, extra or
disabled settings return `null`. There is no listener, secret lookup, driver or default connection.

- Supply the same four scope fields as [the preview](../README.md#restricted-browser-store).
  Use a fresh, nonsecret 32-character lowercase hexadecimal invitation ID and empty private
  storage for every invitation, even when all four fields repeat. Keep the tuple immutable.
  A withdrawal sets `revoked_at` and retires that generation permanently.
- `now()` supplies the server's trusted millisecond clock. `query(text, values)` is one
  bound function returning an array of rows from one parameterized PostgreSQL statement.
  It must reject on any error, bound queue time and execution, and never replay uncertain
  writes. Return integers as numbers and bigint seconds as canonical decimal strings or
  safe integers. Keep parameters and returned rows out of logs.
- The database owner supplies a separate private database outside this process.
  [contract.sql](contract.sql) describes the five relations. Runtime code never reads
  or executes the file. The only runtime login is `spool_preview_browser`. It must be
  a nonowner with no membership, inheritance, bypass, temporary objects or creation rights.
  Its access is limited to catalog checks, schema usage and the following data operations.

| Relation | Required operations |
| --- | --- |
| invitation | Read the single provisioned row |
| owner_profile | Read, insert and update only login and name |
| oauth_states, sessions | Read, insert and delete |
| rate_limits | Read, insert and update only the digest, window and count |

Each statement checks role and scope again. Only session deletion can run after
withdrawal or expiry so a callback can undo issuance. State consumption is a single
delete with a returning clause. A verifier is usable for at most ten minutes. New issuance
clears expired rows of its kind. Retire the remaining data with the invitation.
The existing handler owns cookies and CSRF. The store receives the hash of the session token.

The four route counters use the trusted normalized address and whole minute supplied by
the handler. Only the digest for this invitation and minute is saved. At 31 every route
is already over its limit. Each invitation has at most 4,096 slots. Exhaustion, a lost
race for the same free slot or disagreement about the minute fails closed. No current
bucket is evicted. The handler retains its 20 or 30 attempt thresholds and Retry-After.

## Offline check

```sh
node --test staging/browser-store/postgres.test.mjs
```

The in-memory SQLite fixture uses simulated PostgreSQL catalogs, clock and privileges.
It runs the existing handler with canned responses. It cannot verify PostgreSQL parsing,
concurrent locks, isolation or real permissions. A separate local disposable PostgreSQL 17.11 review of this exact runtime and
contract passed synthetic TLS/SCRAM and nonowner role controls, simultaneous
limiter and state-consumption locks, rollback, database-clock expiry, session
readback and an unchanged five-relation digest across a clean restart. Committed
invitation withdrawal blocked later use and allowed narrow session cleanup.
This is local qualification only, not a hosted database or production proof.
Each statement reads the invitation at its PostgreSQL snapshot; a write already
in flight before concurrent withdrawal can still commit. Later statements cannot
use the revoked invitation. Do not claim atomic cancellation of in-flight writes.
Before integration, independently verify the deployed identity and effective
privileges (including public and inherited access), safe search path, transport,
and protected ingress. A successful readiness check alone cannot certify them.

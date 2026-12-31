# Private Spool Cloud preview

This is a source-only request handler for one invited GitHub account. It has no listener,
deployment entry point, public alias, database driver configuration or default transport.
The public site does not import it. Keep deployment on hold until the ingress and restricted
store described below have independent evidence.

The only page is `GET /account`. It shows the GitHub login, the local end time and a
button to sign out of this browser. It loads no external assets. Only these five API paths
reach `site/lib/staging.mjs`.

| Method | Path | Result |
| --- | --- | --- |
| GET | `/api/auth/github` | Begin GitHub sign-in for this origin |
| GET | `/api/auth/callback` | Return to the account page |
| GET | `/api/auth/session` | Login and invitation expiry |
| GET | `/api/account` | The same fields plus a CSRF value |
| POST | `/api/auth/signout` | End this session with the exact origin and a JSON body containing only `csrf` |

There is no static directory, device login, general bearer access, catalog, checkout,
repository link or hosted worker route. The public account page is never served here.

## What a separate adapter must supply

`stagingServer({ env, verifyIngress, store, fetcher, now })` returns an async function from
a Web Request to a Web Response. Only the millisecond clock `now` is optional. The handler
returns 503 when required configuration is unavailable. It never reads the process environment
to fill gaps. Every response is private and uncached.

Pass exactly these eight string settings as own data properties. Use only dedicated preview values.

| Setting | Required value |
| --- | --- |
| `VERCEL_ENV` | `preview` |
| `SPOOL_STAGING_PROJECT_ID` | The reviewed staging project identifier |
| `SPOOL_STAGING_ORIGIN` | One canonical HTTPS deployment origin without a port, path or trailing slash |
| `SPOOL_STAGING_GITHUB_ID` | One positive decimal GitHub ID, without leading zeroes, safe as a JavaScript integer |
| `SPOOL_STAGING_UNTIL` | An exclusive future Unix second, at most ten decimal digits |
| `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` | A separate GitHub application with only the exact preview callback |
| `SESSION_SECRET` | An independent secret of at least 32 characters without whitespace or controls |

The object must reflect withdrawal during requests. Removing the invitation or changing settings
invalidates requests in flight. Keep all other credentials outside the process.

### Trusted ingress

`verifyIngress(request)` must independently establish that protected access was granted for this
specific request. The result must contain the original `request` object, `protected: true`,
`environment: 'preview'`, the pinned `projectId`, the canonical `deploymentOrigin`, and the
original HTTPS `origin`, `method`, raw `target` including the query, and one verified `clientIp`.
Both origins must equal the configured deployment origin. Reject aliases, unprotected access,
direct paths around the ingress, rewrites and ambiguous authority or address information.
Never infer protection or the client address from request headers. The handler discards
incoming forwarding headers and passes only the verified IP and Spool browser cookies onward.

The verifier must be backed by the platform's trusted request context. No such adapter is
included. A matching hostname, an environment flag or the synthetic test verifier cannot
establish protection. Keep the handler disconnected if any part of this evidence is missing.

Only the callback can invoke the injected `fetcher`. It must honor the abort signal, refuse
redirects, send no ambient credentials and limit access to the token exchange and profile read.
Exclude query values, cookies, bodies, provider responses and identity details from logs.

### Restricted browser store

Supply a plain object of bound functions with exactly the operations below. The store must
already be isolated to this project, origin, invitation and expiry. Use fresh state for a new
invitation. The store owner must independently verify its role and storage isolation.

- `ready({ projectId, origin, githubId, until })` must affirm that exact scope with boolean
  `true` through a read-only check. It runs once per accepted request.
- `hitLimit` atomically increments a bucket and returns a positive integer.
- `saveOauth` and `takeOauth` store a short-lived state and consume it once, atomically.
- `userByGithub`, `userById` and `upsertUser` operate on the invited identity only.
- `createSession`, `sessionByHash` and `deleteSession` operate on browser session hashes only.
  Return numeric Unix seconds for `expires_at` and a decimal string for `github_id`.

The method shapes follow the browser operations in `site/lib/store.mjs`. Do not pass
its general store. Its readiness path can create or alter tables. The runtime role must
have no schema ownership, migration rights, raw administration, billing, device, grant,
factory, meter or lease access. The staging facade supplies empty plan and factory inputs
locally and filters the response. A method list alone cannot prove underlying permissions.

## Before adding another sign-in method

Only GitHub works in this handler. The help on `/account` explains which account to
use and where to recover it. The files below are source for a separate trial. Neither
file is served or imported by the handler. They have no transport or credentials.

- `staging/delivery.mjs` asks an injected
  [Supabase Auth client](https://supabase.com/docs/reference/javascript/auth-signinwithotp)
  for one email or SMS code with account creation off. A `code` step only tells the
  page what to show. It proves neither delivery nor ownership. Check the invitation,
  origin, CAPTCHA, resend limits and spending allowance on the server before a send.
  Never log an address, number, token, provider reply or code.
- `staging/email-code.html` is the
  [email template](https://supabase.com/docs/guides/auth/auth-email-passwordless)
  for a sign-in code. Use a separate authenticated sender and
  [SMTP credentials](https://supabase.com/docs/guides/auth/auth-smtp).
  A [phone code](https://supabase.com/docs/guides/auth/phone-login) needs its own
  approved SMS service. Neither is a second factor.

Keep the trial disconnected until all of the following are proven.

1. [Supabase Auth can link identities by email](https://supabase.com/docs/guides/auth/identities).
   A shared Auth user ID, login or email cannot establish which identity just signed in.
   Require proof of the exact issuer, method and immutable subject. Keep Google out of
   the email project if it cannot supply that proof without automatic linking.
2. Linking needs a fresh sign-in to the existing Spool account, proof of the new
   identity and explicit confirmation. Reject an identity owned by another account.
   Keep the same Spool user ID, sessions, plan, grants and factories.
3. For an account with [authenticator verification](https://supabase.com/docs/guides/auth/auth-mfa/totp),
   every method must complete the second step before a Spool session can start.
   Prove backup access, recovery and local and global sign-out before enrollment.
   A delivery code must never remove a factor.

## Offline email and authenticator trial

Only `fixture({ emailAuth, emailInvite })` handles `/api/auth/email` on the reserved
test origin. The ordinary fixture and the preview handler still return 404. Never
connect the fixture to a hosted project. The tests use canned replies and no delivery
transport. The factory supplies a fresh, isolated Auth client for each attempt.

The fixture receives the invitation separately from the client. It names the invited
GitHub ID, issuer, provider, subject, identity ID, verified email and enrolled TOTP
factor ID. The first verified GitHub callback pins the Spool user ID. An address,
a Supabase user ID or an `aal2` token alone cannot authorize a link.

1. Sign in to the invited GitHub account at `/account`, then open the test path.
   Link, pause and restore each need a new simulated GitHub sign-in that began
   within 30 seconds on the current invitation. Each change consumes that proof.
2. Request a test code. Submit it to [verifyOtp](https://supabase.com/docs/reference/javascript/auth-verifyotp).
   Check [the claims](https://supabase.com/docs/reference/javascript/auth-getclaims)
   and the provider record against the invitation before challenging the factor.
   Require exactly one email identity and one verified authenticator. Check the same
   subject, identity, session and factor at `aal2` and confirm the link explicitly.
3. Sign out of GitHub and return to try email. Both codes must pass again.
   The provider session ends before success. The simulation cookie cannot authorize
   a Spool request. End the simulation to clear it.
4. To pause email, sign in to GitHub again, return and choose **Pause email sign-in**.
   The previous factor and any outstanding form or result lose their authority.
   GitHub access, plan, devices, factories and repository grants stay unchanged.
5. For recovery, the test operator must independently verify a different factor on
   the same identity. Only the harness can call `approveReplacement` with the new
   invitation. No browser request can select a factor or approve it. Sign in to
   GitHub again after approval, verify both codes and confirm recovery. If there is
   no independently verified replacement, leave email paused.

This exercises one owner in memory. A new owner session can discard an abandoned
form without resuming it. Discard the fixture to forget all associations.

## Before a hosted pilot

- Use a separate [protected deployment](https://vercel.com/docs/deployment-protection)
  and Supabase project. Verify every ingress path, the restricted store and exact
  origin described above. Keep self-signup off. Prove fresh owner authentication
  independently of OAuth redirects, which can reuse an existing provider session.
  Enforce unique identity ownership and atomic revocation in persistent storage.
  Recheck the [current provider session](https://supabase.com/docs/guides/auth/sessions)
  and grant before issuance. Test account-wide MFA, backup access, total factor loss
  and both local and global sign-out. The existing GitHub callback has no managed
  MFA session. Never let it bypass a required second factor.
- For [SendGrid SMTP](https://www.twilio.com/docs/sendgrid/for-developers/sending-email/integrating-with-the-smtp-api)
  use a dedicated authenticated subdomain, aligned SPF, DKIM and DMARC, a verified
  sender and a new mail-send-only key. Set `smtp.sendgrid.net`, port 587, STARTTLS,
  username `apikey` and the key as the password. Use the code template above.
- For phone sign-in use an isolated Twilio subaccount with its Account SID, Auth
  Token and [Verify Service](https://www.twilio.com/docs/verify/api/service) SID.
  Confirm E.164 formatting, consent, sender registrations, allowed countries,
  fraud controls, quotas, per-recipient limits and a hard spending limit before
  delivery. Never reuse keys from other applications. [Test phone numbers](https://supabase.com/docs/guides/auth/testing-auth-flows)
  can simulate phone sign-in. Phone MFA sends real texts and is a
  [paid add-on outside Spend Cap](https://supabase.com/docs/guides/platform/manage-your-usage/advanced-mfa-phone).
  Keep it off and use an authenticator app.
- Keep [Google](https://supabase.com/docs/guides/auth/social-sign-in/auth-google)
  separate until automatic linking, recovery and factor administration are isolated.
  Use a dedicated web client, test users and only `openid email profile`. Register the
  exact `https://<project>.supabase.co/auth/v1/callback` with Google. Allowlist one
  exact protected application return in Supabase, separate from the GitHub callback.
  Verify state, PKCE, nonce, issuer, audience and the immutable
  [Google subject](https://developers.google.com/identity/openid-connect/openid-connect).
  No such return route or hosted service is included here.

## Local checks

Run with Node 22.13 or newer and the repository's existing desktop Playwright installation.

```sh
node --test staging/server.test.mjs staging/browser.test.mjs
```

The server tests bind an ephemeral loopback socket for HTTP framing. The offline browser
uses a reserved synthetic origin. The fixture simulates the authorization return and both
provider responses in memory. Only the HTTP test sends actual 303 responses over a socket.
Never serve the fixture, test files, repository root or public site as a preview directory.

/** Test-only. No network transport or credentials are loaded here. */
import assert from 'node:assert/strict'
import { memoryStore } from '../site/lib/store.mjs'
import { emailPath, emailTrial } from './email-trial.mjs'
import { stagingServer } from './server.mjs'

export const origin = 'https://pilot.example.invalid'
export const start = '/api/auth/github', callback = '/api/auth/callback', session = '/api/auth/session'
export const account = '/api/account', signout = '/api/auth/signout'
export const first = 1_900_000_000
export const pair = (reply, name) => reply.headers.getSetCookie()
  .find(value => value.startsWith(name + '='))?.split(';')[0]

export function fixture({ emailAuth, clock = { ms: first * 1000 } } = {}) {
  const now = () => Math.floor(clock.ms / 1000)
  const startTime = now(), until = startTime + 90
  const person = { id: 42, login: 'invited' }
  const env = {
    VERCEL_ENV: 'preview', SPOOL_STAGING_PROJECT_ID: 'synthetic-project',
    SPOOL_STAGING_ORIGIN: origin, SPOOL_STAGING_GITHUB_ID: '42', SPOOL_STAGING_UNTIL: String(until),
    GITHUB_CLIENT_ID: 'synthetic-app', GITHUB_CLIENT_SECRET: 'synthetic-client', SESSION_SECRET: 's'.repeat(40),
  }
  const records = memoryStore(), events = [], calls = [], proofs = new WeakMap()
  const store = {
    async ready(scope) {
      events.push('ready')
      assert.deepEqual(scope, { projectId: 'synthetic-project', origin, githubId: '42', until })
      return true
    },
  }
  for (const name of ['hitLimit', 'saveOauth', 'takeOauth', 'userByGithub', 'userById', 'upsertUser',
    'createSession', 'sessionByHash', 'deleteSession']) {
    store[name] = (...args) => {
      events.push(name)
      return records[name](...args)
    }
  }
  const options = {
    env, store, now: () => clock.ms, verifyIngress: request => proofs.get(request),
    async fetcher(url, init) {
      calls.push(url)
      assert.equal(init.redirect, 'error')
      assert.equal(init.credentials, 'omit')
      if (url === 'https://github.com/login/oauth/access_token') {
        assert.equal(init.method, 'POST')
        const body = JSON.parse(init.body)
        assert.equal(body.redirect_uri, origin + callback)
        assert.equal(body.code, 'synthetic')
        assert.ok(body.code_verifier)
        return Response.json({ access_token: 'synthetic' })
      }
      assert.equal(url, 'https://api.github.com/user')
      assert.equal(init.headers.Authorization, 'Bearer synthetic')
      return Response.json(person)
    },
  }
  const handle = stagingServer(options)
  // Only the opt-in offline harness handles this form. The real preview keeps
  // rejecting the path, even when given the very same fixture settings.
  const snapshot = { ...env }
  const active = () => now() >= startTime && now() < until && Object.keys(snapshot).every(k => env[k] === snapshot[k])
  const trial = typeof emailAuth === 'function' && emailTrial({
    emailAuth, now, until, active,
    async identify(request) {
      const response = await ask(account, { headers: request.headers })
      if (!active() || ![200, 401].includes(response.status)) throw new Error('Invitation ended')
      const owner = (await records.userByGithub('42'))?.user_id
      const csrf = response.ok ? (await response.json()).csrf : null
      if (response.ok && (!csrf || !owner)) throw new Error('Missing test account')
      return { owner, csrf }
    },
  })
  function ask(target, init, changes) {
    const request = new Request(origin + target, init)
    if (trial && target === emailPath && changes === undefined) return trial(request)
    proofs.set(request, {
      request, protected: true, environment: 'preview', projectId: 'synthetic-project',
      deploymentOrigin: origin, origin, target, method: request.method, clientIp: '192.0.2.1', ...changes,
    })
    return handle(request)
  }
  async function begin() {
    const reply = await ask(start)
    assert.equal(reply.status, 303)
    const redirect = new URL(reply.headers.get('location'))
    assert.equal(redirect.origin + redirect.pathname, 'https://github.com/login/oauth/authorize')
    assert.equal(redirect.searchParams.get('redirect_uri'), origin + callback)
    assert.equal(redirect.searchParams.get('scope'), 'read:user')
    assert.equal(redirect.searchParams.get('code_challenge_method'), 'S256')
    const state = redirect.searchParams.get('state')
    assert.ok(state)
    const headers = { cookie: pair(reply, 'spool_oauth') }
    return (result = 'code=synthetic') => ask(callback + '?state=' + state + '&' + result, { headers })
  }
  async function signIn() {
    const done = await (await begin())()
    assert.equal(done.headers.get('location'), origin + '/account')
    const cookie = pair(done, 'spool_session')
    assert.ok(cookie)
    return { cookie }
  }
  return { options, env, person, store, records, events, calls, clock, ask, handle, begin, signIn }
}

/** Canned results in the shape of the Auth client. Never generate codes or use a transport. */
export function simulatedEmail() {
  const calls = []
  const person = {
    id: 'test-subject', email: 'reader@example.invalid', email_confirmed_at: '2026-01-02T00:00:00Z', is_anonymous: false,
    identities: [{ provider: 'email', user_id: 'test-subject', identity_id: 'test-identity' }],
    factors: [{ id: 'test-factor', status: 'verified', factor_type: 'totp' }],
  }
  const otp = { method: 'otp', timestamp: first }
  const claims = {
    sub: person.id, iss: 'https://identity.example.invalid/auth/v1', aud: 'authenticated',
    role: 'authenticated', is_anonymous: false, exp: first + 120, iat: first,
  }
  const response = data => ({ data, error: null })
  const refused = { data: null, error: { message: 'private detail' } }
  const provider = { calls, person, claims, attempt: 0 }
  provider.emailAuth = () => {
    const serial = ++provider.attempt
    const session_id = 'test-session-' + serial
    const email = { access_token: 'email-' + serial }, totp = { access_token: 'totp-' + serial }
    const challenge = { id: 'challenge-' + serial, type: 'totp', expires_at: first + 45 }
    const before = { ...claims, session_id, aal: 'aal1', amr: [otp] }
    const after = { ...claims, session_id, aal: 'aal2', amr: [otp, { method: 'totp', timestamp: first }] }
    const client = {
      signInWithOtp(input) {
        calls.push('send')
        assert.deepEqual(input, { email: 'reader@example.invalid', options: { shouldCreateUser: false, captchaToken: 'simulation' } })
        return response({ session: null, user: null })
      },
      verifyOtp(input) {
        calls.push('email')
        return input.email === 'reader@example.invalid' && input.type === 'email' && input.token === '012345'
          ? response({ session: email }) : refused
      },
      getClaims(token) {
        calls.push('claims')
        return response({ claims: token === email.access_token ? before : token === totp.access_token ? after : null })
      },
      getUser(token) {
        calls.push('user')
        return token === email.access_token || token === totp.access_token ? response({ user: person }) : refused
      },
      mfa: {
        challenge({ factorId }) {
          calls.push('challenge')
          return factorId === 'test-factor' ? response(challenge) : refused
        },
        verify({ factorId, challengeId, code }) {
          calls.push('totp')
          return factorId === 'test-factor' && challengeId === challenge.id && code === '065432' ? response(totp) : refused
        },
      },
      signOut({ scope }) { calls.push('out-' + scope); return response(null) },
    }
    Object.assign(provider, { before, after, client, challenge })
    return client
  }
  return provider
}

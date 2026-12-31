import test from 'node:test'
import assert from 'node:assert/strict'
import { handler as github } from '../api/auth/github.mjs'
import { oauthCookie, origin as publicSite, sessionCookie, sha256 } from './cloud.mjs'
import { memoryStore } from './store.mjs'
import { staging } from './staging.mjs'

const origin = 'https://pilot.example.invalid'
const start = '/api/auth/github', callback = '/api/auth/callback', session = '/api/auth/session'
const first = 1_800_000_000
const cookie = (response, name) => response.headers.getSetCookie()
  .find(value => value.startsWith(name + '='))?.split(';')[0]

function pilot() {
  const env = {
    SPOOL_STAGING_ORIGIN: origin, SPOOL_STAGING_GITHUB_ID: '42', SPOOL_STAGING_UNTIL: String(first + 90),
    GITHUB_CLIENT_ID: 'test-client', GITHUB_CLIENT_SECRET: 'test-secret', SESSION_SECRET: 's'.repeat(40),
  }
  const store = memoryStore(), calls = []
  const person = { id: 42, login: 'synthetic' }
  const clock = { seconds: first }
  const options = {
    env, store, now: () => clock.seconds * 1000,
    fetcher: async (url, init) => {
      calls.push(url)
      if (url === 'https://github.com/login/oauth/access_token') {
        const body = JSON.parse(init.body)
        assert.equal(body.redirect_uri, origin + callback)
        assert.ok(body.code_verifier)
        return Response.json({ access_token: 'synthetic' })
      }
      assert.equal(url, 'https://api.github.com/user')
      return Response.json(person)
    },
  }
  const handle = staging({ ...options, fetcher: (...args) => options.fetcher(...args) })
  const ask = (path, headers = {}, body) => handle(new Request(origin + path, {
    headers: { 'x-vercel-forwarded-for': '192.0.2.1', ...headers },
    ...(body && { method: 'POST', body: JSON.stringify(body) }),
  }))
  async function begin() {
    const reply = await ask(start + '?next=/cloud/device')
    assert.equal(reply.status, 303)
    const url = new URL(reply.headers.get('location'))
    assert.equal(url.searchParams.get('redirect_uri'), origin + callback)
    assert.equal(url.searchParams.get('scope'), 'read:user')
    assert.equal(url.searchParams.get('code_challenge_method'), 'S256')
    const state = url.searchParams.get('state')
    return () => ask(callback + '?code=fake&state=' + state, { cookie: cookie(reply, oauthCookie) })
  }
  const signIn = async () => (await begin())()
  return { env, store, calls, person, clock, options, handle, ask, begin, signIn }
}

test('the invited identity signs in on its own host, with no plan or machine', async () => {
  const app = pilot()
  const finish = await app.begin()
  const done = await finish()
  assert.equal(done.headers.get('location'), origin + '/account')
  const pair = cookie(done, sessionCookie)
  assert.ok(pair)
  const set = done.headers.getSetCookie().find(line => line.startsWith(sessionCookie + '='))
  assert.match(set, /HttpOnly; Secure; SameSite=Lax; Max-Age=90$/)
  assert.doesNotMatch(set, /Domain=/i)
  const me = await app.ask(session, { cookie: pair })
  assert.equal(me.status, 200)
  const { user, entitlement } = await me.json()
  assert.equal(user.github_id, 42)
  assert.equal(entitlement.status, 'none')
  assert.equal(await app.store.entitlement(user.id), null)
  assert.deepEqual(await app.store.factories(user.id), [])
  assert.equal((await pilot().ask(session, { cookie: pair })).status, 401)
  assert.equal(cookie(await finish(), sessionCookie), undefined)
  assert.equal(app.calls.length, 2)
  app.person.login = 'renamed'
  app.env.SPOOL_STAGING_UNTIL = String(first + 30 * 86400)
  const next = await app.signIn()
  assert.ok(cookie(next, sessionCookie))
  const fresh = next.headers.getSetCookie().find(line => line.startsWith(sessionCookie + '='))
  assert.match(fresh, /Max-Age=1209600$/)
  const same = await app.store.userByGithub('42')
  assert.equal(same.user_id, user.id)
  assert.equal(same.login, 'renamed')
})

test('a verified but uninvited GitHub ID never reaches a user lookup, upsert or session write', async () => {
  for (const id of [43, '42', null, 0, -1, 42.5]) {
    const app = pilot()
    app.person.id = id
    const touched = []
    for (const name of ['userByGithub', 'upsertUser', 'createSession']) {
      const original = app.store[name]
      app.store[name] = (...args) => { touched.push(name); return original(...args) }
    }
    const reply = await app.signIn()
    assert.equal(app.calls.length, 2)
    assert.deepEqual(touched, [])
    assert.equal(cookie(reply, sessionCookie), undefined)
    assert.equal(reply.headers.get('location'), origin + '/account?error=signin')
  }
})

test('missing, ambiguous or expired permission leaves staging closed before OAuth', async () => {
  const { options } = pilot()
  for (const supplied of [{}, { ...options, store: null }, { ...options, fetcher: null }]) {
    assert.equal((await staging(supplied)(new Request(origin + start))).status, 503)
  }
  for (const changes of [
    { SPOOL_STAGING_ORIGIN: undefined }, { SPOOL_STAGING_ORIGIN: publicSite },
    { SPOOL_STAGING_ORIGIN: publicSite + ':8443' }, { SPOOL_STAGING_ORIGIN: 'https://www.spoolsf.com' },
    { SPOOL_STAGING_ORIGIN: 'https://spool.ashlr.ai' },
    { SPOOL_STAGING_ORIGIN: 'http://pilot.example.invalid' }, { SPOOL_STAGING_ORIGIN: origin + '/' },
    { SPOOL_STAGING_ORIGIN: 'https://*.example.invalid' }, { VERCEL_ENV: 'production' },
    { GITHUB_CLIENT_ID: '' }, { GITHUB_CLIENT_ID: 42 }, { GITHUB_CLIENT_SECRET: ' ' },
    { GITHUB_CLIENT_SECRET: undefined }, { SESSION_SECRET: 'short' },
    ...[undefined, '', '*', '42,43', '042', '0', '42 ', '9007199254740992'].map(SPOOL_STAGING_GITHUB_ID => ({ SPOOL_STAGING_GITHUB_ID })),
    ...[undefined, '', 'never', String(first), String(first - 1), String(first * 1000)].map(SPOOL_STAGING_UNTIL => ({ SPOOL_STAGING_UNTIL })),
  ]) {
    const app = pilot()
    Object.assign(app.env, changes)
    const response = await app.ask(start)
    assert.equal(response.status, 503)
    assert.equal(response.headers.get('set-cookie'), null)
    assert.equal(response.headers.get('location'), null)
    assert.deepEqual(app.calls, [])
  }
})

test('failed provider verification or withdrawal before issuance leaves no session', async () => {
  for (const step of ['provider', 'identity', 'lookup', 'session']) {
    const app = pilot()
    const { fetcher } = app.options
    const get = app.store.userByGithub, create = app.store.createSession
    let saved
    const withdraw = () => { delete app.env.SPOOL_STAGING_GITHUB_ID }
    app.options.fetcher = async (url, init) => {
      if (step === 'provider') return Response.json({ access_token: 'ignored' }, { status: 503 })
      const response = await fetcher(url, init)
      if (step === 'identity' && url.endsWith('/user')) withdraw()
      return response
    }
    app.store.userByGithub = async id => {
      if (step === 'lookup') withdraw()
      return get(id)
    }
    app.store.createSession = async row => {
      saved = row
      await create(row)
      if (step === 'session') withdraw()
    }
    const done = await app.signIn()
    assert.equal(cookie(done, sessionCookie), undefined, step)
    if (step !== 'session') assert.equal(await get('42'), null, step)
    if (saved) assert.equal(await app.store.sessionByHash(saved.session_hash, app.options.now()), null, step)
  }
})

test('withdrawal during an account read withholds its response', async () => {
  const app = pilot()
  const pair = cookie(await app.signIn(), sessionCookie)
  app.store.entitlement = async () => { app.clock.seconds += 90; return null }
  const reply = await app.ask(session, { cookie: pair })
  assert.equal(reply.status, 503)
  assert.doesNotMatch(await reply.text(), /synthetic|github_id|csrf/)
})

test('a withdrawn invitation, expired permission or failed lookup never returns a user', async () => {
  for (const change of [
    app => { delete app.env.SPOOL_STAGING_GITHUB_ID },
    app => { app.env.SPOOL_STAGING_GITHUB_ID = '43' },
    app => { app.clock.seconds += 90 },
    app => { app.store.userById = async () => { throw new Error('private detail') } },
  ]) {
    const app = pilot()
    const pair = cookie(await app.signIn(), sessionCookie)
    assert.ok(pair)
    change(app)
    for (const path of [session, '/api/account']) {
      const reply = await app.ask(path, { cookie: pair })
      assert.ok([401, 503].includes(reply.status))
      assert.doesNotMatch(await reply.text(), /synthetic|private detail|github_id|csrf/)
    }
  }
})

test('an otherwise valid session of another account is refused before account data is read', async () => {
  const app = pilot()
  const token = 'a-synthetic-session-value'
  await app.store.upsertUser({ user_id: 'other', github_id: '43', login: 'synthetic' })
  await app.store.createSession({ user_id: 'other', session_hash: sha256(token), expires_at: first + 1000 })
  let reads = 0
  app.store.entitlement = async () => { reads++ }
  for (const path of [session, '/api/account']) {
    const reply = await app.ask(path, { cookie: sessionCookie + '=' + token })
    assert.equal(reply.status, 401)
  }
  assert.equal(reads, 0)
})

test('staging stays separate from public routes, device access, billing and leases', async () => {
  const app = pilot()
  for (const host of [publicSite, 'https://other.example.invalid']) {
    assert.equal((await app.handle(new Request(host + start))).status, 404)
  }
  assert.equal((await github(app.options)(new Request(origin + start))).status, 404)
  for (const path of ['/api/auth/device/start', '/api/cloud/device', '/api/cloud/writer', '/api/cloud/lease',
    '/api/cloud/link', '/api/cloud/connect', '/api/billing/checkout', '/api/billing/webhook']) {
    assert.equal((await app.ask(path, {}, {})).status, 404)
  }
  assert.equal((await app.ask(session, { authorization: 'Bearer synthetic' })).status, 401)
  assert.equal((await app.handle(new Request(origin + start))).status, 503)
  for (let i = 0; i < 20; i++) assert.equal((await app.ask(start)).status, 303)
  assert.equal((await app.ask(start)).status, 429)
  assert.deepEqual(app.calls, [])
})

test('staging sign-out still requires its own exact origin and CSRF token', async () => {
  const app = pilot()
  const headers = { cookie: cookie(await app.signIn(), sessionCookie), origin, 'content-type': 'application/json' }
  const { csrf } = await (await app.ask('/api/account', headers)).json()
  assert.ok(csrf)
  const end = '/api/auth/signout'
  assert.equal((await app.ask(end, { ...headers, origin: publicSite }, { csrf })).status, 403)
  assert.equal((await app.ask(end, headers, {})).status, 403)
  assert.equal((await app.ask(end, headers, { csrf })).status, 200)
  assert.equal((await app.ask(session, headers)).status, 401)
})

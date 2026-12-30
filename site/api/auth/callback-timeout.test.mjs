import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { handler as github } from './github.mjs'
import { handler as callback } from './callback.mjs'
import { oauthCookie, open, origin, sessionCookie } from '../../lib/cloud.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = {
  SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
  SPOOL_TEST_STORE: 'memory',
}
const now = Date.parse('2026-12-30T12:00:00Z')
const never = new Promise(() => {})
const flush = () => new Promise(resolve => setImmediate(resolve))

function world(fetcher) {
  const store = memoryStore()
  const counts = { users: 0, sessions: 0 }
  const upsertUser = store.upsertUser, createSession = store.createSession
  store.upsertUser = async row => { counts.users++; return upsertUser(row) }
  store.createSession = async row => { counts.sessions++; return createSession(row) }
  const options = { env, store, now: () => now, fetcher }
  return { store, counts, options, github: github(options), callback: callback(options) }
}

function req(path) {
  return new Request(origin + path, { headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8' } })
}

function cookieValue(response, name) {
  const row = response.headers.getSetCookie().find(cookie => cookie.startsWith(name + '='))
  return row.split(';')[0].slice(name.length + 1)
}

/** Start sign-in like the browser would, then return the still-pending answer of the callback. */
async function begin(app) {
  const start = await app.github(req('/api/auth/github'))
  assert.equal(start.status, 303)
  const oauth = cookieValue(start, oauthCookie)
  const sealed = open(secret, oauth)
  return app.callback(new Request(origin + '/api/auth/callback?code=ok&state=' + sealed.state, {
    headers: { cookie: `${oauthCookie}=${oauth}`, 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
}

test('a token exchange that never answers ends in a sign-in error, not a wait', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const set = t.mock.method(globalThis, 'setTimeout')
  const app = world(async url => {
    if (String(url).includes('/login/oauth/access_token')) return never
    throw new Error(url)
  })
  let settled = false
  const pending = begin(app).then(response => (settled = true, response))
  await flush()
  t.mock.timers.tick(6000)
  await flush()
  assert.equal(settled, true)
  const done = await pending
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account?error=signin')
  assert.deepEqual(done.headers.getSetCookie().map(row => row.split('=')[0]), [oauthCookie])
  assert.equal(app.counts.sessions, 0)
  assert.equal(app.counts.users, 0)
  assert.equal(set.mock.callCount(), 1)
  assert.equal(set.mock.calls[0].arguments[1], 6000)
})

test('a user answer that arrives after the deadline creates nothing', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  let answer
  const userAnswer = new Promise(resolve => { answer = resolve })
  const app = world(async url => {
    if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
    if (String(url).includes('api.github.com/user')) return userAnswer
    throw new Error(url)
  })
  let settled = false
  const pending = begin(app).then(response => (settled = true, response))
  await flush()
  t.mock.timers.tick(6000)
  await flush()
  assert.equal(settled, true)
  const done = await pending
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account?error=signin')
  assert.deepEqual(done.headers.getSetCookie().map(row => row.split('=')[0]), [oauthCookie])
  answer(Response.json({ id: 42, login: 'octocat', name: 'Octocat' }))
  await flush()
  assert.equal(app.counts.sessions, 0)
  assert.equal(app.counts.users, 0)
  assert.equal(await app.store.userByGithub('42'), null)
})

test('a sign-in that answers in time still works, and its timer is cleared', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const cleared = t.mock.method(globalThis, 'clearTimeout')
  const signals = []
  const app = world(async (url, options = {}) => {
    signals.push(options?.signal ?? null)
    if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
    if (String(url).includes('api.github.com/user')) return Response.json({ id: 42, login: 'octocat', name: 'Octocat' })
    throw new Error(url)
  })
  const done = await begin(app)
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account')
  const names = done.headers.getSetCookie().map(row => row.split('=')[0])
  assert.ok(names.includes(sessionCookie))
  assert.ok(names.includes(oauthCookie))
  assert.equal(app.counts.sessions, 1)
  assert.equal(signals.length, 2)
  assert.ok(signals[0] instanceof AbortSignal)
  assert.equal(signals[0], signals[1])
  assert.ok(cleared.mock.callCount() >= 1)
  t.mock.timers.tick(6000)
  await flush()
  assert.equal(app.counts.sessions, 1)
})

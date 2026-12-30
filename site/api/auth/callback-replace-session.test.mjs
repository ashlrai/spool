import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { handler as github } from './github.mjs'
import { handler as callback } from './callback.mjs'
import { oauthCookie, open, origin, sessionCookie, sha256 } from '../../lib/cloud.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = {
  SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
  SPOOL_TEST_STORE: 'memory',
}
const now = Date.parse('2026-12-30T12:00:00Z')

function world() {
  const rows = [], calls = []
  const store = memoryStore()
  const saveOauth = store.saveOauth
  store.saveOauth = async row => {
    rows.push(row)
    return saveOauth(row)
  }
  let users = 0
  const options = {
    env, store, now: () => now,
    fetcher: async url => {
      calls.push(String(url))
      if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
      if (String(url).includes('api.github.com/user')) {
        return Response.json({ id: 42 + users++, login: 'octocat', name: 'Octocat' })
      }
      throw new Error(url)
    },
  }
  return { rows, calls, options, store, github: github(options), callback: callback(options) }
}

function req(path) {
  return new Request(origin + path, { headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8' } })
}

function cookieValue(response, name) {
  const row = response.headers.getSetCookie().find(cookie => cookie.startsWith(name + '='))
  return row.split(';')[0].slice(name.length + 1)
}

function answer(app, query, cookies) {
  return app.callback(new Request(origin + '/api/auth/callback?' + query, {
    headers: { cookie: cookies.join('; '), 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
}

async function signIn(app, session) {
  const start = await app.github(req('/api/auth/github'))
  const oauth = cookieValue(start, oauthCookie)
  const sealed = open(secret, oauth)
  const cookies = [`${oauthCookie}=${oauth}`]
  if (session) cookies.push(`${sessionCookie}=${session}`)
  const done = await answer(app, 'code=ok&state=' + sealed.state, cookies)
  assert.equal(done.status, 303)
  return cookieValue(done, sessionCookie)
}

const session = (app, token) => app.store.sessionByHash(sha256(token), now)

test('signing in again signs out the session the same browser held', async () => {
  const app = world()
  const first = await signIn(app)
  assert.ok(await session(app, first))

  const second = await signIn(app, first)
  assert.notEqual(second, first)
  assert.equal(await session(app, first), null)
  assert.ok(await session(app, second))
})

test('a callback with a bad state leaves the previous session alone', async () => {
  const app = world()
  const first = await signIn(app)

  const start = await app.github(req('/api/auth/github'))
  const oauth = cookieValue(start, oauthCookie)
  const done = await answer(app, 'code=ok&state=not-the-state', [
    `${oauthCookie}=${oauth}`, `${sessionCookie}=${first}`,
  ])
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account?error=csrf')
  assert.ok(await session(app, first))
})

test('a canceled GitHub authorization changes no session and never asks GitHub', async () => {
  const app = world()
  const first = await signIn(app)
  app.calls.length = 0

  const start = await app.github(req('/api/auth/github'))
  const oauth = cookieValue(start, oauthCookie)
  const sealed = open(secret, oauth)
  const done = await answer(app, 'error=access_denied&state=' + sealed.state, [
    `${oauthCookie}=${oauth}`, `${sessionCookie}=${first}`,
  ])
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account?error=canceled')
  assert.deepEqual(done.headers.getSetCookie().map(cookie => cookie.split('=')[0]), [oauthCookie])
  assert.deepEqual(app.calls, [])
  assert.ok(await session(app, first))
})

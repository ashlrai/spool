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

function world(profile) {
  let upserts = 0
  const store = memoryStore()
  const upsertUser = store.upsertUser
  store.upsertUser = async user => {
    upserts++
    return upsertUser(user)
  }
  const options = {
    env, store, now: () => now,
    fetcher: async url => {
      if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
      if (String(url).includes('api.github.com/user')) return Response.json(profile)
      throw new Error(url)
    },
  }
  return { options, store, upserts: () => upserts, github: github(options), callback: callback(options) }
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

test('an unchanged GitHub profile signs in again without rewriting the user', async () => {
  const profile = { id: 42, login: 'octocat', name: 'Octocat' }
  const app = world(profile)

  const first = await signIn(app)
  assert.equal(app.upserts(), 1)
  const firstSession = await app.store.sessionByHash(sha256(first), now)
  assert.ok(firstSession)

  const second = await signIn(app, first)
  assert.equal(app.upserts(), 1)
  assert.notEqual(second, first)
  const secondSession = await app.store.sessionByHash(sha256(second), now)
  assert.equal(secondSession.user_id, firstSession.user_id)

  profile.login = 'hubot'
  const third = await signIn(app, second)
  assert.equal(app.upserts(), 2)
  const thirdSession = await app.store.sessionByHash(sha256(third), now)
  assert.equal(thirdSession.user_id, firstSession.user_id)
  assert.equal((await app.store.userByGithub('42')).login, 'hubot')
})

import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../lib/store.mjs'
import { handler as github } from './github.mjs'
import { handler as callback } from './callback.mjs'
import { oauthCookie, open, origin } from '../../lib/cloud.mjs'

const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = {
  SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret',
  SPOOL_TEST_STORE: 'memory',
}

function world() {
  const rows = []
  const store = memoryStore()
  const saveOauth = store.saveOauth
  store.saveOauth = async row => {
    rows.push(row)
    return saveOauth(row)
  }
  const options = { env, store, now: () => Date.parse('2026-12-30T12:00:00Z') }
  return { rows, options, github: github(options), callback: callback(options) }
}

function req(path) {
  return new Request(origin + path, { headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8' } })
}

function oauthValue(response) {
  const row = response.headers.getSetCookie().find(cookie => cookie.startsWith(oauthCookie + '='))
  return row.split(';')[0].slice(oauthCookie.length + 1)
}

test('the page a person asked for is where sign-in returns them', async () => {
  const app = world()
  const start = await app.github(req('/api/auth/github?next=/account?tab=billing'))
  assert.equal(start.status, 303)
  assert.equal(app.rows.at(-1).next, '/account?tab=billing')
  const sealed = open(secret, oauthValue(start))
  assert.equal(sealed.next, '/account?tab=billing')

  app.options.fetcher = async url => {
    if (String(url).includes('/login/oauth/access_token')) return Response.json({ access_token: 'gho_test' })
    if (String(url).includes('api.github.com/user')) return Response.json({ id: 42, login: 'octocat', name: 'Octocat' })
    throw new Error(url)
  }
  const done = await app.callback(new Request(origin + '/api/auth/callback?code=ok&state=' + sealed.state, {
    headers: { cookie: `${oauthCookie}=${oauthValue(start)}`, 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
  assert.equal(done.status, 303)
  assert.equal(done.headers.get('location'), origin + '/account?tab=billing')
})

test('each allowed page keeps its query string and fragment', async () => {
  const app = world()
  for (const next of ['/account/device', '/cloud/device#code', '/connect?to=/pricing#top', '/pricing']) {
    const start = await app.github(req('/api/auth/github?next=' + encodeURIComponent(next)))
    assert.equal(app.rows.at(-1).next, next, next)
    assert.equal(open(secret, oauthValue(start)).next, next, next)
  }
})

test('a destination that is not a page of this site falls back to the account page', async () => {
  const cases = [
    'https://example.com', 'example.com', '', 'javascript:alert(1)', ' /account',
    '//example.com', '///example.com', '/\\example.com', '/api/auth/signout', '/accounts',
    '/account/../api/auth/signout', '/connect/%2e%2e/api/auth/signout', '/.//example.com',
    '%2F%2Fexample.com', '/%2Fexample.com', '/%252Fexample.com', '/%5Cexample.com',
    '/a%', '/a%2', '/a%zz', '/account/' + 'a'.repeat(3000),
  ]
  for (const next of cases) {
    const app = world()
    const start = await app.github(req('/api/auth/github?next=' + encodeURIComponent(next)))
    assert.equal(start.status, 303, next)
    assert.equal(app.rows.at(-1).next, '/account', next)
    assert.equal(open(secret, oauthValue(start)).next, '/account', next)
  }
  const app = world()
  const start = await app.github(req('/api/auth/github'))
  assert.equal(app.rows.at(-1).next, '/account')
  assert.equal(open(secret, oauthValue(start)).next, '/account')
})

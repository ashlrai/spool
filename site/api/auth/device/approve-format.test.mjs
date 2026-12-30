import test from 'node:test'
import assert from 'node:assert/strict'
import { memoryStore } from '../../../lib/store.mjs'
import { open as openSeal } from '../../../lib/cloud.mjs'
import { handler as github } from '../github.mjs'
import { handler as callback } from '../callback.mjs'
import { handler as deviceStart } from './start.mjs'
import { handler as devicePoll } from './poll.mjs'
import { handler as deviceApprove } from './approve.mjs'
import { handler as account } from '../../account.mjs'

const origin = 'https://spoolsf.com'
const secret = 'session-test-secret-aaaaaaaaaaaaaaaa'
const env = { SESSION_SECRET: secret, GITHUB_CLIENT_ID: 'github-client', GITHUB_CLIENT_SECRET: 'github-secret', SPOOL_TEST_STORE: 'memory' }

function cookies(response) {
  return Object.fromEntries((response.headers.getSetCookie?.() ?? []).map(row => {
    const [pair] = row.split(';')
    const i = pair.indexOf('=')
    return [pair.slice(0, i), pair.slice(i + 1)]
  }))
}
function cookieHeader(jar) {
  return Object.entries(jar).filter(([, value]) => value).map(([key, value]) => `${key}=${value}`).join('; ')
}
function req(path, { method = 'GET', headers = {}, body } = {}) {
  return new Request(origin + path, {
    method, headers: { origin, 'x-vercel-forwarded-for': '203.0.113.8', ...headers },
    ...(body === undefined ? {} : { body: typeof body === 'string' ? body : JSON.stringify(body) }),
  })
}

async function signIn(app, jar = {}) {
  const start = await app.github(req('/api/auth/github'))
  assert.equal(start.status, 303)
  Object.assign(jar, cookies(start))
  const sealed = openSeal(secret, jar.spool_oauth)
  app.options.fetcher = async (url, options) => {
    if (String(url).includes('/login/oauth/access_token')) {
      assert.equal(JSON.parse(options.body).code_verifier, sealed.verifier)
      return Response.json({ access_token: 'gho_test' })
    }
    if (String(url).includes('api.github.com/user')) return Response.json({ id: 42, login: 'octocat', name: 'Octocat' })
    throw new Error(url)
  }
  const done = await app.callback(new Request(origin + '/api/auth/callback?code=ok&state=' + sealed.state, {
    headers: { cookie: cookieHeader(jar), 'x-vercel-forwarded-for': '203.0.113.8' },
  }))
  assert.equal(done.status, 303)
  Object.assign(jar, cookies(done))
  return jar
}

test('device approval accepts a code written as two halves joined by a hyphen or a space', async () => {
  let now = Date.parse('2026-12-30T12:00:00Z')
  const options = { env, store: memoryStore(), now: () => now }
  const app = {
    options,
    github: github(options), callback: callback(options), account: account(options),
    deviceStart: deviceStart(options), devicePoll: devicePoll(options), deviceApprove: deviceApprove(options),
  }
  const jar = await signIn(app)
  const headers = { cookie: cookieHeader(jar), 'content-type': 'application/json' }
  const { csrf } = await (await app.account(req('/api/account', { headers }))).json()
  const start = async () => {
    const started = await app.deviceStart(req('/api/auth/device/start', { method: 'POST' }))
    assert.equal(started.status, 200)
    return started.json()
  }
  const approve = user_code => app.deviceApprove(req('/api/auth/device/approve', {
    method: 'POST', headers: { ...headers, 'x-csrf-token': csrf }, body: { user_code, csrf },
  }))
  const poll = async device_code => (await app.devicePoll(req('/api/auth/device/poll', {
    method: 'POST', headers: { 'content-type': 'application/json' }, body: { device_code },
  }))).json()

  const hyphen = await start()
  assert.equal((await approve(hyphen.user_code.slice(0, 4) + '-' + hyphen.user_code.slice(4))).status, 200)
  assert.equal((await poll(hyphen.device_code)).token_type, 'Bearer')

  const spaced = await start()
  assert.equal((await approve((spaced.user_code.slice(0, 4) + ' ' + spaced.user_code.slice(4)).toLowerCase())).status, 200)
  assert.equal((await poll(spaced.device_code)).token_type, 'Bearer')

  const plain = await start()
  assert.equal((await approve(plain.user_code)).status, 200)
  assert.equal((await poll(plain.device_code)).token_type, 'Bearer')

  const other = await start()
  for (const bad of [other.user_code.slice(0, 2) + '-' + other.user_code.slice(2, 4) + '-' + other.user_code.slice(4),
    other.user_code.slice(0, 4) + '_' + other.user_code.slice(4)]) {
    const denied = await approve(bad)
    assert.equal(denied.status, 400)
    assert.equal((await denied.json()).error, 'That code is not waiting')
  }
  assert.equal((await poll(other.device_code)).error, 'authorization_pending')
  now += 601_000
  const expired = await approve(other.user_code)
  assert.equal(expired.status, 400)
  assert.equal((await expired.json()).error, 'That code is not waiting')
  const noCsrf = await app.deviceApprove(req('/api/auth/device/approve', {
    method: 'POST', headers, body: { user_code: other.user_code },
  }))
  assert.equal(noCsrf.status, 403)
})

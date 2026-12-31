/** Test-only. No network transport or credentials are loaded here. */
import assert from 'node:assert/strict'
import { memoryStore } from '../site/lib/store.mjs'
import { stagingServer } from './server.mjs'

export const origin = 'https://pilot.example.invalid'
export const start = '/api/auth/github', callback = '/api/auth/callback', session = '/api/auth/session'
export const account = '/api/account', signout = '/api/auth/signout'
export const first = 1_900_000_000
export const pair = (reply, name) => reply.headers.getSetCookie()
  .find(value => value.startsWith(name + '='))?.split(';')[0]

export function fixture() {
  const clock = { ms: first * 1000 }
  const person = { id: 42, login: 'invited' }
  const env = {
    VERCEL_ENV: 'preview', SPOOL_STAGING_PROJECT_ID: 'synthetic-project',
    SPOOL_STAGING_ORIGIN: origin, SPOOL_STAGING_GITHUB_ID: '42', SPOOL_STAGING_UNTIL: String(first + 90),
    GITHUB_CLIENT_ID: 'synthetic-app', GITHUB_CLIENT_SECRET: 'synthetic-client', SESSION_SECRET: 's'.repeat(40),
  }
  const records = memoryStore(), events = [], calls = [], proofs = new WeakMap()
  const store = {
    async ready(scope) {
      events.push('ready')
      assert.deepEqual(scope, { projectId: 'synthetic-project', origin, githubId: '42', until: first + 90 })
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
  function ask(target, init, changes) {
    const request = new Request(origin + target, init)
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

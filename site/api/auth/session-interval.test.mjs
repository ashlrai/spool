import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler as github } from './github.mjs'
import { handler as callback } from './callback.mjs'
import { handler as session } from './session.mjs'

async function signIn() {
  const store = memoryStore()
  const options = {
    store, now: () => Date.parse('2026-12-30T12:00:00Z'),
    env: {
      SPOOL_TEST_STORE: 'memory', SESSION_SECRET: randomToken(32),
      GITHUB_CLIENT_ID: 'test', GITHUB_CLIENT_SECRET: randomToken(32),
    },
    pricing: { defaultPlan: 'free', plans: [{ id: 'free' }, { id: 'pro' }, { id: 'team' }] },
    fetcher: async url => {
      if (url === 'https://github.com/login/oauth/access_token') return Response.json({ access_token: 'test' })
      if (url === 'https://api.github.com/user') return Response.json({ id: 42, login: 'customer' })
      throw new Error(url)
    },
  }
  const start = await github(options)(new Request(origin + '/api/auth/github'))
  assert.equal(start.status, 303)
  const state = new URL(start.headers.get('location')).searchParams.get('state')
  const done = await callback(options)(new Request(origin + '/api/auth/callback?code=ok&state=' + state, {
    headers: { cookie: start.headers.get('set-cookie').split(';')[0] },
  }))
  assert.equal(done.status, 303)
  const cookie = done.headers.getSetCookie().find(row => row.startsWith(sessionCookie + '=')).split(';')[0]
  const read = session(options)
  const get = (query = '', headers = { cookie }) => read(new Request(origin + '/api/auth/session' + query, { headers }))
  return { store, get }
}

test('checkout confirms only when the stored interval matches the requested one', async () => {
  const { store, get } = await signIn()
  const ordinary = await (await get()).json()
  const user_id = ordinary.user.id
  async function pro(query) {
    const response = await get('?plan=pro' + query)
    assert.equal(response.status, 200)
    return (await response.json()).checkout
  }

  const monthly = { user_id, plan: 'pro', status: 'active', interval: 'month' }
  await store.saveEntitlement(monthly)
  assert.deepEqual(await pro('&interval=year'), {
    plan: 'pro', status: 'waiting', check_again: true, interval: 'year',
  })
  assert.deepEqual(await pro('&interval=month'), {
    plan: 'pro', status: 'confirmed', check_again: false, interval: 'month',
  })

  await store.saveEntitlement({ ...monthly, interval: 'year' })
  assert.deepEqual(await pro('&interval=year'), {
    plan: 'pro', status: 'confirmed', check_again: false, interval: 'year',
  })
})

test('interval is only month or year and needs a plan', async () => {
  const { get } = await signIn()
  for (const query of [
    '?plan=pro&interval=week', '?plan=pro&interval=', '?plan=pro&interval=month&interval=year',
    '?plan=pro&interval=month&interval=month', '?interval=year', '?interval=month',
  ]) {
    const response = await get(query)
    assert.equal(response.status, 400, query)
    assert.deepEqual(await response.json(), { error: 'Invalid interval' })
  }
})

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
    pricing: { defaultPlan: 'free', plans: [{ id: 'free' }, { id: 'cloud' }, { id: 'team' }] },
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
  return { store, options, get }
}

test('checkout follows the signed-in customer’s stored plan and status', async () => {
  const { store, get } = await signIn()
  const ordinary = await (await get()).json()
  assert.equal('checkout' in ordinary, false)
  const user_id = ordinary.user.id
  const waiting = { plan: 'cloud', status: 'waiting', check_again: true }
  const confirmed = { plan: 'cloud', status: 'confirmed', check_again: false }
  async function cloud() {
    const response = await get('?plan=cloud')
    assert.equal(response.status, 200)
    return response.json()
  }

  assert.deepEqual(await cloud(), { ...ordinary, checkout: waiting })
  assert.equal(await store.entitlement(user_id), null)
  await store.saveEntitlement({ user_id: 'other', plan: 'cloud', status: 'active' })
  assert.deepEqual((await cloud()).checkout, waiting)

  const paid = { user_id, plan: 'cloud', status: 'active', stripe_customer_id: 'cus_test', stripe_subscription_id: 'sub_test' }
  await store.saveEntitlement(paid)
  const saved = await store.entitlement(user_id)
  assert.deepEqual(await cloud(), {
    user: ordinary.user, entitlement: { plan: 'cloud', status: 'active', until: 0, interval: '' }, checkout: confirmed,
  })
  assert.deepEqual(await store.entitlement(user_id), saved)
  const team = await (await get('?plan=team')).json()
  assert.deepEqual(team.checkout, { plan: 'team', status: 'waiting', check_again: true })
  await store.saveEntitlement({ ...paid, status: 'canceled' })
  assert.deepEqual((await cloud()).checkout, waiting)
  await store.saveEntitlement({ ...paid, status: 'trialing' })
  assert.deepEqual((await cloud()).checkout, confirmed)
})

test('checkout requires a session and one known plan', async () => {
  const { get } = await signIn()
  const signedOut = await get('?plan=cloud', {})
  assert.equal(signedOut.status, 401)
  assert.deepEqual(await signedOut.json(), { error: 'signed_out' })
  for (const query of ['?plan=unknown', '?plan=', '?plan=cloud&plan=cloud', '?plan=cloud&plan=team']) {
    const response = await get(query)
    assert.equal(response.status, 400, query)
    assert.deepEqual(await response.json(), { error: 'Invalid plan' })
  }
})

test('only checkout needs pricing', async () => {
  const { get, options } = await signIn()
  const ordinary = await (await get()).json()
  options.pricing = undefined
  options.read = () => '{}'
  assert.equal((await get('?plan=cloud')).status, 503)
  assert.deepEqual(await (await get()).json(), ordinary)
})

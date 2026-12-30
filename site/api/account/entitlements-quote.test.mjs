import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements'
const now = () => Date.parse('2027-02-15T00:00:00Z')
const pro = {
  user_id: 'u1', plan: 'pro', status: 'active', interval: 'month',
  until_at: Date.parse('2027-03-01T00:00:00Z') / 1000,
}

async function signedIn() {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  const options = { store, now, env: { SESSION_SECRET: randomToken() } }
  const serve = handler(options)
  const headers = { cookie: sessionCookie + '=' + token }
  const request = query => serve(new Request(url + query, { headers }))
  return { store, options, request }
}

test('halfway through February, a quote for two Team seats keeps the Pro entitlement intact', async () => {
  const { store, request } = await signedIn()
  await store.saveEntitlement(pro)
  const before = await store.entitlement('u1')
  const ordinary = await (await request('')).json()
  const response = await request('?quote=team&seats=2')
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), {
    ...ordinary,
    quote: {
      plan: 'team', seats: 2, period_end: pro.until_at, estimate: true,
      credit_cents: 1450, charge_cents: 3900, due_cents: 2450,
    },
  })
  assert.equal((await request('?quote=team&seats=1')).status, 400)
  assert.deepEqual(await store.entitlement('u1'), before)
})

test('a signed-in customer without a subscription cannot get a quote', async () => {
  const { request } = await signedIn()
  const response = await request('?quote=team')
  assert.equal(response.status, 409)
  assert.deepEqual(await response.json(), { error: 'no_subscription' })
})

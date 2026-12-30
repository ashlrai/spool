import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './quota.mjs'

const user_id = 'u1'
const period = '2028-01'

async function signedIn(plan = 'pro', status = 'active') {
  const store = memoryStore()
  const token = randomToken()
  const now = () => Date.parse('2028-01-16T00:00:00Z')
  await store.upsertUser({ user_id, github_id: '1', login: user_id })
  await store.createSession({ user_id, session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id, plan, status })
  const quota = handler({ store, now, env: { SESSION_SECRET: randomToken() } })
  async function get(query, expectedStatus = 200) {
    const response = await quota(new Request(origin + '/api/account/quota?' + query, {
      headers: { origin, cookie: sessionCookie + '=' + token },
    }))
    assert.equal(response.status, expectedStatus)
    return response.json()
  }
  return { store, get }
}

test('need answers whether a batch of runs fits what remains of the month', async () => {
  const { store, get } = await signedIn()
  await store.recordUsage([{ user_id, period, meter: 'agent_run', units: 150, sequence: 0 }])
  assert.deepEqual(await get('name=agent_runs&need=50'), {
    ok: true, reason: null, limit: 200, used: 150, remaining: 50, period, requested: 50, fits: true,
  })
  assert.deepEqual(await get('name=agent_runs&need=51', 403), {
    ok: false, reason: 'quota', limit: 200, used: 150, remaining: 50, period, requested: 51, fits: false,
  })
  for (const query of [
    'name=agent_runs&need=0', 'name=agent_runs&need=1.5', 'name=agent_runs&need=abc',
    'name=agent_runs&need=1&need=2', 'name=factories&need=1', 'all=1&need=2',
  ]) {
    assert.deepEqual(await get(query, 400), { error: 'Invalid request' })
  }
  assert.deepEqual(await get('name=agent_runs'), {
    ok: true, reason: null, limit: 200, used: 150, remaining: 50, period,
  })
})

test('an unlimited plan fits any need and an inactive plan stays inactive', async () => {
  const { store, get } = await signedIn('enterprise')
  const body = await get('name=agent_runs&need=1000')
  assert.equal(body.fits, true)
  assert.equal(body.requested, 1000)
  await store.saveEntitlement({ user_id, plan: 'enterprise', status: 'past_due' })
  assert.deepEqual(await get('name=agent_runs&need=1000', 403), {
    ok: false, reason: 'inactive', limit: null, used: 0, remaining: null, period,
    requested: 1000, fits: false,
  })
})

import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './quota.mjs'

const user_id = 'u1'
const period = '2028-01'
const run = { user_id, meter: 'agent_run', period, sequence: 0 }

async function signedIn(plan = 'pro', status = 'active') {
  const store = memoryStore()
  const token = randomToken()
  const now = () => Date.parse('2028-01-01T00:00:00Z')
  await store.upsertUser({ user_id, github_id: '1', login: user_id })
  await store.createSession({ user_id, session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id, plan, status })
  const options = { store, now, env: { SESSION_SECRET: randomToken() } }
  const quota = handler(options)
  async function get(name, expectedStatus) {
    const response = await quota(new Request(origin + '/api/account/quota?name=' + name, {
      headers: { origin, cookie: sessionCookie + '=' + token },
    }))
    assert.equal(response.status, expectedStatus)
    return response.json()
  }
  return { store, get, options }
}

test('Pro counts only this UTC month and rejects the next run at the limit or after cancellation', async () => {
  const { store, get } = await signedIn()
  await store.recordUsage([{ ...run, units: 199 }, { ...run, period: '2027-12', units: 500 }])
  assert.deepEqual(await get('agent_runs', 200), {
    ok: true, reason: null, limit: 200, used: 199, remaining: 1, period,
  })
  await store.recordUsage([{ ...run, sequence: 1, units: 1 }])
  assert.deepEqual(await get('agent_runs', 403), {
    ok: false, reason: 'quota', limit: 200, used: 200, remaining: 0, period,
  })
  await store.saveEntitlement({ user_id, plan: 'pro', status: 'canceled' })
  assert.equal((await get('agent_runs', 403)).reason, 'inactive')
})

test('factory counts and unknown quotas keep their existing responses', async () => {
  const { store, get } = await signedIn()
  await store.addFactory({ user_id, factory_id: 'f1' })
  assert.deepEqual(await get('factories', 200), { ok: true, reason: null, limit: 5, used: 1 })
  assert.deepEqual(await get('verified_outcomes', 403), { ok: false, reason: 'unknown' })
})

import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './quota.mjs'

const user_id = 'u1'
const period = '2028-01'
const resets_at = '2028-02-01T00:00:00.000Z'

async function signedIn() {
  const store = memoryStore()
  const token = randomToken()
  const now = () => Date.parse('2028-01-16T00:00:00Z')
  await store.upsertUser({ user_id, github_id: '1', login: user_id })
  await store.createSession({ user_id, session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id, plan: 'pro', status: 'active' })
  const quota = handler({ store, now, env: { SESSION_SECRET: randomToken() } })
  async function get(query, expectedStatus = 200) {
    const response = await quota(new Request(origin + '/api/account/quota?' + query, {
      headers: { origin, cookie: sessionCookie + '=' + token },
    }))
    assert.equal(response.status, expectedStatus)
    return response.json()
  }
  return { store, get, quota }
}

test('all=1 reads the month once and answers every meter with its forecast', async () => {
  const { store, get } = await signedIn()
  const record = { user_id, period, sequence: 0 }
  await store.recordUsage([
    { ...record, meter: 'agent_run', units: 150 },
    { ...record, meter: 'compute_minute', units: 1000 },
    { ...record, meter: 'hosted_factory_hour', units: 584 },
  ])
  let reads = 0
  const meterTotals = store.meterTotals.bind(store)
  store.meterTotals = async (...args) => { reads += 1; return meterTotals(...args) }
  assert.deepEqual(await get('all=1&forecast=1'), {
    period,
    meters: {
      agent_runs: {
        ok: true, reason: null, limit: 200, used: 150, remaining: 50, period,
        forecast: { resets_at, exhausts_at: '2028-01-21T00:00:00.000Z', before_reset: true },
      },
      compute_minutes: {
        ok: true, reason: null, limit: 4000, used: 1000, remaining: 3000, period,
        forecast: { resets_at, exhausts_at: null, before_reset: false },
      },
      hosted_factory_hours: {
        ok: true, reason: null, limit: 730, used: 584, remaining: 146, period,
        forecast: { resets_at, exhausts_at: '2028-01-19T18:00:00.000Z', before_reset: true },
      },
    },
  })
  assert.equal(reads, 1)
})

test('an exhausted meter keeps its reason while the answer stays 200', async () => {
  const { store, get } = await signedIn()
  const record = { user_id, period, sequence: 0 }
  await store.recordUsage([
    { ...record, meter: 'agent_run', units: 200 },
    { ...record, meter: 'compute_minute', units: 1 },
  ])
  const body = await get('all=1')
  assert.deepEqual(body.meters.agent_runs, {
    ok: false, reason: 'quota', limit: 200, used: 200, remaining: 0, period,
  })
  assert.equal(body.meters.compute_minutes.ok, true)
  assert.equal(body.meters.hosted_factory_hours.used, 0)
  assert.equal((await get('name=agent_runs', 403)).reason, 'quota')
})

test('all=1 rejects a name and a signed-out visitor', async () => {
  const { get, quota } = await signedIn()
  await get('all=1&name=agent_runs', 400)
  const response = await quota(new Request(origin + '/api/account/quota?all=1', { headers: { origin } }))
  assert.equal(response.status, 401)
})

test('an invalid total for one meter makes all unavailable', async () => {
  const { store, get } = await signedIn()
  store.meterTotals = async () => ({ agent_run: 1, compute_minute: '2', hosted_factory_hour: 0 })
  await get('all=1', 503)
})

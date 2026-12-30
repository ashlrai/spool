import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './quota.mjs'

const user_id = 'u1'
const period = '2028-04'
const run = { user_id, meter: 'agent_run', period, sequence: 0 }
const halfway = '2028-04-16T00:00:00.000Z'
const resets_at = '2028-05-01T00:00:00.000Z'
const runs = 'agent_runs&forecast=1'

async function signedIn(at = halfway) {
  const store = memoryStore()
  const token = randomToken()
  const now = () => Date.parse(at)
  await store.upsertUser({ user_id, github_id: '1', login: user_id })
  await store.createSession({ user_id, session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id, plan: 'pro', status: 'active' })
  const quota = handler({ store, now, env: { SESSION_SECRET: randomToken() } })
  async function get(query, status = 200) {
    const response = await quota(new Request(origin + '/api/account/quota?name=' + query, {
      headers: { origin, cookie: sessionCookie + '=' + token },
    }))
    assert.equal(response.status, status)
    return response.json()
  }
  return { store, get }
}

test('only this user and month determine when included runs run out, including on a 403', async () => {
  const { store, get } = await signedIn()
  await store.upsertUser({ user_id: 'u2', github_id: '2', login: 'u2' })
  await store.recordUsage([
    { ...run, units: 150 },
    { ...run, user_id: 'u2', units: 200 },
    { ...run, period: '2028-03', units: 200 },
  ])
  const ordinary = { ok: true, reason: null, limit: 200, used: 150, remaining: 50, period }
  assert.deepEqual(await get(runs), {
    ...ordinary,
    forecast: { resets_at, exhausts_at: '2028-04-21T00:00:00.000Z', before_reset: true },
  })
  assert.deepEqual(await get('agent_runs'), ordinary)
  assert.deepEqual(await get('agent_runs&forecast=0'), ordinary)
  assert.deepEqual(await get('factories&forecast=1'), await get('factories'))

  await store.recordUsage([{ ...run, sequence: 1, units: 50 }])
  assert.deepEqual(await get(runs, 403), {
    ok: false, reason: 'quota', limit: 200, used: 200, remaining: 0, period,
    forecast: { resets_at, exhausts_at: halfway, before_reset: true },
  })
})

test('no warning without usage, at or after reset, or with unlimited runs', async () => {
  const { store, get } = await signedIn()
  const none = { resets_at, exhausts_at: null, before_reset: false }
  assert.deepEqual((await get(runs)).forecast, none)
  await store.recordUsage([{ ...run, units: 50 }])
  assert.deepEqual((await get(runs)).forecast, none)
  await store.recordUsage([{ ...run, sequence: 1, units: 50 }])
  assert.deepEqual((await get(runs)).forecast, none)
  await store.saveEntitlement({ user_id, plan: 'enterprise', status: 'active' })
  assert.deepEqual((await get(runs)).forecast, none)
})

test('at the start of the month only an exhausted allowance has an exhaustion time', async () => {
  const start = '2028-04-01T00:00:00.000Z'
  const { store, get } = await signedIn(start)
  await store.recordUsage([{ ...run, units: 1 }])
  assert.deepEqual((await get(runs)).forecast, { resets_at, exhausts_at: null, before_reset: false })
  await store.saveEntitlement({ user_id, plan: 'payg', status: 'active' })
  assert.deepEqual((await get('compute_minutes&forecast=1', 403)).forecast, {
    resets_at, exhausts_at: start, before_reset: true,
  })
})

test('minutes and hours round up to whole seconds and reset in the next UTC year', async () => {
  const { store, get } = await signedIn('2028-12-01T00:00:01.250Z')
  const record = { user_id, period: '2028-12', sequence: 0 }
  await store.recordUsage([
    { ...record, meter: 'compute_minute', units: 3000 },
    { ...record, meter: 'hosted_factory_hour', units: 365 },
  ])
  const resets_at = '2029-01-01T00:00:00.000Z'
  assert.deepEqual((await get('compute_minutes&forecast=1')).forecast, {
    resets_at, exhausts_at: '2028-12-01T00:00:02.000Z', before_reset: true,
  })
  assert.deepEqual((await get('hosted_factory_hours&forecast=1')).forecast, {
    resets_at, exhausts_at: '2028-12-01T00:00:03.000Z', before_reset: true,
  })
})

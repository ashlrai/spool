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

test('a Team trial gets the minimum seats for minutes and hours, with no negative remainder', async () => {
  const { store, get } = await signedIn('team', 'trialing')
  await store.recordUsage([
    { ...run, meter: 'compute_minute', units: 15998 },
    { ...run, meter: 'hosted_factory_hour', units: 1461 },
  ])
  assert.deepEqual(await get('compute_minutes', 200), {
    ok: true, reason: null, limit: 16000, used: 15998, remaining: 2, period,
  })
  assert.deepEqual(await get('hosted_factory_hours', 403), {
    ok: false, reason: 'quota', limit: 1460, used: 1461, remaining: 0, period,
  })
})

test('zero included runs are exhausted immediately and unlimited runs still require an active plan', async () => {
  const { store, get } = await signedIn('payg')
  assert.deepEqual(await get('agent_runs', 403), {
    ok: false, reason: 'quota', limit: 0, used: 0, remaining: 0, period,
  })
  await store.saveEntitlement({ user_id, plan: 'enterprise', status: 'active' })
  await store.recordUsage([{ ...run, units: 500 }])
  assert.deepEqual(await get('agent_runs', 200), {
    ok: true, reason: null, limit: null, used: 500, remaining: null, period,
  })
  await store.saveEntitlement({ user_id, plan: 'enterprise', status: 'past_due' })
  assert.equal((await get('agent_runs', 403)).reason, 'inactive')
})

test('injected, inline and file pricing take precedence in that order', async () => {
  const { get, options } = await signedIn()
  const pricing = agent_runs => ({ plans: [{ id: 'pro', name: 'Pro', included: { agent_runs } }] })
  options.env.SPOOL_PRICING_FILE = 'custom.json'
  options.read = file => {
    assert.equal(file, 'custom.json')
    return JSON.stringify(pricing(30))
  }
  assert.equal((await get('agent_runs', 200)).limit, 30)
  options.env.SPOOL_PRICING = JSON.stringify(pricing(20))
  assert.equal((await get('agent_runs', 200)).limit, 20)
  options.pricing = pricing(10)
  assert.equal((await get('agent_runs', 200)).limit, 10)
})

test('unavailable pricing and invalid allowances or usage return 503', async () => {
  const { store, get, options } = await signedIn()
  options.env.SPOOL_PRICING = '{'
  await get('agent_runs', 503)
  delete options.env.SPOOL_PRICING
  options.pricing = { plans: [{ id: 'pro', included: { agent_runs: -1 } }] }
  await get('agent_runs', 503)
  delete options.pricing
  for (const agent_run of [-1, 0.5, null, '1', Number.MAX_SAFE_INTEGER + 1]) {
    store.meterTotals = async () => ({ agent_run })
    await get('agent_runs', 503)
  }
  store.meterTotals = async () => { throw new Error('unavailable') }
  await get('agent_runs', 503)
})

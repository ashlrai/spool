import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements?compare=1'
const now = () => Date.parse('2028-02-01T00:00:00Z')

async function signedIn() {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active' })
  const options = { store, now, env: { SESSION_SECRET: randomToken() } }
  const serve = handler(options)
  const headers = { cookie: sessionCookie + '=' + token }
  const request = (query = '') => serve(new Request(url + query, { headers }))
  const compare = async query => {
    const response = await request(query)
    assert.equal(response.status, 200)
    return (await response.json()).comparison
  }
  return { store, options, request, compare }
}

test('annual comparison shows the yearly price and its monthly cost for the compared seats', async () => {
  const { store, compare } = await signedIn()
  const before = await store.entitlement('u1')
  const annual = await compare('&interval=year')
  assert.equal(annual.interval, 'year')
  assert.deepEqual(annual.estimates, [
    { plan: 'pro', seats: 1, seats_estimated: true, annual_usd: 290, plan_usd: 24.17, usage_usd: 0, outcome_usd: 0, total_usd: 24.17 },
    { plan: 'team', seats: 2, seats_estimated: true, annual_usd: 780, plan_usd: 65, usage_usd: 0, outcome_usd: 0, total_usd: 65 },
  ])
  const monthly = await compare()
  assert.equal('interval' in monthly, false)
  assert.equal(monthly.estimates.find(plan => plan.plan === 'pro').plan_usd, 29)
  assert.deepEqual(await compare('&interval=month'), { ...monthly, interval: 'month' })
  assert.deepEqual(await store.entitlement('u1'), before)
})

test('only one month or year interval is accepted', async () => {
  const { request } = await signedIn()
  for (const value of ['week', '', 'year&interval=year', 'month&interval=year']) {
    const response = await request('&interval=' + value)
    assert.equal(response.status, 400, value)
    assert.deepEqual(await response.json(), { error: 'Invalid request' })
  }
})

test('missing annual prices skip a plan and invalid prices make annual comparison unavailable', async () => {
  const { options, request, compare } = await signedIn()
  const plan = { checkout: true, monthly_usd: 29 }
  options.pricing = { plans: [{ ...plan, id: 'pro' }, { ...plan, id: 'basic', annual_usd: null }] }
  const annual = await compare('&interval=year')
  assert.deepEqual(annual.estimates, [])
  assert.deepEqual(annual.skipped, [
    { plan: 'basic', reason: 'annual_unavailable' }, { plan: 'pro', reason: 'annual_unavailable' },
  ])
  for (const annual_usd of [-1, '290']) {
    options.pricing = { plans: [{ ...plan, id: 'pro', annual_usd }] }
    const response = await request('&interval=year')
    assert.equal(response.status, 503)
    assert.deepEqual(await response.json(), { error: 'Pricing is unavailable' })
    assert.equal((await compare()).estimates[0].plan_usd, 29)
  }
})

test('annual comparison rounds once for all paid seats and adds this month’s usage and outcomes', async () => {
  const { store, options, compare } = await signedIn()
  await store.saveEntitlement({ user_id: 'u1', plan: 'team', status: 'active', seats: 3 })
  const run = { user_id: 'u1', meter: 'agent_run', period: '2028-02', sequence: 0, units: 5 }
  await store.recordUsage([run, { ...run, period: '2028-01' }, { ...run, meter: 'verified_outcome', units: 3 }])
  options.pricing = {
    plans: [{
      id: 'team', checkout: true, per_seat: true, min_seats: 2, monthly_usd: 10, annual_usd: 101,
      included: { agent_runs: 1 }, billing: { plan: true, outcome: true },
    }],
    overage_usd: { agent_run: 0.12 }, outcome: { price_usd: 2, monthly_cap: 5 },
  }
  assert.deepEqual((await compare('&interval=year')).estimates, [{
    plan: 'team', seats: 3, seats_estimated: false, annual_usd: 303,
    plan_usd: 25.25, usage_usd: 0.24, outcome_usd: 4, total_usd: 29.49,
  }])
})

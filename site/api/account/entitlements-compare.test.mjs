import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './entitlements.mjs'

const url = origin + '/api/account/entitlements'
const now = () => Date.parse('2028-02-01T00:00:00Z')
const run = { user_id: 'u1', meter: 'agent_run', period: '2028-02', sequence: 0, units: 4000 }

async function signedIn() {
  const store = memoryStore()
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: '1', login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active' })
  const options = { store, now, env: { SESSION_SECRET: randomToken() } }
  const serve = handler(options)
  const headers = { cookie: sessionCookie + '=' + token }
  const request = (query = '?compare=1') => serve(new Request(url + query, { headers }))
  const get = async query => {
    const response = await request(query)
    assert.equal(response.status, 200)
    return response.json()
  }
  return { store, options, get, request }
}

test('compare ranks checkout plans for only the signed-in customer’s current UTC month', async () => {
  const { store, options, get } = await signedIn()
  await store.upsertUser({ user_id: 'u2', github_id: '2', login: 'u2' })
  await store.recordUsage([run, { ...run, period: '2028-01' }, { ...run, user_id: 'u2', units: 9000 }])
  for (let i = 0; i < 6; i++) await store.addFactory({ user_id: 'u2', factory_id: 'other' + i })

  assert.equal((await handler(options)(new Request(url + '?compare=1'))).status, 401)
  const ordinary = await get('')
  assert.equal(ordinary.planId, 'pro')
  assert.equal('comparison' in ordinary, false)
  assert.deepEqual(await get('?compare=0'), ordinary)

  const { comparison, ...entitlement } = await get('?compare=1&user_id=u2&period=2028-01&agent_run=0&seats=7&linked_repos=9')
  assert.deepEqual(entitlement, ordinary)
  const team = { plan: 'team', seats: 2, seats_estimated: true, plan_usd: 78, usage_usd: 384, outcome_usd: 0, total_usd: 462 }
  const pro = { plan: 'pro', seats: 1, seats_estimated: true, plan_usd: 29, usage_usd: 456, outcome_usd: 0, total_usd: 485 }
  assert.deepEqual(comparison, { estimate: true, estimates: [team, pro], skipped: [] })

  for (let i = 0; i < 5; i++) await store.addFactory({ user_id: 'u1', factory_id: 'repo' + i })
  assert.deepEqual((await get()).comparison, comparison)
  await store.addFactory({ user_id: 'u1', factory_id: 'sixth' })
  assert.deepEqual((await get()).comparison, {
    estimate: true, estimates: [team], skipped: [{ plan: 'pro', reason: 'linked_repos' }],
  })
})

test('file and inline prices scale allowances by seat and cap outcomes at whole fees', async () => {
  const { store, options, get } = await signedIn()
  await store.saveEntitlement({ user_id: 'u1', plan: 'team', status: 'active' })
  await store.addFactory({ user_id: 'u1', factory_id: 'repo' })
  await store.recordUsage([
    run, { ...run, meter: 'hosted_factory_hour', units: 8 },
    { ...run, meter: 'compute_minute', units: 7 }, { ...run, meter: 'verified_outcome', units: 3 },
  ])
  const team = {
    id: 'team', name: 'Team', checkout: true, monthly_usd: 10, per_seat: true, min_seats: 3,
    included: { hosted_factory_hours: 2, agent_runs: null, compute_minutes: 1, linked_repos: null },
    billing: { plan: true, outcome: true },
  }
  const pricing = {
    plans: [team], outcome: { price_usd: 2, monthly_cap: 5 },
    overage_usd: { hosted_factory_hour: 0.08, agent_run: 0.12, compute_minute: 0.01 },
  }
  options.env.SPOOL_PRICING_FILE = 'custom.json'
  options.read = file => {
    assert.equal(file, 'custom.json')
    return JSON.stringify(pricing)
  }
  const fromFile = await get()
  assert.deepEqual(fromFile.comparison.estimates, [{
    plan: 'team', seats: 3, seats_estimated: true, plan_usd: 30, usage_usd: 0.2, outcome_usd: 4, total_usd: 34.2,
  }])

  options.env.SPOOL_PRICING = JSON.stringify({
    ...pricing, plans: [{ ...team, name: 'Group' }], outcome: { price_usd: 1.25, monthly_cap: 50 },
  })
  const inline = await get()
  assert.equal(inline.planName, 'Group')
  assert.equal(inline.comparison.estimates[0].outcome_usd, 3.75)
})

test('injected pay-as-you-go rates price every unit, round once and break ties by plan id', async () => {
  const { store, options, get } = await signedIn()
  await store.recordUsage([
    { ...run, units: 1 }, { ...run, meter: 'hosted_factory_hour', units: 1 },
    { ...run, meter: 'compute_minute', units: 2 }, { ...run, meter: 'verified_outcome', units: 3 },
  ])
  const plan = {
    monthly_usd: 0, billing: { plan: false, outcome: false },
    included: { hosted_factory_hours: 1, agent_runs: 1, compute_minutes: 2, linked_repos: 0 },
  }
  options.env.SPOOL_PRICING = '{}'
  options.pricing = {
    plans: [
      { ...plan, id: 'b', checkout: true }, { ...plan, id: 'a', checkout: true }, { ...plan, id: 'hidden' },
    ],
    payg_usd: { hosted_factory_hour: 0.104, agent_run: 0.15, compute_minute: 0.012 },
  }
  const estimate = { seats: 1, seats_estimated: true, plan_usd: 0, usage_usd: 0.28, outcome_usd: 0, total_usd: 0.28 }
  assert.deepEqual((await get()).comparison.estimates, [{ plan: 'a', ...estimate }, { plan: 'b', ...estimate }])
})

test('a missing overage rate makes only the comparison unavailable', async () => {
  const { store, options, request, get } = await signedIn()
  await store.recordUsage([run])
  options.env.SPOOL_PRICING = JSON.stringify({
    plans: [{ id: 'pro', name: 'Pro', checkout: true, monthly_usd: 29, included: { agent_runs: 200 } }],
    overage_usd: {},
  })
  assert.equal((await request()).status, 503)
  assert.equal((await get('')).planId, 'pro')
})

import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

const url = origin + '/api/billing/usage?spend_cap=1'
const run = { user_id: 'u1', meter: 'agent_run', period: '2027-04', sequence: 0, units: 200 }

async function setup(plan = 'pro', time = '2027-04-16T00:00:00Z') {
  const store = memoryStore()
  const env = { SESSION_SECRET: randomToken() }
  const now = () => Date.parse(time)
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: 1, login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan, status: 'active', interval: 'month' })
  const serve = handler({ store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') })
  const headers = { cookie: sessionCookie + '=' + token }
  return { store, env, get: (query = '') => serve(new Request(url + query, { headers })) }
}

test('using all 200 Pro runs halfway through April projects 200 extra runs', async () => {
  const { store, get } = await setup()
  await store.recordUsage([run])
  const response = await get()
  assert.equal(response.status, 200)
  const report = await response.json()
  assert.equal(report.overage_cents, 0)
  assert.equal(report.invoice_preview.total_cents, 2900)
  assert.equal(report.projection.overage_cents, 2400)
  assert.equal(report.projection.total_cents, 5300)
})

test('projected compute minutes reach the Pro cap exactly, with no projection for March', async () => {
  const { store, get } = await setup()
  const minutes = { ...run, meter: 'compute_minute', units: 7000 }
  await store.recordUsage([minutes, { ...minutes, period: '2027-03' }])
  const report = await (await get()).json()
  assert.equal(report.overage_cents, 3000)
  assert.equal(report.projection.overage_cents, 10000)
  assert.equal(report.spend_cap.projected_to_reach, true)
  const past = await (await get('&period=2027-03')).json()
  assert.equal(past.projection, null)
  assert.equal(past.spend_cap.projected_to_reach, false)
})

test('pay as you go rounds only the sum of projected charges', async () => {
  const { store, get } = await setup('payg', '2027-04-23T12:00:00Z')
  await store.recordUsage([
    { ...run, meter: 'hosted_factory_hour', units: 1 },
    { ...run, meter: 'compute_minute', units: 2 },
  ])
  const report = await (await get()).json()
  // Three quarters through April, 4/3 hours and 8/3 minutes cost 13.33… and 3.2 cents.
  assert.equal(report.projection.overage_cents, 17)
})

test('a projected overage needs a valid rate even before charges start', async () => {
  const { store, env, get } = await setup()
  const included = { hosted_factory_hours: 730, agent_runs: 200, compute_minutes: null }
  const plan = { id: 'pro', name: 'Pro', monthly_usd: 29, included }
  env.SPOOL_PRICING = JSON.stringify({ plans: [plan] })
  await store.recordUsage([{ ...run, units: 100 }, { ...run, meter: 'compute_minute' }])
  assert.equal((await get()).status, 200)
  await store.recordUsage([{ ...run, sequence: 1, units: 1 }])
  assert.equal((await get()).status, 503)
  assert.equal((await get('&format=csv')).status, 200)
  env.SPOOL_PRICING = JSON.stringify({ plans: [plan], overage_usd: { agent_run: -1 } })
  assert.equal((await get()).status, 503)
  env.SPOOL_PRICING = JSON.stringify({ plans: [{ ...plan, billing: { usage: false } }] })
  assert.equal((await (await get()).json()).projection.overage_cents, 0)
})

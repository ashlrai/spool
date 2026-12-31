import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

const url = origin + '/api/billing/usage'

async function setup(plan = 'pro', time = '2027-01-10T00:00:00Z') {
  const store = memoryStore()
  const env = { SESSION_SECRET: randomToken() }
  const now = () => Date.parse(time)
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: 1, login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan, status: 'active', interval: 'month' })
  const serve = handler({ store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') })
  const customer = { cookie: sessionCookie + '=' + token }
  return { store, get: (query = '', headers = customer) => serve(new Request(url + query, { headers })) }
}

test('a Pro customer sees the cap move from ok to warning to reached', async () => {
  const { store, get } = await setup()
  const spendCap = async () => (await (await get('?spend_cap=1')).json()).spend_cap

  // One seat at $100 a month caps at 10,000 cents; each minute over the 4,000 included costs a cent.
  assert.deepEqual(await spendCap(), {
    cap_cents: 10000, remaining_cents: 10000, state: 'ok', projected_to_reach: false,
  })

  const minute = { user_id: 'u1', meter: 'compute_minute', period: '2027-01' }
  // 6,000 minutes in 9 of 31 days are more than 20,000 in all of them.
  await store.recordUsage([{ ...minute, sequence: 0, units: 6000 }])
  assert.deepEqual(await spendCap(), {
    cap_cents: 10000, remaining_cents: 8000, state: 'ok', projected_to_reach: true,
  })

  // 8,000 cents is exactly the 80 percent warning line, and the pace projects past the cap.
  await store.recordUsage([{ ...minute, sequence: 1, units: 6000 }])
  assert.deepEqual(await spendCap(), {
    cap_cents: 10000, remaining_cents: 2000, state: 'warning', projected_to_reach: true,
  })

  await store.recordUsage([{ ...minute, sequence: 2, units: 2000 }])
  assert.deepEqual(await spendCap(), {
    cap_cents: 10000, remaining_cents: 0, state: 'reached', projected_to_reach: true,
  })
})

test('a past month reports the cap but never projects reaching it', async () => {
  const { store, get } = await setup()
  await store.recordUsage([
    { user_id: 'u1', meter: 'compute_minute', period: '2026-12', sequence: 0, units: 14000 },
  ])
  const report = await (await get('?period=2026-12&spend_cap=1')).json()
  assert.equal(report.past, true)
  assert.equal(report.projection, null)
  assert.deepEqual(report.spend_cap, {
    cap_cents: 10000, remaining_cents: 0, state: 'reached', projected_to_reach: false,
  })
})

test('an enterprise customer has no cap', async () => {
  const { get } = await setup('enterprise')
  const report = await (await get('?spend_cap=1')).json()
  assert.equal(report.plan, 'enterprise')
  assert.deepEqual(report.spend_cap, {
    cap_cents: null, remaining_cents: null, state: 'unlimited', projected_to_reach: false,
  })
})

test('the field only appears on request and never in a CSV download', async () => {
  const { get } = await setup()
  assert.ok(!('spend_cap' in await (await get()).json()))
  assert.ok(!('spend_cap' in await (await get('?spend_cap=0')).json()))
  const csv = await get('?format=csv&spend_cap=1')
  assert.equal(csv.status, 200)
  assert.equal(csv.headers.get('content-type'), 'text/csv; charset=utf-8')
  assert.match(await csv.text(), /^period,meter,used,included,extra,overage_cents\r?\n/)
})

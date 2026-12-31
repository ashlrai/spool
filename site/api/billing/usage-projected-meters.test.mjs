/** What a month costs at the pace so far. What a plan includes is taken off once, from the whole month. */
import test from 'node:test'
import assert from 'node:assert/strict'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

/** The report for a Pro customer who used this much since April began. */
async function report(time, used, { query = '', pricing } = {}) {
  const store = memoryStore(), token = randomToken(), now = () => Date.parse(time)
  const env = { SESSION_SECRET: randomToken(), ...(pricing ? { SPOOL_PRICING: JSON.stringify(pricing) } : {}) }
  await store.upsertUser({ user_id: 'u1', github_id: 1, login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan: 'pro', status: 'active', interval: 'month' })
  await store.recordUsage(Object.entries(used).map(([meter, units]) => ({ user_id: 'u1', period: '2027-04', sequence: 0, meter, units })))
  const serve = handler({ store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') })
  return serve(new Request(`${origin}/api/billing/usage?${query}`, { headers: { cookie: `${sessionCookie}=${token}` } }))
}

test('half a month that used all of the plan costs as much as the plan again, at its rates', async () => {
  const half = '2027-04-16T00:00:00Z'
  const runs = await (await report(half, { agent_run: 200 })).json()
  assert.equal(runs.overage_cents, 0)
  assert.deepEqual(runs.projection, { is_projection: true, overage_cents: 200 * 12, total_cents: 2900 + 200 * 12 })
  // 7,000 minutes become 14,000, and the plan has 4,000 of them.
  const minutes = await (await report(half, { compute_minute: 7000 }, { query: 'spend_cap=1' })).json()
  assert.equal(minutes.projection.overage_cents, 10000)
  assert.equal(minutes.spend_cap.projected_to_reach, true)
  // Two of them at once are rounded once.
  const both = await (await report(half, { agent_run: 200, compute_minute: 7000 })).json()
  assert.equal(both.projection.overage_cents, 200 * 12 + 10000)
  const past = await (await report('2027-05-02T00:00:00Z', { agent_run: 900 }, { query: 'period=2027-04' })).json()
  assert.ok(past.meters.agent_run.used === 900 && !past.projection, JSON.stringify(past))
})

test('the same use each day gives the same month on every day', async () => {
  // 25 runs a day are 750 in April, and the plan includes 200.
  for (const day of [1, 4, 8, 9, 20, 29]) {
    const at = new Date(Date.UTC(2027, 3, 1 + day)).toISOString()
    const { projection } = await (await report(at, { agent_run: 25 * day })).json()
    assert.equal(projection.overage_cents, 550 * 12, `after ${day} days`)
  }
  // Three runs in the first minute are no 130,000 in a month.
  const { projection } = await (await report('2027-04-01T00:01:00Z', { agent_run: 3 })).json()
  assert.equal(projection.overage_cents, 0)
})

test('without a price for what is still to come there is no report', async () => {
  const plans = [{ id: 'pro', name: 'Pro', monthly_usd: 29, included: { hosted_factory_hours: 730, agent_runs: 200, compute_minutes: 4000 } }]
  const said = await report('2027-04-16T00:00:00Z', { agent_run: 150 }, { pricing: { plans, overage_usd: { compute_minute: 0.01 } } })
  assert.equal(said.status, 503)
})

import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { origin, randomToken, sessionCookie, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './usage.mjs'

const url = origin + '/api/billing/usage'
const record = { user_id: 'u1', meter: 'verified_outcome', period: '2028-02', sequence: 0, units: 30 }

async function setup(plan, interval) {
  const store = memoryStore()
  const env = { SESSION_SECRET: randomToken() }
  const now = () => Date.parse('2028-02-15T12:00:00Z') // Halfway through a leap February.
  const token = randomToken()
  await store.upsertUser({ user_id: 'u1', github_id: 1, login: 'u1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256(token), expires_at: now() / 1000 + 3600 })
  await store.saveEntitlement({ user_id: 'u1', plan, status: 'active', interval })
  const serve = handler({ store, env, now, fetcher: () => assert.fail('Usage never calls Stripe') })
  const headers = { cookie: sessionCookie + '=' + token }
  const get = async () => {
    const response = await serve(new Request(url, { headers }))
    assert.equal(response.status, 200)
    return response.json()
  }
  return { store, env, get }
}

function withOutcomeBilling(planId) {
  const pricing = JSON.parse(readFileSync(new URL('../../pricing.json', import.meta.url), 'utf8'))
  pricing.plans.find(plan => plan.id === planId).billing.outcome = true
  return pricing
}

test('annual Pro shows capped outcome fees and adds them once only when enabled', async () => {
  const { store, env, get } = await setup('pro', 'year')
  await store.recordUsage([record])
  const { invoice_preview, projection } = await get()
  assert.equal(projection.overage_cents, 0)
  assert.equal(projection.total_cents, 2417)
  assert.equal(invoice_preview.interval, 'year')
  assert.equal(invoice_preview.annual, 29000)
  assert.deepEqual(invoice_preview.outcome, { used: 30, estimated_cents: 5000, billable_cents: 0, capped: true })
  assert.equal(invoice_preview.total_cents, 2417)

  env.SPOOL_PRICING = JSON.stringify(withOutcomeBilling('pro'))
  const enabled = await get()
  assert.equal(enabled.invoice_preview.outcome.billable_cents, 5000)
  assert.equal(enabled.projection.total_cents, 2417 + 5000)
})

test('annual Team itemizes two seats, overage so far and only whole fees under the cap', async () => {
  const { store, env, get } = await setup('team', 'year')
  const pricing = withOutcomeBilling('team')
  pricing.outcome.monthly_cap = 5
  env.SPOOL_PRICING = JSON.stringify(pricing)
  await store.recordUsage([
    record,
    { ...record, meter: 'hosted_factory_hour', units: 1461 },
    { ...record, meter: 'agent_run', units: 802 },
  ])
  const { invoice_preview, projection } = await get()
  assert.equal(invoice_preview.annual, 78000)
  assert.deepEqual(invoice_preview.lines, [
    { kind: 'plan', amount_cents: 6500 },
    { kind: 'overage', meter: 'hosted_factory_hour', amount_cents: 8 },
    { kind: 'overage', meter: 'agent_run', amount_cents: 24 },
    { kind: 'overage', meter: 'compute_minute', amount_cents: 0 },
    { kind: 'outcome', meter: 'verified_outcome', amount_cents: 400 },
  ])
  assert.equal(invoice_preview.total_cents, 6500 + 32 + 400)
  // Halfway through the month, so 2922 of 1460 hours and 1604 of 800 runs by its end.
  assert.equal(projection.total_cents, 6500 + 1462 * 8 + 804 * 12 + 400)
})

test('a legacy interval is monthly and an exact decimal cap admits the last fee', async () => {
  const { store, env, get } = await setup('pro', '')
  const pricing = withOutcomeBilling('pro')
  pricing.outcome = { price_usd: 0.10, monthly_cap: 0.30 }
  env.SPOOL_PRICING = JSON.stringify(pricing)
  await store.recordUsage([{ ...record, units: 3 }, { ...record, period: '2028-01' }])
  const { invoice_preview } = await get()
  assert.equal(invoice_preview.interval, 'month')
  assert.equal(invoice_preview.annual, null)
  assert.deepEqual(invoice_preview.outcome, { used: 3, estimated_cents: 30, billable_cents: 30, capped: false })
  assert.equal(invoice_preview.total_cents, 2900 + 30)
})

test('a contact-only plan has no known subscription price or total', async () => {
  const { get } = await setup('enterprise', 'year')
  const { invoice_preview, projection } = await get()
  assert.equal(invoice_preview.annual, null)
  assert.deepEqual(invoice_preview.lines[0], { kind: 'plan', amount_cents: null })
  assert.equal(invoice_preview.total_cents, null)
  assert.equal(projection.total_cents, null)
})

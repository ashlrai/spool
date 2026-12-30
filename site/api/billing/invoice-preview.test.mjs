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

test('annual Pro shows capped outcome fees and adds them once only when enabled', async () => {
  const { store, env, get } = await setup('pro', 'year')
  await store.recordUsage([record])
  const { invoice_preview, projection } = await get()
  assert.equal(projection.overage_cents, 0)
  assert.equal(projection.total_cents, 2417)
  assert.equal(invoice_preview.interval, 'year')
  assert.equal(invoice_preview.annual, 29000)
  assert.deepEqual(invoice_preview.outcome, { used: 30, estimated_cents: 5000, billable_cents: 0, capped: true })

  const pricing = JSON.parse(readFileSync(new URL('../../pricing.json', import.meta.url), 'utf8'))
  pricing.plans.find(plan => plan.id === 'pro').billing.outcome = true
  env.SPOOL_PRICING = JSON.stringify(pricing)
  const enabled = await get()
  assert.equal(enabled.invoice_preview.outcome.billable_cents, 5000)
  assert.equal(enabled.projection.total_cents, 2417 + 5000)
})

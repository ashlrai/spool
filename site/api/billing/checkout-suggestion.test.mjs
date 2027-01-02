import test from 'node:test'
import assert from 'node:assert/strict'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './checkout.mjs'

async function member(t, alternatives) {
  const store = memoryStore()
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256('web'), expires_at: 3600 })
  for (const factory_id of ['f1', 'f2', 'f3']) {
    await store.addFactory({ user_id: 'user', factory_id })
  }
  const env = {
    SESSION_SECRET: 'test'.repeat(8), SPOOL_TEST_STORE: 'memory', STRIPE_SECRET_KEY: 'test', SPOOL_CLOUD_CHECKOUT: 'open',
    STARTER_YEAR: 'price_starter_year',
  }
  const pricing = {
    defaultPlan: 'free',
    plans: [
      { id: 'free', name: 'Free', quotas: { factories: 1 } },
      { id: 'starter', name: 'Starter', perSeat: true, minSeats: 1, quotas: { factories: 1 }, priceEnv: { year: 'STARTER_YEAR' } },
      ...alternatives,
    ],
  }
  const fetcher = t.mock.fn()
  const checkout = handler({ store, env, pricing, fetcher, now: () => 0 })
  const csrf = hmac(env.SESSION_SECRET, 'csrf:web')
  async function expectSuggestion(body, suggestion) {
    const response = await checkout(new Request(origin + '/api/billing/checkout', {
      method: 'POST', headers: { origin, cookie: 'spool_session=web', 'content-type': 'application/json' },
      body: JSON.stringify({ csrf, plan: 'starter', interval: 'year', ...body }),
    }))
    assert.equal(response.status, 409)
    assert.deepEqual(await response.json(), { error: 'plan_factory_limit', limit: 1, linked: 3, suggestion })
    assert.equal(fetcher.mock.callCount(), 0)
  }
  return { env, expectSuggestion }
}

test('checkout suggests the first plan priced for the interval that fits the requested seats', async t => {
  const { env, expectSuggestion } = await member(t, [
    { id: 'monthly', name: 'Monthly', perSeat: true, minSeats: 2, quotas: { factories: 3 }, stripePriceId: 'price_month' },
    { id: 'team', name: 'Team', perSeat: true, minSeats: 5, quotas: { factories: 5 }, priceEnv: { year: 'TEAM_YEAR' } },
    { id: 'pair', name: 'Pair', perSeat: true, minSeats: 2, quotas: { factories: 3 }, priceEnv: { year: 'PAIR_YEAR' } },
  ])
  env.TEAM_YEAR = 'price_team_year'
  env.PAIR_YEAR = 'price_pair_year'
  await expectSuggestion({ seats: 2 }, 'pair')
  await expectSuggestion({}, 'team')
  delete env.TEAM_YEAR
  delete env.PAIR_YEAR
  await expectSuggestion({}, null)
})

test('checkout skips disabled plans and suggests a single-person plan only for one requested seat', async t => {
  const { env, expectSuggestion } = await member(t, [
    { id: 'closed', name: 'Closed', checkout: false, priceEnv: { year: 'CLOSED_YEAR' } },
    { id: 'solo', name: 'Solo', priceEnv: { year: 'SOLO_YEAR' } },
  ])
  env.CLOSED_YEAR = 'price_closed_year'
  env.SOLO_YEAR = 'price_solo_year'
  await expectSuggestion({ seats: 1 }, 'solo')
  await expectSuggestion({ seats: 2 }, null)
})

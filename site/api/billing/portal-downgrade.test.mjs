import test from 'node:test'
import assert from 'node:assert/strict'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './portal.mjs'

const portalUrl = 'https://billing.stripe.com/session/test'
// The injected plans carry no included or quotas, so the limit comes from
// the bundled site/pricing.json: pro links 5, team links 20.
const pricing = {
  defaultPlan: 'local',
  plans: [
    { id: 'local', name: 'Local', checkout: false },
    { id: 'pro', name: 'Pro', priceEnv: { month: 'TEST_PRICE_PRO_MONTH', year: 'TEST_PRICE_PRO_YEAR' } },
    {
      id: 'team', name: 'Team', perSeat: true, minSeats: 2,
      priceEnv: { month: 'TEST_PRICE_TEAM_MONTH', year: 'TEST_PRICE_TEAM_YEAR' },
    },
  ],
}
const env = {
  SESSION_SECRET: 'test'.repeat(8), STRIPE_SECRET_KEY: 'test', SPOOL_TEST_STORE: 'memory',
  TEST_PRICE_PRO_MONTH: 'price_pro_month', TEST_PRICE_PRO_YEAR: 'price_pro_year',
  TEST_PRICE_TEAM_MONTH: 'price_team_month', TEST_PRICE_TEAM_YEAR: 'price_team_year',
}
const proSubscription = {
  id: 'sub_stored',
  items: { data: [{ id: 'si_pro', price: { id: 'price_pro_month' }, quantity: 1 }] },
}

async function member({ linked = 0, others = 0 } = {}) {
  const store = memoryStore()
  const token = 'portal-session'
  const csrf = hmac(env.SESSION_SECRET, 'csrf:' + token)
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  await store.saveEntitlement({
    user_id: 'user', plan: 'team', status: 'active',
    stripe_customer_id: 'cus_stored', stripe_subscription_id: 'sub_stored',
  })
  for (let i = 0; i < linked; i++) {
    await store.addFactory({ user_id: 'user', factory_id: 'factory-' + i, pool_sha256: '' })
  }
  for (let i = 0; i < others; i++) {
    await store.addFactory({ user_id: 'other', factory_id: 'factory-' + i, pool_sha256: '' })
  }
  const calls = []
  const fetcher = async (url, options = {}) => {
    calls.push({ url, method: options.method ?? 'GET' })
    return Response.json(options.body ? { url: portalUrl } : proSubscription)
  }
  const portal = handler({ store, env, fetcher, now: () => 0, pricing })
  const post = body => portal(new Request(origin + '/api/billing/portal', {
    method: 'POST', headers: { origin, cookie: 'spool_session=' + token, 'content-type': 'application/json' },
    body: JSON.stringify({ csrf, ...body }),
  }))
  return { calls, post }
}

test('change_plan refuses a plan under the linked factory count, before contacting Stripe', async () => {
  const { calls, post } = await member({ linked: 6 })
  const response = await post({ flow: 'change_plan', plan: 'pro', interval: 'month' })
  assert.equal(response.status, 409)
  assert.deepEqual(await response.json(), { error: 'plan_factory_limit', limit: 5, linked: 6 })
  assert.equal(calls.length, 0)
})

test('change_plan counts only the factories of the signed-in user', async () => {
  const { post } = await member({ linked: 5, others: 3 })
  const response = await post({ flow: 'change_plan', plan: 'pro', interval: 'month' })
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
})

test('cancel opens the portal even over the limit', async () => {
  const { post } = await member({ linked: 6 })
  const response = await post({ flow: 'cancel' })
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
})

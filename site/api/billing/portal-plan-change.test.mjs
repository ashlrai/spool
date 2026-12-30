import test from 'node:test'
import assert from 'node:assert/strict'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './portal.mjs'

const portalUrl = 'https://billing.stripe.com/session/test'
const pricing = {
  defaultPlan: 'local',
  plans: [
    { id: 'local', name: 'Local', checkout: false },
    { id: 'pro', name: 'Pro', priceEnv: { month: 'TEST_PRICE_PRO_MONTH', year: 'TEST_PRICE_PRO_YEAR' } },
    {
      id: 'team', name: 'Team', perSeat: true, minSeats: 2,
      priceEnv: { month: 'TEST_PRICE_TEAM_MONTH', year: 'TEST_PRICE_TEAM_YEAR' },
    },
    { id: 'enterprise', name: 'Enterprise', checkout: false },
    { id: 'unpriced', name: 'Unpriced', priceEnv: { month: 'TEST_PRICE_MISSING', year: '' } },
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

async function member(overrides = {}, subscription = proSubscription) {
  const store = memoryStore()
  const token = 'portal-session'
  const csrf = hmac(env.SESSION_SECRET, 'csrf:' + token)
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  await store.saveEntitlement({
    user_id: 'user', plan: 'pro', status: 'active',
    stripe_customer_id: 'cus_stored', stripe_subscription_id: 'sub_stored', ...overrides,
  })
  const calls = []
  const fetcher = async (url, options = {}) => {
    calls.push({ url, method: options.method ?? 'GET', fields: options.body ? [...options.body].sort() : [] })
    return Response.json(options.body ? { url: portalUrl } : subscription)
  }
  const portal = handler({ store, env, fetcher, now: () => 0, pricing })
  const post = body => portal(new Request(origin + '/api/billing/portal', {
    method: 'POST', headers: { origin, cookie: 'spool_session=' + token, 'content-type': 'application/json' },
    body: JSON.stringify({ csrf, ...body }),
  }))
  return { store, calls, post }
}

test('change_plan opens confirmation for the stored subscription and item at the configured price', async () => {
  const { store, calls, post } = await member()
  const before = await store.entitlement('user')
  // No seats means the plan minimum; a price id from the customer is ignored.
  const response = await post({ flow: 'change_plan', plan: 'team', interval: 'year', price: 'price_other' })
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
  assert.deepEqual(calls, [
    { url: 'https://api.stripe.com/v1/subscriptions/sub_stored', method: 'GET', fields: [] },
    {
      url: 'https://api.stripe.com/v1/billing_portal/sessions', method: 'POST',
      fields: Object.entries({
        customer: 'cus_stored',
        return_url: origin + '/account',
        'flow_data[type]': 'subscription_update_confirm',
        'flow_data[subscription_update_confirm][subscription]': 'sub_stored',
        'flow_data[subscription_update_confirm][items][0][id]': 'si_pro',
        'flow_data[subscription_update_confirm][items][0][price]': 'price_team_year',
        'flow_data[subscription_update_confirm][items][0][quantity]': '2',
        'flow_data[after_completion][type]': 'redirect',
        'flow_data[after_completion][redirect][return_url]': origin + '/account',
      }).sort(),
    },
  ])
  // The verified webhook changes the entitlement, not this request.
  assert.deepEqual(await store.entitlement('user'), before)
})

test('change_plan passes the seat count the request names', async () => {
  const { calls, post } = await member()
  assert.equal((await post({ flow: 'change_plan', plan: 'team', interval: 'month', seats: 7 })).status, 200)
  const fields = Object.fromEntries(calls.at(-1).fields)
  assert.equal(fields['flow_data[subscription_update_confirm][items][0][price]'], 'price_team_month')
  assert.equal(fields['flow_data[subscription_update_confirm][items][0][quantity]'], '7')
})

test('change_plan refuses what checkout would refuse, before contacting Stripe', async () => {
  const { calls, post } = await member()
  for (const [body, status] of [
    [{ flow: 'change_plan', plan: 'enterprise', interval: 'year' }, 400],
    [{ flow: 'change_plan', plan: 'none', interval: 'month' }, 400],
    [{ flow: 'change_plan', plan: 'pro' }, 400],
    [{ flow: 'change_plan', plan: 'team', interval: 'week' }, 400],
    [{ flow: 'change_plan', plan: 'team', interval: 'month', seats: 1 }, 400],
    [{ flow: 'change_plan', plan: 'team', interval: 'month', seats: 2.5 }, 400],
    [{ flow: 'change_plan', plan: 'team', interval: 'month', seats: 1001 }, 400],
    [{ flow: 'change_plan', plan: 'pro', interval: 'month', seats: 2 }, 400],
    [{ flow: 'change_plan', plan: 'unpriced', interval: 'month' }, 503],
  ]) {
    assert.equal((await post(body)).status, status, JSON.stringify(body))
  }
  assert.equal(calls.length, 0)
})

test('change_plan needs a current subscription and one identifiable base item', async () => {
  for (const overrides of [
    { stripe_customer_id: null, stripe_subscription_id: null },
    { stripe_subscription_id: null },
    { status: 'canceled' },
  ]) {
    const { calls, post } = await member(overrides)
    assert.equal((await post({ flow: 'change_plan', plan: 'team', interval: 'year' })).status, 409)
    assert.equal(calls.length, 0)
  }
  for (const subscription of [
    { id: 'sub_stored', items: { data: [] } },
    { id: 'sub_stored', items: { data: [{ id: 'si_meter', price: { id: 'price_meter' } }] } },
    {
      id: 'sub_stored',
      items: { data: [
        { id: 'si_pro', price: { id: 'price_pro_month' } },
        { id: 'si_other', price: { id: 'price_pro_year' } },
      ] },
    },
  ]) {
    const { calls, post } = await member({}, subscription)
    assert.equal((await post({ flow: 'change_plan', plan: 'team', interval: 'year' })).status, 409)
    assert.equal(calls.length, 1)
  }
})

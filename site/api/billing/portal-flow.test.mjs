import test from 'node:test'
import assert from 'node:assert/strict'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './portal.mjs'

const portalUrl = 'https://billing.stripe.com/session/test'
const manage = { customer: 'cus_stored', return_url: origin + '/account' }
const direct = {
  ...manage,
  'flow_data[after_completion][type]': 'redirect',
  'flow_data[after_completion][redirect][return_url]': origin + '/account',
}

async function member(overrides = {}) {
  const store = memoryStore()
  const env = { SESSION_SECRET: 'test'.repeat(8), STRIPE_SECRET_KEY: 'test', SPOOL_TEST_STORE: 'memory' }
  const token = 'portal-session'
  const csrf = hmac(env.SESSION_SECRET, 'csrf:' + token)
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  await store.saveEntitlement({
    user_id: 'user', plan: 'pro', status: 'active',
    stripe_customer_id: 'cus_stored', stripe_subscription_id: 'sub_stored', ...overrides,
  })
  const calls = []
  const fetcher = async (url, { method, body }) => {
    calls.push({ url, method, fields: [...body].sort() })
    return Response.json({ url: portalUrl })
  }
  const portal = handler({ store, env, fetcher, now: () => 0, pricing: { plans: [] } })
  const post = body => portal(new Request(origin + '/api/billing/portal', {
    method: 'POST', headers: { origin, cookie: 'spool_session=' + token, 'content-type': 'application/json' },
    body: JSON.stringify({ csrf, ...body }),
  }))
  return { store, calls, post }
}

async function opens(body, fields) {
  const { store, calls, post } = await member()
  const before = await store.entitlement('user')
  const response = await post(body)
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
  assert.deepEqual(calls, [{
    url: 'https://api.stripe.com/v1/billing_portal/sessions', method: 'POST', fields: Object.entries(fields).sort(),
  }])
  assert.deepEqual(await store.entitlement('user'), before)
}

test('cancel opens Stripe confirmation for only the stored customer and subscription', async () => {
  await opens({ flow: 'cancel', customer: 'cus_other', subscription: 'sub_other' }, {
    ...direct,
    'flow_data[type]': 'subscription_cancel',
    'flow_data[subscription_cancel][subscription]': 'sub_stored',
  })
})

test('payment_method opens the payment update flow and returns to the account', async () => {
  await opens({ flow: 'payment_method' }, { ...direct, 'flow_data[type]': 'payment_method_update' })
})

test('omitting flow or choosing manage opens the original portal', async () => {
  await opens({}, manage)
  await opens({ flow: 'manage' }, manage)
})

test('cancel requires a current subscription before contacting Stripe', async () => {
  for (const overrides of [
    { stripe_customer_id: null, stripe_subscription_id: null },
    { stripe_subscription_id: null },
    { status: 'canceled' },
  ]) {
    const { post, calls } = await member(overrides)
    assert.equal((await post({ flow: 'cancel', subscription: 'sub_other' })).status, 409)
    assert.equal(calls.length, 0)
  }
})

test('unknown flows and missing CSRF are rejected without contacting Stripe', async () => {
  const { post, calls } = await member()
  assert.equal((await post({ flow: 'cancel', csrf: undefined })).status, 403)
  for (const flow of ['unknown', '', null, ['cancel']]) {
    assert.equal((await post({ flow })).status, 400)
  }
  assert.equal(calls.length, 0)
})

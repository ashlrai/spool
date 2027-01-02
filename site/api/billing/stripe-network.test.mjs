import test from 'node:test'
import assert from 'node:assert/strict'
import { setImmediate } from 'node:timers/promises'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler as checkout } from './checkout.mjs'

const env = {
  SESSION_SECRET: 'test'.repeat(8), SPOOL_TEST_STORE: 'memory',
  SPOOL_CLOUD_CHECKOUT: 'open', STRIPE_SECRET_KEY: 'test', STRIPE_PRICE_PRO_ANNUAL: 'price_pro_year',
}
const pricing = {
  defaultPlan: 'free',
  plans: [
    { id: 'free', name: 'Free' },
    { id: 'pro', name: 'Pro', priceEnv: { year: 'STRIPE_PRICE_PRO_ANNUAL' } },
  ],
}
const order = { plan: 'pro', interval: 'year', client_request_id: 'req_1' }
const session = { url: 'https://checkout.stripe.com/c/pay/cs_test' }

async function member(second) {
  const store = memoryStore()
  const token = 'checkout-session'
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.keepCustomer('user', 'cus_1')
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  const calls = []
  const fetcher = async (url, { headers, body }) => {
    calls.push({ url, key: headers['Idempotency-Key'], form: String(body) })
    if (calls.length === 1) throw new TypeError('fetch failed')
    return second
  }
  const post = checkout({ env, store, pricing, fetcher, now: () => 0 })
  const buy = body => post(new Request(origin + '/api/billing/checkout', {
    method: 'POST',
    headers: {
      origin, cookie: 'spool_session=' + token, 'content-type': 'application/json',
      'x-csrf-token': hmac(env.SESSION_SECRET, 'csrf:' + token),
    },
    body: JSON.stringify(body),
  }))
  return { buy, calls }
}

test('checkout waits 250 ms after a connection failure and sends the same form and key', async t => {
  const { buy, calls } = await member(Response.json(session))
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const pending = buy(order)
  await setImmediate()
  t.mock.timers.tick(249)
  await setImmediate()
  assert.equal(calls.length, 1)
  t.mock.timers.tick(1)
  const started = await pending
  assert.equal(started.status, 200)
  assert.deepEqual(await started.json(), session)
  assert.equal(calls.length, 2)
  assert.deepEqual(calls[1], calls[0])
  assert.equal(calls[0].key, 'checkout-' + sha256(JSON.stringify(['user', order.client_request_id, 'cus_1'])))
  assert.equal(new URLSearchParams(calls[0].form).get('line_items[0][price]'), 'price_pro_year')
})

test('a connection failure and a 503 share the one checkout retry', async () => {
  const { buy, calls } = await member(Response.json({ error: { message: 'busy' } }, { status: 503 }))
  assert.equal((await buy(order)).status, 503)
  assert.equal(calls.length, 2)
})

test('without a client_request_id a failed connection is not retried', async () => {
  const { buy, calls } = await member()
  assert.equal((await buy({ plan: 'pro', interval: 'year' })).status, 503)
  assert.equal(calls.length, 1)
  assert.equal(calls[0].key, undefined)
})

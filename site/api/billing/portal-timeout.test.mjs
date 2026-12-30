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
const changePlan = { flow: 'change_plan', plan: 'team', interval: 'year' }
const subscriptionGets = calls => calls.filter(call => call.method === 'GET')

async function member(respond) {
  const store = memoryStore()
  const token = 'portal-session'
  const csrf = hmac(env.SESSION_SECRET, 'csrf:' + token)
  await store.upsertUser({ user_id: 'user', github_id: '1' })
  await store.createSession({ user_id: 'user', session_hash: sha256(token), expires_at: 3600 })
  await store.saveEntitlement({
    user_id: 'user', plan: 'pro', status: 'active',
    stripe_customer_id: 'cus_stored', stripe_subscription_id: 'sub_stored',
  })
  const calls = []
  const fetcher = (url, options = {}) => {
    calls.push({ url, method: options.method ?? 'GET', signal: options.signal })
    return respond(url, options)
  }
  const portal = handler({ store, env, fetcher, now: () => 0, pricing })
  const post = body => portal(new Request(origin + '/api/billing/portal', {
    method: 'POST', headers: { origin, cookie: 'spool_session=' + token, 'content-type': 'application/json' },
    body: JSON.stringify({ csrf, ...body }),
  }))
  return { calls, post }
}

test('a subscription read that never settles fails the plan change after five seconds', async t => {
  const { calls, post } = await member(() => new Promise(() => {}))
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const pending = post(changePlan)
  while (!calls.length) await new Promise(done => setImmediate(done))
  t.mock.timers.tick(5000)
  const response = await pending
  assert.equal(response.status, 503)
  assert.equal(calls[0].signal.aborted, true)
  assert.equal(calls.length, 1)
})

test('a retryable answer is read once more and the plan change goes through', async t => {
  const answers = [
    () => Response.json({ error: { message: 'busy' } }, { status: 503 }),
    () => Response.json(proSubscription),
    () => Response.json({ url: portalUrl }),
  ]
  const { calls, post } = await member(() => answers.shift()())
  t.mock.timers.enable({ apis: ['setTimeout'] })
  const pending = post(changePlan)
  while (!calls.length) await new Promise(done => setImmediate(done))
  t.mock.timers.tick(250)
  const response = await pending
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), { url: portalUrl })
  assert.equal(subscriptionGets(calls).length, 2)
  assert.equal(calls.at(-1).method, 'POST')
})

test('a refusal is not sent again', async () => {
  const { calls, post } = await member(() => Response.json({ error: { message: 'no' } }, { status: 401 }))
  const response = await post(changePlan)
  assert.equal(response.status, 503)
  assert.equal(calls.length, 1)
})

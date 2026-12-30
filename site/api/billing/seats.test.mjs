import test from 'node:test'
import assert from 'node:assert/strict'
import { createHmac } from 'node:crypto'
import { handler as entitlements } from '../account/entitlements.mjs'
import { handler as quota } from '../account/quota.mjs'
import { POST as beat } from '../cloud/heartbeat.mjs'
import { POST as claim } from '../cloud/lease.mjs'
import { useStore } from '../cloud/state.mjs'
import { hmac, origin, sha256 } from '../../lib/cloud.mjs'
import { memoryStore } from '../../lib/store.mjs'
import { handler as portal } from './portal.mjs'
import { handler as usage } from './usage.mjs'
import { handler as webhook } from './webhook.mjs'

const env = {
  SESSION_SECRET: 'test'.repeat(8), SPOOL_TEST_STORE: 'memory', STRIPE_SECRET_KEY: 'sk', STRIPE_WEBHOOK_SECRET: 'wh',
  STRIPE_PRICE_TEAM_MONTHLY: 'team_month', STRIPE_PRICE_TEAM_ANNUAL: 'team_year', STRIPE_PRICE_PRO_MONTHLY: 'pro_month',
}
const bought = { mode: 'subscription', payment_status: 'paid', client_reference_id: 'u1', customer: 'cus_1', subscription: 'sub_1' }
const day = 86_400, updated = 'customer.subscription.updated', created = 'customer.subscription.created'

/** A subscription as Stripe tells it. The period is over in a month, whether it is paid or not. */
const subscription = (now, status, quantity, price = 'team_month') => ({
  id: 'sub_1', customer: 'cus_1', status, metadata: { user_id: 'u1' },
  items: { data: [{ id: 'si_1', quantity, current_period_end: now + 30 * day, price: { id: price, recurring: { interval: 'month' } } }] },
})

/** Somebody who is signed in on the web and on a computer, at a time that a test moves. */
async function customer(t) {
  const clock = { now: 1_800_000_000 }
  t.mock.method(Date, 'now', () => clock.now * 1000)
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  await store.upsertUser({ user_id: 'u1', github_id: '1' })
  await store.createSession({ user_id: 'u1', session_hash: sha256('web'), expires_at: clock.now + 365 * day })
  await store.saveInstallation({ user_id: 'u1', token_hash: sha256('mac') })
  await store.addFactory({ user_id: 'u1', factory_id: 'f1' })
  const asked = []
  let stripe
  const options = { store, env, now: Date.now, fetcher: async (url, { body }) => {
    if (body) asked.push(body.get('flow_data[subscription_update_confirm][items][0][quantity]'))
    return Response.json(body ? { url: 'https://billing.stripe.com/x' } : stripe)
  } }
  let count = 0
  const reply = async response => [response.status, await response.json()]
  return {
    clock, store, asked,
    async told(type, object) {
      stripe = object
      const raw = JSON.stringify({ id: `evt_${++count}`, created: clock.now, type, data: { object } })
      const v1 = createHmac('sha256', 'wh').update(`${clock.now}.${raw}`).digest('hex')
      const [status] = await reply(await webhook(options)(new Request(origin + '/api/billing/webhook', {
        method: 'POST', headers: { 'stripe-signature': `t=${clock.now},v1=${v1}` }, body: raw,
      })))
      assert.equal(status, 200)
    },
    async page(route, path) {
      const [status, body] = await reply(await route(options)(new Request(origin + path, { headers: { cookie: 'spool_session=web' } })))
      assert.equal(status, 200, JSON.stringify(body))
      return body
    },
    change: async body => (await reply(await portal(options)(new Request(origin + '/api/billing/portal', {
      method: 'POST', headers: { origin, cookie: 'spool_session=web', 'content-type': 'application/json' },
      body: JSON.stringify({ csrf: hmac(env.SESSION_SECRET, 'csrf:web'), flow: 'change_plan', ...body }),
    }))))[0],
    mac: async (route, body) => reply(await route(new Request(origin + '/api/cloud/x', {
      method: 'POST', headers: { authorization: 'Bearer mac' }, body: JSON.stringify({ factory_id: 'f1', ...body }),
    }))),
  }
}

test('a team gets the units, the bill and the cap of the seats that it pays for', async t => {
  const { clock, store, told, page, mac } = await customer(t)
  await told(created, subscription(clock.now, 'active', 5))
  // The checkout does not say how many, and can come after it.
  await told('checkout.session.completed', { ...bought, metadata: { plan_id: 'team' } })
  const period = new Date(clock.now * 1000).toISOString().slice(0, 7)
  const runs = (sequence, units) => store.recordUsage([{ user_id: 'u1', meter: 'agent_run', period, sequence, units }])
  await runs(1, 1900)

  const month = await page(usage, '/api/billing/usage')
  assert.deepEqual([month.seats, month.seats_estimated], [5, false])
  assert.deepEqual([month.meters.agent_run.included, month.overage_cents], [5 * 400, 0])
  assert.equal(month.invoice_preview.total_cents, 5 * 3900)
  assert.equal((await page(quota, '/api/account/quota?name=agent_runs')).remaining, 100)
  const { comparison, seats } = await page(entitlements, '/api/account/entitlements?compare=1')
  assert.equal(seats, 5)
  const team = comparison.estimates.find(row => row.plan === 'team')
  assert.deepEqual([team.seats, team.seats_estimated, team.total_usd], [5, false, 5 * 39])

  const quote = async seats => (await page(entitlements, '/api/account/entitlements?quote=team' + seats)).quote
  const same = await quote('')
  assert.deepEqual([same.seats, same.due_cents], [5, 0])
  const more = await quote('&seats=7')
  assert.deepEqual([more.credit_cents, more.charge_cents], [same.credit_cents, Math.round(same.credit_cents / 5 * 7)])

  // 3,000 runs more cost $360. That is over the cap of three seats, and under the one of five.
  await runs(2, 3100)
  assert.equal((await mac(claim, { epoch: 1 }))[0], 200)
  await told(updated, subscription(clock.now, 'active', 3))
  assert.equal((await mac(claim, { epoch: 2 }))[1].error, 'spend_cap_reached')
})

test('a number of seats that nobody knows is the least that the plan sells, and one person has one', async t => {
  const { clock, told, page } = await customer(t)
  await told(updated, subscription(clock.now, 'active', undefined))
  let month = await page(usage, '/api/billing/usage')
  assert.deepEqual([month.seats, month.seats_estimated], [2, true])
  await told(updated, subscription(clock.now, 'active', 5))
  // An event that does not say it changes nothing.
  await told(updated, subscription(clock.now, 'active', undefined))
  assert.equal((await page(usage, '/api/billing/usage')).seats, 5)
  await told(updated, subscription(clock.now, 'active', 1, 'pro_month'))
  month = await page(usage, '/api/billing/usage')
  assert.deepEqual([month.plan, month.seats, month.seats_estimated], ['pro', 1, false])
  const { comparison } = await page(entitlements, '/api/account/entitlements?compare=1')
  const seats = comparison.estimates.map(row => [row.plan, row.seats, row.seats_estimated]).sort()
  assert.deepEqual(seats, [['pro', 1, false], ['team', 2, true]])
  await told('customer.subscription.deleted', subscription(clock.now, 'canceled', 1, 'pro_month'))
  assert.equal((await page(entitlements, '/api/account/entitlements')).seats, 0)
})

test('a change of the plan keeps the seats unless the customer names a number', async t => {
  const { clock, asked, told, change } = await customer(t)
  await told(updated, subscription(clock.now, 'active', 5))
  assert.equal(await change({ plan: 'team', interval: 'year' }), 200)
  assert.equal(await change({ plan: 'team', interval: 'year', seats: 3 }), 200)
  assert.equal(await change({ plan: 'pro', interval: 'month' }), 200)
  await told(updated, subscription(clock.now, 'active', 1, 'pro_month'))
  assert.equal(await change({ plan: 'team', interval: 'month' }), 200)
  assert.deepEqual(asked, ['5', '3', '1', '2'])
})

test('a subscription that waits for its first payment starts nothing', async t => {
  const { clock, store, told } = await customer(t)
  await told(created, subscription(clock.now, 'incomplete', 5))
  assert.equal(await store.entitlement('u1'), null)
})

test('the grace after a failed payment begins when it failed, and a later try begins no new one', async t => {
  const { clock, told, mac } = await customer(t)
  await told(updated, subscription(clock.now, 'active', 2))
  assert.equal((await mac(claim, { epoch: 1 }))[0], 200)
  clock.now += 30 * day
  await told(updated, subscription(clock.now, 'past_due', 2))
  clock.now += 2 * day
  await told(updated, subscription(clock.now - 2 * day, 'past_due', 2))
  assert.equal((await mac(claim, { epoch: 2 }))[0], 200)
  assert.equal('control' in (await mac(beat, {}))[1], false)

  clock.now += day
  assert.deepEqual(await mac(claim, { epoch: 3 }), [403, { error: 'past_due' }])
  assert.deepEqual((await mac(beat, {}))[1].control, { action: 'checkpoint_and_stop', reason: 'past_due' })

  await told(updated, subscription(clock.now, 'active', 2))
  assert.equal((await mac(claim, { epoch: 3 }))[0], 200)
  assert.equal('control' in (await mac(beat, {}))[1], false)
  await told(updated, subscription(clock.now, 'unpaid', 2))
  assert.equal((await mac(beat, {}))[1].control.reason, 'past_due')
})

test('a grace that was kept with the end of the period, or with no time, gets the right one', async t => {
  const { clock, store, told } = await customer(t)
  for (const until_at of [0, clock.now + 20 * day]) {
    await store.saveEntitlement({ user_id: 'u1', plan: 'team', status: 'past_due', until_at, stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' })
    await told(updated, subscription(clock.now, 'past_due', 2))
    assert.equal((await store.entitlement('u1')).until_at, clock.now)
  }
})

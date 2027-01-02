import test from 'node:test'
import assert from 'node:assert/strict'
import { createHmac, randomUUID } from 'node:crypto'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './webhook.mjs'

const user = 'usr_test'
const plan = (id, status, price = 'price_pro') => ({
  id, customer: 'cus_1', status, metadata: { user_id: user },
  items: { data: [{ price: { id: price, recurring: { interval: 'month' } }, current_period_end: 1900000000 }] },
})
const bought = { mode: 'subscription', payment_status: 'paid', client_reference_id: user, customer: 'cus_1', subscription: 'sub_1', metadata: { plan_id: 'pro' } }

async function fixture() {
  const store = memoryStore()
  await store.upsertUser({ user_id: user, github_id: '1' })
  const env = { STRIPE_WEBHOOK_SECRET: randomUUID() }
  const pricing = {
    defaultPlan: 'local',
    plans: [{ id: 'local' }, { id: 'pro', stripePriceId: 'price_pro' }, { id: 'team', stripePriceId: 'price_team' }],
  }
  const stamp = 1800000000
  const webhook = handler({ store, env, pricing, now: () => stamp * 1000 })
  let count = 0
  const send = async (created, type, object, previous_attributes) => {
    const body = JSON.stringify({ id: `evt_${++count}`, created, type, data: { object, previous_attributes } })
    const v1 = createHmac('sha256', env.STRIPE_WEBHOOK_SECRET).update(`${stamp}.${body}`).digest('hex')
    const response = await webhook(new Request('https://spoolsf.com/api/billing/webhook', {
      method: 'POST', headers: { 'stripe-signature': `t=${stamp},v1=${v1}` }, body,
    }))
    // Also for one that is late, or Stripe would send it for days.
    assert.deepEqual([response.status, await response.json()], [200, { received: true }])
    const row = await store.entitlement(user)
    return [row?.plan, row?.status, row?.stripe_subscription_id]
  }
  return { send, store }
}

const begun = 'customer.subscription.created', updated = 'customer.subscription.updated', deleted = 'customer.subscription.deleted', completed = 'checkout.session.completed'

test('a plan that has ended does not come back with an event from before', async () => {
  const { send } = await fixture()
  await send(100, completed, bought)
  assert.deepEqual(await send(300, deleted, plan('sub_1', 'canceled')), ['local', 'canceled', 'sub_1'])
  const over = ['local', 'canceled', 'sub_1']
  assert.deepEqual(await send(200, updated, plan('sub_1', 'active')), over)
  assert.deepEqual(await send(100, completed, bought), over)
  // One that was bought after that is another one.
  assert.deepEqual(await send(290, completed, { ...bought, subscription: 'sub_2' }), ['pro', 'active', 'sub_2'])
})

test('a subscription that has ended stays ended, whatever comes for it and whenever', async () => {
  const over = ['local', 'canceled', 'sub_1'], end = [300, deleted, plan('sub_1', 'canceled')]
  for (const other of [
    [300, updated, plan('sub_1', 'active')], [300, completed, bought], [301, updated, plan('sub_1', 'active', 'price_team')],
    [400, completed, bought], [undefined, updated, plan('sub_1', 'past_due')],
  ]) {
    for (const order of [[end, other], [other, end]]) {
      const { send } = await fixture()
      await send(100, completed, bought)
      let last
      for (const event of order) last = await send(...event)
      assert.deepEqual(last, over, JSON.stringify(order.map(([at, type]) => [at, type])))
    }
  }
  // One that nobody ever paid for ends without an event of its own.
  const { send } = await fixture()
  await send(100, updated, plan('sub_1', 'incomplete'))
  assert.deepEqual(await send(200, updated, plan('sub_1', 'incomplete_expired')), over)
  assert.deepEqual(await send(200, updated, plan('sub_1', 'incomplete')), over)
})

test('whoever bought twice keeps what they still pay for when the first purchase is changed or ended', async () => {
  const first = plan('sub_1', 'active'), team = { ...plan('sub_2', 'active', 'price_team'), customer: 'cus_2' }
  team.items.data[0].quantity = 5
  const buysTeam = { ...bought, customer: 'cus_2', subscription: 'sub_2', metadata: { plan_id: 'team' } }
  // Two pages of Stripe were open. Each made a customer of its own then, or both use the one of the account.
  for (const customer of ['cus_2', 'cus_1']) {
    // A purchase begins with its subscription, or with its first payment.
    for (const begins of [[begun], [updated, { status: 'incomplete' }]]) {
      const { send, store } = await fixture()
      const seats = async () => (await store.entitlement(user)).seats
      await send(100, begun, first)
      await send(100, completed, bought)
      await send(160, begins[0], { ...team, customer }, begins[1])
      assert.deepEqual(await send(160, completed, { ...buysTeam, customer }), ['team', 'active', 'sub_2'])
      assert.equal(await seats(), 5)
      assert.deepEqual(await send(200, updated, first), ['team', 'active', 'sub_2'])
      assert.deepEqual(await send(300, deleted, plan('sub_1', 'canceled')), ['team', 'active', 'sub_2'])
      assert.equal(await seats(), 5)
      assert.deepEqual(await send(400, deleted, { ...team, customer }), ['local', 'canceled', 'sub_2'])
    }
  }
})

test('a team keeps the seats and the end of its period, whether its purchase or its subscription is told first', async () => {
  const team = plan('sub_1', 'active', 'price_team')
  team.items.data[0].quantity = 10
  // Stripe dates the event of the purchase a moment after the one of the subscription. The checkout was opened before both.
  const events = [[100, begun, team], [102, completed, { ...bought, created: 40, metadata: { plan_id: 'team' } }]]
  for (const order of [[0, 1], [1, 0]]) {
    const { send, store } = await fixture()
    for (const n of order) assert.deepEqual(await send(...events[n]), ['team', 'active', 'sub_1'])
    const { seats, until_at } = await store.entitlement(user)
    assert.deepEqual([seats, until_at], [10, 1900000000], order.join())
  }
})

test('a purchase finds its account by its customer too', async () => {
  const { send, store } = await fixture()
  await store.keepCustomer(user, 'cus_1')
  assert.deepEqual(await send(100, completed, { ...bought, client_reference_id: null }), ['pro', 'active', 'sub_1'])
})

test('of two changes the later one counts, whichever comes first', async () => {
  for (const order of [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]]) {
    const { send } = await fixture()
    const events = [
      [100, completed, bought],
      [200, updated, plan('sub_1', 'past_due')],
      [300, updated, plan('sub_1', 'active', 'price_team')],
    ]
    let last
    for (const n of order) last = await send(...events[n])
    assert.deepEqual(last, ['team', 'active', 'sub_1'], order.join())
  }
})

test('two events of one second both count, and so does one without a time', async () => {
  const { send } = await fixture()
  await send(100, updated, plan('sub_1', 'incomplete'))
  assert.deepEqual(await send(100, completed, bought), ['pro', 'active', 'sub_1'])
  assert.deepEqual(await send(undefined, updated, plan('sub_1', 'past_due')), ['pro', 'past_due', 'sub_1'])
})

test('the price says for how long a plan is paid, also after a change that the purchase did not know', async () => {
  const { send, store } = await fixture()
  const interval = async () => (await store.entitlement(user)).interval
  await send(100, completed, { ...bought, metadata: { plan_id: 'pro', interval: 'month' } })
  assert.equal(await interval(), 'month')
  // Stripe keeps the words of the purchase with the subscription for good.
  const yearly = plan('sub_1', 'active')
  yearly.metadata.interval = 'month'
  yearly.items.data[0].price.recurring.interval = 'year'
  await send(200, updated, yearly)
  assert.equal(await interval(), 'year')
  delete yearly.items.data[0].price.recurring
  await send(300, updated, yearly)
  assert.equal(await interval(), 'month')
})

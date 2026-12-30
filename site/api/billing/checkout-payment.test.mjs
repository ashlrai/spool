import test from 'node:test'
import assert from 'node:assert/strict'
import { createHmac, randomUUID } from 'node:crypto'
import { memoryStore } from '../../lib/store.mjs'
import { handler } from './webhook.mjs'

const checkout = {
  mode: 'subscription', client_reference_id: 'usr_test', customer: 'cus_1', subscription: 'sub_1',
  metadata: { plan_id: 'pro', interval: 'month' },
}
const paid = { ...checkout, payment_status: 'paid' }

async function fixture() {
  const store = memoryStore()
  await store.upsertUser({ user_id: checkout.client_reference_id, github_id: '1' })
  const env = { STRIPE_WEBHOOK_SECRET: randomUUID() }
  const pricing = { defaultPlan: 'local', plans: [{ id: 'local' }, { id: 'pro' }] }
  const stamp = 1800000000
  const webhook = handler({ store, env, pricing, now: () => stamp * 1000 })
  async function send(id, type, object, expectedStatus = 200) {
    const body = JSON.stringify({ id, type: `checkout.session.${type}`, data: { object } })
    const v1 = createHmac('sha256', env.STRIPE_WEBHOOK_SECRET).update(`${stamp}.${body}`).digest('hex')
    const response = await webhook(new Request('https://spoolsf.com/api/billing/webhook', {
      method: 'POST', headers: { 'stripe-signature': `t=${stamp},v1=${v1}` }, body,
    }))
    assert.equal(response.status, expectedStatus, id)
    return response.json()
  }
  return { store, send, entitlement: () => store.entitlement(checkout.client_reference_id) }
}

test('an unpaid checkout activates Pro only when the payment succeeds', async () => {
  const { store, send, entitlement } = await fixture()
  await send('evt_pending', 'completed', { ...checkout, payment_status: 'unpaid' })
  assert.equal(await store.hasEvent('evt_pending'), true)
  assert.equal(await entitlement(), null)

  const succeeded = () => send('evt_paid', 'async_payment_succeeded', paid)
  assert.deepEqual(await succeeded(), { received: true })
  assert.deepEqual(await entitlement(), {
    user_id: 'usr_test', plan: 'pro', status: 'active', interval: 'month', until_at: 0, seats: 0,
    stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1',
  })
  assert.deepEqual(await succeeded(), { received: true, duplicate: true })
})

test('paid, no-payment-required and legacy completed checkouts activate Pro', async () => {
  for (const object of [paid, { ...checkout, payment_status: 'no_payment_required' }, checkout]) {
    const { send, entitlement } = await fixture()
    await send('evt_complete', 'completed', object)
    const row = await entitlement()
    assert.equal(row.plan, 'pro')
    assert.equal(row.status, 'active')
  }
})

test('unpaid checkouts, failed payments and credit packs leave an existing subscription alone', async () => {
  const { store, send, entitlement } = await fixture()
  await send('evt_pro', 'completed', paid)
  const pro = await entitlement()
  const pending = { ...checkout, subscription: 'sub_2', payment_status: 'unpaid', metadata: { plan_id: 'team' } }
  const pack = { mode: 'payment', payment_status: 'paid', client_reference_id: checkout.client_reference_id }
  for (const [id, type, object] of [
    ['evt_pending', 'completed', pending],
    ['evt_failed', 'async_payment_failed', pending],
    ['evt_pack', 'completed', pack],
    ['evt_pack_paid', 'async_payment_succeeded', pack],
  ]) {
    assert.deepEqual(await send(id, type, object), { received: true })
    assert.equal(await store.hasEvent(id), true)
    assert.deepEqual(await entitlement(), pro, id)
  }
})

test('Stripe can retry a delayed payment if saving the entitlement fails', async () => {
  const { store, send, entitlement } = await fixture()
  const save = store.saveEntitlement
  store.saveEntitlement = async () => { throw new Error('store') }
  await send('evt_retry', 'async_payment_succeeded', paid, 503)
  assert.equal(await store.hasEvent('evt_retry'), false)
  store.saveEntitlement = save
  assert.deepEqual(await send('evt_retry', 'async_payment_succeeded', paid), { received: true })
  assert.equal((await entitlement()).plan, 'pro')
})

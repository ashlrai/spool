import assert from 'node:assert/strict'
import test from 'node:test'
import { memoryStore } from './store.mjs'

test('a change of subscription keeps this month’s usage and a zero spend cap', async () => {
  const store = memoryStore()
  const user_id = 'u1', period = '2028-02'
  await store.upsertUser({ user_id, github_id: '1' })
  const first = { user_id, plan: 'pro', status: 'active', stripe_customer_id: 'cus_1', stripe_subscription_id: 'sub_1' }
  await store.saveEntitlement(first)
  await store.saveCap(user_id, 0)
  const usage = { hosted_factory_hour: 1, agent_run: 2, compute_minute: 3, verified_outcome: 1 }
  const records = Object.entries(usage).map(([meter, units]) => ({ user_id, meter, period, sequence: 0, units }))
  assert.deepEqual(await store.recordUsage(records), { inserted: 4, duplicates: 0 })

  // The last minutes of the old plan can arrive after it ends, along with a retry.
  await store.saveEntitlement({ ...first, plan: 'local', status: 'canceled', ended: true })
  const late = { user_id, meter: 'compute_minute', period, sequence: 1, units: 2 }
  assert.deepEqual(await store.recordUsage([...records, late]), { inserted: 1, duplicates: 4 })
  const total = { ...usage, compute_minute: 5 }
  assert.deepEqual(await store.meterTotals(user_id, period), total)
  assert.equal((await store.entitlement(user_id)).status, 'canceled')
  assert.equal(await store.ownCap(user_id), 0)

  await store.saveEntitlement({ ...first, plan: 'team', seats: 2, stripe_subscription_id: 'sub_2' })
  assert.equal((await store.entitlement(user_id)).plan, 'team')
  assert.deepEqual(await store.recordUsage([late]), { inserted: 0, duplicates: 1 })
  assert.deepEqual(await store.meterTotals(user_id, period), total)
  assert.equal(await store.ownCap(user_id), 0)
})

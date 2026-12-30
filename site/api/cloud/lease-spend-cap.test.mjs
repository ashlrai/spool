import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'
const factory_id = 'fac_1'
const now = new Date()
const period = now.toISOString().slice(0, 7)
const lastMonth = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - 1)).toISOString().slice(0, 7)

function request(path, body) {
  return new Request('https://example.com/api/cloud/' + path, {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  })
}

async function linked(plan = 'pro') {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('device')})
  await store.saveEntitlement({user_id, plan, status: 'active'})
  const response = await link(request('link', {factory_id, pool_sha256: 'abc'}))
  assert.equal(response.status, 200)
  return store
}

async function claim(epoch) {
  const response = await lease(request('lease', {factory_id, epoch}))
  return [response.status, await response.json()]
}

async function recordRuns(store, units, when = period) {
  const result = await store.recordUsage([{user_id, meter: 'agent_run', period: when, sequence: 0, units}])
  assert.deepEqual(result, {inserted: 1, duplicates: 0})
}

test('overage at the cap refuses a lease and stores none', async () => {
  const store = await linked()
  // Pro includes 200 runs a month: 1,000 extra at $0.12 is 12,000 cents, over the $100 cap.
  await recordRuns(store, 1200)
  assert.deepEqual(await claim(1), [403, {
    error: 'spend_cap_reached', cap_cents: 10000, overage_cents: 12000, period,
  }])
  assert.equal(await store.lease(user_id, factory_id), null)
})

test('usage in a previous month does not count against the cap', async () => {
  const store = await linked()
  await recordRuns(store, 1200, lastMonth)
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
})

test('overage just below the cap still gets a lease', async () => {
  const store = await linked()
  // 833 extra runs cost 9,996 cents, four below the 10,000-cent cap.
  await recordRuns(store, 200 + 833)
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
})

test('a refusal leaves an existing lease unchanged', async () => {
  const store = await linked()
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
  await recordRuns(store, 1200)
  const [status, body] = await claim(2)
  assert.equal(status, 403)
  assert.equal(body.error, 'spend_cap_reached')
  assert.deepEqual(await store.lease(user_id, factory_id), {user_id, factory_id, holder: user_id, epoch: 1})
})

test('unusable stored usage refuses instead of granting a lease', async () => {
  const store = await linked()
  await recordRuns(store, -1)
  const [status] = await claim(1)
  assert.equal(status, 503)
  assert.equal(await store.lease(user_id, factory_id), null)
})

test('Enterprise has no default cap', async () => {
  const store = await linked('enterprise')
  await recordRuns(store, 1e6)
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
})

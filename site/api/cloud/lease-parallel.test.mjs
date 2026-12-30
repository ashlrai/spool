import test from 'node:test'
import assert from 'node:assert/strict'
import {setImmediate} from 'node:timers/promises'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'
const factory_id = 'fac_0'
const others = ['fac_1', 'fac_2', 'fac_3']

function request(path, body) {
  return new Request('https://example.com/api/cloud/' + path, {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  })
}

async function linked(t, ids = others) {
  const before = process.env.SPOOL_PRICING
  process.env.SPOOL_PRICING = JSON.stringify({plans: [{id: 'pro', included: {concurrent_jobs: 2}}]})
  t.after(() => {
    if (before === undefined) delete process.env.SPOOL_PRICING
    else process.env.SPOOL_PRICING = before
    useStore(null)
  })
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('device')})
  await store.saveEntitlement({user_id, plan: 'pro', status: 'active'})
  for (const id of [factory_id, ...ids]) {
    const response = await link(request('link', {factory_id: id, pool_sha256: 'abc'}))
    assert.equal(response.status, 200)
  }
  return store
}

function delayCheckpoints(store, failing) {
  const started = []
  const {promise, resolve} = Promise.withResolvers()
  const read = store.checkpointOf
  store.checkpointOf = async (user, id) => {
    started.push(id)
    await promise
    if (id === failing) throw new Error('checkpoint')
    return read(user, id)
  }
  return {started, release: resolve}
}

test('a lease starts all three other checkpoint reads before any finishes', async t => {
  const store = await linked(t)
  const reads = delayCheckpoints(store)
  const pending = lease(request('lease', {factory_id, epoch: 1}))
  await setImmediate()
  assert.deepEqual(reads.started, others)
  assert.equal(await store.lease(user_id, factory_id), null)

  reads.release()
  const response = await pending
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), {holder: user_id, epoch: 1})
  assert.deepEqual(await store.lease(user_id, factory_id), {user_id, factory_id, holder: user_id, epoch: 1})
})

test('the spending cap takes precedence when a checkpoint rejects before usage arrives', async t => {
  const store = await linked(t)
  const reads = delayCheckpoints(store, 'fac_2')
  const usage = Promise.withResolvers()
  let period
  store.meterTotals = (_, month) => {
    period = month
    return usage.promise
  }
  const pending = lease(request('lease', {factory_id, epoch: 1}))
  await setImmediate()
  assert.deepEqual(reads.started, others)
  assert.match(period, /^\d{4}-\d{2}$/)

  reads.release()
  await setImmediate()
  usage.resolve({agent_run: 1200})
  const response = await pending
  assert.equal(response.status, 403)
  assert.deepEqual(await response.json(), {
    error: 'spend_cap_reached', cap_cents: 10000, overage_cents: 12000, period,
  })
  assert.equal(await store.lease(user_id, factory_id), null)
})

test('a checkpoint failure returns the store error when spending allows a lease', async t => {
  const store = await linked(t)
  const reads = delayCheckpoints(store, 'fac_2')
  reads.release()
  const response = await lease(request('lease', {factory_id, epoch: 1}))
  assert.equal(response.status, 503)
  assert.deepEqual(await response.json(), {error: 'unavailable'})
  assert.equal(await store.lease(user_id, factory_id), null)
})

test('a ninth checkpoint waits for the first eight and counts toward the same limit', async t => {
  const ids = Array.from({length: 9}, (_, i) => 'fac_' + (i + 1))
  const store = await linked(t, ids)
  const running = {status: 'running'}
  await store.saveCheckpoint({user_id, factory_id: ids[0], body: JSON.stringify({jobs: [running, {status: 'done'}]})})
  await store.saveCheckpoint({user_id, factory_id: ids[1], body: '{'})
  await store.saveCheckpoint({user_id, factory_id: ids[8], body: {jobs: [running, running]}})
  const reads = delayCheckpoints(store)
  const pending = lease(request('lease', {factory_id, epoch: 1}))
  await setImmediate()
  assert.deepEqual(reads.started, ids.slice(0, 8))

  reads.release()
  const response = await pending
  assert.deepEqual(reads.started, ids)
  assert.equal(response.status, 403)
  assert.deepEqual(await response.json(), {error: 'concurrency_limit', limit: 2, running: 3})
  assert.equal(await store.lease(user_id, factory_id), null)
})

import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as heartbeat} from './heartbeat.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'
const factory_id = 'fac_1'

function request(path, body) {
  return new Request('https://example.com/api/cloud/' + path, {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  })
}

async function linked() {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('device')})
  const response = await link(request('link', {factory_id, pool_sha256: 'abc'}))
  assert.equal(response.status, 200)
  return store
}

async function respond(body) {
  const response = await heartbeat(request('heartbeat', body))
  return [response.status, await response.json()]
}

test('a factory that asks is told when its payment grace period ends', async t => {
  const store = await linked()
  await store.takeLease({user_id, factory_id, holder: user_id, epoch: 2})
  const now = 1_800_000_000
  t.mock.method(Date, 'now', () => now * 1000)
  const until_at = now - 3600
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at})

  const warned = {ok: true, factory_id, warning: {reason: 'past_due', stops_at: until_at + 259200}}
  assert.deepEqual(await respond({factory_id, epoch: 2, warn: true}), [200, warned])
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, {ok: true, factory_id}])

  // Four days back is past the grace period, so it stops instead of warning.
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: now - 4 * 86400})
  const stopped = {ok: true, factory_id, control: {action: 'checkpoint_and_stop', reason: 'past_due'}}
  assert.deepEqual(await respond({factory_id, epoch: 2, warn: true}), [200, stopped])

  // The lease is refused for these two, so the factory hears to stop.
  for (const status of ['unpaid', 'paused']) {
    await store.saveEntitlement({user_id, plan: 'pro', status, until_at: now + 86400})
    assert.deepEqual(await respond({factory_id, epoch: 2, warn: true}), [200, stopped], status)
  }

  // Asking does not warn for other states.
  await store.saveEntitlement({user_id, plan: 'pro', status: 'active'})
  assert.deepEqual(await respond({factory_id, epoch: 2, warn: true}), [200, {ok: true, factory_id}])
})

test('the entitlement read starts while the lease read is still running', async () => {
  const store = await linked()
  await store.takeLease({user_id, factory_id, holder: user_id, epoch: 2})
  const order = []
  const {lease, entitlement} = store
  store.entitlement = id => { order.push('entitlement'); return entitlement(id) }
  store.lease = async (...args) => {
    await new Promise(resolve => setTimeout(resolve, 10))
    const row = await lease(...args)
    order.push('lease')
    return row
  }

  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, {ok: true, factory_id}])
  assert.deepEqual(order, ['entitlement', 'lease'])
})

test('a stale heartbeat answers 409 and writes nothing, even when the read fails', async () => {
  const store = await linked()
  const beats = []
  const {beat, entitlement} = store
  store.beat = (uid, fid) => { beats.push(fid); return beat(uid, fid) }
  await store.takeLease({user_id, factory_id, holder: 'other', epoch: 2})

  assert.deepEqual(await respond({factory_id, epoch: 1, warn: true}), [409, {error: 'stale_epoch', epoch: 2}])
  assert.deepEqual(beats, [])

  // The parallel read settles after the 409 and must not crash the process.
  store.entitlement = () => Promise.reject(new Error('store down'))
  assert.deepEqual(await respond({factory_id, epoch: 1}), [409, {error: 'stale_epoch', epoch: 2}])
  assert.deepEqual(beats, [])
  store.entitlement = entitlement
})

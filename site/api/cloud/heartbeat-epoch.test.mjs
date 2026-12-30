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

test('a writer that lost its lease cannot refresh the factory heartbeat', async () => {
  const store = await linked()
  const beats = []
  const {beat} = store
  store.beat = (userId, factoryId) => { beats.push(factoryId); return beat(userId, factoryId) }
  await store.takeLease({user_id, factory_id, holder: 'other', epoch: 2})

  assert.deepEqual(await respond({factory_id, epoch: 1}), [409, {error: 'stale_epoch', epoch: 2}])
  assert.deepEqual(beats, [])

  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, {ok: true, factory_id}])
  assert.deepEqual(beats, [factory_id])

  assert.deepEqual(await respond({factory_id, epoch: '2'}), [400, {error: 'invalid_epoch'}])
  assert.deepEqual(await respond({factory_id, epoch: -1}), [400, {error: 'invalid_epoch'}])
  assert.deepEqual(beats, [factory_id])

  assert.deepEqual(await respond({factory_id}), [200, {ok: true, factory_id}])
  assert.deepEqual(beats, [factory_id, factory_id])
})

test('a linked factory without a lease still accepts heartbeats', async () => {
  await linked()
  assert.deepEqual(await respond({factory_id}), [200, {ok: true, factory_id}])
  assert.deepEqual(await respond({factory_id, epoch: 7}), [200, {ok: true, factory_id}])
})

test('an ended subscription tells the writer to checkpoint and stop', async () => {
  const store = await linked()
  await store.takeLease({user_id, factory_id, holder: user_id, epoch: 2})
  const stopped = {ok: true, factory_id, control: {action: 'checkpoint_and_stop', reason: 'subscription_ended'}}

  await store.saveEntitlement({user_id, plan: 'pro', status: 'canceled'})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, stopped])

  await store.saveEntitlement({user_id, plan: 'pro', status: 'incomplete_expired'})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, stopped])

  await store.saveEntitlement({user_id, plan: 'pro', status: 'active'})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, {ok: true, factory_id}])
})

test('a past-due factory keeps beating inside grace and is told to stop after it', async t => {
  const store = await linked()
  await store.takeLease({user_id, factory_id, holder: user_id, epoch: 2})
  const now = 1_800_000_000
  t.mock.method(Date, 'now', () => now * 1000)
  const previous = process.env.SPOOL_PAST_DUE_GRACE_SECONDS
  t.after(() => {
    if (previous === undefined) delete process.env.SPOOL_PAST_DUE_GRACE_SECONDS
    else process.env.SPOOL_PAST_DUE_GRACE_SECONDS = previous
  })
  const stopped = {ok: true, factory_id, control: {action: 'checkpoint_and_stop', reason: 'past_due'}}
  const kept = {ok: true, factory_id}

  delete process.env.SPOOL_PAST_DUE_GRACE_SECONDS
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: now - 259199})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, kept])
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: now - 259200})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, stopped])

  process.env.SPOOL_PAST_DUE_GRACE_SECONDS = '60'
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: now - 59})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, kept])
  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: now - 60})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, stopped])

  await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at: 0})
  assert.deepEqual(await respond({factory_id, epoch: 2}), [200, stopped])
})

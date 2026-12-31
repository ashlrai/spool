import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'
const factory_id = 'fac_1'
const denied = [403, {error: 'factory_not_entitled'}]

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

async function claim(epoch) {
  const response = await lease(request('lease', {factory_id, epoch}))
  return [response.status, await response.json()]
}

test('a local factory can link, but taking and renewing its lease require an eligible plan', async () => {
  const store = await linked()
  assert.deepEqual(await claim(1), denied)
  assert.equal(await store.lease(user_id, factory_id), null)

  await store.saveEntitlement({user_id, plan: 'pro', status: 'active'})
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
  const first = {user_id, factory_id, holder: user_id, epoch: 1}
  assert.deepEqual(await store.lease(user_id, factory_id), first)

  await store.saveEntitlement({user_id, plan: 'pro', status: 'canceled'})
  assert.deepEqual(await claim(2), denied)
  assert.deepEqual(await store.lease(user_id, factory_id), first)
})

test('only eligible hosted plans qualify, including trials and active Pay as you go', async () => {
  const store = await linked()
  for (const [plan, status] of [['local', 'active'], ['local', 'past_due'], ['unknown', 'active'], ['pro', 'paused']]) {
    await store.saveEntitlement({user_id, plan, status, until_at: Math.floor(Date.now() / 1000) + 60})
    assert.deepEqual(await claim(1), denied, plan + ' ' + status)
  }
  assert.equal(await store.lease(user_id, factory_id), null)

  await store.saveEntitlement({user_id, plan: 'team', status: 'trialing'})
  assert.deepEqual(await claim(1), [200, {holder: user_id, epoch: 1}])
  await store.saveEntitlement({user_id, plan: 'payg', status: 'active'})
  assert.deepEqual(await claim(2), [200, {holder: user_id, epoch: 2}])
})

test('a past-due lease requires a known date strictly inside the grace period', async t => {
  const store = await linked()
  const now = 1_800_000_000
  t.mock.method(Date, 'now', () => now * 1000)
  const previous = process.env.SPOOL_PAST_DUE_GRACE_SECONDS
  t.after(() => {
    if (previous === undefined) delete process.env.SPOOL_PAST_DUE_GRACE_SECONDS
    else process.env.SPOOL_PAST_DUE_GRACE_SECONDS = previous
  })
  const expired = [403, {error: 'past_due'}]
  async function pastDue(epoch, until_at) {
    await store.saveEntitlement({user_id, plan: 'pro', status: 'past_due', until_at})
    return claim(epoch)
  }

  delete process.env.SPOOL_PAST_DUE_GRACE_SECONDS
  assert.deepEqual(await pastDue(1, now - 259200), expired)
  assert.deepEqual(await pastDue(1, String(now - 259199)), [200, {holder: user_id, epoch: 1}])

  process.env.SPOOL_PAST_DUE_GRACE_SECONDS = '60'
  assert.deepEqual(await pastDue(2, now - 60), expired)
  assert.deepEqual(await pastDue(2, now - 59), [200, {holder: user_id, epoch: 2}])

  process.env.SPOOL_PAST_DUE_GRACE_SECONDS = '0'
  assert.deepEqual(await pastDue(3, now), expired)
  // Zero means the date is unknown, even if the grace period reaches back before 1970.
  process.env.SPOOL_PAST_DUE_GRACE_SECONDS = String(now + 1)
  assert.deepEqual(await pastDue(3, 0), expired)
  assert.equal((await store.lease(user_id, factory_id)).epoch, 2)
})

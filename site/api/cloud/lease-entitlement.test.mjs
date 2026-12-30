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

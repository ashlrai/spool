import test from 'node:test'
import assert from 'node:assert/strict'
import pricing from '../../pricing.json' with {type: 'json'}
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST} from './link.mjs'
import {useStore} from './state.mjs'

async function account(t) {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('device')})
  await store.saveEntitlement({user_id: 'owner', plan: 'pro', status: 'active'})
  const plan = pricing.plans.find(item => item.id === 'pro')
  t.after(() => delete plan.factory_limit)
  const reads = t.mock.method(store, 'factories').mock
  const writes = t.mock.method(store, 'addFactory').mock
  return {plan, reads, writes}
}

async function link(factory_id, pool_sha256, capacity) {
  const response = await POST(new Request('https://example.test/api/cloud/link', {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify({factory_id, pool_sha256, capacity}),
  }))
  return [response.status, await response.json()]
}

test('linking again writes only when the pool changes and uses no extra place', async t => {
  const {plan, reads, writes} = await account(t)
  const linked = [200, {linked: true, factory_id: 'a'}]
  assert.deepEqual(await link('a', 'abc'), linked)
  assert.deepEqual(await link('a', 'abc'), linked)
  assert.equal(writes.callCount(), 1)
  assert.deepEqual(await link('a', 'def'), linked)
  assert.equal(writes.callCount(), 2)

  plan.factory_limit = 2
  assert.deepEqual(await link('b', 'abc', true), [200, {
    linked: true, factory_id: 'b', linked_factories: 2, remaining_factories: 0,
  }])
  assert.deepEqual(await link('c', 'abc', true), [409, {error: 'factory_limit', limit: 2}])
  assert.equal(writes.callCount(), 3)
  assert.equal(reads.callCount(), 5)
})

test('capacity is opt-in and counts an existing factory once even above the limit', async t => {
  const {plan, writes} = await account(t)
  const linked = {linked: true, factory_id: 'a'}
  assert.deepEqual(await link('a', 'abc', 'true'), [200, linked])
  const counts = {...linked, linked_factories: 1}
  assert.deepEqual(await link('a', 'abc', true), [200, {...counts, remaining_factories: null}])
  plan.factory_limit = 2
  assert.deepEqual(await link('a', 'abc', true), [200, {...counts, remaining_factories: 1}])
  assert.equal(writes.callCount(), 1)
  plan.factory_limit = 0
  assert.deepEqual(await link('a', 'def', true), [200, {...counts, remaining_factories: 0}])
  assert.equal(writes.callCount(), 2)
})

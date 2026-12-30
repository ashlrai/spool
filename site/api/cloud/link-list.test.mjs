import test from 'node:test'
import assert from 'node:assert/strict'
import pricing from '../../pricing.json' with {type: 'json'}
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {GET as list, POST as link} from './link.mjs'
import {useStore} from './state.mjs'

async function account(t, row) {
  const store = useStore(memoryStore())
  t.after(() => useStore(null))
  await store.upsertUser({user_id: 'owner', github_id: 'owner'})
  await store.saveInstallation({user_id: 'owner', token_hash: sha256('device')})
  if (row) await store.saveEntitlement({user_id: 'owner', ...row})
  return store
}

function limit(t, id, most) {
  const plan = pricing.plans.find(item => item.id === id)
  plan.factory_limit = most
  t.after(() => delete plan.factory_limit)
}

const ask = factory_id => link(new Request('https://example.test/api/cloud/link', {
  method: 'POST',
  headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
  body: JSON.stringify({factory_id, pool_sha256: 'pool-' + factory_id}),
}))

const get = headers => list(new Request('https://example.test/api/cloud/link', {method: 'GET', headers}))

test('a signed-in computer lists its factories and what the plan still allows', async t => {
  const store = await account(t, {plan: 'pro', status: 'active'})
  limit(t, 'pro', 3)
  assert.equal((await ask('b')).status, 200)
  assert.equal((await ask('a')).status, 200)
  await store.upsertUser({user_id: 'other', github_id: 'other'})
  assert.equal(await store.addFactory({user_id: 'other', factory_id: 'z', pool_sha256: 'pool-z'}), true)

  const reads = new Set(['ready', 'installationByToken', 'userById', 'factories', 'entitlement'])
  const writes = Object.keys(store)
    .filter(name => typeof store[name] === 'function' && !reads.has(name))
    .map(name => t.mock.method(store, name).mock)
  const response = await get({authorization: 'Bearer device'})
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), {
    factories: [
      {factory_id: 'a', pool_sha256: 'pool-a'},
      {factory_id: 'b', pool_sha256: 'pool-b'},
    ],
    linked_factories: 2,
    factory_limit: 3,
    remaining_factories: 1,
  })
  for (const calls of writes) assert.equal(calls.callCount(), 0)
})

test('a computer that is not signed in gets no list', async t => {
  await account(t)
  const response = await get({})
  assert.equal(response.status, 401)
  assert.deepEqual(await response.json(), {error: 'signed_out'})
})

test('a customer with none linked and no limit gets an empty list', async t => {
  await account(t, {plan: 'pro', status: 'active'})
  const response = await get({authorization: 'Bearer device'})
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), {
    factories: [],
    linked_factories: 0,
    factory_limit: null,
    remaining_factories: null,
  })
})

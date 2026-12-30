import test from 'node:test'
import assert from 'node:assert/strict'
import pricing from '../../pricing.json' with {type: 'json'}
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as link} from './link.mjs'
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
  body: JSON.stringify({factory_id, pool_sha256: 'abc'}),
}))

test('no shipped plan limits factories, and linking reads no plan', async t => {
  assert.deepEqual(pricing.plans.filter(plan => 'factory_limit' in plan), [])
  const store = await account(t)
  store.entitlement = () => assert.fail('the plan was read')
  for (let number = 0; number < 30; number++) assert.equal((await ask('f' + number)).status, 200)
})

test('a plan with a limit refuses one factory too many and keeps the linked ones', async t => {
  const store = await account(t, {plan: 'pro', status: 'active'})
  limit(t, 'pro', 2)
  assert.equal((await ask('a')).status, 200)
  assert.equal((await ask('b')).status, 200)
  const third = await ask('c')
  assert.equal(third.status, 409)
  assert.deepEqual(await third.json(), {error: 'factory_limit', limit: 2})
  assert.equal((await ask('a')).status, 200)
  assert.equal((await store.factories('owner')).length, 2)
})

test('the limit is that of the plan in force', async t => {
  await account(t, {plan: 'pro', status: 'canceled'})
  limit(t, 'local', 0)
  assert.equal((await ask('a')).status, 409)
})

test('a plan without a limit of its own has none', async t => {
  await account(t, {plan: 'team', status: 'active'})
  limit(t, 'pro', 0)
  assert.equal((await ask('a')).status, 200)
})

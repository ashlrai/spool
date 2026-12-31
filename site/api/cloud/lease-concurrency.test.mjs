import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import bundled from '../../pricing.json' with {type: 'json'}
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'

const withLimit = limit => JSON.stringify({
  ...bundled,
  plans: bundled.plans.map(plan => plan.id === 'pro'
    ? {...plan, included: {...plan.included, concurrent_jobs: limit}}
    : plan),
})

// lease.mjs reads SPOOL_PRICING on each request. Put the old value back afterwards.
function pricing(t, text) {
  const before = process.env.SPOOL_PRICING
  if (text === undefined) delete process.env.SPOOL_PRICING
  else process.env.SPOOL_PRICING = text
  t.after(() => {
    if (before === undefined) delete process.env.SPOOL_PRICING
    else process.env.SPOOL_PRICING = before
  })
}

function request(path, body) {
  return new Request('https://example.com/api/cloud/' + path, {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  })
}

async function linked(plan = 'pro', factory_ids = ['fac_1', 'fac_2']) {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('device')})
  await store.saveEntitlement({user_id, plan, status: 'active'})
  for (const factory_id of factory_ids) {
    const response = await link(request('link', {factory_id, pool_sha256: 'abc'}))
    assert.equal(response.status, 200)
  }
  return store
}

async function claim(factory_id, epoch) {
  const response = await lease(request('lease', {factory_id, epoch}))
  return [response.status, await response.json()]
}

const checkpoint = (store, factory_id, jobs, user = user_id) =>
  store.saveCheckpoint({user_id: user, factory_id, body: JSON.stringify({factory_id, jobs})})

test('a running job at the limit refuses a lease until it is done', async t => {
  pricing(t, withLimit(1))
  const store = await linked()
  await checkpoint(store, 'fac_1', [{id: 'job_1', status: 'running'}])
  assert.deepEqual(await claim('fac_2', 1), [403, {error: 'concurrency_limit', limit: 1, running: 1}])
  assert.equal(await store.lease(user_id, 'fac_2'), null)

  await checkpoint(store, 'fac_1', [{id: 'job_1', status: 'done'}])
  assert.deepEqual(await claim('fac_2', 1), [200, {holder: user_id, epoch: 1}])
})

test("another customer's running job does not count", async t => {
  pricing(t, withLimit(1))
  const store = await linked()
  await store.upsertUser({user_id: 'usr_other', github_id: '2'})
  await store.addFactory({user_id: 'usr_other', factory_id: 'fac_theirs', pool_sha256: 'abc'})
  await checkpoint(store, 'fac_theirs', [{id: 'job_1', status: 'running'}], 'usr_other')
  assert.deepEqual(await claim('fac_2', 1), [200, {holder: user_id, epoch: 1}])
})

test('a SPOOL_PRICING that does not name the plan keeps the bundled limit', async t => {
  pricing(t, '{')
  const store = await linked()
  await checkpoint(store, 'fac_1', [{id: 'job_1', status: 'running'}])
  assert.deepEqual(await claim('fac_2', 1), [200, {holder: user_id, epoch: 1}])
})

test('the bundled plans grant leases without a limit', async t => {
  pricing(t, undefined)
  const store = await linked()
  await checkpoint(store, 'fac_1', [{id: 'job_1', status: 'running'}])
  assert.deepEqual(await claim('fac_2', 1), [200, {holder: user_id, epoch: 1}])
})

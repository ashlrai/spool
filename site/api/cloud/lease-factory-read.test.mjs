import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST as lease} from './lease.mjs'
import {POST as link} from './link.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_owner'
const factory_id = 'fac_0'
const others = ['fac_1', 'fac_2']

function request(path, body) {
  return new Request('https://example.com/api/cloud/' + path, {
    method: 'POST',
    headers: {authorization: 'Bearer device', 'content-type': 'application/json'},
    body: JSON.stringify(body),
  })
}

async function linked(t) {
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
  for (const id of [factory_id, ...others]) {
    const response = await link(request('link', {factory_id: id, pool_sha256: 'abc'}))
    assert.equal(response.status, 200)
  }
  return store
}

test('a lease reads the factory list once for ownership and the concurrency limit', async t => {
  const store = await linked(t)
  let reads = 0
  const list = store.factories.bind(store)
  store.factories = async id => {
    reads += 1
    return list(id)
  }

  const response = await lease(request('lease', {factory_id, epoch: 1}))
  assert.equal(response.status, 200)
  assert.deepEqual(await response.json(), {holder: user_id, epoch: 1})
  assert.equal(reads, 1)

  const running = {status: 'running'}
  for (const id of others) {
    await store.saveCheckpoint({user_id, factory_id: id, body: {jobs: [running]}})
  }
  const limited = await lease(request('lease', {factory_id, epoch: 2}))
  assert.equal(limited.status, 403)
  assert.deepEqual(await limited.json(), {error: 'concurrency_limit', limit: 2, running: 2})

  await store.upsertUser({user_id: 'usr_other', github_id: '2'})
  await store.addFactory({user_id: 'usr_other', factory_id: 'fac_9', pool_sha256: 'abc'})
  const unlinked = await lease(request('lease', {factory_id: 'fac_9', epoch: 1}))
  assert.equal(unlinked.status, 400)
  assert.deepEqual(await unlinked.json(), {error: 'unlinked'})
})

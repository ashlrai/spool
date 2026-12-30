import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {POST} from './checkpoint.mjs'
import {useStore} from './state.mjs'

const user_id = 'usr_test'
const factory_id = 'fac_1'
const url = 'https://example.test/api/cloud/checkpoint'
const headers = {authorization: 'Bearer test-device', 'content-type': 'application/json'}

async function ready() {
  const store = useStore(memoryStore())
  await store.upsertUser({user_id, github_id: '1'})
  await store.saveInstallation({user_id, installation_id: 'test', token_hash: sha256('test-device')})
  await store.addFactory({user_id, factory_id, pool_sha256: 'abc'})
  let writes = 0
  const save = store.saveCheckpoint
  store.saveCheckpoint = async row => {
    writes += 1
    return save(row)
  }
  return {store, writes: () => writes}
}

function post(parts, search = '') {
  return POST(new Request(url + search, {
    method: 'POST', headers, body: JSON.stringify({factory_id, ...parts}),
  }))
}

test('an unchanged checkpoint is not written and a base guards a change', async () => {
  const {store, writes} = await ready()
  const first = await post({runs: [{id: 'r1'}]})
  assert.equal(first.status, 200)
  assert.deepEqual(await first.json(), {stored: true, factory_id})
  assert.equal(writes(), 1)

  const again = await post({runs: [{id: 'r1'}]}, '?versioned=1')
  assert.equal(again.status, 200)
  const version = sha256(JSON.stringify({factory_id, runs: [{id: 'r1'}]}))
  assert.deepEqual(await again.json(), {stored: true, factory_id, version, unchanged: true})
  assert.equal(again.headers.get('etag'), first.headers.get('etag'))
  assert.equal(writes(), 1)

  const moved = await post({runs: [{id: 'r2'}]}, `?base=${version}`)
  assert.equal(moved.status, 200)
  assert.deepEqual(await moved.json(), {stored: true, factory_id})
  assert.equal(writes(), 2)

  const stale = await post({runs: [{id: 'r3'}]}, `?base=${version}`)
  assert.equal(stale.status, 409)
  const row = await store.checkpointOf(user_id, factory_id)
  assert.deepEqual(await stale.json(), {error: 'checkpoint_changed', version: sha256(row.body)})
  assert.deepEqual(JSON.parse(row.body), {factory_id, runs: [{id: 'r2'}]})
  assert.equal(writes(), 2)
})

test('an unchanged checkpoint keeps its dropped fields', async () => {
  const {writes} = await ready()
  const dirty = {runs: [{id: 'r1', apiKey: 'made-up'}]}
  await post(dirty)
  const again = await post(dirty)
  assert.equal(again.status, 200)
  assert.deepEqual(await again.json(), {
    stored: true, factory_id, dropped: ['runs[0].apiKey'], unchanged: true,
  })
  assert.equal(writes(), 1)
})

test('a base refuses a missing checkpoint and a malformed value is refused', async () => {
  const {writes} = await ready()
  const missing = await post({runs: [{id: 'r1'}]}, `?base=${'0'.repeat(64)}`)
  assert.equal(missing.status, 409)
  assert.deepEqual(await missing.json(), {error: 'checkpoint_changed', version: null})
  for (const bad of ['not-a-hash', 'A'.repeat(64), '0'.repeat(63), `"${'0'.repeat(64)}"`]) {
    const response = await post({runs: [{id: 'r1'}]}, `?base=${encodeURIComponent(bad)}`)
    assert.equal(response.status, 400, bad)
    assert.deepEqual(await response.json(), {error: 'base'})
  }
  assert.equal(writes(), 0)
})

import test from 'node:test'
import assert from 'node:assert/strict'
import {sha256} from '../../lib/cloud.mjs'
import {memoryStore} from '../../lib/store.mjs'
import {GET, POST} from './checkpoint.mjs'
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
  return store
}

function post(parts, search = '') {
  return POST(new Request(url + search, {
    method: 'POST', headers, body: JSON.stringify({factory_id, ...parts}),
  }))
}

function get(search = '', extra = {}) {
  return GET(new Request(`${url}?factory_id=${factory_id}${search}`, {
    headers: {...headers, ...extra},
  }))
}

test('a merge replaces only the parts it sends', async () => {
  const store = await ready()
  const full = {factory_id, jobs: [{id: 1}], receipts: [{id: 'r1'}], runs: [{id: 'run1'}]}
  const posted = await post({jobs: full.jobs, receipts: full.receipts, runs: full.runs}, '?versioned=1')
  assert.equal(posted.status, 200)
  const {version} = await posted.json()
  assert.equal(version, sha256(JSON.stringify(full)))

  const merged = await post({jobs: [{id: 2, password: 'example'}]}, `?merge=1&base=${version}`)
  assert.equal(merged.status, 200)
  assert.deepEqual(await merged.json(), {stored: true, factory_id, dropped: ['jobs[0].password']})
  const expected = {factory_id, jobs: [{id: 2}], receipts: [{id: 'r1'}], runs: [{id: 'run1'}]}
  assert.deepEqual(await (await get()).json(), expected)
  assert.equal(merged.headers.get('etag'), `"${sha256(JSON.stringify(expected))}"`)

  const stale = await post({jobs: [{id: 3}]}, `?merge=1&base=${version}`)
  assert.equal(stale.status, 409)
  const row = await store.checkpointOf(user_id, factory_id)
  assert.deepEqual(await stale.json(), {error: 'checkpoint_changed', version: sha256(row.body)})
})

test('a merge needs merge=1 and a base, and a plain post still replaces', async () => {
  await ready()
  await post({jobs: [{id: 1}], receipts: [{id: 'r1'}], runs: [{id: 'run1'}]})
  const kept = {factory_id, jobs: [{id: 1}], receipts: [{id: 'r1'}], runs: [{id: 'run1'}]}

  const noBase = await post({runs: [{id: 'run2'}]}, '?merge=1')
  assert.equal(noBase.status, 400)
  assert.deepEqual(await noBase.json(), {error: 'merge'})
  const wrong = await post({runs: [{id: 'run2'}]}, `?merge=yes&base=${'0'.repeat(64)}`)
  assert.equal(wrong.status, 400)
  assert.deepEqual(await wrong.json(), {error: 'merge'})
  const badBase = await post({runs: [{id: 'run2'}]}, '?merge=1&base=not-a-hash')
  assert.equal(badBase.status, 400)
  assert.deepEqual(await badBase.json(), {error: 'base'})
  assert.deepEqual(await (await get()).json(), kept)

  const replaced = await post({runs: [{id: 'run2'}]})
  assert.equal(replaced.status, 200)
  assert.deepEqual(await (await get()).json(), {factory_id, runs: [{id: 'run2'}]})
})

test('a merge keeps omitted parts, takes an empty part and reports each drop once', async () => {
  const store = await ready()
  const dirty = JSON.stringify({
    factory_id, jobs: [{id: 1, apiKey: 'made-up'}], receipts: [{id: 'r1'}],
  })
  await store.saveCheckpoint({user_id, factory_id, body: dirty})
  const merged = await post({jobs: []}, `?merge=1&base=${sha256(dirty)}`)
  assert.equal(merged.status, 200)
  assert.deepEqual(await merged.json(), {
    stored: true, factory_id, dropped: ['jobs[0].apiKey'],
  })
  assert.deepEqual(await (await get()).json(), {factory_id, jobs: [], receipts: [{id: 'r1'}]})
})

test('a merge is refused when the stored checkpoint fails the filter or is not an object', async () => {
  const store = await ready()
  const refused = JSON.stringify({factory_id, vault: {keys: ['made-up']}, runs: [{id: 'run1'}]})
  await store.saveCheckpoint({user_id, factory_id, body: refused})
  const kept = await post({runs: [{id: 'run2'}]}, `?merge=1&base=${sha256(refused)}`)
  assert.equal(kept.status, 400)
  assert.deepEqual(await kept.json(), {error: 'refused', key: 'vault'})
  assert.equal((await store.checkpointOf(user_id, factory_id)).body, refused)

  for (const body of ['not json', '[1]', '5']) {
    await store.saveCheckpoint({user_id, factory_id, body})
    const response = await post({runs: [{id: 'run2'}]}, `?merge=1&base=${sha256(body)}`)
    assert.equal(response.status, 503, body)
    assert.deepEqual(await response.json(), {error: 'unavailable'})
    assert.equal((await store.checkpointOf(user_id, factory_id)).body, body)
  }
})

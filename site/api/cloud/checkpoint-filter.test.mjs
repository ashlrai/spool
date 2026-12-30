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

function post(parts) {
  return POST(new Request(url, {method: 'POST', headers, body: JSON.stringify({factory_id, ...parts})}))
}

async function get() {
  const response = await GET(new Request(url + '?factory_id=' + factory_id, {headers}))
  assert.equal(response.status, 200)
  return response.json()
}

test('POST removes secrets before storage and reports only their paths', async () => {
  const store = await ready()
  const response = await post({runs: [{id: 'r1', apiKey: 'made-up', input_tokens: 7}]})
  assert.equal(response.status, 200)
  const saved = await store.checkpointOf(user_id, factory_id)
  const expected = {factory_id, runs: [{id: 'r1', input_tokens: 7}]}
  assert.doesNotMatch(saved.body, /made-up/)
  assert.deepEqual(JSON.parse(saved.body), expected)
  assert.deepEqual(await get(), expected)
  assert.deepEqual(await response.json(), {stored: true, factory_id, dropped: ['runs[0].apiKey']})
})

test('GET filters an older checkpoint written directly to the store', async () => {
  const store = await ready()
  const body = JSON.stringify({
    factory_id,
    jobs: [{env: {session_token: 'made-up', retries: 2}}],
    receipts: {steps: [[{keys: ['made-up'], passed: true}]]},
    plans: [{clientSecret: 'made-up'}],
  })
  await store.saveCheckpoint({user_id, factory_id, body})
  assert.deepEqual(await get(), {
    factory_id,
    jobs: [{env: {retries: 2}}],
    receipts: {steps: [[{passed: true}]]},
    plans: [{}],
  })
})

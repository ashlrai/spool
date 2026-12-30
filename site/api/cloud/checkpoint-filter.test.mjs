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

test('names match the adapter across word boundaries, punctuation and case', async () => {
  const store = await ready()
  const names = [
    'authtoken', 'client_secret', 'Set-Cookie', 'PASSWORD', 'passwd', 'passPhrase',
    'credentials', 'api_key', 'privatekey', 'accesskey', 'sshkey', 'signingkey', 'Authorization',
    'key', 'keys', 'jobKey', 'IDKeys', 'other_keys', 'v2Key',
  ]
  const env = Object.fromEntries(names.map(name => [name, 'made-up']))
  const kept = {monkey: 'ok', keyboard: true}
  const response = await post({jobs: [{env: {...env, ...kept}}]})
  assert.deepEqual(await response.json(), {
    stored: true, factory_id, dropped: names.map(name => 'jobs[0].env.' + name),
  })
  const saved = await store.checkpointOf(user_id, factory_id)
  assert.deepEqual(JSON.parse(saved.body), {factory_id, jobs: [{env: kept}]})
})

test('only numbers, nulls and maps of counts qualify for the tokens exception', async () => {
  await ready()
  const counts = {max_tokens: null, totalTokens: {input_tokens: 3, output: {cached: 1.5}}}
  const response = await post({receipts: {
    ...counts, token: 5, tokens: true, otherTokens: [1], api_tokens: '7',
    bad_tokens: {inner: {secret: 1}}, mixed_tokens: {count: 2, text: 'made-up'},
  }})
  assert.deepEqual(await response.json(), {stored: true, factory_id, dropped: [
    'receipts.token', 'receipts.tokens', 'receipts.otherTokens', 'receipts.api_tokens',
    'receipts.bad_tokens', 'receipts.mixed_tokens',
  ]})
  assert.deepEqual(await get(), {factory_id, receipts: counts})
})

test('a clean checkpoint keeps special JSON names and the original POST response', async () => {
  const store = await ready()
  const plans = {['__proto__']: {id: 1}, constructor: {prototype: 'ordinary'}, toString: 2}
  const response = await post({plans})
  assert.deepEqual(await response.json(), {stored: true, factory_id})
  const saved = await store.checkpointOf(user_id, factory_id)
  assert.deepEqual(JSON.parse(saved.body), {factory_id, plans})
  assert.deepEqual(await get(), {factory_id, plans})
})

test('unknown top-level parts are refused before storage', async () => {
  const store = await ready()
  for (const key of ['queue', 'extra', '']) {
    const response = await post({[key]: []})
    assert.equal(response.status, 400)
    assert.deepEqual(await response.json(), {error: 'refused', key})
  }
  assert.equal(await store.checkpointOf(user_id, factory_id), null)
})

test('the 100-level limit includes arrays, count maps and fields that would be dropped', async () => {
  const store = await ready()
  let plans = 1
  for (let depth = 1; depth < 100; depth++) plans = {next: plans}
  assert.equal((await post({plans})).status, 200)
  const saved = await store.checkpointOf(user_id, factory_id)
  for (const runs of [[plans], {tokens: plans}, {secret: plans}]) {
    assert.equal((await post({runs})).status, 400)
    assert.equal(await store.checkpointOf(user_id, factory_id), saved)
  }
})

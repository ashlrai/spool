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

test('POST and GET carry one quoted ETag for the same filtered checkpoint', async () => {
  await ready()
  const checkpoint = {factory_id, runs: [{id: 'r1', input_tokens: 7}]}
  const posted = await post({runs: [{id: 'r1', input_tokens: 7}]})
  assert.equal(posted.status, 200)
  const fetched = await get()
  assert.equal(fetched.status, 200)
  const tag = `"${sha256(JSON.stringify(checkpoint))}"`
  assert.equal(posted.headers.get('etag'), tag)
  assert.equal(fetched.headers.get('etag'), tag)
  assert.equal(fetched.headers.get('cache-control'), 'no-store')
})

test('a matching If-None-Match is 304 with no body, weak, listed or star', async () => {
  await ready()
  const tag = (await post({runs: [{id: 'r1'}]})).headers.get('etag')
  for (const header of [tag, `W/${tag}`, `"stale", ${tag}`, '*']) {
    const response = await get('', {'if-none-match': header})
    assert.equal(response.status, 304, header)
    assert.equal(await response.text(), '')
    assert.equal(response.headers.get('cache-control'), 'no-store')
  }
})

test('a changed checkpoint answers the old tag with the new snapshot', async () => {
  await ready()
  const stale = (await post({runs: [{id: 'r1'}]})).headers.get('etag')
  const posted = await post({runs: [{id: 'r2'}]})
  const response = await get('', {'if-none-match': stale})
  assert.equal(response.status, 200)
  assert.equal(response.headers.get('etag'), posted.headers.get('etag'))
  assert.deepEqual(await response.json(), {factory_id, runs: [{id: 'r2'}]})
  const unrelated = await get('', {'if-none-match': '"unrelated"'})
  assert.equal(unrelated.status, 200)
})

test('another user is refused before any version is compared', async () => {
  const store = await ready()
  const tag = (await post({runs: [{id: 'r1'}]})).headers.get('etag')
  await store.upsertUser({user_id: 'usr_other', github_id: '2'})
  await store.saveInstallation({
    user_id: 'usr_other', installation_id: 'other', token_hash: sha256('other-device'),
  })
  const response = await GET(new Request(`${url}?factory_id=${factory_id}`, {
    headers: {authorization: 'Bearer other-device', 'if-none-match': tag},
  }))
  assert.equal(response.status, 400)
  assert.deepEqual(await response.json(), {error: 'unlinked'})
})

test('a stored checkpoint with a secret has the version of its filtered form', async () => {
  const store = await ready()
  const body = JSON.stringify({
    factory_id, runs: [{id: 'r1', apiKey: 'made-up', input_tokens: 7}],
  })
  await store.saveCheckpoint({user_id, factory_id, body})
  const dirty = await get()
  assert.equal(dirty.status, 200)
  const tag = `"${sha256(JSON.stringify({factory_id, runs: [{id: 'r1', input_tokens: 7}]}))}"`
  assert.equal(dirty.headers.get('etag'), tag)
  const posted = await post({runs: [{id: 'r1', apiKey: 'made-up', input_tokens: 7}]})
  assert.equal(posted.headers.get('etag'), tag)
})

test('since answers unchanged or a snapshot and refuses a malformed value', async () => {
  await ready()
  const checkpoint = {factory_id, runs: [{id: 'r1'}]}
  const posted = await post({runs: [{id: 'r1'}]})
  const version = sha256(JSON.stringify(checkpoint))
  const same = await get(`&since=${version}`)
  assert.equal(same.status, 200)
  assert.equal(same.headers.get('etag'), posted.headers.get('etag'))
  assert.deepEqual(await same.json(), {kind: 'unchanged', version})
  const moved = await get(`&since=${'0'.repeat(64)}`)
  assert.equal(moved.status, 200)
  assert.deepEqual(await moved.json(), {kind: 'snapshot', version, checkpoint})
  for (const bad of ['', 'not-a-hash', `"${version}"`]) {
    const response = await get(`&since=${encodeURIComponent(bad)}`)
    assert.equal(response.status, 400, bad)
  }
})

test('only a versioned POST puts the version in its JSON', async () => {
  await ready()
  const plain = await post({runs: [{id: 'r1'}]})
  assert.equal(plain.status, 200)
  assert.deepEqual(await plain.json(), {stored: true, factory_id})
  const versioned = await post({runs: [{id: 'r1'}]}, '?versioned=1')
  const version = sha256(JSON.stringify({factory_id, runs: [{id: 'r1'}]}))
  assert.deepEqual(await versioned.json(), {stored: true, factory_id, version, unchanged: true})
  assert.equal(versioned.headers.get('etag'), `"${version}"`)
})

test('of two that save at once from the same version, the second hears that it is out of date', async () => {
  for (const merge of ['', '&merge=1']) {
    const store = await ready()
    const base = sha256(JSON.stringify({factory_id, runs: [{id: 'r1'}]}))
    await post({runs: [{id: 'r1'}]})
    const save = (id, from) => post({runs: [{id}]}, `?base=${from}${merge}`)
    const [first, second] = await Promise.all([save('left', base), save('right', base)])
    assert.deepEqual([first.status, second.status], [200, 409])
    const {body} = await store.checkpointOf(user_id, factory_id)
    assert.deepEqual(JSON.parse(body).runs, [{id: 'left'}])
    // It hears which version is there now, and goes on from that.
    assert.deepEqual(await second.json(), {error: 'checkpoint_changed', version: sha256(body)})
    assert.equal((await save('right', sha256(body))).status, 200)
  }
})
